//! Episode-scoped placement. Pool workers share immutable weights, never a policy selector.
use super::{bad, Cmd, Driver, Event, Leave};
use pyo3::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::panic::resume_unwind;
use std::sync::Arc;
use stronghold_rs::env::Cfg;
#[cfg(feature = "native-placement")]
use stronghold_rs::gen::{GenRs, ScorerRs};
use stronghold_rs::placement::{parse_plan, PlacementProvider, Proposal, Request};
use stronghold_rs::teach::{self, plan_out, Generator, Plan};
#[cfg(feature = "native-placement")]
use stronghold_rs::teach::GenCfg;

#[cfg(feature = "native-placement")]
pub(super) struct Models {
    leader: GenRs,
    normal: Option<GenRs>,
    scorer: Option<ScorerRs>,
}

#[cfg(feature = "native-placement")]
impl Models {
    pub(super) fn load(leader: &str, normal: Option<&str>, scorer: Option<&str>) -> Result<Self, String> {
        Ok(Self {
            leader: GenRs::load_current(leader)?,
            normal: normal.map(GenRs::load_current).transpose()?,
            scorer: scorer.map(ScorerRs::load).transpose()?,
        })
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

    pub(super) fn enabled(&self, boss: bool) -> bool {
        match self {
            // Legacy battle search evaluates candidates on game copies in the original loop.
            Self::Legacy(cfg) => cfg.gen.as_ref().is_some_and(|gc| gc.all || boss)
                && teach::gen_search_cfg().is_none() && teach::gen_search_normal_cfg().is_none(),
            _ => true,
        }
    }
}

impl PlacementProvider for Driver<'_> {
    fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String> {
        match &self.job.policy {
            Policy::Builtin => Ok(Proposal::new(request.current.clone(), "builtin")),
            Policy::Legacy(cfg) => Generator::legacy(cfg.gen.as_ref().unwrap(), request.boss).propose(request),
            #[cfg(feature = "native-placement")]
            Policy::Native(models) => {
                let cfg = GenCfg { all: true, mode: Some("b".into()), ports: vec![], k: None };
                let (model, scorer) = if request.boss {
                    (&models.leader, None)
                } else {
                    (models.normal.as_ref().unwrap_or(&models.leader), models.scorer.as_ref())
                };
                Generator::native(&cfg, model, scorer).propose(request)
            }
            Policy::Recorded(plans) => {
                let plan = plans.get(&request.round)
                    .unwrap_or_else(|| panic!("missing recorded layout in round {}", request.round));
                Ok(Proposal::new(plan.clone(), "recorded"))
            }
            Policy::External => {
                let message = json!({
                    "round": request.round, "boss": request.boss, "seed": request.seed,
                    "state": request.state, "summons": request.summons,
                    "current": plan_out(request.current), "core": self.job.core,
                }).to_string();
                if self.tx.send((self.env, self.ep, Event::Layout(message.clone()))).is_err() {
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
