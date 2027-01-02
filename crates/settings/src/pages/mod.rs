//! 사이드바 메뉴별 화면.
//!
//! 모든 화면 module 은 같은 모양이다.
//! - `pub struct State`: 화면이 유지해야 하는 UI 상태 (drag 중인 항목, 입력 중인 hotkey 등).
//!   `State::new(store, window, cx)` 로 한 번 만들어 [`crate::app::SettingsApp`] 이 보관한다.
//! - `pub fn page(state: &Entity<State>) -> SettingPage`: 매 render 마다 화면을 만든다.
//!
//! config 는 [`crate::store::Store`] 에만 있고, 화면은 `store.update(cx, |s, cx| s.update(cx, |c| ...))`
//! 로 고친다. 저장·검증·되돌리기는 app 이 한다.

pub mod border;
pub mod hotkeys;
pub mod monitors;
pub mod workspaces;
