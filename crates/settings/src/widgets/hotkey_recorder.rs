//! Hotkey 입력 위젯.
//!
//! 누르면 focus 를 얻어 입력 대기 상태가 되고, 키 조합을 누르면 [`Hotkey`] 로 바꿔
//! `on_change` 를 부른다. Esc 는 취소, 지원하지 않는 키는 안내 문구를 보여 준다.

use std::rc::Rc;
use std::sync::Arc;

use changmoon_config::{Hotkey, Key, Modifiers, NamedKey};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, Keystroke,
    MouseButton, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};

/// config 의 key 로 쓸 수 있는 문장 부호 (US 배열).
const PUNCTUATION: &str = "-=[]\\;',./`";
/// US 배열에서 shift 를 누른 문장 부호 → 원래 키.
const SHIFTED: [(char, char); 11] = [
    ('_', '-'),
    ('+', '='),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    (':', ';'),
    ('"', '\''),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
    ('~', '`'),
];

/// GPUI [`Keystroke`] 를 [`Hotkey`] 로 바꾼다. 실패하면 사용자에게 보여 줄 문구를 돌려준다.
pub fn keystroke_to_hotkey(ks: &Keystroke) -> Result<Hotkey, String> {
    let key = gpui_key(&ks.key).ok_or_else(|| format!("지원하지 않는 키: {}", ks.key))?;
    let modifiers = Modifiers {
        ctrl: ks.modifiers.control,
        opt: ks.modifiers.alt,
        shift: ks.modifiers.shift,
        cmd: ks.modifiers.platform,
    };
    if modifiers.is_empty() {
        return Err("ctrl, opt, shift, cmd 중 하나 이상과 함께 눌러 주세요".to_owned());
    }
    Ok(Hotkey { modifiers, key })
}

/// GPUI 의 key 이름 → config [`Key`].
///
/// GPUI `backspace` 는 config `delete`, GPUI `delete` 는 config `forwarddelete` 다.
fn gpui_key(key: &str) -> Option<Key> {
    let named = match key {
        "backspace" => NamedKey::Delete,
        "delete" => NamedKey::ForwardDelete,
        "tab" => NamedKey::Tab,
        "space" => NamedKey::Space,
        "enter" | "return" => NamedKey::Return,
        "escape" => NamedKey::Escape,
        "left" => NamedKey::Left,
        "right" => NamedKey::Right,
        "up" => NamedKey::Up,
        "down" => NamedKey::Down,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "pageup" => NamedKey::PageUp,
        "pagedown" => NamedKey::PageDown,
        _ => {
            let mut chars = key.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    let c = SHIFTED
                        .iter()
                        .find(|(shifted, _)| *shifted == c)
                        .map_or(c.to_ascii_lowercase(), |(_, base)| *base);
                    (c.is_ascii_alphanumeric() || PUNCTUATION.contains(c)).then_some(Key::Char(c))
                }
                _ => key
                    .strip_prefix('f')
                    .and_then(|n| n.parse::<u8>().ok())
                    .filter(|n| (1..=20).contains(n))
                    .map(Key::F),
            };
        }
    };
    Some(Key::Named(named))
}

/// 입력 중 focus 와 마지막 안내 문구. render 사이에 `use_keyed_state` 로 유지한다.
struct RecorderState {
    focus_handle: FocusHandle,
    message: Option<String>,
}

type OnChange = Rc<dyn Fn(Option<Hotkey>, &mut App)>;

/// Hotkey 입력 칸. `clearable` 이면 값을 지우는 × 를 보여 준다.
#[derive(IntoElement)]
pub struct HotkeyRecorder {
    id: ElementId,
    value: Option<Hotkey>,
    clearable: bool,
    on_change: Option<OnChange>,
}

impl HotkeyRecorder {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            value: None,
            clearable: false,
            on_change: None,
        }
    }

    pub fn value(mut self, value: Option<Hotkey>) -> Self {
        self.value = value;
        self
    }

    pub fn clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
        self
    }

    pub fn on_change(mut self, f: impl Fn(Option<Hotkey>, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for HotkeyRecorder {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| RecorderState {
            focus_handle: cx.focus_handle().tab_stop(true),
            message: None,
        });
        let focus_handle = state.read(cx).focus_handle.clone();
        let recording = focus_handle.is_focused(window);
        let message = state.read(cx).message.clone();
        let theme = cx.theme();

        let (label, color): (SharedString, _) = match (recording, &message, self.value) {
            (true, Some(m), _) => (m.clone().into(), theme.danger),
            (true, None, _) => (
                "키 조합을 누르세요 (Esc 취소)".into(),
                theme.muted_foreground,
            ),
            (false, _, Some(hk)) => (hk.to_string().into(), theme.foreground),
            (false, _, None) => ("없음".into(), theme.muted_foreground),
        };

        let on_key = self.on_change.clone();
        let key_state = state.clone();
        let click_state = state.clone();
        let click_focus = focus_handle.clone();
        let clear_id = ElementId::NamedChild(Arc::new(self.id.clone()), "clear".into());

        div()
            .id(self.id)
            .track_focus(&focus_handle)
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(28.))
            .min_w(px(160.))
            .rounded_md()
            .border_1()
            .border_color(if recording { theme.ring } else { theme.input })
            .bg(theme.background)
            .cursor_pointer()
            .text_sm()
            .child(div().flex_1().text_color(color).child(label))
            .on_click(move |_, window, cx| {
                click_state.update(cx, |s, _| s.message = None);
                window.focus(&click_focus, cx);
            })
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let ks = &ev.keystroke;
                if ks.is_modifier_key() {
                    return;
                }
                cx.stop_propagation();
                if ks.key == "escape" && ks.modifiers.number_of_modifiers() == 0 {
                    key_state.update(cx, |s, cx| {
                        s.message = None;
                        cx.notify();
                    });
                    window.blur(cx);
                    return;
                }
                match keystroke_to_hotkey(ks) {
                    Ok(hk) => {
                        key_state.update(cx, |s, _| s.message = None);
                        window.blur(cx);
                        if let Some(f) = &on_key {
                            f(Some(hk), cx);
                        }
                    }
                    Err(msg) => key_state.update(cx, |s, cx| {
                        s.message = Some(msg);
                        cx.notify();
                    }),
                }
            })
            .when(self.clearable && self.value.is_some(), |this| {
                let on_clear = self.on_change.clone();
                this.child(
                    div()
                        .id(clear_id)
                        .px_1()
                        .text_color(theme.muted_foreground)
                        .hover(|s| s.text_color(theme.foreground))
                        .child("×")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            if let Some(f) = &on_clear {
                                f(None, cx);
                            }
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    fn hk(s: &str) -> Hotkey {
        s.parse().unwrap()
    }

    #[test]
    fn converts_modifiers_and_keys() {
        for (stroke, expected) in [
            ("ctrl-shift-h", "ctrl+shift+h"),
            ("alt-tab", "opt+tab"),
            ("cmd-m", "cmd+m"),
            ("ctrl-alt-]", "ctrl+opt+]"),
            ("ctrl-f12", "ctrl+f12"),
            ("ctrl-backspace", "ctrl+delete"),
            ("ctrl-delete", "ctrl+forwarddelete"),
            ("ctrl-enter", "ctrl+return"),
            ("ctrl-alt-shift-cmd-pageup", "ctrl+opt+shift+cmd+pageup"),
        ] {
            assert_eq!(
                keystroke_to_hotkey(&ks(stroke)),
                Ok(hk(expected)),
                "{stroke}"
            );
        }
    }

    #[test]
    fn shifted_punctuation_maps_to_base_key() {
        let mut stroke = ks("ctrl-shift-]");
        stroke.key = "}".into();
        assert_eq!(keystroke_to_hotkey(&stroke), Ok(hk("ctrl+shift+]")));
    }

    #[test]
    fn rejects_missing_modifier_and_unsupported_keys() {
        assert!(keystroke_to_hotkey(&ks("h")).is_err());
        for stroke in ["ctrl-insert", "ctrl-f21", "ctrl-é"] {
            let err = keystroke_to_hotkey(&ks(stroke)).unwrap_err();
            assert!(err.contains("지원하지 않는 키"), "{stroke}: {err}");
        }
    }
}
