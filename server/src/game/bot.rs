//! Shot search: simulate many candidate shots with the real physics and keep the one that ends
//! closest to the cup along the path. Bots use it with noise; the course generator uses it to
//! prove each hole can be finished and to set par.

use super::map::Map;
use super::physics::{Ball, Rules, simulate};

#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub angle: f64,
    pub power: f64,
    pub score: f64,
}

fn score(map: &Map, start_d: f64, r: &super::physics::SimResult) -> f64 {
    if r.sunk {
        return -100.0 + r.time * 0.1;
    }
    if r.water {
        return start_d + 4.0;
    }
    let d = map.dist_at(r.x, r.y);
    let surf = map.surface_at(r.x, r.y).kind;
    let pen = match surf {
        super::map::SAND | super::map::MUD => 0.8,
        super::map::SLOPE | super::map::BOOST => 0.3,
        _ => 0.0,
    };
    d + pen
}

/// `effort` 1..=3 scales the number of candidates.
pub fn best_shot(map: &Map, rules: &Rules, ball: &Ball, t0: f64, effort: u32) -> Shot {
    let start_d = map.dist_at(ball.x, ball.y);
    let (angles, powers): (usize, &[f64]) = match effort {
        0 | 1 => (40, &[0.25, 0.4, 0.55, 0.75, 1.0]),
        2 => (64, &[0.18, 0.28, 0.4, 0.52, 0.65, 0.8, 1.0]),
        _ => (96, &[0.12, 0.2, 0.28, 0.36, 0.45, 0.55, 0.66, 0.8, 0.92, 1.0]),
    };
    let mut best = Shot { angle: 0.0, power: 0.5, score: f64::INFINITY };
    let consider = |a: f64, p: f64, best: &mut Shot| {
        let r = simulate(map, rules, ball, a, p, 1.0, t0, 14.0, None);
        let s = score(map, start_d, &r);
        if s < best.score {
            *best = Shot { angle: a, power: p, score: s };
        }
    };
    // straight at the cup with fine power steps (putts)
    let (cx, cy) = map.cup_at(t0);
    let direct = (cy - ball.y).atan2(cx - ball.x);
    let dd = (cx - ball.x).hypot(cy - ball.y);
    for k in 1..=10 {
        let p = (dd / 14.0 * (0.6 + k as f64 * 0.12)).clamp(0.05, 1.0);
        consider(direct, p, &mut best);
    }
    for ai in 0..angles {
        let a = ai as f64 / angles as f64 * std::f64::consts::TAU;
        for &p in powers {
            consider(a, p, &mut best);
        }
    }
    // refine around the best
    let mut step_a = std::f64::consts::TAU / angles as f64 / 2.0;
    let mut step_p = 0.06;
    for _ in 0..3 {
        let c = best;
        for da in [-1.0, -0.5, 0.5, 1.0] {
            for dp in [-1.0, 0.0, 1.0] {
                consider(c.angle + da * step_a, (c.power + dp * step_p).clamp(0.05, 1.0), &mut best);
            }
        }
        step_a *= 0.5;
        step_p *= 0.5;
    }
    best
}

/// Play the hole alone from the tee; returns the strokes needed, or None if not solved in `max`.
pub fn solve(map: &Map, rules: &Rules, max: u32) -> Option<u32> {
    let mut ball = Ball::new(map.tee[0], map.tee[1]);
    let mut t = 2.0;
    for stroke in 1..=max {
        let s = best_shot(map, rules, &ball, t, 1);
        if !s.score.is_finite() {
            return None;
        }
        let r = simulate(map, rules, &ball, s.angle, s.power, 1.0, t, 14.0, None);
        t += r.time + 1.0;
        if r.sunk {
            return Some(stroke);
        }
        if !r.water {
            ball.x = r.x;
            ball.y = r.y;
        }
    }
    None
}
