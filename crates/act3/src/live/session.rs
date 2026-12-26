//! One device match. Keep the observed ScreenState as the durable representation:
//! absent fields survive checkpoints without becoming Game's simulation defaults.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct View {
    state: Value,
    stats: Value,
    needs: std::collections::BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    seq: u64,
    action: Value,
    before: View,
}

#[derive(Serialize, Deserialize)]
pub struct Session {
    schema: u32,
    version: String,
    mode: String,
    seq: u64,
    frame: u64,
    high_water: u64,
    current: View,
    pending: Vec<Pending>,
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

fn path(key: &str) -> String {
    match key {
        "stats" => "/stats".into(),
        "funds" | "hand" | "temp" | "board" | "uidBase" | "bonds" | "command" => {
            format!("/self/{key}")
        }
        _ => format!("/self/shop/{key}"),
    }
}

fn merge(dst: &mut Value, src: &Value) -> Res<()> {
    if !dst.is_null() && !dst.is_object() {
        return Err("invalid observation target".into());
    }
    for (k, v) in src.as_object().ok_or("expected object")? {
        if matches!(k.as_str(), "match" | "self" | "shop" | "config") && v.is_object() {
            merge(&mut dst[k], v)?;
        } else {
            dst[k] = v.clone();
        }
    }
    Ok(())
}

impl View {
    fn normalize(&mut self, high: &mut u64) -> Res<()> {
        if !self.state.is_object() {
            return Err("invalid live state".into());
        }
        let own = &mut self.state["self"];
        if !own.is_object() || !own["shop"].is_object() || !self.stats.is_object() {
            return Err("invalid live view".into());
        }
        let shop = &mut own["shop"];
        if int(shop, "refreshPrice").is_some_and(|p| p > 0) && shop["freeRefreshes"].is_null() {
            shop["freeRefreshes"] = json!(0);
        }
        if let Some(slots) = shop.get_mut("slots").and_then(Value::as_array_mut) {
            for s in slots {
                if text(s, "id").is_none() || int(s, "price").is_none() {
                    *s = Value::Null;
                }
            }
        }
        let mut ids = BTreeSet::new();
        for area in AREAS {
            for p in list(own, area).iter().filter(|p| !p.is_null()) {
                for id in p.get("uid").into_iter().chain(list(p, "itemUids")) {
                    let n = id
                        .as_u64()
                        .filter(|n| (1..=1_000_000_000).contains(n))
                        .ok_or("invalid uid")?;
                    if !ids.insert(n) {
                        return Err("duplicate uid".into());
                    }
                    *high = (*high).max(n);
                }
            }
        }
        if let Some(base) = own["uidBase"].as_u64() {
            *high = (*high).max(base);
            if *high > 1_000_000_000 {
                return Err("invalid uidBase".into());
            }
            own["uidBase"] = json!(*high);
        }
        Ok(())
    }

    fn missing(&self, op: &str) -> Vec<String> {
        let own = &self.state["self"];
        let shop = &own["shop"];
        let mut missing = self
            .needs
            .keys()
            .filter(|p| p.starts_with("/self/temp/"))
            .cloned()
            .collect::<Vec<_>>();
        for key in ["level", "freeRefreshes", "funds"] {
            if self
                .state
                .pointer(&path(key))
                .and_then(Value::as_u64)
                .is_none()
            {
                missing.push(path(key));
            }
        }
        for area in AREAS {
            let row = list(own, area);
            if !own[area].is_array()
                || (area == "hand" && row.len() != HAND_SIZE)
                || (area == "temp" && row.len() < TEMP_SIZE)
                || row.iter().any(|p| {
                    !p.is_null()
                        && (!p["uid"].is_u64()
                            || (!matches!(op, "freeze" | "upgrade" | "refresh")
                                && list(p, "items").len() != list(p, "itemUids").len()))
                })
            {
                missing.push(path(area));
            }
        }
        if !own["uidBase"].is_u64() && !matches!(op, "freeze" | "refresh" | "upgrade") {
            missing.push(path("uidBase"));
        }
        if op == "upgrade" && !shop["upgradePrice"].is_u64() {
            missing.push(path("upgradePrice"));
        }
        if matches!(op, "freeze" | "upgrade") && !shop["frozen"].is_boolean() {
            missing.push(path("frozen"));
        }
        if matches!(op, "buy" | "freeze" | "upgrade") && !shop["slots"].is_array() {
            missing.push(path("slots"));
        }
        if op == "reward" && !shop["rewardOffer"].is_object() {
            missing.push(path("rewardOffer"));
        }
        missing
    }

    fn invalidate(&mut self, key: &str, reason: &str) {
        let p = path(key);
        let (parent, field) = p.rsplit_once('/').unwrap();
        if key == "freeRefreshes" {
            self.state["self"]["shop"]
                .as_object_mut()
                .unwrap()
                .remove("refreshPrice");
        }
        if key == "stats" {
            self.stats = json!({});
        } else if let Some(m) = self
            .state
            .pointer_mut(parent)
            .and_then(Value::as_object_mut)
        {
            m.remove(field);
        }
        self.needs.insert(p, reason.to_string());
    }

    fn apply(&mut self, sh: &Shared, result: &Value) {
        let patch = &result["patch"];
        let own = &mut self.state["self"];
        for key in [
            "hand",
            "temp",
            "board",
            "funds",
            "uidBase",
            "bonds",
            "command",
            "tacticUpgrades",
        ] {
            if let Some(v) = patch.get(key) {
                own[key] = v.clone();
            }
        }
        let shop = &mut own["shop"];
        for key in ["freeRefreshes", "level", "upgradePrice", "slots", "frozen"] {
            if let Some(v) = patch.get(key) {
                shop[key] = v.clone();
            }
        }
        if let Some(n) = int(patch, "freeRefreshes") {
            shop["refreshPrice"] = json!(if n > 0 {
                0
            } else {
                sh.d.refresh_price() as i64
            });
        }
        if let Some(i) = patch["soldSlot"].as_u64() {
            shop["slots"][i as usize]["sold"] = json!(true);
        }
        let rewards = &patch["rewards"];
        if flag(rewards, "consumed") {
            shop["rewardOffer"] = Value::Null;
            if let Some(q) = shop["rewardQueue"].as_array_mut().filter(|q| !q.is_empty()) {
                q.remove(0);
            }
        } else if let Some(i) = patch["takenSlot"].as_u64().filter(|_| rewards.is_object()) {
            shop["rewardOffer"]["slots"][i as usize]["sold"] = json!(true);
            shop["rewardOffer"]["taken"] = rewards["taken"].clone();
        }
        for r in list(rewards, "added") {
            if !shop["rewardQueue"].is_array() {
                shop["rewardQueue"] = json!([]);
            }
            shop["rewardQueue"].as_array_mut().unwrap().push(r.clone());
        }
        if let Some(stats) = patch["stats"].as_object() {
            for (k, v) in stats {
                if self.stats.get(k).is_some_and(|x| !x.is_null()) {
                    self.stats[k] = v.clone();
                }
            }
            if let Some(n) = int(&self.stats, "steps") {
                self.stats["steps"] = json!(n + 1);
            }
        }
        let reason = text(result, "reason").unwrap_or("unknown");
        for key in list(result, "observe").iter().filter_map(Value::as_str) {
            if key == "rewardOffer" {
                if rewards.is_object() && self.state["self"]["shop"]["rewardOffer"].is_object() {
                    continue;
                }
                self.state["self"]["shop"]["rewardPending"] = json!(true);
            }
            if key == "temp" && !list(result, "rackSlots").is_empty() {
                for slot in list(result, "rackSlots") {
                    self.needs
                        .insert(format!("/self/temp/{slot}"), reason.into());
                }
                continue;
            }
            self.invalidate(if key == "shop" { "slots" } else { key }, reason);
        }
        if patch.get("uidBase").is_none() && self.state["self"]["uidBase"].is_u64() {
            self.invalidate("uidBase", reason);
        }
        if patch.get("stats").is_none() {
            self.invalidate("stats", reason);
        }
    }
}

impl Session {
    pub fn open(sh: &Shared, req: &Value) -> Res<Self> {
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
                schema: 1,
                version: text(req, "version").unwrap_or("").into(),
                mode: sh.d.mode_id.clone(),
                seq: 0,
                frame: 0,
                high_water: 0,
                current: View {
                    state,
                    stats,
                    needs: Default::default(),
                },
                pending: vec![],
            }
        };
        if s.schema != 1
            || s.mode != sh.d.mode_id
            || s.version != transaction::VERSION
            || text(&sh.d.config["version"], "id") != Some(&s.version)
        {
            return Err("unsupported checkpoint, mode or data version".into());
        }
        if s.high_water > 1_000_000_000 || s.seq == u64::MAX {
            return Err("invalid checkpoint bounds".into());
        }
        let mut last = 0;
        for p in &mut s.pending {
            if p.seq <= last || p.seq > s.seq {
                return Err("invalid pending sequence".into());
            }
            last = p.seq;
            p.before.normalize(&mut s.high_water)?;
        }
        s.current.normalize(&mut s.high_water)?;
        s.validate(sh, &s.current)?;
        Ok(s)
    }

    fn validate(&self, sh: &Shared, v: &View) -> Res<()> {
        if text(&v.state["config"], "modeId").is_some_and(|m| m != self.mode)
            || !int(&v.state["match"], "round")
                .is_some_and(|n| (1..=sh.d.last_round()).contains(&n))
        {
            return Err("invalid mode or round".into());
        }
        Ok(())
    }

    pub fn request(&mut self, sh: &Shared, req: &Value) -> Res<Value> {
        match text(req, "method") {
            Some("save") => serde_json::to_value(&*self).map_err(|e| e.to_string()),
            Some("view") => {
                let areas: Vec<_> = AREAS
                    .into_iter()
                    .filter(|k| {
                        self.pending
                            .iter()
                            .any(|p| p.before.state["self"][*k] != self.current.state["self"][*k])
                    })
                    .collect();
                Ok(
                    json!({"state":self.current.state,"stats":self.current.stats,"needs":self.current.needs,
                "seq":self.seq,"frame":self.frame,"pendingAreas":areas,"highWater":self.high_water,"pending":self.pending.iter().map(|p|p.seq).collect::<Vec<_>>()}),
                )
            }
            Some("issue") => self.issue(sh, req),
            Some("observe") => self.observe(sh, req),
            _ => Err("unknown session request".into()),
        }
    }

    fn issue(&mut self, sh: &Shared, req: &Value) -> Res<Value> {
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
        let input = json!({"state":self.current.state,"stats":self.current.stats,"version":self.version,"action":a});
        let mut result = match transaction::simulate(sh, &input, true) {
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
        let mut next = self.current.clone();
        next.apply(sh, &result);
        if op == "gain" {
            // The grant has already happened on the frame supplying the
            // balance. No device input or additional spending took place.
            next.state["self"]["funds"] = self.current.state["self"]["funds"].clone();
            result["patch"]
                .as_object_mut()
                .unwrap()
                .remove("fundsDelta");
            result["patch"].as_object_mut().unwrap().remove("funds");
            if let Some(n) = self.current.stats.get("steps") {
                next.stats["steps"] = n.clone();
            }
        }
        let mut high = self.high_water;
        if let Some(uid) = result["allocatedThrough"].as_u64() {
            high = high.max(uid);
        }
        next.normalize(&mut high)?;
        self.high_water = high;
        let before = std::mem::replace(&mut self.current, next);
        if op != "gain" {
            self.pending.push(Pending {
                seq,
                action: a.clone(),
                before,
            });
        }
        self.seq = seq;
        result["applied"] = json!(true);
        result["seq"] = json!(seq);
        Ok(result)
    }

    // An unread card is not a sold card. Carry its position through the
    // expansion, then compare every other cell, including the new empty one.
    fn expansion_matches(&self, expected: &Value, actual: &Value) -> bool {
        let Some(last) = self
            .pending
            .last()
            .filter(|p| text(&p.action, "op") == Some("upgrade"))
        else {
            return false;
        };
        let old = list(&last.before.state["self"]["shop"], "slots");
        let (Some(pred), Some(seen)) = (expected.as_array(), actual.as_array()) else {
            return false;
        };
        if old.is_empty() || pred.len() != old.len() + 1 || seen.len() != pred.len() {
            return false;
        }
        pred.iter().zip(seen).enumerate().all(|(i, (a, b))| {
            if compatible(a, b) {
                return true;
            }
            let src = if i == 0 { old.len() - 1 } else { i - 1 };
            i < old.len()
                && a.is_null()
                && old[src].is_null()
                && list(&last.before.state, "unread")
                    .iter()
                    .any(|path| path == &format!("self.shop.slots[{src}]"))
        })
    }

    fn observe(&mut self, sh: &Shared, req: &Value) -> Res<Value> {
        let frame = req["frame"].as_u64().ok_or("missing frame")?;
        if frame <= self.frame {
            return Ok(json!({"status":"duplicate"}));
        }
        let mut observation = req["state"].clone();
        if !observation.is_object() {
            return Err("invalid observation".into());
        }
        // Expand individual rack reads against the existing row. Only
        // explicitly observed slots can discharge a pending random grant.
        if let Some(rack) = req["rack"].as_object() {
            if observation.get("self").is_some_and(|x| !x.is_object())
                || observation["self"].get("temp").is_some()
            {
                return Err("rack requires a partial seat without temp".into());
            }
            let mut row = self.current.state["self"]["temp"]
                .as_array()
                .ok_or("missing rack")?
                .clone();
            for (index, item) in rack {
                let i = index.parse::<usize>().map_err(|_| "invalid rack slot")?;
                *row.get_mut(i).ok_or("invalid rack slot")? = item.clone();
            }
            observation["self"]["temp"] = json!(row);
        }
        // While a reward covers the paid shop, its empty row and unchecked
        // freeze button are UI placeholders. They say nothing about that shop.
        if let Some(shop) = observation
            .pointer_mut("/self/shop")
            .and_then(Value::as_object_mut)
        {
            if shop.get("rewardOffer").is_some_and(Value::is_object)
                || ["rewardPhase", "rewardPending"]
                    .iter()
                    .any(|k| shop.get(*k) == Some(&Value::Bool(true)))
            {
                shop.remove("slots");
                shop.remove("frozen");
            }
            if let Some(row) = shop.get_mut("slots").and_then(Value::as_array_mut) {
                for card in row {
                    if card["frozen"].is_null() {
                        if let Some(fields) = card.as_object_mut() {
                            fields.remove("frozen");
                        }
                    }
                    if flag(card, "sold") && text(card, "id").is_none() {
                        *card = Value::Null;
                    }
                }
            }
        }
        let delta = &observation;
        let old_round = int(&self.current.state["match"], "round").unwrap();
        let round = int(&delta["match"], "round").unwrap_or(old_round);
        if round < old_round {
            return Err("stale round".into());
        }
        if round > old_round && !self.pending.is_empty() && !flag(req, "confirm") {
            return Err("resolve pending actions before advancing rounds".into());
        }
        let missed = req["missed"].as_u64();
        let mut conflict = None;
        if let Some(seq) = missed {
            let i = self
                .pending
                .iter()
                .position(|p| p.seq == seq)
                .ok_or("action is not pending")?;
            conflict = Some((
                i,
                json!({"seq":seq,"field":"action","action":self.pending[i].action}),
            ));
        } else if round == old_round {
            for key in [
                "funds",
                "level",
                "frozen",
                "freeRefreshes",
                "upgradePrice",
                "slots",
                "hand",
                "temp",
                "board",
                "rewardOffer",
            ] {
                let field = path(key);
                let Some(actual) = delta.pointer(&field) else {
                    continue;
                };
                let Some(expected) = self.current.state.pointer(&field) else {
                    continue;
                };
                if actual.is_null() && key != "rewardOffer" {
                    continue;
                }
                if compatible(expected, actual)
                    || (key == "slots" && self.expansion_matches(expected, actual))
                {
                    continue;
                }
                // An observed prefix identifies the first unreflected input.
                // Otherwise report the earliest pending writer of this field.
                let mut first = None;
                for (i, p) in self.pending.iter().enumerate() {
                    let before = p.before.state.pointer(&field);
                    let after = self
                        .pending
                        .get(i + 1)
                        .map_or(&self.current, |x| &x.before)
                        .state
                        .pointer(&field);
                    if before != after {
                        first.get_or_insert(i);
                        if before.is_some_and(|v| compatible(v, actual)) {
                            first = Some(i);
                            break;
                        }
                    }
                }
                if let Some(i) = first {
                    if conflict.as_ref().is_none_or(|(j, _)| i < *j) {
                        conflict = Some((
                            i,
                            json!({"seq":self.pending[i].seq,"action":self.pending[i].action,"field":field,"expected":expected,"actual":actual}),
                        ));
                    }
                }
            }
        }
        let mut next = conflict
            .as_ref()
            .map_or(&self.current, |(i, _)| &self.pending[*i].before)
            .clone();
        if round > old_round {
            next.stats
                .as_object_mut()
                .unwrap()
                .retain(|k, _| matches!(k.as_str(), "gold" | "counters"));
            if round == old_round + 1 && flag(req, "round_start") {
                for k in ROUND_STATS {
                    next.stats[k] = json!(0);
                }
                next.stats["extra"] = json!({});
            }
            for k in [
                "funds",
                "slots",
                "freeRefreshes",
                "upgradePrice",
                "frozen",
                "refreshPrice",
                "rewardOffer",
            ] {
                next.invalidate(k, "new round");
            }
            next.state["self"]["shop"]["rewardQueue"] = json!([]);
            next.state["self"]["shop"]["rewardPending"] = json!(false);
        }
        // A screen often omits identities of attached items and per-piece
        // counters. Only carry them over for the same observed entity.
        let mut observed_state = delta.clone();
        if let Some(shop) = observed_state
            .pointer_mut("/self/shop")
            .and_then(Value::as_object_mut)
        {
            if shop.get("freeRefreshes").is_some_and(Value::is_null) {
                shop.remove("freeRefreshes");
            }
        }
        for area in AREAS {
            if let Some(row) = observed_state
                .get_mut("self")
                .and_then(|o| o.get_mut(area))
                .and_then(Value::as_array_mut)
            {
                for piece in row.iter_mut().filter(|v| v["uid"].is_u64()) {
                    if let Some(old) = AREAS
                        .iter()
                        .flat_map(|a| list(&next.state["self"], a))
                        .find(|p| p["uid"] == piece["uid"] && p["id"] == piece["id"])
                    {
                        for k in ["meta", "boughtRound", "itemUids"] {
                            if piece.get(k).is_none()
                                && old.get(k).is_some()
                                && (k != "itemUids" || old["items"] == piece["items"])
                            {
                                piece[k] = old[k].clone();
                            }
                        }
                    }
                }
            }
        }
        merge(&mut next.state, &observed_state)?;
        if let Some(stats) = req.get("stats") {
            merge(&mut next.stats, stats)?;
        }
        if !next.state["self"]["shop"].is_object() {
            return Err("invalid observed shop".into());
        }
        let shop = &mut next.state["self"]["shop"];
        let observed = &observed_state["self"]["shop"];
        if observed.get("rewardOffer").is_some() && !flag(observed, "rewardPending") {
            shop["rewardPending"] = json!(false);
            if observed["rewardOffer"].is_null() {
                shop["rewardQueue"] = json!([]);
            }
        }
        if observed.get("freeRefreshes").is_none() && observed.get("refreshPrice").is_some() {
            if int(observed, "refreshPrice").is_some_and(|p| p > 0) {
                shop["freeRefreshes"] = json!(0);
            } else if int(shop, "freeRefreshes") == Some(0) {
                shop["freeRefreshes"] = Value::Null;
            }
        }
        if observed.get("freeRefreshes").is_some() && observed.get("refreshPrice").is_none() {
            if let Some(n) = int(shop, "freeRefreshes") {
                shop["refreshPrice"] = json!(if n > 0 {
                    0
                } else {
                    sh.d.refresh_price() as i64
                });
            }
        }
        let mut high = self.high_water;
        next.normalize(&mut high)?;
        // A full identified roster closes a random grant. The session owns
        // the allocator, including IDs of pieces that have since disappeared.
        // A takeover without allocation history still requires an explicit base.
        if next.needs.contains_key("/self/uidBase")
            && AREAS.iter().all(|area| delta["self"][area].is_array())
            && list(&delta["self"], "hand").len() == HAND_SIZE
            && list(&delta["self"], "temp").len() >= TEMP_SIZE
            && AREAS
                .iter()
                .flat_map(|a| list(&next.state["self"], a))
                .all(|p| list(p, "items").len() == list(p, "itemUids").len())
        {
            next.state["self"]["uidBase"] = json!(high);
        }
        self.validate(sh, &next)?;
        next.needs.retain(|p, _| {
            if p.starts_with("/self/temp/") {
                return req["state"]["self"].get("temp").is_none()
                    && req["rack"].get(p.rsplit('/').next().unwrap()).is_none();
            }
            if p == "/stats" {
                req.get("stats").is_none()
            } else {
                next.state.pointer(p).is_none()
            }
        });
        let removed = conflict
            .as_ref()
            .map(|(i, _)| self.pending[*i..].iter().map(|p| p.seq).collect::<Vec<_>>())
            .unwrap_or_default();
        if let Some((i, _)) = &conflict {
            self.pending.truncate(*i);
        }
        if flag(req, "confirm") {
            self.pending.clear();
        }
        self.current = next;
        self.high_water = high;
        self.frame = frame;
        Ok(
            json!({"status":if conflict.is_some(){"conflict"}else{"observed"},"divergence":conflict.map(|(_,v)|v),"rolledBack":removed,"needs":self.current.needs}),
        )
    }
}

// Recognition can omit attributes such as boughtRound or the facing.
fn compatible(pred: &Value, actual: &Value) -> bool {
    match (pred, actual) {
        (Value::Object(p), Value::Object(a)) => a
            .iter()
            .all(|(k, v)| p.get(k).is_none_or(|x| compatible(x, v))),
        (Value::Array(p), Value::Array(a)) => {
            p.len() == a.len() && p.iter().zip(a).all(|(x, y)| compatible(x, y))
        }
        _ if actual.is_null() && flag(pred, "sold") => true,
        _ => pred == actual,
    }
}
