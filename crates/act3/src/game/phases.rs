//! Match construction and the player phase hooks shared by solo, co-op and JS parity.
use crate::data::Data;
use crate::ev::{Ev, Hook};
use crate::game::*;
use crate::rng::{derive_seed, Rng};

/// Apply prep-end traits after placement so positional effects reach the preview.
/// Omit the offer, shop and funds bookkeeping that cannot affect this fight.
pub fn preview_prep_end(g: &mut Game) {
    let _ = g.set_ready(true);
    g.resolve_stash();
    g.dispatch_prep_end();
    g.resolve_stash();
    g.recompute();
}

impl<'d> Game<'d> {
    /// new Match(opts) for one bot seat (Match.js constructor: rng streams, setupMatchWaves, drawDisabledBonds, pools)
    pub fn new(d: &'d Data, seed: u32) -> Game<'d> {
        let seed = if seed == 0 { 1 } else { seed };
        let mk = |n: &str| Rng::new(derive_seed(seed, n));
        let mut rng_setup = mk("setup");
        let setup = crate::waves::setup_match_waves(d, &mut rng_setup);
        let bans = crate::pool::draw_disabled_bonds(d, &mut rng_setup);
        let pool = crate::pool::SharedPool::new(d, &bans.banned);
        let mut g = Game {
            d,
            seed,
            round: 0,
            phase: Phase::Lobby,
            rng_setup,
            rng_shop: mk("shop"),
            rng_waves: mk("waves"),
            rng_draft: mk("draft"),
            rng_bots: mk("bots"),
            rng_meta: mk("meta"),
            stage_id: setup.stage_id.clone(),
            boss_id: setup.boss_id.clone(),
            setup,
            disabled_bonds: bans.drawn,
            static_inactive_bonds: bans.static_off,
            banned_chess: bans.banned,
            bond_choice: bans.choice.map(|c| (c, None)),
            pool,
            item_debt: Default::default(),
            uid_seq: 0,
            wave: None,
            boss_wave: None,
            coop_boss_side: None,
            coop_team_lp: None,
            hidden_layer_sum: 0.0,
            dispatch_depth: 0,
            band_id: None,
            lp: 0.0,
            alive: true,
            ready: false,
            funds: 0.0,
            pending_funds: 0.0,
            shop: Shop {
                level: 1,
                upgrade_price: d.upgrade_base(1).unwrap_or(0.0),
                slots: vec![],
                frozen: false,
                free_refreshes: 0,
                layout: None,
                bond_refresh: vec![],
            },
            offers: vec![],
            hand: Default::default(),
            temp: vec![None, None, None, None, None],
            preps_ended: 0,
            temp_due: vec![],
            board: Board::default(),
            layers: vec![],
            bonds: vec![None; d.bonds.len()],
            bond_count_bonus: vec![],
            effects: vec![],
            bounties: vec![],
            counters: Default::default(),
            rc: Default::default(),
            deploy_cap_bonus: 0,
            deploy_cap_min: 0,
            stats: Default::default(),
            credited_kills: 0.0,
            command: None,
            command_marks: vec![],
            command_drafts: vec![],
            loadout: vec![],
            deploy_map: None,
            deploy_field: None,
            legality_stale: false,
            temp_layers: None,
            defer_item_merge: 0,
            econ_acc: vec![],
            econ_snap: None,
            econ_links: vec![],
            econ_bounty: 0.0,
            bot_fa_hunt: None,
            bot_focus: None,
            bot_focus_id: None,
            fm_cache: Default::default(),
            ended: false,
            merged_pieces: vec![],
            battle_living_chess: 0,
            todo_hits: 0,
            wrs_s: 0,
            real_battles: false,
            diy: None,
            jsd: 0,
            econ_d: vec![],
            live: None,
            mates: vec![],
            mates_items: vec![],
        };
        g.bonds = g.compute_bonds();
        g
    }
    /// PlayerState.startRound(r)
    pub(crate) fn ps_start_round(&mut self, r: i64) {
        self.rc = Default::default();
        if r > 1 {
            self.shop.upgrade_price = crate::jsmath::max(0.0, self.shop.upgrade_price - 1.0);
        }
        let mut ev = Ev {
            round: Some(r),
            income: self.d.income(r),
            pending: self.pending_funds,
            ..Default::default()
        };
        self.pending_funds = 0.0;
        self.dispatch(Hook::Income, &mut ev);
        let nn = |v: f64| {
            if v.is_finite() && v > 0.0 {
                v.trunc()
            } else {
                0.0
            }
        };
        self.add_funds(nn(ev.income) + nn(ev.pending));
        self.ready = false;
        let owners: Vec<u32> = self
            .board
            .v
            .iter()
            .filter(|x| x.1.kind == Kind::Chess)
            .map(|x| x.1.uid)
            .collect();
        for u in owners {
            self.grant_tokens_for(u);
        }
        self.roll_shop(true);
        self.shop.frozen = false;
        for s in self.shop.slots.iter_mut().flatten() {
            s.frozen = false;
        }
        self.recompute();
    }
    pub(crate) fn finish_round_start(&mut self) {
        let mut ev = Ev {
            round: Some(self.round),
            ..Default::default()
        };
        self.dispatch(Hook::RoundStart, &mut ev);
        self.recompute();
    }

    pub(crate) fn enter_prep(&mut self) {
        self.enter_prep_event(&mut Ev::default());
    }

    pub(crate) fn enter_prep_event(&mut self, ev: &mut Ev) {
        self.phase = Phase::Prep;
        self.ready = false;
        self.begin_command_prep();
        self.check_item_merges(true);
        self.recompute();
        ev.round = Some(self.round);
        let total = |g: &Game| g.layers.iter().map(|(_, n)| n).sum::<f64>();
        let before = total(self);
        self.dispatch(Hook::PrepStart, ev);
        self.rc.prep_start_layers = Some(total(self) - before);
        self.temp_layers = None; // 0.4.1 match/prep.js: the last battle's temp layers live until onPrepStart has run
        self.recompute();
    }

    fn dispatch_prep_end(&mut self) {
        let mut ev = Ev {
            round: Some(self.round),
            ..Default::default()
        };
        self.dispatch(Hook::PrepEnd, &mut ev);
    }

    /// Called after resolve_stash. Allow the caller to snapshot offers before they expire.
    pub(crate) fn finish_prep<T>(&mut self, snapshot: impl FnOnce(&Self) -> T) -> T {
        self.dispatch_prep_end();
        let offers_pre = snapshot(self);
        self.ps_end_prep();
        offers_pre
    }

    pub(crate) fn start_empty_battle(&mut self) {
        self.phase = Phase::Combat;
        self.deploy_map_now();
        if self.legality_stale {
            self.recompute();
        }
        self.dispatch_battle_start(self.round, "normal");
    }

    pub(crate) fn dispatch_battle_start(&mut self, round: i64, kind: &'static str) {
        let mut ev = Ev {
            battle_kind: Some(kind),
            round: Some(round),
            ..Default::default()
        };
        self.dispatch(Hook::BattleStart, &mut ev);
    }

    pub(crate) fn settle_empty_battle(&mut self) {
        self.phase = Phase::Settle;
        self.stats.perfect_rounds += 1;
        self.stats.perfect_streak += 1;
        for b in self.bounties.iter_mut() {
            b.rounds_left -= 1;
        }
        self.bounties.retain(|b| b.rounds_left > 0);
        let mut ev = Ev {
            lp_loss: 0.0,
            perfect: true,
            ..Default::default()
        };
        self.dispatch(Hook::BattleResult, &mut ev);
        self.recompute();
    }

    /// PlayerState.endPrep
    pub(crate) fn ps_end_prep(&mut self) {
        self.resolve_stash();
        // 0.4.1 round.js lapseOffers: a queued offer not picked by its due prep lapses
        let pe = self.preps_ended;
        self.offers.retain(|o| o.due > pe);
        self.preps_ended += 1;
        let live: Vec<u32> = self.temp.iter().flatten().map(|p| p.uid).collect();
        self.temp_due.retain(|x| live.contains(&x.0));
        self.clear_unfrozen_shop();
        if !self.keeps_funds() {
            self.funds = 0.0;
        } // none of the ported bands keeps funds
        self.ready = true;
    }
    /// bot.js resolveTemp (the hunt is off: ps._botFaHunt = round)
    pub(crate) fn bot_resolve_temp(&mut self) {
        for uid in self.temp_pieces() {
            if !self.temp_pieces().contains(&uid) {
                continue;
            }
            let kind = match self.piece(uid) {
                Some(p) => p.kind,
                None => continue,
            };
            if let Some(idx) = self.hand_slot(kind) {
                let ok = if kind == Kind::Item {
                    self.move_item_to_temp(uid, idx)
                } else {
                    self.move_to_hand(uid, idx).is_ok()
                };
                if ok {
                    continue;
                }
            }
            if kind == Kind::Chess {
                if !self.sell_weakest_hand(true, false) {
                    let _ = self.sell(uid);
                }
            } else if kind == Kind::Item {
                // (突变细胞 and a human's item under AI 托管 make hand room first: neither occurs for the env's 复奏 bot seat)
                let _ = self.destroy_item(uid);
            }
        }
        // anything left (e.g. sells failed, or a hand sale made room the piece was not moved into): final sweep — chess
        // sold, items destroyed; then the seat's own resolveTemp (equipHand: _resolveStash) when temp is still not empty
        for uid in self.temp_pieces() {
            if !self.temp_pieces().contains(&uid) {
                continue;
            }
            match self.piece(uid).map(|p| p.kind) {
                Some(Kind::Chess) => {
                    let _ = self.sell(uid);
                }
                Some(Kind::Item) => {
                    let _ = self.destroy_item(uid);
                }
                _ => {}
            }
        }
        if !self.temp_empty() {
            self.resolve_stash();
        }
    }
    /// items.js destroy(uid): an unequipped item is destroyed (its stock released, onDestroy reason 'player'). Also the econ
    /// seat's 销毁 (ECON_ITEM_DESTROY), whose candidates offer only the 整备区 and the equipment row.
    pub fn destroy_item(&mut self, uid: u32) -> bool {
        if self.gate().is_err() {
            return false;
        }
        let loc = match self.find(uid) {
            Some(l) => l,
            None => return false,
        };
        if matches!(loc, Loc::Equipped { .. }) || self.at(loc).kind != Kind::Item {
            return false;
        }
        let p = self.detach(loc);
        self.release_item_stock(&p);
        let mut ev = crate::ev::Ev {
            item: Some(p.clone()),
            holder_uid: None,
            reason: "player".into(),
            ..Default::default()
        };
        self.dispatch_item(&p, None, crate::ev::Hook::Destroy, &mut ev);
        self.recompute();
        true
    }
    /// g.move item → equipment row slot (placement.js, equipHand)
    fn move_item_to_temp(&mut self, uid: u32, idx: usize) -> bool {
        if self.gate().is_err() {
            return false;
        }
        let loc = match self.find(uid) {
            Some(l) => l,
            None => return false,
        };
        let src = match loc {
            Loc::Temp(i) => i,
            _ => return false,
        };
        let occ = self.temp.get(idx).cloned().flatten();
        if occ.as_ref().map(|o| o.uid) == Some(uid) {
            return true;
        }
        let due = self.temp_due(uid);
        let p = self.detach(loc);
        if occ.is_some() {
            self.temp[idx] = None;
        }
        self.put_temp(idx, p);
        if let Some(o) = occ {
            let ou = o.uid;
            self.put_temp(src, o);
            if src >= TEMP_SIZE {
                self.temp_due_delete(ou);
                self.temp_due.push((ou, due as i64));
            }
        }
        self.recompute();
        true
    }
}

#[test]
fn preview_runs_prep_end_without_consuming_a_prep() {
    let d = Data::load(&crate::data::version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    g.round = 3;
    g.phase = Phase::Prep;
    g.funds = 7.0;
    g.shop.slots = vec![Some(Slot {
        kind: Kind::Chess,
        id: d.cid("chess_char_3_13_a").unwrap(),
        base_price: 3.0,
        quoted: false,
        frozen: false,
        sold: false,
    })];

    let mut preview = g.clone();
    preview_prep_end(&mut preview);
    assert_eq!(preview.counters["bondaddon:prepEndedRound"], 3);
    assert_eq!((preview.funds, preview.preps_ended), (7.0, 0));
    assert!(preview.shop.slots[0].is_some());

    g.set_ready(true).unwrap();
    g.resolve_stash();
    let recorded = g.finish_prep(|seat| (seat.funds, seat.shop.slots[0].is_some()));
    assert_eq!(g.counters["bondaddon:prepEndedRound"], 3);
    assert_eq!(recorded, (7.0, true));
    assert_eq!((g.funds, g.preps_ended), (0.0, 1));
    assert!(g.shop.slots[0].is_none());
}
