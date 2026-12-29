//! Prep and economy hooks. Always run the buffs on the live row in data order.
//! The opening draft and already-issued marks survive a change of command.
use super::action::chess_slots;
use super::registry::{passive, Passive};
use super::{buffs, st, Params, DISCOUNTS};
use crate::ev::{Ev, Hook};
use crate::game::{Draw, Game, Kind};
use crate::jsv;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn roll_bond(g: &mut Game, bi: u8, any_tier: bool) -> Option<u16> {
    g.roll_chess(g.shop.level.max(1), None, Some(bi), None, false, &[])
        .or_else(|| {
            if any_tier {
                g.roll_chess(6, None, Some(bi), None, false, &[])
            } else {
                None
            }
        })
}

// bands/meta.js and bandCommandEffects.js — one dispatch over the row held
// on entry. Effects that survive a swap belong to the player, not a buff.
const CHIAVE: &str = "band:chiave";

fn round_count(g: &Game, key: &str) -> f64 {
    g.rc.extra.iter().find(|v| v.0 == key).map_or(0.0, |v| v.1)
}

fn set_round_count(g: &mut Game, key: &str, count: f64) {
    if let Some(v) = g.rc.extra.iter_mut().find(|v| v.0 == key) {
        v.1 = count;
    } else {
        g.rc.extra.push((key.to_owned(), count));
    }
}

fn bump(g: &mut Game, key: &str) -> f64 {
    let n = round_count(g, key) + 1.0;
    set_round_count(g, key, n);
    n
}

/// A live snapshot may omit the grant counter. Only infer it for the currently
/// equipped refresh skill, since a draft can change which skill owns the hook.
pub(crate) fn restore_refresh_count(g: &mut Game, refreshes: i64, granted: Option<i64>) {
    g.rc.refreshes = refreshes.max(0);
    let Some(row) = g.band_meta_row() else { return };
    let Some(buff) = buffs(row)
        .iter()
        .find(|b| passive(b) == Some(Passive::RefreshGrant))
    else {
        return;
    };
    let p = Params(buff);
    let every = p.int("refresh_count", 0);
    let inferred = if every > 0 { g.rc.refreshes / every } else { 0 };
    let count = granted
        .unwrap_or(inferred)
        .clamp(0, p.int("max_count", i64::MAX).max(0));
    set_round_count(g, CHIAVE, count as f64);
}

impl<'d> Game<'d> {
    pub(crate) fn band_handler(&mut self, hook: Hook, ev: &mut Ev) {
        if let Some(row) = self.band_meta_row() {
            for buff in buffs(row) {
                self.apply_band_buff(row, buff, hook, ev);
            }
        }
        match hook {
            Hook::PrepStart => {
                // The opening band retains its recurring draft after a swap.
                for b in self.opening_band().into_iter().flat_map(buffs) {
                    if passive(b) == Some(Passive::Draft) {
                        if let Some(choice) = Params(b).text("choice_event") {
                            self.open_skill_change_draft(choice);
                        }
                    }
                }
            }
            Hook::PrepEnd => {
                for i in 0..self.command_marks.len() {
                    let mark = &mut self.command_marks[i];
                    if mark.get("round").and_then(Value::as_i64) != Some(self.round)
                        || jsv::truthy(mark.get("prepApplied"))
                    {
                        continue;
                    }
                    mark["prepApplied"] = json!(true);
                    if let (Some(uid), Some(event)) =
                        (mark.get("uid").and_then(Value::as_u64), st(mark, "event"))
                    {
                        let event = event.to_owned();
                        let count = jsv::to_number(mark.get("count")) as i64;
                        for _ in 0..count {
                            self.trigger_garrisons(uid as u32, &event, None);
                        }
                    }
                }
            }
            Hook::Price if ev.kind == Some("item") => {
                let amount = self
                    .counters
                    .get(DISCOUNTS)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|d| jsv::to_number(d.get("remaining")) > 0.0)
                    .map(|d| jsv::to_number(d.get("amount")))
                    .sum::<f64>();
                crate::effects::modify_price(ev, -amount);
            }
            Hook::Buy if ev.kind == Some("item") => {
                if let Some(ds) = self
                    .counters
                    .get_mut(DISCOUNTS)
                    .and_then(Value::as_array_mut)
                {
                    for discount in ds.iter_mut() {
                        let left = jsv::to_number(discount.get("remaining"));
                        if left > 0.0 {
                            discount["remaining"] = json!(left - 1.0);
                        }
                    }
                    ds.retain(|d| jsv::to_number(d.get("remaining")) > 0.0);
                }
            }
            _ => {}
        }
    }

    /// Unspent 萨尔贡 progress survives level-ups. Clear a completed discount
    /// only after leaving its level, including when the skill was swapped out.
    fn shop_discount_progress(&mut self, gain: Option<Params<'_>>) {
        const COUNT: &str = "command:discount";
        const DONE_LEVEL: &str = "command:discount:doneLevel";
        let level = self.shop.level as f64;
        let done = self.counter(DONE_LEVEL);
        if done > 0.0 && done < level {
            self.set_counter(COUNT, 0.0);
            self.set_counter(DONE_LEVEL, 0.0);
        }
        let Some(p) = gain else { return };
        if done == level {
            return;
        }
        let threshold = p.num("count", f64::INFINITY);
        let next = self.counter(COUNT) + 1.0;
        if next >= threshold {
            self.set_counter(COUNT, threshold);
            self.set_counter(DONE_LEVEL, level);
            self.shop.upgrade_price = (self.shop.upgrade_price - p.num("value", 0.0)).max(0.0);
        } else {
            self.set_counter(COUNT, next);
        }
    }

    fn apply_band_buff(&mut self, row: &Value, buff: &Value, hook: Hook, ev: &mut Ev) {
        let p = Params(buff);
        let Some(effect_rule) = passive(buff) else {
            return;
        };
        let level = self.shop.level;
        let effect = st(row, "effectId").unwrap_or_default();
        let matches_slot = |g: &Game| {
            ev.kind == Some("chess")
                && ev
                    .slot
                    .as_ref()
                    .is_some_and(|s| p.bond(g).is_some_and(|b| g.d.ch(s.id).bonds.contains(&b)))
        };

        // Match every registered passive. Several effects listen on two hooks.
        // Preserve data order when the same hook runs for multiple buffs.
        match effect_rule {
            Passive::SetIncome => {
                if hook == Hook::Income && self.round == p.int("round", -1) {
                    ev.income = p.int("coin", 0).max(0) as f64;
                }
            }
            Passive::CarryFunds => {
                if hook == Hook::Income {
                    let capital = p.num("capital", 0.0);
                    if capital > 0.0 && self.funds >= capital {
                        let bonus = ((self.funds / capital).floor() * p.num("interest", 0.0))
                            .min(p.num("max", f64::INFINITY));
                        if bonus > 0.0 {
                            ev.income += bonus;
                        }
                    }
                }
            }
            Passive::PeriodicGrant => {
                if hook == Hook::RoundStart {
                    self.grant_periodic_bond_chess(p);
                }
            }
            Passive::GrantChess => {
                if hook == Hook::PrepStart && self.round == p.int("round", -1) {
                    self.grant_prep_chess(p);
                }
            }
            Passive::GrantFromPool => {
                if hook == Hook::PrepStart && self.round == p.int("round", -1) {
                    self.grant_prep_pool(p);
                }
            }
            Passive::GrantItem => {
                if hook == Hook::PrepStart && self.round == p.int("round", -1) {
                    if self.defer_draw(Draw::Items(1)) { return; }
                    if let Some(id) = self.roll_item_id(None, Some(level), level, level, &[]) {
                        self.grant_item(id, true, "command");
                    }
                }
            }
            Passive::AddLayers => {
                if hook == Hook::PrepEnd {
                    self.add_layers_by_tier(p);
                }
            }
            Passive::RoundCost => {
                if hook == Hook::PrepEnd {
                    if let Some(r) = self.command_record_mut(effect) {
                        r.current_cost = (r.current_cost - p.num("delta", 0.0)).max(0.0);
                    }
                }
            }
            Passive::LevelDiscount => {
                if hook == Hook::LevelUp {
                    self.shop_discount_progress(None);
                }
                if hook == Hook::Gain && ev.kind == Some("chess") {
                    let (Some(piece), Some(bond)) = (ev.piece.as_ref(), p.bond(self)) else {
                        return;
                    };
                    if level < self.d.max_shop_level() && self.d.ch(piece.id).bonds.contains(&bond)
                    {
                        self.shop_discount_progress(Some(p));
                    }
                }
            }
            Passive::BuyPrice => {
                if hook == Hook::Price && matches_slot(self) {
                    if round_count(self, "band:sciurus") == 0.0 {
                        ev.price = ev.price.min(p.num("price", 1.0));
                    }
                }
                if hook == Hook::Buy && matches_slot(self) {
                    set_round_count(self, "band:sciurus", 1.0);
                }
            }
            Passive::BuyIncome => {
                if hook == Hook::Buy && matches_slot(self) {
                    let used = round_count(self, "band:mlynar");
                    let n = p
                        .num("count", 1.0)
                        .min(p.num("max_count", f64::INFINITY) - used)
                        .trunc();
                    if n > 0.0 {
                        self.pending_funds += n;
                        set_round_count(self, "band:mlynar", used + n);
                    }
                }
            }
            Passive::BuyCost => {
                if hook == Hook::Buy && matches_slot(self) {
                    if let Some(r) = self.command_record_mut(effect) {
                        r.current_cost = (r.current_cost - p.num("count", 0.0)).max(0.0);
                    }
                }
            }
            Passive::BuyReward => {
                if hook == Hook::Buy && matches_slot(self) {
                    self.reward_bond_purchase(p, effect);
                }
            }
            Passive::LevelRefresh => {
                if hook == Hook::LevelUp {
                    if p.text("lvlist")
                        .unwrap_or_default()
                        .split(',')
                        .any(|s| s.trim().parse::<i64>().ok() == Some(ev.level))
                    {
                        self.inc_counter("band:pepe:special", 1.0);
                    }
                }
                if hook == Hook::Refresh {
                    self.refresh_by_bond(p);
                }
            }
            Passive::RefreshGrant => {
                if hook == Hook::Refresh {
                    self.grant_on_refresh(p);
                }
            }
            Passive::RefreshIncome => {
                if hook == Hook::Refresh {
                    let every = p.int("round", 0);
                    if every > 0
                        && self.round % every == 0
                        && self.rc.refreshes <= p.int("refresh_count", 0)
                    {
                        self.add_funds(p.num("coin", 0.0));
                    }
                }
            }
            Passive::MergeChess => {
                if hook == Hook::Merge && ev.kind == Some("chess") {
                    if bump(self, "command:promote") <= p.num("n", 0.0) {
                        for _ in 0..p.count(0) {
                            self.push_reward_offer("command", None, None, None, None);
                        }
                    }
                }
            }
            Passive::MergeItems => {
                if hook == Hook::Merge && ev.kind == Some("item") {
                    self.offer_after_item_merge(p);
                }
            }
            Passive::ReplaceSold => {
                if hook == Hook::Sold {
                    self.swap_sold_chess(p, ev);
                }
            }
            // The opening draft runs after the live row. Per-use costs run
            // only after the command plan has been successfully paid for.
            Passive::Draft | Passive::UseCost => {}
        }
    }
    fn grant_periodic_bond_chess(&mut self, p: Params<'_>) {
        let start = p.int("round", 1);
        if self.round < start || (self.round - start) % p.int("preround", 1).max(1) != 0 {
            return;
        }
        let Some(bi) = p.bond(self) else { return };
        if self.defer_draw(Draw::Chess(p.count(1) as usize)) { return; }
        let any_tier = !self.d.regulation_layers();
        for _ in 0..p.count(1) {
            if let Some(id) = roll_bond(self, bi, any_tier) {
                self.grant_chess(id, false, true, "band");
            }
        }
    }

    fn grant_prep_chess(&mut self, p: Params<'_>) {
        let Some(id) = p.text("chess").or_else(|| p.text("chess_id")) else {
            return;
        };
        for _ in 0..p.count(1) {
            if let Some(item) = self.d.iid(id) {
                self.grant_item(item, false, "band");
            } else if let Some(chess) = self.d.cid(id) {
                self.grant_chess(chess, false, false, "band");
            }
        }
    }

    fn grant_prep_pool(&mut self, p: Params<'_>) {
        let Some(pool) = p.text("pool") else { return };
        for _ in 0..p.count(1) {
            match self.roll_pool(pool) {
                Some((Kind::Item, id, _)) => {
                    self.grant_item(id, true, "band");
                }
                Some((Kind::Chess, id, golden)) => {
                    self.grant_chess(id, golden, true, "band");
                }
                _ => {}
            }
        }
    }

    fn add_layers_by_tier(&mut self, p: Params<'_>) {
        // 华法琳 picks within each tier in board order, then visits tiers in ascending order.
        let n = p.int("layer", 0);
        if n <= 0 {
            return;
        }
        let mut tiers: BTreeMap<i64, Vec<u32>> = BTreeMap::new();
        for v in self
            .board_views()
            .into_iter()
            .filter(|v| v.kind == Kind::Chess)
        {
            tiers
                .entry(self.d.chess_tier(v.id))
                .or_default()
                .push(v.uid);
        }
        for ids in tiers.values() {
            let uid = ids[self.rng_meta.pick_idx(ids.len()).unwrap()];
            for bond in self.meta_bonds_uid(uid, None) {
                self.add_layers(bond, n as f64, self.d.regulation_layers(), "band");
            }
        }
    }

    fn reward_bond_purchase(&mut self, p: Params<'_>, effect: &str) {
        let level = self.shop.level;
        // A purchase may have merged. The original slot decides the bond match.
        let bought = self.inc_counter(&format!("command:buy:{effect}"), 1.0);
        let every = p.num("count", 0.0);
        if every > 0.0 && bought % every == 0.0 {
            if self.defer_draw(Draw::Items(p.int("count2", 0).max(0) as usize)) { return; }
            for _ in 0..p.int("count2", 0) {
                if let Some(id) = self.roll_item_id(None, None, level, level, &[]) {
                    self.grant_item(id, true, "command");
                }
            }
        }
    }

    fn refresh_by_bond(&mut self, p: Params<'_>) {
        if self.counter("band:pepe:special") <= 0.0 {
            return;
        }
        self.inc_counter("band:pepe:special", -1.0);
        let Some(bi) = p.bond(self) else { return };
        for i in chess_slots(self) {
            if self
                .d
                .ch(self.shop.slots[i].as_ref().unwrap().id)
                .bonds
                .contains(&bi)
            {
                continue;
            }
            let Some(id) = roll_bond(self, bi, false) else {
                break;
            };
            self.set_shop_slot(i, Some((Kind::Chess, id, None, None)));
        }
    }

    fn grant_on_refresh(&mut self, p: Params<'_>) {
        let every = p.int("refresh_count", 0);
        if every <= 0 {
            return;
        }
        let refreshes = if self.d.regulation_layers() {
            self.rc.refreshes as f64
        } else {
            self.inc_counter("band:chiave:refreshes", 1.0)
        };
        if refreshes % every as f64 != 0.0
            || round_count(self, CHIAVE) >= p.num("max_count", f64::INFINITY)
        {
            return;
        }
        let Some(bi) = p.bond(self) else { return };
        // Deferring the identity still consumes this refresh trigger.
        if self.defer_draw(Draw::Chess(1))
            || roll_bond(self, bi, false)
                .and_then(|id| self.grant_chess(id, false, true, "band"))
                .is_some()
        {
            bump(self, CHIAVE);
        }
    }

    fn item_offer_available(&self, p: Params<'_>) -> bool {
        round_count(self, "command:equip") + 1.0 <= p.num("n", 0.0)
    }

    pub(crate) fn unread_item_offer(&self) -> bool {
        let Some(draw) = self.live else { return false };
        if draw.unknown_items == 0 && draw.unknown_rack.is_none() { return false; }
        let eligible = self.band_meta_row().into_iter().flat_map(buffs).any(|b| {
            passive(b) == Some(Passive::MergeItems) && self.item_offer_available(Params(b))
        });
        eligible && (draw.unknown_rack.is_some() || draw.unknown_items > 1
            || self.item_cards().iter().any(|p| self.completes_item_merge(p.id))
            || self.all_chess().into_iter().filter_map(|u| self.piece(u))
                .flat_map(|p| &p.items).any(|it| self.completes_item_merge(it.id)))
    }

    fn offer_after_item_merge(&mut self, p: Params<'_>) {
        let level = self.shop.level;
        let available = self.item_offer_available(p);
        bump(self, "command:equip");
        if !available {
            return;
        }
        if self.live.is_some_and(|v| v.projecting) {
            for _ in 0..p.int("select_count", 0) {
                self.offers.push(crate::game::Offer {
                    source: format!("band:{}", self.band_id.as_deref().unwrap_or_default()),
                    tier: None, label: None, slots: vec![], picks: None, taken: 0,
                    due: i64::MAX,
                });
            }
            return;
        }
        let mut ids = vec![];
        for _ in 0..p.count(0) {
            if let Some(id) = self.roll_item_id(None, None, (level + 1).min(6), level, &ids) {
                ids.push(id);
            }
        }
        if !ids.is_empty() {
            // ctx.offerItems attributes a drafted skill to the opening band.
            let Some(band_id) = self.band_id.as_deref() else {
                return;
            };
            let source = format!("band:{band_id}");
            let label = self
                .opening_band()
                .and_then(|b| {
                    st(b, "effectName")
                        .filter(|s| !s.is_empty())
                        .or_else(|| st(b, "name"))
                })
                .map(str::to_owned);
            for _ in 0..p.int("select_count", 0) {
                self.push_item_offer(&ids, &source, None, label.clone(), None);
            }
        }
    }

    fn swap_sold_chess(&mut self, p: Params<'_>, ev: &mut Ev) {
        let Some(piece) = ev.piece.as_ref() else {
            return;
        };
        if piece.kind != Kind::Chess
            || self.d.ch(piece.id).is_golden
            || round_count(self, "command:swap") > 0.0
        {
            return;
        }
        let mut slots = chess_slots(self);
        self.rng_meta.shuffle(&mut slots);
        slots.truncate(p.count(0) as usize);
        if slots.is_empty() {
            return;
        }
        bump(self, "command:swap");
        for i in slots {
            let Some(old) = self.shop.slots[i].as_ref().map(|s| s.id) else {
                continue;
            };
            self.set_shop_slot(i, Some((Kind::Chess, piece.id, None, None)));
            self.acquire_chess(old, "command", true, false);
        }
        ev.gain = 0.0;
    }
}
