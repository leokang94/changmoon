//! config.toml 의 특정 필드를 in-place 수정한다.
//!
//! [`toml_edit`] 를 사용해 주석·포매팅을 보존한다.

use std::io;
use std::path::Path;

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value};

// ─── 원자적 쓰기 ──────────────────────────────────────────────────

/// 파일을 원자적으로 쓴다 (임시 파일 → rename).
fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    if !dir.as_os_str().is_empty() && !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("cfg");
    let tmp = dir.join(format!(".{}_{}.tmp", stem, std::process::id()));
    std::fs::write(&tmp, content.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// TOML 문자열을 파싱한다. 실패하면 `InvalidData` 오류.
fn parse_doc(raw: &str) -> io::Result<DocumentMut> {
    raw.parse().map_err(|e: toml_edit::TomlError| {
        io::Error::new(io::ErrorKind::InvalidData, format!("TOML 파싱 오류: {e}"))
    })
}

// ─── 값 비교 / 업데이트 helpers ───────────────────────────────────

/// 두 `Value` 의 **내용** (decor 제외)이 같은지 비교한다.
fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(af), Value::String(bf)) => af.value() == bf.value(),
        (Value::Integer(af), Value::Integer(bf)) => af.value() == bf.value(),
        // 0.0 과 -0.0 처럼 비트가 다르면 다른 값으로 본다 (다시 쓰는 것뿐이라 무해하다).
        (Value::Float(af), Value::Float(bf)) => af.value().to_bits() == bf.value().to_bits(),
        (Value::Boolean(af), Value::Boolean(bf)) => af.value() == bf.value(),
        (Value::Array(aa), Value::Array(ba)) => {
            aa.len() == ba.len() && aa.iter().zip(ba.iter()).all(|(a, b)| values_equal(a, b))
        }
        _ => false,
    }
}

/// 두 `Item` 의 **값** (decor 제외)이 같은지 비교한다.
fn item_value_equal(a: &Item, b: &Item) -> bool {
    match (a.as_value(), b.as_value()) {
        (Some(av), Some(bv)) => values_equal(av, bv),
        _ => false,
    }
}

/// `existing` 값을 `new` 로 업데이트하되, 기존 decor (인라인 주석 등)는 보존한다.
fn update_item(existing: &mut Item, new: &Item) {
    if let (Item::Value(ev), Item::Value(nv)) = (existing, new) {
        let old_decor = ev.decor().clone();
        *ev = nv.clone();
        *ev.decor_mut() = old_decor;
    }
}

// ─── 테이블 병합 helpers ──────────────────────────────────────────

/// `new_table` 의 스칼라 키들을 `existing` 에 병합한다.
///
/// - 키가 있으면: 값이 달라진 경우에만 업데이트 (key decor + inline comment 보존).
/// - 키가 없으면: `default_table` 의 값과 다를 때만 추가.
/// - `skip_keys` 에 속한 키는 건너뛴다 (array of tables 는 별도 처리).
fn merge_table_scalars(
    existing: &mut Table,
    new_table: &Table,
    default_table: Option<&Table>,
    skip_keys: &[&str],
) {
    for (key, new_val) in new_table {
        if skip_keys.contains(&key) {
            continue;
        }
        if let Some(ev) = existing.get_mut(key) {
            if !item_value_equal(ev, new_val) {
                update_item(ev, new_val);
            }
        } else {
            let default_val = default_table.and_then(|t| t.get(key));
            let is_default = default_val.is_some_and(|dv| item_value_equal(dv, new_val));
            if !is_default {
                existing[key] = new_val.clone();
            }
        }
    }
}

/// array of tables 항목 하나를 병합한다.
///
/// - `new_entry` 에 없는 키는 `existing` 에서 제거 (`skip_serializing_if` 처리).
/// - `new_entry` 에 있는 키는 업데이트 또는 추가. 단 파일에 없던 키의 값이 빈 배열이면 추가하지 않는다.
///   항목의 배열 field 는 모두 `#[serde(default)]` 라 빈 배열과 생략이 같은 값이다.
fn merge_aot_entry(existing: &mut Table, new_entry: &Table) {
    // new_entry 에 없는 키 제거
    let to_remove: Vec<String> = existing
        .iter()
        .filter(|(k, _)| !new_entry.contains_key(k))
        .map(|(k, _)| k.to_string())
        .collect();
    for k in &to_remove {
        existing.remove(k.as_str());
    }
    // 업데이트 / 추가
    for (key, new_val) in new_entry {
        if let Some(ev) = existing.get_mut(key) {
            if !item_value_equal(ev, new_val) {
                update_item(ev, new_val);
            }
        } else if new_val
            .as_value()
            .and_then(Value::as_array)
            .is_none_or(|a| !a.is_empty())
        {
            existing[key] = new_val.clone();
        }
    }
}

/// array of tables 항목 목록을 `name` 으로 매칭해 병합한다.
///
/// - 기존에 있는 항목: decor 보존한 채 내용 업데이트.
/// - 새로운 항목: 뒤에 추가.
/// - 제거된 항목: 뺀다.
/// - 결과 순서: `new_entries` 기준.
///
/// `toml_edit` 는 table 을 문서 안 `position` 순으로 출력하므로, 기존 항목이 옛 위치를 들고 있으면
/// 순서를 바꿔도 옛 순서로 나온다. 그래서 결과 항목 모두에 첫 기존 항목의 위치를 준다.
/// 출력 정렬은 stable 이라 같은 위치끼리는 배열 순서를 따른다.
fn merge_aot_by_name(mut existing: Vec<Table>, new_entries: Vec<Table>) -> Vec<Table> {
    let slot = existing.iter().filter_map(Table::position).min();
    let mut result = Vec::with_capacity(new_entries.len());
    for new_entry in new_entries {
        let name = new_entry.get("name").and_then(Item::as_str).unwrap_or("");
        let pos = existing
            .iter()
            .position(|t| t.get("name").and_then(Item::as_str) == Some(name));
        // 기존 항목이면 decor 포함 그대로, 아니면 새 table.
        let mut merged = pos.map_or_else(Table::new, |pos| existing.remove(pos));
        merge_aot_entry(&mut merged, &new_entry);
        if let Some(slot) = slot {
            merged.set_position(slot);
        }
        result.push(merged);
    }
    result
}

// ─── 섹션별 적용 ─────────────────────────────────────────────────

/// `[section]` 테이블을 병합한다. 섹션이 없으면 non-default 키가 있을 때만 생성.
fn apply_table_section(
    doc: &mut DocumentMut,
    new_doc: &DocumentMut,
    def_doc: &DocumentMut,
    section: &str,
    skip_keys: &[&str],
) {
    let new_t = new_doc.get(section).and_then(|i| i.as_table());
    let def_t = def_doc.get(section).and_then(|i| i.as_table());

    if doc.contains_key(section) {
        // 기존 섹션 in-place 업데이트
        if let (Some(nw), Some(dw)) = (new_t, def_t)
            && let Some(existing) = doc[section].as_table_mut()
        {
            merge_table_scalars(existing, nw, Some(dw), skip_keys);
        }
    } else if let (Some(nw), Some(dw)) = (new_t, def_t) {
        // 섹션 없음 → non-default 키가 있을 때만 생성
        let has_non_default = nw
            .iter()
            .filter(|(k, _)| !skip_keys.contains(k))
            .any(|(k, v)| dw.get(k).is_none_or(|dv| !item_value_equal(dv, v)));
        if has_non_default {
            doc[section] = Item::Table(Table::new());
            if let Some(existing) = doc[section].as_table_mut() {
                merge_table_scalars(existing, nw, Some(dw), skip_keys);
            }
        }
    }
}

/// `[[workspace.items]]` 를 병합한다.
fn apply_workspace_items(doc: &mut DocumentMut, new_doc: &DocumentMut) {
    // 새 항목 수집
    let new_items: Vec<Table> = new_doc
        .get("workspace")
        .and_then(|i| i.as_table())
        .and_then(|t| t.get("items"))
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| aot.iter().cloned().collect())
        .unwrap_or_default();

    // 기존 항목 수집
    let existing_items: Vec<Table> = doc
        .get("workspace")
        .and_then(|i| i.as_table())
        .and_then(|t| t.get("items"))
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| aot.iter().cloned().collect())
        .unwrap_or_default();

    let merged = merge_aot_by_name(existing_items, new_items);

    // 항목이 있으면 workspace 테이블 확보
    if !merged.is_empty() && !doc.contains_key("workspace") {
        let mut ws = Table::new();
        ws.set_implicit(true); // [workspace] 헤더는 스칼라가 있을 때만 출력
        doc["workspace"] = Item::Table(ws);
    }

    if let Some(ws) = doc["workspace"].as_table_mut() {
        if merged.is_empty() {
            ws.remove("items");
        } else {
            let mut aot = ArrayOfTables::new();
            for t in merged {
                aot.push(t);
            }
            ws["items"] = Item::ArrayOfTables(aot);
        }
    }
}

/// `[[monitors]]` 를 병합한다.
fn apply_monitors(doc: &mut DocumentMut, new_doc: &DocumentMut) {
    let new_monitors: Vec<Table> = new_doc
        .get("monitors")
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| aot.iter().cloned().collect())
        .unwrap_or_default();

    let existing_monitors: Vec<Table> = doc
        .get("monitors")
        .and_then(|i| i.as_array_of_tables())
        .map(|aot| aot.iter().cloned().collect())
        .unwrap_or_default();

    let merged = merge_aot_by_name(existing_monitors, new_monitors);

    if merged.is_empty() {
        doc.remove("monitors");
    } else {
        let mut aot = ArrayOfTables::new();
        for t in merged {
            aot.push(t);
        }
        doc["monitors"] = Item::ArrayOfTables(aot);
    }
}

// ─── 공개 API ────────────────────────────────────────────────────

/// `workspace.floating_apps` 에서 `bundle_id` 의 존재 여부를 `floating` 으로 설정한다.
///
/// 파일이 없으면 최소한의 내용으로 새로 만든다. 주석과 포매팅은 보존된다.
/// 쓰기는 임시 파일 → rename 으로 원자적으로 수행한다.
///
/// 반환값: 적용 후 floating 여부 (`floating` 인자와 동일).
///
/// # Errors
/// 파일 읽기·파싱·쓰기 실패 시 오류 반환.
pub fn set_floating_app(path: &Path, bundle_id: &str, floating: bool) -> io::Result<bool> {
    let raw = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };

    let mut doc = parse_doc(&raw)?;

    // [workspace] 테이블 확보.
    if !doc.contains_key("workspace") {
        doc["workspace"] = Item::Table(Table::new());
    }
    let ws = doc["workspace"]
        .as_table_mut()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "workspace 가 테이블이 아님"))?;

    // floating_apps 배열 확보.
    if !ws.contains_key("floating_apps") {
        ws["floating_apps"] = Item::Value(Value::Array(Array::new()));
    }
    let arr = ws["floating_apps"].as_array_mut().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "floating_apps 가 배열이 아님")
    })?;

    // 현재 목록에서 bundle_id 위치 확인.
    let pos = arr.iter().position(|v| v.as_str() == Some(bundle_id));

    match (floating, pos) {
        (true, None) => {
            arr.push(bundle_id);
        }
        (false, Some(idx)) => {
            arr.remove(idx);
        }
        _ => { /* 이미 원하는 상태 */ }
    }

    atomic_write(path, &doc.to_string())?;
    Ok(floating)
}

/// `config` 전체를 `path` 에 저장한다. 기존 파일의 주석·서식·key 순서는 가능한 한 보존한다.
///
/// ## 병합 규칙
/// - 파일에 **있는** 키: 항상 유지하고 새 값으로 업데이트. inline 주석·decor 보존.
/// - 파일에 **없는** 키: `Config::default()` 와 다를 때만 추가.
/// - `[[workspace.items]]` / `[[monitors]]`: `name` 으로 매칭. 순서는 `config` 기준,
///   매칭된 항목은 기존 decor 보존. optional 필드가 None/default 면 제거.
///
/// ## 불변조건
/// `Config::from_toml_str(&written_content) == *config`
///
/// # Errors
/// 파일 읽기·파싱·쓰기 실패 시 오류 반환.
pub fn save_config(path: &Path, config: &crate::Config) -> io::Result<()> {
    let raw = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };

    let mut doc = parse_doc(&raw)?;

    // serde 직렬화 결과를 ground-truth 로 사용 (타입·문자열 포맷이 항상 올바름)
    let new_str = toml::to_string(config).expect("Config 직렬화 실패");
    let new_doc: DocumentMut = new_str.parse().expect("Config 직렬화 결과 파싱 실패");

    let def_str =
        toml::to_string(&crate::Config::default()).expect("Config::default() 직렬화 실패");
    let def_doc: DocumentMut = def_str
        .parse()
        .expect("Config::default() 직렬화 결과 파싱 실패");

    // [border]
    apply_table_section(&mut doc, &new_doc, &def_doc, "border", &[]);

    // [focus]
    apply_table_section(&mut doc, &new_doc, &def_doc, "focus", &[]);

    // [workspace] 스칼라 (items AoT 제외)
    apply_table_section(&mut doc, &new_doc, &def_doc, "workspace", &["items"]);

    // [[workspace.items]]
    apply_workspace_items(&mut doc, &new_doc);

    // [[monitors]]
    apply_monitors(&mut doc, &new_doc);

    atomic_write(path, &doc.to_string())
}

// ─── 테스트 ──────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::{
        Border, BorderStyle, Color, Config, Focus, Hotkey, Monitor, Workspace, WorkspaceItem,
    };

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn tmp_path(suffix: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "changmoon_edit_test_{}_{}_{suffix}.toml",
            std::process::id(),
            n,
        ))
    }

    fn write_tmp(content: &str) -> std::path::PathBuf {
        let path = tmp_path("write");
        std::fs::write(&path, content.as_bytes()).unwrap();
        path
    }

    fn rich_config() -> Config {
        Config {
            border: Border {
                enabled: true,
                style: BorderStyle::Round,
                width: 12.0,
                active_color: "#FF0000".parse().unwrap(),
                inactive_color: "#00000088".parse().unwrap(),
            },
            focus: Focus {
                left: "ctrl+shift+h".parse().unwrap(),
                down: "ctrl+shift+j".parse().unwrap(),
                up: "ctrl+shift+k".parse().unwrap(),
                right: "ctrl+shift+l".parse().unwrap(),
                next_window: "ctrl+shift+]".parse().unwrap(),
                prev_window: "ctrl+shift+[".parse().unwrap(),
                center_cursor: false,
                toggle_floating: "ctrl+opt+shift+f".parse().unwrap(),
            },
            workspace: Workspace {
                activate_on_focus_change: true,
                center_cursor_on_switch: false,
                keep_unassigned_apps: true,
                switcher: "opt+tab".parse().unwrap(),
                floating_apps: vec!["com.apple.Calculator".to_owned()],
                items: vec![
                    WorkspaceItem {
                        name: "Work".to_owned(),
                        icon: Some("briefcase".to_owned()),
                        shortcut: Some("ctrl+1".parse().unwrap()),
                        open_apps_on_activation: true,
                        apps: vec![
                            "com.apple.Safari".to_owned(),
                            "com.tinyapp.TablePlus".to_owned(),
                        ],
                    },
                    WorkspaceItem {
                        name: "Personal".to_owned(),
                        icon: None,
                        shortcut: None,
                        open_apps_on_activation: false,
                        apps: vec!["com.apple.Music".to_owned()],
                    },
                    WorkspaceItem {
                        name: "Float".to_owned(),
                        icon: None,
                        shortcut: Some("ctrl+3".parse().unwrap()),
                        open_apps_on_activation: false,
                        apps: vec![],
                    },
                ],
            },
            monitors: vec![
                Monitor {
                    name: "LG HDR 4K".to_owned(),
                    uuid: Some("ABCD-1234".to_owned()),
                    workspaces: vec!["Work".to_owned(), "Float".to_owned()],
                    apps: vec![],
                },
                Monitor {
                    name: "Q27P2G5".to_owned(),
                    uuid: None,
                    workspaces: vec!["Personal".to_owned()],
                    apps: vec!["com.apple.Finder".to_owned()],
                },
            ],
        }
    }

    // ── 기존 set_floating_app 테스트 ─────────────────────────────

    #[test]
    fn test_add_floating_preserves_comments() {
        let content =
            "# 메인 설정\n[workspace]\nactivate_on_focus_change = true\nfloating_apps = []\n";
        let path = write_tmp(content);
        set_floating_app(&path, "com.apple.TextEdit", true).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(result.contains("com.apple.TextEdit"), "bundle id 추가됨");
        assert!(result.contains("# 메인 설정"), "주석 보존됨");
    }

    #[test]
    fn test_remove_floating() {
        let content =
            "[workspace]\nfloating_apps = [\"com.apple.TextEdit\", \"com.apple.Calculator\"]\n";
        let path = write_tmp(content);
        set_floating_app(&path, "com.apple.TextEdit", false).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!result.contains("com.apple.TextEdit"), "TextEdit 제거됨");
        assert!(result.contains("com.apple.Calculator"), "Calculator 보존됨");
    }

    #[test]
    fn test_idempotent_add() {
        let content = "[workspace]\nfloating_apps = [\"com.apple.TextEdit\"]\n";
        let path = write_tmp(content);
        set_floating_app(&path, "com.apple.TextEdit", true).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            result.matches("com.apple.TextEdit").count(),
            1,
            "중복 추가 없음"
        );
    }

    #[test]
    fn test_idempotent_remove() {
        let content = "[workspace]\nfloating_apps = []\n";
        let path = write_tmp(content);
        set_floating_app(&path, "com.apple.TextEdit", false).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(
            !result.contains("com.apple.TextEdit"),
            "없는 항목 제거 시 오류 없음"
        );
    }

    #[test]
    fn test_missing_workspace_table_created() {
        let content = "# 최소 설정\n[border]\nenabled = true\n";
        let path = write_tmp(content);
        set_floating_app(&path, "com.apple.TextEdit", true).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(result.contains("[workspace]"), "workspace 테이블 생성됨");
        assert!(result.contains("com.apple.TextEdit"), "bundle id 추가됨");
        assert!(result.contains("# 최소 설정"), "주석 보존됨");
    }

    #[test]
    fn test_missing_file_created() {
        let path = tmp_path("newfile");
        // 파일이 없는 상태에서 호출.
        assert!(!path.exists());
        set_floating_app(&path, "com.apple.TextEdit", true).unwrap();
        assert!(path.exists(), "파일 생성됨");
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(result.contains("com.apple.TextEdit"), "bundle id 포함됨");
    }

    // ── save_config 테스트 ────────────────────────────────────────

    /// 파일 없음 → 생성 후 round-trip
    #[test]
    fn save_missing_file_creates_and_roundtrips() {
        let path = tmp_path("missing");
        assert!(!path.exists());
        let config = rich_config();
        save_config(&path, &config).unwrap();
        assert!(path.exists(), "파일이 생성됨");
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let loaded = Config::from_toml_str(&written).expect("written content parses");
        assert_eq!(loaded, config, "round-trip 동일");
    }

    /// 기존 파일 있음 → rich config round-trip
    #[test]
    fn save_roundtrip_rich_config() {
        let config = rich_config();
        // 먼저 저장해 파일 생성
        let path = tmp_path("rich");
        save_config(&path, &config).unwrap();
        // 다시 저장 (이미 파일 있음) → 재로드 비교
        save_config(&path, &config).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let loaded = Config::from_toml_str(&written).expect("round-trip parse 실패");
        assert_eq!(loaded, config, "round-trip 동일");
    }

    /// 주석 보존: 파일 상단 주석, 섹션 주석, 변경되지 않은 키의 인라인 주석
    #[test]
    fn save_preserves_comments() {
        let content = indoc(
            "# 내 설정 파일\n\
             # border 섹션\n\
             [border]\n\
             enabled = true  # 항상 켜기\n\
             width = 12.0\n\
             \n\
             [workspace]\n\
             activate_on_focus_change = true  # 포커스 추적\n",
        );
        let path = write_tmp(&content);
        let mut config = Config::default();
        config.border.width = 12.0; // 변경 없음
        config.border.enabled = true;
        save_config(&path, &config).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert!(result.contains("# 내 설정 파일"), "파일 상단 주석 보존");
        assert!(result.contains("# border 섹션"), "섹션 주석 보존");
        assert!(
            result.contains("enabled = true  # 항상 켜기"),
            "인라인 주석 보존"
        );
        assert!(
            result.contains("activate_on_focus_change = true  # 포커스 추적"),
            "workspace 인라인 주석 보존"
        );
    }

    /// 하나의 스칼라를 변경하면 그 줄만 바뀐다
    #[test]
    fn save_minimal_diff_on_scalar_change() {
        // 기준 파일 구성 (모두 저장)
        let config = rich_config();
        let path = tmp_path("scalar_diff");
        save_config(&path, &config).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();

        // width 만 변경
        let mut config2 = config.clone();
        config2.border.width = 99.0;
        save_config(&path, &config2).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        // diff 줄 수가 1
        let changed: Vec<_> = before
            .lines()
            .zip(after.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed.len(), 1, "width 줄만 변경: {changed:?}");
        assert!(after.contains("width = 99.0"), "새 값이 기록됨");
    }

    /// workspace items 재정렬, 추가, 제거
    #[test]
    fn save_workspace_items_reorder_add_remove() {
        let config = rich_config(); // Work, Personal, Float
        let path = tmp_path("ws_items");
        save_config(&path, &config).unwrap();

        // Personal → Work → NewOne (Float 제거, NewOne 추가, 순서 변경)
        let mut config2 = config.clone();
        config2.workspace.items = vec![
            WorkspaceItem {
                name: "Personal".to_owned(),
                icon: None,
                shortcut: None,
                open_apps_on_activation: false,
                apps: vec!["com.apple.Music".to_owned()],
            },
            WorkspaceItem {
                name: "Work".to_owned(),
                icon: Some("briefcase".to_owned()),
                shortcut: Some("ctrl+1".parse().unwrap()),
                open_apps_on_activation: true,
                apps: vec!["com.apple.Safari".to_owned()],
            },
            WorkspaceItem {
                name: "NewOne".to_owned(),
                icon: None,
                shortcut: None,
                open_apps_on_activation: false,
                apps: vec![],
            },
        ];
        save_config(&path, &config2).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let loaded = Config::from_toml_str(&written).expect("parse 실패");
        assert_eq!(loaded, config2, "round-trip 동일");

        // 순서: Personal → Work → NewOne
        let personal_pos = written.find("name = \"Personal\"").unwrap();
        let work_pos = written.find("name = \"Work\"").unwrap();
        let new_pos = written.find("name = \"NewOne\"").unwrap();
        assert!(personal_pos < work_pos, "Personal이 Work보다 먼저");
        assert!(work_pos < new_pos, "Work이 NewOne보다 먼저");

        // Float 항목 제거됨 (monitors 의 workspace 목록에는 이름이 남아 있을 수 있다)
        assert!(!written.contains("name = \"Float\""), "Float 제거됨");
    }

    /// workspace item 재정렬 시 주석 보존
    #[test]
    fn save_preserves_comment_on_reordered_item() {
        let content = indoc(
            "[workspace]\n\
             activate_on_focus_change = true\n\
             \n\
             # Work 작업 공간\n\
             [[workspace.items]]\n\
             name = \"Work\"\n\
             apps = [\"com.apple.Safari\"]\n\
             \n\
             # Personal 작업 공간\n\
             [[workspace.items]]\n\
             name = \"Personal\"\n\
             apps = []\n",
        );
        let path = write_tmp(&content);

        // Personal → Work 로 순서 뒤집기
        let config = Config {
            workspace: Workspace {
                activate_on_focus_change: true,
                items: vec![
                    WorkspaceItem {
                        name: "Personal".to_owned(),
                        icon: None,
                        shortcut: None,
                        open_apps_on_activation: false,
                        apps: vec![],
                    },
                    WorkspaceItem {
                        name: "Work".to_owned(),
                        icon: None,
                        shortcut: None,
                        open_apps_on_activation: false,
                        apps: vec!["com.apple.Safari".to_owned()],
                    },
                ],
                ..Workspace::default()
            },
            ..Config::default()
        };
        save_config(&path, &config).unwrap();
        let result = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        // 두 주석 모두 보존
        assert!(result.contains("# Work 작업 공간"), "Work 주석 보존");
        assert!(
            result.contains("# Personal 작업 공간"),
            "Personal 주석 보존"
        );

        // 순서: Personal이 Work보다 먼저
        let personal_comment = result.find("# Personal 작업 공간").unwrap();
        let work_comment = result.find("# Work 작업 공간").unwrap();
        assert!(
            personal_comment < work_comment,
            "Personal 주석이 Work 주석보다 먼저"
        );

        // round-trip
        let loaded = Config::from_toml_str(&result).expect("parse 실패");
        assert_eq!(loaded, config);
    }

    /// monitors 추가, 제거, 이름 변경
    #[test]
    fn save_monitors_rename_add_remove() {
        let config = rich_config(); // LG HDR 4K, Q27P2G5
        let path = tmp_path("monitors");
        save_config(&path, &config).unwrap();

        // Q27P2G5 제거, LG 유지, NewMon 추가
        let mut config2 = config.clone();
        config2.monitors = vec![
            Monitor {
                name: "LG HDR 4K".to_owned(),
                uuid: Some("ABCD-1234".to_owned()),
                workspaces: vec!["Work".to_owned()],
                apps: vec![],
            },
            Monitor {
                name: "NewMon".to_owned(),
                uuid: None,
                workspaces: vec![],
                apps: vec![],
            },
        ];
        save_config(&path, &config2).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let loaded = Config::from_toml_str(&written).expect("parse 실패");
        assert_eq!(loaded, config2);
        assert!(!written.contains("Q27P2G5"), "Q27P2G5 제거됨");
        assert!(written.contains("NewMon"), "NewMon 추가됨");
    }

    /// 모니터 없음 → 저장 → 파일에 [[monitors]] 없음
    #[test]
    fn save_empty_monitors_removes_section() {
        let content = indoc(
            "[[monitors]]\n\
             name = \"Main\"\n\
             workspaces = []\n\
             apps = []\n",
        );
        let path = write_tmp(&content);
        let config = Config::default(); // monitors = []
        save_config(&path, &config).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!written.contains("[[monitors]]"), "monitors 섹션 제거됨");
        let loaded = Config::from_toml_str(&written).expect("parse 실패");
        assert_eq!(loaded, config);
    }

    /// 바뀐 것이 없으면 파일이 그대로다 (생략된 빈 배열을 새로 쓰지 않는다)
    #[test]
    fn save_unchanged_keeps_file_identical() {
        let content = "# 내 설정\n\
                       [[workspace.items]]\n\
                       name = \"Coding\"\n\
                       apps = [\"com.mitchellh.ghostty\"]\n\
                       \n\
                       [[monitors]]\n\
                       name = \"LG\"\n\
                       workspaces = [\"Coding\"]\n";
        let path = write_tmp(content);
        let config = Config::from_toml_str(content).unwrap();
        save_config(&path, &config).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(written, content);
    }

    /// 파일에 있는 키를 default 값으로 돌려놔도 파일에 남는다
    #[test]
    fn save_key_back_to_default_stays_in_file() {
        // 먼저 non-default 값으로 저장
        let mut config = Config::default();
        config.border.width = 5.0;
        let path = tmp_path("default_key");
        save_config(&path, &config).unwrap();
        // 파일에 width = 5.0 이 있어야 함
        {
            let c = std::fs::read_to_string(&path).unwrap();
            assert!(c.contains("width = 5.0"), "비기본값 저장됨");
        }

        // width 를 default 로 돌림 (Default::default() 에서 width = 10.0)
        config.border.width = Border::default().width;
        save_config(&path, &config).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        // 키가 파일에 존재했으므로 유지되어야 함
        assert!(
            written.contains("width ="),
            "기존에 있던 키는 default 값으로 돌아와도 유지됨"
        );
        let loaded = Config::from_toml_str(&written).expect("parse 실패");
        assert_eq!(loaded, config);
    }

    /// optional 필드(icon, shortcut, `open_apps_on_activation`)가 None/false 로 돌아오면 제거
    #[test]
    fn save_optional_fields_removed_when_default() {
        // icon, shortcut, open_apps_on_activation=true 로 저장
        let config = Config {
            workspace: Workspace {
                items: vec![WorkspaceItem {
                    name: "Work".to_owned(),
                    icon: Some("star".to_owned()),
                    shortcut: Some("ctrl+1".parse().unwrap()),
                    open_apps_on_activation: true,
                    apps: vec![],
                }],
                ..Workspace::default()
            },
            ..Config::default()
        };
        let path = tmp_path("optional");
        save_config(&path, &config).unwrap();
        {
            let c = std::fs::read_to_string(&path).unwrap();
            assert!(c.contains("icon"), "icon 저장됨");
            assert!(c.contains("shortcut"), "shortcut 저장됨");
            assert!(
                c.contains("open_apps_on_activation"),
                "open_apps_on_activation 저장됨"
            );
        }

        // 이제 None/false 로
        let config2 = Config {
            workspace: Workspace {
                items: vec![WorkspaceItem {
                    name: "Work".to_owned(),
                    icon: None,
                    shortcut: None,
                    open_apps_on_activation: false,
                    apps: vec![],
                }],
                ..Workspace::default()
            },
            ..Config::default()
        };
        save_config(&path, &config2).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert!(!written.contains("icon ="), "icon 제거됨");
        assert!(!written.contains("shortcut ="), "shortcut 제거됨");
        assert!(
            !written.contains("open_apps_on_activation"),
            "open_apps_on_activation 제거됨"
        );
        let loaded = Config::from_toml_str(&written).expect("parse 실패");
        assert_eq!(loaded, config2);
    }

    // ── 유틸 ─────────────────────────────────────────────────────

    /// 들여쓰기 없이 여러 줄 문자열을 쓰기 위한 헬퍼 (indoc 없이).
    fn indoc(s: &str) -> String {
        s.to_owned()
    }

    // 사용되지 않는 import 경고 억제
    #[allow(dead_code)]
    fn _use_imports(_h: Hotkey, _c: Color, _f: Focus, _m: Monitor, _b: Border, _bs: BorderStyle) {}
}
