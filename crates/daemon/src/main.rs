//! changmoond — changmoon 데몬 진입점.
//!
//! 메인 스레드에서 `NSApplication` 런 루프를 돌리고,
//! 로그·단일 인스턴스 잠금·config 감시를 초기화한다.

#![cfg(target_os = "macos")]

mod actions;
mod app;
mod border;
mod hotkey;
mod ipc;
mod lock;
mod logging;
mod status_item;
mod sys;
mod watcher;
mod workspace;

fn main() {
    // 1. 로그 초기화 — 가장 먼저 해야 이후 오류가 로그에 남는다.
    if let Err(e) = logging::init() {
        eprintln!("로그 초기화 실패: {e}");
    }

    // 2. 단일 인스턴스 잠금 취득.
    let _lock = match lock::acquire() {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("다른 changmoond 인스턴스가 이미 실행 중입니다: {e}");
            std::process::exit(1);
        }
    };

    // 3. NSApplication 초기화 및 런 루프 진입 (반환하지 않음).
    app::run_app()
}
