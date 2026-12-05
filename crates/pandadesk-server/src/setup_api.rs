//! 首次安装：没有配置文件时，服务只对外提供安装向导（HTML + 最小 API），
//! 不启动 X 会话、不创建任何演示应用。配置写入成功后本进程优雅退出监听，
//! 由 `serve` 紧接着以桌面模式重新绑定同一端口。

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::config::{self, Config};

const SETUP_HTML: &str = include_str!("../assets/setup.html");
const SETUP_JS: &str = include_str!("../assets/setup.js");
const SETUP_CSS: &str = include_str!("../assets/setup.css");
const WALLPAPER: &[u8] = include_bytes!("../assets/wallpaper.jpg");

pub struct SetupState {
    done: mpsc::Sender<()>,
    cfg: Config,
}

/// 未初始化时在控制台给出指引。
pub fn announce_setup(cfg: &Config) {
    let addr = format!("{}:{}", cfg.server.host, cfg.server.port);
    let path = Config::path();
    eprintln!("PandaDesk 尚未初始化（未找到 {path:?}），已进入首次安装模式。");
    eprintln!("  网页向导：http://{addr}/");
    eprintln!("  命令行向导：pandadesk init");
    eprintln!("  前置检查：pandadesk doctor");
    eprintln!("安装完成前不会启动 X 会话。");
}

pub async fn serve_setup(cfg: Config) -> anyhow::Result<()> {
    let (tx, mut rx) = mpsc::channel::<()>(1);
    let state = Arc::new(SetupState { done: tx, cfg: cfg.clone() });
    let router = Router::new()
        .route("/", get(page))
        .route("/setup", get(page))
        .route("/setup.js", get(js))
        .route("/setup.css", get(css))
        .route("/wallpaper.jpg", get(wallpaper))
        .route("/api/setup/state", get(state_view))
        .route("/api/setup/complete", post(complete))
        .route("/api/setup/selfsigned", post(selfsigned))
        .route("/health", get(|| async { "setup" }))
        .with_state(state);

    let addr = format!("{}:{}", cfg.server.host, cfg.server.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|err| anyhow::anyhow!("绑定 {addr} 失败: {err}"))?;
    tracing::info!("安装模式已就绪: http://{addr}/ （不启动 X 会话）");
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = rx.recv().await;
        })
        .await?;
    tracing::info!("安装完成，切换到桌面模式");
    Ok(())
}

async fn page() -> Response {
    (
        [("cache-control", "no-store"), ("content-type", "text/html; charset=utf-8")],
        Html(SETUP_HTML),
    )
        .into_response()
}

async fn js() -> Response {
    ([("content-type", "text/javascript; charset=utf-8"), ("cache-control", "no-store")], SETUP_JS)
        .into_response()
}

async fn css() -> Response {
    ([("content-type", "text/css; charset=utf-8"), ("cache-control", "no-store")], SETUP_CSS)
        .into_response()
}

async fn wallpaper() -> Response {
    ([("content-type", "image/jpeg"), ("cache-control", "public, max-age=86400")], WALLPAPER)
        .into_response()
}

async fn state_view(State(state): State<Arc<SetupState>>) -> Response {
    let mut view = state.cfg.public_view();
    if let Some(obj) = view.as_object_mut() {
        obj.insert("initialized".into(), serde_json::json!(Config::load().is_some()));
    }
    Json(view).into_response()
}

#[derive(Debug, Deserialize)]
pub struct TlsChoice {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub cert: String,
    #[serde(default)]
    pub key: String,
}

#[derive(Debug, Deserialize)]
pub struct CompleteBody {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub public_url: String,
    #[serde(default)]
    pub tls: Option<TlsChoice>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub wallpaper: Option<String>,
    #[serde(default)]
    pub width: Option<u16>,
    #[serde(default)]
    pub height: Option<u16>,
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub apps: Option<bool>,
}

async fn complete(State(state): State<Arc<SetupState>>, Json(body): Json<CompleteBody>) -> Response {
    // 已经初始化过的一律拒绝：写接口只在"无配置"时可用。
    if Config::load().is_some() {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "ok": false, "error": "已初始化，写接口已关闭" })))
            .into_response();
    }
    let username = body.username.trim().to_string();
    if username.is_empty() || username.len() > 64 {
        return bad("用户名不能为空且不超过 64 字符");
    }
    if body.password.chars().count() < 8 {
        return bad("密码至少 8 位");
    }
    let Ok(hash) = crate::auth::hash_password(&body.password) else {
        return bad("密码哈希失败");
    };

    let mut cfg = state.cfg.clone();
    cfg.auth.username = username;
    cfg.auth.password_hash = hash;
    cfg.initialized = true;
    if !body.public_url.trim().is_empty() {
        cfg.server.public_url = body.public_url.trim().trim_end_matches('/').to_string();
    }
    if let Some(theme) = body.theme.as_deref().filter(|v| *v == "dark" || *v == "light") {
        cfg.app.theme = theme.to_string();
    }
    if let Some(wallpaper) = body.wallpaper.as_deref().filter(|v| !v.trim().is_empty()) {
        cfg.app.wallpaper = wallpaper.to_string();
    }
    if let Some(width) = body.width.filter(|v| *v >= 640) {
        cfg.session.width = width;
    }
    if let Some(height) = body.height.filter(|v| *v >= 480) {
        cfg.session.height = height;
    }
    if let Some(display) = body.display.as_deref().map(str::trim).filter(|v| v.starts_with(':')) {
        cfg.session.display = display.to_string();
    }
    if let Some(apps) = body.apps {
        cfg.session.apps = apps;
    }
    if let Some(tls) = body.tls {
        match tls.mode.as_str() {
            "existing" => {
                if !tls.cert.trim().is_empty() && !tls.key.trim().is_empty() {
                    if !std::path::Path::new(tls.cert.trim()).exists() {
                        return bad("证书文件不存在");
                    }
                    if !std::path::Path::new(tls.key.trim()).exists() {
                        return bad("私钥文件不存在");
                    }
                    cfg.server.tls_cert = tls.cert.trim().to_string();
                    cfg.server.tls_key = tls.key.trim().to_string();
                }
            }
            "selfsigned" => {
                if cfg.server.tls_cert.is_empty() || !PathBuf::from(&cfg.server.tls_cert).exists() {
                    match generate_selfsigned(&cfg) {
                        Ok((cert, key)) => {
                            cfg.server.tls_cert = cert;
                            cfg.server.tls_key = key;
                        }
                        Err(err) => return bad(&format!("自签名证书生成失败: {err}")),
                    }
                }
            }
            _ => {
                cfg.server.tls_cert.clear();
                cfg.server.tls_key.clear();
            }
        }
    }

    let path = match cfg.save() {
        Ok(path) => path,
        Err(err) => return bad(&format!("写入配置失败: {err}")),
    };
    // 立刻生效（本进程马上切到桌面模式，新配置重新读盘）。
    config::init_global(cfg.clone());
    tracing::info!("安装完成：配置已写入 {}", path.display());
    let _ = state.done.try_send(());

    Json(serde_json::json!({
        "ok": true,
        "config_path": path.display().to_string(),
        "username": cfg.auth.username,
        "next": "/",
    }))
    .into_response()
}

fn bad(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "ok": false, "error": message })),
    )
        .into_response()
}

/// 生成自签名证书（带 SAN），落在状态目录的 certs/ 下，有效期 825 天。
pub fn generate_selfsigned(cfg: &Config) -> Result<(String, String), String> {
    let dir = config::state_dir().join("certs");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let cert = dir.join("pandadesk.crt");
    let key = dir.join("pandadesk.key");
    let host = if cfg.server.host == "0.0.0.0" { "localhost" } else { cfg.server.host.as_str() };
    let san = format!("subjectAltName=DNS:{host},DNS:localhost,IP:127.0.0.1");
    let output = std::process::Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "825", "-subj",
            "/CN=PandaDesk Self-Signed", "-addext", &san, "-keyout",
        ])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output()
        .map_err(|e| format!("无法执行 openssl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600));
    }
    Ok((cert.display().to_string(), key.display().to_string()))
}

async fn selfsigned(State(state): State<Arc<SetupState>>) -> Response {
    if Config::load().is_some() {
        return (StatusCode::FORBIDDEN, "already initialized").into_response();
    }
    match generate_selfsigned(&state.cfg) {
        Ok((cert, key)) => Json(serde_json::json!({
            "ok": true,
            "cert": cert,
            "key": key,
            "note": "浏览器需手动信任该自签名证书",
        }))
        .into_response(),
        Err(err) => bad(&err),
    }
}

/// 已初始化后仍注册这些路径，但一律 403：写接口只在"无配置"时可用。
pub fn closed_router<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    async fn forbidden() -> Response {
        (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": "已初始化，安装接口已关闭" })),
        )
            .into_response()
    }
    Router::new()
        .route("/api/setup/state", get(forbidden))
        .route("/api/setup/complete", post(forbidden))
        .route("/api/setup/selfsigned", post(forbidden))
}
