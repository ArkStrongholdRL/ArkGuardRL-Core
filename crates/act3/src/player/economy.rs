//! server/match/player/economy.js
use super::{
    layer_gain_room, ERR_BAD_TARGET, ERR_ELIMINATED, ERR_HAND_FULL, ERR_MAX_LEVEL, ERR_NO_FUNDS,
    ERR_SOLD_OUT, ERR_WRONG_PHASE,
};
use crate::data::{BId, CId, IId};
use crate::ev::{Ev, Hook};
use crate::game::{Game, Kind, Phase, R, Shop, Slot};
use crate::jsmath;

impl Shop {
    /// Keep both rows in order across level changes. Only an explicit edit can shrink a row.
    pub(crate) fn resize_slots(&mut self, chess: usize, items: usize) {
        if self.layout == Some((chess, items)) && self.slots.len() == chess + items { return; }
        let split = self.layout.map_or(self.slots.len(), |(c, _)| c.min(self.slots.len()));
        let mut equipment = self.slots.split_off(split);
        self.slots.resize(chess, None);
        equipment.resize(items, None);
        self.slots.extend(equipment);
        self.layout = Some((chess, items));
    }
}

impl<'d> Game<'d> {
    /// economy.js addFunds (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn add_funds(&mut self, n: f64) -> f64 { self.jsf_in(1, true); let r = self.add_funds_js(n); self.jsf_out(1, true); r }
    fn add_funds_js(&mut self, n: f64) -> f64 {
        if !n.is_finite() || n == 0.0 { return 0.0; }
        let v = n.trunc();
        let before = self.funds;
        self.funds = (self.funds + v).max(0.0);
        if v > 0.0 { self.stats.funds_gained += v; }
        self.funds - before
    }
    /// economy.js spend (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn spend(&mut self, n: f64) -> bool { self.jsf_in(1, true); let r = self.spend_js(n); self.jsf_out(1, true); r }
    fn spend_js(&mut self, n: f64) -> bool {
        let v = if n.is_finite() { n.trunc().max(0.0) } else { 0.0 };
        if v > self.funds { return false; }
        self.funds -= v;
        self.stats.gold += v;
        self.rc.spent += v;
        true
    }
    /// _afterSpend
    /// economy.js _afterSpend (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn after_spend(&mut self, amount: f64, reason: &str) { self.jsf_in(1, true); let r = self.after_spend_js(amount, reason); self.jsf_out(1, true); r }
    fn after_spend_js(&mut self, amount: f64, reason: &str) {
        self.sync_command();
        if !(amount > 0.0) { return; }
        let mut ev = Ev { amount, reason: reason.into(), total: self.stats.gold, ..Default::default() };
        self.dispatch(Hook::Spend, &mut ev);
    }
    pub fn layers_of(&self, b: BId) -> f64 { self.layers.iter().find(|x| x.0 == b).map(|x| x.1).unwrap_or(0.0) }
    pub fn set_layers(&mut self, b: BId, v: f64) { if let Some(x) = self.layers.iter_mut().find(|x| x.0 == b) { x.1 = v; } else { self.layers.push((b, v)); } }
    pub fn bond_active(&self, b: BId) -> bool { self.bonds[b as usize].map(|s| s.active).unwrap_or(false) }
    /// addLayers(bondId, n, { requireActive, reason })
    /// economy.js addLayers (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn add_layers(&mut self, b: BId, n: f64, require_active: bool, reason: &str) -> f64 { self.jsf_in(1, true); let r = self.add_layers_js(b, n, require_active, reason); self.jsf_out(1, true); r }
    fn add_layers_js(&mut self, b: BId, n: f64, require_active: bool, reason: &str) -> f64 {
        if self.d.no_layers(b) || !n.is_finite() || n <= 0.0 { return 0.0; }
        if require_active && !self.bond_active(b) { return 0.0; }
        let before = self.layers_of(b);
        let add = layer_gain_room(before, n.floor());
        if add <= 0.0 { return 0.0; }
        self.set_layers(b, before + add);
        self.recompute();
        let mut ev = Ev { bond_id: Some(b), from: before, to: before + add, reason: reason.into(), ..Default::default() };
        self.dispatch(Hook::Layers, &mut ev);
        add
    }
    /// priceOf(slot)
    /// economy.js priceOf (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn price_of(&mut self, slot: &Slot) -> f64 { self.jsf_in(1, true); let r = self.price_of_js(slot); self.jsf_out(1, true); r }
    fn price_of_js(&mut self, slot: &Slot) -> f64 {
        if slot.quoted { return slot.base_price; }
        let mut ev = Ev { slot: Some(slot.clone()), kind: Some(slot.kind.as_str()), price: slot.base_price, ..Default::default() };
        self.dispatch(Hook::Price, &mut ev);
        let p = ev.price;
        if p.is_finite() { jsmath::round(p).max(0.0) } else { slot.base_price }
    }
    fn roll_chess_slot(&mut self) -> Option<Slot> {
        // the brought 自选 pieces join once the 调度中心 reaches their slot's level (diyRollEntries)
        let extra = self.diy_roll_entries();
        let id = self.pool.roll_ex(&mut self.rng_shop, self.shop.level, None, None, &extra);
        self.diy_drawn(id, "shop");
        let id = id?;
        Some(Slot { kind: Kind::Chess, id, base_price: self.d.chess_price(id), quoted: false, frozen: false, sold: false })
    }
    fn roll_item_slot(&mut self) -> Option<Slot> {
        let id = self.roll_item(self.shop.level)?;
        Some(Slot { kind: Kind::Item, id, base_price: self.d.item_price(id), quoted: false, frozen: false, sold: false })
    }
    /// SharedPool.rollItem(rng, maxTier, itemPool, null)
    pub fn roll_item(&mut self, max_tier: i64) -> Option<IId> {
        let shares = self.pool.tier_shares(max_tier);
        let tier = if !shares.is_empty() {
            let mut r = self.rng_shop.next();
            let mut tier = None;
            for (t, s) in &shares { r -= s; if r < 0.0 { tier = Some(*t); break; } }
            tier.unwrap_or(shares.last().unwrap().0)
        } else { 1 + (self.rng_shop.next() * (max_tier.max(1) as f64)).floor() as i64 };
        let mut try_tier = |g: &mut Game, t: i64| -> Option<IId> {
            if !(0..7).contains(&t) { return None; }
            let list: Vec<IId> = g.d.shop_items_by_tier[t as usize].iter().copied().filter(|&id| g.item_can_gain(id)).collect();
            if list.is_empty() { return None; }
            g.item_pick(&list)
        };
        let mut t = tier;
        while t >= 1 { if let Some(id) = try_tier(self, t) { return Some(id); } t -= 1; }
        for t in tier + 1..=6 { if let Some(id) = try_tier(self, t) { return Some(id); } }
        None
    }
    /// SharedItemPool.pick(rng, ids) on the shop stream
    fn item_pick(&mut self, ids: &[IId]) -> Option<IId> {
        let mut list: Vec<IId> = vec![];
        for &id in ids { if !list.contains(&id) && self.item_can_gain(id) { list.push(id); } }
        let w: Vec<f64> = list.iter().map(|&id| crate::game::item_w(&self.d.it(id).id)).collect();
        let total: f64 = w.iter().sum();
        if !(total > 0.0) { return None; }
        let mut r = self.rng_shop.next() * total;
        for (k, &id) in list.iter().enumerate() { r -= w[k]; if r < 0.0 { return Some(id); } }
        list.last().copied()
    }
    /// rollShop({ keepFrozen })
    pub fn roll_shop(&mut self, keep_frozen: bool) {
        let (n_chess, n_item) = self.d.shop_slots(self.shop.level);
        let (n_chess, n_item) = (n_chess as usize, n_item as usize);
        let old = self.shop.slots.clone();
        let (lc, _) = self.shop.layout.unwrap_or((old.len(), 0));
        let old_chess: Vec<Option<Slot>> = old.iter().take(lc).cloned().collect();
        let old_items: Vec<Option<Slot>> = old.iter().skip(lc).cloned().collect();
        // Upstream d8e567ad keeps frozen cards even in a slot of the opposite kind.
        let keep = |s: &Option<Slot>| s.as_ref().filter(|x| keep_frozen && !x.sold && x.frozen).cloned();
        let mut slots: Vec<Option<Slot>> = vec![];
        let mut fresh: Vec<usize> = vec![];
        for i in 0..n_chess {
            match keep(old_chess.get(i).unwrap_or(&None)) { Some(k) => slots.push(Some(k)), None => { let s = self.roll_chess_slot(); slots.push(s); fresh.push(i); } }
        }
        for i in 0..n_item {
            match keep(old_items.get(i).unwrap_or(&None)) { Some(k) => slots.push(Some(k)), None => { let s = self.roll_item_slot(); slots.push(s); } }
        }
        self.shop.slots = slots;
        self.shop.layout = Some((n_chess, n_item));
        self.apply_bond_refresh(&fresh, n_chess);
        let fz = self.shop.frozen;
        for s in self.shop.slots.iter_mut().flatten() { s.frozen = fz; }
    }
    fn apply_bond_refresh(&mut self, fresh: &[usize], n_chess: usize) {
        if self.shop.bond_refresh.is_empty() { return; }
        let (bond, count) = self.shop.bond_refresh.remove(0);
        if !(count > 0) { return; }
        let need = count;
        let has_bond = |g: &Game, s: &Option<Slot>| matches!(s, Some(x) if x.kind == Kind::Chess && g.d.ch(x.id).bonds.contains(&bond));
        let mut found = (0..n_chess).filter(|&i| has_bond(self, &self.shop.slots[i])).count() as i64;
        if found >= need { return; }
        let mut i = n_chess as i64 - 1;
        while i >= 0 && found < need {
            let iu = i as usize;
            i -= 1;
            if !fresh.contains(&iu) { continue; }
            if matches!(&self.shop.slots[iu], Some(x) if x.frozen) { continue; }
            if has_bond(self, &self.shop.slots[iu]) { continue; }
            let d = self.d;
            let f = move |c: CId| d.ch(c).bonds.contains(&bond);
            let extra = self.diy_roll_entries();
            let id = self.pool.roll_ex(&mut self.rng_shop, self.shop.level, None, Some(&f), &extra);
            self.diy_drawn(id, "shop");
            let id = match id { Some(x) => x, None => continue };
            self.shop.slots[iu] = Some(Slot { kind: Kind::Chess, id, base_price: self.d.chess_price(id), quoted: false, frozen: false, sold: false });
            found += 1;
        }
    }
    /// _openLevelSlots
    fn open_level_slots(&mut self) {
        let (chess, items) = self.d.shop_slots(self.shop.level);
        let (lc, li) = self.shop.layout.unwrap_or((self.shop.slots.len(), 0));
        self.shop.resize_slots(lc.max(chess as usize), li.max(items as usize));
    }
    /// clearUnfrozenShop
    pub fn clear_unfrozen_shop(&mut self) { for s in self.shop.slots.iter_mut() { if !matches!(s, Some(x) if x.frozen && !x.sold) { *s = None; } } }
    /// _gate()
    pub fn gate(&self) -> R {
        if !self.alive { return Err(ERR_ELIMINATED); }
        if self.phase != Phase::Prep { return Err(ERR_WRONG_PHASE); }
        if self.ready { return Err(ERR_WRONG_PHASE); }
        Ok(())
    }
    /// g.buy
    /// economy.js buy (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn buy(&mut self, idx: usize) -> R { self.jsf_in(1, true); let r = self.buy_js(idx); self.jsf_out(1, true); r }
    fn buy_js(&mut self, idx: usize) -> R {
        self.gate()?;
        if idx >= self.shop.slots.len() { return Err(ERR_BAD_TARGET); }
        let slot = match &self.shop.slots[idx] { Some(s) => s.clone(), None => return Err(ERR_BAD_TARGET) };
        if slot.sold { return Err(ERR_SOLD_OUT); }
        let price = self.price_of(&slot);
        if self.funds < price { return Err(ERR_NO_FUNDS); }
        let hand_full = self.hand_slot(slot.kind).is_none();
        let piece = if slot.kind == Kind::Chess {
            if self.diy_unfilled(slot.id) || self.chess_excluded(slot.id) { return Err(ERR_BAD_TARGET); }
            if hand_full { return Err(ERR_HAND_FULL); }
            self.spend(price);
            self.shop.slots[idx].as_mut().unwrap().sold = true;
            self.acquire_chess(slot.id, "buy", true, false)
        } else {
            if hand_full { return Err(ERR_HAND_FULL); }
            self.spend(price);
            self.shop.slots[idx].as_mut().unwrap().sold = true;
            self.acquire_item(slot.id, "buy", false, false, true, true)
        };
        self.stats.buys += 1;
        self.rc.buys += 1;
        let p = piece.and_then(|u| self.piece(u).cloned());
        let mut sl = slot.clone(); sl.sold = true;
        let mut ev = Ev { piece: p, slot: Some(sl), price, kind: Some(slot.kind.as_str()), ..Default::default() };
        self.dispatch(Hook::Buy, &mut ev);
        self.after_spend(price, "buy");
        self.recompute();
        Ok(())
    }
    pub(crate) fn refresh_cost(&self) -> f64 {
        if self.shop.free_refreshes > 0 { 0.0 } else { self.d.refresh_price() }
    }
    /// economy.js refresh (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn refresh(&mut self) -> R { self.jsf_in(1, true); let r = self.refresh_js(); self.jsf_out(1, true); r }
    fn refresh_js(&mut self) -> R {
        self.gate()?;
        let free = self.shop.free_refreshes > 0;
        let price = self.refresh_cost();
        if !free && self.funds < price { return Err(ERR_NO_FUNDS); }
        if free { self.shop.free_refreshes -= 1; } else { self.spend(price); }
        self.shop.frozen = false;
        if self.live.is_some_and(|v| v.projecting) {
            // Keep Refresh and spend hooks, but only the device can fill these slots.
            self.shop.slots.fill(None);
        } else {
            self.roll_shop(false);
        }
        self.stats.refreshes += 1;
        self.rc.refreshes += 1;
        let mut ev = Ev { free, price, ..Default::default() };
        self.dispatch(Hook::Refresh, &mut ev);
        self.after_spend(price, "refresh");
        Ok(())
    }
    /// economy.js freeze (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn freeze(&mut self) -> R { self.jsf_in(1, true); let r = self.freeze_js(); self.jsf_out(1, true); r }
    fn freeze_js(&mut self) -> R {
        self.gate()?;
        self.shop.frozen = !self.shop.frozen;
        let fz = self.shop.frozen;
        for s in self.shop.slots.iter_mut().flatten() { if !s.sold { s.frozen = fz; } }
        Ok(())
    }
    /// economy.js levelUp (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn level_up(&mut self) -> R { self.jsf_in(1, true); let r = self.level_up_js(); self.jsf_out(1, true); r }
    fn level_up_js(&mut self) -> R {
        self.gate()?;
        if self.shop.level >= self.d.max_shop_level() { return Err(ERR_MAX_LEVEL); }
        let price = self.shop.upgrade_price.max(0.0);
        if self.funds < price { return Err(ERR_NO_FUNDS); }
        self.spend(price);
        self.shop.level += 1;
        self.shop.upgrade_price = self.d.upgrade_base(self.shop.level).unwrap_or(0.0);
        self.open_level_slots();
        let mut ev = Ev { level: self.shop.level, price, ..Default::default() };
        self.dispatch(Hook::LevelUp, &mut ev);
        self.after_spend(price, "levelUp");
        Ok(())
    }
    /// economy.js sell (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn sell(&mut self, uid: u32) -> R { self.jsf_in(1, true); let r = self.sell_js(uid); self.jsf_out(1, true); r }
    fn sell_js(&mut self, uid: u32) -> R {
        self.gate()?;
        let loc = match self.find(uid) { Some(l) => l, None => return Err(ERR_BAD_TARGET) };
        if self.at(loc).kind != Kind::Chess { return Err(ERR_BAD_TARGET); }
        let mut piece = self.detach(loc);
        self.remove_tokens_of(piece.uid);
        for it in std::mem::take(&mut piece.items) { self.stow(it, true, None); }
        self.return_copies(&mut piece);
        let gain0 = self.sell_price_of(&piece);
        let mut ev = Ev { piece: Some(piece.clone()), gain: gain0, ..Default::default() };
        self.dispatch(Hook::Sold, &mut ev);
        let gain = if ev.gain.is_finite() { ev.gain.trunc().max(0.0) } else { 1.0 };
        self.add_funds(gain);
        self.stats.sells += 1;
        self.rc.sells += 1;
        self.check_item_merges(false);
        self.recompute();
        Ok(())
    }
}
