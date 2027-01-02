//! changmoon CLI — config 관리 명령.

use std::{
    fs,
    io::{BufRead as _, BufReader, Write as _},
    os::unix::net::UnixStream,
    path::PathBuf,
    process,
};

use changmoon_config::{Config, default_path, flashspace, socket_path};
use clap::{Parser, Subcommand};

/// changmoon config 파일 첫 줄 헤더 주석
const HEADER: &str =
    "# changmoon config — see https://github.com/leokang94/changmoon/blob/main/docs/design.md\n\n";

/// changmoon 창·워크스페이스 관리 도구
#[derive(Debug, Parser)]
#[command(name = "changmoon")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// config 파일 관련 명령
    Config {
        #[command(subcommand)]
        sub: ConfigCmd,
    },
    /// workspace 관련 명령
    Workspace {
        #[command(subcommand)]
        sub: WorkspaceCmd,
    },
    /// 활성 workspace 안에서 창 focus 이동
    Focus {
        /// 이동 방향 또는 next/prev
        direction: FocusDirection,
    },
    /// floating 앱 관련 명령
    Floating {
        #[command(subcommand)]
        sub: FloatingCmd,
    },
    /// 데몬 상태 조회
    Status,
    /// 데몬이 살아 있는지 확인
    Ping,
}

#[derive(Debug, Subcommand)]
enum WorkspaceCmd {
    /// 이름이 일치하는 workspace 로 전환
    ///
    /// NAME 여러 단어를 공백으로 이으면 그 전체가 workspace 이름이 된다.
    Activate {
        /// workspace 이름 (여러 단어 허용)
        #[arg(required = true)]
        name: Vec<String>,
    },
}

#[derive(Debug, Clone, clap::ValueEnum)]
enum FocusDirection {
    Left,
    Down,
    Up,
    Right,
    Next,
    Prev,
}

impl FocusDirection {
    fn wire_str(&self) -> &'static str {
        match self {
            Self::Left => "focus left",
            Self::Down => "focus down",
            Self::Up => "focus up",
            Self::Right => "focus right",
            Self::Next => "focus next",
            Self::Prev => "focus prev",
        }
    }
}

#[derive(Debug, Subcommand)]
enum FloatingCmd {
    /// frontmost 앱의 floating 여부를 뒤집는다
    Toggle,
}

#[derive(Debug, Subcommand)]
enum ConfigCmd {
    /// config 파일 기본 경로를 stdout 으로 출력
    Path,

    /// config 파일의 문법과 의미를 검사
    ///
    /// FILE 을 생략하면 `default_path()` 를 쓴다. 파일이 없으면 exit 0.
    /// 경고는 stderr, 오류는 stderr + exit 1, 성공은 "ok: <path>".
    Check {
        /// 검사할 파일 경로 (기본값: `default_path()`)
        file: Option<PathBuf>,
    },

    /// 기본 config 파일을 생성
    ///
    /// --from-flashspace 없이 실행하면 `Config::default()` 를 쓴다.
    /// 이미 파일이 있으면 --force 없이는 거부한다.
    Init {
        /// 기존 파일을 덮어쓴다
        #[arg(long)]
        force: bool,

        /// FlashSpace profiles.json 에서 workspace 항목을 가져온다.
        /// 값 없이 플래그만 쓰면 기본 경로(~/.config/flashspace/profiles.json) 사용.
        #[arg(
            long,
            value_name = "PROFILES_JSON",
            num_args = 0..=1,
            default_missing_value = ""
        )]
        from_flashspace: Option<String>,

        /// 가져올 FlashSpace profile 이름 (없으면 첫 번째)
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,

        /// 파일에 쓰지 않고 stdout 으로 출력
        #[arg(long)]
        stdout: bool,
    },
}

fn main() {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Config { sub } => run_config(sub),
        Cmd::Workspace { sub } => {
            let WorkspaceCmd::Activate { name } = sub;
            let joined = name.join(" ");
            ipc_send(format!("workspace activate {joined}"));
        }
        Cmd::Focus { direction } => ipc_send(direction.wire_str()),
        Cmd::Floating { sub } => {
            let FloatingCmd::Toggle = sub;
            ipc_send("floating toggle");
        }
        Cmd::Status => ipc_query("status"),
        Cmd::Ping => ipc_query("ping"),
    }
}

// ── IPC 소켓 통신 ─────────────────────────────────────────────────────────────

/// 요청을 보내고 응답 페이로드 줄들을 stdout 에 출력한다.
/// ok → exit 0, error → stderr 에 출력 후 exit 1.
fn ipc_send(request: impl AsRef<str>) {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).unwrap_or_else(|_| {
        eprintln!("changmoond 가 실행 중이 아닙니다 ({})", path.display());
        process::exit(2);
    });

    let req = format!("{}\n", request.as_ref());
    if let Err(e) = stream.write_all(req.as_bytes()) {
        eprintln!("IPC 전송 오류: {e}");
        process::exit(2);
    }

    // 절반 쓰기를 닫아 서버가 EOF 를 감지하게 한다
    let _ = stream.shutdown(std::net::Shutdown::Write);

    let reader = BufReader::new(&stream);
    let mut lines = reader.lines();

    // 첫 줄: "ok" or "error"
    let status_line = lines.next().and_then(Result::ok).unwrap_or_default();

    if status_line == "ok" {
        // 나머지 페이로드 줄을 stdout 에 출력
        for line in lines.map_while(Result::ok) {
            println!("{line}");
        }
    } else {
        // 나머지 줄은 오류 메시지
        let msg: Vec<String> = lines.map_while(Result::ok).collect();
        if msg.is_empty() {
            eprintln!("{status_line}");
        } else {
            eprintln!("{}", msg.join("\n"));
        }
        process::exit(1);
    }
}

/// `ipc_send` 와 같되 "status"/"ping" 처럼 별도 인자가 없는 쿼리용.
fn ipc_query(request: &'static str) {
    ipc_send(request);
}

fn run_config(cmd: ConfigCmd) {
    match cmd {
        ConfigCmd::Path => {
            println!("{}", default_path().display());
        }
        ConfigCmd::Check { file } => {
            let path = file.unwrap_or_else(default_path);
            cmd_check(&path);
        }
        ConfigCmd::Init {
            force,
            from_flashspace,
            profile,
            stdout,
        } => cmd_init(
            force,
            from_flashspace.as_deref(),
            profile.as_deref(),
            stdout,
        ),
    }
}

// ── config check ─────────────────────────────────────────────────────────────

fn cmd_check(path: &std::path::Path) {
    let contents = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("no config at {} (defaults apply)", path.display());
            return;
        }
        Err(e) => {
            eprintln!("cannot read {}: {e}", path.display());
            process::exit(1);
        }
    };
    match Config::load_str(&contents) {
        Ok(loaded) => {
            for w in &loaded.warnings {
                eprintln!("{w}");
            }
            println!("ok: {}", path.display());
        }
        Err(e) => {
            eprintln!("{e}");
            process::exit(1);
        }
    }
}

// ── config init ───────────────────────────────────────────────────────────────

/// FlashSpace profiles.json 의 기본 경로를 반환한다.
#[allow(deprecated)] // home_dir: Windows 에서 부정확하지만 macOS 전용 앱에서는 무관
fn flashspace_default_path() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("/"))
        .join(".config/flashspace/profiles.json")
}

/// init 에 쓸 [`Config`] 를 조립한다.
///
/// `fs_input` 이 `Some((json, profile))` 이면 FlashSpace profile 에서
/// workspace 항목을 가져와 `workspace.items` + `monitors` 에 넣는다.
pub fn build_init_config(
    fs_input: Option<(&str, Option<&str>)>,
) -> Result<Config, flashspace::ImportError> {
    let mut config = Config::default();
    if let Some((json, profile)) = fs_input {
        let result = flashspace::import_profiles(json, profile)?;
        config.workspace.items = result.items;
        config.monitors = result.monitors;
    }
    Ok(config)
}

fn cmd_init(force: bool, from_flashspace: Option<&str>, profile: Option<&str>, stdout: bool) {
    // FlashSpace JSON 읽기 (필요한 경우)
    let fs_data: Option<(String, Option<&str>)> = from_flashspace.map(|path_str| {
        let path = if path_str.is_empty() {
            flashspace_default_path()
        } else {
            PathBuf::from(path_str)
        };
        let json = fs::read_to_string(&path).unwrap_or_else(|e| {
            eprintln!("cannot read {}: {e}", path.display());
            process::exit(1);
        });
        (json, profile)
    });

    let config =
        match build_init_config(fs_data.as_ref().map(|(json, prof)| (json.as_str(), *prof))) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{e}");
                process::exit(1);
            }
        };

    // 검증: 경고 출력, 오류 → exit 1 (파일에 쓰기 전)
    let loaded = match Config::load_str(&config.to_toml_string()) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}");
            process::exit(1);
        }
    };
    for w in &loaded.warnings {
        eprintln!("{w}");
    }

    let content = format!("{HEADER}{}", config.to_toml_string());

    if stdout {
        print!("{content}");
        return;
    }

    let dest = default_path();
    if !force && dest.exists() {
        eprintln!(
            "config already exists at {} — use --force to overwrite",
            dest.display()
        );
        process::exit(1);
    }
    if let Some(parent) = dest.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        eprintln!("cannot create directory {}: {e}", parent.display());
        process::exit(1);
    }
    if let Err(e) = fs::write(&dest, &content) {
        eprintln!("cannot write {}: {e}", dest.display());
        process::exit(1);
    }
    println!("wrote {}", dest.display());
}

// ── 테스트 ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // 실제 profiles.json 과 같은 모양의 가짜 데이터
    const FAKE_PROFILES: &str = r#"{
      "profiles": [
        {
          "name": "Work",
          "workspaces": [
            {
              "name": "Coding",
              "symbolIconName": "apple.terminal",
              "shortcut": "ctrl+shift+c",
              "display": "Built-in Retina Display",
              "apps": [
                { "bundleIdentifier": "com.mitchellh.ghostty" }
              ]
            },
            {
              "name": "Web",
              "shortcut": "ctrl+shift+w",
              "apps": [
                { "bundleIdentifier": "company.thebrowser.Browser" }
              ]
            }
          ]
        },
        {
          "name": "Personal",
          "workspaces": []
        }
      ]
    }"#;

    #[test]
    fn build_config_no_flashspace_has_no_workspaces() {
        let config = build_init_config(None).unwrap();
        assert_eq!(config.workspace.items.len(), 0);
    }

    #[test]
    fn build_config_imports_named_profile() {
        let config = build_init_config(Some((FAKE_PROFILES, Some("Work")))).unwrap();
        assert_eq!(config.workspace.items.len(), 2);
        let first = &config.workspace.items[0];
        assert_eq!(first.name, "Coding");
        assert_eq!(first.icon.as_deref(), Some("apple.terminal"));
        assert_eq!(first.apps, ["com.mitchellh.ghostty"]);
        // FlashSpace 의 display 이름은 monitors 로 옮겨진다.
        assert_eq!(config.monitors.len(), 1);
        assert_eq!(config.monitors[0].name, "Built-in Retina Display");
        assert_eq!(config.monitors[0].workspaces, ["Coding"]);
    }

    #[test]
    fn build_config_uses_first_profile_when_unspecified() {
        // profile = None → 첫 번째("Work")
        let config = build_init_config(Some((FAKE_PROFILES, None))).unwrap();
        assert_eq!(config.workspace.items.len(), 2);
    }

    #[test]
    fn build_config_propagates_bad_shortcut_error() {
        let bad = r#"{"profiles":[{"name":"P","workspaces":[{"name":"W","shortcut":"hyper+x"}]}]}"#;
        assert!(build_init_config(Some((bad, None))).is_err());
    }

    #[test]
    fn build_config_unknown_profile_is_error() {
        assert!(build_init_config(Some((FAKE_PROFILES, Some("Ghost")))).is_err());
    }

    #[test]
    fn init_config_serializes_and_round_trips() {
        let config = build_init_config(Some((FAKE_PROFILES, Some("Work")))).unwrap();
        // to_toml_string() → load_str() が成功し警告なし
        let loaded = Config::load_str(&config.to_toml_string()).unwrap();
        assert_eq!(loaded.warnings, []);
        assert_eq!(loaded.config, config);
    }

    // ── wire format 검증 ─────────────────────────────────────────────────────

    #[test]
    fn focus_direction_wire_strings() {
        assert_eq!(FocusDirection::Left.wire_str(), "focus left");
        assert_eq!(FocusDirection::Down.wire_str(), "focus down");
        assert_eq!(FocusDirection::Up.wire_str(), "focus up");
        assert_eq!(FocusDirection::Right.wire_str(), "focus right");
        assert_eq!(FocusDirection::Next.wire_str(), "focus next");
        assert_eq!(FocusDirection::Prev.wire_str(), "focus prev");
    }

    #[test]
    fn workspace_activate_wire_format() {
        // 여러 단어가 공백으로 이어지는지 확인
        let words = ["My".to_owned(), "Work".to_owned(), "Space".to_owned()];
        let joined = words.join(" ");
        assert_eq!(
            format!("workspace activate {joined}"),
            "workspace activate My Work Space"
        );
    }
}
