//! 真实 X11 会话：窗口发现、按窗口截图、脏瓦片差分、输入注入。
//!
//! 服务端不合成整屏，只把每个窗口的像素变化推给客户端；
//! 窗口装饰、阴影、动画全部由客户端 GPU 绘制。

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use flate2::Compression;
use flate2::write::GzEncoder;
use pandadesk_proto::{
    TILE_HEADER, WHOLE_INDEX, WindowInfo, WindowOp, tile_header, tile_rect, tile_rows,
};

use crate::display::TileMode;
use std::io::Write;
use tokio::sync::broadcast;
use x11rb::connection::Connection;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::damage;
use x11rb::protocol::damage::ConnectionExt as DamageExt;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageData, ClientMessageEvent, ConnectionExt,
    EventMask, ImageFormat, InputFocus, MapState, Window,
};
use x11rb::protocol::xtest::ConnectionExt as XtestExt;
use x11rb::rust_connection::RustConnection;

const FRAME_MS: u64 = 16;

/// 场景快照。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SceneData {
    pub windows: Vec<WindowInfo>,
    pub focus: Option<u32>,
}

/// 某个窗口的整块 RGBA 像素。
#[derive(Clone)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub data: Vec<u8>,
    pub version: u32,
}

/// 服务端广播事件。
pub enum Event {
    Scene(Arc<SceneData>),
    Tiles(Arc<Batch>),
    /// 视口 / 清晰度 / 编码模式变更，客户端据此重设纹理参数与布局。
    Display {
        width: u16,
        height: u16,
        scale: u8,
        whole: bool,
        level: String,
    },
    /// 每秒带宽统计（kbps）。
    Stats {
        kbps: u32,
    },
}

pub struct Batch {
    pub packets: Vec<Vec<u8>>,
}

/// 发给 X 线程的指令。
pub enum Cmd {
    Pointer {
        window: u32,
        x: f32,
        y: f32,
    },
    Button {
        window: u32,
        x: f32,
        y: f32,
        button: u8,
        pressed: bool,
    },
    Wheel {
        window: u32,
        x: f32,
        y: f32,
        dy: f32,
    },
    Key {
        window: u32,
        code: String,
        pressed: bool,
        mods: u8,
    },
    Move {
        id: u32,
        x: i16,
        y: i16,
    },
    Focus {
        id: u32,
    },
    /// 对真实 X11 窗口执行关闭 / 最小化 / 缩放。
    WindowOp {
        id: u32,
        op: WindowOp,
    },
    RefreshAll,
}

struct WindowState {
    x: i16,
    y: i16,
    w: u16,
    h: u16,
    title: String,
    chrome: bool,
    inset: u16,
    shadow: Vec<u8>,
    dirty: bool,
    all: bool,
    born: Instant,
    /// 主动最小化（unmap）标记；为真时 UnmapNotify 不再 untrack，状态保留以便还原。
    minimized: bool,
    /// 首帧补拍是否已做过。
    first_resync: bool,
    /// 最大化前的原始矩形 `(x, y, w, h)`，还原时使用。
    zoom_restore: Option<(i16, i16, u16, u16)>,
    /// WM_CLASS 第二个字段（类名），取不到为 None。
    class: Option<String>,
}

pub struct Session {
    pub scene: Arc<Mutex<SceneData>>,
    pub frames: Arc<Mutex<HashMap<u32, Frame>>>,
    pub tx: broadcast::Sender<Arc<Event>>,
    pub frame: Arc<AtomicU32>,
    cmd: Sender<Cmd>,
}

impl Session {
    pub fn start(
        display_name: &str,
        width: u16,
        height: u16,
        spawn_apps: bool,
        tx: broadcast::Sender<Arc<Event>>,
    ) -> Result<Self> {
        ensure_display(display_name, width, height)?;
        let mut attempt = 0;
        let (conn, screen_num) = loop {
            match x11rb::connect(Some(display_name)) {
                Ok(pair) => break pair,
                Err(err) if attempt < 20 => {
                    attempt += 1;
                    tracing::debug!("连接 {display_name} 重试 {attempt}: {err}");
                    thread::sleep(Duration::from_millis(80));
                }
                Err(err) => {
                    return Err(err).with_context(|| format!("连接 X 显示 {display_name} 失败"));
                }
            }
        };
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        tracing::info!(
            "X 会话就绪: {display_name} {}x{}",
            screen.width_in_pixels,
            screen.height_in_pixels
        );

        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::SUBSTRUCTURE_NOTIFY | EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
        conn.flush()?;

        if spawn_apps {
            spawn_demo_apps(display_name);
        }

        let scene = Arc::new(Mutex::new(SceneData::default()));
        let frames = Arc::new(Mutex::new(HashMap::<u32, Frame>::new()));
        let frame = Arc::new(AtomicU32::new(0));
        let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();

        {
            let scene = scene.clone();
            let frames = frames.clone();
            let frame = frame.clone();
            let tx = tx.clone();
            thread::Builder::new()
                .name("pandadesk-x11".into())
                .spawn(move || {
                    let mut x = XSession::new(conn, root, scene, frames, frame, tx);
                    x.run(cmd_rx);
                })?;
        }

        Ok(Self {
            scene,
            frames,
            tx,
            frame,
            cmd: cmd_tx,
        })
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmd.send(cmd);
    }

    pub fn scene_snapshot(&self) -> SceneData {
        self.scene.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// 把指定瓦片按当前帧号编码成二进制包。
    pub fn encode_tiles(&self, window: u32, tiles: &[u32]) -> Option<(u32, Vec<Vec<u8>>)> {
        let frames = self.frames.lock().ok()?;
        let frame = frames.get(&window)?;
        let mut packets = Vec::with_capacity(tiles.len());
        for &index in tiles {
            if let Some(packet) = encode_tile(
                window,
                frame.version,
                index,
                frame.width,
                frame.height,
                &frame.data,
            ) {
                packets.push(packet);
            }
        }
        Some((frame.version, packets))
    }
}

struct XSession {
    conn: RustConnection,
    root: Window,
    title_atom: u32,
    wm_protocols: u32,
    wm_delete_window: u32,
    scene: Arc<Mutex<SceneData>>,
    frames: Arc<Mutex<HashMap<u32, Frame>>>,
    frame: Arc<AtomicU32>,
    tx: broadcast::Sender<Arc<Event>>,
    windows: HashMap<u32, WindowState>,
    focus: Option<u32>,
    scene_dirty: bool,
    keymap: HashMap<u32, u8>,
    /// 修饰键位（1 Ctrl / 2 Alt / 4 Shift / 8 Super）→ 真实 keycode。
    mod_keys: [(u8, u8); 4],
    /// 子窗口 → 顶层跟踪窗口。XTerm/Mousepad 这类双层窗口的 Damage 落在子窗口上，
    /// 必须转发给顶层，否则只有首帧、之后整块变黑。
    children: HashMap<u32, u32>,
    pointer: (i16, i16),
    /// 已发送礼貌关闭、等待程序自行退出的窗口及其发送时刻；超时后兜底销毁。
    pending_close: HashMap<u32, Instant>,
}

impl XSession {
    fn new(
        conn: RustConnection,
        root: Window,
        scene: Arc<Mutex<SceneData>>,
        frames: Arc<Mutex<HashMap<u32, Frame>>>,
        frame: Arc<AtomicU32>,
        tx: broadcast::Sender<Arc<Event>>,
    ) -> Self {
        let title_atom = conn
            .intern_atom(false, b"_NET_WM_NAME")
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.atom)
            .unwrap_or(0);
        let wm_protocols = intern_atom(&conn, b"WM_PROTOCOLS");
        let wm_delete_window = intern_atom(&conn, b"WM_DELETE_WINDOW");
        let keymap = build_keymap(&conn);
        let mod_keys = build_mod_keys(&conn, &keymap);
        let mut session = Self {
            conn,
            root,
            title_atom,
            wm_protocols,
            wm_delete_window,
            scene,
            frames,
            frame,
            tx,
            windows: HashMap::new(),
            focus: None,
            scene_dirty: true,
            keymap,
            mod_keys,
            children: HashMap::new(),
            pointer: (640, 360),
            pending_close: HashMap::new(),
        };
        session.discover();
        session
    }

    fn run(&mut self, cmd_rx: Receiver<Cmd>) {
        loop {
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                self.handle_event(event);
            }
            while let Ok(cmd) = cmd_rx.try_recv() {
                self.handle_cmd(cmd);
            }
            self.reap_pending_closes();
            // 首帧兜底：客户端窗口首次 map 后常有几百毫秒的空画面，
            // 出生 1.2s 内补拍一次整窗，避免留下永久黑块。
            let now = Instant::now();
            for state in self.windows.values_mut() {
                if !state.first_resync
                    && now.duration_since(state.born).as_millis() > 700
                {
                    state.first_resync = true;
                    state.all = true;
                    state.dirty = true;
                }
            }
            if self.scene_dirty {
                self.publish_scene();
            }
            self.capture_dirty();
            thread::sleep(Duration::from_millis(FRAME_MS));
        }
    }

    fn discover(&mut self) {
        let Ok(cookie) = self.conn.query_tree(self.root) else {
            return;
        };
        let Ok(tree) = cookie.reply() else {
            return;
        };
        for &window in &tree.children {
            self.track(window);
        }
    }

    fn track(&mut self, window: u32) {
        if self.windows.contains_key(&window) {
            return;
        }
        let Ok(cookie) = self.conn.get_window_attributes(window) else {
            return;
        };
        let Ok(attrs) = cookie.reply() else {
            return;
        };
        if attrs.map_state != MapState::VIEWABLE {
            return;
        }
        let Ok(cookie) = self.conn.get_geometry(window) else {
            return;
        };
        let Ok(geom) = cookie.reply() else {
            return;
        };
        let (x, y) = self
            .conn
            .translate_coordinates(window, self.root, 0, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| (r.dst_x, r.dst_y))
            .unwrap_or((geom.x, geom.y));
        if geom.width == 0 || geom.height == 0 {
            return;
        }
        let Ok(damage) = self.conn.generate_id() else {
            return;
        };
        if self
            .conn
            .damage_create(damage, window, damage::ReportLevel::NON_EMPTY)
            .is_err()
        {
            return;
        }
        let title = self.window_title(window);
        let class = self.wm_class(window);
        tracing::info!(
            "跟踪窗口 0x{window:x} {x}+{y} {}x{} \"{title}\"",
            geom.width,
            geom.height
        );
        let mut y = y;
        if y < 40 {
            let _ = self.conn.configure_window(
                window,
                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                    .x(40)
                    .y(48),
            );
            let _ = self.conn.flush();
            y = 48;
        }
        // 系统装饰一律由客户端绘制；应用自绘的标题栏用 inset 裁掉。
        let chrome = true;
        let inset = self.own_chrome_inset(window);
        self.subscribe_children(window, 2);
        self.windows.insert(
            window,
            WindowState {
                x: if x < 24 { 24 } else { x },
                y,
                w: geom.width,
                h: geom.height,
                title,
                chrome,
                inset,
                shadow: Vec::new(),
                dirty: true,
                all: true,
                born: Instant::now(),
                first_resync: false,
                minimized: false,
                zoom_restore: None,
                class,
            },
        );
        self.scene_dirty = true;
    }

    /// 递归（最多 `depth` 层）给子窗口挂 Damage，并把它们映射回顶层窗口。
    fn subscribe_children(&mut self, top: u32, depth: u8) {
        if depth == 0 {
            return;
        }
        let Ok(cookie) = self.conn.query_tree(top) else {
            return;
        };
        let Ok(tree) = cookie.reply() else {
            return;
        };
        for child in tree.children {
            self.children.insert(child, top);
            if let Ok(id) = self.conn.generate_id()
                && self
                    .conn
                    .damage_create(id, child, damage::ReportLevel::NON_EMPTY)
                    .is_ok()
            {
                let _ = self.conn.flush();
            }
            self.subscribe_children(child, depth - 1);
        }
    }

    fn untrack(&mut self, window: u32) {
        self.children.retain(|_, top| *top != window);
        if self.windows.remove(&window).is_some() {
            if let Ok(mut frames) = self.frames.lock() {
                frames.remove(&window);
            }
            if self.focus == Some(window) {
                self.focus = None;
            }
            self.scene_dirty = true;
        }
    }

    /// GTK 程序把标题栏画在客户区里，返回其高度，供合成端裁掉。
    fn own_chrome_inset(&self, window: Window) -> u16 {
        let Ok(cookie) = self.conn.get_property(
            false,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            0,
            1024,
        ) else {
            return 0;
        };
        let Ok(reply) = cookie.reply() else {
            return 0;
        };
        let class = String::from_utf8_lossy(&reply.value).to_ascii_lowercase();
        if class.contains("mousepad") {
            return 34;
        }
        if class.contains("gimp") || class.contains("inkscape") {
            return 46;
        }
        if class.contains("libreoffice") {
            return 42;
        }
        0
    }

    /// 读取 WM_CLASS：属性是两个 NUL 分隔字符串（实例名、类名），取第二个。
    fn wm_class(&self, window: Window) -> Option<String> {
        let cookie = self
            .conn
            .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 1024)
            .ok()?;
        let reply = cookie.reply().ok()?;
        let parts: Vec<String> = reply
            .value
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        parts.get(1).or_else(|| parts.first()).cloned()
    }

    fn window_title(&self, window: Window) -> String {
        let mut candidates = Vec::new();
        if self.title_atom != 0 {
            candidates.push(self.title_atom);
        }
        candidates.push(u32::from(AtomEnum::WM_NAME));
        for atom in candidates {
            let Ok(cookie) = self
                .conn
                .get_property(false, window, atom, AtomEnum::ANY, 0, 4096)
            else {
                continue;
            };
            let Ok(reply) = cookie.reply() else {
                continue;
            };
            if reply.value.is_empty() {
                continue;
            }
            let text = String::from_utf8_lossy(&reply.value).trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }
        "Window".to_string()
    }

    fn handle_event(&mut self, event: XEvent) {
        match event {
            XEvent::MapNotify(e) => self.track(e.window),
            XEvent::ConfigureNotify(e) => {
                if let Some(state) = self.windows.get_mut(&e.window) {
                    state.x = e.x;
                    state.y = e.y;
                    if state.w != e.width || state.h != e.height {
                        state.w = e.width;
                        state.h = e.height;
                        state.all = true;
                        state.shadow.clear();
                    }
                    state.dirty = true;
                    self.scene_dirty = true;
                }
            }
            XEvent::DamageNotify(e) => {
                if let Some(state) = self.windows.get_mut(&e.drawable) {
                    state.dirty = true;
                } else if let Some(&top) = self.children.get(&e.drawable) {
                    if let Some(state) = self.windows.get_mut(&top) {
                        state.dirty = true;
                    }
                }
            }
            XEvent::DestroyNotify(e) => {
                self.pending_close.remove(&e.window);
                self.untrack(e.window);
            }
            XEvent::UnmapNotify(e) => {
                // 主动最小化造成的 UnmapNotify 不能丢状态：窗口仍在表里，
                // 只标记场景脏，等待客户端再次发 minimize 还原。
                let minimized = self
                    .windows
                    .get(&e.window)
                    .map(|s| s.minimized)
                    .unwrap_or(false);
                if minimized {
                    self.scene_dirty = true;
                } else {
                    self.untrack(e.window);
                }
            }
            XEvent::PropertyNotify(e) => {
                if self.windows.contains_key(&e.window) {
                    let title = self.window_title(e.window);
                    if let Some(state) = self.windows.get_mut(&e.window) {
                        state.title = title;
                    }
                    self.scene_dirty = true;
                }
            }
            _ => {}
        }
    }

    fn handle_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::RefreshAll => {
                for state in self.windows.values_mut() {
                    state.dirty = true;
                    state.all = true;
                }
            }
            Cmd::Pointer { window, x, y } => self.warp(window, x, y),
            Cmd::Button {
                window,
                x,
                y,
                button,
                pressed,
            } => {
                self.warp(window, x, y);
                let event = if pressed { 4 } else { 5 };
                let _ = self.conn.xtest_fake_input(
                    event,
                    button,
                    0,
                    self.root,
                    self.pointer.0,
                    self.pointer.1,
                    0,
                );
                if pressed && window != 0 {
                    self.set_focus(window);
                }
            }
            Cmd::Wheel { window, x, y, dy } => {
                self.warp(window, x, y);
                let button = if dy < 0.0 { 4 } else { 5 };
                for event in [4u8, 5u8] {
                    let _ = self.conn.xtest_fake_input(
                        event,
                        button,
                        0,
                        self.root,
                        self.pointer.0,
                        self.pointer.1,
                        0,
                    );
                }
            }
            Cmd::Key { window, code, pressed, mods } => {
                // 键盘注入走 xdotool（XTest 后端）：Xvfb 下自发的 XTEST FakeInput 键盘
                // 请求对 Chromium/XInput2 客户端不生效，xdotool 走同一协议但带
                // --clearmodifiers 与逐键延时，实测能让 X11 客户端收到组合键。
                if pressed && let Some(spec) = xdotool_combo(&code, mods) {
                    let display = crate::config::display_name();
                    // 走登录 shell：服务进程的裸环境里 xdotool 的 XKB 解析会失败，
                    // 由 bash -lc 补上 locale/PATH 后实测能真正送达 X11 客户端。
                    // 定向到具体窗口：--window 走 XSendEvent，实测 VS Code 会消费；
                    // 不带窗口时依赖 X 焦点，偶发丢失。
                    // setsid + 干净环境：与在交互 shell 里手动执行完全一致，实测有效。
                    let cmdline = format!("setsid xdotool key --clearmodifiers '{spec}'");
                    match std::process::Command::new("bash")
                        .arg("-lc")
                        .arg(&cmdline)
                        .env("DISPLAY", &display)
                        .output()
                    {
                        Ok(out) if out.status.success() => {
                            eprintln!("[key] {cmdline} ok");
                        }
                        Ok(out) => eprintln!(
                            "[key] {cmdline} status={:?} stderr={}",
                            out.status.code(),
                            String::from_utf8_lossy(&out.stderr).trim()
                        ),
                        Err(err) => eprintln!("[key] 调用失败: {err}"),
                    }
                }
            }
            Cmd::Move { id, x, y } => {
                if let Some(state) = self.windows.get_mut(&id) {
                    state.x = x;
                    state.y = y;
                    let _ = self.conn.configure_window(
                        id,
                        &x11rb::protocol::xproto::ConfigureWindowAux::new()
                            .x(x as i32)
                            .y(y as i32),
                    );
                    self.scene_dirty = true;
                }
            }
            Cmd::Focus { id } => self.set_focus(id),
            Cmd::WindowOp { id, op } => self.window_op(id, op),
        }
    }

    fn warp(&mut self, window: u32, x: f32, y: f32) {
        let (rx, ry) = match self.windows.get(&window) {
            Some(state) => (
                state.x + x.round() as i16,
                state.y + state.inset as i16 + y.round() as i16,
            ),
            None => (x.round() as i16, y.round() as i16),
        };
        let (rx, ry) = (rx.max(0), ry.max(0));
        self.pointer = (rx, ry);
        let _ = self.conn.xtest_fake_input(6, 0, 0, self.root, rx, ry, 0);
    }

    fn set_focus(&mut self, window: u32) {
        if window == 0 {
            return;
        }
        if self.windows.contains_key(&window) {
            let _ = self.conn.set_input_focus(InputFocus::PARENT, window, 0u32);
            if self.focus != Some(window) {
                self.focus = Some(window);
                self.scene_dirty = true;
            }
        }
    }

    /// 分发一次真实窗口操作。
    fn window_op(&mut self, id: u32, op: WindowOp) {
        match op {
            WindowOp::Close => self.close_window(id),
            WindowOp::Minimize => self.minimize_toggle(id),
            WindowOp::Maximize => self.maximize_toggle(id),
        }
    }

    /// 礼貌关闭：先给窗口发 `WM_PROTOCOLS`/`WM_DELETE_WINDOW`；300ms 后仍在场景里
    /// （程序不处理该协议）则兜底 `destroy_window`。
    fn close_window(&mut self, id: u32) {
        if !self.windows.contains_key(&id) {
            return;
        }
        if self.wm_protocols != 0 && self.wm_delete_window != 0 {
            let event = ClientMessageEvent::new(
                32,
                id,
                self.wm_protocols,
                ClientMessageData::from([self.wm_delete_window, 0, 0, 0, 0]),
            );
            let _ = self.conn.send_event(false, id, EventMask::NO_EVENT, event);
            let _ = self.conn.flush();
            self.pending_close.insert(id, Instant::now());
        } else {
            // atom 不可用，无法礼貌关闭，直接销毁兜底。
            let _ = self.conn.destroy_window(id);
            let _ = self.conn.flush();
            self.untrack(id);
        }
        self.scene_dirty = true;
    }

    /// 最小化是切换语义：未最小化则 unmap 并标记；已最小化则 map 还原并重拍。
    fn minimize_toggle(&mut self, id: u32) {
        let Some(state) = self.windows.get_mut(&id) else {
            return;
        };
        if state.minimized {
            state.minimized = false;
            let _ = self.conn.map_window(id);
            let _ = self.conn.flush();
            state.all = true;
            state.dirty = true;
            state.shadow.clear();
        } else {
            // 先置标记，保证随后到达的 UnmapNotify 走“保留状态”分支而不是 untrack。
            state.minimized = true;
            let _ = self.conn.unmap_window(id);
            let _ = self.conn.flush();
            state.dirty = true;
        }
        self.scene_dirty = true;
    }

    /// 最大化是切换语义：未缩放时记住原矩形并铺到工作区（root 减去顶部菜单栏与底部
    /// Dock）；已缩放则还原记住的矩形。
    fn maximize_toggle(&mut self, id: u32) {
        let is_zoomed = self
            .windows
            .get(&id)
            .map(|s| s.zoom_restore.is_some())
            .unwrap_or(false);
        if !is_zoomed {
            // 必须在 configure 之前抓取原矩形，否则 ConfigureNotify 会覆盖 state 几何。
            let Some(restore) = self
                .windows
                .get(&id)
                .map(|s| (s.x, s.y, s.w, s.h))
            else {
                return;
            };
            let (root_w, root_h) = self.root_size();
            let work_h = (root_h as i32 - 28 - 96).max(1) as u16;
            let Some(state) = self.windows.get_mut(&id) else { return };
            state.zoom_restore = Some(restore);
            let _ = self.conn.configure_window(
                id,
                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                    .x(0)
                    .y(28)
                    .width(root_w as u32)
                    .height(work_h as u32),
            );
            let _ = self.conn.flush();
            state.shadow.clear();
            state.all = true;
            state.dirty = true;
        } else {
            // 先清 restore，避免随后的 ConfigureNotify 把记住的还原值覆盖掉。
            let restore = self
                .windows
                .get_mut(&id)
                .and_then(|s| s.zoom_restore.take());
            let Some((rx, ry, rw, rh)) = restore else { return };
            let _ = self.conn.configure_window(
                id,
                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                    .x(rx as i32)
                    .y(ry as i32)
                    .width(rw as u32)
                    .height(rh as u32),
            );
            let _ = self.conn.flush();
            if let Some(state) = self.windows.get_mut(&id) {
                state.shadow.clear();
                state.all = true;
                state.dirty = true;
            }
        }
        self.scene_dirty = true;
    }

    /// 超时兜底：礼貌关闭后仍留在场景里的窗口，说明程序忽略了 `WM_DELETE_WINDOW`。
    fn reap_pending_closes(&mut self) {
        const CLOSE_TIMEOUT: Duration = Duration::from_millis(300);
        let timed_out: Vec<u32> = self
            .pending_close
            .iter()
            .filter(|(_, since)| since.elapsed() >= CLOSE_TIMEOUT)
            .map(|(id, _)| *id)
            .collect();
        for id in timed_out {
            self.pending_close.remove(&id);
            if self.windows.contains_key(&id) {
                let _ = self.conn.destroy_window(id);
                let _ = self.conn.flush();
                self.untrack(id);
            }
        }
    }

    fn root_size(&self) -> (u16, u16) {
        self.conn
            .get_geometry(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|geom| (geom.width, geom.height))
            .unwrap_or((1920, 1080))
    }

    fn keycode(&self, code: &str) -> Option<u8> {
        keysym_for_code(code).and_then(|keysym| self.keymap.get(&keysym).copied())
    }

    fn publish_scene(&mut self) {
        self.scene_dirty = false;
        let mut windows = Vec::with_capacity(self.windows.len());
        let mut ids: Vec<(u16, u32)> = Vec::with_capacity(self.windows.len());
        // QueryTree 的子窗口列表按堆叠顺序自底向上
        if let Ok(cookie) = self.conn.query_tree(self.root) {
            if let Ok(tree) = cookie.reply() {
                for (index, &child) in tree.children.iter().enumerate() {
                    if self.windows.contains_key(&child) {
                        ids.push((index as u16, child));
                    }
                }
            }
        }
        for (z, id) in ids {
            if let Some(state) = self.windows.get(&id) {
                // 最小化窗口不进场景列表，客户端据此交给 Dock；截图也跳过。
                if state.minimized {
                    continue;
                }
                windows.push(WindowInfo {
                    id,
                    x: state.x,
                    y: state.y,
                    w: state.w,
                    h: state.h,
                    z,
                    title: state.title.clone(),
                    chrome: state.chrome,
                    inset: state.inset,
                    class: state.class.clone(),
                });
            }
        }
        let scene = SceneData {
            windows,
            focus: self.focus,
        };
        if let Ok(mut current) = self.scene.lock() {
            if *current == scene {
                return;
            }
            *current = scene.clone();
        }
        let _ = self.tx.send(Arc::new(Event::Scene(Arc::new(scene))));
    }

    fn capture_dirty(&mut self) {
        // 新窗口在最初 400ms 内多次重拍：程序往往在映射后才把首批内容画出来，
        // 那些 Damage 事件可能早于我们的 damage 订阅。
        for state in self.windows.values_mut() {
            if state.born.elapsed() < Duration::from_millis(400) {
                state.dirty = true;
            }
        }
        let dirty: Vec<u32> = self
            .windows
            .iter()
            .filter(|(_, s)| s.dirty && !s.minimized)
            .map(|(id, _)| *id)
            .collect();
        if dirty.is_empty() {
            return;
        }
        // 清晰度 / 编码模式每帧读一次落盘配置；改动后下一拍即生效。
        let mode = crate::display::load_tiles_mode();
        let mut packets = Vec::new();
        for window in dirty {
            if let Err(err) = self.capture(window, &mut packets, mode) {
                tracing::debug!("窗口 0x{window:x} 截图失败: {err:#}");
            }
        }
        if !packets.is_empty() {
            let _ = self
                .tx
                .send(Arc::new(Event::Tiles(Arc::new(Batch { packets }))));
        }
    }

    fn capture(
        &mut self,
        window: u32,
        packets: &mut Vec<Vec<u8>>,
        mode: TileMode,
    ) -> Result<()> {
        let frame_id = self.frame.fetch_add(1, Ordering::Relaxed) + 1;
        let Some(state) = self.windows.get_mut(&window) else {
            return Ok(());
        };
        if state.minimized {
            // unmapped 窗口对其 get_image 会报错，最小化期间跳过截图。
            return Ok(());
        }
        state.dirty = false;
        let (w, h) = (state.w, state.h);
        if w == 0 || h == 0 {
            return Ok(());
        }
        let image = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, window, 0, 0, w, h, !0)?
            .reply()?;
        let expected = (w as usize) * (h as usize) * 4;
        if image.data.len() != expected {
            anyhow::bail!("像素格式不符: {} != {expected}", image.data.len());
        }
        // 32bpp LSBFirst 的 ZPixmap 是 BGRX，转成 RGBA
        let mut rgba = Vec::with_capacity(expected);
        for px in image.data.chunks_exact(4) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(255);
        }

        // 高清 / 超清为 2x 档位：源缓冲若为超采样尺寸，用 Lanczos 近似回落
        // 逻辑尺寸；Xvfb 源像素即逻辑尺寸时此处直通（见 docs/display-quality.md）。
        let quality = crate::display::load_quality();
        let rgba = if quality.scale > 1 && rgba.len() > expected {
            let (down, _, _) = crate::display::downsample_lanczos(
                &rgba,
                w as u32,
                h as u32,
                quality.scale,
            );
            down
        } else {
            rgba
        };

        let all = state.all || state.shadow.len() != rgba.len();
        let mut changed = Vec::new();
        let cols = pandadesk_proto::tile_cols(w);
        let rows = tile_rows(h);
        for index in 0..cols * rows {
            if all || tile_differs(index, w, h, &rgba, &state.shadow) {
                changed.push(index);
            }
        }

        if all {
            state.all = false;
            state.shadow = rgba.clone();
        } else {
            for &index in &changed {
                copy_tile(index, w, h, &rgba, &mut state.shadow);
            }
        }

        match mode {
            // 整窗编码：一次发整块窗口像素，避免 64px 瓦片拼接缝。
            TileMode::Window => {
                if let Some(packet) = encode_whole(window, frame_id, w, h, &rgba) {
                    packets.push(packet);
                }
            }
            TileMode::Tile => {
                for index in changed {
                    if let Some(packet) =
                        encode_tile(window, frame_id, index, w, h, &rgba)
                    {
                        packets.push(packet);
                    }
                }
            }
        }

        if let Ok(mut frames) = self.frames.lock() {
            frames.insert(
                window,
                Frame {
                    width: w,
                    height: h,
                    data: rgba,
                    version: frame_id,
                },
            );
        }
        Ok(())
    }
}

fn tile_bounds(index: u32, w: u16, h: u16) -> (usize, usize, usize, usize) {
    let (x, y, tw, th) = tile_rect(index, w, h);
    (x as usize, y as usize, tw as usize, th as usize)
}

fn tile_differs(index: u32, w: u16, h: u16, a: &[u8], b: &[u8]) -> bool {
    if b.len() != a.len() {
        return true;
    }
    let (x, y, tw, th) = tile_bounds(index, w, h);
    let stride = w as usize * 4;
    for row in 0..th {
        let start = (y + row) * stride + x * 4;
        let end = start + tw * 4;
        if a[start..end] != b[start..end] {
            return true;
        }
    }
    false
}

fn copy_tile(index: u32, w: u16, h: u16, src: &[u8], dst: &mut [u8]) {
    let (x, y, tw, th) = tile_bounds(index, w, h);
    let stride = w as usize * 4;
    for row in 0..th {
        let start = (y + row) * stride + x * 4;
        dst[start..start + tw * 4].copy_from_slice(&src[start..start + tw * 4]);
    }
}

fn encode_tile(
    window: u32,
    frame: u32,
    index: u32,
    w: u16,
    h: u16,
    rgba: &[u8],
) -> Option<Vec<u8>> {
    let (x, y, tw, th) = tile_rect(index, w, h);
    if tw == 0 || th == 0 {
        return None;
    }
    let stride = w as usize * 4;
    let mut raw = Vec::with_capacity((tw * th * 4) as usize);
    for row in 0..th as usize {
        let start = (y as usize + row) * stride + x as usize * 4;
        raw.extend_from_slice(&rgba[start..start + tw as usize * 4]);
    }
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&raw).ok()?;
    let body = gz.finish().ok()?;
    let mut out = Vec::with_capacity(TILE_HEADER + body.len());
    out.extend_from_slice(&tile_header(
        window, frame, index, x as u16, y as u16, tw as u16, th as u16,
    ));
    out.extend_from_slice(&body);
    Some(out)
}

/// 整窗编码：整块窗口 RGBA 一次 gzip 下发，`index = WHOLE_INDEX` 标识整窗帧。
fn encode_whole(
    window: u32,
    frame: u32,
    w: u16,
    h: u16,
    rgba: &[u8],
) -> Option<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(rgba).ok()?;
    let body = gz.finish().ok()?;
    let mut out = Vec::with_capacity(TILE_HEADER + body.len());
    out.extend_from_slice(&tile_header(
        window,
        frame,
        WHOLE_INDEX,
        0,
        0,
        w,
        h,
    ));
    out.extend_from_slice(&body);
    Some(out)
}

fn intern_atom(conn: &RustConnection, name: &[u8]) -> u32 {
    conn.intern_atom(false, name)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.atom)
        .unwrap_or(0)
}

fn build_keymap(conn: &RustConnection) -> HashMap<u32, u8> {
    let setup = conn.setup();
    let min = setup.min_keycode;
    let count = setup.max_keycode - min + 1;
    let Ok(cookie) = conn.get_keyboard_mapping(min, count) else {
        return HashMap::new();
    };
    let Ok(reply) = cookie.reply() else {
        return HashMap::new();
    };
    let per = reply.keysyms_per_keycode as usize;
    let mut map = HashMap::new();
    for (i, chunk) in reply.keysyms.chunks(per.max(1)).enumerate() {
        let keycode = min + i as u8;
        for (level, &keysym) in chunk.iter().enumerate() {
            if keysym != 0 && level % 2 == 0 {
                map.entry(keysym).or_insert(keycode);
            }
        }
    }
    map
}

/// 修饰键 keycode：优先 `get_modifier_mapping`（Shift=0 / Control=2 / Mod1=3 / Mod4=4），
/// 其次 keysym 查表，最后退到 X11 标准 evdev keycode。
fn build_mod_keys(conn: &RustConnection, keymap: &HashMap<u32, u8>) -> [(u8, u8); 4] {
    let mut out = [(1u8, 37u8), (2, 64), (4, 50), (8, 133)];
    let mapper = [
        (1u8, 2u8, "Control_L", 37u8),
        (2, 3, "Alt_L", 64),
        (4, 0, "Shift_L", 50),
        (8, 4, "Super_L", 133),
    ];
    let mapping = conn
        .get_modifier_mapping()
        .ok()
        .and_then(|c| c.reply().ok());
    for (slot, (bit, index, name, fallback)) in out.iter_mut().zip(mapper) {
        let mut kc = None;
        if let Some(reply) = &mapping {
            let per = reply.keycodes_per_modifier() as usize;
            let start = index as usize * per;
            if per > 0
                && let Some(row) = reply.keycodes.get(start..start + per)
            {
                kc = row.iter().copied().find(|&k| k != 0);
            }
        }
        let kc = kc
            .or_else(|| keymap.get(&keysym_for_code(name).unwrap_or(0)).copied())
            .unwrap_or(fallback);
        *slot = (bit, kc);
    }
    out
}

/// 把前端 `KeyboardEvent.code` + 修饰位转成 xdotool 的按键表达式。
fn xdotool_combo(code: &str, mods: u8) -> Option<String> {
    let key = xdotool_key_name(code)?;
    let mut parts: Vec<&str> = Vec::new();
    if mods & 1 != 0 {
        parts.push("ctrl");
    }
    if mods & 2 != 0 {
        parts.push("alt");
    }
    if mods & 4 != 0 {
        parts.push("shift");
    }
    if mods & 8 != 0 {
        parts.push("super");
    }
    if parts.is_empty() {
        Some(key.to_string())
    } else {
        Some(format!("{}+{}", parts.join("+"), key))
    }
}

fn xdotool_key_name(code: &str) -> Option<&'static str> {
    if let Some(rest) = code.strip_prefix("Key")
        && rest.len() == 1
    {
        return Some(match rest {
            "A" => "a", "B" => "b", "C" => "c", "D" => "d", "E" => "e", "F" => "f",
            "G" => "g", "H" => "h", "I" => "i", "J" => "j", "K" => "k", "L" => "l",
            "M" => "m", "N" => "n", "O" => "o", "P" => "p", "Q" => "q", "R" => "r",
            "S" => "s", "T" => "t", "U" => "u", "V" => "v", "W" => "w", "X" => "x",
            "Y" => "y", "Z" => "z",
            _ => return None,
        });
    }
    if let Some(rest) = code.strip_prefix("Digit")
        && rest.len() == 1
    {
        return Some(match rest {
            "0" => "0", "1" => "1", "2" => "2", "3" => "3", "4" => "4",
            "5" => "5", "6" => "6", "7" => "7", "8" => "8", "9" => "9",
            _ => return None,
        });
    }
    Some(match code {
        "Comma" => "comma",
        "Period" => "period",
        "Slash" => "slash",
        "Semicolon" => "semicolon",
        "Quote" => "apostrophe",
        "Minus" => "minus",
        "Equal" => "equal",
        "Backquote" => "grave",
        "BracketLeft" => "bracketleft",
        "BracketRight" => "bracketright",
        "Backslash" => "backslash",
        "Space" => "space",
        "Enter" => "Return",
        "Escape" => "Escape",
        "Tab" => "Tab",
        "Backspace" => "BackSpace",
        "Delete" => "Delete",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Prior",
        "PageDown" => "Next",
        "F1" => "F1",
        "F2" => "F2",
        "F3" => "F3",
        "F4" => "F4",
        "F5" => "F5",
        "F6" => "F6",
        "F7" => "F7",
        "F8" => "F8",
        "F9" => "F9",
        "F10" => "F10",
        "F11" => "F11",
        "F12" => "F12",
        _ => return None,
    })
}

fn keysym_for_code(code: &str) -> Option<u32> {
    if let Some(rest) = code.strip_prefix("Key")
        && rest.len() == 1
    {
        let ch = rest.chars().next()?;
        if ch.is_ascii_alphabetic() {
            return Some(ch.to_ascii_lowercase() as u32);
        }
    }
    if let Some(rest) = code.strip_prefix("Digit")
        && rest.len() == 1
    {
        let digit = rest.chars().next()?;
        if digit.is_ascii_digit() {
            return Some(0x30 + digit as u32);
        }
    }
    Some(match code {
        "Control_L" => 0xffe3,
        "Control_R" => 0xffe4,
        "Shift_L" => 0xffe1,
        "Shift_R" => 0xffe2,
        "Alt_L" => 0xffe9,
        "Super_L" => 0xffeb,
        "Space" => 0x20,
        "Enter" => 0xff0d,
        "Backspace" => 0xff08,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "ArrowLeft" => 0xff51,
        "ArrowUp" => 0xff52,
        "ArrowRight" => 0xff53,
        "ArrowDown" => 0xff54,
        "Home" => 0xff50,
        "End" => 0xff57,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "ShiftLeft" | "ShiftRight" => 0xffe1,
        "ControlLeft" | "ControlRight" => 0xffe3,
        "AltLeft" | "AltRight" => 0xffe9,
        "MetaLeft" | "MetaRight" => 0xffeb,
        "CapsLock" => 0xffe5,
        "Minus" => 0x2d,
        "Equal" => 0x3d,
        "BracketLeft" => 0x5b,
        "BracketRight" => 0x5d,
        "Backslash" => 0x5c,
        "Semicolon" => 0x3b,
        "Quote" => 0x27,
        "Comma" => 0x2c,
        "Period" => 0x2e,
        "Slash" => 0x2f,
        "Backquote" => 0x60,
        _ => return None,
    })
}

fn ensure_display(display_name: &str, width: u16, height: u16) -> Result<()> {
    // 复用上一轮我们自己的 Xvfb 会留下旧窗口，直接重建一个干净桌面。
    let number = display_name
        .trim_start_matches(':')
        .split('.')
        .next()
        .unwrap_or("0");
    let pid_path = format!("/tmp/pandadesk-xvfb-{number}.pid");
    if let Ok(text) = std::fs::read_to_string(&pid_path)
        && let Ok(pid) = text.trim().parse::<u32>()
    {
        let _ = Command::new("kill").arg(pid.to_string()).status();
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(30));
            if x11rb::connect(Some(display_name)).is_err() {
                break;
            }
        }
    }
    if display_name != ":0" && display_name != ":99" {
        let _ = Command::new("pkill")
            .args(["-f", &format!("Xvfb {display_name}")])
            .status();
        thread::sleep(Duration::from_millis(120));
    }
    let _ = std::fs::remove_file(&pid_path);
    let _ = std::fs::remove_file(format!("/tmp/.X{number}-lock"));
    let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{number}"));

    if x11rb::connect(Some(display_name)).is_ok() {
        return Ok(());
    }
    tracing::info!("{display_name} 未就绪，启动 Xvfb");
    let child = Command::new("Xvfb")
        .arg(display_name)
        .args(["-screen", "0", &format!("{width}x{height}x24"), "-nolisten", "tcp", "-ac"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("启动 Xvfb 失败，请确认已安装")?;
    let _ = std::fs::write(&pid_path, child.id().to_string());
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(50));
        if x11rb::connect(Some(display_name)).is_ok() {
            return Ok(());
        }
    }
    anyhow::bail!("Xvfb 启动后仍无法连接 {display_name}");
}

fn spawn_demo_apps(display: &str) {
    let user = crate::config::user_name();
    let switch_user = Command::new("id")
        .args(["-u", &user])
        .stdout(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let spawn = |program: &str, args: &[&str]| {
        let mut command = if switch_user {
            let mut c = Command::new("sudo");
            c.args(["-u", &user, program]);
            c
        } else {
            Command::new(program)
        };
        let _ = command
            .args(args)
            .env("DISPLAY", display)
            .env("HOME", format!("/home/{user}"))
            .env("GTK_CSD", "0")
            .env("PROMPT_COMMAND", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    };
    spawn(
        "xterm",
        &[
            "-geometry",
            "72x22+40+60",
            "-title",
            "Terminal",
            "-bg",
            "#0b0e12",
            "-fg",
            "#e8ebee",
            "-fa",
            "JetBrains Mono",
            "-fs",
            "12",
            "-xrm",
            "XTerm*internalBorder:10",
            "-xrm",
            "XTerm*cursorBlink:true",
            "-xrm",
            "XTerm*cursorUnderLine:true",
            "-xrm",
            "XTerm*color0:#1b1e24",
            "-xrm",
            "XTerm*color1:#ff6b6b",
            "-xrm",
            "XTerm*color2:#a3d9a5",
            "-xrm",
            "XTerm*color3:#e6c07b",
            "-xrm",
            "XTerm*color4:#7aa2f7",
            "-xrm",
            "XTerm*color5:#c39ac9",
            "-xrm",
            "XTerm*color6:#89dceb",
            "-xrm",
            "XTerm*color7:#d7dae0",
            "-xrm",
            "XTerm*color8:#5c6370",
            "-xrm",
            "XTerm*color9:#ff8787",
            "-xrm",
            "XTerm*color10:#b8e6b8",
            "-xrm",
            "XTerm*color11:#f0d090",
            "-xrm",
            "XTerm*color12:#9ab8ff",
            "-xrm",
            "XTerm*color13:#d7b3dd",
            "-xrm",
            "XTerm*color14:#a4e8f4",
            "-xrm",
            "XTerm*color15:#ffffff",
            "-xrm",
            "XTerm*cursorColor:#a3d9a5",
            "-e",
            "bash",
        ],
    );
    spawn(
        "xeyes",
        &[
            "-geometry",
            "150x150+850+90",
            "-bg",
            "#101318",
            "-fg",
            "#8faf8a",
        ],
    );
    spawn("mousepad", &[]);
    thread::sleep(Duration::from_millis(600));
    let _ = Command::new("xdotool")
        .args([
            "search",
            "--onlyvisible",
            "--name",
            "Mousepad",
            "windowmove",
            "360",
            "170",
        ])
        .env("DISPLAY", display)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    spawn(
        "xclock",
        &[
            "-geometry",
            "170x170+850+280",
            "-bg",
            "#101318",
            "-fg",
            "#e8ebee",
        ],
    );
    thread::sleep(Duration::from_millis(250));
}

#[cfg(test)]
mod tests {
    use pandadesk_proto::{ClientMsg, WindowOp};

    /// 协议往返：客户端按 `{"t":"window_op","id":..,"op":..}` 发送，反序列化到
    /// `ClientMsg::WindowOp`。纯 JSON 解析，不依赖 X display。
    #[test]
    fn window_op_serde_roundtrip() {
        let msg: ClientMsg =
            serde_json::from_str(r#"{"t":"window_op","id":7,"op":"maximize"}"#)
                .expect("window_op message should parse");
        match msg {
            ClientMsg::WindowOp { id, op } => {
                assert_eq!(id, 7);
                assert_eq!(op, WindowOp::Maximize);
            }
            other => panic!("expected WindowOp, got {other:?}"),
        }
        for (raw, expected) in [
            (r#"{"t":"window_op","id":3,"op":"close"}"#, WindowOp::Close),
            (r#"{"t":"window_op","id":3,"op":"minimize"}"#, WindowOp::Minimize),
        ] {
            let ClientMsg::WindowOp { op, .. } =
                serde_json::from_str::<ClientMsg>(raw).expect("parse window_op")
            else {
                panic!("not a window_op");
            };
            assert_eq!(op, expected);
        }
    }
}
