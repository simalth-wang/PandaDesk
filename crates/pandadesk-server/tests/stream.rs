//! 端到端：真实 X 会话 -> 场景 -> 按窗口瓦片。

use std::io::Read;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use futures_util::{SinkExt, StreamExt};
use pandadesk_proto::{ServerMsg, WindowInfo, parse_tile_header};
use tokio_tungstenite::tungstenite::Message;

fn free_addr() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    drop(listener);
    addr.to_string()
}

#[tokio::test]
async fn real_session_streams_windows() {
    // SAFETY: 集成测试是独立进程，这里设置的就是它自己的环境变量。
    unsafe {
        std::env::set_var("PANDADESK_DISPLAY", ":101");
        std::env::set_var("PANDADESK_APPS", "1");
        // 用独立配置路径 + 旧环境变量触发自动迁移，测试不碰用户的真实配置。
        let cfg = std::env::temp_dir().join("pandadesk-stream-test").join("config.toml");
        let _ = std::fs::remove_file(&cfg);
        std::env::set_var("PANDADESK_CONFIG", &cfg);
        std::env::set_var("PANDADESK_PASSWORD", "StreamTest123");
    }

    let addr = free_addr();
    let serving = addr.clone();
    tokio::spawn(async move {
        if let Err(err) = pandadesk_server::serve(Some(serving)).await {
            eprintln!("server failed: {err:#}");
        }
    });

    let mut socket = None;
    for _ in 0..200 {
        match tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await {
            Ok((stream, _)) => {
                socket = Some(stream);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    let mut socket = socket.expect("server should accept websocket");

    socket
        .send(Message::Text(
            r#"{"t":"hello","viewport":[1280,720],"dpr":1.0}"#.into(),
        ))
        .await
        .expect("send hello");

    let deadline = Instant::now() + Duration::from_secs(12);
    let windows: Vec<WindowInfo> = loop {
        assert!(Instant::now() < deadline, "scene with windows timed out");
        let message = tokio::time::timeout(Duration::from_secs(2), socket.next())
            .await
            .expect("message timeout")
            .expect("socket open")
            .expect("valid frame");
        let Message::Text(text) = message else {
            continue;
        };
        if let ServerMsg::Scene { windows, .. } =
            serde_json::from_str::<ServerMsg>(&text).expect("control json")
            && windows.iter().any(|w| w.title.contains("Terminal"))
        {
            break windows;
        }
    };

    let target = windows
        .iter()
        .find(|w| w.title.contains("Terminal"))
        .unwrap_or(&windows[0]);
    assert!(target.w > 200 && target.h > 100, "window geometry sane");

    let cols = pandadesk_proto::tile_cols(target.w);
    let requests: Vec<u32> = (0..cols.min(3)).collect();

    let mut decoded = 0usize;
    let request = format!(
        r#"{{"t":"request_tiles","window":{},"frame":0,"tiles":{}}}"#,
        target.id,
        serde_json::to_string(&requests).expect("json")
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    socket
        .send(Message::Text(request))
        .await
        .expect("send tile request");

    while decoded < requests.len() && Instant::now() < deadline {
        let Ok(Some(Ok(message))) =
            tokio::time::timeout(Duration::from_millis(500), socket.next()).await
        else {
            continue;
        };
        let Message::Binary(bytes) = message else {
            continue;
        };
        let Some((window, _frame, index, x, y, w, h)) = parse_tile_header(&bytes) else {
            continue;
        };
        if window != target.id || !requests.contains(&index) {
            continue;
        }

        let mut pixels = Vec::new();
        GzDecoder::new(&bytes[pandadesk_proto::TILE_HEADER..])
            .read_to_end(&mut pixels)
            .expect("gzip payload");
        assert_eq!(pixels.len(), (w as usize) * (h as usize) * 4);
        assert!(pixels.chunks_exact(4).all(|p| p[3] == 255));
        assert!(
            pixels.chunks_exact(4).any(|p| p[2] > 12),
            "tile has app pixels"
        );
        assert!(x < target.w && y < target.h);
        decoded += 1;
    }
    assert_eq!(decoded, requests.len(), "all requested tiles arrived");
}
