# 访达后端文件系统 API（`/api/fs/*`）

仅服务端实现，Rust / axum 0.8，代码位于 `crates/pandadesk-server/src/fs.rs`；路由在
`src/serve.rs` 追加挂接。所有 handler 不抽取 axum State，直接使用 `Query` / `Json`；
模块内 `#![forbid(unsafe_code)]`，路径操作全部 `?` / `match`，不产生 panic。

## 1. 接口总览

| 方法 | 路径 | 入参 | 成功返回 | 说明 |
| --- | --- | --- | --- | --- |
| GET | `/api/fs/list` | `path`（query，可空） | 目录条目列表 | 展开并校验路径，列举当前目录 |
| GET | `/api/fs/resolve` | `path`（query，可空） | 存在性 + 同级前缀匹配 | 用于地址栏 / 补全建议 |
| GET | `/api/fs/search` | `path`、`q`、`mode`、`req`（query） | SSE 流（`text/event-stream`） | 分层深度搜索，可取消 |
| POST | `/api/fs/cancel` | `{"req": "..."}` | `{"ok": true}` | 中止指定 `req` 的搜索 |
| POST | `/api/fs/rename` | `{"path": "...", "name": "新名"}` | `{"ok": true, "path": "..."}` | 真实 `std::fs::rename` |
| POST | `/api/fs/trash` | `{"paths": ["..."]}` | `{"ok": true, "moved": [...]}` | 移入回收站并写 `.trashinfo` |

### 错误响应约定

错误统一为 JSON：

```json
{ "error": { "code": "ENOENT", "message": "目录不存在" } }
```

| code | HTTP | 场景 |
| --- | --- | --- |
| `ENOENT` | 404 | 路径不存在、不是目录 |
| `EACCES` | 403 | 越出白名单、系统虚拟目录、无读权限 |
| `EEXIST` | 409 | rename 目标同名已存在 |
| `EINVAL` | 400 | 文件名非法等请求参数错误 |

## 2. 路径白名单与展开规则

### 允许范围

- 家目录：优先 `/home/pandadesk`（存在时），否则进程 `HOME` 及其全部子路径；
- `/usr/share/` 及其子路径；
- `/tmp/` 及其子路径（含 `/tmp` 本身）。

### 显式拒绝

`/proc`、`/sys`、`/dev` 及其子路径一律 403；白名单之外的其他路径（如 `/etc`、
`/root`、`/var`）同样 403。

### 路径展开

- `~` → 家目录；`~/x` → 家目录下 `x`；
- 相对路径以家目录为基准拼接；
- 词法规范化解析 `.` 与 `..`，不跟随符号链接；
- 校验在展开后进行：越界路径在列举 / 读取 / 重命名 / 回收前即被拒绝。

## 3. 请求 / 响应示例

### 3.1 `GET /api/fs/list?path=~/Downloads`

```json
{
  "path": "/home/pandadesk/Downloads",
  "resolved": "/home/pandadesk/Downloads",
  "parent": "/home/pandadesk",
  "entries": [
    {
      "name": "report.pdf",
      "is_dir": false,
      "size": 204800,
      "mtime": 1764835200,
      "hidden": false
    },
    {
      "name": ".cache",
      "is_dir": true,
      "size": 4096,
      "mtime": 1764830000,
      "hidden": true
    }
  ]
}
```

条目排序：目录在前，其后按名称字典序；`hidden` 为名称以 `.` 开头。

### 3.2 `GET /api/fs/resolve?path=/home/pandadesk/Down`

```json
{
  "path": "/home/pandadesk/Down",
  "exists": false,
  "is_dir": false,
  "dir": "/home/pandadesk",
  "matches": [
    { "name": "Downloads", "is_dir": true }
  ]
}
```

`matches` 为父目录下名称前缀匹配的同级项，按名称排序，最多 30 条；前缀匹配忽略
ASCII 大小写。

### 3.3 `GET /api/fs/search?path=~/&q=report&mode=name&req=abc123`

响应为 SSE 流，`Content-Type: text/event-stream`，每条事件：

```
data: {"t":"batch","depth":1,"items":[{"path":"/home/pandadesk/Downloads/report.pdf","name":"report.pdf","is_dir":false,"size":204800,"mtime":1764835200,"kind":"file","snippet":""}]}

data: {"t":"batch","depth":2,"items":[...]}

data: {"t":"done","total":1,"req":"abc123"}
```

条目字段：

| 字段 | 说明 |
| --- | --- |
| `path` | 绝对路径 |
| `name` | 文件名 / 目录名 |
| `is_dir` | 是否目录 |
| `size` | 字节数 |
| `mtime` | 修改时间（Unix 秒） |
| `kind` | `dir` / `file` / `content` |
| `snippet` | content 模式下命中行片段（最多 200 字符），其余为空串 |

约束：

- 递归深度上限 4 层；单批最多 200 条；总量上限 2000 条；
- `mode=name`：按文件名包含关键字匹配（忽略大小写）；
- `mode=content`：仅读取 ≤ 1 MiB 的文本文件，按行匹配，命中行作为 `snippet`；
  超过 1 MiB 的文件跳过；目录始终以 `kind=dir` 列出；
- `req` 可由调用方携带；缺省时服务端生成 `req-<序号>`；
- 搜索过程中每层、每条上限处都会检查取消标志。

### 3.4 `POST /api/fs/cancel`

请求：

```json
{ "req": "abc123" }
```

响应：

```json
{ "ok": true }
```

取消标志存于进程内静态 `OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>>`；
对应搜索在下一个检查点中止并收尾，结束后注册表项自动清除。

### 3.5 `POST /api/fs/rename`

请求：

```json
{ "path": "/home/pandadesk/Downloads/report.pdf", "name": "final-report.pdf" }
```

响应：

```json
{ "ok": true, "path": "/home/pandadesk/Downloads/final-report.pdf" }
```

目标已存在：

```json
{ "error": { "code": "EEXIST", "message": "同名文件已存在" } }
```

新文件名不允许为空、包含 `/`、或为 `.` / `..`。

### 3.6 `POST /api/fs/trash`

请求：

```json
{ "paths": ["/home/pandadesk/Downloads/old.txt"] }
```

响应：

```json
{
  "ok": true,
  "moved": ["/home/pandadesk/.local/share/Trash/files/old.txt"]
}
```

- 落点：`$HOME/.local/share/Trash/files/<name>`；重名时追加毫秒时间戳后缀；
- 元数据：`$HOME/.local/share/Trash/info/<name>.trashinfo`，内容为

```ini
[Trash Info]
Path=/home/pandadesk/Downloads/old.txt
DeletionDate=2026-12-04T20:15:00
```

`DeletionDate` 为 UTC 的 ISO8601（`YYYY-MM-DDTHH:MM:SS`）；单条失败不影响其余
条目，失败项记入 `tracing::warn!` 且不进入 `moved`。

## 4. 可观测性

每次列举、补全、搜索、取消、重命名、回收均写 `tracing::info!`；越界跳过与回收
失败写 `tracing::warn!`。

## 5. 测试结果

命令：

```bash
cargo check -p pandadesk-server
cargo test -p pandadesk-server fs::
```

`cargo check -p pandadesk-server`：通过，无 warning。

`cargo test -p pandadesk-server fs::`：6 个单元测试全部通过。

| 测试 | 覆盖点 |
| --- | --- |
| `expand_tilde_and_normalize` | `~` / `~/x` 展开、相对路径与 `..` 词法规范化 |
| `reject_outside_whitelist` | `/etc`、`/proc`、`/sys`、`/dev`、`/root` 越界拒绝；白名单内放行 |
| `rename_exist_conflict` | 目标同名已存在返回 `EEXIST` |
| `trash_lands_in_trash_dir` | 回收落点与 `.trashinfo` 元数据写入 |
| `resolve_prefix_matches` | 前缀补全只返回匹配的同级条目 |
| `search_depth_limit` | 深度 1 仅当前层、深度 3 可命中嵌套条目 |

备注：`tests/stream.rs` 的真实 X 会话 e2e 用例在当前无头环境下因瓦片像素采集
时序失败，与本次后端 fs 改动无关（该用例不访问 `/api/fs/*`）；本轮按约束未执行
`cargo build`、未重启服务、未占用既有 Xvfb 进程。
