//! Execute the validated operation through the same Game methods as training.
use super::{flag, int, kind_id, list, num, offer_slots, text, Game, Kind, Offer, Res, TEMP_SIZE};
use serde_json::Value;

pub(super) fn execute(
    g: &mut Game,
    op: &str,
    a: &Value,
    session: bool,
    reward: &Value,
    target: &Value,
    slot: usize,
    price: i64,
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
                    g.move_to_hand(id, to["idx"].as_u64().ok_or("invalid hand index")? as usize)?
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
                    Kind::Chess if grants.len() == 1 => g.acquire_chess(id, source, false, false),
                    Kind::Item => g.acquire_item(id, source, false, false, false, true),
                    _ => return Err("expected one operator or a batch of items".into()),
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
            if a["uid"] != target["uid"] {
                return Err("stale sale uid".into());
            }
            let uid = target["uid"].as_u64().unwrap() as u32;
            if !(session && flag(a, "estimated"))
                && g.sell_price_of(g.piece(uid).ok_or("missing sale piece")?) != price as f64
            {
                return Err("sale quote differs".into());
            }
            g.sell(uid)?;
        }
        "reward" => {
            if price != 0 || (!target["price"].is_null() && int(target, "price") != Some(0)) {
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
            if let Some(uid) = a.get("sourceItemUid").filter(|_| session) {
                let uid = uid
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("invalid reward source uid")?;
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
            if let Some(uid) = a.get("consumeUid").filter(|_| session) {
                let uid = uid
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("invalid sacrifice uid")?;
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
