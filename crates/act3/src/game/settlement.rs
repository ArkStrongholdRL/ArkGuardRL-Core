//! Commit per-player field results to the match. Node entry points under
//! `server/match/match/` are `settle.js` (normal), `bossRounds.js` (Final
//! Assault and Hidden Core), and `common.js` (shared layer writes).
use super::Game;
use crate::battle::{FinalOut, SimCtx};
use crate::data::BId;
use crate::jsv::{self, sum_obj, Nan0};
use serde_json::{json, Value};

/// fields.js emptyPerPlayer(): the stand-in result of a field that produced none
pub fn empty_per_player() -> Value {
    json!({ "killed": 0, "total": 0, "resolved": 0, "leaked": [], "perfect": true, "layerGains": {}, "coins": 0, "damageDealt": 0, "bossDamage": 0, "healingDone": 0, "deaths": 0, "unitsEnd": [], "unitStats": [] })
}

/// bandCommands.js reconcileCommandChests(ps, result): a command chest that did not survive takes its mark with it
pub fn reconcile_command_chests(g: &mut Game, pp: &Value) {
    let lost: Vec<Value> = pp.get("commandChests").and_then(|x| x.as_array()).map(|a| a.iter().filter(|c| !jsv::truthy(c.get("alive"))).map(|c| c.get("id").cloned().unwrap_or(Value::Null)).collect()).unwrap_or_default();
    if !lost.is_empty() { g.command_marks.retain(|m| !lost.contains(m.get("id").unwrap_or(&Value::Null))); }
}

fn counted_leaks(pp: &Value) -> impl Iterator<Item = &Value> {
    pp.get("leaked").and_then(Value::as_array).into_iter().flatten()
        .filter(|l| jsv::truthy(Some(l)) && l.get("counted") != Some(&Value::Bool(false)))
}

/// Both settle.js and bossRounds.js pay bounties into the next prep. Each field
/// decides what counts as perfect before advancing the bounty timers once.
fn settle_bounties(g: &mut Game, mut coins: f64, perfect: bool) {
    for b in &mut g.bounties {
        if perfect && b.card.get("payout").and_then(Value::as_str) == Some("perfect") {
            coins += jsv::to_number(b.card.get("coin"));
        }
        b.rounds_left -= 1;
    }
    if coins > 0.0 {
        g.pending_funds += coins;
        g.stats.funds_gained += coins;
    }
    g.bounties.retain(|b| b.rounds_left > 0);
}

/// settle.js settle() for the solo bot seat after its normal field (no 联防): the LP loss, stats, bounty coins (own kills +
/// perfect payouts) into pendingFunds, bounty rounds, the IN_BATTLE layer gains (layerGainRoom, onLayers 'battle'), the
/// temporary layers for the onBattleResult converters, onBattleResult, recompute, eliminateBroken. Returns the LP loss.
pub fn settle_normal(g: &mut Game, pp: &Value) -> f64 { settle_normal_ex(g, pp, None, None) }
/// settle.js settle() for one seat of a co-op match: `survivors` = the seat was a leaker of a 联防 that ran (its loss is
/// min(cap, survivors) instead of its own counted leaks), `up` = the seat's perPlayer result of the 联防 field (a helper's
/// coins, damage, kills)
pub fn settle_normal_ex(g: &mut Game, pp: &Value, survivors: Option<f64>, up: Option<&Value>) -> f64 {
    let loss = settle_normal_stay(g, pp, survivors, up);
    // eliminateBroken (the match then finishes: no player is left); eliminate() drops the temp layers and returns every
    // piece's pool copies (a 自选 piece's to the stock: games.json diy.stock)
    if g.lp <= 0.0 { g.lp = 0.0; g.alive = false; g.temp_layers = None; g.eliminate_copies(); }
    loss
}
/// settle_normal_ex without the elimination (the co-op settle with the shared item stock: settle.js eliminates after every seat)
pub fn settle_normal_stay(g: &mut Game, pp: &Value, survivors: Option<f64>, up: Option<&Value>) -> f64 {
    let d = g.d;
    let cap = d.lp_cap_per_round() as f64;
    let counted = counted_leaks(pp).count() as f64;
    let loss = crate::jsmath::min(cap, survivors.unwrap_or(counted));
    let perfect = counted == 0.0 && pp.get("perfect") != Some(&Value::Bool(false));
    g.lp -= loss;
    g.stats.lp_lost += loss;
    g.stats.leaks += counted;
    g.stats.kills += jsv::to_number(pp.get("killed")).nan0();
    g.stats.dmg_dealt += jsv::to_number(pp.get("damageDealt")).nan0();
    g.stats.healing += jsv::to_number(pp.get("healingDone")).nan0();
    if perfect { g.stats.perfect_rounds += 1; }
    g.stats.perfect_streak = if loss > 0.0 || counted > 0.0 { 0 } else { g.stats.perfect_streak + 1 };
    let mut coins = crate::jsmath::max(0.0, jsv::to_number(pp.get("coins")).nan0().trunc());
    if let Some(u) = up.filter(|u| u.is_object()) {
        coins += crate::jsmath::max(0.0, jsv::to_number(u.get("coins")).nan0().trunc());
        g.stats.dmg_dealt += jsv::to_number(u.get("damageDealt")).nan0();
        g.stats.kills += jsv::to_number(u.get("killed")).nan0();
        g.credited_kills += credited_kills_of(u);
    }
    g.credited_kills += credited_kills_of(pp);
    settle_bounties(g, coins, perfect);
    // common.js commitBattleLayerGains: IN_BATTLE layer gains, at most the room under BOND_LAYER_CAP (none for a 规程
    // noStack bond); the raw write, then onLayers (no recompute between)
    commit_battle_layer_gains(g, pp);
    apply_temp_layers(g, pp);
    g.battle_living_chess = living_chess(g, pp);
    // The own field already removed touched chests before 联防 built its inputs.
    // A surviving chest can still be lost on the helper's 联防 field.
    if let Some(unite) = up { reconcile_command_chests(g, unite); }
    let mut ev = crate::ev::Ev { lp_loss: loss, perfect, ..Default::default() };
    g.dispatch(crate::ev::Hook::BattleResult, &mut ev);
    // 0.4.1: the temp layers stay until the next onPrepStart (match/prep.js deletes them there)
    g.recompute();
    loss
}

/// match/common.js commitBattleLayerGains(gd, ps, layerGains, dispatch)
pub fn commit_battle_layer_gains(g: &mut Game, pp: &Value) {
    let d = g.d;
    if let Some(lg) = pp.get("layerGains").and_then(|x| x.as_object()) {
        for (bond, n) in lg {
            let bi = match d.bid(bond) { Some(b) => b, None => continue };
            if d.no_layers(bi) { continue; }
            let n = jsv::to_number(Some(n));
            if !(n > 0.0) { continue; }
            let before = g.layers_of(bi);
            let add = crate::player::layer_gain_room(before, n.floor());
            if !(add > 0.0) { continue; }
            g.set_layers(bi, before + add);
            let mut ev = crate::ev::Ev { bond_id: Some(bi), from: before, to: before + add, reason: "battle".into(), ..Default::default() };
            g.dispatch(crate::ev::Hook::Layers, &mut ev);
        }
    }
}

/// match/common.js applyTempLayers(gd, ps, result): the battle's 规程 temporary layers (not on a noStack bond, ≥ 1,
/// at most 1e4) become ps.tempLayers, or none
pub fn apply_temp_layers(g: &mut Game, pp: &Value) {
    let d = g.d;
    let mut bag: Vec<(BId, f64)> = vec![];
    if let Some(tg) = pp.get("tempLayerGains").and_then(|x| x.as_object()) {
        for (bond, n) in tg {
            let bi = match d.bid(bond) { Some(b) => b, None => continue };
            if d.no_layers(bi) { continue; }
            let n = match n.as_f64() { Some(x) if x.is_finite() && x >= 1.0 => x, _ => continue };
            bag.push((bi, crate::jsmath::min(1e4, n.floor())));
        }
    }
    g.temp_layers = if bag.is_empty() { None } else { Some(bag) };
}

/// server/sim/spec.js creditedKillsOf(player)
pub fn credited_kills_of(pp: &Value) -> f64 {
    if let Some(k) = pp.get("creditedKills").and_then(|x| x.as_f64()).filter(|x| *x >= 0.0 && x.fract() == 0.0) { return k; }
    pp.get("unitStats").and_then(|x| x.as_array()).map(|a| a.iter().map(|u| u.get("kills").and_then(|k| k.as_f64()).filter(|k| k.is_finite()).map(|k| crate::jsmath::max(0.0, k.trunc())).unwrap_or(0.0)).sum()).unwrap_or(0.0)
}

/// server/sim/content/garrisons/meta.js livingOperators: operators (chess records) alive at the battle's end
pub fn living_chess(g: &Game, pp: &Value) -> i64 {
    pp.get("unitsEnd").and_then(|x| x.as_array()).map(|a| a.iter().filter(|u| u.get("alive") == Some(&json!(true)) && u.get("defId").and_then(|d| d.as_str()).map(|d| g.d.cid(d).is_some()).unwrap_or(false)).count() as i64).unwrap_or(0)
}

/// bossRounds.js _finishFinal for the solo bot seat (after its field): stats, the boss bounties, onBattleResult, the team LP share;
/// Final Assault layer gains count toward hiddenLayerSum. Returns whether the Hidden Core opens.
pub fn finish_final(g: &mut Game, sim: &SimCtx, hidden: bool, out: &FinalOut, team_lp: f64) -> bool {
    let pp = &out.pp;
    if !hidden { g.hidden_layer_sum += sum_obj(pp.get("layerGains")); }
    finish_final_seat(g, out.victory, pp);
    // _syncTeamLp (solo: the whole team LP)
    let total = crate::jsmath::max(0.0, crate::jsmath::round(team_lp));
    g.lp = total;
    if hidden { return false; }
    let hc = &sim.data.raw["game"]["bossRules"]["hiddenCore"];
    let diff = sim.data.raw["game"]["bossRules"]["difficulty"].as_str().unwrap_or("");
    let ok_diff = hc["difficulties"].as_array().map(|a| a.iter().any(|x| x.as_str() == Some(diff))).unwrap_or(false);
    out.victory && g.setup.hidden_boss_id.is_some() && g.d.hidden_round().is_some() && ok_diff
        && g.hidden_layer_sum > hc["single"].as_f64().unwrap() && team_lp > hc["minTeamLpExclusive"].as_f64().unwrap()
}

/// bossRounds.js _finishFinal for one seat with its field's perPlayer result: applyTempLayers, stats, the boss bounties,
/// commitBattleLayerGains, onBattleResult, recompute
pub fn finish_final_seat(g: &mut Game, victory: bool, pp: &Value) {
    // 0.4.1 bossRounds.js: applyTempLayers(gd, ps, pp) for every seat with a player (none without a result)
    apply_temp_layers(g, pp);
    if pp.is_object() {
        g.stats.dmg_dealt += jsv::to_number(pp.get("damageDealt")).nan0();
        g.stats.kills += jsv::to_number(pp.get("killed")).nan0();
        g.credited_kills += credited_kills_of(pp);
        // _settleBossBounties(ps, pp, perfect): perfect = the team won and the own field let no counted enemy through
        // (a real server-side result: _bossLeaksAgree holds); a perfect-payout card then pays its coin
        let perfect = victory && pp.get("perfect") == Some(&Value::Bool(true)) && counted_leaks(pp).next().is_none();
        let coins = crate::jsmath::max(0.0, jsv::to_number(pp.get("coins")).nan0().trunc());
        settle_bounties(g, coins, perfect);
        // 0.4.1: commitBattleLayerGains (the boss fight's layers now persist), onBattleResult { result: pp, lpLoss: 0,
        // perfect: !!pp.perfect, boss: true }, recompute
        commit_battle_layer_gains(g, pp);
        g.battle_living_chess = living_chess(g, pp);
        // Boss fields skip normal combat settlement. A touched chest must not enter Hidden Core.
        reconcile_command_chests(g, pp);
        let mut ev = crate::ev::Ev { lp_loss: 0.0, perfect: pp.get("perfect") == Some(&json!(true)), ..Default::default() };
        g.dispatch(crate::ev::Hook::BattleResult, &mut ev);
        g.recompute();
    }
}

#[test]
fn treasure_chests_persist_only_while_untouched_across_fields() {
    let d = crate::data::Data::load(&crate::data::version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 42);
    g.band_id = Some("band_treasure".into());
    g.round = d.boss_round() - 1;
    g.phase = crate::game::Phase::Settle;
    g.sync_command();
    let chest = |id| json!({"id": id, "enemyId": "enemy_9038_achest", "persistent": true});
    g.command_marks = vec![chest(1), chest(2), chest(3)];

    let mut unite = empty_per_player();
    unite["commandChests"] = json!([
        {"id": 1, "alive": false}, {"id": 2, "alive": true}, {"id": 3, "alive": true}
    ]);
    settle_normal_stay(&mut g, &empty_per_player(), None, Some(&unite));
    assert_eq!(g.command_marks, [chest(2), chest(3)]);

    g.round = d.boss_round();
    g.phase = crate::game::Phase::FinalAssault;
    let mut boss = empty_per_player();
    boss["commandChests"] = json!([{"id": 2, "alive": false}, {"id": 3, "alive": true}]);
    finish_final_seat(&mut g, true, &boss);
    assert_eq!(g.command_marks, [chest(3)]);
}

#[test]
fn a_perfect_bounty_needs_a_boss_victory_but_ignores_uncounted_leaks() {
    let d = crate::data::Data::load(&crate::data::version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 42);
    g.round = d.boss_round() - 1;
    g.phase = crate::game::Phase::Settle;
    g.bounties.push(super::Bounty {
        id: "perfect".into(), card: json!({"payout": "perfect", "coin": 3}),
        rounds_left: 2, chooser: None, econ_pick: None,
    });
    let pp = json!({"perfect": true, "leaked": [{"counted": false}], "coins": 1});
    let before = g.pending_funds;
    assert_eq!(settle_normal_stay(&mut g, &pp, None, None), 0.0);
    assert_eq!(g.pending_funds - before, 4.0);
    assert_eq!(g.bounties[0].rounds_left, 1);

    g.round = d.boss_round();
    g.phase = crate::game::Phase::FinalAssault;
    finish_final_seat(&mut g, false, &pp);
    assert_eq!(g.pending_funds - before, 5.0);
    assert!(g.bounties.is_empty());
}

#[test]
fn battle_caps_permanent_layers_and_replaces_the_temporary_bag() {
    let d = crate::data::Data::load(&crate::data::version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 42);
    let id = d.bid("ursusShip").unwrap();
    g.set_layers(id, 998.0);
    let pp = json!({"layerGains": {"ursusShip": 5}, "tempLayerGains": {"ursusShip": 7.5}});
    settle_normal_stay(&mut g, &pp, None, None);
    assert_eq!(g.layers_of(id), 999.0);
    assert_eq!(g.temp_layers, Some(vec![(id, 7.0)]));
    apply_temp_layers(&mut g, &empty_per_player());
    assert!(g.temp_layers.is_none());
    assert_eq!(g.layers_of(id), 999.0);
}
