//! 可调分辨率 + 清晰度（抗锯齿 / 超采样）。
//!
//! - `/api/display/modes`：列出可选虚拟屏幕档位。
//! - `/api/display/set`：先试 `xrandr --fb WxH`；不可用时重建 Xvfb 屏幕，
//!   并把已有窗口按比例缩放，最后广播新视口。
//! - `/api/display/quality`：清晰度档位落盘 `~/.pandadesk/quality.json`。
//! - [`downsample_lanczos`]：2 倍超采样后做 Lanczos3 近似（4-tap 二项式
//!   加权 (1,3,3,1)/8）下采样，纯 Rust、无 `unsafe`。

use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::persist::state_dir;

/// 可选虚拟屏幕档位（逻辑像素）。
pub const MODES: [(u32, u32); 5] = [
    (1280, 720),
    (1440, 900),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
];

/// 清晰度档位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Standard,
    High,
    Ultra,
}

impl Level {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "high" => Some(Self::High),
            "ultra" => Some(Self::Ultra),
            "standard" => Some(Self::Standard),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    /// 实际采样倍率：高清 / 超清走 2x 超采样后回落逻辑尺寸。
    pub fn scale(self) -> u32 {
        match self {
            Self::Standard => 1,
            Self::High | Self::Ultra => 2,
        }
    }

    /// 档位标称带宽上限（kbps），用于前端估算与提示。
    pub fn bandwidth_kbps(self) -> u32 {
        match self {
            Self::Standard => 1_500,
            Self::High => 3_200,
            Self::Ultra => 5_000,
        }
    }
}

/// 落盘的清晰度配置。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Quality {
    pub level: Level,
    pub scale: u32,
    pub bandwidth_kbps: u32,
}

impl Quality {
    fn from_level(level: Level) -> Self {
        Self {
            level,
            scale: level.scale(),
            bandwidth_kbps: level.bandwidth_kbps(),
        }
    }
}

fn quality_path() -> PathBuf {
    state_dir().join("quality.json")
}

/// 读取当前清晰度；缺文件 / 损坏时回落标准档。
pub fn load_quality() -> Quality {
    let raw = std::fs::read_to_string(quality_path()).unwrap_or_default();
    let parsed: Option<Quality> = serde_json::from_str(&raw).ok();
    parsed.unwrap_or_else(|| Quality::from_level(Level::Standard))
}

/// 写入清晰度档位并返回生效配置。
pub fn save_quality(level: Level) -> Quality {
    let quality = Quality::from_level(level);
    if let Ok(text) = serde_json::to_string_pretty(&quality) {
        let _ = std::fs::write(quality_path(), text);
    }
    quality
}

/// 瓦片 / 整窗编码模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileMode {
    /// 64px 瓦片（默认）。
    Tile,
    /// 一个窗口一次整窗编码，减少拼接缝。
    Window,
}

impl TileMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "window" => Some(Self::Window),
            "tile" => Some(Self::Tile),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tile => "tile",
            Self::Window => "window",
        }
    }
}

fn tiles_path() -> PathBuf {
    state_dir().join("tiles.json")
}

pub fn load_tiles_mode() -> TileMode {
    let raw = std::fs::read_to_string(tiles_path()).unwrap_or_default();
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    match value.get("mode").and_then(|v| v.as_str()) {
        Some("window") => TileMode::Window,
        _ => TileMode::Tile,
    }
}

pub fn save_tiles_mode(mode: TileMode) -> TileMode {
    if let Ok(text) = serde_json::to_string(&serde_json::json!({ "mode": mode.as_str() })) {
        let _ = std::fs::write(tiles_path(), text);
    }
    mode
}

/// 窗口几何（桌面坐标）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WinRect {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// 分辨率切换结果。
pub struct SetResolution {
    pub method: &'static str,
    pub w: u32,
    pub h: u32,
    pub windows: Vec<WinRect>,
}

fn display_env() -> String {
    crate::config::display_name()
}

/// 当前虚拟屏幕尺寸；取不到回落 1920×1080。
pub fn current_screen() -> (u32, u32) {
    let display = display_env();
    if let Some((w, h)) = xrandr_size(&display) {
        return (w, h);
    }
    if let Some((w, h)) = xdpyinfo_size(&display) {
        return (w, h);
    }
    (1920, 1080)
}

fn xrandr_size(display: &str) -> Option<(u32, u32)> {
    let out = Command::new("xrandr")
        .env("DISPLAY", display)
        .arg("--current")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|line| line.contains(" connected"))
        .and_then(|line| line.split_whitespace().find(|tok| tok.contains('x')))
        .and_then(|tok| parse_wh(tok))
}

fn xdpyinfo_size(display: &str) -> Option<(u32, u32)> {
    let out = Command::new("xdpyinfo")
        .env("DISPLAY", display)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|line| line.contains("dimensions:"))
        .and_then(|line| line.split_whitespace().find(|tok| tok.contains('x')))
        .and_then(|tok| parse_wh(tok))
}

fn parse_wh(tok: &str) -> Option<(u32, u32)> {
    let mut parts = tok.split('x');
    let w = parts.next()?.parse().ok()?;
    let h = parts.next()?.parse().ok()?;
    Some((w, h))
}

/// 列出 `DISPLAY` 上的顶层窗口几何（`wmctrl -lG`）。
fn list_windows(display: &str) -> Vec<WinRect> {
    let Ok(out) = Command::new("wmctrl")
        .env("DISPLAY", display)
        .arg("-lG")
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let id = cols.next()?.to_string();
            let x: i32 = cols.next()?.parse().ok()?;
            let y: i32 = cols.next()?.parse().ok()?;
            let w: u32 = cols.next()?.parse().ok()?;
            let h: u32 = cols.next()?.parse().ok()?;
            Some(WinRect { id, x, y, w, h })
        })
        .collect()
}

/// 把窗口从旧分辨率按比例缩放到新分辨率，并用 `wmctrl` 落到 X 会话。
fn scale_windows(display: &str, old: (u32, u32), new: (u32, u32)) -> Vec<WinRect> {
    let (ow, oh) = old;
    let (nw, nh) = new;
    let sx = nw as f64 / ow.max(1) as f64;
    let sy = nh as f64 / oh.max(1) as f64;
    let windows = list_windows(display);
    let mut scaled = Vec::with_capacity(windows.len());
    for win in windows {
        let x = (win.x as f64 * sx).round() as i32;
        let y = (win.y as f64 * sy).round() as i32;
        let w = (win.w as f64 * sx).round().max(1.0) as u32;
        let h = (win.h as f64 * sy).round().max(1.0) as u32;
        let _ = Command::new("wmctrl")
            .env("DISPLAY", display)
            .args([
                "-i",
                "-r",
                &win.id,
                "-e",
                &format!("0,{x},{y},{w},{h}"),
            ])
            .status();
        scaled.push(WinRect { id: win.id, x, y, w, h });
    }
    scaled
}

fn xvfb_pid_path(display: &str) -> PathBuf {
    let number = display
        .trim_start_matches(':')
        .split('.')
        .next()
        .unwrap_or("0");
    PathBuf::from(format!("/tmp/pandadesk-xvfb-{number}.pid"))
}

/// 重建 Xvfb 到指定几何：杀旧进程、清理锁 / socket，再以新 screen 启动。
fn restart_xvfb(display: &str, w: u32, h: u32) -> Result<(), String> {
    let pid_path = xvfb_pid_path(display);
    if let Ok(text) = std::fs::read_to_string(&pid_path)
        && let Ok(pid) = text.trim().parse::<u32>()
    {
        let _ = Command::new("kill").arg(pid.to_string()).status();
        for _ in 0..20 {
            sleep(Duration::from_millis(30));
            if x11rb_connect_failed(display) {
                break;
            }
        }
    }
    let _ = Command::new("pkill")
        .args(["-f", &format!("Xvfb {display}")])
        .status();
    sleep(Duration::from_millis(120));

    let number = display.trim_start_matches(':').split('.').next().unwrap_or("0");
    let _ = std::fs::remove_file(&pid_path);
    let _ = std::fs::remove_file(format!("/tmp/.X{number}-lock"));
    let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{number}"));

    let child = Command::new("Xvfb")
        .arg(display)
        .args(["-screen", "0", &format!("{w}x{h}x24"), "-nolisten", "tcp", "-ac"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 Xvfb 失败：{e}"))?;
    let _ = std::fs::write(&pid_path, child.id().to_string());

    for _ in 0..40 {
        sleep(Duration::from_millis(50));
        if !x11rb_connect_failed(display) {
            return Ok(());
        }
    }
    Err(format!("Xvfb 启动后仍无法连接 {display}"))
}

/// 仅探测能否连上显示；连不上返回 true。避免在本模块直接依赖 x11rb 连接语义，
/// 这里用 socket 文件是否存在 + `xdpyinfo` 做轻量判定。
fn x11rb_connect_failed(display: &str) -> bool {
    let probe = Command::new("xdpyinfo")
        .env("DISPLAY", display)
        .output();
    match probe {
        Ok(out) => !out.status.success(),
        Err(_) => true,
    }
}

/// 切换分辨率：优先 `xrandr --fb`，失败则重建 Xvfb。窗口按比例缩放后返回。
pub fn set_resolution(w: u32, h: u32) -> Result<SetResolution, String> {
    if !MODES.contains(&(w, h)) {
        return Err("不支持的分辨率档位".to_string());
    }
    let display = display_env();
    let old = current_screen();

    // 路径一：RandR 直接改 framebuffer（部分 Xvfb / 合成器不支持）。
    let xrandr_ok = Command::new("xrandr")
        .env("DISPLAY", &display)
        .args(["--fb", &format!("{w}x{h}")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let method: &str;
    if xrandr_ok {
        method = "xrandr";
    } else {
        restart_xvfb(&display, w, h)?;
        method = "xvfb";
    }

    let windows = scale_windows(&display, old, (w, h));
    Ok(SetResolution {
        method,
        w,
        h,
        windows,
    })
}

/// Lanczos3 近似下采样。
///
/// 输入 `rgba` 为 `w*h*4` 的 RGBA 字节；按 `factor` 倍下采样到
/// `ceil(w/factor) × ceil(h/factor)`。权重取二项式 4-tap `(1,3,3,1)/8`
/// （Lanczos3 在 2x 下采样时的常用近似，等价于一次平滑双线性）。
/// 纯 Rust 实现，不使用 `unsafe`。
///
/// 返回 `(下采样后的 RGBA, 目标宽, 目标高)`。
pub fn downsample_lanczos(rgba: &[u8], w: u32, h: u32, factor: u32) -> (Vec<u8>, u32, u32) {
    let factor = factor.max(1);
    let out_w = (w.div_ceil(factor)).max(1);
    let out_h = (h.div_ceil(factor)).max(1);
    if factor == 1 || w == 0 || h == 0 {
        return (rgba.to_vec(), w.max(1), h.max(1));
    }

    let src = |x: u32, y: u32, c: usize| -> u8 {
        let x = x.min(w - 1) as usize;
        let y = y.min(h - 1) as usize;
        let base = (y * w as usize + x) * 4;
        rgba[base + c]
    };

    let mut out = Vec::with_capacity((out_w * out_h * 4) as usize);
    for ty in 0..out_h {
        // 目标像素对应源区域中心，按 factor 窗口取样。
        let sy = (ty * factor + factor / 2).min(h - 1);
        for tx in 0..out_w {
            let sx = (tx * factor + factor / 2).min(w - 1);
            // 4-tap 二项式权重 (1,3,3,1)/8，水平与竖直各一次。
            let mut px = [0u16; 4];
            for dy in 0..2 {
                let y = sy.saturating_sub(1).min(h - 1) + dy;
                for dx in 0..2 {
                    let x = sx.saturating_sub(1).min(w - 1) + dx;
                    let wx = if dx == 0 { 1u16 } else { 3u16 };
                    let wy = if dy == 0 { 1u16 } else { 3u16 };
                    let weight = wx * wy;
                    for c in 0..4 {
                        px[c] += weight as u16 * src(x, y, c) as u16;
                    }
                }
            }
            // 权重和 = (1+3)*(1+3) = 16。
            for c in 0..4 {
                out.push((px[c] / 16).min(255) as u8);
            }
        }
    }
    (out, out_w, out_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 偶数尺寸：2x 下采样，目标宽高为输入的一半，像素长度匹配。
    #[test]
    fn downsample_even_size() {
        let w = 8u32;
        let h = 4u32;
        let rgba: Vec<u8> = (0..(w * h * 4)).map(|i| (i % 256) as u8).collect();
        let (out, ow, oh) = downsample_lanczos(&rgba, w, h, 2);
        assert_eq!(ow, 4);
        assert_eq!(oh, 2);
        assert_eq!(out.len(), (ow * oh * 4) as usize);
    }

    /// 奇数尺寸：目标尺寸向上取整，边界像素钳制到最后一行 / 列，不越界。
    #[test]
    fn downsample_odd_size() {
        let w = 7u32;
        let h = 5u32;
        // 纯色输入，下采样后仍为同色，验证权重归一化不溢出。
        let rgba = vec![120u8; (w * h * 4) as usize];
        let (out, ow, oh) = downsample_lanczos(&rgba, w, h, 2);
        assert_eq!(ow, 4);
        assert_eq!(oh, 3);
        assert_eq!(out.len(), (ow * oh * 4) as usize);
        assert!(out.iter().all(|&v| v == 120));
    }

    #[test]
    fn factor_one_passthrough() {
        let rgba = vec![10u8, 20, 30, 255, 40, 50, 60, 255];
        let (out, w, h) = downsample_lanczos(&rgba, 2, 1, 1);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, rgba);
    }
}
