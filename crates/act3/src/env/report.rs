//! Episode records shared by the live seat, teacher and legacy rollout tools.

use super::{layout::lineup_json, Branches, GameOut, Outcome, RoundState, Session};
use crate::game::Game;
use crate::jsmath::fixed_num;
use crate::teach::jn;
use serde_json::{json, Map, Value};

/// Report fields that must follow a round snapshot through save/load and branching.
#[derive(Default, Clone)]
pub(super) struct Report {
    pub(super) lp_real: Vec<Vec<Value>>,
    pub(super) fa_lp: Option<f64>,
    /// Final Assault pool share depleted and team LP at the end of the fight.
    pub(super) share_fa: Option<(f64, f64)>,
    pub(super) share_hc: Option<f64>,
    /// Elapsed seconds and fraction of the countdown remaining at the kill.
    pub(super) tb_fa: Option<(f64, f64)>,
    pub(super) tb_hc: Option<(f64, f64)>,
    pub(super) l14: Option<Value>,
    pub(super) st_fight: Vec<(i64, Value)>,
    pub(super) picks: Vec<Value>,
    pub(super) pick_ms: f64,
    pub(super) probes: Vec<Value>,
    pub(super) probe_ms: f64,
    pub(super) det: Vec<Value>,
    pub(super) auto_sold: Vec<i64>,
    pub(super) auto_full: Vec<i64>,
    pub(super) diy_out: Option<(Vec<Value>, Vec<usize>)>,
    pub(super) core_rec: Option<Value>,
}

/// An unfinished match has null victory flags, but never claims to have reached Hidden Core.
fn flags(outcome: Option<Outcome>) -> (Option<bool>, bool, Option<bool>) {
    match outcome {
        Some(o) => (Some(o.win), o.hidden, Some(o.cleared)),
        None => (None, false, None),
    }
}

fn number(n: Option<f64>) -> Value {
    n.map(jn).unwrap_or(Value::Null)
}

impl Report {
    // Keep the insertion order of env_full.mjs, including the optional diagnostic fields.
    fn append_details(
        &mut self,
        out: &mut Map<String, Value>,
        g: &Game,
        run: &Session<'_, '_, '_, '_>,
    ) {
        if !self.picks.is_empty() {
            out.insert(
                "picks".into(),
                Value::Array(std::mem::take(&mut self.picks)),
            );
        }
        if !self.auto_sold.is_empty() {
            out.insert("autoSell".into(), json!(self.auto_sold));
        }
        if !self.auto_full.is_empty() {
            out.insert("handFull".into(), json!(self.auto_full));
        }
        out.insert("pickMs".into(), json!(self.pick_ms.round() as i64));
        if std::env::var("SH_BOSSES").as_deref() == Ok("1") {
            out.insert("faBoss".into(), json!(g.boss_id));
            out.insert("hcBoss".into(), json!(g.setup.hidden_boss_id));
            let bans: Vec<_> = g.disabled_bonds.iter().map(|b| &g.d.bond(*b).id).collect();
            out.insert("bans".into(), json!(bans));
        }
        if let Some(core) = &self.core_rec {
            out.insert("core".into(), core.clone());
        }
        #[cfg(feature = "legacy-tools")]
        if let Some(stake) = &run.stake {
            if let Some(result) = &stake.out {
                out.insert("stake".into(), crate::stake::json_of(result, &stake.tally));
            }
        }
        if !self.probes.is_empty() {
            out.insert(
                "probe".into(),
                Value::Array(std::mem::take(&mut self.probes)),
            );
            out.insert("probeMs".into(), json!(self.probe_ms.round() as i64));
        }
        if run.cfg.real_tb {
            out.insert("faSec".into(), number(self.tb_fa.map(|t| t.0)));
            out.insert("faRem".into(), number(self.tb_fa.map(|t| t.1)));
            out.insert("hcSec".into(), number(self.tb_hc.map(|t| t.0)));
            out.insert("hcRem".into(), number(self.tb_hc.map(|t| t.1)));
        }
        if let Some(lineup) = self.l14.take() {
            out.insert("l14".into(), lineup);
            out.insert("lend".into(), lineup_json(g));
        }
        for (round, layout) in self.st_fight.drain(..) {
            out.insert(format!("st{round}"), layout);
        }
    }

    fn diy_json(&mut self, g: &Game) -> Option<Value> {
        let (picks, steps) = self.diy_out.take()?;
        let mut out = Map::new();
        out.insert("picks".into(), Value::Array(picks));
        out.insert("steps".into(), json!(steps));
        if let Some(diy) = g.diy.as_ref().filter(|s| !s.roster.is_empty()) {
            let draws = diy
                .draws
                .iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect();
            out.insert("draws".into(), Value::Object(draws));
        }
        out.insert("stock".into(), g.diy_stock_json());
        Some(Value::Object(out))
    }
}

impl<'d> RoundState<'d> {
    /// Emit one real-battle record per path. Reward uses the unrounded depleted shares.
    pub(super) fn real_output(
        &mut self,
        run: &Session<'d, '_, '_, '_>,
    ) -> (Option<String>, Option<f64>) {
        if !run.cfg.real {
            return (None, None);
        }
        let (win, hidden, cleared) = flags(self.outcome);
        let g = &self.g;
        let report = &mut self.report;
        let fa = if win == Some(true) {
            1.0
        } else {
            report.share_fa.map_or(0.0, |(share, _)| share)
        };
        let hc = if cleared == Some(true) {
            1.0
        } else {
            report.share_hc.unwrap_or(0.0)
        };
        let reward = run.cfg.real_scale * (fa + hc);
        let mut record = json!({
            "win": win,
            "hid": hidden,
            "hcl": cleared,
            "fa": jn(fixed_num(fa, 4)),
            "hc": jn(fixed_num(hc, 4)),
            "faLp": number(report.fa_lp),
            "faEndLp": number(report.share_fa.map(|(_, lp)| lp)),
            "hidSum": jn(g.hidden_layer_sum),
            "dead": !g.alive && g.round < run.sh.d.boss_round(),
            "round": g.round,
            "lp": report.lp_real,
            "lvl": g.shop.level,
        });
        report.append_details(record.as_object_mut().unwrap(), g, run);
        (Some(record.to_string()), Some(reward))
    }

    /// Teacher rounds are scored through Final Assault. Every label receives the same outcome.
    fn label_match(&self, run: &mut Session<'d, '_, '_, '_>) -> (Option<String>, Option<i64>) {
        if run.cfg.teach.is_none() {
            return (None, None);
        }
        let boss_round = run.sh.d.boss_round();
        let final_score = self
            .scores
            .iter()
            .rev()
            .find(|s| s.0 <= boss_round)
            .map_or(0.0, |s| s.1);
        let late: f64 = self
            .scores
            .iter()
            .filter(|s| (8..=13).contains(&s.0))
            .map(|s| s.4)
            .sum();
        let (win, hidden, cleared) = flags(self.outcome);
        let summary = json!({
            "seed": run.seed,
            "R": final_score - late,
            "rounds": self.g.round,
            "win": win,
            "hidden": hidden,
            "hidSum": jn(self.g.hidden_layer_sum),
            "hiddenCleared": cleared,
        });
        for label in &mut run.pdata {
            label
                .as_object_mut()
                .unwrap()
                .insert("match".into(), summary.clone());
        }
        let lp_track: Vec<_> = run
            .lp_track
            .iter()
            .map(|(r, lp, lk)| json!([r, jn(*lp), jn(*lk)]))
            .collect();
        let fin = json!({
            "win": win,
            "hidden": hidden,
            "hidSum": jn(self.g.hidden_layer_sum),
            "hiddenCleared": cleared,
            "round": self.g.round,
            "lpTrack": lp_track,
        });
        (Some(fin.to_string()), Some(boss_round))
    }

    /// Only the primary path supplies the episode summary, even when steps include extra branches.
    pub(super) fn finish(
        mut self,
        mut run: Session<'d, '_, '_, '_>,
        real: (Option<String>, Option<f64>),
        branches: Option<Branches>,
    ) -> GameOut {
        let (fin, score_cut) = self.label_match(&mut run);
        let teach = run
            .teacher
            .into_iter()
            .flat_map(|t| t.battles)
            .map(|b| {
                json!({
                    "r": b.r,
                    "kind": b.kind,
                    "seed": b.seed,
                    "spec": b.spec,
                    "ticks": b.ticks,
                    "reason": b.reason,
                    "result": { "perPlayer": { "ai_0": b.per_player } },
                })
                .to_string()
            })
            .collect();
        let diy = self.report.diy_json(&self.g);
        GameOut {
            seed: run.seed,
            hard_ban: self.hard_ban,
            rounds: self.g.round,
            scores: self.scores,
            err: run.err,
            bounty: self.g.econ_bounty,
            steps: run.steps,
            trace: run.tr,
            obs_dim: run.obs_dim,
            pdata: run.pdata,
            lp_track: run.lp_track,
            teach,
            fin,
            score_cut,
            real: real.0,
            r_real: real.1,
            band: self.g.band_id.unwrap_or_default(),
            diy,
            branches,
            detail: self.report.det,
        }
    }
}
