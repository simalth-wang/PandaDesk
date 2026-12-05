//! 访达后端文件系统 API：目录列举、路径补全、流式搜索、取消、重命名、回收。
//!
//! 所有 handler 不抽取 axum State，直接使用 `Query` / `Json`；路径受白名单约束，
//! 仅允许家目录、`/usr/share/`、`/tmp/`，显式拒绝 `/proc`、`/sys`、`/dev`。

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::convert::Infallible;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response, Sse};
use axum::extract::Query;
use futures_util::stream;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;

/// 搜索单批最多返回条目数。
const BATCH_SIZE: usize = 200;
/// 搜索总量上限。
const MAX_TOTAL: usize = 2000;
/// 搜索最大递归深度。
const MAX_DEPTH: u32 = 4;
/// 内容模式下读取的单文件大小上限（1 MiB）。
const CONTENT_SIZE_LIMIT: u64 = 1_048_576;

// ---------------------------------------------------------------------------
// 路径展开与白名单
// ---------------------------------------------------------------------------

/// 工作站家目录：优先 `/home/pandadesk`，否则回退进程 `HOME`。
fn home_path() -> PathBuf {
    if crate::config::initialized() {
        crate::config::user_home()
    } else {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/home/user".to_string()))
    }
}

/// 词法规范化：拼接 base 与 rel，解析 `.` 与 `..`，不跟随符号链接。
fn normalize(base: &Path, rel: &str) -> PathBuf {
    let mut parts: Vec<&str> = Vec::new();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = base.to_path_buf();
    for part in parts {
        out.push(part);
    }
    out
}

/// 展开 `~` / `~/x`，相对路径以家目录为基准，返回规范化后的绝对路径。
fn expand_path(input: &str) -> PathBuf {
    let trimmed = input.trim();
    let home = home_path();
    if trimmed == "~" {
        return home;
    }
    match trimmed.strip_prefix("~/") {
        Some(rest) => normalize(&home, rest),
        None if trimmed.starts_with('/') => normalize(Path::new("/"), trimmed.trim_start_matches('/')),
        None => normalize(&home, trimmed),
    }
}

/// 校验路径是否落在白名单内；系统虚拟目录一律拒绝。
fn check_whitelist(path: &Path) -> Result<(), FsError> {
    let s = path.to_string_lossy().into_owned();
    for bad in ["/proc", "/sys", "/dev"] {
        if s == bad || s.starts_with(&format!("{bad}/")) {
            return Err(FsError::forbidden("拒绝访问系统虚拟目录"));
        }
    }
    let home = home_path().to_string_lossy().into_owned();
    let allowed = s == home
        || s.starts_with(&format!("{home}/"))
        || s.starts_with("/usr/share/")
        || s == "/tmp"
        || s.starts_with("/tmp/");
    if allowed {
        Ok(())
    } else {
        Err(FsError::forbidden("路径不在允许的目录范围内"))
    }
}

/// 展开并校验路径，返回规范化绝对路径。
fn resolve_checked(input: &str) -> Result<PathBuf, FsError> {
    let path = expand_path(input);
    check_whitelist(&path)?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// 错误类型
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct FsError {
    code: &'static str,
    message: String,
    status: StatusCode,
}

impl FsError {
    fn not_found(message: impl Into<String>) -> Self {
        Self { code: "ENOENT", message: message.into(), status: StatusCode::NOT_FOUND }
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self { code: "EACCES", message: message.into(), status: StatusCode::FORBIDDEN }
    }

    fn exist(message: impl Into<String>) -> Self {
        Self { code: "EEXIST", message: message.into(), status: StatusCode::CONFLICT }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self { code: "EINVAL", message: message.into(), status: StatusCode::BAD_REQUEST }
    }
}

impl IntoResponse for FsError {
    fn into_response(self) -> Response {
        let body = serde_json::json!({
            "error": { "code": self.code, "message": self.message }
        });
        (self.status, Json(body)).into_response()
    }
}

fn map_io_error(err: &std::io::Error) -> FsError {
    match err.kind() {
        std::io::ErrorKind::NotFound => FsError::not_found("文件或目录不存在"),
        std::io::ErrorKind::PermissionDenied => FsError::forbidden("没有权限执行该操作"),
        _ => FsError::bad_request(format!("操作失败: {err}")),
    }
}

// ---------------------------------------------------------------------------
// 条目元数据
// ---------------------------------------------------------------------------

fn mtime_secs(meta: &Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn entry_json(name: &str, meta: &Metadata) -> Value {
    serde_json::json!({
        "name": name,
        "is_dir": meta.is_dir(),
        "size": meta.len(),
        "mtime": mtime_secs(meta),
        "hidden": name.starts_with('.'),
    })
}

fn read_entries(dir: &Path) -> Result<Vec<Value>, FsError> {
    let read = std::fs::read_dir(dir).map_err(|_| FsError::forbidden("没有权限读取该目录"))?;
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = entry.metadata() else { continue };
        entries.push(entry_json(&name, &meta));
    }
    entries.sort_by(|a, b| {
        let ad = a["is_dir"].as_bool().unwrap_or(false);
        let bd = b["is_dir"].as_bool().unwrap_or(false);
        bd.cmp(&ad).then_with(|| {
            a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or(""))
        })
    });
    Ok(entries)
}

fn json_str(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| String::from("{}"))
}

// ---------------------------------------------------------------------------
// 取消注册表
// ---------------------------------------------------------------------------

static CANCELS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();

fn register_cancel(req: &str) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let map = CANCELS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        guard.insert(req.to_string(), flag.clone());
    }
    flag
}

fn cancel_request(req: &str) {
    if let Some(map) = CANCELS.get() {
        if let Ok(mut guard) = map.lock() {
            if let Some(flag) = guard.get(req) {
                flag.store(true, Ordering::Relaxed);
            }
            guard.remove(req);
        }
    }
}

fn cleanup_cancel(req: &str) {
    if let Some(map) = CANCELS.get() {
        if let Ok(mut guard) = map.lock() {
            guard.remove(req);
        }
    }
}

static REQ_SEQ: AtomicU64 = AtomicU64::new(0);

fn generate_req() -> String {
    let n = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("req-{n}")
}

// ---------------------------------------------------------------------------
// 1. GET /api/fs/list
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ListQuery {
    path: Option<String>,
}

fn list_inner(input: String) -> Result<Value, FsError> {
    let path = resolve_checked(&input)?;
    tracing::info!("fs list: {}", path.display());
    if !path.exists() {
        return Err(FsError::not_found("目录不存在"));
    }
    if !path.is_dir() {
        return Err(FsError::not_found("该路径不是目录"));
    }
    let entries = read_entries(&path)?;
    let parent = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".to_string());
    Ok(serde_json::json!({
        "path": path.display().to_string(),
        "resolved": path.display().to_string(),
        "parent": parent,
        "entries": entries,
    }))
}

pub async fn list(Query(query): Query<ListQuery>) -> Response {
    match list_inner(query.path.unwrap_or_default()) {
        Ok(value) => Json(value).into_response(),
        Err(err) => err.into_response(),
    }
}

// ---------------------------------------------------------------------------
// 2. GET /api/fs/resolve
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ResolveQuery {
    path: Option<String>,
}

fn resolve_inner(input: String) -> Result<Value, FsError> {
    let path = resolve_checked(&input)?;
    tracing::info!("fs resolve: {}", path.display());
    let exists = path.exists();
    let is_dir = path.is_dir();
    let (dir, prefix) = if is_dir {
        (path.clone(), String::new())
    } else {
        let parent = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(home_path);
        let prefix = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        (parent, prefix)
    };
    let prefix_lower = prefix.to_ascii_lowercase();
    let mut matches = Vec::new();
    if let Ok(read) = std::fs::read_dir(&dir) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !prefix.is_empty() && !name.to_ascii_lowercase().starts_with(&prefix_lower) {
                continue;
            }
            let entry_is_dir = entry.metadata().map(|m| m.is_dir()).unwrap_or(false);
            matches.push(serde_json::json!({ "name": name, "is_dir": entry_is_dir }));
        }
    }
    matches.sort_by(|a, b| {
        a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or(""))
    });
    matches.truncate(30);
    Ok(serde_json::json!({
        "path": path.display().to_string(),
        "exists": exists,
        "is_dir": is_dir,
        "dir": dir.display().to_string(),
        "matches": matches,
    }))
}

pub async fn resolve(Query(query): Query<ResolveQuery>) -> Response {
    match resolve_inner(query.path.unwrap_or_default()) {
        Ok(value) => Json(value).into_response(),
        Err(err) => err.into_response(),
    }
}

// ---------------------------------------------------------------------------
// 3. GET /api/fs/search （SSE 流式）
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SearchQuery {
    path: Option<String>,
    q: Option<String>,
    mode: Option<String>,
    req: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SearchMode {
    Name,
    Content,
}

fn match_entry(path: &Path, name: &str, meta: &Metadata, q: &str, mode: SearchMode) -> Option<Value> {
    let q_lower = q.to_ascii_lowercase();
    let is_dir = meta.is_dir();
    if is_dir {
        return Some(serde_json::json!({
            "path": path.display().to_string(),
            "name": name,
            "is_dir": true,
            "size": meta.len(),
            "mtime": mtime_secs(meta),
            "kind": "dir",
            "snippet": "",
        }));
    }
    match mode {
        SearchMode::Name => {
            if !q.is_empty() && !name.to_ascii_lowercase().contains(&q_lower) {
                return None;
            }
            Some(serde_json::json!({
                "path": path.display().to_string(),
                "name": name,
                "is_dir": false,
                "size": meta.len(),
                "mtime": mtime_secs(meta),
                "kind": "file",
                "snippet": "",
            }))
        }
        SearchMode::Content => {
            if meta.len() > CONTENT_SIZE_LIMIT {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let mut snippet = String::new();
            let mut hit = q.is_empty();
            for line in text.lines() {
                if q.is_empty() || line.to_ascii_lowercase().contains(&q_lower) {
                    snippet = line.trim().chars().take(200).collect();
                    hit = true;
                    break;
                }
            }
            if !hit {
                return None;
            }
            Some(serde_json::json!({
                "path": path.display().to_string(),
                "name": name,
                "is_dir": false,
                "size": meta.len(),
                "mtime": mtime_secs(meta),
                "kind": "content",
                "snippet": snippet,
            }))
        }
    }
}

/// 纯计算核心：按深度逐层收集命中条目，返回 `(总量, [(深度, 该层条目)])`。
fn search_core(
    base: &Path,
    q: &str,
    mode: SearchMode,
    max_depth: u32,
    flag: &AtomicBool,
) -> (usize, Vec<(u32, Vec<Value>)>) {
    let mut current: Vec<PathBuf> = vec![base.to_path_buf()];
    let mut depth = 1u32;
    let mut total = 0usize;
    let mut batches: Vec<(u32, Vec<Value>)> = Vec::new();

    while !current.is_empty() && depth <= max_depth {
        if flag.load(Ordering::Relaxed) {
            break;
        }
        let mut next: Vec<PathBuf> = Vec::new();
        let mut batch: Vec<Value> = Vec::new();
        for dir in &current {
            let Ok(read) = std::fs::read_dir(dir) else { continue };
            let mut entries: Vec<_> = read.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                if total >= MAX_TOTAL {
                    break;
                }
                let Ok(meta) = entry.metadata() else { continue };
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if meta.is_dir() && depth < max_depth {
                    next.push(path.clone());
                }
                if let Some(item) = match_entry(&path, &name, &meta, q, mode) {
                    batch.push(item);
                    total += 1;
                }
            }
        }
        if !batch.is_empty() {
            batches.push((depth, batch));
        }
        current = next;
        depth += 1;
    }
    (total, batches)
}

pub async fn search(Query(query): Query<SearchQuery>) -> Response {
    let base = match resolve_checked(&query.path.unwrap_or_default()) {
        Ok(path) => path,
        Err(err) => return err.into_response(),
    };
    let req = query
        .req
        .filter(|s| !s.is_empty())
        .unwrap_or_else(generate_req);
    let mode = match query.mode.as_deref() {
        Some("content") => SearchMode::Content,
        _ => SearchMode::Name,
    };
    let q = query.q.unwrap_or_default();
    tracing::info!("fs search: {} mode={mode:?} req={req}", base.display());

    let flag = register_cancel(&req);

    let (total, batches) = search_core(&base, &q, mode, MAX_DEPTH, &flag);
    let mut events: Vec<axum::response::sse::Event> = Vec::new();
    for (depth, batch) in batches {
        for chunk in batch.chunks(BATCH_SIZE) {
            let payload = serde_json::json!({
                "t": "batch",
                "depth": depth,
                "items": chunk,
            });
            events.push(axum::response::sse::Event::default().data(json_str(&payload)));
        }
    }
    let done = serde_json::json!({ "t": "done", "total": total, "req": req });
    events.push(axum::response::sse::Event::default().data(json_str(&done)));
    cleanup_cancel(&req);

    let sse_stream = stream::iter(events).map(Ok::<_, Infallible>);
    Sse::new(sse_stream).into_response()
}

// ---------------------------------------------------------------------------
// 4. POST /api/fs/cancel
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct CancelBody {
    req: String,
}

pub async fn cancel(Json(body): Json<CancelBody>) -> Response {
    tracing::info!("fs cancel: {}", body.req);
    cancel_request(&body.req);
    Json(serde_json::json!({ "ok": true })).into_response()
}

// ---------------------------------------------------------------------------
// 5. POST /api/fs/rename
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct RenameBody {
    path: String,
    name: String,
}

fn rename_inner(path: String, name: String) -> Result<Value, FsError> {
    let src = resolve_checked(&path)?;
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed == "." || trimmed == ".." {
        return Err(FsError::bad_request("新文件名非法"));
    }
    let parent = src.parent().ok_or_else(|| FsError::bad_request("无法定位父目录"))?;
    let dst = parent.join(&trimmed);
    check_whitelist(&dst)?;
    if !src.exists() {
        return Err(FsError::not_found("源文件不存在"));
    }
    if dst.exists() {
        return Err(FsError::exist("同名文件已存在"));
    }
    std::fs::rename(&src, &dst).map_err(|e| map_io_error(&e))?;
    tracing::info!("fs rename: {} -> {}", src.display(), dst.display());
    Ok(serde_json::json!({ "ok": true, "path": dst.display().to_string() }))
}

pub async fn rename(Json(body): Json<RenameBody>) -> Response {
    match rename_inner(body.path, body.name) {
        Ok(value) => Json(value).into_response(),
        Err(err) => err.into_response(),
    }
}

// ---------------------------------------------------------------------------
// 6. POST /api/fs/trash
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct TrashBody {
    paths: Vec<String>,
}

/// 由 Unix 时间戳（UTC）生成 `YYYY-MM-DDTHH:MM:SS` 的 ISO8601 字符串。
fn iso8601_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    // Howard Hinnant  civil-from-days 算法（1970-01-01 起算）。
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

fn trash_inner(paths: Vec<String>) -> Result<Value, FsError> {
    let trash_root = home_path().join(".local/share/Trash");
    trash_with_root(paths, &trash_root)
}

fn trash_with_root(paths: Vec<String>, trash_root: &Path) -> Result<Value, FsError> {
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    std::fs::create_dir_all(&files_dir).map_err(|_| FsError::forbidden("无法创建回收目录"))?;
    std::fs::create_dir_all(&info_dir).map_err(|_| FsError::forbidden("无法创建回收目录"))?;

    let mut moved: Vec<String> = Vec::new();
    for input in paths {
        let src = match resolve_checked(&input) {
            Ok(path) => path,
            Err(err) => {
                tracing::warn!("fs trash 跳过 {input}: {}", err.message);
                continue;
            }
        };
        if !src.exists() {
            continue;
        }
        let name = src
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let mut target = files_dir.join(&name);
        if target.exists() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let (stem, ext) = match name.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
                _ => (name.clone(), String::new()),
            };
            target = files_dir.join(format!("{stem}-{stamp}{ext}"));
        }
        if let Err(e) = std::fs::rename(&src, &target) {
            tracing::warn!("fs trash 移动失败 {}: {e}", src.display());
            continue;
        }
        let trash_name = target
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let info_path = info_dir.join(format!("{trash_name}.trashinfo"));
        let info = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            src.display(),
            iso8601_now()
        );
        if let Err(e) = std::fs::write(&info_path, info) {
            tracing::warn!("fs trash 写入元数据失败 {}: {e}", info_path.display());
        }
        moved.push(target.display().to_string());
        tracing::info!("fs trash: {} -> {}", src.display(), target.display());
    }
    Ok(serde_json::json!({ "ok": true, "moved": moved }))
}

pub async fn trash(Json(body): Json<TrashBody>) -> Response {
    match trash_inner(body.paths) {
        Ok(value) => Json(value).into_response(),
        Err(err) => err.into_response(),
    }
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn temp_dir(label: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!(
            "/tmp/pd-fs-test-{}-{label}-{n}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// 1. 路径展开：`~`、`~/x`、相对 `..` 规范化。
    #[test]
    fn expand_tilde_and_normalize() {
        let home = home_path();
        assert_eq!(expand_path("~"), home);
        assert_eq!(expand_path("~/Documents/../Downloads"), home.join("Downloads"));
        assert_eq!(
            expand_path("/usr/share/doc/../man"),
            PathBuf::from("/usr/share/man")
        );
        assert_eq!(
            expand_path("relative/./inner/../../tmp"),
            home.join("tmp")
        );
    }

    /// 2. 越界路径拒绝：白名单外与系统虚拟目录返回 EACCES。
    #[test]
    fn reject_outside_whitelist() {
        assert!(resolve_checked("/etc/passwd").is_err());
        assert!(resolve_checked("/proc/self/status").is_err());
        assert!(resolve_checked("/sys/kernel/foo").is_err());
        assert!(resolve_checked("/dev/null").is_err());
        assert!(resolve_checked("/root/.ssh/id_rsa").is_err());
        assert!(resolve_checked("/usr/share/doc").is_ok());
        assert!(resolve_checked("/tmp/foo/bar").is_ok());
    }

    /// 3. rename 目标已存在返回 EEXIST。
    #[test]
    fn rename_exist_conflict() {
        let dir = temp_dir("rename");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "1").expect("write a");
        std::fs::write(&b, "2").expect("write b");
        let err = rename_inner(a.display().to_string(), "b.txt".to_string())
            .expect_err("rename onto existing should fail");
        assert_eq!(err.code, "EEXIST");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 4. trash 落点：文件进入回收目录，元数据文件同步写入。
    #[test]
    fn trash_lands_in_trash_dir() {
        let dir = temp_dir("trash");
        let file = dir.join("note.txt");
        std::fs::write(&file, "hello").expect("write file");
        let trash_root = temp_dir("trash-root");
        let value = trash_with_root(vec![file.display().to_string()], &trash_root)
            .expect("trash ok");
        let moved = value["moved"]
            .as_array()
            .expect("moved array")
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>();
        assert_eq!(moved.len(), 1);
        let target = PathBuf::from(&moved[0]);
        assert!(target.starts_with(trash_root.join("files")));
        assert!(target.exists());
        let info = trash_root
            .join("info")
            .join(format!(
                "{}.trashinfo",
                target.file_name().unwrap().to_string_lossy()
            ));
        assert!(info.exists());
        let text = std::fs::read_to_string(&info).expect("read trashinfo");
        assert!(text.contains("Path="));
        assert!(text.contains("DeletionDate="));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&trash_root);
    }

    /// 5. resolve 前缀补全：只返回前缀匹配的同级条目。
    #[test]
    fn resolve_prefix_matches() {
        let dir = temp_dir("resolve");
        std::fs::write(dir.join("alpha.txt"), "").expect("write alpha");
        std::fs::write(dir.join("beta.txt"), "").expect("write beta");
        std::fs::create_dir(dir.join("gamma")).expect("mkdir gamma");
        let probe = dir.join("al");
        let value = resolve_inner(probe.display().to_string()).expect("resolve ok");
        let names: Vec<&str> = value["matches"]
            .as_array()
            .expect("matches array")
            .iter()
            .map(|v| v["name"].as_str().unwrap_or_default())
            .collect();
        assert!(names.contains(&"alpha.txt"));
        assert!(!names.contains(&"beta.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 6. search 深度参数：深度 1 只看当前层，深度 3 能拿到嵌套条目。
    #[test]
    fn search_depth_limit() {
        let dir = temp_dir("search");
        std::fs::write(dir.join("one.txt"), "l1").expect("write one");
        let sub1 = dir.join("sub1");
        std::fs::create_dir(&sub1).expect("mkdir sub1");
        std::fs::write(sub1.join("two.txt"), "l2").expect("write two");
        let sub2 = sub1.join("sub2");
        std::fs::create_dir(&sub2).expect("mkdir sub2");
        std::fs::write(sub2.join("three.txt"), "l3").expect("write three");

        let flag = Arc::new(AtomicBool::new(false));
        let (total1, batches1) = search_core(&dir, "", SearchMode::Name, 1, &flag);
        let names1: Vec<&str> = batches1
            .iter()
            .flat_map(|(_, b)| b.iter())
            .map(|v| v["name"].as_str().unwrap_or_default())
            .collect();
        assert!(names1.contains(&"one.txt"));
        assert!(!names1.contains(&"two.txt"));
        assert!(!names1.contains(&"three.txt"));
        assert!(total1 >= 1);

        let (total3, batches3) = search_core(&dir, "", SearchMode::Name, 3, &flag);
        let names3: Vec<&str> = batches3
            .iter()
            .flat_map(|(_, b)| b.iter())
            .map(|v| v["name"].as_str().unwrap_or_default())
            .collect();
        assert!(names3.contains(&"two.txt"));
        assert!(names3.contains(&"three.txt"));
        assert!(total3 > total1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
