//! Apply one reader frame. Absent fields keep their predictions, explicit empty values clear them.
use super::*;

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

impl<'d> Session<'d> {
    pub(super) fn observe(&mut self, sh: &'d Shared, req: &Value) -> Res<Value> {
        let frame = req["frame"].as_u64().ok_or("missing frame")?;
        if frame <= self.frame {
            return Ok(json!({"status":"duplicate"}));
        }
        let mut observed_state = req["state"].clone();
        if !observed_state.is_object() {
            return Err("invalid observation".into());
        }
        let mut reads = slots::parse(req)?;
        // While a reward covers the paid shop, its empty row and unchecked
        // freeze button are UI placeholders. They say nothing about that shop.
        if let Some(shop) = observed_state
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
            if shop.get("freeRefreshes").is_some_and(Value::is_null) {
                shop.remove("freeRefreshes");
            }
        }
        let old_round = int(&self.current.state["match"], "round").unwrap();
        let round = int(&observed_state["match"], "round").unwrap_or(old_round);
        if round < old_round {
            return Err("stale round".into());
        }
        let mut next = self.current.clone();
        let mut high = self.high_water;
        let mut prep = Value::Null;
        let mut prep_due = self.prep_due;
        let mut resolved = false;
        if round > old_round {
            prep_due = round == old_round + 1 && flag(req, "round_start");
            next.stats
                .as_object_mut()
                .unwrap()
                .retain(|k, _| matches!(k.as_str(), "gold" | "counters"));
            if prep_due {
                for k in ROUND_STATS {
                    next.stats[k] = json!(0);
                }
                next.stats["extra"] = json!({});
                next.needs.retain(|p, _| {
                    !ROUND_STATS
                        .iter()
                        .chain([&"extra"])
                        .any(|k| p == &format!("/stats/{k}"))
                });
                next.state["match"]["round"] = json!(round);
                self.validate(sh, &next)?;
            }
        }
        if prep_due && !flag(req, "layout") {
            let action = json!({"op":"prep"});
            let missing = next.missing(&action);
            let mut candidate = self.game.clone();
            if !missing.is_empty() {
                // Only fill missing inputs here. The full frame is applied below
                // after the hooks so an observed outcome always wins.
                slots::resolve_frame(&next, &mut observed_state, &mut reads, &mut high)?;
                resolved = true;
                let observed = &observed_state["self"];
                for area in AREAS {
                    let key = path(area);
                    let prefix = format!("{key}/");
                    if complete_row(area, &observed[area])
                        && missing.iter().any(|p| *p == key || p.starts_with(&prefix))
                    {
                        next.state["self"][area] = observed[area].clone();
                        next.needs
                            .retain(|p, _| *p != key && !p.starts_with(&prefix));
                    }
                }
                for cell in reads.iter().filter(|c| missing.contains(&c.path)) {
                    cell.apply(&mut next)?;
                }
                if missing.contains(&path("level")) && observed["shop"]["level"].is_u64() {
                    next.state["self"]["shop"]["level"] = observed["shop"]["level"].clone();
                }
                next.normalize(&mut high)?;
                candidate = None;
            }
            let missing = next.missing(&action);
            if missing.is_empty() {
                let _guard = ViewGuard::new();
                if let Some(g) = &mut candidate {
                    g.round = round;
                    if round > old_round {
                        g.rc = Default::default();
                    }
                }
                (prep, next) = Self::advance(sh, &next, &mut candidate, &action)?;
                high = high.max(prep["allocatedThrough"].as_u64().unwrap_or(0));
                if let Some(patch) = prep["patch"].as_object_mut() {
                    patch.retain(|k, _| {
                        !matches!(k.as_str(), "funds" | "freeRefreshes" | "upgradePrice")
                    });
                }
                prep_due = false;
            } else {
                prep =
                    json!({"status":"partial","observe":missing,"reason":"incomplete prep input"});
            }
        }
        if round > old_round {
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
            let rewards = list(&prep["patch"]["rewards"], "added");
            next.state["self"]["shop"]["rewardQueue"] = json!(rewards);
            next.state["self"]["shop"]["rewardPending"] = json!(!rewards.is_empty());
        }
        // A screen often omits identities of attached items and per-piece
        // counters. Only carry them over for the same observed entity.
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
        if !resolved {
            slots::resolve_frame(&next, &mut observed_state, &mut reads, &mut high)?;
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
            for (key, value) in stats.as_object().unwrap() {
                if value.is_null() {
                    next.stats.as_object_mut().unwrap().remove(key);
                    next.needs
                        .insert(format!("/stats/{key}"), "counter unknown".into());
                }
            }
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
        next.normalize(&mut high)?;
        self.validate(sh, &next)?;
        next.needs.retain(|p, _| {
            if flag(req, "layout") {
                return true;
            }
            if let Some(area) = p
                .strip_prefix("/self/")
                .and_then(|s| s.split('/').next())
                .filter(|a| AREAS.contains(a))
            {
                return !complete_row(area, &observed_state["self"][area]);
            }
            if p.starts_with("/self/shop/slots/") {
                return next.state.pointer(p).is_none_or(Value::is_null);
            }
            if let Some(key) = p.strip_prefix("/stats/") {
                return next.stats.get(key).is_none();
            }
            if p == "/stats" {
                req.get("stats").is_none()
            } else {
                next.state.pointer(p).is_none()
            }
        });
        // Sparse final observations are sufficient once the last affected
        // cell is identified. Never infer the allocator of a fresh takeover.
        if !flag(req, "layout")
            && next.needs.contains_key("/self/uidBase")
            && AREAS.iter().all(|a| {
                complete_row(a, &next.state["self"][a])
                    && !next
                        .needs
                        .keys()
                        .any(|p| p.starts_with(&format!("/self/{a}/")))
                    && list(&next.state["self"], a).iter().all(|p| {
                        p.is_null()
                            || p["uid"].is_u64()
                                && list(p, "items").len() == list(p, "itemUids").len()
                    })
            })
        {
            next.state["self"]["uidBase"] = json!(high);
            next.needs.remove("/self/uidBase");
        }
        next.slot_hints
            .retain(|key, _| next.needs.contains_key(key));
        // Simple screen updates keep the engine's hidden state. Rebind a
        // changed roster or round from the corrected input on the next step.
        if let Some(g) = &mut self.game {
            let mut previous = self.current.state.clone();
            for key in ["funds", "lp", "shop"] {
                if let Some(value) = next.state["self"].get(key) {
                    previous["self"][key] = value.clone();
                }
            }
            if let Some(unread) = next.state.get("unread") {
                previous["unread"] = unread.clone();
            }
            if previous != next.state || self.current.stats != next.stats {
                self.game = None;
            } else {
                let own = &next.state["self"];
                if own["shop"] != self.current.state["self"]["shop"] {
                    let mut updated = g.clone();
                    restore_shop(&mut updated, &own["shop"])?;
                    *g = updated;
                }
                g.funds = num(own, "funds").unwrap_or(g.funds);
                g.lp = num(own, "lp").unwrap_or(g.lp);
            }
        }
        self.prep_due = prep_due;
        self.current = next;
        self.high_water = high;
        self.frame = frame;
        let mut response = json!({"status":"observed","needs":self.current.needs});
        if !prep.is_null() {
            response["prep"] = prep;
        }
        Ok(response)
    }
}

fn is_shelf_path(p: &Value) -> bool {
    p.as_str()
        .is_some_and(|s| s.starts_with("self.shop.slots["))
}
