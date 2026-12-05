# PandaDesk 桌面精修 · 改动清单

日期：2026-12-03　范围：`crates/pandadesk-server/assets/*` + `crates/pandadesk-proto` / `pandadesk-server`（X11 窗口操作）

## 一、交通灯（DOM 自绘窗口）

统一窗口管理器放在 `assets/app.js`，所有 `.desk-window`（含 Safari 动态窗口）共用一套：

| 按钮 | 行为 |
| --- | --- |
| 红 | 真关闭：170ms 收缩淡出后 `hidden = true`，清掉最小化/缩放状态；Safari 走 `closeSafariWindow`（切标签计时器、iframe、`safariWindows` 数组、localStorage 一起清） |
| 黄 | 真最小化：先按 Dock 图标位置算位移，`scale(.06)` 吸入 Dock，再隐藏；记录在 `MINIMIZED` 弱表 + `data-minimized=1`；点 Dock 图标反向展开还原（DOM 窗口按 app 匹配，X11 窗口按下发 toggle 消息还原） |
| 绿 | 真缩放：把原 `left/top/width/height` 存进 `data-zoom-rect`，放大到 `100vw × calc(100vh - 120px)`、圆角归零；再点一次或双击标题栏还原原 rect |

- hover：鼠标停在**整组**任意一个灯上，三个同时出现 `×` / `−` / `⤢`（`.lights:hover .light::after`），移开即消失。
- 层级与焦点：`pointerdown` 捕获阶段置顶（`domZ`），全站只有一个 `.focused`；失焦窗口的灯变灰、阴影减半、标题变浅。
- Dock：每个 item 都有运行指示点，`.running` 由“有可见窗口或最小化窗口”决定（Finder 常驻）；最小化后点不亮的问题已修。
- 图标缺失不再显示浏览器默认“？”，回退成 macOS 风格圆角色块（`appLetterTile`）。
- 覆盖窗口：访达、系统设置、App Store、计算器、备忘录、提醒事项、预览、Safari（多窗口）、以及后续 `addToDock` 动态加入的应用。

## 二、X11 原生窗口的交通灯（服务端真操作）

客户端 canvas 上画出来的 X11 窗口（终端 / mousepad / xclock / xeyes …）以前三个灯只是装饰；现在点下去会发

```json
{"t":"window_op","id":<u32>,"op":"close" | "minimize" | "maximize"}
```

服务端（`pandadesk-proto` + `session.rs` + `serve.rs`）：

- `close`：先发 `WM_DELETE_WINDOW` ClientMessage 走礼貌退出；300ms 内进程没退才 `destroy_window` 兜底（xterm / mousepad 实测都走礼貌路径）。
- `minimize`：`unmap_window` + `minimized` 标记，`UnmapNotify` 不再 `untrack`，从 scene 排除、跳过截图；再次下发即 `map_window` 还原（切换语义），Dock 点就是这个还原入口。
- `maximize`：`configure_window` 到工作区 `0,28,1920×956` 并记住 `zoom_restore`，再点还原（ConfigureNotify 不会再把还原值覆盖掉）。
- canvas 命中区：三个灯各 13px，悬停整组时用跟随 GPU 缩放的 DOM 提示层显示 `×/−/⤢`。

## 三、鼠标指针（macOS 原版）

- 删掉跟随鼠标的圆圈 `#cursor`（`index.html` 里根本没有这个元素，`app.js` 却在 `pointermove` 里 `cursor.style.transform`，每次移动都抛异常——窗口拖拽、hover 命中都被它打断，这也是“点了没反应”的一部分原因）。
- 全站换成 9 种内联 SVG data-URI 光标（热点写进 CSS）：默认箭头 `2 2`、文本 I-beam `8 8`、指向手 `6 2`、`move`、`ew/ns/nwse/nesw-resize`、`not-allowed`。
- 映射：桌面与标题栏=箭头；输入框/文本框/代码区=I-beam；按钮、菜单、Dock、桌面图标、标签页、交通灯=手型；HUD=move。不再出现系统蓝色默认手。

## 四、视觉对齐（逐窗）

- **公共外壳**：标题栏 28px、圆角 11px、`0 0 0 .5px` 发丝边 + 三层阴影 + 顶部 1px 高光；交通灯 12px / 间距 8 / 左边距 8；标题 13px/600 绝对居中；全站字体从 monospace 换成 SF/PingFang/Inter 系统栈（等宽只留给终端、HUD、代码）。
- **系统设置**：侧栏 vibrancy（`rgba(236,236,238,.72)` + blur 24），选中项 8px 灰底胶囊；内容区 `#f5f5f7`，卡片纯白 10px 圆角 + 发丝线；`dl` 行高 32px，不再出现大片空白。
- **访达**：侧栏同步 vibrancy，文件名 12.5px，路径提示 11px 灰。
- **App Store**：卡片网格自适应列宽，右侧不再被窗口裁掉；「获取 / 已安装」按钮改成 macOS App Store 的胶囊样式。
- **计算器**：深色机身与标题栏一体（`#1c1c1e`），圆形键面保留，数字 26px。
- **Safari**：工具栏 44px（地址栏 28px、按钮 26×26），标签栏 34px，交通灯放在工具栏左侧，和真机一致。
- **备忘录 / 提醒事项 / 预览 / 启动台 / 聚焦搜索 / 控制中心 / 通知中心**：字号层级、圆角、分隔线统一到同一套 token。
- **Dock**：底板 22px 圆角、`rgba(255,255,255,.32)` + `blur(28px) saturate(180%)`、0.5px 描边 + 内高光；图标 52px、间距 7px；运行点 4px（浅色 `rgba(0,0,0,.55)` / 深色 `#fff`）。
- **菜单栏**：24px、毛玻璃、13px/500，当前应用名 700。
- **深色主题**：窗口/侧栏/卡片/Safari/App Store 全套反色，发丝线 `rgba(255,255,255,.1)`，无死黑块。

## 五、验收证据

- `scripts/selftest_cdp.py`：真实时间驱动 headless Chrome，真鼠标事件 + 真 WebSocket，**70/70 通过**。覆盖：
  - 三个应用×三个灯（关闭/最小化/Dock 还原/缩放/再缩放/双击标题栏）、灯遮挡检测、焦点唯一性、层级提升；
  - Safari 动态窗口的黄灯最小化 → Dock 还原 → 绿灯缩放 → 红灯关闭（含数组/localStorage 清理）；
  - X11 窗口：红灯真关闭（xeyes 消失）、黄灯最小化并还原（mousepad 尺寸不变）、绿灯放大到 1920×956 并还原（xclock）；
  - 光标 computed style、灯 hover 规则、标题栏 28px、灯 12px、Dock 图标无 404。
- 截图：`docs/polish/before-*.png`（改前）与 `after-settings.png`、`after-finder-calc.png`、`after-store.png`、`after-safari.png`、`after-dark.png`、`after-notes-rems-preview.png`、`after-lights-hover.png`（交通灯组 hover 出符号的放大证据）。

## 六、仍然降级（明确不达标的地方）

1. 光标形状无法在截图里体现：headless 不绘制系统光标，只能靠 computed style + SVG 结构校验；实测悬停手感需在真机浏览器里目视。
2. 边缘 resize 光标（`nwse/nesw/ns/ew`）已定义，但窗口目前没有拖拽边缘手柄，暂时没有元素引用它们。
3. macOS 的红点只关窗口、不退出应用；绿点是“缩放到工作区”，不是进入全屏 Space。
4. X11 最大/最小化是直接 `configure_window` / `unmap`，没有真实窗口管理器，`_NET_WM_STATE` 协商未走；个别 GTK 程序自行纠正几何时可能不跟随。
5. 关闭 X11 窗口若程序忽略 `WM_DELETE_WINDOW`，300ms 后会被强杀（来不及保存）。
6. DOM 窗口的最小化是整体缩放吸入 Dock 的近似 genie，没有逐行网格拉伸。
7. Safari iframe 里的第三方页面不受主题与光标控制。
8. Linux 无 SF Pro，字体回退到 Inter / PingFang SC / Noto Sans SC，字重与字距与真机有细微差。
9. 失焦灰灯依赖 JS 的 `.focused` 类，若第三方脚本改类名会失效。

## 七、提交与访问

- 提交：`622ceb1 feat(desktop): 交通灯真交互 + macOS 原生光标 + 窗口视觉对齐`（27 文件，+4794 / −937）。
- 代码位置：`crates/pandadesk-proto/src/lib.rs`（`WindowOp`）、`crates/pandadesk-server/src/{serve,session}.rs`（X11 三操作）、`crates/pandadesk-server/assets/{app.js,index.html,style.css}`（窗口管理器与视觉）。
- 本地服务：`PANDADESK_DISPLAY=:102 ./target/debug/pandadesk serve 127.0.0.1:7788`。
- 复跑验收：`python3 scripts/selftest_cdp.py`（当前 70/70）；重拍截图 `python3 scripts/shot.py "<url>" docs/polish/<name>.png [selector]`。
- 仅需看前端（不编译）：`python3 scripts/preview.py` 起 7791 静态预览，改 `?open=finder,calc,safari,notes,reminders,preview,store,settings` 可直达各窗口，`?theme=dark` 切深色，`?selftest=1` 在页内跑断言。
