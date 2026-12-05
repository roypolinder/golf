//! The game socket. Laravel's Reverb speaks the Pusher protocol, which isn't made for 30 Hz
//! physics snapshots, so the game uses a plain WebSocket route next to Laravel's router.

use crate::game::Hub;
use crate::game::room::{C2S, Out, RoomMsg, Who};
use crate::store;
use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

static CONN_IDS: AtomicU64 = AtomicU64::new(1);

pub async fn handler(hub: Arc<Hub>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if let Ok(allowed) = std::env::var("ALLOWED_ORIGINS")
        && !allowed.trim().is_empty()
    {
        let origin = headers.get("origin").and_then(|o| o.to_str().ok()).unwrap_or("");
        if !allowed.split(',').any(|a| a.trim() == origin) {
            return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
        }
    }
    ws.max_message_size(4096).on_upgrade(move |socket| connection(socket, hub))
}

fn text(v: serde_json::Value) -> Message {
    Message::Text(Utf8Bytes::from(v.to_string()))
}

fn clean_name(s: &str) -> String {
    let n: String = s.chars().filter(|c| !c.is_control()).take(16).collect::<String>().trim().to_string();
    if n.is_empty() { "Golfer".into() } else { n }
}

fn clean_color(s: &str) -> String {
    if s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()) { s.to_lowercase() } else { "#ff4d6d".into() }
}

async fn connection(socket: WebSocket, hub: Arc<Hub>) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx): (Out, _) = mpsc::channel::<Message>(512);
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if sink.send(m).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let conn = CONN_IDS.fetch_add(1, Ordering::Relaxed);
    let mut who: Option<Who> = None;
    let mut room: Option<(mpsc::UnboundedSender<RoomMsg>, u32)> = None;
    let mut window = Instant::now();
    let mut count = 0u32;

    loop {
        let msg = match tokio::time::timeout(Duration::from_secs(60), stream.next()).await {
            Ok(Some(Ok(m))) => m,
            _ => break,
        };
        let raw = match msg {
            Message::Text(t) => t,
            Message::Close(_) => break,
            _ => continue,
        };
        // flood limit
        if window.elapsed() > Duration::from_secs(1) {
            window = Instant::now();
            count = 0;
        }
        count += 1;
        if count > 90 {
            break;
        }
        let Ok(msg) = serde_json::from_str::<C2S>(&raw) else { continue };
        match msg {
            C2S::Ping { c } => {
                let _ = tx.try_send(text(json!({"t": "pong", "c": c})));
            }
            C2S::Hello { token, name, color, skin, trail } => {
                let user = match token.filter(|t| !t.is_empty()) {
                    Some(t) => store::scope(async || store::user_by_token(&t).await).await.unwrap_or(None),
                    None => None,
                };
                let level = user.as_ref().map(|u| crate::game::room::level_for(u.xp)).unwrap_or(1);
                let skin = crate::http::allowed_skin(&skin, level);
                let trail = crate::http::allowed_trail(&trail, level);
                let w = match &user {
                    Some(u) => Who { user: user.clone(), name: u.username.clone(), color: clean_color(&color), skin, trail },
                    None => Who { user: None, name: clean_name(&name), color: clean_color(&color), skin, trail },
                };
                let _ = tx.try_send(text(json!({
                    "t": "hello", "user": user, "level": level, "draining": hub.draining.load(Ordering::Relaxed),
                })));
                who = Some(w);
            }
            C2S::Create { settings } => {
                let Some(w) = who.clone() else { continue };
                if let Some((r, pid)) = room.take() {
                    let _ = r.send(RoomMsg::Leave { pid, conn, quit: true });
                }
                match hub.create_room(settings).await {
                    Ok((_, rtx)) => room = join(&rtx, w, &tx, conn, None).await.map(|pid| (rtx, pid)),
                    Err(e) if e == "draining" => {
                        let _ = tx.try_send(text(json!({"t": "migrate"})));
                    }
                    Err(e) => {
                        let _ = tx.try_send(text(json!({"t": "err", "m": e})));
                    }
                }
            }
            C2S::Join { code, key } => {
                let Some(w) = who.clone() else { continue };
                if let Some((r, pid)) = room.take() {
                    let _ = r.send(RoomMsg::Leave { pid, conn, quit: true });
                }
                let mut tries = 0;
                loop {
                    match hub.find_room(&code).await {
                        Ok(rtx) => match join(&rtx, w.clone(), &tx, conn, key.clone()).await {
                            Some(pid) => {
                                room = Some((rtx, pid));
                                break;
                            }
                            None if tries < 3 => {
                                tries += 1;
                                tokio::time::sleep(Duration::from_millis(300)).await;
                            }
                            None => break,
                        },
                        Err(e) if e == "elsewhere" => {
                            // the room still runs on the previous version (deploy in progress)
                            let _ = tx.try_send(text(json!({"t": "elsewhere"})));
                            break;
                        }
                        Err(e) => {
                            let _ = tx.try_send(text(json!({"t": "err", "m": e, "code": "notfound"})));
                            break;
                        }
                    }
                }
            }
            C2S::Leave => {
                if let Some((r, pid)) = room.take() {
                    let _ = r.send(RoomMsg::Leave { pid, conn, quit: true });
                }
            }
            other => {
                if let Some((r, pid)) = &room
                    && r.send(RoomMsg::Input { pid: *pid, msg: other }).is_err()
                {
                    room = None;
                    let _ = tx.try_send(text(json!({"t": "migrate"})));
                }
            }
        }
    }
    if let Some((r, pid)) = room {
        let _ = r.send(RoomMsg::Leave { pid, conn, quit: false });
    }
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
}

async fn join(rtx: &mpsc::UnboundedSender<RoomMsg>, who: Who, tx: &Out, conn: u64, key: Option<String>) -> Option<u32> {
    let (reply, wait) = oneshot::channel();
    rtx.send(RoomMsg::Join { who, out: tx.clone(), conn, key, reply }).ok()?;
    match wait.await {
        Ok(Ok((pid, _key))) => Some(pid),
        Ok(Err(e)) if e == "retry" => None,
        Ok(Err(e)) => {
            let _ = tx.try_send(text(json!({"t": "err", "m": e})));
            None
        }
        Err(_) => None,
    }
}
