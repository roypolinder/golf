//! Powerups. Picked up from "?" boxes on the course; one can be held at a time.
//! Players further behind get more (and nastier) troll powerups, so the last player can always
//! fight back.

use super::rng::Rng;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pu {
    // self
    Rocket,
    Ghost,
    Magnet,
    Mulligan,
    BigCup,
    CrystalBall,
    // troll
    Freeze,
    IceAge,
    Drunk,
    Ink,
    Shockwave,
    Swap,
    Mine,
    TinyCup,
    BigBall,
    Earthquake,
}

pub const ALL: [Pu; 16] = [
    Pu::Rocket,
    Pu::Ghost,
    Pu::Magnet,
    Pu::Mulligan,
    Pu::BigCup,
    Pu::CrystalBall,
    Pu::Freeze,
    Pu::IceAge,
    Pu::Drunk,
    Pu::Ink,
    Pu::Shockwave,
    Pu::Swap,
    Pu::Mine,
    Pu::TinyCup,
    Pu::BigBall,
    Pu::Earthquake,
];

impl Pu {
    pub fn is_troll(self) -> bool {
        matches!(
            self,
            Pu::Freeze | Pu::IceAge | Pu::Drunk | Pu::Ink | Pu::Shockwave | Pu::Swap | Pu::Mine | Pu::TinyCup | Pu::BigBall | Pu::Earthquake
        )
    }

    /// Base weight, and how much more likely it gets for players at the back (0 leader .. 1 last).
    fn weight(self, behind: f64) -> f64 {
        let (base, back) = match self {
            Pu::Rocket => (1.0, 0.0),
            Pu::Ghost => (1.0, 0.2),
            Pu::Magnet => (0.7, 0.6),
            Pu::Mulligan => (0.9, 0.0),
            Pu::BigCup => (0.6, 0.6),
            Pu::CrystalBall => (0.9, 0.0),
            Pu::Freeze => (0.6, 1.0),
            Pu::IceAge => (0.7, 0.5),
            Pu::Drunk => (0.8, 0.4),
            Pu::Ink => (0.8, 0.3),
            Pu::Shockwave => (0.9, 0.3),
            Pu::Swap => (0.15, 1.4),
            Pu::Mine => (0.9, 0.2),
            Pu::TinyCup => (0.5, 0.8),
            Pu::BigBall => (0.7, 0.4),
            Pu::Earthquake => (0.6, 0.5),
        };
        base + back * behind
    }

    pub fn roll(rng: &mut Rng, behind: f64) -> Pu {
        let w: Vec<f64> = ALL.iter().map(|p| p.weight(behind)).collect();
        ALL[rng.weighted(&w)]
    }
}
