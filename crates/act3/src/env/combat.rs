//! Run the round's field and settle its results. The caller has already ended prep.
use super::{detail_on, Outcome, RoundState, Session};
use crate::battle::{self, FinalOut};
use crate::game::{settlement, Game, Kind, Phase};
use crate::jsmath::{fixed_num, max, min};
use crate::jsv::jn;
use crate::battle::preview::Record;
#[cfg(feature = "legacy-tools")]
use crate::{layercap, stake, tprof};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::sync::OnceLock;

impl<'d> RoundState<'d> {
    /// A terminal outcome ends this branch. Otherwise proceed to the next round.
    pub(super) fn combat(&mut self, run: &mut Session<'d, '_, '_, '_>) -> Option<Outcome> {
        #[cfg(feature = "legacy-tools")]
        if run.stake.is_some() {
            return self.stake_battle(run);
        }

        // Taken before every kind of field, so a seed never carries into a later fight.
        let battle_seed = run.seat.as_deref_mut().and_then(|s| s.battle_seed());
        let d = &run.sh.d;
        if self.r == d.boss_round() || Some(self.r) == d.hidden_round() {
            return self.boss_battle(run, self.r != d.boss_round(), battle_seed);
        }
        if run.cfg.real {
            return self.normal_battle(run, battle_seed);
        }

        // Economy-only rounds still fire start and result hooks.
        let g = &mut self.g;
        g.start_empty_battle();
        g.econ_snap = Some(g.econ_snapshot(&run.sh.gains));
        g.battle_living_chess = g
            .board
            .v
            .iter()
            .filter(|(_, p)| p.kind == Kind::Chess)
            .count() as i64;
        g.settle_empty_battle();
        None
    }

    /// ECON_STAKE predicts gains through Final Assault, then fights a training dummy.
    #[cfg(feature = "legacy-tools")]
    fn stake_battle(&mut self, run: &mut Session<'d, '_, '_, '_>) -> Option<Outcome> {
        let stake = run.stake.as_mut().unwrap();
        let g = &mut self.g;
        if Some(self.r) == run.sh.d.hidden_round() {
            g.phase = Phase::HiddenCore;
            stake.out = Some(stake::run_stake(g, run.sim.as_deref().unwrap()));
            return Some(Outcome {
                win: true,
                hidden: true,
                cleared: false,
            });
        }

        let final_assault = self.r == run.sh.d.boss_round();
        if final_assault {
            self.report.fa_lp = Some(g.lp);
            self.team_lp = max(0.0, g.lp);
        }
        stake::skip_battle(g, &run.sh.gains, stake.gain.take(), &mut stake.tally);
        if final_assault {
            g.hidden_layer_sum = active_layers(g);
            self.report.share_fa = Some((1.0, self.team_lp));
        }
        None
    }

    fn boss_battle(&mut self, run: &mut Session<'d, '_, '_, '_>, hidden: bool, battle_seed: Option<u32>) -> Option<Outcome> {
        let sim = run.sim.as_deref().unwrap();
        // Hidden Core carries forward the team LP and layers from Final Assault.
        if !hidden {
            self.g.hidden_layer_sum = active_layers(&self.g);
            self.team_lp = max(0.0, self.g.lp);
        } else if self.report.share_fa.is_none() {
            // The match started at the Hidden Core round: Final Assault counts as won with the LP and layers given.
            self.g.hidden_layer_sum = active_layers(&self.g);
            self.team_lp = max(0.0, self.g.lp);
            self.report.fa_lp = Some(self.g.lp);
            self.report.share_fa = Some((1.0, self.team_lp));
        }
        self.g.phase = if hidden {
            Phase::HiddenCore
        } else {
            Phase::FinalAssault
        };

        #[cfg(feature = "legacy-tools")]
        let timer = tprof::start();
        #[cfg(feature = "legacy-tools")]
        layercap::live_arm();
        let out = battle::run_final_seeded(&mut self.g, sim, hidden, &mut self.team_lp, battle_seed);
        #[cfg(feature = "legacy-tools")]
        {
            tprof::stop(timer, tprof::FINAL);
            tprof::battle(tprof::FINAL, out.ticks);
        }

        if run.cfg.teach_battles {
            if let Some(teacher) = run.teacher.as_mut() {
                teacher.battles.push(Record {
                    r: self.r,
                    kind: if hidden { "liveHidden" } else { "liveBoss" },
                    seed: out.spec["seed"].as_u64().unwrap() as u32,
                    spec: out.spec.clone(),
                    ticks: out.ticks,
                    reason: out.reason.clone(),
                    per_player: out.pp.clone(),
                });
            }
        }

        // Snapshot the field before finish_final rounds team LP and commits gains.
        let share = depleted_share(out.pool);
        #[cfg(feature = "legacy-tools")]
        self.formation_return(&out.pp, |permanent, temp| {
            json!([
                share,
                u8::from(out.victory),
                out.elapsed_real,
                permanent,
                temp
            ])
        });
        if run.cfg.real {
            self.record_boss_result(&out, hidden, share, run.cfg.real_tb);
        }
        if let Some((path, limit)) = fastboss_cfg() {
            if out.elapsed_real < *limit {
                self.fastboss_note(path, run.seed, hidden, &out);
            }
        }

        let eligible = settlement::finish_final(&mut self.g, sim, hidden, &out, self.team_lp);
        if detail_on() && run.cfg.real {
            if let Some(detail) = current_detail(&mut self.report.det, self.r) {
                let mut fight = json!({
                    "win": out.victory,
                    "share": jn(fixed_num(share, 4)),
                    "sec": jn(fixed_num(out.elapsed_real, 2)),
                });
                if let Some(stats) = out.stats {
                    fight["stats"] = stats;
                }
                detail.insert("fight".into(), fight);
                record_settlement(detail, &self.g);
            }
        }

        // Reaching Hidden Core already counts as a win, even if that field is lost.
        if hidden {
            Some(Outcome {
                win: true,
                hidden: true,
                cleared: out.victory,
            })
        } else if !eligible {
            Some(Outcome {
                win: out.victory,
                hidden: false,
                cleared: false,
            })
        } else {
            None
        }
    }

    /// Keep the first result for each field, including its optional time bonus.
    fn record_boss_result(&mut self, out: &FinalOut, hidden: bool, share: f64, time_bonus: bool) {
        let report = &mut self.report;
        let first = if hidden {
            report.share_hc.is_none()
        } else {
            report.share_fa.is_none()
        };
        if time_bonus && first {
            let sec = out.elapsed_real;
            // Only a kill earns the remaining fraction of the in-game countdown.
            let remaining = if out.victory {
                fixed_num(max(0.0, 1.0 - sec / out.lt), 4)
            } else {
                0.0
            };
            let bonus = Some((fixed_num(sec, 2), remaining));
            if hidden {
                report.tb_hc = bonus;
            } else {
                report.tb_fa = bonus;
            }
        }
        if hidden {
            report.share_hc.get_or_insert(share);
        } else {
            report.share_fa.get_or_insert((share, self.team_lp));
        }
    }

    /// Only a training pick has a record in the normally-null gain field.
    #[cfg(feature = "legacy-tools")]
    fn formation_return(&mut self, pp: &Value, metrics: impl FnOnce(f64, f64) -> Value) {
        let Some(pick) = self.report.picks.last_mut() else {
            return;
        };
        if pick[0].as_i64() != Some(self.r) || !pick[3].is_object() || !pick[6].is_null() {
            return;
        }
        pick[3]["return"] = metrics(
            crate::jsv::sum_obj(pp.get("layerGains")),
            crate::jsv::sum_obj(pp.get("tempLayerGains")),
        );
    }

    fn settle_normal(&mut self, pp: &Value) {
        #[cfg(feature = "legacy-tools")]
        let (lp_before, leaks_before) = (self.g.lp, self.g.stats.leaks);
        settlement::settle_normal(&mut self.g, pp);
        #[cfg(feature = "legacy-tools")]
        {
            // Settlement applies the round cap and clamps remaining LP at zero.
            let loss = lp_before - self.g.lp;
            let leaks = (self.g.stats.leaks - leaks_before) as usize;
            self.formation_return(pp, |permanent, temp| {
                json!([
                    loss,
                    leaks,
                    permanent,
                    pp["killed"].as_f64().unwrap_or(0.),
                    temp
                ])
            });
        }
    }

    fn normal_battle(&mut self, run: &Session<'d, '_, '_, '_>, battle_seed: Option<u32>) -> Option<Outcome> {
        self.g.phase = Phase::Combat;
        let sim = run.sim.as_deref().unwrap();
        #[cfg(feature = "legacy-tools")]
        let timer = tprof::start();
        #[cfg(feature = "legacy-tools")]
        layercap::live_arm();
        let (pp, stats) = battle::run_normal_seeded(&mut self.g, sim, battle_seed);
        #[cfg(feature = "legacy-tools")]
        tprof::stop(timer, tprof::FINAL);

        self.g.phase = Phase::Settle;
        #[cfg(feature = "legacy-tools")]
        let before = layercap::live_on().then(|| layercap::layers_of(&self.g));
        self.settle_normal(&pp);
        if detail_on() {
            if let Some(detail) = current_detail(&mut self.report.det, self.r) {
                record_settlement(detail, &self.g);
                let mut fight = normal_fight_detail(&pp);
                if let Some(stats) = stats {
                    fight["stats"] = stats;
                }
                detail.insert("fight".into(), fight);
            }
        }
        #[cfg(feature = "legacy-tools")]
        if let Some(before) = before {
            layercap::live_push(json!({
                "line": "settle",
                "round": self.r,
                "before": before,
                "after": layercap::layers_of(&self.g),
                "battle": pp.get("layerGains"),
            }));
        }

        (!self.g.alive).then_some(Outcome {
            win: false,
            hidden: false,
            cleared: false,
        })
    }

    /// Append one replayable field, including per-unit damage and hit counts.
    fn fastboss_note(&self, path: &str, seed: u32, hidden: bool, out: &FinalOut) {
        let g = &self.g;
        let board: Vec<_> = g
            .board
            .v
            .iter()
            .filter(|(_, p)| p.kind == Kind::Chess)
            .map(|(_, p)| {
                let items: Vec<_> = p.items.iter().map(|item| &g.d.it(item.id).id).collect();
                json!([g.d.ch(p.id).id, items])
            })
            .collect();
        let boss = if hidden {
            &g.setup.hidden_boss_id
        } else {
            &g.boss_id
        };
        let line = json!({
            "seed": seed,
            "r": self.r,
            "hidden": hidden,
            "boss": boss,
            "sec": jn(fixed_num(out.elapsed_real, 2)),
            "win": out.victory,
            "board": board,
            "tally": out.tally,
            "bseed": out.bseed,
            "spec": out.spec,
        })
        .to_string()
            + "\n";
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn depleted_share((hp, max_hp): (f64, f64)) -> f64 {
    if max_hp > 0.0 {
        max(0.0, min(1.0, 1.0 - hp / max_hp))
    } else {
        0.0
    }
}

pub(super) fn active_layers(g: &Game) -> f64 {
    g.bonds
        .iter()
        .flatten()
        .filter(|s| s.active)
        .map(|s| s.layers)
        .sum()
}

fn current_detail(records: &mut [Value], round: i64) -> Option<&mut Map<String, Value>> {
    let detail = records.last_mut()?.as_object_mut()?;
    (detail.get("r") == Some(&json!(round))).then_some(detail)
}

fn record_settlement(detail: &mut Map<String, Value>, g: &Game) {
    detail.insert("lpAfter".into(), jn(g.lp));
    detail.insert("layersAfter".into(), jn(active_layers(g)));
}

fn normal_fight_detail(pp: &Value) -> Value {
    let leaked: Vec<_> = pp
        .get("leaked")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|leak| leak.is_object() && leak.get("counted") != Some(&Value::Bool(false)))
        .map(|leak| {
            let boss = leak.get("boss") == Some(&Value::Bool(true));
            json!([leak.get("enemyKey"), u8::from(boss)])
        })
        .collect();
    json!({
        "leaked": leaked,
        "killed": pp.get("killed"),
        "total": pp.get("total"),
        "deaths": pp.get("deaths"),
    })
}

/// SH_FASTBOSS records leader fights shorter than SH_FASTBOSS_SEC game seconds.
fn fastboss_cfg() -> &'static Option<(String, f64)> {
    static CONFIG: OnceLock<Option<(String, f64)>> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let path = std::env::var("SH_FASTBOSS")
            .ok()
            .filter(|s| !s.is_empty())?;
        let limit = std::env::var("SH_FASTBOSS_SEC")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3.0);
        Some((path, limit))
    })
}

#[cfg(all(test, feature = "legacy-tools"))]
#[test]
fn training_loss_matches_settlement() {
    use crate::env::{Cfg, Shared};
    let sh = Shared::load_mode(None, "mode_single_20");
    let cap = sh.d.lp_cap_per_round();
    let mut leaked = vec![json!({"lpr": 2}); cap as usize + 3];
    leaked.push(json!({"counted": false}));
    let pp = json!({"leaked": leaked, "killed": 2});
    for (lp, expected) in [(cap + 5, cap), (3, 3)] {
        let mut state = RoundState::new(&sh, &Cfg::for_seat(), 1, None);
        state.g.phase = Phase::Settle;
        state.g.lp = lp as f64;
        state
            .report
            .picks
            .push(json!([state.r, 0, 0, {}, null, null, null]));
        state.settle_normal(&pp);
        let label = &state.report.picks[0][3]["return"];
        assert_eq!(label[0].as_f64(), Some(expected as f64));
        assert_eq!(label[1].as_f64(), Some((cap + 3) as f64));
        assert_eq!(state.g.lp, (lp - expected) as f64);
    }
}
