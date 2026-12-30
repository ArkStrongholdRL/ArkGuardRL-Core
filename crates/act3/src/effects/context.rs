//! Shared operations available to preparation handlers through effectsMeta.js ctx.
use crate::data::{BId, CId, IId};
use crate::ev::Ev;
use crate::game::{Dir, Game, Kind, Loc, Piece, Slot};
use crate::jsv;
use serde_json::{json, Value};

/// numbers or numeric strings of a blackboard (garrisons/meta.js num)
pub fn bnum(v: Option<&Value>, d: f64) -> f64 {
    match v {
        Some(Value::Number(n)) => { let x = n.as_f64().unwrap(); if x.is_finite() { x } else { d } }
        Some(Value::String(s)) if !s.trim().is_empty() => { let x = jsv::str_to_number(s); if x.is_finite() { x } else { d } }
        _ => d,
    }
}
/// builtinMeta int(v, d): Number.isFinite(v) ? trunc(v) : d (numbers only)
pub(super) fn bint(v: Option<&Value>, d: f64) -> f64 { match v.and_then(|x| x.as_f64()) { Some(x) if x.is_finite() => x.trunc(), _ => d } }
pub(super) fn ids(v: Option<&Value>) -> Vec<String> {
    let s = match v { Some(Value::String(s)) => s.clone(), Some(Value::Null) | None => String::new(), Some(x) => x.to_string() };
    s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// a board piece view: (uid, row, col, dir, id, kind)
#[derive(Clone, Copy, Debug)]
pub struct BView { pub uid: u32, pub r: i32, pub c: i32, pub dir: Dir, pub id: u16, pub kind: Kind }

/// ctx.modifyPrice(delta) on an onPrice event
pub fn modify_price(ev: &mut Ev, delta: f64) {
    if !delta.is_finite() { return; }
    let p = if ev.price.is_nan() { 0.0 } else { ev.price };
    ev.price = 0f64.max(p + delta);
}

impl Game<'_> {
    pub fn remove_effect(&mut self, id: &str) -> bool {
        match self.effects.iter().position(|e| e.get("id").and_then(|x| x.as_str()) == Some(id)) { Some(i) => { self.effects.remove(i); true } None => false }
    }
    /// ctx.addEffect(ref)
    pub fn add_effect(&mut self, r: serde_json::Map<String, Value>) {
        let id = match r.get("id").and_then(|x| x.as_str()) { Some(s) => s.to_string(), None => return };
        if let Some(e) = self.effects.iter_mut().find(|e| e.get("id").and_then(|x| x.as_str()) == Some(id.as_str())) { for (k, v) in r { e.insert(k, v); } return; }
        let mut e = serde_json::Map::new();
        e.insert("iconKind".into(), json!("choice"));
        e.insert("battle".into(), json!(true));
        for (k, v) in r { e.insert(k, v); }
        self.effects.push(e);
    }

    /// selfView: the live board / hand location of the source piece (with row/col on the board), else the piece itself
    pub(super) fn self_view(&self, p: &Piece) -> (Piece, Option<BView>) {
        if p.uid > 0 {
            if let Some(l) = self.find(p.uid) {
                let live = self.at(l).clone();
                if let Loc::Board(k) = l { let v = BView { uid: live.uid, r: k.0, c: k.1, dir: live.dir.unwrap_or(Dir::Right), id: live.id, kind: live.kind }; return (live, Some(v)); }
                return (live, None);
            }
        }
        (p.clone(), None)
    }
    pub fn board_views(&self) -> Vec<BView> {
        self.board.order().into_iter().map(|k| { let p = self.board.get(k).unwrap(); BView { uid: p.uid, r: k.0, c: k.1, dir: p.dir.unwrap_or(Dir::Right), id: p.id, kind: p.kind } }).collect()
    }
    fn piece_at_view(&self, r: i32, c: i32) -> Option<BView> { self.board_views().into_iter().find(|v| v.r == r && v.c == c) }
    /// frontPiece(ctx, p, k)
    pub(super) fn front_piece(&self, me: &BView, k: i32) -> Option<BView> { let (a, b) = me.dir.vec(); self.piece_at_view(me.r + a * k, me.c + b * k) }
    /// ctx.pieceBonds(uid, fallback): the live piece's bonds (own + morph), else the source's
    pub(crate) fn meta_bonds_uid(&self, uid: u32, fallback: Option<&Piece>) -> Vec<BId> {
        if let Some(p) = self.piece(uid) { if p.kind == Kind::Chess { return crate::bonds::piece_bonds(self.d, p); } return vec![]; }
        match fallback { Some(p) if p.uid == uid && p.kind == Kind::Chess => crate::bonds::piece_bonds(self.d, p), _ => vec![] }
    }
    /// builtinMeta.js mostBondMate: the living teammate with the most members of `bonds` together, ties at random on the meta
    /// stream (one draw even without a tie); None without a teammate (`mates`)
    pub(crate) fn most_bond_mate(&mut self, bonds: &[BId]) -> Option<usize> {
        let score = |m: &(usize, Vec<f64>)| -> f64 { bonds.iter().map(|&b| m.1[b as usize]).sum() };
        let best = self.mates.iter().map(score).fold(f64::NEG_INFINITY, f64::max);
        let pick: Vec<usize> = self.mates.iter().filter(|m| score(m) == best).map(|m| m.0).collect();
        self.rng_meta.pick_idx(pick.len()).map(|k| pick[k])
    }
    pub(super) fn bond_count(&self, b: BId) -> f64 { self.bonds[b as usize].map(|s| s.count).unwrap_or(0.0) }
    /// ctx.convertTempLayers(bondId, n): take up to n of the settle's temporary layers of a bond
    pub(super) fn convert_temp_layers(&mut self, bond: &str, n: f64) -> f64 {
        let bi = match self.d.bid(bond) { Some(b) => b, None => return 0.0 };
        let tl = match self.temp_layers.as_mut() { Some(t) => t, None => return 0.0 };
        let i = match tl.iter().position(|x| x.0 == bi) { Some(i) => i, None => return 0.0 };
        let have = tl[i].1;
        if !(have > 0.0) || !(n > 0.0) || !n.is_finite() { return 0.0; }
        let take = have.floor().min(n.floor());
        if !(take > 0.0) { return 0.0; }
        let left = have - take;
        if left > 0.0 { tl[i].1 = left; } else { tl.remove(i); }
        take
    }
    pub(super) fn add_all(&mut self, bonds: &[String], n: f64, ra: bool) -> f64 {
        if !(n > 0.0) { return 0.0; }
        let mut t = 0.0;
        for b in bonds { if let Some(bi) = self.d.bid(b) { t += self.add_layers(bi, n, ra, ""); } }
        t
    }
    pub(super) fn add_all_b(&mut self, bonds: &[BId], n: f64, ra: bool) -> f64 {
        if !(n > 0.0) { return 0.0; }
        let mut t = 0.0;
        for &b in bonds { t += self.add_layers(b, n, ra, ""); }
        t
    }
    pub fn counter(&self, k: &str) -> f64 { self.counters.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or(0.0) }
    pub fn set_counter(&mut self, k: &str, v: f64) { if v.is_finite() { self.counters.insert(k.to_string(), json!(v)); } }
    pub fn inc_counter(&mut self, k: &str, n: f64) -> f64 { let v = self.counter(k) + n; self.counters.insert(k.to_string(), json!(v)); v }
    /// ctx.incPieceCounter(uid, key): live piece, or the source copy a merge consumed during this dispatch
    pub(super) fn inc_piece_counter(&mut self, uid: u32, key: &str, src_piece: &Piece) -> f64 {
        if self.find(uid).is_some() { return self.bump_piece_round_count(uid, key, 1.0); }
        if src_piece.uid == uid && src_piece.merged_into.is_some() || self.merged_pieces.iter().any(|m| m.uid == uid) {
            if let Some(i) = self.merged_pieces.iter().position(|m| m.uid == uid) {
                let round = self.round;
                let mut p = self.merged_pieces[i].clone();
                let v = self.piece_round_count(&p, key) + 1.0;
                let fresh = !matches!(p.meta.get("round"), Some(rc) if rc.get("r").and_then(|x| x.as_f64()) == Some(round as f64));
                if fresh { p.meta.insert("round".into(), json!({"r": round, "n": {}})); }
                p.meta.get_mut("round").unwrap()["n"].as_object_mut().unwrap().insert(key.to_string(), json!(v));
                self.merged_pieces[i] = p;
                return v;
            }
        }
        0.0
    }
    pub(super) fn grant_free_refresh(&mut self, n: f64) -> i64 { let v = if n.is_finite() { n.trunc() } else { 0.0 }; if v > 0.0 { self.shop.free_refreshes += v as i64; } self.shop.free_refreshes }
    pub(super) fn add_pending_funds(&mut self, n: f64) -> f64 { let v = if n.is_finite() { n.trunc() } else { 0.0 }; if v > 0.0 { self.pending_funds += v; v } else { 0.0 } }
    /// ctx.grantChess(id, opts)
    /// ctx.grantChess (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn grant_chess(&mut self, c: CId, golden: bool, require_pool: bool, source: &str) -> Option<u32> { self.jsf_in(1, false); let r = self.grant_chess_js(c, golden, require_pool, source); self.jsf_out(1, false); r }
    fn grant_chess_js(&mut self, c: CId, golden: bool, require_pool: bool, source: &str) -> Option<u32> {
        if !self.alive { return None; }
        let id = if golden { self.d.golden_chess(c).unwrap_or(c) } else { c };
        let base = self.d.base_chess(id);
        // a pool chess needs a free copy (a 自选 piece: one of the seat's own stock — poolOf)
        if require_pool && self.pool_has(base) && self.pool_left(base) < 1 { return None; }
        self.acquire_chess(id, source, true, false)
    }
    /// ctx.grantItem(id, { requirePool })
    pub fn grant_item(&mut self, i: IId, require_pool: bool, source: &str) -> Option<u32> {
        if !self.alive { return None; }
        let defer = self.defer_item_merge > 0;
        self.acquire_item(i, source, false, defer, require_pool, false)
    }
    /// ctx.rollChess(opts) on rngMeta
    /// ctx.rollChess (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn roll_chess(&mut self, max_tier: i64, tier: Option<i64>, bond: Option<BId>, filter: Option<&dyn Fn(CId) -> bool>, ignore_counts: bool, tier_exempt: &[CId]) -> Option<CId> { self.jsf_in(1, false); let r = self.roll_chess_js(max_tier, tier, bond, filter, ignore_counts, tier_exempt); self.jsf_out(1, false); r }
    fn roll_chess_js(&mut self, max_tier: i64, tier: Option<i64>, bond: Option<BId>, filter: Option<&dyn Fn(CId) -> bool>, ignore_counts: bool, tier_exempt: &[CId]) -> Option<CId> {
        let d = self.d;
        let f = |c: CId| { if let Some(b) = bond { if !d.ch(c).bonds.contains(&b) { return false; } } filter.map(|f| f(c)).unwrap_or(true) };
        // eligible: pool entries, then tier-exempt extra entries
        let mut el: Vec<(CId, i64)> = vec![];
        for &c in &self.pool.order {
            let e = self.pool.entries[c as usize].unwrap();
            if !ignore_counts && e.left <= 0 { continue; }
            match tier { Some(t) => if e.tier != t { continue; }, None => if e.tier > max_tier { continue; } }
            if !f(c) { continue; }
            el.push((c, if ignore_counts { 1 } else { e.left }));
        }
        // the seat's 自选 stock (diyStockEntries) after the pool, under the same tier gate and filter
        for (c, left, et) in self.diy_stock_entries() {
            if !ignore_counts && left <= 0 { continue; }
            match tier { Some(t) => if et != t { continue; }, None => if et > max_tier { continue; } }
            if !f(c) { continue; }
            el.push((c, if ignore_counts { 1 } else { left }));
        }
        let mut seen: Vec<CId> = vec![];
        for &c in tier_exempt {
            if seen.contains(&c) { continue; }
            seen.push(c);
            let rec = d.ch(c);
            if rec.raw.get("recruitTierExempt").and_then(|x| x.as_bool()) != Some(true) || !rec.is_hidden || rec.is_golden || rec.is_diy || self.pool.has(c) || self.chess_excluded(c) { continue; }
            let left = d.pool_copies(c);
            let et = d.chess_tier(c);
            if !ignore_counts && left <= 0 { continue; }
            match tier { Some(t) => if et != t { continue; }, None => {} } // tierExempt bypasses maxTier only
            if !f(c) { continue; }
            el.push((c, if ignore_counts { 1 } else { left }));
        }
        let total: i64 = el.iter().map(|x| x.1).sum();
        if total <= 0 { return None; }
        let mut r = self.rng_meta.next() * total as f64;
        let mut got = el.last().unwrap().0;
        for &(c, n) in &el { r -= n as f64; if r < 0.0 { got = c; break; } }
        self.diy_drawn(Some(got), "grant");
        Some(got)
    }
    /// SharedItemPool.pick(rngMeta, ids, weights)
    fn item_pick_meta(&mut self, ids: &[IId], weights: Option<&[(IId, f64)]>) -> Option<IId> {
        let mut list: Vec<IId> = vec![];
        for &id in ids { if !list.contains(&id) && self.item_can_gain(id) { list.push(id); } }
        let pairs: Vec<(IId, f64)> = list.iter().map(|&id| (id, crate::game::item_w(&self.d.it(id).id) * match weights { Some(w) => { let x = w.iter().rev().find(|p| p.0 == id).map(|p| p.1).unwrap_or(0.0); if x.is_nan() { 0.0 } else { x.max(0.0) } } None => 1.0 })).collect();
        let total: f64 = pairs.iter().map(|p| p.1.max(0.0)).sum();
        if !(total > 0.0) { return None; }
        let mut r = self.rng_meta.next() * total;
        for &(id, w) in &pairs { r -= w.max(0.0); if r < 0.0 { return Some(id); } }
        pairs.last().map(|p| p.0)
    }
    fn shop_items_range(&self, lo: i64, hi: i64) -> Vec<IId> { let mut out = vec![]; for t in lo..=hi { if (0..7).contains(&t) { out.extend(self.d.shop_items_by_tier[t as usize].iter().copied()); } } out }
    /// Match.rollItemId({ pool, tier, maxTier, shopLevel, exclude })
    pub fn roll_item_id(&mut self, pool: Option<&str>, tier: Option<i64>, max_tier: i64, shop_level: i64, exclude: &[IId]) -> Option<IId> {
        let p = pool.and_then(|id| self.d.file("choices").and_then(|c| c.get("pools")).and_then(|ps| ps.get(id))).cloned();
        let also: Vec<IId> = p.as_ref().and_then(|p| p.get("also")).and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().and_then(|s| self.d.iid(s))).collect()).unwrap_or_default();
        let with_also = |list: Vec<IId>| { let mut out = list; for &id in &also { if !out.contains(&id) { out.push(id); } } out };
        let filt = |v: Vec<IId>| v.into_iter().filter(|id| !exclude.contains(id)).collect::<Vec<_>>();
        if let Some(p) = &p {
            if p.get("kind").and_then(|x| x.as_str()) == Some("equip") {
                if let Some(w) = p.get("weighted").and_then(|x| x.as_array()).filter(|a| !a.is_empty()) {
                    let mut pairs: Vec<(IId, f64)> = w.iter().filter_map(|x| { let a = x.as_array()?; let id = self.d.iid(a.first()?.as_str()?)?; if !self.item_can_gain(id) { return None; } Some((id, jsv::to_number(a.get(1)))) }).collect();
                    for &id in &also { if !pairs.iter().any(|x| x.0 == id) { pairs.push((id, 1.0)); } }
                    let ids: Vec<IId> = filt(pairs.iter().map(|x| x.0).collect());
                    return self.item_pick_meta(&ids, Some(&pairs));
                }
                if let Some(items) = p.get("items").and_then(|x| x.as_array()).filter(|a| !a.is_empty()) {
                    let list: Vec<IId> = items.iter().filter_map(|x| x.as_str().and_then(|s| self.d.iid(s))).collect();
                    let ids = filt(with_also(list));
                    return self.item_pick_meta(&ids, None);
                }
                let list = if let Some(ts) = p.get("tiers").and_then(|x| x.as_array()).filter(|a| !a.is_empty()) {
                    let mut v = vec![]; for t in ts { if let Some(t) = t.as_i64() { if (0..7).contains(&t) { v.extend(self.d.shop_items_by_tier[t as usize].iter().copied()); } } } v
                } else { let hi = if p.get("maxTier").and_then(|x| x.as_str()) == Some("shopLevel") { 1.max(6.min(shop_level)) } else { 6 }; self.shop_items_range(1, hi) };
                let ids = filt(with_also(list));
                return self.item_pick_meta(&ids, None);
            }
        }
        let list = match tier { Some(t) => self.shop_items_range(t, t), None => self.shop_items_range(1, 1.max(6.min(max_tier))) };
        let ids = filt(list);
        self.item_pick_meta(&ids, None)
    }
    /// Match.rollPool(poolId, { shopLevel }) → (chess?, id, golden)
    /// ctx.rollPool → Match.rollPool (the JS frame it is, for games.json diy.draws: crate::diy::Game::jsf)
    pub fn roll_pool(&mut self, pool_id: &str) -> Option<(Kind, u16, bool)> { self.jsf_in(2, false); let r = self.roll_pool_js(pool_id); self.jsf_out(2, false); r }
    fn roll_pool_js(&mut self, pool_id: &str) -> Option<(Kind, u16, bool)> {
        let p = self.d.file("choices").and_then(|c| c.get("pools")).and_then(|ps| ps.get(pool_id)).filter(|v| v.is_object()).cloned()?;
        let lvl = 1.max(6.min(self.shop.level));
        let kind = p.get("kind").and_then(|x| x.as_str()).unwrap_or("");
        if self.defer_draw(match kind {
            "equip" => crate::game::Draw::Items(1),
            "chess" => crate::game::Draw::Chess(1),
            _ => return None,
        }) { return None; }
        if kind == "equip" { return self.roll_item_id(Some(pool_id), None, 6, lvl, &[]).map(|i| (Kind::Item, i, false)); }
        if kind != "chess" { return None; }
        let free = |g: &Game, id: &str| -> Option<CId> {
            let c = g.d.cid(id)?;
            if g.chess_excluded(c) { return None; }
            let base = g.d.base_chess(c);
            if !g.pool.has(base) || g.pool.left(base) > 0 { Some(c) } else { None }
        };
        let id: Option<CId> = if let Some(w) = p.get("weighted").and_then(|x| x.as_array()).filter(|a| !a.is_empty()) {
            let pairs: Vec<(CId, f64)> = w.iter().filter_map(|x| { let a = x.as_array()?; let c = free(self, a.first()?.as_str()?)?; Some((c, jsv::to_number(a.get(1)))) }).collect();
            if pairs.is_empty() { None } else { crate::waves::weighted_pick(&mut self.rng_meta, &pairs) }
        } else if let Some(items) = p.get("items").and_then(|x| x.as_array()).filter(|a| !a.is_empty()) {
            let list: Vec<CId> = items.iter().filter_map(|x| x.as_str().and_then(|s| free(self, s))).collect();
            if list.is_empty() { None } else { let i = (self.rng_meta.next() * list.len() as f64).floor() as usize; Some(list[i]) }
        } else {
            let max_tier = if p.get("maxTier").and_then(|x| x.as_str()) == Some("shopLevel") { lvl } else { jsv::int_of(p.get("maxTier")).unwrap_or(6) };
            let min_tier = jsv::int_of(p.get("minTier")).unwrap_or(1);
            let bond = p.get("bond").and_then(|x| x.as_str()).and_then(|s| self.d.bid(s));
            let tier = jsv::int_of(p.get("tier"));
            let d = self.d;
            let f = move |c: CId| d.chess_tier(c) >= min_tier && bond.map(|b| d.ch(c).bonds.contains(&b)).unwrap_or(true);
            // the seat's 自选 stock joins the shared-pool draw, its bonds read through the seat's view
            let extra = self.diy_stock_entries();
            let id = self.pool.roll_ex(&mut self.rng_meta, max_tier, tier, Some(&f), &extra);
            self.diy_drawn(id, "grant");
            id
        };
        let id = id?;
        let golden = jsv::truthy(p.get("golden"));
        Some((Kind::Chess, if golden { self.d.golden_chess(id).unwrap_or(id) } else { id }, golden))
    }
    /// ctx.offerChess(ids, opts): label is not traced; source defaults to the dispatch source's key
    pub(super) fn offer_chess(&mut self, ids: Option<Vec<CId>>, source: &str, tier: Option<i64>, picks: Option<i64>) -> bool { self.push_reward_offer(source, tier, ids, None, picks) }
    /// ctx.destroyPiece(uid)
    pub fn destroy_piece(&mut self, uid: u32) -> bool {
        let l = match self.find(uid) { Some(l) => l, None => return false };
        let mut p = self.detach(l);
        if p.kind == Kind::Chess {
            self.remove_tokens_of(p.uid);
            let mut lost = vec![];
            for it in std::mem::take(&mut p.items) { let c = it.clone(); if self.stow(it, true, None).is_none() { lost.push(c); } }
            self.return_copies(&mut p);
            self.check_item_merges(false);
            for it in lost { self.release_item_stock(&it); }
        } else if p.kind == Kind::Item { self.release_item_stock(&p); }
        self.recompute();
        true
    }
    /// ctx.unequipDirect(uid)
    pub(super) fn unequip_direct(&mut self, uid: u32) -> bool {
        let l = match self.find(uid) { Some(l @ Loc::Equipped { .. }) if self.at(l).kind == Kind::Item => l, _ => return false };
        let p = self.detach(l);
        if self.stow(p, true, None).is_none() { return false; }
        self.recompute();
        true
    }
    /// PlayerAcquire.upgradeItem (in place, needs a free second copy)
    pub fn upgrade_item(&mut self, uid: u32) -> bool {
        let id = match self.piece(uid) { Some(p) if p.kind == Kind::Item => p.id, _ => return false };
        let rec = self.d.it(id);
        if rec.is_golden { return false; }
        let r = &rec.raw;
        let g = r.get("upgradeChessId").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).or_else(|| r.get("goldenId").and_then(|x| x.as_str()).filter(|s| !s.is_empty())).and_then(|s| self.d.iid(s));
        let g = match g { Some(g) => g, None => return false };
        if self.item_left(id) < 1.0 { return false; }
        self.piece_mut(uid).unwrap().id = g;
        self.recompute();
        true
    }
    /// ctx.setShopSlot(i, slot)
    pub(crate) fn set_shop_slot(&mut self, i: usize, slot: Option<(Kind, u16, Option<f64>, Option<bool>)>) -> bool {
        if i >= self.shop.slots.len() { return false; }
        let (kind, id, price, frozen) = match slot { None => { self.shop.slots[i] = None; return true; } Some(s) => s };
        if kind == Kind::Chess && self.chess_excluded(id) { return false; }
        let base_price = match price { Some(p) if p.is_finite() => p.trunc().max(0.0), _ => if kind == Kind::Chess { self.d.chess_price(id) } else { self.d.item_price(id) } };
        let fz = frozen.unwrap_or(self.shop.frozen);
        self.shop.slots[i] = Some(Slot { kind, id, base_price, quoted: false, frozen: fz, sold: false });
        true
    }
}
