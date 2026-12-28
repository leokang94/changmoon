use std::fmt;

use toml::Value;

use crate::Config;

/// 두 config 사이에서 바뀐 leaf 하나.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// `border.width`, `workspace.items[1].apps` 같은 field 경로
    pub path: String,
    /// `None` 이면 새로 생긴 값
    pub old: Option<Value>,
    /// `None` 이면 사라진 값
    pub new: Option<Value>,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |v: &Option<Value>| {
            v.as_ref()
                .map_or_else(|| "(none)".to_owned(), Value::to_string)
        };
        write!(
            f,
            "{}: {} -> {}",
            self.path,
            show(&self.old),
            show(&self.new)
        )
    }
}

impl Config {
    /// `self` 에서 `new` 로 바뀐 field 목록. 순서는 schema 순서를 따른다.
    ///
    /// table 과 table 배열(`workspace.items`)은 원소 단위로 내려가고, 그 외 배열은 통째로 비교한다.
    pub fn diff(&self, new: &Self) -> Vec<Change> {
        let mut changes = Vec::new();
        walk(
            String::new(),
            Some(&to_value(self)),
            Some(&to_value(new)),
            &mut changes,
        );
        changes
    }
}

fn to_value(config: &Config) -> Value {
    Value::try_from(config).expect("Config always serializes to a TOML table")
}

fn walk(path: String, old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    match (old, new) {
        (Some(Value::Table(a)), Some(Value::Table(b))) => {
            for (key, va) in a {
                walk(join(key), Some(va), b.get(key), out);
            }
            for (key, vb) in b.iter().filter(|(k, _)| !a.contains_key(*k)) {
                walk(join(key), None, Some(vb), out);
            }
        }
        (Some(Value::Array(a)), Some(Value::Array(b)))
            if is_table_array(a) && is_table_array(b) =>
        {
            for i in 0..a.len().max(b.len()) {
                walk(format!("{path}[{i}]"), a.get(i), b.get(i), out);
            }
        }
        (a, b) if a != b => out.push(Change {
            path,
            old: a.cloned(),
            new: b.cloned(),
        }),
        _ => {}
    }
}

fn is_table_array(values: &[Value]) -> bool {
    values.iter().all(Value::is_table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Config {
        Config::from_toml_str(s).unwrap()
    }

    fn paths(changes: &[Change]) -> Vec<&str> {
        changes.iter().map(|c| c.path.as_str()).collect()
    }

    #[test]
    fn identical_configs_have_no_changes() {
        assert_eq!(Config::default().diff(&Config::default()), []);
    }

    #[test]
    fn reports_leaf_changes_with_old_and_new() {
        let new = parse("[border]\nwidth = 6.0\nactive_color = \"#FF0000\"\n");
        let changes = Config::default().diff(&new);
        assert_eq!(paths(&changes), ["border.active_color", "border.width"]);
        assert_eq!(changes[1].to_string(), "border.width: 10.0 -> 6.0");
    }

    #[test]
    fn descends_into_workspace_items() {
        let old = parse("[[workspace.items]]\nname = \"A\"\napps = [\"x\"]\n");
        let new = parse(
            "[[workspace.items]]\nname = \"A\"\napps = [\"x\", \"y\"]\n\
             [[workspace.items]]\nname = \"B\"\n",
        );
        let changes = old.diff(&new);
        assert_eq!(
            paths(&changes),
            ["workspace.items[0].apps", "workspace.items[1]"]
        );
        assert_eq!(changes[1].old, None);
        // 반대 방향이면 사라진 것으로 나온다
        assert_eq!(new.diff(&old)[1].new, None);
    }

    #[test]
    fn optional_field_added_is_reported() {
        let old = parse("[[workspace.items]]\nname = \"A\"\n");
        let new = parse("[[workspace.items]]\nname = \"A\"\nicon = \"safari\"\n");
        assert_eq!(paths(&old.diff(&new)), ["workspace.items[0].icon"]);
    }
}
