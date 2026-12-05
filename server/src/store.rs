//! Everything that touches PostgreSQL, through Laravel's query builder (`laravel::db::query!`).
//! Game rooms run outside HTTP requests, so they call these inside `scope(..)`, which gives them
//! the application context Laravel's helpers need.

use laravel::db;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

pub static APP: OnceLock<laravel::Application> = OnceLock::new();

pub type R<T> = Result<T, String>;

fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

/// Run database work from outside a request (game rooms, background tasks).
pub async fn scope<T>(f: impl AsyncFnOnce() -> T) -> T {
    APP.get().expect("app initialised").scope(f).await
}

pub fn hash_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------- users

#[derive(Clone, Debug, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub color: String,
    pub skin: String,
    pub trail: String,
    pub xp: i64,
}

fn user_from(row: &db::AnyRow) -> R<User> {
    Ok(User {
        id: row.try_get("id").map_err(e)?,
        username: row.try_get("username").map_err(e)?,
        color: row.try_get("color").map_err(e)?,
        skin: row.try_get("skin").map_err(e)?,
        trail: row.try_get("trail").map_err(e)?,
        xp: row.try_get("xp").map_err(e)?,
    })
}

pub async fn create_user(username: &str, password_hash: &str, color: &str) -> R<User> {
    let rows = db::query!(
        "INSERT INTO users (username, password_hash, color) VALUES ({username}, {password_hash}, {color})
         RETURNING id, username, color, skin, trail, xp"
    )
    .select()
    .await
    .map_err(|err| if db::is_unique_violation(&err) { "That name is taken.".to_string() } else { e(err) })?;
    user_from(rows.iter().next().ok_or("no row")?)
}

pub async fn user_with_password(username: &str) -> R<Option<(User, String)>> {
    let rows = db::query!(
        "SELECT id, username, color, skin, trail, xp, password_hash FROM users WHERE lower(username) = lower({username})"
    )
    .select()
    .await
    .map_err(e)?;
    match rows.iter().next() {
        Some(r) => Ok(Some((user_from(r)?, r.try_get("password_hash").map_err(e)?))),
        None => Ok(None),
    }
}

pub async fn create_token(user_id: i64) -> R<String> {
    let token = crate::game::rng::token_hex(32);
    let th = hash_token(&token);
    db::query!("INSERT INTO auth_tokens (user_id, token_hash) VALUES ({user_id}, {th})").insert().await.map_err(e)?;
    Ok(token)
}

pub async fn user_by_token(token: &str) -> R<Option<User>> {
    if token.len() != 64 {
        return Ok(None);
    }
    let th = hash_token(token);
    let rows = db::query!(
        "UPDATE auth_tokens SET last_used_at = now() FROM users
         WHERE auth_tokens.token_hash = {th} AND users.id = auth_tokens.user_id
         RETURNING users.id, users.username, users.color, users.skin, users.trail, users.xp"
    )
    .select()
    .await
    .map_err(e)?;
    rows.iter().next().map(user_from).transpose()
}

pub async fn delete_token(token: &str) -> R<()> {
    let th = hash_token(token);
    db::query!("DELETE FROM auth_tokens WHERE token_hash = {th}").delete().await.map_err(e)?;
    Ok(())
}

pub async fn update_cosmetics(user_id: i64, color: &str, skin: &str, trail: &str) -> R<()> {
    db::query!("UPDATE users SET color = {color}, skin = {skin}, trail = {trail} WHERE id = {user_id}")
        .update()
        .await
        .map_err(e)?;
    Ok(())
}

// ---------------------------------------------------------------- live rooms

pub enum RoomOwner {
    Free,
    /// Running on another live instance.
    Elsewhere,
    /// Released or stale: restore it from this snapshot.
    Restore(Value),
}

pub async fn room_owner(code: &str, instance: &str) -> R<RoomOwner> {
    let rows = db::query!(
        "SELECT instance, (heartbeat_at > now() - interval '20 seconds') AS fresh, snapshot::text AS snap
         FROM live_rooms WHERE code = {code}"
    )
    .select()
    .await
    .map_err(e)?;
    let Some(r) = rows.iter().next() else { return Ok(RoomOwner::Free) };
    let inst: String = r.try_get("instance").map_err(e)?;
    let fresh: bool = r.try_get("fresh").map_err(e)?;
    let snap: Option<String> = r.try_get("snap").map_err(e)?;
    if inst != instance && inst != "released" && fresh {
        return Ok(RoomOwner::Elsewhere);
    }
    Ok(match snap.and_then(|s| serde_json::from_str(&s).ok()) {
        Some(v) => RoomOwner::Restore(v),
        None => RoomOwner::Free,
    })
}

/// Take ownership of a code. Fails when another live instance holds it.
pub async fn claim_room(code: &str, instance: &str) -> R<bool> {
    let rows = db::query!(
        "INSERT INTO live_rooms (code, instance) VALUES ({code}, {instance})
         ON CONFLICT (code) DO UPDATE SET instance = EXCLUDED.instance, heartbeat_at = now()
         WHERE live_rooms.instance = EXCLUDED.instance OR live_rooms.instance = 'released'
            OR live_rooms.heartbeat_at < now() - interval '20 seconds'
         RETURNING code"
    )
    .select()
    .await
    .map_err(e)?;
    Ok(!rows.is_empty())
}

pub async fn heartbeat(codes: &[String], instance: &str) -> R<()> {
    let list = serde_json::to_string(codes).map_err(e)?;
    db::query!(
        "UPDATE live_rooms SET heartbeat_at = now()
         WHERE instance = {instance} AND code IN (SELECT jsonb_array_elements_text({list}::jsonb))"
    )
    .update()
    .await
    .map_err(e)?;
    Ok(())
}

pub async fn save_snapshot(code: &str, instance: &str, snap: &Value) -> R<()> {
    let s = snap.to_string();
    db::query!("UPDATE live_rooms SET snapshot = {s}::jsonb, heartbeat_at = now() WHERE code = {code} AND instance = {instance}")
        .update()
        .await
        .map_err(e)?;
    Ok(())
}

pub async fn release_room(code: &str, instance: &str) -> R<()> {
    db::query!("UPDATE live_rooms SET instance = 'released' WHERE code = {code} AND instance = {instance}")
        .update()
        .await
        .map_err(e)?;
    Ok(())
}

pub async fn delete_room(code: &str, instance: &str) -> R<()> {
    db::query!("DELETE FROM live_rooms WHERE code = {code} AND instance = {instance}").delete().await.map_err(e)?;
    Ok(())
}

pub async fn cleanup_rooms() -> R<()> {
    db::query!("DELETE FROM live_rooms WHERE heartbeat_at < now() - interval '6 hours'").delete().await.map_err(e)?;
    Ok(())
}

// ---------------------------------------------------------------- matches

#[derive(Clone, Debug, Serialize)]
pub struct MatchPlayerRec {
    pub user_id: Option<i64>,
    pub name: String,
    pub color: String,
    pub is_bot: bool,
    pub place: i32,
    pub points: i32,
    pub strokes: i32,
    pub holes_in_one: i32,
    pub powerups_used: i32,
    pub per_hole: Value,
    pub xp: i32,
}

#[derive(Clone, Debug)]
pub struct MatchRec {
    pub room_code: String,
    pub tournament: Option<(i64, i32)>,
    pub holes: i32,
    pub settings: Value,
    pub course: Value,
    pub started_unix: i64,
    pub players: Vec<MatchPlayerRec>,
}

pub fn xp_for(points: i32, place: i32, hio: i32) -> i32 {
    20 + points * 5 + if place == 1 { 60 } else { 0 } + hio * 30
}

/// Store a finished match, give XP, and update the tournament. Returns the match id and,
/// for a tournament, its standings.
pub async fn save_match(m: &MatchRec) -> R<(i64, Option<Value>)> {
    let tid = m.tournament.map(|t| t.0);
    let tround = m.tournament.map(|t| t.1);
    let holes = m.holes;
    let settings = m.settings.to_string();
    let course = m.course.to_string();
    let started = m.started_unix as f64;
    let players = m.players.clone();
    let room_code = m.room_code.clone();
    let result = db::transaction(async move |tx| {
        let rows = db::query!(
            tx,
            "INSERT INTO matches (room_code, tournament_id, tournament_round, holes, settings, course, started_at)
             VALUES ({room_code}, {tid}, {tround}, {holes}, {settings}::jsonb, {course}::jsonb, to_timestamp({started}))
             RETURNING id"
        )
        .select()
        .await?;
        let id: i64 = rows.iter().next().map(|r| r.try_get("id")).transpose()?.unwrap_or(0);
        for p in &players {
            let (uid, name, color, bot, place, points, strokes, hio, pu, xp) =
                (p.user_id, p.name.clone(), p.color.clone(), p.is_bot, p.place, p.points, p.strokes, p.holes_in_one, p.powerups_used, p.xp);
            let per_hole = p.per_hole.to_string();
            db::query!(
                tx,
                "INSERT INTO match_players (match_id, user_id, name, color, is_bot, place, points, strokes, holes_in_one, powerups_used, per_hole, xp_gained)
                 VALUES ({id}, {uid}, {name}, {color}, {bot}, {place}, {points}, {strokes}, {hio}, {pu}, {per_hole}::jsonb, {xp})"
            )
            .insert()
            .await?;
            if let Some(uid) = uid {
                let xp = xp as i64;
                db::query!(tx, "UPDATE users SET xp = xp + {xp} WHERE id = {uid}").update().await?;
                if let Some(tid) = tid {
                    let win = if place == 1 { 1 } else { 0 };
                    db::query!(
                        tx,
                        "UPDATE tournament_players SET points = points + {points}, wins = wins + {win}, strokes = strokes + {strokes}
                         WHERE tournament_id = {tid} AND user_id = {uid}"
                    )
                    .update()
                    .await?;
                }
            }
        }
        if let Some(tid) = tid {
            db::query!(tx, "UPDATE tournaments SET rounds_played = rounds_played + 1, status = 'running' WHERE id = {tid}")
                .update()
                .await?;
        }
        Ok(id)
    })
    .await
    .map_err(e)?;
    let standings = match tid {
        Some(tid) => Some(finish_tournament_round(tid).await?),
        None => None,
    };
    Ok((result, standings))
}

/// After a round: eliminate the last player (if enabled), finish the tournament when all rounds
/// are played, and return the standings.
async fn finish_tournament_round(tid: i64) -> R<Value> {
    let t = tournament_by_id(tid).await?.ok_or("tournament vanished")?;
    let played = t["rounds_played"].as_i64().unwrap_or(0);
    let rounds = t["rounds"].as_i64().unwrap_or(0);
    let elimination = t["elimination"].as_bool().unwrap_or(false);
    let alive: Vec<&Value> = t["players"].as_array().map(|a| a.iter().filter(|p| p["eliminated_round"].is_null()).collect()).unwrap_or_default();
    if elimination && played < rounds && alive.len() > 2 {
        if let Some(last) = alive.last() {
            let uid = last["user_id"].as_i64().unwrap_or(0);
            let round = played as i32;
            db::query!("UPDATE tournament_players SET eliminated_round = {round} WHERE tournament_id = {tid} AND user_id = {uid}")
                .update()
                .await
                .map_err(e)?;
        }
    }
    if played >= rounds {
        let winner = alive.first().and_then(|p| p["user_id"].as_i64());
        db::query!("UPDATE tournaments SET status = 'finished', finished_at = now(), winner_id = {winner} WHERE id = {tid}")
            .update()
            .await
            .map_err(e)?;
    }
    Ok(tournament_by_id(tid).await?.unwrap_or(Value::Null))
}

// ---------------------------------------------------------------- tournaments

pub async fn create_tournament(owner: i64, code: &str, name: &str, rounds: i32, elimination: bool, settings: &Value) -> R<i64> {
    let s = settings.to_string();
    let rows = db::query!(
        "INSERT INTO tournaments (code, name, owner_id, rounds, elimination, settings)
         VALUES ({code}, {name}, {owner}, {rounds}, {elimination}, {s}::jsonb) RETURNING id"
    )
    .select()
    .await
    .map_err(|err| if db::is_unique_violation(&err) { "code taken".to_string() } else { e(err) })?;
    let id: i64 = rows.iter().next().ok_or("no row")?.try_get("id").map_err(e)?;
    join_tournament(id, owner).await?;
    Ok(id)
}

pub async fn join_tournament(tid: i64, user_id: i64) -> R<()> {
    db::query!("INSERT INTO tournament_players (tournament_id, user_id) VALUES ({tid}, {user_id}) ON CONFLICT DO NOTHING")
        .insert()
        .await
        .map_err(e)?;
    Ok(())
}

fn tournament_json(r: &db::AnyRow) -> R<Value> {
    let settings: String = r.try_get("settings").map_err(e)?;
    Ok(json!({
        "id": r.try_get::<i64>("id").map_err(e)?,
        "code": r.try_get::<String>("code").map_err(e)?,
        "name": r.try_get::<String>("name").map_err(e)?,
        "owner_id": r.try_get::<i64>("owner_id").map_err(e)?,
        "owner": r.try_get::<String>("owner_name").map_err(e)?,
        "rounds": r.try_get::<i32>("rounds").map_err(e)?,
        "rounds_played": r.try_get::<i32>("rounds_played").map_err(e)?,
        "elimination": r.try_get::<bool>("elimination").map_err(e)?,
        "settings": serde_json::from_str::<Value>(&settings).unwrap_or(Value::Null),
        "status": r.try_get::<String>("status").map_err(e)?,
        "winner_id": r.try_get::<Option<i64>>("winner_id").map_err(e)?,
        "created": r.try_get::<f64>("created").map_err(e)?,
    }))
}

async fn tournament_players(tid: i64) -> R<Value> {
    let rows = db::query!(
        "SELECT tp.user_id, u.username, u.color, tp.points, tp.wins, tp.strokes, tp.eliminated_round
         FROM tournament_players tp JOIN users u ON u.id = tp.user_id
         WHERE tp.tournament_id = {tid}
         ORDER BY (tp.eliminated_round IS NULL) DESC, tp.eliminated_round DESC NULLS FIRST, tp.points DESC, tp.strokes ASC"
    )
    .select()
    .await
    .map_err(e)?;
    let mut out = vec![];
    for r in rows.iter() {
        out.push(json!({
            "user_id": r.try_get::<i64>("user_id").map_err(e)?,
            "name": r.try_get::<String>("username").map_err(e)?,
            "color": r.try_get::<String>("color").map_err(e)?,
            "points": r.try_get::<i32>("points").map_err(e)?,
            "wins": r.try_get::<i32>("wins").map_err(e)?,
            "strokes": r.try_get::<i32>("strokes").map_err(e)?,
            "eliminated_round": r.try_get::<Option<i32>>("eliminated_round").map_err(e)?,
        }));
    }
    Ok(Value::from(out))
}

pub async fn tournament_by_id(tid: i64) -> R<Option<Value>> {
    let rows = db::query!(
        "SELECT t.id, t.code, t.name, t.owner_id, t.rounds, t.rounds_played, t.elimination, t.settings::text AS settings, t.status,
            t.winner_id, extract(epoch from t.created_at)::float8 AS created, o.username AS owner_name
         FROM tournaments t JOIN users o ON o.id = t.owner_id WHERE t.id = {tid}"
    )
    .select()
    .await
    .map_err(e)?;
    let Some(r) = rows.iter().next() else { return Ok(None) };
    let mut t = tournament_json(r)?;
    t["players"] = tournament_players(tid).await?;
    Ok(Some(t))
}

/// The open (not finished) tournament with this code.
pub async fn tournament_by_code(code: &str) -> R<Option<Value>> {
    let rows = db::query!(
        "SELECT t.id, t.code, t.name, t.owner_id, t.rounds, t.rounds_played, t.elimination, t.settings::text AS settings, t.status,
            t.winner_id, extract(epoch from t.created_at)::float8 AS created, o.username AS owner_name
         FROM tournaments t JOIN users o ON o.id = t.owner_id WHERE t.code = {code} AND t.status <> 'finished'"
    )
    .select()
    .await
    .map_err(e)?;
    let Some(r) = rows.iter().next() else { return Ok(None) };
    let mut t = tournament_json(r)?;
    let tid = t["id"].as_i64().unwrap_or(0);
    t["players"] = tournament_players(tid).await?;
    Ok(Some(t))
}

pub async fn tournaments_for(user_id: i64) -> R<Value> {
    let rows = db::query!(
        "SELECT t.id, t.code, t.name, t.owner_id, t.rounds, t.rounds_played, t.elimination, t.settings::text AS settings, t.status,
            t.winner_id, extract(epoch from t.created_at)::float8 AS created, o.username AS owner_name
         FROM tournaments t JOIN users o ON o.id = t.owner_id
         WHERE t.id IN (SELECT tournament_id FROM tournament_players WHERE user_id = {user_id})
         ORDER BY (t.status = 'finished'), t.created_at DESC LIMIT 30"
    )
    .select()
    .await
    .map_err(e)?;
    let mut out = vec![];
    for r in rows.iter() {
        let mut t = tournament_json(r)?;
        let tid = t["id"].as_i64().unwrap_or(0);
        t["players"] = tournament_players(tid).await?;
        out.push(t);
    }
    Ok(Value::from(out))
}

// ---------------------------------------------------------------- profiles, history, leaderboard

pub async fn profile(username: &str) -> R<Option<Value>> {
    let rows = db::query!(
        "SELECT u.id, u.username, u.color, u.skin, u.trail, u.xp, extract(epoch from u.created_at)::float8 AS joined,
            COUNT(mp.match_id)::int8 AS games,
            COUNT(mp.match_id) FILTER (WHERE mp.place = 1)::int8 AS wins,
            COALESCE(SUM(mp.holes_in_one), 0)::int8 AS hio,
            COALESCE(SUM(mp.points), 0)::int8 AS points,
            COALESCE(SUM(mp.strokes), 0)::int8 AS strokes,
            COALESCE(SUM(m.holes), 0)::int8 AS holes,
            COALESCE(SUM(mp.powerups_used), 0)::int8 AS powerups,
            (SELECT COUNT(*) FROM tournaments t WHERE t.winner_id = u.id)::int8 AS trophies
         FROM users u
         LEFT JOIN match_players mp ON mp.user_id = u.id
         LEFT JOIN matches m ON m.id = mp.match_id
         WHERE lower(u.username) = lower({username})
         GROUP BY u.id"
    )
    .select()
    .await
    .map_err(e)?;
    let Some(r) = rows.iter().next() else { return Ok(None) };
    let id: i64 = r.try_get("id").map_err(e)?;
    let g = |k: &str| r.try_get::<i64>(k).unwrap_or(0);
    let history = rows_to_history(id).await?;
    Ok(Some(json!({
        "id": id,
        "username": r.try_get::<String>("username").map_err(e)?,
        "color": r.try_get::<String>("color").map_err(e)?,
        "skin": r.try_get::<String>("skin").map_err(e)?,
        "trail": r.try_get::<String>("trail").map_err(e)?,
        "xp": g("xp"),
        "joined": r.try_get::<f64>("joined").unwrap_or(0.0),
        "stats": {
            "games": g("games"), "wins": g("wins"), "holes_in_one": g("hio"), "points": g("points"),
            "strokes": g("strokes"), "holes": g("holes"), "powerups": g("powerups"), "trophies": g("trophies"),
        },
        "history": history,
    })))
}

async fn rows_to_history(user_id: i64) -> R<Value> {
    let rows = db::query!(
        "SELECT m.id, m.room_code, m.holes, m.tournament_id, m.tournament_round, extract(epoch from m.ended_at)::float8 AS ended,
            mp.place, mp.points, mp.strokes, mp.holes_in_one, mp.xp_gained,
            (SELECT COUNT(*) FROM match_players x WHERE x.match_id = m.id)::int8 AS players,
            (SELECT x.name FROM match_players x WHERE x.match_id = m.id AND x.place = 1 LIMIT 1) AS winner
         FROM match_players mp JOIN matches m ON m.id = mp.match_id
         WHERE mp.user_id = {user_id}
         ORDER BY m.id DESC LIMIT 40"
    )
    .select()
    .await
    .map_err(e)?;
    let mut out = vec![];
    for r in rows.iter() {
        out.push(json!({
            "id": r.try_get::<i64>("id").map_err(e)?,
            "code": r.try_get::<String>("room_code").map_err(e)?,
            "holes": r.try_get::<i32>("holes").map_err(e)?,
            "tournament_id": r.try_get::<Option<i64>>("tournament_id").map_err(e)?,
            "tournament_round": r.try_get::<Option<i32>>("tournament_round").map_err(e)?,
            "ended": r.try_get::<f64>("ended").map_err(e)?,
            "place": r.try_get::<i32>("place").map_err(e)?,
            "points": r.try_get::<i32>("points").map_err(e)?,
            "strokes": r.try_get::<i32>("strokes").map_err(e)?,
            "hio": r.try_get::<i32>("holes_in_one").map_err(e)?,
            "xp": r.try_get::<i32>("xp_gained").map_err(e)?,
            "players": r.try_get::<i64>("players").map_err(e)?,
            "winner": r.try_get::<Option<String>>("winner").map_err(e)?,
        }));
    }
    Ok(Value::from(out))
}

pub async fn match_detail(id: i64) -> R<Option<Value>> {
    let rows = db::query!(
        "SELECT id, room_code, holes, tournament_id, tournament_round, settings::text AS settings, course::text AS course,
            extract(epoch from started_at)::float8 AS started, extract(epoch from ended_at)::float8 AS ended
         FROM matches WHERE id = {id}"
    )
    .select()
    .await
    .map_err(e)?;
    let Some(r) = rows.iter().next() else { return Ok(None) };
    let players = db::query!(
        "SELECT mp.user_id, mp.name, mp.color, mp.is_bot, mp.place, mp.points, mp.strokes, mp.holes_in_one,
            mp.powerups_used, mp.per_hole::text AS per_hole, mp.xp_gained
         FROM match_players mp WHERE mp.match_id = {id} ORDER BY mp.place"
    )
    .select()
    .await
    .map_err(e)?;
    let mut ps = vec![];
    for p in players.iter() {
        let per: String = p.try_get("per_hole").map_err(e)?;
        ps.push(json!({
            "user_id": p.try_get::<Option<i64>>("user_id").map_err(e)?,
            "name": p.try_get::<String>("name").map_err(e)?,
            "color": p.try_get::<String>("color").map_err(e)?,
            "bot": p.try_get::<bool>("is_bot").map_err(e)?,
            "place": p.try_get::<i32>("place").map_err(e)?,
            "points": p.try_get::<i32>("points").map_err(e)?,
            "strokes": p.try_get::<i32>("strokes").map_err(e)?,
            "hio": p.try_get::<i32>("holes_in_one").map_err(e)?,
            "powerups": p.try_get::<i32>("powerups_used").map_err(e)?,
            "per_hole": serde_json::from_str::<Value>(&per).unwrap_or(Value::Null),
            "xp": p.try_get::<i32>("xp_gained").map_err(e)?,
        }));
    }
    let course: String = r.try_get("course").map_err(e)?;
    let settings: String = r.try_get("settings").map_err(e)?;
    Ok(Some(json!({
        "id": id,
        "code": r.try_get::<String>("room_code").map_err(e)?,
        "holes": r.try_get::<i32>("holes").map_err(e)?,
        "tournament_id": r.try_get::<Option<i64>>("tournament_id").map_err(e)?,
        "tournament_round": r.try_get::<Option<i32>>("tournament_round").map_err(e)?,
        "settings": serde_json::from_str::<Value>(&settings).unwrap_or(Value::Null),
        "course": serde_json::from_str::<Value>(&course).unwrap_or(Value::Null),
        "started": r.try_get::<f64>("started").map_err(e)?,
        "ended": r.try_get::<f64>("ended").map_err(e)?,
        "players": ps,
    })))
}

pub async fn leaderboard() -> R<Value> {
    let rows = db::query!(
        "SELECT u.username, u.color, u.xp,
            COUNT(mp.match_id)::int8 AS games,
            COUNT(mp.match_id) FILTER (WHERE mp.place = 1)::int8 AS wins,
            COALESCE(SUM(mp.holes_in_one), 0)::int8 AS hio,
            (SELECT COUNT(*) FROM tournaments t WHERE t.winner_id = u.id)::int8 AS trophies
         FROM users u LEFT JOIN match_players mp ON mp.user_id = u.id
         GROUP BY u.id
         ORDER BY wins DESC, u.xp DESC
         LIMIT 50"
    )
    .select()
    .await
    .map_err(e)?;
    let mut out = vec![];
    for r in rows.iter() {
        out.push(json!({
            "name": r.try_get::<String>("username").map_err(e)?,
            "color": r.try_get::<String>("color").map_err(e)?,
            "xp": r.try_get::<i64>("xp").map_err(e)?,
            "games": r.try_get::<i64>("games").map_err(e)?,
            "wins": r.try_get::<i64>("wins").map_err(e)?,
            "hio": r.try_get::<i64>("hio").map_err(e)?,
            "trophies": r.try_get::<i64>("trophies").map_err(e)?,
        }));
    }
    Ok(Value::from(out))
}
