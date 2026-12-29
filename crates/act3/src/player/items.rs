//! server/match/player/items.js
use super::ERR_BAD_TARGET;
use crate::ev::{Ev, Hook};
use crate::game::{Game, Kind, Loc, Piece, R, TEMP_SIZE};

impl<'d> Game<'d> {
    /// g.equip(itemUid, targetUid)
    pub fn equip(&mut self, item_uid: u32, target_uid: u32) -> R {
        self.equip_replacing(item_uid, target_uid, None)
    }

    /// The live replacement dialog can select a specific attachment.
    pub(crate) fn equip_replacing(&mut self, item_uid: u32, target_uid: u32, replace: Option<usize>) -> R {
        self.gate()?;
        let iloc = match self.find(item_uid) { Some(l) if self.at(l).kind == Kind::Item && matches!(l, Loc::Hand(_) | Loc::Temp(_)) => l, _ => return Err(ERR_BAD_TARGET) };
        if crate::game::item_row_only() && matches!(iloc, Loc::Temp(i) if i >= TEMP_SIZE) { return Err(ERR_BAD_TARGET); }
        let iid = self.at(iloc).id;
        let rec = self.d.it(iid);
        if rec.item_type != "EQUIP" { return Err(ERR_BAD_TARGET); }
        let tloc = match self.find(target_uid) { Some(l) if self.at(l).kind == Kind::Chess && !matches!(l, Loc::Equipped { .. }) => l, _ => return Err(ERR_BAD_TARGET) };
        let holder = self.at(tloc);
        if let Some(i) = replace {
            if i >= holder.items.len() || holder.items.len() < self.d.equip_slots(holder.id) as usize {
                return Err(ERR_BAD_TARGET);
            }
        }
        let index = replace.unwrap_or(0);
        if self.d.item_forbids_diy(iid) && self.d.ch(self.piece(target_uid).unwrap().id).is_diy { return Err(ERR_BAD_TARGET); }
        let consume = rec.kind.as_deref().map(|k| k.starts_with("consume_on_equip")).unwrap_or(false);
        if consume {
            if !self.has_item_handler(iid) { return Err(ERR_BAD_TARGET); }
            let off = self.take_replaced(target_uid, index);
            let item = self.at(iloc).clone();
            let mut ev = Ev { item: Some(item.clone()), target_uid: Some(target_uid), golden: rec.is_golden, keep: false, error: None, consumed_flag: true, ..Default::default() };
            self.dispatch_item(&item, Some(target_uid), Hook::Equip, &mut ev);
            if let Some(e) = ev.error {
                if let Some((p, i)) = off { if let Some(h) = self.piece_mut(target_uid) { let at = i.min(h.items.len()); h.items.insert(at, p); } }
                return Err(e);
            }
            if let Some((p, _)) = off {
                let mut e2 = Ev { item: Some(p.clone()), holder_uid: Some(target_uid), reason: "replace".into(), ..Default::default() };
                self.dispatch_item(&p, Some(target_uid), Hook::Destroy, &mut e2);
                self.release_item_stock(&p);
            }
            let again = self.find(item_uid);
            let mut detached = None;
            if let Some(a) = again { if !matches!(a, Loc::Equipped { .. }) { detached = Some(self.detach(a)); } }
            if ev.keep {
                if let Some(Loc::Hand(_) | Loc::Temp(_) | Loc::Board(_)) = self.find(target_uid) {
                    if self.piece(target_uid).unwrap().kind == Kind::Chess { let it = detached.take().unwrap_or(item.clone()); self.attach(target_uid, it); }
                }
            }
            if self.find(item_uid).is_none() { self.release_item_stock(&item); }
            self.stats.items_equipped += 1;
            self.check_item_merges(false);
            self.recompute();
            return Ok(());
        }
        let item = self.detach(iloc);
        if self.completes_item_merge(item.id) {
            let iuid = item.uid;
            if self.merge_item(item.id, Some(item.clone())).is_some() { self.recompute(); return Ok(()); }
            if self.find(iuid).is_none() { self.stow(item.clone(), true, None); }
            // JS then attaches `item` (the object) to the target: the stowed copy is the same object — detach it again
            let it = if let Some(l) = self.find(iuid) { self.detach(l) } else { item.clone() };
            self.attach_at(target_uid, it, index);
        } else {
            self.attach_at(target_uid, item.clone(), index);
        }
        self.stats.items_equipped += 1;
        let mut ev = Ev { item: Some(item.clone()), target_uid: Some(target_uid), golden: self.d.it(item.id).is_golden, consumed_flag: false, ..Default::default() };
        self.dispatch_item(&item, Some(target_uid), Hook::Equip, &mut ev);
        self.check_item_merges(false);
        self.recompute();
        Ok(())
    }
    /// _attach(target, item): replaces the oldest when full
    pub fn attach(&mut self, target_uid: u32, item: Piece) {
        self.attach_at(target_uid, item, 0);
    }

    fn attach_at(&mut self, target_uid: u32, item: Piece, mut index: usize) {
        let cap = self.d.equip_slots(self.piece(target_uid).unwrap().id) as usize;
        while self.piece(target_uid).unwrap().items.len() >= cap {
            let old = self.piece_mut(target_uid).unwrap().items.remove(index);
            index = 0;
            let mut ev = Ev { item: Some(old.clone()), holder_uid: Some(target_uid), reason: "replace".into(), ..Default::default() };
            self.dispatch_item(&old, Some(target_uid), Hook::Destroy, &mut ev);
            self.release_item_stock(&old);
        }
        self.piece_mut(target_uid).unwrap().items.push(item);
    }
    fn take_replaced(&mut self, target_uid: u32, index: usize) -> Option<(Piece, usize)> {
        let t = self.piece(target_uid).unwrap();
        if (t.items.len() as i64) < self.d.equip_slots(t.id) { return None; }
        let p = self.piece_mut(target_uid).unwrap().items.remove(index);
        Some((p, index))
    }
}
