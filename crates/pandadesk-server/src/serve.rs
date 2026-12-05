//! WebSocket 会话网关：转发场景与瓦片，接收输入并投递给 X 会话。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use pandadesk_proto::{ClientMsg, InputEvent, InputKind, ServerMsg, TILE};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};

use crate::auth::AuthManager;
use crate::config::Config;
use crate::persist::{Persist, SessionSnapshot};
use crate::session::{Cmd, Event, Session};

#[path = "fs.rs"]
mod fs;

const INDEX_HTML: &str = include_str!("../assets/index.html");
const APP_JS: &str = include_str!("../assets/app.js");
const STYLE_CSS: &str = include_str!("../assets/style.css");
const SHELL_JS: &str = include_str!("../assets/ui-shell.js");
const SHELL_CSS: &str = include_str!("../assets/ui-shell.css");
const FINDER_JS: &str = include_str!("../assets/finder.js");
const FINDER_CSS: &str = include_str!("../assets/finder.css");
const FILEICONS_JS: &str = include_str!("../assets/fileicons.js");
const DOWNLOADS_JS: &str = include_str!("../assets/downloads.js");
const DOWNLOADS_CSS: &str = include_str!("../assets/downloads.css");
const FILEICONS_JSON: &str = include_str!("../assets/fileicons/fileicons.json");

const ICONS: &[(&str, &[u8])] = &[
    ("finder", include_bytes!("../assets/icons/finder.png")),
    ("terminal", include_bytes!("../assets/icons/terminal.png")),
    ("appstore", include_bytes!("../assets/icons/appstore.png")),
    ("launchpad", include_bytes!("../assets/icons/launchpad.png")),
    ("safari", include_bytes!("../assets/icons/safari.png")),
    (
        "system-preferences",
        include_bytes!("../assets/icons/system-preferences.png"),
    ),
];
const WALLPAPER: &[u8] = include_bytes!("../assets/wallpaper.jpg");

const FPS: u8 = 60;

struct App {
    session: Arc<Session>,
    auth: Arc<AuthManager>,
    persist: Arc<Persist>,
    conns: AtomicU64,
    /// 最近一秒发出的画面字节数（瓦片 / 整窗帧）。
    bytes: Arc<AtomicU64>,
    prefix: String,
    cfg: Config,
}

/// 服务入口：先读配置；没有配置就只跑安装向导，装完再以桌面模式接管同一端口。
pub async fn serve(addr_override: Option<String>) -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .try_init();

    let mut cfg = Config::load_effective();
    if let Some(target) = addr_override.as_deref().filter(|v| !v.trim().is_empty()) {
        let (host, port) = split_host_port(target)?;
        cfg.server.host = host;
        cfg.server.port = port;
    }
    crate::config::init_global(cfg.clone());

    if !cfg.initialized {
        crate::setup_api::announce_setup(&cfg);
        crate::setup_api::serve_setup(cfg.clone()).await?;
        cfg = crate::config::reload_global();
    }
    cfg.initialized = true;
    crate::config::init_global(cfg.clone());
    run_full(cfg).await
}

fn split_host_port(target: &str) -> anyhow::Result<(String, u16)> {
    let target = target.trim();
    match target.rsplit_once(':') {
        Some((host, port)) => Ok((
            if host.is_empty() { "127.0.0.1".to_string() } else { host.to_string() },
            port.parse().map_err(|_| anyhow::anyhow!("端口无效: {port}"))?,
        )),
        None => Ok((target.to_string(), crate::config::config().server.port)),
    }
}

async fn run_full(cfg: Config) -> anyhow::Result<()> {
    let display_name = cfg.session.display.clone();
    let spawn_apps = cfg.session.apps;

    let (tx, _) = broadcast::channel::<Arc<Event>>(64);
    let session = Arc::new(Session::start(
        &display_name,
        cfg.session.width,
        cfg.session.height,
        spawn_apps,
        tx,
    )?);

    let persist = Arc::new(Persist::load());
    let auth = Arc::new(AuthManager::load(persist.dir.clone(), &cfg.auth));

    let app = Arc::new(App {
        session,
        auth,
        persist,
        conns: AtomicU64::new(0),
        bytes: Arc::new(AtomicU64::new(0)),
        cfg: cfg.clone(),
        prefix: format!(
            "{:x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ),
    });

    // 带宽统计：每秒把累计字节换算成 kbps，经会话广播给所有 WS 客户端。
    let stats_session = app.session.clone();
    let stats_bytes = app.bytes.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let bytes = stats_bytes.swap(0, Ordering::Relaxed);
            let kbps = (bytes * 8).div_ceil(1000) as u32;
            let _ = stats_session.tx.send(Arc::new(Event::Stats { kbps }));
        }
    });

    let router = Router::new()
        .route("/", get(index))
        .route("/setup", get(setup_forbidden))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/ui-shell.js", get(shell_js))
        .route("/ui-shell.css", get(shell_css))
        .route("/finder.js", get(finder_js))
        .route("/finder.css", get(finder_css))
        .route("/fileicons.js", get(fileicons_js))
        .route("/fileicons/{name}", get(fileicon_asset))
        .route("/wallpaper.jpg", get(wallpaper))
        .route("/fonts/inter-{weight}", get(font))
        .route("/icons/{name}", get(icon))
        .route("/api/system", get(system_info))
        .route("/api/config/public", get(public_config))
        .route("/api/env", get(env_info))
        .route("/downloads.js", get(downloads_js))
        .route("/downloads.css", get(downloads_css))
        .route("/api/downloads/catalog", get(crate::downloads::catalog))
        .route("/api/downloads/start", axum::routing::post(crate::downloads::start))
        .route("/api/downloads/job/{id}", get(crate::downloads::job))
        .route("/api/downloads/log/{id}", get(crate::downloads::log))
        .route("/api/downloads/cancel", axum::routing::post(crate::downloads::cancel))
        .route("/api/auth/login", axum::routing::post(auth_login))
        .route("/api/auth/verify", get(auth_verify))
        .route("/api/auth/logout", axum::routing::post(auth_logout))
        .route("/api/timezone", axum::routing::post(set_timezone))
        .route("/api/store/apps", get(store_apps))
        .route("/api/store/catalog", get(crate::store::catalog))
        .route("/api/store/app/{id}", get(crate::store::detail))
        .route("/api/store/icon", get(crate::store::icon))
        .route("/api/store/install", axum::routing::post(crate::store::install))
        .route("/api/store/job/{id}", get(crate::store::job))
        .route("/api/store/remove", axum::routing::post(crate::store::remove))
        .route("/api/store/updates", get(crate::store::updates))
        .route("/api/desktop/apps", get(desktop_apps))
        .route("/api/desktop/launch", axum::routing::post(launch_desktop))
        .route("/api/open", axum::routing::post(open_path))
        .route("/api/file", get(read_file))
        .route("/api/store/sources", get(store_sources))
        .route("/api/store/ping", axum::routing::post(store_ping))
        .route("/api/launch", axum::routing::post(launch_app))
        .route("/api/theme", axum::routing::post(set_theme))
        .route("/api/display/modes", get(display_modes))
        .route("/api/display/set", axum::routing::post(display_set))
        .route("/api/display/quality", get(display_quality))
        .route("/api/display/quality", axum::routing::post(display_quality_set))
        .route("/api/display/tiles", axum::routing::post(display_tiles))
        .route("/api/clipboard", get(read_clipboard))
        .route("/api/proxy", get(proxy_page))
        .route("/api/render", get(server_render))
        .route("/api/favicon", get(site_favicon))
        .route("/api/files", get(list_files))
        .route("/api/fs/list", get(crate::serve::fs::list))
        .route("/api/fs/resolve", get(crate::serve::fs::resolve))
        .route("/api/fs/search", get(crate::serve::fs::search))
        .route("/api/fs/cancel", axum::routing::post(crate::serve::fs::cancel))
        .route("/api/fs/rename", axum::routing::post(crate::serve::fs::rename))
        .route("/api/fs/trash", axum::routing::post(crate::serve::fs::trash))
        .route("/health", get(|| async { "ok" }))
        .merge(crate::setup_api::closed_router())
        .route("/ws", get(ws_handler))
        .route("/ws/browser", get(browser_ws))
        .route("/api/browser/navigate", get(browser_navigate))
        .with_state(app);

    let addr = format!("{}:{}", cfg.server.host, cfg.server.port);
    let listener = TcpListener::bind(&addr).await?;
    tracing::info!(
        "PandaDesk 已启动: http://{addr} (display {display_name}, 用户 {})",
        crate::config::user_name()
    );
    axum::serve(listener, router).await?;
    Ok(())
}

async fn public_config() -> impl IntoResponse {
    // 只暴露用户名、端口、外观等非敏感字段，绝不含 password_hash。
    Json(crate::config::config().public_view())
}

async fn setup_forbidden() -> impl IntoResponse {
    (StatusCode::FORBIDDEN, "已初始化，安装接口已关闭")
}

async fn index() -> impl IntoResponse {
    ([("cache-control", "no-store")], Html(INDEX_HTML))
}

async fn wallpaper() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/webp"),
            (header::CACHE_CONTROL, "public, max-age=604800"),
        ],
        WALLPAPER,
    )
}

#[derive(serde::Serialize)]
struct SystemInfo {
    os: String,
    kernel: String,
    host: String,
    user: String,
    tz: String,
    uptime: u64,
    display: String,
}

fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

fn current_tz() -> String {
    let session = read_trim("/tmp/pandadesk-timezone");
    if !session.is_empty() {
        return session;
    }
    std::env::var("TZ")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            let tz = read_trim("/etc/timezone");
            if tz.is_empty() { "UTC".into() } else { tz }
        })
}

#[allow(dead_code)]
fn desktop_entries() -> Vec<serde_json::Value> {
    let mut apps = Vec::new();
    let dirs = ["/usr/share/applications", "/usr/local/share/applications"];
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let mut name = String::new();
            let mut icon = String::new();
            let mut comment = String::new();
            let mut exec = String::new();
            let mut hidden = false;
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("Name=") { if name.is_empty() { name = v.to_string(); } }
                if let Some(v) = line.strip_prefix("Icon=") { icon = v.to_string(); }
                if let Some(v) = line.strip_prefix("Comment=") { if comment.is_empty() { comment = v.to_string(); } }
                if let Some(v) = line.strip_prefix("Exec=") { exec = v.split('%').next().unwrap_or("").trim().to_string(); }
                if line.trim() == "NoDisplay=true" { hidden = true; }
            }
            if name.is_empty() || hidden || exec.is_empty() { continue; }
            apps.push(serde_json::json!({
                "name": name,
                "icon": icon,
                "comment": comment,
                "exec": exec,
                "id": path.file_stem().and_then(|s| s.to_str()).unwrap_or("app"),
            }));
        }
    }
    apps.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    apps.dedup_by(|a, b| a["name"] == b["name"]);
    apps
}

async fn store_apps() -> impl IntoResponse {
    Json(serde_json::json!({ "apps": crate::store::desktop_apps() }))
}

async fn desktop_apps() -> impl IntoResponse {
    Json(serde_json::json!({ "apps": crate::store::desktop_apps() }))
}

#[derive(serde::Deserialize)]
struct OpenBody { path: String }

async fn open_path(Json(body): Json<OpenBody>) -> impl IntoResponse {
    let path = body.path;
    if !path.starts_with('/') || !std::path::Path::new(&path).exists() {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    }
    let display = crate::config::display_name();
    match std::process::Command::new("xdg-open").arg(&path).env("DISPLAY", display).spawn() {
        Ok(_) => (StatusCode::OK, "opened").into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "open failed").into_response(),
    }
}


#[derive(serde::Deserialize)]
struct DeskLaunchBody { path: String }

async fn launch_desktop(Json(body): Json<DeskLaunchBody>) -> impl IntoResponse {
    let path = body.path;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    let allowed = path.starts_with(&home) || path.starts_with("/usr/share/applications");
    if !allowed {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let exec = text.lines().find_map(|line| line.strip_prefix("Exec=")).unwrap_or("").trim().to_string();
    if exec.is_empty() {
        return (StatusCode::BAD_REQUEST, "no exec").into_response();
    }
    let display = crate::config::display_name();
    let cmd = exec.split('%').next().unwrap_or("").trim().to_string();
    match std::process::Command::new("bash").arg("-lc").arg(format!("{cmd} &")).env("DISPLAY", display).spawn() {
        Ok(_) => (StatusCode::OK, "launched").into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "launch failed").into_response(),
    }
}

#[derive(serde::Deserialize)]
struct FileQuery { path: String }

async fn read_file(Query(query): Query<FileQuery>) -> impl IntoResponse {
    // 与 list_files 用同一套家目录判定，否则预览打开 ~/Desktop 里的文件会被 403 挡掉
    let home = crate::config::user_home().display().to_string();
    let path = query.path;
    let allowed = path.starts_with(&home)
        || path.starts_with("/usr/share/")
        || path.starts_with("/tmp/");
    if !allowed || !std::path::Path::new(&path).exists() {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    if bytes.len() > 30_000_000 {
        return (StatusCode::PAYLOAD_TOO_LARGE, "too large").into_response();
    }
    let ext = std::path::Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or("");
    let ct = match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "md" | "rs" | "js" | "css" | "html" | "json" | "toml" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    ([(header::CONTENT_TYPE, ct), (header::CACHE_CONTROL, "public, max-age=300")], bytes).into_response()
}

async fn store_sources() -> impl IntoResponse {
    let mut uris = Vec::new();
    let mut files = vec![std::path::PathBuf::from("/etc/apt/sources.list")];
    if let Ok(entries) = std::fs::read_dir("/etc/apt/sources.list.d") {
        for entry in entries.flatten() {
            files.push(entry.path());
        }
    }
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') { continue; }
            if let Some(rest) = line.strip_prefix("deb ") {
                if let Some(url) = rest.split_whitespace().next() {
                    if !uris.contains(&url.to_string()) { uris.push(url.to_string()); }
                }
            }
        }
    }
    Json(serde_json::json!({
        "sources": uris,
        "mirrors": [
            {"name": "Ubuntu 官方", "url": "http://archive.ubuntu.com/ubuntu"},
            {"name": "清华 TUNA", "url": "https://mirrors.tuna.tsinghua.edu.cn/ubuntu"},
            {"name": "中科大 USTC", "url": "https://mirrors.ustc.edu.cn/ubuntu"},
            {"name": "阿里云", "url": "https://mirrors.aliyun.com/ubuntu"},
            {"name": "华为云", "url": "https://repo.huaweicloud.com/ubuntu"},
        ]
    }))
}

#[derive(serde::Deserialize)]
struct PingBody { url: String }

async fn store_ping(Json(body): Json<PingBody>) -> impl IntoResponse {
    if !body.url.starts_with("http://") && !body.url.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "invalid url").into_response();
    }
    let output = std::process::Command::new("curl")
        .args(["-sS", "-o", "/dev/null", "-m", "6", "-w", "%{time_total}", &body.url])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let total: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0.0);
            (StatusCode::OK, format!("{:.0}", total * 1000.0)).into_response()
        }
        _ => (StatusCode::BAD_GATEWAY, "unreachable").into_response(),
    }
}

#[derive(serde::Deserialize)]
struct ThemeBody { mode: String }

async fn set_theme(Json(body): Json<ThemeBody>) -> impl IntoResponse {
    let mode = if body.mode == "dark" { "dark" } else { "light" };
    let _ = std::fs::write("/tmp/pandadesk-theme", mode);
    (StatusCode::OK, mode).into_response()
}

/// 按当前落盘配置组装一条 Display 广播（视口 + 清晰度 + 编码模式）。
fn broadcast_display(app: &App) {
    let quality = crate::display::load_quality();
    let whole = crate::display::load_tiles_mode() == crate::display::TileMode::Window;
    let (w, h) = crate::display::current_screen();
    let _ = app.session.tx.send(Arc::new(Event::Display {
        width: w as u16,
        height: h as u16,
        scale: quality.scale as u8,
        whole,
        level: quality.level.as_str().to_string(),
    }));
}

async fn display_modes() -> impl IntoResponse {
    let (w, h) = crate::display::current_screen();
    let modes: Vec<serde_json::Value> = crate::display::MODES
        .iter()
        .map(|(mw, mh)| serde_json::json!({ "w": mw, "h": mh }))
        .collect();
    Json(serde_json::json!({
        "current": { "w": w, "h": h },
        "modes": modes,
    }))
}

#[derive(serde::Deserialize)]
struct DisplaySetBody {
    w: u32,
    h: u32,
}

async fn display_set(
    State(app): State<Arc<App>>,
    Json(body): Json<DisplaySetBody>,
) -> Response {
    match crate::display::set_resolution(body.w, body.h) {
        Ok(result) => {
            broadcast_display(&app);
            app.session.send(crate::session::Cmd::RefreshAll);
            Json(serde_json::json!({
                "ok": true,
                "mode": { "w": result.w, "h": result.h },
                "method": result.method,
                "windows": result.windows,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err })),
        )
            .into_response(),
    }
}

async fn display_quality() -> impl IntoResponse {
    let q = crate::display::load_quality();
    Json(serde_json::json!({
        "level": q.level.as_str(),
        "scale": q.scale,
        "bandwidth_kbps": q.bandwidth_kbps,
    }))
}

#[derive(serde::Deserialize)]
struct QualityBody {
    level: String,
}

async fn display_quality_set(
    State(app): State<Arc<App>>,
    Json(body): Json<QualityBody>,
) -> Response {
    let Some(level) = crate::display::Level::parse(&body.level) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "清晰度档位无效，可选 standard / high / ultra" })),
        )
            .into_response();
    };
    let q = crate::display::save_quality(level);
    broadcast_display(&app);
    Json(serde_json::json!({
        "ok": true,
        "level": q.level.as_str(),
        "scale": q.scale,
        "bandwidth_kbps": q.bandwidth_kbps,
    }))
    .into_response()
}

#[derive(serde::Deserialize)]
struct TilesBody {
    mode: String,
}

async fn display_tiles(
    State(app): State<Arc<App>>,
    Json(body): Json<TilesBody>,
) -> Response {
    let Some(mode) = crate::display::TileMode::parse(&body.mode) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "编码模式无效，可选 tile / window" })),
        )
            .into_response();
    };
    let saved = crate::display::save_tiles_mode(mode);
    broadcast_display(&app);
    Json(serde_json::json!({ "ok": true, "mode": saved.as_str() })).into_response()
}

#[derive(serde::Deserialize)]
struct LaunchBody { app: String }

async fn launch_app(Json(body): Json<LaunchBody>) -> impl IntoResponse {
    let display = crate::config::display_name();
    let (program, args): (&str, Vec<&str>) = match body.app.as_str() {
        "mousepad" => ("mousepad", vec![]),
        "xterm" => ("xterm", vec![]),
        "xclock" => ("xclock", vec![]),
        "xeyes" => ("xeyes", vec![]),
        _ => return (StatusCode::BAD_REQUEST, "unknown app").into_response(),
    };
    let dark = std::fs::read_to_string("/tmp/pandadesk-theme").map(|v| v.trim() == "dark").unwrap_or(false);
    let mut command = std::process::Command::new(program);
    command
        .args(&args)
        .env("DISPLAY", &display)
        .env("GTK_CSD", "0");
    if dark {
        command.env("GTK_THEME", "Adwaita:dark");
    }
    match command.spawn()
    {
        Ok(child) => (StatusCode::OK, format!("{}", child.id())).into_response(),
        Err(err) => (StatusCode::BAD_GATEWAY, err.to_string()).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct FilesQuery { path: Option<String> }

async fn list_files(Query(query): Query<FilesQuery>) -> impl IntoResponse {
    let home = crate::config::user_home().display().to_string();
    let base = query.path.unwrap_or_else(|| home.clone());
    // `~/…` 与单独的 `~` 都要落到工作站家目录，否则访达侧栏的“桌面/文稿/下载”会打不开
    let base = match base.strip_prefix("~/") {
        Some(rest) => format!("{home}/{rest}"),
        None if base == "~" => home.clone(),
        None => base,
    };
    let root = std::path::PathBuf::from(&base);
    if !root.is_dir() {
        return (StatusCode::BAD_REQUEST, "not a directory").into_response();
    }
    let mut entries = Vec::new();
    if let Ok(read) = std::fs::read_dir(&root) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            entries.push(serde_json::json!({
                "name": name,
                "dir": is_dir,
                "size": size,
            }));
        }
    }
    entries.sort_by(|a, b| {
        let ad = a["dir"].as_bool().unwrap_or(false);
        let bd = b["dir"].as_bool().unwrap_or(false);
        bd.cmp(&ad).then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    Json(serde_json::json!({ "path": base, "entries": entries })).into_response()
}

#[derive(serde::Deserialize)]
struct ProxyQuery { url: String }

const BROWSER_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";

/// 代理页注入：把页面标题与链接点击回传给宿主窗口，让 Safari 的地址栏、
/// 历史栈和标签页标题拿到真实数据；同时保证后续点击继续走代理而不是直连。
const PROXY_STYLE: &str = r#"<style>::-webkit-scrollbar{width:9px;height:9px}::-webkit-scrollbar-thumb{background:rgba(0,0,0,.26);border-radius:9px}::-webkit-scrollbar-thumb:hover{background:rgba(0,0,0,.4)}::-webkit-scrollbar-track{background:transparent}</style>"#;

const PROXY_BRIDGE: &str = r##"<script>(function(){var P=function(m){try{parent.postMessage(Object.assign({pandadesk:1},m),"*")}catch(e){}};var T=function(){P({kind:"title",title:document.title})};window.addEventListener("load",function(){setTimeout(T,0)});setTimeout(T,700);setTimeout(T,2500);document.addEventListener("click",function(e){var a=e.target&&e.target.closest?e.target.closest("a[href]"):null;if(!a)return;var h=a.getAttribute("href");if(!h||h.charAt(0)==="#"||/^(javascript|mailto|tel|data):/i.test(h))return;var u;try{u=new URL(h,document.baseURI).href}catch(x){return}if(!/^https?:/i.test(u))return;e.preventDefault();e.stopPropagation();P({kind:"nav",url:u})},true);})();</script>"##;

fn inject_head(html: &str, base: &str, extra: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if let Some(pos) = lower.find("<head") {
        if let Some(close) = lower[pos..].find('>') {
            let idx = pos + close + 1;
            let mut out = String::with_capacity(html.len() + base.len() + extra.len() + 16);
            out.push_str(&html[..idx]);
            out.push_str(base);
            out.push_str(extra);
            out.push_str(&html[idx..]);
            return out;
        }
    }
    format!("<head>{base}{extra}</head>{html}")
}

async fn server_render(Query(query): Query<ProxyQuery>) -> impl IntoResponse {
    if !query.url.starts_with("http://") && !query.url.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "invalid url").into_response();
    }
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let shot = std::env::temp_dir().join(format!("pandadesk-shot-{}.png", SEQ.fetch_add(1, Ordering::Relaxed)));
    let status = std::process::Command::new("/usr/local/bin/chromium")
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-dev-shm-usage",
            "--use-angle=swiftshader",
            "--enable-unsafe-swiftshader",
            "--hide-scrollbars",
            "--window-size=1280,820",
            "--virtual-time-budget=9000",
            &format!("--user-data-dir={}", std::env::temp_dir().join(format!("pandadesk-prof-{}", SEQ.fetch_add(1, Ordering::Relaxed))).display()),
            &format!("--screenshot={}", shot.display()),
            &query.url,
        ])
        .env_remove("DISPLAY")
        .output();
    if let Ok(out) = &status {
        if !out.status.success() {
            let _ = std::fs::write("/tmp/pd-render.log", String::from_utf8_lossy(&out.stderr).as_bytes());
        }
    }
    let bytes = std::fs::read(&shot).ok();
    let _ = std::fs::remove_file(&shot);
    match (status, bytes) {
        (Ok(st), Some(data)) if st.status.success() && !data.is_empty() => {
            (StatusCode::OK, [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-store")], data).into_response()
        }
        _ => (
            StatusCode::BAD_GATEWAY,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            format!("<html><body style=\"font:14px -apple-system;padding:40px\">服务器渲染 {} 失败</body></html>", query.url),
        )
            .into_response(),
    }
}

async fn proxy_page(Query(query): Query<ProxyQuery>) -> impl IntoResponse {
    if !query.url.starts_with("http://") && !query.url.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "invalid url").into_response();
    }
    let output = std::process::Command::new("curl")
        .args(["-sL", "--compressed", "-m", "20", "-A", BROWSER_UA, &query.url])
        .output();
    match output {
        Ok(out) if out.status.success() && !out.stdout.is_empty() => {
            let html = String::from_utf8_lossy(&out.stdout).to_string();
            let base = format!("<base href=\"{}\">", query.url.replace('"', "%22"));
            let html = inject_head(&html, &base, &format!("{PROXY_STYLE}{PROXY_BRIDGE}"));
            (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
        }
        _ => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            format!(
                "<html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>无法打开页面</title></head><body style=\"font:14px -apple-system,BlinkMacSystemFont,'Inter',sans-serif;padding:56px 48px;color:#3a3d42;background:#fff\"><h3 style=\"font-weight:600\">Safari 无法打开页面</h3><p style=\"color:#6d727a;max-width:520px;line-height:1.5\">服务器未能连接到 {}。请检查网址是否正确，或稍后重试。</p></body></html>",
                query.url
            ),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct FavQuery { url: String }

fn fav_cache() -> &'static Mutex<HashMap<String, (String, Vec<u8>)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Vec<u8>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn origin_of(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = if let Some(r) = url.strip_prefix("https://") {
        ("https://", r)
    } else if let Some(r) = url.strip_prefix("http://") {
        ("http://", r)
    } else {
        return None;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    if host.is_empty() || host.contains(' ') || host.contains('"') || host.contains('<') {
        return None;
    }
    Some((format!("{scheme}{host}"), host.to_string()))
}

fn curl_fetch_icon(url: &str) -> Option<(String, Vec<u8>)> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "pandadesk-fav-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let out = std::process::Command::new("curl")
        .args([
            "-sL",
            "-m",
            "8",
            "-A",
            BROWSER_UA,
            "-o",
            tmp.to_str().unwrap_or("/tmp/pandadesk-fav"),
            "-w",
            "%{http_code} %{content_type}",
            url,
        ])
        .output()
        .ok()?;
    let meta = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let mut parts = meta.splitn(2, ' ');
    let code = parts.next().unwrap_or("");
    let ctype = parts.next().unwrap_or("").trim().to_string();
    let bytes = std::fs::read(&tmp).unwrap_or_default();
    let _ = std::fs::remove_file(&tmp);
    if code == "200" && !bytes.is_empty() && !ctype.starts_with("text/html") {
        Some((ctype, bytes))
    } else {
        None
    }
}

fn find_icon_href(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find("<link") {
        let start = from + pos;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
        let tag = &lower[start..end];
        if tag.contains("icon") {
            if let Some(href_pos) = tag.find("href=") {
                let rest = &html[start + href_pos + 5..end];
                let quote = rest.chars().next()?;
                if quote == '"' || quote == '\'' {
                    let val = &rest[1..];
                    if let Some(q) = val.find(quote) {
                        return Some(val[..q].to_string());
                    }
                }
            }
        }
        from = end + 1;
        if from >= lower.len() {
            break;
        }
    }
    None
}

fn resolve_href(origin: &str, href: &str) -> Option<String> {
    if href.starts_with("http://") || href.starts_with("https://") {
        Some(href.to_string())
    } else if let Some(rest) = href.strip_prefix("//") {
        Some(format!("https://{rest}"))
    } else if href.starts_with('/') {
        Some(format!("{origin}{href}"))
    } else if href.is_empty() || href.starts_with("data:") {
        None
    } else {
        Some(format!("{origin}/{href}"))
    }
}

async fn site_favicon(Query(query): Query<FavQuery>) -> impl IntoResponse {
    let Some((origin, host)) = origin_of(&query.url) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Some((ctype, bytes)) = fav_cache().lock().unwrap().get(&host).cloned() {
        return (
            [(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "public, max-age=86400".into())],
            bytes,
        )
            .into_response();
    }

    let mut icon = curl_fetch_icon(&format!("{origin}/favicon.ico"))
        .or_else(|| curl_fetch_icon(&format!("{origin}/apple-touch-icon.png")))
        .or_else(|| curl_fetch_icon(&format!("{origin}/apple-touch-icon-precomposed.png")));

    if icon.is_none() {
        if let Ok(out) = std::process::Command::new("curl")
            .args(["-sL", "--compressed", "-m", "10", "-A", BROWSER_UA, &query.url])
            .output()
        {
            let html = String::from_utf8_lossy(&out.stdout);
            if let Some(href) = find_icon_href(&html) {
                if let Some(url) = resolve_href(&origin, &href) {
                    icon = curl_fetch_icon(&url);
                }
            }
        }
    }

    match icon {
        Some((mut ctype, bytes)) => {
            if ctype.is_empty() {
                ctype = "image/png".into();
            }
            let mut cache = fav_cache().lock().unwrap();
            if cache.len() < 256 {
                cache.insert(host, (ctype.clone(), bytes.clone()));
            }
            (
                [(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "public, max-age=86400".into())],
                bytes,
            )
                .into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn read_clipboard() -> impl IntoResponse {
    let display = crate::config::display_name();
    match std::process::Command::new("xclip")
        .args(["-selection", "primary", "-o"])
        .env("DISPLAY", &display)
        .output()
    {
        Ok(out) if out.status.success() => {
            (StatusCode::OK, String::from_utf8_lossy(&out.stdout).to_string()).into_response()
        }
        _ => (StatusCode::NOT_FOUND, "clipboard unavailable").into_response(),
    }
}

#[derive(serde::Deserialize, Default)]
struct EnvQuery {
    raw: Option<String>,
}

async fn env_info(Query(q): Query<EnvQuery>) -> Response {
    if q.raw.as_deref() == Some("1") {
        return (
            [
                ("content-type", "application/json; charset=utf-8"),
                ("cache-control", "no-store"),
            ],
            crate::env::snapshot_raw(),
        )
            .into_response();
    }
    Json(crate::env::snapshot()).into_response()
}

async fn downloads_js() -> impl IntoResponse {
    (
        [
            ("content-type", "text/javascript; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        DOWNLOADS_JS,
    )
}

async fn downloads_css() -> impl IntoResponse {
    (
        [
            ("content-type", "text/css; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        DOWNLOADS_CSS,
    )
}

#[derive(serde::Deserialize)]
struct LoginBody {
    user: String,
    password: String,
}

async fn auth_login(
    State(app): State<Arc<App>>,
    Json(body): Json<LoginBody>,
) -> Response {
    match app.auth.login(&body.user, &body.password) {
        Some((token, user, expires_in)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "token": token,
                "user": user,
                "expires_in": expires_in,
            })),
        )
            .into_response(),
        None => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "bad-credentials" })),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct VerifyQuery {
    token: Option<String>,
}

async fn auth_verify(
    State(app): State<Arc<App>>,
    Query(query): Query<VerifyQuery>,
) -> Response {
    let token = query.token.unwrap_or_default();
    match app.auth.verify(&token) {
        Some(user) => Json(serde_json::json!({ "ok": true, "user": user })).into_response(),
        None => Json(serde_json::json!({ "ok": false, "user": "" })).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct LogoutBody {
    token: String,
}

async fn auth_logout(State(app): State<Arc<App>>, Json(body): Json<LogoutBody>) -> Response {
    app.auth.logout(&body.token);
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn system_info() -> impl IntoResponse {
    let os = read_trim("/etc/os-release")
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
        .unwrap_or_else(|| "Linux".into());
    let kernel = read_trim("/proc/version")
        .split_whitespace()
        .nth(2)
        .unwrap_or("6.x")
        .to_string();
    let uptime = read_trim("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let body = SystemInfo {
        os,
        kernel,
        host: read_trim("/proc/sys/kernel/hostname"),
        user: crate::config::user_name(),
        tz: current_tz(),
        uptime,
        display: crate::config::display_name(),
    };
    Json(body)
}

#[derive(serde::Deserialize)]
struct TimezoneBody {
    zone: String,
}

async fn set_timezone(Json(body): Json<TimezoneBody>) -> impl IntoResponse {
    let zone = body.zone;
    if !zone
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
        || !std::path::Path::new("/usr/share/zoneinfo")
            .join(&zone)
            .exists()
    {
        return (StatusCode::BAD_REQUEST, "invalid zone").into_response();
    }

    let timedatectl = std::process::Command::new("sudo")
        .args(["-n", "timedatectl", "set-timezone", &zone])
        .status();
    if !matches!(timedatectl, Ok(s) if s.success()) {
        let _ = std::process::Command::new("sudo")
            .args([
                "-n",
                "ln",
                "-sf",
                &format!("/usr/share/zoneinfo/{zone}"),
                "/etc/localtime",
            ])
            .status();
        let _ = std::fs::write("/tmp/pandadesk-timezone", &zone);
    }
    (StatusCode::OK, zone).into_response()
}

async fn font(Path(weight): Path<String>) -> impl IntoResponse {
    let bytes: &[u8] = match weight.as_str() {
        "400" => include_bytes!("../assets/fonts/inter-400.woff2"),
        "500" => include_bytes!("../assets/fonts/inter-500.woff2"),
        _ => include_bytes!("../assets/fonts/inter-600.woff2"),
    };
    (
        [
            (header::CONTENT_TYPE, "font/woff2"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
}

async fn icon(Path(name): Path<String>) -> impl IntoResponse {
    // 真机安装的应用图标直接从磁盘读（VS Code 等），不进二进制
    if let Some(path) = host_icon_path(&name) {
        if let Ok(bytes) = std::fs::read(&path) {
            return (
                [
                    (header::CONTENT_TYPE, "image/png"),
                    (header::CACHE_CONTROL, "public, max-age=604800"),
                ],
                bytes,
            )
                .into_response();
        }
    }
    match ICONS.iter().find(|(key, _)| *key == name) {
        Some((_, bytes)) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "public, max-age=604800"),
            ],
            *bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn host_icon_path(name: &str) -> Option<String> {
    let candidates: &[(&str, &[&str])] = &[
        ("code", &[
            "/opt/vscode/resources/app/resources/linux/code.png",
            "/usr/share/pixmaps/code.png",
        ]),
        ("mousepad", &[
            "/usr/share/icons/hicolor/48x48/apps/org.xfce.mousepad.png",
            "/usr/share/pixmaps/mousepad.png",
        ]),
    ];
    let (_, paths) = candidates.iter().find(|(key, _)| *key == name)?;
    paths.iter().map(|p| p.to_string()).find(|p| std::path::Path::new(p).exists())
}

async fn app_js() -> impl IntoResponse {
    (
        [
            ("content-type", "text/javascript; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        APP_JS,
    )
}

async fn finder_js() -> impl IntoResponse {
    ([("content-type", "text/javascript; charset=utf-8"), ("cache-control", "no-store")], FINDER_JS)
}

async fn finder_css() -> impl IntoResponse {
    ([("content-type", "text/css; charset=utf-8"), ("cache-control", "no-store")], FINDER_CSS)
}

async fn fileicons_js() -> impl IntoResponse {
    ([("content-type", "text/javascript; charset=utf-8"), ("cache-control", "no-store")], FILEICONS_JS)
}

async fn fileicon_asset(axum::extract::Path(name): axum::extract::Path<String>) -> impl IntoResponse {
    if name.contains("..") || name.contains('/') {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".json") {
        return (
            [("content-type", "application/json; charset=utf-8"), ("cache-control", "max-age=3600")],
            FILEICONS_JSON,
        )
            .into_response();
    }
    let Ok(bytes) = std::fs::read(format!("{}/assets/fileicons/{}", env!("CARGO_MANIFEST_DIR"), name)) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    (
        [
            ("content-type", "image/svg+xml"),
            ("cache-control", "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

async fn style_css() -> impl IntoResponse {
    (
        [
            ("content-type", "text/css; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        STYLE_CSS,
    )
}

async fn shell_js() -> impl IntoResponse {
    (
        [
            ("content-type", "text/javascript; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        SHELL_JS,
    )
}

async fn shell_css() -> impl IntoResponse {
    (
        [
            ("content-type", "text/css; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        SHELL_CSS,
    )
}

async fn browser_navigate(Query(query): Query<ProxyQuery>) -> impl IntoResponse {
    if !query.url.starts_with("http://") && !query.url.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "invalid url").into_response();
    }
    crate::browser::Browser::global().navigate(&query.url);
    (StatusCode::OK, "ok").into_response()
}

async fn browser_ws(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(|socket| async move {
        let browser = crate::browser::Browser::global();
        let mut frames = browser.subscribe();
        let (mut sink, mut source) = socket.split();
        loop {
            tokio::select! {
                frame = frames.recv() => {
                    match frame {
                        Ok(data) => {
                            if sink.send(Message::Text(format!("{{\"data\":\"{data}\"}}").into())).await.is_err() { break; }
                        }
                        Err(_) => continue,
                    }
                }
                msg = source.next() => {
                    let Some(Ok(Message::Text(text))) = msg else { break };
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                        browser.input(value);
                    }
                }
            }
        }
    })
}

async fn ws_handler(ws: WebSocketUpgrade, State(app): State<Arc<App>>) -> Response {
    ws.on_upgrade(move |socket| session(socket, app))
}

async fn session(socket: WebSocket, app: Arc<App>) {
    let session_id = format!(
        "{}-{:04}",
        app.prefix,
        app.conns.fetch_add(1, Ordering::Relaxed)
    );
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(256);

    tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });

    let mut rx = app.session.tx.subscribe();
    let mut greeted = false;

    loop {
        tokio::select! {
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let keep = handle_text(&app, &out_tx, &session_id, text.as_str(), &mut greeted).await;
                        if !keep {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            event = rx.recv() => {
                match event {
                    Ok(event) => {
                        if !greeted {
                            continue;
                        }
                        match &*event {
                            Event::Scene(scene) => {
                                let message = ServerMsg::Scene {
                                    windows: scene.windows.clone(),
                                    focus: scene.focus,
                                };
                                if !send_json(&out_tx, &message).await {
                                    break;
                                }
                            }
                            Event::Tiles(batch) => {
                                for packet in &batch.packets {
                                    app.bytes.fetch_add(packet.len() as u64, Ordering::Relaxed);
                                    if out_tx
                                        .send(Message::Binary(Bytes::copy_from_slice(packet)))
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                            Event::Display { width, height, scale, whole, level } => {
                                let bands = if *scale >= 2 { 4 } else { 1 };
                                let message = ServerMsg::Display {
                                    width: *width,
                                    height: *height,
                                    scale: *scale,
                                    bands,
                                    whole: *whole,
                                    level: level.clone(),
                                };
                                if !send_json(&out_tx, &message).await {
                                    return;
                                }
                            }
                            Event::Stats { kbps } => {
                                if !send_json(&out_tx, &ServerMsg::Stats { kbps: *kbps }).await {
                                    return;
                                }
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

async fn handle_text(
    app: &Arc<App>,
    out: &mpsc::Sender<Message>,
    session_id: &str,
    text: &str,
    greeted: &mut bool,
) -> bool {
    let Ok(message) = serde_json::from_str::<ClientMsg>(text) else {
        return true;
    };

    match message {
        ClientMsg::Hello { token, .. } => {
            *greeted = true;
            if let Some(token) = token {
                let _ = app.auth.verify(&token);
            }
            let (desk_w, desk_h) = crate::display::current_screen();
            let welcome = ServerMsg::Welcome {
                session: session_id.to_string(),
                width: desk_w as u16,
                height: desk_h as u16,
                tile: TILE as u16,
                fps: FPS,
                frame: app.session.frame.load(Ordering::Relaxed),
            };
            if !send_json(out, &welcome).await {
                return false;
            }
            // 紧跟一条 resume 控制消息回灌磁盘快照；没有会话也发空快照。
            let snap = app.persist.current();
            let resume = ServerMsg::Resume {
                windows: snap.windows,
                theme: snap.theme,
                icons: snap.icons,
                safari: snap.safari,
                dock: snap.dock,
                active: snap.active,
            };
            if !send_json(out, &resume).await {
                return false;
            }
            app.session.send(Cmd::RefreshAll);
            {
                let quality = crate::display::load_quality();
                let whole =
                    crate::display::load_tiles_mode() == crate::display::TileMode::Window;
                let (dw, dh) = crate::display::current_screen();
                let bands = if quality.scale >= 2 { 4 } else { 1 };
                let _ = send_json(
                    out,
                    &ServerMsg::Display {
                        width: dw as u16,
                        height: dh as u16,
                        scale: quality.scale as u8,
                        bands,
                        whole,
                        level: quality.level.as_str().to_string(),
                    },
                )
                .await;
            }
            let scene = app.session.scene_snapshot();
            let message = ServerMsg::Scene {
                windows: scene.windows,
                focus: scene.focus,
            };
            send_json(out, &message).await
        }
        ClientMsg::WindowState {
            windows,
            theme,
            icons,
            safari,
            dock,
            active,
        } => {
            let snap = SessionSnapshot {
                windows,
                theme: Some(theme),
                icons,
                safari,
                dock,
                active,
            };
            app.persist.update(snap);
            true
        }
        ClientMsg::Input(event) => {
            dispatch_input(&app.session, &event);
            true
        }
        ClientMsg::WindowMove { id, x, y } => {
            app.session.send(Cmd::Move { id, x, y });
            true
        }
        ClientMsg::Focus { id } => {
            app.session.send(Cmd::Focus { id });
            true
        }
        ClientMsg::WindowOp { id, op } => {
            app.session.send(Cmd::WindowOp { id, op });
            true
        }
        ClientMsg::RequestTiles { window, tiles, .. } => {
            let tiles: Vec<u32> = tiles.into_iter().take(4096).collect();
            let Some((_, packets)) = app.session.encode_tiles(window, &tiles) else {
                return true;
            };
            for packet in packets {
                if out
                    .send(Message::Binary(Bytes::from(packet)))
                    .await
                    .is_err()
                {
                    return false;
                }
            }
            true
        }
        ClientMsg::Ping { stamp } => send_json(out, &ServerMsg::Pong { stamp }).await,
    }
}

fn dispatch_input(session: &Session, event: &InputEvent) {
    match event.kind {
        InputKind::Move => session.send(Cmd::Pointer {
            window: event.window,
            x: event.x,
            y: event.y,
        }),
        InputKind::Down => session.send(Cmd::Button {
            window: event.window,
            x: event.x,
            y: event.y,
            button: event.button.max(1),
            pressed: true,
        }),
        InputKind::Up => session.send(Cmd::Button {
            window: event.window,
            x: event.x,
            y: event.y,
            button: event.button.max(1),
            pressed: false,
        }),
        InputKind::Wheel => session.send(Cmd::Wheel {
            window: event.window,
            x: event.x,
            y: event.y,
            dy: event.dy,
        }),
        InputKind::Key => session.send(Cmd::Key {
            window: event.window,
            code: event.code.clone(),
            pressed: event.pressed,
            mods: event.mods,
        }),
    }
}

async fn send_json(out: &mpsc::Sender<Message>, message: &ServerMsg) -> bool {
    match serde_json::to_string(message) {
        Ok(json) => out.send(Message::Text(json.into())).await.is_ok(),
        Err(_) => false,
    }
}
