use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 전역 hotkey. config 에서는 FlashSpace 와 같은 `"ctrl+shift+]"` 형식으로 쓴다.
///
/// modifier 순서·별칭(`alt`/`option`/`opt`, `command`/`cmd`, `control`/`ctrl`)과
/// 대소문자는 자유롭게 받고, 출력할 때는 `ctrl+opt+shift+cmd+<key>` 로 정규화한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub modifiers: Modifiers,
    pub key: Key,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Modifiers {
    pub ctrl: bool,
    pub opt: bool,
    pub shift: bool,
    pub cmd: bool,
}

impl Modifiers {
    pub const fn is_empty(self) -> bool {
        !(self.ctrl || self.opt || self.shift || self.cmd)
    }
}

/// 물리 키. M2 에서 Carbon virtual key code 로 매핑한다 (US ANSI 배열 기준).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// `a`–`z`, `0`–`9`, ``-=[]\;',./` `` 중 하나. 알파벳은 소문자로 정규화.
    Char(char),
    /// `f1`–`f20`
    F(u8),
    Named(NamedKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Tab,
    Space,
    Return,
    Escape,
    Delete,
    ForwardDelete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

impl NamedKey {
    const ALL: [(Self, &'static str, &'static [&'static str]); 14] = [
        (Self::Tab, "tab", &[]),
        (Self::Space, "space", &[]),
        (Self::Return, "return", &["enter"]),
        (Self::Escape, "escape", &["esc"]),
        (Self::Delete, "delete", &["backspace"]),
        (Self::ForwardDelete, "forwarddelete", &[]),
        (Self::Left, "left", &[]),
        (Self::Right, "right", &[]),
        (Self::Up, "up", &[]),
        (Self::Down, "down", &[]),
        (Self::Home, "home", &[]),
        (Self::End, "end", &[]),
        (Self::PageUp, "pageup", &[]),
        (Self::PageDown, "pagedown", &[]),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(k, ..)| *k == self)
            .map(|(_, n, _)| *n)
            .unwrap_or_default()
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, name, aliases)| *name == s || aliases.contains(&s))
            .map(|(k, ..)| *k)
    }
}

const PUNCTUATION: &str = "-=[]\\;',./`";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseHotkeyError {
    #[error("empty hotkey")]
    Empty,
    #[error("hotkey {0:?} has no key after the modifiers")]
    MissingKey(String),
    #[error("hotkey {0:?} needs at least one modifier (ctrl, opt, shift, cmd)")]
    NoModifier(String),
    #[error("unknown modifier {modifier:?} in hotkey {hotkey:?}")]
    UnknownModifier { hotkey: String, modifier: String },
    #[error("duplicate modifier {modifier:?} in hotkey {hotkey:?}")]
    DuplicateModifier { hotkey: String, modifier: String },
    #[error("unknown key {key:?} in hotkey {hotkey:?}")]
    UnknownKey { hotkey: String, key: String },
}

impl FromStr for Hotkey {
    type Err = ParseHotkeyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let lower = s.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return Err(ParseHotkeyError::Empty);
        }
        // 마지막 토큰이 key 다. `+` 로 split 하면 `ctrl++` 같은 입력은 빈 key 로 끝나 거부된다.
        let (mods, key) = match lower.rsplit_once('+') {
            Some((mods, key)) => (Some(mods), key),
            None => (None, lower.as_str()),
        };
        if key.is_empty() {
            return Err(ParseHotkeyError::MissingKey(s.to_owned()));
        }

        let mut modifiers = Modifiers::default();
        for m in mods.into_iter().flat_map(|m| m.split('+')) {
            let slot = match m {
                "ctrl" | "control" => &mut modifiers.ctrl,
                "opt" | "option" | "alt" => &mut modifiers.opt,
                "shift" => &mut modifiers.shift,
                "cmd" | "command" => &mut modifiers.cmd,
                _ => {
                    return Err(ParseHotkeyError::UnknownModifier {
                        hotkey: s.to_owned(),
                        modifier: m.to_owned(),
                    });
                }
            };
            if std::mem::replace(slot, true) {
                return Err(ParseHotkeyError::DuplicateModifier {
                    hotkey: s.to_owned(),
                    modifier: m.to_owned(),
                });
            }
        }
        if modifiers.is_empty() {
            return Err(ParseHotkeyError::NoModifier(s.to_owned()));
        }

        Ok(Self {
            modifiers,
            key: parse_key(key).ok_or_else(|| ParseHotkeyError::UnknownKey {
                hotkey: s.to_owned(),
                key: key.to_owned(),
            })?,
        })
    }
}

fn parse_key(key: &str) -> Option<Key> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && (c.is_ascii_alphanumeric() || PUNCTUATION.contains(c))
    {
        return Some(Key::Char(c));
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=20).contains(&n)
    {
        return Some(Key::F(n));
    }
    NamedKey::parse(key).map(Key::Named)
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.modifiers;
        for (on, name) in [
            (m.ctrl, "ctrl"),
            (m.opt, "opt"),
            (m.shift, "shift"),
            (m.cmd, "cmd"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            Key::Char(c) => write!(f, "{c}"),
            Key::F(n) => write!(f, "f{n}"),
            Key::Named(k) => f.write_str(k.name()),
        }
    }
}

impl Serialize for Hotkey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hk(s: &str) -> Hotkey {
        s.parse().unwrap()
    }

    #[test]
    fn parses_flashspace_shortcuts() {
        let k = hk("ctrl+shift+]");
        assert!(k.modifiers.ctrl && k.modifiers.shift && !k.modifiers.opt && !k.modifiers.cmd);
        assert_eq!(k.key, Key::Char(']'));
        assert_eq!(hk("ctrl+opt+shift+f").key, Key::Char('f'));
        assert_eq!(hk("opt+tab").key, Key::Named(NamedKey::Tab));
    }

    #[test]
    fn normalizes_order_aliases_and_case() {
        assert_eq!(hk("Shift+Alt+Control+F").to_string(), "ctrl+opt+shift+f");
        assert_eq!(hk("command+option+esc").to_string(), "opt+cmd+escape");
        assert_eq!(hk("cmd+F12").to_string(), "cmd+f12");
        assert_eq!(hk("shift+ctrl+h"), hk("ctrl+shift+h"));
    }

    #[test]
    fn rejects_invalid() {
        let cases = [
            ("", ParseHotkeyError::Empty),
            ("h", ParseHotkeyError::NoModifier("h".into())),
            ("ctrl+", ParseHotkeyError::MissingKey("ctrl+".into())),
        ];
        for (input, expected) in cases {
            assert_eq!(input.parse::<Hotkey>(), Err(expected), "{input}");
        }
        for bad in [
            "hyper+h",
            "ctrl+ctrl+h",
            "ctrl+f21",
            "ctrl+hh",
            "ctrl+f0",
            "ctrl+shift+",
        ] {
            assert!(bad.parse::<Hotkey>().is_err(), "{bad} should be rejected");
        }
    }
}
