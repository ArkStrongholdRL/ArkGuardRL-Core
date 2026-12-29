//! PlayerState methods (server/match/player/*.js) for 规程 (config.version.rules.equipHand = true: the hand holds chess
//! and summons, temp[0..4] is the permanent equipment row, temp[5..] the hidden overflow queue).

mod acquire;
mod basics;
mod economy;
mod items;
mod pieces;
mod placement;
mod prep;
mod round;
#[cfg(test)]
mod tests;

use crate::game::{in_field, Key};

const ERR_BAD_TARGET: &str = "BAD_TARGET";
const ERR_BAD_TILE: &str = "BAD_TILE";
const ERR_SOLD_OUT: &str = "SOLD_OUT";
const ERR_NO_FUNDS: &str = "NO_FUNDS";
const ERR_HAND_FULL: &str = "HAND_FULL";
const ERR_BOARD_FULL: &str = "BOARD_FULL";
const ERR_MAX_LEVEL: &str = "MAX_LEVEL";
const ERR_WRONG_PHASE: &str = "WRONG_PHASE";
const ERR_ELIMINATED: &str = "ELIMINATED";
const ERR_TEMP_NOT_EMPTY: &str = "TEMP_NOT_EMPTY";

/// board.js freeSlot: right → left
pub fn free_slot<T>(arr: &[Option<T>]) -> Option<usize> { (0..arr.len()).rev().find(|&i| arr[i].is_none()) }

/// shared/constants.js BOND_LAYER_CAP: the one bond layer cap (prep and battle; a balance change that moves it edits
/// shared/constants.js — re-check this mirror, NOTES.md 平衡调整核对清单)
pub const BOND_LAYER_CAP: f64 = 999.0;
/// shared/constants.js layerGainRoom(before, n): min(n, BOND_LAYER_CAP − before), never negative
pub fn layer_gain_room(before: f64, n: f64) -> f64 {
    if !(n > 0.0) { return 0.0; }
    let b = if before.is_finite() && before > 0.0 { before } else { 0.0 };
    (n.min(BOND_LAYER_CAP - b)).max(0.0)
}

/// board.js canPlace(map, pos, r, c)
pub fn can_place(map: &[(Key, bool)], pos: &str, r: i32, c: i32) -> bool {
    if !in_field(r, c) { return false; }
    let cls = match map.iter().find(|x| x.0 == (r, c)) { Some(x) => x.1, None => return false };
    match pos { "melee" => cls, "high" => !cls, _ => true }
}
