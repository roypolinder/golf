//! Ball physics. Deterministic: the same inputs give the same result, so bots and the course
//! validator can simulate shots with exactly the rules the match uses.

use super::map::*;

pub const BALL_R: f64 = 0.13;
pub const CUP_R: f64 = 0.21;
pub const MAX_SHOT: f64 = 13.0;
pub const DT: f64 = 1.0 / 120.0;
const SLOPE_ACC: f64 = 3.4;
const BOOST_ACC: f64 = 30.0;
const BOOST_CAP: f64 = 15.0;
const WALL_E: f64 = 0.74;
const MAX_SUB_MOVE: f64 = 0.05;
pub const BOX_R: f64 = 0.3;
pub const MINE_R: f64 = 0.2;

#[derive(Clone, Copy, Debug, Default)]
pub struct BallMods {
    /// Ice Age troll: every surface is slippery.
    pub ice: bool,
    /// Ghost: passes through obstacles, other balls and water.
    pub ghost: bool,
    /// Magnet: the cup pulls from far away.
    pub magnet: bool,
    /// Rocket: sand and mud act like grass.
    pub rocket: bool,
    /// Cup size multiplier (Big Cup / Tiny Cup).
    pub cup_scale: f64,
}

#[derive(Clone, Debug)]
pub struct Ball {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    pub r: f64,
    pub moving: bool,
    pub sunk: bool,
    /// Collides with other balls (off until the first shot, so balls on the tee don't push).
    pub solid: bool,
    pub frozen: bool,
    /// Where the ball was before the last shot: water and out of bounds put it back here.
    pub rest_x: f64,
    pub rest_y: f64,
    pub portal_cd: f64,
    pub stall: f64,
    pub roll_time: f64,
    pub mods: BallMods,
}

impl Ball {
    pub fn new(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            z: 0.0,
            vx: 0.0,
            vy: 0.0,
            vz: 0.0,
            r: BALL_R,
            moving: false,
            sunk: false,
            solid: false,
            frozen: false,
            rest_x: x,
            rest_y: y,
            portal_cd: 0.0,
            stall: 0.0,
            roll_time: 0.0,
            mods: BallMods { cup_scale: 1.0, ..Default::default() },
        }
    }

    pub fn speed(&self) -> f64 {
        self.vx.hypot(self.vy)
    }

    pub fn shoot(&mut self, angle: f64, power: f64, mult: f64) {
        let s = power.clamp(0.02, 1.0) * MAX_SHOT * mult;
        self.rest_x = self.x;
        self.rest_y = self.y;
        self.vx = angle.cos() * s;
        self.vy = angle.sin() * s;
        self.moving = true;
        self.solid = true;
        self.stall = 0.0;
        self.roll_time = 0.0;
    }

    pub fn stop(&mut self) {
        self.vx = 0.0;
        self.vy = 0.0;
        self.vz = 0.0;
        self.moving = false;
    }

    fn reset_to_rest(&mut self) {
        self.x = self.rest_x;
        self.y = self.rest_y;
        self.z = 0.0;
        self.stop();
    }
}

#[derive(Clone, Debug)]
pub struct Mine {
    pub x: f64,
    pub y: f64,
    pub owner: usize,
    pub id: u32,
}

/// Rules that vary per hole (mutators).
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub gravity: f64,
    pub wind: (f64, f64),
    pub ball_e: f64,
    pub cup_r: f64,
    pub ice_all: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self { gravity: 18.0, wind: (0.0, 0.0), ball_e: 0.92, cup_r: CUP_R, ice_all: false }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Dynamic {
    pub mines: Vec<Mine>,
    pub boxes_active: Vec<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    Wall { b: usize, s: f64 },
    Balls { a: usize, b: usize, s: f64 },
    Bumper { b: usize, e: usize },
    Water { b: usize, x: f64, y: f64 },
    Out { b: usize },
    Sunk { b: usize },
    Portal { b: usize },
    Ramp { b: usize },
    Mine { b: usize, id: u32, owner: usize },
    Box { b: usize, i: usize },
    Lip { b: usize },
}

fn friction(kind: u8, m: &BallMods, rules: &Rules) -> (f64, f64) {
    if m.ice || rules.ice_all {
        return (0.2, 0.11);
    }
    match kind {
        SAND if !m.rocket => (6.0, 2.6),
        MUD if !m.rocket => (3.0, 4.2),
        ICE => (0.2, 0.11),
        _ => (1.1, 0.55),
    }
}

/// Advance every ball by DT at hole time t.
pub fn step(map: &Map, rules: &Rules, dynm: &mut Dynamic, balls: &mut [Ball], t: f64, evs: &mut Vec<Ev>) {
    let mut arms = Vec::with_capacity(8);
    for e in &map.ents {
        e.arms_at(t, &mut arms);
    }
    for i in 0..balls.len() {
        step_ball(map, rules, dynm, &arms, i, &mut balls[i], t, evs);
    }
    // ball vs ball
    for i in 0..balls.len() {
        for j in (i + 1)..balls.len() {
            let (l, r) = balls.split_at_mut(j);
            let a = &mut l[i];
            let b = &mut r[0];
            if a.sunk || b.sunk || !a.solid || !b.solid || a.mods.ghost || b.mods.ghost || a.z > 0.2 || b.z > 0.2 {
                continue;
            }
            if a.frozen && b.frozen {
                continue;
            }
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let d = dx.hypot(dy);
            let min = a.r + b.r;
            if d >= min || d < 1e-9 {
                continue;
            }
            let nx = dx / d;
            let ny = dy / d;
            // heavier (bigger) balls push more; frozen balls are immovable
            let ma = if a.frozen { 1e6 } else { a.r * a.r };
            let mb = if b.frozen { 1e6 } else { b.r * b.r };
            let overlap = min - d;
            a.x -= nx * overlap * mb / (ma + mb);
            a.y -= ny * overlap * mb / (ma + mb);
            b.x += nx * overlap * ma / (ma + mb);
            b.y += ny * overlap * ma / (ma + mb);
            let rv = (b.vx - a.vx) * nx + (b.vy - a.vy) * ny;
            if rv < 0.0 {
                let jimp = -(1.0 + rules.ball_e) * rv / (1.0 / ma + 1.0 / mb);
                if !a.frozen {
                    a.vx -= jimp / ma * nx;
                    a.vy -= jimp / ma * ny;
                    a.moving = true;
                    a.stall = 0.0;
                }
                if !b.frozen {
                    b.vx += jimp / mb * nx;
                    b.vy += jimp / mb * ny;
                    b.moving = true;
                    b.stall = 0.0;
                }
                if -rv > 0.6 {
                    evs.push(Ev::Balls { a: i, b: j, s: -rv });
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn step_ball(
    map: &Map,
    rules: &Rules,
    dynm: &mut Dynamic,
    arms: &[(f64, f64, f64, f64)],
    i: usize,
    b: &mut Ball,
    t: f64,
    evs: &mut Vec<Ev>,
) {
    if b.sunk {
        return;
    }
    if b.frozen {
        b.vx = 0.0;
        b.vy = 0.0;
        return;
    }
    if !b.moving {
        // Resting balls still get hit by moving obstacles.
        push_by_obstacles(map, arms, b, t, evs, i);
        return;
    }
    b.portal_cd = (b.portal_cd - DT).max(0.0);
    b.roll_time += DT;
    let speed = b.speed().max(b.vz.abs());
    let n = ((speed * DT / MAX_SUB_MOVE).ceil() as usize).clamp(1, 10);
    let h = DT / n as f64;
    for _ in 0..n {
        let surf = map.surface_at(b.x, b.y);
        let grounded = b.z <= 0.0 && b.vz <= 0.0;
        let mut ax = rules.wind.0;
        let mut ay = rules.wind.1;
        if grounded {
            let (dx, dy) = DIRS[surf.dir as usize & 3];
            match surf.kind {
                SLOPE => {
                    ax += dx * SLOPE_ACC;
                    ay += dy * SLOPE_ACC;
                }
                BOOST => {
                    let along = b.vx * dx + b.vy * dy;
                    if along < BOOST_CAP {
                        ax += dx * BOOST_ACC;
                        ay += dy * BOOST_ACC;
                    }
                }
                RAMP => {
                    let along = b.vx * dx + b.vy * dy;
                    if along > 2.0 {
                        b.vz = along * 0.55 + 0.6;
                        b.z = 0.001;
                        evs.push(Ev::Ramp { b: i });
                    }
                }
                _ => {}
            }
        }
        b.vx += ax * h;
        b.vy += ay * h;
        if grounded {
            let (c, k) = friction(surf.kind, &b.mods, rules);
            let s = b.speed();
            let dec = (c + k * s) * h;
            if dec >= s {
                b.vx = 0.0;
                b.vy = 0.0;
            } else {
                let f = (s - dec) / s;
                b.vx *= f;
                b.vy *= f;
            }
        }
        if b.z > 0.0 || b.vz > 0.0 {
            b.z += b.vz * h;
            b.vz -= rules.gravity * h;
            if b.z <= 0.0 {
                b.z = 0.0;
                b.vz = if b.vz < -3.0 { -b.vz * 0.3 } else { 0.0 };
            }
        }
        b.x += b.vx * h;
        b.y += b.vy * h;

        // walls
        let mut hit = 0.0f64;
        for &wi in map.walls_near(b.x, b.y) {
            let w = map.walls[wi as usize];
            if let Some(s) = collide_capsule(b, w[0], w[1], w[2], w[3], 0.0, (0.0, 0.0), WALL_E) {
                hit = hit.max(s);
            }
        }
        if hit > 1.0 {
            evs.push(Ev::Wall { b: i, s: hit });
        }
        if !b.mods.ghost {
            obstacles(map, arms, b, t, evs, i);
        }

        // cup
        if b.z <= 0.0 {
            let (cx, cy) = map.cup_at(t);
            let cup_r = rules.cup_r * b.mods.cup_scale;
            let dx = cx - b.x;
            let dy = cy - b.y;
            let d = dx.hypot(dy);
            let pull_r = if b.mods.magnet { 1.8 } else { cup_r + 0.04 };
            let max_in = if b.mods.magnet { 14.0 } else { 6.5 };
            let s = b.speed();
            if d < pull_r && d > 1e-6 {
                if s < max_in {
                    let strength = if b.mods.magnet { 26.0 } else { 30.0 };
                    b.vx += dx / d * strength * h;
                    b.vy += dy / d * strength * h;
                    if d < cup_r * 0.85 && s < max_in * 0.8 {
                        b.sunk = true;
                        b.x = cx;
                        b.y = cy;
                        b.stop();
                        evs.push(Ev::Sunk { b: i });
                        return;
                    }
                } else if d < cup_r {
                    // lip-out: the cup edge bends the line a little
                    let cross = (dx * b.vy - dy * b.vx).signum();
                    let a = 0.25 * cross * (1.0 - d / cup_r);
                    let (sa, ca) = a.sin_cos();
                    let (vx, vy) = (b.vx * ca - b.vy * sa, b.vx * sa + b.vy * ca);
                    b.vx = vx * 0.92;
                    b.vy = vy * 0.92;
                    if !evs.iter().any(|e| *e == Ev::Lip { b: i }) {
                        evs.push(Ev::Lip { b: i });
                    }
                }
            }
        }

        // hazards
        if b.z <= 0.0 {
            let surf = map.surface_at(b.x, b.y);
            if surf.kind == VOID {
                evs.push(Ev::Out { b: i });
                b.reset_to_rest();
                return;
            }
            if surf.kind == WATER && !b.mods.ghost {
                evs.push(Ev::Water { b: i, x: b.x, y: b.y });
                b.reset_to_rest();
                return;
            }
        }

        // portals
        if b.portal_cd <= 0.0 && b.z <= 0.0 {
            for e in &map.ents {
                if let Ent::Portal { ax, ay, bx, by } = *e {
                    let (tx, ty) = if (b.x - ax).hypot(b.y - ay) < PORTAL_R * 0.75 {
                        (bx, by)
                    } else if (b.x - bx).hypot(b.y - by) < PORTAL_R * 0.75 {
                        (ax, ay)
                    } else {
                        continue;
                    };
                    let s = b.speed().max(2.0);
                    let (ux, uy) = norm(b.vx, b.vy);
                    b.x = tx;
                    b.y = ty;
                    b.vx = ux * s;
                    b.vy = uy * s;
                    b.portal_cd = 0.7;
                    evs.push(Ev::Portal { b: i });
                    break;
                }
            }
        }

        // mines and boxes
        if b.z <= 0.2 {
            let mut k = 0;
            while k < dynm.mines.len() {
                let m = &dynm.mines[k];
                if m.owner != i && (m.x - b.x).hypot(m.y - b.y) < MINE_R + b.r {
                    let (ux, uy) = norm(b.x - m.x + 0.01, b.y - m.y);
                    b.vx = ux * 8.0;
                    b.vy = uy * 8.0;
                    b.vz = 6.0;
                    b.z = 0.01;
                    b.moving = true;
                    evs.push(Ev::Mine { b: i, id: m.id, owner: m.owner });
                    dynm.mines.remove(k);
                } else {
                    k += 1;
                }
            }
            for (bi, p) in map.boxes.iter().enumerate() {
                if dynm.boxes_active.get(bi).copied().unwrap_or(false) && (p[0] - b.x).hypot(p[1] - b.y) < BOX_R + b.r {
                    dynm.boxes_active[bi] = false;
                    evs.push(Ev::Box { b: i, i: bi });
                }
            }
        }
    }

    // stopping
    let s = b.speed();
    let surf = map.surface_at(b.x, b.y);
    let forced = b.z <= 0.0 && matches!(surf.kind, SLOPE | BOOST);
    if b.z <= 0.0 && b.vz == 0.0 {
        if s < 0.12 && !forced {
            b.stop();
        } else if s < 0.3 {
            b.stall += DT;
            if b.stall > 0.7 {
                b.stop();
            }
        } else {
            b.stall = 0.0;
        }
    }
    if b.roll_time > 30.0 {
        b.stop();
    }
}

/// Moving obstacles pushing a resting ball: wakes it up.
fn push_by_obstacles(map: &Map, arms: &[(f64, f64, f64, f64)], b: &mut Ball, t: f64, evs: &mut Vec<Ev>, i: usize) {
    if b.mods.ghost {
        return;
    }
    let before = (b.x, b.y);
    obstacles(map, arms, b, t, evs, i);
    if (b.x, b.y) != before || b.speed() > 0.0 {
        b.moving = true;
        b.stall = 0.0;
    }
}

fn obstacles(map: &Map, arms: &[(f64, f64, f64, f64)], b: &mut Ball, t: f64, evs: &mut Vec<Ev>, i: usize) {
    let low = b.z < 0.35;
    let mut arm_i = 0;
    for (ei, e) in map.ents.iter().enumerate() {
        match *e {
            Ent::Windmill { x, y, w, arms: n, .. } => {
                collide_circle(b, x, y, HUB_R, 0.6);
                for k in 0..n as usize {
                    let (ax, ay, bx, by) = arms[arm_i + k];
                    // contact velocity of the arm = w x r at the closest point
                    let (qx, qy) = closest_on_seg(b.x, b.y, ax, ay, bx, by);
                    let vel = (-w * (qy - y), w * (qx - x));
                    if let Some(s) = collide_capsule(b, ax, ay, bx, by, ARM_THICK, vel, 0.8)
                        && s > 1.0
                    {
                        evs.push(Ev::Wall { b: i, s });
                    }
                }
                arm_i += n as usize;
            }
            Ent::Slider { len, ang, .. } => {
                let (cx, cy, vx, vy) = e.slider_at(t).expect("slider");
                let (dx, dy) = (ang.cos() * len * 0.5, ang.sin() * len * 0.5);
                if let Some(s) = collide_capsule(b, cx - dx, cy - dy, cx + dx, cy + dy, SLIDER_THICK, (vx, vy), 0.8)
                    && s > 1.0
                {
                    evs.push(Ev::Wall { b: i, s });
                }
            }
            Ent::Bumper { x, y, r } if low => {
                let dx = b.x - x;
                let dy = b.y - y;
                let d = dx.hypot(dy);
                if d < r + b.r && d > 1e-9 {
                    let (nx, ny) = (dx / d, dy / d);
                    b.x = x + nx * (r + b.r);
                    b.y = y + ny * (r + b.r);
                    let vn = b.vx * nx + b.vy * ny;
                    if vn < 0.0 {
                        b.vx -= vn * nx;
                        b.vy -= vn * ny;
                    }
                    let out = (-vn * 1.2).max(6.0);
                    b.vx += nx * out;
                    b.vy += ny * out;
                    b.moving = true;
                    evs.push(Ev::Bumper { b: i, e: ei });
                }
            }
            Ent::Pillar { x, y, r } if low => {
                if let Some(s) = collide_circle(b, x, y, r, 0.7)
                    && s > 1.0
                {
                    evs.push(Ev::Wall { b: i, s });
                }
            }
            _ => {}
        }
    }
}

fn norm(x: f64, y: f64) -> (f64, f64) {
    let l = x.hypot(y);
    if l < 1e-9 { (1.0, 0.0) } else { (x / l, y / l) }
}

/// Circle vs capsule (segment with thickness) that may be moving with velocity `vel`.
/// Returns the impact speed when there was contact.
fn collide_capsule(b: &mut Ball, ax: f64, ay: f64, bx: f64, by: f64, thick: f64, vel: (f64, f64), e: f64) -> Option<f64> {
    let (qx, qy) = closest_on_seg(b.x, b.y, ax, ay, bx, by);
    let dx = b.x - qx;
    let dy = b.y - qy;
    let d = dx.hypot(dy);
    let min = b.r + thick;
    if d >= min {
        return None;
    }
    let (nx, ny) = if d > 1e-9 {
        (dx / d, dy / d)
    } else {
        // exactly on the segment: push along its normal
        norm(-(by - ay), bx - ax)
    };
    b.x = qx + nx * min;
    b.y = qy + ny * min;
    let rvx = b.vx - vel.0;
    let rvy = b.vy - vel.1;
    let vn = rvx * nx + rvy * ny;
    if vn < 0.0 {
        b.vx -= (1.0 + e) * vn * nx;
        b.vy -= (1.0 + e) * vn * ny;
        // a little tangential grip
        b.vx = vel.0 + (b.vx - vel.0) * 0.985;
        b.vy = vel.1 + (b.vy - vel.1) * 0.985;
        Some(-vn)
    } else {
        Some(0.0)
    }
}

fn collide_circle(b: &mut Ball, x: f64, y: f64, r: f64, e: f64) -> Option<f64> {
    collide_capsule(b, x, y, x, y, r, (0.0, 0.0), e)
}

/// Result of simulating one shot of a lone ball.
#[derive(Clone, Debug)]
pub struct SimResult {
    pub x: f64,
    pub y: f64,
    pub sunk: bool,
    pub water: bool,
    pub time: f64,
}

/// Simulate a single ball's shot from time t0 until it stops (bots, validation, Crystal Ball).
pub fn simulate(
    map: &Map,
    rules: &Rules,
    start: &Ball,
    angle: f64,
    power: f64,
    mult: f64,
    t0: f64,
    max_time: f64,
    mut path: Option<&mut Vec<[f32; 3]>>,
) -> SimResult {
    let mut b = start.clone();
    b.solid = false;
    b.shoot(angle, power, mult);
    let mut dynm = Dynamic::default();
    let mut evs = Vec::new();
    let mut t = t0;
    let mut water = false;
    let mut k = 0u32;
    let mut balls = [b];
    while balls[0].moving && t - t0 < max_time {
        evs.clear();
        step(map, rules, &mut dynm, &mut balls, t, &mut evs);
        t += DT;
        for e in &evs {
            if matches!(e, Ev::Water { .. } | Ev::Out { .. }) {
                water = true;
            }
        }
        if let Some(p) = path.as_deref_mut()
            && k % 4 == 0
        {
            p.push([balls[0].x as f32, balls[0].y as f32, balls[0].z as f32]);
        }
        k += 1;
        if water || balls[0].sunk {
            break;
        }
    }
    let b = &balls[0];
    if let Some(p) = path {
        p.push([b.x as f32, b.y as f32, b.z as f32]);
    }
    SimResult { x: b.x, y: b.y, sunk: b.sunk, water, time: t - t0 }
}
