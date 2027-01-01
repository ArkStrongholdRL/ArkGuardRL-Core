//! What a resident placement model is to the engine. Training, live play and snapshot calls all ask it here.
use super::{plan::plan_out, Prep, Proposal};
use serde_json::{json, Value};

/// Immutable weights that lay out one public preparation board (snapshot::state_of).
pub trait PlacementModel: Send + Sync + std::panic::RefUnwindSafe {
    /// The file the weights came from. Registrations of one file share it.
    fn path(&self) -> &str;
    /// The game data version the weights were exported for.
    fn version(&self) -> &str;
    /// Reads `state.summons` and decides which summons stand. Otherwise the engine fields them.
    fn summons(&self) -> bool;
    /// The proposal is final: no scorer, teacher battle or hidden-stage probe may replace it.
    fn direct(&self) -> bool;
    /// `alternatives` also asks for the layouts ranked below the choice. Without a legal layout the board stays and
    /// `fallback` tells why. Err: a request the model does not serve.
    fn propose(&self, state: Value, alternatives: bool, prep: Option<&Prep>) -> Result<Proposal, String>;
    /// The sampled generator behind the weights, for a scorer that picks among its samples.
    #[cfg(feature = "native-placement")]
    fn sampler(&self) -> Option<&crate::gen::GenRs> { None }
}

fn alternatives(answer: &Proposal) -> Value {
    answer.alternatives.iter().map(|(name, plan)| json!([name, plan_out(plan)])).collect()
}

/// A live seat's layout and the runners-up, as live::layout reads them.
pub fn live_answer(model: &dyn PlacementModel, state: &Value, prep: Option<&Prep>) -> Result<Value, String> {
    let want = crate::version::version();
    if model.version() != want {
        return Err(format!("formation weights are for {}, this engine runs {want}", model.version()));
    }
    let start: Vec<Value> = state["pieces"].as_array().into_iter().flatten().filter(|p| p["at"].is_string())
        .map(|p| json!([p["uid"], p["at"], p["d"].as_str().unwrap_or("RIGHT")])).collect();
    let answer = model.propose(state.clone(), true, prep)?;
    let changed = super::plan::sig_of(&answer.plan) != super::plan::sig_of(&super::parse_plan(&Value::Array(start))?);
    Ok(json!({ "plan": plan_out(&answer.plan), "changed": changed, "fallback": answer.fallback, "source": answer.source,
               "alternatives": alternatives(&answer), "whole": model.summons() }))
}

/// Answer a bare observation or the native {"state": ...} envelope. The public snapshot is the complete input.
pub fn place_snapshot(model: &dyn PlacementModel, input: &mut Value, prep: Option<&Prep>) -> Result<Value, String> {
    let began = std::time::Instant::now();
    let wanted = input.get("alternatives").and_then(Value::as_bool).unwrap_or(false);
    let mut state = if input["state"].is_object() {
        let mut state = input["state"].take();
        // External requests send summons alongside the public board.
        if state["summons"].is_null() && input["summons"].is_array() {
            state["summons"] = input["summons"].take();
        }
        state
    } else {
        input.take()
    };
    let obj = state.as_object_mut().ok_or("expected a preparation snapshot")?;
    if let Some(v) = obj.get("version").and_then(Value::as_str) {
        if v != model.version() {
            return Err(format!("snapshot {v}, weights {}", model.version()));
        }
    }
    obj.retain(|key, _| {
        matches!(key.as_str(), "stage" | "round" | "boss" | "hidden" | "bossId" | "wave" | "deployMap" | "noSummon" | "band"
            | "lp" | "lvl" | "cap" | "P" | "actLayers" | "pieces" | "summons" | "bonds" | "layers")
    });
    let round = state["round"].as_u64().filter(|v| (1..=15).contains(v)).ok_or("invalid round")?;
    if state["boss"].as_bool() != Some(round >= 14) {
        return Err("expected boss=false in rounds 1-13 and boss=true in rounds 14-15".into());
    }
    if !state["stage"].is_string() || !state["wave"].is_object() || !state["deployMap"].is_array() || !state["pieces"].is_array() {
        return Err("missing stage, wave, deployMap or pieces".into());
    }
    let answer = model.propose(state, wanted, prep)?;
    if let Some(reason) = answer.fallback.as_str() {
        return Err(format!("no direct deployment: {reason}"));
    }
    let ms = (began.elapsed().as_secs_f64() * 1e4).round() / 10.0;
    let mut out = json!({ "plan": plan_out(&answer.plan), "source": answer.source, "ms": ms, "version": model.version() });
    if wanted { out["alternatives"] = alternatives(&answer); }
    Ok(out)
}
