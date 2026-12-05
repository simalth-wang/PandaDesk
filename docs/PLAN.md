# PandaDesk 总任务与路线图

> 目标：把一台**无 GPU 的无头 Linux 服务器**变成一台可远程使用的 macOS 风格工作站。
> 应用、文件系统、终端全部在服务器上真实运行；窗口像素由服务器 CPU 截取编码，
> **桌面壳、窗口装饰、阴影、动画、光标、缩放、模糊全部由连接设备（浏览器）的 GPU 合成**。

- 项目：PandaDesk · Datatype Team · <https://dtio.org>
- 许可证：MIT
- 技术栈：Rust（服务端 + 协议），WebGL2（客户端合成器），X11（真实会话）
- 首要交付：Web 客户端；后续自研桌面客户端复用同一协议

---

## 一、总体架构

```
┌──────────────── 服务器（无 GPU） ────────────────┐        ┌────── 连接设备（有 GPU） ──────┐
│ Xvfb / 真实 X 会话 (:N)                          │        │ 浏览器 / 自研客户端             │
│  ├─ xterm、文件管理器、Wine 程序、任意 X 应用    │        │  ├─ 桌面壳（菜单栏、Dock、壁纸）│
│  ├─ XTEST 输入注入（键鼠、滚轮、焦点）           │  WS    │  ├─ 窗口装饰（交通灯、标题、阴影）│
│  └─ 每窗口 XGetImage → 脏瓦片差分 → gzip         │ ─────► │  ├─ WebGL2 多窗口合成器         │
│ 场景图（窗口列表 + 几何 + z 序 + 焦点）          │ ◄───── │  ├─ 本地光标、输入预测回显       │
└──────────────────────────────────────────────────┘        └────────────────────────────────┘
```

关键取舍：服务器只做「运行 + 抓像素 + CPU 编码」，所有视觉与交互效果都在客户端。
服务器没有 GPU，因此不能使用 Vulkan/VAAPI 编码；编码走 CPU（当前 gzip 无损瓦片，
后续评估 openh264 FFI / x264 FFI 以满足视频与动画带宽）。

## 二、里程碑

### M1 真实会话与按窗口串流（已完成）
- Xvfb 自管理（干净重建、独立 pid、退出清理），真实 X11 会话
- 窗口发现/跟踪（Map/Configure/Destroy、标题、z 序、焦点）
- 每窗口 XGetImage（BGRX→RGBA）、64px 瓦片脏区差分、gzip、20 字节瓦片头
- XTEST 注入指针/按键/滚轮，DOM code → keysym → keycode 映射
- WebSocket：场景图广播 + 按需拉取瓦片 + Ping/Pong
- 客户端 WebGL2 多窗口合成：自绘标题栏、阴影、圆角裁剪、拖动
- 验收：真实 xterm 输入输出、4 窗口跟踪、瓦片像素校验、端到端测试通过

### M2 macOS 外壳完全复刻（进行中）
参考：`puruvj/macos-web`（MIT，已 vendor 到 `vendor/macos-web` 只作设计参考）
- 菜单栏：Apple 风格左菜单、状态区（时钟/电池/网络）、点击下拉
- Dock：图标、悬停放大、运行指示点、点击聚焦/启动、右键菜单
- 窗口：交通灯（关闭/最小化/全屏）、标题居中、活动/非活动态、12px 圆角、分层阴影
- 快捷键盘：⌘W 关闭、⌘M 最小化、⌘Q 退出应用、⌘Tab 切换、⌘空格 Spotlight
- 交互：双击标题栏最大化、边缘拖拽缩放、窗口吸附、最小化 genie 动画
- 登录后启动动画：连接阶段真实进度（TCP → WS → 鉴权 → X 会话 → 首帧）
- 验收：与 macos-web 截图逐项比对；快捷键行为与 macOS 一致；60fps 合成

### M3 App Store（apt 后端）
- 商店 UI 完全复刻 App Store（侧栏、精选、搜索、应用详情页、安装进度）
- 后端不是"泄露源码"，而是自建包管理服务：`apt` / `dpkg` 封装
- 源管理：Ubuntu / Debian 官方源，以及清华、阿里、中科大等镜像，一键切换 + `apt update`
- 安装 `.deb` → 自动生成 `.desktop` 快捷方式、抽取图标、注册到 Launchpad/Spotlight
- 卸载/更新/依赖解析、安装队列与进度事件（SSE/WS 推送）
- 验收：从商店安装一个 GUI 程序，Dock/Launchpad 出现图标并可启动

### M4 终端、文件系统与账户
- 终端：服务器原生 shell（bash/zsh），支持 root（sudo 提权与审计日志）
- 文件系统：Finder 风格文件管理器（列表/图标视图、拖拽、预览、挂载点）
- 账户：登录页（PAM 认证）、多用户、每用户独立 X 会话与家目录、会话恢复
- 权限：普通用户默认非 root；root 模式需显式解锁并在 UI 标注
- 验收：登录 → 桌面 → 打开终端 → `sudo` 可用；多用户互不干扰

### M5 渲染与延迟工程（贯穿）
- 输入：本地立即回显（键入、光标、拖动），服务器确认后校正
- 传输：脏瓦片、按窗口订阅、视口懒加载、帧合并、带宽自适应
- 编码：gzip（无损 UI）/ openh264 或 x264 FFI（视频、滚动）双通道，按内容切换
- 合成：纹理复用、双缓冲、`requestAnimationFrame` 合帧、DPR 适配
- 目标：RTT ≤ 100ms 时，键入/光标/拖动主观等同本机；空闲 CPU ≈ 0
- 指标：输入到像素 P95、端到端帧延迟、带宽/秒、合成帧率

### M6 交付与运维
- 单二进制部署（`pandadesk serve`），systemd 单元，配置文件
- TLS + 令牌/密码鉴权，会话隔离，审计
- 自研桌面客户端（可选 Tauri/egui，复用协议）
- 文档、安装脚本、演示镜像

## 三、协议现状（M1）

- 控制帧 JSON：`hello` / `input` / `window_move` / `focus` / `request_tiles` / `ping`
- 服务端：`welcome` / `scene` / `pong`
- 瓦片：20 字节头（`u32 window, u32 frame, u32 index, u16 x,y,w,h`）+ gzip(RGBA8)
- 尺寸上限 u16，单窗口瓦片按 64px 网格切分

## 四、已确认决策（2026-12-02）

1. **目标发行版**：只做 Debian / Ubuntu 系（apt + dpkg + AppStream）。
2. **并发规模**：单机 2–3 个，峰值十几个桌面；按单核 CPU 编码预算设计，支持上限 16 会话。
3. **音频**：需要转发（PulseAudio null-sink → Opus → WebAudio，双向含麦克风）。
4. **输入法**：需要拼音（服务端 fcitx5 + 网页端 `compositionend` 组字上屏）。
5. **编码**：UI 走无损瓦片，视频/滚动允许 CPU 回落编码（x264 / OpenH264 FFI），与 Selkies 一致。
6. **鉴权**：内网直连起步，M6 加 TLS + 账号；公网默认不裸奔。

## 五、剩余风险

- macOS 商标与素材：仅私有复刻，`macos-web` 素材按 MIT 署名（见 `docs/ATTRIBUTION.md`）。
- 会话隔离：Xvfb 与 fcitx5 都需按用户/会话隔离 `DISPLAY` 与 `DBUS_SESSION_BUS_ADDRESS`。
- 纯 Rust 边界：实时 H.264 走 FFI，其余（协议、合成、会话、输入）保持 Rust。
