//! Compatibility receipts for the caller. Only the live Game supplies engine state.
use super::output::{bonds, counters, holdings, shelf, tactics};
use super::{int, list, text, Game, Res, TEMP_SIZE};
use serde_json::{json, Value};

pub(super) fn uncertain(reason: &str, observe: &[&str]) -> Value {
    json!({"status":"partial","reason":reason,"observe":observe,"patch":{}})
}

fn append_slot(result: &mut Value, key: &str, value: Value) {
    if !result[key].is_array() {
        result[key] = json!([]);
    }
    let slots = result[key].as_array_mut().unwrap();
    if !slots.contains(&value) {
        slots.push(value);
    }
}

pub(super) fn describe(
    g: &Game,
    before: Value,
    funds: f64,
    stats: &Value,
    op: &str,
    slot: usize,
    shop_changed: bool,
    merges: (i64, i64),
) -> Res<Value> {
    let mut patch = holdings(g);
    patch
        .as_object_mut()
        .unwrap()
        .retain(|k, v| before[k] != *v);
    let mut observe = Vec::new();
    let mut reasons = Vec::new();
    let live = g.live.unwrap();
    if live.unknown_funds {
        observe.push("funds");
        reasons.push("random funds");
    } else if live.unknown_payout {
        observe.push("funds");
        reasons.push("missing paid bond tiers");
    } else {
        patch["funds"] = json!(g.funds as i64);
        patch["fundsDelta"] = json!((g.funds - funds) as i64);
    }
    if shop_changed {
        observe.push("shop");
        reasons.push("shop slots or upgrade price changed");
    }
    patch["freeRefreshes"] = json!(g.shop.free_refreshes);
    // A skipped random draw may allocate an additional item identity.
    if live.unknown_items == 0 && live.unknown_chess == 0 && live.unknown_rack.is_none() {
        patch["uidBase"] = json!(g.uid_seq);
    }
    patch["merges"] = json!({"chess":g.stats.merges-merges.0,"item":g.stats.item_merges-merges.1});
    patch["stats"] = counters(g);
    for key in ["extra", "counters"] {
        if !stats[key].is_object() {
            patch["stats"].as_object_mut().unwrap().remove(key);
        }
    }
    if g.live.unwrap().unknown_refresh {
        patch.as_object_mut().unwrap().remove("freeRefreshes");
        observe.push("freeRefreshes");
        reasons.push("random free refresh");
    }
    if op == "buy" {
        patch["soldSlot"] = json!(slot);
    }
    let retained = g.offers.first().is_some_and(|o| o.source == "live");
    let added: Vec<_> = g
        .offers
        .iter()
        .skip(usize::from(retained))
        .map(|o| json!({"source":o.source,"tier":o.tier,"picks":o.picks}))
        .collect();
    patch["rewards"] = json!({"consumed":op=="reward"&&!retained,"added":added});
    if op == "reward" {
        patch["takenSlot"] = json!(slot);
        if retained {
            patch["rewards"]["taken"] = json!(g.offers[0].taken);
        }
    }
    let mut result = json!({});
    if g.stats.merges > merges.0 {
        // Different clients can keep different tiles. Never expose a guessed
        // destination, including a guessed facing or owner for a summon.
        let tiles: Vec<_> = list(&before, "board")
            .iter()
            .filter(|piece| {
                text(piece, "kind") == Some("chess")
                    && g.find(piece["uid"].as_u64().unwrap() as u32).is_none()
            })
            .map(|p| json!([p["row"], p["col"]]))
            .collect();
        if tiles.len() > 1 {
            observe.push("board");
            reasons.push("ambiguous merge tile");
            result["boardSlots"] = json!(tiles);
            patch.as_object_mut().unwrap().remove("board");
        }
    }
    if live.unknown_command {
        observe.push("command");
        reasons.push("random command");
    }
    if let Some(i) = live.unknown_slot {
        result["shopSlots"] = json!([i]);
        observe.push("slots");
        reasons.push("random shop slot");
    }
    if live.unknown_chess > 0 {
        reasons.push("random operator grant");
        observe.push("hand");
        result["randomChess"] = json!(live.unknown_chess);
        let mut hand: Vec<_> = (0..g.hand.len())
            .rev()
            .filter(|&i| g.hand[i].is_none())
            .take(live.unknown_chess)
            .collect();
        let overflow = hand.len() < live.unknown_chess;
        let may_merge = |p: &crate::game::Piece| {
            p.kind == crate::game::Kind::Chess
                && (live.unknown_chess > 1 || g.completes_chess_merge(p.id))
        };
        hand.extend(
            g.hand
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.as_ref().filter(|p| may_merge(p)).map(|_| i)),
        );
        result["handSlots"] = json!(hand);
        let tiles: Vec<_> = g
            .board
            .v
            .iter()
            .filter(|(_, p)| may_merge(p))
            .map(|(pos, _)| json!([pos.0, pos.1]))
            .collect();
        if !tiles.is_empty() {
            observe.push("board");
            result["boardSlots"] = json!(tiles);
        }
        if overflow {
            observe.push("temp");
        }
    }
    let unknown = live.unknown_items;
    if let Some(slot) = live.unknown_rack {
        observe.push("temp");
        reasons.push("unread equipment");
        result["rackSlots"] = json!([slot]);
        patch.as_object_mut().unwrap().remove("merges");
    }
    if unknown > 0 {
        result["randomItems"] = json!(unknown);
        observe.push("temp");
        reasons.push("random equipment");
        // The same input can land in a vacancy or fuse with a loose/worn
        // copy. Only the affected cells are unread. Hidden overflow requires
        // a complete rack observation.
        let mut rack: Vec<_> = (0..TEMP_SIZE)
            .rev()
            .filter(|&i| g.temp[i].is_none())
            .take(unknown)
            .collect();
        if rack.len() == unknown && g.temp.len() == TEMP_SIZE {
            rack.extend(
                g.temp
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| p.as_ref().map(|_| i)),
            );
            result["rackSlots"] = json!(rack);
        }
        for (i, p) in g.hand.iter().enumerate() {
            if p.as_ref().is_some_and(|p| !p.items.is_empty()) {
                if !observe.contains(&"hand") {
                    observe.push("hand");
                }
                append_slot(&mut result, "handSlots", json!(i));
            }
        }
        for (pos, p) in &g.board.v {
            if !p.items.is_empty() {
                if !observe.contains(&"board") {
                    observe.push("board");
                }
                append_slot(&mut result, "boardSlots", json!([pos.0, pos.1]));
            }
        }
    }
    let unread_offer = g.has_item_merge_offer()
        && (live.unknown_rack.is_some()
            || unknown > 1
            || unknown > 0
                && (g.item_cards().iter().any(|p| g.completes_item_merge(p.id))
                    || g.all_chess()
                        .into_iter()
                        .filter_map(|uid| g.piece(uid))
                        .flat_map(|p| &p.items)
                        .any(|it| g.completes_item_merge(it.id))));
    if !added.is_empty() || (op == "reward" && !retained) || unread_offer {
        observe.push("rewardOffer");
        reasons.push("observe next offer");
    }
    if live.unknown_items > 0 || live.unknown_chess > 0 || live.unknown_rack.is_some() {
        for area in ["hand", "temp", "board"] {
            if observe.contains(&area) {
                patch.as_object_mut().unwrap().remove(area);
            }
        }
    }
    if !reasons.is_empty() {
        result["reason"] = json!(reasons.join(", "));
    }
    result["status"] = json!(if observe.is_empty() {
        "exact"
    } else {
        "partial"
    });
    result["observe"] = json!(observe);
    result["patch"] = patch;
    Ok(result)
}

pub(super) fn unknown_chess(g: &Game, op: &str, a: &Value, shop: &Value) -> Value {
    let mut result = uncertain(
        "random operator grant",
        &[
            "slots",
            "hand",
            "temp",
            "board",
            "rewardOffer",
            "freeRefreshes",
            "funds",
            "bonds",
            "upgradePrice",
            "uidBase",
            "stats",
        ],
    );
    result["patch"] = if op == "sell" {
        json!({"removedUid":a["uid"]})
    } else {
        json!({"frozen":false,"refreshCost": if int(shop,"freeRefreshes").unwrap_or(0)>0 {0} else {g.d.refresh_price() as i64}})
    };
    result
}

pub(super) fn random_draw(g: &Game, op: &str, a: &Value, session: bool, slot: usize) -> Value {
    let mut result = uncertain(
        "random grant or hidden pool",
        &["hand", "temp", "board", "funds", "shop"],
    );
    if session {
        result["draw"] = json!(true);
        result["observe"] = json!([
            "hand",
            "temp",
            "board",
            "funds",
            "slots",
            "freeRefreshes",
            "rewardOffer",
            "upgradePrice",
            "bonds",
            "command"
        ]);
        if op == "refresh" {
            result["patch"]["frozen"] = json!(false);
        }
        if op == "upgrade" {
            result["patch"]["level"] = json!(g.shop.level);
        }
    }
    if op == "buy" {
        result["patch"]["soldSlot"] = json!(slot);
    }
    if op == "sell" {
        result["patch"]["removedUid"] = a["uid"].clone();
    }
    if op == "reward" {
        result["patch"]["takenSlot"] = json!(slot);
    }
    result
}

pub(super) fn session_patch(
    g: &Game,
    req: &Value,
    op: &str,
    shop_action: bool,
    upgrade_price: f64,
    observe_slots: Option<&str>,
    result: &mut Value,
) {
    let own = &req["state"]["self"];
    let stats = &req["stats"];
    let shop = &own["shop"];
    // Even if a later draw is unknown, already allocated identities
    // cannot be issued again while the reader resolves the draw.
    if own["uidBase"].is_u64() {
        result["allocatedThrough"] = json!(g.uid_seq);
    }
    let patch = &mut result["patch"];
    if !own["uidBase"].is_u64() {
        patch.as_object_mut().unwrap().remove("uidBase");
    }
    if op == "upgrade"
        || (shop["upgradePrice"].is_number() && upgrade_price != g.shop.upgrade_price)
    {
        patch["upgradePrice"] = json!(g.shop.upgrade_price as i64);
    }
    if shop_action {
        patch["level"] = json!(g.shop.level);
        patch["frozen"] = json!(g.shop.frozen);
        if observe_slots.is_none() {
            patch["slots"] = Value::Array(shelf(g));
        }
    }
    for (key, source) in [("funds", own), ("level", shop), ("freeRefreshes", shop)] {
        if !source[key].is_number() {
            patch.as_object_mut().unwrap().remove(key);
        }
    }
    if !shop["slots"].is_array() {
        patch.as_object_mut().unwrap().remove("slots");
    }
    if patch.get("stats").is_some() {
        if let Some(effect) = g
            .command
            .as_ref()
            .and_then(|c| c.current_effect_id.as_deref())
        {
            if text(&own["command"], "effectId") != Some(effect) {
                patch["command"] = json!({"effectId":effect});
            }
        }
        if own["tacticUpgrades"].is_object() {
            patch["tacticUpgrades"] = tactics(g);
        }
        patch["stats"]["gold"] = json!(g.stats.gold as i64);
        patch["stats"]
            .as_object_mut()
            .unwrap()
            .retain(|k, _| stats.get(k).is_some_and(|v| !v.is_null()));
        patch["bonds"] = bonds(g);
    }
    if let Some(reason) = observe_slots {
        result["observe"]
            .as_array_mut()
            .unwrap()
            .push(json!("slots"));
        result["status"] = json!("partial");
        result["reason"] = json!(format!(
            "{reason}{}",
            text(result, "reason")
                .map(|r| format!(", {r}"))
                .unwrap_or_default()
        ));
    }
}
