//! Execute solo fields (match/combat.js, match/bossRounds.js). The match
//! commits results in game::settlement. Candidate scoring stays outside the runner.
pub mod input;
pub mod preview;
pub mod spec;
#[cfg(test)]
mod tests;
pub use input::{battle_input, content_info, SeatTables};
use crate::game::{Game, settlement::{empty_per_player, reconcile_command_chests}};
use crate::jsv::jn;
use crate::realfix::timing::boss_time_scale;
use crate::sim::defs::SimData;
use crate::waves::field::normal_wave;
use serde_json::{json, Value};
use spec::live_normal_opts;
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

/// the live normal field of the round (ECON_REAL): _ccField → _runOnServer (HeadlessJob: stepped to its end, at most
/// HARD_CAP_SECONDS) → _finishCombat (reconcileCommandChests). Returns the player's perPlayer result.
pub fn run_normal_live(g: &mut Game, sim: &SimCtx) -> Value {
    let wave = normal_wave(g.d, &g.setup, g.round);
    let spec = live_normal_opts(g, &sim.seat, &wave);
    let seed = spec["seed"].as_u64().unwrap() as u32;
    let mut b = crate::sim::Battle::new(sim.data.clone(), &spec, seed, "n:ai_0");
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
    pp
}

// ---------------------------------------------------------------------------------------------------------------
// the live boss rounds (bossRounds.js startFinalAssault → the server-run boss field → _finishFinal)

/// the outcome of one live boss field: (victory, the player's perPlayer result, the battle's reason)
pub struct FinalOut { pub victory: bool, pub pp: Value, pub reason: Option<String>, pub ticks: usize, pub spec: Value,
    /// the field's battle seed and the leader-pool damage per unit [name, dealt, hits, most hits at one time] (SH_FASTBOSS)
    pub bseed: u32, pub tally: Vec<Value>,
    /// the field's countdown (levelTime[round], else overtimeAfterReal) and combatTimeScale (the time bonus)
    pub lt: f64, pub scale: f64, pub elapsed_real: f64,
    /// the leader pool at the field's end: (hp, maxHp) (env_full ECON_REAL: the share of the pool depleted)
    pub pool: (f64, f64) }

/// SH_DIG_DUMP: the full unit state (sim_check full_state's layout)
fn dig_state(b: &crate::sim::Battle) -> Vec<Value> {
    b.units.iter().map(|u| {
        let sp = u.skill.as_ref().map(|s| Value::from(s.sp)).unwrap_or(Value::Null);
        let kind = match u.kind { crate::sim::Kind::Op => "op", crate::sim::Kind::Token => "token", crate::sim::Kind::Enemy => "enemy", crate::sim::Kind::Device => "device" };
        let buffs: Vec<Value> = u.buffs.iter().map(|x| { let x = x.borrow(); json!([x.key, x.stacks, if x.time_left.is_finite() { Value::from(x.time_left) } else { Value::Null }]) }).collect();
        json!([u.id, kind, u.def_id, if u.alive { 1 } else { 0 }, if u.deployed { 1 } else { 0 }, u.x, u.y, u.hp, sp, buffs])
    }).collect()
}

/// startFinalAssault(hidden) for the solo bot seat: the boss field built from the live board (battleInput + lpForBoss +
/// onBattleStart), run as the match's FieldRunner runs a server-side client-combat field (CreditPool over the round's pool,
/// enemyLeak / lpLoss on the team LP, the overtime drain, the team-LP force end, HARD_CAP_SECONDS), with the teacher's
/// patches.mjs layer gains on
pub fn run_final(g: &mut Game, sim: &SimCtx, hidden: bool, team_lp: &mut f64) -> FinalOut {
    run_final_observed(g, sim, hidden, team_lp, None)
}

/// Optional audit consumer. The field runs the same step and overtime loop in both modes.
pub trait FinalObserver {
    fn attach(&mut self, battle: &mut crate::sim::Battle);
    fn frame(&mut self, battle: &crate::sim::Battle, team_lp: f64);
}
pub fn run_final_observed(g: &mut Game, sim: &SimCtx, hidden: bool, team_lp: &mut f64, observer: Option<&mut dyn FinalObserver>) -> FinalOut {
    run_final_profile(g, sim, hidden, team_lp, observer, false)
}

/// The lower-policy benchmark can also use the original, unpressured L20
/// round table and native countdown. Regular game callers always pass false.
pub(crate) fn run_final_profile(g: &mut Game, sim: &SimCtx, hidden: bool, team_lp: &mut f64, mut observer: Option<&mut dyn FinalObserver>, normal20: bool) -> FinalOut {
    let (spec, seed, max_hp) = spec::live_boss_opts(g, sim, hidden, *team_lp, normal20);
    let br = &sim.data.raw["game"]["bossRules"];
    if let Some(p) = std::env::var("SH_DUMP_BATTLES").ok().filter(|s| !s.is_empty()) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "{}", json!({"r": g.round, "game": g.seed, "seed": seed, "fieldId": "b1", "spec": spec}));
        }
    }
    let mut b = crate::sim::Battle::with_pool(sim.data.clone(), &spec, seed, "b1", Some(crate::sim::boss::BossPool::credit(max_hp, max_hp)));
    #[cfg(feature = "legacy-tools")]
    let lc = crate::layercap::live_attach(&mut b);
    let team = Rc::new(std::cell::Cell::new(*team_lp));
    let loss = { let team = team.clone(); Rc::new(move |n: f64| { if team.get().is_nan() || !n.is_finite() || !(n > 0.0) { return; } team.set(crate::jsmath::max(0.0, team.get() - n)); }) };
    { let l = loss.clone(); b.on("enemyLeak", Rc::new(move |bt: &mut crate::sim::Battle, c: &mut crate::sim::hooks::Ctx| { if let Some(e) = c.enemy { let r = bt.units[e].lpr; l(if r.is_finite() && r >= 0.0 { r } else { 1.0 }); } }), -1000.0, crate::sim::hooks::Owner::Tag("match".into()), false); }
    { let l = loss.clone(); b.on("lpLoss", Rc::new(move |_bt: &mut crate::sim::Battle, c: &mut crate::sim::hooks::Ctx| l(c.amount)), -1000.0, crate::sim::hooks::Owner::Tag("match".into()), false); }
    let lt = br["levelTime"].get(g.round.to_string()).and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan());
    let start_real = lt.unwrap_or(br["overtimeAfterReal"].as_f64().unwrap());
    let scale = if normal20 { br["timeScale"].as_f64().unwrap_or(2.0) } else { boss_time_scale(br, g.d.is_solo()) };
    let drain = br["overtimeDrainReal"].as_f64().unwrap();
    let cap = (3700.0 / b.dt).ceil() as usize;
    let (mut ticks, mut steps, mut applied) = (0usize, 0usize, 0.0f64);
    let pool_hp = |b: &crate::sim::Battle| b.shared_boss.as_ref().map(|p| p.hp()).unwrap_or(0.0);
    if let Some(obs) = observer.as_mut() { obs.attach(&mut b); }
    // SH_DIG_LIVE=<file> (debugging): every tick's state digest of the live leader field ("round tick digest teamLp"), and
    // with SH_DIG_DUMP=<tick> the full unit state at that tick (the `S` line, sim_check --dump's layout)
    let dig = std::env::var("SH_DIG_LIVE").ok().filter(|s| !s.is_empty());
    let dig_dump: Option<usize> = std::env::var("SH_DIG_DUMP").ok().and_then(|s| s.parse().ok());
    let mut dig_out = String::new();
    // SH_DIG_TRACE=a-b: the `damaged` events of ticks a..b (sim_check --trace's layout), on stderr
    if dig.is_some() {
        if let Some((t0, t1)) = std::env::var("SH_DIG_TRACE").ok().and_then(|s| { let v: Vec<u64> = s.split('-').filter_map(|x| x.parse().ok()).collect(); if v.len() == 2 { Some((v[0], v[1])) } else { None } }) {
            let round = g.round;
            b.on("damaged", Rc::new(move |bt: &mut crate::sim::Battle, c: &mut crate::sim::hooks::Ctx| {
                let t = bt.tick_count + 1; if t < t0 || t > t1 { return; }
                let id = |u: Option<usize>| u.map(|x| Value::from(bt.units[x].id)).unwrap_or(Value::Null);
                let typ = c.extra.get("type").cloned().unwrap_or(Value::Null);
                let tags = c.info.as_ref().map(|d| json!(d.borrow().tags)).unwrap_or(Value::Null);
                eprintln!("{}", json!(["dmg", round, t, id(c.source), id(c.credit), id(c.target), c.amount, typ, tags]));
            }), -100000.0, crate::sim::hooks::Owner::Tag("trace".into()), false);
        }
    }
    while ticks < cap {
        ticks += 1;
        if !b.finished {
            b.step(); steps += 1;
            if dig.is_some() {
                dig_out += &format!("{} {} {} {}\n", g.round, steps, b.digest(), team.get());
                if dig_dump == Some(steps) { dig_out += &format!("S {}\n", json!(dig_state(&b))); }
            }
        }
        let over = ticks as f64 * b.dt / scale - start_real;
        if normal20 && over >= -1e-8 {
            // Count the frame at the deadline, then stop without LP overtime.
            if !b.finished { b.force_end("timeout"); }
            break;
        }
        let due = if over >= 1.0 { over.floor() * drain } else { 0.0 };
        if due > applied { let d = due - applied; applied = due; loss(d); }
        if let Some(obs) = observer.as_mut() { obs.frame(&b, team.get()); }
        if team.get() <= 0.0 && pool_hp(&b) > 0.0 { b.force_end("forced"); break; }
        if b.finished { break; }
    }
    if let Some(p) = &dig { use std::io::Write; if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) { let _ = f.write_all(dig_out.as_bytes()); } }
    if !b.finished { b.force_end("timeout"); }
    *team_lp = team.get();
    let pp = b.result.as_ref().and_then(|r| r.get("perPlayer")).and_then(|x| x.get("ai_0")).cloned().unwrap_or(Value::Null);
    let pool = (pool_hp(&b), b.shared_boss.as_ref().map(|p| p.max_hp()).unwrap_or(max_hp));
    #[cfg(feature = "legacy-tools")]
    if let Some(l) = lc { let ph = pool_hp(&b); crate::layercap::live_fight(&mut b, &l, steps, g, if hidden { "hidden" } else { "final" }, &pp, &json!({ "victory": ph <= 0.0, "share": jn(if pool.1 > 0.0 { 1.0 - ph / pool.1 } else { 0.0 }) })); }
    let mut tl = b.leader_tally.clone(); tl.sort_by(|a, c| c.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let tally: Vec<Value> = tl.iter().map(|x| json!([b.units[x.0].name.clone(), jn(x.1.round()), x.2, x.5])).collect();
    FinalOut { victory: pool_hp(&b) <= 0.0, pp, reason: b.reason.clone(), ticks: steps, spec, pool, lt: start_real, scale, elapsed_real: steps as f64 * b.dt / scale, bseed: seed, tally }
}
