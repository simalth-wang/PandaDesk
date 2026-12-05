# PandaDesk

> A macOS-style remote desktop for Linux. The real workload runs as an X11 session on a headless server; the desktop shell, window chrome and compositing are drawn by the client's GPU in the browser.

PandaDesk 把一台没有显卡的 Linux 服务器变成一个可以用手机、平板或任意浏览器访问的 “Mac 桌面”：服务器上跑真实 X11 会话（xterm / mousepad / VS Code / GIMP 都能直接开），浏览器只负责显示画面和回传输入。桌面壳、菜单栏、Dock、窗口圆角与阴影全部在客户端用 WebGL2 绘制，服务器不需要 GPU。

## How it works

```
┌───────────────────────── server (no GPU) ─────────────────────────┐
│ Xvfb :102  1920x1080        ← real X11 session                    │
│   ├─ mousepad / xterm / xclock / VS Code ...                       │
│ pandadesk-server                                                   │
│   ├─ window tracking (X11 events)  → geometry, title, WM_CLASS     │
│   ├─ XGetImage per window          → 64px tiles, dirty diff, gzip  │
│   ├─ XTEST                         → pointer / keys / wheel        │
│   ├─ headless Chromium + CDP       → server-side web browsing      │
│   └─ axum                          → static assets, JSON API, /ws  │
└────────────────────────────────────────────────────────────────────┘
                             ▲ WebSocket (tiles + scene graph + input)
                             ▼
┌──────────────────── browser (client GPU) ──────────────────────────┐
│ WebGL2 compositor: window textures, rounded-corner SDF panels,      │
│ drop shadows, z-order; DOM layer: menu bar, Dock, Finder, Settings, │
│ App Store, Safari, Terminal, Calculator, Notes, Preview ...         │
└────────────────────────────────────────────────────────────────────┘
```

## Status

What actually works today (each item was verified on a real session, not mocked):

- **Real X11 sessions** — Xvfb is managed by the server; arbitrary X11 and Electron apps run unmodified.
- **Tile streaming** — per-window `XGetImage`, 64×64 dirty tiles with 20-byte headers, gzip, whole-window and per-tile modes, Lanczos downsampling, client-side mipmapped textures.
- **Input injection** — pointer, wheel, key, focus, with a modifier bitmask so `Ctrl+C` really interrupts a process.
- **macOS window chrome** — traffic lights with real close / minimize / zoom, hover symbols, focus rings, shadow and corner radii; the `inset` field crops GTK/Electron self-drawn headers so you don't get two title bars.
- **System menu bar** — the active app (DOM app or X11 window, matched by `WM_CLASS`) takes over the top bar; items execute real actions or send real key chords to the X11 window.
- **Finder** — real filesystem, path field with completion, `⌘⇧G` goto, **streaming lazy search** over SSE (shallow hits first, deep hits appended), rename, move to trash, three view modes, VS Code *Seti* file-type icons.
- **App Store** — real metadata from Flathub AppStream and `apt-cache`, real install through `apt`, then `.desktop` registration plus a Desktop shortcut.
- **Safari** — tabbed windows, private mode, real history stack; pages render through server-side Chromium (CDP screencast) so the remote site sees the server's IP, not yours.
- **Terminal** — `xterm` with JetBrains Mono, truecolor, `Ctrl+C`, clipboard bridge; `opencode` and other CLIs run inside it.
- **Session persistence** — window geometry, running apps and Safari tabs are checkpointed to `~/.pandadesk/session.json`; reconnecting restores the desktop.
- **Login / lock screen** — server-verified credentials, token, boot animation.

Known limits are documented in [`docs/`](docs) and in the changelog files there. Highlights: no GPU on the server (compositing happens client-side), Xvfb has no real window manager (so a few GTK apps re-adjust their own geometry), Electron apps keep part of their own title bar, and the App Store can only install what the distro repositories provide.

## Requirements

- Linux with X11 utilities: `Xvfb`, `x11-apps`, `xterm`, `xclip`, `xdotool` (optional)
- Rust 1.75+ (`cargo`)
- Optional: Chromium/Chrome for server-side browsing and App Store screenshots

On Debian/Ubuntu:

```bash
sudo apt-get install -y xvfb x11-apps xterm xclip fonts-jetbrains-mono
```

## Build and run

```bash
git clone https://github.com/simalth-wang/PandaDesk.git
cd PandaDesk
cargo build --release

# start the session server on a private display
PANDADESK_DISPLAY=:102 ./target/release/pandadesk serve 127.0.0.1:7788
```

Open `http://127.0.0.1:7788/`. For remote access put a TLS reverse proxy in front of it, or tunnel it:

```bash
ssh -L 7788:127.0.0.1:7788 user@your-server   # then open http://127.0.0.1:7788
```

### Environment variables

| Variable | Default | Meaning |
| --- | --- | --- |
| `PANDADESK_DISPLAY` | `:99` | X display used for the session (Xvfb is started on it if absent) |
| `PANDADESK_APPS` | `1` | Spawn the demo windows (terminal, mousepad, xclock, xeyes) |
| `PANDADESK_PORT` | `7788` | Listen port when passed via CLI default |

> A first-run wizard (`pandadesk init`) that asks for port, public domain, TLS certificate and admin credentials is in progress; today the server reads the same values from flags and environment variables.

## Tests

```bash
cargo test --workspace
cargo clippy --workspace -- -D warnings
python3 scripts/selftest_backend.py     # live server assertions
```

## Repository layout

```
src/                     CLI entry (serve, bootstrap)
crates/pandadesk-proto/  wire protocol (scene graph, tiles, input)
crates/pandadesk-server/ session (Xvfb + capture + XTEST), HTTP/WS gateway
  assets/                web client: app.js (WebGL2), index.html, style.css, finder.js ...
scripts/                 screenshot automation, self-tests, verification helpers
docs/                    architecture, plan, per-feature notes and changelogs
```

## License

MIT, see [LICENSE-MIT](LICENSE-MIT). Maintained by the Datatype Team.

Third-party assets: file-type icons come from the Seti theme shipped with Visual Studio Code (MIT); application metadata and icons are fetched at runtime from Flathub and the system package manager.
