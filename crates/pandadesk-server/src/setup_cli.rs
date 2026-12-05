//! 命令行首次安装向导与自检（`pandadesk init` / `pandadesk doctor`）。
//!
//! 本模块只读写配置与调用既有公共 API，不触碰会话、鉴权内部实现。

use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::Command;

use rand_core::{OsRng, RngCore};

use crate::auth::hash_password;
use crate::config::{self, Config};
use crate::setup_api::generate_selfsigned;

/// `pandadesk init` 的选项；`password` 仅配合 `--yes` / `--no-tty` 使用。
pub struct InitOptions {
    pub yes: bool,
    pub no_tty: bool,
    pub force: bool,
    pub password: String,
}

/// 自检结果标记。
enum Mark {
    Good,
    Warn,
    Bad,
}

impl Mark {
    fn emoji(&self) -> &str {
        match self {
            Mark::Good => "✅",
            Mark::Warn => "⚠️",
            Mark::Bad => "❌",
        }
    }
}

struct Check {
    mark: Mark,
    label: String,
    detail: String,
}

// ---------------------------------------------------------------------------
// init：首次安装向导
// ---------------------------------------------------------------------------

pub fn init(opts: InitOptions) -> anyhow::Result<i32> {
    let path = Config::path();
    let exists = path.exists();
    let interactive = !opts.no_tty && io::stdin().is_terminal();

    // 已有配置且未显式 --force：交互时询问覆盖，非 TTY 直接退出。
    if exists && !opts.force {
        if interactive {
            print!("配置已存在: {}。是否覆盖? [y/N]: ", path.display());
            io::stdout().flush()?;
            let mut ans = String::new();
            io::stdin().read_line(&mut ans)?;
            if !ans.trim().eq_ignore_ascii_case("y") {
                println!("已取消，未修改现有配置。");
                return Ok(1);
            }
        } else {
            eprintln!("配置已存在: {}（如需覆盖请加 --force）", path.display());
            return Ok(1);
        }
    }

    let mut cfg = Config::default();
    cfg.session.user = std::env::var("PANDADESK_USER").unwrap_or_default();

    // 密码来源：命令行参数 > 环境变量；`--yes` 下两者都缺则随机生成一次。
    let env_password = std::env::var("PANDADESK_PASSWORD").ok().filter(|v| !v.is_empty());
    let supplied = if !opts.password.is_empty() {
        Some(opts.password.clone())
    } else {
        env_password
    };

    let mut generated_random = false;
    let password: String;

    if opts.yes {
        // 全部默认值；管理员用户名取当前系统用户；密码来自参数/环境，否则随机生成并只打印一次。
        cfg.auth.username = config::current_user();
        match supplied {
            Some(p) => password = p,
            None => {
                password = random_password(16);
                generated_random = true;
            }
        }
    } else if opts.no_tty {
        // 非交互：全部从环境变量读，缺省用默认值；密码必须有来源。
        match supplied {
            Some(p) => password = p,
            None => {
                eprintln!("未提供密码：请设置 PANDADESK_PASSWORD 或传入 --password。");
                return Ok(1);
            }
        }
        apply_env_config(&mut cfg);
    } else {
        // 交互式逐项提问。
        match prompt_config(&mut cfg)? {
            Some(p) => password = p,
            None => return Ok(1),
        }
    }

    // 基础校验。
    if cfg.auth.username.trim().is_empty() {
        eprintln!("校验失败：管理员用户名不能为空。");
        return Ok(1);
    }
    if password.len() < 8 {
        eprintln!("校验失败：密码至少 8 位（当前 {} 位）。", password.len());
        return Ok(1);
    }

    // 交互路径下是否选了自签名证书，用于结束汇报提示。
    let self_signed = if !interactive || opts.yes || opts.no_tty {
        false
    } else {
        Path::new(&cfg.server.tls_key)
            .file_name()
            .map(|n| n.to_string_lossy().starts_with("pandadesk"))
            .unwrap_or(false)
    };

    let hash = match hash_password(&password) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("密码哈希失败: {e}");
            return Ok(1);
        }
    };
    cfg.auth.password_hash = hash.clone();

    let saved = match cfg.save() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("写入配置失败: {e:#}");
            return Ok(1);
        }
    };

    // 结束汇报：路径 → 哈希前缀 → 启动命令 → 下一步建议 → 证书提示。
    println!("\n安装完成");
    println!("配置文件: {}", saved.display());
    let prefix: String = hash.chars().take(24).collect();
    println!("密码哈希: {prefix}…（argon2id，配置文件内不保存明文）");
    if generated_random {
        println!("⚠ 本次随机生成的密码: {password}（请立即保存，关闭后不再显示）");
    }
    println!("启动命令: pandadesk serve");
    println!("下一步建议: pandadesk doctor");
    if self_signed {
        println!("提示: 自签名证书需在浏览器中手动信任后方可访问 HTTPS。");
    }
    Ok(0)
}

/// 非交互模式：从环境变量填充配置，缺省走默认值。
fn apply_env_config(cfg: &mut Config) {
    cfg.server.host = env_or("PANDADESK_HOST", "127.0.0.1");
    cfg.server.port = env_port("PANDADESK_PORT", 7788);
    cfg.server.public_url = std::env::var("PANDADESK_PUBLIC_URL").unwrap_or_default();
    cfg.server.tls_cert = std::env::var("PANDADESK_TLS_CERT").unwrap_or_default();
    cfg.server.tls_key = std::env::var("PANDADESK_TLS_KEY").unwrap_or_default();
    cfg.auth.username = env_or("PANDADESK_USERNAME", &config::current_user());
    cfg.session.width = env_port("PANDADESK_WIDTH", 1920);
    cfg.session.height = env_port("PANDADESK_HEIGHT", 1080);
    cfg.session.display = env_or("PANDADESK_DISPLAY", ":102");
    if let Ok(v) = std::env::var("PANDADESK_APPS") {
        cfg.session.apps = v != "0" && !v.eq_ignore_ascii_case("false");
    }
}

/// 交互式提问；返回明文密码，用户取消返回 `None`。
fn prompt_config(cfg: &mut Config) -> anyhow::Result<Option<String>> {
    // 1. 监听地址与端口。
    println!("默认只允许本机访问；公网请用反向代理转发到本机。");
    cfg.server.host = read_line("监听地址", "127.0.0.1")?;
    let port = read_line("监听端口", "7788")?;
    cfg.server.port = port.parse().unwrap_or(7788);

    // 2. 公网域名（可空）。
    cfg.server.public_url = read_line("公网域名（可空，用于生成链接）", "")?;

    // 3. 证书三选一，默认不启用 TLS。
    println!("\nTLS 证书:");
    println!("  1) 使用已有证书（接下来询问证书 / 私钥路径）");
    println!("  2) 生成自签名证书");
    println!("  3) 不启用 TLS（由反向代理处理）");
    let tls_choice = read_line("请选择", "3")?;
    match tls_choice.as_str() {
        "1" => {
            cfg.server.tls_cert = read_line("证书文件路径", "")?;
            cfg.server.tls_key = read_line("私钥文件路径", "")?;
        }
        "2" => match generate_selfsigned(cfg) {
            Ok((cert, key)) => {
                cfg.server.tls_cert = cert;
                cfg.server.tls_key = key;
            }
            Err(e) => {
                eprintln!("自签名证书生成失败: {e}");
                return Ok(None);
            }
        },
        _ => {
            cfg.server.tls_cert.clear();
            cfg.server.tls_key.clear();
        }
    }

    // 4. 管理员用户名（非空必填）。
    let username = loop {
        let u = read_line("管理员用户名", &config::current_user())?;
        if u.trim().is_empty() {
            println!("用户名不能为空，请重新输入。");
            continue;
        }
        break u;
    };
    cfg.auth.username = username;

    // 5. 密码：最少 8 位，两次输入，不回显；最多 3 次确认机会。
    let mut attempts = 0;
    let password = loop {
        let p1 = read_password_tty("管理员密码（至少 8 位）")?;
        if p1.len() < 8 {
            println!("密码至少 8 位，请重新输入。");
            attempts += 1;
            if attempts >= 3 {
                return Ok(None);
            }
            continue;
        }
        let p2 = read_password_tty("再次输入密码确认")?;
        if p1 != p2 {
            println!("两次输入不一致，请重新输入。");
            attempts += 1;
            if attempts >= 3 {
                return Ok(None);
            }
            continue;
        }
        break p1;
    };

    // 6. 会话分辨率。
    println!("\n分辨率可选: 1) 1600x900  2) 1920x1080  3) 2560x1440  4) 1280x720");
    let res = read_line("选择分辨率", "2")?;
    let (w, h) = match res.as_str() {
        "1" => (1600, 900),
        "3" => (2560, 1440),
        "4" => (1280, 720),
        _ => (1920, 1080),
    };
    cfg.session.width = w;
    cfg.session.height = h;

    // 7. 显示号。
    cfg.session.display = read_line("显示号", ":102")?;

    // 8. 是否自动启动演示应用。
    let apps = read_line("是否自动启动演示应用", "Y")?;
    cfg.session.apps = !apps.trim().eq_ignore_ascii_case("n");

    Ok(Some(password))
}

// ---------------------------------------------------------------------------
// doctor：环境与配置自检
// ---------------------------------------------------------------------------

pub fn doctor() -> anyhow::Result<i32> {
    let cfg = Config::load_effective();
    let mut checks: Vec<Check> = Vec::new();

    // —— 配置文件 ——
    let path = Config::path();
    if !path.exists() {
        checks.push(Check {
            mark: Mark::Bad,
            label: "配置文件".into(),
            detail: format!("未找到 {}，请先运行 `pandadesk init`", path.display()),
        });
    } else {
        checks.push(Check {
            mark: Mark::Good,
            label: "配置文件".into(),
            detail: format!("存在: {}", path.display()),
        });
        match Config::load_from(&path) {
            None => checks.push(Check {
                mark: Mark::Bad,
                label: "配置解析".into(),
                detail: "TOML 解析失败".into(),
            }),
            Some(loaded) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(meta) = std::fs::metadata(&path) {
                        let mode = meta.permissions().mode() & 0o777;
                        if mode & 0o077 == 0 {
                            checks.push(Check {
                                mark: Mark::Good,
                                label: "配置权限".into(),
                                detail: format!("0{mode:o}（仅所有者可读写）"),
                            });
                        } else {
                            checks.push(Check {
                                mark: Mark::Warn,
                                label: "配置权限".into(),
                                detail: format!("0{mode:o}，建议收紧为 0600"),
                            });
                        }
                    }
                }
                if loaded.auth.password_hash.starts_with("$argon2") {
                    checks.push(Check {
                        mark: Mark::Good,
                        label: "密码哈希".into(),
                        detail: "argon2id PHC 串".into(),
                    });
                } else {
                    checks.push(Check {
                        mark: Mark::Bad,
                        label: "密码哈希".into(),
                        detail: "未找到 argon2 哈希，请重新运行 `pandadesk init`".into(),
                    });
                }
                if !loaded.auth.username.trim().is_empty() {
                    checks.push(Check {
                        mark: Mark::Good,
                        label: "管理员用户名".into(),
                        detail: loaded.auth.username,
                    });
                } else {
                    checks.push(Check {
                        mark: Mark::Bad,
                        label: "管理员用户名".into(),
                        detail: "为空".into(),
                    });
                }
            }
        }
    }

    // —— 外部依赖（PATH）——
    let tools: [(&str, &[&str], bool); 6] = [
        ("Xvfb", &["Xvfb"], true),
        ("xterm", &["xterm"], true),
        ("openssl", &["openssl"], true),
        ("浏览器", &["chromium", "chromium-browser", "google-chrome"], false),
        ("xclip", &["xclip"], false),
        ("node", &["node"], false),
    ];
    for (label, cands, required) in tools {
        match cands.iter().find_map(|c| which(c)) {
            Some(p) => checks.push(Check {
                mark: Mark::Good,
                label: label.into(),
                detail: p,
            }),
            None => checks.push(Check {
                mark: if required { Mark::Bad } else { Mark::Warn },
                label: label.into(),
                detail: if required {
                    "未在 PATH 中找到".into()
                } else {
                    "未在 PATH 中找到（可选）".into()
                },
            }),
        }
    }

    // —— 端口占用（读 /proc/net/tcp，不主动连端口）——
    let port = cfg.server.port;
    match port_in_use(port) {
        Ok(true) => checks.push(Check {
            mark: Mark::Warn,
            label: "端口".into(),
            detail: format!("{port} 已被监听；若不是 PandaDesk 请先释放"),
        }),
        Ok(false) => checks.push(Check {
            mark: Mark::Good,
            label: "端口".into(),
            detail: format!("{port} 未被占用"),
        }),
        Err(e) => checks.push(Check {
            mark: Mark::Warn,
            label: "端口".into(),
            detail: format!("无法读取 /proc/net/tcp: {e}"),
        }),
    }

    // —— TLS 证书 ——
    if cfg.server.tls_cert.is_empty() {
        checks.push(Check {
            mark: Mark::Warn,
            label: "TLS 证书".into(),
            detail: "未配置；由反向代理终结 TLS 时可忽略".into(),
        });
    } else {
        let cert = Path::new(&cfg.server.tls_cert);
        if !cert.exists() {
            checks.push(Check {
                mark: Mark::Bad,
                label: "TLS 证书".into(),
                detail: format!("文件不存在: {}", cert.display()),
            });
        } else {
            let expired = Command::new("openssl")
                .args(["x509", "-checkend", "2592000", "-noout", "-in"])
                .arg(cert)
                .output();
            match expired {
                Ok(o) if o.status.success() => checks.push(Check {
                    mark: Mark::Good,
                    label: "TLS 证书".into(),
                    detail: "30 天内不会过期".into(),
                }),
                _ => checks.push(Check {
                    mark: Mark::Warn,
                    label: "TLS 证书".into(),
                    detail: "30 天内将过期或校验失败".into(),
                }),
            }
            if let Ok(info) = Command::new("openssl")
                .args(["x509", "-noout", "-subject", "-enddate", "-in"])
                .arg(cert)
                .output()
            {
                let s = String::from_utf8_lossy(&info.stdout).replace('\n', " ");
                let s = s.trim().to_string();
                if !s.is_empty() {
                    checks.push(Check {
                        mark: Mark::Good,
                        label: "证书信息".into(),
                        detail: s,
                    });
                }
            }
        }
    }

    // —— 运行用户与家目录 ——
    let user = config::effective_user(&cfg.session.user);
    let id_ok = Command::new("id")
        .args(["-u", &user])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if id_ok {
        checks.push(Check {
            mark: Mark::Good,
            label: "运行用户".into(),
            detail: user.clone(),
        });
    } else {
        checks.push(Check {
            mark: Mark::Bad,
            label: "运行用户".into(),
            detail: format!("用户 {user} 不存在，请先用 useradd 创建或修改 session.user"),
        });
    }
    let home = cfg.user_home();
    match write_probe(&home) {
        Ok(()) => checks.push(Check {
            mark: Mark::Good,
            label: "家目录".into(),
            detail: format!("{} 可写", home.display()),
        }),
        Err(e) => checks.push(Check {
            mark: Mark::Bad,
            label: "家目录".into(),
            detail: format!("{} 不可写: {e}", home.display()),
        }),
    }

    // —— 显示号 ——
    let num = cfg.session.display.trim_start_matches(':');
    let sock = Path::new("/tmp/.X11-unix").join(format!("X{num}"));
    if sock.exists() {
        checks.push(Check {
            mark: Mark::Good,
            label: "显示号".into(),
            detail: format!("{} 已有 X 会话", cfg.session.display),
        });
    } else {
        checks.push(Check {
            mark: Mark::Warn,
            label: "显示号".into(),
            detail: format!("{} 无现存会话，`pandadesk serve` 时会自动启动 Xvfb", cfg.session.display),
        });
    }

    // —— 状态目录 ——
    let dir = config::state_dir();
    match write_probe(&dir) {
        Ok(()) => checks.push(Check {
            mark: Mark::Good,
            label: "状态目录".into(),
            detail: format!("{} 可写", dir.display()),
        }),
        Err(e) => checks.push(Check {
            mark: Mark::Bad,
            label: "状态目录".into(),
            detail: format!("{} 不可写: {e}", dir.display()),
        }),
    }

    // 汇总输出。
    let good = checks.iter().filter(|c| matches!(c.mark, Mark::Good)).count();
    let warn = checks.iter().filter(|c| matches!(c.mark, Mark::Warn)).count();
    let bad = checks.iter().filter(|c| matches!(c.mark, Mark::Bad)).count();

    println!("== PandaDesk 环境自检 ==");
    for c in &checks {
        println!("{} {} — {}", c.mark.emoji(), c.label, c.detail);
    }
    println!("\n汇总: ✅ {good} 项 · ⚠️ {warn} 项 · ❌ {bad} 项");
    if bad > 0 {
        println!("存在未通过项，请按上面提示处理后再运行 `pandadesk serve`。");
        Ok(1)
    } else {
        Ok(0)
    }
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_port(key: &str, default: u16) -> u16 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn read_line(prompt: &str, default: &str) -> io::Result<String> {
    print!("{prompt} [{default}]: ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let v = line.trim().to_string();
    Ok(if v.is_empty() {
        default.to_string()
    } else {
        v
    })
}

/// 从 TTY 读取密码，关闭本地回显；无论成败都恢复 echo。
fn read_password_tty(prompt: &str) -> io::Result<String> {
    print!("{prompt}: ");
    io::stdout().flush()?;
    let _ = Command::new("stty").arg("-echo").status();
    let result = (|| {
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        Ok::<String, io::Error>(line.trim().to_string())
    })();
    let _ = Command::new("stty").arg("echo").status();
    println!();
    result
}

/// 生成指定长度的随机密码（去掉易混淆字符）。
fn random_password(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| CHARS[(*b as usize) % CHARS.len()] as char)
        .collect()
}

fn which(bin: &str) -> Option<String> {
    let out = Command::new("which")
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

/// 解析 /proc/net/tcp 与 tcp6，判断端口是否处于 LISTEN（0A）状态。
fn port_in_use(port: u16) -> io::Result<bool> {
    for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 4 {
                continue;
            }
            if cols[3] != "0A" {
                continue;
            }
            let Some(port_hex) = cols[1].rsplit(':').next() else {
                continue;
            };
            if let Ok(p) = u16::from_str_radix(port_hex, 16) {
                if p == port {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// 在目录内写一个探针文件再删除，验证可写。
fn write_probe(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(".doctor-probe");
    std::fs::write(&probe, b"x")?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}
