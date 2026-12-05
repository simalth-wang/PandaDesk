# M2 进展与剩余项（2026-12-02）

## 已完成

- 标题栏与交通灯不再重叠：标题可用宽度扣除 150px，窄窗口不画标题，右侧装饰点移除
- 原生 GTK 程序验证：`mousepad` 以 `pandadesk` 用户运行，窗口被正常跟踪、串流、合成
  （关闭 GTK CSD，避免出现“双标题栏”）
- 窗口贴顶时服务端自动下移，标题栏不会被裁掉
- 终端 256 色 + macOS 风格调色板，提示符分色（用户绿、主机橙、目录蓝）
- 系统设置面板（DOM）：关于本机（真实 OS/内核/主机/用户/显示/运行时长）、时间与地区（真实换时区）、网络、外观
- `GET /api/system`、`POST /api/timezone`；时区改动写 `/tmp/pandadesk-timezone` 并尝试 `timedatectl`

## 关于“全用 Vulkan”

浏览器里没有 Vulkan API：Web 端只能用 WebGL2 / WebGPU，二者都是本机 GPU 渲染，
现有 Canvas 已经是 GPU 合成（不是 CPU 画）。真正的 Vulkan 需要**原生客户端**：
用 `wgpu` 写桌面客户端（后端可选 Vulkan / Metal / D3D12），复用同一 WebSocket 协议。
服务端仍然无 GPU，只负责截屏与 CPU 编码。

## App Store 设计（下一步）

1. 数据源：`AppStream` 元数据（`/usr/share/metainfo`、`appstreamcli`）+ `apt-cache`
2. 安装/卸载/更新：`apt-get install -y`、`apt-get remove`、`apt-get upgrade`，用 `pkexec`/sudo 提权
3. 软件源：解析 `/etc/apt/sources.list` 与 `sources.list.d`，内置
   Ubuntu 官方、Debian 官方、清华 TUNA、中科大 USTC、阿里云、华为云，支持自定义 URL
4. 测速：对每个源的 `Release` 文件做 3 次 HTTP TTFB 采样，显示 ms 与排名
5. 安装完成后：`dpkg -L` 找 `.desktop`，抽取 `Icon=`，生成 Dock/Launchpad 条目
6. 更新检查：`apt-get -s upgrade` 解析可升级包，商店里显示“更新”角标

## Dock 图标

现有图标来自 macos-web 的 128px 素材，缩放后偏糊。计划：
- 统一 512px 源图，按 Big Sur squircle 网格重绘（圆角 22.37%、渐变、内阴影）
- Finder 双色脸、Launchpad 九宫格、Safari 罗盘、Terminal `>_`、App Store 蓝色 A、设置齿轮
- 悬停放大 + 邻域联动 + 倒影，运行点改为小圆点

## 缩放动画

窗口最小化 genie 需要拿到窗口纹理做网格变形：在客户端用 WebGL 顶点着色器，
按时间把纹理从窗口矩形插值到 Dock 图标位置，220ms `cubic-bezier(.4,0,.2,1)`；
还原时反向。DOM 壳与纹理同步做 `transform` 缩放。
