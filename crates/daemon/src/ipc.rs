//! `$TMPDIR/changmoon.sock` unix socket 서버.
//!
//! CLI 가 보내는 한 줄 요청을 받아 메인 스레드에서 실행하고 결과를 돌려준다.
//! 프로토콜: 클라이언트 → 한 줄 UTF-8, 서버 → `ok\n` 또는 `error\n` + 선택적 페이로드 줄들.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::time::Duration;
