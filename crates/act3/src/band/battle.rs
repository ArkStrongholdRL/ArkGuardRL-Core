//! Commander battle input and wave preparation. Combat hooks live in sim/content.
use super::params_of;
use super::registry::{self, BattleRule, Mark, Rule};
use crate::game::{Game, Kind};
use crate::rng::{derive_seed, Rng};
use crate::sim::ai::RouteSpec;
use crate::sim::{Battle, MAX_ALIVE_ENEMIES};
use crate::battle::input::SeatTables;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

fn value_number(value: Option<&Value>, default: f64) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(default),
        Some(Value::String(s)) => {
            let v = crate::jsv::str_to_number(s);
            if v.is_finite() {
                v
            } else {
                default
            }
        }
        _ => default,
    }
}

fn num(p: &Map<String, Value>, key: &str, default: f64) -> f64 {
    value_number(p.get(key), default)
}

fn int(p: &Map<String, Value>, key: &str, default: i64) -> i64 {
    num(p, key, default as f64).trunc() as i64
}

fn text<'a>(p: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn game_rec<'a>(b: &'a Battle, file: &str, id: &str) -> Option<&'a Value> {
    b.data
        .raw
        .get("game")
        .and_then(|g| g.get(file))
        .and_then(|rows| rows.get(id))
        .filter(|v| !v.is_null())
}

fn effect_rec<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> {
    game_rec(b, "effects", id)
}

fn band_rec<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> {
    game_rec(b, "bands", id)
}

fn merge_override_row(out: &mut Map<String, Value>, row: &Value) -> bool {
    let Some(buffs) = row.get("buffs").and_then(Value::as_array) else {
        return false;
    };
    let mut found = false;
    for buff in buffs {
        if registry::rule(buff) != Some(Rule::Battle(BattleRule::ReplaceBond)) {
            continue;
        }
        found = true;
        for (key, value) in params_of(buff) {
            out.insert(key, value);
        }
    }
    found
}

/// commandBondOverrides: the opening band's table, then the live command row's
/// table. A command swap therefore replaces shared keys but does not cancel the
/// opening band's unrelated replacements. This resolves the table only; the
/// selected bond effects are installed by the bond battle dispatcher.
fn bond_effect_overrides(g: &Game) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(id) = g.band_id.as_deref() {
        if let Some(band) = g.d.rec("bands", id) {
            merge_override_row(&mut out, band);
        }
    }
    if let Some(skill) = g.command_skill() {
        merge_override_row(&mut out, skill);
    }
    out
}

/// Apply commandBattleInput to the detached lineup, including layout previews.
/// A battle-only promotion or borrowed item must never enter the owned board.
pub(crate) fn apply_input(
    g: &Game,
    seat: &SeatTables,
    units: &mut [Value],
    input: &mut Map<String, Value>,
) {
    let Some(skill) = g.command_skill() else {
        return;
    };
    let marks = super::active_marks(g);
    let mut reserves = Vec::new();
    for mark in &marks {
        let target = mark["uid"]
            .as_u64()
            .and_then(|id| units.iter().position(|u| u["uid"].as_u64() == Some(id)));
        if let (Some(i), Some(n)) = (target, mark["layerCapBonus"].as_i64()) {
            units[i]["commandLayerCapBonus"] =
                json!(units[i]["commandLayerCapBonus"].as_i64().unwrap_or(0) + n);
        }
        let Some(effect) = mark["tag"].as_str().and_then(|tag| g.d.rec("effects", tag)) else {
            continue;
        };
        for buff in effect["buffs"].as_array().into_iter().flatten() {
            match registry::mark(buff) {
                Some(Mark::Upgrade) => {
                    let Some(i) = target else { continue };
                    let u = &mut units[i];
                    let Some(id) = u["chessId"].as_str().and_then(|id| g.d.cid(id)) else {
                        continue;
                    };
                    let elite = g.d.golden_chess(id).unwrap_or(id);
                    u["chessId"] = json!(g.d.ch(elite).id);
                    let mut gear = Map::new();
                    seat.loadout_fields(g, elite, &mut gear);
                    for k in ["skillIndex", "moduleId"] {
                        if let Some(v) = gear.remove(k) {
                            u[k] = v;
                        }
                    }
                }
                Some(Mark::ShareItems) => {
                    let Some(item) = mark["itemId"].as_str() else {
                        continue;
                    };
                    for u in units.iter_mut() {
                        let Some(id) = u["chessId"].as_str().and_then(|id| g.d.cid(id)) else {
                            continue;
                        };
                        if let Some(items) = u["items"].as_array_mut() {
                            if items.len() < g.d.equip_slots(id) as usize {
                                items.push(json!(item));
                            }
                        }
                    }
                }
                Some(Mark::Buff)
                    if super::Params(buff).text("key") == Some("act3autochess_band22_buff") =>
                {
                    let Some(i) = target else { continue };
                    let u = &units[i];
                    let (Some(r), Some(c)) = (u["row"].as_i64(), u["col"].as_i64()) else {
                        continue;
                    };
                    let tile = (r as i32, c as i32);
                    let map = crate::board::build_deploy_map(
                        g.d,
                        g.stage_id.as_deref(),
                        g.deploy_field_of(),
                    );
                    let Some(piece) = g.hand.iter().rev().flatten().find(|p| {
                        p.kind == Kind::Chess && g.legal_on_map(&map, p, tile.0, tile.1, None)
                    }) else {
                        continue;
                    };
                    let mut reserve = crate::battle::input::chess_unit(g, seat, piece, tile);
                    reserve["dir"] = u["dir"].clone();
                    reserve["commandReserveFor"] = u["uid"].clone();
                    reserve.as_object_mut().unwrap().remove("itemProgress");
                    reserves.push(reserve);
                }
                Some(Mark::Buff) | None => {}
            }
        }
    }
    input.insert("commandEffectId".into(), skill["effectId"].clone());
    input.insert("commandMarks".into(), Value::Array(marks));
    input.insert("commandReserves".into(), Value::Array(reserves));
    input.insert(
        "bondEffectOverrides".into(),
        Value::Object(bond_effect_overrides(g)),
    );
}

#[derive(Clone, Debug)]
struct SpawnMeta {
    spec: usize,
    count: usize,
    seq_start: u64,
    time: f64,
}

fn not_own_spawn(s: &Value) -> bool {
    !matches!(
        s.get("tag").and_then(Value::as_str),
        Some("bounty" | "duck")
    )
}

fn queued_count(s: &Value) -> usize {
    let raw = value_number(s.get("count"), 1.0);
    let count = if raw == 0.0 || raw.is_nan() { 1.0 } else { raw };
    (MAX_ALIVE_ENEMIES as f64).min(count.max(1.0).floor()) as usize
}

/// Recover the copy identity that Pending intentionally does not carry.
/// queue_spawn assigns one increasing seq per expanded copy, so the original
/// spawn specs provide an exact seq -> (spec, copy) map.
fn spawn_meta(spawns: &[Value]) -> Vec<SpawnMeta> {
    let mut out = Vec::new();
    let mut next_seq = 1u64;
    for (spec_index, spec) in spawns.iter().enumerate() {
        if !spec.is_object() {
            continue;
        }
        if spec.get("time").and_then(Value::as_f64) == Some(f64::INFINITY) {
            continue;
        }
        let count = queued_count(spec);
        let time = value_number(spec.get("time"), 0.0).max(0.0);
        if not_own_spawn(spec) {
            out.push(SpawnMeta {
                spec: spec_index,
                count,
                seq_start: next_seq,
                time,
            });
        }
        next_seq = next_seq.saturating_add(count as u64);
    }
    out
}

fn spawn_route(b: &Battle, spec: &Value) -> Option<RouteSpec> {
    if let Some(route) = spec.get("route").filter(|v| !v.is_null()) {
        return Some(crate::sim::ai::normalize_route(route));
    }
    let index = spec.get("routeIndex").and_then(Value::as_i64).unwrap_or(0);
    if index < 0 {
        return None;
    }
    b.routes.get(index as usize).cloned()
}

/// shared/constants.js gateOf: normal starts at row 12 are upper; leader starts
/// at row 5 are upper. Missing starts are lower, as in the reference.
fn lower_gate(start: Option<(f64, f64)>, leader: bool) -> bool {
    let Some(row) = start.map(|p| p.0).filter(|v| v.is_finite()) else {
        return true;
    };
    row + if leader { 13.0 } else { 6.0 } < 18.0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    L,
    R,
}

impl Side {
    fn of(p: &crate::sim::Player) -> Option<Self> {
        match p.half {
            'L' => Some(Self::L),
            'R' => Some(Self::R),
            _ => None,
        }
    }
}

fn on_half(route: Option<&RouteSpec>, side: Side, mid_col: f64) -> bool {
    let Some(end) = route
        .and_then(|r| r.end)
        .map(|p| p.1)
        .filter(|v| v.is_finite())
    else {
        return false;
    };
    match side {
        Side::L => end < mid_col,
        Side::R => end > mid_col,
    }
}

#[derive(Clone)]
struct DuckPick {
    seq: u64,
    enemy: String,
}

fn duck_params(b: &Battle) -> Option<Map<String, Value>> {
    let from_row = |row: &Value| {
        super::buffs(row)
            .iter()
            .find(|buff| registry::rule(buff) == Some(Rule::Battle(BattleRule::ReplaceEnemies)))
            .map(params_of)
    };
    for player in &b.players {
        if let Some(id) = player.input.get("commandEffectId").and_then(Value::as_str) {
            if let Some(p) = effect_rec(b, id).and_then(from_row) {
                return Some(p);
            }
            continue;
        }
        if let Some(id) = player.band_id.as_deref() {
            if let Some(p) = band_rec(b, id).and_then(from_row) {
                return Some(p);
            }
        }
    }
    None
}

fn duck_picks(
    b: &Battle,
    spawns: &[Value],
    p: &Map<String, Value>,
    side: Option<Side>,
    player_id: &str,
    match_seed: u32,
) -> Vec<DuckPick> {
    let ducks: Vec<&str> = text(p, "enemylist")
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|key| !key.is_empty() && b.data.get_enemy(key).is_some())
        .collect();
    if ducks.is_empty() {
        return vec![];
    }
    let lo = int(p, "min", 0).max(0) as f64;
    let hi = int(p, "max", lo as i64).max(lo as i64) as f64;
    let mut rng = Rng::new(derive_seed(match_seed, &format!("duck:{}", b.round)));
    let want = (lo + rng.int(hi - lo + 1.0)) as usize;
    if want == 0 {
        return vec![];
    }

    let metas = spawn_meta(spawns);
    let leader = b.kind != "normal";
    let mid_col = (b.rect.c0 + b.rect.c1) as f64 / 2.0;
    let mut flat: Vec<(usize, usize, f64, u64)> = Vec::new();
    for (meta_index, meta) in metas.iter().enumerate() {
        let spec = &spawns[meta.spec];
        if matches!(
            spec.get("tag").and_then(Value::as_str),
            Some("boss" | "part")
        ) {
            continue;
        }
        let route = spawn_route(b, spec);
        if side
            .map(|s| !on_half(route.as_ref(), s, mid_col))
            .unwrap_or(false)
        {
            continue;
        }
        let interval = value_number(spec.get("interval"), 0.0).max(0.0);
        for copy in 0..meta.count {
            flat.push((
                meta_index,
                copy,
                meta.time + copy as f64 * interval,
                meta.seq_start + copy as u64,
            ));
        }
    }
    flat.sort_by(|a, b| {
        a.2.partial_cmp(&b.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
            .then(a.1.cmp(&b.1))
    });
    let min_weight = num(p, "minweight", 0.0);
    let max_weight = num(p, "maxweight", 1.0);
    let total = flat.len();
    let mut eligible: Vec<u64> = flat
        .into_iter()
        .enumerate()
        .filter_map(|(rank, (meta, _, _, seq))| {
            let frac = if total > 1 {
                rank as f64 / (total - 1) as f64
            } else {
                0.0
            };
            if frac + 1e-9 < min_weight || frac - 1e-9 > max_weight {
                return None;
            }
            let spec = &spawns[metas[meta].spec];
            if !lower_gate(spawn_route(b, spec).and_then(|r| r.start), leader) {
                return None;
            }
            let Some(enemy) = spec
                .get("enemyKey")
                .and_then(Value::as_str)
                .and_then(|key| b.data.get_enemy(key))
            else {
                return None;
            };
            if enemy.rank.eq_ignore_ascii_case("BOSS")
                || enemy.not_count_in_total
                || enemy.motion.eq_ignore_ascii_case("FLY")
            {
                return None;
            }
            if spec.get("countInTotal").and_then(Value::as_bool) == Some(false) {
                return None;
            }
            if spec
                .get("tag")
                .map(|v| crate::jsv::truthy(Some(v)))
                .unwrap_or(false)
            {
                return None;
            }
            Some(seq)
        })
        .collect();
    rng.shuffle(&mut eligible);
    eligible.truncate(want);
    if eligible.is_empty() {
        return vec![];
    }
    let mut type_rng = Rng::new(derive_seed(
        match_seed,
        &format!("duck:{}:{}", b.round, player_id),
    ));
    let Some(index) = type_rng.pick_idx(ducks.len()) else {
        return vec![];
    };
    let enemy = ducks[index].to_string();
    eligible
        .into_iter()
        .map(|seq| DuckPick {
            seq,
            enemy: enemy.clone(),
        })
        .collect()
}

fn rewritten_duck_spawns(
    spawns: &[Value],
    replacements: &HashMap<u64, (String, String)>,
) -> Vec<Value> {
    if replacements.is_empty() {
        return spawns.to_vec();
    }
    let metas = spawn_meta(spawns);
    let mut next = Vec::new();
    let mut replaced = Vec::new();
    for (spec_index, spec) in spawns.iter().enumerate() {
        let Some(meta) = metas.iter().find(|m| m.spec == spec_index) else {
            next.push(spec.clone());
            continue;
        };
        let has_pick =
            (0..meta.count).any(|copy| replacements.contains_key(&(meta.seq_start + copy as u64)));
        if !has_pick {
            next.push(spec.clone());
            continue;
        }
        let interval = value_number(spec.get("interval"), 0.0).max(0.0);
        for copy in 0..meta.count {
            let mut one = spec.clone();
            if let Some(row) = one.as_object_mut() {
                row.insert("count".into(), json!(1));
                row.insert("interval".into(), json!(0.0));
                row.insert(
                    "time".into(),
                    crate::jsv::jn(meta.time + copy as f64 * interval),
                );
            }
            if let Some((enemy, owner)) = replacements.get(&(meta.seq_start + copy as u64)) {
                if let Some(row) = one.as_object_mut() {
                    row.insert("enemyKey".into(), json!(enemy));
                    row.insert("tag".into(), json!("duck"));
                    row.insert(
                        "bounty".into(),
                        json!({ "coins": 1, "ownerPlayerId": owner }),
                    );
                    if let Some(mods) = row.get_mut("mods").and_then(Value::as_object_mut) {
                        mods.remove("slot");
                    }
                }
                replaced.push(one);
            } else {
                next.push(one);
            }
        }
    }
    next.extend(replaced);
    next
}

fn rewrite_duck_opts(
    b: &mut Battle,
    spawns: &[Value],
    replacements: &HashMap<u64, (String, String)>,
) {
    if replacements.is_empty() {
        return;
    }
    let rewritten = rewritten_duck_spawns(spawns, replacements);
    if let Some(opts) = b.opts.as_object_mut() {
        opts.insert("spawns".into(), Value::Array(rewritten));
    }
}

pub(crate) fn prepare_wave(b: &mut Battle) {
    // Only engine-built waves carry the original match seed. Replay inputs are already prepared.
    let Some(match_seed) = b
        .opts
        .get("matchSeed")
        .and_then(Value::as_u64)
        .map(|v| v as u32)
    else {
        return;
    };
    if !matches!(b.kind.as_str(), "normal" | "boss" | "hidden") {
        return;
    }
    let Some(params) = duck_params(b) else {
        return;
    };
    if b.round < int(&params, "round", 1) {
        return;
    }
    let Some(spawns) = b.opts.get("spawns").and_then(Value::as_array).cloned() else {
        return;
    };
    if spawns.iter().any(|s| s["tag"] == "duck") {
        return;
    }
    let players: Vec<(String, Option<Side>)> = b
        .players
        .iter()
        .map(|p| (p.player_id.clone(), Side::of(p)))
        .collect();
    let paired_field = b.players.len() > 1 || b.rect.c1 - b.rect.c0 > 10;
    let mut replacements: HashMap<u64, (String, String)> = HashMap::new();
    for (player_id, half) in players {
        if paired_field && half.is_none() {
            continue;
        }
        let effective_side = if paired_field { half } else { None };
        for pick in duck_picks(b, &spawns, &params, effective_side, &player_id, match_seed) {
            replacements.insert(pick.seq, (pick.enemy, player_id.clone()));
        }
    }
    rewrite_duck_opts(b, &spawns, &replacements);
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn override_rows_merge_in_order() {
        let opening = json!({"buffs": [{"key": "auto_chess_effect_replace", "bb": {"a": "old", "keep": "x"}, "bbStr": {"a": "opening"}}]});
        let live = json!({"buffs": [{"key": "auto_chess_effect_replace", "bb": {}, "bbStr": {"a": "live", "b": "y"}}]});
        let mut out = Map::new();
        assert!(merge_override_row(&mut out, &opening));
        assert!(merge_override_row(&mut out, &live));
        assert_eq!(out.get("a").and_then(Value::as_str), Some("live"));
        assert_eq!(out.get("keep").and_then(Value::as_str), Some("x"));
        assert_eq!(out.get("b").and_then(Value::as_str), Some("y"));
    }

    #[test]
    fn lower_gate_matches_preview_offsets() {
        assert!(lower_gate(Some((9.0, 10.0)), false));
        assert!(!lower_gate(Some((12.0, 10.0)), false));
        assert!(lower_gate(Some((4.0, 10.0)), true));
        assert!(!lower_gate(Some((5.0, 10.0)), true));
        assert!(lower_gate(None, false));
    }

    #[test]
    fn duck_rewrite_splits_counts_and_appends_swaps() {
        let spawns = vec![
            json!({"time":0,"enemyKey":"a","count":2,"interval":2,"actionIndex":3,"mods":{"slot":"N","hpMul":2}}),
            json!({"time":5,"enemyKey":"b","count":1,"tag":"bounty"}),
            json!({"time":6,"enemyKey":"c","count":1,"actionIndex":3}),
        ];
        let mut replacements = HashMap::new();
        replacements.insert(2u64, ("duck".to_string(), "p_1".to_string()));
        let out = rewritten_duck_spawns(&spawns, &replacements);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0]["time"], 0);
        assert_eq!(out[0]["count"], 1);
        assert_eq!(out[1]["tag"], "bounty");
        assert_eq!(out[2]["time"], 6);
        assert_eq!(out[3]["time"], 2);
        assert_eq!(out[3]["enemyKey"], "duck");
        assert_eq!(out[3]["tag"], "duck");
        assert_eq!(out[3]["bounty"]["ownerPlayerId"], "p_1");
        assert!(out[3]["mods"].get("slot").is_none());
        assert_eq!(out[3]["mods"]["hpMul"], 2);
        assert_eq!(spawns[0]["count"], 2);
    }

    #[test]
    fn spawn_meta_preserves_copy_identity() {
        let spawns = vec![
            json!({"time":0,"enemyKey":"a","count":2,"interval":1,"actionIndex":4}),
            json!({"time":0,"enemyKey":"b","count":1,"tag":"bounty"}),
            json!({"time":2,"enemyKey":"c","count":1,"actionIndex":4}),
        ];
        let meta = spawn_meta(&spawns);
        assert_eq!(meta.len(), 2);
        assert_eq!((meta[0].spec, meta[0].count, meta[0].seq_start), (0, 2, 1));
        assert_eq!((meta[1].spec, meta[1].count, meta[1].seq_start), (2, 1, 4));
    }
}
