//! changmoon-settings — 설정 GUI 앱.
//!
//! menu bar 에서 열 때만 실행되며, 창을 닫으면 프로세스가 종료된다.
//! 편집한 내용은 config.toml 에 저장하고, daemon 이 파일 변경을 감지해 다시 읽는다.

mod app;
mod env;
mod pages;
mod store;
mod widgets;

use gpui_kit::{App, AppContext, Bounds, QuitMode, TaskExt, WindowBounds, WindowOptions, px, size};

use crate::app::SettingsApp;
use crate::store::Store;

fn main() {
    gpui_kit::application()
        // component 가 그리는 icon 을 bundle 한다. 없으면 icon 이 비어 보인다.
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);

            // 마지막 창을 닫으면 앱을 종료한다 (macOS 기본값 Explicit 을 덮어씀).
            cx.set_quit_mode(QuitMode::LastWindowClosed);

            let store = cx.new(|_| Store::load(changmoon_config::default_path()));
            let bounds = Bounds::centered(None, size(px(960.), px(680.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..WindowOptions::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("changmoon Settings");
                    cx.new(|cx| SettingsApp::new(store, window, cx))
                },
            )
            .detach_and_log_err(cx);
        });
}
