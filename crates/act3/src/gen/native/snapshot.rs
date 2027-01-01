//! The native bundles as placement models.
use super::GenRs;
use crate::placement::{model::{self, PlacementModel}, parse_plan, Prep, Proposal};
use serde_json::{json, Value};

impl PlacementModel for GenRs {
    fn path(&self) -> &str { &self.path }
    fn version(&self) -> &str { &self.version }
    fn summons(&self) -> bool { self.has_summon() }
    fn direct(&self) -> bool { self.is_formation() }
    fn sampler(&self) -> Option<&GenRs> { Some(self).filter(|m| !m.is_formation()) }

    fn propose(&self, state: Value, alternatives: bool, prep: Option<&Prep>) -> Result<Proposal, String> {
        let mut r = self.respond_with_prep(&json!({ "state": state, "mode": "b", "alternatives": alternatives }), prep)?;
        Ok(Proposal {
            plan: parse_plan(&r["plan"])?, gain: Value::Null, mode: r["mode"].take(), source: r["src"].take(), fallback: r["fallback"].take(),
            alternatives: r["alternatives"].as_array().into_iter().flatten()
                .filter_map(|x| Some((x[0].as_str()?.to_owned(), parse_plan(&x[1]).ok()?))).collect(),
        })
    }
}

impl GenRs {
    /// See placement::model::place_snapshot.
    pub fn place_snapshot(&self, input: &mut Value) -> Result<Value, String> { model::place_snapshot(self, input, None) }
}
