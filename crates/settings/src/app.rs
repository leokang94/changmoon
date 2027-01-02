//! 설정 창: 왼쪽 사이드바의 메뉴별 화면 + 아래쪽 저장 막대.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::setting::Settings;
use gpui_kit::component::{ActiveTheme, Disableable};
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};

use crate::pages::{border, hotkeys, monitors, workspaces};
use crate::store::Store;

pub struct SettingsApp {
    store: Entity<Store>,
    border: Entity<border::State>,
    workspaces: Entity<workspaces::State>,
    monitors: Entity<monitors::State>,
    hotkeys: Entity<hotkeys::State>,
}

impl SettingsApp {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            border: cx.new(|cx| border::State::new(store.clone(), window, cx)),
            workspaces: cx.new(|cx| workspaces::State::new(store.clone(), window, cx)),
            monitors: cx.new(|cx| monitors::State::new(store.clone(), window, cx)),
            hotkeys: cx.new(|cx| hotkeys::State::new(store.clone(), window, cx)),
            store,
        }
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let theme = cx.theme();
        let status: String = if let Some(e) = store.load_error() {
            format!("config 를 읽지 못해 저장할 수 없습니다 — {e}")
        } else if let Some(e) = store.save_error() {
            format!("저장 실패 — {e}")
        } else if let Some(issue) = store.issues().first() {
            let more = store.issues().len() - 1;
            if more > 0 {
                format!("{issue} (외 {more}건)")
            } else {
                issue.to_string()
            }
        } else if store.is_dirty() {
            "저장하지 않은 변경이 있습니다".to_owned()
        } else {
            "저장됨".to_owned()
        };
        let can_save = store.can_save();
        let dirty = store.is_dirty();

        div()
            .id("footer")
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(status),
            )
            .child(
                Button::new("revert")
                    .label("되돌리기")
                    .disabled(!dirty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, Store::revert);
                    })),
            )
            .child(
                Button::new("save")
                    .label("저장")
                    .primary()
                    .disabled(!can_save)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, Store::save);
                    })),
            )
    }
}

impl Render for SettingsApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div().flex_1().min_h(px(0.)).child(
                    Settings::new("changmoon-settings")
                        .sidebar_width(px(200.))
                        .page(border::page(&self.border))
                        .page(workspaces::page(&self.workspaces))
                        .page(monitors::page(&self.monitors))
                        .page(hotkeys::page(&self.hotkeys)),
                ),
            )
            .child(self.render_footer(cx))
    }
}
