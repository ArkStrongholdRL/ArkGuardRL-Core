//! server/match/player/pieces.js
use super::free_slot;
use crate::data::CId;
use crate::game::{Dir, Game, HAND_SIZE, Holder, Key, Kind, Loc, Piece, TEMP_SIZE};
use serde_json::json;
use std::collections::BTreeMap;

impl<'d> Game<'d> {
    /// handSlot(kind): free slot in the card's own row (equipment row for items)
    pub fn hand_slot(&self, kind: Kind) -> Option<usize> {
        if kind == Kind::Item { free_slot(&self.temp[..TEMP_SIZE.min(self.temp.len())]) } else { free_slot(&self.hand) }
    }
    /// itemCards(): unequipped item cards, hand then temp
    pub fn item_cards(&self) -> Vec<&Piece> { self.hand.iter().chain(self.temp.iter()).filter_map(|p| p.as_ref()).filter(|p| p.kind == Kind::Item).collect() }
    /// _stowSplit
    pub fn stow(&mut self, p: Piece, allow_temp: bool, prefer_idx: Option<usize>) -> Option<&'static str> {
        let item = p.kind == Kind::Item;
        let size = if item { TEMP_SIZE } else { HAND_SIZE };
        let row_free = |g: &Game, i: usize| if item { g.temp.get(i).map(|x| x.is_none()).unwrap_or(true) } else { g.hand[i].is_none() };
        let i = match prefer_idx { Some(pi) if pi < size && row_free(self, pi) => Some(pi), _ => self.hand_slot(p.kind) };
        if let Some(i) = i {
            if item { self.put_temp(i, p); } else { let uid = p.uid; self.hand[i] = Some(p); self.temp_due_delete(uid); }
            return Some(if item { "temp" } else { "hand" });
        }
        if !allow_temp { return None; }
        let at = TEMP_SIZE.max(self.temp.len());
        self.put_temp(at, p);
        Some("temp")
    }
    /// _fillSplitHand
    pub fn fill_split_hand(&mut self) -> i64 {
        let mut moved = 0;
        let mut j = TEMP_SIZE;
        while j < self.temp.len() {
            if let Some(p) = &self.temp[j] {
                let kind = p.kind;
                // SH_OVERFLOW_STAY=1 (winpc live 12-15 m08 R13 and 22:52 R13): the real game leaves an overflow item outside
                // when the equipment row frees a slot; it is gone at the end of the prep. Operators still refill.
                if kind == Kind::Item && crate::game::overflow_stay() { j += 1; continue; }
                if let Some(i) = self.hand_slot(kind) {
                    let p = self.temp[j].take().unwrap();
                    self.temp_due_delete(p.uid);
                    if kind == Kind::Item { self.put_temp(i, p); } else { self.hand[i] = Some(p); }
                    moved += 1;
                }
            }
            j += 1;
        }
        let rest: Vec<Option<Piece>> = self.temp.drain(TEMP_SIZE.min(self.temp.len())..).filter(|x| x.is_some()).collect();
        while self.temp.len() < TEMP_SIZE { self.temp.push(None); }
        self.temp.extend(rest);
        moved
    }
    /// tempPieces(): the hidden overflow queue
    pub fn temp_pieces(&self) -> Vec<u32> { self.temp.iter().skip(TEMP_SIZE).filter_map(|p| p.as_ref().map(|q| q.uid)).collect() }
    /// _resolveStash
    pub fn resolve_stash(&mut self) {
        let due: Vec<u32> = self.temp_pieces().into_iter().filter(|&u| self.temp_due(u) <= self.preps_ended as f64).collect();
        for uid in &due {
            let loc = match self.find(*uid) { Some(l) => l, None => continue };
            if !matches!(loc, Loc::Temp(_)) { continue; }
            let mut p = self.detach(loc);
            if p.kind == Kind::Chess {
                self.remove_tokens_of(p.uid);
                self.return_copies(&mut p);
                let items = std::mem::take(&mut p.items);
                for it in &items { self.release_item_stock(it); }
            } else if p.kind == Kind::Item { self.release_item_stock(&p); }
        }
        if !due.is_empty() { self.recompute(); }
    }
    pub fn next_uid(&mut self) -> u32 { self.uid_seq += 1; self.uid_seq }
    /// newPiece
    pub fn new_piece(&mut self, kind: Kind, id: u16) -> Piece {
        Piece { uid: self.next_uid(), kind, id, items: vec![], count: if kind == Kind::Token { Some(1) } else { None }, owner_uid: None, pool_copies: 0, bought_round: self.round, meta: Default::default(), dir: None, defer_merge: false, pending_fusion: false, merged_into: None }
    }
    /// sellPriceOf
    pub fn sell_price_of(&self, p: &Piece) -> f64 {
        if let Some(n) = p.meta.get("sellPrice").and_then(|x| x.as_f64()) { if n.is_finite() { return n.trunc().max(0.0); } }
        self.d.sell_price(p.id)
    }
    /// find(uid)
    pub fn find(&self, uid: u32) -> Option<Loc> {
        for i in 0..HAND_SIZE {
            if let Some(p) = &self.hand[i] {
                if p.uid == uid { return Some(Loc::Hand(i)); }
                for (k, it) in p.items.iter().enumerate() { if it.uid == uid { return Some(Loc::Equipped { holder: Holder::Hand(i), idx: k }); } }
            }
        }
        for i in 0..self.temp.len() {
            if let Some(p) = &self.temp[i] {
                if p.uid == uid { return Some(Loc::Temp(i)); }
                for (k, it) in p.items.iter().enumerate() { if it.uid == uid { return Some(Loc::Equipped { holder: Holder::Temp(i), idx: k }); } }
            }
        }
        for (key, p) in &self.board.v {
            if p.uid == uid { return Some(Loc::Board(*key)); }
            for (k, it) in p.items.iter().enumerate() { if it.uid == uid { return Some(Loc::Equipped { holder: Holder::Board(*key), idx: k }); } }
        }
        None
    }
    pub fn holder(&self, h: Holder) -> &Piece { match h { Holder::Hand(i) => self.hand[i].as_ref().unwrap(), Holder::Temp(i) => self.temp[i].as_ref().unwrap(), Holder::Board(k) => self.board.get(k).unwrap() } }
    pub fn holder_mut(&mut self, h: Holder) -> &mut Piece { match h { Holder::Hand(i) => self.hand[i].as_mut().unwrap(), Holder::Temp(i) => self.temp[i].as_mut().unwrap(), Holder::Board(k) => self.board.get_mut(k).unwrap() } }
    pub fn at(&self, l: Loc) -> &Piece {
        match l { Loc::Hand(i) => self.hand[i].as_ref().unwrap(), Loc::Temp(i) => self.temp[i].as_ref().unwrap(), Loc::Board(k) => self.board.get(k).unwrap(), Loc::Equipped { holder, idx } => &self.holder(holder).items[idx] }
    }
    pub fn at_mut(&mut self, l: Loc) -> &mut Piece {
        match l { Loc::Hand(i) => self.hand[i].as_mut().unwrap(), Loc::Temp(i) => self.temp[i].as_mut().unwrap(), Loc::Board(k) => self.board.get_mut(k).unwrap(), Loc::Equipped { holder, idx } => &mut self.holder_mut(holder).items[idx] }
    }
    pub fn piece(&self, uid: u32) -> Option<&Piece> { self.find(uid).map(|l| self.at(l)) }
    pub fn piece_mut(&mut self, uid: u32) -> Option<&mut Piece> { let l = self.find(uid)?; Some(self.at_mut(l)) }
    /// allChess(): board (reading order) then hand then temp — uids
    pub fn all_chess(&self) -> Vec<u32> {
        let mut out = vec![];
        for k in self.board.order() { let p = self.board.get(k).unwrap(); if p.kind == Kind::Chess { out.push(p.uid); } }
        for p in self.hand.iter().flatten() { if p.kind == Kind::Chess { out.push(p.uid); } }
        for p in self.temp.iter().flatten() { if p.kind == Kind::Chess { out.push(p.uid); } }
        out
    }
    /// _chessLocations(): temp, hand (left→right), board (reading order)
    pub fn chess_locations(&self) -> Vec<Loc> {
        let mut out = vec![];
        for i in 0..self.temp.len() { if let Some(p) = &self.temp[i] { if p.kind == Kind::Chess { out.push(Loc::Temp(i)); } } }
        for i in 0..HAND_SIZE { if let Some(p) = &self.hand[i] { if p.kind == Kind::Chess { out.push(Loc::Hand(i)); } } }
        for k in self.board.order() { if self.board.get(k).unwrap().kind == Kind::Chess { out.push(Loc::Board(k)); } }
        out
    }
    /// _detach(loc): returns the piece
    pub fn detach(&mut self, l: Loc) -> Piece {
        match l {
            Loc::Hand(i) => self.hand[i].take().unwrap(),
            Loc::Temp(i) => { let p = self.temp[i].take().unwrap(); self.temp_due_delete(p.uid); p }
            Loc::Board(k) => self.board.delete(k).unwrap(),
            Loc::Equipped { holder, idx } => self.holder_mut(holder).items.remove(idx),
        }
    }
    /// pieceRoundCount
    pub fn piece_round_count(&self, p: &Piece, key: &str) -> f64 {
        match p.meta.get("round") {
            Some(rc) if rc.get("r").and_then(|x| x.as_f64()) == Some(self.round as f64) => rc.get("n").and_then(|n| n.get(key)).and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or(0.0),
            _ => 0.0,
        }
    }
    /// bumpPieceRoundCount (on a located piece)
    pub fn bump_piece_round_count(&mut self, uid: u32, key: &str, n: f64) -> f64 {
        let round = self.round;
        let v = match self.piece(uid) { Some(p) => self.piece_round_count(p, key) + n, None => return 0.0 };
        let p = self.piece_mut(uid).unwrap();
        let fresh = !matches!(p.meta.get("round"), Some(rc) if rc.get("r").and_then(|x| x.as_f64()) == Some(round as f64));
        if fresh { p.meta.insert("round".into(), json!({"r": round, "n": {}})); }
        p.meta.get_mut("round").unwrap()["n"].as_object_mut().unwrap().insert(key.to_string(), json!(v));
        v
    }
    /// returnCopies
    pub fn return_copies(&mut self, p: &mut Piece) {
        if p.kind == Kind::Chess && p.pool_copies > 0 {
            let base = self.d.base_chess(p.id);
            self.pool_give(base, p.pool_copies as f64);
            p.pool_copies = 0;
        }
    }
    /// round.js eliminate(): every piece's pool copies return (board, hand, temp; a 自选 piece's to this player's stock —
    /// games.json diy.stock). The rest of eliminate (clearing the areas; the item stock: eliminate_items) is not observable in solo.
    pub fn eliminate_copies(&mut self) {
        let mut gives: Vec<(CId, i64)> = vec![];
        let d = self.d;
        let mut take = |p: &mut Piece| { if p.kind == Kind::Chess && p.pool_copies > 0 { gives.push((d.base_chess(p.id), p.pool_copies)); p.pool_copies = 0; } };
        for x in self.board.v.iter_mut() { take(&mut x.1); }
        for p in self.hand.iter_mut().flatten() { take(p); }
        for p in self.temp.iter_mut().flatten() { take(p); }
        for (base, n) in gives { self.pool_give(base, n as f64); }
    }
    /// the item part of round.js eliminate() in co-op with the shared stock: every item the seat held leaves the match, so what it
    /// owed is repaid (the copies themselves are free again because a seat that is out is not counted: Coop::take)
    pub fn eliminate_items(&mut self) {
        let mut all: Vec<Piece> = vec![];
        for p in self.board.v.iter().map(|x| &x.1).chain(self.hand.iter().flatten()).chain(self.temp.iter().flatten()) {
            if p.kind == Kind::Item { all.push(p.clone()); }
            all.extend(p.items.iter().cloned());
        }
        for p in &all { self.release_item_stock(p); }
    }
    /// removeTokensOf
    pub fn remove_tokens_of(&mut self, owner: u32) {
        self.board.v.retain(|x| !(x.1.kind == Kind::Token && x.1.owner_uid == Some(owner)));
        for s in self.hand.iter_mut() { if matches!(s, Some(p) if p.kind == Kind::Token && p.owner_uid == Some(owner)) { *s = None; } }
        for s in self.temp.iter_mut() { if matches!(s, Some(p) if p.kind == Kind::Token && p.owner_uid == Some(owner)) { *s = None; } }
    }
    /// _liftTokensOf(ownerUid, keep)
    pub fn lift_tokens_of(&mut self, owner: u32, keep: Option<u32>) {
        let keys: Vec<Key> = self.board.v.iter().filter(|x| x.1.kind == Kind::Token && x.1.owner_uid == Some(owner) && Some(x.1.uid) != keep).map(|x| x.0).collect();
        for k in keys {
            let p = self.board.delete(k).unwrap();
            if let Err(p) = self.return_token(p, None, true) { self.board.set(k, p); }
        }
    }
    /// 2026-12-18 (a layout that fields the summons itself, placement::plan::realize_plan): every summon on the board whose summoner
    /// stands there too goes back to its stack in the 整备区 — a full one: the overflow queue, as _liftOutOfRange — so the
    /// operators can be laid out on free tiles first. A summon without a summoner on the board stays. → how many were lifted
    pub fn lift_summons(&mut self) -> usize {
        let owners: Vec<u32> = self.board.v.iter().filter(|x| x.1.kind == Kind::Chess).map(|x| x.1.uid).collect();
        let keys: Vec<Key> = self.board.v.iter().filter(|x| x.1.kind == Kind::Token && x.1.owner_uid.map(|o| owners.contains(&o)).unwrap_or(false)).map(|x| x.0).collect();
        let mut n = 0;
        for k in keys {
            let p = self.board.delete(k).unwrap();
            match self.return_token(p, None, true) { Ok(()) => n += 1, Err(p) => self.board.set(k, p) }
        }
        if n > 0 { self.recompute(); }
        n
    }
    /// the 整备区 / overflow stack of `owner`'s summon `tid` (hand first, as _returnToken looks for it)
    pub fn summon_stack(&self, owner: u32, tid: u16) -> Option<u32> {
        self.hand.iter().chain(self.temp.iter()).flatten().find(|p| p.kind == Kind::Token && p.owner_uid == Some(owner) && p.id == tid).map(|p| p.uid)
    }
    fn token_count_of(&self, owner: u32, tid: u16) -> i64 {
        let mine = |p: &Piece| p.kind == Kind::Token && p.owner_uid == Some(owner) && p.id == tid;
        let mut n = 0;
        for x in &self.board.v { if mine(&x.1) { n += x.1.count.unwrap_or(1).max(1); } }
        for p in self.hand.iter().chain(self.temp.iter()).flatten() { if mine(p) { n += p.count.unwrap_or(1).max(1); } }
        n
    }
    /// Summons whose recorded owner is no longer among the operators: (old owner, summon) → their cells.
    pub fn orphaned_summons(&self) -> BTreeMap<(u32, u16), Vec<Loc>> {
        let owners = self.all_chess();
        let cells = self.board.v.iter().map(|x| (Loc::Board(x.0), &x.1))
            .chain(self.hand.iter().enumerate().filter_map(|(i, p)| Some((Loc::Hand(i), p.as_ref()?))))
            .chain(self.temp.iter().enumerate().filter_map(|(i, p)| Some((Loc::Temp(i), p.as_ref()?))));
        let mut out: BTreeMap<(u32, u16), Vec<Loc>> = BTreeMap::new();
        for (loc, p) in cells {
            if let Some(o) = p.owner_uid.filter(|o| p.kind == Kind::Token && !owners.contains(o)) { out.entry((o, p.id)).or_default().push(loc); }
        }
        out
    }
    /// Hands orphaned summons to the one operator on the field that can own them: still short of that summon by the
    /// count it brings, and reaching every one of them standing on the field. Where two groups could claim more
    /// than it is short of, neither is handed over. An observation that replaces an operator gives it a new uid.
    /// → the cells left without an owner
    pub fn rehome_summons(&mut self) -> Vec<((u32, u16), Loc)> {
        let groups: Vec<_> = self.orphaned_summons().into_iter().map(|((old, tid), cells)| {
            let held = self.token_count_of(old, tid);
            let heirs: Vec<u32> = self.board.v.iter().filter(|x| x.1.kind == Kind::Chess && self.could_own(x.0, &x.1, tid, &cells)).map(|x| x.1.uid).collect();
            (old, tid, cells, held, heirs)
        }).collect();
        let mut left = vec![];
        for (old, tid, cells, _, heirs) in &groups {
            let only = (heirs.len() == 1).then(|| heirs[0]).filter(|uid| {
                let claimed: i64 = groups.iter().filter(|g| g.1 == *tid && g.4.contains(uid)).map(|g| g.3).sum();
                let cid = self.piece(*uid).map(|p| p.id);
                let brings = cid.and_then(|c| self.d.econ().placeable_tokens(c).into_iter().find(|x| x.0 == *tid));
                brings.is_some_and(|x| self.token_count_of(*uid, *tid) + claimed <= x.1)
            });
            match only {
                Some(uid) => for &loc in cells {
                    match loc {
                        Loc::Board(k) => if let Some(p) = self.board.get_mut(k) { p.owner_uid = Some(uid); },
                        Loc::Hand(i) => if let Some(p) = &mut self.hand[i] { p.owner_uid = Some(uid); },
                        Loc::Temp(i) => if let Some(p) = &mut self.temp[i] { p.owner_uid = Some(uid); },
                        Loc::Equipped { .. } => {}
                    }
                },
                None => left.extend(cells.iter().map(|&loc| ((*old, *tid), loc))),
            }
        }
        left
    }
    fn could_own(&self, key: Key, owner: &Piece, tid: u16, cells: &[Loc]) -> bool {
        if !self.d.econ().placeable_tokens(owner.id).into_iter().any(|x| x.0 == tid && self.token_count_of(owner.uid, tid) < x.1) { return false; }
        // An unread facing could be any of the four.
        let facings = owner.dir.map_or(vec![Dir::Up, Dir::Right, Dir::Down, Dir::Left], |d| vec![d]);
        cells.iter().all(|&loc| {
            let Loc::Board(k) = loc else { return true };
            let Some(mut p) = self.board.get(k).cloned() else { return false };
            p.owner_uid = Some(owner.uid);
            let mut probe = self.clone();
            facings.iter().any(|&d| probe.legal(&p, k.0, k.1, Some((key, owner.uid, d))))
        })
    }
    /// grantTokensFor(owner)
    pub fn grant_tokens_for(&mut self, owner_uid: u32) {
        let cid = match self.piece(owner_uid) { Some(p) if p.kind == Kind::Chess => p.id, _ => return };
        for (tid, count) in self.d.econ().placeable_tokens(cid) {
            let missing = count - self.token_count_of(owner_uid, tid);
            if missing <= 0 { continue; }
            if let Some(stack) = self.hand.iter_mut().chain(self.temp.iter_mut()).flatten().find(|p| p.kind == Kind::Token && p.owner_uid == Some(owner_uid) && p.id == tid) {
                stack.count = Some(stack.count.unwrap_or(1).max(1) + missing);
                continue;
            }
            let mut t = self.new_piece(Kind::Token, tid);
            t.count = Some(missing);
            t.owner_uid = Some(owner_uid);
            self.stow(t, true, None);
        }
    }
}
