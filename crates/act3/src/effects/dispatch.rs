//! server/match/effectsMeta.js EffectDispatcher. Only a new dispatch or explicit
//! garrison retrigger consumes depth. Handler calls share the enclosing depth.
use crate::ev::{Ev, Hook};
use crate::game::Game;
use serde_json::json;

pub(super) const MAX_DEPTH: u32 = 6;

impl Game<'_> {
    pub fn dispatch(&mut self, hook: Hook, ev: &mut Ev) {
        self.dispatch_skip(hook, ev, None)
    }

    /// skip_key excludes a persistent effect only, e.g. the choice just picked.
    pub fn dispatch_skip(&mut self, hook: Hook, ev: &mut Ev, skip_key: Option<&str>) {
        if self.dispatch_depth >= MAX_DEPTH { return; }
        self.dispatch_depth += 1;

        // grant_item also sees the deferral during nested events. The next
        // enter_prep releases deferred items through check_item_merges(true).
        let defer = hook == Hook::PrepEnd;
        if defer { self.defer_item_merge += 1; }

        // Refresh tracks the pieces present before any handlers run. Pricing
        // calls the shop piece's garrisons first and skips the ordinary pass.
        let refreshed = (hook == Hook::Refresh).then(|| self.refresh_pieces());
        if hook == Hook::Price { self.run_garrisons(hook, ev, None); }

        if hook == Hook::RoundStart { self.passbook_hold(); }
        if hook == Hook::PrepEnd {
            self.counters.insert("bondaddon:prepEndedRound".into(), json!(self.round));
        }

        // Preserve the JS call depth seen by DIY draws in each handler.
        if self.band_id.is_some() {
            self.jsf_in(5, false);
            self.band_handler(hook, ev);
            self.jsf_out(5, false);
        }
        self.jsf_in(4, false);
        self.run_bonds(hook, ev);
        self.jsf_out(4, false);
        if hook != Hook::Price { self.run_garrisons(hook, ev, refreshed); }
        if matches!(hook, Hook::PrepEnd | Hook::RoundStart) {
            self.run_equipped_items(hook);
        }
        if matches!(hook, Hook::RoundStart | Hook::Buy | Hook::PrepEnd) {
            self.run_persistent_effects(hook, ev, skip_key);
        }

        if defer { self.defer_item_merge -= 1; }
        self.dispatch_depth -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{version_dir, Data};
    use crate::game::{Kind, Phase};

    #[test]
    fn prep_end_retrigger_grants_items_before_tactics_and_defers_the_merge() {
        let d = Data::load(&version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.phase = Phase::Prep;
        g.round = 3;
        g.band_id = Some("band_bonus".into());
        // Golden Carnelian's gain trait awards two copies of the same equipment.
        let piece = g.new_piece(Kind::Chess, d.cid("chess_char_3_02_b").unwrap());
        g.command_marks.push(json!({"round": 3, "uid": piece.uid, "event": "SERVER_GAIN", "count": 1}));
        g.hand[0] = Some(piece);
        for id in ["allybuff_select_13", "allybuff_select_19"] {
            g.add_effect(json!({"id": id, "key": format!("choice:{id}")}).as_object().unwrap().clone());
        }

        g.dispatch_skip(Hook::PrepEnd, &mut Ev::default(), Some("choice:allybuff_select_19"));

        assert_eq!(g.command_marks[0]["prepApplied"], true);
        let items = g.item_locations(d.iid("chess_item_3_04_e_a").unwrap());
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|&loc| g.at(loc).defer_merge));
        // Both items still count towards the three-piece bench gate.
        assert_eq!(g.effects[0]["params"], json!({"bench": 3, "prepOk": true}));
        assert!(!g.effects[1].contains_key("params"));
        assert_eq!((g.dispatch_depth, g.defer_item_merge), (0, 0));
        g.enter_prep();
        assert_eq!(g.item_locations(d.iid("chess_item_3_04_e_b").unwrap()).len(), 1);
    }

    #[test]
    fn depth_limit_blocks_reentry_without_changing_the_callers_depth() {
        let d = Data::load(&version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.round = 3;
        g.dispatch_depth = MAX_DEPTH;
        g.dispatch(Hook::PrepEnd, &mut Ev::default());
        assert!(!g.counters.contains_key("bondaddon:prepEndedRound"));
        assert_eq!((g.dispatch_depth, g.defer_item_merge), (MAX_DEPTH, 0));

        g.dispatch_depth -= 1;
        g.dispatch(Hook::PrepEnd, &mut Ev::default());
        assert_eq!(g.counters["bondaddon:prepEndedRound"], 3);
        assert_eq!((g.dispatch_depth, g.defer_item_merge), (MAX_DEPTH - 1, 0));
    }
}
