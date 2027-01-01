//! server/match/player/placement.js
use super::{can_place, free_slot, ERR_BAD_TARGET, ERR_BAD_TILE, ERR_BOARD_FULL, ERR_HAND_FULL};
use crate::game::{in_field, rotate_offset, Dir, Game, HAND_SIZE, Key, Kind, Loc, Piece, R};

impl<'d> Game<'d> {
    /// _placementOf(piece) → 'melee' | 'ranged' | 'all' | 'high'
    fn placement_of(&self, p: &Piece) -> &'static str {
        if p.kind == Kind::Token { self.d.econ().token_place_class(p.id) } else { self.d.econ().chess_place_class(p.id) }
    }
    /// _legal(piece, r, c, owner)
    pub fn legal(&mut self, p: &Piece, r: i32, c: i32, owner: Option<(Key, u32, Dir)>) -> bool {
        let map = self.deploy_map_now();
        self.legal_on_map(&map, p, r, c, owner)
    }
    pub(crate) fn legal_on_map(&self, map: &[(Key, bool)], p: &Piece, r: i32, c: i32, owner: Option<(Key, u32, Dir)>) -> bool {
        if !can_place(map, self.placement_of(p), r, c) { return false; }
        if p.kind == Kind::Token && crate::board::no_summon(self.d, self.stage_id.as_deref(), self.deploy_field_of()).contains(&(r, c)) { return false; }
        for m in &self.command_marks {
            if m.get("enemyId").and_then(|x| x.as_str()) == Some("enemy_9038_achest") && m.get("row").and_then(|x| x.as_i64()) == Some(r as i64) && m.get("col").and_then(|x| x.as_i64()) == Some(c as i64)
                && (crate::jsv::truthy(m.get("persistent")) || m.get("round").and_then(|x| x.as_i64()) == Some(self.round)) { return false; }
        }
        if let Some(range) = self.summon_range(p, owner) { if !range.contains(&(r, c)) { return false; } }
        if let Some(out) = self.summon_excluded(p, owner) { if out.contains(&(r, c)) { return false; } }
        true
    }
    fn summon_range(&self, p: &Piece, owner: Option<(Key, u32, Dir)>) -> Option<Vec<Key>> {
        if p.kind != Kind::Token { return None; }
        let adj = self.d.token_ids[p.id as usize] == "token_10032_jesca2_jckshd";
        if !adj && !self.d.econ().token_owner_range(p.id) { return None; }
        self.owner_range_of(p, owner, adj)
    }
    fn summon_excluded(&self, p: &Piece, owner: Option<(Key, u32, Dir)>) -> Option<Vec<Key>> {
        if p.kind != Kind::Token || !self.d.econ().token_owner_range_outside(p.id) { return None; }
        self.owner_range_of(p, owner, false)
    }
    fn owner_range_of(&self, p: &Piece, owner: Option<(Key, u32, Dir)>, adjacent: bool) -> Option<Vec<Key>> {
        let (key, cid, dir) = match owner {
            Some((k, uid, d)) => (k, self.piece(uid).map(|q| q.id)?, d),
            None => { let x = self.board.v.iter().find(|x| Some(x.1.uid) == p.owner_uid && x.1.kind == Kind::Chess)?; (x.0, x.1.id, x.1.dir.unwrap_or(Dir::Right)) }
        };
        let grid: Vec<(i32, i32)> = if adjacent { vec![(0, 1), (1, 0), (0, -1), (-1, 0)] } else { self.d.econ().owner_range_grid(cid) };
        Some(grid.iter().map(|&(dr, dc)| { let (a, b) = rotate_offset(dr, dc, dir); (key.0 + a, key.1 + b) }).collect())
    }
    /// _liftOutOfRange
    pub fn lift_out_of_range(&mut self) -> i64 {
        let mut n = 0;
        let keys: Vec<Key> = self.board.v.iter().map(|x| x.0).collect();
        for k in keys {
            let p = match self.board.get(k) { Some(p) if p.kind == Kind::Token => p.clone(), _ => continue };
            // 0.4.1 placement.js: a summon stays while it is legal where it stands (range and tile); otherwise it is lifted
            if self.legal(&p, k.0, k.1, None) { continue; }
            let p = self.board.delete(k).unwrap();
            let _ = self.return_token(p, None, true);
            n += 1;
        }
        n
    }
    fn room_for_out_of_range(&self, owner_uid: u32, owner_key: Key, dir: Dir) -> bool {
        let stacks: Vec<u16> = self.hand.iter().chain(self.temp.iter()).flatten().filter(|p| p.kind == Kind::Token && p.owner_uid == Some(owner_uid)).map(|p| p.id).collect();
        let mut need: Vec<u16> = vec![];
        for (k, p) in &self.board.v {
            if p.kind != Kind::Token || p.owner_uid != Some(owner_uid) || stacks.contains(&p.id) { continue; }
            let at = Some((owner_key, owner_uid, dir));
            let range = self.summon_range(p, at);
            let out = self.summon_excluded(p, at);
            if range.map(|r| !r.contains(k)).unwrap_or(false) || out.map(|o| o.contains(k)).unwrap_or(false) { if !need.contains(&p.id) { need.push(p.id); } }
        }
        need.len() <= self.hand.iter().filter(|p| p.is_none()).count()
    }
    /// g.move(uid, to, dir)
    pub fn move_to_board(&mut self, uid: u32, r: i32, c: i32, dir: Dir) -> R {
        self.gate()?;
        let loc = match self.find(uid) { Some(l) if !matches!(l, Loc::Equipped { .. }) => l, _ => return Err(ERR_BAD_TARGET) };
        let kind = self.at(loc).kind;
        if kind == Kind::Item { return Err(ERR_BAD_TARGET); }
        if kind == Kind::Token { self.move_token_to_board(loc, r, c, dir) } else { self.move_chess_to_board(loc, r, c, dir) }
    }
    pub fn move_to_hand(&mut self, uid: u32, idx: usize) -> R {
        self.gate()?;
        let loc = match self.find(uid) { Some(l) if !matches!(l, Loc::Equipped { .. }) => l, _ => return Err(ERR_BAD_TARGET) };
        if self.at(loc).kind == Kind::Item { return Err(ERR_BAD_TILE); }
        if idx >= HAND_SIZE { return Err(ERR_BAD_TARGET); }
        self.move_to_hand_inner(loc, idx)
    }
    fn move_chess_to_board(&mut self, loc: Loc, r: i32, c: i32, dir: Dir) -> R {
        let piece = self.at(loc).clone();
        if !in_field(r, c) || !self.legal(&piece, r, c, None) { return Err(ERR_BAD_TILE); }
        let key = (r, c);
        let occ = self.board.get(key).cloned();
        if occ.as_ref().map(|o| o.uid) == Some(piece.uid) { return self.reorient(piece.uid, dir); }
        if let Loc::Board(src) = loc {
            if let Some(o) = &occ {
                let own_summon = o.kind == Kind::Token && o.owner_uid == Some(piece.uid);
                if !own_summon && !self.legal(o, src.0, src.1, None) { return Err(ERR_BAD_TILE); }
                // swap (JS Map.set on existing keys: both tiles keep their positions): src ← occ, key ← mover
                let mut moving = std::mem::replace(self.board.get_mut(src).unwrap(), o.clone());
                moving.dir = Some(dir);
                *self.board.get_mut(key).unwrap() = moving;
            } else {
                let mut moving = self.board.delete(src).unwrap();
                moving.dir = Some(dir);
                self.board.set(key, moving);
            }
            // 0.4.1: no _liftTokensOf here — recompute's _liftOutOfRange returns only the summons now illegal
            self.recompute();
            return Ok(());
        }
        if occ.as_ref().map(|o| o.kind != Kind::Chess).unwrap_or(true) && self.deploy_count() >= self.deploy_cap() { return Err(ERR_BOARD_FULL); }
        let mut moving = self.detach(loc);
        if let Some(o) = occ {
            // the occupant leaves the tile; the mover is set on the same key below (JS: delete then set → appended)
            let o = self.board.delete(key).unwrap();
            if o.kind == Kind::Chess { self.remove_tokens_of(o.uid); self.put_back(loc, o); } else { let _ = self.return_token(o, Some(loc), true); }
        }
        moving.dir = Some(dir);
        let muid = moving.uid;
        self.board.set(key, moving);
        self.grant_tokens_for(muid);
        self.recompute();
        Ok(())
    }
    fn reorient(&mut self, uid: u32, dir: Dir) -> R {
        let p = self.piece(uid).unwrap();
        if p.dir.unwrap_or(Dir::Right) == dir { return Ok(()); }
        if p.kind == Kind::Chess { if let Some(Loc::Board(k)) = self.find(uid) { if !self.room_for_out_of_range(uid, k, dir) { return Err(ERR_HAND_FULL); } } }
        self.piece_mut(uid).unwrap().dir = Some(dir);
        self.recompute();
        Ok(())
    }
    fn put_back(&mut self, loc: Loc, p: Piece) -> bool {
        let prefer = if let Loc::Hand(i) = loc { Some(i) } else { None };
        self.stow(p, true, prefer).is_some()
    }
    /// _returnToken → Err(piece) when refused
    pub(super) fn return_token(&mut self, mut tok: Piece, prefer: Option<Loc>, allow_temp: bool) -> Result<(), Piece> {
        if let Some(stack) = self.hand.iter_mut().chain(self.temp.iter_mut()).flatten().find(|p| p.kind == Kind::Token && p.owner_uid == tok.owner_uid && p.id == tok.id) {
            stack.count = Some(stack.count.unwrap_or(1).max(1) + tok.count.unwrap_or(1).max(1));
            return Ok(());
        }
        tok.count = Some(tok.count.unwrap_or(1).max(1));
        if let Some(Loc::Hand(i)) = prefer { if self.hand[i].is_none() { self.hand[i] = Some(tok); return Ok(()); } }
        let t2 = tok.clone();
        if self.stow(tok, allow_temp, None).is_some() { Ok(()) } else { Err(t2) }
    }
    fn move_token_to_board(&mut self, loc: Loc, r: i32, c: i32, dir: Dir) -> R {
        let piece = self.at(loc).clone();
        if !in_field(r, c) { return Err(ERR_BAD_TILE); }
        let key = (r, c);
        let occ = self.board.get(key).cloned();
        let owner_after = match (loc, &occ) { (Loc::Board(src), Some(o)) if o.uid != piece.uid && Some(o.uid) == piece.owner_uid => Some((src, o.uid, o.dir.unwrap_or(Dir::Right))), _ => None };
        if !self.legal(&piece, r, c, owner_after) { return Err(ERR_BAD_TILE); }
        if occ.as_ref().map(|o| o.uid) == Some(piece.uid) { return self.reorient(piece.uid, dir); }
        if let Loc::Board(src) = loc {
            if let Some(o) = &occ {
                if !self.legal(o, src.0, src.1, None) { return Err(ERR_BAD_TILE); }
                let mut moving = std::mem::replace(self.board.get_mut(src).unwrap(), o.clone());
                moving.dir = Some(dir);
                *self.board.get_mut(key).unwrap() = moving;
            } else {
                let mut moving = self.board.delete(src).unwrap();
                moving.dir = Some(dir);
                self.board.set(key, moving);
            }
            self.recompute();
            return Ok(());
        }
        if occ.is_some() { return Err(ERR_BAD_TILE); }
        if !self.board.v.iter().any(|x| Some(x.1.uid) == piece.owner_uid) { return Err(ERR_BAD_TARGET); }
        if piece.count.unwrap_or(1).max(1) > 1 {
            let n = self.at(loc).count.unwrap_or(1).max(1) - 1;
            self.at_mut(loc).count = Some(n);
            let mut one = self.new_piece(Kind::Token, piece.id);
            one.count = Some(1); one.owner_uid = piece.owner_uid; one.dir = Some(dir);
            self.board.set(key, one);
        } else {
            let mut p = self.detach(loc);
            p.count = Some(1); p.dir = Some(dir);
            self.board.set(key, p);
        }
        self.recompute();
        Ok(())
    }
    fn move_to_hand_inner(&mut self, loc: Loc, idx: usize) -> R {
        let piece = self.at(loc).clone();
        let occ = self.hand[idx].clone();
        if occ.as_ref().map(|o| o.uid) == Some(piece.uid) { return Ok(()); }
        if piece.kind == Kind::Token {
            let src = match loc { Loc::Board(k) => k, _ => return self.swap_containers(loc, idx) };
            let tok = self.board.delete(src).unwrap();
            let prefer = if occ.is_none() { Some(Loc::Hand(idx)) } else { None };
            if let Err(t) = self.return_token(tok, prefer, false) { self.board.set(src, t); return Err(ERR_HAND_FULL); }
            self.recompute();
            return Ok(());
        }
        if let Loc::Board(src) = loc {
            let own_stack = |p: &Option<Piece>| matches!(p, Some(q) if q.kind == Kind::Token && q.owner_uid == Some(piece.uid));
            if occ.is_none() || own_stack(&occ) {
                let p = self.board.delete(src).unwrap();
                self.remove_tokens_of(piece.uid);
                self.hand[idx] = Some(p);
            } else if occ.as_ref().unwrap().kind == Kind::Chess {
                let o = occ.unwrap();
                if !self.legal(&o, src.0, src.1, None) { return Err(ERR_BAD_TILE); }
                let mut o2 = self.hand[idx].take().unwrap();
                o2.dir = Some(piece.dir.unwrap_or(Dir::Right));
                let ouid = o2.uid;
                let p = std::mem::replace(self.board.get_mut(src).unwrap(), o2);
                self.hand[idx] = Some(p);
                self.remove_tokens_of(piece.uid);
                self.grant_tokens_for(ouid);
            } else {
                let mut j = free_slot(&self.hand);
                if j.is_none() { j = (0..HAND_SIZE).find(|&i| own_stack(&self.hand[i])); }
                let j = match j { Some(j) => j, None => return Err(ERR_HAND_FULL) };
                let p = self.board.delete(src).unwrap();
                self.remove_tokens_of(piece.uid);
                self.hand[j] = Some(p);
            }
            self.recompute();
            return Ok(());
        }
        self.swap_containers(loc, idx)
    }
    fn swap_containers(&mut self, loc: Loc, idx: usize) -> R {
        let p = self.detach(loc);
        let occ = self.hand[idx].replace(p);
        if let Some(o) = occ { match loc { Loc::Hand(i) => self.hand[i] = Some(o), Loc::Temp(i) => self.put_temp(i, o), _ => {} } }
        self.recompute();
        Ok(())
    }
}
