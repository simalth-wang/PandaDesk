# PandaDesk

用 Rust 写的远程桌面：无头 Linux 服务器上跑真实图形会话，自研桌面壳与串流协议，浏览器只做“显示器 + 输入设备”。由 **Datatype Team** 维护，主页 <https://dtio.org>，MIT 许可。

![PandaDesk 桌面](docs/screenshot.png)

## 当前进度：M1

M1 跑的是**真实 X11 会话**，不是软件画的假桌面：

- Xvfb 自管理、真实 xterm/xeyes/xclock 窗口，任意 X 应用与 Wine 程序可直接运行
- 服务端按窗口 `XGetImage` 截图，64px 瓦片脏区差分，gzip 压缩，20 字节瓦片头
- 场景图协议：窗口列表（id、几何、z 序、标题、焦点）+ 按需拉瓦片
- XTEST 输入注入：指针、按键、滚轮、焦点；输入法映射走 keysym
- 客户端 WebGL2 多窗口合成器：macOS 菜单栏、Dock、交通灯、标题栏、阴影、圆角裁剪、拖动，
  **全部由本机 GPU 绘制，服务器没有 GPU**
- 新窗口 400ms 内多次重拍 + 连接时强制刷新，避免错过首批像素

下一步：macOS 交互细节（⌘W/⌘M/⌘Tab、最小化动画、窗口缩放），App Store（apt 后端 + 换源），
登录与启动动画。完整路线与待确认项见 [docs/PLAN.md](docs/PLAN.md)。

## 快速开始

```bash
# 1) 首次安装（交互式向导；回车取默认值，密码输入不回显）
cargo run -p pandadesk -- init
# 免交互：全部默认值，密码从环境变量取
PANDADESK_PASSWORD='your-password' cargo run -p pandadesk -- init --yes
# 2) 环境自检（Xvfb / 浏览器 / 端口 / 证书有效期 / 权限）
cargo run -p pandadesk -- doctor
# 3) 启动
cargo run -p pandadesk -- serve
```

浏览器打开 `http://127.0.0.1:7788/`。远程使用请做 SSH 端口转发，或在前面挂 TLS 反代。

也可以完全不碰命令行：第一次 `serve` 时没有配置不会启动 X 会话，`/` 会进入**网页安装向导**
（管理员账号 → 网络与 TLS → 外观），装完自动接管并跳到登录页。

### 配置

`/etc/pandadesk/config.toml` 优先，其次 `~/.pandadesk/config.toml`（`PANDADESK_CONFIG` 可指定路径），
环境变量 `PANDADESK_HOST/PORT/DISPLAY/WIDTH/HEIGHT/USER/USERNAME` 等覆盖同名字段。完整字段见
[docs/v14-config.md](docs/v14-config.md)。

- 管理员密码只以 **argon2id 哈希**保存，配置文件权限 `0600`；
- 旧的 `PANDADESK_PASSWORD` 环境变量会在首次启动时自动迁移成配置文件并打印日志；
- 默认只监听 `127.0.0.1`，公网一律建议走反向代理。

```bash
cargo test --workspace          # 单元 + 端到端 WebSocket 测试
cargo clippy --workspace -- -D warnings
cargo test -p pandadesk-server --test stream        # 真实 X 会话端到端测试
```

## 目录

```
crates/pandadesk-proto     协议类型、瓦片几何
crates/pandadesk-server    X11 会话、窗口截图/差分、XTEST、WebSocket 网关、Web 资源
docs/PLAN.md               总任务与里程碑
src/main.rs                CLI：serve / --version / --help
docs/ARCHITECTURE.md       分层、协议、延迟预算、里程碑
```

## 操作

| 操作 | 效果 |
| --- | --- |
| 拖动面板 | 移动窗口位置 |
| 滚轮 | 调整时钟速度 |
| 空格 | 暂停/恢复动画 |
| R | 复位布局 |

## 版本

| 项目 | 值 |
| --- | --- |
| 包名 | `pandadesk` / `pandadesk-server` / `pandadesk-proto` |
| 版本 | 0.1.0 |
| 作者 | Datatype Team `<dev@dtio.org>` |
| 主页 | <https://dtio.org> |

## 许可

MIT，详见 [LICENSE-MIT](LICENSE-MIT)。
