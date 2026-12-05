# App Store：真实数据源与真实安装

PandaDesk 的 App Store 没有使用任何 Apple 素材。应用列表、图标、截图、描述来自公开的 AppStream/Flathub 元数据与 APT 仓库；安装动作真实调用 `apt-get`，完成后真实注册桌面快捷方式。

## 数据链路

| 数据 | 来源 | 说明 |
| --- | --- | --- |
| 应用身份、名称、副标题、开发者、长描述、分类、截图 | `https://flathub.org/api/v2/appstream/{app_id}` | 24 个精选 Flathub app id，与 APT 包名建立映射。运行时抓取并缓存。 |
| 版本、大小、仓库、已安装状态 | `apt-cache show` / `apt-cache policy` | 批量查询，避免 24×2 次子进程拖慢首屏。 |
| 搜索 | `POST https://flathub.org/api/v2/search` + `apt-cache search --names-only` | Flathub 返回真实 `installs_last_month`、`favorites_count`；APT 结果仅保留能解析到真实图标的包。 |
| 图标 | Flathub CDN / 本地 `.desktop` 的 `Icon=` | 服务端代理抓取，落盘 `~/.cache/pandadesk/icons/<hash>.img`，前端只拿缓存 URL。不会出现字母方块。 |
| 安装量/收藏 | Flathub 搜索接口 | 有则显示，没有就不显示；不生成评分。 |

## 后端接口

| 路由 | 作用 |
| --- | --- |
| `GET /api/store/catalog` | 精选目录（含 icon、截图、version、size、repo、installed、installable） |
| `GET /api/store/app/{id}` | 单个应用详情 |
| `GET /api/store/search?q=` | Flathub + APT 联合搜索 |
| `GET /api/store/icon?u=` / `?desktop=` | 远程图标代理 / 本地图标白名单读取 |
| `POST /api/store/install` | 后台线程执行 `sudo -n apt-get install -y --no-install-recommends <pkg>` |
| `GET /api/store/job/{id}` | 轮询安装/卸载日志与完成状态（前端 900ms 轮询） |
| `POST /api/store/remove` | `apt-get remove -y`，同时清理 `.desktop` 与桌面快捷方式 |
| `GET /api/store/updates` | `apt-get -s upgrade` 解析 `Inst` 行，真实可升级数量 |
| `GET /api/desktop/apps` | 扫描系统/本地 applications 与 `~/Desktop`，返回 `shortcut` 标记 |
| `POST /api/desktop/launch` | 用 `gio launch` / `xdg-open` 启动 `.desktop` |
| `POST /api/open` | `xdg-open` 打开任意路径（服务端注入 DISPLAY） |
| `GET /api/file` | 预览读取图片/文本 |

## 安装后注册

`register_desktop()` 在安装成功后执行：

1. `dpkg -L <pkg>` 找到包内 `.desktop`；
2. 复制到 `~/.local/share/applications/<pkg>.desktop`；
3. 写 `~/Desktop/<Name>.desktop`（`chmod 755`）；
4. 图标复制到 `~/.local/share/pandadesk/icons/`，`Icon=` 指向真实文件；
5. `/opt/<app>/bin` 类路径向 `~/.bashrc` 追加带 marker 的 `PATH`（幂等）；
6. 前端 `refreshDesktopIcons()` 读取 `/api/desktop/apps` 的 `shortcut` 字段，只渲染有桌面快捷方式的应用。

实测：`gnome-calculator` 安装完成后，`~/Desktop/Calculator.desktop` 出现，桌面图标与启动台同步增加；卸载后两者都被移除。

## 验收截图

| 截图 | 内容 |
| --- | --- |
| `docs/appstore/01-discover.png` | 精选页，24 个应用全部真实图标 |
| `docs/appstore/02-detail-gimp.png` | GIMP 详情：真实图标、4 张官方截图、长描述 |
| `docs/appstore/03-detail-calculator.png` | Calculator 详情：版本/大小/来源 |
| `docs/appstore/04-install-progress.png` | 正在 `apt-get install`，真实下载日志与进度条 |
| `docs/appstore/05-desktop-after-install.png` | 安装完成后桌面出现 Calculator 图标 |

## 已实现 / 未实现

### 已实现

- 精选目录、搜索、详情、已安装、更新检查、软件源五个页面。
- 24 个精选应用的真实 Flathub 元数据与真实图标；详情页真实截图横向滚动。
- APT 真实安装、真实卸载、真实日志、真实退出码；安装后桌面/启动台注册；卸载清理。
- 安装日志自动滚动到可视区；安装完成写通知中心。
- 搜索同时命中 Flathub 与 APT，并显示 Flathub 真实月安装量。
- 图标服务端缓存，离线也能显示已缓存图标。
- 已安装状态与版本/大小/仓库来自 `apt-cache`，不是写死。

### 未实现 / 降级

- **Flathub 独有应用不能安装**：没有 `flatpak` 运行时，这类条目只展示元数据，`installable=false`，按钮不可点。
- **没有星级评分**：只有安装量/收藏数，不编造 4.8 星。
- **更新只检查不执行**：`apt-get -s upgrade` 给出真实数量，但没有逐包升级按钮。
- **SSE 未使用**：安装进度用 900ms 轮询 `/api/store/job/{id}`，效果等价但不是流式。
- **搜索依赖网络**：Flathub 请求失败时退回 APT 结果，详情可能缺少截图/长描述。

## 运行

```bash
export PATH=$HOME/.cargo/bin:$PATH
cargo build
PANDADESK_DISPLAY=:102 ./target/debug/pandadesk serve 127.0.0.1:7788
```

前端资源编译期 `include_str!` 嵌入，改 `assets/*` 后必须重新 `cargo build` 并重启进程。
