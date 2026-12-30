//! Solo phase ordering. Saves always point to the last state before the first
//! external decision of the round, including decisions made during SP draft.
use super::{
    act_detail,
    combat::active_layers,
    detail_on, enemies_now,
    prep::{Prep, PrepResult},
    round_detail, RoundEntry, RoundState, Session,
};
use crate::econ::cands::Act;
use crate::econ::encode::St;
use crate::game::{Game, Kind, Phase};
use crate::jsv::jn;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Observed choices for this prep. The engine only publishes them with real battles.
#[derive(Default)]
struct Details {
    changed: bool,
    actions: Vec<Value>,
    shop: BTreeSet<u16>,
    offers: BTreeSet<u16>,
}

impl Details {
    fn observe(&mut self, g: &Game) {
        for slot in g.shop.slots.iter().flatten() {
            if slot.kind == Kind::Chess {
                self.shop.insert(slot.id);
            }
        }
        for slot in g.offers.iter().flat_map(|offer| &offer.slots) {
            if slot.kind == Kind::Chess {
                self.offers.insert(slot.id);
            }
        }
    }

    fn finish(self, g: &Game, offers: Option<Value>) -> Value {
        let mut row = round_detail(g, g.round, self.actions);
        if let Some(offers) = offers {
            row["offers"] = offers;
        }
        let names = |seen: BTreeSet<u16>| {
            Value::Array(seen.into_iter().map(|id| json!(g.d.ch(id).id)).collect())
        };
        row["seen"] = names(self.shop);
        row["oseen"] = names(self.offers);
        row["pool45"] = Value::Array(
            g.pool
                .order
                .iter()
                .filter_map(|&id| {
                    let e = g.pool.entries[id as usize]?;
                    (e.tier >= 4).then(|| json!([g.d.ch(id).id, e.tier, e.left]))
                })
                .collect(),
        );
        row
    }
}

impl<'d> RoundState<'d> {
    /// Import a single roster for the placement trainer. No economy decisions or battles.
    /// The hidden round is allowed here only, never as a new start for an economy rollout.
    #[cfg(feature = "legacy-tools")]
    pub(crate) fn placement_roster(
        sh: &'d super::Shared, seed: u32, band: &str, start: &Value, core: Option<&str>,
    ) -> Result<Game<'d>, String> {
        let d = &sh.d;
        let round = start["round"].as_i64().ok_or("missing round")?;
        if !crate::seat::mid(start) || !(1..=d.boss_round()).contains(&round)
            && Some(round) != d.hidden_round()
        {
            return Err("expected a mid-prep round on the solo field".into());
        }
        d.validate_band(band).map_err(|why| format!("band: {why}"))?;
        let mut cfg = super::Cfg::for_seat();
        cfg.band = band.into();
        // Some fixed archives record the chosen starting group by its core.
        // Replay the same legal group, retaining the original draw and bans.
        cfg.core = core.map(str::to_owned);
        cfg.real = true;
        cfg.diy = false;
        let mut state = Self::new(sh, &cfg, seed, Some(start));
        if let Some(given) = start.get("diy").filter(|x| x.as_array().is_some_and(|v| !v.is_empty())) {
            let mut bring = crate::diy::BringSt {
                tier: 5, picks: vec![], used_owned: vec![], off: state.g.diy_off(),
                tab: sh.diy.ok_or("need ECON_DIY=1")?,
            };
            state.g.diy_given(&sh.tabs, &mut bring, given)?;
            state.g.diy_apply(&bring);
        }
        let mut setup = start.clone();
        setup["round"] = serde_json::json!(round.min(d.boss_round()));
        crate::seat::apply_start(&mut state.g, d, 1, true, &setup)?;
        state.r = round;
        state.g.preps_ended = round - 1;
        state.g.round = round - 1;
        let run = Session::new(sh, &cfg, seed, None, None, None, &state);
        state.start_round(&run);
        state.g.enter_prep();
        crate::seat::apply_mid(&mut state.g, d, start)?;
        if !state.g.command_drafts.is_empty() {
            return Err("recorded prep missing commander draft choice".into());
        }
        Ok(state.g)
    }

    /// Return true when the episode should advance to another round.
    pub(super) fn play_round(
        &mut self,
        run: &mut Session<'d, '_, '_, '_>,
        import: Option<&Value>,
    ) -> bool {
        let mut details = Details::default();
        if matches!(self.entry, RoundEntry::Start) {
            if import.is_none() {
                self.checkpoint(run);
            }
            self.start_round(run);
            if import.is_none() && self.g.d.sp_rounds().contains(&self.r) {
                self.draft(run, &mut details);
            }
            self.g.enter_prep();
            if let Some(limit) = run.seat.as_deref().and_then(|seat| seat.max_rounds()) {
                if self.report.det.len() >= limit {
                    self.report.det.last_mut().unwrap()["nextPrepLayers"] = json!(self.g.rc.prep_start_layers);
                    return false;
                }
            }
            self.st = match import {
                Some(data) => self.import_prep(run.sh, data),
                None => St::default(),
            };
        }
        // An imported board already includes the start hooks and any SP selection.
        // Replaying it from here must not re-roll the shop or repeat those grants.
        if matches!(self.entry, RoundEntry::ImportedPrep { .. }) {
            self.checkpoint(run);
        }
        let keep = matches!(self.entry, RoundEntry::ImportedPrep { keep_layout: true });
        self.entry = RoundEntry::Start;
        self.play_prep(run, &mut details);
        self.layout(run, keep, details.changed);
        if !run.cfg.real && run.cfg.teach.is_none() && self.r >= self.g.d.boss_round() {
            return false;
        }
        if let Err(e) = self.g.set_ready(true) {
            run.err = Some(format!("R{} ready: {e:?}", self.r));
            return false;
        }
        self.end_prep(run, details);
        self.outcome = self.combat(run);
        // A screen describes only the imported wave. Future rounds use their own scales and field.
        self.g.live = None;
        self.outcome.is_none()
    }

    fn checkpoint(&self, run: &mut Session<'d, '_, '_, '_>) {
        if let Some(seat) = run.seat.as_deref_mut() {
            seat.round_start(self.clone());
        }
    }

    fn start_round(&mut self, run: &Session<'d, '_, '_, '_>) {
        let (g, r) = (&mut self.g, self.r);
        g.open_round(r);
        if !run.cfg.real {
            g.econ_inject(&run.sh.gains, &mut self.wrs);
        }
        g.wrs_s = self.wrs.s;
        g.finish_round_start();
    }

    fn draft(&mut self, run: &mut Session<'d, '_, '_, '_>, details: &mut Details) {
        let g = &mut self.g;
        let Some((_, cards)) = crate::choices::generate_draft(g, self.r) else {
            return;
        };
        g.phase = Phase::SpDraft;
        let available: Vec<_> = cards
            .iter()
            .filter(|c| {
                c["kind"] != "item"
                    || c["id"]
                        .as_str()
                        .and_then(|id| g.d.iid(id))
                        .is_some_and(|id| g.item_can_gain(id))
            })
            .map(|c| c["idx"].as_u64().unwrap() as usize)
            .collect();
        let Some(&first) = available.first() else {
            return;
        };
        let ctx = g.cctx(&run.sh.tabs);
        let cands = g.enumerate_cards(&run.sh.tabs, &cards, &available, &|game, k| {
            game.bounty_kill_chance(k)
        });
        let pick = if cands.is_empty() {
            first
        } else {
            if run.cfg.trace {
                run.tr.push(
                    json!({"ev":"cards", "r":self.r,
                    "cards":cards.iter().map(Value::to_string).collect::<Vec<_>>(),
                    "available":available})
                    .to_string(),
                );
            }
            let k = self.choose(run, &ctx, "card", &cands, None);
            match cands[k].act {
                Act::Card(i) => i,
                _ => first,
            }
        };
        if detail_on() {
            details.actions.push(json!(["card", cards[pick]["id"]]));
        }
        self.g.apply_card(&cards[pick]);
    }

    fn import_prep(&mut self, sh: &'d super::Shared, data: &Value) -> St {
        self.entry = RoundEntry::ImportedPrep {
            keep_layout: crate::seat::keep(data),
        };
        let [refreshes, buys, sells, steps] = if let Some(screen) = data.get("screen") {
            let req = json!({"state":screen, "stats":data["st"]});
            let (mut g, other) = crate::live::seat(sh, &req).unwrap_or_else(|e| panic!("start.screen: {e}"));
            assert!(other.is_some_and(|v| v.is_empty()) && g.band_id == self.g.band_id
                && screen["config"]["modeId"] == sh.d.mode_id && g.lp > 0. && g.stage_id.is_some(),
                "start.screen: need matching band, mode, stage and unique wave");
            // The panel identifies only this wave. Keep the rollout seed's future draws.
            let mut setup = self.g.setup.clone();
            setup.picks[self.r as usize] = g.setup.picks[self.r as usize].take();
            setup.stage_id = g.stage_id.clone();
            g.boss_id = g.boss_id.or_else(|| setup.boss_id.clone());
            setup.boss_id = g.boss_id.clone();
            if let Some(id) = screen["match"]["hiddenBossId"].as_str() {
                setup.hidden_boss_id = Some(id.into());
            }
            g.setup = setup;
            if let Some(picks) = screen["self"]["diy"].as_object() {
                assert!(picks.values().filter(|v| v["charId"].is_string()).count()
                    == g.diy.as_ref().map_or(0, |s| s.roster.len()),
                    "start.screen: unknown DIY pick, use Act3Env(data, all_diy=True) with matching data");
            }
            assert!(!g.all_chess().iter().any(|&u| g.diy_unfilled(g.piece(u).unwrap().id)),
                    "start.screen: missing DIY assignment");
            g.real_battles = self.g.real_battles;
            g.wrs_s = self.g.wrs_s;
            g.preps_ended = self.r - 1;
            crate::seat::reseed(&mut g, self.g.seed);
            self.g = g;
            let rc = &self.g.rc;
            [rc.refreshes, rc.buys, rc.sells, data["st"]["steps"].as_i64().unwrap_or(0)]
        } else {
            crate::seat::apply_mid(&mut self.g, &sh.d, data).unwrap_or_else(|e| panic!("{e}"))
        };
        St {
            refreshes,
            buys,
            sells,
            steps,
        }
    }

    fn play_prep(&mut self, run: &mut Session<'d, '_, '_, '_>, details: &mut Details) {
        let sh = run.sh;
        if run.cfg.real && self.g.alive {
            self.report.lp_real.push(vec![json!(self.r), jn(self.g.lp)]);
        }
        self.last_score = Some(
            self.g
                .score_lineup(&sh.tabs, &sh.score, enemies_now(&self.g)),
        );
        if run.cfg.trace {
            run.tr.push(
                json!({"ev":"prep", "r":self.r, "st":self.g.state_json(&sh.tabs)}).to_string(),
            );
        }

        let mut prep = Prep::default();
        while !prep.done(&self.g) {
            if detail_on() && run.cfg.real {
                details.observe(&self.g);
            }
            let ctx = self.g.cctx(&sh.tabs);
            let (phase, candidates) = prep.candidates(&mut self.g, sh, &ctx);
            let index = if phase == "card" && candidates.len() == 1 {
                0
            } else {
                self.choose(run, &ctx, phase, &candidates, None)
            };
            let act = &candidates[index].act;
            // Resolve names before a sale or merge can remove the referenced piece.
            let detail = if detail_on() && phase != "card" {
                act_detail(&self.g, act)
            } else {
                None
            };
            match prep.apply(
                &mut self.g,
                sh,
                &mut self.st,
                &mut self.last_score,
                phase,
                act,
            ) {
                PrepResult::Draft => {
                    details.changed = true;
                    if detail_on() {
                        let skill = self
                            .g
                            .command
                            .as_ref()
                            .and_then(|c| c.current_effect_id.as_deref());
                        details.actions.push(json!(["skill", skill]));
                    }
                }
                PrepResult::End => break,
                PrepResult::Applied(ok) => {
                    if ok {
                        details.changed = true;
                        details.actions.extend(detail);
                    }
                    if run.cfg.trace {
                        run.tr.push(
                            json!({"ev":"act","r":self.r,"ok":ok,"kind":act.kind()}).to_string(),
                        );
                    }
                }
            }
        }
    }

    fn end_prep(&mut self, run: &Session<'d, '_, '_, '_>, details: Details) {
        let g = &mut self.g;
        // Resolve overdue pieces before the hook. finish_prep handles anything
        // granted by the hook and records offers before they expire.
        g.resolve_stash();
        #[cfg(feature = "legacy-tools")]
        let before = crate::layercap::live_on().then(|| crate::layercap::layers_of(g));
        let record = detail_on() && run.cfg.real;
        let offers = g.finish_prep(|seat| record.then(|| super::detail::offers_detail(seat)));
        if record {
            self.report.det.push(details.finish(g, offers));
        }
        #[cfg(feature = "legacy-tools")]
        if let Some(before) = before {
            crate::layercap::live_push(
                json!({"line":"prepEnd","round":self.r,"before":before,"after":crate::layercap::layers_of(g)}),
            );
        }
        if run.cfg.l14 && run.cfg.real {
            if let Some(last) = self.report.lp_real.last_mut() {
                if last.len() == 5 && last[0] == self.r {
                    last.push(jn(active_layers(g)));
                }
            }
        }
    }
}

impl Game<'_> {
    pub(crate) fn open_round(&mut self, r: i64) {
        let g = self;
        let d = g.d;
        g.phase = Phase::RoundStart;
        g.round = r;
        g.wave = None;
        g.boss_wave = None;
        if r == d.boss_round() || Some(r) == d.hidden_round() {
            let boss = if r == d.boss_round() {
                &g.boss_id
            } else {
                &g.setup.hidden_boss_id
            };
            g.boss_wave = Some(crate::waves::build_boss_wave(
                d,
                &g.setup,
                r,
                boss.as_deref().unwrap_or_default(),
                true,
            ));
        } else {
            g.wave = Some(crate::waves::build_normal_wave(d, &g.setup, r));
        }
        g.ps_start_round(r);
    }
}
