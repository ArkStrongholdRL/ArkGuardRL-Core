//! One device match. Keep the observed ScreenState as the durable representation:
//! absent fields survive checkpoints without becoming Game's simulation defaults.
mod slots;
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct View {
    state: Value,
    stats: Value,
    needs: std::collections::BTreeMap<String, String>,
    // Identity hints survive split observations and checkpoints, never a location.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    identities: Vec<Value>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    slot_hints: std::collections::BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    seq: u64,
    action: Value,
    before: View,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    layout_needs: BTreeSet<String>,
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
    // A failed projection reserves no sequence. Its action is needed if
    // the caller later settles that input from a measured frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unprojected: Option<Value>,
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

fn reward_sources(action: Option<&Value>) -> impl Iterator<Item = u64> + '_ {
    action
        .filter(|a| text(a, "op") == Some("reward"))
        .into_iter()
        .flat_map(|a| {
            ["sourceItemUid", "consumeUid"]
                .into_iter()
                .filter_map(move |key| a[key].as_u64())
        })
}

fn path(key: &str) -> String {
    match key {
        "stats" => "/stats".into(),
        "funds" | "hand" | "temp" | "board" | "uidBase" | "bonds" | "command"
        | "tacticUpgrades" => {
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

fn complete_row(area: &str, row: &Value) -> bool {
    row.as_array().is_some_and(|pieces| match area {
        "hand" => pieces.len() == HAND_SIZE,
        "temp" => pieces.len() >= TEMP_SIZE,
        "board" => true,
        _ => false,
    })
}

impl View {
    fn invalidate_layout(&mut self, areas: &BTreeSet<String>) {
        // Read only the rollback baseline. A failed purchase may have allocated
        // new items or changed the equipment of a surviving operator.
        for &area in &AREAS {
            if !areas.contains(area) {
                continue;
            }
            for piece in list(&self.state["self"], area)
                .iter()
                .filter(|p| p["uid"].is_u64())
            {
                let mut identity = json!({});
                for key in ["uid", "id", "items", "itemUids", "meta", "boughtRound"] {
                    if let Some(value) = piece.get(key) {
                        identity[key] = value.clone();
                    }
                }
                self.identities.push(identity);
            }
            self.invalidate(area, "layout depended on rolled back input");
        }
    }

    fn carry_identity(&self, piece: &mut Value) {
        let Some(old) = AREAS
            .iter()
            .flat_map(|a| list(&self.state["self"], a))
            .chain(&self.identities)
            .find(|p| p["uid"] == piece["uid"] && p["id"] == piece["id"])
        else {
            return;
        };
        for key in ["meta", "boughtRound", "itemUids"] {
            if piece.get(key).is_none()
                && old.get(key).is_some()
                && (key != "itemUids" || old["items"] == piece["items"])
            {
                piece[key] = old[key].clone();
            }
        }
    }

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
            .filter(|p| AREAS.iter().any(|a| p.starts_with(&format!("/self/{a}/"))))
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
            if self.needs.contains_key(&path(area))
                || !complete_row(area, &own[area])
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
        if op == "buy" && self.needs.contains_key("/self/tacticUpgrades") {
            missing.push(path("tacticUpgrades"));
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

    // Expansion rotates the old fixed equipment to slot zero and appends
    // an empty slot. Keep unread paths in the same coordinates as the cards.
    fn remap_expanded_shelf(&mut self, old_len: usize) {
        if old_len == 0 || list(&self.state["self"]["shop"], "slots").len() != old_len + 1 {
            return;
        }
        let Some(paths) = self.state.get_mut("unread").and_then(Value::as_array_mut) else {
            return;
        };
        for path in paths {
            let Some((index, suffix)) = path
                .as_str()
                .and_then(|s| s.strip_prefix("self.shop.slots["))
                .and_then(|s| s.split_once(']'))
            else {
                continue;
            };
            let Ok(i) = index.parse::<usize>() else {
                continue;
            };
            if i < old_len {
                *path = json!(format!("self.shop.slots[{}]{suffix}", (i + 1) % old_len));
            }
        }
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
            if key == "board" && !list(result, "boardSlots").is_empty() {
                for pos in list(result, "boardSlots") {
                    let (r, c) = (&pos[0], &pos[1]);
                    self.needs
                        .insert(format!("/self/board/{r},{c}"), reason.into());
                    if let Some(row) = self.state["self"]["board"].as_array_mut() {
                        row.retain(|p| &p["row"] != r || &p["col"] != c);
                    }
                }
                continue;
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
                    identities: Vec::new(),
                    slot_hints: Default::default(),
                },
                pending: vec![],
                unprojected: None,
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
            || !int(&v.state["match"], "round").is_some_and(|r| sh.d.supports_round(r))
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
                        self.pending.iter().any(|p| {
                            p.layout_needs.contains(*k)
                                || p.before.state["self"][*k] != self.current.state["self"][*k]
                        })
                    })
                    .collect();
                Ok(
                    json!({"state":self.current.state,"stats":self.current.stats,"needs":self.current.needs,
                "seq":self.seq,"frame":self.frame,"pendingAreas":areas,"highWater":self.high_water,"pending":self.pending.iter().map(|p|p.seq).collect::<Vec<_>>()}),
                )
            }
            Some("invest_repeat") => {
                let layers = req["layers"].as_u64().ok_or("invalid investor layers")?;
                let id = sh.d.bid("investShip").ok_or("missing investor bond")?;
                Ok(json!(crate::effects::active_invest_repeat(
                    &sh.d.bond(id).raw,
                    layers as f64
                )))
            }
            Some("issue") => {
                let result = self.issue(sh, req)?;
                if text(&result, "status") != Some("duplicate") {
                    self.unprojected = (!flag(&result, "applied")
                        && text(&req["action"], "op") != Some("gain"))
                    .then(|| req["action"].clone());
                }
                Ok(result)
            }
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
        // A measured grant cannot belong to a speculative rollback suffix.
        // Leave seq available for retry after the device inputs settle.
        if op == "gain" && !self.pending.is_empty() {
            return Ok(
                json!({"status":"partial","applied":false,"observe":["pending"],"reason":"pending inputs before grant"}),
            );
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
        if op == "upgrade" {
            next.remap_expanded_shelf(list(&self.current.state["self"]["shop"], "slots").len());
        }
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
                layout_needs: BTreeSet::new(),
            });
        }
        self.seq = seq;
        result["applied"] = json!(true);
        result["seq"] = json!(seq);
        Ok(result)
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
        let mut reads = slots::parse(req)?;
        // A receipt with no applied projection may be closed from an observed
        // result. Never simulate the action again or advance unknown counters.
        let settled = req["settled_seq"].as_u64();
        if let Some(seq) = settled {
            if seq <= self.seq {
                return Ok(json!({"status":"duplicate"}));
            }
            if self.seq.checked_add(1) != Some(seq)
                || !self.pending.is_empty()
                || flag(req, "layout")
            {
                return Err("settlement requires the next sequence and measured holdings".into());
            }
        }
        let through = req["confirm_through"].as_u64().unwrap_or(0);
        if through > self.seq || (through > 0 && flag(req, "confirm")) {
            return Err("invalid confirmation prefix".into());
        }
        let confirmed = self.pending.partition_point(|p| p.seq <= through);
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
        // A new round supplies no receipt for the previous shop. Retain
        // only confirmed spending and report the unresolved batch separately.
        let unknown = round > old_round && !flag(req, "confirm") && !self.pending.is_empty();
        let missed = req["missed"].as_u64();
        let mut conflict = None;
        if let Some(seq) = missed {
            let i = self
                .pending
                .iter()
                .position(|p| p.seq == seq)
                .ok_or("action is not pending")?;
            if i < confirmed {
                return Err("missed input already confirmed".into());
            }
            conflict = Some((
                i,
                json!({"seq":seq,"field":"action","action":self.pending[i].action}),
            ));
        } else if round == old_round {
            let keys = [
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
            ];
            let fields = keys.into_iter().filter_map(|key| {
                if flag(req, "layout") && AREAS.contains(&key) {
                    return None;
                }
                let field = path(key);
                let actual = delta.pointer(&field)?;
                Some((key, field, actual))
            });
            let sparse = reads
                .iter()
                .map(|read| ("cell", read.path.clone(), &read.value, Some(read)));
            for (key, field, actual, read) in fields.map(|(k, p, v)| (k, p, v, None)).chain(sparse)
            {
                if self.current.needs.contains_key(&field) {
                    continue;
                }
                let Some(expected) = self.current.observed_field(&field, read) else {
                    continue;
                };
                if actual.is_null() && !matches!(key, "rewardOffer" | "cell") {
                    continue;
                }
                if self.current.matches_observation(key, expected, actual) {
                    continue;
                }
                // An observed prefix identifies the first unreflected input.
                // Otherwise report the earliest pending writer of this field.
                let mut first = None;
                for (i, p) in self.pending.iter().enumerate().skip(confirmed) {
                    let before = p.before.observed_field(&field, read);
                    let after = self
                        .pending
                        .get(i + 1)
                        .map_or(&self.current, |x| &x.before)
                        .observed_field(&field, read);
                    if before != after {
                        first.get_or_insert(i);
                        if before.is_some_and(|v| p.before.matches_observation(key, v, actual)) {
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
        // A known miss identifies the rejected suffix, not a receipt for
        // earlier inputs. At a round boundary also discard the unknown prefix.
        let rejected_from = conflict.as_ref().map_or(self.pending.len(), |(i, _)| *i);
        let rollback_from = if unknown { confirmed } else { rejected_from };
        let unconfirmed: Vec<_> = self.pending[rollback_from..rejected_from]
            .iter()
            .map(|p| p.seq)
            .collect();
        let rollback = self.pending.get(rollback_from);
        let mut next = rollback.map_or(&self.current, |p| &p.before).clone();
        if let Some(p) = rollback {
            next.invalidate_layout(&p.layout_needs);
        }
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
        if let Some(own) = observed_state
            .get_mut("self")
            .and_then(Value::as_object_mut)
        {
            for area in AREAS {
                // Layout is a cache, never evidence for an invalidated row.
                if flag(req, "layout")
                    && next
                        .needs
                        .keys()
                        .any(|p| p.starts_with(&format!("/self/{area}/")))
                {
                    own.remove(area);
                    continue;
                }
                if next.needs.contains_key(&path(area))
                    && (flag(req, "layout")
                        || !own.get(area).is_some_and(|r| complete_row(area, r)))
                {
                    own.remove(area);
                    continue;
                }
                if let Some(row) = own.get_mut(area).and_then(Value::as_array_mut) {
                    for piece in row.iter_mut().filter(|v| v["uid"].is_u64()) {
                        next.carry_identity(piece);
                    }
                }
            }
        }
        // Resolve all identities against the same rollback baseline, before
        // any row replacement or source-slot removal can erase a moved piece.
        reads.retain(|r| !next.needs.contains_key(&path(r.area)));
        let action = settled.and(self.unprojected.as_ref());
        let mut high = self.high_water;
        slots::resolve_frame(&next, &mut observed_state, &mut reads, action, &mut high)?;
        if settled.is_some() {
            let accepted = AREAS
                .iter()
                .any(|&a| complete_row(a, &observed_state["self"][a]))
                || reads.iter().any(|r| text(&r.value, "id").is_some());
            if !accepted {
                return Ok(json!({"status":"unapplied","applied":false,
                    "reason":"settlement requires measured holdings","needs":self.current.needs}));
            }
            // The unprojected input may have spent money or consumed a card.
            // Only this frame can supply their post-input values.
            if action.is_none_or(|a| text(a, "op") == Some("buy"))
                && next.state["self"]["tacticUpgrades"]
                    .as_object()
                    .is_some_and(|m| !m.is_empty())
            {
                next.invalidate("tacticUpgrades", "purchase may have consumed upgrade");
            }
            for key in ["funds", "slots", "rewardOffer", "rewardQueue", "stats"] {
                next.invalidate(key, "unprojected receipt");
            }
        }
        let overflow = list(&next.state["self"], "temp")
            .get(TEMP_SIZE..)
            .unwrap_or_default()
            .to_vec();
        // Observations without a paid shelf cannot settle unread cards.
        let shelf_seen = observed_state
            .pointer("/self/shop/slots")
            .is_some_and(Value::is_array);
        if let Some(unread) = observed_state
            .get_mut("unread")
            .and_then(Value::as_array_mut)
        {
            if !shelf_seen {
                unread.retain(|p| !is_shelf_path(p));
                if round == old_round {
                    unread.extend(
                        list(&next.state, "unread")
                            .iter()
                            .filter(|p| is_shelf_path(p))
                            .cloned(),
                    );
                }
            }
        } else if shelf_seen || round > old_round {
            if let Some(unread) = next.state.get_mut("unread").and_then(Value::as_array_mut) {
                unread.retain(|p| !is_shelf_path(p));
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
        for read in &reads {
            read.apply(&mut next)?;
        }
        if !flag(req, "layout") {
            next.reconcile_overflow(&overflow);
        }
        // Seeing the reward alone cannot prove that its source was
        // removed. Reject the entire frame before committing any counters,
        // allocation, or sequence. A later read can settle the same input.
        for uid in reward_sources(action) {
            let still_held = AREAS
                .iter()
                .flat_map(|a| list(&next.state["self"], a))
                .chain(next.slot_hints.values())
                .any(|p| {
                    p["uid"].as_u64() == Some(uid)
                        || list(p, "itemUids").iter().any(|v| v.as_u64() == Some(uid))
                });
            if still_held {
                return Ok(json!({"status":"unapplied","applied":false,
                    "reason":"reward source still held","sourceUid":uid,"needs":self.current.needs}));
            }
        }
        next.normalize(&mut high)?;
        // A full identified roster closes a random grant. The session owns
        // the allocator, including IDs of pieces that have since disappeared.
        // A takeover without allocation history still requires an explicit base.
        if !flag(req, "layout")
            && next.needs.contains_key("/self/uidBase")
            && AREAS
                .iter()
                .all(|&area| complete_row(area, &observed_state["self"][area]))
            && AREAS
                .iter()
                .flat_map(|a| list(&next.state["self"], a))
                .all(|p| list(p, "items").len() == list(p, "itemUids").len())
        {
            next.state["self"]["uidBase"] = json!(high);
        }
        self.validate(sh, &next)?;
        next.needs.retain(|p, _| {
            if flag(req, "layout") {
                return true;
            }
            if let Some(area) = p.strip_prefix("/self/").filter(|a| AREAS.contains(a)) {
                return !complete_row(area, &observed_state["self"][area]);
            }
            if let Some((area, _)) = p
                .strip_prefix("/self/")
                .and_then(|s| s.split_once('/'))
                .filter(|(a, _)| AREAS.contains(a))
            {
                return !complete_row(area, &observed_state["self"][area]);
            }
            if p == "/self/tacticUpgrades" {
                return !observed_state["self"]["tacticUpgrades"].is_object();
            }
            if p == "/stats" {
                req.get("stats").is_none()
            } else {
                next.state.pointer(p).is_none()
            }
        });
        next.slot_hints
            .retain(|key, _| next.needs.contains_key(key));
        if !AREAS.iter().any(|a| next.needs.contains_key(&path(a))) {
            next.identities.clear();
        }
        let removed: Vec<_> = self.pending[rejected_from..]
            .iter()
            .map(|p| p.seq)
            .collect();
        self.pending.truncate(rollback_from);
        self.pending.drain(..confirmed);
        if flag(req, "confirm") || round > old_round {
            self.pending.clear();
        }
        if !flag(req, "layout") {
            for p in &mut self.pending {
                p.retain_observations(&self.current, &next, &reads, &observed_state);
            }
        }
        if flag(req, "layout") && !self.pending.is_empty() {
            // A layout is real, but does not confirm a purchase. Carry the
            // move into each rollback point only if its source and destination
            // rows were unchanged. Never install just one side of a move.
            let own = &self.current.state["self"];
            let changed: Vec<_> = AREAS
                .into_iter()
                .filter(|k| own[*k] != next.state["self"][*k])
                .collect();
            for p in &mut self.pending {
                let saved = &mut p.before.state["self"];
                if changed
                    .iter()
                    .all(|&k| saved[k] == own[k] && !p.layout_needs.contains(k))
                {
                    for &k in &changed {
                        saved[k] = next.state["self"][k].clone();
                    }
                } else {
                    // A completed equipment swap can replace an item with
                    // another copy of the same kind. Never resurrect the old
                    // UID when the rollback later needs a fresh layout.
                    for area in AREAS {
                        for old in saved[area].as_array_mut().into_iter().flatten() {
                            if !old["uid"].is_u64() || old.get("itemUids").is_none() {
                                continue;
                            }
                            let current = AREAS
                                .iter()
                                .flat_map(|a| list(&next.state["self"], a))
                                .find(|v| v["uid"] == old["uid"] && v["id"] == old["id"]);
                            if current.is_some_and(|v| v["itemUids"] != old["itemUids"]) {
                                old.as_object_mut().unwrap().remove("itemUids");
                            }
                        }
                    }
                    p.layout_needs.extend(changed.iter().map(|&k| k.to_owned()));
                }
            }
        }
        if let Some(seq) = settled {
            self.seq = seq;
            self.unprojected = None;
        }
        self.current = next;
        self.high_water = high;
        self.frame = frame;
        Ok(
            json!({"status":if conflict.is_some(){"conflict"}else{"observed"},"divergence":conflict.map(|(_,v)|v),"rolledBack":removed,"unconfirmed":unconfirmed,"needs":self.current.needs}),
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

fn is_shelf_path(p: &Value) -> bool {
    p.as_str()
        .is_some_and(|s| s.starts_with("self.shop.slots["))
}

fn slots_match(state: &Value, expected: &Value, actual: &Value) -> bool {
    let (Some(pred), Some(seen)) = (expected.as_array(), actual.as_array()) else {
        return false;
    };
    pred.len() == seen.len()
        && pred.iter().zip(seen).enumerate().all(|(i, (a, b))| {
            compatible(a, b)
                || (a.is_null()
                    && list(state, "unread")
                        .iter()
                        .any(|p| p == &format!("self.shop.slots[{i}]")))
        })
}
