//! match/combat.js — execute a normal field before round settlement.
use super::{spec::{live_normal_opts, normal_seed}, SimCtx};
use crate::game::{Game, settlement::{empty_per_player, reconcile_command_chests}};
use crate::waves::field::normal_wave;
use serde_json::{json, Value};

/// the live normal field of the round (ECON_REAL): _ccField → _runOnServer (HeadlessJob: stepped to its end, at most
/// HARD_CAP_SECONDS) → _finishCombat (reconcileCommandChests). Returns the player's perPlayer result.
pub fn run_normal_live(g: &mut Game, sim: &SimCtx) -> Value { run_normal_logged(g, sim).0 }
/// The same field with its `stats` when they are on
pub fn run_normal_logged(g: &mut Game, sim: &SimCtx) -> (Value, Option<Value>) {
    run_normal_seeded(g, sim, None)
}

/// `battle_seed` replaces the match seed in this field's battle stream only; the enemies still follow the match.
pub(crate) fn run_normal_seeded(g: &mut Game, sim: &SimCtx, battle_seed: Option<u32>) -> (Value, Option<Value>) {
    let wave = normal_wave(g.d, &g.setup, g.round);
    let mut spec = live_normal_opts(g, &sim.seat, &wave);
    if let Some(s) = battle_seed { spec["seed"] = json!(normal_seed(s, g.round)); }
    let seed = spec["seed"].as_u64().unwrap() as u32;
    let mut b = crate::sim::Battle::new(sim.data.clone(), &spec, seed, "n:ai_0");
    if super::stats_on() { b.fight_log = Some(Default::default()); }
    // layercap's live collection (sh_env layercap): the round's own field with a log (the log moves nothing)
    #[cfg(feature = "legacy-tools")]
    let lc = crate::layercap::live_attach(&mut b);
    let cap = (3700.0 / b.dt).ceil() as usize;
    // SH_DUMP_BATTLES=<file>: append each live normal battle (spec, seed, fieldId) for tools/synth_ref.mjs → sim_check
    if let Some(p) = std::env::var("SH_DUMP_BATTLES").ok().filter(|s| !s.is_empty()) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "{}", json!({"r": g.round, "game": g.seed, "seed": seed, "fieldId": "n:ai_0", "cap": cap, "spec": spec}));
        }
    }
    let mut t = 0usize;
    while !b.finished && t < cap { b.step(); t += 1; }
    if !b.finished { b.force_end("timeout"); }
    #[cfg(feature = "legacy-tools")]
    crate::tprof::battle(crate::tprof::FINAL, t);
    let pp = b.result.as_ref().and_then(|r| r.get("perPlayer")).and_then(|x| x.get("ai_0")).cloned().filter(|x| !x.is_null()).unwrap_or_else(empty_per_player);
    #[cfg(feature = "legacy-tools")]
    if let Some(l) = lc { crate::layercap::live_fight(&mut b, &l, t, g, "normal", &pp, &json!({ "leaked": pp.get("leaked").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0), "killed": pp.get("killed") })); }
    reconcile_command_chests(g, &pp);
    let stats = super::stats(&mut b, &pp);
    (pp, stats)
}
