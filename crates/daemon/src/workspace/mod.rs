//! workspace 전환(앱 hide/activate)과 workspace 안 창 focus 이동.
//!
//! 진입점은 모두 메인 스레드에서 호출된다.

use changmoon_config::Config;
use objc2_app_kit::NSRunningApplication;

use crate::actions::Action;

/// daemon 시작 시 한 번. 실행 중인 앱 목록을 읽고 Accessibility 권한을 확인한다.
pub fn start(config: &Config) {
    let _ = config;
}

/// `focus` 또는 `workspace` 섹션이 바뀐 config 로 reload 됐을 때.
pub fn on_config_changed(config: &Config) {
    let _ = config;
}

/// `NSWorkspaceDidLaunchApplicationNotification`.
pub fn on_app_launched(app: &NSRunningApplication) {
    let _ = app;
}

/// `NSWorkspaceDidTerminateApplicationNotification`.
pub fn on_app_terminated(app: &NSRunningApplication) {
    let _ = app;
}

/// `NSWorkspaceDidActivateApplicationNotification`.
pub fn on_app_activated(app: &NSRunningApplication) {
    let _ = app;
}

/// [`crate::actions::dispatch`] 가 부른다.
pub fn perform(action: &Action) -> Result<String, String> {
    Err(format!("{action}: not implemented"))
}

/// `changmoon status` 응답. 사람이 읽는 여러 줄 텍스트.
pub fn status() -> String {
    String::new()
}
