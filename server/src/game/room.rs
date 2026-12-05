//! One room: lobby, match flow, the 120 Hz simulation, powerups, bots, scoring, and the snapshots
//! that let a room survive a deploy or a crash. Each room runs in its own task and owns all of its
//! state; connections talk to it through a channel, so there are no locks in the game loop.

use super::bot;
use super::course::{self, GenOpts, THEMES};
use super::map::Map;
use super::physics::{self, Ball, DT, Dynamic, Ev, Mine, Rules};
use super::powerup::Pu;
use super::rng::{Rng, os_u64, token_hex};
use super::Hub;
use crate::store;
use axum::extract::ws::{Message, Utf8Bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

pub type Out = mpsc::Sender<Message>;

const INTRO: f64 = 2.2;
const MAX_STROKES: u32 = 10;
const RESULTS_SECS: f64 = 7.0;
const MAX_PLAYERS: usize = 8;
const RESUME_GRACE: Duration = Duration::from_secs(90);
const EMPTY_CLOSE: Duration = Duration::from_secs(45);
const POINTS: [i32; 8] = [10, 8, 6, 5, 4, 3, 2, 1];

const BOT_NAMES: [&str; 10] = [
    "Bogey Bot", "Putt-o-Tron", "Sir Slice", "Lady Lob", "Chip", "Captain Caddy", "Mulligan Mike", "Eagle Eye", "Dr. Divot",
    "Wedge Wizard",
];

// ---------------------------------------------------------------- protocol

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub holes: u32,
    /// off | normal | chaos
    pub powerups: String,
    /// off | some | always
    pub mutators: String,
    /// mix, or one theme
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { holes: 6, powerups: "normal".into(), mutators: "some".into(), theme: "mix".into() }
    }
}

impl Settings {
    pub fn sanitize(mut self) -> Self {
        self.holes = match self.holes {
            0..=3 => 3,
            4..=6 => 6,
            7..=9 => 9,
            10..=12 => 12,
            _ => 18,
        };
        if !["off", "normal", "chaos"].contains(&self.powerups.as_str()) {
            self.powerups = "normal".into();
        }
        if !["off", "some", "always"].contains(&self.mutators.as_str()) {
            self.mutators = "some".into();
        }
        if self.theme != "mix" && !THEMES.contains(&self.theme.as_str()) {
            self.theme = "mix".into();
        }
        self
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum C2S {
    Hello {
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        name: String,
        #[serde(default)]
        color: String,
        #[serde(default)]
        skin: String,
        #[serde(default)]
        trail: String,
    },
    Create {
        #[serde(default)]
        settings: Settings,
    },
    Join {
        code: String,
        #[serde(default)]
        key: Option<String>,
    },
    Leave,
    Settings {
        settings: Settings,
    },
    AddBot {
        #[serde(default)]
        level: u8,
    },
    Kick {
        id: u32,
    },
    Start,
    Lobby,
    Shot {
        a: f64,
        p: f64,
    },
    Aim {
        a: f64,
        p: f64,
    },
    Use,
    Emote {
        e: u8,
    },
    Ping {
        c: f64,
    },
}

#[derive(Clone, Debug)]
pub struct Who {
    pub user: Option<store::User>,
    pub name: String,
    pub color: String,
    pub skin: String,
    pub trail: String,
}

pub enum RoomMsg {
    Join { who: Who, out: Out, conn: u64, key: Option<String>, reply: oneshot::Sender<Result<(u32, String), String>> },
    Leave { pid: u32, conn: u64, quit: bool },
    Input { pid: u32, msg: C2S },
    HoleReady { idx: usize, map: Arc<Map> },
    BotPlan { pid: u32, hole: usize, shot: bot::Shot },
    Saved { match_id: i64, tournament: Option<Value> },
    Drain,
    Shutdown(oneshot::Sender<()>),
}

pub fn level_for(xp: i64) -> u32 {
    ((xp.max(0) as f64 / 50.0).sqrt().floor() as u32) + 1
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, Debug, Default)]
struct Fx {
    frozen: f64,
    ice: f64,
    drunk: f64,
    ink: f64,
    tiny: f64,
    big_cup: f64,
    big_ball: f64,
    guide: f64,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Next {
    rocket: bool,
    ghost: bool,
    magnet: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct HoleRes {
    strokes: u32,
    points: i32,
    par: u32,
    dnf: bool,
}

struct Player {
    id: u32,
    key: String,
    name: String,
    color: String,
    skin: String,
    trail: String,
    user_id: Option<i64>,
    level: u32,
    bot: Option<u8>,
    out: Option<Out>,
    conn: u64,
    left_at: Option<Instant>,
    spectator: bool,
    // match totals
    total: i32,
    strokes_total: i32,
    hio: i32,
    pu_used: i32,
    per_hole: Vec<HoleRes>,
    // current hole
    ball: Option<usize>,
    strokes: u32,
    done: bool,
    dnf: bool,
    finish_t: f64,
    held: Option<Pu>,
    fx: Fx,
    next: Next,
    armed: bool,
    aim: Option<(f64, f64, f64)>,
    prev: Option<(f64, f64)>,
    last_emote: Option<Instant>,
    last_guide: f64,
    bot_plan: Option<(f64, f64, f64)>,
    bot_thinking: bool,
}

impl Player {
    fn new(id: u32, who: &Who) -> Self {
        Self {
            id,
            key: token_hex(12),
            name: who.name.clone(),
            color: who.color.clone(),
            skin: who.skin.clone(),
            trail: who.trail.clone(),
            user_id: who.user.as_ref().map(|u| u.id),
            level: who.user.as_ref().map(|u| level_for(u.xp)).unwrap_or(1),
            bot: None,
            out: None,
            conn: 0,
            left_at: None,
            spectator: false,
            total: 0,
            strokes_total: 0,
            hio: 0,
            pu_used: 0,
            per_hole: vec![],
            ball: None,
            strokes: 0,
            done: false,
            dnf: false,
            finish_t: 0.0,
            held: None,
            fx: Fx::default(),
            next: Next::default(),
            armed: false,
            aim: None,
            prev: None,
            last_emote: None,
            last_guide: -10.0,
            bot_plan: None,
            bot_thinking: false,
        }
    }

    fn online(&self) -> bool {
        self.bot.is_some() || self.out.is_some()
    }

    fn reset_hole(&mut self) {
        self.ball = None;
        self.strokes = 0;
        self.done = false;
        self.dnf = false;
        self.finish_t = 0.0;
        self.fx = Fx::default();
        self.next = Next::default();
        self.armed = false;
        self.aim = None;
        self.prev = None;
        self.bot_plan = None;
        self.bot_thinking = false;
    }
}

struct Hole {
    idx: usize,
    map: Arc<Map>,
    rules: Rules,
    mutators: Vec<&'static str>,
    t: f64,
    acc: f64,
    balls: Vec<Ball>,
    owners: Vec<u32>,
    dynm: Dynamic,
    box_respawn: Vec<f64>,
    deadline: f64,
    first_done: bool,
    next_mine: u32,
    last_snap: f64,
    ended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Lobby,
    Loading,
    Playing,
    Results,
    Final,
}

pub struct Room {
    code: String,
    hub: Arc<Hub>,
    me: mpsc::UnboundedSender<RoomMsg>,
    settings: Settings,
    players: Vec<Player>,
    host: u32,
    next_id: u32,
    phase: Phase,
    phase_until: Option<Instant>,
    hole: Option<Hole>,
    hole_idx: usize,
    match_seed: u64,
    match_started: i64,
    course_log: Vec<Value>,
    pregen: Option<(usize, Arc<Map>)>,
    generating: Option<usize>,
    tournament: Option<Value>,
    rng: Rng,
    status_dirty: bool,
    last_status: f64,
    events: Vec<Value>,
    empty_since: Option<Instant>,
    draining: bool,
    closing: bool,
    last_result: Option<Value>,
}

fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn hole_seed(match_seed: u64, idx: usize) -> u64 {
    let mut r = Rng::new(match_seed ^ (idx as u64).wrapping_mul(0xA24B_AED4_963E_E407));
    r.next_u64()
}

/// Mutators for a hole, from its seed (so a restored room gets the same ones).
fn pick_mutators(seed: u64, mode: &str) -> Vec<&'static str> {
    let mut r = Rng::new(seed ^ 0x5151);
    let all = ["low_gravity", "ice_rink", "big_balls", "moving_cup", "frenzy", "bumper_cars", "fog", "wind", "night", "mega_cup"];
    let n = match mode {
        "off" => 0,
        "always" => 1 + r.int(0, 1) as usize,
        _ => {
            if r.chance(0.4) {
                1
            } else {
                0
            }
        }
    };
    let mut list = all.to_vec();
    r.shuffle(&mut list);
    list.truncate(n);
    list
}

fn rules_for(mutators: &[&str], seed: u64, theme: &str) -> Rules {
    let mut rules = Rules::default();
    if theme == "space" {
        rules.gravity = 11.0;
    }
    let mut r = Rng::new(seed ^ 0x77);
    for m in mutators {
        match *m {
            "low_gravity" => rules.gravity = 7.0,
            "ice_rink" => rules.ice_all = true,
            "bumper_cars" => rules.ball_e = 1.6,
            "mega_cup" => rules.cup_r *= 1.7,
            "wind" => {
                let a = r.range(0.0, std::f64::consts::TAU);
                let s = r.range(0.6, 1.1);
                rules.wind = (a.cos() * s, a.sin() * s);
            }
            _ => {}
        }
    }
    rules
}

impl Room {
    pub fn new(code: String, hub: Arc<Hub>, me: mpsc::UnboundedSender<RoomMsg>, settings: Settings, tournament: Option<Value>) -> Self {
        Self {
            code,
            hub,
            me,
            settings: settings.sanitize(),
            players: vec![],
            host: 0,
            next_id: 1,
            phase: Phase::Lobby,
            phase_until: None,
            hole: None,
            hole_idx: 0,
            match_seed: os_u64(),
            match_started: unix_now(),
            course_log: vec![],
            pregen: None,
            generating: None,
            tournament,
            rng: Rng::new(os_u64()),
            status_dirty: true,
            last_status: 0.0,
            events: vec![],
            empty_since: Some(Instant::now()),
            draining: false,
            closing: false,
            last_result: None,
        }
    }

    // ------------------------------------------------------------ snapshots (deploys, crashes)

    pub fn snapshot(&self) -> Value {
        json!({
            "settings": self.settings,
            "host_key": self.players.iter().find(|p| p.id == self.host).map(|p| p.key.clone()),
            "phase": match self.phase { Phase::Loading | Phase::Playing | Phase::Results => "match", _ => "lobby" },
            "hole_idx": self.hole_idx,
            "match_seed": self.match_seed.to_string(),
            "match_started": self.match_started,
            "course_log": self.course_log,
            "tournament_id": self.tournament.as_ref().and_then(|t| t["id"].as_i64()),
            "players": self.players.iter().map(|p| json!({
                "key": p.key, "name": p.name, "color": p.color, "skin": p.skin, "trail": p.trail,
                "user_id": p.user_id, "level": p.level, "bot": p.bot, "spectator": p.spectator,
                "total": p.total, "strokes_total": p.strokes_total, "hio": p.hio, "pu_used": p.pu_used,
                "per_hole": p.per_hole,
            })).collect::<Vec<_>>(),
        })
    }

    pub fn restore(&mut self, snap: &Value, tournament: Option<Value>) {
        if let Ok(s) = serde_json::from_value::<Settings>(snap["settings"].clone()) {
            self.settings = s.sanitize();
        }
        self.tournament = tournament;
        let host_key = snap["host_key"].as_str().unwrap_or("").to_string();
        for ps in snap["players"].as_array().cloned().unwrap_or_default() {
            let who = Who {
                user: None,
                name: ps["name"].as_str().unwrap_or("Player").into(),
                color: ps["color"].as_str().unwrap_or("#ffffff").into(),
                skin: ps["skin"].as_str().unwrap_or("solid").into(),
                trail: ps["trail"].as_str().unwrap_or("none").into(),
            };
            let mut p = Player::new(self.next_id, &who);
            self.next_id += 1;
            p.key = ps["key"].as_str().unwrap_or("").into();
            p.user_id = ps["user_id"].as_i64();
            p.level = ps["level"].as_u64().unwrap_or(1) as u32;
            p.bot = ps["bot"].as_u64().map(|b| b as u8);
            p.spectator = ps["spectator"].as_bool().unwrap_or(false);
            p.total = ps["total"].as_i64().unwrap_or(0) as i32;
            p.strokes_total = ps["strokes_total"].as_i64().unwrap_or(0) as i32;
            p.hio = ps["hio"].as_i64().unwrap_or(0) as i32;
            p.pu_used = ps["pu_used"].as_i64().unwrap_or(0) as i32;
            p.per_hole = serde_json::from_value(ps["per_hole"].clone()).unwrap_or_default();
            if p.bot.is_none() {
                p.left_at = Some(Instant::now());
            }
            if p.key == host_key {
                self.host = p.id;
            }
            self.players.push(p);
        }
        if snap["phase"] == "match" {
            self.match_seed = snap["match_seed"].as_str().and_then(|s| s.parse().ok()).unwrap_or(self.match_seed);
            self.match_started = snap["match_started"].as_i64().unwrap_or(self.match_started);
            self.course_log = snap["course_log"].as_array().cloned().unwrap_or_default();
            self.hole_idx = snap["hole_idx"].as_u64().unwrap_or(0) as usize;
            // results of the interrupted hole are dropped: everyone replays it
            for p in &mut self.players {
                while p.per_hole.len() > self.hole_idx {
                    if let Some(h) = p.per_hole.pop() {
                        p.total -= h.points;
                        p.strokes_total -= h.strokes as i32;
                    }
                }
            }
            self.course_log.truncate(self.hole_idx);
            self.begin_loading(self.hole_idx);
        }
    }

    fn save_snapshot(&self) {
        let (code, inst, snap) = (self.code.clone(), self.hub.instance.clone(), self.snapshot());
        tokio::spawn(async move {
            if let Err(err) = store::scope(async || store::save_snapshot(&code, &inst, &snap).await).await {
                eprintln!("snapshot {code}: {err}");
            }
        });
    }

    // ------------------------------------------------------------ messaging

    fn send_to(&self, pid: u32, v: &Value) {
        if let Some(p) = self.players.iter().find(|p| p.id == pid)
            && let Some(out) = &p.out
        {
            let _ = out.try_send(Message::Text(Utf8Bytes::from(v.to_string())));
        }
    }

    fn broadcast(&self, v: &Value) {
        let msg = Message::Text(Utf8Bytes::from(v.to_string()));
        for p in &self.players {
            if let Some(out) = &p.out {
                let _ = out.try_send(msg.clone());
            }
        }
    }

    fn room_state(&self) -> Value {
        json!({
            "t": "room",
            "code": self.code,
            "host": self.host,
            "phase": match self.phase {
                Phase::Lobby => "lobby", Phase::Loading => "loading", Phase::Playing => "playing",
                Phase::Results => "results", Phase::Final => "final",
            },
            "settings": self.settings,
            "holeIdx": self.hole_idx,
            "draining": self.draining,
            "tournament": self.tournament,
            "players": self.players.iter().map(|p| json!({
                "id": p.id, "name": p.name, "color": p.color, "skin": p.skin, "trail": p.trail,
                "bot": p.bot, "level": p.level, "online": p.online(), "spectator": p.spectator,
                "total": p.total, "user": p.user_id.is_some(),
            })).collect::<Vec<_>>(),
        })
    }

    fn push_room(&self) {
        self.broadcast(&self.room_state());
    }

    fn ev(&mut self, v: Value) {
        self.events.push(v);
    }

    // ------------------------------------------------------------ messages in

    pub fn handle(&mut self, msg: RoomMsg) {
        match msg {
            RoomMsg::Join { who, out, conn, key, reply } => {
                let r = self.join(who, out, conn, key);
                let _ = reply.send(r);
            }
            RoomMsg::Leave { pid, conn, quit } => self.leave(pid, conn, quit),
            RoomMsg::Input { pid, msg } => self.input(pid, msg),
            RoomMsg::HoleReady { idx, map } => {
                self.generating = None;
                if self.phase == Phase::Loading && idx == self.hole_idx {
                    self.start_hole(map);
                } else if idx == self.hole_idx + 1 {
                    self.pregen = Some((idx, map));
                }
            }
            RoomMsg::BotPlan { pid, hole, shot } => self.bot_plan(pid, hole, shot),
            RoomMsg::Saved { match_id, tournament } => {
                if tournament.is_some() {
                    self.tournament = tournament.clone();
                }
                self.broadcast(&json!({"t": "saved", "matchId": match_id, "tournament": tournament}));
                self.push_room();
            }
            RoomMsg::Drain => {
                self.draining = true;
                self.push_room();
            }
            RoomMsg::Shutdown(done) => {
                self.migrate();
                let _ = done.send(());
            }
        }
    }

    fn join(&mut self, who: Who, out: Out, conn: u64, key: Option<String>) -> Result<(u32, String), String> {
        // resume an existing seat
        if let Some(k) = key.filter(|k| !k.is_empty())
            && let Some(p) = self.players.iter_mut().find(|p| p.key == k && p.bot.is_none())
        {
            p.out = Some(out);
            p.conn = conn;
            p.left_at = None;
            if let Some(u) = &who.user {
                p.user_id = Some(u.id);
                p.level = level_for(u.xp);
            }
            let (id, key) = (p.id, p.key.clone());
            self.empty_since = None;
            self.after_join(id);
            return Ok((id, key));
        }
        // a logged-in user rejoining from another tab takes over their seat
        if let Some(u) = &who.user
            && let Some(p) = self.players.iter_mut().find(|p| p.user_id == Some(u.id))
        {
            if let Some(old) = p.out.take() {
                let _ = old.try_send(Message::Text(Utf8Bytes::from(json!({"t":"err","m":"You joined from another tab."}).to_string())));
            }
            p.out = Some(out);
            p.conn = conn;
            p.left_at = None;
            let (id, key) = (p.id, p.key.clone());
            self.empty_since = None;
            self.after_join(id);
            return Ok((id, key));
        }
        let active = self.players.iter().filter(|p| !p.spectator).count();
        let mut spectator = active >= MAX_PLAYERS;
        if let Some(t) = &self.tournament {
            let uid = who.user.as_ref().map(|u| u.id);
            let entry = t["players"].as_array().and_then(|ps| ps.iter().find(|p| p["user_id"].as_i64() == uid && uid.is_some()));
            match entry {
                Some(e) => spectator |= !e["eliminated_round"].is_null(),
                None => spectator = true,
            }
        }
        if spectator && self.players.len() >= MAX_PLAYERS + 8 {
            return Err("This room is full.".into());
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut p = Player::new(id, &who);
        p.out = Some(out);
        p.conn = conn;
        p.spectator = spectator;
        // everyone gets their own ball color: if it's taken, pick the nearest free one
        const PALETTE: [&str; 12] = ["#ff4d6d", "#ff9f1c", "#ffd166", "#06d6a0", "#2ec4b6", "#118ab2", "#4361ee", "#8338ec", "#f72585", "#ffffff", "#adb5bd", "#3a3a3a"];
        if self.players.iter().any(|q| q.color.eq_ignore_ascii_case(&p.color))
            && let Some(free) = PALETTE.iter().find(|c| !self.players.iter().any(|q| q.color.eq_ignore_ascii_case(c)))
        {
            p.color = free.to_string();
        }
        // keep names unique in the room
        let base = p.name.clone();
        let mut n = 2;
        while self.players.iter().any(|q| q.name.eq_ignore_ascii_case(&p.name)) {
            p.name = format!("{base} {n}");
            n += 1;
        }
        let key = p.key.clone();
        self.players.push(p);
        let owner_id = self.tournament.as_ref().and_then(|t| t["owner_id"].as_i64());
        let is_owner = owner_id.is_some() && who.user.as_ref().map(|u| u.id) == owner_id;
        if self.host == 0 || !self.players.iter().any(|q| q.id == self.host && q.out.is_some()) || is_owner {
            self.host = id;
        }
        self.empty_since = None;
        self.ev(json!({"k": "join", "id": id}));
        self.after_join(id);
        if !matches!(self.phase, Phase::Loading | Phase::Playing | Phase::Results) {
            self.save_snapshot();
        }
        Ok((id, key))
    }

    fn after_join(&mut self, id: u32) {
        if let Some(p) = self.players.iter().find(|p| p.id == id) {
            self.send_to(id, &json!({"t": "joined", "id": id, "key": p.key}));
        }
        self.push_room();
        if let Some(h) = &self.hole
            && matches!(self.phase, Phase::Playing | Phase::Results)
        {
            self.send_to(id, &self.hole_msg(h));
        }
        if self.phase == Phase::Results
            && let Some(r) = &self.last_result
        {
            self.send_to(id, r);
        }
        if self.phase == Phase::Final
            && let Some(r) = &self.last_result
        {
            self.send_to(id, r);
        }
        self.status_dirty = true;
    }

    fn leave(&mut self, pid: u32, conn: u64, quit: bool) {
        let phase = self.phase;
        let Some(i) = self.players.iter().position(|p| p.id == pid) else { return };
        if self.players[i].conn != conn && !quit {
            return;
        }
        self.players[i].out = None;
        if quit && phase == Phase::Lobby {
            self.players.remove(i);
        } else {
            self.players[i].left_at = Some(Instant::now());
            if quit {
                // quitting mid-match: give up the hole
                self.players[i].left_at = Some(Instant::now() - RESUME_GRACE);
            }
        }
        self.fix_host();
        self.push_room();
        self.status_dirty = true;
    }

    fn fix_host(&mut self) {
        if self.players.iter().any(|p| p.id == self.host && p.out.is_some()) {
            return;
        }
        if let Some(p) = self.players.iter().find(|p| p.out.is_some() && p.bot.is_none()) {
            self.host = p.id;
        }
    }

    fn input(&mut self, pid: u32, msg: C2S) {
        let is_host = pid == self.host;
        match msg {
            C2S::Settings { settings } if is_host && self.phase == Phase::Lobby && self.tournament.is_none() => {
                self.settings = settings.sanitize();
                self.push_room();
                self.save_snapshot();
            }
            C2S::AddBot { level } if is_host && matches!(self.phase, Phase::Lobby | Phase::Final) => {
                if self.players.iter().filter(|p| !p.spectator).count() >= MAX_PLAYERS || self.tournament.is_some() {
                    return;
                }
                let used: Vec<String> = self.players.iter().map(|p| p.name.clone()).collect();
                let name = BOT_NAMES.iter().find(|n| !used.contains(&n.to_string())).unwrap_or(&"Bot").to_string();
                let colors = ["#ffd166", "#06d6a0", "#118ab2", "#f72585", "#8338ec", "#ff9f1c", "#2ec4b6", "#4361ee"];
                let start = self.rng.int(0, 7) as usize;
                let color = (0..8)
                    .map(|k| colors[(start + k) % 8])
                    .find(|c| !self.players.iter().any(|q| q.color.eq_ignore_ascii_case(c)))
                    .unwrap_or(colors[start])
                    .to_string();
                let skins = ["solid", "stripe", "dots", "star", "eight"];
                let skin = skins[self.rng.int(0, 4) as usize].to_string();
                let who = Who { user: None, name, color, skin, trail: "sparkle".into() };
                let mut p = Player::new(self.next_id, &who);
                self.next_id += 1;
                p.bot = Some(level.clamp(1, 3));
                p.level = 1 + level as u32 * 3;
                self.players.push(p);
                self.push_room();
                self.save_snapshot();
            }
            C2S::Kick { id } if is_host && id != pid => {
                if let Some(i) = self.players.iter().position(|p| p.id == id) {
                    if let Some(out) = &self.players[i].out {
                        let _ = out.try_send(Message::Text(Utf8Bytes::from(json!({"t":"kicked"}).to_string())));
                    }
                    self.players.remove(i);
                    self.push_room();
                    self.save_snapshot();
                }
            }
            C2S::Start if is_host && matches!(self.phase, Phase::Lobby | Phase::Final) => self.start_match(),
            C2S::Lobby if is_host && self.phase == Phase::Final => {
                self.phase = Phase::Lobby;
                self.hole = None;
                self.push_room();
            }
            C2S::Shot { a, p } => self.shoot(pid, a, p),
            C2S::Aim { a, p } => self.aim(pid, a, p),
            C2S::Use => self.use_powerup(pid),
            C2S::Emote { e } => {
                if let Some(p) = self.players.iter_mut().find(|p| p.id == pid)
                    && p.last_emote.map(|l| l.elapsed() > Duration::from_millis(800)).unwrap_or(true)
                {
                    p.last_emote = Some(Instant::now());
                    self.broadcast(&json!({"t": "emote", "id": pid, "e": e.min(15)}));
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ match flow

    fn start_match(&mut self) {
        if let Some(t) = &self.tournament {
            if t["status"] == "finished" {
                self.broadcast(&json!({"t":"err","m":"This tournament is finished."}));
                return;
            }
            if let Ok(s) = serde_json::from_value::<Settings>(t["settings"].clone()) {
                self.settings = s.sanitize();
            }
        }
        if !self.players.iter().any(|p| !p.spectator) {
            return;
        }
        // drop players that never came back
        self.players.retain(|p| p.online() || p.left_at.map(|l| l.elapsed() < RESUME_GRACE).unwrap_or(true));
        for p in &mut self.players {
            p.total = 0;
            p.strokes_total = 0;
            p.hio = 0;
            p.pu_used = 0;
            p.per_hole.clear();
            p.held = None;
            p.reset_hole();
        }
        self.match_seed = os_u64();
        self.match_started = unix_now();
        self.course_log.clear();
        self.pregen = None;
        self.last_result = None;
        self.begin_loading(0);
    }

    fn gen_opts(&self, idx: usize) -> (u64, GenOpts) {
        let seed = hole_seed(self.match_seed, idx);
        let mutators = pick_mutators(seed, &self.settings.mutators);
        let mut r = Rng::new(seed ^ 0xBEEF);
        let theme = if self.settings.theme == "mix" { r.pick(&THEMES).to_string() } else { self.settings.theme.clone() };
        let rules = rules_for(&mutators, seed, &theme);
        let difficulty = (idx as u32 * 5) / self.settings.holes.max(1);
        (seed, GenOpts { theme: Some(theme), rules, moving_cup: mutators.contains(&"moving_cup"), difficulty })
    }

    fn generate(&mut self, idx: usize) {
        if self.generating == Some(idx) {
            return;
        }
        self.generating = Some(idx);
        let (seed, opts) = self.gen_opts(idx);
        let me = self.me.clone();
        tokio::spawn(async move {
            let map = tokio::task::spawn_blocking(move || course::generate(seed, &opts)).await;
            if let Ok(map) = map {
                let _ = me.send(RoomMsg::HoleReady { idx, map: Arc::new(map) });
            }
        });
    }

    fn begin_loading(&mut self, idx: usize) {
        self.hole_idx = idx;
        self.phase = Phase::Loading;
        self.hole = None;
        self.push_room();
        if let Some((i, map)) = self.pregen.take()
            && i == idx
        {
            self.start_hole(map);
            return;
        }
        self.generate(idx);
    }

    fn tee_spots(map: &Map, n: usize) -> Vec<(f64, f64)> {
        let (dx, dy) = (map.tee_dir.cos(), map.tee_dir.sin());
        let (px, py) = (-dy, dx);
        let mut out = vec![];
        for i in 0..n {
            let row = (i / 4) as f64;
            let col = (i % 4) as f64 - (n.min(4) as f64 - 1.0) / 2.0;
            let mut x = map.tee[0] + px * col * 0.34 - dx * row * 0.34;
            let mut y = map.tee[1] + py * col * 0.34 - dy * row * 0.34;
            let ok = |x: f64, y: f64| {
                map.surface_at(x, y).kind == super::map::GRASS
                    && [(0.2, 0.0), (-0.2, 0.0), (0.0, 0.2), (0.0, -0.2)].iter().all(|(a, b)| map.surface_at(x + a, y + b).walkable())
            };
            if !ok(x, y) {
                x = map.tee[0];
                y = map.tee[1];
            }
            out.push((x, y));
        }
        out
    }

    fn start_hole(&mut self, map: Arc<Map>) {
        let idx = self.hole_idx;
        let (seed, opts) = self.gen_opts(idx);
        let mutators = pick_mutators(seed, &self.settings.mutators);
        let rules = opts.rules;
        let chaos = self.settings.powerups == "chaos";
        let pu_on = self.settings.powerups != "off";
        let mut balls = vec![];
        let mut owners = vec![];
        let ids: Vec<u32> = self.players.iter().filter(|p| !p.spectator).map(|p| p.id).collect();
        let spots = Self::tee_spots(&map, ids.len());
        let big = mutators.contains(&"big_balls");
        for (k, id) in ids.iter().enumerate() {
            let mut b = Ball::new(spots[k].0, spots[k].1);
            if big {
                b.r = 0.2;
            }
            balls.push(b);
            owners.push(*id);
        }
        let n_boxes = map.boxes.len();
        let mut behind = self.ranks_behind();
        for p in &mut self.players {
            p.reset_hole();
            if let Some(k) = owners.iter().position(|o| *o == p.id) {
                p.ball = Some(k);
            }
            if chaos && p.held.is_none() && p.ball.is_some() {
                p.held = Some(Pu::roll(&mut self.rng, behind.remove(&p.id).unwrap_or(0.5)));
            }
        }
        let deadline = 50.0 + map.par as f64 * 12.0 + INTRO;
        self.course_log.push(json!({"name": map.name, "par": map.par, "theme": map.theme, "seed": seed.to_string(), "mutators": mutators}));
        let hole = Hole {
            idx,
            map: map.clone(),
            rules,
            mutators,
            t: 0.0,
            acc: 0.0,
            balls,
            owners,
            dynm: Dynamic { mines: vec![], boxes_active: vec![pu_on; n_boxes] },
            box_respawn: vec![0.0; n_boxes],
            deadline,
            first_done: false,
            next_mine: 1,
            last_snap: -1.0,
            ended: false,
        };
        self.broadcast(&self.hole_msg(&hole));
        self.hole = Some(hole);
        self.phase = Phase::Playing;
        self.status_dirty = true;
        self.push_room();
        self.save_snapshot();
        if idx + 1 < self.settings.holes as usize {
            self.generate(idx + 1);
        }
    }

    fn hole_msg(&self, h: &Hole) -> Value {
        json!({
            "t": "hole",
            "idx": h.idx,
            "total": self.settings.holes,
            "map": h.map.to_client(),
            "mutators": h.mutators,
            "rules": {"gravity": h.rules.gravity, "wind": [h.rules.wind.0, h.rules.wind.1], "cupR": h.rules.cup_r, "iceAll": h.rules.ice_all},
            "balls": h.owners.iter().zip(&h.balls).map(|(id, b)| json!([id, r3(b.x), r3(b.y), r3(b.r)])).collect::<Vec<_>>(),
            "intro": INTRO,
            "deadline": h.deadline,
            "now": h.t,
            "maxStrokes": MAX_STROKES,
        })
    }

    /// 0 for the leader .. 1 for the last player.
    fn ranks_behind(&self) -> std::collections::HashMap<u32, f64> {
        let mut ps: Vec<(u32, i32)> = self.players.iter().filter(|p| !p.spectator).map(|p| (p.id, p.total)).collect();
        ps.sort_by(|a, b| b.1.cmp(&a.1));
        let n = ps.len().max(2) - 1;
        ps.iter().enumerate().map(|(i, (id, _))| (*id, i as f64 / n as f64)).collect()
    }

    fn end_hole(&mut self) {
        let Some(h) = &mut self.hole else { return };
        if h.ended {
            return;
        }
        h.ended = true;
        let par = h.map.par;
        let idx = h.idx;
        // rank finishers by strokes, then by who got there first
        let mut fin: Vec<(u32, u32, f64)> =
            self.players.iter().filter(|p| p.ball.is_some() && p.done && !p.dnf).map(|p| (p.id, p.strokes, p.finish_t)).collect();
        fin.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)));
        let mut rows = vec![];
        for p in self.players.iter_mut().filter(|p| p.ball.is_some()) {
            let rank = fin.iter().position(|f| f.0 == p.id);
            let finished = rank.is_some();
            let strokes = if finished { p.strokes } else { (p.strokes + 2).max(par + 3).min(MAX_STROKES + 2) };
            let mut points = rank.map(|r| POINTS[r.min(7)]).unwrap_or(0);
            let mut bonus = vec![];
            if finished && p.strokes == 1 {
                points += 5;
                p.hio += 1;
                bonus.push("hole_in_one");
            } else if finished && p.strokes < par {
                points += 2;
                bonus.push(if par - p.strokes >= 2 { "eagle" } else { "birdie" });
            }
            p.total += points;
            p.strokes_total += strokes as i32;
            p.per_hole.push(HoleRes { strokes, points, par, dnf: !finished });
            rows.push(json!({"id": p.id, "strokes": strokes, "points": points, "rank": rank.map(|r| r + 1), "dnf": !finished, "bonus": bonus}));
        }
        let last = idx + 1 >= self.settings.holes as usize;
        let msg = json!({
            "t": "holeEnd", "idx": idx, "par": par, "rows": rows, "last": last,
            "totals": self.players.iter().map(|p| json!({"id": p.id, "total": p.total})).collect::<Vec<_>>(),
            "nextIn": RESULTS_SECS,
        });
        self.broadcast(&msg);
        self.last_result = Some(msg);
        self.phase = Phase::Results;
        self.phase_until = Some(Instant::now() + Duration::from_secs_f64(RESULTS_SECS));
        self.push_room();
    }

    fn after_results(&mut self) {
        if self.hole_idx + 1 < self.settings.holes as usize {
            self.begin_loading(self.hole_idx + 1);
        } else {
            self.finish_match();
        }
    }

    fn finish_match(&mut self) {
        self.phase = Phase::Final;
        self.hole = None;
        let mut order: Vec<usize> = (0..self.players.len()).filter(|&i| !self.players[i].per_hole.is_empty()).collect();
        order.sort_by(|&a, &b| {
            let (pa, pb) = (&self.players[a], &self.players[b]);
            pb.total.cmp(&pa.total).then(pa.strokes_total.cmp(&pb.strokes_total))
        });
        let mut recs = vec![];
        let mut standings = vec![];
        for (place, &i) in order.iter().enumerate() {
            let p = &self.players[i];
            let place = place as i32 + 1;
            let xp = if p.user_id.is_some() { store::xp_for(p.total, place, p.hio) } else { 0 };
            standings.push(json!({
                "id": p.id, "name": p.name, "color": p.color, "skin": p.skin, "place": place, "total": p.total,
                "strokes": p.strokes_total, "hio": p.hio, "xp": xp, "bot": p.bot.is_some(), "user": p.user_id.is_some(),
                "perHole": p.per_hole,
            }));
            recs.push(store::MatchPlayerRec {
                user_id: p.user_id,
                name: p.name.clone(),
                color: p.color.clone(),
                is_bot: p.bot.is_some(),
                place,
                points: p.total,
                strokes: p.strokes_total,
                holes_in_one: p.hio,
                powerups_used: p.pu_used,
                per_hole: serde_json::to_value(&p.per_hole).unwrap_or(Value::Null),
                xp,
            });
        }
        let msg = json!({"t": "final", "standings": standings, "course": self.course_log});
        self.broadcast(&msg);
        self.last_result = Some(msg);
        self.push_room();
        self.save_snapshot();
        // store only matches with at least one account
        if recs.iter().any(|r| r.user_id.is_some()) {
            let tournament = self.tournament.as_ref().and_then(|t| {
                Some((t["id"].as_i64()?, t["rounds_played"].as_i64().unwrap_or(0) as i32 + 1))
            });
            let rec = store::MatchRec {
                room_code: self.code.clone(),
                tournament,
                holes: self.settings.holes as i32,
                settings: serde_json::to_value(&self.settings).unwrap_or(Value::Null),
                course: Value::from(self.course_log.clone()),
                started_unix: self.match_started,
                players: recs,
            };
            let me = self.me.clone();
            tokio::spawn(async move {
                match store::scope(async || store::save_match(&rec).await).await {
                    Ok((id, t)) => {
                        let _ = me.send(RoomMsg::Saved { match_id: id, tournament: t });
                    }
                    Err(err) => eprintln!("saving match failed: {err}"),
                }
            });
        }
    }

    // ------------------------------------------------------------ actions

    fn shoot(&mut self, pid: u32, a: f64, p: f64) {
        if self.phase != Phase::Playing || !a.is_finite() || !p.is_finite() {
            return;
        }
        let Some(h) = &mut self.hole else { return };
        if h.t < INTRO || h.ended {
            return;
        }
        let Some(pl) = self.players.iter_mut().find(|q| q.id == pid) else { return };
        let Some(bi) = pl.ball else { return };
        let b = &mut h.balls[bi];
        if pl.done || b.moving || b.sunk || pl.fx.frozen > h.t {
            return;
        }
        let (mut a, mut p) = (a, p.clamp(0.0, 1.0));
        if pl.fx.drunk > h.t {
            a += self.rng.range(-0.2, 0.2);
            p = (p * self.rng.range(0.82, 1.12)).clamp(0.02, 1.0);
        }
        b.mods.rocket = pl.next.rocket;
        b.mods.ghost = pl.next.ghost;
        b.mods.magnet = pl.next.magnet;
        pl.armed = pl.next.rocket || pl.next.ghost || pl.next.magnet;
        let mult = if pl.next.rocket { 1.6 } else { 1.0 };
        pl.next = Next::default();
        pl.prev = Some((b.x, b.y));
        b.shoot(a, p, mult);
        pl.strokes += 1;
        pl.aim = None;
        pl.bot_plan = None;
        self.status_dirty = true;
        self.events.push(json!({"k": "shot", "id": pid, "p": r3(p)}));
    }

    fn aim(&mut self, pid: u32, a: f64, p: f64) {
        if !a.is_finite() || !p.is_finite() {
            return;
        }
        let Some(h) = &self.hole else { return };
        let Some(pl) = self.players.iter_mut().find(|q| q.id == pid) else { return };
        pl.aim = Some((a, p.clamp(0.0, 1.0), h.t));
        // Crystal Ball: show the real path of the shot being aimed
        if pl.fx.guide > h.t && h.t - pl.last_guide > 0.07 {
            pl.last_guide = h.t;
            if let Some(bi) = pl.ball {
                let ball = &h.balls[bi];
                if !ball.moving {
                    let mut path = Vec::with_capacity(256);
                    let mult = if pl.next.rocket { 1.6 } else { 1.0 };
                    let mut start = ball.clone();
                    start.mods.ghost = pl.next.ghost;
                    start.mods.magnet = pl.next.magnet;
                    start.mods.rocket = pl.next.rocket;
                    physics::simulate(&h.map, &h.rules, &start, a, p.clamp(0.0, 1.0), mult, h.t, 8.0, Some(&mut path));
                    let pts: Vec<[f32; 3]> = path.iter().map(|q| [(q[0] * 100.0).round() / 100.0, (q[1] * 100.0).round() / 100.0, (q[2] * 100.0).round() / 100.0]).collect();
                    let msg = json!({"t": "guide", "pts": pts});
                    self.send_to(pid, &msg);
                }
            }
        }
    }

    fn use_powerup(&mut self, pid: u32) {
        if self.phase != Phase::Playing {
            return;
        }
        let Some(h) = &mut self.hole else { return };
        if h.t < INTRO || h.ended {
            return;
        }
        let t = h.t;
        let Some(me_i) = self.players.iter().position(|q| q.id == pid) else { return };
        let (Some(pu), Some(my_ball)) = (self.players[me_i].held, self.players[me_i].ball) else { return };
        if self.players[me_i].done {
            return;
        }
        let others: Vec<usize> = (0..self.players.len())
            .filter(|&i| i != me_i && self.players[i].ball.is_some() && !self.players[i].done)
            .collect();
        let mut used = true;
        match pu {
            Pu::Rocket => self.players[me_i].next.rocket = true,
            Pu::Ghost => self.players[me_i].next.ghost = true,
            Pu::Magnet => self.players[me_i].next.magnet = true,
            Pu::Mulligan => {
                let b = &mut h.balls[my_ball];
                match self.players[me_i].prev {
                    Some((x, y)) if self.players[me_i].strokes > 0 => {
                        b.x = x;
                        b.y = y;
                        b.z = 0.0;
                        b.stop();
                        b.mods.rocket = false;
                        b.mods.ghost = false;
                        b.mods.magnet = false;
                        self.players[me_i].strokes -= 1;
                        self.players[me_i].prev = None;
                    }
                    _ => used = false,
                }
            }
            Pu::BigCup => self.players[me_i].fx.big_cup = t + 20.0,
            Pu::CrystalBall => self.players[me_i].fx.guide = t + 25.0,
            Pu::Freeze => {
                for &i in &others {
                    self.players[i].fx.frozen = t + 5.0;
                }
            }
            Pu::IceAge => {
                for &i in &others {
                    self.players[i].fx.ice = t + 10.0;
                }
            }
            Pu::Drunk => {
                for &i in &others {
                    self.players[i].fx.drunk = t + 12.0;
                }
            }
            Pu::Ink => {
                for &i in &others {
                    self.players[i].fx.ink = t + 7.0;
                }
            }
            Pu::TinyCup => {
                for &i in &others {
                    self.players[i].fx.tiny = t + 15.0;
                }
            }
            Pu::BigBall => {
                for &i in &others {
                    self.players[i].fx.big_ball = t + 12.0;
                }
            }
            Pu::Shockwave => {
                let (cx, cy) = (h.balls[my_ball].x, h.balls[my_ball].y);
                for (k, b) in h.balls.iter_mut().enumerate() {
                    if k == my_ball || b.sunk || b.frozen {
                        continue;
                    }
                    let (dx, dy) = (b.x - cx, b.y - cy);
                    let d = dx.hypot(dy);
                    if d < 3.2 {
                        let s = 4.0 + 7.0 * (1.0 - d / 3.2);
                        let (ux, uy) = if d > 1e-6 { (dx / d, dy / d) } else { (1.0, 0.0) };
                        b.vx += ux * s;
                        b.vy += uy * s;
                        b.moving = true;
                        b.solid = true;
                        b.stall = 0.0;
                    }
                }
            }
            Pu::Earthquake => {
                for b in h.balls.iter_mut() {
                    if b.sunk || b.frozen {
                        continue;
                    }
                    let a = self.rng.range(0.0, std::f64::consts::TAU);
                    let s = self.rng.range(2.0, 5.0);
                    b.vx += a.cos() * s;
                    b.vy += a.sin() * s;
                    b.moving = true;
                    b.solid = true;
                    b.stall = 0.0;
                }
            }
            Pu::Swap => {
                let my_d = h.map.dist_at(h.balls[my_ball].x, h.balls[my_ball].y);
                let target = others
                    .iter()
                    .filter_map(|&i| self.players[i].ball.map(|b| (i, b, h.map.dist_at(h.balls[b].x, h.balls[b].y))))
                    .filter(|(_, _, d)| *d < my_d)
                    .min_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
                match target {
                    Some((ti, tb, _)) => {
                        let (ax, ay) = (h.balls[my_ball].x, h.balls[my_ball].y);
                        let (bx, by) = (h.balls[tb].x, h.balls[tb].y);
                        h.balls[my_ball].x = bx;
                        h.balls[my_ball].y = by;
                        h.balls[my_ball].stop();
                        h.balls[tb].x = ax;
                        h.balls[tb].y = ay;
                        h.balls[tb].stop();
                        // the rest position follows, so water doesn't send them back
                        h.balls[my_ball].rest_x = bx;
                        h.balls[my_ball].rest_y = by;
                        h.balls[tb].rest_x = ax;
                        h.balls[tb].rest_y = ay;
                        let tid = self.players[ti].id;
                        self.events.push(json!({"k": "swap", "id": pid, "with": tid}));
                    }
                    None => used = false,
                }
            }
            Pu::Mine => {
                if h.dynm.mines.len() >= 8 {
                    h.dynm.mines.remove(0);
                }
                let b = &h.balls[my_ball];
                let id = h.next_mine;
                h.next_mine += 1;
                h.dynm.mines.push(Mine { x: b.x, y: b.y, owner: my_ball, id });
            }
        }
        if !used {
            self.send_to(pid, &json!({"t": "toast", "m": "Nothing to use that on right now."}));
            return;
        }
        self.players[me_i].held = None;
        self.players[me_i].pu_used += 1;
        self.status_dirty = true;
        self.events.push(json!({"k": "use", "id": pid, "pu": pu, "troll": pu.is_troll()}));
    }

    // ------------------------------------------------------------ bots

    fn bot_think(&mut self) {
        let Some(h) = &self.hole else { return };
        if h.t < INTRO - 0.6 || h.ended {
            return;
        }
        let mut jobs = vec![];
        for p in &mut self.players {
            let (Some(level), Some(bi)) = (p.bot, p.ball) else { continue };
            if p.done || p.bot_thinking || p.bot_plan.is_some() || p.fx.frozen > h.t {
                continue;
            }
            let b = &h.balls[bi];
            if b.moving || b.sunk {
                continue;
            }
            p.bot_thinking = true;
            jobs.push((p.id, level, b.clone()));
        }
        for (pid, level, ball) in jobs {
            let (map, rules, t, idx) = (h.map.clone(), h.rules, h.t, h.idx);
            let me = self.me.clone();
            let think = self.rng.range(0.8, 2.2);
            tokio::spawn(async move {
                let shot = tokio::task::spawn_blocking(move || bot::best_shot(&map, &rules, &ball, t + think, level as u32)).await;
                if let Ok(shot) = shot {
                    let _ = me.send(RoomMsg::BotPlan { pid, hole: idx, shot });
                }
            });
        }
    }

    fn bot_plan(&mut self, pid: u32, hole: usize, shot: bot::Shot) {
        let Some(h) = &self.hole else { return };
        if h.idx != hole {
            return;
        }
        let t = h.t;
        let Some(p) = self.players.iter_mut().find(|p| p.id == pid) else { return };
        p.bot_thinking = false;
        let (na, np) = match p.bot.unwrap_or(2) {
            1 => (0.12, 0.18),
            2 => (0.05, 0.08),
            _ => (0.015, 0.03),
        };
        let a = shot.angle + self.rng.range(-na, na);
        let pw = (shot.power * (1.0 + self.rng.range(-np, np))).clamp(0.05, 1.0);
        p.bot_plan = Some((t + self.rng.range(0.3, 1.0), a, pw));
    }

    fn bot_act(&mut self) {
        let Some(h) = &self.hole else { return };
        let t = h.t;
        let mut actions = vec![];
        for p in &mut self.players {
            if let Some((at, a, pw)) = p.bot_plan
                && t >= at.max(INTRO)
            {
                p.aim = Some((a, pw, t));
                actions.push((p.id, a, pw, p.held));
            }
        }
        for (pid, a, pw, held) in actions {
            if let Some(pu) = held {
                let use_now = match pu {
                    Pu::Mulligan | Pu::CrystalBall => false,
                    _ => self.rng.chance(0.6),
                };
                if use_now {
                    self.use_powerup(pid);
                }
            }
            self.shoot(pid, a, pw);
            if let Some(p) = self.players.iter_mut().find(|p| p.id == pid) {
                p.bot_plan = None;
                // Mulligan / Crystal Ball are only good later, keep them a while
                if matches!(p.held, Some(Pu::Mulligan) | Some(Pu::CrystalBall)) && self.rng.chance(0.3) {
                    p.held = None;
                }
            }
        }
    }

    // ------------------------------------------------------------ tick

    pub fn update(&mut self, dt: f64) {
        match self.phase {
            Phase::Playing => self.update_play(dt),
            Phase::Results => {
                if self.phase_until.map(|u| Instant::now() >= u).unwrap_or(true) {
                    self.after_results();
                }
            }
            _ => {}
        }
        // presence
        let humans_online = self.players.iter().any(|p| p.bot.is_none() && p.out.is_some());
        if humans_online {
            self.empty_since = None;
        } else if self.empty_since.is_none() {
            self.empty_since = Some(Instant::now());
        }
        if matches!(self.phase, Phase::Lobby | Phase::Final) {
            let before = self.players.len();
            self.players.retain(|p| p.bot.is_some() || p.out.is_some() || p.left_at.map(|l| l.elapsed() < RESUME_GRACE).unwrap_or(true));
            if self.players.len() != before {
                self.fix_host();
                self.push_room();
            }
        }
        if self.draining && (matches!(self.phase, Phase::Lobby | Phase::Final) || !humans_online) && !self.closing {
            self.migrate();
        }
    }

    fn update_play(&mut self, dt: f64) {
        self.bot_think();
        self.bot_act();
        let behind = self.ranks_behind();
        let Some(h) = &mut self.hole else { return };
        h.acc += dt.min(0.25);
        let mut evs = Vec::new();
        let mut steps = 0;
        while h.acc >= DT && steps < 30 {
            h.acc -= DT;
            steps += 1;
            let t = h.t;
            // apply timed effects to balls
            for p in self.players.iter_mut() {
                let Some(bi) = p.ball else { continue };
                let b = &mut h.balls[bi];
                b.frozen = p.fx.frozen > t;
                if b.frozen && b.moving {
                    b.stop();
                }
                b.mods.ice = p.fx.ice > t;
                b.mods.cup_scale = if p.fx.big_cup > t { 1.9 } else if p.fx.tiny > t { 0.62 } else { 1.0 };
                let base_r = if h.mutators.contains(&"big_balls") { 0.2 } else { physics::BALL_R };
                b.r = if p.fx.big_ball > t { 0.26 } else { base_r };
                if p.armed && !b.moving {
                    p.armed = false;
                    b.mods.rocket = false;
                    b.mods.ghost = false;
                    b.mods.magnet = false;
                }
            }
            physics::step(&h.map, &h.rules, &mut h.dynm, &mut h.balls, t, &mut evs);
            h.t += DT;
            // respawn boxes
            let respawn = if self.settings.powerups == "chaos" || h.mutators.contains(&"frenzy") { 4.0 } else { 11.0 };
            if self.settings.powerups != "off" {
                for i in 0..h.box_respawn.len() {
                    if !h.dynm.boxes_active[i] && h.box_respawn[i] > 0.0 && h.t >= h.box_respawn[i] {
                        h.dynm.boxes_active[i] = true;
                        h.box_respawn[i] = 0.0;
                        self.status_dirty = true;
                    }
                }
            }
            for e in evs.drain(..) {
                let owner = |b: usize| h.owners[b];
                match e {
                    Ev::Sunk { b } => {
                        let pid = owner(b);
                        if let Some(p) = self.players.iter_mut().find(|p| p.id == pid) {
                            p.done = true;
                            p.finish_t = h.t;
                            let hio = p.strokes == 1;
                            self.events.push(json!({"k": "sunk", "id": pid, "strokes": p.strokes, "par": h.map.par, "hio": hio}));
                        }
                        if !h.first_done {
                            h.first_done = true;
                            h.deadline = h.deadline.min(h.t + 22.0);
                        }
                        self.status_dirty = true;
                    }
                    Ev::Water { b, x, y } => {
                        let pid = owner(b);
                        if let Some(p) = self.players.iter_mut().find(|p| p.id == pid) {
                            p.strokes += 1;
                        }
                        self.events.push(json!({"k": "water", "id": pid, "x": r3(x), "y": r3(y)}));
                        self.status_dirty = true;
                    }
                    Ev::Out { b } => {
                        let pid = owner(b);
                        if let Some(p) = self.players.iter_mut().find(|p| p.id == pid) {
                            p.strokes += 1;
                        }
                        self.events.push(json!({"k": "out", "id": pid}));
                        self.status_dirty = true;
                    }
                    Ev::Box { b, i } => {
                        let pid = owner(b);
                        let Some(p) = self.players.iter_mut().find(|p| p.id == pid) else { continue };
                        if p.held.is_some() || p.done {
                            h.dynm.boxes_active[i] = true;
                            continue;
                        }
                        h.box_respawn[i] = h.t + respawn;
                        let pu = Pu::roll(&mut self.rng, behind.get(&pid).copied().unwrap_or(0.5));
                        p.held = Some(pu);
                        self.events.push(json!({"k": "box", "id": pid, "i": i, "pu": pu}));
                        self.status_dirty = true;
                    }
                    Ev::Mine { b, id, .. } => {
                        self.events.push(json!({"k": "mine", "id": owner(b), "mine": id}));
                        self.status_dirty = true;
                    }
                    Ev::Wall { b, s } if s > 1.2 => self.events.push(json!({"k": "wall", "id": owner(b), "s": r3(s.min(20.0))})),
                    Ev::Balls { a, b, s } => self.events.push(json!({"k": "clack", "id": owner(a), "with": owner(b), "s": r3(s)})),
                    Ev::Bumper { b, e } => self.events.push(json!({"k": "bump", "id": owner(b), "e": e})),
                    Ev::Portal { b } => self.events.push(json!({"k": "portal", "id": owner(b)})),
                    Ev::Ramp { b } => self.events.push(json!({"k": "ramp", "id": owner(b)})),
                    Ev::Lip { b } => self.events.push(json!({"k": "lip", "id": owner(b)})),
                    _ => {}
                }
            }
        }
        // the rest of a hole's flow runs once per tick
        let Some(h) = &mut self.hole else { return };
        let t = h.t;
        // stroke limit
        for p in self.players.iter_mut() {
            if let Some(bi) = p.ball
                && !p.done
                && p.strokes >= MAX_STROKES
                && !h.balls[bi].moving
            {
                p.done = true;
                p.dnf = true;
                self.events.push(json!({"k": "dnf", "id": p.id}));
                self.status_dirty = true;
            }
        }
        // the hole ends when everyone who's here has finished, or time is up
        let waiting = self.players.iter().any(|p| {
            p.ball.is_some() && !p.done && (p.online() || p.left_at.map(|l| l.elapsed() < Duration::from_secs(20)).unwrap_or(false))
        });
        let time_up = t >= h.deadline;
        let moving = h.balls.iter().any(|b| b.moving);
        // snapshot
        if t - h.last_snap >= 1.0 / 30.0 - 1e-6 || !self.events.is_empty() {
            if moving || !self.events.is_empty() || t - h.last_snap > 0.5 {
                h.last_snap = t;
                let balls: Vec<Value> = h
                    .owners
                    .iter()
                    .zip(&h.balls)
                    .map(|(id, b)| {
                        let flags = (b.moving as u8) | (b.sunk as u8) << 1 | (b.frozen as u8) << 2 | (b.mods.ghost as u8) << 3;
                        json!([id, r3(b.x), r3(b.y), r3(b.z), flags, r3(b.r)])
                    })
                    .collect();
                let aims: Vec<Value> = self
                    .players
                    .iter()
                    .filter_map(|p| {
                        let (a, pw, at) = p.aim?;
                        (t - at < 1.2 && !p.done).then(|| json!([p.id, r3(a), r3(pw)]))
                    })
                    .collect();
                let evs = std::mem::take(&mut self.events);
                let msg = json!({"t": "s", "now": r3(t), "b": balls, "a": aims, "ev": evs});
                self.broadcast(&msg);
            }
        }
        if self.status_dirty && t - self.last_status > 0.1 {
            self.status_dirty = false;
            self.last_status = t;
            let Some(h) = &self.hole else { return };
            let rem = |until: f64| if until > t { r3(until - t) } else { 0.0 };
            let msg = json!({
                "t": "st",
                "p": self.players.iter().filter(|p| p.ball.is_some()).map(|p| json!({
                    "id": p.id, "s": p.strokes, "d": p.done, "f": p.dnf, "h": p.held, "n": p.next,
                    "fx": {"frozen": rem(p.fx.frozen), "ice": rem(p.fx.ice), "drunk": rem(p.fx.drunk), "ink": rem(p.fx.ink),
                           "tiny": rem(p.fx.tiny), "bigCup": rem(p.fx.big_cup), "bigBall": rem(p.fx.big_ball), "guide": rem(p.fx.guide)},
                })).collect::<Vec<_>>(),
                "boxes": h.dynm.boxes_active,
                "mines": h.dynm.mines.iter().map(|m| json!([m.id, r3(m.x), r3(m.y), h.owners.get(m.owner)])).collect::<Vec<_>>(),
                "deadline": h.deadline,
            });
            self.broadcast(&msg);
        }
        // effect timers expiring need a status refresh too
        if let Some(h) = &self.hole {
            let t = h.t;
            let expiring = self.players.iter().any(|p| {
                let f = p.fx;
                [f.frozen, f.ice, f.drunk, f.ink, f.tiny, f.big_cup, f.big_ball, f.guide].iter().any(|u| *u > t - DT * 2.0 && *u <= t)
            });
            if expiring {
                self.status_dirty = true;
            }
        }
        if (!waiting && !moving) || time_up {
            self.end_hole();
        }
    }

    // ------------------------------------------------------------ lifecycle

    /// Hand the room over to another instance (deploys): save it, tell clients to reconnect.
    fn migrate(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        let (code, inst, snap) = (self.code.clone(), self.hub.instance.clone(), self.snapshot());
        let out: Vec<Out> = self.players.iter().filter_map(|p| p.out.clone()).collect();
        tokio::spawn(async move {
            let r = store::scope(async || {
                store::save_snapshot(&code, &inst, &snap).await?;
                store::release_room(&code, &inst).await
            })
            .await;
            if let Err(err) = r {
                eprintln!("release {code}: {err}");
            }
            let msg = Message::Text(Utf8Bytes::from(json!({"t": "migrate"}).to_string()));
            for o in out {
                let _ = o.send(msg.clone()).await;
            }
        });
    }

    pub fn should_close(&self) -> bool {
        if self.closing {
            return true;
        }
        match self.empty_since {
            Some(s) => s.elapsed() > EMPTY_CLOSE,
            None => false,
        }
    }

    pub fn closing_migrated(&self) -> bool {
        self.closing
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn hub_handle(&self) -> Arc<Hub> {
        self.hub.clone()
    }

    pub fn me_handle(&self) -> mpsc::UnboundedSender<RoomMsg> {
        self.me.clone()
    }
}

/// The room task.
pub async fn run(mut room: Room, mut rx: mpsc::UnboundedReceiver<RoomMsg>) {
    let mut tick = tokio::time::interval(Duration::from_micros(8_333));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last = Instant::now();
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Some(m) => room.handle(m),
                None => break,
            },
            _ = tick.tick() => {
                let now = Instant::now();
                room.update((now - last).as_secs_f64());
                last = now;
                if room.should_close() {
                    break;
                }
            }
        }
    }
    let code = room.code().to_string();
    let migrated = room.closing_migrated();
    room.hub.remove(&code);
    if !migrated {
        let inst = room.hub.instance.clone();
        let _ = store::scope(async || store::delete_room(&code, &inst).await).await;
    }
    // drain anything still queued so joiners get an answer
    rx.close();
    while let Ok(m) = rx.try_recv() {
        match m {
            RoomMsg::Join { reply, .. } => {
                let _ = reply.send(Err("retry".into()));
            }
            RoomMsg::Shutdown(done) => {
                let _ = done.send(());
            }
            _ => {}
        }
    }
}
