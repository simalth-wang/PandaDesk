//! 会话快照落盘与回灌：DOM 窗口模型写 `~/.pandadesk/session.json`，
//! 原子写（先 `.tmp` 再 rename），磁盘写入节流 ≥300ms；内存里始终保留
//! 最新一份，多客户端 hello 拿到的是同一份、以最后写入为准。

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pandadesk_proto::{DomIcon, DomWindow, SafariTab};
use serde::{Deserialize, Serialize};

const SAVE_THROTTLE: Duration = Duration::from_millis(300);

/// 可重连回灌的桌面快照。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSnapshot {
    #[serde(default)]
    pub windows: Vec<DomWindow>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub icons: Vec<DomIcon>,
    #[serde(default)]
    pub safari: Vec<SafariTab>,
    #[serde(default)]
    pub dock: Vec<String>,
    #[serde(default)]
    pub active: Option<String>,
}

/// 解析状态目录：`$HOME/.pandadesk` 优先，不可写再退 `/home/pandadesk/.pandadesk`，
/// 最后兜底 `/tmp/.pandadesk`。
pub fn state_dir() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(home));
    }
    if crate::config::initialized() {
        candidates.push(crate::config::user_home());
    }
    candidates.push(PathBuf::from("/tmp"));

    for base in candidates {
        let dir = base.join(".pandadesk");
        if std::fs::create_dir_all(&dir).is_err() {
            continue;
        }
        let probe = dir.join(".write-probe");
        if std::fs::write(&probe, b"x").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return dir;
        }
    }
    PathBuf::from("/tmp/.pandadesk")
}

pub struct Persist {
    pub dir: PathBuf,
    current: Mutex<SessionSnapshot>,
    last_save: Mutex<Option<Instant>>,
}

impl Persist {
    pub fn load() -> Self {
        let dir = state_dir();
        let current = std::fs::read_to_string(dir.join("session.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<SessionSnapshot>(&text).ok())
            .unwrap_or_default();
        Self {
            dir,
            current: Mutex::new(current),
            last_save: Mutex::new(None),
        }
    }

    /// 当前内存快照（磁盘上没有也返回空快照，保证客户端逻辑统一）。
    pub fn current(&self) -> SessionSnapshot {
        self.current.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// 上报新快照：更新内存并按节流窗口落盘。
    pub fn update(&self, snap: SessionSnapshot) {
        *self.current.lock().unwrap() = snap.clone();

        {
            let mut last = self.last_save.lock().unwrap();
            let eligible = match *last {
                Some(at) => at.elapsed() >= SAVE_THROTTLE,
                None => true,
            };
            if !eligible {
                return;
            }
            *last = Some(Instant::now());
        }
        self.write_disk(&snap);
    }

    fn write_disk(&self, snap: &SessionSnapshot) {
        let Ok(text) = serde_json::to_string_pretty(snap) else {
            return;
        };
        let tmp = self.dir.join("session.json.tmp");
        let final_path = self.dir.join("session.json");
        if std::fs::write(&tmp, text.as_bytes()).is_err() {
            return;
        }
        let _ = std::fs::rename(&tmp, &final_path);
    }
}
