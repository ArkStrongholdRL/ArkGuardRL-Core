//! C2 strategy effects: preparation hooks and the command skills that need them.
//!
//! Each buff row is passed separately. In particular, repeated
//! `preparation_start_gain_chess_from_round` rows are independent grants, not one
//! parameter object. Callers should dispatch the matching hook for passive keys.
use crate::band::{params_of, CommandTarget};
use crate::ev::{Ev, Hook};
use crate::game::{Game, Kind, Piece, Shop, Slot};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

fn number(p: &Map<String, Value>, key: &str, default: f64) -> f64 {
    match p.get(key) {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()).unwrap_or(default),
        Some(Value::String(s)) => { let v = crate::jsv::str_to_number(s); if v.is_finite() { v } else { default } },
        _ => default,
    }
}

fn integer(p: &Map<String, Value>, key: &str, default: i64) -> i64 {
    number(p, key, default as f64).trunc() as i64
}

/// Official `count` loops are bounded; malformed data must not hang a match.
fn count(p: &Map<String, Value>, default: i64) -> i64 {
    integer(p, "count", default).clamp(0, 10_000)
}

fn text<'a>(p: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn chess_slots(shop: &Shop) -> Vec<usize> {
    shop.slots.iter().enumerate().filter_map(|(i, s)| match s {
        Some(s) if s.kind == Kind::Chess && !s.sold => Some(i),
        _ => None,
    }).collect()
}

fn has_bond(p: &Piece, bond: crate::data::BId, d: &crate::data::Data) -> bool {
    crate::bonds::piece_bonds(d, p).contains(&bond)
}

impl<'d> Game<'d> {
    fn c2_set_shop_slot(&mut self, index: usize, id: u16, frozen: bool) -> bool {
        if index >= self.shop.slots.len() || self.chess_excluded(id) { return false; }
        let price = self.d.chess_price(id);
        self.shop.slots[index] = Some(Slot { kind: Kind::Chess, id, base_price: price, frozen, sold: false });
        true
    }

    fn c2_mark(&mut self, mut mark: Map<String, Value>) {
        mark.insert("id".into(), json!(self.uid_seq));
        mark.insert("round".into(), json!(self.round));
        self.uid_seq += 1;
        self.command_marks.push(Value::Object(mark));
    }

    fn c2_round_bump(&mut self, key: &str) -> i64 {
        let next = self.rc.extra.iter().find(|x| x.0 == key).map(|x| x.1).unwrap_or(0.0) + 1.0;
        if let Some(x) = self.rc.extra.iter_mut().find(|x| x.0 == key) { x.1 = next; }
        else { self.rc.extra.push((key.to_string(), next)); }
        next as i64
    }

    /// Apply one active command buff row. `None` means the key is not a C2
    /// command effect (or the row has no valid target); `Some(false)` means the
    /// key is recognized but cannot execute in this match state.
    pub fn command_effect(&mut self, key: &str, buff: &Value, target: CommandTarget) -> Option<bool> {
        let p = params_of(buff);
        match key {
            "skill_refresh_shop_bond_char" => {
                let bond = self.d.bid(text(&p, "bond")?)?;
                let (chess, _) = self.d.shop_slots(self.shop.level);
                let want = integer(&p, "count", chess).max(0);
                let mut ids = Vec::new();
                for _ in 0..want {
                    let Some(id) = self.roll_chess(self.shop.level, None, Some(bond), None, false, &[]) else { break };
                    ids.push(id);
                }
                // This command is not a manual refresh: do not consume a special
                // refresh charge, and keep frozen cards until the explicit rewrite.
                let pending = std::mem::take(&mut self.shop.bond_refresh);
                self.roll_shop(true);
                self.shop.bond_refresh = pending;
                let slots = chess_slots(&self.shop);
                let frozen = self.shop.frozen;
                for (id, slot) in ids.into_iter().zip(slots) { self.c2_set_shop_slot(slot, id, frozen); }
                return Some(true);
            }
            "skill_garr_event_extra_exec" => {
                let CommandTarget::Chess(uid) = target else { return Some(false) };
                let piece = self.piece(uid)?;
                if piece.kind != Kind::Chess { return Some(false); }
                let event = text(&p, "event")?.to_string();
                let count = count(&p, 1);
                let mut mark = Map::new();
                mark.insert("uid".into(), json!(uid));
                mark.insert("event".into(), json!(event));
                mark.insert("count".into(), json!(count));
                self.c2_mark(mark);
                return Some(true);
            }
            "skill_drop_hp_to_low_gain_coin" => {
                // The Rust environment models one seat and has no public list of
                // opponents or their LP. There is no honest solo equivalent.
                return Some(false);
            }
            "skill_layer_limit_grow_round" => {
                let CommandTarget::Chess(uid) = target else { return Some(false) };
                let piece = self.piece(uid)?;
                if piece.kind != Kind::Chess { return Some(false); }
                let mut mark = Map::new();
                mark.insert("uid".into(), json!(uid));
                mark.insert("layerCapBonus".into(), json!(self.round));
                self.c2_mark(mark);
                return Some(true);
            }
            _ => return None,
        }
    }

    /// Apply one passive buff row at its matching hook. Returns whether the key
    /// and hook pair was recognized; an effect with no eligible target is still
    /// a recognized no-op.
    pub fn passive_hook(&mut self, key: &str, buff: &Value, hook: Hook, ev: &mut Ev) -> bool {
        let p = params_of(buff);
        match (key, hook) {
            ("preparation_start_gain_chess_from_round", Hook::PrepStart) => {
                if self.round != integer(&p, "round", -1) { return true; }
                let id = text(&p, "chess").or_else(|| text(&p, "chess_id"));
                let Some(id) = id else { return true };
                for _ in 0..count(&p, 1) {
                    if let Some(item) = self.d.iid(id) { self.grant_item(item, false, "band"); }
                    else if let Some(chess) = self.d.cid(id) { self.grant_chess(chess, false, false, "band"); }
                }
            }
            ("prep_start_gain_chess_from_pool_in_round", Hook::PrepStart) => {
                if self.round != integer(&p, "round", -1) { return true; }
                let Some(pool) = text(&p, "pool") else { return true };
                for _ in 0..count(&p, 1) {
                    let Some((kind, id, golden)) = self.roll_pool(pool) else { continue };
                    match kind {
                        Kind::Item => { self.grant_item(id, true, "band"); }
                        Kind::Chess => { self.grant_chess(id, golden, true, "band"); }
                        Kind::Token => {}
                    }
                }
            }
            ("give_coin_in_round", Hook::Income) => {
                if self.round == integer(&p, "round", -1) {
                    ev.income = number(&p, "coin", 0.0).max(0.0);
                }
            }
            ("coin_carry_over", Hook::Income) => {
                let capital = number(&p, "capital", 0.0);
                if capital > 0.0 && self.funds >= capital {
                    let bonus = number(&p, "max", f64::INFINITY)
                        .min((self.funds / capital).floor() * number(&p, "interest", 0.0));
                    if bonus > 0.0 { ev.income += bonus; }
                }
            }
            ("prep_finish_char_bond_add_layer", Hook::PrepEnd) => {
                let layer = number(&p, "layer", 0.0);
                if layer <= 0.0 { return true; }
                let mut tiers: BTreeMap<i64, Vec<Piece>> = BTreeMap::new();
                for (_, piece) in &self.board.v {
                    if piece.kind == Kind::Chess {
                        tiers.entry(self.d.chess_tier(piece.id)).or_default().push(piece.clone());
                    }
                }
                let require_active = self.d.regulation_layers();
                for pieces in tiers.values_mut() {
                    let Some(i) = self.rng_meta.pick_idx(pieces.len()) else { continue };
                    let bonds = crate::bonds::piece_bonds(self.d, &pieces[i]);
                    for bond in bonds { self.add_layers(bond, layer, require_active, "band"); }
                }
            }
            ("gain_bond_cnt_shop_up_discount", Hook::Gain) => {
                if ev.kind != Some("chess") { return true; }
                let (Some(piece), Some(bond_name)) = (ev.piece.as_ref(), text(&p, "bond")) else { return true };
                let Some(bond) = self.d.bid(bond_name) else { return true };
                if !has_bond(piece, bond, self.d) { return true; }
                let key = format!("command:discount:{}", self.shop.level);
                let gained = self.inc_counter(&key, 1.0);
                if gained == number(&p, "count", 0.0) {
                    self.shop.upgrade_price = (self.shop.upgrade_price - number(&p, "value", 0.0)).max(0.0);
                }
            }
            ("shop_up_bond_refresh_once", Hook::LevelUp) => {
                let Some(bond_name) = text(&p, "bond") else { return true };
                let levels = text(&p, "lvlist").unwrap_or("").split(',').filter_map(|s| s.trim().parse::<i64>().ok()).collect::<Vec<_>>();
                if levels.contains(&ev.level) { self.inc_counter("band:pepe:special", 1.0); }
                // The charge is consumed only by the explicit refresh hook below,
                // never by the automatic shop roll at the next round start.
                let _ = bond_name;
            }
            ("shop_up_bond_refresh_once", Hook::Refresh) => {
                if self.counter("band:pepe:special") <= 0.0 { return true; }
                self.set_counter("band:pepe:special", self.counter("band:pepe:special") - 1.0);
                let Some(bond_name) = text(&p, "bond") else { return true };
                let Some(bond) = self.d.bid(bond_name) else { return true };
                let frozen = self.shop.frozen;
                for slot in chess_slots(&self.shop) {
                    let matches = self.shop.slots[slot].as_ref().map(|s| self.d.ch(s.id).bonds.contains(&bond)).unwrap_or(false);
                    if matches { continue; }
                    let Some(id) = self.roll_chess(self.shop.level, None, Some(bond), None, false, &[]) else { break };
                    self.c2_set_shop_slot(slot, id, frozen);
                }
            }
            ("buy_bond_char_cnt_gain_equip", Hook::Buy) => {
                if ev.kind != Some("chess") { return true; }
                let (Some(piece), Some(bond_name)) = (ev.piece.as_ref(), text(&p, "bond")) else { return true };
                let Some(bond) = self.d.bid(bond_name) else { return true };
                if !has_bond(piece, bond, self.d) { return true; }
                let effect = self.command.as_ref().and_then(|c| c.current_effect_id.clone()).unwrap_or_default();
                let key = format!("command:buy:{effect}");
                let bought = self.inc_counter(&key, 1.0);
                let every = number(&p, "count", 0.0);
                if every > 0.0 && bought % every == 0.0 {
                    for _ in 0..integer(&p, "count2", 0).max(0) {
                        let Some(id) = self.roll_item(self.shop.level) else { continue };
                        self.grant_item(id, true, "command");
                    }
                }
            }
            ("sell_char_swap_shop_char", Hook::Sold) => {
                let Some(piece) = ev.piece.as_ref() else { return true };
                if piece.kind != Kind::Chess || self.d.ch(piece.id).is_golden { return true; }
                if self.rc.extra.iter().any(|x| x.0 == "command:swap" && x.1 > 0.0) { return true; }
                let mut slots = chess_slots(&self.shop);
                let want = integer(&p, "count", 1).max(0) as usize;
                if want == 0 || slots.is_empty() { return true; }
                self.rng_meta.shuffle(&mut slots);
                slots.truncate(want);
                self.c2_round_bump("command:swap");
                ev.gain = 0.0;
                let frozen = self.shop.frozen;
                for slot in slots {
                    let Some(old) = self.shop.slots[slot].as_ref().map(|s| s.id) else { continue };
                    if !self.c2_set_shop_slot(slot, piece.id, frozen) { continue; }
                    self.acquire_chess(old, "command", true, false);
                }
            }
            ("n_round_refresh_cnt_gain_coin", Hook::Refresh) => {
                let every = integer(&p, "round", 0);
                if every > 0 && self.round % every == 0 && self.rc.refreshes <= integer(&p, "refresh_count", 0) {
                    self.add_funds(number(&p, "coin", 0.0));
                }
            }
            ("skill_garr_event_extra_exec", Hook::PrepEnd) => {
                let marks = self.command_marks.iter().filter(|m| {
                    m.get("round").and_then(Value::as_i64) == Some(self.round)
                        && !crate::jsv::truthy(m.get("prepApplied"))
                        && m.get("event").is_some()
                }).cloned().collect::<Vec<_>>();
                for mark in marks {
                    for _ in 0..mark.get("count").and_then(Value::as_i64).unwrap_or(0).max(0) {
                        if let (Some(uid), Some(event)) = (mark.get("uid").and_then(Value::as_u64), mark.get("event").and_then(Value::as_str)) {
                            self.trigger_garrisons(uid as u32, event, None);
                        }
                    }
                    if let Some(heal_player) = mark.get("healPlayerId") {
                        // Solo matches have no other player to heal; the mark is
                        // nevertheless consumed exactly once at prep end.
                        let _ = heal_player;
                    }
                    if let Some(index) = self.command_marks.iter().position(|m| m.get("id") == mark.get("id")) {
                        if let Some(m) = self.command_marks[index].as_object_mut() { m.insert("prepApplied".into(), json!(true)); }
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

pub fn command_effect(g: &mut Game, key: &str, buff: &Value, target: CommandTarget) -> Option<bool> {
    g.command_effect(key, buff, target)
}

pub fn passive_hook(g: &mut Game, key: &str, buff: &Value, hook: Hook, ev: &mut Ev) -> bool {
    g.passive_hook(key, buff, hook, ev)
}
