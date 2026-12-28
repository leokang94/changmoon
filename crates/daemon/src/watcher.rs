//! `FSEvents` 기반 config 파일 감시.
//!
//! config 파일이 있는 **부모 디렉토리** 를 비재귀적으로 감시한다.
//! atomic-save (write tmp + mv), 직접 편집, 삭제 등 모든 변경을 감지한다.
//!
//! 관련 이벤트가 발생하면 ~200 ms 조용해질 때까지 버스트를 모은 뒤
//! [`dispatch2::DispatchQueue::main`] 으로 메인 스레드에서 reload 를 호출한다.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use notify::{Config as NotifyConfig, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::app::AppState;

/// 프로세스 수명 동안 watcher 를 소유한다.
///
/// 초기화 값이 런타임 인자에 의존하므로 `OnceLock` 을 사용한다.
/// `WATCHER` 가 watcher 를 보유하는 한 감시가 계속된다.
static WATCHER: OnceLock<Mutex<RecommendedWatcher>> = OnceLock::new();

/// `FSEvents` watcher 를 시작한다.
///
/// watcher 는 [`WATCHER`] 전역에 보관되어 프로세스가 종료될 때까지 살아 있다.
pub fn start(config_path: &Path, state: Arc<Mutex<AppState>>) {
    let watch_dir = if let Some(d) = config_path.parent() {
        d.to_owned()
    } else {
        tracing::warn!("config 경로에 부모 디렉토리가 없어 파일 감시를 건너뜁니다");
        return;
    };

    // config 파일 이름만 추출해 이벤트 필터에 쓴다.
    let config_name = config_path.file_name().unwrap_or_default().to_owned();

    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();

    let mut watcher = match RecommendedWatcher::new(
        move |ev| {
            // 에러가 발생해도 채널에 전송해 로그에 남긴다.
            let _ = tx.send(ev);
        },
        NotifyConfig::default().with_poll_interval(Duration::from_millis(300)),
    ) {
        Ok(w) => w,
        Err(e) => {
            tracing::error!("FSEvents watcher 생성 실패: {e}");
            return;
        }
    };

    if let Err(e) = watcher.watch(&watch_dir, RecursiveMode::NonRecursive) {
        tracing::error!(dir = %watch_dir.display(), "파일 감시 등록 실패: {e}");
        return;
    }

    tracing::debug!(dir = %watch_dir.display(), "파일 감시 시작");

    // watcher 를 전역 OnceLock 에 보관해 감시가 프로세스 내내 유지되게 한다.
    // 런타임 인자로 초기화하므로 OnceLock 이 적합하다.
    let _ = WATCHER.set(Mutex::new(watcher));

    // 이벤트 처리 스레드.
    std::thread::spawn(move || {
        debounce_loop(&rx, &config_name, &state);
    });
}

/// 채널에서 이벤트를 읽어 config 파일 관련 이벤트를 디바운스한 뒤 reload 를 dispatch 한다.
fn debounce_loop(
    rx: &std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
    config_name: &std::ffi::OsStr,
    state: &Arc<Mutex<AppState>>,
) {
    loop {
        // 첫 번째 관련 이벤트를 기다린다 (블로킹).
        let found = loop {
            match rx.recv() {
                Ok(Ok(event)) => {
                    tracing::debug!("watcher event: {:?} {:?}", event.kind, event.paths);
                    if is_relevant(&event, config_name) {
                        break true;
                    }
                    // 무관한 이벤트는 버린다.
                }
                Ok(Err(e)) => {
                    tracing::warn!("FSEvents 오류: {e}");
                }
                Err(_) => {
                    // 채널이 닫혔다 → watcher 종료.
                    break false;
                }
            }
        };

        if !found {
            return;
        }

        // 200 ms 조용해질 때까지 추가 이벤트를 흡수한다 (버스트 디바운스).
        // recv_timeout 이 Err 를 반환하면 200 ms 조용함이 확인된 것이다.
        while rx.recv_timeout(Duration::from_millis(200)).is_ok() {
            // 이벤트가 계속 오면 recv_timeout 이 다시 200 ms 대기한다.
        }

        // 메인 스레드에서 reload 를 실행한다.
        // Arc<Mutex<AppState>> 는 Send + 'static 이므로 클로저 캡처가 안전하다.
        let state_clone = Arc::clone(state);
        dispatch2::DispatchQueue::main().exec_async(move || {
            state_clone
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .reload();
        });
    }
}

/// 이벤트가 config 파일과 관련 있는지 확인한다.
fn is_relevant(event: &notify::Event, config_name: &std::ffi::OsStr) -> bool {
    matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) && event
        .paths
        .iter()
        .any(|p| p.file_name() == Some(config_name))
}
