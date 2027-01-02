//! Build the solo BattleSpec for a round or a candidate layout.
use super::{battle_input, content_info, SeatTables, SimCtx};
use crate::data::Data;
use crate::game::{Board, Game, LiveView, Plan};
use crate::jsv::{self, jn};
use crate::waves::field::{boss_flag_scale, boss_wave, enemy_scale, with_bounties, with_bounties_side, WaveJs};
use serde_json::{json, Map, Value};

impl LiveView {
    /// the known multipliers in place of the mode table's `base`, on the spawns of a battle
    pub fn rescale(&self, base: &Map<String, Value>, spawns: &mut [Value]) {
        for m in spawns.iter_mut().filter_map(|s| s.get_mut("mods")?.as_object_mut()) { self.rescale_mods(base, m); }
    }
    /// the same on one set of multipliers. A leader carries no "hpMul", its pool is the mode's
    pub fn rescale_mods(&self, base: &Map<String, Value>, m: &mut Map<String, Value>) {
        let old = |k: &str| base.get(k).and_then(|x| x.as_f64()).unwrap_or(1.0);
        let mut mul = |k: &str, x: f64| if let Some(v) = m.get(k).and_then(|v| v.as_f64()) { m.insert(k.into(), json!(v * x / old(k))); };
        if let Some((hp, speed)) = self.enemy_scale { mul("hpMul", hp); mul("speedMul", speed); }
        if let Some((atk, aspd)) = self.enemy_attack { mul("atkMul", atk); m.insert("aspdAdd".into(), json!(aspd)); }
    }
}

/// the detached preview board of a plan (previewPlayer: the board pieces moved to their planned tiles)
pub fn plan_board(g: &Game, plan: &Plan) -> Board {
    let mut b = Board::default();
    for &(u, k, dir) in plan {
        let mut p = match g.board.v.iter().find(|x| x.1.uid == u) { Some(x) => x.1.clone(), None => continue };
        p.dir = Some(dir);
        b.set(k, p);
    }
    b
}

// previewPlayer uses a detached board. Never swap it into the live seat, even to compute bonds.
fn preview_input(g: &Game, seat: &SeatTables, plan: &Plan) -> Value {
    let board = plan_board(g, plan);
    battle_input(g, seat, &board, &g.bonds_for(&board))
}

fn live_input(g: &mut Game, seat: &SeatTables) -> Value {
    g.deploy_map_now();
    if g.legality_stale { g.recompute(); }
    battle_input(g, seat, &g.board, &g.bonds)
}

fn field_flags(d: &Data, layer_gains: bool) -> Value {
    let dp = d.config.get("dp").filter(|x| x.is_object());
    let dpn = |k: &str, dflt: f64| jn(jsv::num_or(dp.and_then(|x| x.get(k)), dflt));
    json!({ "layerGainsEnabled": layer_gains, "dpInit": dpn("init", 10.0), "dpPerSec": dpn("perSec", 1.0), "dpMax": dpn("max", 99.0) })
}

/// Match._normalOpts(ps, { preview: true, board })
pub fn normal_opts(g: &mut Game, seat: &SeatTables, wave: &WaveJs, plan: &Plan, seed: u32) -> Value {
    normal_spec(g, seat, wave, Some((plan, seed)))
}

/// Match._normalOpts(ps) for the COMBAT phase.
pub fn live_normal_opts(g: &mut Game, seat: &SeatTables, wave: &WaveJs) -> Value {
    normal_spec(g, seat, wave, None)
}

/// The live field's battle stream, from the match seed or a caller's replacement for this fight alone.
pub(super) fn normal_seed(root: u32, round: i64) -> u32 { crate::rng::derive_seed(root, &format!("n:{}:0", round)) }
pub(super) fn boss_seed(root: u32, round: i64) -> u32 { crate::rng::derive_seed(root, &format!("b1:{}", round)) }

fn normal_spec(g: &mut Game, seat: &SeatTables, wave: &WaveJs, preview: Option<(&Plan, u32)>) -> Value {
    let mut input = match preview {
        Some((plan, _)) => preview_input(g, seat, plan),
        None => live_input(g, seat),
    };
    let mut spawns = with_bounties(g.d, g.round, wave, &g.bounties, "ai_0");
    for s in &mut spawns { s["ownerPlayerId"] = json!("ai_0"); }
    // The live hook runs after battleInput and before contentInfo.
    if preview.is_none() { g.dispatch_battle_start(g.round, "normal"); }
    input["contentInfo"] = content_info(g, "normal");
    let mut spawns = sanitize_spawns(g.d, spawns, Some("ai_0"));
    if let Some(v) = &g.live { v.rescale(&enemy_scale(g.d, g.round), &mut spawns); }
    let (seed, field) = match preview {
        Some((_, seed)) => (seed, "r:ai_0"),
        None => (normal_seed(g.seed, g.round), "n:ai_0"),
    };
    json!({
        "seed": seed, "kind": "normal", "matchSeed": g.seed, "modeId": g.d.mode_id, "round": g.round, "stageId": g.stage_id,
        "rect": { "r0": 9, "r1": 12, "c0": 0, "c1": 10 }, "timeLimit": jn(wave.time_limit),
        "players": [input], "spawns": spawns, "routes": wave.routes, "sharedBoss": null, "flags": field_flags(g.d, true),
        "fieldId": field, "enemyOverrides": wave.overrides, "waveId": wave.template_id,
    })
}

/// _sanitizeSpawns(list, ownerPlayerId)
pub fn sanitize_spawns(d: &Data, list: Vec<Value>, owner: Option<&str>) -> Vec<Value> {
    let mut out = vec![];
    for s in list {
        let Value::Object(mut o) = s else { continue };
        if o.get("enemyKey").and_then(Value::as_str).and_then(|k| crate::waves::enemy(d, k)).is_none() { continue; }
        let mut mods = o.get_mut("mods").and_then(Value::as_object_mut).map(std::mem::take).unwrap_or_default();
        let coins = o.get("bounty").filter(|b| b.is_object()).map(|b| jsv::to_number(b.get("coins"))).map(|c| if c.is_nan() { 0.0 } else { c.trunc() }).unwrap_or(0.0);
        if coins > 0.0 && mods.get("bountyId").map(|x| x.is_null()).unwrap_or(true) && mods.get("bountyCoins").map(|x| x.is_null()).unwrap_or(true) { mods.insert("bountyCoins".into(), jn(coins)); }
        o.insert("mods".into(), Value::Object(mods));
        if let Some(w) = owner { if o.get("ownerPlayerId").map(|x| x.is_null()).unwrap_or(true) { o.insert("ownerPlayerId".into(), json!(w)); } }
        out.push(Value::Object(o));
    }
    out
}

enum BossField<'a> {
    Preview { wave: &'a WaveJs, plan: &'a Plan },
    Live { team_lp: f64, normal20: bool },
}

/// bossCandidateOpts uses the visible LP and a fresh, shared boss pool.
pub fn boss_candidate_opts(g: &mut Game, sim: &SimCtx, wave: &WaveJs, plan: &Plan, hidden: bool) -> Value {
    boss_spec(g, sim, hidden, BossField::Preview { wave, plan }).0
}

/// startFinalAssault uses the team's remaining LP and a credit pool in the runner.
pub(super) fn live_boss_opts(g: &mut Game, sim: &SimCtx, hidden: bool, team_lp: f64, normal20: bool) -> (Value, u32, f64) {
    boss_spec(g, sim, hidden, BossField::Live { team_lp, normal20 })
}

/// Whether the seat fights on the right half of a co-op leader field, from the match or the screen. Plans are mirrored there but the
/// leader's route is not, so a rehearsal on the left half would meet it from the wrong end. A one-seat wave comes down the left half
/// only, so boards ranked on it stay there wherever their seat will stand.
fn right_half(g: &Game, wave: &WaveJs) -> bool {
    let one_seat = wave.template_id.as_deref().and_then(|id| g.d.rec("waves", id)).is_some_and(|w| w["solo"] == true);
    !one_seat && g.coop_boss_side.map_or_else(|| g.live.as_ref().is_some_and(|v| v.right_half), |(side, _)| side == "R")
}

fn boss_spec(g: &mut Game, sim: &SimCtx, hidden: bool, field: BossField) -> (Value, u32, f64) {
    let kind = if hidden { "hidden" } else { "boss" };
    let bid = if hidden { g.setup.hidden_boss_id.clone() } else { g.boss_id.clone() }.unwrap_or_default();
    let hp = super::boss_rules(g.d, sim)["poolHp"][&bid].as_f64().unwrap();
    let live_wave;
    let wave = match field {
        BossField::Preview { wave, .. } => wave,
        BossField::Live { .. } => {
            live_wave = boss_wave(g.d, &g.setup, g.round, &bid);
            &live_wave
        }
    };
    let right = matches!(field, BossField::Preview { .. }) && right_half(g, wave);
    let spawns = with_bounties_side(g.d, g.round, wave, &g.bounties, "ai_0", Some(if right { "R" } else { "L" }));
    let mut spawns = sanitize_spawns(g.d, spawns, None);
    let (mut input, seed, field_id, hp, mut scale) = match field {
        BossField::Preview { plan, .. } => {
            let mut input = preview_input(g, &sim.seat, plan);
            if right { (input["side"], input["colOffset"]) = (json!("R"), json!(8)); }
            input["lpForBoss"] = jn(crate::jsmath::max(0.0, g.lp));
            let scale = boss_flag_scale(g.d, g.round);
            let seed = crate::rng::derive_seed(0xA11CE, &format!("fa:{}:0", g.round));
            (input, seed, "rb:ai_0", crate::realfix::pool_extra(hp, 1).unwrap_or(hp), scale)
        }
        BossField::Live { team_lp, normal20 } => {
            let hp = crate::jsmath::max(1.0, hp);
            // The lower-policy benchmark scales only the final assault.
            let hp = if normal20 {
                if hidden { hp } else { (hp * 1.75).round() }
            } else { crate::realfix::pool_extra(hp, 1).unwrap_or(hp) };
            let mut input = live_input(g, &sim.seat);
            input["lpForBoss"] = jn(team_lp);
            g.dispatch_battle_start(g.round, kind);
            let seed = boss_seed(g.seed, g.round);
            let scale = if normal20 { Value::Object(enemy_scale(g.d, g.round)) } else { boss_flag_scale(g.d, g.round) };
            (input, seed, "b1", hp, scale)
        }
    };
    if let Some(v) = &g.live {
        let base = enemy_scale(g.d, g.round);
        v.rescale(&base, &mut spawns);
        // Include the leader's mid-fight summons in both previews and recorded fights.
        if let Some(m) = scale.as_object_mut() {
            v.rescale_mods(&base, m);
            if let Some(keys) = m.get_mut("byKey").and_then(Value::as_object_mut) {
                for own in keys.values_mut().filter_map(Value::as_object_mut) { v.rescale_mods(&base, own); }
            }
        }
    }
    input["contentInfo"] = content_info(g, kind);
    let preview = matches!(field, BossField::Preview { .. });
    let mut flags = field_flags(g.d, !preview || g.d.boss_layer_gains_enabled());
    flags["enemyScale"] = scale;
    // The teacher log and the live replay serialize these keys in different orders.
    let mut spec = if preview {
        json!({ "seed": seed, "kind": kind })
    } else {
        json!({ "fieldId": field_id, "kind": kind, "seed": seed })
    };
    spec["matchSeed"] = json!(g.seed);
    spec["modeId"] = json!(g.d.mode_id);
    spec["round"] = json!(g.round);
    spec["stageId"] = json!(g.stage_id);
    spec["rect"] = json!({ "r0": 0, "r1": 5, "c0": 0, "c1": 20 });
    spec["timeLimit"] = Value::Null;
    spec["players"] = Value::Array(vec![input]);
    spec["spawns"] = Value::Array(spawns);
    spec["routes"] = wave.routes.clone();
    let pool = || json!({ "poolHp": jn(hp), "poolMax": jn(hp) });
    if preview {
        spec["sharedBoss"] = json!({ "maxHp": jn(hp), "hp": jn(hp) });
        spec["boss"] = pool();
    }
    spec["flags"] = flags;
    if preview { spec["fieldId"] = json!(field_id); }
    spec["enemyOverrides"] = wave.overrides.clone();
    spec["waveId"] = json!(wave.template_id);
    spec["bossId"] = Value::String(bid);
    if !preview { spec["boss"] = pool(); }
    (spec, seed, hp)
}
