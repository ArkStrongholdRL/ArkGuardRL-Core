//! The public preparation snapshot is the complete input to the direct policy.
use super::GenRs;
use serde_json::{json, Value};

impl GenRs {
    /// Accept a bare observation or the native {"state": ...} envelope.
    pub fn place_snapshot(&self, input: &mut Value) -> Result<Value, String> {
        self.place_with_prep(input, None)
    }

    pub fn place_with_prep(&self, input: &mut Value, prep: Option<&crate::placement::Prep>) -> Result<Value, String> {
        let alternatives = input.get("alternatives").and_then(Value::as_bool).unwrap_or(false);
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
        let obj = state
            .as_object_mut()
            .ok_or("expected a preparation snapshot")?;
        if let Some(v) = obj.get("version").and_then(Value::as_str) {
            if v != self.version {
                return Err(format!("snapshot {v}, weights {}", self.version));
            }
        }
        obj.retain(|key, _| {
            matches!(
                key.as_str(),
                "stage"
                    | "round"
                    | "boss"
                    | "hidden"
                    | "bossId"
                    | "wave"
                    | "deployMap"
                    | "noSummon"
                    | "band"
                    | "lp"
                    | "lvl"
                    | "cap"
                    | "P"
                    | "actLayers"
                    | "pieces"
                    | "summons"
                    | "bonds"
                    | "layers"
            )
        });
        let round = state["round"]
            .as_u64()
            .filter(|v| (1..=15).contains(v))
            .ok_or("invalid round")?;
        if state["boss"].as_bool() != Some(round >= 14) {
            return Err("expected boss=false in rounds 1-13 and boss=true in rounds 14-15".into());
        }
        if !state["stage"].is_string()
            || !state["wave"].is_object()
            || !state["deployMap"].is_array()
            || !state["pieces"].is_array()
        {
            return Err("missing stage, wave, deployMap or pieces".into());
        }
        let mut req = json!({"mode":"b", "alternatives":alternatives});
        req["state"] = state;
        let mut r = self.respond_with_prep(&req, prep)?;
        if let Some(reason) = r["fallback"].as_str() {
            return Err(format!("no direct deployment: {reason}"));
        }
        let mut out = json!({"plan":r["plan"].take(),"source":r["src"],"ms":r["ms"],"version":self.version});
        if alternatives { out["alternatives"] = r["alternatives"].take(); }
        Ok(out)
    }
}
