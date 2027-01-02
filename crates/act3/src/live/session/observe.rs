//! Calibrate only the fields supplied in a frame.
use super::*;
use crate::game::Loc;
use std::collections::BTreeSet;

fn merge(dst: &mut Value, src: &Value) -> Res<()> {
    for (key, v) in src.as_object().ok_or("expected object")? {
        if matches!(key.as_str(), "self" | "match" | "config" | "shop" | "bondChoice") && v.is_object() {
            if !dst[key].is_object() {
                dst[key] = json!({});
            }
            merge(&mut dst[key], v)?;
        } else {
            dst[key] = v.clone();
        }
    }
    Ok(())
}

impl Session<'_> {
    pub(super) fn calibrate(&mut self, req: &Value) -> Res<Option<Value>> {
        let mut delta = req["state"].clone();
        let g = &mut self.game;
        let screen = &mut self.screen;
        if !delta.is_object()
            || ["self", "match"].iter().any(|k| delta.get(k).is_some_and(|v| !v.is_object()))
            || delta["self"].get("shop").is_some_and(|v| !v.is_object())
            || text(&delta["config"], "modeId").is_some_and(|id| id != g.d.mode_id)
        {
            return Err("invalid observation or mode".into());
        }
        let old = g.round;
        let round = int(&delta["match"], "round").unwrap_or(old);
        if round < old || !g.d.supports_round(round) {
            return Err("invalid or stale round".into());
        }
        let changed = old > 0 && round != old;
        if changed {
            self.prep_due = round == old + 1 && flag(req, "round_start");
            g.rc = Default::default();
            g.offers.clear();
            g.shop.slots.clear();
            screen.steps = 0;
            screen.known_stats.retain(|k| matches!(k.as_str(), "gold" | "counters"));
            if self.prep_due {
                screen.known_stats.extend(ROUND_STATS.map(str::to_owned));
                screen.needs.retain(|p, _| !p.strip_prefix("/stats/").is_some_and(|k| ROUND_STATS.contains(&k)));
            } else {
                screen.invalidate("freeRefreshes", "new round");
            }
            for k in ["funds", "slots", "upgradePrice", "frozen", "rewardOffer"] {
                screen.invalidate(k, "new round");
            }
            screen.context["self"]["shop"]["rewardPending"] = json!(false);
        }
        g.round = round;
        let mut own = delta.as_object_mut().unwrap().remove("self").unwrap_or_else(|| json!({}));
        if let Some(shop) = own.get_mut("shop").and_then(Value::as_object_mut) {
            // An overlay's placeholders are not a reading of the paid shelf.
            if shop.get("rewardOffer").is_some_and(Value::is_object)
                || ["rewardPending", "rewardPhase"].iter().any(|k| shop.get(*k) == Some(&Value::Bool(true)))
            {
                shop.remove("slots");
                shop.remove("frozen");
            }
            if shop.contains_key("rewardOffer") {
                shop.entry("rewardPending").or_insert(json!(false));
            }
            if !shop.get("freeRefreshes").is_some_and(Value::is_number)
                && shop.get("refreshPrice").and_then(Value::as_i64).is_some_and(|n| n > 0)
            {
                shop.insert("freeRefreshes".into(), json!(0));
            }
        }
        let shelf = |p: &Value| p.as_str().is_some_and(|s| s.starts_with("self.shop.slots["));
        if changed || own["shop"]["slots"].is_array() {
            if let Some(v) = screen.context.get_mut("unread").and_then(Value::as_array_mut) {
                v.retain(|p| !shelf(p));
            }
        } else if let Some(v) = delta.get_mut("unread").and_then(Value::as_array_mut) {
            v.retain(|p| !shelf(p));
            v.extend(list(&screen.context, "unread").iter().filter(|p| shelf(p)).cloned());
        }
        // Persist only device metadata. All engine fields are projected on demand.
        let mut context = json!({});
        for (key, v) in own.as_object().unwrap() {
            match key.as_str() {
                "hand" | "temp" | "board" | "funds" | "lp" | "bandId" | "uidBase" | "command" | "commandMarks"
                | "bonds" | "deployCap" | "tacticUpgrades" => (),
                "shop" => {
                    for (field, value) in v.as_object().unwrap() {
                        if !matches!(
                            field.as_str(),
                            "level"
                                | "slots"
                                | "upgradePrice"
                                | "freeRefreshes"
                                | "refreshPrice"
                                | "frozen"
                                | "rewardOffer"
                                | "rewardQueue"
                        ) {
                            context["shop"][field] = value.clone();
                        }
                    }
                }
                _ => context[key] = v.clone(),
            }
        }
        delta["self"] = context;
        if let Some(m) = delta.get_mut("match").and_then(Value::as_object_mut) {
            m.remove("round");
        }
        let bans_changed = old != 0 && ["disabledBonds", "drawnDisabledBonds"].iter().any(|k| {
            delta["match"].get(k).is_some_and(|v| v != &screen.context["match"][*k])
        });
        merge(&mut screen.context, &delta)?;
        if bans_changed {
            import::bans(g, &screen.context["match"])?;
            import::stock(g);
        }
        if old != round
            || delta.get("match").is_some()
            || ["nextEnemies", "bounties", "deployField"].iter().any(|k| own.get(k).is_some())
        {
            import::set_match(g, &screen.context, &Value::Null);
        }

        // Read missing prep inputs before the hooks. Other observations are final values.
        let first = self.prep_due && !screen.missing(g, "prep", None).is_empty();
        if first {
            self.correct_cells(req)?;
            if let Some(level) = int(&own["shop"], "level") {
                self.game.shop.level = level;
                self.screen.needs.remove(&path("level"));
            }
        }
        let mut prep = None;
        if self.prep_due {
            let result = self.advance("prep", &json!({"op":"prep"}))?;
            self.prep_due = !flag(&result, "applied");
            prep = Some(result);
        }
        if !first {
            self.correct_cells(req)?;
        }

        let screen = &mut self.screen;
        let g = &mut self.game;
        screen.needs.retain(|key, _| {
            let Some(field) = key.strip_prefix("/self") else {
                return true;
            };
            if view::is_holding(key) {
                return true;
            }
            own.pointer(field).is_none_or(|v| v.is_null() && field != "/shop/rewardOffer")
        });
        let mut stats = Value::Null;
        if let Some(observed) = req.get("stats") {
            stats = transaction::counters(g);
            merge(&mut stats, observed)?;
            for (key, value) in observed.as_object().unwrap() {
                let p = format!("/stats/{key}");
                if value.is_null() {
                    screen.known_stats.remove(key);
                    screen.needs.insert(p, "counter unknown".into());
                } else {
                    screen.known_stats.insert(key.clone());
                    screen.needs.remove(&p);
                }
            }
            screen.steps = int(observed, "steps").unwrap_or(screen.steps);
            screen.needs.remove("/stats");
        }
        transaction::restore_observed(g, &own, &stats)?;
        g.sync_command();
        import::restore_command_and_slots(g, &own)?;
        Ok(prep)
    }

    fn correct_cells(&mut self, req: &Value) -> Res<()> {
        let g = &mut self.game;
        let screen = &mut self.screen;
        let before = screen.needs.keys().filter(|k| view::is_holding(k)).cloned().collect::<Vec<_>>();
        let orphaned = g.orphaned_summons();
        slots::correct(g, screen, req)?;
        let left = g.rehome_summons();
        // A mark goes once its summon has an owner again; until then only reading its cell removes it.
        let cells: BTreeSet<String> = left.iter().map(|x| slots::path_of(x.1)).collect();
        screen.needs.retain(|key, why| why != NO_OWNER || cells.contains(key));
        for (summon, loc) in left {
            // Asked once, when the owner goes: reading the cell again settles it, whatever it says.
            // The queue behind the temp row cannot be read.
            let hidden = matches!(loc, Loc::Temp(i) if i >= TEMP_SIZE);
            if !orphaned.contains_key(&summon) && !hidden {
                screen.needs.insert(slots::path_of(loc), NO_OWNER.into());
            }
        }
        if before.iter().any(|p| !screen.needs.contains_key(p)) {
            let live = g.live.as_mut().unwrap();
            live.unknown_items = 0;
            live.unknown_chess = 0;
            if !screen.needs.keys().any(|p| view::is_holding(p))
                && screen.needs.get("/self/uidBase").is_some_and(|v| v != "not observed")
            {
                screen.needs.remove("/self/uidBase");
            }
        }
        Ok(())
    }
}
