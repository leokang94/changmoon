//! Border 화면.
//!
//! `[border]` 의 모든 field 를 고치고, 고른 값으로 그린 미리보기를 보여 준다.
//! 색은 color picker 나 `#RRGGBB` / `#RRGGBBAA` 입력으로 고른다 (alpha 유지).

use changmoon_config::{BorderStyle, Color, Config};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{
    NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage,
};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, Rgba,
    SharedString, Styled, Subscription, Window, div, px,
};

use crate::store::Store;

/// 미리보기 창 크기와 macOS 창 모서리 반지름 (px).
const MOCK_W: f32 = 150.;
const MOCK_H: f32 = 96.;
const WINDOW_RADIUS: f32 = 10.;

#[derive(Clone, Copy)]
enum Which {
    Active,
    Inactive,
}

impl Which {
    fn get(self, config: &Config) -> Color {
        match self {
            Self::Active => config.border.active_color,
            Self::Inactive => config.border.inactive_color,
        }
    }

    fn set(self, config: &mut Config, color: Color) {
        match self {
            Self::Active => config.border.active_color = color,
            Self::Inactive => config.border.inactive_color = color,
        }
    }
}

/// 색 하나를 고르는 picker 와 hex 입력 칸.
struct ColorField {
    picker: Entity<ColorPickerState>,
    hex: Entity<InputState>,
    /// hex 입력이 형식에 맞지 않을 때의 안내.
    error: Option<SharedString>,
}

pub struct State {
    store: Entity<Store>,
    active: ColorField,
    inactive: ColorField,
    _subscriptions: Vec<Subscription>,
}

fn to_hsla(c: Color) -> Hsla {
    Rgba {
        r: f32::from(c.r) / 255.,
        g: f32::from(c.g) / 255.,
        b: f32::from(c.b) / 255.,
        a: f32::from(c.a) / 255.,
    }
    .into()
}

fn from_hsla(h: Hsla) -> Color {
    let rgba = Rgba::from(h);
    // clamp 한 0–255 값이라 u8 에 그대로 들어간다.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    Color::rgba(byte(rgba.r), byte(rgba.g), byte(rgba.b), byte(rgba.a))
}

impl State {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let active = Self::color_field(&store, Which::Active, &mut subs, window, cx);
        let inactive = Self::color_field(&store, Which::Inactive, &mut subs, window, cx);

        // 되돌리기 등으로 config 가 바뀌면 picker 와 입력 칸을 맞춘다.
        // set_value 는 event 를 내지 않으므로 다시 store 를 고치지 않는다.
        subs.push(cx.observe_in(&store, window, |this, store, window, cx| {
            let config = store.read(cx).config().clone();
            for (field, which) in [
                (&mut this.active, Which::Active),
                (&mut this.inactive, Which::Inactive),
            ] {
                let color = which.get(&config);
                if field.picker.read(cx).value().map(from_hsla) != Some(color) {
                    field
                        .picker
                        .update(cx, |p, cx| p.set_value(to_hsla(color), window, cx));
                }
                if field.hex.read(cx).value().parse::<Color>().ok() != Some(color) {
                    field
                        .hex
                        .update(cx, |h, cx| h.set_value(color.to_string(), window, cx));
                    field.error = None;
                }
            }
            cx.notify();
        }));

        Self {
            store,
            active,
            inactive,
            _subscriptions: subs,
        }
    }

    fn color_field(
        store: &Entity<Store>,
        which: Which,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ColorField {
        let color = which.get(store.read(cx).config());
        let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(to_hsla(color)));
        let hex = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#RRGGBBAA")
                .default_value(color.to_string())
        });

        let s = store.clone();
        subs.push(cx.subscribe_in(&picker, window, move |_, _, event, _, cx| {
            let ColorPickerEvent::Change(Some(hsla)) = event else {
                return;
            };
            let color = from_hsla(*hsla);
            s.update(cx, |s, cx| s.update(cx, |c| which.set(c, color)));
        }));

        let s = store.clone();
        subs.push(
            cx.subscribe_in(&hex, window, move |this, input, event, _, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value();
                let error = match text.trim().parse::<Color>() {
                    Ok(color) => {
                        if which.get(s.read(cx).config()) != color {
                            s.update(cx, |s, cx| s.update(cx, |c| which.set(c, color)));
                        }
                        None
                    }
                    Err(_) => Some("#RRGGBB 또는 #RRGGBBAA 형식".into()),
                };
                this.field_mut(which).error = error;
                cx.notify();
            }),
        );

        ColorField {
            picker,
            hex,
            error: None,
        }
    }

    fn field(&self, which: Which) -> &ColorField {
        match which {
            Which::Active => &self.active,
            Which::Inactive => &self.inactive,
        }
    }

    fn field_mut(&mut self, which: Which) -> &mut ColorField {
        match which {
            Which::Active => &mut self.active,
            Which::Inactive => &mut self.inactive,
        }
    }

    fn config<'a>(this: &Entity<Self>, cx: &'a App) -> &'a Config {
        this.read(cx).store.read(cx).config()
    }

    fn edit(this: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut Config)) {
        let store = this.read(cx).store.clone();
        store.update(cx, |s, cx| s.update(cx, f));
    }
}

fn color_item(state: &Entity<State>, title: &str, path: &str, which: Which) -> SettingItem {
    let s = state.clone();
    SettingItem::new(
        title.to_owned(),
        SettingField::render(move |_, _, cx| {
            let field = s.read(cx).field(which);
            let danger = cx.theme().danger;
            h_flex()
                .gap_2()
                .items_center()
                .when_some(field.error.clone(), |this, e| {
                    this.child(div().text_xs().text_color(danger).child(e))
                })
                .child(Input::new(&field.hex).w(px(120.)))
                .child(ColorPicker::new(&field.picker))
        }),
    )
    .description(path.to_owned())
}

/// 미리보기 창 하나. border 는 창 바깥에 두께만큼 그리고, round 면 창 모서리를 따라 둥글게 한다.
fn mock_window(
    label: &'static str,
    border: Option<(Color, f32, BorderStyle)>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (color, width, style) = border.unwrap_or((Color::TRANSPARENT, 0., BorderStyle::Round));
    let outer_radius = match style {
        BorderStyle::Round => px(WINDOW_RADIUS + width),
        BorderStyle::Square => px(0.),
    };
    let dot = |c: Hsla| div().size(px(8.)).rounded_full().bg(c);

    let window = v_flex()
        .w(px(MOCK_W))
        .h(px(MOCK_H))
        .rounded(px(WINDOW_RADIUS))
        .overflow_hidden()
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .gap_1()
                .px_2()
                .h(px(18.))
                .items_center()
                .bg(theme.secondary)
                .child(dot(theme.red))
                .child(dot(theme.yellow))
                .child(dot(theme.green)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label),
        );

    div()
        .p(px(width))
        .rounded(outer_radius)
        .bg(to_hsla(color))
        .child(window)
        .into_any_element()
}

fn preview_item(state: &Entity<State>) -> SettingItem {
    let s = state.clone();
    SettingItem::render(move |_, _, cx| {
        let b = State::config(&s, cx).border.clone();
        // 두께 범위를 벗어난 값은 저장이 막히므로 미리보기만 적당히 자른다.
        #[allow(clippy::cast_possible_truncation)]
        let width = b.width.clamp(0., 64.) as f32;
        let border = |color: Color| b.enabled.then_some((color, width, b.style));
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .justify_center()
                    .items_center()
                    .gap_8()
                    .p_6()
                    .rounded_md()
                    .bg(theme.muted)
                    .child(mock_window("active", border(b.active_color), cx))
                    .child(mock_window("inactive", border(b.inactive_color), cx)),
            )
            .when(!b.enabled, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("border 가 꺼져 있습니다."),
                )
            })
    })
}

pub fn page(state: &Entity<State>) -> SettingPage {
    let s = state.clone();
    let enabled = SettingItem::new(
        "border 그리기",
        SettingField::switch(
            {
                let s = s.clone();
                move |cx| State::config(&s, cx).border.enabled
            },
            {
                let s = s.clone();
                move |v, cx| State::edit(&s, cx, |c| c.border.enabled = v)
            },
        ),
    )
    .description("border.enabled");

    let style = SettingItem::new(
        "모양",
        SettingField::dropdown(
            vec![
                ("round".into(), "round (둥글게)".into()),
                ("square".into(), "square (각지게)".into()),
            ],
            {
                let s = s.clone();
                move |cx| match State::config(&s, cx).border.style {
                    BorderStyle::Round => "round".into(),
                    BorderStyle::Square => "square".into(),
                }
            },
            {
                let s = s.clone();
                move |v: SharedString, cx| {
                    let style = if v == "square" {
                        BorderStyle::Square
                    } else {
                        BorderStyle::Round
                    };
                    State::edit(&s, cx, |c| c.border.style = style);
                }
            },
        ),
    )
    .description("border.style");

    let width = SettingItem::new(
        "두께 (pt)",
        SettingField::number_input(
            NumberFieldOptions {
                min: 0.5,
                max: 64.,
                step: 0.5,
            },
            {
                let s = s.clone();
                move |cx| State::config(&s, cx).border.width
            },
            {
                let s = s.clone();
                move |v, cx| State::edit(&s, cx, |c| c.border.width = v)
            },
        ),
    )
    .description("border.width");

    SettingPage::new("Border")
        .description("focus 된 창 바깥에 그리는 테두리")
        .group(
            SettingGroup::new()
                .title("테두리")
                .item(enabled)
                .item(style)
                .item(width),
        )
        .group(
            SettingGroup::new()
                .title("색")
                .item(color_item(
                    state,
                    "active 창",
                    "border.active_color",
                    Which::Active,
                ))
                .item(color_item(
                    state,
                    "inactive 창",
                    "border.inactive_color",
                    Which::Inactive,
                )),
        )
        .group(
            SettingGroup::new()
                .title("미리보기")
                .item(preview_item(state)),
        )
}
