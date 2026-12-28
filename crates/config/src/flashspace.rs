//! FlashSpace `profiles.json` 의 workspace 정의를 [`WorkspaceItem`] 으로 옮긴다.
//!
//! FlashSpace 소스는 GPL 이라 참고하지 않고, 실제 파일 구조(`profiles[].workspaces[]`)만 보고 읽는다.
//! 쓰지 않는 field(`id`, `iconPath` 등)는 무시한다.

use serde::Deserialize;

use crate::{Hotkey, WorkspaceItem};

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

/// `profile` 이 `None` 이면 첫 번째 profile 을 쓴다.
pub fn import_profiles(
    json: &str,
    profile: Option<&str>,
) -> Result<Vec<WorkspaceItem>, ImportError> {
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

    picked
        .workspaces
        .iter()
        .map(|ws| {
            let shortcut = non_empty(ws.shortcut.as_deref())
                .map(str::parse::<Hotkey>)
                .transpose()
                .map_err(|source| ImportError::Shortcut {
                    workspace: ws.name.clone(),
                    source,
                })?;
            Ok(WorkspaceItem {
                name: ws.name.clone(),
                icon: non_empty(ws.symbol_icon_name.as_deref()).map(str::to_owned),
                shortcut,
                display: non_empty(ws.display.as_deref()).map(str::to_owned),
                open_apps_on_activation: ws.open_apps_on_activation,
                apps: ws
                    .apps
                    .iter()
                    .filter_map(|a| non_empty(a.bundle_identifier.as_deref()))
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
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
        let items = import_profiles(FIXTURE, None).unwrap();
        assert_eq!(items.len(), 2);
        let web = &items[0];
        assert_eq!(web.name, "Web");
        assert_eq!(web.icon.as_deref(), Some("safari"));
        assert_eq!(web.shortcut.unwrap().to_string(), "ctrl+shift+b");
        assert_eq!(web.display.as_deref(), Some("Built-in Retina Display"));
        assert_eq!(web.apps, ["com.example.browser"]);
        assert_eq!(items[1].display, None);
        assert_eq!(items[1].shortcut, None);
    }

    #[test]
    fn imports_named_profile() {
        let items = import_profiles(FIXTURE, Some("Travel")).unwrap();
        assert_eq!(items[0].shortcut.unwrap().to_string(), "opt+1");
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
}
