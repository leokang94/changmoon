//! config.toml 의 특정 필드를 in-place 수정한다.
//!
//! [`toml_edit`] 를 사용해 주석·포매팅을 보존한다.

use std::io;
use std::path::Path;

use toml_edit::{Array, DocumentMut, Item, Table};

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

    let mut doc: DocumentMut = raw.parse().map_err(|e: toml_edit::TomlError| {
        io::Error::new(io::ErrorKind::InvalidData, format!("TOML 파싱 오류: {e}"))
    })?;

    // [workspace] 테이블 확보.
    if !doc.contains_key("workspace") {
        doc["workspace"] = Item::Table(Table::new());
    }
    let ws = doc["workspace"]
        .as_table_mut()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "workspace 가 테이블이 아님"))?;

    // floating_apps 배열 확보.
    if !ws.contains_key("floating_apps") {
        ws["floating_apps"] = Item::Value(toml_edit::Value::Array(Array::new()));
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

    // 원자적 쓰기: 임시 파일 → rename.
    let content = doc.to_string();
    let dir = path.parent().unwrap_or(Path::new("."));
    if !dir.as_os_str().is_empty() && !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("cfg");
    let tmp = dir.join(format!(".{}_{}.tmp", stem, std::process::id()));
    std::fs::write(&tmp, content.as_bytes())?;
    std::fs::rename(&tmp, path)?;

    Ok(floating)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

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
}
