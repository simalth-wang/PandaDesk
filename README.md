# PandaDesk

[![ci](https://github.com/simalth-wang/PandaDesk/actions/workflows/ci.yml/badge.svg)](https://github.com/simalth-wang/PandaDesk/actions/workflows/ci.yml)

用 Rust 写的 macOS 风格远程桌面：**服务器没有 GPU**，只跑一个真实的 headless X11 会话并把窗口像素传出去；**GUI 合成在浏览器本机 GPU 上完成**（WebGL2 瓦片纹理 + SDF 圆角面板）。

由 **Datatype Team** 维护 · MIT · <https://dtio.org>

## 它是什么

- 服务端自管 Xvfb，跑真窗口（xterm、xeyes、VS Code、任何 X 应用与 Wine 程序），不是画出来的假桌面。
- 按窗口 `XGetImage` 采集 → 64px 瓦片差分 → gzip → 20 字节瓦片头，只推变化的块。
- XTEST 注入指针/键盘/滚轮，`mods` 位掩码让 `Ctrl+C`、`⌘` 组合键真的生效。
- 客户端只做「显示器 + 输入设备」：WebGL2 多窗口合成、macOS 菜单栏 / Dock / 交通灯 / 阴影 / 圆角裁剪 / 拖动缩放 / 最小化动画。
- DOM 层是完整桌面壳：菜单栏、Dock、访达、设置、App Store、Safari、备忘录、提醒、预览、Spotlight、任务控制、控制中心、通知中心。
- 会话落盘 `~/.pandadesk/session.json`，断线重连直接恢复窗口。

## 快速开始

需要 Linux（X11）、Rust 1.85+、Xvfb；`openssl` / `xclip` / `chromium` / `node` 可选，缺失时对应功能降级。

```bash
cargo build --release --locked

# 1) 首次安装：交互向导（监听地址/端口、公网域名、TLS、管理员账号、分辨率、演示应用）
./target/release/pandadesk init

#    免交互（密码从环境变量取，为空则自动生成 16 位随机密码并只打印一次）
PANDADESK_PASSWORD='your-password' ./target/release/pandadesk init --yes

# 2) 环境自检：Xvfb / xterm / openssl / chromium / 端口占用 / 证书有效期 / 权限
./target/release/pandadesk doctor

# 3) 启动（已初始化则直接进桌面，未初始化则进网页安装向导）
./target/release/pandadesk serve
```

浏览器打开 `http://127.0.0.1:7788/`（端口以自己的配置为准）。

### 两种首次安装方式

**A. CLI 向导** —— `pandadesk init` 逐项提问，回车取默认值：

| 问题 | 默认 | 说明 |
| --- | --- | --- |
| 监听地址 / 端口 | `127.0.0.1` / `7788` | 公网一律建议只监听本机，前面挂反代 |
| 公网域名 | 空 | 只用于展示与回填 `public_url` |
| TLS | 已有证书 / 一键自签名 / 交给反代 | 自签名走真 `openssl`，证书路径自动回填 |
| 管理员用户名 / 密码 | 当前用户 / 随机 | 密码两次输入不回显，只存 argon2id 哈希 |
| 分辨率 / 显示号 | `1920×1080` / `:102` | 改分辨率会重建 Xvfb |
| 演示应用 | 是 | 拉起 xterm 等示例窗口 |

**B. 网页向导** —— 完全不碰命令行：未初始化时 `serve` **不启动 X 会话**，`/` 直接进 `setup.html` 三步卡片：

1. 管理员账号（用户名 + 两次密码，实时校验）
2. 网络与 TLS（只读当前地址/端口、公网域名、三选一的 TLS 方案、自签名证书一键生成）
3. 外观（壁纸、明暗、分辨率）

写盘成功后进程以**桌面模式重新绑定同一端口**，页面轮询 `/health` 自动跳登录页。已初始化后 `/setup` 与三个写接口全部 `403`，不会留公网重装口子。

### 配置

优先级：**环境变量 > `/etc/pandadesk/config.toml` > `~/.pandadesk/config.toml`**，`PANDADESK_CONFIG` 可指定任意路径。原子写（`.toml.tmp` → rename），权限 `0600`，密码只存 argon2id PHC 串。

```toml
[server]
host = "127.0.0.1"
port = 7788
public_url = ""          # pandadesk.example.com
tls_cert = ""            # 空 = 不启用

[session]
display = ":102"
width = 1920
height = 1080
user = ""                # 空 = 跟随进程用户
apps = true

[auth]
username = ""
password_hash = ""       # argon2id，绝不明文

[app]
theme = "light"
wallpaper = "assets/wallpaper.jpg"
```

环境变量：`PANDADESK_HOST/PORT/PUBLIC_URL/TLS_CERT/TLS_KEY/DISPLAY/WIDTH/HEIGHT/USER/APPS/USERNAME/THEME/WALLPAPER/CONFIG`。旧版 `PANDADESK_PASSWORD` 会在首次启动时自动迁移成配置文件。字段全表见 [docs/v14-config.md](docs/v14-config.md)。

### 公网与 TLS

`serve` 本身说 HTTP。裸奔公网不安全也不推荐，两种做法：

- **SSH 端口转发**（最简单）：`ssh -L 7788:127.0.0.1:7788 user@server`，本机开 `http://127.0.0.1:7788/`。
- **反向代理终结 TLS**：Caddy 两行搞定，`pandadesk.example.com { reverse_proxy 127.0.0.1:7788 }`，WebSocket 自动透传。Nginx 记得 `proxy_set_header Upgrade/Connection` 与 `proxy_read_timeout 600s`。

`init` 里选的 TLS 证书会写入配置并在 `doctor` 里检查有效期，方便以后让 `serve` 直接上 TLS。

## 架构

```
┌────────── 服务器（无 GPU）──────────┐        ┌──────── 浏览器（有 GPU）────────┐
│ Xvfb :102 1920x1080                │        │                                │
│   └─ 真 X 窗口（xterm / VS Code）   │        │  WebGL2 合成器                  │
│ XGetImage 按窗口采集                │  ws    │   瓦片纹理 + SDF 圆角面板       │
│ 64px 瓦片脏区差分 + gzip            │ ─────▶ │   阴影 / 缩放 / 拖动            │
│ axum：WebSocket + 静态资源 + REST   │ ◀───── │  DOM 桌面壳（Dock/访达/设置…）  │
│ XTEST 注入（含 mods 位掩码）        │ 事件   │  把指针/键盘回传                │
└────────────────────────────────────┘        └────────────────────────────────┘
```

延迟预算、瓦片几何、协议字段见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 目录

```
crates/pandadesk-proto          协议类型、瓦片几何
crates/pandadesk-server         X11 会话、采集/差分、XTEST、axum 网关、Web 资源
crates/pandadesk-server/assets  前端（app.js / ui-shell.js / finder.js / setup.*）
src/main.rs                     CLI：init / doctor / serve
scripts/                        截图与验证脚本
```

## 开发

```bash
cargo test --workspace --locked --lib   # 24 个单元测试
cargo clippy --workspace -- -D warnings
```

需要真 X 会话的端到端验证，请在装了 Xvfb 的机器上 `pandadesk serve` 后手动过一遍；CI 只跑无需显示的单元测试。

## 已知限制

- Linux + X11 专用（Xvfb）；没有 Wayland 会话采集。
- 浏览器里一切靠 WebGL2，老显卡 / 软渲染会掍。
- App Store 与下载安装依赖宿主机的 `apt` 和网络，内网环境会失败。
- 音频不传；剪贴板只做了文本。

## 许可

MIT，见 [LICENSE-MIT](LICENSE-MIT)。文件图标来自 VS Code 的 Seti 主题，应用元数据来自 Flathub AppStream，均已标注来源。
