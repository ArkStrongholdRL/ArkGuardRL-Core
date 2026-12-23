//! C3 规程 command effects (bandCommandEffects.js / bandCommands.js).
//!
//! This module is deliberately additive: callers dispatch here after the normal command payment and
//! merge battle_input_overrides into the battle input. Only public game/data APIs are used.

use crate::band::{params_of, CommandTarget};
use crate::game::{in_field, Dir, Game, Kind, Loc, Piece};
use crate::jsv;
use serde_json::{json, Map, Value};

fn buffs_with_key<'a>(skill: &'a Value, key: &str) -> Vec<&'a Value> {
    skill.get("buffs").and_then(Value::as_array).map(|a| a.iter().filter(|b| b.get("key").and_then(Value::as_str) == Some(key)).collect()).unwrap_or_default()
}

fn buffs_with_key_iter(skill: &Value) -> impl Iterator<Item = &Value> {
    skill.get("buffs").and_then(Value::as_array).into_iter().flatten()
}

fn text<'a>(p: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn number(p: &Map<String, Value>, key: &str) -> f64 {
    jsv::to_number(p.get(key))
}

fn active_marks(g: &Game) -> Vec<Value> {
    g.command_marks.iter().filter(|m| jsv::truthy(m.get("persistent")) || m.get("round").and_then(Value::as_i64) == Some(g.round)).cloned().collect()
}

fn add_mark(g: &mut Game, mut mark: Map<String, Value>) {
    mark.insert("id".into(), json!(g.next_uid()));
    mark.insert("round".into(), json!(g.round));
    g.command_marks.push(Value::Object(mark));
}

fn mark_tag(p: &Map<String, Value>) -> Option<String> {
    text(p, "tag").map(str::to_string)
}

pub(crate) fn valid_chess_target(g: &Game, skill: &Value, uid: u32) -> bool {
    if skill.get("targetType").and_then(Value::as_str) != Some("COMMON_CHESS") { return false; }
    let Some(piece) = g.piece(uid) else { return false; };
    if piece.kind != Kind::Chess { return false; }
    if skill.get("buffs").and_then(Value::as_array).map(|bs| bs.iter().any(|b| {
        b.get("key").and_then(Value::as_str) == Some("skill_mark_char_inst_tag")
            && params_of(b).get("cond").and_then(Value::as_str) == Some("gold")
    })).unwrap_or(false) {
        if g.d.ch(piece.id).is_golden || g.d.golden_chess(piece.id).is_none() { return false; }
    }
    if let Some(b) = skill.get("buffs").and_then(Value::as_array).and_then(|bs| bs.iter().find(|b| matches!(b.get("key").and_then(Value::as_str), Some("skill_trigger_garr_event" | "skill_garr_event_extra_exec")))) {
        let event = params_of(b);
        let Some(want) = text(&event, "event") else { return false; };
        return g.d.ch(piece.id).garrisons.iter().filter_map(|id| g.d.garrison(id)).any(|garrison| garrison.raw.get("eventType").and_then(Value::as_str) == Some(want));
    }
    true
}

pub(crate) fn valid_shop_target(g: &Game, skill: &Value, slot: usize) -> bool {
    if skill.get("targetType").and_then(Value::as_str) != Some("SHOP_SLOT") { return false; }
    let Some(Some(s)) = g.shop.slots.get(slot) else { return false; };
    if s.sold { return false; }
    if skill.get("targetFilterType").and_then(Value::as_str) == Some("EQUIP") && s.kind != Kind::Item { return false; }
    if skill.get("targetFilterType").and_then(Value::as_str) != Some("EQUIP") && s.kind != Kind::Chess { return false; }
    if buffs_with_key(skill, "skill_mark_shop_equip_tag").is_empty() { return true; }
    let item = g.d.it(s.id);
    item.raw.get("itemType").and_then(Value::as_str) == Some("EQUIP")
        && !item.raw.get("desc").and_then(Value::as_str).map(|d| d.contains("装备时销毁")).unwrap_or(false)
}

fn stage_tile<'a>(g: &'a Game, row: i32, col: i32) -> Option<&'a Value> {
    let stage = g.stage_id.as_deref().and_then(|id| g.d.rec("stages", id))?;
    let (sr, sc) = crate::board::field_tile(g.deploy_field_of(), row, col);
    let line = stage.get("rows")?.as_array()?.get(usize::try_from(sr).ok()?)?.as_str()?;
    let glyph = line.encode_utf16().nth(usize::try_from(sc).ok()?).map(|u| String::from_utf16_lossy(&[u]))?;
    stage.get("tiles")?.as_object()?.get(glyph.as_str())
}

fn passable(tile: &Value) -> bool {
    match tile.get("passable") {
        Some(Value::Bool(v)) => *v,
        Some(v) => v.as_str().map(|s| s.eq_ignore_ascii_case("ALL")).unwrap_or(false),
        None => false,
    }
}

pub(crate) fn valid_tile_target(g: &Game, skill: &Value, row: i64, col: i64) -> bool {
    if skill.get("targetType").and_then(Value::as_str) != Some("MAP_TILE") { return false; }
    let (Ok(row), Ok(col)) = (i32::try_from(row), i32::try_from(col)) else { return false; };
    if !in_field(row, col) { return false; }
    let Some(tile) = stage_tile(g, row, col) else { return false; };
    if !passable(tile) { return false; }
    let filter = skill.get("targetFilterType").and_then(Value::as_str);
    if filter == Some("PASSABLE") && matches!(tile.get("tileKey").and_then(Value::as_str), Some("tile_start" | "tile_end")) { return false; }
    if filter == Some("PASSABLE_AND_BUILDABLE") {
        let map = crate::board::build_deploy_map(g.d, g.stage_id.as_deref(), g.deploy_field_of());
        if !map.iter().any(|&(k, _)| k == (row, col)) || g.board.has((row, col)) { return false; }
    }
    !active_marks(g).iter().any(|m| m.get("row").and_then(Value::as_i64) == Some(row as i64) && m.get("col").and_then(Value::as_i64) == Some(col as i64))
}

/// Apply one C3 command effect. None means the key belongs to another module; Some(false)
/// means this module owns the key but the supplied target is invalid.
pub fn command_effect(g: &mut Game, skill: &Value, target: &CommandTarget) -> Option<bool> {
    for buff in buffs_with_key_iter(skill) {
        let key = buff.get("key").and_then(Value::as_str).unwrap_or("");
        if !matches!(key, "skill_mark_char_inst_tag" | "skill_mark_pos_grow_use_cnt" | "skill_add_pos_effect_enemy" | "skill_mark_shop_equip_tag" | "skill_garr_event_extra_exec") { continue; }
        let p = params_of(buff);
        match key {
            "skill_mark_char_inst_tag" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false); };
                if !valid_chess_target(g, skill, uid) { return Some(false); }
                let Some(tag) = mark_tag(&p) else { return Some(false); };
                add_mark(g, json!({ "uid": uid, "tag": tag }).as_object().unwrap().clone());
                return Some(true);
            }
            "skill_mark_pos_grow_use_cnt" | "skill_add_pos_effect_enemy" => {
                let CommandTarget::Tile(row, col) = *target else { return Some(false); };
                if !valid_tile_target(g, skill, row, col) { return Some(false); };
                let mut mark = json!({ "row": row, "col": col }).as_object().unwrap().clone();
                if key == "skill_add_pos_effect_enemy" {
                    let Some(enemy_id) = text(&p, "enemy_id") else { return Some(false); };
                    mark.insert("enemyId".into(), json!(enemy_id));
                    mark.insert("coin".into(), p.get("coin").cloned().unwrap_or(Value::Null));
                    mark.insert("persistent".into(), json!(true));
                } else {
                    let Some(tag) = mark_tag(&p) else { return Some(false); };
                    mark.insert("tag".into(), json!(tag));
                }
                add_mark(g, mark);
                return Some(true);
            }
            "skill_mark_shop_equip_tag" => {
                let CommandTarget::Shop(slot) = *target else { return Some(false); };
                if !valid_shop_target(g, skill, slot) { return Some(false); };
                let Some(tag) = mark_tag(&p) else { return Some(false); };
                let item_id = g.d.it(g.shop.slots[slot].as_ref().unwrap().id).id.clone();
                g.shop.slots[slot] = None;
                add_mark(g, json!({ "tag": tag, "itemId": item_id }).as_object().unwrap().clone());
                return Some(true);
            }
            "skill_garr_event_extra_exec" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false); };
                if !valid_chess_target(g, skill, uid) { return Some(false); };
                let Some(event) = text(&p, "event") else { return Some(false); };
                let count = number(&p, "count");
                add_mark(g, json!({ "uid": uid, "event": event, "count": count }).as_object().unwrap().clone());
                return Some(true);
            }
            _ => unreachable!(),
        }
    }
    None
}

/// bandCommands.js isUnlocked, kept local so no private method has to be exposed.
fn unlocked(g: &Game, skill: &Value) -> bool {
    let p = skill.get("unlockParam").and_then(Value::as_array);
    let a = p.and_then(|v| v.first());
    let b = p.and_then(|v| v.get(1));
    match skill.get("unlockType").and_then(Value::as_str) {
        Some("band_skill_load_by_round") => g.round as f64 >= jsv::to_number(a),
        Some("band_skill_load_by_shop_lv") => g.shop.level as f64 >= jsv::to_number(a),
        Some("band_skill_load_by_coin_cost") => g.stats.gold >= jsv::to_number(a),
        Some("band_skill_load_by_bond_act_count") => {
            let count = a.and_then(Value::as_str).and_then(|id| g.d.bid(id)).and_then(|bi| g.bonds[bi as usize]).map(|s| s.count as f64).unwrap_or(0.0);
            count >= jsv::to_number(b)
        }
        _ => false,
    }
}

/// bandCommands.js poolRow / openSkillChangeDraft.
fn open_draft(g: &mut Game, choice_id: &str) -> bool {
    if !matches!(choice_id, "skill_change_1" | "skill_change_2") { return false; }
    g.sync_command();
    let Some(command) = g.command.as_ref() else { return false; };
    let current = command.current_effect_id.clone().unwrap_or_default();
    let bands: Vec<Value> = g.d.file("bands").and_then(Value::as_object).map(|o| jsv::js_entries(o).into_iter().map(|(_, v)| v.clone()).collect()).unwrap_or_default();
    let all_rows: Vec<Value> = bands.iter().flat_map(|b| b.get("skills").and_then(Value::as_array).cloned().unwrap_or_default()).collect();
    let eid = |r: &Value| r.get("effectId").and_then(Value::as_str).unwrap_or("").to_string();
    let mut pool = vec![];
    for band in &bands {
        let rows: Vec<Value> = band.get("skills").and_then(Value::as_array).cloned().unwrap_or_default();
        if rows.is_empty() || rows.iter().any(|r| eid(r) == current) { continue; }
        let mut cur = rows[0].clone();
        let mut seen = vec![];
        for _ in 0..74 {
            if !cur.get("next").and_then(Value::as_str).is_some() { break; }
            if seen.contains(&eid(&cur)) { break; }
            seen.push(eid(&cur));
            if !unlocked(g, &cur) { break; }
            let next = cur.get("next").and_then(Value::as_str).unwrap_or("");
            let Some(next) = rows.iter().find(|r| eid(r) == next).or_else(|| all_rows.iter().find(|r| eid(r) == next)) else { break; };
            if seen.contains(&eid(next)) { break; }
            cur = next.clone();
        }
        if !matches!(cur.get("type").and_then(Value::as_str), Some("ACTIVE" | "PASSIVE")) { continue; }
        if cur.get("buffs").and_then(Value::as_array).map(|bs| bs.iter().any(|b| matches!(b.get("key").and_then(Value::as_str), Some("auto_chess_effect_replace" | "gain_band_skill_from_pool_in_prep")))).unwrap_or(false) { continue; }
        pool.push(eid(&cur));
    }
    g.rng_meta.shuffle(&mut pool);
    pool.truncate(if choice_id == "skill_change_1" { 3 } else { 2 });
    if pool.is_empty() { return false; }
    let id = format!("command.{}", g.next_uid());
    g.command_drafts.push(json!({ "id": id, "choiceId": choice_id, "cards": pool }));
    true
}

/// C3 preparation hooks. Returns whether the hook had a C3 effect.
pub fn passive_hook(g: &mut Game, hook: &str) -> bool {
    match hook {
        "onPrepStart" => {
            let choices: Vec<String> = g.band_id.as_deref().and_then(|id| g.d.rec("bands", id)).map(|band| {
                band.get("buffs").and_then(Value::as_array).into_iter().flatten()
                    .filter(|b| b.get("key").and_then(Value::as_str) == Some("gain_band_skill_from_pool_in_prep"))
                    .filter_map(|b| text(&params_of(b), "choice_event").map(str::to_string)).collect()
            }).unwrap_or_default();
            let mut changed = false;
            for choice in choices { changed |= open_draft(g, &choice); }
            changed
        }
        "onPrepEnd" => {
            let Some(skill) = g.command_skill_row() else { return false; };
            let mut changed = false;
            for p in buffs_with_key(&skill, "skill_cost_round_grow_reset_on_use") {
                let p = params_of(p);
                if let Some(command) = g.command.as_mut() {
                    if let Some(effect) = command.current_effect_id.clone() {
                        if let Some(state) = command.records.iter_mut().find(|r| r.effect_id == effect) {
                            state.current_cost = (state.current_cost - number(&p, "delta")).max(0.0);
                            changed = true;
                        }
                    }
                }
            }
            let marks = active_marks(g);
            for mark in marks {
                if jsv::truthy(mark.get("prepApplied")) { continue; }
                if let Some(event) = mark.get("event").and_then(Value::as_str) {
                    if let Some(uid) = mark.get("uid").and_then(Value::as_u64).and_then(|u| u32::try_from(u).ok()) {
                        let count = jsv::to_number(mark.get("count"));
                        let count = if count.is_finite() { count.trunc().max(0.0) as usize } else { 0 };
                        for _ in 0..count { g.trigger_garrisons(uid, event, None); }
                    }
                }
                if let Some(id) = mark.get("id") {
                    if let Some(live) = g.command_marks.iter_mut().find(|m| m.get("id") == Some(id)) {
                        if live.is_object() { live.as_object_mut().unwrap().insert("prepApplied".into(), json!(true)); }
                    }
                }
                changed = true;
            }
            changed
        }
        _ => false,
    }
}

fn bond_overrides(g: &Game) -> Map<String, Value> {
    let mut out = Map::new();
    let mut apply = |record: Option<&Value>| {
        for b in record.and_then(|r| r.get("buffs")).and_then(Value::as_array).into_iter().flatten() {
            if b.get("key").and_then(Value::as_str) == Some("auto_chess_effect_replace") {
                for (k, v) in params_of(b) { out.insert(k, v); }
            }
        }
    };
    apply(g.band_id.as_deref().and_then(|id| g.d.rec("bands", id)));
    apply(g.command_skill_row().as_ref());
    out
}

fn loadout_fields(g: &Game, piece: &Piece, out: &mut Map<String, Value>) {
    if let (Some(pick), Some(state)) = (g.diy_pick_of(piece.id), g.diy.as_ref()) {
        let cand = state.cand(&pick);
        out.insert("diy".into(), json!({ "charId": cand.char_id, "skillIndex": cand.skill_index, "uniEquipId": cand.uni_equip_id }));
        // teach.rs loadout_fields also sends the pick's potential / 练度: simdata's diy defs are keyed
        // by p<potential>, and getDiy falls back to 6 when the field is missing.
        let form = &cand.forms[pick.si][if piece.id == pick.golden { 1 } else { 0 }];
        if let Some((pt, cu)) = form.cult {
            out.insert("potential".into(), json!(crate::teach::econ_potential().unwrap_or(pt)));
            out.insert("cultivate".into(), json!(crate::teach::cultivate_for(g.d, &cand.char_id, cu)));
        }
        return;
    }
    let base = g.d.base_chess(piece.id);
    let rec = g.d.ch(piece.id);
    // simdata keys (and "loadouts") carry a module only for the golden form (_b): a named module, or
    // the placeholder "none" when the golden record has none. A normal piece must send None.
    let golden = rec.is_golden;
    let record_module = || rec.raw.get("module").and_then(|m| m.get("uniEquipId").or_else(|| m.get("id"))).and_then(Value::as_str).filter(|s| !s.is_empty()).map(|s| s.to_string());
    let (skill, module) = if let Some((_, s, m)) = g.loadout.iter().find(|(c, _, _)| *c == base) {
        let module = if golden { Some(m.clone().unwrap_or_else(|| record_module().unwrap_or_else(|| "none".to_string()))) } else { None };
        (*s, module)
    } else {
        let skill = rec.raw.get("skill").and_then(|s| s.get("index")).and_then(Value::as_i64).unwrap_or(0);
        let module = if golden { Some(record_module().unwrap_or_else(|| "none".to_string())) } else { None };
        (skill, module)
    };
    out.insert("skillIndex".into(), json!(skill));
    out.insert("moduleId".into(), json!(module));
}

fn reserves(g: &Game, marks: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    let deploy = crate::board::build_deploy_map(g.d, g.stage_id.as_deref(), g.deploy_field_of());
    for mark in marks {
        let Some(tag) = mark.get("tag").and_then(Value::as_str) else { continue; };
        let Some(effect) = g.d.rec("effects", tag) else { continue; };
        let wants_reserve = effect.get("buffs").and_then(Value::as_array).map(|bs| bs.iter().any(|b| params_of(b).get("key").and_then(Value::as_str) == Some("act3autochess_band22_buff"))).unwrap_or(false);
        if !wants_reserve { continue; }
        let Some(uid) = mark.get("uid").and_then(Value::as_u64).and_then(|u| u32::try_from(u).ok()) else { continue; };
        let Some(Loc::Board(key)) = g.find(uid) else { continue; };
        let target = g.board.get(key).unwrap();
        let Some(piece) = g.hand.iter().rev().flatten().find(|p| {
            if p.kind != Kind::Chess { return false; }
            let class = g.d.econ().chess_place_class(p.id);
            crate::player::can_place(&deploy, class, key.0, key.1)
        }) else { continue; };
        let mut unit = Map::new();
        unit.insert("uid".into(), json!(piece.uid));
        unit.insert("kind".into(), json!("chess"));
        unit.insert("chessId".into(), json!(g.d.ch(piece.id).id));
        unit.insert("row".into(), json!(key.0));
        unit.insert("col".into(), json!(key.1));
        unit.insert("dir".into(), json!(target.dir.unwrap_or(Dir::Right).as_str()));
        unit.insert("items".into(), json!(piece.items.iter().map(|i| g.d.it(i.id).id.clone()).collect::<Vec<_>>()));
        loadout_fields(g, piece, &mut unit);
        unit.insert("commandReserveFor".into(), json!(uid));
        out.push(Value::Object(unit));
    }
    out
}

/// Fields to merge into a battle input. No owned piece or battle unit is mutated.
pub fn battle_input_overrides(g: &Game) -> Value {
    let marks = active_marks(g);
    let reserve_units = reserves(g, &marks);
    let mut out = Map::new();
    if let Some(effect) = g.command.as_ref().and_then(|c| c.current_effect_id.as_ref()) {
        out.insert("commandEffectId".into(), json!(effect));
    }
    out.insert("commandMarks".into(), json!(marks));
    out.insert("commandReserves".into(), json!(reserve_units));
    out.insert("bondEffectOverrides".into(), Value::Object(bond_overrides(g)));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c3_params_merge_bbstr_last() {
        let b = json!({ "bb": { "tag": "old", "count": 1 }, "bbStr": { "tag": "new" } });
        let p = params_of(&b);
        assert_eq!(p["tag"], "new");
        assert_eq!(p["count"], 1);
    }

    #[test]
    fn c3_tile_passable_accepts_all() {
        assert!(passable(&json!({ "passable": "ALL" })));
        assert!(passable(&json!({ "passable": true })));
        assert!(!passable(&json!({ "passable": "FLY" })));
    }
}
