//! Carbon `RegisterEventHotKey` 로 전역 hotkey 를 등록하고 [`crate::actions::dispatch`] 로 넘긴다.
//!
//! [`start`] 에서 한 번 event handler 를 설치하고, [`on_config_changed`] 에서는
//! 기존 등록을 모두 해제한 뒤 새 binding 을 다시 등록한다.

use std::ffi::c_void;
use std::sync::Mutex;

/// daemon 시작 시 한 번. `config` 의 binding 을 등록한다.
pub fn start(config: &Config) {
    ensure_handler_installed();
    register_bindings(config);
}

/// `focus` 또는 `workspace` 섹션이 바뀐 config 로 reload 됐을 때.
/// 기존 등록을 전부 해제하고 새 binding 을 등록한다.
pub fn on_config_changed(config: &Config) {
    unregister_all();
    register_bindings(config);
}
