# v12 实现 / 降级清单

## 1 访达增强
- 后端 `crates/pandadesk-server/src/fs.rs`：`/api/fs/list`、`/api/fs/resolve`、`/api/fs/search`（SSE，depth 1→4 流式）、`/api/fs/cancel`、`/api/fs/rename`、`/api/fs/trash`（移到 `~/.local/share/Trash`，写 `.trashinfo`）。白名单 `$HOME`、`/usr/share/`、`/tmp/`，拒绝 `/proc`、`/sys`、`/dev`。6 个单测全绿。
- 前端 `assets/finder.js` + `assets/finder.css`：工具栏（返回/前进、路径框 + 150ms debounce 补全、⌘⇧G「前往文件夹」毛玻璃卡、搜索框名称/内容切换、三视图切换、排序下拉）、SSE 懒搜索（首屏 depth1 立刻渲染 + 深层转圈追加、类型分组、`<mark>` 高亮）、列表/分栏/图标三视图、双击进目录、⌘↑、回车行内重命名、⌘⌫ 废纸篓、右键菜单、非法路径 banner。
- 接线：`index.html` 加 `finder.css/finder.js/fileicons.js`，`#finder` 内改为 `#finder-root`，`app.js#openFinder` 调 `PandaFinder.mount/open`，移除旧 `#finder nav` 绑定。

## 2 VS Code 文件类型图标
- Seti SVG 53 个 + `fileicons.json`（扩展名 51 条 / 特殊名 15 条）+ `fileicons.js`（`PandaFileIcons.forName/url`），合计 38.8 KiB。
- 服务端：`/fileicons.js`、`/fileicons/{name}`（SVG 附带 24h 缓存，`fileicons.json` 1h）。
- 访达列表/网格按真实类型取图标，未知回退 `seti-default`。

## 3 分辨率 + 清晰度
- `src/display.rs`：`/api/display/modes`（5 档）、`/api/display/set`（先 `xrandr --fb`，失败则按 `PANDADESK_DISPLAY` 重建 Xvfb 并 `wmctrl` 等比缩放窗口）、`/api/display/quality`（standard/high/ultra）、`/api/display/tiles`（tile/window 整窗编码）。`downsample_lanczos` 4-tap 下采样 + 3 个单测。
- 协议：`ServerMsg::Display{width,height,scale,bands,whole,level}`、`Stats{kbps}`。
- 前端：设置-显示器面板（分辨率下拉 + 清晰度分段 + 实时带宽 + 提示）；纹理 `LINEAR_MIPMAP_LINEAR` + `generateMipmap`；`#screen{image-rendering:auto}`、文本 `text-rendering:optimizeLegibility`。
- Safari CDP 推流：`maxWidth/maxHeight=1920×1080`、`quality=80`。

## VS Code 真机
- 1.149.0，`/opt/vscode/code`，`code` 软链，`code.desktop` ×2，启动脚本 `scripts/launch_vscode.sh`，窗口 WM_CLASS `code, code`。
- 系统菜单栏按 WM_CLASS 映射一套 macOS 版 VS Code 菜单（Code/文件/编辑/选择/查看/前往/运行/终端/窗口/帮助），菜单项经 `window.PandaDeskKey` 向 X11 窗口发真实按键（Ctrl+Shift+P 等）。
- 交通灯 hover 放大（13→17px，间距 20→23）并在灯上叠加 ×/−/⤢；红=WM_DELETE、黄=minimize、绿=maximize。

## 降级点（如实）
1. `xrandr --fb` 在 Xvfb 下常返回 `screen cannot be larger than WxH`，实际靠重建 Xvfb 屏幕生效；重建期间画面黑 1–2s，且**已有 X11 窗口会全部丢失**（本机实测：切到 1440×900 后窗口表归零，需重启服务恢复）。
2. Xvfb 源像素即逻辑尺寸，拿不到真正的 2x 源，`high/ultra` 的锐度提升来自客户端 mipmap + 线性过滤，`downsample_lanczos` 只是超采样管线预留。
3. Electron 自绘标题栏无法 100% 消除：靠 `window.menuBarVisibility: hidden` 隐藏 VS Code 自带菜单栏避免双菜单，标题栏仍由客户端绘制覆盖。
4. 系统菜单栏「窗口」菜单拿不到 VS Code 内部窗口列表（只有最小化/缩放/关窗）。
5. 访达路径框在已聚焦状态下点击会落在旧文本中间（已加 click 后光标移尾 + Ctrl+A 清空规避）；直接键入不带 `⌘A` 仍可能拼接。
6. 访达搜索结果里若上一次导航失败，红色 banner 会残留到搜索态（未清）。

## 截图
`docs/shots/v11-01..28`、`docs/shots/v12-01..12`。
