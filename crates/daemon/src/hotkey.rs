//! Carbon `RegisterEventHotKey` 로 전역 hotkey 를 등록하고 [`crate::actions::dispatch`] 로 넘긴다.

use changmoon_config::Config;

/// daemon 시작 시 한 번. `config` 의 binding 을 등록한다.
pub fn start(config: &Config) {
    let _ = config;
}

/// `focus` 또는 `workspace` 섹션이 바뀐 config 로 reload 됐을 때. 전부 해제 후 다시 등록한다.
pub fn on_config_changed(config: &Config) {
    let _ = config;
}
