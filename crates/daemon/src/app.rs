//! `NSApplication` 과 그 delegate.
//!
//! [`DaemonDelegate`] 는 메뉴 항목의 action target 이자 `NSApplicationDelegate` 다.
//! config 상태는 `Arc<Mutex<AppState>>` 로 watcher 스레드와 공유한다.

use std::cell::OnceCell;
use std::sync::{Arc, Mutex};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSMenu, NSMenuItem,
    NSRunningApplication, NSStatusItem, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSBundle, NSNotification, NSObject, NSObjectProtocol, NSString, NSURL,
};

use changmoon_config::Config;

use crate::border::tracker;
use crate::sys::skylight::SLSMainConnectionID;

// ── AppState ──────────────────────────────────────────────────────────────────

/// 메인 스레드와 watcher 스레드가 공유하는 config 상태.
pub struct AppState {
    /// 현재 적용 중인 config.
    pub config: Config,
    /// config.toml 경로.
    pub config_path: std::path::PathBuf,
    /// config 파일을 한 번이라도 성공적으로 읽었으면 true.
    /// 파일 삭제 감지 경고에 사용한다.
    pub had_file: bool,
}

impl AppState {
    /// config 를 `path` 에서 읽어 초기 상태를 만든다.
    pub fn load(path: &std::path::Path) -> Self {
        let (config, had_file) = match Config::load_file(path) {
            Ok(Some(loaded)) => {
                for w in &loaded.warnings {
                    tracing::warn!("{w}");
                }
                tracing::info!(path = %path.display(), "config loaded");
                (loaded.config, true)
            }
            Ok(None) => {
                tracing::info!("no config file, using defaults");
                (Config::default(), false)
            }
            Err(e) => {
                tracing::error!("config 로드 오류: {e}; 기본값 사용");
                (Config::default(), false)
            }
        };
        Self {
            config,
            config_path: path.to_owned(),
            had_file,
        }
    }

    /// config 파일을 다시 읽어 적용한다. diff 를 로그로 출력한다.
    pub fn reload(&mut self) {
        match Config::load_file(&self.config_path) {
            Ok(Some(loaded)) => {
                for w in &loaded.warnings {
                    tracing::warn!("{w}");
                }
                let changes = self.config.diff(&loaded.config);
                if changes.is_empty() {
                    tracing::info!("config reloaded: no changes");
                } else {
                    tracing::info!("config reloaded: {} change(s)", changes.len());
                    for c in &changes {
                        tracing::info!("{c}");
                    }
                }
                self.config = loaded.config;
                self.had_file = true;
            }
            Ok(None) => {
                if self.had_file {
                    tracing::warn!("config file removed; keeping current config");
                }
            }
            Err(e) => {
                tracing::error!("config rejected, keeping previous: {e}");
            }
        }
    }
}

/// config 를 다시 읽고 바뀐 섹션을 각 manager 에 반영한다.
///
/// watcher 경로와 menu `Reload Config` 가 모두 이 함수를 쓴다. 메인 스레드에서 호출해야 한다.
pub fn reload_and_apply(state: &Mutex<AppState>) {
    let (old, new) = {
        let mut st = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old = st.config.clone();
        st.reload();
        (old, st.config.clone())
    };
    if new.border != old.border {
        tracker::on_config_changed(&new.border);
    }
    if new.focus != old.focus || new.workspace != old.workspace || new.monitors != old.monitors {
        crate::hotkey::on_config_changed(&new);
        crate::workspace::on_config_changed(&new);
    }
}

/// `NSWorkspace` 알림의 `userInfo[NSWorkspaceApplicationKey]`.
fn notification_app(notification: &NSNotification) -> Option<Retained<NSRunningApplication>> {
    let info = notification.userInfo()?;
    let key = NSString::from_str("NSWorkspaceApplicationKey");
    let obj = info.objectForKey(&key)?;
    obj.downcast::<NSRunningApplication>().ok()
}

// ── DaemonDelegate ────────────────────────────────────────────────────────────

/// [`DaemonDelegate`] 의 ivar.
pub struct DaemonDelegateIvars {
    /// watcher 스레드와 공유하는 config 상태.
    state: Arc<Mutex<AppState>>,
    /// status item (런 루프 시작 후 한 번 설정).
    status_item: OnceCell<Retained<NSStatusItem>>,
}

define_class!(
    // SAFETY:
    // - 슈퍼클래스 NSObject 는 서브클래싱 추가 요구사항이 없다.
    // - DaemonDelegate 는 Drop 을 구현하지 않는다.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ChangmoonDaemonDelegate"]
    #[ivars = DaemonDelegateIvars]
    pub struct DaemonDelegate;

    unsafe impl NSObjectProtocol for DaemonDelegate {}

    impl DaemonDelegate {
        /// config 를 파일에서 다시 읽어 적용한다 (Reload Config 메뉴 액션).
        #[unsafe(method(reloadConfig:))]
        fn menu_reload_config(&self, _sender: *mut AnyObject) {
            reload_and_apply(&self.ivars().state);
        }

        /// config 파일을 기본 에디터로 연다. 없으면 기본값으로 먼저 생성한다.
        #[unsafe(method(openConfig:))]
        fn menu_open_config(&self, _sender: *mut AnyObject) {
            let path = {
                let state = self
                    .ivars()
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.config_path.clone()
            };

            // 파일이 없으면 기본값으로 생성한다 (명시적 사용자 액션이므로 허용).
            if !path.exists() {
                let toml = Config::default().to_toml_string();
                if let Err(e) = std::fs::write(&path, toml) {
                    tracing::error!("config 파일 생성 실패: {e}");
                    return;
                }
            }

            let ns_path = NSString::from_str(path.to_string_lossy().as_ref());
            let url = NSURL::fileURLWithPath(&ns_path);
            NSWorkspace::sharedWorkspace().openURL(&url);
        }

        /// Settings 앱을 연다 (Settings… 메뉴 액션).
        #[unsafe(method(openSettings:))]
        fn menu_open_settings(&self, _sender: *mut AnyObject) {
            open_settings();
        }

        /// 이미 실행 중인 앱을 Finder·Spotlight·Dock·`open` 으로 다시 열면 불린다.
        /// menu bar 앱이라 보여 줄 창이 없으므로 Settings 를 연다.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn application_should_handle_reopen(
            &self,
            _sender: &NSApplication,
            _has_visible_windows: bool,
        ) -> bool {
            open_settings();
            false
        }

        /// 앱을 종료한다 (Quit 메뉴 액션).
        #[unsafe(method(quitApp:))]
        fn menu_quit(&self, _sender: *mut AnyObject) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        /// `NSWorkspace` 앱 활성화 알림 핸들러.
        /// border 의 front-app 변경 fallback 이자 workspace 의 focus 추적 입력.
        #[unsafe(method(workspaceAppActivated:))]
        fn workspace_app_activated(&self, notification: &NSNotification) {
            crate::border::tracker::on_app_activated();
            if let Some(app) = notification_app(notification) {
                crate::workspace::on_app_activated(&app);
            }
        }

        /// `NSWorkspace` 앱 실행 알림 핸들러.
        #[unsafe(method(workspaceAppLaunched:))]
        fn workspace_app_launched(&self, notification: &NSNotification) {
            if let Some(app) = notification_app(notification) {
                crate::workspace::on_app_launched(&app);
            }
        }

        /// `NSWorkspace` 앱 종료 알림 핸들러.
        #[unsafe(method(workspaceAppTerminated:))]
        fn workspace_app_terminated(&self, notification: &NSNotification) {
            if let Some(app) = notification_app(notification) {
                crate::workspace::on_app_terminated(&app);
            }
        }

        /// `NSApplicationDidChangeScreenParametersNotification` 핸들러.
        #[unsafe(method(screenParametersChanged:))]
        fn screen_parameters_changed(&self, _notification: &NSNotification) {
            crate::workspace::on_screen_changed();
        }
    }

    // ── NSApplicationDelegate ────────────────────────────────────────────────

    unsafe impl NSApplicationDelegate for DaemonDelegate {
        /// 앱이 시작되면 status item, FSEvents watcher, `BorderManager` 를 초기화한다.
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn application_did_finish_launching(&self, notification: &NSNotification) {
            let mtm = self.mtm();

            // Status item 과 메뉴를 생성한다.
            let si = crate::status_item::create(mtm, self.as_ref());
            if self.ivars().status_item.set(si).is_err() {
                tracing::warn!("status item 이 이미 초기화되어 있음");
            }
            tracing::info!("status item created");

            // BorderManager 초기화 (메인 스레드, 런 루프 진입 직전).
            let config = {
                let st = self
                    .ivars()
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                st.config.clone()
            };
            {
                // SLSMainConnectionID 는 `safe fn` 으로 선언됨.
                let cid = SLSMainConnectionID();
                let mgr = Box::new(tracker::BorderManager::new(cid, &config.border));
                // into_raw: Box 소유권을 G_MANAGER(global raw ptr)에 위임.
                // 프로세스 종료 시 OS 가 메모리 회수.
                let mgr_ptr = Box::into_raw(mgr);
                // SAFETY: start() 는 메인 스레드에서 호출, G_MANAGER 초기화.
                unsafe { (*mgr_ptr).start() };
            }

            crate::workspace::start(&config);
            crate::hotkey::start(&config);
            crate::ipc::start();

            // 사용자가 앱을 열어 시작했으면 Settings 를 연다.
            // 자동 실행(설치 스크립트, login item)은 `--background` 를 넘겨 건너뛴다.
            if is_default_launch(notification) && !std::env::args().any(|a| a == "--background") {
                open_settings();
            }

            // NSWorkspace 앱 실행·종료·활성화 알림 등록.
            // 주의: `objc2-foundation 0.3.2` 에는 `NSNotificationCenter` feature 가 없어
            // 타입-안전 API 사용 불가 → `msg_send!` 로 raw pointer(`*mut AnyObject`)에
            // 직접 메시지 전송. `addObserver:selector:name:object:` 는 safe 메시지.
            // SAFETY: NSWorkspace, notificationCenter 는 메인 스레드 접근.
            unsafe {
                let ws = NSWorkspace::sharedWorkspace();
                let nc: *mut AnyObject = msg_send![&*ws, notificationCenter];
                if !nc.is_null() {
                    for (name, selector) in [
                        (
                            "NSWorkspaceDidActivateApplicationNotification",
                            sel!(workspaceAppActivated:),
                        ),
                        (
                            "NSWorkspaceDidLaunchApplicationNotification",
                            sel!(workspaceAppLaunched:),
                        ),
                        (
                            "NSWorkspaceDidTerminateApplicationNotification",
                            sel!(workspaceAppTerminated:),
                        ),
                    ] {
                        let name = NSString::from_str(name);
                        let _: () = msg_send![
                            &*nc,
                            addObserver: self.as_ref() as &NSObject,
                            selector: selector,
                            name: &*name,
                            object: std::ptr::null::<AnyObject>()
                        ];
                    }
                }
            }

            // NSApplicationDidChangeScreenParametersNotification → defaultCenter.
            // NSWorkspace.notificationCenter 가 아니라 [NSNotificationCenter defaultCenter] 에
            // 포스팅되므로 별도 등록한다.
            // SAFETY: defaultCenter 는 thread-safe; addObserver:selector:name:object: 는 safe.
            unsafe {
                let dc: *mut AnyObject =
                    msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
                if !dc.is_null() {
                    let name =
                        NSString::from_str("NSApplicationDidChangeScreenParametersNotification");
                    let _: () = msg_send![
                        &*dc,
                        addObserver: self.as_ref() as &NSObject,
                        selector: sel!(screenParametersChanged:),
                        name: &*name,
                        object: std::ptr::null::<AnyObject>()
                    ];
                }
            }

            // 설정 파일 감시 시작.
            let config_path = {
                let st = self
                    .ivars()
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                st.config_path.clone()
            };
            let state_arc = Arc::clone(&self.ivars().state);
            crate::watcher::start(&config_path, state_arc);
        }
    }
);

/// `applicationDidFinishLaunching:` 알림이 사용자의 일반적인 실행인지.
///
/// `NSApplicationLaunchIsDefaultLaunchKey` 는 파일·URL 을 열려고 실행됐거나 상태 복원 같은
/// 비기본 실행이면 false 다. 값이 없으면 기본 실행으로 본다.
fn is_default_launch(notification: &NSNotification) -> bool {
    let Some(info) = notification.userInfo() else {
        return true;
    };
    let key = NSString::from_str("NSApplicationLaunchIsDefaultLaunchKey");
    // SAFETY: userInfo 는 NSDictionary, objectForKey: 는 NSDictionary 메서드.
    let value: *mut AnyObject = unsafe { msg_send![&*info, objectForKey: &*key] };
    if value.is_null() {
        return true;
    }
    // SAFETY: 이 key 의 값은 NSNumber(BOOL) 이고 boolValue 는 NSNumber 메서드.
    unsafe { msg_send![value, boolValue] }
}

/// Settings 앱을 연다.
/// Bundle 에서 실행 중이면 Helpers 경로를, 아니면 형제 바이너리를 사용한다.
fn open_settings() {
    let bundle = NSBundle::mainBundle();
    let bundle_path = bundle.bundlePath().to_string();

    if std::path::Path::new(&bundle_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        // Bundle 실행 — Helpers 경로에서 Settings.app 을 연다. 이미 떠 있으면 앞으로 가져온다.
        let settings_path = format!("{bundle_path}/Contents/Helpers/Changmoon Settings.app");
        let ns_path = NSString::from_str(&settings_path);
        let url = NSURL::fileURLWithPath(&ns_path);
        NSWorkspace::sharedWorkspace().openURL(&url);
        return;
    }
    // Bundle 밖 실행 (cargo run 등) — 형제 바이너리를 spawn 한다.
    match std::env::current_exe() {
        Ok(exe) => {
            let sibling = exe.with_file_name("changmoon-settings");
            if !sibling.exists() {
                tracing::warn!(path = %sibling.display(), "changmoon-settings 를 찾을 수 없음");
            } else if let Err(e) = std::process::Command::new(&sibling).spawn() {
                tracing::warn!(path = %sibling.display(), "changmoon-settings spawn 실패: {e}");
            }
        }
        Err(e) => tracing::warn!("current_exe() 실패: {e}"),
    }
}

impl DaemonDelegate {
    /// 새 delegate 인스턴스를 생성한다.
    pub fn new(mtm: MainThreadMarker, state: Arc<Mutex<AppState>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DaemonDelegateIvars {
            state,
            status_item: OnceCell::new(),
        });
        // SAFETY: NSObject 의 지정 초기화자. init 은 항상 self 를 반환한다.
        unsafe { msg_send![super(this), init] }
    }
}

// ── run_app ───────────────────────────────────────────────────────────────────

/// `NSApplication` 을 초기화하고 메인 런 루프에 진입한다. 이 함수는 반환하지 않는다.
pub fn run_app() -> ! {
    let mtm = MainThreadMarker::new().expect("run_app must be called on the main thread");

    let app = NSApplication::sharedApplication(mtm);
    // Accessory policy: Dock 아이콘 없음, menu bar item 만 표시.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    // Config 디렉토리 준비.
    let config_path = changmoon_config::default_path();
    if let Some(parent) = config_path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        tracing::warn!("config 디렉토리 생성 실패: {e}");
    }

    // 초기 config 로드.
    let state = Arc::new(Mutex::new(AppState::load(&config_path)));

    // Delegate 생성 및 등록.
    let delegate = DaemonDelegate::new(mtm, state);
    // setDelegate 와 ProtocolObject::from_ref 는 모두 safe 함수다.
    // delegate 는 app.run() 이 반환할 때까지 아래 스코프에 살아 있다.
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    // 메인 런 루프 진입. NSApp::terminate 호출 시 프로세스가 종료된다.
    app.run();

    // terminate 는 보통 프로세스를 직접 종료하지만, 혹시 run() 이 반환하면 여기서 종료한다.
    std::process::exit(0)
}

// ── 헬퍼: status item + menu 생성 ────────────────────────────────────────────

/// 메뉴 항목 하나를 만든다.
///
/// `key`가 빈 문자열이면 단축키 없음.
pub(crate) fn make_menu_item(
    mtm: MainThreadMarker,
    title: &str,
    selector: objc2::runtime::Sel,
    key: &str,
    target: &AnyObject,
) -> Retained<NSMenuItem> {
    // SAFETY:
    // - `selector` 는 DaemonDelegate 에 등록된 유효한 selector 다.
    // - `target` 은 해당 selector 에 응답하는 DaemonDelegate 인스턴스다.
    unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(selector),
            &NSString::from_str(key),
        );
        item.setTarget(Some(target));
        item
    }
}

/// `NSStatusBar` 에 등록할 status item 과 메뉴를 생성한다.
///
/// `target` 은 각 메뉴 항목의 action 수신자다 (`DaemonDelegate` 인스턴스).
pub fn create_menu(mtm: MainThreadMarker, target: &AnyObject) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);

    // Reload Config ⌘R
    let reload = make_menu_item(mtm, "Reload Config", sel!(reloadConfig:), "r", target);
    menu.addItem(&reload);

    // Open Config
    let open = make_menu_item(mtm, "Open Config", sel!(openConfig:), "", target);
    menu.addItem(&open);

    // Settings… ⌘,
    let settings = make_menu_item(mtm, "Settings\u{2026}", sel!(openSettings:), ",", target);
    menu.addItem(&settings);

    // — 구분선 —
    menu.addItem(&NSMenuItem::separatorItem(mtm));

    // Quit changmoon ⌘Q
    let quit = make_menu_item(mtm, "Quit changmoon", sel!(quitApp:), "q", target);
    menu.addItem(&quit);

    menu
}
