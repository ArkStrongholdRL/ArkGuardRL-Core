//! server/sim/content/garrisons/regulation.js. Ranges, stack caps, payloads and regulation triggers.
use super::{active_unit_bonds, bs, garrison_rec, ids, install_late, num, on_field, tier_of, It};
use crate::sim::content::{bonds, kits};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffSpec, Kind, Mods, Refresh, Side, UId};
use crate::sim::Battle;
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;

const GRIDS: [(&str, &[(f64, f64)]); 7] = [
    ("0-1", &[(0.0, 0.0)]), ("1-1", &[(0.0, 0.0), (0.0, 1.0)]), ("1-5", &[(0.0, 1.0)]), ("x-5", &[(1.0, 0.0), (0.0, -1.0), (0.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]),
    ("x-4", &[(-1.0, -1.0), (-1.0, 0.0), (-1.0, 1.0), (0.0, -1.0), (0.0, 0.0), (0.0, 1.0), (1.0, -1.0), (1.0, 0.0), (1.0, 1.0)]), ("b-4", &[(0.0, -1.0)]),
    ("x-1", &[(2.0, 0.0), (1.0, -1.0), (1.0, 0.0), (1.0, 1.0), (0.0, -2.0), (0.0, -1.0), (0.0, 0.0), (0.0, 1.0), (0.0, 2.0), (-1.0, -1.0), (-1.0, 0.0), (-1.0, 1.0), (-2.0, 0.0)]),
];
fn scope_mode(it: &It) -> &'static str {
    if num(it.bb.get("use_global_range"), 0.0) == 1.0 { return "global"; }
    if num(it.bb.get("use_attack_range"), 0.0) == 1.0 || num(it.bb.get("bond_use_char_range"), 0.0) == 1.0 { return "attack"; }
    if bs(it, "range_id").map(|x| !x.is_empty()).unwrap_or(false) { return "grid"; }
    if it.desc.contains("攻击范围") || num(it.bb.get("at_root"), 0.0) == 1.0 { return "attack"; }
    "none"
}
fn grid_excludes_self(it: &It) -> bool {
    if bs(it, "range_id") == Some("0-1") { return false; }
    if it.desc.contains("自身及周围") || it.desc.contains("自身及身前") { return false; }
    it.desc.contains("周围") || it.desc.contains("身前")
}
fn range_key_set(b: &Battle, it: &It) -> Vec<i32> {
    let u = &b.units[it.unit];
    match scope_mode(it) {
        "attack" => if !u.range_keys.is_empty() { u.range_keys.clone() } else { crate::sim::queries::absolute_range_keys(&u.range_grid, u.tile_r, u.tile_c, u.dir, 0.0) },
        "grid" => {
            let g = match GRIDS.iter().find(|(k, _)| Some(*k) == bs(it, "range_id")) { Some((_, g)) => g.to_vec(), None => return vec![] };
            let mut keys = crate::sim::queries::absolute_range_keys(&g, u.tile_r, u.tile_c, u.dir, 0.0);
            if grid_excludes_self(it) { let me = u.tile_r * crate::sim::COLS + u.tile_c; keys.retain(|&k| k != me); }
            keys
        }
        _ => vec![],
    }
}
/// support onKeys(target, keys)
pub(super) fn on_keys(b: &Battle, t: UId, keys: &[i32]) -> bool {
    if b.units[t].side != Side::Ally { return kits::body_in_range(b, t, keys); }
    keys.contains(&(b.units[t].tile_r * crate::sim::COLS + b.units[t].tile_c))
}
pub(super) fn in_garrison_range(b: &Battle, it: &It, t: UId) -> bool { scope_mode(it) == "global" || on_keys(b, t, &range_key_set(b, it)) }
// enemykilled_inrange is a separate, non-extendable aura on the carrier.
// A skill may replace the attack grid (notably global healing) without moving this aura.
pub(super) fn in_kill_aura(b: &Battle, it: &It, target: UId) -> bool {
    if scope_mode(it) != "attack" { return in_garrison_range(b, it, target); }
    let u = &b.units[it.unit];
    if u.range_extend_seen.is_none_or(|(_, base)| base == 0.0) {
        if let Some(keys) = &u.base_range_keys {
            return on_keys(b, target, keys);
        }
    }
    let grid = if u.range_grid.is_empty() { &[(0.0, 0.0)][..] } else { &u.range_grid };
    let keys = crate::sim::queries::absolute_range_keys(grid, u.tile_r, u.tile_c, u.dir, 0.0);
    on_keys(b, target, &keys)
}

/// a stack-max raiser's reach as applyStackMax selects it (read only, for crate::layercap): (eligible = own fielded operators
/// that pass its bond filters, reached = those of them in its range now, range tiles)
pub fn stack_max_reach(b: &Battle, unit: UId, gid: &str) -> Option<(Vec<UId>, Vec<UId>, usize)> {
    let all = b.ext.get("garrisons:all").and_then(|x| x.clone().downcast::<Vec<Rc<It>>>().ok())?;
    let it = all.iter().find(|x| x.unit == unit && x.gid == gid)?;
    let global = scope_mode(it) == "global";
    let keys = if global { vec![] } else { range_key_set(b, it) };
    let need = ids(bs(it, "filter_bond_ids"));
    let by_self = num(it.bb.get("filter_bond_by_self"), 0.0) == 1.0;
    let mine = bonds::unit_bonds(b, it.unit);
    let owner = b.units[it.unit].owner_id.clone();
    let (mut eligible, mut reached) = (vec![], vec![]);
    for &t in &b.ally_units {
        if b.units[t].kind != Kind::Op || b.units[t].owner_id != owner || !on_field(b, t) { continue; }
        if by_self && t == it.unit { continue; }
        if by_self && !bonds::unit_bonds(b, t).iter().any(|x| mine.contains(x)) { continue; }
        if !need.is_empty() && !need.iter().any(|x| bonds::is_member(b, t, x)) { continue; }
        eligible.push(t);
        if global || on_keys(b, t, &keys) { reached.push(t); }
    }
    let n = if global { eligible.len() } else { keys.len() };
    Some((eligible, reached, n))
}
/// regulation.js applyStackMax(battle, it): raise the per-battle caps of the instances of the operators it reaches
fn apply_stack_max(b: &mut Battle, it: &It, all: &[Rc<It>]) {
    if it.stack_applied.get() { return; }
    it.stack_applied.set(true);
    let global = scope_mode(it) == "global";
    let keys = if global { vec![] } else { range_key_set(b, it) };
    let need = ids(bs(it, "filter_bond_ids"));
    let by_self = num(it.bb.get("filter_bond_by_self"), 0.0) == 1.0;
    let mine = bonds::unit_bonds(b, it.unit);
    let flat = it.bb.get("max_add").is_some(); let factor = it.bb.get("max_factor").is_some();
    let owner = b.units[it.unit].owner_id.clone();
    for i in 0..b.ally_units.len() {
        let t = b.ally_units[i];
        if b.units[t].kind != Kind::Op || b.units[t].owner_id != owner || !on_field(b, t) { continue; }
        if by_self && t == it.unit { continue; }
        let tb = bonds::unit_bonds(b, t);
        if by_self && !tb.iter().any(|x| mine.contains(x)) { continue; }
        // filter_bond_ids is ANY (_FilterBondId: the first listed bond the operator has, 调和 included via isMember)
        if !need.is_empty() && !need.iter().any(|x| bonds::is_member(b, t, x)) { continue; }
        if !global && !on_keys(b, t, &keys) { continue; }
        for inst in all {
            if inst.unit != t || !inst.cap.get().is_finite() { continue; }
            if flat { inst.cap.set(inst.cap.get() + num(it.bb.get("max_add"), 0.0)); }
            else if factor { inst.cap.set((inst.cap.get() * (1.0 + num(it.bb.get("max_factor"), 0.0))).floor()); }
        }
    }
}
/// regulation.js runChild(battle, parent): the child garrison of a trigger_buff parent, run once as a payload
pub(super) fn run_child(b: &mut Battle, parent: &It) {
    let gid = match bs(parent, "garrison_trigger_buff_garrison_key") { Some(g) if !g.is_empty() => g.to_string(), _ => return };
    let g = match garrison_rec(b, &gid) { Some(g) => g, None => return };
    let key = g.get("effectKey").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let bb = g.get("bb").cloned().unwrap_or(Value::Object(Default::default()));
    let mx = num(bb.get("max_add_count_per_battle"), 0.0);
    let id = g.get("garrisonId").and_then(|x| x.as_str()).unwrap_or(&gid).to_string();
    let it = It { stack_applied: Cell::new(false), unit: parent.unit, gid: id.clone(), key: key.clone(), bb, bb_str: g.get("bbStr").cloned().unwrap_or(Value::Object(Default::default())), payload: true,
        desc: g.get("desc").and_then(|x| x.as_str()).unwrap_or("").to_string(), cap: Cell::new(if mx > 0.0 { mx } else { f64::INFINITY }), cap_key: format!("gar:{}:{}", id, b.units[parent.unit].id),
        cnt: Cell::new(0.0), whole_used: Cell::new(0.0), k: Cell::new(-1.0), aura_ready: Cell::new(false), aura: Default::default() };
    match key.as_str() {
        "act3autochess_gar_effect_addsp_inrange" => {
            let sp = num(it.bb.get("sp"), 0.0);
            if !(sp > 0.0) { return; }
            let need = ids(bs(&it, "bond_id"));
            let global = scope_mode(&it) == "global";
            let keys = if global { vec![] } else { range_key_set(b, &it) };
            let owner = b.units[it.unit].owner_id.clone();
            let ts: Vec<UId> = b.ally_units.iter().copied().filter(|&t| b.units[t].kind == Kind::Op && b.units[t].owner_id == owner && on_field(b, t) && (global || on_keys(b, t, &keys))).collect();
            for t in ts {
                if !need.is_empty() && !need.iter().all(|x| bonds::is_member(b, t, x)) { continue; }
                if b.units[t].skill.as_ref().map(|s| !s.no_skill).unwrap_or(false) { b.skill_gain_sp(t, sp, "garrison", false, false); }
            }
        }
        "act3autochess_gar_effect_bondstackmax" => { let all = b.ext.get("garrisons:all").and_then(|x| x.clone().downcast::<Vec<Rc<It>>>().ok()).map(|v| (*v).clone()).unwrap_or_default(); apply_stack_max(b, &it, &all); }
        "act3autochess_gar_effect_minus_respawn" => run_minus_respawn(b, &it),
        "act3autochess_gar_effect_attrbybond_inrange" => snapshot_aura(b, &it),
        "act3autochess_gar_effect_switchcharinhand[trigger]" => { summon_from_bench(b, &it); }
        _ => {}
    }
}
/// regulation.js summonFromBench(battle, it): AutoChessMarkSwitchWithHand (_selectType RIGHT, _putType ORIGINAL) — the
/// knocked-out carrier leaves the battle (removed) and the highest-idx bench chess with every switch_bond_id (not yet a
/// unit) that can stand on the carrier's tile is created there; when none can, the carrier stays down
fn summon_from_bench(b: &mut Battle, it: &It) -> Option<UId> {
    let fell = it.unit;
    if b.units[fell].alive || b.units[fell].removed { return None; }
    let oid = b.units[fell].owner_id.clone();
    let pi = b.players.iter().position(|p| Some(&p.player_id) == oid.as_ref())?;
    let bench = match b.players[pi].input.get("bench").and_then(|x| x.as_array()).cloned() { Some(v) if !v.is_empty() => v, _ => return None };
    let need = ids(bs(it, "switch_bond_id"));
    let idx = |v: &Value| -> i32 { crate::jsmath::to_i32(crate::jsv::to_number(v.get("idx"))) };
    let mut picks: Vec<Value> = bench.into_iter().filter(|e| {
        if e.get("kind").and_then(|x| x.as_str()) != Some("chess") { return false; }
        let bonds: Vec<&str> = e.get("bonds").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
        if !need.is_empty() && !need.iter().all(|x| bonds.contains(&x.as_str())) { return false; }
        let uid = e.get("uid").and_then(|x| x.as_i64());
        !(uid.is_some() && b.ally_units.iter().any(|&a| b.units[a].uid == uid))
    }).collect();
    picks.sort_by(|a, c| idx(c).cmp(&idx(a)));
    let tile = (b.units[fell].tile_r, b.units[fell].tile_c);
    for e in picks {
        // isDown is false once removed: its body no longer holds the tile
        b.units[fell].removed = true;
        let chess_id = e.get("chessId").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if !tile_placeable(b, pi, tile.0, tile.1, &chess_id) { b.units[fell].removed = false; continue; }
        let mut inp = e.clone();
        inp["row"] = tile.0.into(); inp["col"] = tile.1.into(); inp["abs"] = true.into();
        let u = match b.create_ally_from_input(pi, &inp) { Some(u) => u, None => { b.units[fell].removed = false; continue; } };
        if let Some(uid) = b.units[u].uid {
            if let Some(v) = b.mem.remove(&format!("_benchCuts:{}", uid)) { if v.is_array() { b.units[u].mem.insert("respawnCut".into(), v); } }
        }
        b.setup_unit(u);
        install_late(b, u);
        if !b.redeploy(u, true, Some(tile), false) { b.units[u].removed = true; b.units[fell].removed = false; continue; }
        return Some(u);
    }
    None
}
/// regulation.js chessRanged(battle, chessId): the record's position is RANGED
fn chess_ranged(b: &Battle, chess_id: &str) -> bool {
    let pre = format!("{}|", chess_id);
    b.data.raw.get("chess").and_then(|c| c.as_object()).and_then(|o| o.iter().find(|(k, _)| k.starts_with(&pre)).map(|(_, v)| v.get("position").and_then(|x| x.as_str()) == Some("RANGED"))).unwrap_or(false)
}
/// regulation.js tilePlaceable(battle, ps, r, c, chessId): own board, buildable for its position, no living unit, no body,
/// not reserved
fn tile_placeable(b: &Battle, pi: usize, r: i32, c: i32, chess_id: &str) -> bool {
    if !b.on_own_board(Some(pi), r, c) { return false; }
    if !b.grid.in_rect(r, c) || !b.grid.can_stand(r, c, chess_ranged(b, chess_id)) { return false; }
    if b.unit_at(r, c).is_some() || b.down_on(r, c, None) || b.is_reserved_tile(r, c) { return false; }
    true
}
/// regulation.js ursusTempExtra(battle, playerId): the extra temporary 【乌萨斯】 layers this player's on-field
/// ursusexbondcnt carriers add to the bond's kill grant (the max of the carriers, not the sum; `ex_bond_cnt[power]` when ≥ 6
/// distinct on-field 乌萨斯 charIds)
pub fn ursus_temp_extra(b: &Battle, pid: &str) -> f64 {
    let mut seen: Vec<String> = vec![];
    for &u in &b.ally_units {
        if b.units[u].owner_id.as_deref() != Some(pid) || b.units[u].kind != Kind::Op || !on_field(b, u) { continue; }
        if !bonds::unit_bonds(b, u).iter().any(|x| x == "ursusShip") { continue; }
        if let Some(c) = b.units[u].def.op().char_id.clone().filter(|c| !c.is_empty()) { if !seen.contains(&c) { seen.push(c); } }
    }
    let power = seen.len() >= 6;
    let mut best = 0.0;
    let all = b.ext.get("garrisons:all").and_then(|x| x.clone().downcast::<Vec<Rc<It>>>().ok());
    for it in all.iter().flat_map(|v| v.iter()) {
        if it.key != "act3autochess_gar_effect_ursusexbondcnt" { continue; }
        if b.units[it.unit].owner_id.as_deref() != Some(pid) || !on_field(b, it.unit) { continue; }
        let n = if power { num(it.bb.get("ex_bond_cnt[power]"), 0.0) } else { num(it.bb.get("ex_bond_cnt"), 0.0) };
        if n > best { best = n; }
    }
    best
}
/// regulation.js grantSwitchLayers(battle, it, unit): gainLike on the unit's own active bonds, capped per unit
fn grant_switch_layers(b: &mut Battle, it: &It, unit: UId) -> f64 {
    let bonds = active_unit_bonds(b, unit);
    let amt = if bs(it, "bond_add_type") == Some("by_charlevel") { tier_of(b, it.unit) * num(it.bb.get("bond_add_count"), 1.0) } else { num(it.bb.get("bond_add_count"), 0.0) };
    if bonds.is_empty() || !(amt > 0.0) { return 0.0; }
    let pid = b.units[it.unit].owner_id.clone().unwrap_or_default();
    let cap_key = format!("gar:{}:{}", it.gid, b.units[unit].id);
    bonds::gain_layers(b, &pid, &bonds, amt, true, Some(it.unit), "garrison", it.cap.get(), Some(&cap_key))
}
/// regulation.js bondSteps(battle, it): floor(Σ layers of the listed active bonds / denominator)
fn bond_steps(b: &Battle, it: &It) -> f64 {
    let div = crate::jsmath::max(1.0, num(it.bb.get("denominator"), 1.0));
    let pid = b.units[it.unit].owner_id.clone().unwrap_or_default();
    let mut sum = 0.0;
    for bd in ids(bs(it, "bond_id")) { if bonds::bond_active(b, &pid, &bd) { sum += bonds::bond_layers(b, &pid, &bd); } }
    (sum / div).floor()
}
/// regulation.js allyOpsInRange(battle, it): the carrier's player's operators on the field inside its garrison range
fn ally_ops_in_range(b: &Battle, it: &It) -> Vec<UId> {
    let global = scope_mode(it) == "global";
    let keys = if global { vec![] } else { range_key_set(b, it) };
    let owner = b.units[it.unit].owner_id.clone();
    b.ally_units.iter().copied().filter(|&t| b.units[t].kind == Kind::Op && b.units[t].owner_id == owner && on_field(b, t) && (global || on_keys(b, t, &keys))).collect()
}
/// regulation.js snapshotAura(battle, it): one snapshot of floor(layers / denominator) ASPD / ATK onto the operators already
/// in range for attr_duration s (the payload of act2autochess_gar_event_onstart: every deployment of the holder); steps of 0
/// apply nothing and clear nothing, and no layer listener rewrites it
fn snapshot_aura(b: &mut Battle, it: &It) {
    let steps = bond_steps(b, it);
    if !(steps > 0.0) { return; }
    let mut mods: Mods = vec![];
    let asb = num(it.bb.get("attack_speed_base"), 0.0);
    if asb != 0.0 { mods.push(("aspd".into(), asb * steps)); }
    let ab = num(it.bb.get("atk_base"), 0.0);
    if ab != 0.0 { for (k, v) in bonds::direct_mods(ab * steps, 0.0, 0.0) { if let Some(x) = mods.iter_mut().find(|m| m.0 == k) { x.1 = v; } else { mods.push((k, v)); } } }
    if mods.is_empty() { return; }
    let duration = num(it.bb.get("attr_duration"), 0.0);
    let key = format!("gar:{}:aura", it.gid);
    for t in ally_ops_in_range(b, it) {
        let mut bs = BuffSpec::new(&key); bs.duration = Some(duration); bs.refresh = Some(Refresh::Replace); bs.mods = Some(mods.clone());
        b.add_buff(t, bs);
    }
}
/// regulation.js applyRespawnCut(battle, u, cut): ratio → ×value of the remaining timer, else −value s
fn apply_respawn_cut(b: &mut Battle, u: UId, ratio: bool, value: f64) {
    let ra = b.units[u].respawn_at;
    if !ra.is_finite() { return; }
    b.units[u].respawn_at = if ratio { b.time + crate::jsmath::max(0.0, ra - b.time) * value } else { crate::jsmath::max(b.time, ra - value) };
}
fn cuts_of(v: Option<&Value>) -> Vec<(bool, f64)> { v.and_then(|x| x.as_array()).map(|a| a.iter().map(|c| (c[0].as_bool().unwrap_or(false), c[1].as_f64().unwrap_or(0.0))).collect()).unwrap_or_default() }
/// regulation.js ensureRespawnHook(battle): the pending cuts land on the next death
fn ensure_respawn_hook(b: &mut Battle) {
    if crate::jsv::truthy(b.mem.get("_garRespawnHook")) { return; }
    b.mem.insert("_garRespawnHook".into(), true.into());
    b.on("death", Rc::new(|bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if bt.units[u].side != Side::Ally || bt.units[u].kind != Kind::Op { return; }
        if let Some(v) = bt.units[u].mem.get("respawnCut").cloned() { if v.is_array() { for (r, x) in cuts_of(Some(&v)) { apply_respawn_cut(bt, u, r, x); } bt.units[u].mem.insert("respawnCut".into(), serde_json::json!([])); } }
        if let Some(uid) = bt.units[u].uid {
            let key = format!("_benchCuts:{}", uid);
            if let Some(v) = bt.mem.remove(&key) { for (r, x) in cuts_of(Some(&v)) { apply_respawn_cut(bt, u, r, x); } }
        }
    }), 0.0, Owner::None, false);
}
fn push_pending_cut(b: &mut Battle, u: UId, ratio: bool, value: f64) {
    let v = b.units[u].mem.entry("respawnCut".to_string()).or_insert(serde_json::json!([]));
    if let Some(a) = v.as_array_mut() { a.push(serde_json::json!([ratio, value])); }
}
/// regulation.js runMinusRespawn(battle, it)
fn run_minus_respawn(b: &mut Battle, it: &It) {
    ensure_respawn_hook(b);
    let ratio = num(it.bb.get("is_ratio"), 0.0) == 1.0;
    let value = if ratio { num(it.bb.get("remaining_respawn_time"), 1.0) } else { num(it.bb.get("remaining_respawn_time"), 0.0) };
    let host = it.unit;
    let oid = b.units[host].owner_id.clone();
    if num(it.bb.get("use_to_attackrange"), 0.0) == 1.0 {
        for t in b.ally_units.clone() {
            if b.units[t].kind != Kind::Op || b.units[t].owner_id != oid || t == host { continue; }
            if !in_garrison_range(b, it, t) { continue; }
            if on_field(b, t) { push_pending_cut(b, t, ratio, value); } else { apply_respawn_cut(b, t, ratio, value); }
        }
    }
    if num(it.bb.get("use_to_hand"), 0.0) == 1.0 {
        let bench = b.players.iter().find(|p| Some(&p.player_id) == oid.as_ref()).and_then(|p| p.input.get("bench").and_then(|x| x.as_array()).cloned()).unwrap_or_default();
        for e in bench {
            let uid = match e.get("uid").and_then(|x| x.as_i64()) { Some(x) => x, None => continue };
            match b.ally_units.iter().copied().find(|&x| b.units[x].uid == Some(uid)) {
                Some(u) if !on_field(b, u) => apply_respawn_cut(b, u, ratio, value),
                Some(u) => push_pending_cut(b, u, ratio, value),
                None => {
                    let key = format!("_benchCuts:{}", uid);
                    let v = b.mem.entry(key).or_insert(serde_json::json!([]));
                    if let Some(a) = v.as_array_mut() { a.push(serde_json::json!([ratio, value])); }
                }
            }
        }
    }
}

/// regulation.js fireRow → gainLike(battle, it)
fn fire_row(b: &mut Battle, it: &It) -> f64 {
    if bs(it, "garrison_type") == Some("garrison_trigger_buff") { run_child(b, it); return 0.0; }
    let pid = b.units[it.unit].owner_id.clone().unwrap_or_default();
    let bonds = match bs(it, "bond_type") { Some("bond_self") => active_unit_bonds(b, it.unit), Some("bond_actived_maxstack") => bonds::top_active_bond(b, &pid).into_iter().collect(), Some("bond_allinrange") => vec![], _ => ids(bs(it, "bond_id")) };
    let amt = if bs(it, "bond_add_type") == Some("by_charlevel") { tier_of(b, it.unit) * num(it.bb.get("bond_add_count"), 1.0) } else { num(it.bb.get("bond_add_count"), 0.0) };
    if bonds.is_empty() || !(amt > 0.0) { return 0.0; }
    bonds::gain_layers(b, &pid, &bonds, amt, true, Some(it.unit), "garrison", it.cap.get(), Some(&it.cap_key))
}

/// regulation.js grantBondRange(battle, it): every other operator on bond_range_id (b-4: the tile behind; never the carrier)
/// gains on its own active bonds (gainLike)
/// the operators a bond_allinrange instance reaches: own fielded operators on its bond_range_id tiles (b-4: the one behind)
pub fn bond_range_units(b: &Battle, u: usize, rid: Option<&str>) -> Vec<usize> {
    let g = GRIDS.iter().find(|(k, _)| Some(*k) == rid).or_else(|| GRIDS.iter().find(|(k, _)| *k == "b-4")).map(|(_, g)| g.to_vec()).unwrap();
    let keys = { let x = &b.units[u]; crate::sim::queries::absolute_range_keys(&g, x.tile_r, x.tile_c, x.dir, 0.0) };
    let mut targets = vec![];
    for &t in &b.ally_units { if b.units[t].kind != Kind::Op || b.units[t].owner_id != b.units[u].owner_id || !on_field(b, t) || t == u { continue; } if on_keys(b, t, &keys) { targets.push(t); } }
    targets
}
pub(super) fn grant_bond_range(b: &mut Battle, it: &It) -> f64 {
    let u = it.unit;
    let targets = bond_range_units(b, u, bs(it, "bond_range_id"));
    let amt = if bs(it, "bond_add_type") == Some("by_charlevel") { tier_of(b, u) * num(it.bb.get("bond_add_count"), 1.0) } else { num(it.bb.get("bond_add_count"), 0.0) };
    let pid = b.units[u].owner_id.clone().unwrap_or_default();
    let mut total = 0.0;
    for t in targets {
        let bonds = active_unit_bonds(b, t);
        if bonds.is_empty() || !(amt > 0.0) { continue; }
        total += bonds::gain_layers(b, &pid, &bonds, amt, true, Some(u), "garrison", it.cap.get(), Some(&it.cap_key));
    }
    total
}

pub(super) fn switch_from_hand(b: &mut Battle, list: Vec<Rc<It>>) {
    let live: Vec<Rc<It>> = list.iter().filter(|it| !it.payload).cloned().collect();
    if !live.is_empty() {
        b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            if c.reason.as_deref() != Some("killed") { return; }
            let u = match c.unit { Some(u) => u, None => return };
            for it in live.iter().filter(|it| it.unit == u) { summon_from_bench(bt, it); }
        }), 0.0, Owner::None, false);
    }
}

pub(super) fn extra_bond_count(b: &mut Battle, list: Vec<Rc<It>>) {
    // AutoChessAddCharacterExtraBondCnt on the buff owner: only that operator's own 卫戍 / 装备 gains grow
    // (+extra_cnt per gain while it is on the field; two carriers do not add onto the same gain)
    b.on("layerGain", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let r = c.reason.as_deref().unwrap_or("");
        if r != "garrison" && r != "item" { return; }
        let src = match c.source { Some(s) => s, None => return };
        let pid = c.extra.get("playerId").and_then(|x| x.as_str()).map(|s| s.to_string());
        for it in list.iter() {
            if src != it.unit { continue; }
            if bt.units[it.unit].owner_id != pid || !on_field(bt, it.unit) { continue; }
            c.amount += num(it.bb.get("extra_cnt"), 0.0);
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn stack_max(b: &mut Battle, list: Vec<Rc<It>>, everyone: Vec<Rc<It>>) {
    // onBattleStart(…, { immediate: false }): a carrier installed late after the battle started does not apply
    let run = Rc::new(move |bt: &mut Battle| { for it in list.iter() { if !it.payload { apply_stack_max(bt, it, &everyone); } } });
    b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| run(bt)), 0.0, Owner::None, false);
}

pub(super) fn battle_start(b: &mut Battle, list: Vec<Rc<It>>) {
    let run = Rc::new(move |bt: &mut Battle| {
        for it in list.iter() {
            if it.payload { continue; }
            if bs(it, "garrison_type") == Some("garrison_trigger_buff") { run_child(bt, it); continue; }
            if num(it.bb.get("bond_add_as_tmp"), 0.0) != 1.0 { continue; }
            let n = if bs(it, "bond_add_type") == Some("by_charlevel") { tier_of(bt, it.unit) * num(it.bb.get("bond_add_count"), 1.0) } else { num(it.bb.get("bond_add_count"), 0.0) };
            if !(n > 0.0) { continue; }
            let pid = bt.units[it.unit].owner_id.clone().unwrap_or_default();
            let bonds = match bs(it, "bond_type") { Some("bond_self") => active_unit_bonds(bt, it.unit), Some("bond_actived_maxstack") => bonds::top_active_bond(bt, &pid).into_iter().collect(), Some("bond_allinrange") => vec![], _ => ids(bs(it, "bond_id")) };
            for bd in bonds { if bonds::bond_active(bt, &pid, &bd) { bonds::add_temp_layers(bt, &pid, &bd, n); } }
        }
    });
    // onBattleStart(…, { immediate: false }): one mode-change, not a late birth
    b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| run(bt)), 0.0, Owner::None, false);
}

pub(super) fn switch_and_trigger(b: &mut Battle, list: Vec<Rc<It>>) {
    // the carrier knocked out: summonFromBench, then grantSwitchLayers on the carrier and on the summoned chess
    b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        if c.reason.as_deref() != Some("killed") { return; }
        let u = match c.unit { Some(u) => u, None => return };
        for it in list.iter() {
            if it.unit != u || it.payload { continue; }
            let summoned = summon_from_bench(bt, it);
            grant_switch_layers(bt, it, it.unit);
            if let Some(su) = summoned { grant_switch_layers(bt, it, su); }
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn enemy_ep_break(b: &mut Battle, list: Vec<Rc<It>>) {
    // an enemy's element burst inside the carrier's garrison range: probPasses (no `prob` field: certain) → fireRow
    b.on("elementBurst", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let t = match c.target { Some(t) => t, None => return };
        if bt.units[t].side != Side::Enemy { return; }
        for it in list.iter() {
            if it.payload || !on_field(bt, it.unit) { continue; }
            if !in_garrison_range(bt, it, t) { continue; }
            if it.bb.get("prob").is_some() && !(bt.rng.next() < num(it.bb.get("prob"), 1.0)) { continue; }
            fire_row(bt, it);
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn enemy_killed_in_range(b: &mut Battle, list: Vec<Rc<It>>) {
    b.on("kill", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let v = match c.victim { Some(v) => v, None => return };
        if bt.units[v].side != Side::Enemy { return; }
        for it in list.iter() {
            if it.payload || !on_field(bt, it.unit) { continue; }
            if !in_kill_aura(bt, it, v) { continue; }
            it.cnt.set(it.cnt.get() + 1.0);
            if it.cnt.get() % crate::jsmath::max(1.0, num(it.bb.get("kill_count"), 1.0)) != 0.0 { continue; }
            fire_row(bt, it);
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn first_damage_cold(b: &mut Battle, list: Vec<Rc<It>>) {
    // regulation.js: the first damage (amount > 0, element gauges included) each carrier deals to an enemy
    // (as source or credit) puts it in 寒冷 for bb.cold s
    let seen: Vec<Rc<std::cell::RefCell<Vec<u32>>>> = list.iter().map(|_| Rc::new(std::cell::RefCell::new(vec![]))).collect();
    b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        if !(c.amount > 0.0) { return; }
        let t = match c.target { Some(t) => t, None => return };
        if bt.units[t].side != Side::Enemy { return; }
        // (the element-gauge `damaged` carries its credit in extra)
        let credit = c.credit.or_else(|| c.extra.get("credit").and_then(|x| x.as_u64()).map(|x| x as UId));
        for (i, it) in list.iter().enumerate() {
            if c.source != Some(it.unit) && credit != Some(it.unit) { continue; }
            let tid = bt.units[t].id;
            if seen[i].borrow().contains(&tid) { continue; }
            seen[i].borrow_mut().push(tid);
            bt.apply_status(t, "cold", crate::sim::status::StatusOpts { duration: Some(num(it.bb.get("cold"), 0.0)), source: Some(it.unit), ..Default::default() });
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn attack_slow_in_range(b: &mut Battle, list: Vec<Rc<It>>) {
    // regulation.js: a damaging hit (amount > 0) by an operator in the carrier's range slows the target
    // (moveMul 1 + numerator × bond steps for slow_duration s, replaced, never stacked)
    b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        if !(c.amount > 0.0) { return; }
        let t = match c.target { Some(t) => t, None => return };
        let credit = c.credit.or_else(|| c.extra.get("credit").and_then(|x| x.as_u64()).map(|x| x as UId));
        for it in list.iter() {
            let steps = bond_steps(bt, it);
            if !(steps > 0.0) { continue; }
            let dealers = ally_ops_in_range(bt, it);
            if !dealers.iter().any(|&d| Some(d) == c.source || Some(d) == credit) { continue; }
            let mut bs = BuffSpec::new(&format!("gar:{}:slow", it.gid)); bs.duration = Some(num(it.bb.get("slow_duration"), 0.0)); bs.refresh = Some(Refresh::Replace);
            bs.mods = Some(vec![("moveMul".into(), 1.0 + num(it.bb.get("numerator"), 0.0) * steps)]);
            bt.add_buff(t, bs);
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn deploy_in_range(b: &mut Battle, list: Vec<Rc<It>>) {
    // regulation.js: an operator of the carrier's player deployed inside the garrison range fires the row
    b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if bt.units[u].kind == Kind::Op => u, _ => return };
        for it in list.iter() {
            if it.payload || bt.units[u].owner_id != bt.units[it.unit].owner_id { continue; }
            if !in_garrison_range(bt, it, u) { continue; }
            fire_row(bt, it);
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn block_ep_recovery(b: &mut Battle, list: Vec<Rc<It>>) {
    // regulation.js: armed at the battle start (rate = ep_break_recover_speed_base × bond steps, the lock buff of
    // EP_LOCK[ep_type]); every tick each enemy's lock runs out dt × rate faster
    let armed: Rc<std::cell::RefCell<Vec<(f64, Option<&'static str>)>>> = Default::default();
    let (l2, a2) = (list.clone(), armed.clone());
    let arm = Rc::new(move |bt: &mut Battle| {
        let v = l2.iter().map(|it| (num(it.bb.get("ep_break_recover_speed_base"), 0.0) * bond_steps(bt, it),
            match bs(it, "ep_type") { Some("WATER") => Some("erosionBurst"), Some("FIRE") => Some("burnBurst"), Some("SANITY") => Some("neuralBurst"), Some("DARK") => Some("apoptosisBurst"), _ => None })).collect();
        *a2.borrow_mut() = v;
    });
    let r2 = arm.clone();
    b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| r2(bt)), 0.0, Owner::None, false);
    if b.started { arm(b); }
    // onLayerChange(battle, arm): re-armed one tick after a layer change (coalesced)
    { let (a3, pending) = (arm.clone(), Rc::new(Cell::new(false)));
      b.on("bondLayersChanged", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
        if pending.get() { return; }
        pending.set(true);
        let (p2, a4) = (pending.clone(), a3.clone());
        bt.after(0.0, Rc::new(move |b2: &mut Battle, _s| { p2.set(false); a4(b2); }), Owner::None, false);
      }), -100.0, Owner::None, false); }
    b.on("tick", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let dt = c.dt;
        if !(dt > 0.0) { return; }
        for &(rate, lock) in armed.borrow().iter() {
            let lock = match lock { Some(l) if rate > 0.0 => l, _ => continue };
            for &e in &bt.enemies {
                if !bt.units[e].alive { continue; }
                if let Some(bf) = bt.units[e].find_buff(lock) { let mut x = bf.borrow_mut(); if x.time_left.is_finite() { x.time_left -= dt * rate; } }
            }
        }
    }), 0.0, Owner::None, false);
}
