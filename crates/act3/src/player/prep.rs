//! server/match/player/prep.js
use super::{
    ERR_BAD_TARGET, ERR_ELIMINATED, ERR_HAND_FULL, ERR_NO_FUNDS, ERR_SOLD_OUT, ERR_TEMP_NOT_EMPTY,
    ERR_WRONG_PHASE,
};
use crate::game::{Game, Kind, Phase, R};

impl<'d> Game<'d> {
    /// g.reward(idx)
    pub fn pick_reward(&mut self, idx: usize) -> R {
        self.gate()?;
        let offer = match self.offers.first() { Some(o) => o.clone(), None => return Err(ERR_BAD_TARGET) };
        if idx >= offer.slots.len() { return Err(ERR_BAD_TARGET); }
        let slot = offer.slots[idx].clone();
        if slot.sold { return Err(ERR_SOLD_OUT); }
        let hand_full = self.hand_slot(slot.kind).is_none();
        if slot.kind == Kind::Item { if hand_full { return Err(ERR_HAND_FULL); } }
        else if slot.kind == Kind::Chess { if self.diy_unfilled(slot.id) || self.chess_excluded(slot.id) { return Err(ERR_BAD_TARGET); } if hand_full { return Err(ERR_HAND_FULL); } }
        else { return Err(ERR_BAD_TARGET); }
        let price = if slot.price.is_finite() && slot.price > 0.0 { slot.price.trunc() } else { 0.0 };
        if price > self.funds { return Err(ERR_NO_FUNDS); }
        self.offers[0].slots[idx].sold = true;
        let multi = matches!(offer.picks, Some(p) if p > 1);
        if multi {
            self.offers[0].taken += 1;
            let o = &self.offers[0];
            if o.taken >= o.picks.unwrap() || o.slots.iter().all(|s| s.sold) { self.offers.remove(0); }
        } else { self.offers.remove(0); }
        if price > 0.0 { self.spend(price); }
        if slot.kind == Kind::Item {
            let gained = self.acquire_item(slot.id, "reward", false, false, true, true);
            if gained.is_some() && offer.source == "band:band_cathy" { /* band_cathy is not this env's band */ }
        } else { self.acquire_chess(slot.id, "reward", true, false); }
        self.after_spend(price, "reward");
        self.recompute();
        Ok(())
    }
    /// setReady(on)
    pub fn set_ready(&mut self, on: bool) -> R {
        if !self.alive { return Err(ERR_ELIMINATED); }
        if self.phase != Phase::Prep { return Err(ERR_WRONG_PHASE); }
        if on && !self.command_drafts.is_empty() { return Err(ERR_BAD_TARGET); }
        // 0.4.1 basics.js tempBlocksReady: 规程 (version family) may ready with a non-empty temp
        if on && !self.temp_empty() && !self.d.regulation_layers() { return Err(ERR_TEMP_NOT_EMPTY); }
        if self.ready == on { return Ok(()); }
        self.ready = on;
        if !on {
            for u in self.temp_pieces() { if self.temp_due(u) > self.preps_ended as f64 { let pe = self.preps_ended; self.temp_due_set(u, pe); } }
            let pe = self.preps_ended;
            for o in self.offers.iter_mut() { if o.due > pe { o.due = pe; } }
        }
        Ok(())
    }
}
