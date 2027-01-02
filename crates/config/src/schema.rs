use serde::{Deserialize, Serialize};

use crate::{Color, Hotkey};

/// `~/.config/changmoon/config.toml` 전체.
///
/// 모든 섹션·field 는 생략 가능하고, 생략하면 [`Default`] 값을 쓴다.
/// 기본값은 이 repo 를 만들 당시 실제로 쓰던 JankyBorders·FlashSpace 설정이다
/// (`docs/bordersrc.snapshot`, `docs/flashspace-settings.snapshot.json`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub border: Border,
    pub focus: Focus,
    pub workspace: Workspace,
    /// 모니터 별 workspace 할당. 생략하면 모든 workspace 가 main display 에 배정된다.
    pub monitors: Vec<Monitor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Border {
    pub enabled: bool,
    pub style: BorderStyle,
    /// point 단위 두께
    pub width: f64,
    pub active_color: Color,
    pub inactive_color: Color,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            enabled: true,
            style: BorderStyle::Round,
            width: 10.0,
            active_color: "#F081CD".parse().unwrap(),
            inactive_color: "#00000000".parse().unwrap(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BorderStyle {
    Round,
    Square,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Focus {
    pub left: Hotkey,
    pub down: Hotkey,
    pub up: Hotkey,
    pub right: Hotkey,
    pub next_window: Hotkey,
    pub prev_window: Hotkey,
    pub center_cursor: bool,
    pub toggle_floating: Hotkey,
}

impl Default for Focus {
    fn default() -> Self {
        Self {
            left: hotkey("ctrl+shift+h"),
            down: hotkey("ctrl+shift+j"),
            up: hotkey("ctrl+shift+k"),
            right: hotkey("ctrl+shift+l"),
            next_window: hotkey("ctrl+shift+]"),
            prev_window: hotkey("ctrl+shift+["),
            center_cursor: true,
            toggle_floating: hotkey("ctrl+opt+shift+f"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_field_names)]
pub struct Workspace {
    /// 다른 workspace 에 속한 앱이 focus 되면 그 workspace 로 전환한다
    pub activate_on_focus_change: bool,
    pub center_cursor_on_switch: bool,
    /// 전환할 때 어느 workspace 에도 속하지 않은 앱은 숨기지 않는다
    pub keep_unassigned_apps: bool,
    pub switcher: Hotkey,
    /// floating 앱(bundle identifier). 어느 workspace 로 전환해도 숨기지 않고,
    /// focus 이동 후보에 항상 포함한다. `focus.toggle_floating` 이 이 목록을 고친다.
    pub floating_apps: Vec<String>,
    pub items: Vec<WorkspaceItem>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            activate_on_focus_change: true,
            center_cursor_on_switch: true,
            keep_unassigned_apps: true,
            switcher: hotkey("opt+tab"),
            floating_apps: Vec::new(),
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceItem {
    pub name: String,
    /// SF Symbol 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<Hotkey>,
    /// 전환할 때 실행 중이 아닌 앱을 launch 한다
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_apps_on_activation: bool,
    /// bundle identifier 목록
    #[serde(default)]
    pub apps: Vec<String>,
}

/// 하나의 물리 모니터 설정.
///
/// `uuid` 와 `name` 으로 연결된 display 를 식별한다. uuid 가 우선 매칭되고,
/// 없으면 name 으로 fallback 한다. 연결 안 된 모니터에 속한 workspace 는 main display 로 간다.
///
/// `apps` (bundle id 목록)는 파싱·검증만 하며, 실제 배치는 M4 part 2 에서 구현한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Monitor {
    /// `NSScreen.localizedName`. display 레이블이자 uuid 불일치 시 fallback 매칭 기준.
    pub name: String,
    /// `CGDisplayCreateUUIDFromDisplayID` 문자열. 대소문자 무시 비교. 우선 매칭.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// 이 모니터에 할당할 workspace 이름 목록.
    #[serde(default)]
    pub workspaces: Vec<String>,
    /// 이 모니터에 고정할 앱 bundle id 목록 (배치는 M4 part 2 예정).
    #[serde(default)]
    pub apps: Vec<String>,
}

fn hotkey(s: &str) -> Hotkey {
    s.parse().expect("built-in default hotkey must parse")
}
