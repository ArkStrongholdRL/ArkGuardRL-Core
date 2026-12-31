//! Run one candidate field. Rehearsal and training share these result rows,
//! but choose their own seeds, scores and search budgets.
use super::spec::{normal_opts, boss_candidate_opts};
use super::SimCtx;
use crate::game::{Game, Plan};
use crate::jsv::sum_obj;
use crate::realfix::timing::boss_time_scale;
use crate::waves::field::WaveJs;
use serde_json::{json, Value};
use std::rc::Rc;

/// one teacher battle (the reference's teach/<seed>.jsonl line)
pub struct Record { pub r: i64, pub kind: &'static str, pub seed: u32, pub spec: Value, pub ticks: usize, pub reason: Option<String>, pub per_player: Value }

/// Both the teacher and layer analysis bound each candidate to 900 game seconds.
/// The legacy evaluator samples LP twice per second. In step mode check on each field tick,
/// like run_final, so a dead team cannot get an extra attack before the next sample.
pub(crate) fn step_leader_candidate(b: &mut crate::sim::Battle, remaining: impl Fn(f64) -> f64) -> usize {
    let cap = (900.0 / b.dt).ceil() as usize;
    let check = if b.dt == crate::sim::TICK { 15 } else { 1 };
    let mut ticks = 0;
    while ticks < cap && !b.finished && b.shared_boss.as_ref().is_some_and(|p| p.hp() > 0.0) {
        b.step();
        ticks += 1;
        if ticks % check == 0 && remaining(if b.dt == crate::sim::TICK { ticks as f64 / 30.0 } else { ticks as f64 * b.dt }) <= 0.0 { break; }
    }
    ticks
}

/// [LP cost, counted leaks, permanent layers, kills, temporary layers].
/// Candidate labels sum lpr. Settlement counts enemies or joint-defense survivors.
pub(crate) fn normal_metrics(pp: &Value, lp_cap: f64) -> [f64; 5] {
    let leaks = pp.get("leaked").and_then(Value::as_array).into_iter().flatten()
        .filter(|l| l.is_object() && l.get("counted") != Some(&Value::Bool(false)));
    let (lp, count) = leaks.fold((0.0, 0.0), |(lp, n), l| {
        (lp + l.get("lpr").and_then(Value::as_f64).filter(|x| x.is_finite()).unwrap_or(1.0), n + 1.0)
    });
    let killed = pp.get("killed").and_then(Value::as_f64).filter(|x| *x != 0.0 && !x.is_nan()).unwrap_or(0.0);
    [crate::jsmath::min(lp_cap, lp), count, sum_obj(pp.get("layerGains")), killed, sum_obj(pp.get("tempLayerGains"))]
}

pub(crate) fn normal(
    g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, s: u32, log: Option<&mut Vec<Record>>,
) -> [f64; 5] {
    let cap = ((if wave.time_limit != 0.0 && !wave.time_limit.is_nan() { wave.time_limit } else { 60.0 } + 5.0) * crate::sim::normal_tick().recip()).ceil() as usize;
    let lp_cap = g.d.config.get("lpCapPerRound").filter(|x| !x.is_null()).and_then(|x| x.as_f64()).unwrap_or(10.0);
    let spec = normal_opts(g, &sim.seat, wave, plan, s);
    // SH_DUMP_EVALS=<file> (2026-12-18): append each normal rehearsal (spec, seed, cap) for tools/synth_ref.mjs → sim_check —
    // battles a test builds through `serve` (a layout with a chosen summon on the board), written before they run
    if let Some(p) = std::env::var("SH_DUMP_EVALS").ok().filter(|x| !x.is_empty()) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "{}", json!({"r": g.round, "game": g.seed, "seed": s, "fieldId": "r:ai_0", "cap": cap, "spec": spec}));
        }
    }
    let mut b = crate::sim::Battle::new(sim.data.clone(), &spec, s, "r:ai_0");
    let mut t = 0;
    while t < cap && !b.finished { b.step(); t += 1; }
    if !b.finished { b.force_end("timeout"); }
    #[cfg(feature = "legacy-tools")]
    crate::tprof::battle(crate::tprof::NORMAL, t);
    let pp = b.result.as_ref().and_then(|r| r.get("perPlayer")).and_then(|x| x.get("ai_0")).cloned().unwrap_or(Value::Null);
    let row = normal_metrics(&pp, lp_cap);
    if let Some(log) = log { log.push(Record { r: g.round, kind: "normal", seed: s, spec, ticks: t, reason: b.reason.clone(), per_player: pp }); }
    row
}

/// [pool share, victory, elapsed seconds, permanent layers, temporary layers].
pub(crate) fn boss(
    g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, s: u32, hidden: bool, log: Option<&mut Vec<Record>>,
) -> Option<[f64; 5]> {
    if plan.is_empty() { return None; }
    let br = &super::boss_rules(g.d, sim);
    let lt = br["levelTime"].get(g.round.to_string()).and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan());
    let after = lt.unwrap_or(br["overtimeAfterReal"].as_f64().unwrap());
    let (ts, drain) = (boss_time_scale(br, g.d.is_solo()), br["overtimeDrainReal"].as_f64().unwrap());
    let due = |gt: f64| { let over = gt / ts - after; if over >= 1.0 { over.floor() * drain } else { 0.0 } };
    // A co-op team pays for leaks and overtime together. The screen does not show the other seats' life, so there it counts as like this one's.
    let lp0 = crate::jsmath::max(1.0, g.coop_team_lp.unwrap_or(g.lp * if g.d.is_solo() { 1.0 } else { 4.0 }));
    let mut spec = boss_candidate_opts(g, sim, wave, plan, hidden);
    let pool_hp = spec["boss"]["poolHp"].as_f64().unwrap();
    spec["seed"] = json!(s);
    // patches.mjs bossLayers: the boss fields' layer gains are on
    let gains = std::mem::replace(&mut spec["flags"]["layerGainsEnabled"], json!(true));
    let mut b = crate::sim::Battle::with_pool(sim.data.clone(), &spec, s, "rb:ai_0", Some(crate::sim::boss::BossPool::shared(pool_hp)));
    spec["flags"]["layerGainsEnabled"] = gains;
    let lost = Rc::new(std::cell::Cell::new(0.0f64));
    { let l = lost.clone(); b.on("enemyLeak", Rc::new(move |bt: &mut crate::sim::Battle, c: &mut crate::sim::hooks::Ctx| { if let Some(e) = c.enemy { let r = bt.units[e].lpr; l.set(l.get() + if r.is_finite() && r >= 0.0 { r } else { 1.0 }); } }), -1000.0, crate::sim::hooks::Owner::Tag("pdata".into()), false); }
    { let l = lost.clone(); b.on("lpLoss", Rc::new(move |_bt: &mut crate::sim::Battle, c: &mut crate::sim::hooks::Ctx| { if c.amount > 0.0 { l.set(l.get() + c.amount); } }), -1000.0, crate::sim::hooks::Owner::Tag("pdata".into()), false); }
    let hp = |b: &crate::sim::Battle| b.shared_boss.as_ref().map(|p| p.hp()).unwrap_or(0.0);
    let t = step_leader_candidate(&mut b, |sec| lp0 - lost.get() - due(sec));
    #[cfg(feature = "legacy-tools")]
    crate::tprof::battle(crate::tprof::BOSS, t);
    let result = match &b.result { Some(r) => r.clone(), None => b.build_result() };
    let pp = result.get("perPlayer").and_then(|x| x.get("ai_0")).cloned().unwrap_or(Value::Null);
    let (h, m) = (hp(&b), b.shared_boss.as_ref().map(|p| p.max_hp()).unwrap_or(1.0));
    let row = [crate::jsmath::min(1.0, 1.0 - h / m), if h <= 0.0 { 1.0 } else { 0.0 }, crate::jsmath::round(t as f64 / b.dt.recip()), sum_obj(pp.get("layerGains")), sum_obj(pp.get("tempLayerGains"))];
    if let Some(log) = log { log.push(Record { r: g.round, kind: if hidden { "hidden" } else { "boss" }, seed: s, spec, ticks: t, reason: b.reason.clone(), per_player: pp }); }
    Some(row)
}
