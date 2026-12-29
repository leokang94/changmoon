//! 단일 인스턴스 잠금.
//!
//! 임시 디렉토리의 `changmoond.lock` 파일에 `File::try_lock`(flock, non-blocking) 을 걸어
//! 두 번째 실행을 차단한다. `Lock` 이 drop 되거나 프로세스가 종료되면 flock 이
//! 자동으로 해제된다.

use std::fs::TryLockError;
use std::fs::{File, OpenOptions};
use std::io;

/// flock 기반 단일 인스턴스 잠금.
/// 이 값이 살아 있는 동안 잠금이 유지된다.
#[derive(Debug)]
pub struct Lock {
    _file: File,
}

/// 잠금 파일 경로를 반환한다.
fn lock_path() -> std::path::PathBuf {
    std::env::temp_dir().join("changmoond.lock")
}

/// 잠금을 취득한다.
///
/// 이미 다른 프로세스가 잠금을 보유하고 있으면 `ErrorKind::WouldBlock` 오류를 반환한다.
pub fn acquire() -> io::Result<Lock> {
    let path = lock_path();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    file.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => io::Error::from(io::ErrorKind::WouldBlock),
        TryLockError::Error(e) => e,
    })?;

    Ok(Lock { _file: file })
}
