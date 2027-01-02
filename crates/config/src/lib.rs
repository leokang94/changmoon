//! changmoon 의 `config.toml` schema.
//!
//! daemon(`changmoond`)과 settings app 사이의 유일한 contract 다. 파일 경로는 [`default_path`].

mod color;
mod diff;
pub mod edit;
pub mod flashspace;
mod hotkey;
mod schema;
mod validate;

use std::path::{Path, PathBuf};

pub use color::{Color, ParseColorError};
pub use diff::Change;
pub use edit::set_floating_app;
pub use hotkey::{Hotkey, Key, Modifiers, NamedKey, ParseHotkeyError};
pub use schema::{Border, BorderStyle, Config, Focus, Workspace, WorkspaceItem};
pub use validate::{Issue, Severity};

/// 이 환경변수가 있으면 [`default_path`] 대신 그 경로를 쓴다 (개발·테스트용).
pub const PATH_ENV: &str = "CHANGMOON_CONFIG";

/// `$CHANGMOON_CONFIG`, 없으면 `~/.config/changmoon/config.toml`.
///
/// macOS 관례(`~/Library/Application Support`)가 아니라 `~/.config` 를 쓰는 건
/// dotfiles 로 관리하기 위해서다.
pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os(PATH_ENV).filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("/"))
        .join(".config/changmoon/config.toml")
}

/// 데몬이 열고 CLI 가 접속하는 unix domain socket 경로.
///
/// `$TMPDIR/changmoon.sock` (design.md 참조).
pub fn socket_path() -> PathBuf {
    std::env::temp_dir().join("changmoon.sock")
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    Parse(#[from] toml::de::Error),
    #[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
    Invalid(Vec<Issue>),
}

/// 검증을 통과한 config 와, 적용은 되지만 알려야 하는 경고.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<Issue>,
}

impl Config {
    /// 문법만 본다. 검증까지 하려면 [`Config::load_str`].
    pub fn from_toml_str(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }

    /// parse 와 [`Config::validate`] 를 거친다. error 가 하나라도 있으면 실패한다.
    pub fn load_str(s: &str) -> Result<Loaded, LoadError> {
        let config = Self::from_toml_str(s)?;
        let (errors, warnings): (Vec<_>, Vec<_>) = config
            .validate()
            .into_iter()
            .partition(|i| i.severity == Severity::Error);
        if errors.is_empty() {
            Ok(Loaded { config, warnings })
        } else {
            Err(LoadError::Invalid(errors))
        }
    }

    /// 파일이 없으면 `Ok(None)`. daemon 은 이때 기본값으로 동작한다.
    pub fn load_file(path: &Path) -> Result<Option<Loaded>, LoadError> {
        match std::fs::read_to_string(path) {
            Ok(s) => Self::load_str(&s).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(LoadError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    pub fn to_toml_string(&self) -> String {
        toml::to_string(self).expect("Config always serializes to TOML")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/design.md 의 schema 초안 그대로
    const DESIGN_SAMPLE: &str = r##"
[border]
enabled = true
style = "round"          # round | square
width = 10.0
active_color = "#F081CD"
inactive_color = "#00000000"

[focus]
left = "ctrl+shift+h"
down = "ctrl+shift+j"
up = "ctrl+shift+k"
right = "ctrl+shift+l"
next_window = "ctrl+shift+]"
prev_window = "ctrl+shift+["
center_cursor = true
toggle_floating = "ctrl+opt+shift+f"

[workspace]
activate_on_focus_change = true
center_cursor_on_switch = true
keep_unassigned_apps = true
switcher = "opt+tab"
floating_apps = []        # bundle id. 전환해도 숨기지 않고 focus 후보에 항상 포함

[[workspace.items]]
name = "Coding"
icon = "apple.terminal"   # SF Symbol
shortcut = "ctrl+shift+c"
display = "Built-in Retina Display"
apps = ["com.mitchellh.ghostty"]
"##;

    #[test]
    fn design_sample_equals_defaults_plus_one_workspace() {
        let loaded = Config::load_str(DESIGN_SAMPLE).unwrap();
        assert_eq!(loaded.warnings, []);
        let mut expected = Config::default();
        expected.workspace.items.push(WorkspaceItem {
            name: "Coding".into(),
            icon: Some("apple.terminal".into()),
            shortcut: Some("ctrl+shift+c".parse().unwrap()),
            display: Some("Built-in Retina Display".into()),
            open_apps_on_activation: false,
            apps: vec!["com.mitchellh.ghostty".into()],
        });
        assert_eq!(loaded.config, expected);
    }

    #[test]
    fn empty_file_is_default() {
        assert_eq!(Config::load_str("").unwrap().config, Config::default());
    }

    #[test]
    fn serialized_default_round_trips() {
        let mut c = Config::default();
        c.workspace.items = Config::load_str(DESIGN_SAMPLE)
            .unwrap()
            .config
            .workspace
            .items;
        assert_eq!(Config::from_toml_str(&c.to_toml_string()).unwrap(), c);
    }

    #[test]
    fn syntax_errors_carry_location() {
        for (input, needle) in [
            ("[border]\nwidht = 3.0\n", "unknown field `widht`"),
            ("[border]\nactive_color = \"0xfff081cd\"\n", "invalid color"),
            ("[focus]\nleft = \"hyper+h\"\n", "unknown modifier"),
            ("[border]\nstyle = \"rounded\"\n", "unknown variant"),
        ] {
            let msg = Config::load_str(input).unwrap_err().to_string();
            assert!(msg.contains(needle), "{input:?} -> {msg}");
            assert!(msg.contains("line 2"), "{input:?} -> {msg}");
        }
    }

    #[test]
    fn semantic_errors_fail_load() {
        let err = Config::load_str("[workspace]\nswitcher = \"ctrl+shift+h\"\n").unwrap_err();
        assert!(
            matches!(&err, LoadError::Invalid(issues) if issues.len() == 1),
            "{err}"
        );
    }

    #[test]
    fn missing_file_is_none() {
        let path = std::env::temp_dir().join("changmoon-config-test-does-not-exist.toml");
        assert_eq!(Config::load_file(&path).unwrap(), None);
    }
}
