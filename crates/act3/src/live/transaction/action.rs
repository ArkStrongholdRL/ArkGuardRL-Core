//! Execute the validated operation through the same Game methods as training.
use super::{flag, int, kind_id, list, num, offer_slots, text, Game, Kind, Offer, Res, TEMP_SIZE};
use serde_json::{json, Value};

/// Resolve physical addresses against the visible frame, never a hidden slot.
/// The rest of the action path is identical to an explicit UID request.
pub(in crate::live) fn resolve(g: &Game, own: &Value, action: &Value) -> Res<Value> {
    let op = text(action, "op").ok_or("missing op")?;
    let mut a = action.clone();
    for (field, key) in [
        ("from", if op == "equip" { "itemUid" } else { "uid" }),
        ("target", "targetUid"),
        ("sourceItem", "sourceItemUid"),
        ("consume", "consumeUid"),
    ] {
        let pos = &action[field];
        let Some(area) = text(pos, "area") else {
            continue;
        };
        let area = if area == "rack" { "temp" } else { area };
        if op == "command"
            && field == "target"
            && area == "board"
            && g.command_skill().and_then(|s| text(s, "targetType")) == Some("MAP_TILE")
        {
            a["target"] = json!({"row":pos["row"], "col":pos["col"]});
            continue;
        }
        let row = list(own, area);
        let i = match area {
            "board" => row
                .iter()
                .position(|p| p["row"] == pos["row"] && p["col"] == pos["col"]),
            "hand" | "temp" => pos["idx"]
                .as_u64()
                .or_else(|| pos["slot"].as_u64())
                .map(|n| n as usize),
            _ => None,
        }
        .ok_or("invalid physical position")?;
        let p = row
            .get(i)
            .filter(|v| v["uid"].is_u64())
            .ok_or("unobserved or empty position")?;
        if a.get(key).is_some_and(|id| id != &p["uid"]) {
            return Err("stale position".into());
        }
        if op == "command" && field == "target" {
            a["target"] = json!({"uid":p["uid"]});
        } else {
            a[key] = p["uid"].clone();
        }
        if op == "sell" && field == "from" {
            a["area"] = json!(area);
            a["slot"] = json!(i);
        }
    }
    Ok(a)
}

pub(super) fn execute(
    g: &mut Game,
    op: &str,
    a: &Value,
    session: bool,
    reward: &Value,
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
            match text(to, "area") {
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
                    let slot = to["idx"]
                        .as_u64()
                        .or_else(|| to["slot"].as_u64())
                        .ok_or("invalid hand index")?;
                    g.move_to_hand(id, slot as usize)?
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
            let slots = offer_slots(g.d, reward)?;
            let picks = int(reward, "picks").unwrap_or(1);
            let taken = int(reward, "taken").unwrap_or(0);
            if taken < 0 || taken >= picks || picks > slots.len() as i64 {
                return Err("invalid reward counters".into());
            }
            g.offers.push(Offer {
                tier: None,
                source: "live".into(),
                label: None,
                slots,
                picks: Some(picks),
                taken,
                due: i64::MAX,
            });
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
