//! The course of one hole: a grid of cells (with 45-degree half cells for smooth corners), the walls
//! derived from it, obstacles, and a distance field to the cup used by bots and the generator.
//! Units: one cell = 1.0. x grows right, y grows down (towards the tee).

use serde::Serialize;
use std::collections::{BinaryHeap, HashMap};

pub const VOID: u8 = 0;
pub const GRASS: u8 = 1;
pub const SAND: u8 = 2;
pub const ICE: u8 = 3;
pub const WATER: u8 = 4;
pub const BOOST: u8 = 5;
pub const SLOPE: u8 = 6;
pub const RAMP: u8 = 7;
pub const MUD: u8 = 8;

/// Shapes: 0 full square, 1..=4: the triangle that remains when the TL, TR, BR or BL corner is cut.
pub const FULL: u8 = 0;
pub const CUT_TL: u8 = 1;
pub const CUT_TR: u8 = 2;
pub const CUT_BR: u8 = 3;
pub const CUT_BL: u8 = 4;

/// Directions: 0 up (-y), 1 right, 2 down, 3 left.
pub const DIRS: [(f64, f64); 4] = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)];
pub const DIRS_I: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub kind: u8,
    pub shape: u8,
    pub dir: u8,
}

impl Cell {
    pub const fn new(kind: u8) -> Self {
        Self { kind, shape: FULL, dir: 0 }
    }
    pub fn walkable(&self) -> bool {
        self.kind != VOID
    }
    pub fn encode(&self) -> u32 {
        self.kind as u32 | (self.shape as u32) << 4 | (self.dir as u32) << 7
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Ent {
    /// Rotating arms around a hub.
    Windmill { x: f64, y: f64, len: f64, arms: u32, w: f64, ph: f64 },
    /// A bar that slides between a and b. `ang` is the bar's own orientation.
    Slider { ax: f64, ay: f64, bx: f64, by: f64, len: f64, ang: f64, period: f64, ph: f64 },
    /// Springy round bumper that launches the ball away.
    Bumper { x: f64, y: f64, r: f64 },
    /// Static round post.
    Pillar { x: f64, y: f64, r: f64 },
    /// Two-way teleporter.
    Portal { ax: f64, ay: f64, bx: f64, by: f64 },
}

pub const ARM_THICK: f64 = 0.09;
pub const SLIDER_THICK: f64 = 0.14;
pub const PORTAL_R: f64 = 0.32;
pub const HUB_R: f64 = 0.16;

impl Ent {
    /// Windmill arm segments at time t: (ax, ay, bx, by).
    pub fn arms_at(&self, t: f64, out: &mut Vec<(f64, f64, f64, f64)>) {
        if let Ent::Windmill { x, y, len, arms, w, ph } = *self {
            for i in 0..arms {
                let a = ph + w * t + i as f64 * std::f64::consts::TAU / arms as f64;
                out.push((x, y, x + len * a.cos(), y + len * a.sin()));
            }
        }
    }

    /// Slider bar center and velocity at time t.
    pub fn slider_at(&self, t: f64) -> Option<(f64, f64, f64, f64)> {
        if let Ent::Slider { ax, ay, bx, by, period, ph, .. } = *self {
            let k = std::f64::consts::TAU / period;
            let s = 0.5 - 0.5 * (k * t + ph).cos();
            let ds = 0.5 * (k * t + ph).sin() * k;
            Some((ax + (bx - ax) * s, ay + (by - ay) * s, (bx - ax) * ds, (by - ay) * ds))
        } else {
            None
        }
    }
}

/// A moving cup (mutator): oscillates between a and b.
#[derive(Clone, Debug, Serialize)]
pub struct CupPath {
    pub ax: f64,
    pub ay: f64,
    pub bx: f64,
    pub by: f64,
    pub period: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Map {
    pub w: i32,
    pub h: i32,
    #[serde(skip)]
    pub cells: Vec<Cell>,
    /// Wall segments [x1, y1, x2, y2].
    pub walls: Vec<[f64; 4]>,
    pub ents: Vec<Ent>,
    /// Powerup box positions.
    pub boxes: Vec<[f64; 2]>,
    pub tee: [f64; 2],
    pub cup: [f64; 2],
    pub cup_path: Option<CupPath>,
    pub par: u32,
    pub name: String,
    pub theme: String,
    pub seed: u64,
    /// Direction from the tee towards the course, for the default aim.
    pub tee_dir: f64,
    #[serde(skip)]
    pub wall_grid: Vec<Vec<u32>>,
    #[serde(skip)]
    pub dist: Vec<f32>,
}

pub const DF_RES: i32 = 4;

impl Map {
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            cells: vec![Cell::default(); (w * h) as usize],
            walls: vec![],
            ents: vec![],
            boxes: vec![],
            tee: [0.0; 2],
            cup: [0.0; 2],
            cup_path: None,
            par: 3,
            name: String::new(),
            theme: String::new(),
            seed: 0,
            tee_dir: -std::f64::consts::FRAC_PI_2,
            wall_grid: vec![],
            dist: vec![],
        }
    }

    pub fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h
    }

    pub fn cell(&self, x: i32, y: i32) -> Cell {
        if self.in_bounds(x, y) { self.cells[(y * self.w + x) as usize] } else { Cell::default() }
    }

    pub fn cell_mut(&mut self, x: i32, y: i32) -> Option<&mut Cell> {
        if self.in_bounds(x, y) { Some(&mut self.cells[(y * self.w + x) as usize]) } else { None }
    }

    /// The cell under a point, or VOID when the point is outside the cell's kept triangle.
    pub fn surface_at(&self, x: f64, y: f64) -> Cell {
        let cx = x.floor() as i32;
        let cy = y.floor() as i32;
        let c = self.cell(cx, cy);
        if c.kind == VOID || c.shape == FULL {
            return c;
        }
        let fx = x - cx as f64;
        let fy = y - cy as f64;
        let inside = match c.shape {
            CUT_TL => fx + fy >= 1.0,
            CUT_TR => fy >= fx,
            CUT_BR => fx + fy <= 1.0,
            CUT_BL => fy <= fx,
            _ => true,
        };
        if inside { c } else { Cell::default() }
    }

    pub fn cup_at(&self, t: f64) -> (f64, f64) {
        match &self.cup_path {
            Some(p) => {
                let s = 0.5 - 0.5 * (std::f64::consts::TAU * t / p.period).cos();
                (p.ax + (p.bx - p.ax) * s, p.ay + (p.by - p.ay) * s)
            }
            None => (self.cup[0], self.cup[1]),
        }
    }

    /// Polygon edges of a cell in integer corner coordinates.
    fn cell_edges(x: i32, y: i32, shape: u8) -> Vec<((i32, i32), (i32, i32))> {
        let tl = (x, y);
        let tr = (x + 1, y);
        let br = (x + 1, y + 1);
        let bl = (x, y + 1);
        match shape {
            CUT_TL => vec![(tr, br), (br, bl), (bl, tr)],
            CUT_TR => vec![(tl, br), (br, bl), (bl, tl)],
            CUT_BR => vec![(tl, tr), (tr, bl), (bl, tl)],
            CUT_BL => vec![(tl, tr), (tr, br), (br, tl)],
            _ => vec![(tl, tr), (tr, br), (br, bl), (bl, tl)],
        }
    }

    /// Build walls (edges not shared by two walkable polygons), merge collinear runs, then index
    /// them per cell, and compute the distance field.
    pub fn finalize(&mut self) {
        let mut count: HashMap<((i32, i32), (i32, i32)), u32> = HashMap::new();
        for y in 0..self.h {
            for x in 0..self.w {
                let c = self.cell(x, y);
                if !c.walkable() {
                    continue;
                }
                for (a, b) in Self::cell_edges(x, y, c.shape) {
                    let key = if a <= b { (a, b) } else { (b, a) };
                    *count.entry(key).or_insert(0) += 1;
                }
            }
        }
        let mut segs: Vec<((i32, i32), (i32, i32))> =
            count.into_iter().filter(|(_, n)| *n == 1).map(|(k, _)| k).collect();
        segs.sort();
        // Merge collinear, touching unit segments (only axis-aligned and diagonal ones exist).
        let mut merged: Vec<((i32, i32), (i32, i32))> = vec![];
        let mut used = vec![false; segs.len()];
        let index: HashMap<((i32, i32), (i32, i32)), usize> = segs.iter().enumerate().map(|(i, s)| (*s, i)).collect();
        for i in 0..segs.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let (a, mut b) = segs[i];
            let d = (b.0 - a.0, b.1 - a.1);
            loop {
                let next = ((b.0, b.1), (b.0 + d.0, b.1 + d.1));
                match index.get(&next) {
                    Some(&j) if !used[j] => {
                        used[j] = true;
                        b = next.1;
                    }
                    _ => break,
                }
            }
            merged.push((a, b));
        }
        self.walls = merged
            .into_iter()
            .map(|(a, b)| [a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64])
            .collect();

        // Spatial index: walls whose bounding box (grown by 0.6) touches the cell.
        self.wall_grid = vec![vec![]; (self.w * self.h) as usize];
        for (i, wseg) in self.walls.iter().enumerate() {
            let x0 = (wseg[0].min(wseg[2]) - 0.6).floor() as i32;
            let x1 = (wseg[0].max(wseg[2]) + 0.6).floor() as i32;
            let y0 = (wseg[1].min(wseg[3]) - 0.6).floor() as i32;
            let y1 = (wseg[1].max(wseg[3]) + 0.6).floor() as i32;
            for y in y0.max(0)..=y1.min(self.h - 1) {
                for x in x0.max(0)..=x1.min(self.w - 1) {
                    // only keep if the segment really passes near the cell
                    let (qx, qy) = closest_on_seg(x as f64 + 0.5, y as f64 + 0.5, wseg[0], wseg[1], wseg[2], wseg[3]);
                    let dx = (qx - (x as f64 + 0.5)).abs();
                    let dy = (qy - (y as f64 + 0.5)).abs();
                    if dx <= 1.1 && dy <= 1.1 {
                        self.wall_grid[(y * self.w + x) as usize].push(i as u32);
                    }
                }
            }
        }
        self.compute_distance_field();
    }

    pub fn walls_near(&self, x: f64, y: f64) -> &[u32] {
        let cx = x.floor() as i32;
        let cy = y.floor() as i32;
        if self.in_bounds(cx, cy) { &self.wall_grid[(cy * self.w + cx) as usize] } else { &[] }
    }

    fn compute_distance_field(&mut self) {
        let fw = self.w * DF_RES;
        let fh = self.h * DF_RES;
        let n = (fw * fh) as usize;
        let mut cost = vec![f32::INFINITY; n];
        for fy in 0..fh {
            for fx in 0..fw {
                let px = (fx as f64 + 0.5) / DF_RES as f64;
                let py = (fy as f64 + 0.5) / DF_RES as f64;
                let c = self.surface_at(px, py);
                cost[(fy * fw + fx) as usize] = match c.kind {
                    VOID => f32::INFINITY,
                    WATER => 5.0,
                    SAND | MUD => 1.8,
                    _ => 1.0,
                };
            }
        }
        // Posts and hubs block the field so bots plan around them.
        for e in &self.ents {
            if let Ent::Pillar { x, y, r } | Ent::Bumper { x, y, r } = *e {
                block_circle(&mut cost, fw, fh, x, y, r + 0.05);
            }
            if let Ent::Windmill { x, y, .. } = *e {
                block_circle(&mut cost, fw, fh, x, y, HUB_R + 0.05);
            }
        }
        let mut dist = vec![f32::INFINITY; n];
        let mut heap = BinaryHeap::new();
        let cx = (self.cup[0] * DF_RES as f64) as i32;
        let cy = (self.cup[1] * DF_RES as f64) as i32;
        if cx >= 0 && cy >= 0 && cx < fw && cy < fh {
            let i = (cy * fw + cx) as usize;
            dist[i] = 0.0;
            heap.push(Node(0.0, i as u32));
        }
        while let Some(Node(d, i)) = heap.pop() {
            let d = -d;
            if d > dist[i as usize] {
                continue;
            }
            let x = i as i32 % fw;
            let y = i as i32 / fw;
            for (dx, dy, len) in [
                (1, 0, 1.0f32),
                (-1, 0, 1.0),
                (0, 1, 1.0),
                (0, -1, 1.0),
                (1, 1, 1.4142),
                (1, -1, 1.4142),
                (-1, 1, 1.4142),
                (-1, -1, 1.4142),
            ] {
                let nx = x + dx;
                let ny = y + dy;
                if nx < 0 || ny < 0 || nx >= fw || ny >= fh {
                    continue;
                }
                let j = (ny * fw + nx) as usize;
                if !cost[j].is_finite() {
                    continue;
                }
                if dx != 0 && dy != 0 {
                    // no cutting corners through walls
                    if !cost[(y * fw + nx) as usize].is_finite() || !cost[(ny * fw + x) as usize].is_finite() {
                        continue;
                    }
                }
                let nd = d + len * 0.5 * (cost[i as usize] + cost[j]) / DF_RES as f32;
                if nd < dist[j] {
                    dist[j] = nd;
                    heap.push(Node(-nd, j as u32));
                }
            }
        }
        self.dist = dist;
    }

    /// Path distance from a point to the cup (in cells), large when unreachable.
    pub fn dist_at(&self, x: f64, y: f64) -> f64 {
        let fw = self.w * DF_RES;
        let fx = (x * DF_RES as f64).floor() as i32;
        let fy = (y * DF_RES as f64).floor() as i32;
        if fx < 0 || fy < 0 || fx >= fw || fy >= self.h * DF_RES {
            return 999.0;
        }
        let d = self.dist[(fy * fw + fx) as usize];
        if d.is_finite() {
            return d as f64;
        }
        // Points right next to a wall can fall in a blocked subcell: look around.
        let mut best = f32::INFINITY;
        for oy in -2..=2 {
            for ox in -2..=2 {
                let nx = fx + ox;
                let ny = fy + oy;
                if nx >= 0 && ny >= 0 && nx < fw && ny < self.h * DF_RES {
                    best = best.min(self.dist[(ny * fw + nx) as usize]);
                }
            }
        }
        if best.is_finite() { best as f64 + 0.3 } else { 999.0 }
    }

    /// Client payload: the map plus cells encoded as numbers.
    pub fn to_client(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).expect("map serializes");
        v["cells"] = serde_json::Value::from(self.cells.iter().map(Cell::encode).collect::<Vec<u32>>());
        v
    }
}

fn block_circle(cost: &mut [f32], fw: i32, fh: i32, x: f64, y: f64, r: f64) {
    let x0 = ((x - r) * DF_RES as f64).floor() as i32;
    let x1 = ((x + r) * DF_RES as f64).ceil() as i32;
    let y0 = ((y - r) * DF_RES as f64).floor() as i32;
    let y1 = ((y + r) * DF_RES as f64).ceil() as i32;
    for fy in y0.max(0)..y1.min(fh) {
        for fx in x0.max(0)..x1.min(fw) {
            let px = (fx as f64 + 0.5) / DF_RES as f64;
            let py = (fy as f64 + 0.5) / DF_RES as f64;
            if (px - x).hypot(py - y) < r {
                cost[(fy * fw + fx) as usize] = f32::INFINITY;
            }
        }
    }
}

#[derive(PartialEq)]
struct Node(f32, u32);
impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Node {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.partial_cmp(&o.0).unwrap_or(std::cmp::Ordering::Equal).then(self.1.cmp(&o.1))
    }
}

pub fn closest_on_seg(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> (f64, f64) {
    let dx = bx - ax;
    let dy = by - ay;
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-12 {
        return (ax, ay);
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0);
    (ax + dx * t, ay + dy * t)
}
