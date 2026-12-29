//! server/match/player/acquire.js
use crate::data::{CId, IId};
use crate::ev::{Ev, Hook};
use crate::game::{in_field, Dir, Game, HAND_SIZE, Holder, Key, Kind, Loc, Offer, OfferSlot, Piece};
use serde_json::{json, Value};

impl<'d> Game<'d> {
    pub fn count_copies(&self, base: CId) -> i64 {
        let mut n = 0;
        for l in self.chess_locations() { let p = self.at(l); if !self.d.ch(p.id).is_golden && self.d.base_chess(p.id) == base { n += 1; } }
        n
    }
    pub fn completes_chess_merge(&self, c: CId) -> bool {
        let rec = self.d.ch(c);
        if rec.is_golden { return false; }
        let need = self.d.merge_count(c);
        if !(need > 1) || self.d.golden_chess(c).is_none() { return false; }
        self.count_copies(self.d.base_chess(c)) + 1 >= need
    }
    pub fn chess_excluded(&self, c: CId) -> bool {
        if !self.d.regulation_bond_draw() { return false; }
        let mut off = vec![false; self.d.bonds.len()];
        for b in self.disabled_bonds.iter().chain(self.static_inactive_bonds.iter()) { off[*b as usize] = true; }
        self.d.bonds_exclude(c, &off)
    }
    /// acquireChess → uid of the owned piece (the elite after a merge)
    /// acquireChess (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn acquire_chess(&mut self, c: CId, source: &str, from_pool: bool, silent: bool) -> Option<u32> { self.jsf_in(1, false); let r = self.acquire_chess_js(c, source, from_pool, silent); self.jsf_out(1, false); r }
    fn acquire_chess_js(&mut self, c: CId, source: &str, from_pool: bool, silent: bool) -> Option<u32> {
        let rec = self.d.ch(c);
        // a 自选 slot is only ever this seat's own pick (a slot it has not filled has no body to gain)
        if self.diy_unfilled(c) || self.bond_choice.as_ref().map(|x| x.1.is_none()).unwrap_or(false) || self.chess_excluded(c) { return None; }
        let base = self.d.base_chess(c);
        let need = if rec.is_golden { self.d.golden_copies() } else { 1 };
        // the shared pool, or the seat's stock of a brought 自选 piece (poolOf)
        let taken = if from_pool { self.pool_take(base, need as f64, true) } else { 0 };
        let mut piece = self.new_piece(Kind::Chess, c);
        piece.pool_copies = taken;
        self.rc.gained_chess += 1;
        let snapshot = piece.clone();
        let owned = if !rec.is_golden && self.completes_chess_merge(c) {
            self.merge_chess(base, Some(piece))?
        } else {
            let uid = piece.uid;
            self.stow(piece, true, None);
            uid
        };
        self.recompute();
        let _ = snapshot; // onTraitGain: no operator traits in the official data
        if !silent {
            let p = self.piece(owned).cloned();
            let mut ev = Ev { piece: p, kind: Some("chess"), source: Some(source.to_string()), ..Default::default() };
            self.dispatch(Hook::Gain, &mut ev);
        }
        self.recompute();
        Some(owned)
    }
    /// _mergeChess(baseId, incoming) → elite uid
    /// _mergeChess (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn merge_chess(&mut self, base: CId, incoming: Option<Piece>) -> Option<u32> { self.jsf_in(1, false); let r = self.merge_chess_js(base, incoming); self.jsf_out(1, false); r }
    fn merge_chess_js(&mut self, base: CId, incoming: Option<Piece>) -> Option<u32> {
        let need = self.d.merge_count(base);
        let golden = self.d.golden_chess(base);
        if !(need > 1) || golden.is_none() { return None; }
        let golden = golden.unwrap();
        let locs: Vec<Loc> = self.chess_locations().into_iter().filter(|l| { let p = self.at(*l); !self.d.ch(p.id).is_golden && self.d.base_chess(p.id) == base }).collect();
        // consumed: the incoming first, then temp, hand, board
        let mut consumed: Vec<(Option<Loc>, u32)> = vec![];
        if let Some(p) = &incoming { consumed.push((None, p.uid)); }
        for l in &locs { if consumed.len() as i64 >= need { break; } consumed.push((Some(*l), self.at(*l).uid)); }
        if (consumed.len() as i64) < need { return None; }
        let mut copies = 0i64;
        let mut items: Vec<Piece> = vec![];
        let mut pieces: Vec<(Piece, Option<Key>)> = vec![];
        let mut incoming = incoming;
        // detach in order; board keys stay valid as we detach by key, hand/temp by index (unaffected by other detaches)
        for (loc, _uid) in &consumed {
            let mut p = match loc { None => incoming.take().unwrap(), Some(l) => self.detach(*l) };
            copies += p.pool_copies;
            self.remove_tokens_of(p.uid);
            items.extend(std::mem::take(&mut p.items));
            let key = if let Some(Loc::Board(k)) = loc { Some(*k) } else { None };
            pieces.push((p, key));
        }
        copies += self.pool_take(base, 0.max(self.d.golden_copies() - copies) as f64, true);
        let mut elite = self.new_piece(Kind::Chess, golden);
        elite.pool_copies = copies;
        carry_sell_price(&mut elite, pieces.iter().map(|x| &x.0), self.d.sell_price(golden));
        let elite_uid = elite.uid;
        for (i, (p, _)) in pieces.iter_mut().enumerate() { if consumed[i].0.is_some() { p.merged_into = Some(elite_uid); } }
        // deployed copies whose tile is now free
        let projecting = self.live.is_some_and(|v| v.projecting);
        let mut deployed: Vec<_> = pieces.iter().filter_map(|(p, k)| {
            k.filter(|k| !self.board.has(*k)).map(|k| (k, p.dir))
        }).collect();
        // Keep the reference order internally. The live projection withholds
        // the destination if more than one occupied tile could survive.
        deployed.sort_by_key(|(k, _)| (k.1, std::cmp::Reverse(k.0)));
        let tile = deployed.into_iter().find(|(k, _)| in_field(k.0, k.1) && self.legal(&elite, k.0, k.1, None));
        let where_ = if let Some((k, dir)) = tile {
            elite.dir = if projecting { dir } else { dir.or(Some(Dir::Right)) };
            self.board.set(k, elite);
            "board"
        } else { self.stow(elite, true, None).unwrap_or("temp") };
        for it in items { self.stow(it, true, None); }
        self.check_item_merges(false);
        if where_ == "board" { self.grant_tokens_for(elite_uid); }
        self.stats.merges += 1;
        self.push_reward_offer("merge", None, None, None, None);
        let ev_piece = self.piece(elite_uid).cloned();
        let mut ev = Ev { kind: Some("chess"), piece: ev_piece, base_id: Some(base), consumed: consumed.iter().map(|x| x.1).collect(), area: Some(where_), ..Default::default() };
        self.merged_pieces = pieces.into_iter().map(|x| x.0).collect();
        self.dispatch(Hook::Merge, &mut ev);
        Some(elite_uid)
    }
    /// promote(piece)
    pub fn promote(&mut self, uid: u32) -> bool {
        let (id, pc) = match self.piece(uid) { Some(p) if p.kind == Kind::Chess && !self.d.ch(p.id).is_golden => (p.id, p.pool_copies), _ => return false };
        let golden = match self.d.golden_chess(id) { Some(g) => g, None => return false };
        let base = self.d.base_chess(id);
        let extra = 0.max(self.d.golden_copies() - pc);
        let t = self.pool_take(base, extra as f64, true);
        { let p = self.piece_mut(uid).unwrap(); p.pool_copies = pc + t; p.id = golden; }
        self.recompute();
        if matches!(self.find(uid), Some(Loc::Board(_))) { self.grant_tokens_for(uid); }
        true
    }
    pub(crate) fn defer_offer(&mut self, source: &str, tier: Option<i64>, picks: Option<i64>) -> bool {
        if !self.live.is_some_and(|v| v.projecting) { return false; }
        self.push_reward_offer(source, tier, None, None, picks);
        true
    }
    /// pushRewardOffer(source, { tier, ids, label, picks })
    /// pushRewardOffer (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn push_reward_offer(&mut self, source: &str, tier: Option<i64>, ids: Option<Vec<CId>>, label: Option<String>, picks: Option<i64>) -> bool { self.jsf_in(1, false); let r = self.push_reward_offer_js(source, tier, ids, label, picks); self.jsf_out(1, false); r }
    fn push_reward_offer_js(&mut self, source: &str, tier: Option<i64>, ids: Option<Vec<CId>>, label: Option<String>, picks: Option<i64>) -> bool {
        let (count, tier_offset, max_tier, price) = self.d.reward_offer();
        let t = tier.unwrap_or_else(|| (self.shop.level + tier_offset).min(max_tier));
        if ids.is_none() && self.live.is_some_and(|v| v.projecting) {
            // The queue entry is known. Never fabricate its cards or advance the game RNG.
            self.offers.push(Offer { tier: Some(t), source: source.into(), label, slots: vec![],
                picks, taken: 0, due: self.temp_due_now() });
            return true;
        }
        let list: Vec<CId> = match ids {
            Some(ids) => { let mut v: Vec<CId> = vec![]; for id in ids { if !v.contains(&id) && !self.chess_excluded(id) { v.push(id); } } v }
            None => {
                let mut list: Vec<CId> = vec![];
                for _ in 0..count {
                    let mut id = None;
                    let mut tt = t;
                    while tt >= 1 && id.is_none() {
                        let l2 = list.clone();
                        let f = move |c: CId| !l2.contains(&c);
                        // the seat's 自选 stock joins (diyStockEntries: copies left, the reward's own tier)
                        let extra = self.diy_stock_entries();
                        id = self.pool.roll_ex(&mut self.rng_shop, 6, Some(tt), Some(&f), &extra);
                        self.diy_drawn(id, "reward");
                        tt -= 1;
                    }
                    if let Some(id) = id { list.push(id); }
                }
                list
            }
        };
        if list.is_empty() { return false; }
        let slots: Vec<OfferSlot> = list.iter().take(6).map(|&id| OfferSlot { kind: Kind::Chess, id, price, sold: false }).collect();
        let picks = match picks { Some(p) if p > 1 => Some(p.min(slots.len() as i64)), _ => None };
        let due = self.temp_due_now();
        self.offers.push(Offer { tier: Some(t), source: source.to_string(), label: label.filter(|s| !s.is_empty()), slots, picks, taken: 0, due });
        true
    }
    /// pushItemOffer(ids, …)
    pub fn push_item_offer(&mut self, ids: &[IId], source: &str, tier: Option<i64>, label: Option<String>, picks: Option<i64>) -> bool {
        let mut list: Vec<IId> = vec![];
        for &id in ids { if !list.contains(&id) && self.item_can_gain(id) { list.push(id); } }
        list.truncate(6);
        if list.is_empty() { return false; }
        let slots: Vec<OfferSlot> = list.iter().map(|&id| OfferSlot { kind: Kind::Item, id, price: 0.0, sold: false }).collect();
        let picks = match picks { Some(p) if p > 1 => Some(p.min(slots.len() as i64)), _ => None };
        let due = self.temp_due_now();
        self.offers.push(Offer { tier, source: source.to_string(), label: label.filter(|s| !s.is_empty()), slots, picks, taken: 0, due });
        true
    }
    fn item_upgrade_num(&self, id: IId) -> i64 { crate::jsv::int_of(self.d.it(id).raw.get("upgradeNum")).unwrap_or(self.d.item_merge_count()) }
    fn item_golden_of(&self, id: IId) -> Option<IId> {
        let r = &self.d.it(id).raw;
        let g = r.get("upgradeChessId").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).or_else(|| r.get("goldenId").and_then(|x| x.as_str()).filter(|s| !s.is_empty()));
        g.and_then(|g| self.d.iid(g))
    }
    /// _itemMergeable
    pub fn item_mergeable(&self, id: IId) -> bool {
        let rec = self.d.it(id);
        if rec.is_golden || rec.item_type != "EQUIP" || !crate::jsv::truthy(rec.raw.get("mergeable")) { return false; }
        let n = self.item_upgrade_num(id);
        if !(n > 1 && n < 100) { return false; }
        self.item_golden_of(id).is_some()
    }
    /// _itemLocations(id): temp, hand, equipped (allChess order)
    pub fn item_locations(&self, id: IId) -> Vec<Loc> {
        let mut out = vec![];
        for i in 0..self.temp.len() { if let Some(p) = &self.temp[i] { if p.kind == Kind::Item && p.id == id { out.push(Loc::Temp(i)); } } }
        for i in 0..HAND_SIZE { if let Some(p) = &self.hand[i] { if p.kind == Kind::Item && p.id == id { out.push(Loc::Hand(i)); } } }
        for h in self.all_chess() {
            let hl = self.find(h).unwrap();
            let holder = match hl { Loc::Hand(i) => Holder::Hand(i), Loc::Temp(i) => Holder::Temp(i), Loc::Board(k) => Holder::Board(k), _ => continue };
            for (k, it) in self.at(hl).items.iter().enumerate() { if it.id == id { out.push(Loc::Equipped { holder, idx: k }); } }
        }
        out
    }
    pub fn completes_item_merge(&self, id: IId) -> bool {
        if !self.item_mergeable(id) { return false; }
        self.item_locations(id).len() as i64 + 1 >= self.item_upgrade_num(id)
    }
    // ---- SharedItemPool (held from this player's pieces, and in co-op the teammates': mates_items)
    pub fn item_need(&self, id: IId) -> i64 { if self.d.it(id).is_golden { 2 } else { 1 } }
    pub fn item_held(&self, id: IId) -> i64 {
        let base = self.d.it(id).base;
        let mut n = 0;
        let mut see = |p: &Piece| {
            if p.kind == Kind::Item && self.d.it(p.id).base == base { n += self.item_need(p.id); }
            for it in &p.items { if self.d.it(it.id).base == base { n += self.item_need(it.id); } }
        };
        for p in self.hand.iter().flatten() { see(p); }
        for p in self.temp.iter().flatten() { see(p); }
        for x in &self.board.v { see(&x.1); }
        n + self.mates_items.get(base as usize).copied().unwrap_or(0)
    }
    /// add the copies of every item this seat holds to `n`, per base item (by its index)
    pub fn add_items_held(&self, n: &mut [i64]) {
        let mut see = |p: &Piece| { if p.kind == Kind::Item { if let Some(x) = n.get_mut(self.d.it(p.id).base as usize) { *x += self.item_need(p.id); } } };
        for p in self.hand.iter().chain(self.temp.iter()).flatten().chain(self.board.v.iter().map(|x| &x.1)) { see(p); for it in &p.items { see(it); } }
    }
    pub fn item_left(&self, id: IId) -> f64 { match self.d.item_pool_copies(id) { None => f64::INFINITY, Some(cap) => ((cap - self.item_held(id)) as f64).max(0.0) } }
    pub fn item_can_gain(&self, id: IId) -> bool { self.item_left(id) >= self.item_need(id) as f64 }
    /// releaseItemStock
    pub fn release_item_stock(&mut self, p: &Piece) -> i64 {
        if p.kind != Kind::Item { return 0; }
        let need = self.item_need(p.id) as f64;
        self.item_debt.repay(self.d, p.id, need)
    }
    /// acquireItem → uid
    pub fn acquire_item(&mut self, id: IId, source: &str, silent: bool, defer_merge: bool, require_pool: bool, displayed: bool) -> Option<u32> {
        let unlimited_gift = !require_pool && self.d.is_unlimited_gift_item(id);
        let left_before = self.item_left(id);
        let need = self.item_need(id);
        if !unlimited_gift && !displayed && !self.item_can_gain(id) { return None; }
        // An unidentified operator may already wear the other copy. Leave
        // the destination to observation without creating a speculative item.
        if self.live.is_some_and(|v| v.projecting && v.unread_carrier)
            && !defer_merge && self.item_mergeable(id) && !self.completes_item_merge(id)
        {
            let slot = self.hand_slot(Kind::Item);
            self.live.as_mut().unwrap().unknown_rack = slot;
            return None;
        }
        let mut piece = self.new_piece(Kind::Item, id);
        if defer_merge {
            piece.defer_merge = true;
            if self.d.it(id).raw.get("canFuse").and_then(|x| x.as_bool()) == Some(true) { piece.pending_fusion = true; }
        }
        let fusion = if defer_merge { None } else { self.item_fusion_partner(id) };
        let mut uid = piece.uid;
        let mut incoming_for_fusion = None;
        if fusion.is_none() && !defer_merge && self.completes_item_merge(id) {
            uid = self.merge_item(id, Some(piece))?;
        } else if fusion.is_none() {
            self.stow(piece, true, None);
        } else {
            incoming_for_fusion = Some(piece);
        }
        if displayed && !unlimited_gift {
            let shortfall = if left_before == f64::INFINITY { 0.0 } else { (need as f64 - left_before).max(0.0) };
            if shortfall > 0.0 { self.item_debt.owe(self.d, id, shortfall); }
        }
        if let Some(partner) = fusion { uid = self.fuse_item(incoming_for_fusion.unwrap(), partner); }
        self.recompute();
        if !silent {
            let p = self.piece(uid).cloned();
            let mut ev = Ev { piece: p, kind: Some("item"), source: Some(source.to_string()), ..Default::default() };
            self.dispatch(Hook::Gain, &mut ev);
        }
        Some(uid)
    }
    fn item_fusion_partner(&self, id: IId) -> Option<Loc> {
        let r = &self.d.it(id).raw;
        if r.get("canFuse").and_then(|x| x.as_bool()) != Some(true) { return None; }
        let fw = self.d.iid(r.get("fuseWith").and_then(|x| x.as_str())?)?;
        let res = self.d.iid(r.get("fuseResult").and_then(|x| x.as_str())?)?;
        if self.d.it(res).item_type != "EQUIP" || !self.item_can_gain(res) { return None; }
        self.item_locations(fw).into_iter().find(|l| !self.at(*l).defer_merge)
    }
    /// _fuseItem(incoming, partner) → result uid
    fn fuse_item(&mut self, incoming: Piece, partner: Loc) -> u32 {
        let res = self.d.iid(self.d.it(incoming.id).raw["fuseResult"].as_str().unwrap()).unwrap();
        let partner_holder = if let Loc::Equipped { holder, .. } = partner { Some(self.holder(holder).uid) } else { None };
        let p2 = self.detach(partner);
        let out = self.new_piece(Kind::Item, res);
        let out_uid = out.uid;
        self.stow(out, true, None);
        self.release_item_stock(&incoming);
        self.release_item_stock(&p2);
        for (it, holder) in [(incoming.clone(), None), (p2.clone(), partner_holder)] {
            let mut ev = Ev { item: Some(it.clone()), holder_uid: holder, reason: "fuse".into(), ..Default::default() };
            self.dispatch_item(&it, holder, Hook::Destroy, &mut ev);
        }
        self.stats.item_merges += 1;
        let p = self.piece(out_uid).cloned();
        let mut ev = Ev { kind: Some("item"), piece: p, item_id: Some(incoming.id), consumed: vec![incoming.uid, p2.uid], ..Default::default() };
        self.dispatch(Hook::Merge, &mut ev);
        out_uid
    }
    /// _mergeItem(itemId, incoming) → golden uid
    pub fn merge_item(&mut self, id: IId, incoming: Option<Piece>) -> Option<u32> {
        let need = self.item_upgrade_num(id);
        let locs = self.item_locations(id);
        let mut consumed: Vec<(Option<Loc>, u32)> = vec![];
        if let Some(p) = &incoming { consumed.push((None, p.uid)); }
        for l in &locs { if consumed.len() as i64 >= need { break; } consumed.push((Some(*l), self.at(*l).uid)); }
        if (consumed.len() as i64) < need { return None; }
        // detach located copies (re-find each by uid: equipped indices shift as items are removed)
        for (l, uid) in &consumed { if l.is_some() { if let Some(l2) = self.find(*uid) { self.detach(l2); } } }
        let g = self.item_golden_of(id)?;
        let golden = self.new_piece(Kind::Item, g);
        let guid = golden.uid;
        self.stow(golden, true, None);
        self.stats.item_merges += 1;
        let p = self.piece(guid).cloned();
        let mut ev = Ev { kind: Some("item"), piece: p, item_id: Some(id), consumed: consumed.iter().map(|x| x.1).collect(), ..Default::default() };
        self.dispatch(Hook::Merge, &mut ev);
        Some(guid)
    }
    fn clear_deferred_item_marks(&mut self) {
        for p in self.hand.iter_mut().chain(self.temp.iter_mut()).flatten() { if p.kind == Kind::Item { p.defer_merge = false; } }
        for (_, p) in self.board.v.iter_mut() { for it in p.items.iter_mut() { it.defer_merge = false; } }
        for p in self.hand.iter_mut().chain(self.temp.iter_mut()).flatten() { if p.kind == Kind::Chess { for it in p.items.iter_mut() { it.defer_merge = false; } } }
    }
    /// _fusePending
    fn fuse_pending(&mut self) -> bool {
        let mut pending: Vec<u32> = vec![];
        let take = |p: &Piece, out: &mut Vec<u32>| if p.kind == Kind::Item && p.pending_fusion && !p.defer_merge { out.push(p.uid); };
        for p in self.temp.iter().flatten() { take(p, &mut pending); }
        for p in self.hand.iter().flatten() { take(p, &mut pending); }
        for h in self.all_chess() { for it in &self.piece(h).unwrap().items.clone() { take(it, &mut pending); } }
        for uid in pending {
            let (pf, dm, id) = match self.piece(uid) { Some(p) => (p.pending_fusion, p.defer_merge, p.id), None => continue };
            if !pf || dm { continue; }
            let r = &self.d.it(id).raw;
            let fw = r.get("fuseWith").and_then(|x| x.as_str()).and_then(|s| self.d.iid(s));
            let fr = r.get("fuseResult").and_then(|x| x.as_str()).and_then(|s| self.d.iid(s));
            if r.get("canFuse").and_then(|x| x.as_bool()) != Some(true) || fw.is_none() || fr.is_none() { self.piece_mut(uid).unwrap().pending_fusion = false; continue; }
            let res = fr.unwrap();
            if self.d.it(res).item_type != "EQUIP" { self.piece_mut(uid).unwrap().pending_fusion = false; continue; }
            if !self.item_can_gain(res) { continue; }
            let self_loc = match self.find(uid) { Some(l) => l, None => continue };
            let partner = self.item_locations(fw.unwrap()).into_iter().find(|l| { let q = self.at(*l); q.uid != uid && !q.defer_merge });
            let partner = match partner { Some(p) => p, None => continue };
            let partner_uid = self.at(partner).uid;
            let h_self = if let Loc::Equipped { holder, .. } = self_loc { Some(self.holder(holder).uid) } else { None };
            let h_partner = if let Loc::Equipped { holder, .. } = partner { Some(self.holder(holder).uid) } else { None };
            let piece = self.detach(self_loc);
            let pnow = match self.find(partner_uid) { Some(l) => l, None => { self.stow(piece, true, None); continue; } };
            let partner_piece = self.detach(pnow);
            let out = self.new_piece(Kind::Item, res);
            let ouid = out.uid;
            self.stow(out, true, None);
            self.release_item_stock(&piece);
            self.release_item_stock(&partner_piece);
            for (it, h) in [(piece.clone(), h_self), (partner_piece.clone(), h_partner)] {
                let mut ev = Ev { item: Some(it.clone()), holder_uid: h, reason: "fuse".into(), ..Default::default() };
                self.dispatch_item(&it, h, Hook::Destroy, &mut ev);
            }
            self.stats.item_merges += 1;
            let p = self.piece(ouid).cloned();
            let mut ev = Ev { kind: Some("item"), piece: p, item_id: Some(piece.id), consumed: vec![piece.uid, partner_piece.uid], ..Default::default() };
            self.dispatch(Hook::Merge, &mut ev);
            return true;
        }
        false
    }
    /// checkItemMerges({ releaseDeferred })
    pub fn check_item_merges(&mut self, release_deferred: bool) {
        if release_deferred { self.clear_deferred_item_marks(); }
        let limit = HAND_SIZE + self.temp.len() + self.all_chess().iter().map(|u| self.piece(*u).unwrap().items.len()).sum::<usize>();
        for _ in 0..limit {
            if self.fuse_pending() { continue; }
            let mut counts: Vec<(IId, i64)> = vec![];
            let mut scan = |g: &Game, p: &Piece| if p.kind == Kind::Item && g.item_mergeable(p.id) { if let Some(x) = counts.iter_mut().find(|x| x.0 == p.id) { x.1 += 1; } else { counts.push((p.id, 1)); } };
            for p in self.hand.iter().flatten() { scan(self, p); }
            for p in self.temp.iter().flatten() { scan(self, p); }
            for h in self.all_chess() { for it in &self.piece(h).unwrap().items { scan(self, it); } }
            let mut did = false;
            for (id, n) in counts {
                if n >= self.item_upgrade_num(id) { if self.merge_item(id, None).is_some() { did = true; } break; }
            }
            if !did { return; }
        }
    }
}

/// acquire.js carrySellPrice
fn carry_sell_price<'a>(elite: &mut Piece, copies: impl Iterator<Item = &'a Piece>, table: f64) {
    let mut best: Option<&Piece> = None;
    for p in copies {
        if let Some(n) = p.meta.get("sellPrice").and_then(|x| x.as_f64()) {
            if n.is_finite() && best.map(|b| n > b.meta["sellPrice"].as_f64().unwrap()).unwrap_or(true) { best = Some(p); }
        }
    }
    let b = match best { Some(b) => b, None => return };
    let sp = b.meta["sellPrice"].as_f64().unwrap();
    if !(sp > table) { return; }
    elite.meta.insert("sellPrice".into(), json!(sp.trunc()));
    if let Some(sb) = b.meta.get("sellBonus").and_then(|x| x.as_f64()) { if sb.is_finite() { elite.meta.insert("sellBonus".into(), json!(sb)); } }
    if crate::jsv::truthy(b.meta.get("sellFixed")) { elite.meta.insert("sellFixed".into(), Value::Bool(true)); }
}
