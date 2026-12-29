//! Apply engine actions and overwrite only the fields supplied by the reader.
mod checkpoint;
mod observe;
mod slots;
mod view;
use super::*;
use serde::{Deserialize, Serialize};
use view::{complete_row, path};

// Only device context, visibility and unresolved identities survive a request.
// All engine-owned fields are materialized on demand for the API.
#[derive(Serialize, Deserialize)]
struct Screen {
    context: Value,
    stats: Value,
    needs: std::collections::BTreeMap<String, String>,
    slot_hints: std::collections::BTreeMap<String, Value>,
}

#[derive(Clone)]
pub(super) struct View {
    state: Value,
    stats: Value,
    needs: std::collections::BTreeMap<String, String>,
    // Identity hints survive split observations and checkpoints, never a location.
    slot_hints: std::collections::BTreeMap<String, Value>,
}

pub struct Session<'d> {
    game: Game<'d>,
    screen: Screen,
    seq: u64,
    frame: u64,
    prep_due: bool,
}

const SCHEMA: u32 = 5;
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
        let _guard = ViewGuard::new();
        let save = &req["save"];
        let version = if save.is_null() { req } else { save };
        if text(version, "version") != Some(transaction::VERSION)
            || text(&sh.d.config["version"], "id") != Some(transaction::VERSION)
        {
            return Err("unsupported data version".into());
        }
        let (game, screen) = if !save.is_null() {
            if save["schema"] != SCHEMA || text(save, "mode") != Some(sh.d.mode_id.as_str()) {
                return Err("unsupported checkpoint or mode".into());
            }
            let screen = serde_json::from_value::<Screen>(save["screen"].clone())
                .map_err(|e| e.to_string())?;
            let (mut game, _) = seat(sh, &json!({"state":screen.context}))?;
            checkpoint::load(&mut game, &save["engine"])?;
            (game, screen)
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
            if flag(req, "opening") && state["self"]["shop"].is_object() && state["self"]["shop"]["freeRefreshes"].is_null() {
                state["self"]["shop"]["freeRefreshes"] = json!(0);
            }
            let mut view = View {
                state: Value::Null,
                stats,
                needs: Default::default(),
                slot_hints: Default::default(),
            };
            let mut high = 0;
            slots::resolve_frame(&view, &mut state, &mut [], &mut high)?;
            view.state = state;
            view.normalize(&mut high)?;
            Self::validate(sh, &view)?;
            let game = transaction::import(sh, &json!({"state":view.state, "stats":view.stats}))?;
            (game, view.into_screen())
        };
        let seq = save["seq"].as_u64().unwrap_or(0);
        if game.uid_seq > 1_000_000_000 || seq == u64::MAX {
            return Err("invalid checkpoint bounds".into());
        }
        Ok(Self {
            game,
            screen,
            seq,
            frame: save["frame"].as_u64().unwrap_or(0),
            prep_due: flag(save, "prep_due"),
        })
    }

    fn validate(sh: &'d Shared, v: &View) -> Res<()> {
        if text(&v.state["config"], "modeId").is_some_and(|m| m != sh.d.mode_id)
            || !int(&v.state["match"], "round").is_some_and(|r| sh.d.supports_round(r))
        {
            return Err("invalid mode or round".into());
        }
        Ok(())
    }

    pub fn inputs(&mut self, sh: &Shared, req: &Value) -> Res<Decision> {
        let _guard = ViewGuard::new();
        let view = self.screen.view(&self.game);
        decision::decide(sh, &mut self.game, req, &view.state, int(&view.stats, "steps").unwrap_or(0), Some(&view.needs))
    }

    pub fn request(&mut self, sh: &'d Shared, req: &Value) -> Res<Value> {
        match text(req, "method") {
            Some("save") => Ok(json!({
                "schema": SCHEMA, "version":transaction::VERSION, "mode":sh.d.mode_id,
                "seq":self.seq, "frame":self.frame, "prep_due":self.prep_due,
                "screen":self.screen, "engine":checkpoint::save(&self.game)
            })),
            Some("view") => {
                let _guard = ViewGuard::new();
                let current = self.screen.view(&self.game);
                let mut view = json!({"state":current.state,"stats":current.stats,"needs":current.needs,
                    "seq":self.seq,"frame":self.frame,"highWater":u64::from(self.game.uid_seq)});
                let g = &self.game;
                view["enemyScale"] = json!(g.d.live_enemy_scale(g.round));
                if !self.screen.needs.contains_key("/self/command") {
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
        if op == "prep" {
            return Err("use round_start to enter prep".into());
        }
        let _view = ViewGuard::new();
        let mut input = self.screen.view(&self.game);
        if op == "gain" && !input.accept_grant(&self.game, a) {
            return Ok(
                json!({"status":"partial","applied":false,"needs":self.screen.needs,
                "observe":self.screen.needs.keys().collect::<Vec<_>>(),"reason":"incomplete observed grant"}),
            );
        }
        if !matches!(op, "freeze" | "upgrade" | "refresh")
            && !input.state["self"]["uidBase"].is_u64()
            && !input.needs.contains_key("/self/uidBase")
        {
            input.state["self"]["uidBase"] = json!(u64::from(self.game.uid_seq));
        }
        let missing = input.missing(a);
        if !missing.is_empty() {
            return Ok(
                json!({"status":"partial","applied":false,"observe":missing,"needs":self.screen.needs,"reason":"missing input"}),
            );
        }
        let action = transaction::resolve(&self.game, &input.state["self"], a);
        let (mut result, next) = match action
            .and_then(|a| Self::advance(sh, input, &mut self.game, &a))
        {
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
                .retain(|k, _| !matches!(k.as_str(), "funds" | "fundsDelta"));
        }
        self.screen = next.into_screen();
        self.seq = seq;
        result["needs"] = json!(self.screen.needs);
        result["applied"] = json!(true);
        result["seq"] = json!(seq);
        Ok(result)
    }

    fn advance(
        sh: &'d Shared,
        mut next: View,
        g: &mut Game<'d>,
        action: &Value,
    ) -> Res<(Value, View)> {
        let op = text(action, "op").ok_or("missing action")?;
        let old_len = list(&next.state["self"]["shop"], "slots").len();
        let req = json!({"state":next.state,"stats":next.stats,"action":action,"version":transaction::VERSION});
        let mut candidate = g.clone();
        let (result, observable) = transaction::run(sh, &req, Some(&mut candidate))?;
        if result["patch"].as_object().is_some_and(|m| !m.is_empty()) || flag(&result, "draw") {
            if observable {
                transaction::export(&candidate, &mut next.state, &mut next.stats, Some(op));
            }
            if op == "upgrade" {
                next.remap_expanded_shelf(old_len);
            }
            next.mask_unknown(&result);
            let mut high = u64::from(candidate.uid_seq);
            next.normalize(&mut high)?;
            if observable {
                *g = candidate;
            }
        }
        Ok((result, next))
    }
}
