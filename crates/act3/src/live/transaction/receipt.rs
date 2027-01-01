//! Compatibility receipts for the caller. Only the live Game supplies engine state.
use super::{int, list, text, Game, Res, TEMP_SIZE};
use super::{output, Screen};
use serde_json::{json, Value};

pub(super) fn uncertain(reason: &str, observe: &[&str]) -> Value {
    json!({"status":"partial","reason":reason,"observe":observe,"patch":{}})
}

pub(super) fn describe(
    g: &Game,
    before: &Value,
    funds: f64,
    stats: &Value,
    op: &str,
    slot: usize,
    shop_changed: bool,
    merges: (i64, i64),
    offers: usize,
    mut screen: Option<&mut Screen>,
    observe_slots: Option<&str>,
) -> Res<Value> {
    let mut result = json!({});
    let mut after = output::own(g);
    let mut patch = json!({});
    for key in ["hand", "temp", "board"] {
        if after[key] != before[key] {
            patch[key] = after[key].take();
        }
    }
    let shop_action = matches!(op, "refresh" | "freeze" | "upgrade");
    if shop_action
        && !patch.as_object().unwrap().is_empty()
        && ["hand", "temp", "board"]
            .iter()
            .flat_map(|a| list(before, a))
            .any(|p| list(p, "items").len() != list(p, "itemUids").len())
    {
        return Err("equipment identity needed by shop effect".into());
    }
    let known = |key: &str| screen.as_ref().is_none_or(|s| !s.needs.contains_key(&format!("/self/{key}")));
    let mut observe = Vec::new();
    let mut reasons = Vec::new();
    let live = g.live.unwrap();
    if live.unknown_funds {
        observe.push("funds");
        reasons.push("random funds");
    } else if live.unknown_payout {
        observe.push("funds");
        reasons.push("missing paid bond tiers");
    } else if !matches!(op, "prep" | "gain") && known("funds") {
        patch["funds"] = after["funds"].take();
        patch["fundsDelta"] = json!((g.funds - funds) as i64);
    }
    if shop_changed {
        observe.push("shop");
        reasons.push("shop slots or upgrade price changed");
    }
    if let Some(reason) = observe_slots {
        observe.push("slots");
        reasons.push(reason);
    }
    if live.unknown_refresh {
        observe.push("freeRefreshes");
        reasons.push("random free refresh");
    } else if op != "prep" && known("shop/freeRefreshes") {
        patch["freeRefreshes"] = after["shop"]["freeRefreshes"].take();
    }
    if known("uidBase") {
        if screen.is_some() {
            result["allocatedThrough"] = after["uidBase"].clone();
        }
        if live.unknown_items == 0 && live.unknown_chess == 0 && live.unknown_rack.is_none() {
            patch["uidBase"] = after["uidBase"].take();
        }
    }
    patch["merges"] = json!({"chess":g.stats.merges-merges.0,"item":g.stats.item_merges-merges.1});
    patch["stats"] = output::counters(g);
    patch["stats"].as_object_mut().unwrap().retain(|k, _| {
        if screen.is_some() {
            stats.get(k).is_some()
        } else {
            k != "gold" && (!matches!(k.as_str(), "extra" | "counters") || stats[k].is_object())
        }
    });
    if screen.is_some() {
        for k in ["bonds", "tacticUpgrades"] {
            patch[k] = after[k].take();
        }
        if before["command"]["effectId"] != after["command"]["effectId"] {
            patch["command"] = after["command"].take();
        }
        let shop = &mut after["shop"];
        if shop_action {
            patch["level"] = shop["level"].take();
            patch["frozen"] = shop["frozen"].take();
            if observe_slots.is_none() && known("shop/slots") {
                patch["slots"] = shop["slots"].take();
            }
        }
        if op != "prep"
            && known("shop/upgradePrice")
            && (op == "upgrade" || shop["upgradePrice"] != before["shop"]["upgradePrice"])
        {
            patch["upgradePrice"] = shop["upgradePrice"].take();
        }
    }
    if op == "buy" {
        patch["soldSlot"] = json!(slot);
    }
    let retained = g.offers.first().is_some_and(|o| o.source == "live");
    let added: Vec<_> =
        g.offers.iter().skip(offers - usize::from(op == "reward" && !retained)).map(output::summary).collect();
    patch["rewards"] = json!({"consumed":op=="reward"&&!retained,"added":added});
    if op == "reward" {
        patch["takenSlot"] = json!(slot);
        if retained {
            patch["rewards"]["taken"] = json!(g.offers[0].taken);
        }
    }
    // Each unknown is reported once, both as a receipt and a visibility constraint.
    let mut hand = vec![];
    let mut board = vec![];
    let mut rack = vec![];
    let mut overflow = false;
    // A shop reward can merge two deployed copies. Both old tiles must be read again.
    if op == "reward" && g.stats.merges > merges.0 {
        board = list(before, "board")
            .iter()
            .filter(|p| text(p, "kind") == Some("chess") && g.find(p["uid"].as_u64().unwrap() as u32).is_none())
            .map(|p| json!([p["row"], p["col"]]))
            .collect();
        if board.len() > 1 {
            reasons.push("reward merge tile");
        } else {
            board.clear();
        }
    }
    if live.unknown_command {
        observe.push("command");
        reasons.push("random command");
    }
    if live.unknown_chess > 0 {
        reasons.push("random operator grant");
        result["randomChess"] = json!(live.unknown_chess);
        hand.extend(
            (0..g.hand.len()).rev().filter(|&i| g.hand[i].is_none()).take(live.unknown_chess).map(|i| json!(i)),
        );
        overflow = hand.len() < live.unknown_chess;
    }
    if let Some(slot) = live.unknown_rack {
        reasons.push("unread equipment");
        rack.push(json!(slot));
        patch.as_object_mut().unwrap().remove("merges");
    }
    if live.unknown_items > 0 {
        result["randomItems"] = json!(live.unknown_items);
        reasons.push("random equipment");
        rack.extend((0..TEMP_SIZE).rev().filter(|&i| g.temp[i].is_none()).take(live.unknown_items).map(|i| json!(i)));
        overflow |= rack.len() < live.unknown_items || g.temp.len() > TEMP_SIZE;
        rack.extend((0..TEMP_SIZE).filter(|&i| g.temp[i].is_some()).map(|i| json!(i)));
    }
    // A random grant can fuse with a held operator or a worn item.
    let affected = |p: &super::Piece| {
        live.unknown_items > 0 && !p.items.is_empty()
            || live.unknown_chess > 0
                && p.kind == super::Kind::Chess
                && (live.unknown_chess > 1 || g.completes_chess_merge(p.id))
    };
    for (i, p) in g.hand.iter().enumerate() {
        if p.as_ref().is_some_and(affected) {
            hand.push(json!(i));
        }
    }
    for (pos, p) in &g.board.v {
        let tile = json!([pos.0, pos.1]);
        if affected(p) && !board.contains(&tile) {
            board.push(tile);
        }
    }
    if live.unknown_slot.is_some() {
        reasons.push("random shop slot");
    }
    if !added.is_empty() || (op == "reward" && !retained) || g.unread_item_offer() {
        observe.push("rewardOffer");
        reasons.push("observe next offer");
    }
    let reason = reasons.join(", ");
    if let Some(s) = screen.as_deref_mut() {
        for &key in &observe {
            if key == "rewardOffer" {
                if g.offers.first().is_some_and(|o| !o.slots.is_empty()) {
                    continue;
                }
                s.context["self"]["shop"]["rewardPending"] = json!(true);
            }
            s.invalidate(key, &reason);
        }
        if overflow {
            s.invalidate("temp", &reason);
        }
        if live.unknown_items + live.unknown_chess > 0 || live.unknown_rack.is_some() {
            s.invalidate("uidBase", &reason);
        }
    }
    if overflow {
        rack.clear();
    }
    let shelf = live.unknown_slot.into_iter().map(|i| json!(i)).collect();
    for (area, key, slots) in [
        ("hand", "handSlots", hand),
        ("board", "boardSlots", board),
        ("temp", "rackSlots", rack),
        ("slots", "shopSlots", shelf),
    ] {
        if slots.is_empty() && !(area == "temp" && overflow) {
            continue;
        }
        observe.push(area);
        patch.as_object_mut().unwrap().remove(area);
        if let Some(s) = screen.as_deref_mut() {
            let prefix = super::session::path(area);
            for slot in &slots {
                let index = if area == "board" { format!("{},{}", slot[0], slot[1]) } else { slot.to_string() };
                s.needs.insert(format!("{prefix}/{index}"), reason.clone());
            }
        }
        if !slots.is_empty() {
            result[key] = Value::Array(slots);
        }
    }
    if !reasons.is_empty() {
        result["reason"] = json!(reason);
    }
    result["status"] = json!(if observe.is_empty() { "exact" } else { "partial" });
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
    let mut result = uncertain("random grant or hidden pool", &["hand", "temp", "board", "funds", "shop"]);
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
