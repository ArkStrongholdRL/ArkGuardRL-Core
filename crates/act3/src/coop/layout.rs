//! One placement stream per seat. The match, not the provider, owns the
//! accepted plans so a replay cannot accidentally record a rejected proposal.
use super::{Cfg, Game, GameOut, Shared, SEATS};
use crate::placement::{self, PlacementProvider, Proposal, Request};
use crate::teach::{self, Plan};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Select independently for each physical seat. A provider can be a
/// `teach::Generator::native` or an external caller implementing the same trait.
pub enum CoopPlacement<'a> {
    Legacy,
    Builtin,
    Provider(&'a mut dyn PlacementProvider),
    Recorded(BTreeMap<i64, Plan>),
}

impl CoopPlacement<'_> {
    /// Parse the `placements` array from this seat's `GameOut.real` JSON.
    pub fn recorded(rows: &[Value]) -> Result<Self, String> {
        placement::recorded_plans(rows).map(Self::Recorded)
    }
}

/// Play one four-seat episode. Explicit choices replace both legacy layout
/// tools, without changing the policy that supplies economy decisions.
pub fn run_coop_with_placement(
    sh: &Shared,
    cfg: &Cfg,
    seed: u32,
    policies: [CoopPlacement<'_>; SEATS],
) -> Result<Vec<GameOut>, String> {
    super::run_coop_ex(sh, cfg, seed, None, None, policies)
}

pub(super) struct SeatPlacement<'cfg, 'p> {
    cfg: &'cfg Cfg,
    policy: CoopPlacement<'p>,
    rows: Option<Vec<Value>>,
}

impl<'cfg, 'p> SeatPlacement<'cfg, 'p> {
    pub(super) fn new(cfg: &'cfg Cfg, policy: CoopPlacement<'p>) -> Self {
        // Battle search may replace the generator's plan outside decide().
        // As in solo, never advertise a partial trace as replayable.
        let search = matches!(policy, CoopPlacement::Legacy)
            && cfg.gen.is_some()
            && (teach::gen_search_cfg().is_some() || teach::gen_search_normal_cfg().is_some());
        Self {
            cfg,
            policy,
            rows: (!search).then(Vec::new),
        }
    }

    pub(super) fn place(
        &mut self,
        g: &mut Game,
        trnd: &mut teach::TeachRng,
        picks: &mut Vec<Value>,
    ) -> Result<(), String> {
        let Some(boss) = placement::round_kind(g) else {
            return Ok(());
        };
        let legacy = matches!(self.policy, CoopPlacement::Legacy);
        let r = g.round;
        // Historical search and scorer use their own seeds, pass count and
        // diagnostic format. They operate on one seat before mirroring.
        let failure = |e: &str| json!([r, -1, 0, 0, e.chars().take(200).collect::<String>()]);
        let mut scorer_error = None;
        if legacy {
            if let Some(pc) = self.cfg.pick.as_ref().filter(|pc| pc.all || boss) {
                match teach::pick_noeval(g, trnd, pc) {
                    Ok(Some(p)) => {
                        let applied =
                            p.changed && teach::apply_plan(g, &teach::plan_out(&p.pick), 4);
                        picks.push(json!([r, u8::from(p.changed), u8::from(applied)]));
                    }
                    Ok(None) => {}
                    Err(e) => {
                        picks.push(failure(&e));
                        scorer_error = Some(e);
                    }
                }
            }
        }
        let result = if self.rows.is_none() {
            let Some(gc) = self.cfg.gen.as_ref().filter(|gc| gc.all || boss) else {
                return Ok(());
            };
            teach::gen_pick_or_search(g, gc)
        } else {
            let result = placement::decide(g, self);
            // The scorer and generator share one accepted plan per round.
            // Keep a generator failure if both failed; picks retains both errors.
            let last = self.rows.as_mut().and_then(|rows| rows.last_mut());
            if let (Some(error), Some(row)) = (scorer_error, last) {
                if row["round"] == r && row["fallback"].is_null() {
                    row["fallback"] = Value::String(error);
                }
            }
            result
        };
        match result {
            Ok(Some(rec)) => picks.push(rec),
            Ok(None) => {}
            Err(e) if legacy => picks.push(failure(&e)),
            Err(e) => return Err(format!("round {r}: {e}")),
        }
        if matches!(self.policy, CoopPlacement::Recorded(_)) {
            if let Some(row) = self.rows.as_ref().and_then(|rows| rows.last()) {
                if !row["fallback"].is_null() {
                    return Err(format!(
                        "recorded layout rejected in round {r}: {}",
                        row["fallback"]
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish(self, result: &mut Value) -> Result<(), String> {
        if let CoopPlacement::Recorded(plans) = self.policy {
            if let Some(round) = plans.keys().next() {
                return Err(format!("unused recorded layout in round {round}"));
            }
        }
        result["placement_fallbacks"] = json!(self.rows.as_deref().map(placement::fallback_count));
        result["placements"] = self.rows.map(Value::Array).unwrap_or(Value::Null);
        Ok(())
    }
}

impl PlacementProvider for SeatPlacement<'_, '_> {
    fn keep_current(&self, boss: bool) -> bool {
        match &self.policy {
            CoopPlacement::Builtin => true,
            CoopPlacement::Legacy => !self.cfg.gen.as_ref().is_some_and(|gc| gc.all || boss),
            CoopPlacement::Provider(p) => p.keep_current(boss),
            CoopPlacement::Recorded(_) => false,
        }
    }

    fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String> {
        match &mut self.policy {
            CoopPlacement::Provider(p) => p.propose(request),
            CoopPlacement::Recorded(plans) => plans
                .remove(&request.round)
                .map(|plan| Proposal::new(plan, "recorded"))
                .ok_or_else(|| "missing recorded layout".to_owned()),
            CoopPlacement::Legacy => {
                let gc = self
                    .cfg
                    .gen
                    .as_ref()
                    .expect("legacy inference requires a generator");
                teach::Generator::legacy(gc, request.boss).propose(request)
            }
            CoopPlacement::Builtin => unreachable!("builtin keeps the initial layout"),
        }
    }

    fn applied(&mut self, round: i64, plan: &Plan, fallback: &Value) {
        if let CoopPlacement::Provider(p) = &mut self.policy {
            p.applied(round, plan, fallback);
        }
        if let Some(rows) = &mut self.rows {
            rows.push(json!({"round": round, "plan": teach::plan_out(plan), "fallback": fallback}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coop::Coop;
    use crate::data::{version_dir, Data};
    use crate::game::{Kind, Phase};

    struct External {
        rejected: bool,
    }

    impl PlacementProvider for External {
        fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String> {
            assert_eq!(request.round, 1);
            assert!(!request.boss);
            assert_eq!(request.current.len(), 1);
            Ok(Proposal::new(vec![], "external"))
        }

        fn applied(&mut self, _: i64, plan: &Plan, fallback: &Value) {
            assert_eq!(plan.len(), 1);
            self.rejected = fallback.as_str().is_some_and(|s| s.starts_with("illegal:"));
        }
    }

    fn setup(g: &mut Game) {
        g.round = 1;
        g.phase = Phase::Prep;
        g.wave = Some(crate::waves::build_normal_wave(g.d, &g.setup, g.round));
        let piece = g.new_piece(Kind::Chess, g.d.cid("chess_char_4_03_a").unwrap());
        g.board.set((9, 2), piece);
    }

    #[test]
    fn seats_keep_independent_accepted_histories_and_replay_them() {
        let _view = crate::diy::ViewGuard::new();
        let d = Data::load(&version_dir(), "mode_multi_abyss");
        let cfg = Cfg::for_seat();
        let mut external = External { rejected: false };
        let mut c = Coop::new(&d, 137);
        for (seat, policy) in [
            CoopPlacement::Legacy,
            CoopPlacement::Builtin,
            CoopPlacement::Provider(&mut external),
            CoopPlacement::Builtin,
        ]
        .into_iter()
        .enumerate()
        {
            let g = c.take(seat);
            setup(g);
            let initial = teach::board_plan(g);
            let mut trnd = teach::TeachRng::new(137);
            let mut layout = SeatPlacement::new(&cfg, policy);
            layout.place(g, &mut trnd, &mut vec![]).unwrap();
            let mut result = json!({});
            layout.finish(&mut result).unwrap();
            assert_eq!(result["placement_fallbacks"], u8::from(seat == 2));
            let rows = result["placements"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["plan"], teach::plan_out(&initial));
            let mut replay = SeatPlacement::new(&cfg, CoopPlacement::recorded(rows).unwrap());
            replay.place(g, &mut trnd, &mut vec![]).unwrap();
            replay.finish(&mut result).unwrap();
            assert_eq!(result["placement_fallbacks"], 0);
            assert_eq!(teach::board_plan(g), initial);
        }
        assert!(external.rejected);
    }

    #[test]
    fn provider_sees_the_assigned_boss_template_and_side() {
        #[derive(Default)]
        struct Capture(Value);
        impl PlacementProvider for Capture {
            fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String> {
                assert!(request.boss);
                self.0 = request.state;
                Ok(Proposal::new(request.current.clone(), "echo"))
            }
        }

        let _view = crate::diy::ViewGuard::new();
        let d = Data::load(&version_dir(), "mode_multi_abyss");
        let mut c = Coop::new(&d, 137);
        let cfg = Cfg::for_seat();
        let round = d.boss_round();
        // Pair order, not seat number, determines the right side.
        super::super::assign_boss_fields(&mut c, &[vec![2, 0], vec![1]], round, "boss_1");
        for (seat, id, routes, side, offset) in [
            (2, "act3autochess_h07_01", 23, "L", 0),
            (0, "act3autochess_h07_01", 23, "R", 8),
            (1, "act3autochess_h07_01_s", 11, "L", 0),
        ] {
            let g = c.take(seat);
            g.round = round;
            g.phase = Phase::Prep;
            g.boss_id = Some("boss_1".into());
            let piece = g.new_piece(Kind::Chess, d.cid("chess_char_4_03_a").unwrap());
            g.board.set((9, 2), piece);
            let mut capture = Capture::default();
            let mut layout = SeatPlacement::new(&cfg, CoopPlacement::Provider(&mut capture));
            layout.place(g, &mut teach::TeachRng::new(137), &mut vec![]).unwrap();
            let state = capture.0;
            assert_eq!(state["wave"]["id"], id);
            assert_eq!(state["wave"]["routes"].as_array().unwrap().len(), routes);
            assert_eq!(state["side"], side);
            assert_eq!(state["colOffset"], offset);
        }
    }

    #[test]
    fn scorer_failure_counts_once_and_replay_keeps_the_accepted_plan() {
        let _view = crate::diy::ViewGuard::new();
        let d = Data::load(&version_dir(), "mode_multi_abyss");
        let mut cfg = Cfg::for_seat();
        cfg.pick = Some(teach::PickCfg {
            ports: vec![0], // Reserved destination port: the scorer connection fails.
            gate: 0.5,
            all: true,
        });
        let mut g = Game::new(&d, 137);
        setup(&mut g);
        let initial = teach::board_plan(&g);
        let mut trnd = teach::TeachRng::new(137);
        let mut layout = SeatPlacement::new(&cfg, CoopPlacement::Legacy);
        let mut result = json!({});
        layout.place(&mut g, &mut trnd, &mut vec![]).unwrap();
        layout.finish(&mut result).unwrap();
        assert_eq!(result["placement_fallbacks"], 1);
        let rows = result["placements"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["plan"], teach::plan_out(&initial));
        assert!(rows[0]["fallback"].as_str().unwrap().starts_with("scorer"));

        let mut replay = SeatPlacement::new(&cfg, CoopPlacement::recorded(rows).unwrap());
        replay.place(&mut g, &mut trnd, &mut vec![]).unwrap();
        replay.finish(&mut result).unwrap();
        assert_eq!(result["placement_fallbacks"], 0);
        assert_eq!(teach::board_plan(&g), initial);
    }

    #[test]
    #[ignore = "requires ACT3_TEST_POLICY, its feature settings and multiplayer battle tables"]
    fn full_match_with_external_and_recorded_seats() {
        struct Echo(usize);
        impl PlacementProvider for Echo {
            fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String> {
                self.0 += 1;
                Ok(Proposal::new(request.current.clone(), "external"))
            }
        }
        let net = std::env::var("ACT3_TEST_POLICY").unwrap();
        let sh = Shared::load_mode(Some(&net), "mode_multi_abyss");
        let cfg = Cfg::for_seat();
        let mut echo = Echo(0);
        let policies = [
            CoopPlacement::Provider(&mut echo),
            CoopPlacement::Builtin,
            CoopPlacement::Legacy,
            CoopPlacement::Builtin,
        ];
        let play = |policies| {
            run_coop_with_placement(&sh, &cfg, 137, policies)
                .unwrap()
                .into_iter()
                .map(|out| serde_json::from_str::<Value>(&out.real.unwrap()).unwrap())
                .collect::<Vec<_>>()
        };
        let results = play(policies);
        assert_eq!(results.len(), SEATS);
        let replay = std::array::from_fn(|seat| {
            let layouts = results[seat]["placements"].as_array().unwrap();
            assert!(!layouts.is_empty());
            CoopPlacement::recorded(layouts).unwrap()
        });
        let repeated = play(replay);
        assert!(echo.0 > 0);
        assert_eq!(results[0]["placements"].as_array().unwrap().len(), echo.0);
        for (original, restored) in results.iter().zip(repeated) {
            for key in ["placements", "placement_fallbacks", "lp", "win", "fa", "hc"] {
                assert_eq!(original[key], restored[key], "{key}");
            }
        }
    }

    #[test]
    fn replay_fails_on_missing_illegal_or_unused_layouts() {
        let d = Data::load(&version_dir(), "mode_multi_abyss");
        let cfg = Cfg::for_seat();
        let mut g = Game::new(&d, 137);
        setup(&mut g);
        let mut trnd = teach::TeachRng::new(137);
        for rows in [vec![], vec![json!({"round": 1, "plan": []})]] {
            let mut replay = SeatPlacement::new(&cfg, CoopPlacement::recorded(&rows).unwrap());
            assert!(replay.place(&mut g, &mut trnd, &mut vec![]).is_err());
        }
        let unused = CoopPlacement::recorded(&[json!({"round": 2, "plan": []})]).unwrap();
        assert!(SeatPlacement::new(&cfg, unused)
            .finish(&mut json!({}))
            .is_err());
    }
}
