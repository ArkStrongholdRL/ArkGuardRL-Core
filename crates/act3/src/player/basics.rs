//! server/match/player/basics.js
use crate::game::{Game, Kind, Phase, Piece, TEMP_SIZE};

impl<'d> Game<'d> {
    pub fn deploy_cap(&self) -> i64 { 1.max(self.d.deploy_cap() + self.deploy_cap_bonus).max(self.deploy_cap_min) }
    pub fn deploy_count(&self) -> i64 { self.board.v.iter().filter(|x| x.1.kind == Kind::Chess).count() as i64 }
    pub fn temp_empty(&self) -> bool { self.temp.iter().enumerate().all(|(i, x)| i < TEMP_SIZE || x.is_none()) }
    fn temp_due_of(&self, uid: u32) -> Option<i64> { self.temp_due.iter().find(|x| x.0 == uid).map(|x| x.1) }
    pub(super) fn temp_due_set(&mut self, uid: u32, v: i64) { if let Some(x) = self.temp_due.iter_mut().find(|x| x.0 == uid) { x.1 = v; } else { self.temp_due.push((uid, v)); } }
    pub fn temp_due_delete(&mut self, uid: u32) { self.temp_due.retain(|x| x.0 != uid); }
    /// tempDue(piece): Infinity for the equipment row, else the recorded prep
    pub fn temp_due(&self, uid: u32) -> f64 {
        if self.temp.iter().take(TEMP_SIZE).any(|p| p.as_ref().map(|q| q.uid) == Some(uid)) { return f64::INFINITY; }
        match self.temp_due_of(uid) { Some(d) => d as f64, None => self.preps_ended as f64 }
    }
    pub(super) fn temp_due_now(&self) -> i64 { self.preps_ended + if self.phase == Phase::Prep && self.ready { 1 } else { 0 } }
    /// _putTemp
    pub fn put_temp(&mut self, i: usize, p: Piece) {
        let uid = p.uid;
        while self.temp.len() <= i { self.temp.push(None); }
        self.temp[i] = Some(p);
        if i < TEMP_SIZE { self.temp_due_delete(uid); return; }
        let now = self.temp_due_now();
        self.temp_due_set(uid, now);
    }
}
