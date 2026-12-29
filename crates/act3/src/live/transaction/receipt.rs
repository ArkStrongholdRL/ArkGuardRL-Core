//! Compatibility receipts for the caller. Only the live Game supplies engine state.
use super::output::{bonds, counters, holdings, shelf, tactics};
use super::{int, list, text, Game, Res, TEMP_SIZE};
use serde_json::{json, Value};

pub(super) fn uncertain(reason: &str, observe: &[&str]) -> Value {
    json!({"status":"partial","reason":reason,"observe":observe,"patch":{}})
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
    if g.live.unwrap().unknown_payout {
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
    if g.live.unwrap().unknown_items == 0 {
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
    let unknown = g.live.unwrap().unknown_items;
    if unknown > 0 {
        observe.push("temp");
        reasons.push("random equipment");
        // A draw may fuse with an existing item. Only narrow a single draw
        // when no equipped, visible or overflow item can participate.
        if unknown == 1
            && g.temp.iter().all(Option::is_none)
            && g.board
                .v
                .iter()
                .map(|(_, p)| p)
                .chain(g.hand.iter().flatten())
                .all(|p| p.items.is_empty())
        {
            result["rackSlots"] = json!([TEMP_SIZE - 1]);
        } else {
            // A worn copy can be consumed outside the ambiguous merge tiles.
            result.as_object_mut().unwrap().remove("boardSlots");
            // A draw can consume loose or worn copies. The resulting merges
            // can in turn allocate identities and enqueue commander rewards.
            for area in ["hand", "board"] {
                let worn = list(&before, area)
                    .iter()
                    .chain(list(&patch, area))
                    .any(|p| !list(p, "items").is_empty());
                if (worn || patch.get(area).is_some()) && !observe.contains(&area) {
                    observe.push(area);
                }
            }
            patch.as_object_mut().unwrap().retain(|k, _| {
                matches!(
                    k.as_str(),
                    "soldSlot" | "takenSlot" | "funds" | "fundsDelta"
                )
            });
            observe.extend(["rewardOffer", "freeRefreshes"]);
        }
    }
    if (!added.is_empty() || (op == "reward" && !retained)) && !observe.contains(&"rewardOffer") {
        observe.push("rewardOffer");
        reasons.push("observe next offer");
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
