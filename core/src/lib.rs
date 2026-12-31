//! Race replay parsing and analysis.
//!
//! A Rust port of the `/racedata` page of hakuraku
//! (<https://github.com/ayaliz/hakuraku>, MIT licence, see `LICENSE-hakuraku`).
//! Names follow the original where that helps to compare the two.

pub mod analysis;
pub mod db;
pub mod gamedata;
pub mod heuristics;
pub mod json;
pub mod labels;
pub mod lottery;
pub mod physics;
pub mod race;
pub mod record;
pub mod sim;
pub mod skills;
pub mod table;
pub mod targeting;
pub mod tracks;

/// `Math.round` in JavaScript: halves go towards positive infinity.
pub fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}
