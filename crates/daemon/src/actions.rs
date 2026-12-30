//! hotkey 와 IPC 가 공유하는 사용자 명령.
//!
//! 두 입력 경로 모두 [`Action`] 으로 바꾼 뒤 메인 스레드에서 [`dispatch`] 를 부른다.
//! 문자열 표현(`Display`/`FromStr`)은 unix socket 의 wire format 이기도 하다.

use std::fmt;
use std::str::FromStr;

use changmoon_config::{Config, Hotkey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// 활성 workspace 안에서 `Direction` 쪽 창으로 focus 를 옮긴다.
    Focus(Direction),
    /// 활성 workspace 의 다음 창.
    FocusNext,
    /// 활성 workspace 의 이전 창.
    FocusPrev,
    /// frontmost 앱의 floating 여부를 뒤집고 config 에 기록한다.
    ToggleFloating,
    /// 이름이 일치하는 workspace 로 전환한다.
    ActivateWorkspace(String),
}

impl Action {
    /// `config` 가 정의한 hotkey 와 그 명령. `workspace.switcher` 는 M4 범위라 제외한다.
    pub fn bindings(config: &Config) -> Vec<(Hotkey, Self)> {
        let f = &config.focus;
        let mut out = vec![
            (f.left, Self::Focus(Direction::Left)),
            (f.down, Self::Focus(Direction::Down)),
            (f.up, Self::Focus(Direction::Up)),
            (f.right, Self::Focus(Direction::Right)),
            (f.next_window, Self::FocusNext),
            (f.prev_window, Self::FocusPrev),
            (f.toggle_floating, Self::ToggleFloating),
        ];
        out.extend(config.workspace.items.iter().filter_map(|item| {
            item.shortcut
                .map(|k| (k, Self::ActivateWorkspace(item.name.clone())))
        }));
        out
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Focus(Direction::Left) => f.write_str("focus left"),
            Self::Focus(Direction::Down) => f.write_str("focus down"),
            Self::Focus(Direction::Up) => f.write_str("focus up"),
            Self::Focus(Direction::Right) => f.write_str("focus right"),
            Self::FocusNext => f.write_str("focus next"),
            Self::FocusPrev => f.write_str("focus prev"),
            Self::ToggleFloating => f.write_str("floating toggle"),
            Self::ActivateWorkspace(name) => write!(f, "workspace activate {name}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown command {0:?}")]
pub struct ParseActionError(pub String);

impl FromStr for Action {
    type Err = ParseActionError;

    /// `Display` 의 역. workspace 이름은 공백을 포함할 수 있으므로 나머지 전체를 이름으로 본다.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if let Some(name) = s.strip_prefix("workspace activate ") {
            let name = name.trim();
            if !name.is_empty() {
                return Ok(Self::ActivateWorkspace(name.to_owned()));
            }
        }
        Ok(match s {
            "focus left" => Self::Focus(Direction::Left),
            "focus down" => Self::Focus(Direction::Down),
            "focus up" => Self::Focus(Direction::Up),
            "focus right" => Self::Focus(Direction::Right),
            "focus next" => Self::FocusNext,
            "focus prev" => Self::FocusPrev,
            "floating toggle" => Self::ToggleFloating,
            _ => return Err(ParseActionError(s.to_owned())),
        })
    }
}

/// `action` 을 실행한다. 메인 스레드에서만 호출한다.
///
/// 성공하면 사람이 읽을 결과 한 줄, 실패하면 이유를 돌려준다 (CLI 가 그대로 출력한다).
pub fn dispatch(action: &Action) -> Result<String, String> {
    tracing::debug!(%action, "dispatch");
    crate::workspace::perform(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_round_trips() {
        let all = [
            Action::Focus(Direction::Left),
            Action::Focus(Direction::Down),
            Action::Focus(Direction::Up),
            Action::Focus(Direction::Right),
            Action::FocusNext,
            Action::FocusPrev,
            Action::ToggleFloating,
            Action::ActivateWorkspace("Messages & Calendar".into()),
        ];
        for a in all {
            assert_eq!(a.to_string().parse::<Action>(), Ok(a));
        }
    }

    #[test]
    fn rejects_unknown_and_empty_workspace() {
        assert!("focus sideways".parse::<Action>().is_err());
        assert!("workspace activate   ".parse::<Action>().is_err());
    }

    #[test]
    fn bindings_cover_focus_and_workspace_shortcuts_but_not_switcher() {
        let mut config = Config::default();
        config
            .workspace
            .items
            .push(changmoon_config::WorkspaceItem {
                name: "Coding".into(),
                icon: None,
                shortcut: Some("ctrl+shift+c".parse().unwrap()),
                display: None,
                open_apps_on_activation: false,
                apps: vec![],
            });
        let b = Action::bindings(&config);
        assert_eq!(b.len(), 8);
        assert!(b.iter().all(|(k, _)| *k != config.workspace.switcher));
        assert!(b.contains(&(
            "ctrl+shift+c".parse().unwrap(),
            Action::ActivateWorkspace("Coding".into())
        )));
    }
}
