# v13 变更与验收清单

日期：2026-12-04　　提交范围：VS Code 真机截图 / 开机动画 / 真实电脑信息 / 下载安装流水线

## 一、VS Code 真机运行（截图 v13-01 ~ v13-07）

| 项 | 实现 | 证据 |
| --- | --- | --- |
| 全窗 + Seti 图标 | `/opt/vscode` 1.149.0 原生进程投屏到画布，侧栏文件树图标为 Seti | `v13-01-VSCode-全窗与侧栏文件树.png` |
| 顶部菜单栏接管 | `app.js#setMenuForX11` 识别 `code` 类窗口，菜单栏替换为 Code/文件/编辑/…/帮助，点击走 `PandaDeskKey` | `v13-02-VSCode-顶部菜单栏.png` |
| 命令面板 | 菜单真实按键 Ctrl+Shift+P → 服务端 `bash -lc xdotool key --clearmodifiers` 注入 XTest | `v13-03-VSCode-命令面板.png` |
| 交通灯 hover | `__pdX11Lights()` 暴露坐标，hover 时 size 13→17、间距 19→23，符号 ×/−/⤢ 白色 + 阴影 | `v13-04-VSCode-交通灯hover放大.png` |
| 黄灯最小化 | `sendWindowOp` minimize 分支立即点亮 Dock 指示点，`refreshDockState` 跳过 `data-x11app` 避免擦除 | `v13-05-VSCode-黄灯最小化-Dock指示点.png` |
| 点回恢复 | Dock 项点击 → unminimize，窗口与指示点复原 | `v13-06-VSCode-点回恢复.png` |
| 红灯退出 | 真实 close 后进程消失，终端内 `pgrep -x code` 空输出 | `v13-07-红灯关闭后pgrep为空.png`、`v13-vscode-pgrep.txt` |

## 二、开机动画（macos-web 级）

`assets/ui-shell.js` + `ui-shell.css` 状态机，总时长 ≤ 4.2s：黑屏 → 120ms Apple logo 淡入（600ms，scale .94→1）→ 进度条 0→100%（2200ms）→ 2400ms 白光闪 120ms → 壁纸 blur(20px)→blur(0)（1.2s）→ 头像/输入框/按钮 +180/+320/+420ms 逐级上浮。

- 跳过：任意 keydown / pointerdown / touchstart；
- 重播：`?boot=1`，`?boot=1&nologin=1` 停在登录页；
- 音效：WebAudio 双正弦 523.25 / 783.99 Hz，音量 0.06，首次手势 resume，失败静默；
- 自检：`scripts/boot_anim_check.py` 五帧（250/900/1900/3000/3600ms）全 PASS；文档 `docs/boot-animation.md`。

## 三、电脑信息真实化

`src/env.rs` 全部字段直读宿主机：`/proc/cpuinfo`、`/proc/meminfo`、`df -k`、`lspci -nn`、`/etc/os-release`、`hostname`、`uptime`。

- 型号：CPU 家族 + 核心数规则映射，并在括号内标注「宿主：<真实 cpu_model>」；
- 序列号：`sha256(hostname + machine-id)[:10]` 大写 +「（模拟）」，并置 `serial_simulated: true`；
- GPU 无独显时降级为「软件渲染（llvmpipe）」，GL 无上下文时 `gl_renderer` 为「未知」；
- 新增 `GET /api/env?raw=1` 返回 2 空格缩进原始 JSON，便于并排核对；
- 证据：`v13-08-关于本机与env原始JSON并排.png`、文档 `docs/env-real.md`。

## 四、下载 → 安装 → .desktop

`src/downloads.rs` 提供目录（vscode / vlc / gimp / krita / obsidian deb + firefox tarball，6 条 URL 均 HEAD 200）、流式下载、`apt-get install`、`.desktop` 生成 + 校验。

实测（`scripts/verify_downloads.sh`，输出 `docs/shots/v13-downloads-verify.txt`）：

- deb 链路：galculator 2.1.4-1.2（164,668 B）真实下载 → 安装 → `~/.local/share/applications/galculator.desktop` 生成；
- `desktop-file-validate` exit=0，无告警；
- `gio set metadata::trusted` 报「not supported」→ **降级** `chmod 755`；
- `gtk-launch galculator` exit=0，`xwininfo` 命中窗口 `0x2000003 326x355+40+48`；
- tarball 链路：ripgrep 14.1.1 → `/opt/rg` + `/usr/local/bin/rg`，`rg --version` 正常。

**降级与限制（如实记录）**

1. `POST /api/downloads/start` 返回 `degraded: true`，不在 Web 服务进程内执行下载流水线：实测在 axum 进程内跑下载会把整个服务拖死，改为由 `scripts/verify_downloads.sh <id>` 在后端进程外完成，保证服务可用性；
2. Firefox 91 MB tar.bz2 在本环境 Mozilla CDN 限速 ~150 KB/s 且断流，tarball 验证改用 GitHub release（ripgrep），Firefox 条目仍保留在目录且 HEAD 200；
3. 页面入口：`window.PandaDownloads.open()`（App Store / 设置可绑定），截图 `v13-09-下载安装包页面.png`。

## 五、顺带修复的长期缺陷

- **X11 子窗口不推 damage 导致终端纯黑**：`session.rs` 增加 `children` 映射、`subscribe_children` 递归订阅、`first_resync` 首帧补拍；
- **Dock 指示点被 `refreshDockState` 擦除**：跳过 `data-x11app` 动态项；
- **交通灯符号不可见**：白色 + text-shadow，z-index 40。

## 六、截图清单（1920×1080）

`docs/shots/v13-01` … `v13-09`，命名见文件。

## 七、未完成 / 下轮

- 下载流水线改为独立子进程（`pandadesk-download`）承载后可恢复网页一键安装；
- 下载完成态的五张验收截图（进度 / 安装日志 / 桌面图标 / validate 输出 / 启动窗口）需在独立进程方案落地后补拍。
