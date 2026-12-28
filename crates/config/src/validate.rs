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
        let level = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(f, "{level}: {}: {}", self.path, self.message)
    }
}

/// border 두께 상한. 이보다 두꺼우면 사실상 오타다.
const MAX_BORDER_WIDTH: f64 = 64.0;

impl Config {
    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut error = |path: String, message: String| {
            issues.push(Issue {
                severity: Severity::Error,
                path,
                message,
            });
        };

        let width = self.border.width;
        if !(width > 0.0 && width <= MAX_BORDER_WIDTH) {
            error(
                "border.width".into(),
                format!("must be in (0, {MAX_BORDER_WIDTH}], got {width}"),
            );
        }

        let mut seen_hotkeys: HashMap<Hotkey, String> = HashMap::new();
        for (path, key) in self.hotkeys() {
            if let Some(first) = seen_hotkeys.get(&key) {
                error(path, format!("{key} is already bound by {first}"));
            } else {
                seen_hotkeys.insert(key, path);
            }
        }

        let mut seen_names: HashMap<&str, usize> = HashMap::new();
        for (i, item) in self.workspace.items.iter().enumerate() {
            let path = format!("workspace.items[{i}].name");
            let name = item.name.trim();
            if name.is_empty() {
                error(path, "must not be empty".into());
            } else if let Some(first) = seen_names.insert(name, i) {
                error(
                    path,
                    format!("{name:?} duplicates workspace.items[{first}]"),
                );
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

        issues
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
    use crate::WorkspaceItem;

    fn item(name: &str, shortcut: Option<&str>, apps: &[&str]) -> WorkspaceItem {
        WorkspaceItem {
            name: name.into(),
            icon: None,
            shortcut: shortcut.map(|s| s.parse().unwrap()),
            display: None,
            open_apps_on_activation: false,
            apps: apps.iter().map(|&a| a.to_owned()).collect(),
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
}
