//! Act3 economy, placement and battle simulation. Callers supply economy actions through a seat.
//! The native placement provider and historical policy tools are independently selectable.
pub mod jsmath;
pub mod rng;
pub mod jsv;
pub mod version;
pub mod data;
pub mod waves;
pub mod pool;
pub mod game;
pub mod band;
pub mod ev;
pub mod player;
pub mod bonds;
pub mod board;
pub mod effects;
pub mod command;
pub mod choices;
pub mod bot;
pub mod grid;
pub mod detmath;
pub mod sim;
pub mod battle;
pub mod botsell;
pub mod env;
pub mod seat;
pub mod placement;
pub mod rehearsal;
pub mod live;
pub mod trace;
pub mod econ;
pub mod diy;
pub mod teach;
pub mod gen;
pub mod lpfeat;
pub mod fixes;
pub mod realfix;
pub mod livefix;

#[cfg(feature = "legacy-tools")]
pub mod coop;
#[cfg(feature = "legacy-tools")]
pub mod legacy;
// Preserve pre-refactor Rust imports for legacy-tools clients.
#[cfg(feature = "legacy-tools")]
pub use legacy::{fachain, genobj, layercap, serve, stake, theory, tprof};
