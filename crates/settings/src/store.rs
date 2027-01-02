//! 편집 중인 config 와 저장 상태.
//!
//! 모든 화면이 같은 [`Store`] entity 를 읽고 고친다. 고칠 때마다 검증을 다시 돌리고,
//! 저장은 error 가 없을 때만 된다. 저장은 `toml_edit` 로 파일의 주석·서식을 보존하며,
//! daemon 은 FSEvents 로 바뀐 파일을 다시 읽는다.

use std::path::PathBuf;

use changmoon_config::{Config, Issue, Severity, edit::save_config};
use gpui_kit::Context;

pub struct Store {
    path: PathBuf,
    /// 마지막으로 읽거나 저장한 값. dirty 판단과 되돌리기에 쓴다.
    saved: Config,
    config: Config,
    issues: Vec<Issue>,
    /// 파일을 TOML 로 읽지 못했을 때의 오류. 이때는 저장을 막는다 (파일을 덮어쓰면 내용을 잃는다).
    load_error: Option<String>,
    /// 마지막 저장 실패 메시지.
    save_error: Option<String>,
}

impl Store {
    /// `path` 를 읽는다. 파일이 없으면 기본값으로 시작하고, 저장하면 새로 만든다.
    pub fn load(path: PathBuf) -> Self {
        let (config, load_error) = match std::fs::read_to_string(&path) {
            Ok(s) => match Config::from_toml_str(&s) {
                Ok(c) => (c, None),
                Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
            Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
        };
        let issues = config.validate();
        Self {
            path,
            saved: config.clone(),
            config,
            issues,
            load_error,
            save_error: None,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// config 를 고치고 검증을 다시 돌린다.
    pub fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Config)) {
        f(&mut self.config);
        self.issues = self.config.validate();
        self.save_error = None;
        cx.notify();
    }

    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }

    pub fn has_errors(&self) -> bool {
        self.issues.iter().any(|i| i.severity == Severity::Error)
    }

    pub fn is_dirty(&self) -> bool {
        self.config != self.saved
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    pub fn can_save(&self) -> bool {
        self.is_dirty() && !self.has_errors() && self.load_error.is_none()
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        match save_config(&self.path, &self.config) {
            Ok(()) => {
                self.saved = self.config.clone();
                self.save_error = None;
            }
            Err(e) => self.save_error = Some(e.to_string()),
        }
        cx.notify();
    }

    pub fn revert(&mut self, cx: &mut Context<Self>) {
        self.config = self.saved.clone();
        self.issues = self.config.validate();
        self.save_error = None;
        cx.notify();
    }
}
