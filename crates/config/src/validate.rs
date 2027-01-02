use std::collections::HashMap;
use std::fmt;

use crate::{Config, Hotkey};

/// 문법(TOML·색상·hotkey 형식)은 deserialize 단계에서 걸러지고, 여기서는
/// field 사이의 관계와 값 범위를 본다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    /// `workspace.items[2].name` 같은 field 경로
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// 이 config 는 적용하지 않는다
    Error,
    /// 적용하지만 의도와 다를 수 있다
    Warning,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(f, "{sev} at {}: {}", self.path, self.message)
    }
}

/// border 두께 상한. 이보다 두꺼우면 사실상 오타다.
const MAX_BORDER_WIDTH: f64 = 64.0;

impl Config {
    pub fn validate(&self) -> Vec<Issue> {
        let mut issues: Vec<Issue> = Vec::new();

        let width = self.border.width;
        if !(width > 0.0 && width <= MAX_BORDER_WIDTH) {
            issues.push(Issue {
                severity: Severity::Error,
                path: "border.width".into(),
                message: format!("must be in (0, {MAX_BORDER_WIDTH}], got {width}"),
            });
        }

        let mut seen_hotkeys: HashMap<Hotkey, String> = HashMap::new();
        for (path, key) in self.hotkeys() {
            if let Some(first) = seen_hotkeys.get(&key) {
                issues.push(Issue {
                    severity: Severity::Error,
                    path,
                    message: format!("{key} is already bound by {first}"),
                });
            } else {
                seen_hotkeys.insert(key, path);
            }
        }

        let mut seen_names: HashMap<&str, usize> = HashMap::new();
        for (i, item) in self.workspace.items.iter().enumerate() {
            let path = format!("workspace.items[{i}].name");
            let name = item.name.trim();
            if name.is_empty() {
                issues.push(Issue {
                    severity: Severity::Error,
                    path,
                    message: "must not be empty".into(),
                });
            } else if let Some(first) = seen_names.insert(name, i) {
                issues.push(Issue {
                    severity: Severity::Error,
                    path,
                    message: format!("{name:?} duplicates workspace.items[{first}]"),
                });
            }
        }

        let mut seen_apps: HashMap<&str, usize> = HashMap::new();
        for (i, item) in self.workspace.items.iter().enumerate() {
            if item.apps.is_empty() {
                issues.push(Issue {
                    severity: Severity::Warning,
                    path: format!("workspace.items[{i}].apps"),
                    message: "no apps assigned".into(),
                });
            }
            for (j, app) in item.apps.iter().enumerate() {
                if let Some(first) = seen_apps.insert(app, i) {
                    issues.push(Issue {
                        severity: Severity::Warning,
                        path: format!("workspace.items[{i}].apps[{j}]"),
                        message: format!("{app} is also assigned to workspace.items[{first}]"),
                    });
                }
            }
        }

        // ── monitors 검증 ──────────────────────────────────────────────────
        self.validate_monitors(&mut issues);

        issues
    }

    /// monitors 섹션 검증.
    fn validate_monitors(&self, issues: &mut Vec<Issue>) {
        let ws_name_set: std::collections::HashSet<&str> = self
            .workspace
            .items
            .iter()
            .map(|w| w.name.as_str())
            .collect();

        let mut seen_uuids: HashMap<&str, usize> = HashMap::new();
        let mut ws_to_monitor: HashMap<&str, usize> = HashMap::new();
        let mut monitor_app_to_monitor: HashMap<&str, usize> = HashMap::new();

        for (mi, mon) in self.monitors.iter().enumerate() {
            // uuid 중복 검사
            if let Some(uuid) = &mon.uuid {
                let u = uuid.as_str();
                if let Some(first) = seen_uuids.insert(u, mi) {
                    issues.push(Issue {
                        severity: Severity::Error,
                        path: format!("monitors[{mi}].uuid"),
                        message: format!("{u:?} duplicates monitors[{first}].uuid"),
                    });
                }
            }

            // workspaces 검사: 존재 여부 + 중복 할당
            for (wi, ws_name) in mon.workspaces.iter().enumerate() {
                if !ws_name_set.contains(ws_name.as_str()) {
                    issues.push(Issue {
                        severity: Severity::Error,
                        path: format!("monitors[{mi}].workspaces[{wi}]"),
                        message: format!("{ws_name:?} 는 workspace.items 에 없음"),
                    });
                } else if let Some(first) = ws_to_monitor.insert(ws_name.as_str(), mi) {
                    issues.push(Issue {
                        severity: Severity::Error,
                        path: format!("monitors[{mi}].workspaces[{wi}]"),
                        message: format!("{ws_name:?} 는 이미 monitors[{first}] 에 할당됨"),
                    });
                }
            }

            // apps 중복 검사 (다른 monitor 와 겹치지 않아야 함)
            for (ai, app) in mon.apps.iter().enumerate() {
                if let Some(first) = monitor_app_to_monitor.insert(app.as_str(), mi) {
                    issues.push(Issue {
                        severity: Severity::Error,
                        path: format!("monitors[{mi}].apps[{ai}]"),
                        message: format!("{app} 는 이미 monitors[{first}].apps 에 있음"),
                    });
                }
            }
        }
    }

    /// 이 config 가 등록하는 모든 전역 hotkey 와 field 경로.
    pub fn hotkeys(&self) -> Vec<(String, Hotkey)> {
        let f = &self.focus;
        let mut keys: Vec<(String, Hotkey)> = [
            ("focus.left", f.left),
            ("focus.down", f.down),
            ("focus.up", f.up),
            ("focus.right", f.right),
            ("focus.next_window", f.next_window),
            ("focus.prev_window", f.prev_window),
            ("focus.toggle_floating", f.toggle_floating),
            ("workspace.switcher", self.workspace.switcher),
        ]
        .into_iter()
        .map(|(p, k)| (p.to_owned(), k))
        .collect();
        keys.extend(
            self.workspace
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    item.shortcut
                        .map(|k| (format!("workspace.items[{i}].shortcut"), k))
                }),
        );
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Monitor, WorkspaceItem};

    fn item(name: &str, shortcut: Option<&str>, apps: &[&str]) -> WorkspaceItem {
        WorkspaceItem {
            name: name.into(),
            icon: None,
            shortcut: shortcut.map(|s| s.parse().unwrap()),
            open_apps_on_activation: false,
            apps: apps.iter().map(|&a| a.to_owned()).collect(),
        }
    }

    fn mon(name: &str, uuid: Option<&str>, workspaces: &[&str], apps: &[&str]) -> Monitor {
        Monitor {
            name: name.into(),
            uuid: uuid.map(str::to_owned),
            workspaces: workspaces.iter().map(|&s| s.to_owned()).collect(),
            apps: apps.iter().map(|&s| s.to_owned()).collect(),
        }
    }

    fn paths(issues: &[Issue], severity: Severity) -> Vec<&str> {
        issues
            .iter()
            .filter(|i| i.severity == severity)
            .map(|i| i.path.as_str())
            .collect()
    }

    #[test]
    fn default_is_valid() {
        assert_eq!(Config::default().validate(), []);
    }

    #[test]
    fn rejects_out_of_range_width() {
        for width in [0.0, -1.0, f64::NAN, f64::INFINITY, 100.0] {
            let mut c = Config::default();
            c.border.width = width;
            assert_eq!(
                paths(&c.validate(), Severity::Error),
                ["border.width"],
                "{width}"
            );
        }
    }

    #[test]
    fn rejects_hotkey_bound_twice_even_if_spelled_differently() {
        let mut c = Config::default();
        c.workspace.items = vec![item(
            "Coding",
            Some("shift+control+H"),
            &["com.mitchellh.ghostty"],
        )];
        let issues = c.validate();
        assert_eq!(
            paths(&issues, Severity::Error),
            ["workspace.items[0].shortcut"]
        );
        assert!(issues[0].message.contains("focus.left"), "{}", issues[0]);
    }

    #[test]
    fn rejects_empty_and_duplicate_workspace_names() {
        let mut c = Config::default();
        c.workspace.items = vec![
            item("Web", None, &["a"]),
            item(" ", None, &["b"]),
            item("Web", None, &["c"]),
        ];
        assert_eq!(
            paths(&c.validate(), Severity::Error),
            ["workspace.items[1].name", "workspace.items[2].name"]
        );
    }

    #[test]
    fn warns_on_empty_or_shared_apps() {
        let mut c = Config::default();
        c.workspace.items = vec![
            item("A", None, &["x"]),
            item("B", None, &[]),
            item("C", None, &["x"]),
        ];
        let issues = c.validate();
        assert_eq!(paths(&issues, Severity::Error), Vec::<&str>::new());
        assert_eq!(
            paths(&issues, Severity::Warning),
            ["workspace.items[1].apps", "workspace.items[2].apps[0]"]
        );
    }

    // ── monitors 검증 테스트 ──────────────────────────────────────────────────

    #[test]
    fn monitors_rejects_unknown_workspace_name() {
        let mut c = Config::default();
        c.workspace.items = vec![item("A", None, &["x"])];
        c.monitors = vec![mon("Main", None, &["A", "Ghost"], &[])];
        let issues = c.validate();
        assert_eq!(
            paths(&issues, Severity::Error),
            ["monitors[0].workspaces[1]"]
        );
    }

    #[test]
    fn monitors_rejects_workspace_listed_in_two_monitors() {
        let mut c = Config::default();
        c.workspace.items = vec![item("A", None, &["x"])];
        c.monitors = vec![
            mon("Primary", None, &["A"], &[]),
            mon("Secondary", None, &["A"], &[]),
        ];
        let issues = c.validate();
        assert_eq!(
            paths(&issues, Severity::Error),
            ["monitors[1].workspaces[0]"]
        );
    }

    #[test]
    fn monitors_rejects_same_app_in_two_monitors() {
        let c = Config {
            monitors: vec![
                mon("Primary", None, &[], &["com.example.app"]),
                mon("Secondary", None, &[], &["com.example.app"]),
            ],
            ..Config::default()
        };
        let issues = c.validate();
        assert_eq!(paths(&issues, Severity::Error), ["monitors[1].apps[0]"]);
    }

    #[test]
    fn monitors_rejects_duplicate_uuid() {
        let c = Config {
            monitors: vec![
                mon("Primary", Some("AABBCC"), &[], &[]),
                mon("Secondary", Some("AABBCC"), &[], &[]),
            ],
            ..Config::default()
        };
        let issues = c.validate();
        assert_eq!(paths(&issues, Severity::Error), ["monitors[1].uuid"]);
    }

    #[test]
    fn monitors_valid_config_passes() {
        let mut c = Config::default();
        c.workspace.items = vec![item("A", None, &["x"]), item("B", None, &["y"])];
        c.monitors = vec![
            mon("Primary", Some("uuid-1"), &["A"], &["com.example.a"]),
            mon("Secondary", Some("uuid-2"), &["B"], &["com.example.b"]),
        ];
        // 경고(workspace apps 없음 아님)만 남고 error 없어야 함
        let issues = c.validate();
        assert!(paths(&issues, Severity::Error).is_empty(), "{issues:?}");
    }
}
