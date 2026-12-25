//! Episode-scoped placement. Pool workers share immutable weights, never a policy selector.
use super::{bad, Cmd, Driver, Event, Leave};
use pyo3::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::panic::resume_unwind;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use stronghold_rs::env::Cfg;
#[cfg(feature = "native-placement")]
use stronghold_rs::gen::{GenRs, ScorerRs};
use stronghold_rs::placement::{parse_plan, PlacementProvider, Proposal, Request};
use stronghold_rs::teach::{self, plan_out, Generator, Plan};
#[cfg(feature = "native-placement")]
use stronghold_rs::teach::GenCfg;

#[cfg(feature = "native-placement")]
pub(super) struct Models {
    leader: Arc<GenRs>,
    normal: Arc<GenRs>,
    scorer: Option<Arc<ScorerRs>>,
}

#[cfg(feature = "native-placement")]
impl Models {
    /// Registered bundles own the cache. Failed registrations leave no partially loaded weights.
    pub(super) fn load(
        registered: &BTreeMap<String, Arc<Self>>,
        leader: &str,
        normal: Option<&str>,
        scorer: Option<&str>,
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
        Ok(Self { leader, normal, scorer })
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
        let mut plans = BTreeMap::new();
        for row in rows {
            let r = row["round"].as_i64().filter(|&r| r > 0).ok_or_else(|| bad("missing layout round"))?;
            let plan = parse_plan(&row["plan"]).map_err(bad)?;
            if plans.insert(r, plan).is_some() {
                return Err(bad(format!("duplicate layout in round {r}")));
            }
        }
        Ok(Self::Recorded(Arc::new(plans)))
    }

    /// The legacy battle-search code may replace a proposal using simulated candidates.
    /// Until it reports the accepted actions, don't present a partial trace as replayable.
    pub(super) fn replayable(&self) -> bool {
        !matches!(self, Self::Legacy(cfg) if cfg.gen.is_some() &&
            (teach::gen_search_cfg().is_some() || teach::gen_search_normal_cfg().is_some()))
    }
}

impl PlacementProvider for Driver<'_> {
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
                Generator::native(&cfg, model, scorer).propose(request)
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
                        Ok(Cmd::Save(reply)) => self.save_to(reply),
                        Ok(Cmd::Describe(reply)) => { let _ = reply.send(message.clone()); }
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
