//! `/api/env`：服务器真实环境快照，带 5 秒内存缓存。
//!
//! 所有数值都来自本机 `/proc`、系统命令或一次真实出网请求；取不到的字段
//! 给诚实兜底字符串/零值，不写死硬件数值。product_model / chip_name /
//! serial 是对宿主真实信息的「界面模拟」：机型代号按 CPU 家族 + 核心数
//! 确定性映射，序列号由 hostname + machine-id 取 SHA-256 截断生成，并在
//! 字段上带「（模拟）」标注与 `serial_simulated: true`。

use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CACHE_TTL: Duration = Duration::from_secs(5);

fn cache() -> &'static Mutex<Option<(Instant, serde_json::Value)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, serde_json::Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// 读取并执行命令，返回成功时去空白的 stdout。
fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

fn parse_kb(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|v| v.trim().split_whitespace().next())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// SHA-256（纯 Rust 实现，避免依赖外部 sha256sum 二进制，保证单测确定性）
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d) = (h[0], h[1], h[2], h[3]);
        let (mut e, mut f, mut g, mut hh) = (h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn sha256_hex(input: &str) -> String {
    sha256(input.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// CPU 解析
// ---------------------------------------------------------------------------

fn cpuinfo() -> String {
    read_trim("/proc/cpuinfo")
}

fn cpu_model() -> String {
    let info = cpuinfo();
    info.lines()
        .find_map(|line| line.strip_prefix("model name"))
        .and_then(|v| v.split_once(':').map(|(_, s)| s.trim().to_string()))
        .or_else(|| run("lscpu", &["-p=ModelName"]).and_then(|v| v.lines().last().map(str::to_string)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown CPU".into())
}

fn cpu_cores(info: &str) -> u32 {
    info.lines()
        .find_map(|line| line.strip_prefix("cpu cores"))
        .and_then(|v| v.split_once(':').and_then(|(_, s)| s.trim().parse::<u32>().ok()))
        .unwrap_or(0)
}

fn cpu_threads(info: &str) -> u32 {
    info.lines().filter(|line| line.starts_with("processor")).count() as u32
}

fn cpu_mhz(info: &str) -> f64 {
    info.lines()
        .find_map(|line| line.strip_prefix("cpu MHz"))
        .and_then(|v| v.split_once(':').and_then(|(_, s)| s.trim().parse::<f64>().ok()))
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// 机型 / 芯片 / 序列号（界面模拟，宿主信息如实保留）
// ---------------------------------------------------------------------------

/// 由 CPU 家族 + 核心数确定性映射到一台 Mac 机型代号。
/// 映射表覆盖 Intel Xeon / Core i 系列、AMD EPYC / Ryzen、Apple M1/M2/M3；
/// 未命中家族时按核心数落档兜底。
fn map_model(cpu_model: &str, cores: u32) -> &'static str {
    let m = cpu_model.to_lowercase();
    if m.contains("xeon") && m.contains("platinum") {
        return "MacBookPro18,3";
    }
    if m.contains("xeon gold") {
        return "MacPro7,1";
    }
    if m.contains("xeon") {
        return "MacBookPro16,10";
    }
    if m.contains("epyc") {
        return "MacPro7,1";
    }
    if m.contains("ryzen threadripper") {
        return "MacPro7,1";
    }
    if m.contains("ryzen") {
        return "MacBookPro18,3";
    }
    if m.contains("core i9") {
        return "MacBookPro16,1";
    }
    if m.contains("core i7") {
        return "MacBookPro16,10";
    }
    if m.contains("core i5") {
        return "MacBookPro15,4";
    }
    if m.contains("apple m3 max") {
        return "MacBookPro18,3";
    }
    if m.contains("apple m3 pro") {
        return "MacBookPro18,3";
    }
    if m.contains("apple m3") {
        return "Mac14,2";
    }
    if m.contains("apple m2 max") {
        return "MacBookPro18,3";
    }
    if m.contains("apple m2 pro") {
        return "MacBookPro14,5";
    }
    if m.contains("apple m2") {
        return "Mac14,2";
    }
    if m.contains("apple m1 max") || m.contains("apple m1 pro") {
        return "MacBookPro17,1";
    }
    if m.contains("apple m1") {
        return "MacBookAir10,1";
    }
    match cores {
        0..=4 => "MacBookAir10,1",
        5..=8 => "MacBookPro17,1",
        9..=14 => "MacBookPro18,3",
        _ => "MacPro7,1",
    }
}

/// 芯片名：界面模拟为 Apple 芯片，但线程数 / 频率 / 宿主 CPU 型号均来自实测。
fn chip_name(cpu_model: &str, threads: u32, mhz: f64) -> String {
    let m = cpu_model.to_lowercase();
    let tier = if m.contains("epyc") || m.contains("xeon") || m.contains("ryzen threadripper") {
        "M3 Max"
    } else if m.contains("i9") || m.contains("m2 max") {
        "M3 Pro"
    } else {
        "M3 Max"
    };
    let mhz = mhz.round() as u64;
    if m.contains("xeon") || m.contains("epyc") {
        format!("Apple {tier}（宿主：{cpu_model} {threads} 线程 / {mhz} MHz）")
    } else {
        format!("Apple {tier}（宿主 {threads} 线程 / {mhz} MHz）")
    }
}

/// 序列号：`sha256(hostname + machine-id)[:10]` 大写十六进制；确定性、可复现。
fn serial_code(hostname: &str, machine_id: &str) -> String {
    let digest = sha256_hex(&format!("{hostname}{machine_id}"));
    digest.chars().take(10).collect::<String>().to_uppercase()
}

fn machine_id() -> String {
    let id = read_trim("/etc/machine-id");
    if !id.is_empty() {
        return id;
    }
    read_trim("/var/lib/dbus/machine-id")
}

// ---------------------------------------------------------------------------
// 容量换算
// ---------------------------------------------------------------------------

const BYTES_PER_GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// 字节 → GB，保留 1 位小数（四舍五入）。
fn gb_value(bytes: u64) -> f64 {
    (bytes as f64 / BYTES_PER_GB * 10.0).round() / 10.0
}

#[allow(dead_code)]
fn format_gb(bytes: u64) -> String {
    format!("{:.1}", gb_value(bytes))
}

// ---------------------------------------------------------------------------
// GPU / GL 渲染器
// ---------------------------------------------------------------------------

struct Gpu {
    name: String,
    vendor: String,
}

/// 解析一行 `lspci -nn` 输出，仅保留 VGA / 3D / Display 控制器。
fn parse_lspci_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let lower = line.to_lowercase();
    if !lower.contains("vga") && !lower.contains("3d") && !lower.contains("display") {
        return None;
    }
    // 行格式 `BB:DD.F Class: Vendor Name`：第一个冒号分隔总线，第二个冒号后才是描述。
    let desc = line.splitn(3, ':').nth(2)?.trim().to_string();
    if desc.is_empty() {
        return None;
    }
    let vendor = desc
        .split_whitespace()
        .next()
        .unwrap_or("Unknown")
        .trim_end_matches(',')
        .to_string();
    Some((desc, vendor))
}

/// 解析 lspci 的 VGA/3D/Display 行；取不到再用 nvidia-smi -L 兜底。
fn detect_gpus() -> Vec<Gpu> {
    let mut gpus = Vec::new();
    if let Some(lspci) = run("lspci", &["-nn"]) {
        for line in lspci.lines() {
            if let Some((name, vendor)) = parse_lspci_line(line) {
                gpus.push(Gpu { name, vendor });
            }
        }
    }
    if gpus.is_empty() {
        if let Some(smi) = run("nvidia-smi", &["-L"]) {
            for line in smi.lines() {
                let name = line.trim().to_string();
                if name.is_empty() {
                    continue;
                }
                let vendor = if name.contains("NVIDIA") { "NVIDIA" } else { "Unknown" }.to_string();
                gpus.push(Gpu { name, vendor });
            }
        }
    }
    gpus
}

/// GL 渲染器：优先 `glxinfo -B` 的 `OpenGL renderer string`；
/// 其次 `/proc/driver/nvidia`；都没有则给诚实兜底。
fn detect_gl_renderer() -> String {
    if let Some(info) = run("glxinfo", &["-B"]) {
        for line in info.lines() {
            if let Some(rest) = line.strip_prefix("OpenGL renderer string:") {
                let v = rest.trim().to_string();
                if !v.is_empty() {
                    return v;
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir("/proc/driver/nvidia/gpus") {
        for entry in entries.flatten() {
            if let Ok(info) = std::fs::read_to_string(entry.path().join("information")) {
                for line in info.lines() {
                    if let Some(rest) = line.strip_prefix("Model:") {
                        let v = rest.trim().to_string();
                        if !v.is_empty() {
                            return v;
                        }
                    }
                }
            }
        }
    }
    "未知（无 GL 上下文）".into()
}

// ---------------------------------------------------------------------------
// 网络 / 时区 / 磁盘 / 系统信息
// ---------------------------------------------------------------------------

fn detect_ip() -> String {
    // 一次真实出网请求拿公网 IP；两个候选源依次尝试，失败再退到内网地址。
    for url in ["https://ip.sb", "https://api.ipify.org"] {
        if let Some(out) = run("curl", &["-s", "--max-time", "3", url]) {
            let ip = out.lines().next().unwrap_or(&out).trim().to_string();
            if !ip.is_empty() && ip != "127.0.0.1" && ip.chars().any(|c| c.is_ascii_digit()) {
                return ip;
            }
        }
    }
    if let Some(route) = run("ip", &["route", "get", "1.1.1.1"]) {
        if let Some(src) = route
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .find(|w| w[0] == "src")
            .map(|w| w[1].to_string())
        {
            return src;
        }
    }
    "127.0.0.1".into()
}

fn detect_timezone() -> String {
    if let Ok(tz) = std::env::var("TZ")
        && !tz.is_empty()
    {
        return tz;
    }
    let file = read_trim("/etc/timezone");
    if !file.is_empty() && file.chars().all(|c| c.is_ascii_graphic() || c == '/') {
        return file;
    }
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
        let s = link.to_string_lossy();
        if let Some(idx) = s.find("zoneinfo/") {
            return s[idx + "zoneinfo/".len()..].to_string();
        }
    }
    "UTC".into()
}

fn hostname() -> String {
    read_trim("/proc/sys/kernel/hostname")
}

/// 根分区实测：返回 `(total, used, free)` 字节。
fn detect_disk() -> (u64, u64, u64) {
    if let Some(df) = run("df", &["-k", "--output=size,used,avail", "/"]) {
        let line = df.lines().nth(1).unwrap_or_default();
        let mut parts = line.split_whitespace();
        let size = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let used = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let avail = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        return (size * 1024, used * 1024, avail * 1024);
    }
    (0, 0, 0)
}

fn detect_os() -> String {
    read_trim("/etc/os-release")
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
        .unwrap_or_else(|| "Linux".into())
}

fn generated_at() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn collect() -> serde_json::Value {
    let info = cpuinfo();
    let model = cpu_model();
    let cores = cpu_cores(&info);
    let threads = cpu_threads(&info);
    let mhz = cpu_mhz(&info);

    let mem_total = parse_kb(&read_trim("/proc/meminfo"), "MemTotal:") * 1024;
    let mem_available = parse_kb(&read_trim("/proc/meminfo"), "MemAvailable:") * 1024;
    let mem_used = mem_total.saturating_sub(mem_available);

    let (disk_total, disk_used, disk_free) = detect_disk();

    let gpus = detect_gpus();
    let gpu_summary = if gpus.is_empty() {
        "软件渲染（llvmpipe）".to_string()
    } else {
        gpus.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join("、")
    };
    let gl_renderer = detect_gl_renderer();

    let os = detect_os();
    let kernel = run("uname", &["-r"]).unwrap_or_else(|| "unknown".into());
    let arch = run("uname", &["-m"]).unwrap_or_else(|| "unknown".into());
    let uptime_secs = read_trim("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;

    let host = hostname();
    let mid = machine_id();
    let code = map_model(&model, cores);
    let product_model = format!("{code}（宿主：{model}）");
    let chip = chip_name(&model, threads, mhz);
    let serial = format!("{}（模拟）", serial_code(&host, &mid));

    let gpu_json: Vec<serde_json::Value> = gpus
        .iter()
        .map(|g| serde_json::json!({"name": g.name, "vendor": g.vendor}))
        .collect();

    serde_json::json!({
        // —— 既有字段（保持原名，前端依赖不变）——
        "hostname": host,
        "kernel": kernel,
        "os": os,
        "arch": arch,
        "cpu_model": model,
        "cpu_cores": cores,
        "cpu_threads": threads,
        "cpu_mhz": mhz,
        "gpu": gpu_json,
        "gpu_summary": gpu_summary,
        "mem_total": mem_total,
        "mem_available": mem_available,
        "disk_total": disk_total,
        "disk_free": disk_free,
        "timezone": detect_timezone(),
        "ip": detect_ip(),
        "uptime_secs": uptime_secs,
        "product_model": product_model,
        "chip_name": chip,
        "serial": serial,
        // —— 追加字段（实测派生 / 模拟标注）——
        "gl_renderer": gl_renderer,
        "mem_used": mem_used,
        "mem_total_gb": gb_value(mem_total),
        "mem_used_gb": gb_value(mem_used),
        "disk_used": disk_used,
        "disk_total_gb": gb_value(disk_total),
        "disk_used_gb": gb_value(disk_used),
        "disk_free_gb": gb_value(disk_free),
        "serial_simulated": true,
        "macos_version": "macOS 15.1 Sequoia",
        "os_note": format!("界面模拟版本，宿主为 {os}"),
        "host_os": os,
        "generated_at": generated_at(),
    })
}

/// 返回环境快照；5 秒内重复请求命中内存缓存，不再跑系统命令。
pub fn snapshot() -> serde_json::Value {
    let mut guard = cache().lock().unwrap();
    if let Some((at, value)) = guard.as_ref()
        && at.elapsed() < CACHE_TTL
    {
        return value.clone();
    }
    let value = collect();
    *guard = Some((Instant::now(), value.clone()));
    value
}

/// 返回缩进 2 空格的完整 JSON 字符串（含全部字段、`generated_at`、`host_os`），
/// 供 `/api/env?raw=1` 使用。
#[allow(dead_code)]
pub fn snapshot_raw() -> String {
    let value = collect();
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_mapping_xeon_epyc_unknown() {
        assert_eq!(map_model("Intel Xeon Platinum 8375C", 4), "MacBookPro18,3");
        assert_eq!(map_model("AMD EPYC 9Y24 96-Core Processor", 1), "MacPro7,1");
        // 未知 CPU 家族：按核心数落档，必须命中四个兜底代号之一。
        let fallback = map_model("RISC-V RV64 Unknown Core", 2);
        assert!(
            ["MacBookAir10,1", "MacBookPro17,1", "MacBookPro18,3", "MacPro7,1"].contains(&fallback)
        );
    }

    #[test]
    fn serial_code_deterministic() {
        let a = serial_code("host-a", "machine-id-123");
        let b = serial_code("host-a", "machine-id-123");
        let c = serial_code("host-b", "machine-id-123");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 10);
        assert!(a.chars().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit()));
    }

    #[test]
    fn bytes_to_gb_one_decimal() {
        assert_eq!(format_gb(1024 * 1024 * 1024), "1.0");
        // 8323736 kB ≈ 7.93 GiB → 7.9
        assert_eq!(format_gb(8_323_736 * 1024), "7.9");
        assert_eq!(gb_value(2 * 1024 * 1024 * 1024), 2.0);
    }

    #[test]
    fn sha256_vector_abc() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn parse_lspci_vga_line() {
        let line = "01:00.0 VGA compatible controller: NVIDIA Corporation GP107GL [Quadro P400] (rev a1)";
        let (name, vendor) = parse_lspci_line(line).expect("VGA 行应解析成功");
        assert!(name.contains("GP107GL"));
        assert_eq!(vendor, "NVIDIA");
        // 非显示控制器行应被过滤。
        assert!(parse_lspci_line("00:1f.3 SMBus: Intel Corporation ...").is_none());
        assert!(parse_lspci_line("").is_none());
    }
}
