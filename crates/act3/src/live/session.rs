//! Game owns the live seat. Screen only tracks external context and visibility.
mod checkpoint;
mod observe;
mod slots;
mod view;
use super::{moves, *};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub(super) use view::path;

const SCHEMA: u32 = 5;
const ROUND_STATS: [&str; 8] = ["steps", "buys", "sells", "spent", "refreshes", "gainedChess", "arts", "extra"];
const OCCUPIED: &str = "occupied, identity unknown";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Screen {
    pub context: Value,
    pub needs: BTreeMap<String, String>,
    known_stats: BTreeSet<String>,
    pub steps: i64,
}

#[derive(Clone)]
pub struct Session<'d> {
    game: Game<'d>,
    screen: Screen,
    seq: u64,
    frame: u64,
    prep_due: bool,
}

impl<'d> Session<'d> {
    pub fn open(sh: &'d Shared, req: &Value) -> Res<Self> {
        let _guard = ViewGuard::new();
        let src = req.get("save").unwrap_or(req);
        if text(src, "version") != Some(transaction::VERSION)
            || text(&sh.d.config["version"], "id") != Some(transaction::VERSION)
        {
            return Err("unsupported data version".into());
        }
        if let Some(save) = req.get("save") {
            if save["schema"] != SCHEMA || text(save, "mode") != Some(&sh.d.mode_id) {
                return Err("unsupported checkpoint or mode".into());
            }
            let screen: Screen = serde_json::from_value(save["screen"].clone()).map_err(|e| e.to_string())?;
            let mut game = import::base(sh, &screen.context)?;
            checkpoint::load(&mut game, &save["engine"])?;
            import::set_match(&mut game, &screen.context, &Value::Null);
            let seq = save["seq"].as_u64().ok_or("invalid sequence")?;
            if game.uid_seq > 1_000_000_000 || seq == u64::MAX {
                return Err("invalid checkpoint bounds".into());
            }
            return Ok(Self {
                game,
                screen,
                seq,
                frame: save["frame"].as_u64().ok_or("invalid frame")?,
                prep_due: flag(save, "prep_due"),
            });
        }
        let state = &req["state"];
        let own = &state["self"];
        if !own["shop"].is_object() || !req["stats"].is_object() {
            return Err("invalid initial view".into());
        }
        let opening = flag(req, "opening");
        if opening && int(&state["match"], "round") != Some(1) {
            return Err("opening requires round one".into());
        }
        let mut screen = Screen {
            context: json!({"match":{},"self":{"shop":{}}}),
            needs: BTreeMap::new(),
            known_stats: BTreeSet::new(),
            steps: 0,
        };
        for key in
            ["funds", "hand", "temp", "board", "level", "upgradePrice", "slots", "frozen", "uidBase", "freeRefreshes"]
        {
            if opening && matches!(key, "freeRefreshes" | "uidBase") {
                continue;
            }
            screen.needs.insert(path(key), "not observed".into());
        }
        if opening {
            screen.known_stats.extend(ROUND_STATS.into_iter().chain(["gold", "counters"]).map(str::to_owned));
        }
        let mut session = Self { game: import::base(sh, state)?, screen, seq: 0, frame: 0, prep_due: false };
        session.calibrate(req)?;
        import::stock(&mut session.game);
        Ok(session)
    }

    fn guard(&self) -> ViewGuard {
        let guard = ViewGuard::new();
        if let Some(diy) = self.game.diy.as_deref() {
            crate::diy::restore_view(diy);
        }
        guard
    }

    pub fn inputs(&mut self, sh: &Shared, req: &Value) -> Res<Decision> {
        let _guard = self.guard();
        decision::decide(sh, &mut self.game, req, &self.screen.context, self.screen.steps, Some(&self.screen))
    }

    pub fn request(&mut self, sh: &'d Shared, req: &Value) -> Res<Value> {
        let _guard = self.guard();
        match text(req, "method") {
            Some("save") => Ok(json!({
                "schema":SCHEMA,"version":transaction::VERSION,"mode":sh.d.mode_id,"seq":self.seq,
                "frame":self.frame,"prep_due":self.prep_due,"screen":self.screen,"engine":checkpoint::save(&self.game)
            })),
            Some("view") => Ok(self.view()),
            Some("arrange") => self.arrange(req),
            Some("invest_repeat") => {
                let layers = req["layers"].as_u64().ok_or("invalid investor layers")?;
                let id = sh.d.bid("investShip").ok_or("missing investor bond")?;
                Ok(json!(crate::effects::active_invest_repeat(&sh.d.bond(id).raw, layers as f64)))
            }
            Some("issue") => self.issue(req),
            Some("observe") => {
                let frame = req["frame"].as_u64().ok_or("missing frame")?;
                if frame <= self.frame {
                    return Ok(json!({"status":"duplicate"}));
                }
                let mut next = self.clone();
                let prep = next.calibrate(req)?;
                next.frame = frame;
                *self = next;
                let mut result = json!({"status":"observed","needs":self.screen.needs});
                if let Some(prep) = prep {
                    result["prep"] = prep;
                }
                Ok(result)
            }
            _ => Err("unknown session request".into()),
        }
    }

    /// The moves to a layout, each one already accepted in turn by a copy of this session.
    fn arrange(&self, req: &Value) -> Res<Value> {
        let missing = self.screen.missing(&self.game, "move", None);
        if !missing.is_empty() {
            return Ok(json!({"status":"partial","observe":missing}));
        }
        let own = match req.get("deployTiles") {
            Some(tiles) => json!({"deployTiles":tiles}),
            None => self.screen.context["self"].clone(),
        };
        let (out, goal) = moves::arrange(&self.game, req, &own)?;
        let mut trial = self.clone();
        for step in list(&out, "steps") {
            let r = trial.advance("move", step)?;
            if !flag(&r, "applied") {
                // Something is still to be read or chosen; anything else means the plan and `issue` disagree.
                if r["status"] != "partial" {
                    return Err(format!("a planned move was not applied: {step}: {r}"));
                }
                return Ok(json!({"status":"partial","reason":r["reason"],"observe":r["observe"]}));
            }
        }
        if goal.is_some_and(|goal| !moves::reached(&trial.game, &goal)) {
            return Err("the planned moves do not reach the layout".into());
        }
        Ok(out)
    }

    fn issue(&mut self, req: &Value) -> Res<Value> {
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
        let mut next = self.clone();
        let mut result = match next.advance(op, a) {
            Ok(result) => result,
            Err(reason) => return Ok(json!({"status":"rejected","applied":false,"reason":reason})),
        };
        if flag(&result, "applied") {
            next.seq = seq;
            *self = next;
            result["seq"] = json!(seq);
        }
        result["needs"] = json!(self.screen.needs);
        Ok(result)
    }

    fn advance(&mut self, op: &str, a: &Value) -> Res<Value> {
        let g = &mut self.game;
        let screen = &mut self.screen;
        if op == "gain" && !screen.accept_grant(g, a) {
            return Ok(json!({"status":"partial","applied":false,"observe":screen.needs.keys().collect::<Vec<_>>(),
                "reason":"incomplete observed grant"}));
        }
        let slot = if op == "command" { &a["target"]["slot"] } else { a["from"].get("slot").unwrap_or(&a["slot"]) };
        let missing = screen.missing(g, op, slot.as_u64().map(|i| i as usize));
        if !missing.is_empty() {
            return Ok(json!({"status":"partial","applied":false,"observe":missing,"reason":"missing input"}));
        }
        let own = transaction::own(g);
        let action = transaction::resolve(g, &own, a)?;
        let old_len = g.shop.slots.len();
        let (mut result, applied) = transaction::run(g, &own, &screen.stats(g), &action, Some(screen))?;
        result["applied"] = json!(applied);
        if applied {
            if op == "upgrade" && g.shop.slots.len() == old_len + 1 {
                screen.remap_expanded_shelf(old_len);
            }
            if !matches!(op, "gain" | "prep" | "choice") {
                screen.steps += 1;
            }
        }
        Ok(result)
    }
}
