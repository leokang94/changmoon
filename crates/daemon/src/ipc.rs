//! `$TMPDIR/changmoon.sock` unix socket 서버.
//!
//! CLI 가 보내는 한 줄 요청을 받아 메인 스레드에서 실행하고 결과를 돌려준다.
//! 프로토콜: 클라이언트 → 한 줄 UTF-8, 서버 → `ok\n` 또는 `error\n` + 선택적 페이로드 줄들.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::time::Duration;

use changmoon_config::socket_path;

use crate::actions::Action;

/// daemon 시작 시 한 번. 소켓 파일을 열고 listener thread 를 띄운다.
pub fn start() {
    let path = socket_path();

    // 오래된 소켓 파일 제거 (단일 인스턴스 잠금이 선행되므로 stale 이 확실)
    let _ = std::fs::remove_file(&path);

    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("unix socket 바인드 실패 ({path:?}): {e}");
            return;
        }
    };

    // 소유자만 읽고 쓸 수 있게 0600 설정
    if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
        tracing::warn!("socket 권한 설정 실패: {e}");
    }

    std::thread::Builder::new()
        .name("ipc-listener".to_owned())
        .spawn(move || listener_loop(&listener))
        .expect("ipc listener 스레드 생성 실패");

    tracing::info!("IPC 소켓 시작: {path:?}");
}

/// 연결을 계속 수락하고 각각 별도 스레드에서 처리한다.
fn listener_loop(listener: &UnixListener) {
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                std::thread::Builder::new()
                    .name("ipc-client".to_owned())
                    .spawn(move || handle_client(&s))
                    .expect("ipc client 스레드 생성 실패");
            }
            Err(e) => {
                tracing::warn!("IPC accept 오류: {e}");
            }
        }
    }
}

/// 클라이언트 연결 하나를 처리한다.
fn handle_client(stream: &std::os::unix::net::UnixStream) {
    if let Err(e) = stream.set_read_timeout(Some(Duration::from_secs(2))) {
        tracing::warn!("IPC read timeout 설정 실패: {e}");
    }

    let mut line = String::new();
    {
        let reader = BufReader::new(stream);
        // 최대 4 KiB 까지만 읽어 악의적인 클라이언트를 방어한다
        match reader.take(4096).read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }

    let request = line.trim().to_owned();
    tracing::debug!(request, "IPC 요청");

    let reply = process_request(&request);

    let mut writer = stream;
    if let Err(e) = writer.write_all(reply.as_bytes()) {
        tracing::warn!("IPC 응답 전송 실패: {e}");
    }
}

/// 메인 스레드에서 클로저를 실행하고 결과를 돌려준다.
/// 메인 스레드가 응답하지 않으면 Err 를 반환한다.
fn exec_on_main<R, F>(f: F) -> Result<R, String>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(0);
    dispatch2::DispatchQueue::main().exec_async(move || {
        let _ = tx.send(f());
    });
    rx.recv().map_err(|_| "메인 스레드 응답 없음".to_owned())
}

/// 요청 문자열을 파싱해 처리한 뒤 응답 문자열을 반환한다.
fn process_request(request: &str) -> String {
    match request {
        "ping" => "ok\n".to_owned(),
        "status" => match exec_on_main(crate::workspace::status) {
            Ok(body) if body.is_empty() => "ok\n".to_owned(),
            Ok(body) => format!("ok\n{body}\n"),
            Err(e) => format!("error\n{e}\n"),
        },
        _ => match request.parse::<Action>() {
            Ok(action) => match exec_on_main(move || crate::actions::dispatch(&action)) {
                Ok(Ok(msg)) if msg.is_empty() => "ok\n".to_owned(),
                Ok(Ok(msg)) => format!("ok\n{msg}\n"),
                Ok(Err(err)) => format!("error\n{err}\n"),
                Err(e) => format!("error\n{e}\n"),
            },
            Err(e) => format!("error\nunknown command: {e}\n"),
        },
    }
}
