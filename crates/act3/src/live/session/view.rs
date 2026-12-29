//! Normalize the visible state and track which fields need to be read again.
use super::*;

pub(super) fn path(key: &str) -> String {
    match key {
        "stats" => "/stats".into(),
        "funds" | "hand" | "temp" | "board" | "uidBase" | "bonds" | "command"
        | "tacticUpgrades" => {
            format!("/self/{key}")
        }
        _ => format!("/self/shop/{key}"),
    }
}

pub(super) fn complete_row(area: &str, row: &Value) -> bool {
    row.as_array().is_some_and(|pieces| match area {
        "hand" => pieces.len() == HAND_SIZE,
        "temp" => pieces.len() >= TEMP_SIZE,
        "board" => true,
        _ => false,
    })
}

pub(super) fn is_cell(p: &str) -> bool {
    p.starts_with("/self/hand/") || p.starts_with("/self/temp/") || p.starts_with("/self/board/")
}

impl Screen {
    pub(super) fn view(&self, g: &Game) -> View {
        let mut view = View {
            state: self.context.clone(),
            stats: self.stats.clone(),
            needs: self.needs.clone(),
            slot_hints: self.slot_hints.clone(),
        };
        transaction::export(g, &mut view.state, &mut view.stats, None);
        view.hide_unread();
        view
    }
}

impl View {
    // Retain only visibility, cells the engine cannot identify, and fields
    // outside the engine (e.g. the device's reward dialog and deploy tiles).
    pub(super) fn into_screen(mut self) -> Screen {
        let own = &mut self.state["self"];
        for area in AREAS {
            if let Some(row) = own.get_mut(area).and_then(Value::as_array_mut) {
                for p in row.iter_mut().filter(|p| !flag(p, "occupied")) {
                    *p = Value::Null;
                }
                if area == "board" {
                    row.retain(|p| !p.is_null());
                }
            }
        }
        // Presence means the next projection may show the field. Its value
        // comes exclusively from Game. A null observation means not known.
        let visibility = |obj: &mut Value, keys: &[&str]| {
            let fields = obj.as_object_mut().unwrap();
            for &key in keys {
                if fields.get(key).is_some_and(Value::is_null) {
                    fields.remove(key);
                } else if let Some(value) = fields.get_mut(key) {
                    *value = Value::Null;
                }
            }
        };
        // These fields are always derived, irrespective of the opening screen.
        for key in ["command", "bonds", "tacticUpgrades"] {
            own.as_object_mut().unwrap().remove(key);
        }
        visibility(own, &["funds", "uidBase", "lp", "commandMarks"]);
        visibility(
            &mut own["shop"],
            &["slots", "level", "upgradePrice", "freeRefreshes", "frozen"],
        );
        // steps is the protocol sequence within this round, outside Game.
        visibility(&mut self.stats, &ROUND_STATS[1..]);
        visibility(&mut self.stats, &["extra", "counters", "gold"]);
        Screen {
            context: self.state,
            stats: self.stats,
            needs: self.needs,
            slot_hints: self.slot_hints,
        }
    }

    pub(super) fn hide_unread(&mut self) {
        for key in self.needs.keys() {
            if let Some(tile) = key.strip_prefix("/self/board/") {
                let Some(row) = self.state["self"]["board"].as_array_mut() else {
                    continue;
                };
                if let Some(i) = row.iter().position(|p| {
                    !flag(p, "occupied") && format!("{},{}", p["row"], p["col"]) == tile
                }) {
                    self.slot_hints.insert(key.clone(), row.remove(i));
                }
            } else if is_cell(key) || key.starts_with("/self/shop/slots/") {
                if let Some(cell) = self.state.pointer_mut(key).filter(|p| !flag(p, "occupied")) {
                    let old = cell.take();
                    if old["uid"].is_u64() {
                        self.slot_hints.insert(key.clone(), old);
                    }
                }
            } else if let Some((parent, field)) = key.rsplit_once('/') {
                if let Some(obj) = self
                    .state
                    .pointer_mut(parent)
                    .and_then(Value::as_object_mut)
                {
                    obj.remove(field);
                }
            }
        }
    }

    pub(super) fn carry_identity(&self, piece: &mut Value) {
        let Some(old) = AREAS
            .iter()
            .flat_map(|a| list(&self.state["self"], a))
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

    pub(super) fn normalize(&mut self, high: &mut u64) -> Res<()> {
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

    // Raw draws are one engine input. A partial final screen is always
    // accepted through observe(), without replaying a gain or guessing IDs.
    pub(super) fn accept_grant(&mut self, game: &Game, action: &Value) -> bool {
        let live = game.live.unwrap();
        if live.unknown_items == 0 && live.unknown_chess == 0 {
            return true;
        }
        let grants = list(action, "grants");
        let count = |kind| {
            grants
                .iter()
                .filter(|v| text(v, "kind") == Some(kind))
                .count()
        };
        if count("item") != live.unknown_items || count("chess") != live.unknown_chess {
            return false;
        }
        self.needs.retain(|p, _| {
            !is_cell(p) || self.state.pointer(p).is_some_and(|v| flag(v, "occupied"))
        });
        self.slot_hints.retain(|p, _| self.needs.contains_key(p));
        self.needs.remove("/self/uidBase");
        self.state["self"]["uidBase"] = json!(game.uid_seq);
        let shop = &mut self.state["self"]["shop"];
        if live.unknown_items > 0
            && flag(shop, "rewardPending")
            && list(shop, "rewardQueue").is_empty()
        {
            self.needs.remove("/self/shop/rewardOffer");
            shop["rewardPending"] = json!(false);
        }
        true
    }

    pub(super) fn missing(&self, action: &Value) -> Vec<String> {
        let op = text(action, "op").unwrap();
        let slot = if op == "command" {
            &action["target"]["slot"]
        } else {
            action["from"].get("slot").unwrap_or(&action["slot"])
        };
        Self::missing_inputs(
            &self.state["self"],
            &self.needs,
            op,
            slot.as_u64().map(|i| i as usize),
        )
    }

    /// Used both when selecting model candidates and when committing the action.
    pub(in crate::live) fn missing_inputs(
        own: &Value,
        needs: &std::collections::BTreeMap<String, String>,
        op: &str,
        slot: Option<usize>,
    ) -> Vec<String> {
        let shop = &own["shop"];
        let mut missing = Vec::new();
        let item_purchase = op == "buy"
            && slot
                .and_then(|i| list(shop, "slots").get(i))
                .is_some_and(|card| text(card, "kind") == Some("item"));
        let shop_only = matches!(op, "freeze" | "refresh" | "upgrade" | "choice");
        if matches!(op, "refresh" | "upgrade" | "buy" | "command") && !own["funds"].is_u64() {
            missing.push(path("funds"));
        }
        if op == "refresh" && !shop["freeRefreshes"].is_u64() {
            missing.push(path("freeRefreshes"));
        }
        if !matches!(op, "freeze" | "move" | "destroy") && !shop["level"].is_u64() {
            missing.push(path("level"));
        }
        if !shop_only {
            for area in AREAS {
                if area == "temp" && op == "move" {
                    continue;
                }
                if !complete_row(area, &own[area]) {
                    missing.push(path(area));
                    continue;
                }
                let prefix = format!("/self/{area}/");
                // An equipment purchase uses the rack. Unidentified hand cards
                // stay occupied, while known attachments still need real UIDs.
                let unrelated = |p: &Value| {
                    item_purchase
                        && area == "hand"
                        && flag(p, "occupied")
                        && text(p, "id").is_none()
                };
                for key in needs.keys().filter(|k| k.starts_with(&prefix)) {
                    if !own
                        .pointer(key.strip_prefix("/self").unwrap())
                        .is_some_and(unrelated)
                    {
                        missing.push(key.clone());
                    }
                }
                for (i, p) in list(own, area).iter().enumerate() {
                    if p.is_null()
                        || unrelated(p)
                        || (p["uid"].is_u64()
                            && list(p, "items").len() == list(p, "itemUids").len())
                    {
                        continue;
                    }
                    let key = if area == "board" {
                        format!("{prefix}{},{}", p["row"], p["col"])
                    } else {
                        format!("{prefix}{i}")
                    };
                    if !missing.contains(&key) {
                        missing.push(key);
                    }
                }
            }
        }
        if op == "buy" && needs.contains_key("/self/tacticUpgrades") {
            missing.push(path("tacticUpgrades"));
        }
        if op == "upgrade" && !shop["upgradePrice"].is_u64() {
            missing.push(path("upgradePrice"));
        }
        if matches!(op, "freeze" | "upgrade") && !shop["frozen"].is_boolean() {
            missing.push(path("frozen"));
        }
        if (op == "buy" || op == "command" && slot.is_some()) && !shop["slots"].is_array() {
            missing.push(path("slots"));
        }
        if op == "command" && needs.contains_key("/self/command") {
            missing.push(path("command"));
        }
        if let Some(slot) = slot.filter(|_| matches!(op, "buy" | "command")) {
            let key = format!("/self/shop/slots/{slot}");
            if needs.contains_key(&key) {
                missing.push(key);
            }
        }
        if op == "reward" && !shop["rewardOffer"].is_object() {
            missing.push(path("rewardOffer"));
        }
        missing
    }

    pub(super) fn invalidate(&mut self, key: &str, reason: &str) {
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
        self.needs.retain(|k, _| !k.starts_with(&format!("{p}/")));
        self.needs.insert(p, reason.to_string());
    }

    // Expansion rotates the old fixed equipment to slot zero and appends
    // an empty slot. Keep unread paths in the same coordinates as the cards.
    pub(super) fn remap_expanded_shelf(&mut self, old_len: usize) {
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

    pub(super) fn mask_unknown(&mut self, result: &Value) {
        let patch = &result["patch"];
        let reason = text(result, "reason").unwrap_or("unknown");
        for key in list(result, "observe").iter().filter_map(Value::as_str) {
            if key == "rewardOffer" {
                if patch["rewards"].is_object()
                    && self.state["self"]["shop"]["rewardOffer"].is_object()
                {
                    continue;
                }
                self.state["self"]["shop"]["rewardPending"] = json!(true);
            }
            let cells = match key {
                "hand" => "handSlots",
                "temp" => "rackSlots",
                "slots" => "shopSlots",
                "board" => "boardSlots",
                _ => "",
            };
            if list(result, cells).is_empty() {
                self.invalidate(if key == "shop" { "slots" } else { key }, reason);
                continue;
            }
            for slot in list(result, cells) {
                let p = if key == "board" {
                    format!("/self/board/{},{}", slot[0], slot[1])
                } else {
                    format!("{}/{slot}", path(key))
                };
                self.needs.insert(p, reason.into());
            }
        }
        self.hide_unread();
        if patch.get("uidBase").is_none() && self.state["self"]["uidBase"].is_u64() {
            self.invalidate("uidBase", reason);
        }
        if patch.get("stats").is_none() {
            self.invalidate("stats", reason);
        }
    }
}
