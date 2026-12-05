# 保真度对照与外部参考

## 对照基准

- 参考：`vendor/macos-web`（puruvj/macos-web，MIT，Svelte 5 + Vite）构建后实拍
  `docs/reference-macos-web.png`
- 当前：`docs/screenshot.png`（PandaDesk M1）

结论：**第一版只复刻了“结构”，没复刻“质感”**。差距集中在字体、模糊、阴影层次、
窗口装饰比例和动画节奏，不在功能。

## 逐项差距

| 维度 | macos-web | PandaDesk 当前 | 处理方案 |
| --- | --- | --- | --- |
| 菜单栏 | DOM + `backdrop-filter`，SF 字体，28px | 已改为 DOM + 同款模糊 | 字体换成 SF 近似（Inter Display / SF Pro 回退栈），加下拉菜单 |
| Dock | 图标 48–56px、悬停放大、反射、运行点 | DOM + 模糊，50px，悬停 1.14 倍 | 加反射倒影、放大邻域联动、右键菜单 |
| 窗口标题栏 | 28px 高、13px 半粗、居中、无缝过渡 | 画布绘制，28px，600 字重 | **下一步整体迁到 DOM/CSS**，文字才够锐 |
| 阴影 | 多层、向下偏移、柔和 40–60px | 单层 34px、无偏移 | CSS `box-shadow` 三层叠加，向下偏移 12px |
| 圆角 | 10–12px 连续曲率 | SDF 11px | CSS `border-radius: 11px`，内容层 `overflow: hidden` |
| 交通灯 | 12px、内描边、悬停显示符号 | 12px 纯色圆 | 悬停显示 × / − / ⤢，点击接 X11 ClientMessage |
| 壁纸 | 原图 cover + 轻暗角 | 已换 Ventura 原图 cover | 加轻微暗角与 0.4px 噪点，避免色带 |
| 字体渲染 | 浏览器子像素抗锯齿 | Canvas 纹理，略糊 | 文本全部走 DOM，Canvas 只留窗口内容 |
| 动画 | 窗口最小化 genie、Dock 弹跳、菜单淡入 | 仅拖动 | 用 CSS transform + `cubic-bezier` 补 120–220ms 动效 |

## 关键判断

画布画 UI 在 1440p 下必然“糙”：文字走纹理、阴影只有一层、没有真实高斯模糊。
解决办法不是把着色器写得更复杂，而是**分层**：

1. 桌面壳（菜单栏、Dock、窗口装饰、菜单、Spotlight）→ DOM + CSS，交给浏览器合成器；
2. 窗口内容 → WebGL 纹理，只负责像素；
3. 两层用同一套坐标变换对齐，窗口拖动时 DOM 壳和纹理同步位移。

这样既保留“服务器只送像素”的架构，又拿到 macOS 级别的文字锐度和模糊质感。

## 可借鉴的开源项目

| 项目 | 能借什么 | 结论 |
| --- | --- | --- |
| [Selkies](https://docs.selkies.io/latest/design/)（MPLv2） | WebSocket + WebCodecs 的传输层；`pixelflux` 在无 GPU 时回落 x264 / OpenH264；PulseAudio → Opus 音频；damage-aware 编码 | **最值得对齐的参考栈**，证明了“CPU 回落编码 + WebCodecs 解码”这条路 |
| [macos-web](https://github.com/puruvj/macos-web)（MIT） | 菜单栏、Dock、窗口装饰的 CSS 细节与图标素材 | 已 vendor 作设计基准 |
| [KasmVNC](https://github.com/kasmtech/KasmVNC) | 纯 CPU 的 WebP/JPEG 瓦片、WebP 动态质量 | 瓦片编码的调参参考 |
| [Apache Guacamole](https://guacamole.apache.org/) | 无插件 Web 网关、鉴权模型 | 鉴权与多租户设计参考 |
| [fcitx5](https://fcitx-im.org/) | 拼音输入法框架，`GTK_IM_MODULE` / `QT_IM_MODULE` / `XMODIFIERS` 注入 | 服务端 IME 标准方案 |
| [PipeWire](https://pipewire.org/) / PulseAudio | 虚拟 sink 抓取桌面音频 | 音频转发来源 |
| [AppStream](https://www.freedesktop.org/software/appstream/docs/) + `apt` / `dpkg` | 软件元数据、安装、图标、`.desktop` | App Store 后端数据源 |
| [bauh](https://github.com/vinifmor/bauh) | 多包管理器 GUI 的交互与源切换 | 商店交互参考 |

## 音频与输入法落点

- 音频：每会话一个 PulseAudio null-sink，`parec` 抓 PCM → Opus（`opus` crate）→ WS 二进制帧；
  浏览器 WebAudio 解码播放。麦克风反向同理。
- 拼音：服务端跑 fcitx5（`fcitx5-chinese-addons`），X 应用通过 `XMODIFIERS=@im=fcitx` 接入；
  网页端用隐藏 `input` 捕获 `compositionend`，把上屏文本按键注入，候选框由服务端 fcitx5 绘制在窗口上。
  这样终端、Wine 程序、原生 GTK/Qt 程序行为一致。

## 下一步（按优先级）

1. 窗口装饰迁到 DOM/CSS，三层阴影 + 连续圆角 + 悬停交通灯符号
2. 字体统一（Inter Display / SF 回退栈），菜单下拉与 Spotlight
3. ⌘W / ⌘M / ⌘Q / ⌘Tab 与最小化动画（X11 `WM_DELETE_WINDOW`、`UnmapWindow`）
4. 音频链路（PulseAudio null-sink → Opus → WebAudio）
5. fcitx5 拼音接入与网页端组字
6. App Store（apt/AppStream 后端 + 换源）
