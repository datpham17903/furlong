//! The interface of the plugin, independent of the game and of Windows.
//!
//! A Rust port of the `/racedata` page of hakuraku
//! (<https://github.com/ayaliz/hakuraku>, MIT licence, see `LICENSE-hakuraku`).

mod app;
mod breakdown;
mod course_map;
mod details;
mod graph;
mod hud;
mod icons;
mod library;
mod moment;
mod replay;
pub mod settings;
mod table;
#[cfg(test)]
mod testing;
mod theme;
mod view;

pub use app::{App, Recorder, Tab};
pub use hud::Clock;
pub use settings::Platform;
