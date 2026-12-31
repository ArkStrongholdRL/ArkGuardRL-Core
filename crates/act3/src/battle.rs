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
pub use normal::run_normal_live;
pub use boss::{run_final, run_final_observed, FinalObserver, FinalOut};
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
