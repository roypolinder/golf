//! HTTP API, registered as Laravel routes: accounts, profiles with match history, the
//! leaderboard and tournaments. The game itself runs over the WebSocket in `ws.rs`.

use crate::game::Hub;
use crate::game::room::{Settings, level_for};
use crate::store;
use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use laravel::routing::{Params, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub static HUB: OnceLock<Arc<Hub>> = OnceLock::new();

/// Ball skins and trails unlock with level.
pub const SKINS: [(&str, u32); 10] = [
    ("solid", 1),
    ("stripe", 1),
    ("dots", 2),
    ("star", 3),
    ("eight", 4),
    ("swirl", 5),
    ("galaxy", 7),
    ("gold", 10),
    ("rainbow", 12),
    ("diamond", 15),
];
pub const TRAILS: [(&str, u32); 9] = [
    ("none", 1),
    ("sparkle", 1),
    ("fire", 3),
    ("bubbles", 4),
    ("hearts", 6),
    ("rainbow", 8),
    ("lightning", 10),
    ("stars", 12),
    ("money", 15),
];

pub fn allowed_skin(s: &str, level: u32) -> String {
    SKINS.iter().find(|(n, l)| *n == s && *l <= level).map(|(n, _)| n.to_string()).unwrap_or_else(|| "solid".into())
}

pub fn allowed_trail(s: &str, level: u32) -> String {
    TRAILS.iter().find(|(n, l)| *n == s && *l <= level).map(|(n, _)| n.to_string()).unwrap_or_else(|| "none".into())
}

fn reply(status: StatusCode, v: Value) -> Response {
    (status, Json(v)).into_response()
}

fn ok(v: Value) -> Response {
    reply(StatusCode::OK, v)
}

fn err(status: StatusCode, m: &str) -> Response {
    reply(status, json!({"error": m}))
}

fn bearer(h: &HeaderMap) -> Option<String> {
    h.get("authorization")?.to_str().ok()?.strip_prefix("Bearer ").map(|s| s.trim().to_string())
}

async fn auth(h: &HeaderMap) -> Result<store::User, Response> {
    let Some(t) = bearer(h) else { return Err(err(StatusCode::UNAUTHORIZED, "Log in first.")) };
    match store::user_by_token(&t).await {
        Ok(Some(u)) => Ok(u),
        Ok(None) => Err(err(StatusCode::UNAUTHORIZED, "Your session expired, log in again.")),
        Err(e) => Err(server_error(e)),
    }
}

fn server_error(e: String) -> Response {
    eprintln!("api error: {e}");
    err(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong.")
}

/// Brute-force guard for logins: 12 attempts per 5 minutes per client address.
fn rate_limited(h: &HeaderMap) -> bool {
    static HITS: OnceLock<Mutex<HashMap<String, (Instant, u32)>>> = OnceLock::new();
    let ip = h
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .unwrap_or("local")
        .trim()
        .to_string();
    let mut m = HITS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if m.len() > 10_000 {
        m.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(300));
    }
    let e = m.entry(ip).or_insert((Instant::now(), 0));
    if e.0.elapsed() > Duration::from_secs(300) {
        *e = (Instant::now(), 0);
    }
    e.1 += 1;
    e.1 > 12
}

fn user_json(u: &store::User) -> Value {
    let level = level_for(u.xp);
    json!({
        "id": u.id, "username": u.username, "color": u.color, "skin": u.skin, "trail": u.trail, "xp": u.xp, "level": level,
        "nextLevelXp": (level as i64).pow(2) * 50, "levelXp": ((level as i64) - 1).pow(2) * 50,
    })
}

#[derive(Deserialize)]
struct Creds {
    username: String,
    password: String,
    #[serde(default)]
    color: String,
}

async fn register(headers: HeaderMap, Json(c): Json<Creds>) -> Response {
    if rate_limited(&headers) {
        return err(StatusCode::TOO_MANY_REQUESTS, "Too many attempts, wait a few minutes.");
    }
    let name = c.username.trim();
    if name.len() < 3 || name.len() > 16 || !name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Name: 3-16 letters, digits, _ or -.");
    }
    if c.password.len() < 6 || c.password.len() > 72 {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Password: at least 6 characters.");
    }
    let hash = match laravel::hash::make(&c.password).await {
        Ok(h) => h,
        Err(e) => return server_error(e.to_string()),
    };
    let color = if c.color.len() == 7 && c.color.starts_with('#') { c.color.clone() } else { "#ff4d6d".into() };
    let user = match store::create_user(name, hash.as_ref(), &color).await {
        Ok(u) => u,
        Err(e) if e.contains("taken") => return err(StatusCode::CONFLICT, "That name is taken."),
        Err(e) => return server_error(e),
    };
    match store::create_token(user.id).await {
        Ok(token) => ok(json!({"token": token, "user": user_json(&user)})),
        Err(e) => server_error(e),
    }
}

async fn login(headers: HeaderMap, Json(c): Json<Creds>) -> Response {
    if rate_limited(&headers) {
        return err(StatusCode::TOO_MANY_REQUESTS, "Too many attempts, wait a few minutes.");
    }
    let found = match store::user_with_password(c.username.trim()).await {
        Ok(f) => f,
        Err(e) => return server_error(e),
    };
    // always run bcrypt, so unknown names take as long as wrong passwords
    const DUMMY: &str = "$2y$12$0000000000000000000000u4Hj4b0P1F1R1l2n5r8iQ0nJ1d7W3pa";
    let hash = found.as_ref().map(|(_, h)| h.as_str()).unwrap_or(DUMMY);
    if !laravel::hash::check(&c.password, hash).await || found.is_none() {
        return err(StatusCode::UNAUTHORIZED, "Wrong name or password.");
    }
    let Some((user, _)) = found else { return err(StatusCode::UNAUTHORIZED, "Wrong name or password.") };
    match store::create_token(user.id).await {
        Ok(token) => ok(json!({"token": token, "user": user_json(&user)})),
        Err(e) => server_error(e),
    }
}

async fn logout(headers: HeaderMap) -> Response {
    if let Some(t) = bearer(&headers) {
        let _ = store::delete_token(&t).await;
    }
    ok(json!({"ok": true}))
}

async fn me(headers: HeaderMap) -> Response {
    let u = match auth(&headers).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    let profile = store::profile(&u.username).await.ok().flatten();
    ok(json!({"user": user_json(&u), "profile": profile}))
}

#[derive(Deserialize)]
struct Cosmetics {
    color: String,
    skin: String,
    trail: String,
}

async fn cosmetics(headers: HeaderMap, Json(c): Json<Cosmetics>) -> Response {
    let u = match auth(&headers).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    let level = level_for(u.xp);
    let color = if c.color.len() == 7 && c.color.starts_with('#') && c.color[1..].chars().all(|x| x.is_ascii_hexdigit()) {
        c.color.to_lowercase()
    } else {
        u.color.clone()
    };
    let (skin, trail) = (allowed_skin(&c.skin, level), allowed_trail(&c.trail, level));
    match store::update_cosmetics(u.id, &color, &skin, &trail).await {
        Ok(()) => ok(json!({"color": color, "skin": skin, "trail": trail})),
        Err(e) => server_error(e),
    }
}

async fn player(Params(name): Params<String>) -> Response {
    match store::profile(&name).await {
        Ok(Some(p)) => ok(p),
        Ok(None) => err(StatusCode::NOT_FOUND, "No player with that name."),
        Err(e) => server_error(e),
    }
}

async fn match_detail(Params(id): Params<i64>) -> Response {
    match store::match_detail(id).await {
        Ok(Some(m)) => ok(m),
        Ok(None) => err(StatusCode::NOT_FOUND, "Match not found."),
        Err(e) => server_error(e),
    }
}

async fn leaderboard() -> Response {
    match store::leaderboard().await {
        Ok(v) => ok(json!({"players": v})),
        Err(e) => server_error(e),
    }
}

async fn my_tournaments(headers: HeaderMap) -> Response {
    let u = match auth(&headers).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    match store::tournaments_for(u.id).await {
        Ok(v) => ok(json!({"tournaments": v})),
        Err(e) => server_error(e),
    }
}

#[derive(Deserialize)]
struct NewTournament {
    name: String,
    rounds: i32,
    #[serde(default)]
    elimination: bool,
    #[serde(default)]
    settings: Settings,
}

async fn create_tournament(headers: HeaderMap, Json(t): Json<NewTournament>) -> Response {
    let u = match auth(&headers).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    let name: String = t.name.chars().filter(|c| !c.is_control()).take(40).collect::<String>().trim().to_string();
    if name.is_empty() {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Give the tournament a name.");
    }
    let rounds = t.rounds.clamp(1, 10);
    let settings = serde_json::to_value(t.settings.sanitize()).unwrap_or(Value::Null);
    let Some(hub) = HUB.get() else { return server_error("hub missing".into()) };
    for _ in 0..10 {
        let code = Hub::random_code();
        match store::room_owner(&code, &hub.instance).await {
            Ok(store::RoomOwner::Free) => {}
            _ => continue,
        }
        match store::create_tournament(u.id, &code, &name, rounds, t.elimination, &settings).await {
            Ok(_) => {
                return match store::tournament_by_code(&code).await {
                    Ok(Some(t)) => ok(t),
                    Ok(None) => server_error("created tournament missing".into()),
                    Err(e) => server_error(e),
                };
            }
            Err(e) if e == "code taken" => continue,
            Err(e) => return server_error(e),
        }
    }
    server_error("no free tournament code".into())
}

async fn tournament(Params(code): Params<String>) -> Response {
    match store::tournament_by_code(&code.to_uppercase()).await {
        Ok(Some(t)) => ok(t),
        Ok(None) => err(StatusCode::NOT_FOUND, "No open tournament with that code."),
        Err(e) => server_error(e),
    }
}

async fn join_tournament(headers: HeaderMap, Params(code): Params<String>) -> Response {
    let u = match auth(&headers).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    let t = match store::tournament_by_code(&code.to_uppercase()).await {
        Ok(Some(t)) => t,
        Ok(None) => return err(StatusCode::NOT_FOUND, "No open tournament with that code."),
        Err(e) => return server_error(e),
    };
    let already = t["players"].as_array().map(|ps| ps.iter().any(|p| p["user_id"].as_i64() == Some(u.id))).unwrap_or(false);
    if !already && t["rounds_played"].as_i64().unwrap_or(0) > 0 {
        return err(StatusCode::CONFLICT, "This tournament already started. You can still watch.");
    }
    if !already && t["players"].as_array().map(|p| p.len()).unwrap_or(0) >= 8 {
        return err(StatusCode::CONFLICT, "This tournament is full (8 players).");
    }
    let tid = t["id"].as_i64().unwrap_or(0);
    if let Err(e) = store::join_tournament(tid, u.id).await {
        return server_error(e);
    }
    match store::tournament_by_code(&code.to_uppercase()).await {
        Ok(Some(t)) => ok(t),
        _ => server_error("tournament vanished".into()),
    }
}

async fn status() -> Response {
    let hub = HUB.get();
    ok(json!({
        "rooms": hub.map(|h| h.room_count()).unwrap_or(0),
        "draining": hub.map(|h| h.draining.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false),
        "instance": hub.map(|h| h.instance.clone()),
        "unlocks": {"skins": SKINS.iter().map(|(n, l)| json!({"id": n, "level": l})).collect::<Vec<_>>(),
                    "trails": TRAILS.iter().map(|(n, l)| json!({"id": n, "level": l})).collect::<Vec<_>>()},
    }))
}

async fn index() -> Response {
    // read per request (1-2 KB): a rebuilt client is picked up without a restart
    let html = std::fs::read_to_string("public/index.html").unwrap_or_else(|_| "<h1>Build the client first: cd client && npm run build</h1>".into());
    (
        [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-cache")],
        html,
    )
        .into_response()
}

pub fn routes(route: &mut Router) {
    route.get("/", index);
    route.get("/t/{code}", |_: Params<String>| index());
    route.get("/r/{code}", |_: Params<String>| index());
    route.get("/api/status", status);
    route.post("/api/register", register);
    route.post("/api/login", login);
    route.post("/api/logout", logout);
    route.get("/api/me", me);
    route.post("/api/me/cosmetics", cosmetics);
    route.get("/api/players/{name}", player);
    route.get("/api/matches/{id}", match_detail);
    route.get("/api/leaderboard", leaderboard);
    route.get("/api/tournaments", my_tournaments);
    route.post("/api/tournaments", create_tournament);
    route.get("/api/tournaments/{code}", tournament);
    route.post("/api/tournaments/{code}/join", join_tournament);
}
