//! One seat's preparation phase. Solo and co-op choose and schedule actions
//! independently but use the same candidate filters, counters and layout.
use super::{enemies_now, Replay, Shared};
use crate::band::CommandTarget;
use crate::econ::cands::{offer_wait, Act, Cand, Ctx, EnumExtra};
use crate::econ::encode::St;
use crate::econ::score::ScoreOut;
use crate::game::{key_str, Dir, Game, Kind, Loc, Piece};
use serde_json::{json, Value};

/// Local limits start fresh even if an imported position already has policy
/// counters in `St`. Picking a command draft does not spend an action.
#[derive(Default)]
pub(crate) struct Prep {
    steps: usize,
    failures: usize,
    ended: bool,
    froze: bool,
    fielded: Vec<u32>,
    benched: Vec<u32>,
    linked: Vec<u32>,
    refused: Vec<CommandTarget>,
}

pub(crate) enum PrepResult {
    Draft,
    /// Explicit end or too many failed actions. Neither emits an action trace.
    End,
    Applied(bool),
}

impl Prep {
    pub(crate) fn done(&self, g: &Game) -> bool {
        self.ended || (self.steps >= 160 && g.command_drafts.is_empty())
    }

    pub(crate) fn candidates(
        &self,
        g: &mut Game,
        sh: &Shared,
        ctx: &Ctx,
    ) -> (&'static str, Vec<Cand>) {
        let extra = EnumExtra {
            froze: self.froze,
            fielded: &self.fielded,
            benched: &self.benched,
            linked: &self.linked,
        };
        g.prep_candidates(sh, ctx, &extra, &self.refused)
    }

    pub(crate) fn apply(
        &mut self,
        g: &mut Game,
        sh: &Shared,
        st: &mut St,
        last_score: &mut Option<ScoreOut>,
        phase: &str,
        act: &Act,
    ) -> PrepResult {
        if phase == "card" {
            g.settle_draft(act);
            self.refused.clear();
            return PrepResult::Draft;
        }

        self.steps += 1;
        st.steps += 1;
        if *act == Act::End {
            self.ended = true;
            return PrepResult::End;
        }

        let ok = g.apply_cand(act);
        if (*act == Act::SkipOffer || (!ok && phase == "offer")) && !g.offers.is_empty() {
            g.offers.remove(0);
        }
        if !ok {
            // Do not propose the rejected command again until the state changes.
            if let Act::Command(target) = act {
                self.refused.push(*target);
            }
            self.failures += 1;
            if self.failures > 12 {
                self.ended = true;
                return PrepResult::End;
            }
            return PrepResult::Applied(false);
        }

        self.refused.clear();
        match act {
            Act::Freeze => self.froze = true,
            Act::Field(uid) => self.fielded.push(*uid),
            Act::Bench(uid) => self.benched.push(*uid),
            Act::Link(uid, _) => self.linked.push(*uid),
            Act::Refresh => st.refreshes += 1,
            Act::Buy(_) => st.buys += 1,
            Act::Sell(_) => st.sells += 1,
            _ => {}
        }
        if matches!(
            act,
            Act::Field(_)
                | Act::Bench(_)
                | Act::Sell(_)
                | Act::Equip(..)
                | Act::Buy(_)
                | Act::Offer(_)
                | Act::Command(_)
        ) {
            *last_score = Some(g.score_lineup(&sh.tabs, &sh.score, enemies_now(g)));
        }
        PrepResult::Applied(true)
    }
}

impl Game<'_> {
    /// A pending command choice takes priority over both offers and the shop.
    fn prep_candidates(
        &mut self,
        sh: &Shared,
        ctx: &Ctx,
        extra: &EnumExtra,
        refused: &[CommandTarget],
    ) -> (&'static str, Vec<Cand>) {
        if !self.command_drafts.is_empty() {
            let cards = self.command_draft_cards();
            let available: Vec<_> = (0..cards.len()).collect();
            let choices = self.enumerate_cards(&sh.tabs, &cards, &available, &|_, _| 0.0);
            assert!(!choices.is_empty(), "empty command draft");
            return ("card", choices);
        }
        if !self.offers.is_empty() && !(offer_wait() && self.offer_blocked()) {
            return ("offer", self.enumerate_offer(&sh.tabs, ctx));
        }
        let mut cands = self.enumerate_econ(&sh.tabs, &sh.gains, ctx, extra);
        if !refused.is_empty() {
            cands.retain(|c| !matches!(&c.act, Act::Command(t) if refused.contains(t)));
        }
        ("econ", cands)
    }

    fn settle_draft(&mut self, act: &Act) {
        let Act::Card(i) = act else {
            unreachable!("expected a command choice")
        };
        assert!(
            self.pick_command_draft(*i),
            "invalid enumerated command choice"
        );
    }
}

/// The initial layout and links precede prep-end inventory changes and the optional placement policy.
pub(crate) fn builtin_layout(
    g: &mut Game,
    sh: &Shared,
    replay: Option<&Replay>,
    layout_n: &mut usize,
    keep: bool,
    trace: bool,
    tr: &mut Vec<String>,
) {
    let r = g.round;
    let chosen: Vec<Piece> = g
        .board
        .v
        .iter()
        .filter(|x| x.1.kind == Kind::Chess)
        .map(|x| x.1.clone())
        .collect();
    if keep {
        g.auto_links(&sh.gains);
    }
    if !chosen.is_empty() && !keep {
        let plan = match replay {
            Some(rp) if rp.use_layouts => rp.layouts.get(*layout_n).cloned().unwrap_or_default(),
            _ => g.plan_layout(&chosen),
        };
        *layout_n += 1;
        let tokens: Vec<u32> = g
            .board
            .v
            .iter()
            .filter(|x| x.1.kind == Kind::Token)
            .map(|x| x.1.uid)
            .collect();
        for t in tokens {
            if let Some(i) = g.hand.iter().position(|x| x.is_none()) {
                let _ = g.move_to_hand(t, i);
            }
        }
        for _pass in 0..3 {
            let mut moved = false;
            for p in &chosen {
                let (k, dir) = match plan.iter().find(|x| x.0 == p.uid) {
                    Some(x) => (x.1, x.2),
                    None => continue,
                };
                let loc = match g.find(p.uid) {
                    Some(l) => l,
                    None => continue,
                };
                let cur_dir = g.piece(p.uid).unwrap().dir.unwrap_or(Dir::Right);
                if loc == Loc::Board(k) && cur_dir == dir {
                    continue;
                }
                if g.move_to_board(p.uid, k.0, k.1, dir).is_ok() && loc != Loc::Board(k) {
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        for p in &chosen {
            if let Some(l) = g.find(p.uid) {
                if !matches!(l, Loc::Board(_)) && g.deploy_count() < g.deploy_cap() {
                    g.apply_cand(&Act::Field(p.uid));
                }
            }
        }
        g.auto_links(&sh.gains);
        g.place_links(&sh.gains);
        if trace {
            tr.push(
                json!({
                    "ev": "layout",
                    "r": r,
                    "plan": plan.iter().map(|x| json!([x.0, key_str(x.1)])).collect::<Vec<_>>(),
                    "dirs": plan.iter().map(|x| json!([x.0, x.2.as_str()])).collect::<Vec<_>>(),
                    "st": g.state_json(&sh.tabs),
                })
                .to_string(),
            );
        }
    }
}

/// Solo settles a full hand before placement, co-op afterwards.
pub(crate) fn finish_hand(g: &mut Game, record: bool, full: &mut Vec<i64>, sold: &mut Vec<i64>) {
    if !g.hand.iter().all(Option::is_some) { return; }
    let rounds = if super::no_autosell() {
        full
    } else if g.sell_weakest_hand(true, false) {
        sold
    } else {
        return;
    };
    if record && !rounds.contains(&g.round) { rounds.push(g.round); }
}

pub(crate) fn record_deploy(g: &Game, lp: &mut [Vec<Value>]) {
    if let Some(row) = lp.last_mut().filter(|row| row[0] == json!(g.round)) {
        row.extend([json!(g.shop.level), json!(g.deploy_count()), json!(g.deploy_cap())]);
    }
}
