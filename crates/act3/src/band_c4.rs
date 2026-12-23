//! C4 strategy effects: bond-effect replacement, 鸭爵's global wave rewrite and
//! Touch's map characters. The entry points follow band_c1's free-function
//! convention so the normal command / passive dispatchers can call them without
//! changing the existing band state machine.

use crate::band::{params_of, CommandTarget};
use crate::ev::{Ev, Hook};
use crate::game::{Dir, Game};
use crate::rng::{derive_seed, Rng};
use crate::sim::ai::RouteSpec;
use crate::sim::content::bonds::buff_params;
use crate::sim::deploy::DeployOpts;
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{Def, Kind as UnitKind, UId};
use crate::sim::{Battle, COLS, MAX_ALIVE_ENEMIES};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::rc::Rc;

const DUCK_KEY: &str = "round_start_all_player_change_enemy_2";
const MAP_KEY: &str = "auto_chess_change_map";
const REPLACE_KEY: &str = "auto_chess_effect_replace";
const OVERRIDES_COUNTER: &str = "c4:bondEffectOverrides";
const AMEDIC_BAND: &str = "band_amedic";
const INSTALLED_KEY: &str = "band_c4:installed";

fn value_number(value: Option<&Value>, default: f64) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(default),
        Some(Value::String(s)) => { let v = crate::jsv::str_to_number(s); if v.is_finite() { v } else { default } },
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
    b.data.raw.get("game").and_then(|g| g.get(file)).and_then(|rows| rows.get(id)).filter(|v| !v.is_null())
}

fn effect_rec<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> {
    game_rec(b, "effects", id)
}

fn band_rec<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> {
    game_rec(b, "bands", id)
}

fn band_effect_id(b: &Battle, id: &str) -> String {
    band_rec(b, id).and_then(|r| r.get("effectRef")).and_then(Value::as_str).unwrap_or(id).to_string()
}

fn merge_override_row(out: &mut Map<String, Value>, row: &Value) -> bool {
    let Some(buffs) = row.get("buffs").and_then(Value::as_array) else { return false };
    let mut found = false;
    for buff in buffs {
        if buff.get("key").and_then(Value::as_str) != Some(REPLACE_KEY) { continue; }
        found = true;
        for (key, value) in params_of(buff) {
            if key != "key" { out.insert(key, value); }
        }
    }
    found
}

/// commandBondOverrides: the opening band's table, then the live command row's
/// table. A command swap therefore replaces shared keys but does not cancel the
/// opening band's unrelated replacements. This resolves the table only; the
/// selected bond effects are installed by the bond battle dispatcher.
pub fn bond_effect_overrides(g: &Game) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(id) = g.band_id.as_deref() {
        if let Some(band) = g.d.rec("bands", id) { merge_override_row(&mut out, band); }
    }
    if let Some(skill) = g.command_skill_row() { merge_override_row(&mut out, &skill); }
    out
}

fn store_overrides(g: &mut Game) -> bool {
    let overrides = bond_effect_overrides(g);
    if overrides.is_empty() { g.counters.remove(OVERRIDES_COUNTER); return false; }
    g.counters.insert(OVERRIDES_COUNTER.to_string(), Value::Object(overrides));
    true
}

/// C4 owns no targetted active command payload. Refresh passive replacement
/// state, but return None so a mixed ACTIVE row (for example 歌蕾蒂娅's
/// skill_gain_bond_char + auto_chess_effect_replace) reaches its C1/C2/C3
/// handler instead of being swallowed here.
pub fn command_effect(g: &mut Game, skill: &Value, _target: &CommandTarget) -> Option<bool> {
    let rows = skill.get("buffs").and_then(Value::as_array)?;
    if rows.iter().any(|buff| matches!(buff.get("key").and_then(Value::as_str), Some(REPLACE_KEY | DUCK_KEY | MAP_KEY))) {
        store_overrides(g);
    }
    None
}

/// Refresh C4 passive state at the lifecycle points that precede battle-input
/// construction. The wave and map-character payloads themselves are installed
/// by battle_hook; their passive rows are recognized here as no-ops.
pub fn passive_hook(g: &mut Game, hook: Hook, _ev: &mut Ev) -> bool {
    if matches!(hook, Hook::RoundStart | Hook::PrepStart | Hook::PrepEnd | Hook::BattleStart) && store_overrides(g) {
        return true;
    }
    if hook != Hook::BattleStart { return false; }
    let mut rows: Vec<Value> = Vec::new();
    if let Some(id) = g.band_id.as_deref() {
        if let Some(band) = g.d.rec("bands", id) {
            if let Some(buffs) = band.get("buffs").and_then(Value::as_array) { rows.extend(buffs.iter().cloned()); }
        }
    }
    if let Some(skill) = g.command_skill_row() {
        if let Some(buffs) = skill.get("buffs").and_then(Value::as_array) { rows.extend(buffs.iter().cloned()); }
    }
    rows.iter().any(|b| matches!(b.get("key").and_then(Value::as_str), Some(DUCK_KEY | MAP_KEY)))
}

#[derive(Clone, Debug)]
struct SpawnMeta {
    spec: usize,
    count: usize,
    seq_start: u64,
    time: f64,
}

fn not_own_spawn(s: &Value) -> bool {
    !matches!(s.get("tag").and_then(Value::as_str), Some("bounty" | "duck"))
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
        if !spec.is_object() { continue; }
        if spec.get("time").and_then(Value::as_f64) == Some(f64::INFINITY) { continue; }
        let count = queued_count(spec);
        let time = value_number(spec.get("time"), 0.0).max(0.0);
        if not_own_spawn(spec) {
            out.push(SpawnMeta { spec: spec_index, count, seq_start: next_seq, time });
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
    if index < 0 { return None; }
    b.routes.get(index as usize).cloned()
}

/// shared/constants.js gateOf: normal starts at row 12 are upper; leader starts
/// at row 5 are upper. Missing starts are lower, as in the reference.
fn lower_gate(start: Option<(f64, f64)>, leader: bool) -> bool {
    let Some(row) = start.map(|p| p.0).filter(|v| v.is_finite()) else { return true };
    row + if leader { 13.0 } else { 6.0 } < 18.0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side { L, R }

impl Side {
    fn of(p: &crate::sim::Player) -> Option<Self> {
        match p.half { 'L' => Some(Self::L), 'R' => Some(Self::R), _ => None }
    }
}

fn on_half(route: Option<&RouteSpec>, side: Side, mid_col: f64) -> bool {
    let Some(end) = route.and_then(|r| r.end).map(|p| p.1).filter(|v| v.is_finite()) else { return false };
    match side { Side::L => end < mid_col, Side::R => end > mid_col }
}

#[derive(Clone)]
struct DuckPick { seq: u64, enemy: String }

fn duck_params(b: &Battle) -> Option<Map<String, Value>> {
    for player in &b.players {
        if let Some(id) = player.input.get("commandEffectId").and_then(Value::as_str) {
            if let Some(p) = buff_params(effect_rec(b, id), DUCK_KEY) { return Some(p); }
            continue;
        }
        if let Some(id) = player.band_id.as_deref() {
            if let Some(p) = buff_params(band_rec(b, id), DUCK_KEY) { return Some(p); }
        }
    }
    None
}

fn duck_picks(b: &Battle, spawns: &[Value], p: &Map<String, Value>, side: Option<Side>, player_id: &str, match_seed: u32) -> Vec<DuckPick> {
    let ducks: Vec<&str> = text(p, "enemylist").unwrap_or("").split(',').map(str::trim)
        .filter(|key| !key.is_empty() && b.data.get_enemy(key).is_some()).collect();
    if ducks.is_empty() { return vec![]; }
    let lo = int(p, "min", 0).max(0) as f64;
    let hi = int(p, "max", lo as i64).max(lo as i64) as f64;
    let mut rng = Rng::new(derive_seed(match_seed, &format!("duck:{}", b.round)));
    let want = (lo + rng.int(hi - lo + 1.0)) as usize;
    if want == 0 { return vec![]; }

    let metas = spawn_meta(spawns);
    let leader = b.kind != "normal";
    let mid_col = (b.rect.c0 + b.rect.c1) as f64 / 2.0;
    let mut flat: Vec<(usize, usize, f64, u64)> = Vec::new();
    for (meta_index, meta) in metas.iter().enumerate() {
        let spec = &spawns[meta.spec];
        if matches!(spec.get("tag").and_then(Value::as_str), Some("boss" | "part")) { continue; }
        let route = spawn_route(b, spec);
        if side.map(|s| !on_half(route.as_ref(), s, mid_col)).unwrap_or(false) { continue; }
        let interval = value_number(spec.get("interval"), 0.0).max(0.0);
        for copy in 0..meta.count {
            flat.push((meta_index, copy, meta.time + copy as f64 * interval, meta.seq_start + copy as u64));
        }
    }
    flat.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)
        .then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
    let min_weight = num(p, "minweight", 0.0);
    let max_weight = num(p, "maxweight", 1.0);
    let total = flat.len();
    let mut eligible: Vec<u64> = flat.into_iter().enumerate().filter_map(|(rank, (meta, _, _, seq))| {
        let frac = if total > 1 { rank as f64 / (total - 1) as f64 } else { 0.0 };
        if frac + 1e-9 < min_weight || frac - 1e-9 > max_weight { return None; }
        let spec = &spawns[metas[meta].spec];
        let Some(enemy) = spec.get("enemyKey").and_then(Value::as_str).and_then(|key| b.data.get_enemy(key)) else { return None };
        if enemy.rank.eq_ignore_ascii_case("BOSS") || enemy.not_count_in_total || enemy.motion.eq_ignore_ascii_case("FLY") { return None; }
        if spec.get("countInTotal").and_then(Value::as_bool) == Some(false) { return None; }
        if spec.get("tag").map(|v| crate::jsv::truthy(Some(v))).unwrap_or(false) { return None; }
        Some(seq)
    }).collect();
    rng.shuffle(&mut eligible);
    eligible.truncate(want);
    if eligible.is_empty() { return vec![]; }
    let mut type_rng = Rng::new(derive_seed(match_seed, &format!("duck:{}:{}", b.round, player_id)));
    let Some(index) = type_rng.pick_idx(ducks.len()) else { return vec![] };
    let enemy = ducks[index].to_string();
    eligible.into_iter().map(|seq| DuckPick { seq, enemy: enemy.clone() }).collect()
}

fn rewritten_duck_spawns(spawns: &[Value], replacements: &HashMap<u64, (String, String)>) -> Vec<Value> {
    if replacements.is_empty() { return spawns.to_vec(); }
    let metas = spawn_meta(spawns);
    let mut next = Vec::new();
    let mut replaced = Vec::new();
    for (spec_index, spec) in spawns.iter().enumerate() {
        let Some(meta) = metas.iter().find(|m| m.spec == spec_index) else { next.push(spec.clone()); continue; };
        let has_pick = (0..meta.count).any(|copy| replacements.contains_key(&(meta.seq_start + copy as u64)));
        if !has_pick { next.push(spec.clone()); continue; }
        let interval = value_number(spec.get("interval"), 0.0).max(0.0);
        for copy in 0..meta.count {
            let mut one = spec.clone();
            if let Some(row) = one.as_object_mut() {
                row.insert("count".into(), json!(1));
                row.insert("interval".into(), json!(0.0));
                row.insert("time".into(), json!(meta.time + copy as f64 * interval));
            }
            if let Some((enemy, owner)) = replacements.get(&(meta.seq_start + copy as u64)) {
                if let Some(row) = one.as_object_mut() {
                    row.insert("enemyKey".into(), json!(enemy));
                    row.insert("tag".into(), json!("duck"));
                    row.insert("bounty".into(), json!({ "coins": 1, "ownerPlayerId": owner }));
                    if let Some(mods) = row.get_mut("mods").and_then(Value::as_object_mut) { mods.remove("slot"); }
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

fn rewrite_duck_opts(b: &mut Battle, spawns: &[Value], replacements: &HashMap<u64, (String, String)>) {
    if replacements.is_empty() { return; }
    let rewritten = rewritten_duck_spawns(spawns, replacements);
    if let Some(opts) = b.opts.as_object_mut() { opts.insert("spawns".into(), Value::Array(rewritten)); }
}

fn install_duck(b: &mut Battle) -> bool {
    if !matches!(b.kind.as_str(), "normal" | "boss" | "hidden") { return false; }
    let Some(params) = duck_params(b) else { return false; };
    if b.round < int(&params, "round", 1) { return false; }
    let Some(spawns) = b.opts.get("spawns").and_then(Value::as_array).cloned() else { return false; };
    let match_seed = b.opts.get("matchSeed").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(b.seed);
    let players: Vec<(String, Option<Side>)> = b.players.iter().map(|p| (p.player_id.clone(), Side::of(p))).collect();
    let paired_field = b.players.len() > 1 || b.rect.c1 - b.rect.c0 > 10;
    let mut replacements: HashMap<u64, (String, String)> = HashMap::new();
    for (player_id, half) in players {
        if paired_field && half.is_none() { continue; }
        let effective_side = if paired_field { half } else { None };
        for pick in duck_picks(b, &spawns, &params, effective_side, &player_id, match_seed) {
            let Some(pending) = b.pending.iter_mut().find(|p| p.seq == pick.seq) else { continue; };
            replacements.insert(pick.seq, (pick.enemy.clone(), player_id.clone()));
            pending.enemy_key = pick.enemy;
            pending.tag = Some("duck".to_string());
            pending.bounty = json!({ "coins": 1, "ownerPlayerId": player_id.clone() });
            if let Some(mods) = pending.mods.as_object_mut() { mods.remove("slot"); }
        }
    }
    // applyDuckPicks appends replaced specs after the unreplaced ones; the
    // constructor's stable time/seq sort therefore spawns same-time ducks last.
    b.pending.sort_by(|a, c| a.time.partial_cmp(&c.time).unwrap_or(std::cmp::Ordering::Equal)
        .then((a.tag.as_deref() == Some("duck")).cmp(&(c.tag.as_deref() == Some("duck"))))
        .then(a.seq.cmp(&c.seq)));
    rewrite_duck_opts(b, &spawns, &replacements);
    true
}

#[derive(Clone, Debug)]
struct MedicVariant { cond: String, cnt: f64, chars: Vec<String> }

fn medic_variants(b: &Battle, band: &str) -> Vec<MedicVariant> {
    let Some(record) = band_rec(b, band) else { return vec![] };
    let Some(buffs) = record.get("buffs").and_then(Value::as_array) else { return vec![] };
    let mut out = Vec::new();
    for buff in buffs {
        if buff.get("key").and_then(Value::as_str) != Some(MAP_KEY) { continue; }
        let p = params_of(buff);
        let mut chars = Vec::new();
        for (key, value) in &p {
            if key.contains('#') && value_number(Some(value), 0.0) > 0.0 {
                let id = key.split('#').next().unwrap_or("").to_string();
                if !id.is_empty() && !chars.contains(&id) { chars.push(id); }
            }
        }
        let cond = match p.get("common_condition") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(v) if crate::jsv::truthy(Some(v)) => v.to_string(),
            _ => String::new(),
        };
        out.push(MedicVariant { cond, cnt: num(&p, "cnt", 0.0), chars });
    }
    out
}

fn medic_chars_for(elites: usize, variants: &[MedicVariant]) -> Vec<String> {
    for variant in variants {
        let count = elites as f64;
        let matches = if variant.cond.ends_with("_ge") { count >= variant.cnt }
            else if variant.cond.ends_with("_le") { count <= variant.cnt }
            else { false };
        if matches { return variant.chars.clone(); }
    }
    vec![]
}

fn match_bands(b: &Battle, pi: usize) -> Vec<String> {
    if let Some(rows) = b.players[pi].input.get("contentInfo").and_then(|c| c.get("matchBands")).and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return rows.iter().filter_map(Value::as_str).map(|id| band_effect_id(b, id)).collect();
    }
    b.players.iter().filter_map(|p| p.band_id.as_deref()).map(|id| band_effect_id(b, id)).collect()
}

fn is_elite(b: &Battle, u: UId) -> bool {
    match &b.units[u].def { Def::Op(def) => def.golden || def.id.ends_with("_b"), _ => false }
}

fn player_elites(b: &Battle, pid: &str) -> usize {
    b.ally_units.iter().copied().filter(|&u| {
        let unit = &b.units[u];
        unit.kind == UnitKind::Op && unit.owner_id.as_deref() == Some(pid) && unit.alive && unit.deployed && is_elite(b, u)
    }).count()
}

fn spawn_map_char(b: &mut Battle, pi: usize, token_id: &str, aggro: i64) -> Option<UId> {
    let list: Vec<Value> = b.stage.raw.get("mapChars").or_else(|| b.stage.raw.get("raw").and_then(|r| r.get("mapChars")))
        .and_then(Value::as_array).cloned().unwrap_or_default();
    let multi = b.players.len() > 1;
    let pos = |m: &Value| -> Option<(i32, i32)> {
        let p = m.get("pos")?.as_array()?;
        Some((p.first()?.as_f64()? as i32, p.get(1)?.as_f64()? as i32))
    };
    let multi_only = |m: &Value| m.get("alias").map(|a| match a {
        Value::String(s) => s.contains("multi_only"), o => o.to_string().contains("multi_only"),
    }).unwrap_or(false);
    let mut candidates: Vec<(Value, bool, bool)> = list.into_iter().filter_map(|m| {
        if m.get("key").and_then(Value::as_str) != Some(token_id) { return None; }
        let (r, c) = pos(&m)?;
        if !multi && multi_only(&m) || !b.grid.in_rect(r, c) { return None; }
        let multi = multi_only(&m);
        Some((m, false, multi))
    }).collect();
    let (a, c) = (b.map_tile(pi, 9, 2, false).1, b.map_tile(pi, 9, 10, false).1);
    let span = (a.min(c), a.max(c));
    for (m, half_ok, _) in &mut candidates {
        let (_, col) = pos(m).unwrap();
        *half_ok = !multi || col >= span.0 && col <= span.1;
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    let pid = b.players[pi].player_id.clone();
    for (m, _, _) in candidates {
        let (r, c) = pos(&m).unwrap();
        if !b.grid.in_rect(r, c) || b.is_reserved_tile(r, c) { continue; }
        let dir = m.get("dir").and_then(Value::as_str).and_then(Dir::parse).unwrap_or(Dir::Right);
        let Some(def) = b.data.get_token(token_id, None) else { continue };
        if let Some(owner) = b.occ[(r * COLS + c) as usize] { if b.units[owner].alive { continue; } }
        let player_index = b.player_index(Some(&pid))?;
        let unit = b.make_ally(Some(player_index), def, UnitKind::Token, r, c, None, dir, Value::Null);
        b.setup_unit(unit);
        if !b.deploy(unit, DeployOpts { pre_battle_aggro_seq: Some(aggro), ..Default::default() }) {
            b.units[unit].removed = true;
            b.off_owner(&Owner::Unit(unit));
            continue;
        }
        return Some(unit);
    }
    None
}

fn install_touch(b: &mut Battle) -> bool {
    let variants = medic_variants(b, AMEDIC_BAND);
    if variants.is_empty() { return false; }
    let holders: Vec<usize> = (0..b.players.len()).filter(|&pi| match_bands(b, pi).iter().any(|id| id == AMEDIC_BAND)).collect();
    if holders.is_empty() { return false; }
    let mut plans = Vec::new();
    for pi in holders {
        let own = b.players[pi].band_id.as_ref().filter(|id| band_effect_id(b, id) == AMEDIC_BAND);
        let selected = match own { Some(id) => medic_variants(b, id), None => variants.clone() };
        plans.push((pi, selected));
    }
    // Run after misc::bands_install's map-character hook. If that hook already
    // spawned the character, the live-token check below makes this a no-op.
    b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
        let mut chars = Vec::new();
        for (pi, selected) in &plans {
            let pid = bt.players[*pi].player_id.clone();
            for id in medic_chars_for(player_elites(bt, &pid), selected) { chars.push((*pi, id)); }
        }
        let total = chars.len() as i64;
        for (index, (pi, id)) in chars.into_iter().enumerate() {
            let pid = bt.players[pi].player_id.clone();
            let exists = bt.ally_units.iter().copied().any(|u| {
                let unit = &bt.units[u];
                unit.kind == UnitKind::Token && unit.alive && unit.deployed && unit.owner_id.as_deref() == Some(pid.as_str()) && unit.def_id == id
            });
            if !exists { spawn_map_char(bt, pi, &id, index as i64 - total); }
        }
    }), 100.0, Owner::None, false);
    true
}

/// Install C4's battle-only effects. Call while the battle is being assembled,
/// after spawns have been queued (Battle::with_pool currently does this before
/// install_content). Returns whether a C4 handler was installed.
pub fn battle_hook(b: &mut Battle) -> bool {
    if b.ext.contains_key(INSTALLED_KEY) { return true; }
    let mut handled = false;
    if install_duck(b) { handled = true; }
    if install_touch(b) { handled = true; }
    if handled { b.ext.insert(INSTALLED_KEY, Rc::new(())); }
    handled
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn override_rows_merge_in_order() {
        let opening = json!({"buffs": [{"key": REPLACE_KEY, "bb": {"a": "old", "keep": "x"}, "bbStr": {"a": "opening"}}]});
        let live = json!({"buffs": [{"key": REPLACE_KEY, "bb": {}, "bbStr": {"a": "live", "b": "y"}}]});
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
    fn medic_variant_boundaries() {
        let variants = vec![
            MedicVariant { cond: "condition_golden_chess_le".into(), cnt: 1.0, chars: vec!["reserve".into()] },
            MedicVariant { cond: "condition_golden_chess_ge".into(), cnt: 2.0, chars: vec!["touch".into()] },
        ];
        assert_eq!(medic_chars_for(0, &variants), vec!["reserve".to_string()]);
        assert_eq!(medic_chars_for(1, &variants), vec!["reserve".to_string()]);
        assert_eq!(medic_chars_for(2, &variants), vec!["touch".to_string()]);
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
