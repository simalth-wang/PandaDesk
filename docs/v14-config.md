# v14 配置化与首次安装

日期：2026-12-05　　目标：去掉全部写死值，开源可直接部署

## 1. 配置模型

优先级：**环境变量 > `/etc/pandadesk/config.toml` > `~/.pandadesk/config.toml`**；`PANDADESK_CONFIG` 可指定任意路径（测试/容器用）。

```toml
[server]
host = "127.0.0.1"     # 只监听本机，公网交给反向代理
port = 7788
public_url = ""        # 可选：pandadesk.example.com
tls_cert = ""          # 为空表示不启用 TLS
tls_key = ""

[session]
display = ":102"
width = 1920
height = 1080
user = ""              # 空 = 跟随进程用户
apps = true            # 是否拉起演示应用

[auth]
username = ""
password_hash = ""     # argon2id PHC 串，绝不明文

[app]
theme = "light"
wallpaper = "assets/wallpaper.jpg"
```

- 实现：`crates/pandadesk-server/src/config.rs`（`Config::load_effective()` / `save()` / `public_view()` / 全局 `config::config()` 快照）。
- 原子写：`.toml.tmp` → rename，权限 `0600`。
- 环境变量：`PANDADESK_HOST/PORT/PUBLIC_URL/TLS_CERT/TLS_KEY/DISPLAY/WIDTH/HEIGHT/USER/APPS/USERNAME/THEME/WALLPAPER/CONFIG`。
- 迁移：只设了旧 `PANDADESK_PASSWORD` 而没有配置时，首次启动自动转成 argon2 并写盘，日志打印「已从环境变量 PANDADESK_PASSWORD 迁移出配置文件」。
- 旧的 `/home/pandadesk` 硬编码全部改为 `config::user_home()`；`fs` / `downloads` / `persist` / `session` 同步改造。

## 2. 鉴权

`auth.rs` 重写：用户名与 `password_hash` 全部来自 `[auth]`；`argon2id`（`Argon2::default()`，m=19456,t=2,p=1）校验；`password_hash` 为空时**拒绝一切登录**（不会出现空密码放行）。token 机制不变（32 位十六进制、7 天、落盘 `tokens.json`）。

前端不再有写死的账号：登录卡片、系统设置、App Store 侧栏的用户名均由 `GET /api/config/public` 填充（`[data-pd-user]` / `[data-pd-initials]`）。

## 3. 首次安装

### CLI

- `pandadesk init`：逐项提问、回车取默认、密码两次确认不回显（`stty -echo`）、`--yes` 全默认、`--no-tty` 全读环境变量、`--force` 覆盖、`--password=<PW>` 指定密码；无密码来源时生成 16 位随机密码并只打印一次。
- `pandadesk doctor`：✅/⚠️/❌ 清单（配置/权限/hash/用户名、Xvfb、xterm、openssl、chromium、xclip、node、端口占用、证书有效期、运行用户、家目录、显示号、状态目录），有 ❌ 退出 1。

### 网页

未初始化时 `pandadesk serve` **不启动 X 会话**，只起安装向导：

- `GET /` → `setup.html` 三步卡片（管理员账号 → 网络与 TLS → 外观），完成态轮询 `/health` 直到桌面模式接管；
- API：`GET /api/setup/state`、`POST /api/setup/complete`、`POST /api/setup/selfsigned`；
- 写入成功即 `initialized = true`，随后本进程优雅关闭监听、以桌面模式重新绑定同一端口；
- 已初始化后：`/setup` → 403，三个写接口 → 403（`closed_router`）。

## 4. 验收证据（docs/shots/）

| 文件 | 内容 |
| --- | --- |
| `v14-01/02` | 第 1 步：空表单 + 真实键入（下一步由禁用转可用） |
| `v14-03/04` | 第 2 步：只读地址/端口、公网域名、TLS 三选一、自签名证书（真实 openssl，证书路径回填） |
| `v14-05` | 第 3 步：壁纸 / 明暗 / 分辨率（深色态） |
| `v14-06` | 完成态：正在启动桌面会话 |
| `v14-07` | 安装完成后进入登录页（用户名来自配置） |
| `v14-08` | 登录成功进桌面（分辨率 2560×1440 来自向导选择） |
| `v14-09` | `init --yes` 真实终端输出 + 配置内容（`password_hash` 为 argon2） |
| `v14-10` | `doctor` 真实输出（14 ✅ / 2 ⚠️ / 0 ❌） |
| `v14-11` | 硬编码复查（无 Simalth / chpasswd / sudoers；:102、7788 只在默认值里） |
| `v14-12` | 登录后的桌面：`[data-pd-user]` 全部填充为配置里的用户名 |

## 5. 本轮修掉的启动缺陷

- `bootstrap()` 每次启动都跑 `apt-get`，会抢 dpkg 锁把启动卡死 → 改为仅在 `xterm`/`Xvfb` 缺失且 `PANDADESK_AUTO_INSTALL=1` 时才装。
- `bootstrap()` 对 `$HOME` 做 `chown -R`，家目录大时启动挂死 → 只 chown 桌面/文稿/下载与 `.bashrc`。
- 不再创建系统账号、不再写默认密码与 sudoers。

## 6. 未做 / 下轮

- TLS 只写进配置与自签名证书生成；**serve 本身仍是 HTTP**，证书交给反向代理（Nginx/Caddy）终结，这一点在向导第 2 步已用文案说明。
- 安装向导没有做「导入现有配置」入口（CLI 支持 `--force` 覆盖）。
