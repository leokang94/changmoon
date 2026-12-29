//! changmoon-settings — 설정 GUI 앱.
//!
//! menu bar 에서 열 때만 실행되며, 창을 닫으면 프로세스가 종료된다.
//! 실제 설정 UI 는 M3 에서 구현한다.

// gpui_kit::* 는 GPUI 전체를 re-export 한다.
// AppContext·TaskExt 등 필요한 trait 이 모두 여기에 포함된다.
#![allow(clippy::wildcard_imports)]

use gpui_kit::*;

/// 설정 창 뷰. M3 에서 실제 내용으로 교체한다.
struct SettingsView;

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .child("Settings — coming in M3")
    }
}

fn main() {
    gpui_kit::application().run(|cx: &mut App| {
        gpui_kit::init(cx);

        // 마지막 창을 닫으면 앱을 종료한다 (macOS 기본값 Explicit 을 덮어씀).
        cx.set_quit_mode(QuitMode::LastWindowClosed);

        let bounds = Bounds::centered(None, size(px(640.), px(480.)), cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..WindowOptions::default()
            },
            cx,
            |window, cx| {
                window.set_window_title("changmoon Settings");
                cx.new(|_| SettingsView)
            },
        )
        .detach_and_log_err(cx);
    });
}
