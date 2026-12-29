//! tracing subscriber 초기화.
//!
//! stderr (ANSI 컬러 포함)와 `~/Library/Logs/changmoon/changmoond.log` (ANSI 없음)
//! 두 출력에 동시에 로그를 기록한다. `env-filter` 없이 `CHANGMOON_LOG` 환경변수를
//! 직접 파싱한다.

use std::fs::{self, OpenOptions};
use std::path::PathBuf;

use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// 로그 레벨을 환경변수 `CHANGMOON_LOG` 에서 파싱한다. 기본값은 `info`.
fn parse_level() -> LevelFilter {
    let var = std::env::var("CHANGMOON_LOG").unwrap_or_default();
    match var.to_lowercase().trim() {
        "trace" => LevelFilter::TRACE,
        "debug" => LevelFilter::DEBUG,
        "warn" | "warning" => LevelFilter::WARN,
        "error" => LevelFilter::ERROR,
        // "info" 와 그 외 값 모두 INFO 로 처리한다.
        _ => LevelFilter::INFO,
    }
}

/// 로그 디렉토리를 반환한다.
fn log_dir() -> PathBuf {
    // std::env::home_dir 는 deprecated — HOME 환경변수를 직접 사용한다.
    std::env::var_os("HOME")
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
        .join("Library/Logs/changmoon")
}

/// stderr 와 파일 모두에 기록하는 subscriber 를 전역 default 로 등록한다.
pub fn init() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let level = parse_level();

    // 로그 디렉토리 생성
    let dir = log_dir();
    fs::create_dir_all(&dir)?;

    // 로그 파일 열기 (append 모드)
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("changmoond.log"))?;

    // stderr layer: ANSI 컬러 활성화
    let stderr_layer = fmt::layer().with_writer(std::io::stderr).with_ansi(true);

    // 파일 layer: ANSI 비활성화 (Mutex 로 thread-safe 하게 감싼다)
    let file_layer = fmt::layer()
        .with_writer(std::sync::Mutex::new(log_file))
        .with_ansi(false);

    tracing_subscriber::registry()
        .with(level)
        .with(stderr_layer)
        .with(file_layer)
        .try_init()?;

    Ok(())
}
