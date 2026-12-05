//! PandaDesk —— 由 Datatype Team 维护的远程桌面工作台。
//!
//! 无参数时打印版本横幅；`serve` 子命令启动会话服务与 Web 客户端；
//! `init` 走首次安装向导，`doctor` 做环境与配置自检。

use std::process::ExitCode;

/// 程序名（与 Cargo 包名保持一致）。
const NAME: &str = env!("CARGO_PKG_NAME");
/// 版本号，构建时从 Cargo.toml 注入。
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 简介，构建时从 Cargo.toml 注入。
const ABOUT: &str = env!("CARGO_PKG_DESCRIPTION");
/// 项目主页。
const HOMEPAGE: &str = env!("CARGO_PKG_HOMEPAGE");
/// 默认监听地址（仅作为默认值与帮助文本使用）。
const DEFAULT_ADDR: &str = "127.0.0.1:7788";

fn banner() -> String {
    format!("{NAME} v{VERSION}\n{ABOUT}\nDatatype Team · {HOMEPAGE}")
}

fn help() -> String {
    let banner = banner();
    format!(
        "{banner}\n\n用法:\n  {NAME} serve [ADDR]   启动会话服务，默认 {DEFAULT_ADDR}\n  {NAME} init [选项]    首次安装向导（生成配置与管理员账号）\n  {NAME} doctor         环境与配置自检\n  {NAME} --version      显示版本号\n  {NAME} --help         显示本帮助\n\ninit 选项:\n  -y, --yes             全部使用默认值（密码取 PANDADESK_PASSWORD 或 --password，否则随机生成一次）\n      --no-tty          非交互：全部从环境变量读取\n      --force           覆盖已存在的配置文件\n      --password <PW>   指定管理员密码（配合 --yes / --no-tty 使用）\n"
    )
}

/// 解析配置中的运行用户；空串跟随当前进程用户。
fn effective_user(cfg: &pandadesk_server::Config) -> String {
    if cfg.session.user.trim().is_empty() {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_else(|_| "user".into())
    } else {
        cfg.session.user.trim().to_string()
    }
}

fn which(bin: &str) -> Option<String> {
    let out = std::process::Command::new("which")
        .arg(bin)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

/// 会话启动前的环境兜底：按配置用户准备目录与 shell 配置；不创建系统用户、
/// 不设默认密码、不授予免密权限。依赖安装仅在缺失且显式开启开关时执行。
fn bootstrap(cfg: &pandadesk_server::Config) {
    let user = effective_user(cfg);

    // 运行用户不存在时只提示，不自动建号。
    let exists = std::process::Command::new("id")
        .args(["-u", &user])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !exists {
        eprintln!("提示: 用户 {user} 不存在，请先用 useradd 创建，或修改配置 session.user。");
    }

    // 桌面目录与 bashrc 按配置用户家目录拼接；PS1 用主机名，不写死账号。
    let home = cfg.user_home();
    let bashrc = [
        "export TERM=xterm-256color",
        "export COLORTERM=truecolor",
        "export LANG=C.UTF-8",
        "export PATH=/opt/nodejs/22/bin:/home/user/.npm-global/bin:$PATH",
        "PS1='\\[\\e[1;32m\\]\\u@\\h\\[\\e[0m\\] \\[\\e[1;34m\\]\\W\\[\\e[0m\\] \\$ '",
        "PROMPT_COMMAND='printf \"\\033]0;Terminal\\a\"'",
        "alias ls='ls --color=auto'",
        "",
    ]
    .join("\n");
    let tmp = std::env::temp_dir().join("pandadesk-bashrc");
    let _ = std::fs::write(&tmp, bashrc);
    let _ = std::process::Command::new("sudo")
        .args([
            "-n",
            "bash",
            "-c",
            &format!(
                "mkdir -p {home}/Desktop {home}/Documents {home}/Downloads; cp {tmp} {home}/.bashrc; chown {user}:{user} {home}/Desktop {home}/Documents {home}/Downloads {home}/.bashrc 2>/dev/null || true",
                home = home.display(),
                tmp = tmp.display(),
                user = user,
            ),
        ])
        .status();

    // 依赖安装：仅在 xterm / Xvfb 缺失且 PANDADESK_AUTO_INSTALL=1 时执行 apt-get，
    // 避免每次启动抢 dpkg 锁。
    let missing = which("xterm").is_none() || which("Xvfb").is_none();
    if missing {
        if std::env::var("PANDADESK_AUTO_INSTALL").as_deref() == Ok("1") {
            let _ = std::process::Command::new("sudo")
                .args(["-n", "apt-get", "update", "-qq"])
                .status();
            let _ = std::process::Command::new("sudo")
                .args([
                    "-n",
                    "apt-get",
                    "install",
                    "-y",
                    "-qq",
                    "xterm",
                    "x11-apps",
                    "mousepad",
                    "fonts-dejavu-core",
                    "fonts-jetbrains-mono",
                    "xclip",
                ])
                .status();
        } else {
            eprintln!("提示: xterm / Xvfb 缺失；设置 PANDADESK_AUTO_INSTALL=1 后启动可自动 apt-get 安装。");
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None | Some("run" | "start") => {
            println!("{}", banner());
            println!("\n用 `{NAME} serve` 启动会话服务。");
            ExitCode::SUCCESS
        }
        Some("serve") => {
            // 未初始化（setup 模式）不跑 bootstrap，避免抢 dpkg 锁。
            let cfg = pandadesk_server::Config::load_effective();
            if cfg.initialized {
                bootstrap(&cfg);
            }
            let addr = args.next();
            match serve(addr.as_deref()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("启动失败: {err:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("init") => {
            let mut opts = pandadesk_server::InitOptions {
                yes: false,
                no_tty: false,
                force: false,
                password: String::new(),
            };
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--yes" | "-y" => opts.yes = true,
                    "--no-tty" => opts.no_tty = true,
                    "--force" => opts.force = true,
                    "--password" => {
                        opts.password = args.next().unwrap_or_default();
                    }
                    other if other.starts_with("--password=") => {
                        opts.password = other
                            .split_once('=')
                            .map(|(_, v)| v.to_string())
                            .unwrap_or_default();
                    }
                    other => {
                        eprintln!("未知参数: {other}\n");
                        eprint!("{}", help());
                        return ExitCode::FAILURE;
                    }
                }
            }
            match pandadesk_server::init(opts) {
                Ok(code) => ExitCode::from(code as u8),
                Err(err) => {
                    eprintln!("安装向导失败: {err:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("doctor") => match pandadesk_server::doctor() {
            Ok(code) => ExitCode::from(code as u8),
            Err(err) => {
                eprintln!("自检失败: {err:#}");
                ExitCode::FAILURE
            }
        },
        Some("-V" | "--version") => {
            println!("{NAME} {VERSION}");
            ExitCode::SUCCESS
        }
        Some("-h" | "--help") => {
            print!("{}", help());
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("未知参数: {other}\n");
            eprint!("{}", help());
            ExitCode::FAILURE
        }
    }
}

fn serve(addr: Option<&str>) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(pandadesk_server::serve(addr.map(|v| v.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_carries_identity() {
        let text = banner();
        assert!(text.contains(VERSION));
        assert!(text.contains("Datatype Team"));
        assert!(text.contains(HOMEPAGE));
    }

    #[test]
    fn help_lists_serve() {
        assert!(help().contains("serve"));
    }

    #[test]
    fn help_lists_init_and_doctor() {
        let text = help();
        assert!(text.contains("init"));
        assert!(text.contains("doctor"));
    }
}
