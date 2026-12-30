//! Preparation hooks in bonds/core.js and bonds/addon/meta.js.
use super::{bnum, modify_price};
use crate::data::BId;
use crate::ev::{Ev, Hook};
use crate::game::{Game, Kind, Phase};
use crate::jsv;
use serde_json::Value;

pub(crate) fn active_invest_repeat(raw: &Value, layers: f64) -> i64 {
    let bb = raw.get("bb");
    let base = match bb.and_then(|x| jsv::int_of(x.get("count"))) { Some(c) if c > 1 => c, _ => 2 };
    let ms = raw.get("layerMilestones").and_then(|x| x.as_array()).and_then(|a| a.iter().find(|x| jsv::to_number(x.get("layer")) > 0.0));
    let hi = match ms { Some(m) => jsv::to_number(m.get("layer")), None => match bb.and_then(|x| x.get("layer")).and_then(|x| x.as_f64()) { Some(l) if l.is_finite() && l > 0.0 => l, _ => 100.0 } };
    if layers >= hi { base + 1 } else { base }
}

/// bonds/addon/meta.js n(v, d): numbers only
fn bnum_n(v: Option<&Value>, d: f64) -> f64 { match v.and_then(|x| x.as_f64()) { Some(x) if x.is_finite() => x, _ => d } }

impl Game<'_> {
    /// Visit bonds in gd.bondIds order, including nested layer payouts.
    pub(super) fn run_bonds(&mut self, hook: Hook, ev: &mut Ev) {
        let d = self.d;
        for &b in &d.bond_ids {
            let id = d.bond(b).id.as_str();
            match id {
                "victoriaShip" => if matches!(hook, Hook::Layers | Hook::ActiveBonds | Hook::RoundStart | Hook::PrepStart | Hook::PrepEnd | Hook::Buy | Hook::Gain | Hook::Sold | Hook::Merge) {
                    if hook == Hook::Layers && ev.bond_id != Some(b) { continue; }
                    self.pay_reward_equips(b, "bond:victoria:hammers", "bond:victoriaShip");
                },
                "kjeragShip" => if matches!(hook, Hook::Layers | Hook::ActiveBonds | Hook::RoundStart | Hook::PrepStart | Hook::PrepEnd | Hook::Buy | Hook::Gain | Hook::Sold | Hook::Merge) {
                    if hook == Hook::Layers && ev.bond_id != Some(b) { continue; }
                    self.pay_reward_equips(b, "bond:kjerag:ice", "bond:kjeragShip");
                },
                "deputShip" => if hook == Hook::PrepEnd { self.deput_prep_end(b); },
                "visiShip" => {
                    if hook == Hook::Layers { if ev.bond_id == Some(b) { self.visi_settle(b); } }
                    else if matches!(hook, Hook::ActiveBonds | Hook::RoundStart | Hook::PrepStart | Hook::PrepEnd | Hook::Buy | Hook::Gain | Hook::Sold | Hook::Merge) { self.visi_settle(b); }
                    else if hook == Hook::Price { self.visi_price(b, ev); }
                }
                "miraShip" => {
                    if hook == Hook::Layers { if ev.bond_id == Some(b) { self.mira_settle(b); } }
                    else if matches!(hook, Hook::ActiveBonds | Hook::RoundStart | Hook::PrepStart | Hook::PrepEnd | Hook::Buy | Hook::Gain | Hook::Sold | Hook::Merge) { self.mira_settle(b); }
                    else if hook == Hook::Refresh { self.mira_refresh(b, ev); }
                }
                "skillfulShip" => if hook == Hook::Refresh { self.skillful_refresh(b, ev); },
                _ => {}
            }
        }
    }

    /// investRepeat
    pub(crate) fn invest_repeat(&self) -> i64 {
        let b = match self.d.bid("investShip") { Some(b) => b, None => return 1 };
        let st = match self.bonds[b as usize] { Some(s) if s.active => s, _ => return 1 };
        active_invest_repeat(&self.d.bond(b).raw, st.layers)
    }

    fn bond_buff(&self, b: BId, key: &str) -> Option<serde_json::Map<String, Value>> {
        for bf in self.d.bond(b).raw.get("buffs").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            let bbk = bf.get("bbStr").and_then(|s| s.get("key")).and_then(|x| x.as_str());
            if bf.get("key").and_then(|x| x.as_str()) == Some(key) || bbk == Some(key) {
                let mut p = bf.get("bb").and_then(|x| x.as_object()).cloned().unwrap_or_default();
                for (k, v) in bf.get("bbStr").and_then(|x| x.as_object()).cloned().unwrap_or_default() { p.insert(k, v); }
                return Some(p);
            }
        }
        None
    }
    /// 维多利亚 payHammers / 谢拉格 payKjeragIce: every `layer` layers pay `count` items of `pool` once
    fn pay_reward_equips(&mut self, b: BId, counter: &str, source: &str) {
        if !self.bond_active(b) { return; }
        let p = match self.bond_buff(b, "bond_layer_added_reward_equip") { Some(p) => p, None => return };
        let step = bnum(p.get("layer"), 0.0).floor();
        if !(step > 0.0) { return; }
        let due = (self.layers_of(b) / step).floor();
        let count = 240f64.min(bnum(p.get("count"), 1.0).floor().max(0.0));
        let pool = p.get("pool").and_then(|x| x.as_str()).map(|s| s.to_string());
        for _ in 0..100 {
            let paid = self.counter(counter);
            if paid >= due { break; }
            self.set_counter(counter, paid + 1.0);
            for _ in 0..count as i64 {
                let id = self.roll_item_id(pool.as_deref(), None, 6, 6, &[]);
                if let Some(id) = id { self.grant_item(id, true, source); }
            }
        }
    }
    fn deput_prep_end(&mut self, b: BId) {
        let me = match self.bonds[b as usize] { Some(s) if s.active => s, _ => return };
        let p = self.bond_buff(b, "bond_activated_add_layer").unwrap_or_default();
        let add = if me.tier >= 2 { bnum_n(p.get("more_layer"), bnum_n(p.get("layer"), 0.0)) } else { bnum_n(p.get("layer"), 0.0) };
        if !(add > 0.0) { return; }
        let active: Vec<BId> = self.d.bond_ids.iter().copied().filter(|&x| self.bonds[x as usize].map(|s| s.active).unwrap_or(false)).collect();
        for x in active { self.add_layers(x, add, true, "bond:deputShip"); }
    }
    fn settle_coins(&mut self, b: BId, counter: &str) {
        if !self.bond_active(b) { return; }
        let p = self.bond_buff(b, "bond_layer_gain_coin").unwrap_or_default();
        let step = bnum_n(p.get("layer"), 0.0); let count = bnum_n(p.get("count"), 0.0);
        if !(step > 0.0) || !(count > 0.0) { return; }
        let due = (self.layers_of(b) / step).floor();
        let paid = self.counter(counter);
        if due <= paid { return; }
        // A restored seat can already have collected these tiers. Only an
        // explicit zero is evidence that the entire payout is still owed.
        if !self.counters.contains_key(counter) {
            if let Some(view) = self.live.as_mut().filter(|v| v.projecting) {
                view.unknown_payout = true;
                return;
            }
        }
        self.set_counter(counter, due);
        let gain = (due - paid) * count;
        let prep_ended = self.phase == Phase::Prep && self.counter("bondaddon:prepEndedRound") == self.round as f64;
        if prep_ended { self.add_pending_funds(gain); } else { self.add_funds(gain); }
    }
    fn visi_settle(&mut self, b: BId) {
        self.settle_coins(b, "bondaddon:visi:paid");
        // latchVisiDiscount (tier2 mode in V3_1: layer_list "80,150")
        if !self.bond_active(b) { return; }
        let p = self.bond_buff(b, "bond_goods_disc_tier2").unwrap_or_default();
        if p.get("layer_list").map(|x| !x.is_null()).unwrap_or(false) {
            let mut tiers: Vec<f64> = p["layer_list"].as_str().map(|s| s.to_string()).unwrap_or_else(|| p["layer_list"].to_string()).split(',').map(|s| jsv::str_to_number(s.trim())).filter(|x| x.is_finite()).collect();
            tiers.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let l = self.layers_of(b);
            let reached = tiers.iter().filter(|&&t| l >= t).count() as f64;
            if reached > self.counter("bondaddon:visi:disc") { self.set_counter("bondaddon:visi:disc", reached); }
        }
    }
    fn visi_price(&mut self, b: BId, ev: &mut Ev) {
        if ev.kind != Some("chess") { return; }
        let t = self.counter("bondaddon:visi:disc");
        if t <= 0.0 { return; }
        let p = self.bond_buff(b, "bond_goods_disc_tier2").unwrap_or_default();
        let disc = bnum_n(p.get("discount"), 0.0);
        if !(disc > 0.0) { return; }
        let bond = p.get("bond").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or("visiShip").to_string();
        let id = match &ev.slot { Some(s) => s.id, None => return };
        let bid = self.d.bid(&bond);
        if !bid.map(|x| self.d.ch(id).bonds.contains(&x)).unwrap_or(false) { return; }
        modify_price(ev, -disc * t);
    }
    fn mira_settle(&mut self, b: BId) { self.settle_coins(b, "bondaddon:mira:paid"); }
    fn mira_refresh(&mut self, b: BId, ev: &mut Ev) {
        if ev.trigger || !self.bond_active(b) { return; }
        // forceShopTier
        let st = self.bond_buff(b, "bond_layer_shop_same_tier").unwrap_or_default();
        if st.get("layer").map(|x| !x.is_null()).unwrap_or(false) && self.layers_of(b) >= bnum_n(st.get("layer"), f64::INFINITY) {
            let tier = self.shop.level;
            for i in 0..self.shop.slots.len() {
                if let Some(s) = self.shop.slots[i].clone() { if s.kind == Kind::Chess && !s.sold {
                    if let Some(id) = self.roll_chess(6, Some(tier), None, None, false, &[]) { self.set_shop_slot(i, Some((Kind::Chess, id, None, Some(s.frozen)))); }
                    break;
                } }
            }
        }
        if self.grant_free_refresh(0.0) > 0 { return; }
        let p = self.bond_buff(b, "bond_refresh_shop_next_free").unwrap_or_default();
        let chance = 0f64.max(1f64.min(bnum_n(p.get("baseprob"), 0.0) + bnum_n(p.get("prob"), 0.0) * self.layers_of(b)));
        if let Some(view) = self.live.as_mut().filter(|v| v.projecting) {
            if chance >= 1.0 { self.grant_free_refresh(1.0); }
            else if chance > 0.0 { view.unknown_refresh = true; }
            return;
        }
        if self.rng_meta.next() < chance { self.grant_free_refresh(1.0); }
    }
    fn skillful_refresh(&mut self, b: BId, ev: &mut Ev) {
        if ev.trigger || !self.bond_active(b) || self.rc.refreshes != 1 { return; }
        let p = self.bond_buff(b, "bond_layer_refresh_shop_award_equip").unwrap_or_default();
        if self.layers_of(b) < bnum_n(p.get("layer"), f64::INFINITY) { return; }
        let mut left = bnum_n(p.get("count"), 0.0);
        let price = bnum_n(p.get("price"), 0.0);
        for i in 0..self.shop.slots.len() {
            if left <= 0.0 { break; }
            if let Some(s) = self.shop.slots[i].clone() { if s.kind == Kind::Item && !s.sold { self.set_shop_slot(i, Some((Kind::Item, s.id, Some(price), Some(s.frozen)))); left -= 1.0; } }
        }
    }
}
