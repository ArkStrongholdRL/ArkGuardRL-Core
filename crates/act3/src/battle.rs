//! Execute solo fields (match/combat.js, match/bossRounds.js). The match
//! commits results in game::settlement. Candidate scoring stays outside the runner.
pub mod input;
pub mod preview;
pub mod spec;
#[cfg(test)]
mod tests;
pub use input::{battle_input, content_info, SeatTables};
mod normal;
mod boss;
pub use normal::{run_normal_live, run_normal_logged};
pub(crate) use normal::run_normal_seeded;
pub use boss::{run_final, run_final_observed, FinalObserver, FinalOut};
pub(crate) use boss::run_final_seeded;
#[cfg(feature = "legacy-tools")]
pub(crate) use boss::run_final_profile;
use crate::sim::defs::SimData;
use std::rc::Rc;

/// the per-thread battle data and the bot seat's tables
pub struct SimCtx { pub data: Rc<SimData>, pub seat: SeatTables }
impl SimCtx {
    pub fn load(path: &str) -> SimCtx {
        let data = Rc::new(SimData::load(path));
        // ECON_POTENTIAL: the defs and `cultivation` are exported at one potential (gen_simdata --potential; absent = 6)
        let (sp, ep) = (data.raw.get("potential").and_then(|x| x.as_i64()).unwrap_or(6), input::econ_potential().unwrap_or(6));
        if sp != ep { panic!("{}: exported at 潜能 {}, ECON_POTENTIAL gives {} — run tools/gen_simdata.mjs with --potential {} (and the same --diy)", path, sp, ep, ep); }
        let seat = SeatTables::from_simdata(&data.raw); SimCtx { data, seat }
    }
}

/// SH_BATTLE_STATS=1 (act3.load battle_stats): a round's own fight also returns `stats`. Rehearsals never do.
fn stats_on() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| std::env::var("SH_BATTLE_STATS").is_ok_and(|v| v == "1"))
}
/// The recorded fight and the seat's units as it ended, None when it kept no log. Fields: docs/usage.md.
fn stats(b: &mut crate::sim::Battle, pp: &serde_json::Value) -> Option<serde_json::Value> {
    use crate::jsmath::{fixed_num, round};
    use serde_json::json;
    let log = b.fight_log.take()?;
    let units: Vec<_> = b.players[0].units.iter().map(|&u| {
        let (x, n) = (&b.units[u], &b.units[u].ustats);
        json!({ "uid": x.uid, "id": x.def_id, "dmg": round(n.dmg), "kills": n.kills, "heal": round(n.heal), "taken": round(n.taken), "attacks": n.attacks,
            "alive": x.alive, "hp": fixed_num(x.hp_share(), 4), "first_death": log.first_death.get(&u).map(|t| fixed_num(*t, 3)) })
    }).collect();
    let gains = |k: &str| pp.get(k).cloned().unwrap_or_else(|| json!({}));
    Some(json!({ "units": units, "layers": gains("layerGains"), "temp_layers": gains("tempLayerGains"), "leaks": log.leaks, "kills": log.kills }))
}

/// The leader rules one seat of this match plays by: its share of the pool and the countdown. Simdata carries those of one mode,
/// 单人规程 20 in the published files, and SH_BOSSRULES replaces them for the whole process. A co-op match of another mode takes its
/// pools from the game data, and its countdown runs at the solo speed.
pub(crate) fn boss_rules<'a>(d: &crate::data::Data, sim: &'a SimCtx) -> std::borrow::Cow<'a, serde_json::Value> {
    use std::borrow::Cow;
    let own = &sim.data.raw["game"]["bossRules"];
    if d.is_solo() || own["modeId"] == d.mode_id { return Cow::Borrowed(own); }
    let mut rules = own.clone();
    for (id, hp) in rules["poolHp"].as_object_mut().into_iter().flatten() {
        if let Some(n) = d.rec("bosses", id).map(|b| &b["bloodByMode"][&d.mode_id]).filter(|n| n.is_number()) { *hp = n.clone(); }
    }
    rules["timeScale"] = crate::realfix::timing::boss_time_scale(own, true).into();
    Cow::Owned(rules)
}

thread_local! {
    /// the battle data of this thread (SH_SIMDATA, default scratch/simdata.json): the sim's defs are not Send
    static SIM: std::cell::RefCell<Option<Rc<SimCtx>>> = const { std::cell::RefCell::new(None) };
}
pub fn sim_ctx() -> Rc<SimCtx> {
    SIM.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                Rc::new(SimCtx::load(
                    &std::env::var("SH_SIMDATA").unwrap_or_else(|_| "scratch/simdata.json".into()),
                ))
            })
            .clone()
    })
}
