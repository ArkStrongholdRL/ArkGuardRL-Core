//! Apply engine actions and overwrite only the fields supplied by the reader.
mod checkpoint;
mod observe;
mod slots;
mod view;
use view::{complete_row, path};
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct View {
    state: Value,
    stats: Value,
    needs: std::collections::BTreeMap<String, String>,
    // Identity hints survive split observations and checkpoints, never a location.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    slot_hints: std::collections::BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize)]
pub struct Session<'d> {
    #[serde(skip)]
    game: Option<Game<'d>>,
    schema: u32,
    version: String,
    mode: String,
    seq: u64,
    frame: u64,
    high_water: u64,
    current: View,
}

const AREAS: [&str; 3] = ["hand", "temp", "board"];
const ROUND_STATS: [&str; 7] = [
    "steps",
    "buys",
    "sells",
    "spent",
    "refreshes",
    "gainedChess",
    "arts",
];

impl<'d> Session<'d> {
    pub fn open(sh: &'d Shared, req: &Value) -> Res<Self> {
        let mut s = if let Some(save) = req.get("save") {
            serde_json::from_value::<Self>(save.clone()).map_err(|e| e.to_string())?
        } else {
            if !req["state"]["self"].is_object() || !req["stats"].is_object() {
                return Err("invalid initial view".into());
            }
            let mut stats = req["stats"].clone();
            if flag(req, "opening") {
                if int(&req["state"]["match"], "round") != Some(1) {
                    return Err("opening requires round one".into());
                }
                for key in ROUND_STATS.into_iter().chain(["gold"]) {
                    if stats.get(key).is_none() {
                        stats[key] = json!(0);
                    }
                }
                for key in ["extra", "counters"] {
                    if stats.get(key).is_none() {
                        stats[key] = json!({});
                    }
                }
            }
            let mut state = req["state"].clone();
            if flag(req, "opening") && state["self"]["uidBase"].is_null() {
                state["self"]["uidBase"] = json!(0);
            }
            Self {
                schema: 3,
                game: None,
                version: text(req, "version").unwrap_or("").into(),
                mode: sh.d.mode_id.clone(),
                seq: 0,
                frame: 0,
                high_water: 0,
                current: View {
                    state,
                    stats,
                    needs: Default::default(),
                    slot_hints: Default::default(),
                },
            }
        };
        if s.schema != 3
            || s.mode != sh.d.mode_id
            || s.version != transaction::VERSION
            || text(&sh.d.config["version"], "id") != Some(&s.version)
        {
            return Err("unsupported checkpoint, mode or data version".into());
        }
        if s.high_water > 1_000_000_000 || s.seq == u64::MAX {
            return Err("invalid checkpoint bounds".into());
        }
        s.current.normalize(&mut s.high_water)?;
        s.validate(sh, &s.current)?;
        if let Some(save) = req.get("save") {
            let _guard = ViewGuard::new();
            s.game = checkpoint::load(sh, &s.current, &save["engine"])?;
        }
        Ok(s)
    }

    fn validate(&self, sh: &'d Shared, v: &View) -> Res<()> {
        if text(&v.state["config"], "modeId").is_some_and(|m| m != self.mode)
            || !int(&v.state["match"], "round").is_some_and(|r| sh.d.supports_round(r))
        {
            return Err("invalid mode or round".into());
        }
        Ok(())
    }

    pub fn request(&mut self, sh: &'d Shared, req: &Value) -> Res<Value> {
        match text(req, "method") {
            Some("save") => {
                let mut save = serde_json::to_value(&*self).map_err(|e| e.to_string())?;
                if let Some(game) = &self.game {
                    save["engine"] = checkpoint::save(game);
                }
                Ok(save)
            }
            Some("view") => Ok(
                json!({"state":self.current.state,"stats":self.current.stats,"needs":self.current.needs,
                "seq":self.seq,"frame":self.frame,"highWater":self.high_water}),
            ),
            Some("invest_repeat") => {
                let layers = req["layers"].as_u64().ok_or("invalid investor layers")?;
                let id = sh.d.bid("investShip").ok_or("missing investor bond")?;
                Ok(json!(crate::effects::active_invest_repeat(
                    &sh.d.bond(id).raw,
                    layers as f64
                )))
            }
            Some("issue") => self.issue(sh, req),
            Some("observe") => self.observe(sh, req),
            _ => Err("unknown session request".into()),
        }
    }

    fn issue(&mut self, sh: &'d Shared, req: &Value) -> Res<Value> {
        let seq = req["seq"].as_u64().ok_or("missing sequence")?;
        if seq == 0 {
            return Err("sequences start at one".into());
        }
        if seq <= self.seq {
            return Ok(json!({"status":"duplicate","seq":seq}));
        }
        if seq != self.seq + 1 {
            return Err("out of order action".into());
        }
        let a = &req["action"];
        let op = text(a, "op").ok_or("missing op")?;
        if !matches!(
            op,
            "buy" | "sell" | "reward" | "refresh" | "upgrade" | "freeze" | "gain"
        ) {
            return Err("unsupported action".into());
        }
        let missing = self.current.missing(op);
        if !missing.is_empty() {
            return Ok(
                json!({"status":"partial","applied":false,"observe":missing,"reason":"missing input"}),
            );
        }
        let _view = ViewGuard::new();
        let mut candidate = self.game.clone();
        let (mut result, mut next) = match Self::advance(sh, &self.current, &mut candidate, a) {
            Ok(r) => r,
            Err(reason) => return Ok(json!({"status":"rejected","applied":false,"reason":reason})),
        };
        if result["patch"].as_object().is_none_or(|m| m.is_empty()) {
            result["applied"] = json!(false);
            return Ok(result);
        }
        if op == "gain" && text(a, "source") == Some("prep") && result["status"] != "exact" {
            // A scheduled batch is optional. The reader can still resolve it
            // normally, but must never apply half of it and then read it again.
            result["applied"] = json!(false);
            result["patch"] = json!({});
            return Ok(result);
        }
        if op == "gain" {
            result["patch"]
                .as_object_mut()
                .unwrap()
                .remove("fundsDelta");
            result["patch"].as_object_mut().unwrap().remove("funds");
        }
        let mut high = self.high_water;
        if let Some(uid) = result["allocatedThrough"].as_u64() {
            high = high.max(uid);
        }
        next.normalize(&mut high)?;
        self.high_water = high;
        self.game = candidate;
        self.current = next;
        self.seq = seq;
        result["applied"] = json!(true);
        result["seq"] = json!(seq);
        Ok(result)
    }

    fn advance(
        sh: &'d Shared,
        view: &View,
        game: &mut Option<Game<'d>>,
        action: &Value,
    ) -> Res<(Value, View)> {
        let op = text(action, "op").ok_or("missing action")?;
        let req = json!({"state":view.state,"stats":view.stats,"action":action,"version":transaction::VERSION});
        if game.is_none() {
            *game = Some(transaction::import(sh, &req)?);
        }
        let g = game.as_mut().unwrap();
        let (result, observable) = transaction::run(sh, &req, Some(g))?;
        let mut next = view.clone();
        if result["patch"].as_object().is_some_and(|m| !m.is_empty()) {
            if !observable {
                // A drawn result cannot be trusted, including its side effects.
                *game = None;
            } else {
                transaction::export(g, &mut next.state, &mut next.stats, op);
            }
            if op == "upgrade" {
                next.remap_expanded_shelf(list(&view.state["self"]["shop"], "slots").len());
            }
            next.mask_unknown(&result);
        }
        Ok((result, next))
    }
}
