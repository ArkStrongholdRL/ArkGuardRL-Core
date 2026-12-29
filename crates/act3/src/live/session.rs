//! Apply engine actions and overwrite only the fields supplied by the reader.
mod checkpoint;
mod observe;
mod slots;
mod view;
use super::*;
use serde::{Deserialize, Serialize};
use view::{complete_row, path};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct View {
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
    #[serde(default)]
    prep_due: bool,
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
                prep_due: false,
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
            Some("view") => {
                let _guard = ViewGuard::new();
                let mut view = json!({"state":self.current.state,"stats":self.current.stats,"needs":self.current.needs,
                    "seq":self.seq,"frame":self.frame,"highWater":self.high_water});
                let imported;
                let game = if let Some(g) = &self.game {
                    Some(g)
                } else {
                    imported = transaction::import(sh, &view).ok();
                    imported.as_ref()
                };
                if let Some(g) = game.filter(|_| !self.current.needs.contains_key("/self/command"))
                {
                    if let Some(mut c) = transaction::command(g) {
                        let blocked = flag(&view["state"]["self"]["shop"], "rewardPending")
                            || view["state"]["self"]["shop"]["rewardOffer"].is_object();
                        let reason = if blocked {
                            Some("specialRecruit")
                        } else {
                            g.command_skill().and_then(|s| g.command_reason(s))
                        };
                        c["reason"] = json!(reason);
                        c["usable"] = json!(!blocked && g.command_usable());
                        c["targets"] = json!(g
                            .command_targets()
                            .iter()
                            .filter(|_| !blocked)
                            .map(|t| t.json())
                            .collect::<Vec<_>>());
                        view["command"] = c;
                    }
                }
                Ok(view)
            }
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
            "buy"
                | "sell"
                | "reward"
                | "refresh"
                | "upgrade"
                | "freeze"
                | "gain"
                | "move"
                | "equip"
                | "destroy"
                | "command"
        ) {
            return Err("unsupported action".into());
        }
        let mut input = std::borrow::Cow::Borrowed(&self.current);
        if op == "gain" {
            input.to_mut().resolve_grant(a, self.high_water);
        }
        if !matches!(op, "freeze" | "upgrade" | "refresh")
            && !input.state["self"]["uidBase"].is_u64()
            && !input.needs.contains_key("/self/uidBase")
        {
            input.to_mut().state["self"]["uidBase"] = json!(self.high_water);
        }
        let missing = input.missing(a);
        if !missing.is_empty() {
            return Ok(
                json!({"status":"partial","applied":false,"observe":missing,"needs":self.current.needs,"reason":"missing input"}),
            );
        }
        let _view = ViewGuard::new();
        let mut candidate = self.game.clone();
        let (mut result, mut next) = match Self::advance(sh, &input, &mut candidate, a) {
            Ok(r) => r,
            Err(reason) => return Ok(json!({"status":"rejected","applied":false,"reason":reason})),
        };
        if result["patch"].as_object().is_none_or(|m| m.is_empty()) && result.get("draw").is_none()
        {
            result["applied"] = json!(false);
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
        result["needs"] = json!(self.current.needs);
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
        if let Some(uid) = view.state["self"]["uidBase"].as_u64() {
            g.uid_seq = g.uid_seq.max(uid as u32);
        }
        let (result, observable) = transaction::run(sh, &req, Some(g))?;
        let mut next = view.clone();
        if result["patch"].as_object().is_some_and(|m| !m.is_empty()) || flag(&result, "draw") {
            if !observable {
                // A drawn result cannot be trusted, including its side effects.
                *game = None;
            } else {
                transaction::export(g, &mut next.state, &mut next.stats, op);
                // Unrelated actions must not reveal the pre-draw contents.
                for key in ["hand", "temp", "board", "command"] {
                    if result["patch"].get(key).is_none()
                        && view
                            .needs
                            .keys()
                            .any(|p| p == &path(key) || p.starts_with(&format!("/self/{key}/")))
                    {
                        if let Some(row) = view.state["self"].get(key) {
                            next.state["self"][key] = row.clone();
                        } else {
                            next.state["self"].as_object_mut().unwrap().remove(key);
                        }
                    }
                }
            }
            if op == "upgrade" {
                next.remap_expanded_shelf(list(&view.state["self"]["shop"], "slots").len());
            }
            next.mask_unknown(&result);
        }
        Ok((result, next))
    }
}
