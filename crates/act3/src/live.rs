//! One decision on a match that is being played elsewhere: the seat is rebuilt from what the screen shows, then goes through
//! the same candidates and tokens as a simulated match. Live sessions advance a Game between observations. The networks
//! are the caller's: `decision` gives what the economy net reads, and `layout` / `evaluate` take the placement as a function.
//!
//! A request is {"state", "phase": "econ" | "offer" | "card" | "diy", "stats": {steps, buys, sells, refreshes}, "frozen",
//! "fielded": [uid], "benched": [uid], "exclude": [item id prefix], "enemyScale": [hp, speed, atk?, attack speed bonus?]}. `state` is the harness's
//! ScreenState: {"match": {round, stageId, bossId, hiddenBossId, disabledBonds, bondChoice, factions, sp}, "self": {lp, funds,
//! bandId, command, deployCap, shop, hand, temp, board, bonds, bounties, commandMarks, nextEnemies, deployTiles, deployField, diy}}.

mod bench;
mod decision;
mod import;
mod layout;
mod moves;
mod session;
mod transaction;
mod wave;

#[cfg(test)]
mod tests;

pub use crate::game::{preview_prep_end as prep_end, LiveView};
pub use bench::benchmark;
pub use decision::{decision, kill_chance, weakest, Decision};
pub use import::squad;
pub use layout::{evaluate, layout, layout_with_prep, placement};
pub use session::Session;
pub use transaction::{command as command_snapshot, transaction};
pub use wave::preview;

pub(crate) use import::{restore_command, restore_stats, seat};
#[cfg(test)]
pub(crate) use import::restore_shop_level;

use import::{chess, kind_id, restore_shop};
use crate::data::Data;
use crate::diy::ViewGuard;
use crate::env::Shared;
use crate::game::{Game, Kind, Offer, Piece, HAND_SIZE, TEMP_SIZE};
use serde_json::{json, Value};
use std::collections::BTreeSet;

type Res<T> = Result<T, String>;
/// the caller's placement: the generator's state (snapshot::state_of) → {"plan", "changed", "fallback"} (gen::Placement::respond)
pub type Place<'a> = &'a dyn Fn(&Value) -> Res<Value>;

fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] { v.get(k).and_then(|x| x.as_array()).map(|x| x.as_slice()).unwrap_or(&[]) }
fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(|x| x.as_str()) }
fn int(v: &Value, k: &str) -> Option<i64> { v.get(k).and_then(|x| x.as_i64()) }
fn num(v: &Value, k: &str) -> Option<f64> { v.get(k).and_then(|x| x.as_f64()) }
fn flag(v: &Value, k: &str) -> bool { v.get(k).and_then(|x| x.as_bool()).unwrap_or(false) }
