//! FlashSpace `profiles.json` 의 workspace 정의를 [`WorkspaceItem`] + [`Monitor`] 로 옮긴다.
//!
//! FlashSpace 소스는 GPL 이라 참고하지 않고, 실제 파일 구조(`profiles[].workspaces[]`)만 보고 읽는다.
//! 쓰지 않는 field(`id`, `iconPath` 등)는 무시한다.

use serde::Deserialize;

use crate::{Hotkey, Monitor, WorkspaceItem};

#[derive(Debug, Deserialize)]
struct ProfilesFile {
    profiles: Vec<Profile>,
}

#[derive(Debug, Deserialize)]
struct Profile {
    name: String,
    #[serde(default)]
    workspaces: Vec<FsWorkspace>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FsWorkspace {
    name: String,
    #[serde(default)]
    display: Option<String>,
    #[serde(default)]
    shortcut: Option<String>,
    #[serde(default)]
    symbol_icon_name: Option<String>,
    #[serde(default)]
    open_apps_on_activation: bool,
    #[serde(default)]
    apps: Vec<FsApp>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FsApp {
    bundle_identifier: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("invalid profiles.json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("profiles.json has no profiles")]
    NoProfiles,
    #[error("profile {wanted:?} not found (available: {available})")]
    ProfileNotFound { wanted: String, available: String },
    #[error("workspace {workspace:?}: {source}")]
    Shortcut {
        workspace: String,
        #[source]
        source: crate::ParseHotkeyError,
    },
}

/// FlashSpace import 결과.
///
/// workspace 들은 [`items`] 에, FlashSpace 의 `display` 설정은 display 이름으로
/// 그룹핑한 [`monitors`] 로 변환된다. 첫 등장 순서를 유지한다.
#[derive(Debug)]
pub struct ImportResult {
    pub items: Vec<WorkspaceItem>,
    /// display 이름별로 묶인 모니터 설정 (uuid = None, apps = []).
    pub monitors: Vec<Monitor>,
}

/// `profile` 이 `None` 이면 첫 번째 profile 을 쓴다.
pub fn import_profiles(json: &str, profile: Option<&str>) -> Result<ImportResult, ImportError> {
    let file: ProfilesFile = serde_json::from_str(json)?;
    let picked = match profile {
        None => file.profiles.first().ok_or(ImportError::NoProfiles)?,
        Some(wanted) => file
            .profiles
            .iter()
            .find(|p| p.name == wanted)
            .ok_or_else(|| ImportError::ProfileNotFound {
                wanted: wanted.to_owned(),
                available: file
                    .profiles
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            })?,
    };

    // workspace 목록과 각 항목의 display 이름을 병렬로 수집한다.
    let mut items: Vec<WorkspaceItem> = Vec::with_capacity(picked.workspaces.len());
    // display 이름 → 속한 workspace 이름 목록 (등장 순서 보존).
    let mut display_order: Vec<String> = Vec::new();
    let mut display_to_ws: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    for ws in &picked.workspaces {
        let shortcut = non_empty(ws.shortcut.as_deref())
            .map(str::parse::<Hotkey>)
            .transpose()
            .map_err(|source| ImportError::Shortcut {
                workspace: ws.name.clone(),
                source,
            })?;
        let item = WorkspaceItem {
            name: ws.name.clone(),
            icon: non_empty(ws.symbol_icon_name.as_deref()).map(str::to_owned),
            shortcut,
            open_apps_on_activation: ws.open_apps_on_activation,
            apps: ws
                .apps
                .iter()
                .filter_map(|a| non_empty(a.bundle_identifier.as_deref()))
                .map(str::to_owned)
                .collect(),
        };

        // display 이름이 있으면 모니터 그룹에 추가한다.
        if let Some(display_name) = non_empty(ws.display.as_deref()) {
            let ws_name = ws.name.clone();
            if let Some(existing) = display_to_ws.get_mut(display_name) {
                existing.push(ws_name);
            } else {
                display_order.push(display_name.to_owned());
                display_to_ws.insert(display_name.to_owned(), vec![ws_name]);
            }
        }

        items.push(item);
    }

    // display_order 순서로 Monitor 목록 구성.
    let monitors: Vec<Monitor> = display_order
        .iter()
        .map(|name| Monitor {
            name: name.clone(),
            uuid: None,
            workspaces: display_to_ws[name].clone(),
            apps: Vec::new(),
        })
        .collect();

    Ok(ImportResult { items, monitors })
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 실제 profiles.json 과 같은 모양의 가짜 데이터
    const FIXTURE: &str = r#"{
      "profiles": [
        {
          "id": "00000000-0000-0000-0000-000000000001",
          "name": "Default",
          "workspaces": [
            {
              "id": "00000000-0000-0000-0000-00000000000a",
              "name": "Web",
              "display": "Built-in Retina Display",
              "shortcut": "ctrl+shift+b",
              "symbolIconName": "safari",
              "openAppsOnActivation": false,
              "apps": [
                { "bundleIdentifier": "com.example.browser", "iconPath": "/x.icns", "name": "Browser" },
                { "bundleIdentifier": "", "name": "Broken" }
              ]
            },
            { "name": "Empty", "display": "", "apps": [] }
          ]
        },
        { "name": "Travel", "workspaces": [{ "name": "Only", "shortcut": "opt+1", "apps": [] }] }
      ]
    }"#;

    #[test]
    fn imports_first_profile_by_default() {
        let result = import_profiles(FIXTURE, None).unwrap();
        assert_eq!(result.items.len(), 2);
        let web = &result.items[0];
        assert_eq!(web.name, "Web");
        assert_eq!(web.icon.as_deref(), Some("safari"));
        assert_eq!(web.shortcut.unwrap().to_string(), "ctrl+shift+b");
        assert_eq!(web.apps, ["com.example.browser"]);
        assert_eq!(result.items[1].shortcut, None);
        // display 없는 "Empty" workspace → monitors 에 들어가지 않음
        assert_eq!(result.monitors.len(), 1);
        assert_eq!(result.monitors[0].name, "Built-in Retina Display");
        assert_eq!(result.monitors[0].workspaces, ["Web"]);
        assert!(result.monitors[0].uuid.is_none());
    }

    #[test]
    fn imports_named_profile() {
        let result = import_profiles(FIXTURE, Some("Travel")).unwrap();
        assert_eq!(result.items[0].shortcut.unwrap().to_string(), "opt+1");
        // display 없음 → monitors 비어 있어야 함
        assert_eq!(result.monitors, []);
    }

    #[test]
    fn unknown_profile_lists_available() {
        let err = import_profiles(FIXTURE, Some("Nope")).unwrap_err();
        assert_eq!(
            err.to_string(),
            r#"profile "Nope" not found (available: Default, Travel)"#
        );
    }

    #[test]
    fn bad_shortcut_names_the_workspace() {
        let json =
            r#"{"profiles":[{"name":"P","workspaces":[{"name":"W","shortcut":"hyper+x"}]}]}"#;
        let err = import_profiles(json, None).unwrap_err();
        assert!(
            err.to_string()
                .starts_with(r#"workspace "W": unknown modifier"#),
            "{err}"
        );
    }

    #[test]
    fn groups_workspaces_by_display_in_order_of_first_appearance() {
        let json = r#"{
          "profiles":[{"name":"P","workspaces":[
            {"name":"A","display":"Screen1","apps":[]},
            {"name":"B","display":"Screen2","apps":[]},
            {"name":"C","display":"Screen1","apps":[]}
          ]}]
        }"#;
        let result = import_profiles(json, None).unwrap();
        assert_eq!(result.monitors.len(), 2);
        assert_eq!(result.monitors[0].name, "Screen1");
        assert_eq!(result.monitors[0].workspaces, ["A", "C"]);
        assert_eq!(result.monitors[1].name, "Screen2");
        assert_eq!(result.monitors[1].workspaces, ["B"]);
    }
}
