//! server/match/player/round.js
use crate::ev::{Ev, Hook};
use crate::game::{Board, BondState, Game, Key, Kind};

impl<'d> Game<'d> {
    /// recompute()
    pub fn recompute(&mut self) {
        self.deploy_map_now();
        if self.legality_stale { self.evict_illegal(); }
        self.lift_out_of_range();
        self.fill_split_hand();
        let before = std::mem::take(&mut self.bonds);
        // 0.4.1 round.js: a 规程 noStack bond keeps no layer balance (layers / pendingLayerGains / tempLayers)
        if self.d.regulation_layers() {
            let d = self.d.clone();
            self.layers.retain(|x| !d.no_layers(x.0));
            if let Some(t) = self.temp_layers.as_mut() { t.retain(|x| !d.no_layers(x.0)); }
        }
        self.bonds = self.compute_bonds();
        self.sync_command();
        // _reportActiveBonds
        if self.alive {
            let mut act = vec![]; let mut deact = vec![];
            for &b in &self.d.bond_ids {
                let was = before.get(b as usize).copied().flatten().map(|s| s.active).unwrap_or(false);
                let is = self.bonds[b as usize].map(|s| s.active).unwrap_or(false);
                if is && !was { act.push(b); } else if was && !is { deact.push(b); }
            }
            if !act.is_empty() || !deact.is_empty() {
                let mut ev = Ev { activated: act, deactivated: deact, ..Default::default() };
                self.dispatch(Hook::ActiveBonds, &mut ev);
            }
        }
    }
    /// the deploy map on the field the player deploys on now (PlayerState.deployMap)
    pub fn deploy_map_now(&mut self) -> Vec<(Key, bool)> {
        let field = self.deploy_field_of();
        if self.deploy_map.is_some() && self.deploy_field.is_some() && self.deploy_field != Some(field) { self.deploy_map = None; self.legality_stale = true; }
        if self.deploy_map.is_none() { self.deploy_map = Some(crate::board::build_deploy_map(self.d, self.stage_id.as_deref(), field)); }
        self.deploy_field = Some(field);
        self.deploy_map.clone().unwrap()
    }
    /// Match.deployFieldOf: 'bossL' while the boss round's waves are planned (solo: the left half)
    pub fn deploy_field_of(&self) -> &'static str { if self.boss_wave.is_none() { "normal" } else if self.live.is_some_and(|v| v.right_half) { "bossR" } else { "bossL" } }
    /// _evictIllegal
    fn evict_illegal(&mut self) {
        self.legality_stale = false;
        for kind in [Kind::Chess, Kind::Token] {
            for k in self.board.order() {
                let p = match self.board.get(k) { Some(p) if p.kind == kind => p.clone(), _ => continue };
                if self.legal(&p, k.0, k.1, None) { continue; }
                let p = self.board.delete(k).unwrap();
                let uid = p.uid;
                let ok = if kind == Kind::Chess { self.stow(p.clone(), true, None).is_some() } else { self.return_token(p.clone(), None, true).is_ok() };
                if !ok { self.board.set(k, p); continue; }
                if kind == Kind::Chess { self.remove_tokens_of(uid); }
            }
        }
    }
    /// computeBonds
    pub fn compute_bonds(&self) -> Vec<Option<BondState>> {
        self.bonds_for(&self.board)
    }

    pub(crate) fn bonds_for(&self, board: &Board) -> Vec<Option<BondState>> {
        crate::bonds::compute_bonds(self.d, board, &self.hand, &self.layers, &self.bond_count_bonus)
    }
}
