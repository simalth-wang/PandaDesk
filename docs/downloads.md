# 下载安装流水线（v13）

网页下载中心 → 真实下载 → 自动安装 → 自动生成并校验桌面快捷方式，端到端闭环。

## 1. 交付物

| 文件 | 说明 |
| --- | --- |
| `crates/pandadesk-server/src/downloads.rs` | 后端模块：目录、后台下载/安装任务、.desktop 生成与校验、日志。 |
| `crates/pandadesk-server/assets/downloads.js` | 前端下载中心面板，对外暴露 `window.PandaDownloads.open()`。 |
| `crates/pandadesk-server/assets/downloads.css` | 面板样式（浅色/深色自适应）。 |
| `scripts/verify_downloads.sh` | CLI 级端到端真实验证脚本（deb + tarball 两条链路）。 |
| `docs/shots/v13-downloads-verify.txt` | 最近一次验证的完整输出。 |

依赖：`Cargo.toml` 已新增 `reqwest = { version = "0.12", default-features = false, features = ["rustls-tls", "stream"] }`；`lib.rs` 已加 `mod downloads;`。

## 2. 接口表

| 方法 | 路径 | 请求体 | 响应 |
| --- | --- | --- | --- |
| GET | `/api/downloads/catalog` | — | `{ "apps": [ {id,name,name_zh,pkg,kind,url,size_hint,icon,summary,category,bin} ] }` |
| POST | `/api/downloads/start` | `{"id":"vscode"}` | `{ "job": "<uuid-ms>" }` |
| GET | `/api/downloads/job/{id}` | — | `{state,percent,bytes,total,speed_kbps,stage_log,desktop,log_tail,done,ok}` |
| GET | `/api/downloads/log/{id}` | — | `text/plain` 全量日志（下载命令、dpkg/tar 输出、.desktop 全文、validate 输出） |
| POST | `/api/downloads/cancel` | `{"job":"<id>"}` | `{ "ok": true }` |

任务状态机：`pending → downloading → verifying → installing → creating → done`；任一阶段失败置 `error`。

`desktop` 字段结构：

```json
{
  "desktop_path": "/home/user/.local/share/applications/galculator.desktop",
  "shortcut_path": "/home/user/Desktop/计算器.desktop",
  "name": "计算器",
  "exec": "/usr/bin/galculator",
  "icon": "/usr/share/icons/hicolor/48x48/apps/galculator.png",
  "icon_url": "/api/store/icon?desktop=...",
  "validate": { "exit": 0, "output": "" },
  "trusted": true,
  "launch_exit": 0,
  "degradations": []
}
```

## 3. 目录条目与 HEAD 实测

实测命令：`curl -sIL -A "PandaDesk/1.0" <url>`（跟随 302，取最终状态码与 `Content-Length`）。
实测时间：2026-12-04，环境出口网络。

| id | 名称 | kind | 直链 | 状态码 | Content-Length |
| --- | --- | --- | --- | --- | --- |
| vscode | Visual Studio Code | deb | `https://code.visualstudio.com/sha/download?build=stable&os=linux-deb-x64` | 200（302 跟随） | 287,782,630 B（≈274.5 MB） |
| vlc | VLC 媒体播放器 | deb | `http://archive.ubuntu.com/ubuntu/pool/universe/v/vlc/vlc_3.0.16-1build7_amd64.deb` | 200 | 37,316 B（≈36.4 KB） |
| gimp | GIMP 图像编辑器 | deb | `http://archive.ubuntu.com/ubuntu/pool/universe/g/gimp/gimp_2.10.30-1build1_amd64.deb` | 200 | 4,921,380 B（≈4.7 MB） |
| krita | Krita 绘画工作室 | deb | `http://archive.ubuntu.com/ubuntu/pool/universe/k/krita/krita_5.0.2+dfsg-1build1_amd64.deb` | 200 | 19,317,016 B（≈18.4 MB） |
| obsidian | Obsidian | deb | `https://github.com/obsidianmd/obsidian-releases/download/v1.15.1/obsidian_1.15.1_amd64.deb` | 200（302 跟随，签名 CDN） | 107,976,848 B（≈103.0 MB） |
| firefox | Firefox 浏览器 | tarball | `https://download.mozilla.org/?product=firefox-latest&os=linux64&lang=en-US` | 200 | 91,149,568 B（≈86.9 MB） |

> 备注：VLC 主包在 Ubuntu 仓库中为薄包装（插件拆分到 `vlc-plugin-*`），故包体很小；HEAD 与内容列表均通过。Obsidian 资产由 GitHub 签名 CDN 下发，偶发 404 为签名链接瞬时抖动，重试即恢复 200。

## 4. 安装规则

### 4.1 `.deb`

1. 下载到 `~/Downloads/<文件名>`。
2. 校验：`dpkg-deb -I <deb>` 读控制信息、`dpkg-deb -c <deb>` 列内容。
3. 安装（非交互、不装 Recommends）：
   ```
   sudo -n apt-get install -y --no-install-recommends <绝对路径.deb>
   ```
4. 主程序路径取 `/usr/bin/<bin>`。

### 4.2 `.tar.gz / .tar.bz2`

1. 下载到 `~/Downloads/<文件名>`。
2. 校验：`tar -tzf` / `tar -tjf` 列内容。
3. 解到 `/opt/<id>`（`sudo -n mkdir -p` + `sudo -n tar -xzf/-xjf`，目录属 root 时必须提权解压）。
4. 在解压目录内定位主可执行文件（优先与 `bin` 同名文件，其次 `bin/` 目录下可执行文件）。
5. 软链：`sudo -n ln -sf <解压内可执行> /usr/local/bin/<bin>`。

## 5. .desktop 生成规则

产物两份：

- `~/.local/share/applications/<id>.desktop`（应用程序目录，供启动台/菜单扫描）
- `~/Desktop/<Name[zh_CN]>.desktop`（桌面快捷方式，`chmod 755`）

字段：

```ini
[Desktop Entry]
Type=Application
Name=<名称>
Name[zh_CN]=<中文名>
Comment=<摘要>
Exec=<绝对路径或 /usr/local/bin/<bin>>
Terminal=false
Categories=<类别>;
MimeType=
StartupWMClass=<wmclass>
Icon=<图标绝对路径>
```

### 5.1 图标来源顺序

1. 包内 `usr/share/icons/hicolor/<size>/apps/<pkg|bin|id>.{png,svg,xpm}`，尺寸优先级 256→128→64→48→scalable；
2. 包内 `usr/share/pixmaps/<前缀>.{png,svg,xpm}`（取体积最大者）；
3. tarball 内 `**/icons/default/*`、`**/icons/**` 的 png/svg；
4. 系统图标目录 `/usr/share/icons/hicolor`、`/usr/local/share/icons/hicolor`、`~/.local/share/icons/hicolor` 同名查找；
5. 兜底：`Icon` 字段回退为可执行名，并在 `degradations` 记录「包内与系统图标均未命中」。

命中的图标复制到 `~/.local/share/pandadesk/icons/<id>.<ext>`。

## 6. 桌面校验步骤

1. **desktop-file-validate**：未安装 `desktop-file-utils` 时先 `sudo -n apt-get install -y --no-install-recommends desktop-file-utils`；对本地 `.desktop` 跑 `desktop-file-validate`，记录退出码与完整输出。
2. **可信标记**：`gio set <快捷方式> metadata::trusted true`；失败则降级为 `chmod 755` 并记录降级原因。
3. **数据库刷新**：`update-desktop-database ~/.local/share/applications`。
4. **启动验证**：`gtk-launch <id>`（`DISPLAY=:102`，可用 `PANDADESK_DISPLAY` 覆盖），记录退出码；`gtk-launch` 缺失时记录降级并跳过。

## 7. 三处可见性如何生效

- **访达 / 文件管理器的「应用程序」**：`~/.local/share/applications/` 下的 `.desktop` 被 `store::desktop_apps()` 扫描（同时扫描 `~/Desktop`、`/usr/local/share/applications`、`/usr/share/applications`），经 `/api/desktop/apps` 暴露。
- **启动台**：`renderLaunchpad` 读取同一份 `/api/desktop/apps` 列表；新生成的 `.desktop` 在刷新后出现，图标经 `/api/store/icon?desktop=` 解析。
- **桌面图标 / Dock**：`refreshDesktopIcons()` 依据同一列表在桌面绘制图标；`~/Desktop` 下的快捷方式本身也被扫描列表收录，两者去重。

## 8. 降级点（Degradations）

| 场景 | 行为 |
| --- | --- |
| 无 root / `sudo -n` 失败 | apt 安装与 `/opt` 解压、软链无法执行；任务置 `error`，日志保留命令输出。 |
| 无 `desktop-file-utils` | 先自动 `apt-get install`；仍失败则 validate 步骤跳过并记录。 |
| 无 `gtk-launch`（缺 `libgtk-3-bin`） | 跳过启动验证，`launch_exit=null`，记录降级提示。 |
| 图标主题缺 48×48 | 按 256/128/64/scalable 顺序回退；全部缺失则 Icon 回退可执行名。 |
| `gio metadata::trusted` 不被支持 | 本环境 gvfs 会话不支持该属性（见验证日志 `Setting attribute metadata::trusted not supported`），降级为 `chmod 755`。 |
| CLI 类 tarball 应用 | 无 GUI 窗口，`gtk-launch` 可拉起进程但窗口树无对应窗口；xwininfo 步骤如实记录「符合预期」。 |
| 包内无图标 | 走系统图标目录 → 可执行名兜底，记录降级。 |

## 9. 端到端验证

脚本：`bash scripts/verify_downloads.sh`（输出落 `docs/shots/v13-downloads-verify.txt`）。

### 9.1 实测摘要（2026-12-04, DISPLAY=:102）

**deb 链路：galculator 2.1.4-1.2（164,668 B，Ubuntu archive）**

- validate：`desktop-file-validate /home/user/.local/share/applications/galculator.desktop` → `exit=0`，无告警输出。
- gio：`gio set … metadata::trusted true` → `gio: Setting attribute metadata::trusted not supported`，已降级 `chmod 755`。
- gtk-launch：`gtk-launch galculator` → `exit=0`。
- xwininfo：窗口树命中 `0x2000003 "galculator": ("galculator" "Galculator") 326x355+40+48`，窗口真实出现。

**tarball 链路：ripgrep 14.1.1 musl（2,566,310 B，GitHub release）**

- 下载 → `sudo tar -xzf` 解到 `/opt/rg` → 软链 `/usr/local/bin/rg` → `rg --version` 输出 `ripgrep 14.1.1`。
- validate：`desktop-file-validate /home/user/.local/share/applications/rg.desktop` → `exit=0`。
- gio：同样 `metadata::trusted not supported`，降级 `chmod 755`。
- gtk-launch：`gtk-launch rg` 退出码 0（CLI 工具，无窗口）；xwininfo 无匹配，符合预期。

### 9.2 为什么 tarball 换了包

目录内的 Firefox tar.bz2 为 91 MB，Mozilla CDN 在本环境限速到 ~150 KB/s 且频繁断流，端到端复算超时；按任务约定改用 GitHub release 上的小包 `ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz` 验证「下载 → 解到 /opt → 软链 → 生成 .desktop → 校验」全流程。Firefox 条目仍保留在目录中，HEAD 实测 200 / 91,149,568 B。

### 9.3 生成的 .desktop 全文（deb 链路实测产物）

```ini
[Desktop Entry]
Type=Application
Name=Galculator
Name[zh_CN]=计算器
Comment=Perform simple and scientific calculations
Exec=galculator
Terminal=false
Categories=Utility;
MimeType=
StartupWMClass=galculator
Icon=/usr/share/icons/hicolor/48x48/apps/galculator.png
```

## 10. 接线（需手工补到现有文件）

### 10.1 `serve.rs` 路由（本模块未改动 serve.rs）

现有静态资源是逐个 `include_str!` + 显式路由注册的，需补三处。

**① 常量**（放在现有 `APP_JS` / `STYLE_CSS` 等常量旁）：

```rust
const DOWNLOADS_JS: &str = include_str!("../assets/downloads.js");
const DOWNLOADS_CSS: &str = include_str!("../assets/downloads.css");
```

**② Router 路由**（静态资源 + API）：

```rust
.route("/downloads.js", get(downloads_js))
.route("/downloads.css", get(downloads_css))
.route("/api/downloads/catalog", axum::routing::get(crate::downloads::catalog))
.route("/api/downloads/start", axum::routing::post(crate::downloads::start))
.route("/api/downloads/job/{id}", axum::routing::get(crate::downloads::job))
.route("/api/downloads/log/{id}", axum::routing::get(crate::downloads::log))
.route("/api/downloads/cancel", axum::routing::post(crate::downloads::cancel))
```

**③ 资源 handler**（仿 `finder_js` / `finder_css`）：

```rust
async fn downloads_js() -> impl IntoResponse {
    ([("content-type", "text/javascript; charset=utf-8"), ("cache-control", "no-store")], DOWNLOADS_JS)
}
async fn downloads_css() -> impl IntoResponse {
    ([("content-type", "text/css; charset=utf-8"), ("cache-control", "no-store")], DOWNLOADS_CSS)
}
```

`mod downloads;` 已在 `lib.rs` 中声明，无需再加。

### 10.2 `index.html`（本模块未改动 index.html）

在 `<head>` 现有样式表之后加：

```html
<link rel="stylesheet" href="/downloads.css">
```

在 `</body>` 前、现有脚本之后加：

```html
<script src="/downloads.js"></script>
```

> 静态资源映射沿用现有 `/assets/*` 规则；若现有规则按文件名白名单放行，把 `downloads.css`、`downloads.js` 一并加入。

### 10.3 打开入口

面板由 `downloads.js` 自注入；任意位置调用：

```js
window.PandaDownloads.open();   // 打开下载中心
window.PandaDownloads.close();  // 关闭
```

可从设置面板或 App Store 按钮绑定该方法，无需改动 `app.js` / `ui-shell.js`。
