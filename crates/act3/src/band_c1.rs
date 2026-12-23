//! Table-driven C1 preparation effects for 规程 commands and band passives.
//! Uses only the existing public Game API. Discounts and prep-end cost changes
//! live in counters / command records so callers can invoke passive_hook from
//! the normal Game::dispatch path.

use crate::band::{params_of, CommandTarget};
use crate::ev::{Ev, Hook};
use crate::game::{Game, Kind, Slot};
use serde_json::{json, Value};

fn num(p: &serde_json::Map<String, Value>, key: &str, default: f64) -> f64 {
    p.get(key).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(default)
}
fn int(p: &serde_json::Map<String, Value>, key: &str, default: i64) -> i64 {
    num(p, key, default as f64).trunc() as i64
}
fn bond(g: &Game, p: &serde_json::Map<String, Value>) -> Option<u8> {
    p.get("bond").and_then(Value::as_str).and_then(|id| g.d.bid(id))
}
fn buffs<'a>(row: &'a Value, key: &str) -> Vec<(&'a Value, serde_json::Map<String, Value>)> {
    row.get("buffs").and_then(Value::as_array).into_iter().flatten()
        .filter(|b| b.get("key").and_then(Value::as_str) == Some(key))
        .map(|b| (b, params_of(b))).collect()
}
fn chess_slots(g: &Game) -> Vec<usize> {
    g.shop.slots.iter().enumerate().filter_map(|(i, s)| match s {
        Some(s) if s.kind == Kind::Chess && !s.sold => Some(i), _ => None
    }).collect()
}
fn shop_slot(g: &Game, i: usize, id: u16) -> Option<Slot> {
    let old = g.shop.slots.get(i)?.as_ref()?;
    Some(Slot { kind: Kind::Chess, id, base_price: g.d.chess_price(id), frozen: old.frozen, sold: false })
}

/// PlayerState.transformChess: return the carrier and its equipment, then gain
/// the replacement through the ordinary acquisition path (including merges).
fn transform_chess(g: &mut Game, uid: u32, id: u16) -> Option<u32> {
    let loc = g.find(uid)?;
    if g.at(loc).kind != Kind::Chess || g.chess_excluded(id) { return None; }
    let mut carrier = g.detach(loc);
    g.remove_tokens_of(carrier.uid);
    let items = std::mem::take(&mut carrier.items);
    g.return_copies(&mut carrier);
    for item in items { g.stow(item, true, None); }
    g.check_item_merges(false);
    let gained = g.acquire_chess(id, "transform", true, false);
    g.recompute();
    gained
}
fn command_record_mut<'a>(g: &'a mut Game, skill: &Value) -> Option<&'a mut crate::game::CommandRecord> {
    let effect = skill.get("effectId").and_then(Value::as_str)?;
    let cmd = g.command.as_mut()?;
    let i = cmd.records.iter().position(|r| r.effect_id == effect)?;
    Some(&mut cmd.records[i])
}

/// Apply the first actionable buff in a command skill.
/// None means no C1 handler recognized the skill; Some(false) means a recognized
/// effect could not produce a result. Cost keys are recognized but do not mutate
/// cost here: Game::use_command already owns that state-machine transition.
pub fn command_effect(g: &mut Game, skill: &Value, target: &CommandTarget) -> Option<bool> {
    let rows = skill.get("buffs").and_then(Value::as_array)?;
    for b in rows {
        let key = b.get("key").and_then(Value::as_str).unwrap_or("");
        if !matches!(key,
            "skill_next_equip_buy_discount" | "skill_transform_char_same_tier" |
            "skill_copy_char_with_equip" | "skill_act_bond_grow_garr_cnt" |
            "skill_upgrade_char" | "skill_gain_gold_cd_by_gold" |
            "skill_trigger_garr_event" | "skill_transform_char_up_tier" |
            "skill_take_shop_char" | "skill_gain_all_shop_char" |
            "skill_sell_char_bond_layer" | "skill_refresh_shop_high_tier" |
            "skill_refresh_shop_board_char" | "skill_change_shop_equip" |
            "skill_cost_round_grow_reset_on_use" | "skill_remove_gain_bond_char" |
            "skill_gain_bond_char" | "skill_cost_grow_per_use" |
            "skill_cost_reduce_on_buy_bond") { continue; }
        let p = params_of(b);
        return Some(match key {
            "skill_cost_round_grow_reset_on_use" | "skill_cost_grow_per_use" |
            "skill_cost_reduce_on_buy_bond" => true,
            "skill_next_equip_buy_discount" => {
                let times = num(&p, "times", 0.0).trunc();
                if times <= 0.0 { false } else {
                    let k = "c1:command_discounts";
                    let mut ds = g.counters.remove(k).and_then(|v| v.as_array().cloned()).unwrap_or_default();
                    ds.push(json!({"remaining": times, "amount": num(&p, "count", 0.0)}));
                    g.counters.insert(k.to_string(), Value::Array(ds));
                    true
                }
            }
            "skill_transform_char_same_tier" => {
                let CommandTarget::Shop(i) = *target else { return Some(false) };
                let Some(slot) = g.shop.slots.get(i).and_then(|s| s.as_ref()).filter(|s| s.kind == Kind::Chess && !s.sold).cloned() else { return Some(false) };
                let tier = g.d.chess_tier(slot.id);
                match g.roll_chess(6, Some(tier), None, None, false, &[]) {
                    Some(id) => { let slot = shop_slot(g, i, id); g.shop.slots[i] = slot; true }
                    None => false,
                }
            }
            "skill_copy_char_with_equip" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false) };
                let Some(piece) = g.piece(uid).filter(|p| p.kind == Kind::Chess).cloned() else { return Some(false) };
                let Some(copy) = g.acquire_chess(piece.id, "command", true, false) else { return Some(false) };
                for item in piece.items {
                    let Some(iuid) = g.acquire_item(item.id, "command", false, true, true, true) else { continue };
                    // equipDirect bypasses manual row/phase checks; attach is
                    // the public primitive used by Game::equip itself.
                    if let Some(loc) = g.find(iuid) { let item = g.detach(loc); g.attach(copy, item); }
                }
                g.recompute(); true
            }
            "skill_act_bond_grow_garr_cnt" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false) };
                let Some(piece) = g.piece(uid).filter(|p| p.kind == Kind::Chess).cloned() else { return Some(false) };
                let active: Vec<u8> = crate::bonds::piece_bonds(g.d, &piece).into_iter().filter(|b| g.bond_active(*b)).collect();
                if active.is_empty() { false } else {
                    for b in active { g.add_layers(b, num(&p, "initial_count", 0.0), true, "command"); }
                    true
                }
            }
            "skill_upgrade_char" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false) };
                g.promote(uid)
            }
            "skill_gain_gold_cd_by_gold" => {
                let lo = num(&p, "mingold", 0.0);
                let hi = num(&p, "maxgold", lo).max(lo);
                let gold = lo + g.rng_meta.int(hi - lo + 1.0);
                let ready_round = g.round + gold.trunc() as i64;
                if let Some(st) = command_record_mut(g, skill) { st.ready_round = ready_round; }
                g.add_funds(gold); true
            }
            "skill_trigger_garr_event" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false) };
                let event = p.get("event").and_then(Value::as_str).unwrap_or("");
                if event.is_empty() || g.piece(uid).is_none() { false } else { g.trigger_garrisons(uid, event, None); true }
            }
            "skill_transform_char_up_tier" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false) };
                let Some(piece) = g.piece(uid).filter(|p| p.kind == Kind::Chess) else { return Some(false) };
                let tier = (g.d.chess_tier(piece.id) + 1).min(6);
                match g.roll_chess(6, Some(tier), None, None, false, &[]) {
                    Some(id) => transform_chess(g, uid, id).is_some(), None => false,
                }
            }
            "skill_take_shop_char" | "skill_gain_all_shop_char" => {
                let mut slots = chess_slots(g);
                if key == "skill_take_shop_char" {
                    g.rng_meta.shuffle(&mut slots);
                    slots.truncate(num(&p, "count", 0.0).max(0.0) as usize);
                }
                if slots.is_empty() { false } else {
                    let mut ok = false;
                    for i in slots {
                        let id = g.shop.slots[i].as_ref().unwrap().id;
                        g.shop.slots[i] = None;
                        if g.acquire_chess(id, "command", true, false).is_some() { ok = true; }
                    }
                    ok
                }
            }
            "skill_sell_char_bond_layer" => {
                let CommandTarget::Chess(uid) = *target else { return Some(false) };
                let Some(piece) = g.piece(uid).filter(|p| p.kind == Kind::Chess) else { return Some(false) };
                let tier = g.d.chess_tier(piece.id) as f64;
                let active: Vec<u8> = g.bonds.iter().enumerate().filter_map(|(i, s)| s.filter(|s| s.active).map(|_| i as u8)).collect();
                if g.sell(uid).is_err() { false } else {
                    for b in active { g.add_layers(b, tier, false, "command"); }
                    true
                }
            }
            "skill_refresh_shop_high_tier" | "skill_refresh_shop_board_char" => {
                let board_ids: Vec<u16> = g.board.v.iter().filter(|(_, p)| p.kind == Kind::Chess).map(|(_, p)| g.d.base_chess(p.id)).collect();
                let filter = |c: u16| board_ids.contains(&g.d.base_chess(c));
                let count = if key == "skill_refresh_shop_high_tier" {
                    let tier = (g.shop.level + int(&p, "lv_up", 0)).min(6);
                    let n = int(&p, "count", g.d.shop_slots(g.shop.level).0).max(0) as usize;
                    let mut ids = Vec::with_capacity(n);
                    for _ in 0..n {
                        let Some(id) = g.roll_chess(6, Some(tier), None, None, false, &[]) else { return Some(false) };
                        ids.push(id);
                    }
                    ids
                } else {
                    let n = int(&p, "count", g.d.shop_slots(g.shop.level).0).max(0) as usize;
                    let mut ids = Vec::with_capacity(n);
                    for _ in 0..n {
                        if let Some(id) = g.roll_chess(g.shop.level, None, None, Some(&filter), false, &[]) { ids.push(id); }
                    }
                    ids
                };
                // Command refresh is not manual and must not consume bond-refresh.
                let pending = std::mem::take(&mut g.shop.bond_refresh);
                g.roll_shop(false);
                g.shop.bond_refresh = pending;
                let slots = chess_slots(g);
                for (i, id) in slots.into_iter().zip(count) { let slot = shop_slot(g, i, id); g.shop.slots[i] = slot; }
                true
            }
            "skill_change_shop_equip" => {
                let i = g.shop.layout.map(|l| l.0).unwrap_or_else(|| g.d.shop_slots(g.shop.level).0 as usize);
                let old = g.shop.slots.get(i).and_then(|s| s.as_ref()).map(|s| s.id);
                let exclude: Vec<u16> = old.into_iter().collect();
                match g.roll_item_id(None, None, g.shop.level, g.shop.level, &exclude) {
                    Some(id) => {
                        let Some(slot) = g.shop.slots.get_mut(i) else { return Some(false) };
                        *slot = Some(Slot { kind: Kind::Item, id, base_price: g.d.item_price(id), frozen: g.shop.frozen, sold: false });
                        true
                    }
                    None => false,
                }
            }
            "skill_remove_gain_bond_char" => {
                let Some(bi) = bond(g, &p) else { return Some(false) };
                let in_shop = p.get("in_shop").map(|v| crate::jsv::truthy(Some(v))).unwrap_or(false);
                let (max_tier, shop_i, uid) = if in_shop {
                    let CommandTarget::Shop(i) = *target else { return Some(false) };
                    let Some(slot) = g.shop.slots.get(i).and_then(|s| s.as_ref()).filter(|s| s.kind == Kind::Chess && !s.sold).cloned() else { return Some(false) };
                    (g.d.chess_tier(slot.id), Some(i), 0)
                } else {
                    let CommandTarget::Chess(uid) = *target else { return Some(false) };
                    let Some(piece) = g.piece(uid).filter(|p| p.kind == Kind::Chess) else { return Some(false) };
                    (g.d.chess_tier(piece.id), None, uid)
                };
                match g.roll_chess(max_tier, None, Some(bi), None, false, &[]) {
                    Some(id) if shop_i.is_some() => { let i = shop_i.unwrap(); let slot = shop_slot(g, i, id); g.shop.slots[i] = slot; true }
                    Some(id) => transform_chess(g, uid, id).is_some(), None => false,
                }
            }
            "skill_gain_bond_char" => {
                let Some(bi) = bond(g, &p) else { return Some(false) };
                let count = int(&p, "count", 0).max(0) as usize;
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    if let Some(id) = g.roll_chess(g.shop.level, None, Some(bi), None, false, &[]) { ids.push(id); }
                }
                if ids.is_empty() { false } else {
                    for id in ids { g.acquire_chess(id, "command", true, false); }
                    true
                }
            }
            _ => false,
        });
    }
    None
}

fn band_buffs(g: &Game) -> Vec<Value> {
    let Some(id) = g.band_id.as_deref() else { return vec![] };
    let Some(band) = g.d.rec("bands", id) else { return vec![] };
    band.get("buffs").and_then(Value::as_array).cloned().unwrap_or_default()
}
fn roll_bond(g: &mut Game, bi: u8, any_tier: bool) -> Option<u16> {
    g.roll_chess(g.shop.level.max(1), None, Some(bi), None, false, &[])
        .or_else(|| if any_tier { g.roll_chess(6, None, Some(bi), None, false, &[]) } else { None })
}
fn round_counter(g: &mut Game, key: &str) -> f64 {
    let rk = format!("{key}:r");
    if g.counter(&rk) != g.round as f64 { g.set_counter(&rk, g.round as f64); g.set_counter(key, 0.0); }
    g.counter(key)
}
fn bump_round(g: &mut Game, key: &str, n: f64) -> f64 {
    round_counter(g, key);
    g.inc_counter(key, n)
}

/// Run C1 command/band passive effects. False means neither source has a
/// handler for this hook. Call this after the existing band handler in dispatch.
pub fn passive_hook(g: &mut Game, hook: Hook, ev: &mut Ev) -> bool {
    let mut handled = false;
    let skill = g.command_skill_row();
    if let Some(skill) = skill {
        match hook {
            Hook::PrepStart => {
                for (_, p) in buffs(&skill, "prep_start_random_equip_in_round") {
                    if g.round == int(&p, "round", -1) {
                        handled = true;
                        if let Some(id) = g.roll_item_id(None, Some(g.shop.level), g.shop.level, g.shop.level, &[]) {
                            g.grant_item(id, true, "command");
                        }
                    }
                }
            }
            Hook::PrepEnd => {
                for (_, p) in buffs(&skill, "skill_cost_round_grow_reset_on_use") {
                    let delta = num(&p, "delta", 0.0);
                    let effect = skill.get("effectId").and_then(Value::as_str);
                    if let Some(st) = g.command.as_mut().and_then(|c| {
                        let eff = effect?;
                        c.records.iter_mut().find(|r| r.effect_id == eff)
                    }) { st.current_cost = (st.current_cost - delta).max(0.0); }
                    handled = true;
                }
            }
            Hook::Price if ev.kind == Some("item") => {
                let k = "c1:command_discounts";
                let discount: f64 = g.counters.get(k).and_then(Value::as_array).into_iter().flatten()
                    .filter(|d| d.get("remaining").and_then(Value::as_f64).unwrap_or(0.0) > 0.0)
                    .map(|d| d.get("amount").and_then(Value::as_f64).unwrap_or(0.0)).sum();
                if discount != 0.0 { ev.price -= discount; handled = true; }
            }
            Hook::Buy if ev.kind == Some("item") => {
                let k = "c1:command_discounts";
                if let Some(ds) = g.counters.get_mut(k).and_then(Value::as_array_mut) {
                    for d in ds {
                        if let Some(left) = d.get("remaining").and_then(Value::as_f64) {
                            if left > 0.0 { d["remaining"] = json!(left - 1.0); handled = true; break; }
                        }
                    }
                }
            }
            Hook::Buy if ev.kind == Some("chess") => {
                for (_, p) in buffs(&skill, "skill_cost_reduce_on_buy_bond") {
                    let Some(bi) = bond(g, &p) else { continue };
                    if ev.slot.as_ref().map(|s| g.d.ch(s.id).bonds.contains(&bi)).unwrap_or(false) {
                        if let Some(st) = command_record_mut(g, &skill) { st.current_cost = (st.current_cost - num(&p, "count", 0.0)).max(0.0); }
                        handled = true;
                    }
                }
            }
            _ => {}
        }
    }
    for b in band_buffs(g) {
        let key = b.get("key").and_then(Value::as_str).unwrap_or("");
        let p = params_of(&b);
        match (hook, key) {
            (Hook::PrepStart, "preparation_start_gain_chess_from_round") => {
                if g.round == int(&p, "round", -1) {
                    handled = true;
                    if let Some(id) = p.get("chess").or_else(|| p.get("chess_id")).and_then(Value::as_str).and_then(|s| g.d.cid(s)) {
                        for _ in 0..int(&p, "count", 1).max(1) { g.grant_chess(id, false, false, "band"); }
                    }
                }
            }
            (Hook::RoundStart, "gain_bond_char_per_round") => {
                let first = int(&p, "round", 1);
                let every = int(&p, "preround", 1).max(1);
                if g.round >= first && (g.round - first) % every == 0 {
                    handled = true;
                    if let Some(bi) = bond(g, &p) {
                        let any = g.d.config.get("version").and_then(|v| v.get("family")).and_then(Value::as_str) != Some("regulation");
                        for _ in 0..int(&p, "count", 1).max(1) {
                            if let Some(id) = roll_bond(g, bi, any) { g.grant_chess(id, false, true, "band"); }
                        }
                    }
                }
            }
            (Hook::Price, "round_buy_bond_char_price") if ev.kind == Some("chess") => {
                let Some(bi) = bond(g, &p) else { continue };
                if ev.slot.as_ref().map(|s| g.d.ch(s.id).bonds.contains(&bi)).unwrap_or(false) {
                    handled = true;
                    if g.counter("c1:sciurus:r") != g.round as f64 { ev.price = ev.price.min(num(&p, "price", 1.0)); }
                }
            }
            (Hook::Buy, "round_buy_bond_char_price") if ev.kind == Some("chess") => {
                if let Some(bi) = bond(g, &p) {
                    if ev.slot.as_ref().map(|s| g.d.ch(s.id).bonds.contains(&bi)).unwrap_or(false) {
                        g.set_counter("c1:sciurus:r", g.round as f64); handled = true;
                    }
                }
            }
            (Hook::Buy, "buy_bond_char_gain_coin") if ev.kind == Some("chess") => {
                let Some(bi) = bond(g, &p) else { continue };
                if ev.slot.as_ref().map(|s| g.d.ch(s.id).bonds.contains(&bi)).unwrap_or(false) {
                    handled = true;
                    let max = num(&p, "max_count", f64::INFINITY);
                    let used = round_counter(g, "c1:mlynar");
                    let add = num(&p, "count", 1.0).max(0.0).min(max - used);
                    if add > 0.0 { g.pending_funds += add.trunc(); bump_round(g, "c1:mlynar", add.trunc()); }
                }
            }
            (Hook::Refresh, "refresh_shop_count_gain_coin_bond_char_chess") => {
                let every = int(&p, "refresh_count", 0);
                if every > 0 {
                    handled = true;
                    let refreshes = if g.d.config.get("version").and_then(|v| v.get("family")).and_then(Value::as_str) == Some("regulation") {
                        g.rc.refreshes as f64
                    } else { g.inc_counter("c1:chiave:refreshes", 1.0) };
                    let max = num(&p, "max_count", f64::INFINITY);
                    if refreshes % every as f64 == 0.0 && round_counter(g, "c1:chiave") < max {
                        if let Some(bi) = bond(g, &p) {
                            if let Some(id) = roll_bond(g, bi, false) {
                                if g.grant_chess(id, false, true, "band").is_some() { bump_round(g, "c1:chiave", 1.0); }
                            }
                        }
                    }
                }
            }
            (Hook::PrepStart, "prep_start_random_equip_in_round") => {
                if g.round == int(&p, "round", -1) {
                    handled = true;
                    if let Some(id) = g.roll_item_id(None, Some(g.shop.level), g.shop.level, g.shop.level, &[]) { g.grant_item(id, true, "band"); }
                }
            }
            _ => {}
        }
    }
    handled
}
