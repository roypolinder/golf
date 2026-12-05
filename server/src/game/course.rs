//! Procedural course generator ("the playground engine"). A hole comes from a seed: pick a layout,
//! carve corridors and rooms, smooth corners into 45-degree walls, then add hazards and obstacles
//! according to the theme. Every hole is played by the solver before anyone sees it: if it can't
//! be finished in a few strokes, the next seed is tried. The same seed always gives the same hole.

use super::bot;
use super::map::*;
use super::physics::Rules;
use super::rng::Rng;

pub const THEMES: [&str; 6] = ["meadow", "desert", "snow", "volcano", "candy", "space"];

#[derive(Clone, Debug)]
pub struct GenOpts {
    pub theme: Option<String>,
    pub rules: Rules,
    pub moving_cup: bool,
    /// 0 = gentle, rises over a match.
    pub difficulty: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    Snake,
    Rooms,
    UTurn,
    Split,
    Arena,
    Island,
}

#[derive(Clone, Copy, Debug)]
struct PathPt {
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
}

#[derive(Clone, Copy)]
enum Feat {
    WaterCross,
    Pond,
    Sand,
    Ice,
    Slope,
    Boost,
    Windmill,
    Slider,
    Bumpers,
    Pillars,
    Block,
    Portal,
    Mud,
}

const FEATS: [Feat; 13] = [
    Feat::WaterCross,
    Feat::Pond,
    Feat::Sand,
    Feat::Ice,
    Feat::Slope,
    Feat::Boost,
    Feat::Windmill,
    Feat::Slider,
    Feat::Bumpers,
    Feat::Pillars,
    Feat::Block,
    Feat::Portal,
    Feat::Mud,
];

fn theme_weights(theme: &str) -> [f64; 13] {
    // WaterCross Pond Sand Ice Slope Boost Windmill Slider Bumpers Pillars Block Portal Mud
    match theme {
        "desert" => [0.6, 0.6, 5.0, 0.0, 2.0, 1.0, 1.5, 2.0, 1.0, 2.5, 2.0, 1.0, 0.5],
        "snow" => [0.8, 1.0, 0.8, 5.0, 2.0, 1.0, 1.5, 1.0, 2.0, 1.5, 2.0, 0.5, 0.0],
        "volcano" => [3.0, 3.0, 1.0, 0.0, 2.0, 2.0, 1.0, 2.0, 1.0, 1.0, 2.0, 1.0, 1.0],
        "candy" => [1.0, 1.0, 0.5, 0.5, 1.0, 2.0, 2.0, 1.5, 4.0, 2.0, 1.5, 1.0, 3.0],
        "space" => [1.5, 1.5, 0.0, 2.0, 1.0, 3.0, 1.0, 2.0, 2.0, 1.0, 1.5, 3.5, 0.0],
        _ => [2.5, 2.5, 2.5, 0.0, 2.0, 1.0, 2.5, 1.5, 1.0, 1.0, 2.0, 0.6, 0.0],
    }
}

const ADJ: [&str; 20] = [
    "Lazy", "Sneaky", "Wobbly", "Twisted", "Cheeky", "Grumpy", "Mighty", "Slippery", "Bouncy", "Spicy", "Rowdy",
    "Sly", "Dizzy", "Savage", "Jolly", "Crooked", "Wild", "Sassy", "Moody", "Petty",
];
const NOUN: [&str; 20] = [
    "Fairway", "Gauntlet", "Detour", "Labyrinth", "Switchback", "Corkscrew", "Bend", "Run", "Alley", "Loop",
    "Shortcut", "Dogleg", "Express", "Maze", "Plaza", "Passage", "Circuit", "Gambit", "Escape", "Showdown",
];

fn theme_noun(theme: &str, rng: &mut Rng) -> &'static str {
    let list: &[&str] = match theme {
        "desert" => &["Dunes", "Mirage", "Canyon", "Oasis", "Sandstorm"],
        "snow" => &["Glacier", "Igloo", "Blizzard", "Slope", "Tundra"],
        "volcano" => &["Inferno", "Crater", "Magma Pit", "Ashlands", "Eruption"],
        "candy" => &["Gumdrop", "Lollipop", "Sugar Rush", "Taffy Twist", "Bonbon"],
        "space" => &["Nebula", "Orbit", "Wormhole", "Asteroid", "Moonwalk"],
        _ => &["Meadow", "Windmill", "Garden", "Pond", "Hedge"],
    };
    rng.pick(list)
}

struct B {
    m: Map,
    rng: Rng,
    path: Vec<PathPt>,
    protect: Vec<bool>,
    theme: String,
}

impl B {
    fn set(&mut self, x: i32, y: i32, kind: u8) {
        if let Some(c) = self.m.cell_mut(x, y) {
            *c = Cell::new(kind);
        }
    }

    fn is_protected(&self, x: i32, y: i32) -> bool {
        !self.m.in_bounds(x, y) || self.protect[(y * self.m.w + x) as usize]
    }

    fn stamp(&mut self, cx: f64, cy: f64, wd: i32) {
        let x0 = (cx - wd as f64 / 2.0).round() as i32;
        let y0 = (cy - wd as f64 / 2.0).round() as i32;
        for y in y0..y0 + wd {
            for x in x0..x0 + wd {
                if x >= 1 && y >= 1 && x < self.m.w - 1 && y < self.m.h - 1 {
                    self.set(x, y, GRASS);
                }
            }
        }
    }

    fn carve_line(&mut self, a: (f64, f64), b: (f64, f64), wd: i32) {
        let len = (b.0 - a.0).hypot(b.1 - a.1);
        let n = (len / 0.25).ceil().max(1.0) as usize;
        let (dx, dy) = if len > 0.0 { ((b.0 - a.0) / len, (b.1 - a.1) / len) } else { (0.0, -1.0) };
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let x = a.0 + (b.0 - a.0) * t;
            let y = a.1 + (b.1 - a.1) * t;
            self.stamp(x, y, wd);
            if i % 2 == 0 {
                self.path.push(PathPt { x, y, dx, dy });
            }
        }
    }

    fn carve_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, kind: u8) {
        for y in y0.max(1)..=y1.min(self.m.h - 2) {
            for x in x0.max(1)..=x1.min(self.m.w - 2) {
                self.set(x, y, kind);
            }
        }
    }

    fn carve_route(&mut self, pts: &[(f64, f64)], wd: i32, allow_diag: bool) {
        for i in 0..pts.len() - 1 {
            let a = pts[i];
            let b = pts[i + 1];
            if allow_diag && self.rng.chance(0.55) {
                self.carve_line(a, b, wd);
            } else if self.rng.chance(0.5) {
                self.carve_line(a, (b.0, a.1), wd);
                self.carve_line((b.0, a.1), b, wd);
            } else {
                self.carve_line(a, (a.0, b.1), wd);
                self.carve_line((a.0, b.1), b, wd);
            }
        }
    }

    fn walk(&self, x: i32, y: i32) -> bool {
        self.m.cell(x, y).walkable()
    }

    /// A (2r+1)^2 square of plain full grass cells around (x, y).
    fn open_area(&self, x: i32, y: i32, r: i32) -> bool {
        for yy in y - r..=y + r {
            for xx in x - r..=x + r {
                let c = self.m.cell(xx, yy);
                if c.kind != GRASS || c.shape != FULL {
                    return false;
                }
            }
        }
        true
    }

    fn free_of_ents(&self, x: f64, y: f64, r: f64) -> bool {
        if (x - self.m.tee[0]).hypot(y - self.m.tee[1]) < 2.0 || (x - self.m.cup[0]).hypot(y - self.m.cup[1]) < 1.6 {
            return false;
        }
        for e in &self.m.ents {
            let (ex, ey, er) = match *e {
                Ent::Windmill { x, y, len, .. } => (x, y, len),
                Ent::Slider { ax, ay, bx, by, len, .. } => ((ax + bx) / 2.0, (ay + by) / 2.0, len.max((ax - bx).hypot(ay - by))),
                Ent::Bumper { x, y, r } | Ent::Pillar { x, y, r } => (x, y, r),
                Ent::Portal { ax, ay, bx, by } => {
                    if (x - bx).hypot(y - by) < r + 1.0 {
                        return false;
                    }
                    (ax, ay, PORTAL_R)
                }
            };
            if (x - ex).hypot(y - ey) < r + er + 0.5 {
                return false;
            }
        }
        for b in &self.m.boxes {
            if (x - b[0]).hypot(y - b[1]) < r + 0.8 {
                return false;
            }
        }
        true
    }

    fn path_at(&self, frac: f64) -> PathPt {
        let i = ((self.path.len() as f64 - 1.0) * frac.clamp(0.0, 1.0)) as usize;
        self.path[i]
    }

    /// Smooth staircase corners into 45-degree diagonals.
    fn smooth(&mut self) {
        let mut cuts = vec![];
        for y in 0..self.m.h {
            for x in 0..self.m.w {
                let c = self.m.cell(x, y);
                if c.kind != GRASS || c.shape != FULL || self.is_protected(x, y) {
                    continue;
                }
                let up = self.walk(x, y - 1);
                let dn = self.walk(x, y + 1);
                let lf = self.walk(x - 1, y);
                let rt = self.walk(x + 1, y);
                let shape = match (up, rt, dn, lf) {
                    (false, true, true, false) if !self.walk(x - 1, y - 1) => CUT_TL,
                    (false, false, true, true) if !self.walk(x + 1, y - 1) => CUT_TR,
                    (true, false, false, true) if !self.walk(x + 1, y + 1) => CUT_BR,
                    (true, true, false, false) if !self.walk(x - 1, y + 1) => CUT_BL,
                    _ => FULL,
                };
                if shape != FULL && self.rng.chance(0.85) {
                    cuts.push((x, y, shape));
                }
            }
        }
        for (x, y, s) in cuts {
            if let Some(c) = self.m.cell_mut(x, y) {
                c.shape = s;
            }
        }
    }

    fn protect_around(&mut self, x: f64, y: f64, r: f64) {
        for cy in 0..self.m.h {
            for cx in 0..self.m.w {
                if (cx as f64 + 0.5 - x).hypot(cy as f64 + 0.5 - y) <= r {
                    self.protect[(cy * self.m.w + cx) as usize] = true;
                }
            }
        }
    }

    /// Cells across the corridor at a path point, perpendicular to the main axis of its direction.
    fn across(&self, p: &PathPt) -> (u8, Vec<(i32, i32)>) {
        let dir = if p.dx.abs() > p.dy.abs() {
            if p.dx > 0.0 { 1 } else { 3 }
        } else if p.dy > 0.0 {
            2
        } else {
            0
        };
        let (fx, fy) = DIRS_I[dir as usize];
        let (px, py) = (-fy, fx);
        let cx = p.x.floor() as i32;
        let cy = p.y.floor() as i32;
        let mut cells = vec![];
        if !self.walk(cx, cy) {
            return (dir, cells);
        }
        cells.push((cx, cy));
        for sgn in [1, -1] {
            let mut k = 1;
            while self.walk(cx + px * k * sgn, cy + py * k * sgn) && k < 8 {
                cells.push((cx + px * k * sgn, cy + py * k * sgn));
                k += 1;
            }
        }
        (dir, cells)
    }

    fn feature(&mut self, f: Feat) -> bool {
        let rng_frac = self.rng.range(0.25, 0.75);
        let p = self.path_at(rng_frac);
        match f {
            Feat::WaterCross => {
                let (dir, row) = self.across(&p);
                if row.len() < 2 || row.len() > 6 {
                    return false;
                }
                let (fx, fy) = DIRS_I[dir as usize];
                let gap = self.rng.int(1, 2);
                // the ramp row, then `gap` rows of water, then a landing row: all must be full cells
                for &(x, y) in &row {
                    for k in 0..=gap + 1 {
                        let c = self.m.cell(x + fx * k, y + fy * k);
                        if !c.walkable() || c.shape != FULL || self.is_protected(x + fx * k, y + fy * k) {
                            return false;
                        }
                    }
                }
                for &(x, y) in &row {
                    if let Some(c) = self.m.cell_mut(x, y) {
                        *c = Cell { kind: RAMP, shape: FULL, dir };
                    }
                    for k in 1..=gap {
                        self.set(x + fx * k, y + fy * k, WATER);
                    }
                }
                true
            }
            Feat::Pond | Feat::Sand | Feat::Mud => {
                let kind = match f {
                    Feat::Pond => WATER,
                    Feat::Sand => SAND,
                    _ => MUD,
                };
                let (_, row) = self.across(&p);
                if row.len() < 3 && kind == WATER {
                    return false;
                }
                // sit at one side of the corridor so there's always a way around
                let side = if self.rng.chance(0.5) { row.last() } else { row.get(1) };
                let Some(&(sx, sy)) = side else { return false };
                let r = self.rng.range(0.9, if kind == WATER { 1.6 } else { 2.1 });
                let mut n = 0;
                for y in sy - 3..=sy + 3 {
                    for x in sx - 3..=sx + 3 {
                        let d = (x as f64 - sx as f64).hypot(y as f64 - sy as f64);
                        if d <= r && self.m.cell(x, y).kind == GRASS && !self.is_protected(x, y) {
                            if let Some(c) = self.m.cell_mut(x, y) {
                                c.kind = kind;
                            }
                            n += 1;
                        }
                    }
                }
                n > 0
            }
            Feat::Ice | Feat::Slope => {
                let start = self.rng.range(0.15, 0.7);
                let len = self.rng.range(0.1, 0.25);
                let mode = self.rng.int(0, 2);
                let mut n = 0;
                let samples: Vec<PathPt> = self
                    .path
                    .iter()
                    .copied()
                    .skip((self.path.len() as f64 * start) as usize)
                    .take((self.path.len() as f64 * len) as usize)
                    .collect();
                for q in samples {
                    let (dir, row) = self.across(&q);
                    let sdir = match mode {
                        0 => dir,
                        1 => (dir + 1) % 4,
                        _ => (dir + 3) % 4,
                    };
                    for (x, y) in row {
                        if self.is_protected(x, y) {
                            continue;
                        }
                        if let Some(c) = self.m.cell_mut(x, y)
                            && c.kind == GRASS
                        {
                            if matches!(f, Feat::Ice) {
                                c.kind = ICE;
                            } else {
                                c.kind = SLOPE;
                                c.dir = sdir;
                            }
                            n += 1;
                        }
                    }
                }
                n > 0
            }
            Feat::Boost => {
                let (dir, row) = self.across(&p);
                if row.is_empty() {
                    return false;
                }
                let (x, y) = row[0];
                let (fx, fy) = DIRS_I[dir as usize];
                let mut n = 0;
                for k in 0..2 {
                    let (bx, by) = (x + fx * k, y + fy * k);
                    if self.m.cell(bx, by).kind == GRASS && !self.is_protected(bx, by) {
                        if let Some(c) = self.m.cell_mut(bx, by) {
                            *c = Cell { kind: BOOST, shape: c.shape, dir };
                        }
                        n += 1;
                    }
                }
                n > 0
            }
            Feat::Windmill => {
                for _ in 0..30 {
                    let fr_q = self.rng.range(0.2, 0.85);
                    let q = self.path_at(fr_q);
                    let (x, y) = (q.x.floor() as i32, q.y.floor() as i32);
                    if self.open_area(x, y, 1) {
                        let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                        if !self.free_of_ents(cx, cy, 1.3) {
                            continue;
                        }
                        let arms = *self.rng.pick(&[2u32, 3, 4]);
                        let w = self.rng.range(1.0, 2.1) * if self.rng.chance(0.5) { 1.0 } else { -1.0 };
                        let len = if self.open_area(x, y, 2) { self.rng.range(1.2, 1.9) } else { 1.15 };
                        let ph = self.rng.range(0.0, 6.28);
                        self.m.ents.push(Ent::Windmill { x: cx, y: cy, len, arms, w, ph });
                        return true;
                    }
                }
                false
            }
            Feat::Slider => {
                for _ in 0..30 {
                    let fr_q = self.rng.range(0.2, 0.85);
                    let q = self.path_at(fr_q);
                    let (dir, row) = self.across(&q);
                    if row.len() < 3 {
                        continue;
                    }
                    let (mut minx, mut maxx, mut miny, mut maxy) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
                    for &(x, y) in &row {
                        minx = minx.min(x);
                        maxx = maxx.max(x);
                        miny = miny.min(y);
                        maxy = maxy.max(y);
                    }
                    let horizontal_move = dir == 0 || dir == 2;
                    let (ax, ay, bx, by, ang) = if horizontal_move {
                        let y = row[0].1 as f64 + 0.5;
                        (minx as f64 + 0.6, y, maxx as f64 + 0.4, y, 0.0)
                    } else {
                        let x = row[0].0 as f64 + 0.5;
                        (x, miny as f64 + 0.6, x, maxy as f64 + 0.4, std::f64::consts::FRAC_PI_2)
                    };
                    let cx = (ax + bx) / 2.0;
                    let cy = (ay + by) / 2.0;
                    if !self.free_of_ents(cx, cy, (ax - bx).hypot(ay - by) / 2.0) {
                        continue;
                    }
                    let width = row.len() as f64;
                    let len = (width * self.rng.range(0.35, 0.5)).clamp(0.8, 2.2);
                    let period = self.rng.range(2.2, 4.0);
                    let ph = self.rng.range(0.0, 6.28);
                    self.m.ents.push(Ent::Slider { ax, ay, bx, by, len, ang, period, ph });
                    return true;
                }
                false
            }
            Feat::Bumpers | Feat::Pillars => {
                let n = self.rng.int(1, if matches!(f, Feat::Bumpers) { 3 } else { 4 });
                let mut placed = 0;
                for _ in 0..60 {
                    if placed >= n {
                        break;
                    }
                    let fr_q = self.rng.range(0.15, 0.9);
                    let q = self.path_at(fr_q);
                    let x = q.x + self.rng.range(-1.5, 1.5);
                    let y = q.y + self.rng.range(-1.5, 1.5);
                    if !self.open_area(x.floor() as i32, y.floor() as i32, 1) {
                        continue;
                    }
                    let r = if matches!(f, Feat::Bumpers) { self.rng.range(0.24, 0.34) } else { self.rng.range(0.14, 0.22) };
                    if !self.free_of_ents(x, y, r + 0.3) {
                        continue;
                    }
                    self.m.ents.push(if matches!(f, Feat::Bumpers) { Ent::Bumper { x, y, r } } else { Ent::Pillar { x, y, r } });
                    placed += 1;
                }
                placed > 0
            }
            Feat::Block => {
                for _ in 0..30 {
                    let fr_q = self.rng.range(0.2, 0.85);
                    let q = self.path_at(fr_q);
                    let (x, y) = (q.x.floor() as i32, q.y.floor() as i32);
                    let (bw, bh) = *self.rng.pick(&[(1, 1), (2, 1), (1, 2), (2, 2)]);
                    if !self.open_area(x, y, 2) || !self.open_area(x + bw - 1, y + bh - 1, 2) {
                        continue;
                    }
                    if !self.free_of_ents(x as f64 + bw as f64 / 2.0, y as f64 + bh as f64 / 2.0, 1.2) {
                        continue;
                    }
                    let mut protected = false;
                    for yy in y..y + bh {
                        for xx in x..x + bw {
                            protected |= self.is_protected(xx, yy);
                        }
                    }
                    if protected {
                        continue;
                    }
                    for yy in y..y + bh {
                        for xx in x..x + bw {
                            self.set(xx, yy, VOID);
                        }
                    }
                    return true;
                }
                false
            }
            Feat::Portal => {
                for _ in 0..30 {
                    let fr_a = self.rng.range(0.1, 0.35);
                    let a = self.path_at(fr_a);
                    let fr_b = self.rng.range(0.65, 0.9);
                    let b = self.path_at(fr_b);
                    let ax = a.x + self.rng.range(-1.2, 1.2);
                    let ay = a.y + self.rng.range(-1.2, 1.2);
                    let bx = b.x + self.rng.range(-1.2, 1.2);
                    let by = b.y + self.rng.range(-1.2, 1.2);
                    if !self.open_area(ax.floor() as i32, ay.floor() as i32, 1) || !self.open_area(bx.floor() as i32, by.floor() as i32, 1) {
                        continue;
                    }
                    if !self.free_of_ents(ax, ay, 0.8) || !self.free_of_ents(bx, by, 0.8) {
                        continue;
                    }
                    if (bx - self.m.cup[0]).hypot(by - self.m.cup[1]) < 2.5 {
                        continue;
                    }
                    self.m.ents.push(Ent::Portal { ax, ay, bx, by });
                    return true;
                }
                false
            }
        }
    }

    fn connected(&self) -> bool {
        let w = self.m.w;
        let start = (self.m.tee[0] as i32, self.m.tee[1] as i32);
        let goal = (self.m.cup[0] as i32, self.m.cup[1] as i32);
        let mut seen = vec![false; (w * self.m.h) as usize];
        let mut q = vec![start];
        seen[(start.1 * w + start.0) as usize] = true;
        while let Some((x, y)) = q.pop() {
            if (x, y) == goal {
                return true;
            }
            for (dx, dy) in DIRS_I {
                let (nx, ny) = (x + dx, y + dy);
                if self.m.in_bounds(nx, ny) && self.walk(nx, ny) && !seen[(ny * w + nx) as usize] {
                    seen[(ny * w + nx) as usize] = true;
                    q.push((nx, ny));
                }
            }
        }
        false
    }
}

fn build(seed: u64, opts: &GenOpts, attempt: u32) -> Option<Map> {
    let mut rng = Rng::new(seed.wrapping_add(attempt as u64 * 0x1234_5678_9ABC));
    let theme = opts.theme.clone().unwrap_or_else(|| rng.pick(&THEMES).to_string());
    let layout = match rng.weighted(&[3.0, 2.0, 1.5, 1.5, 1.0, 1.2]) {
        0 => Layout::Snake,
        1 => Layout::Rooms,
        2 => Layout::UTurn,
        3 => Layout::Split,
        4 => Layout::Arena,
        _ => Layout::Island,
    };
    let (w, h) = match layout {
        Layout::Arena => (rng.int(12, 15), rng.int(16, 20)),
        Layout::UTurn => (rng.int(12, 15), rng.int(14, 19)),
        _ => (rng.int(11, 15), rng.int(16, 23)),
    };
    let mut b = B { m: Map::new(w, h), rng, path: vec![], protect: vec![false; (w * h) as usize], theme: theme.clone() };
    let wd_main = b.rng.int(2, 3);
    let fw = w as f64;
    let fh = h as f64;
    let tee: (f64, f64);
    let cup: (f64, f64);
    match layout {
        Layout::Snake => {
            let turns = b.rng.int(2, 4);
            let mut pts = vec![];
            let mut left = b.rng.chance(0.5);
            let startx = b.rng.range(3.0, fw - 3.0);
            pts.push((startx, fh - 2.5));
            for i in 1..turns {
                let y = fh - 2.5 - (fh - 5.0) * i as f64 / turns as f64;
                let x = if left { b.rng.range(2.5, fw * 0.4) } else { b.rng.range(fw * 0.6, fw - 2.5) };
                left = !left;
                pts.push((x, y));
            }
            pts.push((b.rng.range(3.0, fw - 3.0), 2.5));
            b.carve_route(&pts, wd_main, true);
            tee = pts[0];
            cup = *pts.last().unwrap_or(&(fw / 2.0, 2.5));
        }
        Layout::Rooms => {
            let n = b.rng.int(2, 3);
            let mut centers = vec![];
            for i in 0..=n {
                let y = fh - 3.0 - (fh - 6.0) * i as f64 / n as f64;
                let x = b.rng.range(3.5, fw - 3.5);
                centers.push((x, y));
            }
            for (i, c) in centers.iter().enumerate() {
                let rw = b.rng.int(2, if i == 0 { 2 } else { 3 });
                let rh = b.rng.int(2, 3);
                let (cx, cy) = (c.0 as i32, c.1 as i32);
                b.carve_rect(cx - rw, cy - rh, cx + rw, cy + rh, GRASS);
            }
            b.carve_route(&centers, 2, true);
            tee = (centers[0].0, centers[0].1 + 1.0);
            cup = *centers.last().unwrap_or(&(fw / 2.0, 3.0));
        }
        Layout::UTurn => {
            let lx = b.rng.range(2.5, 3.5);
            let rx = b.rng.range(fw - 3.5, fw - 2.5);
            let top = 2.5;
            let pts = vec![(lx, fh - 2.5), (lx, top), (rx, top), (rx, b.rng.range(fh * 0.55, fh - 3.0))];
            b.carve_route(&pts, wd_main, false);
            // optional risky shortcut room in the middle
            if b.rng.chance(0.5) {
                let my = (fh * 0.5) as i32;
                b.carve_rect(lx as i32, my, rx as i32, my, WATER);
            }
            tee = pts[0];
            cup = pts[3];
        }
        Layout::Split => {
            let x0 = 2;
            let x1 = w - 3;
            let y0 = b.rng.int(5, 7);
            let y1 = h - b.rng.int(5, 7);
            b.carve_rect(x0, y0, x1, y1, GRASS);
            // central island splits the route in two
            let ix0 = x0 + b.rng.int(2, 3);
            let ix1 = x1 - b.rng.int(2, 3);
            let iy0 = y0 + 2;
            let iy1 = y1 - 2;
            let fill = if b.rng.chance(0.4) { WATER } else { VOID };
            b.carve_rect(ix0, iy0, ix1, iy1, fill);
            let tx = b.rng.range(4.0, fw - 4.0);
            let cx = b.rng.range(4.0, fw - 4.0);
            b.carve_route(&[(tx, fh - 2.5), (tx, y1 as f64)], 2, false);
            b.carve_route(&[(cx, y0 as f64), (cx, 2.5)], 2, false);
            // path samples down both sides for features
            let pts = vec![(tx, fh - 2.5), (x0 as f64 + 1.0, y1 as f64), (x0 as f64 + 1.0, y0 as f64), (cx, 2.5)];
            for i in 0..pts.len() - 1 {
                let (a, c) = (pts[i], pts[i + 1]);
                let len = (c.0 - a.0).hypot(c.1 - a.1).max(0.01);
                for k in 0..(len * 2.0) as usize {
                    let t = k as f64 / (len * 2.0);
                    b.path.push(PathPt { x: a.0 + (c.0 - a.0) * t, y: a.1 + (c.1 - a.1) * t, dx: (c.0 - a.0) / len, dy: (c.1 - a.1) / len });
                }
            }
            tee = (tx, fh - 2.5);
            cup = (cx, 2.5);
        }
        Layout::Arena => {
            b.carve_rect(2, 2, w - 3, h - 3, GRASS);
            let tee_x = b.rng.range(3.5, fw - 3.5);
            let cup_x = b.rng.range(3.5, fw - 3.5);
            tee = (tee_x, fh - 3.5);
            cup = (cup_x, 3.5);
            let pts = vec![tee, (fw / 2.0, fh / 2.0), cup];
            for i in 0..2 {
                let (a, c) = (pts[i], pts[i + 1]);
                let len = (c.0 - a.0).hypot(c.1 - a.1).max(0.01);
                for k in 0..(len * 2.0) as usize {
                    let t = k as f64 / (len * 2.0);
                    b.path.push(PathPt { x: a.0 + (c.0 - a.0) * t, y: a.1 + (c.1 - a.1) * t, dx: (c.0 - a.0) / len, dy: (c.1 - a.1) / len });
                }
            }
        }
        Layout::Island => {
            let startx = b.rng.range(3.0, fw - 3.0);
            let mid = (b.rng.range(3.0, fw - 3.0), fh * 0.55);
            let isl = (b.rng.range(4.0, fw - 4.0), 4.0);
            b.carve_route(&[(startx, fh - 2.5), mid, (isl.0, isl.1 + 4.0)], wd_main, true);
            // lake with an island green
            let (ix, iy) = (isl.0 as i32, isl.1 as i32);
            b.carve_rect(ix - 3, iy - 2, ix + 3, iy + 3, WATER);
            b.carve_rect(ix - 1, iy - 1, ix + 1, iy + 1, GRASS);
            // a ramp row facing the island, or a narrow bridge
            if b.rng.chance(0.5) {
                for x in ix - 1..=ix + 1 {
                    b.set(x, iy + 2, WATER);
                    if let Some(c) = b.m.cell_mut(x, iy + 4) {
                        *c = Cell { kind: RAMP, shape: FULL, dir: 0 };
                    }
                    b.set(x, iy + 3, WATER);
                }
            } else {
                b.set(ix, iy + 2, GRASS);
                b.set(ix, iy + 3, GRASS);
            }
            for x in ix - 3..=ix + 3 {
                if b.m.cell(x, iy + 4).kind == VOID {
                    b.set(x, iy + 4, GRASS);
                }
            }
            tee = (startx, fh - 2.5);
            cup = (ix as f64 + 0.5, iy as f64 + 0.5);
        }
    }
    if b.path.is_empty() {
        return None;
    }
    // snap tee and cup to cell centers and protect their surroundings
    let tee = (tee.0.floor() + 0.5, tee.1.floor() + 0.5);
    let cup = (cup.0.floor() + 0.5, cup.1.floor() + 0.5);
    for (cx, cy) in [tee, cup] {
        let (x, y) = (cx as i32, cy as i32);
        b.carve_rect(x - 1, y - 1, x + 1, y + 1, GRASS);
    }
    b.m.tee = [tee.0, tee.1];
    b.m.cup = [cup.0, cup.1];
    b.protect_around(tee.0, tee.1, 1.8);
    b.protect_around(cup.0, cup.1, 1.4);
    let first = b.path[b.path.len().min(6) - 1];
    b.m.tee_dir = (first.y - tee.1).atan2(first.x - tee.0);
    if (first.x - tee.0).hypot(first.y - tee.1) < 0.5 {
        b.m.tee_dir = (cup.1 - tee.1).atan2(cup.0 - tee.0);
    }

    b.smooth();

    // features
    let weights = theme_weights(&b.theme);
    let base = match layout {
        Layout::Arena => 4,
        Layout::Island => 2,
        _ => 3,
    };
    let n_feats = base + (opts.difficulty.min(4) as i32 + b.rng.int(0, 2)) / 2;
    let mut placed = 0;
    let mut tries = 0;
    while placed < n_feats && tries < 40 {
        tries += 1;
        let f = FEATS[b.rng.weighted(&weights)];
        let snapshot = (b.m.cells.clone(), b.m.ents.len());
        if b.feature(f) {
            if b.connected() {
                placed += 1;
            } else {
                b.m.cells = snapshot.0;
                b.m.ents.truncate(snapshot.1);
            }
        }
    }
    if matches!(layout, Layout::Arena) {
        // arenas are plinko boards: extra posts
        b.feature(Feat::Pillars);
        b.feature(Feat::Bumpers);
    }

    // powerup boxes along the route
    for frac in [0.3, 0.55, 0.8] {
        for _ in 0..30 {
            let fr = frac + b.rng.range(-0.1, 0.1);
            let q = b.path_at(fr);
            let x = q.x + b.rng.range(-0.6, 0.6);
            let y = q.y + b.rng.range(-0.6, 0.6);
            let ok = |k: u8| matches!(k, GRASS | ICE | SLOPE | SAND | MUD);
            if ok(b.m.surface_at(x, y).kind)
                && [(0.35, 0.0), (-0.35, 0.0), (0.0, 0.35), (0.0, -0.35)].iter().all(|(dx, dy)| b.m.surface_at(x + dx, y + dy).kind != VOID)
                && b.free_of_ents(x, y, 0.2)
            {
                b.m.boxes.push([x, y]);
                break;
            }
        }
    }

    if opts.moving_cup {
        let (x, y) = (cup.0 as i32, cup.1 as i32);
        let horiz = b.m.cell(x - 1, y).kind == GRASS && b.m.cell(x + 1, y).kind == GRASS;
        let vert = b.m.cell(x, y - 1).kind == GRASS && b.m.cell(x, y + 1).kind == GRASS;
        if horiz || vert {
            let (dx, dy) = if horiz { (0.9, 0.0) } else { (0.0, 0.9) };
            b.m.cup_path = Some(CupPath { ax: cup.0 - dx, ay: cup.1 - dy, bx: cup.0 + dx, by: cup.1 + dy, period: b.rng.range(4.0, 6.5) });
        }
    }

    b.m.theme = theme.clone();
    let noun = if b.rng.chance(0.5) { theme_noun(&theme, &mut b.rng) } else { *b.rng.pick(&NOUN) };
    b.m.name = format!("{} {}", b.rng.pick(&ADJ), noun);
    b.m.seed = seed;
    b.m.finalize();
    if b.m.dist_at(tee.0, tee.1) >= 999.0 {
        return None;
    }
    Some(b.m)
}

/// Generate a playable hole. Deterministic for (seed, opts).
pub fn generate(seed: u64, opts: &GenOpts) -> Map {
    for attempt in 0..14 {
        if let Some(mut m) = build(seed, opts, attempt)
            && let Some(strokes) = bot::solve(&m, &opts.rules, 5)
            // a straight hole-in-one is boring: only allow it rarely
            && (strokes > 1 || attempt >= 6)
        {
            m.par = (strokes + 1).clamp(2, 6);
            return m;
        }
    }
    fallback(seed, opts)
}

/// A plain dogleg that is always solvable.
fn fallback(seed: u64, opts: &GenOpts) -> Map {
    let mut m = Map::new(11, 18);
    for y in 2..16 {
        for x in 3..7 {
            m.cells[(y * 11 + x) as usize] = Cell::new(GRASS);
        }
    }
    for y in 2..5 {
        for x in 3..9 {
            m.cells[(y * 11 + x) as usize] = Cell::new(GRASS);
        }
    }
    m.tee = [4.5, 14.5];
    m.cup = [7.5, 3.5];
    m.theme = opts.theme.clone().unwrap_or_else(|| "meadow".into());
    m.name = "Old Faithful".into();
    m.seed = seed;
    m.boxes = vec![[5.0, 9.0]];
    m.finalize();
    m.par = 3;
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_solvable_holes_quickly() {
        let start = std::time::Instant::now();
        for seed in 0..12u64 {
            let opts = GenOpts { theme: None, rules: Rules::default(), moving_cup: seed % 3 == 0, difficulty: seed as u32 % 5 };
            let m = generate(seed * 7919, &opts);
            assert!(!m.walls.is_empty());
            assert!(m.dist_at(m.tee[0], m.tee[1]) < 999.0, "tee reachable");
            assert!(m.par >= 2);
        }
        eprintln!("12 holes in {:?}", start.elapsed());
    }

    #[test]
    fn same_seed_same_hole() {
        let opts = GenOpts { theme: None, rules: Rules::default(), moving_cup: false, difficulty: 2 };
        let a = generate(42, &opts);
        let b = generate(42, &opts);
        assert_eq!(a.walls, b.walls);
        assert_eq!(a.name, b.name);
        assert_eq!(a.par, b.par);
    }
}

#[cfg(test)]
mod diag {
    use super::*;
    #[test]
    fn print_holes() {
        let mut fallbacks = 0;
        for seed in 0..40u64 {
            let opts = GenOpts { theme: None, rules: Rules::default(), moving_cup: false, difficulty: 2 };
            let t = std::time::Instant::now();
            let mut tried = 0;
            let mut ok = None;
            for attempt in 0..14 {
                tried += 1;
                if let Some(m) = build(seed * 7919, &opts, attempt) {
                    if let Some(s) = bot::solve(&m, &opts.rules, 5) { ok = Some((m, s)); break; }
                }
            }
            match ok {
                Some((m, s)) => { if seed < 4 { dump(&m); } eprintln!("seed {seed:2}: {:>18} {:8} {}x{} walls={:3} ents={} boxes={} solved={s} attempts={tried} {:?}", m.name, m.theme, m.w, m.h, m.walls.len(), m.ents.len(), m.boxes.len(), t.elapsed()) }
                None => { fallbacks += 1; eprintln!("seed {seed:2}: FALLBACK {:?}", t.elapsed()) }
            }
        }
        eprintln!("fallbacks: {fallbacks}/40");
    }
    fn dump(m: &Map) {
        for y in 0..m.h {
            let mut line = String::new();
            for x in 0..m.w {
                let c = m.cell(x, y);
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let ch = if (cx - m.tee[0]).abs() < 0.1 && (cy - m.tee[1]).abs() < 0.1 { 'T' }
                    else if (cx - m.cup[0]).abs() < 0.1 && (cy - m.cup[1]).abs() < 0.1 { 'O' }
                    else if m.boxes.iter().any(|b| b[0].floor() as i32 == x && b[1].floor() as i32 == y) { '?' }
                    else { match (c.kind, c.shape) { (VOID, _) => ' ', (_, 1) => '/', (_, 2) => '\\', (_, 3) => '/', (_, 4) => '\\',
                        (GRASS, _) => '.', (SAND, _) => ':', (ICE, _) => '_', (WATER, _) => '~', (BOOST, _) => '>', (SLOPE, _) => 's', (RAMP, _) => '^', (MUD, _) => '%', _ => '#' } };
                line.push(ch); line.push(ch);
            }
            eprintln!("  |{line}|");
        }
        eprintln!("  ents: {:?}", m.ents.iter().map(|e| format!("{:?}", e).split_whitespace().next().unwrap_or("").to_string()).collect::<Vec<_>>());
    }
}
