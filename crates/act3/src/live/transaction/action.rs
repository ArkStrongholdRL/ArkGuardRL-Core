//! Execute the validated operation through the same Game methods as training.
use super::{flag, int, kind_id, list, num, text, Game, Kind, Res, TEMP_SIZE};
use serde_json::{json, Value};

fn area(pos: &Value) -> Option<&str> {
    text(pos, "area").or_else(|| (pos.get("row").is_some() && pos.get("col").is_some()).then_some("board"))
}

fn index(pos: &Value) -> Option<usize> {
    pos.get("slot").or_else(|| pos.get("idx"))?.as_u64()?.try_into().ok()
}

/// Translate only addresses. The UID and position forms share all Game rules.
pub(in crate::live) fn resolve(g: &Game, own: &Value, action: &Value) -> Res<Value> {
    let op = text(action, "op").ok_or("missing op")?;
    let mut a = action.clone();
    if matches!(op, "buy" | "reward") {
        let from = action.get("from").unwrap_or(action);
        let expected = if op == "buy" { "shop" } else { "reward" };
        if area(from).is_some_and(|k| k != expected) { return Err("invalid shelf".into()); }
        let slot = index(from).ok_or("missing slot")?;
        if a.get("slot").is_some_and(|v| v != slot as u64) { return Err("stale slot".into()); }
        a["slot"] = json!(slot);
    }
    for (field, key) in [
        ("from", if op == "equip" { "itemUid" } else { "uid" }),
        ("target", "targetUid"), ("sourceItem", "sourceItemUid"), ("consume", "consumeUid"),
    ] {
        if matches!(op, "buy" | "reward") && field == "from" { continue; }
        let pos = action.get(field).or_else(|| (field == "from" && op == "sell").then_some(action));
        let Some(pos) = pos else { continue; };
        if op == "command" && field == "target" {
            if matches!(area(pos), None | Some("shop")) {
                if area(pos).is_some() { a["target"] = json!({"slot":index(pos).ok_or("missing slot")?}); }
                continue;
            }
            if g.command_skill().and_then(|s| text(s, "targetType")) == Some("MAP_TILE") {
                a["target"] = json!({"row":pos["row"], "col":pos["col"]});
                continue;
            }
        }
        let (zone, i) = match area(pos) {
            Some("hand") => ("hand", index(pos)),
            Some("temp" | "rack") => ("temp", index(pos).filter(|&i| i < TEMP_SIZE)),
            Some("board") if pos.get("row").is_some() || pos.get("col").is_some() =>
                ("board", list(own, "board").iter().position(|p| p["row"] == pos["row"] && p["col"] == pos["col"])),
            Some("board") if op == "sell" && pos["uid"].is_u64() => ("board", index(pos)),
            None if op == "sell" && pos["uid"].is_u64() => ["hand", "board"].into_iter()
                .find_map(|k| list(own, k).iter().position(|p| p["uid"] == pos["uid"]).map(|i| (k, Some(i))))
                .ok_or("missing seller")?,
            _ => return Err("invalid physical position".into()),
        };
        let i = i.ok_or("invalid physical position")?;
        let uid = &own[zone][i]["uid"];
        if !uid.is_u64() || a.get(key).is_some_and(|id| id != uid) || pos.get("uid").is_some_and(|id| id != uid) {
            return Err("empty or stale position".into());
        }
        if op == "command" && field == "target" { a["target"] = json!({"uid":uid}); }
        else { a[key] = uid.clone(); }
        if op == "sell" && field == "from" { a["area"] = json!(zone); a["slot"] = json!(i); }
    }
    Ok(a)
}

pub(super) fn execute(
    g: &mut Game,
    op: &str,
    a: &Value,
    session: bool,
    target: &Value,
    slot: usize,
    price: Option<i64>,
) -> Res<()> {
    let uid = |key: &str| {
        a[key]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("invalid uid")
    };
    match op {
        "move" => {
            let to = &a["to"];
            let id = uid("uid")?;
            match area(to) {
                Some("board") => {
                    let coord = |k: &str| {
                        int(to, k)
                            .and_then(|n| i32::try_from(n).ok())
                            .ok_or("invalid tile")
                    };
                    let dir = text(a, "dir")
                        .and_then(crate::game::Dir::parse)
                        .ok_or("invalid direction")?;
                    g.move_to_board(id, coord("row")?, coord("col")?, dir)?;
                }
                Some("hand") => {
                    g.move_to_hand(id, index(to).ok_or("invalid hand index")?)?
                }
                _ => return Err("invalid destination".into()),
            }
        }
        "equip" => {
            let target = uid("targetUid")?;
            let mut replace = a
                .get("replaceSlot")
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or("invalid replacement slot")
                })
                .transpose()?;
            for key in ["replaceUid", "replace"] {
                if a.get(key).is_none() {
                    continue;
                }
                let old = uid(key)?;
                let i = g
                    .piece(target)
                    .and_then(|p| p.items.iter().position(|it| it.uid == old))
                    .ok_or("stale replacement uid")?;
                if replace.is_some_and(|slot| slot != i) {
                    return Err("replacement target differs".into());
                }
                replace = Some(i);
            }
            g.equip_replacing(uid("itemUid")?, target, replace)?;
        }
        "destroy" => {
            if !g.destroy_item(uid("uid")?) {
                return Err("unavailable item".into());
            }
        }
        "command" => {
            if a.get("effectId")
                .is_some_and(|id| g.command_skill().and_then(|s| s.get("effectId")) != Some(id))
                || num(a, "price").is_some_and(|n| n != g.command_cost())
            {
                return Err("stale command".into());
            }
            let empty = serde_json::json!({});
            let requested = a.get("target").unwrap_or(&empty);
            let target = g
                .command_targets()
                .into_iter()
                .find(|t| &t.json() == requested)
                .ok_or("unavailable command target")?;
            if !g.use_command(target) {
                return Err("unavailable command".into());
            }
        }
        "choice" => {
            let card = &a["card"];
            let id = text(card, "id").ok_or("missing choice id")?;
            if text(card, "kind") != Some("tactic") || g.d.rec("effects", id).is_none() {
                return Err("unknown choice".into());
            }
            g.apply_card(card);
        }
        "prep" => {
            g.finish_round_start();
            g.enter_prep();
        }
        "gain" => {
            let grants = list(a, "grants");
            let source = match text(a, "source") {
                Some("prep") => "prep",
                Some("choice") => "choice",
                _ => return Err("unknown grant source".into()),
            };
            for grant in grants {
                let (kind, id) = kind_id(g.d, grant)?;
                let uid = match kind {
                    Kind::Chess => g.acquire_chess(id, source, false, false),
                    Kind::Item => g.acquire_item(id, source, false, false, false, true),
                    _ => return Err("expected observed operators or items".into()),
                }
                .ok_or("cannot apply observed grant")?;
                if let Some(index) = grant.get("slot") {
                    let slot = index.as_u64().ok_or("invalid grant slot")? as usize;
                    let row = if kind == Kind::Item {
                        &g.temp[..]
                    } else {
                        &g.hand[..]
                    };
                    let piece = row
                        .get(slot)
                        .and_then(Option::as_ref)
                        .filter(|p| p.uid == uid)
                        .ok_or("grant position differs")?;
                    if kind == Kind::Item
                        && grant["golden"]
                            .as_bool()
                            .is_some_and(|gold| g.d.it(piece.id).is_golden != gold)
                    {
                        return Err("grant variant differs".into());
                    }
                }
            }
        }
        "refresh" => {
            let cost = if g.shop.free_refreshes > 0 {
                0.
            } else {
                g.d.refresh_price()
            };
            if num(a, "price").is_some_and(|p| p != cost) {
                return Err("stale refresh quote".into());
            }
            g.refresh()?;
        }
        "freeze" => g.freeze()?,
        "upgrade" => {
            if num(a, "price").is_some_and(|p| p != g.shop.upgrade_price) {
                return Err("stale upgrade quote".into());
            }
            g.level_up()?;
        }
        "sell" => {
            if (!session || a.get("uid").is_some()) && a["uid"] != target["uid"] {
                return Err("stale sale uid".into());
            }
            let uid = target["uid"].as_u64().ok_or("missing seller")? as u32;
            if !(session && flag(a, "estimated"))
                && price.is_some_and(|quote| {
                    g.piece(uid)
                        .is_none_or(|p| g.sell_price_of(p) != quote as f64)
                })
            {
                return Err("sale quote differs".into());
            }
            g.sell(uid)?;
        }
        "reward" => {
            if price.is_some_and(|n| n != 0)
                || (!target["price"].is_null() && int(target, "price") != Some(0))
            {
                return Err("not a free choice".into());
            }
            // The source is consumed before the chosen recruit can merge
            // and return worn equipment to the newly freed rack slot.
            if session && a.get("sourceItemUid").is_some() {
                let uid = uid("sourceItemUid")?;
                if !g
                    .temp
                    .iter()
                    .take(TEMP_SIZE)
                    .flatten()
                    .any(|p| p.uid == uid && p.kind == Kind::Item)
                    || !g.destroy_piece(uid)
                {
                    return Err("unavailable reward source".into());
                }
            }
            if session && a.get("consumeUid").is_some() {
                let uid = uid("consumeUid")?;
                if !g.piece(uid).is_some_and(|p| p.kind == Kind::Chess) || !g.destroy_piece(uid) {
                    return Err("unavailable sacrifice target".into());
                }
            }
            g.pick_reward(slot)?;
        }
        _ => g.buy(slot)?,
    }
    Ok(())
}
