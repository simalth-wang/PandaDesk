//! 运行时配置：`/etc/pandadesk/config.toml` 优先，其次 `~/.pandadesk/config.toml`。
//!
//! 所有可写死的东西（监听地址、显示号、分辨率、运行用户、管理员账号）都从这里取；
//! 环境变量优先级高于配置文件，用于容器/CI 覆盖。首次运行没有配置文件时
//! `initialized == false`，服务只提供 setup 流程，不启动 X 会话。

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// 系统级配置路径（优先）。
pub const SYSTEM_PATH: &str = "/etc/pandadesk/config.toml";
/// 兜底：内存中的默认值，仅在读写失败时使用。
pub const TOKEN_ENV: &str = "PANDADESK_TOKEN";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ServerSection {
    pub host: String,
    pub port: u16,
    pub public_url: String,
    pub tls_cert: String,
    pub tls_key: String,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 7788,
            public_url: String::new(),
            tls_cert: String::new(),
            tls_key: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SessionSection {
    pub display: String,
    pub width: u16,
    pub height: u16,
    /// 运行 X 会话的用户；空串表示跟随当前进程用户。
    pub user: String,
    /// 是否自动拉起演示应用（XTerm / Mousepad / xeyes / xclock）。
    pub apps: bool,
}

impl Default for SessionSection {
    fn default() -> Self {
        Self {
            display: ":102".into(),
            width: 1920,
            height: 1080,
            user: String::new(),
            apps: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AuthSection {
    pub username: String,
    /// argon2id PHC 串，绝不明文。
    pub password_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppSection {
    pub theme: String,
    pub wallpaper: String,
}

impl Default for AppSection {
    fn default() -> Self {
        Self {
            theme: "light".into(),
            wallpaper: "assets/wallpaper.jpg".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub server: ServerSection,
    pub session: SessionSection,
    pub auth: AuthSection,
    pub app: AppSection,
    /// 不是配置项：由磁盘上是否存在配置文件推导，导出时忽略。
    #[serde(skip)]
    pub initialized: bool,
}

impl Config {
    /// 当前生效的配置文件路径：`PANDADESK_CONFIG` > `/etc/...` > `~/.pandadesk/config.toml`。
    pub fn path() -> PathBuf {
        if let Ok(custom) = std::env::var("PANDADESK_CONFIG") {
            if !custom.trim().is_empty() {
                return PathBuf::from(custom);
            }
        }
        if Path::new(SYSTEM_PATH).exists() {
            return PathBuf::from(SYSTEM_PATH);
        }
        state_dir().join("config.toml")
    }

    /// 只读加载；文件不存在或解析失败返回 `None`。
    pub fn load_from(path: &Path) -> Option<Config> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut cfg: Config = toml::from_str(&text).ok()?;
        cfg.initialized = true;
        Some(cfg)
    }

    pub fn load() -> Option<Config> {
        Config::load_from(&Config::path())
    }

    /// 读盘 + 环境变量覆盖 + 旧配置迁移；无配置文件时返回默认值（initialized=false）。
    pub fn load_effective() -> Config {
        let mut cfg = Config::load().unwrap_or_default();
        cfg.apply_env();
        cfg.migrate_legacy();
        cfg
    }

    /// 环境变量覆盖（容器/CI 用）。
    pub fn apply_env(&mut self) {
        if let Some(v) = env("PANDADESK_HOST") {
            self.server.host = v;
        }
        if let Some(v) = env("PANDADESK_PORT") {
            if let Ok(p) = v.parse() {
                self.server.port = p;
            }
        }
        if let Some(v) = env("PANDADESK_PUBLIC_URL") {
            self.server.public_url = v;
        }
        if let Some(v) = env("PANDADESK_TLS_CERT") {
            self.server.tls_cert = v;
        }
        if let Some(v) = env("PANDADESK_TLS_KEY") {
            self.server.tls_key = v;
        }
        if let Some(v) = env("PANDADESK_DISPLAY") {
            self.session.display = v;
        }
        if let Some(v) = env("PANDADESK_WIDTH") {
            if let Ok(w) = v.parse() {
                self.session.width = w;
            }
        }
        if let Some(v) = env("PANDADESK_HEIGHT") {
            if let Ok(h) = v.parse() {
                self.session.height = h;
            }
        }
        if let Some(v) = env("PANDADESK_USER") {
            self.session.user = v;
        }
        if let Some(v) = env("PANDADESK_APPS") {
            self.session.apps = v != "0" && !v.eq_ignore_ascii_case("false");
        }
        if let Some(v) = env("PANDADESK_USERNAME") {
            self.auth.username = v;
        }
        if let Some(v) = env("PANDADESK_THEME") {
            self.app.theme = v;
        }
        if let Some(v) = env("PANDADESK_WALLPAPER") {
            self.app.wallpaper = v;
        }
    }

    /// 旧版本兼容：只设了 `PANDADESK_PASSWORD` 的环境，自动迁移成 argon2 配置。
    fn migrate_legacy(&mut self) {
        if self.initialized && !self.auth.password_hash.is_empty() {
            return;
        }
        let Ok(password) = std::env::var("PANDADESK_PASSWORD") else {
            return;
        };
        if password.is_empty() {
            return;
        }
        if self.auth.username.is_empty() {
            self.auth.username = std::env::var("PANDADESK_USERNAME")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(default_username);
        }
        match crate::auth::hash_password(&password) {
            Ok(hash) => {
                self.auth.password_hash = hash;
                self.initialized = true;
                match self.save() {
                    Ok(path) => tracing::info!(
                        "已从环境变量 PANDADESK_PASSWORD 迁移出配置文件 {}（密码已转为 argon2 哈希）",
                        path.display()
                    ),
                    Err(err) => tracing::warn!("迁移配置写盘失败: {err}"),
                }
            }
            Err(err) => tracing::warn!("密码哈希失败，跳过迁移: {err}"),
        }
    }

    /// 原子写：`<path>.tmp` → rename；权限 0600（含密码哈希）。
    pub fn save(&self) -> anyhow::Result<PathBuf> {
        let path = Config::path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<PathBuf> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut clean = self.clone();
        clean.initialized = true;
        let body = toml::to_string_pretty(&clean)?;
        let header = "# PandaDesk 配置\n# 由 `pandadesk init` 或网页安装向导生成；环境变量可覆盖同名字段。\n";
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, format!("{header}{body}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, path)?;
        Ok(path.to_path_buf())
    }

    /// 运行用户的 HOME；用于文件系统与下载目录。
    pub fn user_home(&self) -> PathBuf {
        let user = effective_user(&self.session.user);
        if user == current_user() {
            if let Ok(home) = std::env::var("HOME") {
                if !home.is_empty() {
                    return PathBuf::from(home);
                }
            }
        }
        PathBuf::from(format!("/home/{user}"))
    }

    /// `/api/setup/state` 与 setup 页读的公开视图（不含任何密文）。
    pub fn public_view(&self) -> serde_json::Value {
        serde_json::json!({
            "initialized": self.initialized,
            "server": {
                "host": self.server.host,
                "port": self.server.port,
                "public_url": self.server.public_url,
                "tls": !self.server.tls_cert.is_empty() && !self.server.tls_key.is_empty(),
            },
            "session": {
                "display": self.session.display,
                "width": self.session.width,
                "height": self.session.height,
                "user": effective_user(&self.session.user),
                "apps": self.session.apps,
            },
            "auth": { "username": self.auth.username, "password_set": !self.auth.password_hash.is_empty() },
            "app": { "theme": self.app.theme, "wallpaper": self.app.wallpaper },
            "config_path": Config::path().display().to_string(),
        })
    }
}

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// 状态目录：`$HOME/.pandadesk`，不可写退 `/tmp/.pandadesk`。
pub fn state_dir() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            candidates.push(PathBuf::from(home));
        }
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

pub fn current_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "user".into())
}

/// 配置里 user 为空时用当前进程用户。
pub fn effective_user(configured: &str) -> String {
    if configured.trim().is_empty() {
        current_user()
    } else {
        configured.trim().to_string()
    }
}

fn default_username() -> String {
    "admin".to_string()
}

/// 全局单例：进程内所有模块通过 `config()` 读当次生效配置。
static GLOBAL: OnceLock<RwLock<Config>> = OnceLock::new();

pub fn init_global(cfg: Config) {
    let lock = GLOBAL.get_or_init(|| RwLock::new(cfg.clone()));
    *lock.write().unwrap() = cfg;
}

/// 重新读盘（set 页写完配置后调用）。
pub fn reload_global() -> Config {
    let cfg = Config::load_effective();
    init_global(cfg.clone());
    cfg
}

/// 进程内生效配置快照。
pub fn config() -> Config {
    GLOBAL
        .get_or_init(|| RwLock::new(Config::load_effective()))
        .read()
        .map(|c| c.clone())
        .unwrap_or_default()
}

pub fn initialized() -> bool {
    config().initialized
}

/// X 显示号（`:102` 之类）。
pub fn display_name() -> String {
    config().session.display
}

/// 虚拟屏幕尺寸。
pub fn screen_size() -> (u16, u16) {
    let cfg = config();
    (cfg.session.width, cfg.session.height)
}

/// 运行 X 会话的用户名；配置为空时跟随当前进程用户。
pub fn user_name() -> String {
    effective_user(&config().session.user)
}

/// 该用户的 HOME（文件系统、下载目录、桌面图标都用它）。
pub fn user_home() -> PathBuf {
    config().user_home()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let cfg = Config::default();
        assert_eq!(cfg.server.host, "127.0.0.1");
        assert_eq!(cfg.server.port, 7788);
        assert_eq!(cfg.session.display, ":102");
        assert_eq!((cfg.session.width, cfg.session.height), (1920, 1080));
        assert!(cfg.auth.password_hash.is_empty());
    }

    #[test]
    fn roundtrip_toml() {
        let mut cfg = Config::default();
        cfg.auth.username = "tester".into();
        cfg.auth.password_hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".into();
        cfg.server.public_url = "pandadesk.example.com".into();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.auth.username, "tester");
        assert_eq!(back.auth.password_hash, cfg.auth.password_hash);
        assert_eq!(back.session.display, ":102");
    }

    #[test]
    fn env_overrides() {
        unsafe {
            std::env::set_var("PANDADESK_PORT", "9001");
            std::env::set_var("PANDADESK_DISPLAY", ":55");
        }
        let mut cfg = Config::default();
        cfg.apply_env();
        assert_eq!(cfg.server.port, 9001);
        assert_eq!(cfg.session.display, ":55");
        unsafe {
            std::env::remove_var("PANDADESK_PORT");
            std::env::remove_var("PANDADESK_DISPLAY");
        }
    }

    #[test]
    fn empty_user_follows_process_user() {
        let cfg = Config::default();
        assert_eq!(cfg.session.user, "");
        assert!(!effective_user("").is_empty());
    }
}
