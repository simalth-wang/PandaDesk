# 架构（M1）

## 角色划分

服务器（无 GPU）负责「跑」：X11 会话、窗口管理、应用进程、像素截取、CPU 编码、输入注入。
客户端（有 GPU）负责「看与摸」：桌面壳、窗口装饰、阴影、动画、光标、缩放、合成。

## 进程与线程

- `pandadesk serve`：axum HTTP/WS 网关
- X 线程：连接 Xvfb/真实 X，监听 `SubstructureNotify`，跟踪窗口，`XGetImage` 截取，`XDamage` 标记脏
- 广播通道：`Scene`（窗口列表变化）与 `Tiles`（脏瓦片批次）
- 每个 WebSocket 连接一个任务：Hello → Welcome + 当前场景快照 → 按需拉瓦片 → 输入转发

## 协议

控制帧 JSON（`t` 标签）：

| 方向 | 消息 | 说明 |
| --- | --- | --- |
| C→S | `hello` | 视口、DPR |
| C→S | `input` | seq/kind(window,x,y,button,dy,code,pressed) |
| C→S | `window_move` | 拖动结束后的窗口位置 |
| C→S | `focus` | 切换焦点窗口 |
| C→S | `request_tiles` | window/frame/tiles（懒加载） |
| C→S | `ping` | 时间戳 |
| S→C | `welcome` | 会话 id、桌面尺寸、瓦片大小 |
| S→C | `scene` | 窗口列表 + 焦点 |
| S→C | `pong` | 原样回时间戳 |

瓦片：20 字节头 `u32 window / u32 frame / u32 index / u16 x,y,w,h` + gzip(RGBA8)。
窗口内按 64px 网格切分，只发与 shadow 缓冲不同的瓦片；`frame` 单调递增用于丢弃过期包。

## 客户端合成

WebGL2，两个程序：圆角面板（填充/边框/投影三种模式）与纹理（窗口内容、图标、文字）。
每个窗口一张 RGBA 纹理，瓦片用 `texSubImage2D` 增量更新；装饰与 Dock 用 SDF 圆角矩形绘制。
输入先本地回显（光标、键入），再经 WS 送到服务器 XTEST；拖动时窗口位置只在本地更新，松手才提交。

## 安全与限制

- M1 无鉴权，默认只绑定 `127.0.0.1`；公网部署需前置 TLS 与账号体系（M6）
- Xvfb 无 Composite 扩展，因此按窗口 `XGetImage`（含遮挡区域），而不是重定向 pixmap
- 无 GPU 编码：当前 gzip 无损瓦片；视频/动画带宽优化见 `PLAN.md` 的 M5
