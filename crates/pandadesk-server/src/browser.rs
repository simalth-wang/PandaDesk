//! 服务器端浏览器：Chromium + CDP 截屏推流，输入事件回投。
//!
//! 页面在服务器上真实运行，客户端只接收 JPEG 帧并发送鼠标/键盘事件，
//! 因此站点看到的来源 IP 是服务器，而不是访问者的手机。

use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use futures_util::{Sink, SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

pub enum Cmd {
    Navigate(String),
    Input(Value),
}

pub struct Browser {
    cmd: mpsc::Sender<Cmd>,
    frames: broadcast::Sender<String>,
}

impl Browser {
    pub fn global() -> &'static Browser {
        static CELL: OnceLock<Browser> = OnceLock::new();
        CELL.get_or_init(|| {
            let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>(64);
            let (frame_tx, _) = broadcast::channel::<String>(8);
            let frames = frame_tx.clone();
            tokio::spawn(async move { run(cmd_rx, frame_tx).await });
            Browser { cmd: cmd_tx, frames }
        })
    }

    pub fn navigate(&self, url: &str) {
        let _ = self.cmd.try_send(Cmd::Navigate(url.to_string()));
    }

    pub fn input(&self, value: Value) {
        let _ = self.cmd.try_send(Cmd::Input(value));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.frames.subscribe()
    }
}

fn chromium_running() -> bool {
    std::net::TcpStream::connect_timeout(
        &"127.0.0.1:9222".parse().unwrap(),
        Duration::from_millis(400),
    )
    .is_ok()
}

fn start_chromium() {
    if chromium_running() {
        return;
    }
    let bin = ["/usr/local/bin/chromium", "/usr/bin/chromium", "/usr/bin/chromium-browser"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or("/usr/local/bin/chromium");
    let _ = Command::new(bin)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-dev-shm-usage",
            "--disable-gpu",
            "--hide-scrollbars",
            "--remote-debugging-port=9222",
            "--remote-debugging-address=127.0.0.1",
            "--window-size=1920,1080",
            &format!("--user-data-dir=/tmp/pandadesk-browser-{}", std::process::id()),
            "--no-first-run",
            "--no-default-browser-check",
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn curl_json(url: &str) -> Option<Value> {
    let out = Command::new("curl")
        .args(["-s", "-X", "PUT", "-m", "5", url])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

async fn browser_ws_url() -> Option<String> {
    for _ in 0..40 {
        if chromium_running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let value = curl_json("http://127.0.0.1:9222/json/version")?;
    value.get("webSocketDebuggerUrl")?.as_str().map(|v| v.to_string())
}

async fn wait_result<S>(source: &mut S, id: u64) -> Option<Value>
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    while let Some(Ok(WsMessage::Text(text))) = source.next().await {
        let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
        if value.get("id").and_then(|v| v.as_u64()) == Some(id) {
            return Some(value);
        }
    }
    None
}

async fn run(mut cmd_rx: mpsc::Receiver<Cmd>, frames: broadcast::Sender<String>) {
    start_chromium();
    let ws_url = match browser_ws_url().await {
        Some(url) => url,
        None => {
            tracing::warn!("无法连接 Chromium CDP");
            return;
        }
    };
    let stream = match connect_async(&ws_url).await {
        Ok((s, _)) => s,
        Err(err) => {
            tracing::warn!("CDP websocket 失败: {err}");
            return;
        }
    };
    let (mut sink, mut source) = stream.split();

    // 1. 建目标页
    let _ = cdp(&mut sink, "Target.createTarget", json!({"url": "about:blank"}), &mut 0).await;
    let created = wait_result(&mut source, 1).await.and_then(|v| {
        v.get("result")?.get("targetId")?.as_str().map(|s| s.to_string())
    });
    let Some(target_id) = created else {
        tracing::warn!("无法创建浏览器目标页");
        return;
    };

    // 2. 附加会话（flatten），后续页面命令都带 sessionId
    let _ = cdp(
        &mut sink,
        "Target.attachToTarget",
        json!({"targetId": target_id, "flatten": true}),
        &mut 1,
    )
    .await;
    let session_id = wait_result(&mut source, 2)
        .await
        .and_then(|v| v.get("result")?.get("sessionId")?.as_str().map(|s| s.to_string()));
    let Some(page) = session_id else {
        tracing::warn!("无法附加浏览器会话");
        return;
    };

    let mut next_id: u64 = 10;
    let _ = page_cdp(&mut sink, &page, "Page.enable", json!({}), &mut next_id).await;
    let _ = page_cdp(
        &mut sink,
        &page,
        "Page.startScreencast",
        json!({"format": "jpeg", "quality": 80, "maxWidth": 1920, "maxHeight": 1080, "everyNthFrame": 1}),
        &mut next_id,
    )
    .await;

    loop {
        tokio::select! {
            incoming = source.next() => {
                let Some(Ok(WsMessage::Text(text))) = incoming else { continue };
                let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
                if value.get("method").and_then(|m| m.as_str()) == Some("Page.screencastFrame") {
                    let params = &value["params"];
                    if let Some(data) = params.get("data").and_then(|d| d.as_str()) {
                        let _ = frames.send(data.to_string());
                    }
                    if let Some(sid) = params.get("sessionId") {
                        next_id += 1;
                        let ack = json!({"id": next_id, "sessionId": page, "method": "Page.screencastFrameAck", "params": {"sessionId": sid}});
                        let _ = sink.send(WsMessage::Text(ack.to_string().into())).await;
                    }
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Cmd::Navigate(url) => {
                        let _ = page_cdp(&mut sink, &page, "Page.navigate", json!({"url": url}), &mut next_id).await;
                    }
                    Cmd::Input(value) => {
                        let method = value.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
                        let params = value.get("params").cloned().unwrap_or(json!({}));
                        if !method.is_empty() {
                            let _ = page_cdp(&mut sink, &page, &method, params, &mut next_id).await;
                        }
                    }
                }
            }
        }
    }
}

async fn cdp<S>(sink: &mut S, method: &str, params: Value, next_id: &mut u64) -> Result<(), S::Error>
where
    S: Sink<WsMessage> + Unpin,
{
    *next_id += 1;
    let msg = json!({"id": *next_id, "method": method, "params": params});
    sink.send(WsMessage::Text(msg.to_string().into())).await
}

async fn page_cdp<S>(sink: &mut S, page: &str, method: &str, params: Value, next_id: &mut u64) -> Result<(), S::Error>
where
    S: Sink<WsMessage> + Unpin,
{
    *next_id += 1;
    let msg = json!({"id": *next_id, "sessionId": page, "method": method, "params": params});
    sink.send(WsMessage::Text(msg.to_string().into())).await
}
