# 可调分辨率 + 清晰度（抗锯齿 / 超采样）

本轮在不重建服务、不重启会话的前提下，补上虚拟屏幕分辨率切换、清晰度档位、
整窗编码与实时带宽统计。代码落在 `crates/pandadesk-server/src/display.rs`，
采集侧接入 `session.rs` / `serve.rs`，前端接 `assets/app.js`、
`assets/index.html`、`assets/style.css`。

## 实现方式

### 分辨率

- 可选档位（逻辑像素）：

| 宽度 | 高度 |
| --- | --- |
| 1280 | 720 |
| 1440 | 900 |
| 1600 | 900 |
| 1920 | 1080 |
| 2560 | 1440 |

- `POST /api/display/set` 执行顺序：
  1. 先试 `xrandr --fb WxH`（RandR 直接改 framebuffer，不断开 X 连接）；
  2. 不可用时走重建路径：读取 `/tmp/pandadesk-xvfb-<N>.pid` 杀掉旧 Xvfb，
     清理 `/tmp/.X<N>-lock` 与 `/tmp/.X11-unix/X<N>`，再以
     `Xvfb <display> -screen 0 WxHx24 -nolisten tcp -ac` 重启；
  3. 用 `wmctrl -lG` 列出窗口，按旧 → 新分辨率等比缩放坐标与尺寸，
     `wmctrl -i -r <id> -e 0,x,y,w,h` 落回会话；
  4. 经会话广播 `display` 消息通知所有 WS 客户端新视口。
- 只处理 `PANDADESK_DISPLAY` 指定的 display，不影响其它 X 会话。

### 清晰度

- 档位落盘 `~/.pandadesk/quality.json`：

```json
{ "level": "standard|high|ultra", "scale": 1|2|2, "bandwidth_kbps": 1500|3200|5000 }
```

- `standard` 倍率 1；`high` / `ultra` 倍率 2（2x 超采样后回落逻辑尺寸）。
- 下采样工具 `downsample_lanczos(rgba, w, h, factor)`：Lanczos3 的 4-tap
  二项式加权近似，权重 `(1,3,3,1)/8`，纯 Rust、无 `unsafe`。
- 采集侧（`session.rs::capture`）读到 2x 档位时，若源缓冲为超采样尺寸则经
  `downsample_lanczos` 回落逻辑尺寸；Xvfb 源像素即逻辑尺寸时直通。
- 客户端收到 `display.scale` 后把窗口纹理重设为 `LINEAR` + mipmap
  （`LINEAR_MIPMAP_LINEAR` + `generateMipmap`），Canvas `image-rendering: auto`，
  文本容器 `text-rendering: optimizeLegibility`。

### 编码模式

- `POST /api/display/tiles` body `{"mode":"tile|window"}`，落盘
  `~/.pandadesk/tiles.json`。
- `tile`：保持 64px 瓦片；`window`：一个窗口一次整窗编码，二进制帧头
  `index = 0xFFFFFFFF`（`WHOLE_INDEX`），整块 RGBA gzip 下发，消除瓦片拼接缝。

### Safari CDP 推流参数

`browser.rs` 的 `Page.startScreencast` 截图参数随高清档提升：
`maxWidth 1920` / `maxHeight 1080` / `quality 80`；启动窗口同步改为
`--window-size=1920,1080`。

### 带宽统计

- WS 下发画面帧时累计字节（`AtomicU64`），后台任务每秒换算 kbps，
  广播 `{"t":"stats","kbps":n}`。设置-显示器面板实时显示。

## 降级点

1. **xrandr 在 Xvfb 下常不可用**：RandR 改 framebuffer 失败时自动走重建 Xvfb
   路径，而不是报错返回。
2. **重建屏幕会短暂黑屏 1–2s**：Xvfb 重启期间旧 X 连接断开，窗口由服务端
   按比例重新落位；恢复后客户端收到 `display` 消息重建纹理。
3. **2x 超采样受限于虚拟桌面源像素**：Xvfb 的窗口像素就是逻辑尺寸，无法
   真正采集 2x 源；`high/ultra` 的清晰度主要靠客户端 mipmap + 线性过滤体现，
   下采样函数作为超采样管线预留入口。
4. **超清 = 2x 采样 + 整窗编码倾向**：`ultra` 档位带宽上限最高，弱网下建议
   回落 `standard`。
5. 进程 / 权限受限时，`wmctrl` / `xrandr` 缺失会导致窗口缩放或 RandR 路径
   跳过，返回结果里 `method` 标明实际走的是 `xrandr` 还是 `xvfb`。

## API 表

| 方法 | 路径 | 请求体 | 返回 |
| --- | --- | --- | --- |
| GET | `/api/display/modes` | — | `{"current":{"w":1920,"h":1080},"modes":[{"w":1280,"h":720},...]}` |
| POST | `/api/display/set` | `{"w":1920,"h":1080}` | `{"ok":true,"mode":{"w":..,"h":..},"method":"xrandr\|xvfb","windows":[{"id","x","y","w","h"}]}`；失败 `{"ok":false,"error":"中文错误"}` |
| GET | `/api/display/quality` | — | `{"level":"standard","scale":1,"bandwidth_kbps":1500}` |
| POST | `/api/display/quality` | `{"level":"high"}` | 同上，落盘后广播 |
| POST | `/api/display/tiles` | `{"mode":"window"}` | `{"ok":true,"mode":"window"}` |

WS 控制消息：

| 消息 | 字段 | 说明 |
| --- | --- | --- |
| `display` | `width,height,scale,bands,whole,level` | 视口 / 清晰度 / 编码模式变更；`bands` 为 mipmap 级数 |
| `stats` | `kbps` | 每秒带宽（千比特 / 秒） |

## 带宽估算

原始 RGBA（未压缩）每帧体积与裸码率：

| 档位 | 分辨率 | 每帧原始体积 | 每帧裸码率 |
| --- | --- | --- | --- |
| 720p | 1280×720 | 3.52 MiB | 29,491 kbps/帧 |
| 1080p | 1920×1080 | 7.91 MiB | 66,355 kbps/帧 |
| 1440p | 2560×1440 | 14.06 MiB | 117,965 kbps/帧 |

- **1080p 2x 采样**：源侧按 3840×2160 取像素（31.64 MiB/帧），下采样后
  下发仍为 1080p；上行带宽不随采样倍率翻倍，主要增量来自整窗编码与更少的
  瓦片差分重传。
- 桌面场景 gzip 压缩比约 3–5（文字 / 界面高，照片 / 视频低）。满屏重绘
  5fps 的 1080p 峰值量级约 **80–110 Mbps**；Damage 驱动的增量更新常态远低于
  此值。
- 档位标称带宽上限（`quality.json.bandwidth_kbps`）：
  `standard 1500` / `high 3200` / `ultra 5000` kbps，供前端提示与弱网回落参考。

## 校验

- `cargo check`：通过（`pandadesk-proto`、`pandadesk-server`、`pandadesk`
  三个包均无错误；仅原有代码告警级别内的提示）。
- `cargo check --tests -p pandadesk-server`：测试目标编译通过。
- 单测（`display.rs`）：
  - `downsample_even_size`：偶数尺寸 2x 下采样，目标宽高与像素长度正确；
  - `downsample_odd_size`：奇数尺寸向上取整，边界钳制不越界，纯色不失真；
  - `factor_one_passthrough`：倍率 1 直通，像素不变。

> 本轮只写代码与 `cargo check`，未执行 `cargo build`、未重启服务、未 kill
> Xvfb / 其它进程；分辨率重建路径在下次手动构建后生效。
