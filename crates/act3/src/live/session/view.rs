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

impl View {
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

    pub(super) fn missing(&self, op: &str) -> Vec<String> {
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
