# VS Code 真机安装与检测报告

> 目标：在容器内以 pandadesk 用户、Xvfb `:102` 真机拉起 VS Code，产出可复用启动脚本与检测记录。
> 未重启 PandaDesk 服务、未 kill Xvfb、未执行 `cargo build`、未修改 `crates/` 与 `assets/` 下任何文件。

## 1. 安装落点

| 项 | 值 |
| --- | --- |
| 下载地址 | `https://code.visualstudio.com/sha/download?build=stable&os=linux-x64` |
| 安装包 | `/tmp/vscode.tar.gz`（gzip，约 385M） |
| 解压目录 | `/opt/vscode`（二进制 `/opt/vscode/code`） |
| 版本号 | `1.149.0` |
| Commit | `fd90a6deb021003d28f232fd2199a70348aa3d28` |
| 架构 | `linux-x64` |
| 命令软链 | `/usr/local/bin/code -> /opt/vscode/code` |
| 图标 | `/opt/vscode/resources/app/resources/linux/code.png` |

> 版本来源说明：本容器无 dbus、无可用 X 环境时 `code --version` 会进入 Electron 常驻流程而不向 stdout 输出版本行；上表版本与 commit 读取自包内元数据 `resources/app/package.json`（`version`）与 `resources/app/product.json`（`commit`）。

## 2. 权限与归属

- `chmod -R a+rX /opt/vscode`
- `chown -R pandadesk:pandadesk /opt/vscode`
- 二进制 `/opt/vscode/code` 可执行（755），pandadesk 可直接运行。

## 3. 桌面入口

### 3.1 应用菜单 desktop 文件
`/home/pandadesk/.local/share/applications/code.desktop`

```ini
[Desktop Entry]
Name=Visual Studio Code
Comment=Code Editing. Redefined.
GenericName=Text Editor
Exec=/opt/vscode/code --no-sandbox --disable-gpu --disable-dev-shm-usage --user-data-dir=/home/pandadesk/.vscode-pd
Icon=/opt/vscode/resources/app/resources/linux/code.png
Type=Application
Terminal=false
Categories=Development;IDE;TextEditor;
StartupWMClass=Code
```

### 3.2 桌面快捷方式副本
`/home/pandadesk/Desktop/code.desktop`（内容与上面一致）。

## 4. 可复用启动脚本

路径：`scripts/launch_vscode.sh`

行为：
- 以 `pandadesk` 身份、`DISPLAY=:102` 启动；
- 参数：`--no-sandbox --disable-gpu --disable-dev-shm-usage --user-data-dir=/home/pandadesk/.vscode-pd --window-size=1600,900 --force-device-scale-factor=1`；
- 启动后解析真实 VS Code 主进程 pid，写入 `/tmp/vscode.pid`；
- 日志落在 `/tmp/vscode-launch.log`。

手动启动等价命令：

```bash
sudo -n -u pandadesk env DISPLAY=:102 HOME=/home/pandadesk \
    /opt/vscode/code \
    --no-sandbox --disable-gpu --disable-dev-shm-usage \
    --user-data-dir=/home/pandadesk/.vscode-pd \
    --window-size=1600,900 \
    --force-device-scale-factor=1
```

## 5. 实测验证结果（2026-12-04，DISPLAY=:102）

### 5.1 进程

- 启动 pid（主进程）：`13332`，已写入 `/tmp/vscode.pid`。
- 外层 sudo 启动器 pid：`13327`。
- 进程所属用户：`pandadesk`。

`pgrep -f /opt/vscode` 命中进程树（13 条，含渲染/zygote/gpu/utility 子进程；长参数已截断）：

```text
13327 sudo -n -u pandadesk env DISPLAY=:102 HOME=/home/pandadesk /opt/vscode/code --no-sandbox --disable-gpu --disable-dev-shm-usage --user-data-dir=/home/pandadesk/.vscode-pd --window-size=1600,900 --force-device-scale-factor=1
13332 /opt/vscode/code --no-sandbox --disable-gpu --disable-dev-shm-usage --user-data-dir=/home/pandadesk/.vscode-pd --window-size=1600,900 --force-device-scale-factor=1
13334 /opt/vscode/code --type=zygote --no-zygote-sandbox --no-sandbox --force-device-scale-factor=1
13335 /opt/vscode/code --type=zygote --no-sandbox --force-device-scale-factor=1
13366 /opt/vscode/code --type=gpu-process --disable-gpu-sandbox --no-sandbox --disable-dev-shm-usage --ozone-platform=x11
13369 /opt/vscode/code --type=utility --utility-sub-type=network.mojom.NetworkService --lang=en-US --service-sandbox-type=none --no-sandbox --disable-dev-shm-usage
13398 /opt/vscode/code --type=renderer
13450 /opt/vscode/code --type=utility --utility-sub-type=node.mojom.NodeService --lang=en-US --service-sandbox-type=none --no-sandbox --disable-dev-shm-usage
13469 /opt/vscode/code --type=utility --utility-sub-type=node.mojom.NodeService --lang=en-US --service-sandbox-type=none --no-sandbox --disable-dev-shm-usage
13470 /opt/vscode/code --type=utility --utility-sub-type=node.mojom.NodeService --lang=en-US --service-sandbox-type=none --no-sandbox --disable-dev-shm-usage
13505 /opt/vscode/code --type=utility --utility-sub-type=node.mojom.NodeService --lang=en-US --service-sandbox-type=none --no-sandbox --disable-dev-shm-usage --dns-result-order=ipv4first --experimental-network-inspection --inspect-port=0
13612 /opt/vscode/resources/app/node_modules.asar.unpacked/@microsoft/copilot-sdk-linux-x64/prebuilds/linux-x64/copilot-runtime --headless --no-auto-update --log-level info --stdio --no-auto-login
```

### 5.2 X11 窗口

`DISPLAY=:102 xwininfo -root -tree` 输出（节选）：

```text
0x1600003 "Welcome - Visual Studio Code": ("code" "code")  1200x800+360+140  +360+140
0x1800001 "code": ("code" "Code")  10x10+10+10  +10+10
```

主窗口 `0x1600003`，标题 `Welcome - Visual Studio Code`。

### 5.3 WM_CLASS 原文

主窗口 `xprop -id 0x1600003 WM_CLASS WM_NAME`：

```text
WM_CLASS(STRING) = "code", "code"
WM_NAME(UTF8_STRING) = "Welcome - Visual Studio Code"
```

附属 10×10 窗口 `xprop -id 0x1800001 WM_CLASS WM_NAME`：

```text
WM_CLASS(STRING) = "code", "Code"
WM_NAME(STRING) = "code"
```

> 结论：主窗口 WM_CLASS 实例名/类名均为小写 `code`；另一个隐藏附属窗口类名首字母大写 `Code`。

## 6. 复核命令

```bash
# 进程是否存在
pgrep -af /opt/vscode

# 窗口列表
DISPLAY=:102 xwininfo -root -tree | grep -i code

# WM_CLASS
DISPLAY=:102 xprop -id 0x1600003 WM_CLASS
```

## 7. 交付清单

- 脚本：`scripts/launch_vscode.sh`
- 检测报告：`docs/vscode-install.md`（本文件）
- 运行期 pid 文件：`/tmp/vscode.pid`
- 运行期日志：`/tmp/vscode-launch.log`
