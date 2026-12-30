//! Episode-scoped placement. Pool workers share immutable weights, never a policy selector.
use super::{bad, Cmd, Driver, Event, Leave};
use pyo3::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::panic::resume_unwind;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use stronghold_rs::env::Cfg;
use stronghold_rs::game::Plan;
#[cfg(feature = "native-placement")]
use stronghold_rs::gen::{GenRs, ScorerRs};
#[cfg(feature = "native-placement")]
use stronghold_rs::placement::generator::GenCfg;
use stronghold_rs::placement::generator::{self, Generator};
use stronghold_rs::placement::plan::plan_out;
use stronghold_rs::placement::{recorded_plans, PlacementProvider, Proposal, Request};
use stronghold_rs::rehearsal::Budget;

/// A resident, immutable lower policy. No game pool, data directory or
/// economy policy is needed. Concurrent calls release the GIL.
#[cfg(feature = "native-placement")]
#[pyclass(frozen)]
pub(super) struct Act3Formation {
    model: GenRs,
}

#[cfg(feature = "native-placement")]
#[pymethods]
impl Act3Formation {
    #[new]
    fn new(py: Python<'_>, path: &str) -> PyResult<Self> {
        let model = py.detach(|| GenRs::load(path)).map_err(bad)?;
        if !model.is_formation() {
            return Err(bad("expected a direct formation bundle"));
        }
        Ok(Self { model })
    }

    #[getter]
    fn version(&self) -> &str { &self.model.version }

    /// Takes one public preparation snapshot as JSON and returns a deployment as JSON.
    fn place(&self, py: Python<'_>, snapshot: &str) -> PyResult<String> {
        py.detach(|| -> Result<String, String> {
            let mut state = serde_json::from_str(snapshot).map_err(|e| e.to_string())?;
            self.model.place_snapshot(&mut state).map(|decision| decision.to_string())
        }).map_err(bad)
    }
}

#[cfg(feature = "native-placement")]
impl Act3Formation {
    /// A live seat's layout and the runners-up, as `live::layout` reads them.
    pub(super) fn respond(&self, state: &Value) -> Result<Value, String> {
        self.respond_with_prep(state, None)
    }
    pub(super) fn respond_with_prep(&self, state: &Value, prep: Option<&stronghold_rs::placement::Prep>) -> Result<Value, String> {
        let want = stronghold_rs::version::version();
        if self.model.version != want {
            return Err(format!("formation weights are for {}, this engine runs {want}", self.model.version));
        }
        let mut r = self.model.respond_with_prep(&json!({ "state": state, "mode": "b", "alternatives": true }), prep)?;
        Ok(json!({ "plan": r["plan"].take(), "changed": r["changed"], "fallback": r["fallback"].take(),
                   "source": r["src"].take(), "alternatives": r["alternatives"].take(), "whole": self.model.has_summon() }))
    }
}

#[cfg(feature = "native-placement")]
pub(super) struct Models {
    leader: Arc<GenRs>,
    normal: Arc<GenRs>,
    scorer: Option<Arc<ScorerRs>>,
    rehearsal: Option<Budget>,
}

#[cfg(feature = "native-placement")]
impl Models {
    /// Registered bundles own the cache. Failed registrations leave no partially loaded weights.
    pub(super) fn load(
        registered: &BTreeMap<String, Arc<Self>>,
        leader: &str,
        normal: Option<&str>,
        scorer: Option<&str>,
        rehearsal: Option<Budget>,
    ) -> Result<Self, String> {
        let generator = |path: &str| {
            registered.values().flat_map(|m| [&m.leader, &m.normal])
                .find(|m| m.path == path).cloned()
                .map_or_else(|| GenRs::load_current(path).map(Arc::new), Ok)
        };
        let leader = generator(leader)?;
        let normal = match normal {
            Some(path) if path != leader.path => generator(path)?,
            _ => Arc::clone(&leader),
        };
        let scorer = scorer.map(|path| {
            registered.values().filter_map(|m| m.scorer.as_ref())
                .find(|m| m.path == path).cloned()
                .map_or_else(|| ScorerRs::load(path).map(Arc::new), Ok)
        }).transpose()?;
        Ok(Self { leader, normal, scorer, rehearsal })
    }
}

#[derive(Clone)]
pub(super) enum Policy {
    Legacy(Arc<Cfg>),
    Builtin,
    #[cfg(feature = "native-placement")]
    Native(Arc<Models>),
    Recorded(Arc<BTreeMap<i64, Plan>>),
    External,
}

impl Policy {
    pub(super) fn recorded(raw: &str) -> PyResult<Self> {
        let rows: Vec<Value> = serde_json::from_str(raw).map_err(bad)?;
        let plans = recorded_plans(&rows).map_err(bad)?;
        Ok(Self::Recorded(Arc::new(plans)))
    }

    /// The legacy battle-search code may replace a proposal using simulated candidates.
    /// Until it reports the accepted actions, don't present a partial trace as replayable.
    pub(super) fn replayable(&self) -> bool {
        !matches!(self, Self::Legacy(cfg) if cfg.gen.is_some() &&
            (generator::gen_search_cfg().is_some() || generator::gen_search_normal_cfg().is_some()))
    }
}

impl PlacementProvider for Driver<'_> {
    fn direct_only(&self, boss: bool) -> bool {
        match &self.job.policy {
            #[cfg(feature = "native-placement")]
            Policy::Native(models) => {
                if boss { models.leader.is_formation() } else { models.normal.is_formation() }
            }
            Policy::Legacy(cfg) => cfg.gen.as_ref().is_some_and(|gc| gc.all || boss)
                && generator::direct_formation(boss),
            _ => false,
        }
    }

    fn rehearsal(&self, _boss: bool) -> Option<Budget> {
        match &self.job.policy {
            #[cfg(feature = "native-placement")]
            Policy::Native(models) => models.rehearsal,
            _ => None,
        }
    }

    fn keep_current(&self, boss: bool) -> bool {
        match &self.job.policy {
            Policy::Builtin => true,
            Policy::Legacy(cfg) => !cfg.gen.as_ref().is_some_and(|gc| gc.all || boss),
            _ => false,
        }
    }

    fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String> {
        match &self.job.policy {
            Policy::Builtin => Ok(Proposal::new(request.current.clone(), "builtin")),
            Policy::Legacy(cfg) => match cfg.gen.as_ref().filter(|gc| gc.all || request.boss) {
                Some(gc) => Generator::legacy(gc, request.boss).propose(request),
                None => Ok(Proposal::new(request.current.clone(), "builtin")),
            },
            #[cfg(feature = "native-placement")]
            Policy::Native(models) => {
                let cfg = GenCfg { all: true, mode: Some("b".into()), ports: vec![], k: None };
                let (model, scorer) = if request.boss {
                    (models.leader.as_ref(), None)
                } else {
                    (models.normal.as_ref(), models.scorer.as_deref())
                };
                let mut generator = Generator::native(&cfg, model, scorer);
                generator.alternatives = models.rehearsal.is_some();
                generator.propose(request)
            }
            Policy::Recorded(plans) => {
                let plan = plans.get(&request.round)
                    .unwrap_or_else(|| panic!("missing recorded layout in round {}", request.round));
                Ok(Proposal::new(plan.clone(), "recorded"))
            }
            Policy::External => {
                // Transport-only identity. Re-entering a saved decision must issue a fresh request.
                static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
                let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
                let message = json!({
                    "request_id": id, "round": request.round, "boss": request.boss, "seed": request.seed,
                    "state": request.state, "summons": request.summons,
                    "current": plan_out(request.current), "core": self.job.core,
                }).to_string();
                if self.tx.send((self.env, self.ep, Event::Layout(id, message.clone()))).is_err() {
                    resume_unwind(Box::new(Leave));
                }
                loop {
                    match self.rx.recv() {
                        Ok(Cmd::Layout(plan)) => return Ok(Proposal::new(plan, "external")),
                        #[cfg(feature = "native-placement")]
                        Ok(Cmd::Propose(models, reply)) => {
                            let model = if request.boss { &models.leader } else { &models.normal };
                            let mut input = json!({"state":request.state, "summons":request.summons, "alternatives":true});
                            let output = model.place_with_prep(&mut input, Some(request.prep));
                            let _ = reply.send(output.map(|v| v.to_string()));
                        }
                        Ok(Cmd::Save(reply)) => self.save_to(reply),
                        Ok(Cmd::Describe(_, reply)) => { let _ = reply.send(message.clone()); }
                        Ok(Cmd::New(ep, job)) => {
                            *self.next = Some((ep, job));
                            resume_unwind(Box::new(Leave));
                        }
                        Ok(Cmd::Act(_)) => unreachable!(),
                        Err(_) => resume_unwind(Box::new(Leave)),
                    }
                }
            }
        }
    }

    fn applied(&mut self, round: i64, plan: &Plan, fallback: &Value) {
        if matches!(self.job.policy, Policy::Recorded(_)) && !fallback.is_null() {
            panic!("recorded layout rejected in round {round}: {fallback}");
        }
        self.job.layouts.push(json!({"round": round, "plan": plan_out(plan), "fallback": fallback}));
    }
}
