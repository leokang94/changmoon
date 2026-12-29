//! `BorderManager`: 창 추적, 이벤트 dispatch, focus 계산, border 창 lifecycle.
//!
//! # 아키텍처
//! - 메인 스레드 전용. `G_MANAGER` static raw pointer 를 통해 C callback 에서 접근.
//! - SkyLight connection notify proc (per-window 이벤트) + global notify proc (세션 이벤트)
//!   + `NSWorkspace` 알림(front-app fallback) 세 경로로 이벤트를 수신.
//! - focus 재계산은 10–50 ms 지연 후 수행 (SkyLight 상태 lag 보정).
//!   generation counter 로 연속 트리거를 하나로 합친다.
//!
//! # macOS 27 이벤트 도착 여부 (2026-12-29 spike 실측)
//!
//! | 이벤트 | 경로 | 도착 | 처리 |
//! |--------|------|------|------|
//! | 804    | conn | ✅   | 창 닫힘 → 추적 해제 |
//! | 806    | conn | ✅   | 이동 → `SLSMoveWindow` |
//! | 807    | conn | ✅   | 크기 변경 → reshape+redraw |
//! | 808    | conn | ✅   | reorder → 10 ms 후 focus 재계산 |
//! | 811    | conn | ✅   | level 변경·신규 창 (로그만) |
//! | 815    | conn | ✅   | unhide → show |
//! | 816    | conn | ✅   | hide → hide |
//! | 1325   | glob | ✅   | space 창 추가 → suitability 확인 후 추적 |
//! | 1326   | glob | ✅   | space 창 제거 → 추적 해제 |
//! | 1401   | glob | ✅   | space 변경 → 20 ms 후 focus 재계산 |
//! | 1508   | glob | ✅   | front app 변경 → 50 ms 후 focus 재계산 |
//! | workspace | NS | ✅  | front app 변경(fallback) → 20 ms 후 |
//!
//! NSApplication 런 루프가 SkyLight 이벤트 포트를 통합하므로 수동 펌핑 불필요.
//! 1508 은 global proc 과 `NSWorkspace` 양쪽으로 모두 도착; 50 ms 지연 + generation
//! coalescing 으로 중복 처리를 제거한다.

#![allow(clippy::doc_markdown)]
#![allow(clippy::cast_sign_loss, clippy::cast_possible_wrap)]
#![allow(clippy::collapsible_if)]

use std::collections::{BTreeSet, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use changmoon_config::{Border, Color};
use dispatch2::{DispatchQueue, DispatchTime};

use crate::border::window::BorderWindow;
use crate::sys::skylight::{
    self as sl, CGWindowID, CgRect, Cid, OwnedCf, ProcessSerialNumber, cf_array_from_sids,
    cf_array_from_wids, is_suitable_window, read_sid_wid, read_wid,
};
use crate::sys::skylight::{
    EV_FRONT_APP_CHANGED, EV_SPACE_WINDOW_CREATED, EV_SPACE_WINDOW_DESTROYED, EV_WINDOW_CLOSED,
    EV_WINDOW_HIDDEN, EV_WINDOW_LEVEL, EV_WINDOW_MOVED, EV_WINDOW_REORDERED, EV_WINDOW_RESIZED,
    EV_WINDOW_SHOWN, EV_WORKSPACE_CHANGED,
};

// ── 전역 상태 ─────────────────────────────────────────────────────────────────

/// `BorderManager` 의 raw pointer. 메인 스레드에서만 접근.
// SAFETY: 오직 메인 스레드에서 접근. NSApplication 런 루프 시작 전 초기화,
// 앱 종료 시 프로세스가 종료되므로 명시적 해제 불필요.
static mut G_MANAGER: *mut BorderManager = std::ptr::null_mut();

/// focus 재계산 세대 번호. `AtomicU64` → 스레드-안전.
static FOCUS_GEN: AtomicU64 = AtomicU64::new(0);

/// `G_MANAGER` 의 가변 참조를 반환한다.
///
/// # Safety
/// 메인 스레드에서만 호출해야 한다.
unsafe fn get_manager() -> Option<&'static mut BorderManager> {
    // SAFETY: 호출자가 메인 스레드를 보장.
    unsafe { G_MANAGER.as_mut() }
}

// ── focus 재계산 스케줄링 ─────────────────────────────────────────────────────

/// `delay_ms` 후 메인 스레드에서 focus 재계산을 한 번 실행한다.
/// 중간에 새 호출이 오면 이전 호출은 무시된다 (generation coalescing).
///
/// `dispatch_after` 를 사용하므로 추가 OS 스레드를 생성하지 않는다.
pub fn schedule_focus_recompute(delay_ms: u64) {
    let generation = FOCUS_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    // DispatchTime::try_from 은 overflow 가 없는 한 항상 Ok 를 반환한다.
    let when =
        DispatchTime::try_from(Duration::from_millis(delay_ms)).unwrap_or(DispatchTime::FOREVER);
    // DispatchQueue::main().after() 는 libdispatch 의 dispatch_after 를 사용.
    // 클로저 내부에서만 get_manager() 를 호출하므로 클로저 자체는 Send.
    let _ = DispatchQueue::main().after(when, move || {
        if FOCUS_GEN.load(Ordering::Relaxed) == generation {
            // SAFETY: dispatch_after 는 메인 큐에서 실행; G_MANAGER 는 메인 스레드 전용.
            if let Some(mgr) = unsafe { get_manager() } {
                mgr.recompute_focus();
            }
        }
    });
}

// ── C callback 등록 / 해제 ───────────────────────────────────────────────────

/// Connection notify proc callback (per-window 이벤트 806/807/808 등).
/// 호출 스레드: 메인 스레드 (`NSApplication` 런 루프 통합).
///
/// # Safety
/// ctx 는 `*mut BorderManager` 로 캐스팅 가능해야 한다.
pub unsafe extern "C-unwind" fn connection_notify_proc(
    event: u32,
    data: *mut c_void,
    len: usize,
    ctx: *mut c_void,
    _cid: Cid,
) {
    // SAFETY: ctx 는 `BorderManager::start()` 에서 설정한 self ptr.
    let mgr = unsafe { &mut *ctx.cast::<BorderManager>() };
    mgr.handle_connection_event(event, data, len);
}

/// Global notify proc callback (세션 전체 이벤트 1325/1326/1401/1508).
/// 호출 스레드: 메인 스레드.
///
/// # Safety
/// ctx 는 `*mut BorderManager`.
pub unsafe extern "C-unwind" fn global_notify_proc(
    event: u32,
    data: *mut c_void,
    len: usize,
    ctx: *mut c_void,
) {
    // SAFETY: ctx 는 `BorderManager::start()` 에서 설정한 self ptr.
    let mgr = unsafe { &mut *ctx.cast::<BorderManager>() };
    mgr.handle_global_event(event, data, len);
}

// ── BorderManager ────────────────────────────────────────────────────────────

/// 창 추적 + border 창 lifecycle 관리.
///
/// 메인 스레드 전용. `start()` 호출 후 SkyLight 이벤트를 받아 처리한다.
#[derive(Debug)]
pub struct BorderManager {
    cid: Cid,
    config: Border,
    /// 자신의 프로세스 ID. border 창을 이벤트에서 걸러내는 데 사용.
    own_pid: i32,
    /// wid → border 창 (enabled 이고 visible 인 창만).
    borders: HashMap<CGWindowID, BorderWindow>,
    /// 현재 추적 중인 모든 창 (`SLSRequestNotificationsForWindows` 등록 목록).
    tracked: BTreeSet<CGWindowID>,
    /// 현재 focused window id (0 = none).
    focused_wid: CGWindowID,
    /// focus 를 잃은 것처럼 보일 때 재확인 중인지 (깜빡임 방지).
    confirming_no_focus: bool,
}

impl BorderManager {
    /// 새 `BorderManager` 를 만든다. 아직 이벤트 등록을 하지 않는다.
    pub fn new(cid: Cid, config: &Border) -> Self {
        // macOS pid_t 는 i32; std::process::id() 반환값(u32)은 i32 범위를 초과하지 않는다.
        #[allow(clippy::cast_possible_truncation)]
        let own_pid = std::process::id() as i32;
        Self {
            cid,
            config: config.clone(),
            own_pid,
            borders: HashMap::new(),
            tracked: BTreeSet::new(),
            focused_wid: 0,
            confirming_no_focus: false,
        }
    }

    /// 창 열거 + 이벤트 등록을 수행한다. `applicationDidFinishLaunching` 에서 호출.
    ///
    /// **이벤트 등록은 `enabled` 여부에 관계없이 항상 수행한다.** 나중에
    /// `apply_config(enabled=true)` 가 호출될 때 이미 등록되어 있어야 이벤트를 받는다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn start(&mut self) {
        tracing::info!("BorderManager 시작 (cid={})", self.cid);

        // 전역 포인터 설정 (C callback 에서 접근).
        // SAFETY: 메인 스레드. start() 는 프로세스 수명 동안 한 번만 호출.
        unsafe { G_MANAGER = std::ptr::from_mut(self) };

        // 이벤트 등록 — enabled 여부에 관계없이 항상 수행.
        let ctx = std::ptr::from_mut(self).cast::<c_void>();

        // Per-window 이벤트 (SLSRequestNotificationsForWindows 로 추적 중인 창만).
        for &ev in &[
            EV_WINDOW_CLOSED,
            EV_WINDOW_MOVED,
            EV_WINDOW_RESIZED,
            EV_WINDOW_REORDERED,
            EV_WINDOW_LEVEL,
            EV_WINDOW_SHOWN,
            EV_WINDOW_HIDDEN,
        ] {
            // SAFETY: cid 는 SLSMainConnectionID(); ctx 는 self 포인터로 평생 유효.
            let err = unsafe {
                sl::SLSRegisterConnectionNotifyProc(self.cid, connection_notify_proc, ev, ctx)
            };
            tracing::debug!(ev, err, "SLSRegisterConnectionNotifyProc");
        }

        // 세션 전체 이벤트 (space 변경, front app 변경).
        for &ev in &[
            EV_SPACE_WINDOW_CREATED,
            EV_SPACE_WINDOW_DESTROYED,
            EV_WORKSPACE_CHANGED,
            EV_FRONT_APP_CHANGED,
        ] {
            // SAFETY: global proc 등록. ctx 는 self 포인터로 평생 유효.
            let err = unsafe { sl::SLSRegisterNotifyProc(global_notify_proc, ev, ctx) };
            tracing::debug!(ev, err, "SLSRegisterNotifyProc");
        }

        if !self.config.enabled {
            tracing::info!("border 비활성화 상태로 시작 (이벤트 등록은 완료)");
            return;
        }

        // SAFETY: 메인 스레드, cid 유효.
        unsafe { self.enumerate_initial_windows() };

        schedule_focus_recompute(100);
    }

    /// config 가 바뀌었을 때 호출. enabled 토글·color·width 변경 처리.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn apply_config(&mut self, new_config: &Border) {
        let old = self.config.clone();
        self.config = new_config.clone();

        if old.enabled && !new_config.enabled {
            // border 비활성화: 모든 border 창 해제. 이벤트 등록은 유지한다.
            tracing::info!("border 비활성화");
            self.clear_borders();
            return;
        }

        if !old.enabled && new_config.enabled {
            // border 활성화: 처음 시작 시와 같이 초기화.
            tracing::info!("border 활성화");
            self.clear_borders();
            // SAFETY: 메인 스레드, cid 유효.
            unsafe { self.enumerate_initial_windows() };
            schedule_focus_recompute(50);
            return;
        }

        if !new_config.enabled {
            return;
        }

        // color / style / width 변경 → 모든 border 재생성.
        if old.active_color != new_config.active_color
            || old.inactive_color != new_config.inactive_color
            || old.style != new_config.style
            || (old.width - new_config.width).abs() > f64::EPSILON
        {
            self.clear_borders();
            if self.config.inactive_color.a != 0 {
                let tracked: Vec<_> = self.tracked.iter().copied().collect();
                for wid in tracked {
                    self.ensure_border(wid, self.config.inactive_color);
                }
            }
            schedule_focus_recompute(50);
        }
    }

    /// 모든 border 창을 해제하고 focus 상태를 초기화한다.
    ///
    /// `focused_wid` 를 남겨 두면 다음 재계산이 "focus 변경 없음" 으로 끝나 border 가 다시 생기지 않는다.
    fn clear_borders(&mut self) {
        self.borders.clear();
        self.focused_wid = 0;
        self.confirming_no_focus = false;
    }

    // ── 이벤트 핸들러 ─────────────────────────────────────────────────────────

    /// Connection notify proc 에서 호출 (per-window 이벤트).
    fn handle_connection_event(&mut self, event: u32, data: *mut c_void, len: usize) {
        // SAFETY: data/len 은 SkyLight 가 제공; 최소 크기 확인은 read_wid 에서.
        let wid_opt = unsafe { read_wid(data, len) };
        tracing::debug!(event, wid = wid_opt, "connection event");

        let Some(wid) = wid_opt else {
            tracing::debug!(event, "payload 없음; 무시");
            return;
        };

        // 자신의 border 창 이벤트는 무시.
        if self.is_own_window(wid) {
            return;
        }

        match event {
            EV_WINDOW_CLOSED => self.on_window_closed(wid),
            EV_WINDOW_MOVED => self.on_window_moved(wid),
            EV_WINDOW_RESIZED => self.on_window_resized(wid),
            EV_WINDOW_REORDERED => {
                tracing::debug!(wid, "reorder → 10ms 후 focus 재계산");
                schedule_focus_recompute(10);
            }
            EV_WINDOW_LEVEL => {
                tracing::debug!(wid, "level 변경");
                // level 변경 시 border 가 있으면 같이 갱신.
                if let Some(border) = self.borders.get_mut(&wid) {
                    let mut lvl: i32 = 0;
                    // SAFETY: cid, wid 유효.
                    unsafe { sl::SLSGetWindowLevel(self.cid, wid, &raw mut lvl) };
                    // SAFETY: 메인 스레드.
                    unsafe { border.show(wid, lvl) };
                }
            }
            EV_WINDOW_SHOWN => self.on_window_shown(wid),
            EV_WINDOW_HIDDEN => self.on_window_hidden(wid),
            _ => tracing::debug!(event, wid, "알 수 없는 connection 이벤트"),
        }
    }

    /// Global notify proc 에서 호출 (세션 전체 이벤트).
    fn handle_global_event(&mut self, event: u32, data: *mut c_void, len: usize) {
        tracing::debug!(event, "global event");
        match event {
            EV_SPACE_WINDOW_CREATED => {
                // SAFETY: data/len 은 SkyLight 가 제공.
                if let Some((_sid, wid)) = unsafe { read_sid_wid(data, len) } {
                    tracing::debug!(wid, "space window created");
                    // 자신의 창이 아니고 suitability 를 통과한 창만 추적.
                    // 메뉴·툴팁·팝오버 등 불필요한 창을 여기서 걸러낸다.
                    if !self.is_own_window(wid) && self.is_suitable_wid(wid) {
                        self.add_to_tracked(wid);
                        // SAFETY: 메인 스레드, cid 유효.
                        unsafe { self.send_notification_list() };
                    }
                }
            }
            EV_SPACE_WINDOW_DESTROYED => {
                // SAFETY: data/len 은 SkyLight 가 제공.
                if let Some((_sid, wid)) = unsafe { read_sid_wid(data, len) } {
                    tracing::debug!(wid, "space window destroyed");
                    // 추적 목록에 있던 창만 목록을 갱신 (불필요한 SkyLight 호출 최소화).
                    let was_tracked = self.tracked.contains(&wid);
                    self.remove_from_tracked(wid);
                    if was_tracked {
                        // SAFETY: 메인 스레드, cid 유효.
                        unsafe { self.send_notification_list() };
                    }
                }
            }
            EV_WORKSPACE_CHANGED => {
                tracing::debug!("workspace changed → 20ms 후 focus 재계산");
                schedule_focus_recompute(20);
            }
            EV_FRONT_APP_CHANGED => {
                tracing::debug!("front app changed (1508) → 50ms 후 focus 재계산");
                schedule_focus_recompute(50);
            }
            _ => tracing::debug!(event, "알 수 없는 global 이벤트"),
        }
    }

    // ── 개별 이벤트 처리 ─────────────────────────────────────────────────────

    fn on_window_closed(&mut self, wid: CGWindowID) {
        tracing::debug!(wid, "창 닫힘");
        self.borders.remove(&wid);
        self.remove_from_tracked(wid);
        // SAFETY: 메인 스레드.
        unsafe { self.send_notification_list() };
        if self.focused_wid == wid {
            self.focused_wid = 0;
        }
    }

    fn on_window_moved(&mut self, wid: CGWindowID) {
        // 이동 시 border 창도 같이 이동 (redraw 없음). yabai v5 806 패턴.
        if let Some(border) = self.borders.get_mut(&wid) {
            let mut frame = CgRect::NULL;
            // SAFETY: cid, wid 유효.
            unsafe { sl::SLSGetWindowBounds(self.cid, wid, &raw mut frame) };
            tracing::debug!(wid, x = frame.origin.x, y = frame.origin.y, "창 이동");
            // SAFETY: 메인 스레드.
            unsafe { border.update_position(frame) };
        }
    }

    fn on_window_resized(&mut self, wid: CGWindowID) {
        // 크기 변경 시 border 창 shape + redraw.
        if let Some(border) = self.borders.get_mut(&wid) {
            let mut frame = CgRect::NULL;
            // SAFETY: cid, wid 유효.
            unsafe { sl::SLSGetWindowBounds(self.cid, wid, &raw mut frame) };
            tracing::debug!(
                wid,
                w = frame.size.width,
                h = frame.size.height,
                "창 크기 변경"
            );
            // SAFETY: 메인 스레드.
            unsafe { border.reshape_and_redraw_for_target(frame) };
        }
    }

    fn on_window_shown(&mut self, wid: CGWindowID) {
        // unhide → border 도 표시.
        if let Some(border) = self.borders.get_mut(&wid) {
            let mut lvl: i32 = 0;
            // SAFETY: cid, wid 유효.
            unsafe { sl::SLSGetWindowLevel(self.cid, wid, &raw mut lvl) };
            tracing::debug!(wid, "창 unhide → border show");
            // SAFETY: 메인 스레드.
            unsafe { border.show(wid, lvl) };
        }
    }

    fn on_window_hidden(&mut self, wid: CGWindowID) {
        // hide → border 도 숨김.
        if let Some(border) = self.borders.get_mut(&wid) {
            tracing::debug!(wid, "창 hide → border hide");
            // SAFETY: 메인 스레드.
            unsafe { border.hide() };
        }
        if self.focused_wid == wid {
            // 숨겨진 창은 더 이상 focused 가 아님.
            schedule_focus_recompute(10);
        }
    }

    // ── Focus 계산 ────────────────────────────────────────────────────────────

    /// front process → connection → active space → 첫 suitable 창 순으로 focused wid 를 계산.
    ///
    /// JankyBorders 동작 설명(prose) 기반, AX 불필요 경로.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다. (내부 unsafe 는 명시적으로 표기)
    pub fn recompute_focus(&mut self) {
        if !self.config.enabled {
            return;
        }

        // 1. Front process PSN.
        let mut psn = ProcessSerialNumber(0, 0);
        // SAFETY: psn 은 출력 포인터.
        let err = unsafe { sl::_SLPSGetFrontProcess(&raw mut psn) };
        if err != 0 {
            tracing::debug!(err, "front process 조회 실패");
            return;
        }

        // 2. PSN → connection id.
        let mut owner_cid: Cid = 0;
        // SAFETY: cid, psn, owner_cid 모두 유효.
        let err =
            unsafe { sl::SLSGetConnectionIDForPSN(self.cid, &raw const psn, &raw mut owner_cid) };
        if err != 0 || owner_cid == 0 {
            tracing::debug!(err, "front process connection 조회 실패");
            return;
        }

        // 자신의 connection 이면 무시 (menu 클릭 등).
        if owner_cid == self.cid {
            return;
        }

        // 3. Active space sid.
        // SAFETY: cid 유효.
        let Some(sid) = (unsafe { sl::active_space_sid(self.cid) }) else {
            tracing::debug!("active space 조회 실패");
            return;
        };

        // 4. 그 connection 의 active space 창 목록.
        // SAFETY: cf_array_from_sids, SLSCopyWindowsWithOptionsAndTags 는 thread-safe.
        let spaces_arr = unsafe { OwnedCf::new(cf_array_from_sids(&[sid])) };
        let Some(spaces_owned) = spaces_arr else {
            return;
        };

        let mut set_tags: u64 = 0;
        let mut clear_tags: u64 = 0;
        // SAFETY: cid, owner_cid, spaces_owned 유효.
        let wids_ref = unsafe {
            sl::SLSCopyWindowsWithOptionsAndTags(
                self.cid,
                owner_cid as u32,
                spaces_owned.as_ptr(),
                0,
                &raw mut set_tags,
                &raw mut clear_tags,
            )
        };
        // SAFETY: wids_ref 는 SLSCopyWindowsWithOptionsAndTags 의 +1 ref 반환값.
        let Some(wids_owned) = (unsafe { OwnedCf::new(wids_ref) }) else {
            tracing::debug!("SLSCopyWindowsWithOptionsAndTags → null");
            return;
        };

        // wids 의 개수 확인.
        // SAFETY: wids_owned 는 유효한 CFArray.
        let count = unsafe { sl::CFArrayGetCount(wids_owned.as_ptr()) };
        if count == 0 {
            tracing::debug!("front app 창 없음");
            return;
        }

        // 5. query iterator 로 suitable window 찾기.
        // SAFETY: cid, wids_owned 유효.
        let query = unsafe { sl::SLSWindowQueryWindows(self.cid, wids_owned.as_ptr(), 0) };
        // SAFETY: query 는 SLSWindowQueryWindows 의 +1 ref 반환값.
        let Some(_query_owned) = (unsafe { OwnedCf::new(query) }) else {
            return;
        };
        // SAFETY: query 유효; SLSWindowQueryResultCopyWindows 는 +1 ref 반환.
        let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
        // SAFETY: it 는 +1 ref iterator.
        let Some(_it_owned) = (unsafe { OwnedCf::new(it) }) else {
            return;
        };

        let mut new_focused: CGWindowID = 0;
        // SAFETY: it 는 유효한 iterator.
        while unsafe { sl::SLSWindowIteratorAdvance(it) } {
            // SAFETY: it 는 Advance 를 성공적으로 호출한 유효한 iterator.
            let wid = unsafe { sl::SLSWindowIteratorGetWindowID(it) };
            // suitable 여부 확인.
            // SAFETY: it 는 Advance 가 true 를 반환했으므로 유효.
            if unsafe { is_suitable_window(it) } {
                // 추가 확인: ordered in.
                let mut ordered: u8 = 0;
                // SAFETY: cid, wid 유효.
                unsafe { sl::SLSWindowIsOrderedIn(self.cid, wid, &raw mut ordered) };
                if ordered != 0 {
                    new_focused = wid;
                    break;
                }
            }
        }

        if new_focused == 0 {
            if self.focused_wid == 0 {
                return;
            }
            // 앱 전환·창 애니메이션 중에는 front app 의 창 목록이 잠깐 비어 보인다.
            // 바로 지우면 border 가 깜빡이므로 한 번 더 확인한 뒤에만 focus 를 해제한다.
            if !self.confirming_no_focus {
                tracing::debug!("suitable focused window 없음 → 150ms 후 재확인");
                self.confirming_no_focus = true;
                schedule_focus_recompute(150);
                return;
            }
            self.confirming_no_focus = false;
            tracing::debug!("suitable focused window 없음 (확정)");
            if self.config.inactive_color.a == 0 {
                // 단일 border 모드: focused border 를 없앤다.
                self.borders.clear();
            } else if let Some(border) = self.borders.get_mut(&self.focused_wid) {
                // 다중 border 모드: 이전 focused 창은 inactive 색으로 남긴다.
                // SAFETY: 메인 스레드.
                unsafe { border.set_color_and_redraw(self.config.inactive_color) };
            }
            self.focused_wid = 0;
            return;
        }
        self.confirming_no_focus = false;

        if new_focused == self.focused_wid {
            tracing::debug!(new_focused, "focus 변경 없음");
            return;
        }

        tracing::info!(old = self.focused_wid, new = new_focused, "focus 변경");

        self.update_focus(new_focused);
    }

    /// focused wid 를 갱신하고 border 를 업데이트한다.
    fn update_focus(&mut self, new_focused: CGWindowID) {
        let old_focused = self.focused_wid;
        self.focused_wid = new_focused;

        if self.config.inactive_color.a == 0 {
            // ── 단일 border 모드 ─────────────────────────────────────────────
            // 기존 border 를 retarget 해 재활용 (destroy+create 없이 이동).
            if old_focused != 0 && old_focused != new_focused {
                if let Some(mut border) = self.borders.remove(&old_focused) {
                    let mut frame = CgRect::NULL;
                    let mut lvl: i32 = 0;
                    // SAFETY: cid, new_focused 유효.
                    unsafe { sl::SLSGetWindowBounds(self.cid, new_focused, &raw mut frame) };
                    // SAFETY: cid, new_focused 유효.
                    unsafe { sl::SLSGetWindowLevel(self.cid, new_focused, &raw mut lvl) };
                    // SAFETY: 메인 스레드.
                    unsafe { border.retarget(new_focused, frame, lvl, self.config.active_color) };
                    self.borders.insert(new_focused, border);
                    return;
                }
            }
            self.ensure_border(new_focused, self.config.active_color);
        } else {
            // ── 다중 border 모드 ─────────────────────────────────────────────
            // 이전 focused → inactive color.
            if old_focused != 0 && old_focused != new_focused {
                if let Some(border) = self.borders.get_mut(&old_focused) {
                    // SAFETY: 메인 스레드.
                    unsafe { border.set_color_and_redraw(self.config.inactive_color) };
                }
            }
            // 새 focused → active color.
            if let Some(border) = self.borders.get_mut(&new_focused) {
                // SAFETY: 메인 스레드.
                unsafe { border.set_color_and_redraw(self.config.active_color) };
            } else {
                self.ensure_border(new_focused, self.config.active_color);
            }
        }
    }

    /// `wid` 에 대한 border 가 없으면 만든다.
    fn ensure_border(&mut self, wid: CGWindowID, color: Color) {
        if self.borders.contains_key(&wid) {
            return;
        }

        // target frame 조회.
        let mut frame = CgRect::NULL;
        // SAFETY: cid, wid 유효.
        unsafe { sl::SLSGetWindowBounds(self.cid, wid, &raw mut frame) };

        // target level 조회.
        let mut lvl: i32 = 0;
        // SAFETY: cid, wid 유효.
        unsafe { sl::SLSGetWindowLevel(self.cid, wid, &raw mut lvl) };

        // SAFETY: 메인 스레드, cid 유효.
        let Some(mut border) =
            (unsafe { BorderWindow::new(self.cid, wid, frame, lvl, self.config.width, color) })
        else {
            tracing::warn!(wid, "border 창 생성 실패");
            return;
        };

        // 화면에 표시.
        // SAFETY: 메인 스레드.
        unsafe { border.show(wid, lvl) };

        self.borders.insert(wid, border);
        tracing::debug!(wid, "border 등록");
    }

    // ── 추적 목록 관리 ────────────────────────────────────────────────────────

    /// wid 를 추적 목록에 추가한다.
    fn add_to_tracked(&mut self, wid: CGWindowID) {
        self.tracked.insert(wid);
        // 비활성 색 모드: 추적 창에 inactive border 생성.
        if self.config.enabled && self.config.inactive_color.a != 0 {
            let color = if wid == self.focused_wid {
                self.config.active_color
            } else {
                self.config.inactive_color
            };
            self.ensure_border(wid, color);
        }
    }

    /// wid 를 추적 목록에서 제거하고 border 를 없앤다.
    fn remove_from_tracked(&mut self, wid: CGWindowID) {
        self.tracked.remove(&wid);
        self.borders.remove(&wid);
        if self.focused_wid == wid {
            self.focused_wid = 0;
        }
    }

    /// 현재 추적 목록을 `SLSRequestNotificationsForWindows` 에 재등록한다.
    ///
    /// 목록 한도: 1024.
    ///
    /// # Safety
    /// 메인 스레드. cid 유효.
    unsafe fn send_notification_list(&self) {
        let wids: Vec<u32> = self.tracked.iter().take(1024).copied().collect();
        if wids.is_empty() {
            return;
        }
        // SAFETY: cid 유효, wids 는 valid 슬라이스.
        let err = unsafe {
            sl::SLSRequestNotificationsForWindows(
                self.cid,
                wids.as_ptr(),
                i32::try_from(wids.len()).unwrap_or(1024),
            )
        };
        tracing::debug!(count = wids.len(), err, "notification list 갱신");
    }

    // ── 초기 창 열거 ──────────────────────────────────────────────────────────

    /// 모든 디스플레이의 visible space 에서 suitable window 를 열거한다.
    ///
    /// # Safety
    /// 메인 스레드. cid 유효.
    unsafe fn enumerate_initial_windows(&mut self) {
        tracing::debug!("초기 창 열거 시작");

        // SLSCopyManagedDisplays 로 display UUID 목록을 얻는다.
        // 각 display 의 current space 를 가져온다.
        let mut all_sids: Vec<u64> = Vec::new();
        // SAFETY: cid 유효.
        let displays = unsafe { sl::SLSCopyManagedDisplays(self.cid) };
        if displays.is_null() {
            // fallback: active space 하나만.
            // SAFETY: cid 유효.
            if let Some(sid) = unsafe { sl::active_space_sid(self.cid) } {
                all_sids.push(sid);
            }
        } else {
            // SAFETY: displays 는 +1 ref CFArray.
            let _displays_owned = unsafe { OwnedCf::new(displays) }.unwrap();
            // SAFETY: displays 는 +1 ref CFArray; wids 는 유효한 슬라이스.
            let n = unsafe { sl::CFArrayGetCount(displays) };
            for i in 0..n {
                // SAFETY: index i 는 범위 안.
                let uuid_ptr: sl::CFStringRef =
                    unsafe { sl::CFArrayGetValueAtIndex(displays, i) }.cast_mut();
                if uuid_ptr.is_null() {
                    continue;
                }
                // SAFETY: cid, uuid_ptr 유효.
                let sid = unsafe { sl::SLSManagedDisplayGetCurrentSpace(self.cid, uuid_ptr) };
                if sid != 0 {
                    all_sids.push(sid);
                }
            }
        }

        if all_sids.is_empty() {
            tracing::warn!("active space 없음");
            return;
        }

        // 각 space 의 창을 열거해 suitable 한 것을 tracked 에 추가.
        // SAFETY: cf_array_from_sids, SLSCopyWindowsWithOptionsAndTags 는 thread-safe.
        let spaces_arr = unsafe { OwnedCf::new(cf_array_from_sids(&all_sids)) };
        let Some(spaces_owned) = spaces_arr else {
            return;
        };

        let mut set_tags: u64 = 0;
        let mut clear_tags: u64 = 0;
        // owner=0: 모든 앱의 창.
        // SAFETY: cid, spaces_owned 유효; set_tags/clear_tags 는 출력 버퍼.
        let wids_ref = unsafe {
            sl::SLSCopyWindowsWithOptionsAndTags(
                self.cid,
                0,
                spaces_owned.as_ptr(),
                0,
                &raw mut set_tags,
                &raw mut clear_tags,
            )
        };
        // SAFETY: wids_ref 는 SLSCopyWindowsWithOptionsAndTags 의 +1 ref 반환값.
        let Some(wids_owned) = (unsafe { OwnedCf::new(wids_ref) }) else {
            tracing::debug!("enumerate: SLSCopyWindowsWithOptionsAndTags → null");
            return;
        };

        // SAFETY: wids_owned 는 유효한 CFArray.
        let count = unsafe { sl::CFArrayGetCount(wids_owned.as_ptr()) };
        tracing::debug!(count, "창 목록 획득");
        if count == 0 {
            return;
        }

        // SAFETY: cid, wids_owned 유효.
        let query = unsafe { sl::SLSWindowQueryWindows(self.cid, wids_owned.as_ptr(), 0) };
        // SAFETY: query 는 +1 ref 반환값.
        let Some(_query_owned) = (unsafe { OwnedCf::new(query) }) else {
            return;
        };
        // SAFETY: query 유효.
        let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
        // SAFETY: it 는 +1 ref iterator.
        let Some(_it_owned) = (unsafe { OwnedCf::new(it) }) else {
            return;
        };

        let mut found = 0usize;
        // SAFETY: it 는 유효한 iterator.
        while unsafe { sl::SLSWindowIteratorAdvance(it) } {
            // SAFETY: it 는 유효한 iterator.
            let wid = unsafe { sl::SLSWindowIteratorGetWindowID(it) };
            // 자신의 창 제외.
            if self.is_own_window(wid) {
                continue;
            }
            // SAFETY: it 는 Advance 가 true 를 반환했으므로 유효.
            if unsafe { is_suitable_window(it) } {
                self.tracked.insert(wid);
                found += 1;
                if found >= 1024 {
                    break;
                }
            }
        }

        tracing::info!(found, "초기 창 열거 완료");
        // SAFETY: 메인 스레드.
        unsafe { self.send_notification_list() };

        // 비활성 색 모드: 모든 추적 창에 inactive border 생성.
        if self.config.inactive_color.a != 0 {
            let tracked: Vec<_> = self.tracked.iter().copied().collect();
            for wid in tracked {
                self.ensure_border(wid, self.config.inactive_color);
            }
        }
    }

    // ── 헬퍼 ─────────────────────────────────────────────────────────────────

    /// wid 가 자신(changmoond)의 창인지 PID 로 확인한다.
    fn is_own_window(&self, wid: CGWindowID) -> bool {
        let mut owner_cid: Cid = 0;
        // SAFETY: cid, wid 는 유효한 SkyLight 객체.
        let err = unsafe { sl::SLSGetWindowOwner(self.cid, wid, &raw mut owner_cid) };
        if err != 0 {
            return false;
        }
        let mut pid: i32 = 0;
        // SAFETY: owner_cid 는 SLSGetWindowOwner 가 반환한 유효한 connection id.
        let err = unsafe { sl::SLSConnectionGetPID(owner_cid, &raw mut pid) };
        if err != 0 {
            return false;
        }
        pid == self.own_pid
    }

    /// wid 가 border 대상으로 적합한지 단일 창 query 로 확인한다.
    ///
    /// 1325 이벤트에서 메뉴·툴팁·팝오버 등 불필요한 창을 추적 목록에서 미리 걸러낸다.
    fn is_suitable_wid(&self, wid: CGWindowID) -> bool {
        // SAFETY: cf_array_from_wids 는 thread-safe.
        let Some(wids_arr) = (unsafe { OwnedCf::new(cf_array_from_wids(&[wid])) }) else {
            return false;
        };
        // SAFETY: cid, wids_arr 유효.
        let query = unsafe { sl::SLSWindowQueryWindows(self.cid, wids_arr.as_ptr(), 0) };
        // SAFETY: query 는 +1 ref 반환값.
        let Some(_q) = (unsafe { OwnedCf::new(query) }) else {
            return false;
        };
        // SAFETY: query 유효.
        let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
        // SAFETY: it 는 +1 ref iterator.
        let Some(_it) = (unsafe { OwnedCf::new(it) }) else {
            return false;
        };
        // SAFETY: it 유효.
        if !unsafe { sl::SLSWindowIteratorAdvance(it) } {
            return false;
        }
        // SAFETY: Advance 가 true 를 반환했으므로 iterator 가 유효한 창을 가리킴.
        unsafe { is_suitable_window(it) }
    }
}

// ── 공개 진입점 ───────────────────────────────────────────────────────────────

/// config 가 변경되었을 때 메인 스레드에서 BorderManager 에 알린다.
///
/// watcher 스레드 → main queue dispatch 로부터 호출.
pub fn on_config_changed(new_config: &Border) {
    // SAFETY: 메인 스레드에서 호출됨 (dispatch_queue_main 으로 dispatch 된 후).
    if let Some(mgr) = unsafe { get_manager() } {
        // SAFETY: 메인 스레드.
        unsafe { mgr.apply_config(new_config) };
    }
}

/// NSWorkspace 앱 활성화 알림에서 호출. front-app 변경 fallback.
pub fn on_app_activated() {
    tracing::debug!("NSWorkspace activation → 20ms 후 focus 재계산");
    schedule_focus_recompute(20);
}
