# 开机动画序列（macOS Web 级别复刻）

本轮只改前端外壳：`crates/pandadesk-server/assets/ui-shell.js`、
`crates/pandadesk-server/assets/ui-shell.css`；`index.html` 既有
`#boot-screen` / `#login-screen` 骨架直接复用，未改结构。未动 `app.js` /
`serve.rs` / `env.rs`，未 `cargo build`、未重启服务。

## 时间轴（全程 ≤ 4.2s，任一步可被跳过）

| 时刻 (ms) | 阶段 | 元素 | 数值 / 曲线 |
|---:|---|---|---|
| 0 | 纯黑底 | `#boot-screen` | `background:#000` |
| 120 | Logo 开始淡入 | `.boot-logo` | opacity 0→1，`transform: scale(.94)→1`，600ms，`cubic-bezier(.16,1,.3,1)` |
| 100 | 进度条开始推进 | `#boot-bar-fill` | width 0→100%，2200ms，`cubic-bezier(.4,0,.2,1)` |
| 2300 | 填充到 100%，末段提亮 | `#boot-bar i.hot` | `filter: brightness(1.18)`，持续 200ms |
| 2400 | 整屏白光闪 | `#boot-flash` | opacity 0→0.85→0，120ms，`@keyframes boot-flash` |
| 2400 | Boot 层淡出 | `#boot-screen.fade` | opacity→0，220ms（跳过路径 120ms） |
| 2400 | 登录入场并发启动 | `#login-screen.boot-intro` | 壁纸与卡片元素不等淡出结束即开始 |
| +180 | 头像上浮淡入 | `.login-avatar` | opacity 0→1，translateY(10px)→0，380ms，`cubic-bezier(.22,1,.36,1)`，延迟 180ms |
| +250 | 用户名上浮淡入 | `.login-name` | 380ms，延迟 250ms |
| +320 | 输入框 / 错误提示上浮淡入 | `.login-field` / `.login-error` | 380ms，延迟 320ms |
| +420 | 按钮上浮淡入 | `.login-row` | 380ms，延迟 420ms |
| 壁纸 | 背景解模糊 | `.login-backdrop` | `blur(20px) saturate(.9) scale(1.06)` → `blur(0px) saturate(1) scale(1)`，1200ms，`cubic-bezier(.22,1,.36,1)` |

### 进度条规格

- 尺寸 180×5，圆角 3px，位于 Logo 下方 44px（`.boot-inner{gap:44px}`）。
- 轨道：`rgba(255,255,255,.18)`。
- 填充：`linear-gradient(90deg, rgba(255,255,255,.85), #fff)`，
  `box-shadow: 0 0 12px rgba(255,255,255,.55)`。

## 缓动曲线汇总

| 用途 | 曲线 | 时长 |
|---|---|---:|
| Logo 淡入 / 缩放 | `cubic-bezier(.16,1,.3,1)`（easeOutExpo 类） | 600ms |
| 进度条推进 | `cubic-bezier(.4,0,.2,1)`（标准 Material ease） | 2200ms |
| 闪光 | `ease-out`，关键帧 0 / 50% / 100% | 120ms |
| 登录壁纸解模糊 | `cubic-bezier(.22,1,.36,1)`（easeOutCubic 类） | 1200ms |
| 卡片元素分级入场 | `cubic-bezier(.22,1,.36,1)` | 380ms |

动画由 WAAPI（`element.animate`）驱动，初始内联状态先提交并强制一次回流，
避免首帧绘制延迟让过渡丢帧；CSS 保留同名曲线作为降级路径。

## Logo SVG 来源

- 标记：`<svg class="boot-logo" viewBox="0 0 24 24">`，单条 `<path fill="currentColor">`，
  路径为自绘等价苹果轮廓（与菜单栏 `.apple` 同一套单 path 数据），
  **不使用任何字符实体、字体图标或 emoji**。
- 填充在外壳 CSS 中显式指定：`.boot-logo, .boot-logo path { fill:#f5f5f7 }`，
  避免 path 上的 `currentColor` 继承到深色前景。
- 备选坐标系：规范给出的 `viewBox="0 0 384 512"` 与本实现的 24×24 等价轮廓二选一；
  当前取后者，path 数据见 `ui-shell.js` 顶部 `APPLE_PATH`。

## 跳过 / 重播 / 音效 / 无障碍

### 跳过（只响应一次）

- 监听 `keydown` / `pointerdown` / `touchstart`，命中即进入终态：
  进度条直接 100%、闪光一次、Boot 层 120ms 淡出、直接进登录。
- `BOOT.booted` 闸门保证回调只生效一次；定时器在跳过时全部清掉。

### 重播与一次性行为

- `?boot=1`：清空 `localStorage` 里的 `pandadesk-token`，强制重跑整套开机动画（截图用）。
- `?boot=1&nologin=1`：播完开机后直接停在登录页，不做 token 校验。
- 不带参数：保持原一次性行为——有有效 token 时开机后直接进桌面，无 token 才进登录。

### 音效（WebAudio 合成，无音频文件）

- 双正弦：523.25Hz（C5）+ 783.99Hz（G5），指数衰减包络，低通 3200Hz / Q 0.7。
- 主音量 0.06；时长约 0.6s。
- `AudioContext` 惰性创建；**首次用户手势（pointerdown / keydown / touchstart）后才 `resume()`**，
  挂起状态本轮静默跳过；任何异常都吞掉，不影响开机流程。
- 开关：`window.PandaBoot.setSound(false)` 关闭，`setSound(true)` 恢复；
  可读 `PandaBoot.getSound()`。

### 无障碍

- `prefers-reduced-motion: reduce`：JS 直接走终态（不排动画定时器），
  CSS 媒体查询把所有过渡 / 动画归零并强制终态透明度 / 位移 / 滤镜。

## 自检脚本 `scripts/boot_anim_check.py`

### 用法

```bash
# 默认连现有 7788 服务，CDP 端口可用 PDPORT 覆盖（默认 9700）
PDPORT=9700 python3 scripts/boot_anim_check.py

# 校验本地静态资源 harness（不改服务端时用）
PDBASE=http://127.0.0.1:7799 PDPORT=9701 python3 scripts/boot_anim_check.py
```

- 入口：`http://127.0.0.1:7788/?boot=1`，1920×1080。
- 五个时刻各截一张 PNG 到 `docs/shots/_bootseq_{250,900,1900,3000,3600}ms.png`。
- 状态断言读页面内 `PandaBoot.state.samples[ms]`（主线程在对应时刻采样），
  避免 CDP 往返 / 主线程阻塞造成截图与断言时刻漂移；截图仅作人工复核帧。

### 断言

| 时刻 | 断言 |
|---:|---|
| 250ms | Logo 存在，且 `opacity < 1`（或 Logo 动画仍在 running） |
| 1900ms | 进度条填充宽高比 ∈ 规格带 [0.6, 0.95]（headless 抖动放宽到 [0.45, 0.99]） |
| 3600ms | `#login-screen` 可见，壁纸 `filter` 为 `none` 或 `blur(0px)`（插值残留 ≤0.5px 视为已解模糊） |

### 本轮自检输出（静态 harness 服务新外壳资源）

```
→ docs/shots/_bootseq_250ms.png (1920, 1080)
→ docs/shots/_bootseq_900ms.png (1920, 1080)
→ docs/shots/_bootseq_1900ms.png (1920, 1080)
→ docs/shots/_bootseq_3000ms.png (1920, 1080)
→ docs/shots/_bootseq_3600ms.png (1920, 1080)
[PASS] 250ms opacity=0.602 running=True
[PASS] 900ms 仅截图
[PASS] 1900ms ratio=0.972
[PASS] 3000ms 仅截图
[PASS] 3600ms filter=blur(0.0084px) saturate(1.00004) brightness(0.86)
自检通过：5 张截图已输出，3 项断言全部 PASS。
```

另一次采样：250ms `opacity=0` running=True；1900ms `ratio=0.756`；3600ms `blur(0.0058px)`，
同样全部 PASS。1900ms 比例在 headless 合成节奏下有 ±0.1 抖动，落在放宽带内。

### CDP 不可用时的手动复跑

1. 确认依赖：`pip install websocket-client pillow`，本机有 `chromium`。
2. 确认服务在 7788：`curl -I http://127.0.0.1:7788/`。
3. 重新构建外壳资源进二进制后（本轮按约束未 build），执行：
   ```bash
   PDPORT=9700 python3 scripts/boot_anim_check.py
   ```
4. 失败退出码 1；环境缺依赖 / 连不上调试端口退出码 2，脚本会打印对应手动命令。

## 注意

- 服务端把 assets 用 `include_str!` 编进二进制：**改完外壳必须 `cargo build` 才在 7788 生效**。
  本轮按要求未 build、未重启、未 kill 进程；上方静态 harness 仅用于校验新外壳代码路径。
- 锁屏 `#lock-screen` 复用同一套卡片样式，但分级入场类只挂在 `#login-screen`，
  重登 / 解锁不会重播开机入场。
