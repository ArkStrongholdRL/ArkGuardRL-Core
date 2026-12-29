//! Candidate evaluation, historical teacher search and training labels.
use crate::battle::preview;
use crate::game::{key_str, Dir, Game, Key, Kind};
use crate::jsv;
use crate::placement::generator::{gen_candidates, post_sync};
use crate::placement::plan::{board_plan, sig_of};
use crate::rehearsal::{leader_score, normal_score};
use crate::sim::enemy_schedule::{hard_buffs, HardGuard};
use crate::waves::field::selected_boss_wave;
use serde_json::{json, Value};

// Preserve the public paths used by economy and replay callers.
pub use crate::battle::input::{
    battle_input, content_info, cultivate_for, econ_cultivate, econ_potential, SeatTables,
};
pub use crate::battle::spec::{
    boss_candidate_opts, live_normal_opts, normal_opts, plan_board, sanitize_spawns,
};
pub use crate::battle::{run_final, run_final_observed, run_normal_live, FinalObserver, FinalOut, SimCtx};
pub use crate::game::settlement::{
    apply_temp_layers, commit_battle_layer_gains, credited_kills_of, empty_per_player,
    finish_final, finish_final_seat, living_chess, reconcile_command_chests, settle_normal,
    settle_normal_ex, settle_normal_stay,
};
pub use crate::game::Plan;
pub use crate::jsv::jn;
pub use crate::placement::generator::{
    direct_formation, gen_pick, gen_search_cfg, gen_search_normal_cfg, GenCfg, Generator,
};
pub use crate::placement::plan::{
    apply_plan, gen_check, plan_out, realize_plan, summon_change, summon_no_sim, SUMMON_NO_SIM,
};
pub use crate::placement::snapshot::{formation_groups, prep_positional, state_of, summon_info};
pub use crate::realfix::timing::boss_time_scale;
pub use crate::sim::enemy_schedule::{listed_effect, real_effect_list, BlendGuard};
pub use crate::sim::enemy_stats::{real_motion, set_motion};
pub use crate::waves::field::{
    boss_field_spawns, boss_flag_scale, boss_wave, boss_wave_solo, bounty_spawns, class_of,
    host_action, normal_wave, preview_info, route_by_motion, with_bounties, with_bounties_side,
    Action, WaveJs,
};

pub fn key_of(k: Key) -> String { key_str(k) }

// ---------------------------------------------------------------------------------------------------------------
// teacher2.mjs

/// W.teach: { PN, BN, BB, S, LAM, bossLowLp }
#[derive(Clone, Debug)]
pub struct TeachCfg { pub pn: f64, pub bn: usize, pub bb: usize, pub s: usize, pub lam: f64, pub boss_low_lp: f64 }
impl TeachCfg {
    pub fn from_env() -> TeachCfg {
        let n = |k: &str, d: f64| std::env::var(k).ok().filter(|v| !v.is_empty()).and_then(|v| v.parse::<f64>().ok()).filter(|x| *x != 0.0).unwrap_or(d);
        TeachCfg { pn: n("ECON_TEACH_PN", 0.4), bn: n("ECON_TEACH_BN", 24.0) as usize, bb: n("ECON_TEACH_BB", 60.0) as usize, s: n("ECON_TEACH_S", 2.0) as usize, lam: n("ECON_TEACH_LAM", 0.5),
            boss_low_lp: std::env::var("ECON_TEACH_LOWLP").ok().and_then(|v| v.parse().ok()).unwrap_or(0.5) }
    }
}
/// env_full's teacher stream: trs = (Math.imul(trs, 1664525) + 1013904223) >>> 0
#[derive(Clone)]
pub struct TeachRng { pub s: u32 }
impl TeachRng {
    pub fn new(seed: u32) -> TeachRng { TeachRng { s: (seed ^ 0x5bd1e995).wrapping_mul(2654435761) } }
    pub fn next(&mut self) -> f64 { self.s = self.s.wrapping_mul(1664525).wrapping_add(1013904223); self.s as f64 / 4294967296.0 }
}
const DIRS: [Dir; 4] = [Dir::Right, Dir::Up, Dir::Down, Dir::Left];

pub use crate::battle::preview::Record as TeachBattle;
pub struct Teacher { pub cfg: TeachCfg, pub battles: Vec<TeachBattle>, pub keep_battles: bool }

/// evalNormal's result: (v, res rows, pos)
pub struct Eval { pub v: f64, pub res: Vec<[f64; 5]>, pub pos: f64 }

impl Teacher {
    pub fn new(cfg: TeachCfg, keep_battles: bool) -> Teacher { Teacher { cfg, battles: vec![], keep_battles } }

    /// evalNormal(m, ps, gd, pieces, plan, seeds)
    pub fn eval_normal(&mut self, g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, seeds: &[u32]) -> Eval {
        #[cfg(feature = "legacy-tools")]
        let tp = crate::tprof::start();
        let e = self.eval_normal_run(g, sim, wave, plan, seeds);
        #[cfg(feature = "legacy-tools")]
        crate::tprof::stop(tp, crate::tprof::NORMAL);
        e
    }
    fn eval_normal_run(&mut self, g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, seeds: &[u32]) -> Eval {
        let res = seeds.iter().map(|&seed| {
            preview::normal(g, sim, wave, plan, seed, self.keep_battles.then_some(&mut self.battles))
        }).collect::<Vec<_>>();
        let pos = prep_positional(g, plan);
        let v = res.iter().fold(0.0, |a, r| a - r[0] + self.cfg.lam * (r[2] + r[4] + pos) + 0.001 * r[3]) / res.len() as f64;
        Eval { v, res, pos }
    }

    /// the evaluator of a round: evalNormal, or evalBoss (None when it has no rehearsal input)
    fn eval(&mut self, g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, seeds: &[u32], boss: Option<bool>) -> Option<Eval> {
        match boss { None => Some(self.eval_normal(g, sim, wave, plan, seeds)), Some(hidden) => self.eval_boss(g, sim, wave, plan, seeds, hidden) }
    }

    /// evalBoss(m, ps, gd, pieces, plan, seeds): the whole leader fight with the LP clock; objective pool share + faster kill
    pub fn eval_boss(&mut self, g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, seeds: &[u32], hidden: bool) -> Option<Eval> {
        #[cfg(feature = "legacy-tools")]
        let tp = crate::tprof::start();
        let e = self.eval_boss_run(g, sim, wave, plan, seeds, hidden);
        #[cfg(feature = "legacy-tools")]
        crate::tprof::stop(tp, crate::tprof::BOSS);
        e
    }
    fn eval_boss_run(&mut self, g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, seeds: &[u32], hidden: bool) -> Option<Eval> {
        if plan.is_empty() { return None; }
        let res = seeds.iter().map(|&seed| {
            preview::boss(g, sim, wave, plan, seed, hidden, self.keep_battles.then_some(&mut self.battles))
        }).collect::<Option<Vec<_>>>()?;
        let v = res.iter().fold(0.0, |a, r| a + r[0] + if r[1] != 0.0 { 0.2 * crate::jsmath::max(0.0, 1.0 - r[2] / 900.0) } else { 0.0 }) / res.len() as f64;
        Some(Eval { v, res, pos: prep_positional(g, plan) })
    }

    /// teach(m, ps, rnd, boss): the hill-climb; (start, best, cands) or None
    fn teach(&mut self, g: &mut Game, sim: &SimCtx, wave: &WaveJs, trnd: &mut TeachRng, boss: Option<bool>) -> Option<(Plan, Plan, Vec<Value>)> {
        let map = g.deploy_map_now();
        let chess_on: Vec<(u32, u16)> = g.board.v.iter().filter(|x| x.1.kind == Kind::Chess).map(|x| (x.1.uid, x.1.id)).collect();
        if chess_on.is_empty() { return None; }
        let mut legal: Vec<(u32, Vec<Key>)> = vec![];
        for (u, c) in &chess_on {
            let cls = g.d.econ().chess_place_class(*c);
            let mut ks = vec![];
            for r in (crate::game::FIELD_R0..=crate::game::FIELD_R1).rev() { for col in crate::game::FIELD_C0..=crate::game::FIELD_C1 { if crate::player::can_place(&map, cls, r, col) { ks.push((r, col)); } } }
            legal.push((*u, ks));
        }
        let legal_of = |u: u32| legal.iter().find(|x| x.0 == u).map(|x| &x.1);
        let steps = if boss.is_some() { self.cfg.bb } else { self.cfg.bn };
        let mut si: u64 = 0;
        let (seed, round) = (g.seed as u64, g.round as u64);
        let s_n = self.cfg.s;
        let mut seeds_for = || -> Vec<u32> { (0..s_n).map(|_| { si += 1; ((seed * 7919) as u32) ^ ((round * 31337) as u32) ^ ((si * 104729) as u32) }).collect() };
        let mut cands: Vec<Value> = vec![];
        let mut best = board_plan(g);
        let start = best.clone();
        let eval_rec = |me: &mut Teacher, g: &mut Game, plan: &Plan, seeds: Vec<u32>, cands: &mut Vec<Value>| -> Option<Eval> {
            let e = me.eval(g, sim, wave, plan, &seeds, boss)?;
            cands.push(json!({ "plan": plan_out(plan), "seeds": seeds, "res": e.res.iter().map(|r| r.iter().map(|x| jn(*x)).collect::<Vec<_>>()).collect::<Vec<_>>(), "pos": jn(e.pos) }));
            Some(e)
        };
        let s0 = seeds_for();
        eval_rec(self, g, &best, s0, &mut cands)?;
        for _ in 0..steps {
            let mut cand = best.clone();
            let f: Vec<u32> = best.iter().map(|x| x.0).filter(|u| legal_of(*u).is_some()).collect();
            if f.is_empty() { break; }
            let u = f[(trnd.next() * f.len() as f64).floor() as usize];
            let mv = trnd.next();
            let ix = |p: &Plan, u: u32| p.iter().position(|x| x.0 == u).unwrap();
            if mv < 0.4 {
                let free: Vec<Key> = legal_of(u).unwrap().iter().copied().filter(|k| !cand.iter().any(|x| x.1 == *k)).collect();
                if free.is_empty() { continue; }
                let k = free[(trnd.next() * free.len() as f64).floor() as usize];
                let i = ix(&cand, u); cand[i].1 = k;
                if trnd.next() < 0.5 { cand[i].2 = DIRS[(trnd.next() * 4.0).floor() as usize]; }
            } else if mv < 0.7 {
                let v = f[(trnd.next() * f.len() as f64).floor() as usize];
                if v == u { continue; }
                let (iu, iv) = (ix(&cand, u), ix(&cand, v));
                let (ku, kv) = (cand[iu].1, cand[iv].1);
                if !legal_of(u).unwrap().contains(&kv) || !legal_of(v).unwrap().contains(&ku) { continue; }
                cand[iu].1 = kv; cand[iv].1 = ku;
            } else {
                let i = ix(&cand, u);
                let d: Vec<Dir> = DIRS.iter().copied().filter(|x| *x != cand[i].2).collect();
                cand[i].2 = d[(trnd.next() * d.len() as f64).floor() as usize];
            }
            let seeds = seeds_for();
            let e = eval_rec(self, g, &cand, seeds.clone(), &mut cands);
            let inc = eval_rec(self, g, &best, seeds, &mut cands);
            if let (Some(e), Some(inc)) = (e, inc) { if e.v > inc.v + 1e-9 { best = cand; } }
        }
        Some((start, best, cands))
    }

    /// label(m, ps, rnd) for a normal round: (record, lp, leaks)
    pub fn label_normal(&mut self, g: &mut Game, sim: &SimCtx, trnd: &mut TeachRng) -> (Option<Value>, Option<f64>, Option<f64>) {
        if g.wave.is_none() { return (None, None, None); }
        let wave = normal_wave(g.d, &g.setup, g.round);
        let has_board = !g.board.v.is_empty();
        if !(has_board && trnd.next() < self.cfg.pn) {
            if !has_board { return (None, None, None); }
            let seed = ((g.seed as u64 * 7919) as u32) ^ ((g.round as u64 * 31337) as u32);
            let e = self.eval_normal(g, sim, &wave, &board_plan(g), &[seed]);
            return (None, Some(e.res[0][0]), Some(e.res[0][1]));
        }
        let st = state_of(g, &wave, false);
        let (start, best, cands) = match self.teach(g, sim, &wave, trnd, None) { Some(x) => x, None => return (None, None, None) };
        let so = plan_out(&start);
        let s0: Vec<Vec<f64>> = cands.iter().filter(|c| c["plan"] == so).flat_map(|c| c["res"].as_array().unwrap().iter().map(|r| r.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect::<Vec<f64>>()).collect::<Vec<_>>()).collect();
        let avg = |i: usize| if s0.is_empty() { None } else { Some(s0.iter().fold(0.0, |a, r| a + r[i]) / s0.len() as f64) };
        let mut rec = st;
        let o = rec.as_object_mut().unwrap();
        o.insert("start".into(), so); o.insert("best".into(), plan_out(&best)); o.insert("cands".into(), Value::Array(cands)); o.insert("src".into(), json!("econ-full2"));
        (Some(rec), avg(0), avg(1))
    }
}

impl Teacher {
    /// label(m, ps, rnd) for a boss round (Final Assault / Hidden Core): the record or None
    pub fn label_boss(&mut self, g: &mut Game, sim: &SimCtx, trnd: &mut TeachRng) -> Option<Value> {
        if g.board.v.is_empty() { return None; }
        let hidden = Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round();
        let bid = if hidden { g.setup.hidden_boss_id.clone() } else { g.boss_id.clone() }.unwrap_or_default();
        let wave = boss_wave(g.d, &g.setup, g.round, &bid);
        let st = state_of(g, &wave, true);
        let (start, best, cands) = self.teach(g, sim, &wave, trnd, Some(hidden))?;
        let mut rec = st;
        let o = rec.as_object_mut().unwrap();
        o.insert("start".into(), plan_out(&start)); o.insert("best".into(), plan_out(&best)); o.insert("cands".into(), Value::Array(cands)); o.insert("src".into(), json!("econ-full2"));
        Some(rec)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// teacher2.mjs pick(..., { noEval: true }): the scorer picker of ECON_REAL training (ECON_PICK=<ports>)

/// W.pick: the scorer servers (train/serve_scorer.py), the normal-round gate, every round (ECON_REAL_PICK=all) or boss only
#[derive(Clone, Debug)]
pub struct PickCfg { pub ports: Vec<u16>, pub gate: f64, pub all: bool }
impl PickCfg {
    /// ECON_PICK=<port,port…>, ECON_PICK_GATE (0.5), ECON_REAL_PICK=all
    pub fn from_env() -> Option<PickCfg> {
        let p = std::env::var("ECON_PICK").ok().filter(|s| !s.is_empty())?;
        let ports = p.split(',').map(|x| x.trim().parse::<u16>().unwrap_or_else(|_| panic!("ECON_PICK: bad port {}", x))).collect();
        let gate = std::env::var("ECON_PICK_GATE").ok().map(|s| jsv::str_to_number(&s)).unwrap_or(0.5);
        Some(PickCfg { ports, gate, all: std::env::var("ECON_REAL_PICK").map(|v| v == "all").unwrap_or(false) })
    }
}
/// pick's result: whether the pick differs from the start layout, the pick, the scorer's values of both
pub struct PickOut { pub changed: bool, pub pick: Plan, pub v_start: f64, pub v_pick: f64 }

/// scoreSync(port, state, cands, pos): POST {state, cands, pos} → obj (curl in the reference; one request per call)
fn score_sync(port: u16, body: &str) -> Result<Vec<f64>, String> {
    let (_, out) = post_sync(port, body, "scorer")?;
    let r: Value = serde_json::from_str(&out).map_err(|_| format!("scorer: {}", out.chars().take(200).collect::<String>()))?;
    match r.get("obj").and_then(|x| x.as_array()) {
        Some(a) => Ok(a.iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect()),
        None => Err(format!("scorer: {}", out.chars().take(200).collect::<String>())),
    }
}

/// pick(m, ps, rnd, { ...W.pick, noEval: true }): the start layout + 63 random edits (boss rounds: 1–2 edits and 3
/// refinement rounds around the top 6), scored by the server; a normal round keeps the start unless the predicted gain
/// exceeds the gate. Ok(None): nothing to pick (no wave, no board, no operator on it).
pub fn pick_noeval(g: &mut Game, trnd: &mut TeachRng, pc: &PickCfg) -> Result<Option<PickOut>, String> {
    let boss = crate::placement::is_leader(g);
    if (!boss && g.wave.is_none()) || g.board.v.is_empty() { return Ok(None); }
    let map = g.deploy_map_now();
    let chess_on: Vec<(u32, u16)> = g.board.v.iter().filter(|x| x.1.kind == Kind::Chess).map(|x| (x.1.uid, x.1.id)).collect();
    if chess_on.is_empty() { return Ok(None); }
    let mut legal: Vec<(u32, Vec<Key>)> = vec![];
    for (u, c) in &chess_on {
        let cls = g.d.econ().chess_place_class(*c);
        let mut ks = vec![];
        for r in (crate::game::FIELD_R0..=crate::game::FIELD_R1).rev() { for col in crate::game::FIELD_C0..=crate::game::FIELD_C1 { if crate::player::can_place(&map, cls, r, col) { ks.push((r, col)); } } }
        legal.push((*u, ks));
    }
    let legal_of = |u: u32| legal.iter().find(|x| x.0 == u).map(|x| &x.1);
    let edit = |plan: &Plan, rnd: &mut TeachRng| -> Option<Plan> {
        let mut cand = plan.clone();
        let f: Vec<u32> = cand.iter().map(|x| x.0).filter(|u| legal_of(*u).is_some()).collect();
        if f.is_empty() { return None; }
        let u = f[(rnd.next() * f.len() as f64).floor() as usize];
        let mv = rnd.next();
        let ix = |p: &Plan, u: u32| p.iter().position(|x| x.0 == u).unwrap();
        if mv < 0.4 {
            let free: Vec<Key> = legal_of(u).unwrap().iter().copied().filter(|k| !cand.iter().any(|x| x.1 == *k)).collect();
            if free.is_empty() { return None; }
            let k = free[(rnd.next() * free.len() as f64).floor() as usize];
            let i = ix(&cand, u); cand[i].1 = k;
            if rnd.next() < 0.5 { cand[i].2 = DIRS[(rnd.next() * 4.0).floor() as usize]; }
        } else if mv < 0.7 {
            let v = f[(rnd.next() * f.len() as f64).floor() as usize];
            if v == u { return None; }
            let (iu, iv) = (ix(&cand, u), ix(&cand, v));
            let (ku, kv) = (cand[iu].1, cand[iv].1);
            if !legal_of(u).unwrap().contains(&kv) || !legal_of(v).unwrap().contains(&ku) { return None; }
            cand[iu].1 = kv; cand[iv].1 = ku;
        } else {
            let i = ix(&cand, u);
            let d: Vec<Dir> = DIRS.iter().copied().filter(|x| *x != cand[i].2).collect();
            cand[i].2 = d[(rnd.next() * d.len() as f64).floor() as usize];
        }
        Some(cand)
    };
    let (steps, rounds) = if boss { (2, 3) } else { (1, 0) };
    let mutate = |plan: &Plan, rnd: &mut TeachRng| -> Plan {
        let k = if steps == 1 { 1 } else if rnd.next() < 0.4 { 2 } else { 1 };
        let mut c = plan.clone();
        for _ in 0..k { if let Some(x) = edit(&c, rnd) { c = x; } }
        c
    };
    let wave = if boss { selected_boss_wave(g) } else { normal_wave(g.d, &g.setup, g.round) };
    let st = state_of(g, &wave, boss);
    let start = board_plan(g);
    let port = pc.ports[(g.seed as usize) % pc.ports.len()];
    let mut seen: std::collections::HashSet<String> = Default::default();
    let mut scored: Vec<(Plan, f64)> = vec![];
    let mut add = |plans: Vec<Plan>, scored: &mut Vec<(Plan, f64)>| -> Result<(), String> {
        let fresh: Vec<Plan> = plans.into_iter().filter(|p| seen.insert(sig_of(p))).collect();
        if fresh.is_empty() { return Ok(()); }
        let body = json!({ "state": st, "cands": fresh.iter().map(plan_out).collect::<Vec<_>>(), "pos": fresh.iter().map(|p| jn(prep_positional(g, p))).collect::<Vec<_>>() }).to_string();
        let obj = score_sync(port, &body)?;
        for (i, p) in fresh.into_iter().enumerate() { let v = obj.get(i).copied().unwrap_or(f64::NAN); scored.push((p, v)); }
        Ok(())
    };
    let mut first = vec![start.clone()];
    for _ in 0..63 { first.push(mutate(&start, trnd)); }
    add(first, &mut scored)?;
    for _ in 0..rounds {
        let mut top: Vec<&(Plan, f64)> = scored.iter().collect();
        top.sort_by(|a, b| { let d = b.1 - a.1; if d > 0.0 { std::cmp::Ordering::Greater } else if d < 0.0 { std::cmp::Ordering::Less } else { std::cmp::Ordering::Equal } });
        let parents: Vec<Plan> = top.iter().take(6).map(|x| x.0.clone()).collect();
        let mut batch = vec![];
        for p in &parents { for _ in 0..8 { batch.push(mutate(p, trnd)); } }
        add(batch, &mut scored)?;
    }
    let v0 = scored[0].1;
    let mut bi = 0;
    for i in 1..scored.len() { if scored[i].1 > scored[bi].1 { bi = i; } }
    if !boss && scored[bi].1 - v0 <= pc.gate { bi = 0; }
    let changed = sig_of(&scored[bi].0) != sig_of(&start);
    Ok(Some(PickOut { changed, pick: scored[bi].0.clone(), v_start: v0, v_pick: scored[bi].1 }))
}

// ---------------------------------------------------------------------------------------------------------------
// Generator measurement, labels and battle search.

/// ECON_GEN_MEASURE=K:Sp:Sm (2026-12-13, placement plan step 1 — how much placement leaves): measure
/// only, the game goes on unchanged. At every leader prep (the Final Assault and each Hidden Core branch) and at a share
/// ECON_GEN_MEASURE_PN (default 0.3) of normal preps, after the layout: the board as it stands (the generator's greedy) and K of
/// the generator's samples are fought on Sp pick seeds (the teacher's objective); the board and the best candidate are then
/// fought again on Sm other seeds. One JSON line per prep to ECON_GEN_MEASURE_FILE: seed, round, kind, hidden core, candidates,
/// the two pick values, the two measured result rows (normal [LP lost, leaks, battle layers, kills, temp layers]; leader
/// [progress, kill, seconds, layers, temp layers]) and values. Its seeds and the generator's sampling RNG are its own.
fn gen_measure_cfg() -> Option<(usize, usize, usize)> {
    static C: std::sync::OnceLock<Option<(usize, usize, usize)>> = std::sync::OnceLock::new();
    *C.get_or_init(|| { let v = std::env::var("ECON_GEN_MEASURE").ok()?; let p: Vec<usize> = v.split(':').filter_map(|x| x.trim().parse().ok()).collect(); if p.len() == 3 { Some((p[0], p[1], p[2])) } else { None } })
}
pub fn gen_measure_on() -> bool { gen_measure_cfg().is_some() }
pub fn gen_measure(g: &mut Game, gc: &GenCfg) {
    let (k, sp, sm) = match gen_measure_cfg() { Some(x) => x, None => return };
    if g.board.v.is_empty() || !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) { return; }
    let boss = crate::placement::is_leader(g);
    if !boss && g.wave.is_none() { return; }
    let h = (g.seed.wrapping_mul(2654435761) ^ (g.round as u32).wrapping_mul(0x9e3779b9)) as f64 / u32::MAX as f64;
    let pn: f64 = std::env::var("ECON_GEN_MEASURE_PN").ok().and_then(|x| x.parse().ok()).unwrap_or(0.3);
    if !boss && h >= pn { return; }
    if g.board.v.iter().any(|x| x.1.kind == Kind::Chess && g.d.ch(x.1.id).is_diy) { return; }
    let hidden = boss && Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round();
    let bid = if hidden { g.setup.hidden_boss_id.clone() } else { g.boss_id.clone() }.unwrap_or_default();
    let wave = if boss { boss_wave(g.d, &g.setup, g.round, &bid) } else { normal_wave(g.d, &g.setup, g.round) };
    let st = state_of(g, &wave, boss);
    let cur = board_plan(g);
    let seed = (g.seed ^ 0x6d65_6173).wrapping_mul(2654435761) ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9);
    let cands = gen_candidates(g, gc, &cur, &st, seed, k).unwrap_or_else(|_| vec![cur.clone()]);
    let mk = |base: u32, n: usize| -> Vec<u32> { (0..n as u32).map(|i| (g.seed.wrapping_mul(7919)) ^ ((g.round as u32).wrapping_mul(31337)) ^ (i.wrapping_add(base).wrapping_mul(104729)) ^ 0x4d45_4153).collect() };
    let (seeds_p, seeds_m) = (mk(1, sp), mk(1001, sm));
    let sim = crate::battle::sim_ctx();
    let br = sim.data.raw["game"]["bossRules"].clone();
    let lt = br["levelTime"].get(g.round.to_string()).and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan()).unwrap_or(br["overtimeAfterReal"].as_f64().unwrap_or(120.0));
    let ts = boss_time_scale(&br, g.d.is_solo());
    let mut t = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: sp.max(sm), lam: 0.5, boss_low_lp: 0.0 }, false);
    let mut ev = |g: &mut Game, pl: &Plan, seeds: &[u32]| -> Option<(f64, Vec<[f64; 5]>)> {
        if boss { let e = t.eval_boss(g, &sim, &wave, pl, seeds, hidden)?; Some((leader_score(&e.res, ts, lt), e.res)) } else { let e = t.eval_normal(g, &sim, &wave, pl, seeds); Some((e.v, e.res)) }
    };
    let (mut best, mut bv, mut v0) = (0usize, f64::NEG_INFINITY, f64::NAN);
    for (i, pl) in cands.iter().enumerate() {
        let v = match ev(g, pl, &seeds_p) { Some(x) => x.0, None => continue };
        if i == 0 { v0 = v; }
        if v > bv { bv = v; best = i; }
    }
    let mc = ev(g, &cands[0], &seeds_m);
    let mb = if best == 0 { mc.clone() } else { ev(g, &cands[best], &seeds_m) };
    let row = |x: &Option<(f64, Vec<[f64; 5]>)>| match x { Some((v, res)) => json!({ "v": jn(crate::jsmath::fixed_num(*v, 4)), "res": res.iter().map(|r| r.iter().map(|y| jn(crate::jsmath::fixed_num(*y, 3))).collect::<Vec<_>>()).collect::<Vec<_>>() }), None => Value::Null };
    let line = json!({ "seed": g.seed, "r": g.round, "kind": if !boss { "normal" } else if hidden { "hc" } else { "fa" }, "boss": bid, "lp": jn(g.lp),
        "n": cands.len(), "best": best, "pickCur": jn(crate::jsmath::fixed_num(v0, 4)), "pickBest": jn(crate::jsmath::fixed_num(bv, 4)), "cur": row(&mc), "bestM": row(&mb) }).to_string() + "\n";
    if let Ok(path) = std::env::var("ECON_GEN_MEASURE_FILE") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) { let _ = f.write_all(line.as_bytes()); }
    }
}

/// ECON_GEN_LABEL=K:S (+ ECON_GEN_LABEL_FILE, ECON_GEN_LABEL_PN default 0.5; 2026-12-13, plan step 2, expert iteration):
/// label only, the game goes on unchanged. At a sampled normal prep, the board (the generator's greedy) and K of the
/// generator's samples are each fought on S seeds of their own; one JSON line per prep in the teacher's pdata format
/// (train/gen/build_data.py): the state (state_of) + start (the board) + best (by ECON_GEN_SEARCH_LPW, see gen_search_normal)
/// + cands [{plan, res per seed [LP lost, leaks, battle layers, kills, temp layers], pos, src}] + match {seed}.
fn gen_label_cfg() -> Option<(usize, usize)> {
    static C: std::sync::OnceLock<Option<(usize, usize)>> = std::sync::OnceLock::new();
    *C.get_or_init(|| { let v = std::env::var("ECON_GEN_LABEL").ok()?; let (a, b) = v.split_once(':')?; Some((a.trim().parse().ok()?, b.trim().parse().ok()?)) })
}
pub fn gen_label_on() -> bool { gen_label_cfg().is_some() }
/// ECON_GEN_LABEL_LEADER=1 (2026-12-14): every leader prep is labelled too — the Final
/// Assault and each Hidden Core prep (each SH_HC_BRANCH branch) — with eval_boss on the same K samples and S seeds: res per seed
/// [pool share, kill, seconds (sim), battle layers, temp layers], v = share + 0.5 × kill × max(0, 1 − (sec / timeScale) /
/// levelTime) (rl_gen's linear leader objective), "best" by v; the record has "boss": true (state_of), "kind" fa / hc, "lt",
/// "ts". A board with a 自选 piece is skipped (eval_boss has no 自选 path). ECON_GEN_LABEL_PN=0 then labels leader preps only.
fn gen_label_leader() -> bool { static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *C.get_or_init(|| std::env::var("ECON_GEN_LABEL_LEADER").map(|v| v == "1").unwrap_or(false)) }
fn gen_label_boss(g: &mut Game, gc: &GenCfg, k: usize, sn: usize) {
    if g.board.v.is_empty() || !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) { return; }
    if g.board.v.iter().any(|x| x.1.kind == Kind::Chess && g.d.ch(x.1.id).is_diy) { return; }
    let hidden = Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round();
    let bid = if hidden { g.setup.hidden_boss_id.clone() } else { g.boss_id.clone() }.unwrap_or_default();
    let wave = boss_wave(g.d, &g.setup, g.round, &bid);
    let mut st = state_of(g, &wave, true);
    let cur = board_plan(g);
    let seed = (g.seed ^ 0x6c62_6f73).wrapping_mul(2654435761) ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9) ^ crate::rng::derive_seed(0, &bid);
    let cands = gen_candidates(g, gc, &cur, &st, seed, k).unwrap_or_else(|_| vec![cur.clone()]);
    let sim = crate::battle::sim_ctx();
    let br = sim.data.raw["game"]["bossRules"].clone();
    let lt = br["levelTime"].get(g.round.to_string()).and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan()).unwrap_or(br["overtimeAfterReal"].as_f64().unwrap_or(120.0));
    let ts = boss_time_scale(&br, g.d.is_solo());
    let seeds: Vec<u32> = (0..sn as u32).map(|i| (g.seed.wrapping_mul(7919)) ^ ((g.round as u32).wrapping_mul(31337)) ^ (i.wrapping_add(1).wrapping_mul(104729)) ^ 0x4c42_4f53 ^ crate::rng::derive_seed(1, &bid)).collect();
    let mut t = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: sn, lam: 0.5, boss_low_lp: 0.0 }, false);
    let (mut best, mut bv) = (0usize, f64::NEG_INFINITY);
    let mut out = vec![];
    for (i, pl) in cands.iter().enumerate() {
        let e = match t.eval_boss(g, &sim, &wave, pl, &seeds, hidden) { Some(e) => e, None => continue };
        let v = leader_score(&e.res, ts, lt);
        if v > bv { bv = v; best = out.len(); }
        out.push((pl.clone(), json!({ "plan": plan_out(pl), "res": e.res.iter().map(|r| r.iter().map(|y| jn(*y)).collect::<Vec<_>>()).collect::<Vec<_>>(), "pos": jn(e.pos), "v": jn(crate::jsmath::fixed_num(v, 4)), "src": if i == 0 { "start" } else { "gen" } })));
    }
    if out.is_empty() { return; }
    if let Some(o) = st.as_object_mut() {
        o.insert("start".into(), plan_out(&cur)); o.insert("best".into(), plan_out(&out[best].0));
        o.insert("cands".into(), Value::Array(out.into_iter().map(|x| x.1).collect()));
        o.insert("seeds".into(), json!(seeds)); o.insert("kind".into(), json!(if hidden { "hc" } else { "fa" })); o.insert("lt".into(), jn(lt)); o.insert("ts".into(), jn(ts));
        o.insert("match".into(), json!({ "seed": g.seed, "hardBan": Value::Null }));
    }
    if let Ok(path) = std::env::var("ECON_GEN_LABEL_FILE") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) { let _ = f.write_all((st.to_string() + "\n").as_bytes()); }
    }
}
pub fn gen_label(g: &mut Game, gc: &GenCfg) {
    let (k, sn) = match gen_label_cfg() { Some(x) => x, None => return };
    if crate::placement::is_leader(g) { if gen_label_leader() { gen_label_boss(g, gc, k, sn); } return; }
    let normal = crate::placement::round_kind(g) == Some(false);
    if !normal || g.board.v.is_empty() || !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) { return; }
    if g.board.v.iter().any(|x| x.1.kind == Kind::Chess && g.d.ch(x.1.id).is_diy) { return; }
    let h = (g.seed.wrapping_mul(2246822519) ^ (g.round as u32).wrapping_mul(0x85eb_ca6b)) as f64 / u32::MAX as f64;
    let pn: f64 = std::env::var("ECON_GEN_LABEL_PN").ok().and_then(|x| x.parse().ok()).unwrap_or(0.5);
    if h >= pn { return; }
    let wave = normal_wave(g.d, &g.setup, g.round);
    let mut st = state_of(g, &wave, false);
    let cur = board_plan(g);
    let seed = (g.seed ^ 0x6c61_6265).wrapping_mul(2654435761) ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9);
    let cands = gen_candidates(g, gc, &cur, &st, seed, k).unwrap_or_else(|_| vec![cur.clone()]);
    let sim = crate::battle::sim_ctx();
    let seeds: Vec<u32> = (0..sn as u32).map(|i| (g.seed.wrapping_mul(7919)) ^ ((g.round as u32).wrapping_mul(31337)) ^ (i.wrapping_add(1).wrapping_mul(104729)) ^ 0x4c41_4245).collect();
    let mut t = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: sn, lam: 0.5, boss_low_lp: 0.0 }, false);
    let w = gen_search_lpw();
    let (mut best, mut bv) = (0usize, f64::NEG_INFINITY);
    let mut out = vec![];
    let mut no_lp = true;
    for (i, pl) in cands.iter().enumerate() {
        let e = t.eval_normal(g, &sim, &wave, pl, &seeds);
        if e.res.iter().any(|x| x[0] > 0.0) { no_lp = false; }
        let v = normal_score(&e.res, e.pos, w);
        if v > bv { bv = v; best = i; }
        out.push(json!({ "plan": plan_out(pl), "res": e.res.iter().map(|r| r.iter().map(|y| jn(*y)).collect::<Vec<_>>()).collect::<Vec<_>>(), "pos": jn(e.pos), "v": jn(crate::jsmath::fixed_num(v, 4)), "src": if i == 0 { "start" } else { "gen" } }));
    }
    // ECON_GEN_LABEL_HARD: no candidate lost LP on any seed (the enemies too weak to tell the layouts apart) → the same candidates
    // on the same seeds with the harder table; per candidate "hres" (the per-seed rows), the record gets "hard": 1. "best" stays
    // the normal fight's.
    let hard = no_lp && hard_buffs().is_some();
    if hard {
        let _hg = HardGuard::new();
        let hwave = normal_wave(g.d, &g.setup, g.round);
        for (i, pl) in cands.iter().enumerate() {
            let e = t.eval_normal(g, &sim, &hwave, pl, &seeds);
            out[i]["hres"] = json!(e.res.iter().map(|r| r.iter().map(|y| jn(*y)).collect::<Vec<_>>()).collect::<Vec<_>>());
        }
    }
    if let Some(o) = st.as_object_mut() {
        o.insert("start".into(), plan_out(&cur)); o.insert("best".into(), plan_out(&cands[best])); o.insert("cands".into(), Value::Array(out));
        o.insert("seeds".into(), json!(seeds)); o.insert("lpw".into(), jn(w)); o.insert("match".into(), json!({ "seed": g.seed, "hardBan": Value::Null }));
        if hard { o.insert("hard".into(), json!(1)); }
    }
    if let Ok(path) = std::env::var("ECON_GEN_LABEL_FILE") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) { let _ = f.write_all((st.to_string() + "\n").as_bytes()); }
    }
}
fn gen_search_lpw() -> f64 { static C: std::sync::OnceLock<f64> = std::sync::OnceLock::new(); *C.get_or_init(|| std::env::var("ECON_GEN_SEARCH_LPW").ok().and_then(|x| x.parse().ok()).unwrap_or(1.0)) }
/// ECON_GEN_SEARCH_NORMAL=K:M (2026-12-13, plan step 2: the normal-round placement gap is the largest, LP lost per round about
/// halves with the best of 16 samples): at a normal prep, the generator's greedy (applied as gen_pick does) and K of its samples
/// are fought on M seeds of their own; the best by −ECON_GEN_SEARCH_LPW × LP lost + 0.5 × (battle + temp layers + positional) +
/// 0.001 × kills (the teacher's objective at LPW 1) is applied. Records [round, changed, applied, gain, "nsearch", "best/n", null].
fn gen_search_normal(g: &mut Game, gc: &GenCfg, k: usize, m: usize) -> Result<Option<Value>, String> {
    let _ = gen_pick(g, gc)?;
    let wave = normal_wave(g.d, &g.setup, g.round);
    let st = state_of(g, &wave, false);
    let cur = board_plan(g);
    let seed = (g.seed ^ 0x6e73_7263).wrapping_mul(2654435761) ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9);
    let cands = gen_candidates(g, gc, &cur, &st, seed, k).unwrap_or_else(|_| vec![cur.clone()]);
    let sim = crate::battle::sim_ctx();
    let seeds: Vec<u32> = (0..m as u32).map(|i| (g.seed.wrapping_mul(7919)) ^ ((g.round as u32).wrapping_mul(31337)) ^ (i.wrapping_add(1).wrapping_mul(104729)) ^ 0x4e53_5243).collect();
    let mut t = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: m, lam: 0.5, boss_low_lp: 0.0 }, false);
    let w = gen_search_lpw();
    let (mut best, mut bv, mut v0) = (0usize, f64::NEG_INFINITY, f64::NAN);
    for (i, pl) in cands.iter().enumerate() {
        let e = t.eval_normal(g, &sim, &wave, pl, &seeds);
        let v = normal_score(&e.res, e.pos, w);
        if i == 0 { v0 = v; }
        if v > bv { bv = v; best = i; }
    }
    let changed = sig_of(&cands[best]) != sig_of(&cur);
    let mut ok = false;
    if changed { ok = apply_plan(g, &plan_out(&cands[best]), 8); if !ok { apply_plan(g, &plan_out(&cur), 8); } }
    Ok(Some(json!([g.round, if changed { 1 } else { 0 }, if ok { 1 } else { 0 }, jn(crate::jsmath::fixed_num(bv - v0, 3)), "nsearch", json!(format!("{}/{}", best, cands.len())), Value::Null])))
}
/// gen_pick, or at a leader prep with ECON_GEN_SEARCH the best of the generator's candidates by real battles. For evals and real
/// play only, never training rollouts (no search in training); a board with a 自选 piece keeps gen_pick (eval_boss
/// has no 自选 path). The JS twin is stronghold-rl exp/teacher2.mjs genSearch (the demo's RL_GEN_SEARCH).
pub fn gen_pick_or_search(g: &mut Game, gc: &GenCfg) -> Result<Option<Value>, String> {
    #[cfg(feature="native-placement")]
    if crate::placement::round_kind(g).is_some_and(direct_formation) { return gen_pick(g,gc); }
    if let Some((k, m)) = gen_search_normal_cfg() {
        let normal = crate::placement::round_kind(g) == Some(false);
        if normal && !g.board.v.is_empty() && g.board.v.iter().any(|x| x.1.kind == Kind::Chess) && !g.board.v.iter().any(|x| x.1.kind == Kind::Chess && g.d.ch(x.1.id).is_diy) {
            return gen_search_normal(g, gc, k, m);
        }
    }
    let (k, m) = match gen_search_cfg() { Some(x) => x, None => return gen_pick(g, gc) };
    let boss = crate::placement::is_leader(g);
    if !boss || g.board.v.is_empty() || !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) { return gen_pick(g, gc); }
    // ECON_GEN_SEARCH_DIY=1: search boards with a 自选 piece too (the game thread's 自选 data view is live, as in fachain's captures)
    let diy_ok = std::env::var("ECON_GEN_SEARCH_DIY").map(|v| v == "1").unwrap_or(false);
    if !diy_ok && g.board.v.iter().any(|x| x.1.kind == Kind::Chess && g.d.ch(x.1.id).is_diy) { return gen_pick(g, gc); }
    let hidden = Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round();
    let st = state_of(g, &selected_boss_wave(g), true);
    let start = board_plan(g);
    let seed = (g.seed ^ 0x2545f491).wrapping_mul(2654435761) ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9);
    let cands = gen_candidates(g, gc, &start, &st, seed, k)?;
    let sim = crate::battle::sim_ctx();
    let br = sim.data.raw["game"]["bossRules"].clone();
    let lt = br["levelTime"].get(g.round.to_string()).and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan()).unwrap_or(br["overtimeAfterReal"].as_f64().unwrap_or(120.0));
    // ECON_GEN_SEARCH explicitly opts into a single-board rollout for ranking.
    // The generator request above still sees the actual field.
    let bid = if hidden { &g.setup.hidden_boss_id } else { &g.boss_id };
    let wave = boss_wave(g.d, &g.setup, g.round, bid.as_deref().unwrap_or_default());
    let ts = boss_time_scale(&br, g.d.is_solo());
    let seeds: Vec<u32> = (0..m as u32).map(|i| (g.seed.wrapping_mul(7919)) ^ ((g.round as u32).wrapping_mul(31337)) ^ (i.wrapping_add(1).wrapping_mul(104729)) ^ 0x5eed_1e5).collect();
    let mut t = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: m, lam: 0.5, boss_low_lp: 0.0 }, false);
    let (mut best, mut bv, mut v0) = (0usize, f64::NEG_INFINITY, f64::NAN);
    for (i, pl) in cands.iter().enumerate() {
        let e = match t.eval_boss(g, &sim, &wave, pl, &seeds, hidden) { Some(e) => e, None => continue };
        let v = leader_score(&e.res, ts, lt);
        if i == 0 { v0 = v; }
        if v > bv { bv = v; best = i; }
    }
    let changed = sig_of(&cands[best]) != sig_of(&start);
    let mut ok = false;
    if changed { ok = apply_plan(g, &plan_out(&cands[best]), 8); if !ok { apply_plan(g, &plan_out(&start), 8); } }
    Ok(Some(json!([g.round, if changed { 1 } else { 0 }, if ok { 1 } else { 0 }, jn(crate::jsmath::fixed_num(bv - v0, 3)), "search", json!(format!("{}/{}", best, cands.len())), Value::Null])))
}

/// SH_PROBE=<w>[:<m>] (training shaping): (w, m) — w > 0 in reward units, m rehearsal seeds (default 1, ≤ 8);
/// None: unset or malformed
pub fn probe_cfg() -> Option<(f64, usize)> {
    static P: std::sync::OnceLock<Option<(f64, usize)>> = std::sync::OnceLock::new();
    *P.get_or_init(|| {
        let v = std::env::var("SH_PROBE").ok()?;
        let mut it = v.split(':');
        let w: f64 = it.next()?.trim().parse().ok().filter(|w: &f64| *w > 0.0 && w.is_finite())?;
        let m: usize = match it.next() { Some(s) => s.trim().parse().ok().filter(|m| (1..=8).contains(m))?, None => 1 };
        if it.next().is_some() { return None; }
        Some((w, m))
    })
}

/// The board's hidden-core strength at the end of a prep (SH_PROBE): the layout as it will fight this round, rehearsed against
/// the hidden-core boss with the hidden round's clock, enemy scale and bounties (g.round is set to the hidden round for the
/// rehearsal and put back), at the seat's current LP. Per seed: the share of the boss pool removed + 0.5 × the remaining level
/// time when it died — real_reward's Hidden Core part (hc + TB_HC · hcRem) over its weight. The mean over m seeds derived
/// from the match seed and the round (the game's own RNG streams are not drawn). None without a hidden round or boss.
pub fn probe_hidden(g: &mut Game, m: usize) -> Option<f64> {
    let hr = g.d.hidden_round()?;
    if !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) { return Some(0.0); }
    let bid = g.setup.hidden_boss_id.clone()?;
    let wave = boss_wave(g.d, &g.setup, hr, &bid);
    let plan = board_plan(g);
    let sim = crate::battle::sim_ctx();
    let br = sim.data.raw["game"]["bossRules"].clone();
    let lt = br["levelTime"].get(hr.to_string()).and_then(|x| x.as_f64()).filter(|x| *x != 0.0 && !x.is_nan()).unwrap_or(br["overtimeAfterReal"].as_f64().unwrap_or(120.0));
    let ts = boss_time_scale(&br, g.d.is_solo());
    let seeds: Vec<u32> = (0..m as u32).map(|i| (g.seed.wrapping_mul(2246822519)) ^ ((g.round as u32).wrapping_mul(40503)) ^ (i.wrapping_add(1).wrapping_mul(97571)) ^ 0x9b0be5).collect();
    let mut t = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: m, lam: 0.5, boss_low_lp: 0.0 }, false);
    let r0 = g.round;
    g.round = hr;
    let e = t.eval_boss(g, &sim, &wave, &plan, &seeds, true);
    g.round = r0;
    let e = e?;
    Some(e.res.iter().map(|x| x[0] + if x[1] != 0.0 { 0.5 * (1.0 - (x[2] / ts) / lt).max(0.0) } else { 0.0 }).sum::<f64>() / e.res.len().max(1) as f64)
}
