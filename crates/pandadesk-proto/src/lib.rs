//! PandaDesk 线协议：场景图 + 按窗口的瓦片流。
//!
//! 控制消息走 JSON 文本帧；画面走二进制瓦片帧：
//! 20 字节头（window_id, frame_id, tile_index, x, y, w, h）+ gzip 后的 RGBA8 像素。

use serde::{Deserialize, Serialize};

/// 瓦片边长（虚拟桌面像素）。
pub const TILE: u32 = 64;
/// 二进制瓦片帧头长度。
pub const TILE_HEADER: usize = 20;
/// 整窗编码帧的瓦片序号占位：`index` 等于该值时表示整块窗口像素一次下发。
pub const WHOLE_INDEX: u32 = u32::MAX;

/// 桌面按瓦片切分后的列数。
pub fn tile_cols(width: u16) -> u32 {
    (width as u32).div_ceil(TILE)
}

/// 桌面按瓦片切分后的行数。
pub fn tile_rows(height: u16) -> u32 {
    (height as u32).div_ceil(TILE)
}

/// 第 `index` 块瓦片在窗口内的矩形，返回 `(x, y, w, h)`。
pub fn tile_rect(index: u32, width: u16, height: u16) -> (u32, u32, u32, u32) {
    let cols = tile_cols(width);
    let x = (index % cols) * TILE;
    let y = (index / cols) * TILE;
    let w = TILE.min(width as u32 - x);
    let h = TILE.min(height as u32 - y);
    (x, y, w, h)
}

/// 覆盖矩形四角的瓦片序号。
pub fn tiles_for_rect(x: u32, y: u32, w: u32, h: u32, width: u16, height: u16) -> Vec<u32> {
    if w == 0 || h == 0 || width == 0 || height == 0 {
        return Vec::new();
    }
    let cols = tile_cols(width);
    let x0 = (x.min(width as u32 - 1) / TILE).min(cols - 1);
    let x1 = ((x + w - 1).min(width as u32 - 1)) / TILE;
    let y0 = (y.min(height as u32 - 1) / TILE).min(tile_rows(height) - 1);
    let y1 = ((y + h - 1).min(height as u32 - 1)) / TILE;
    let mut out = Vec::with_capacity(((x1 - x0 + 1) * (y1 - y0 + 1)) as usize);
    for ty in y0..=y1 {
        for tx in x0..=x1 {
            out.push(ty * cols + tx);
        }
    }
    out
}

/// 客户端到服务端的消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// 握手：视口尺寸与设备像素比；可选携带登录 token。
    Hello {
        viewport: [u16; 2],
        dpr: f32,
        #[serde(default)]
        token: Option<String>,
    },
    /// 输入事件；坐标是目标窗口内坐标，`window` 为 0 表示桌面。
    Input(InputEvent),
    /// 窗口拖动结束后的落点（窗口内容左上角，桌面坐标）。
    WindowMove { id: u32, x: i16, y: i16 },
    /// 请求把键盘焦点交给某个窗口。
    Focus { id: u32 },
    /// 按需拉取某窗口的瓦片。
    RequestTiles {
        window: u32,
        frame: u32,
        tiles: Vec<u32>,
    },
    /// 延迟探测。
    Ping { stamp: f64 },
    /// 对某个真实 X11 窗口执行关闭 / 最小化 / 缩放操作。
    WindowOp { id: u32, op: WindowOp },
    /// 客户端上报完整 DOM 窗口模型，服务端落盘供重连回灌。
    WindowState {
        windows: Vec<DomWindow>,
        theme: String,
        icons: Vec<DomIcon>,
        safari: Vec<SafariTab>,
        dock: Vec<String>,
        active: Option<String>,
    },
}

/// 客户端上报的 DOM 窗口（重连后回灌用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomWindow {
    pub app: String,
    pub title: String,
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
    pub z: u16,
    #[serde(default)]
    pub minimized: bool,
}

/// 客户端上报的桌面图标位置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomIcon {
    pub app: String,
    pub name: String,
    pub x: i16,
    pub y: i16,
}

/// Safari 标签页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafariTab {
    pub url: String,
    pub title: String,
    pub active: bool,
}

/// 窗口交通灯操作。序列化为 `snake_case`：`close` / `minimize` / `maximize`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowOp {
    Close,
    Minimize,
    Maximize,
}

/// 单条输入事件。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct InputEvent {
    pub seq: u32,
    pub kind: InputKind,
    #[serde(default)]
    pub window: u32,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub button: u8,
    #[serde(default)]
    pub dy: f32,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub pressed: bool,
    /// 修饰键位掩码：1 Ctrl、2 Alt、4 Shift、8 Super。
    #[serde(default)]
    pub mods: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    #[default]
    Move,
    Down,
    Up,
    Wheel,
    Key,
}

/// 场景中的一个顶层窗口。`x/y` 是内容区左上角，标题栏由客户端绘制。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: u32,
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
    pub z: u16,
    pub title: String,
    /// 应用自带标题栏/工具栏时，客户端不再画系统装饰。
    #[serde(default = "default_chrome")]
    pub chrome: bool,
    /// 客户区顶部被应用自绘标题栏占掉的高度，合成时裁掉。
    #[serde(default)]
    pub inset: u16,
    /// WM_CLASS 第二个字段（类名），取不到为 null。
    #[serde(default)]
    pub class: Option<String>,
}

fn default_chrome() -> bool {
    true
}

/// 服务端到客户端的控制消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome {
        session: String,
        width: u16,
        height: u16,
        tile: u16,
        fps: u8,
        frame: u32,
    },
    /// 完整场景快照：窗口列表与焦点。
    Scene {
        windows: Vec<WindowInfo>,
        focus: Option<u32>,
    },
    /// 重连回灌快照：客户端 DOM 模型由服务端落盘后原样返回。
    Resume {
        windows: Vec<DomWindow>,
        theme: Option<String>,
        icons: Vec<DomIcon>,
        safari: Vec<SafariTab>,
        dock: Vec<String>,
        active: Option<String>,
    },
    Pong {
        stamp: f64,
    },
    /// 视口 / 清晰度 / 编码模式变更后广播给所有客户端。
    Display {
        width: u16,
        height: u16,
        /// 超采样倍率：1 标准，2 高清 / 超清。
        #[serde(default)]
        scale: u8,
        /// mipmap 级数：1 = 无 mipmap，>1 = 线性 + 多级 mipmap。
        #[serde(default)]
        bands: u8,
        /// true = 整窗编码（一次一帧），false = 64px 瓦片。
        #[serde(default)]
        whole: bool,
        /// 当前清晰度档位：standard / high / ultra。
        #[serde(default)]
        level: String,
    },
    /// 每秒带宽统计（千比特 / 秒）。
    Stats {
        kbps: u32,
    },
}

/// 拼出二进制瓦片帧头。
pub fn tile_header(
    window: u32,
    frame: u32,
    index: u32,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
) -> [u8; TILE_HEADER] {
    let mut header = [0u8; TILE_HEADER];
    header[0..4].copy_from_slice(&window.to_le_bytes());
    header[4..8].copy_from_slice(&frame.to_le_bytes());
    header[8..12].copy_from_slice(&index.to_le_bytes());
    header[12..14].copy_from_slice(&x.to_le_bytes());
    header[14..16].copy_from_slice(&y.to_le_bytes());
    header[16..18].copy_from_slice(&w.to_le_bytes());
    header[18..20].copy_from_slice(&h.to_le_bytes());
    header
}

/// 解析二进制瓦片帧头。
pub fn parse_tile_header(bytes: &[u8]) -> Option<(u32, u32, u32, u16, u16, u16, u16)> {
    if bytes.len() < TILE_HEADER {
        return None;
    }
    Some((
        u32::from_le_bytes(bytes[0..4].try_into().ok()?),
        u32::from_le_bytes(bytes[4..8].try_into().ok()?),
        u32::from_le_bytes(bytes[8..12].try_into().ok()?),
        u16::from_le_bytes(bytes[12..14].try_into().ok()?),
        u16::from_le_bytes(bytes[14..16].try_into().ok()?),
        u16::from_le_bytes(bytes[16..18].try_into().ok()?),
        u16::from_le_bytes(bytes[18..20].try_into().ok()?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_geometry_covers_edges() {
        assert_eq!(tile_cols(1280), 20);
        assert_eq!(tile_rows(720), 12);
        assert_eq!(tile_rect(239, 1280, 720), (1216, 704, 64, 16));
        assert_eq!(tiles_for_rect(0, 0, 65, 65, 1280, 720), vec![0, 1, 20, 21]);
    }

    #[test]
    fn header_roundtrip() {
        let header = tile_header(0xabc, 7, 42, 64, 128, 64, 32);
        assert_eq!(
            parse_tile_header(&header),
            Some((0xabc, 7, 42, 64, 128, 64, 32))
        );
    }
}
