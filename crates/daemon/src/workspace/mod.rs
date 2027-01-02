//! workspace 전환(앱 hide/activate)과 workspace 안 창 focus 이동.
//!
//! 진입점은 모두 메인 스레드에서 호출된다.
//!
//! # 아키텍처
//! - [`WorkspaceState`] 를 `G_STATE` global raw pointer 로 보관 (border tracker 패턴).
//! - [`start`]: 초기화, Accessibility 권한 요청, 실행 중 앱 snapshot.
//! - [`perform`]: hotkey/IPC 에서 받은 [`Action`] 을 실행한다.
//! - [`on_app_activated`]: `activate_on_focus_change` + `last_focused` 추적.

mod display;
mod focus;
mod placement;
mod switch;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;

use changmoon_config::Config;

use crate::actions::Action;
use crate::sys::skylight::{Cid, SLSMainConnectionID};

use display::DisplayInfo;

// ── 전역 상태 ──────────────────────────────────────────────────────────────

/// `WorkspaceState` raw pointer. 메인 스레드에서만 접근.
// SAFETY: 오직 메인 스레드에서 접근. start() 에서 초기화.
static mut G_STATE: *mut WorkspaceState = std::ptr::null_mut();

/// `G_STATE` 의 가변 참조. 메인 스레드에서만 호출해야 한다.
unsafe fn get_state() -> Option<&'static mut WorkspaceState> {
    // SAFETY: 메인 스레드 전용.
    unsafe { G_STATE.as_mut() }
}

// ── WorkspaceState ─────────────────────────────────────────────────────────

/// workspace 관리자 상태.
#[derive(Debug)]
struct WorkspaceState {
    cid: Cid,
    config: Config,
    config_path: std::path::PathBuf,
    /// display uuid → 활성 workspace 인덱스.
    active: HashMap<String, usize>,
    /// workspace 인덱스 → display uuid (`display::assign` 결과).
    ws_display: Vec<String>,
    /// 연결된 디스플레이 목록.
    displays: Vec<DisplayInfo>,
    /// `[[monitors]].apps` 로 고정된 앱: bundle id → display uuid (연결된 monitor 만).
    pins: HashMap<String, String>,
    /// workspace 인덱스 → 마지막으로 focus 한 앱 bundle id.
    last_focused: HashMap<usize, String>,
    /// 현재 전환 진행 중 (`activate_on_focus_change` 루프 방지).
    switching: bool,
    /// 전환 완료 직후 타임스탬프 (짧은 guard window 용).
    switch_done_at: Option<Instant>,
    /// 현재 우리가 숨기고 있는 앱 bundle id (`activate_on_focus_change` 에서 무시).
    hiding: HashSet<String>,
    /// pid → `bundle_id` (실행 중인 regular-activation 앱).
    pid_to_bundle: HashMap<i32, String>,
    /// `bundle_id` → pid (역방향 조회 용).
    bundle_to_pid: HashMap<String, i32>,
}

impl WorkspaceState {
    fn new(cid: Cid, config: Config, config_path: std::path::PathBuf) -> Self {
        Self {
            cid,
            config,
            config_path,
            active: HashMap::new(),
            ws_display: Vec::new(),
            displays: Vec::new(),
            pins: HashMap::new(),
            last_focused: HashMap::new(),
            switching: false,
            switch_done_at: None,
            hiding: HashSet::new(),
            pid_to_bundle: HashMap::new(),
            bundle_to_pid: HashMap::new(),
        }
    }

    /// 실행 중인 앱 맵을 갱신한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn refresh_running_apps(&mut self) {
        self.pid_to_bundle.clear();
        self.bundle_to_pid.clear();
        let own_pid = std::process::id().cast_signed();
        // SAFETY: NSWorkspace::sharedWorkspace() 는 메인 스레드.
        let ws = NSWorkspace::sharedWorkspace();
        // SAFETY: runningApplications 메인 스레드.
        let arr: *mut AnyObject = unsafe { msg_send![&*ws, runningApplications] };
        if arr.is_null() {
            return;
        }
        // SAFETY: arr 는 non-null NSArray; count 는 NSArray 메서드.
        let count: usize = unsafe { msg_send![arr, count] };
        for i in 0..count {
            // SAFETY: i < count; objectAtIndex: 는 NSArray 메서드.
            let app: *mut AnyObject = unsafe { msg_send![arr, objectAtIndex: i] };
            if app.is_null() {
                continue;
            }
            // SAFETY: app 은 non-null NSRunningApplication.
            let pid: i32 = unsafe { msg_send![app, processIdentifier] };
            if pid == own_pid || pid <= 0 {
                continue;
            }
            // NSApplicationActivationPolicyRegular = 0
            // SAFETY: app 은 non-null NSRunningApplication.
            let policy: i64 = unsafe { msg_send![app, activationPolicy] };
            if policy != 0 {
                continue;
            }
            // SAFETY: app 은 non-null NSRunningApplication.
            let bid_obj: *mut AnyObject = unsafe { msg_send![app, bundleIdentifier] };
            if bid_obj.is_null() {
                continue;
            }
            // SAFETY: bid_obj 는 autorelease NSString; 런 루프 autorelease pool 범위 안.
            let bid = unsafe { &*(bid_obj.cast::<NSString>()) }.to_string();
            if bid.is_empty() {
                continue;
            }
            self.pid_to_bundle.insert(pid, bid.clone());
            self.bundle_to_pid.insert(bid, pid);
        }
        tracing::debug!(count = self.pid_to_bundle.len(), "실행 중인 앱 맵 갱신");
    }

    /// 디스플레이 목록을 갱신하고 workspace 할당을 재계산한다.
    ///
    /// config 또는 화면 구성이 바뀔 때 호출한다. 이미 없어진 display 나
    /// 재할당된 workspace 의 `active` 항목을 제거한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn refresh_displays_and_assign(&mut self) {
        // SAFETY: 메인 스레드.
        self.displays = unsafe { display::current_displays() };
        self.ws_display = display::assign(
            &self.config.workspace.items,
            &self.config.monitors,
            &self.displays,
        );
        self.pins = placement::pinned_apps(
            &self.config.monitors,
            &display::match_monitors(&self.config.monitors, &self.displays),
        );
        tracing::debug!(
            displays = self.displays.len(),
            "디스플레이 목록·workspace 할당 갱신"
        );

        // active 에서 유효하지 않은 항목 제거:
        // - 연결이 끊긴 display
        // - workspace 가 해당 display 에 더 이상 할당되지 않은 경우
        let valid_uuids: HashSet<&str> = self.displays.iter().map(|d| d.uuid.as_str()).collect();
        self.active.retain(|uuid, &mut ws_idx| {
            if !valid_uuids.contains(uuid.as_str()) {
                return false;
            }
            self.ws_display.get(ws_idx).is_some_and(|d| d == uuid)
        });
    }

    fn placement_ctx(&self) -> placement::Ctx<'_> {
        placement::Ctx {
            pins: &self.pins,
            floating: &self.config.workspace.floating_apps,
            items: &self.config.workspace.items,
            ws_display: &self.ws_display,
            active: &self.active,
        }
    }

    /// (bundle id, display uuid) 목록대로 실행 중인 앱의 창을 옮긴다.
    /// Accessibility 권한이 없으면 아무것도 하지 않는다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn place_apps(&self, targets: &[(String, String)]) {
        if targets.is_empty() || !crate::sys::ax::ax_is_trusted() {
            return;
        }
        for (bundle, uuid) in targets {
            if let Some(&pid) = self.bundle_to_pid.get(bundle) {
                // SAFETY: 메인 스레드, trusted 확인함.
                unsafe { placement::move_app_windows(pid, bundle, uuid, &self.displays) };
            }
        }
    }

    /// 고정된 앱 전체를 제자리로 옮긴다 (시작·config reload·화면 구성 변경 시).
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn place_pinned_apps(&self) {
        let targets = placement::pinned_targets(&self.placement_ctx());
        // SAFETY: 메인 스레드.
        unsafe { self.place_apps(&targets) };
    }

    /// 숨겨진 앱 PID 집합을 반환한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn hidden_pids() -> HashSet<i32> {
        let mut result = HashSet::new();
        let ws = NSWorkspace::sharedWorkspace();
        // SAFETY: ws 는 sharedWorkspace(); runningApplications 는 메인 스레드 메서드.
        let arr: *mut AnyObject = unsafe { msg_send![&*ws, runningApplications] };
        if arr.is_null() {
            return result;
        }
        // SAFETY: arr 는 non-null NSArray.
        let count: usize = unsafe { msg_send![arr, count] };
        for i in 0..count {
            // SAFETY: i < count.
            let app: *mut AnyObject = unsafe { msg_send![arr, objectAtIndex: i] };
            if app.is_null() {
                continue;
            }
            // SAFETY: app 은 non-null NSRunningApplication.
            let hidden: bool = unsafe { msg_send![app, isHidden] };
            if hidden {
                // SAFETY: app 은 non-null NSRunningApplication.
                let pid: i32 = unsafe { msg_send![app, processIdentifier] };
                if pid > 0 {
                    result.insert(pid);
                }
            }
        }
        result
    }

    /// `bundle_id` 를 가진 실행 중인 앱의 raw pointer 를 반환한다 (autorelease pool).
    ///
    /// # Safety
    /// 메인 스레드. autorelease pool 범위 안에서만 사용.
    unsafe fn app_ptr_for_bundle(bundle_id: &str) -> Option<*mut AnyObject> {
        let ws = NSWorkspace::sharedWorkspace();
        // SAFETY: ws 는 sharedWorkspace(); runningApplications 는 메인 스레드 메서드.
        let arr: *mut AnyObject = unsafe { msg_send![&*ws, runningApplications] };
        if arr.is_null() {
            return None;
        }
        // SAFETY: arr 는 non-null NSArray.
        let count: usize = unsafe { msg_send![arr, count] };
        for i in 0..count {
            // SAFETY: i < count.
            let app: *mut AnyObject = unsafe { msg_send![arr, objectAtIndex: i] };
            if app.is_null() {
                continue;
            }
            // SAFETY: app 은 non-null NSRunningApplication.
            let bid_obj: *mut AnyObject = unsafe { msg_send![app, bundleIdentifier] };
            if bid_obj.is_null() {
                continue;
            }
            // SAFETY: bid_obj 는 autorelease NSString; 런 루프 pool 범위 안.
            let bid = unsafe { &*(bid_obj.cast::<NSString>()) }.to_string();
            if bid == bundle_id {
                return Some(app);
            }
        }
        None
    }

    /// workspace 를 전환한다.
    ///
    /// # Safety
    /// 메인 스레드.
    // switch_to 는 순서가 중요한 OS API 호출 시퀀스로, 의미 있는 분리가 어렵다.
    #[allow(clippy::too_many_lines)]
    unsafe fn switch_to(&mut self, name: &str, skip_activation: bool) -> Result<String, String> {
        let idx = self
            .config
            .workspace
            .items
            .iter()
            .position(|w| w.name == name)
            .ok_or_else(|| {
                let names: Vec<&str> = self
                    .config
                    .workspace
                    .items
                    .iter()
                    .map(|w| w.name.as_str())
                    .collect();
                format!(
                    "알 수 없는 workspace: {:?}; 사용 가능: {}",
                    name,
                    names.join(", ")
                )
            })?;

        // 대상 workspace 의 display.
        let target_display = self.ws_display.get(idx).cloned().unwrap_or_else(|| {
            self.displays
                .iter()
                .find(|d| d.is_main)
                .map(|d| d.uuid.clone())
                .unwrap_or_default()
        });

        tracing::info!(name, skip_activation, display = %target_display, "workspace 전환 시작");

        // 실행 중 앱 맵 최신화.
        // SAFETY: 메인 스레드.
        unsafe { self.refresh_running_apps() };

        let running_bundles: Vec<String> = self.pid_to_bundle.values().cloned().collect();

        let plan = switch::compute_switch_plan(
            idx,
            &self.config.workspace,
            &running_bundles,
            &self.last_focused,
            &target_display,
            &self.ws_display,
            &self.active,
        );

        tracing::debug!(
            unhide = ?plan.unhide,
            hide = ?plan.hide,
            focus = ?plan.focus_bundle,
            "switch plan"
        );

        self.switching = true;
        // hiding 목록을 미리 채워 activate_on_focus_change 에서 무시하도록 함.
        for b in &plan.hide {
            self.hiding.insert(b.clone());
        }

        // 1. unhide target apps.
        for b in &plan.unhide {
            // SAFETY: 메인 스레드, autorelease pool 범위.
            if let Some(app) = unsafe { Self::app_ptr_for_bundle(b) } {
                // SAFETY: app 은 non-null NSRunningApplication; unhide 는 메인 스레드 메서드.
                let _: bool = unsafe { msg_send![app, unhide] };
                tracing::debug!(bundle = b, "unhide");
            }
        }

        // 2. activate focus target (skip_activation=false 이면).
        if !skip_activation
            && let Some(focus_bid) = &plan.focus_bundle
            // SAFETY: 메인 스레드, autorelease pool 범위.
            && let Some(app) = unsafe { Self::app_ptr_for_bundle(focus_bid) }
        {
            // NSApplicationActivateIgnoringOtherApps = 2
            // SAFETY: app 은 non-null NSRunningApplication; activateWithOptions: 메인 스레드.
            let _: bool = unsafe { msg_send![app, activateWithOptions: 2u64] };
            tracing::debug!(bundle = focus_bid, "activate focus target");
        }

        // 3. hide others (frontmost 를 숨긴 뒤에 발생하는 bounce 방지를 위해 activate 뒤에 실행).
        for b in &plan.hide {
            // SAFETY: 메인 스레드.
            if let Some(app) = unsafe { Self::app_ptr_for_bundle(b) } {
                // SAFETY: app 은 non-null NSRunningApplication; hide 는 메인 스레드 메서드.
                let _: bool = unsafe { msg_send![app, hide] };
                tracing::debug!(bundle = b, "hide");
            }
        }

        // active workspace 갱신 (해당 display 만).
        self.active.insert(target_display.clone(), idx);

        // 대상 workspace 의 창을 그 display 로 옮긴다 (고정된 앱은 고정된 display 로).
        let targets = placement::switch_targets(&self.placement_ctx(), idx);
        // SAFETY: 메인 스레드.
        unsafe { self.place_apps(&targets) };

        self.switching = false;
        self.switch_done_at = Some(Instant::now());

        // hiding 목록은 300ms 후 클리어 (delayed hide 완료 대기).
        let _ = DispatchQueue::main().after(
            DispatchTime::try_from(Duration::from_millis(300)).unwrap_or(DispatchTime::FOREVER),
            || {
                // SAFETY: dispatch_after 는 메인 큐에서 실행.
                if let Some(st) = unsafe { get_state() } {
                    st.hiding.clear();
                }
            },
        );

        // open_apps_on_activation: 실행 안 된 target 앱 launch.
        let target = &self.config.workspace.items[idx];
        if target.open_apps_on_activation {
            // SAFETY: 메인 스레드.
            unsafe { self.launch_missing_apps(idx) };
        }

        // center cursor on switch: 전환된 display 의 focus 창 위로 커서 이동.
        if self.config.workspace.center_cursor_on_switch
            && let Some(focus_bid) = &plan.focus_bundle
        {
            let bid_clone = focus_bid.clone();
            let cid = self.cid;
            // 창이 나타날 때까지 짧은 delay 후 cursor 이동.
            let _ = DispatchQueue::main().after(
                DispatchTime::try_from(Duration::from_millis(150)).unwrap_or(DispatchTime::FOREVER),
                move || {
                    // SAFETY: dispatch_after 는 메인 큐에서 실행; get_state 메인 스레드 전용.
                    if let Some(st) = unsafe { get_state() }
                        // SAFETY: 메인 스레드; cid, pid_to_bundle 유효.
                        && let Some(frame) = unsafe {
                            focus::first_window_frame_for_bundle(cid, &st.pid_to_bundle, &bid_clone)
                        }
                    {
                        crate::sys::ax::warp_cursor_to_center(frame);
                    }
                },
            );
        }

        Ok(format!("workspace {name}"))
    }

    /// target workspace 에서 실행 안 된 앱을 launch 한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn launch_missing_apps(&self, target_idx: usize) {
        let Some(target) = self.config.workspace.items.get(target_idx) else {
            return;
        };
        let ws = NSWorkspace::sharedWorkspace();
        for b in &target.apps {
            if self.bundle_to_pid.contains_key(b.as_str()) {
                continue; // 이미 실행 중
            }
            let ns_bid = NSString::from_str(b);
            let url_obj: *mut AnyObject =
                // SAFETY: ws 는 sharedWorkspace(); ns_bid 는 유효한 NSString.
                unsafe { msg_send![&*ws, urlForApplicationWithBundleIdentifier: &*ns_bid] };
            if url_obj.is_null() {
                tracing::warn!(bundle = b, "urlForApplicationWithBundleIdentifier → null");
                continue;
            }
            // SAFETY: url_obj 는 non-null NSURL; openURL: 는 메인 스레드 메서드.
            let _: bool = unsafe { msg_send![&*ws, openURL: url_obj] };
            tracing::info!(bundle = b, "앱 launch");
        }
    }

    /// 방향 focus 를 수행한다.
    ///
    /// 모든 display 의 활성 workspace 앱 + floating 앱을 후보로 삼아
    /// 모니터 경계를 넘는 방향 이동도 지원한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn focus_direction(&mut self, dir: crate::actions::Direction) -> Result<String, String> {
        // SAFETY: 메인 스레드; cid 유효.
        let Some((current_wid, current_frame)) = (unsafe { focus::focused_window(self.cid) })
        else {
            return Err("현재 focused 창 없음".to_owned());
        };
        // SAFETY: 메인 스레드.
        let hidden_pids = unsafe { Self::hidden_pids() };
        // 모든 display 의 활성 workspace 인덱스.
        let active_indices: HashSet<usize> = self.active.values().copied().collect();
        // SAFETY: 메인 스레드; cid, pid_to_bundle 유효.
        let candidates = unsafe {
            focus::collect_candidates(
                self.cid,
                &self.config.workspace,
                &active_indices,
                &self.pid_to_bundle,
                &hidden_pids,
            )
        };
        let Some(target_wid) =
            focus::directional_target(&candidates, current_frame, dir, current_wid)
        else {
            return Err(format!("방향 {dir:?} 에 창 없음"));
        };
        // SAFETY: 메인 스레드.
        unsafe { crate::sys::ax::focus_window(self.cid, target_wid) };
        if self.config.focus.center_cursor
            && let Some(w) = candidates.iter().find(|w| w.wid == target_wid)
        {
            crate::sys::ax::warp_cursor_to_center(w.frame);
        }
        Ok(format!("focus {dir:?} → wid {target_wid}"))
    }

    /// next/prev window 를 focus 한다.
    ///
    /// 현재 focused 창이 속한 display 의 활성 workspace 를 기준으로 순환한다.
    /// 해당 display 를 찾을 수 없으면 모든 활성 workspace 를 합쳐서 순환한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn focus_cycle(&mut self, forward: bool) -> Result<String, String> {
        // SAFETY: 메인 스레드; cid 유효.
        let focused = unsafe { focus::focused_window(self.cid) };
        let current_wid = focused.map_or(0, |(wid, _)| wid);

        // 현재 창이 있는 display 의 활성 workspace 인덱스.
        let current_display_ws_idx: Option<usize> = focused
            .and_then(|(_, frame)| {
                let cx = frame.origin.x + frame.size.width / 2.0;
                let cy = frame.origin.y + frame.size.height / 2.0;
                display::display_for_point(&self.displays, cx, cy)
            })
            .and_then(|d| self.active.get(&d.uuid))
            .copied();

        let active_indices: HashSet<usize> = if let Some(idx) = current_display_ws_idx {
            std::iter::once(idx).collect()
        } else {
            self.active.values().copied().collect()
        };

        // SAFETY: 메인 스레드.
        let hidden_pids = unsafe { Self::hidden_pids() };
        // SAFETY: 메인 스레드; cid, pid_to_bundle 유효.
        let candidates = unsafe {
            focus::collect_candidates(
                self.cid,
                &self.config.workspace,
                &active_indices,
                &self.pid_to_bundle,
                &hidden_pids,
            )
        };

        // 순환 순서: 현재 display 의 active workspace 앱 순서 → floating.
        let ws_apps: Vec<String> = if let Some(idx) = current_display_ws_idx {
            self.config
                .workspace
                .items
                .get(idx)
                .map(|w| w.apps.clone())
                .unwrap_or_default()
        } else {
            active_indices
                .iter()
                .filter_map(|&i| self.config.workspace.items.get(i))
                .flat_map(|ws| ws.apps.iter().cloned())
                .collect()
        };

        let ordered =
            focus::ordered_wids(&candidates, &ws_apps, &self.config.workspace.floating_apps);
        let Some(target_wid) = focus::cycle_target(&ordered, current_wid, forward) else {
            return Err("focus 후보 없음".to_owned());
        };
        // SAFETY: 메인 스레드.
        unsafe { crate::sys::ax::focus_window(self.cid, target_wid) };
        if self.config.focus.center_cursor
            && let Some(w) = candidates.iter().find(|w| w.wid == target_wid)
        {
            crate::sys::ax::warp_cursor_to_center(w.frame);
        }
        let dir = if forward { "next" } else { "prev" };
        Ok(format!("focus {dir} → wid {target_wid}"))
    }

    /// frontmost 앱의 floating 여부를 토글한다.
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn toggle_floating(&self) -> Result<String, String> {
        let ws = NSWorkspace::sharedWorkspace();
        // SAFETY: ws 는 sharedWorkspace(); frontmostApplication 은 메인 스레드 메서드.
        let front_app: *mut AnyObject = unsafe { msg_send![&*ws, frontmostApplication] };
        if front_app.is_null() {
            return Err("frontmost 앱 없음".to_owned());
        }
        // SAFETY: front_app 은 non-null NSRunningApplication.
        let bid_obj: *mut AnyObject = unsafe { msg_send![front_app, bundleIdentifier] };
        if bid_obj.is_null() {
            return Err("frontmost 앱 bundle id 없음".to_owned());
        }
        // SAFETY: autorelease pool 범위.
        let bid = unsafe { &*(bid_obj.cast::<NSString>()) }.to_string();

        let currently_floating = self
            .config
            .workspace
            .floating_apps
            .iter()
            .any(|b| b == &bid);
        let new_floating = !currently_floating;

        changmoon_config::set_floating_app(&self.config_path, &bid, new_floating)
            .map_err(|e| format!("config 쓰기 실패: {e}"))?;

        tracing::info!(
            bundle = bid,
            floating = new_floating,
            "floating 토글 → config 파일 갱신 (watcher 가 reload)"
        );

        Ok(format!(
            "{bid} floating {}",
            if new_floating { "on" } else { "off" }
        ))
    }

    /// switch guard window (전환 완료 후 짧은 시간) 안인지 확인한다.
    fn in_switch_guard(&self) -> bool {
        self.switching
            || self
                .switch_done_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
    }
}

// ── 공개 진입점 ────────────────────────────────────────────────────────────

/// daemon 시작 시 한 번. 실행 중인 앱 목록을 읽고 Accessibility 권한을 확인한다.
pub fn start(config: &Config) {
    let cid = SLSMainConnectionID();
    let config_path = changmoon_config::default_path();
    let state = Box::new(WorkspaceState::new(cid, config.clone(), config_path));
    let ptr = Box::into_raw(state);
    // SAFETY: 메인 스레드. start() 는 한 번만 호출.
    unsafe { G_STATE = ptr };

    // SAFETY: 메인 스레드.
    if let Some(st) = unsafe { get_state() } {
        // SAFETY: 메인 스레드.
        unsafe { st.refresh_running_apps() };
        // SAFETY: 메인 스레드.
        unsafe { st.refresh_displays_and_assign() };
    }

    // Accessibility 권한 확인·요청.
    let trusted = crate::sys::ax::ax_request_trust();
    tracing::info!(trusted, "Accessibility 권한 상태");
    if !trusted {
        tracing::warn!(
            "Accessibility 권한 없음 — AX window raise 비활성. 시스템 환경설정에서 허용 필요."
        );
    }

    // SAFETY: 메인 스레드.
    if let Some(st) = unsafe { get_state() } {
        // SAFETY: 메인 스레드.
        unsafe { st.place_pinned_apps() };
    }
}

/// `focus` 또는 `workspace` 또는 `monitors` 섹션이 바뀐 config 로 reload 됐을 때.
pub fn on_config_changed(config: &Config) {
    // SAFETY: 메인 스레드.
    if let Some(st) = unsafe { get_state() } {
        st.config = config.clone();
        // SAFETY: 메인 스레드.
        unsafe { st.refresh_displays_and_assign() };
        // SAFETY: 메인 스레드.
        unsafe { st.place_pinned_apps() };
        tracing::debug!("workspace config 갱신");
    }
}

/// `NSApplicationDidChangeScreenParametersNotification`.
pub fn on_screen_changed() {
    // SAFETY: 메인 스레드.
    if let Some(st) = unsafe { get_state() } {
        // SAFETY: 메인 스레드.
        unsafe { st.refresh_displays_and_assign() };
        // SAFETY: 메인 스레드.
        unsafe { st.place_pinned_apps() };
        tracing::info!("화면 구성 변경 → 디스플레이·workspace 할당 갱신");
    }
}

/// `NSWorkspaceDidLaunchApplicationNotification`.
pub fn on_app_launched(app: &NSRunningApplication) {
    // SAFETY: 메인 스레드.
    let Some(st) = (unsafe { get_state() }) else {
        return;
    };
    let Some(bid) = app_bundle_id(app) else {
        return;
    };
    // SAFETY: app 은 NSWorkspace 알림에서 받은 유효한 NSRunningApplication.
    let pid: i32 = unsafe { msg_send![app, processIdentifier] };
    if pid > 0 && !bid.is_empty() {
        st.pid_to_bundle.insert(pid, bid.clone());
        st.bundle_to_pid.insert(bid.clone(), pid);
    }
    // 창은 실행 직후에 바로 생기지 않으므로 잠시 뒤 두 번 배치를 시도한다.
    for delay_ms in [500, 1500] {
        let bid = bid.clone();
        let _ = DispatchQueue::main().after(
            DispatchTime::try_from(Duration::from_millis(delay_ms))
                .unwrap_or(DispatchTime::FOREVER),
            move || {
                // SAFETY: dispatch_after 는 메인 큐에서 실행.
                if let Some(st) = unsafe { get_state() }
                    && let Some(uuid) = placement::launch_target(&st.placement_ctx(), &bid)
                {
                    // SAFETY: 메인 스레드.
                    unsafe { st.place_apps(&[(bid, uuid)]) };
                }
            },
        );
    }
}

/// `NSWorkspaceDidTerminateApplicationNotification`.
pub fn on_app_terminated(app: &NSRunningApplication) {
    // SAFETY: 메인 스레드.
    let Some(st) = (unsafe { get_state() }) else {
        return;
    };
    // SAFETY: app 은 NSWorkspace 알림에서 받은 유효한 NSRunningApplication.
    let pid: i32 = unsafe { msg_send![app, processIdentifier] };
    if let Some(bid) = st.pid_to_bundle.remove(&pid) {
        st.bundle_to_pid.remove(&bid);
        // last_focused 에서도 제거.
        for lf_bid in st.last_focused.values_mut() {
            if lf_bid.as_str() == bid.as_str() {
                *lf_bid = String::new();
            }
        }
    }
}

/// `NSWorkspaceDidActivateApplicationNotification`.
pub fn on_app_activated(app: &NSRunningApplication) {
    // SAFETY: 메인 스레드.
    let Some(st) = (unsafe { get_state() }) else {
        return;
    };
    let Some(bid) = app_bundle_id(app) else {
        return;
    };

    // 전환 guard: 우리가 전환 중이거나 전환 직후이면 무시.
    if st.in_switch_guard() {
        return;
    }
    // 우리가 숨기는 앱이면 무시.
    if st.hiding.contains(&bid) {
        return;
    }

    // last_focused 갱신: 모든 display 의 활성 workspace 에 속한 앱이면 기록.
    for &ws_idx in st.active.values() {
        if let Some(ws) = st.config.workspace.items.get(ws_idx)
            && ws.apps.iter().any(|a| a == &bid)
        {
            st.last_focused.insert(ws_idx, bid.clone());
        }
    }

    // activate_on_focus_change.
    if !st.config.workspace.activate_on_focus_change {
        return;
    }

    // 이 앱이 이미 어떤 display 에서라도 활성인 workspace 에 속하면 아무것도 안 한다.
    let in_active = st.active.values().any(|&ws_idx| {
        st.config
            .workspace
            .items
            .get(ws_idx)
            .is_some_and(|ws| ws.apps.iter().any(|a| a == &bid))
    });
    if in_active {
        return;
    }

    // 이 앱이 속한 첫 번째 workspace 로 전환한다 (items 순서).
    let target_name: Option<String> = st
        .config
        .workspace
        .items
        .iter()
        .find(|ws| ws.apps.iter().any(|a| a == &bid))
        .map(|ws| ws.name.clone());

    if let Some(ws_name) = &target_name {
        tracing::info!(
            bundle = bid,
            workspace = ws_name,
            "activate_on_focus_change → workspace 전환"
        );
        // skip_activation=true: 이미 사용자가 선택한 앱을 다시 activate 하지 않음.
        // SAFETY: 메인 스레드.
        if let Err(e) = unsafe { st.switch_to(ws_name, true) } {
            tracing::warn!("activate_on_focus_change 전환 실패: {e}");
        }
    }
}

/// [`crate::actions::dispatch`] 가 부른다.
pub fn perform(action: &Action) -> Result<String, String> {
    // SAFETY: 메인 스레드. dispatch() 는 메인 스레드에서만 호출.
    let Some(st) = (unsafe { get_state() }) else {
        return Err("workspace 관리자 미초기화".to_owned());
    };
    match action {
        Action::ActivateWorkspace(name) => {
            // SAFETY: 메인 스레드.
            unsafe { st.switch_to(name, false) }
        }
        Action::Focus(dir) => {
            // SAFETY: 메인 스레드.
            unsafe { st.focus_direction(*dir) }
        }
        Action::FocusNext => {
            // SAFETY: 메인 스레드.
            unsafe { st.focus_cycle(true) }
        }
        Action::FocusPrev => {
            // SAFETY: 메인 스레드.
            unsafe { st.focus_cycle(false) }
        }
        Action::ToggleFloating => {
            // SAFETY: 메인 스레드.
            unsafe { st.toggle_floating() }
        }
    }
}

/// `changmoon status` 응답. 사람이 읽는 여러 줄 텍스트.
///
/// 디스플레이별로 블록을 출력한다. 각 블록에는 display 이름·uuid,
/// 활성 workspace, 할당된 workspace 목록이 포함된다.
pub fn status() -> String {
    use std::fmt::Write as _;
    // SAFETY: 메인 스레드.
    let Some(st) = (unsafe { get_state() }) else {
        return "workspace 관리자 미초기화\n".to_owned();
    };

    let trusted = crate::sys::ax::ax_is_trusted();
    let mut out = String::new();

    // ── 디스플레이별 블록 ────────────────────────────────────────────────────
    if st.displays.is_empty() {
        out.push_str("디스플레이: (없음)\n");
    } else {
        for d in &st.displays {
            let _ = writeln!(out, "디스플레이: {} ({})", d.name, d.uuid);
            match st.active.get(&d.uuid) {
                Some(&i) => {
                    let ws = &st.config.workspace.items[i];
                    let _ = writeln!(
                        out,
                        "  활성 workspace: {} ({}개 앱)",
                        ws.name,
                        ws.apps.len()
                    );
                    for b in &ws.apps {
                        let running = st.bundle_to_pid.contains_key(b.as_str());
                        let _ = writeln!(
                            out,
                            "    {b} ({})",
                            if running {
                                "실행 중"
                            } else {
                                "실행 안 됨"
                            }
                        );
                    }
                }
                None => {
                    let _ = writeln!(out, "  활성 workspace: -");
                }
            }
            // 이 display 에 할당된 workspace 목록.
            let assigned: Vec<&str> = st
                .ws_display
                .iter()
                .enumerate()
                .filter(|(_, d_uuid)| *d_uuid == &d.uuid)
                .filter_map(|(wi, _)| st.config.workspace.items.get(wi).map(|w| w.name.as_str()))
                .collect();
            let _ = writeln!(
                out,
                "  할당된 workspace: {}",
                if assigned.is_empty() {
                    "-".to_owned()
                } else {
                    assigned.join(", ")
                }
            );
        }
    }

    // ── floating 앱 ──────────────────────────────────────────────────────────
    if st.config.workspace.floating_apps.is_empty() {
        out.push_str("부동(Floating) 앱: 없음\n");
    } else {
        out.push_str("부동(Floating) 앱:\n");
        for b in &st.config.workspace.floating_apps {
            let running = st.bundle_to_pid.contains_key(b.as_str());
            let _ = writeln!(
                out,
                "  {b} ({})",
                if running {
                    "실행 중"
                } else {
                    "실행 안 됨"
                }
            );
        }
    }

    let ax_label = if trusted {
        "허용됨"
    } else {
        "허용 안 됨"
    };
    let _ = writeln!(out, "Accessibility: {ax_label}");

    out
}

// ── 헬퍼 ───────────────────────────────────────────────────────────────────

/// `NSRunningApplication` 에서 bundle id 를 추출한다.
fn app_bundle_id(app: &NSRunningApplication) -> Option<String> {
    // SAFETY: bundleIdentifier 는 autorelease NSString 반환; 런 루프 pool 범위 안.
    let ptr: *mut AnyObject = unsafe { msg_send![app, bundleIdentifier] };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: ptr 는 유효한 NSString.
    let s = unsafe { &*(ptr.cast::<NSString>()) }.to_string();
    if s.is_empty() { None } else { Some(s) }
}
