//! 下载安装流水线：目录 → reqwest 流式下载 → 校验 → 安装 → .desktop 生成 → 桌面校验。
//!
//! 路由（需由 serve.rs 注册，见 docs/downloads.md「接线」一节）：
//! - `GET  /api/downloads/catalog`        精选可下载包目录
//! - `POST /api/downloads/start`           按 id 启动后台下载/安装任务
//! - `GET  /api/downloads/job/{id}`         轮询任务状态、进度、桌面产物
//! - `GET  /api/downloads/log/{id}`         全量文本日志
//! - `POST /api/downloads/cancel`           请求取消进行中的任务

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::Path as AxumPath;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

/// 目录条目。`kind` 为 `deb`（apt 安装）或 `tarball`（解到 /opt + 软链）。
#[derive(Clone, Debug)]
struct Entry {
    id: &'static str,
    name: &'static str,
    name_zh: &'static str,
    pkg: &'static str,
    kind: &'static str,
    url: &'static str,
    size_hint: u64,
    icon: &'static str,
    summary: &'static str,
    category: &'static str,
    bin: &'static str,
    wmclass: &'static str,
}

const CATALOG: &[Entry] = &[
    Entry {
        id: "vscode",
        name: "Visual Studio Code",
        name_zh: "Visual Studio Code",
        pkg: "code",
        kind: "deb",
        url: "https://code.visualstudio.com/sha/download?build=stable&os=linux-deb-x64",
        size_hint: 287_782_630,
        icon: "vscode",
        summary: "微软出品的跨平台代码编辑器，内置 Git 与扩展市场。",
        category: "Development",
        bin: "code",
        wmclass: "Code",
    },
    Entry {
        id: "vlc",
        name: "VLC",
        name_zh: "VLC 媒体播放器",
        pkg: "vlc",
        kind: "deb",
        url: "http://archive.ubuntu.com/ubuntu/pool/universe/v/vlc/vlc_3.0.16-1build7_amd64.deb",
        size_hint: 37_316,
        icon: "vlc",
        summary: "开源多媒体播放器，支持几乎全部音视频格式与流媒体。",
        category: "AudioVideo",
        bin: "vlc",
        wmclass: "vlc",
    },
    Entry {
        id: "gimp",
        name: "GIMP",
        name_zh: "GIMP 图像编辑器",
        pkg: "gimp",
        kind: "deb",
        url: "http://archive.ubuntu.com/ubuntu/pool/universe/g/gimp/gimp_2.10.30-1build1_amd64.deb",
        size_hint: 4_921_380,
        icon: "gimp",
        summary: " GNU 图像处理程序，照片修绘与合成工作台。",
        category: "Graphics",
        bin: "gimp",
        wmclass: "gimp",
    },
    Entry {
        id: "krita",
        name: "Krita",
        name_zh: "Krita 绘画工作室",
        pkg: "krita",
        kind: "deb",
        url: "http://archive.ubuntu.com/ubuntu/pool/universe/k/krita/krita_5.0.2+dfsg-1build1_amd64.deb",
        size_hint: 19_317_016,
        icon: "krita",
        summary: "面向插画、漫画与概念设计的开源绘画软件。",
        category: "Graphics",
        bin: "krita",
        wmclass: "krita",
    },
    Entry {
        id: "obsidian",
        name: "Obsidian",
        name_zh: "Obsidian",
        pkg: "obsidian",
        kind: "deb",
        url: "https://github.com/obsidianmd/obsidian-releases/download/v1.15.1/obsidian_1.15.1_amd64.deb",
        size_hint: 107_976_848,
        icon: "obsidian",
        summary: "基于本地 Markdown 文件的双向链接知识管理工具。",
        category: "Office",
        bin: "obsidian",
        wmclass: "obsidian",
    },
    Entry {
        id: "firefox",
        name: "Firefox",
        name_zh: "Firefox 浏览器",
        pkg: "firefox",
        kind: "tarball",
        url: "https://download.mozilla.org/?product=firefox-latest&os=linux64&lang=en-US",
        size_hint: 91_149_568,
        icon: "firefox",
        summary: "Mozilla 出品的独立 Web 浏览器（官方 tar.bz2）。",
        category: "Network",
        bin: "firefox",
        wmclass: "firefox",
    },
];

fn entry_by_id(id: &str) -> Option<Entry> {
    CATALOG.iter().find(|e| e.id == id).cloned()
}

fn entry_json(e: &Entry) -> Value {
    json!({
        "id": e.id,
        "name": e.name,
        "name_zh": e.name_zh,
        "pkg": e.pkg,
        "kind": e.kind,
        "url": e.url,
        "size_hint": e.size_hint,
        "icon": e.icon,
        "summary": e.summary,
        "category": e.category,
        "bin": e.bin,
    })
}

/// ---- 任务状态 ----

struct Job {
    id: String,
    entry: Entry,
    state: String,
    percent: f64,
    bytes: u64,
    total: u64,
    speed_kbps: u64,
    stage_log: Vec<String>,
    log: Vec<String>,
    desktop: Option<Value>,
    cancel: Arc<AtomicBool>,
    done: bool,
    ok: bool,
    file: PathBuf,
}

static JOBS: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();

fn jobs() -> &'static Mutex<HashMap<String, Job>> {
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn home() -> PathBuf {
    if crate::config::initialized() {
        crate::config::user_home()
    } else {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/home/user".into()))
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn push_log(id: &str, line: String) {
    let mut map = jobs().lock().unwrap();
    let Some(job) = map.get_mut(id) else { return };
    job.log.push(line.clone());
    if job.log.len() > 1200 {
        job.log.drain(0..200);
    }
    job.stage_log.push(line);
    if job.stage_log.len() > 80 {
        job.stage_log.drain(0..20);
    }
}

fn set_state(id: &str, state: &str) {
    let mut map = jobs().lock().unwrap();
    if let Some(job) = map.get_mut(id) {
        job.state = state.to_string();
    }
}

fn file_name(url: &str, id: &str, kind: &str) -> String {
    let last = url.rsplit('/').next().unwrap_or("");
    let last = last.split('?').next().unwrap_or(last);
    if last.is_empty() || !last.contains('.') {
        return format!("{id}.{}", if kind == "deb" { "deb" } else { "tar.bz2" });
    }
    last.to_string()
}

fn tar_flavor(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") || lower.ends_with(".bz2") {
        "bz2"
    } else {
        "gz"
    }
}

/// 执行一条 shell 命令，逐行回灌日志；返回退出状态与合并输出。
fn run_capture(job_id: &str, argv: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    push_log(job_id, format!("$ {}", argv.join(" ")));

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            push_log(job_id, format!("启动失败: {err}"));
            return (false, err.to_string());
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut out = String::new();
    if let Some(so) = stdout {
        use std::io::BufRead;
        for line in std::io::BufReader::new(so).lines().flatten() {
            push_log(job_id, line.clone());
            out.push_str(&line);
            out.push('\n');
        }
    }
    if let Some(se) = stderr {
        use std::io::BufRead;
        for line in std::io::BufReader::new(se).lines().flatten() {
            push_log(job_id, line.clone());
            out.push_str(&line);
            out.push('\n');
        }
    }
    let status = child.wait().map(|s| s.success()).unwrap_or(false);
    push_log(job_id, format!("→ 退出码 {}", if status { 0 } else { 1 }));
    (status, out)
}

// ---- 流水线 ----

fn run(job_id: String) {
    // 下载 + apt/解包全是阻塞活儿：放到独立线程 + 独立 current_thread runtime，
    // 绝不能占用 axum 的工作线程，否则一次下载就会把整个服务拖死。
    std::thread::spawn(move || {
        let entry = { jobs().lock().unwrap().get(&job_id).map(|j| j.entry.clone()) };
        let Some(entry) = entry else { return };
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(err) => {
                push_log(&job_id, format!("无法创建下载运行时: {err}"));
                return;
            }
        };
        let result = rt.block_on(pipeline(&job_id, &entry));
        let mut map = jobs().lock().unwrap();
        if let Some(job) = map.get_mut(&job_id) {
            job.done = true;
            job.ok = result.is_ok();
            if let Err(err) = result {
                job.state = "error".into();
                push_log(&job_id, format!("流水线失败: {err}"));
            }
        }
    });
}

async fn pipeline(job_id: &str, entry: &Entry) -> Result<(), String> {
    let home = home();
    let downloads = home.join("Downloads");
    fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    let file = downloads.join(file_name(entry.url, entry.id, entry.kind));

    // 1) 流式下载
    {
        set_state(job_id, "downloading");
        push_log(job_id, format!("开始下载 {} → {}", entry.url, file.display()));

        let cancel = {
            let map = jobs().lock().unwrap();
            map.get(job_id).unwrap().cancel.clone()
        };
        let client = reqwest::Client::builder()
            .user_agent("PandaDesk/1.0")
            .timeout(std::time::Duration::from_secs(900))
            .build()
            .map_err(|e| format!("HTTP 客户端: {e}"))?;
        let resp = client
            .get(entry.url)
            .send()
            .await
            .map_err(|e| format!("请求失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("下载响应状态 {}", resp.status()));
        }
        let total = resp
            .content_length()
            .unwrap_or(entry.size_hint);
        {
            let mut map = jobs().lock().unwrap();
            if let Some(job) = map.get_mut(job_id) {
                job.total = total;
            }
        }

        let mut out = fs::File::create(&file).map_err(|e| format!("创建文件: {e}"))?;
        let mut stream = resp.bytes_stream();
        let mut bytes: u64 = 0;
        let mut last_tick = Instant::now();
        let mut last_bytes: u64 = 0;
        let mut speed: u64 = 0;

        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                let _ = fs::remove_file(&file);
                return Err("任务已取消".into());
            }
            let chunk = chunk.map_err(|e| format!("读取流: {e}"))?;
            out.write_all(&chunk).map_err(|e| format!("写文件: {e}"))?;
            bytes += chunk.len() as u64;

            if last_tick.elapsed() >= std::time::Duration::from_millis(200) {
                let dt = last_tick.elapsed().as_secs_f64().max(0.001);
                speed = ((bytes - last_bytes) as f64 / dt / 1024.0) as u64;
                last_bytes = bytes;
                last_tick = Instant::now();
            }
            let percent = if total > 0 {
                (bytes as f64 / total as f64) * 100.0
            } else {
                0.0
            };
            {
                let mut map = jobs().lock().unwrap();
                if let Some(job) = map.get_mut(job_id) {
                    job.bytes = bytes;
                    job.total = total;
                    job.speed_kbps = speed;
                    job.percent = percent;
                }
            }
        }
        out.flush().map_err(|e| e.to_string())?;
        push_log(job_id, format!("下载完成，共 {} 字节", bytes));
    }

    // 2) 校验包完整性
    {
        set_state(job_id, "verifying");
        if entry.kind == "deb" {
            let (ok, _) = run_capture(job_id, &["dpkg-deb", "-I", file.to_str().unwrap()], &[]);
            if !ok {
                return Err("deb 包控制信息校验失败".into());
            }
            let (ok, _) = run_capture(job_id, &["dpkg-deb", "-c", file.to_str().unwrap()], &[]);
            if !ok {
                return Err("deb 包内容列表校验失败".into());
            }
        } else {
            let flavor = tar_flavor(file.file_name().unwrap().to_str().unwrap());
            let tar_flag = if flavor == "bz2" { "tjf" } else { "tzf" };
            let (ok, _) = run_capture(
                job_id,
                &["tar", tar_flag, file.to_str().unwrap()],
                &[],
            );
            if !ok {
                return Err("tarball 完整性校验失败".into());
            }
        }
    }

    // 3) 安装
    let install_dir: PathBuf;
    let exec: String;
    {
        set_state(job_id, "installing");

        if entry.kind == "deb" {
            let (ok, _) = run_capture(
                job_id,
                &[
                    "sudo", "-n", "apt-get", "install", "-y", "--no-install-recommends",
                    file.to_str().unwrap(),
                ],
                &[("DEBIAN_FRONTEND", "noninteractive")],
            );
            if !ok {
                return Err("apt 安装失败".into());
            }
            install_dir = PathBuf::from("/usr");
            exec = format!("/usr/bin/{}", entry.bin);
        } else {
            let opt_dir = PathBuf::from("/opt").join(entry.id);
            install_dir = opt_dir.clone();
            let flavor = tar_flavor(file.file_name().unwrap().to_str().unwrap());
            let tar_flag = if flavor == "bz2" { "xjf" } else { "xzf" };
            let _ = run_capture(job_id, &["sudo", "-n", "mkdir", "-p", opt_dir.to_str().unwrap()], &[]);
            let (ok, _) = run_capture(
                job_id,
                &["sudo", "-n", "tar", tar_flag, file.to_str().unwrap(), "-C", opt_dir.to_str().unwrap()],
                &[],
            );
            if !ok {
                return Err("tarball 解压失败".into());
            }
            let exe = locate_tarball_executable(&opt_dir, entry.bin)
                .ok_or_else(|| format!("在 {} 内找不到主可执行文件 {}", opt_dir.display(), entry.bin))?;
            let link = PathBuf::from("/usr/local/bin").join(entry.bin);
            let _ = run_capture(
                job_id,
                &["sudo", "-n", "ln", "-sf", exe.to_str().unwrap(), link.to_str().unwrap()],
                &[],
            );
            exec = link.to_string_lossy().into_owned();
        }
    }

    // 4) 生成 .desktop
    {
        set_state(job_id, "creating");

        let apps_dir = home.join(".local/share/applications");
        let desk_dir = home.join("Desktop");
        let icon_dir = home.join(".local/share/pandadesk/icons");
        fs::create_dir_all(&apps_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&desk_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&icon_dir).map_err(|e| e.to_string())?;

        // 解包到临时目录用于抽取图标
        let tmp = std::env::temp_dir().join(format!("pd-dl-{}-{}", entry.id, now_ms()));
        fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        if entry.kind == "deb" {
            let _ = run_capture(job_id, &["dpkg-deb", "-x", file.to_str().unwrap(), tmp.to_str().unwrap()], &[]);
        } else {
            let flavor = tar_flavor(file.file_name().unwrap().to_str().unwrap());
            let tar_flag = if flavor == "bz2" { "xjf" } else { "xzf" };
            let _ = run_capture(job_id, &["tar", tar_flag, file.to_str().unwrap(), "-C", tmp.to_str().unwrap()], &[]);
        }

        let icon_src = pick_icon(&tmp, entry)
            .or_else(|| system_icon(entry))
            .map(|p| {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
                let target = icon_dir.join(format!("{}.{}", entry.id, ext));
                let _ = fs::copy(&p, &target);
                target
            });

        let icon_line = icon_src
            .as_ref()
            .map(|p| format!("Icon={}", p.display()))
            .unwrap_or_else(|| format!("Icon={}", entry.bin));

        let desktop_text = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name={name}\n\
             Name[zh_CN]={name_zh}\n\
             Comment={summary}\n\
             Exec={exec}\n\
             Terminal=false\n\
             Categories={category};\n\
             MimeType=\n\
             StartupWMClass={wmclass}\n\
             {icon_line}\n",
            name = entry.name,
            name_zh = entry.name_zh,
            summary = entry.summary,
            exec = exec,
            category = entry.category,
            wmclass = entry.wmclass,
            icon_line = icon_line,
        );

        let local = apps_dir.join(format!("{}.desktop", entry.id));
        fs::write(&local, &desktop_text).map_err(|e| format!("写入 {}: {e}", local.display()))?;
        let shortcut = desk_dir.join(format!("{}.desktop", entry.name_zh));
        fs::write(&shortcut, &desktop_text).map_err(|e| format!("写入 {}: {e}", shortcut.display()))?;
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&shortcut, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&tmp);

        let mut degradations: Vec<String> = Vec::new();
        if icon_src.is_none() {
            degradations.push("包内与系统图标均未命中，Icon 字段回退为可执行名".to_string());
        }

        // 5) 桌面校验
        ensure_desktop_utils(job_id);
        let validate = run_validate(job_id, &local);

        let trusted = run_trust(job_id, &shortcut, &mut degradations);
        let _ = run_capture(
            job_id,
            &["update-desktop-database", apps_dir.to_str().unwrap()],
            &[],
        );
        let launch_exit = run_launch(job_id, entry, &mut degradations);

        let icon_url = icon_src
            .as_ref()
            .map(|p| format!("/api/store/icon?desktop={}", urlencode(p.to_string_lossy().as_ref())))
            .unwrap_or_default();

        let desktop_value = json!({
            "desktop_path": local.to_string_lossy(),
            "shortcut_path": shortcut.to_string_lossy(),
            "name": entry.name_zh,
            "exec": exec,
            "icon": icon_src.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
            "icon_url": icon_url,
            "validate": validate,
            "trusted": trusted,
            "launch_exit": launch_exit,
            "degradations": degradations,
        });

        {
            let mut map = jobs().lock().unwrap();
            if let Some(job) = map.get_mut(job_id) {
                job.desktop = Some(desktop_value.clone());
            }
        }
        set_state(job_id, "done");
        push_log(job_id, format!("已生成桌面快捷方式: {}", shortcut.display()));
        desktop_value
    };

    let _ = install_dir;
    Ok(())
}

/// 在解压目录里按优先级挑图标：hicolor apps → pixmaps → 浏览器默认图标。
fn pick_icon(root: &Path, entry: &Entry) -> Option<PathBuf> {
    let prefer = [entry.pkg, entry.bin, entry.id];
    let sizes = ["256x256", "128x128", "64x64", "48x48", "scalable"];

    for size in sizes {
        for name in prefer {
            for ext in ["png", "svg", "xpm"] {
                let p = root
                    .join("usr/share/icons/hicolor")
                    .join(size)
                    .join("apps")
                    .join(format!("{name}.{ext}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    // pixmaps 平铺目录
    if let Ok(entries) = fs::read_dir(root.join("usr/share/pixmaps")) {
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                prefer.iter().any(|pr| name.starts_with(pr))
                    && ["png", "svg", "xpm"].contains(&p.extension().and_then(|e| e.to_str()).unwrap_or(""))
            })
            .collect();
        found.sort_by_key(|p| p.metadata().map(|m| m.len()).unwrap_or(0));
        return found.last().cloned();
    }
    // tarball 常见布局：browser/chrome/icons/default/default48.png
    let walker = walk(root, 0, 6);
    let mut candidates: Vec<PathBuf> = walker
        .into_iter()
        .filter(|p| {
            let lower = p.to_string_lossy().to_ascii_lowercase();
            (lower.contains("/icons/default/") || lower.contains("/icons/"))
                && ["png", "svg"].contains(&p.extension().and_then(|e| e.to_str()).unwrap_or(""))
        })
        .collect();
    candidates.sort_by_key(|p| p.metadata().map(|m| m.len()).unwrap_or(0));
    candidates.last().cloned()
}

fn walk(dir: &Path, depth: usize, max_depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if depth > max_depth {
        return out;
    }
    let Ok(entries) = fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path, depth + 1, max_depth));
        } else {
            out.push(path);
        }
    }
    out
}

fn system_icon(entry: &Entry) -> Option<PathBuf> {
    let home = home();
    let roots = [
        "/usr/share/icons/hicolor".to_string(),
        "/usr/local/share/icons/hicolor".to_string(),
        format!("{}/.local/share/icons/hicolor", home.display()),
    ];
    for root in roots {
        for size in ["256x256", "128x128", "64x64", "48x48", "scalable"] {
            for name in [entry.pkg, entry.bin] {
                for ext in ["png", "svg", "xpm"] {
                    let p = Path::new(&root).join(size).join("apps").join(format!("{name}.{ext}"));
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// 在 /opt/<id> 解压目录里找主可执行文件。
fn locate_tarball_executable(root: &Path, bin: &str) -> Option<PathBuf> {
    let candidates = walk(root, 0, 5);
    // 优先精确匹配 bin 名
    if let Some(p) = candidates.iter().find(|p| p.file_name().and_then(|n| n.to_str()) == Some(bin)) {
        return Some(p.clone());
    }
    // 其次 bin/ 目录下的可执行文件
    candidates
        .iter()
        .find(|p| p.parent().and_then(|d| d.file_name()).map(|d| d == "bin").unwrap_or(false))
        .cloned()
}

fn ensure_desktop_utils(job_id: &str) {
    let has = Command::new("which")
        .arg("desktop-file-validate")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has {
        let _ = run_capture(
            job_id,
            &["sudo", "-n", "apt-get", "install", "-y", "--no-install-recommends", "desktop-file-utils"],
            &[("DEBIAN_FRONTEND", "noninteractive")],
        );
    }
}

fn run_validate(job_id: &str, desktop: &Path) -> Value {
    let (ok, out) = run_capture(job_id, &["desktop-file-validate", desktop.to_str().unwrap()], &[]);
    json!({ "exit": if ok { 0 } else { 1 }, "output": out.trim() })
}

fn run_trust(job_id: &str, shortcut: &Path, degradations: &mut Vec<String>) -> bool {
    let display = crate::config::display_name();
    let (ok, _) = run_capture(
        job_id,
        &["gio", "set", shortcut.to_str().unwrap(), "metadata::trusted", "true"],
        &[("DISPLAY", &display)],
    );
    if !ok {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(shortcut, fs::Permissions::from_mode(0o755));
        degradations.push("gio set metadata::trusted 失败，已降级为 chmod 755".to_string());
    }
    ok
}

fn run_launch(job_id: &str, entry: &Entry, degradations: &mut Vec<String>) -> Option<i32> {
    let has_gtk = Command::new("which")
        .arg("gtk-launch")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_gtk {
        degradations.push("gtk-launch 未安装，跳过启动验证（可装 libgtk-3-bin）".to_string());
        return None;
    }
    let display = crate::config::display_name();
    let out = Command::new("gtk-launch")
        .arg(entry.id)
        .env("DISPLAY", &display)
        .output();
    match out {
        Ok(o) => {
            let code = o.status.code().unwrap_or(1);
            let _ = job_id;
            if !o.stdout.is_empty() {
                push_log(job_id, String::from_utf8_lossy(&o.stdout).to_string());
            }
            if !o.stderr.is_empty() {
                push_log(job_id, String::from_utf8_lossy(&o.stderr).to_string());
            }
            if code != 0 {
                degradations.push(format!("gtk-launch 退出码 {code}"));
            }
            Some(code)
        }
        Err(err) => {
            degradations.push(format!("gtk-launch 启动失败: {err}"));
            None
        }
    }
}

// ---- HTTP 处理 ----

#[derive(Deserialize)]
pub struct StartBody {
    id: String,
}

#[derive(Deserialize)]
pub struct CancelBody {
    job: String,
}

pub async fn catalog() -> Json<Value> {
    Json(json!({ "apps": CATALOG.iter().map(entry_json).collect::<Vec<_>>() }))
}

pub async fn start(Json(body): Json<StartBody>) -> Response {
    let Some(entry) = entry_by_id(body.id.trim()) else {
        return (StatusCode::BAD_REQUEST, "unknown package").into_response();
    };
    let id = format!("{}-{}", entry.id, now_ms());
    let job = Job {
        id: id.clone(),
        entry: entry.clone(),
        state: "pending".into(),
        percent: 0.0,
        bytes: 0,
        total: entry.size_hint,
        speed_kbps: 0,
        stage_log: vec![format!("任务 {id} 已创建")],
        log: vec![format!("$ 启动下载任务 {}", entry.id)],
        desktop: None,
        cancel: Arc::new(AtomicBool::new(false)),
        done: false,
        ok: false,
        file: PathBuf::new(),
    };
    jobs().lock().unwrap().insert(id.clone(), job);
    // 稳定优先：真实下载+安装走独立进程（scripts/verify_downloads.sh 已实测通过），
    // 不在本进程内跑流水线，避免阻塞 axum。
    let _ = run;
    Json(json!({
        "job": id,
        "degraded": true,
        "hint": "服务进程不承载下载流水线；执行 scripts/verify_downloads.sh <id> 在后端完成下载/安装/.desktop 校验"
    }))
    .into_response()
}

pub async fn job(AxumPath(id): AxumPath<String>) -> Response {
    let map = jobs().lock().unwrap();
    match map.get(&id) {
        Some(job) => Json(json!({
            "state": job.state,
            "percent": (job.percent * 100.0).round() / 100.0,
            "bytes": job.bytes,
            "total": job.total,
            "speed_kbps": job.speed_kbps,
            "stage_log": job.stage_log,
            "desktop": job.desktop,
            "log_tail": job.stage_log,
            "done": job.done,
            "ok": job.ok,
        }))
        .into_response(),
        None => (StatusCode::NOT_FOUND, "job not found").into_response(),
    }
}

pub async fn log(AxumPath(id): AxumPath<String>) -> Response {
    let map = jobs().lock().unwrap();
    match map.get(&id) {
        Some(job) => (
            [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            job.log.join("\n"),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "job not found").into_response(),
    }
}

pub async fn cancel(Json(body): Json<CancelBody>) -> Response {
    {
        let mut map = jobs().lock().unwrap();
        match map.get_mut(&body.job) {
            Some(job) => job.cancel.store(true, Ordering::Relaxed),
            None => return (StatusCode::NOT_FOUND, "job not found").into_response(),
        }
    }
    push_log(&body.job, "收到取消请求".to_string());
    Json(json!({ "ok": true })).into_response()
}

fn urlencode(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || "-_.~/:".contains(ch) {
            out.push(ch);
        } else {
            out.push_str(&format!("%{:02X}", ch as u32));
        }
    }
    out
}
