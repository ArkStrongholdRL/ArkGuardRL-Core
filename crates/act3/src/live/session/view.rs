//! Project the seat once. Visibility never writes back to Game.
use super::*;

pub(in crate::live) fn path(key: &str) -> String {
    match key {
        "stats" => "/stats".into(),
        "funds" | "lp" | "hand" | "temp" | "board" | "uidBase" | "bonds" | "command" | "tacticUpgrades" => {
            format!("/self/{key}")
        }
        "shop" => "/self/shop/slots".into(),
        _ => format!("/self/shop/{key}"),
    }
}

pub(super) fn is_holding(p: &str) -> bool {
    is_cell(p) || matches!(p, "/self/hand" | "/self/temp" | "/self/board")
}

fn is_cell(p: &str) -> bool {
    p.starts_with("/self/hand/") || p.starts_with("/self/temp/") || p.starts_with("/self/board/")
}

impl Session<'_> {
    pub(super) fn view(&self) -> Value {
        let g = &self.game;
        let screen = &self.screen;
        let mut state = screen.context.clone();
        state["match"]["round"] = json!(g.round);
        let mut own = transaction::own(g);
        let blocked = screen.blocked(g);
        own["shop"]["rewardPending"] = json!(blocked && own["shop"]["rewardOffer"].is_null());
        state["self"]["shop"].as_object_mut().unwrap().append(own["shop"].as_object_mut().unwrap());
        own.as_object_mut().unwrap().remove("shop");
        state["self"].as_object_mut().unwrap().append(own.as_object_mut().unwrap());
        for (key, reason) in &screen.needs {
            let occupied = reason == OCCUPIED;
            if let Some(tile) = key.strip_prefix("/self/board/") {
                let Some(row) = state["self"]["board"].as_array_mut() else { continue };
                row.retain(|p| format!("{},{}", p["row"], p["col"]) != tile);
                if occupied {
                    let (r, c) = tile.split_once(',').unwrap();
                    row.push(json!({"row":r.parse::<i32>().unwrap(),"col":c.parse::<i32>().unwrap(),"occupied":true}));
                }
            } else if is_cell(key) || key.starts_with("/self/shop/slots/") {
                if let Some(v) = state.pointer_mut(key) {
                    *v = if occupied { json!({"occupied":true}) } else { Value::Null };
                }
            } else if let Some((parent, field)) = key.rsplit_once('/') {
                if let Some(m) = state.pointer_mut(parent).and_then(Value::as_object_mut) {
                    m.remove(field);
                    if field == "freeRefreshes" {
                        m.remove("refreshPrice");
                    }
                }
            }
        }
        let mut view = json!({"state":state,"stats":screen.stats(g),"needs":screen.needs,
            "seq":self.seq,"frame":self.frame,"highWater":g.uid_seq,"enemyScale":g.d.live_enemy_scale(g.round)});
        if let Some(mut c) = state["self"]["command"].as_object().cloned() {
            let reason =
                if blocked { Some("specialRecruit") } else { g.command_skill().and_then(|s| g.command_reason(s)) };
            c.insert("reason".into(), json!(reason));
            c.insert("usable".into(), json!(!blocked && g.command_usable()));
            c.insert(
                "targets".into(),
                json!(g.command_targets().iter().filter(|_| !blocked).map(|t| t.json()).collect::<Vec<_>>()),
            );
            view["command"] = Value::Object(c);
        }
        view
    }
}

impl Screen {
    pub fn blocked(&self, g: &Game) -> bool {
        !g.offers.is_empty() || flag(&self.context["self"]["shop"], "rewardPending")
    }

    pub(super) fn stats(&self, g: &Game) -> Value {
        let mut stats = transaction::counters(g);
        stats["steps"] = json!(self.steps);
        stats.as_object_mut().unwrap().retain(|k, _| self.known_stats.contains(k));
        stats
    }

    pub(super) fn accept_grant(&mut self, g: &Game, a: &Value) -> bool {
        let live = g.live.unwrap();
        if live.unknown_items + live.unknown_chess == 0 {
            return true;
        }
        let count = |kind| list(a, "grants").iter().filter(|v| text(v, "kind") == Some(kind)).count();
        if count("item") != live.unknown_items || count("chess") != live.unknown_chess {
            return false;
        }
        self.needs.retain(|p, reason| !is_cell(p) || reason == OCCUPIED);
        self.needs.remove("/self/uidBase");
        if live.unknown_items > 0 && g.offers.is_empty() {
            self.needs.remove("/self/shop/rewardOffer");
            self.context["self"]["shop"]["rewardPending"] = json!(false);
        }
        true
    }

    /// Candidates and issued actions require the same observations.
    pub fn missing(&self, g: &Game, op: &str, slot: Option<usize>) -> Vec<String> {
        let mut missing = vec![];
        let mut require = |key| {
            let p = path(key);
            if self.needs.contains_key(&p) {
                missing.push(p);
            }
        };
        if matches!(op, "refresh" | "upgrade" | "buy" | "command") {
            require("funds");
        }
        if op == "refresh" {
            require("freeRefreshes");
        }
        if !matches!(op, "freeze" | "move" | "destroy") {
            require("level");
        }
        if op == "buy" {
            require("tacticUpgrades");
        }
        if op == "upgrade" {
            require("upgradePrice");
        }
        if matches!(op, "freeze" | "upgrade") {
            require("frozen");
        }
        if op == "buy" || op == "command" && slot.is_some() {
            require("slots");
        }
        if op == "command" {
            require("command");
        }
        if op == "reward" && g.offers.first().is_none_or(|o| o.slots.is_empty()) {
            missing.push(path("rewardOffer"));
        }
        if let Some(i) = slot.filter(|_| matches!(op, "buy" | "command")) {
            let key = format!("/self/shop/slots/{i}");
            if self.needs.contains_key(&key) {
                missing.push(key);
            }
        }
        if !matches!(op, "freeze" | "refresh" | "upgrade" | "choice") {
            let item = op == "buy"
                && slot
                    .and_then(|i| g.shop.slots.get(i))
                    .and_then(Option::as_ref)
                    .is_some_and(|s| s.kind == Kind::Item);
            for (k, reason) in &self.needs {
                if !is_holding(k) {
                    continue;
                }
                if op == "move" && k.starts_with("/self/temp") {
                    continue;
                }
                if item && k.starts_with("/self/hand/") && reason == OCCUPIED {
                    continue;
                }
                missing.push(k.clone());
            }
            for u in g.all_chess() {
                if g.piece(u).is_some_and(|p| p.items.iter().any(|i| i.uid == 0)) {
                    missing.push(slots::path_of(g.find(u).unwrap()));
                }
            }
        }
        missing
    }

    pub(in crate::live) fn invalidate(&mut self, key: &str, reason: &str) {
        let p = path(key);
        let prefix = format!("{p}/");
        self.needs.retain(|k, _| !k.starts_with(&prefix));
        self.needs.insert(p, reason.into());
    }

    pub(super) fn remap_expanded_shelf(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        for p in self.context.get_mut("unread").and_then(Value::as_array_mut).into_iter().flatten() {
            let Some((index, suffix)) =
                p.as_str().and_then(|s| s.strip_prefix("self.shop.slots[")).and_then(|s| s.split_once(']'))
            else {
                continue;
            };
            if let Ok(i) = index.parse::<usize>() {
                if i < len {
                    *p = json!(format!("self.shop.slots[{}]{suffix}", (i + 1) % len));
                }
            }
        }
    }
}
