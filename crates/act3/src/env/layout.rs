//! Layout, teacher sampling and scoring after the last prep decision.
//! The order matters: inventory changes can alter the placement input, and
//! teacher labels can replace the board before its score is recorded.
use super::{enemies_now, no_autosell, prep::builtin_layout, RoundState, Session};
use crate::game::{Game, Kind};
use crate::placement;
use crate::jsmath::{fixed_num, min};
use crate::teach::{self, jn};
use serde_json::{json, Value};
use std::time::Instant;

impl<'d> RoundState<'d> {
    pub(super) fn layout(&mut self, run: &mut Session<'d, '_, '_, '_>, keep: bool) {
        builtin_layout(
            &mut self.g,
            run.sh,
            run.replay,
            &mut self.layout_n,
            keep,
            run.cfg.trace,
            &mut run.tr,
        );
        self.finish_inventory(run);
        self.place(run, keep);
        if crate::bot::summon_place_on() {
            self.g.place_summons();
        }
        self.sample_teacher(run);
        self.score_layout(run);
    }

    fn finish_inventory(&mut self, run: &Session<'d, '_, '_, '_>) {
        let (g, r, report) = (&mut self.g, self.r, &mut self.report);
        let real = run.cfg.real;
        if run.cfg.no_hunt {
            g.bot_fa_hunt = Some(r);
        }
        g.bot_resolve_temp();
        // The bot traditionally sells its weakest piece to free a hand slot.
        // SH_NO_AUTOSELL keeps the full hand and records it instead.
        if g.hand.iter().all(Option::is_some) {
            if no_autosell() {
                if real && !report.auto_full.contains(&r) {
                    report.auto_full.push(r);
                }
            } else if g.sell_weakest_hand(true, false) && real && !report.auto_sold.contains(&r) {
                report.auto_sold.push(r);
            }
        }
        if !real {
            return;
        }
        if placement::is_leader(g) && r == run.sh.d.boss_round() {
            report.fa_lp = Some(g.lp);
        }
        if let Some(last) = report.lp_real.last_mut() {
            if last[0] == json!(r) {
                last.extend([
                    json!(g.shop.level),
                    json!(g.deploy_count()),
                    json!(g.deploy_cap()),
                ]);
            }
        }
    }

    fn place(&mut self, run: &mut Session<'d, '_, '_, '_>, keep: bool) {
        let cfg = run.cfg;
        if cfg.real && !keep {
            if let Some(pc) = cfg
                .pick
                .as_ref()
                .filter(|pc| placement::round_kind(&self.g).is_some_and(|boss| pc.all || boss))
            {
                let start = Instant::now();
                let result = teach::pick_noeval(&mut self.g, &mut self.trnd, pc).map(|pick| {
                    pick.map(|p| {
                        let applied = p.changed
                            && teach::apply_plan(&mut self.g, &teach::plan_out(&p.pick), 4);
                        json!([
                            self.r,
                            u8::from(p.changed),
                            u8::from(applied),
                            jn(fixed_num(p.v_pick - p.v_start, 3))
                        ])
                    })
                });
                self.record_pick(start, result);
            }
        }

        // Legacy theoretical runs replace the layout before a skipped battle.
        let skip = run.skip_battle(self.r);
        #[cfg(feature = "legacy-tools")]
        if skip {
            let stake = run.stake.as_mut().expect("skipped battle requires stake");
            stake.gain = crate::stake::optimise(&mut self.g, &mut stake.tally);
        }
        if !cfg.real {
            return;
        }
        if let Some(boss) = placement::round_kind(&self.g).filter(|_| !keep && !skip) {
            let start = Instant::now();
            let result =
                if let Some(provider) = run.seat.as_deref_mut().and_then(|s| s.placement(boss)) {
                    placement::decide(&mut self.g, provider)
                } else if let Some(gc) = cfg.gen.as_ref().filter(|gc| gc.all || boss) {
                    teach::gen_pick_or_search(&mut self.g, gc)
                } else {
                    Ok(None)
                };
            self.record_pick(start, result);
        }
        // Measurements and labels also include retained and skipped layouts.
        if let Some(gc) = cfg.gen.as_ref() {
            if teach::gen_measure_on() {
                teach::gen_measure(&mut self.g, gc);
            }
            if teach::gen_label_on() {
                teach::gen_label(&mut self.g, gc);
            }
        }
    }

    fn record_pick(&mut self, start: Instant, result: Result<Option<Value>, String>) {
        match result {
            Ok(Some(rec)) => self.report.picks.push(rec),
            Ok(None) => {}
            Err(e) => self.report.picks.push(json!([
                self.r,
                -1,
                0,
                0,
                e.chars().take(200).collect::<String>()
            ])),
        }
        self.report.pick_ms += start.elapsed().as_secs_f64() * 1000.0;
    }

    fn sample_teacher(&mut self, run: &mut Session<'d, '_, '_, '_>) {
        let Some(teacher) = run.teacher.as_mut() else {
            return;
        };
        if run.capture.is_none() && run.sim.is_none() {
            return;
        }
        let (g, r, d) = (&mut self.g, self.r, &run.sh.d);
        // Capture and full labelling consume the same low-LP draws, even on
        // an empty boss board. The sampled LP is a ceiling on the current LP.
        let mut lp_set = None;
        if g.wave.is_none() && r == d.boss_round() && self.trnd.next() < teacher.cfg.boss_low_lp {
            let v = 4.0 + (self.trnd.next() * 21.0).floor();
            lp_set = Some(v);
            g.lp = min(g.lp, v);
        }

        if let Some(capture) = run.capture.as_mut() {
            if g.board.v.is_empty() {
                return;
            }
            if g.wave.is_none() {
                let hidden = Some(g.round) == d.hidden_round() && g.round != d.boss_round();
                capture(g, &leader_wave(g, hidden), Some(hidden), lp_set);
            } else if self.trnd.next() < teacher.cfg.pn {
                let wave = teach::normal_wave(d, &g.setup, g.round);
                capture(g, &wave, None, None);
            }
            return;
        }

        let Some(sim) = run.sim.as_ref() else { return };
        if g.wave.is_none() {
            if let Some(mut rec) = teacher.label_boss(g, sim, &mut self.trnd) {
                if let Some(v) = lp_set {
                    rec.as_object_mut().unwrap().insert("lpSet".into(), jn(v));
                }
                let applied = teach::apply_plan(g, &rec["best"], 4);
                rec.as_object_mut()
                    .unwrap()
                    .insert("applied".into(), json!(applied));
                run.pdata.push(rec);
            }
        } else {
            let (rec, lp, leaks) = teacher.label_normal(g, sim, &mut self.trnd);
            if let (Some(lp), Some(lk)) = (lp, leaks) {
                run.lp_track
                    .push((r, (lp * 100.0).round() / 100.0, (lk * 10.0).round() / 10.0));
            }
            if let Some(rec) = rec {
                run.pdata.push(rec);
            }
        }
    }

    fn score_layout(&mut self, run: &mut Session<'d, '_, '_, '_>) {
        let (g, r, report) = (&mut self.g, self.r, &mut self.report);
        let (sh, cfg) = (run.sh, run.cfg);
        let sc = g.score_lineup(&sh.tabs, &sh.score, enemies_now(g));
        self.scores.push((r, sc.total, sc.dmg, sc.surv, sc.pen));
        self.phi = cfg.phi * sc.total;
        if cfg.real {
            // Rehearsals must not touch the game's caches or per-round state.
            if let Some((w, m)) = teach::probe_cfg() {
                let start = Instant::now();
                let v = teach::probe_hidden(&mut g.clone(), m).unwrap_or(0.0);
                self.phi = w * v;
                report.probes.push(json!([r, jn(fixed_num(v, 4))]));
                report.probe_ms += start.elapsed().as_secs_f64() * 1000.0;
            }
        }
        if cfg.l14 && cfg.real {
            if r == 14 && report.l14.is_none() {
                report.l14 = Some(lineup_json(g));
            }
            if layout14_on()
                && g.wave.is_none()
                && (r == sh.d.boss_round() || Some(r) == sh.d.hidden_round())
                && !report.st_fight.iter().any(|x| x.0 == r)
            {
                let wave = leader_wave(g, r != sh.d.boss_round());
                // state_of refreshes the deploy-map cache.
                report
                    .st_fight
                    .push((r, teach::state_of(&mut g.clone(), &wave, true)));
            }
        }
        if cfg.trace {
            run.tr.push(
                json!({
                    "ev": "score", "r": r,
                    "sc": {"total": sc.total, "dmg": sc.dmg, "surv": sc.surv, "pen": sc.pen},
                    "per": sc.per.iter().map(|p| json!([p.0, p.1, p.2, p.3])).collect::<Vec<_>>(),
                    "st": g.state_json(&sh.tabs)
                })
                .to_string(),
            );
        }
    }
}

fn leader_wave(g: &Game, hidden: bool) -> teach::WaveJs {
    let id = if hidden {
        &g.setup.hidden_boss_id
    } else {
        &g.boss_id
    };
    teach::boss_wave(g.d, &g.setup, g.round, id.as_deref().unwrap_or_default())
}

/// ECON_LINEUP14 records active bonds and bonds with layers, plus each fielded
/// operator and its items, both in round 14 and at the end of the game.
pub(super) fn lineup_json(g: &Game) -> Value {
    let d = g.d;
    let mut bonds = serde_json::Map::new();
    for (i, b) in g.bonds.iter().enumerate() {
        let Some(s) = b else { continue };
        if s.active || (s.layers != 0.0 && !s.layers.is_nan()) {
            bonds.insert(
                d.bond(i as crate::data::BId).id.clone(),
                json!([jn(s.count), s.tier, jn(s.layers)]),
            );
        }
    }
    let board: Vec<_> = g
        .board
        .v
        .iter()
        .filter(|(_, p)| p.kind == Kind::Chess)
        .map(|(_, p)| {
            let items: Vec<_> = p.items.iter().map(|item| &d.it(item.id).id).collect();
            json!([d.ch(p.id).id, items])
        })
        .collect();
    json!({ "bonds": bonds, "board": board })
}

fn layout14_on() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("ECON_LAYOUT14").as_deref() == Ok("1"))
}
