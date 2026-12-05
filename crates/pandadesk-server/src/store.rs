//! App Store 数据层：Flathub 元数据 + apt 包状态 + 图标代理缓存 + 安装任务。

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::{Path as AxumPath, Query};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

/// 精选目录：Flathub app id -> 可安装的 Ubuntu apt 包（空串表示仅目录展示）。
const CURATED: &[(&str, &str)] = &[
    ("org.gimp.GIMP", "gimp"),
    ("org.inkscape.Inkscape", "inkscape"),
    ("org.videolan.VLC", "vlc"),
    ("org.libreoffice.LibreOffice", "libreoffice"),
    ("org.kde.krita", "krita"),
    ("org.blender.Blender", "blender"),
    ("org.audacityteam.Audacity", "audacity"),
    ("com.obsproject.Studio", "obs-studio"),
    ("org.shotcut.Shotcut", "shotcut"),
    ("org.kde.kdenlive", "kdenlive"),
    ("org.keepassxc.KeePassXC", "keepassxc"),
    ("org.remmina.Remmina", "remmina"),
    ("org.gnome.Boxes", "gnome-boxes"),
    ("org.gnome.Calculator", "gnome-calculator"),
    ("org.gnome.TextEditor", "gnome-text-editor"),
    ("org.gnome.Nautilus", "nautilus"),
    ("org.gnome.Terminal", "gnome-terminal"),
    ("org.gnome.Software", "gnome-software"),
    ("org.gnome.Evince", "evince"),
    ("org.gnome.gedit", "gedit"),
    ("org.gnome.Shotwell", "shotwell"),
    ("org.gnome.SimpleScan", "simple-scan"),
    ("org.gnome.Cheese", "cheese"),
    ("org.gnome.Totem", "totem"),
    ("org.gnome.Music", "gnome-music"),
    ("org.gnome.Photos", "gnome-photos"),
    ("org.gnome.clocks", "gnome-clocks"),
    ("org.gnome.Calendar", "gnome-calendar"),
];

fn cache_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    let dir = PathBuf::from(home).join(".cache/pandadesk/icons");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn hash_key(value: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    format!("{:x}", h.finish())
}

fn curl_text(url: &str, timeout: u32) -> Option<String> {
    let out = Command::new("curl")
        .args(["-sL", "--max-time", &timeout.to_string(), "-A", "PandaDesk/1.0"])
        .arg(url)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn curl_bytes(url: &str, timeout: u32) -> Option<Vec<u8>> {
    let out = Command::new("curl")
        .args(["-sL", "--max-time", &timeout.to_string(), "-A", "PandaDesk/1.0"])
        .arg(url)
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() < 32 || out.stdout.len() > 6_000_000 {
        return None;
    }
    Some(out.stdout)
}

/// ---- Flathub 元数据 ----
static DETAILS: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();

fn details_cache() -> &'static Mutex<HashMap<String, Value>> {
    DETAILS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn fl_detail(id: &str) -> Option<Value> {
    if let Some(v) = details_cache().lock().unwrap().get(id) {
        return Some(v.clone());
    }
    let url = format!("https://flathub.org/api/v2/appstream/{id}");
    let text = curl_text(&url, 14)?;
    let value: Value = serde_json::from_str(&text).ok()?;
    details_cache().lock().unwrap().insert(id.to_string(), value.clone());
    Some(value)
}

fn installed_pkg(pkg: &str) -> bool {
    if pkg.is_empty() {
        return false;
    }
    Command::new("dpkg")
        .args(["-s", pkg])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

static META: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();

fn meta_cache() -> &'static Mutex<HashMap<String, Value>> {
    META.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bulk_meta(pkgs: &[String]) {
    if pkgs.is_empty() {
        return;
    }
    let mut versions: HashMap<String, String> = HashMap::new();
    let mut sizes: HashMap<String, String> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    if let Ok(out) = Command::new("apt-cache").arg("show").args(pkgs).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut current = String::new();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("Package: ") {
                current = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("Version: ") {
                versions.entry(current.clone()).or_insert_with(|| v.trim().to_string());
            } else if let Some(v) = line.strip_prefix("Installed-Size: ") {
                if let Ok(kb) = v.trim().parse::<u64>() {
                    let size = if kb > 1024 { format!("{:.1} MB", kb as f64 / 1024.0) } else { format!("{kb} KB") };
                    sizes.entry(current.clone()).or_insert(size);
                }
            } else if let Some(v) = line.strip_prefix("Description-en: ") {
                names.entry(current.clone()).or_insert_with(|| v.split(' ').next().unwrap_or("").to_string());
            }
        }
    }
    let mut sources: HashMap<String, String> = HashMap::new();
    if let Ok(out) = Command::new("apt-cache").arg("policy").args(pkgs).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut current = String::new();
        for line in text.lines() {
            if !line.starts_with(' ') && line.ends_with(':') {
                current = line.trim_end_matches(':').to_string();
            } else if line.trim().starts_with("500 ") {
                let repo = line.trim().trim_start_matches("500 ").trim();
                let host = repo.split_whitespace().find(|w| w.starts_with("http")).unwrap_or(repo);
                sources.entry(current.clone()).or_insert_with(|| host.to_string());
            }
        }
    }
    let mut cache = meta_cache().lock().unwrap();
    for pkg in pkgs {
        cache.insert(
            pkg.clone(),
            json!({
                "installed": installed_pkg(pkg),
                "version": versions.get(pkg).cloned().unwrap_or_default(),
                "size": sizes.get(pkg).cloned().unwrap_or_default(),
                "source": sources.get(pkg).cloned().unwrap_or_else(|| "Ubuntu".into()),
                "name": names.get(pkg).cloned().unwrap_or_default(),
            }),
        );
    }
}

fn apt_meta(pkg: &str) -> Value {
    if pkg.is_empty() {
        return json!({"installed": false, "version": "", "size": "", "source": "Flathub"});
    }
    if let Some(v) = meta_cache().lock().unwrap().get(pkg) {
        return v.clone();
    }
    let installed = installed_pkg(pkg);
    let mut version = String::new();
    let mut size = String::new();
    let mut source = String::new();
    if let Some(text) = curl_text_pkg(pkg) {
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("Version: ") {
                if version.is_empty() {
                    version = v.trim().to_string();
                }
            }
            if let Some(v) = line.strip_prefix("Installed-Size: ") {
                if let Ok(kb) = v.trim().parse::<u64>() {
                    size = if kb > 1024 {
                        format!("{:.1} MB", kb as f64 / 1024.0)
                    } else {
                        format!("{kb} KB")
                    };
                }
            }
        }
    }
    if let Some(text) = Command::new("apt-cache").args(["policy", pkg]).output().ok() {
        for line in String::from_utf8_lossy(&text.stdout).lines() {
            let t = line.trim();
            if t.starts_with("500 ") && !t.contains("security") {
                let repo = t.trim_start_matches("500 ").trim();
                source = repo.split_whitespace().next().unwrap_or("").to_string();
            } else if t.starts_with("500 ") && source.is_empty() {
                source = t.trim_start_matches("500 ").trim().to_string();
            }
        }
    }
    if source.is_empty() {
        source = "Ubuntu".into();
    }
    let value = json!({
        "installed": installed,
        "version": version,
        "size": size,
        "source": source,
    });
    meta_cache().lock().unwrap().insert(pkg.to_string(), value.clone());
    value
}

fn curl_text_pkg(pkg: &str) -> Option<String> {
    let out = Command::new("apt-cache")
        .args(["show", pkg])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn pkg_for_flathub(id: &str) -> String {
    CURATED
        .iter()
        .find(|(a, _)| *a == id)
        .map(|(_, p)| p.to_string())
        .unwrap_or_default()
}

fn app_item(id: &str) -> Option<Value> {
    let detail = fl_detail(id)?;
    let pkg = pkg_for_flathub(id);
    let meta = apt_meta(&pkg);
    let icon = detail
        .get("icon")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|u| format!("/api/store/icon?u={}", urlencode(u)))
        .unwrap_or_default();
    let screenshots = detail
        .get("screenshots")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    s.get("sizes")
                        .and_then(|v| v.as_array())
                        .and_then(|sizes| sizes.first())
                        .and_then(|size| size.get("src"))
                        .and_then(|v| v.as_str())
                        .map(|u| format!("/api/store/icon?u={}", urlencode(u)))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let categories = detail
        .get("categories")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let developer = detail
        .get("developer_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let homepage = detail
        .get("urls")
        .and_then(|v| v.get("homepage"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some(json!({
        "id": id,
        "name": detail.get("name").and_then(|v| v.as_str()).unwrap_or(id),
        "summary": detail.get("summary").and_then(|v| v.as_str()).unwrap_or(""),
        "developer": developer,
        "icon": icon,
        "screenshots": screenshots,
        "categories": categories,
        "description": detail.get("description").and_then(|v| v.as_str()).unwrap_or(""),
        "homepage": homepage,
        "source": "Flathub",
        "pkg": pkg,
        "installed": meta["installed"],
        "version": meta["version"],
        "size": meta["size"],
        "repo": meta["source"],
        "installable": !pkg.is_empty(),
    }))
}

fn parallel_details(ids: &[&str]) -> Vec<Value> {
    let mut out = Vec::new();
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for id in ids {
            let id = *id;
            handles.push(scope.spawn(move || (id, fl_detail(id))));
        }
        for handle in handles {
            if let Ok((id, Some(_))) = handle.join() {
                if let Some(item) = app_item(id) {
                    out.push(item);
                }
            }
        }
    });
    out
}

/// ---- HTTP handlers ----

#[derive(Deserialize)]
pub struct CatalogQuery {
    pub q: Option<String>,
    pub scope: Option<String>,
    pub limit: Option<usize>,
}

pub async fn catalog(Query(query): Query<CatalogQuery>) -> Json<Value> {
    let q = query.q.unwrap_or_default().trim().to_string();
    let limit = query.limit.unwrap_or(if q.is_empty() { 24 } else { 18 }).min(40);
    let scope = query.scope.unwrap_or_else(|| "all".into());

    if !q.is_empty() && (scope == "flathub" || scope == "all") {
        let apps = fl_search(&q, limit);
        if !apps.is_empty() {
            return Json(json!({ "apps": apps, "query": q, "scope": "flathub" }));
        }
    }

    if scope == "apt" {
        return Json(json!({ "apps": apt_search(&q, limit), "query": q, "scope": "apt" }));
    }

    // 空查询：精选目录（并发拉取，进程内缓存）
    let ids: Vec<&str> = CURATED.iter().take(limit).map(|(id, _)| *id).collect();
    let pkgs: Vec<String> = CURATED.iter().take(limit).map(|(_, pkg)| pkg.to_string()).collect();
    bulk_meta(&pkgs);
    let apps = parallel_details(&ids);
    Json(json!({ "apps": apps, "query": q, "scope": "curated" }))
}


fn fl_search(q: &str, limit: usize) -> Vec<Value> {
    let body = serde_json::json!({ "query": q }).to_string();
    let out = Command::new("curl")
        .args(["-sL", "--max-time", "14", "-X", "POST", "-H", "content-type: application/json", "-d", &body])
        .arg(format!("https://flathub.org/api/v2/search?q={}", urlencode(q)))
        .output();
    let Ok(out) = out else { return Vec::new() };
    let Ok(value) = serde_json::from_slice::<Value>(&out.stdout) else { return Vec::new() };
    let Some(hits) = value.get("hits").and_then(|v| v.as_array()) else { return Vec::new() };
    let pkgs: Vec<String> = hits.iter().take(limit).filter_map(|hit| {
        let id = hit.get("app_id").and_then(|v| v.as_str())?;
        let pkg = pkg_for_flathub(id);
        (!pkg.is_empty()).then_some(pkg)
    }).collect();
    bulk_meta(&pkgs);
    hits.iter()
        .take(limit)
        .filter_map(|hit| {
            let id = hit.get("app_id").and_then(|v| v.as_str())?;
            let detail = fl_detail(id);
            let pkg = pkg_for_flathub(id);
            let meta = apt_meta(&pkg);
            let icon = hit.get("icon").and_then(|v| v.as_str()).unwrap_or("");
            let screenshots = detail
                .as_ref()
                .and_then(|d| d.get("screenshots"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            s.get("sizes").and_then(|v| v.as_array()).and_then(|sizes| sizes.first()).and_then(|size| size.get("src")).and_then(|v| v.as_str())
                                .map(|u| format!("/api/store/icon?u={}", urlencode(u)))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Some(json!({
                "id": id,
                "name": hit.get("name").and_then(|v| v.as_str()).unwrap_or(id),
                "summary": hit.get("summary").and_then(|v| v.as_str()).unwrap_or(""),
                "developer": hit.get("developer_name").and_then(|v| v.as_str()).unwrap_or(""),
                "icon": format!("/api/store/icon?u={}", urlencode(icon)),
                "screenshots": screenshots,
                "categories": hit.get("main_categories").cloned().unwrap_or_else(|| json!([])),
                "description": hit.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                "homepage": hit.get("verification_website").and_then(|v| v.as_str()).map(|w| format!("https://{w}")).unwrap_or_default(),
                "source": "Flathub",
                "pkg": pkg,
                "installed": meta["installed"],
                "version": meta["version"],
                "size": meta["size"],
                "repo": meta["source"],
                "installable": !pkg.is_empty() && meta["version"].as_str().map(|v| !v.is_empty()).unwrap_or(false),
                "installs": hit.get("installs_last_month").and_then(|v| v.as_i64()).unwrap_or(0),
                "favorites": hit.get("favorites_count").and_then(|v| v.as_i64()).unwrap_or(0),
            }))
        })
        .collect()
}

fn apt_search(q: &str, limit: usize) -> Vec<Value> {
    let out = match Command::new("apt-cache")
        .args(["search", "--names-only", q])
        .output()
    {
        Ok(out) => out,
        Err(_) => return Vec::new(),
    };
    if !out.status.success() {
        return Vec::new();
    }
    let mut apps = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some((pkg, desc)) = line.split_once(" - ") else { continue };
        let pkg = pkg.trim();
        if pkg.is_empty() || pkg.contains(':') {
            continue;
        }
        // 只保留能拿到真实图标/元数据的包，避免字母占位
        let Some(icon) = pkg_icon_url(pkg) else { continue };
        let name = pkg_name(pkg);
        let meta = apt_meta(pkg);
        apps.push(json!({
            "id": format!("apt:{pkg}"),
            "name": name,
            "summary": desc.trim(),
            "developer": "Ubuntu",
            "icon": icon,
            "screenshots": [],
            "categories": ["Utilities"],
            "description": desc.trim(),
            "homepage": "",
            "source": "apt",
            "pkg": pkg,
            "installed": meta["installed"],
            "version": meta["version"],
            "size": meta["size"],
            "repo": meta["source"],
            "installable": true,
        }));
        if apps.len() >= limit {
            break;
        }
    }
    apps
}

fn pkg_name(pkg: &str) -> String {
    // 已安装的包优先用 .desktop 里的官方 Name
    if let Some(path) = local_desktop_path(pkg) {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(name) = text.lines().find_map(|l| l.strip_prefix("Name=")) {
                let name = name.trim();
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
    }
    pkg.split('-')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn local_desktop_path(pkg: &str) -> Option<String> {
    let out = Command::new("dpkg").args(["-L", pkg]).output().ok()?;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.ends_with(".desktop") && line.contains("/applications/") {
            return Some(line.to_string());
        }
    }
    None
}

fn flathub_id_for_pkg(pkg: &str) -> Option<&'static str> {
    CURATED.iter().find(|(_, p)| *p == pkg).map(|(id, _)| *id)
}

/// apt 包的真实图标：本地图标优先，其次映射到 Flathub 图标。
fn pkg_icon_url(pkg: &str) -> Option<String> {
    if let Some(url) = local_icon_url(pkg) {
        return Some(url);
    }
    let id = flathub_id_for_pkg(pkg)?;
    let detail = fl_detail(id)?;
    let icon = detail.get("icon").and_then(|v| v.as_str())?;
    Some(format!("/api/store/icon?u={}", urlencode(icon)))
}

pub async fn detail(AxumPath(id): AxumPath<String>) -> Response {
    if let Some(pkg) = id.strip_prefix("apt:") {
        let meta = apt_meta(pkg);
        let icon = pkg_icon_url(pkg).unwrap_or_default();
        return Json(json!({
            "id": id,
            "name": pkg_name(pkg),
            "summary": curl_text_pkg(pkg)
                .unwrap_or_default()
                .lines()
                .find(|l| l.starts_with("Description: "))
                .map(|l| l.trim_start_matches("Description: ").to_string())
                .unwrap_or_default(),
            "developer": "Ubuntu",
            "icon": icon,
            "screenshots": [],
            "categories": ["Utilities"],
            "description": "",
            "homepage": "",
            "source": "apt",
            "pkg": pkg,
            "installed": meta["installed"],
            "version": meta["version"],
            "size": meta["size"],
            "repo": meta["source"],
            "installable": true,
        }))
        .into_response();
    }
    match app_item(&id) {
        Some(v) => Json(v).into_response(),
        None => (StatusCode::NOT_FOUND, "app not found").into_response(),
    }
}

#[derive(Deserialize)]
pub struct IconQuery {
    pub u: Option<String>,
    pub pkg: Option<String>,
    pub desktop: Option<String>,
}

pub async fn icon(Query(q): Query<IconQuery>) -> Response {
    if let Some(url) = q.u {
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let key = hash_key(&url);
        let path = cache_dir().join(format!("{key}.img"));
        if let Ok(bytes) = std::fs::read(&path) {
            return image_response(bytes, &path);
        }
        if let Some(bytes) = curl_bytes(&url, 15) {
            let _ = std::fs::write(&path, &bytes);
            return image_response(bytes, &path);
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(pkg) = q.pkg {
        if let Some(url) = local_icon_url(&pkg) {
            if let Some(path) = url.strip_prefix("/api/store/icon?desktop=") {
                let decoded = urldecode(path);
                if let Ok(bytes) = std::fs::read(&decoded) {
                    return image_response(bytes, Path::new(&decoded));
                }
            }
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(path) = q.desktop {
        let decoded = urldecode(&path);
        if !allowed_icon_path(&decoded) {
            return StatusCode::FORBIDDEN.into_response();
        }
        if let Ok(bytes) = std::fs::read(&decoded) {
            return image_response(bytes, Path::new(&decoded));
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

fn image_response(bytes: Vec<u8>, path: &Path) -> Response {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let ct = match ext {
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "image/png",
    };
    ([(header::CONTENT_TYPE, ct), (header::CACHE_CONTROL, "public, max-age=86400")], bytes).into_response()
}

fn allowed_icon_path(path: &str) -> bool {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    path.starts_with("/usr/share/icons/")
        || path.starts_with("/usr/share/pixmaps/")
        || path.starts_with("/usr/local/share/icons/")
        || path.starts_with(&format!("{home}/.local/share/icons/"))
        || path.starts_with(&format!("{home}/.local/share/pandadesk/icons/"))
}

fn local_icon_path(pkg: &str) -> Option<PathBuf> {
    // 1) 包内 .desktop 的 Icon 字段
    let paths = Command::new("dpkg").args(["-L", pkg]).output().ok()?;
    for line in String::from_utf8_lossy(&paths.stdout).lines() {
        if line.ends_with(".desktop") && line.contains("/applications/") {
            if let Ok(text) = std::fs::read_to_string(line) {
                if let Some(icon) = text.lines().find_map(|l| l.strip_prefix("Icon=")) {
                    if let Some(path) = resolve_icon(icon.trim()) {
                        return Some(path);
                    }
                }
            }
        }
    }
    // 2) 直连图标名
    resolve_icon(pkg)
}

fn resolve_icon(name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        let p = PathBuf::from(name);
        return p.exists().then_some(p);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    let roots = [
        "/usr/share/icons/hicolor".to_string(),
        "/usr/local/share/icons/hicolor".to_string(),
        format!("{home}/.local/share/icons/hicolor"),
    ];
    for root in roots {
        for size in ["256x256", "128x128", "64x64", "48x48", "scalable"] {
            for ext in ["png", "svg", "xpm"] {
                let p = Path::new(&root).join(size).join("apps").join(format!("{name}.{ext}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    for dir in ["/usr/share/pixmaps", "/usr/share/icons"] {
        for ext in ["png", "svg", "xpm"] {
            let p = Path::new(dir).join(format!("{name}.{ext}"));
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

fn local_icon_url(pkg: &str) -> Option<String> {
    let path = local_icon_path(pkg)?;
    Some(format!(
        "/api/store/icon?desktop={}",
        urlencode(path.to_string_lossy().as_ref())
    ))
}

/// ---- 安装任务 ----

struct Job {
    lines: Vec<String>,
    done: bool,
    ok: bool,
    pkg: String,
}

static JOBS: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();

fn jobs() -> &'static Mutex<HashMap<String, Job>> {
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Deserialize)]
pub struct InstallBody {
    pub pkg: String,
}

pub async fn install(Json(body): Json<InstallBody>) -> Response {
    let pkg = body.pkg.trim().to_string();
    if pkg.is_empty() || !pkg.chars().all(|c| c.is_ascii_alphanumeric() || "+.-_".contains(c)) {
        return (StatusCode::BAD_REQUEST, "invalid package").into_response();
    }
    if installed_pkg(&pkg) {
        return Json(json!({"job": "", "already": true})).into_response();
    }
    let id = format!("{}-{}", pkg, now_ms());
    jobs().lock().unwrap().insert(
        id.clone(),
        Job { lines: vec![format!("$ sudo apt-get install -y {pkg}")], done: false, ok: false, pkg: pkg.clone() },
    );
    let job_id = id.clone();
    std::thread::spawn(move || run_apt(&job_id, &pkg, false));
    Json(json!({"job": id, "already": false})).into_response()
}

fn run_apt(job_id: &str, pkg: &str, remove: bool) {
    let cmd = if remove {
        format!("DEBIAN_FRONTEND=noninteractive sudo -n apt-get remove -y {pkg} 2>&1")
    } else {
        format!("DEBIAN_FRONTEND=noninteractive sudo -n apt-get install -y --no-install-recommends {pkg} 2>&1")
    };
    let mut child = match Command::new("bash")
        .arg("-lc")
        .arg(&cmd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            let mut map = jobs().lock().unwrap();
            if let Some(job) = map.get_mut(job_id) {
                job.lines.push(format!("启动失败: {err}"));
                job.done = true;
            }
            return;
        }
    };
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().flatten() {
            let mut map = jobs().lock().unwrap();
            if let Some(job) = map.get_mut(job_id) {
                job.lines.push(line);
                if job.lines.len() > 400 {
                    job.lines.drain(0..100);
                }
            }
        }
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    {
        let mut map = jobs().lock().unwrap();
        if let Some(job) = map.get_mut(job_id) {
            job.done = true;
            job.ok = ok;
            if ok && !remove {
                job.lines.push("正在注册桌面快捷方式…".into());
            }
        }
        drop(map);
    }
    if ok && remove {
        cleanup_desktop(pkg);
    }
    if ok && !remove {
        register_desktop(pkg);
        let mut map = jobs().lock().unwrap();
        if let Some(job) = map.get_mut(job_id) {
            job.lines.push("已注册到启动台与桌面".into());
        }
    }
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

pub async fn job(AxumPath(id): AxumPath<String>) -> Response {
    let map = jobs().lock().unwrap();
    match map.get(&id) {
        Some(job) => Json(json!({
            "pkg": job.pkg,
            "done": job.done,
            "ok": job.ok,
            "lines": job.lines,
        }))
        .into_response(),
        None => (StatusCode::NOT_FOUND, "job not found").into_response(),
    }
}

#[derive(Deserialize)]
pub struct RemoveBody {
    pub pkg: String,
}

pub async fn remove(Json(body): Json<RemoveBody>) -> Response {
    let pkg = body.pkg.trim().to_string();
    if pkg.is_empty() {
        return (StatusCode::BAD_REQUEST, "invalid package").into_response();
    }
    let id = format!("{}-{}", pkg, now_ms());
    jobs().lock().unwrap().insert(
        id.clone(),
        Job { lines: vec![format!("$ sudo apt-get remove -y {pkg}")], done: false, ok: false, pkg: pkg.clone() },
    );
    let job_id = id.clone();
    std::thread::spawn(move || run_apt(&job_id, &pkg, true));
    Json(json!({"job": id})).into_response()
}

pub async fn updates() -> Json<Value> {
    let out = Command::new("apt-get").arg("-s").arg("upgrade").output();
    let mut list = Vec::new();
    if let Ok(out) = out {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(rest) = line.strip_prefix("Inst ") {
                let mut parts = rest.split_whitespace();
                let pkg = parts.next().unwrap_or("");
                let version = rest.split_whitespace().find(|p| p.starts_with('(')).unwrap_or("");
                list.push(json!({"pkg": pkg, "version": version.trim_matches(|c| c == '(' || c == ')'), "name": pkg_name(pkg)}));
            }
        }
    }
    Json(json!({"count": list.len(), "packages": list}))
}

/// ---- 桌面应用 ----

pub fn desktop_apps() -> Vec<Value> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    let mut dirs = vec![
        format!("{home}/.local/share/applications"),
        format!("{home}/Desktop"),
        "/usr/local/share/applications".into(),
        "/usr/share/applications".into(),
    ];
    dirs.retain(|d| Path::new(d).exists());
    let mut apps = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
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
                if let Some(v) = line.strip_prefix("Name=") { if name.is_empty() { name = v.trim().to_string(); } }
                if let Some(v) = line.strip_prefix("Icon=") { icon = v.trim().to_string(); }
                if let Some(v) = line.strip_prefix("Comment=") { if comment.is_empty() { comment = v.trim().to_string(); } }
                if let Some(v) = line.strip_prefix("Exec=") { exec = v.split('%').next().unwrap_or("").trim().to_string(); }
                if line.trim() == "NoDisplay=true" { hidden = true; }
            }
            if name.is_empty() || hidden || exec.is_empty() { continue; }
            let icon_url = resolve_icon(&icon)
                .map(|p| format!("/api/store/icon?desktop={}", urlencode(p.to_string_lossy().as_ref())))
                .unwrap_or_else(|| "/icons/appstore".to_string());
            let shortcut = Path::new(&home).join("Desktop").join(format!("{name}.desktop")).exists();
            apps.push(json!({
                "name": name,
                "icon": icon_url,
                "comment": comment,
                "exec": exec,
                "path": path.to_string_lossy(),
                "shortcut": shortcut,
                "id": path.file_stem().and_then(|s| s.to_str()).unwrap_or("app"),
            }));
        }
    }
    apps.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    apps.dedup_by(|a, b| a["name"] == b["name"]);
    apps
}

/// 安装后注册：~/.local/share/applications + ~/Desktop + PATH 补充
fn register_desktop(pkg: &str) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    let apps_dir = PathBuf::from(&home).join(".local/share/applications");
    let desk_dir = PathBuf::from(&home).join("Desktop");
    let icon_dir = PathBuf::from(&home).join(".local/share/pandadesk/icons");
    let _ = std::fs::create_dir_all(&apps_dir);
    let _ = std::fs::create_dir_all(&desk_dir);
    let _ = std::fs::create_dir_all(&icon_dir);

    let files = Command::new("dpkg").args(["-L", pkg]).output();
    let mut desktop: Option<(String, String, String, String)> = None; // name, exec, icon, comment
    if let Ok(out) = files {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if !line.ends_with(".desktop") || !line.contains("/applications/") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(line) else { continue };
            let mut name = String::new();
            let mut exec = String::new();
            let mut icon = String::new();
            let mut comment = String::new();
            let mut hidden = false;
            for l in text.lines() {
                if let Some(v) = l.strip_prefix("Name=") { if name.is_empty() { name = v.trim().into(); } }
                if let Some(v) = l.strip_prefix("Exec=") { if exec.is_empty() { exec = v.trim().into(); } }
                if let Some(v) = l.strip_prefix("Icon=") { icon = v.trim().into(); }
                if let Some(v) = l.strip_prefix("Comment=") { if comment.is_empty() { comment = v.trim().into(); } }
                if l.trim() == "NoDisplay=true" { hidden = true; }
            }
            if !hidden && !name.is_empty() && !exec.is_empty() {
                desktop = Some((name, exec, icon, comment));
                break;
            }
        }
    }
    let (name, exec, icon_name, comment) = desktop.unwrap_or_else(|| {
        (pkg_name(pkg), format!("/usr/bin/{pkg}"), String::new(), String::new())
    });

    // 图标：本地图标复制成稳定文件；本地没有则用 Flathub 缓存
    let icon_path = if let Some(path) = resolve_icon(&icon_name).or_else(|| local_icon_path(pkg)) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
        let target = icon_dir.join(format!("{pkg}.{ext}"));
        let _ = std::fs::copy(&path, &target);
        Some(target)
    } else {
        let fl_id = CURATED.iter().find(|(_, p)| *p == pkg).map(|(id, _)| *id);
        fl_id.and_then(|id| {
            let url = format!("https://dl.flathub.org/media/icons/128x128/{id}.png");
            let bytes = curl_bytes(&url, 15)?;
            let target = icon_dir.join(format!("{pkg}.png"));
            std::fs::write(&target, bytes).ok()?;
            Some(target)
        })
    };

    let icon_line = icon_path
        .as_ref()
        .map(|p| format!("Icon={}", p.to_string_lossy()))
        .unwrap_or_else(|| format!("Icon={icon_name}"));

    let entry = format!(
        "[Desktop Entry]\nType=Application\nName={name}\n{icon_line}\nExec={exec}\nComment={comment}\nTerminal=false\nCategories=Application;\n"
    );
    let local = apps_dir.join(format!("{pkg}.desktop"));
    let _ = std::fs::write(&local, &entry);
    let desk = desk_dir.join(format!("{name}.desktop"));
    let _ = std::fs::write(&desk, &entry);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&desk, std::fs::Permissions::from_mode(0o755));

    // PATH：/opt 或 ~/.local/bin 下的可执行文件写进 .bashrc（幂等）
    let bin = exec.split_whitespace().next().unwrap_or("");
    let bin_dir = Path::new(bin).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if !bin_dir.is_empty() && (bin_dir.starts_with("/opt/") || bin_dir.starts_with(&format!("{home}/.local"))) {
        let bashrc = PathBuf::from(&home).join(".bashrc");
        let text = std::fs::read_to_string(&bashrc).unwrap_or_default();
        let marker = format!("# pandadesk: {pkg} PATH");
        if !text.contains(&marker) {
            let line = format!("\n{marker}\nexport PATH=\"{bin_dir}:$PATH\"\n");
            let _ = std::fs::OpenOptions::new().append(true).create(true).open(&bashrc).map(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
    }
}

fn cleanup_desktop(pkg: &str) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    let local = PathBuf::from(&home).join(".local/share/applications").join(format!("{pkg}.desktop"));
    if let Ok(text) = std::fs::read_to_string(&local) {
        if let Some(name) = text.lines().find_map(|l| l.strip_prefix("Name=")) {
            let _ = std::fs::remove_file(PathBuf::from(&home).join("Desktop").join(format!("{}.desktop", name.trim())));
        }
    }
    let _ = std::fs::remove_file(local);
}

pub fn urlencode(value: &str) -> String {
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

fn urldecode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(hex);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}
