//! One action path for the standalone API and live Game. Screen observations
//! enter at import. The compatibility patch is output only.
use super::*;

mod action;
mod input;
mod output;
mod receipt;

pub(super) use action::resolve;
pub(super) use input::{import, restore_ids, restore_observed};
pub(super) use output::{command, export};
use receipt::uncertain;

pub(super) const VERSION: &str = "act3autochess@V3_1_2";
const TACTICS: [(&str, &str); 2] = [
    ("chess", "effect:builtin_next_buy_elite"),
    ("item", "effect:builtin_next_buy_golden_item"),
];

fn streams(g: &Game) -> [u32; 6] {
    [
        &g.rng_setup,
        &g.rng_shop,
        &g.rng_meta,
        &g.rng_draft,
        &g.rng_waves,
        &g.rng_bots,
    ]
    .map(|r| r.state())
}

fn project(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    run(sh, req, None).map(|(receipt, _)| receipt)
}

/// The caller owns the candidate and publishes it only after successful
/// validation. A rejection or an unobservable draw cannot mutate the seat.
pub(super) fn run<'d>(
    sh: &'d Shared,
    req: &Value,
    candidate: Option<&mut Game<'d>>,
) -> Res<(Value, bool)> {
    let unavailable = |receipt| Ok((receipt, false));
    let session = candidate.is_some();
    let state = &req["state"];
    let own = &state["self"];
    let shop = &own["shop"];
    let a = &req["action"];
    let op = text(a, "op").ok_or("missing op")?;
    let shop_action = session && matches!(op, "refresh" | "freeze" | "upgrade");
    let gain = session && op == "gain";
    let direct = session
        && matches!(
            op,
            "move" | "equip" | "destroy" | "command" | "prep" | "choice"
        );
    let mode = sh.d.mode_id.as_str();
    if !sh.d.config["modes"][mode].is_object()
        || text(&state["config"], "modeId").is_some_and(|s| s != mode)
        || text(req, "version") != Some(VERSION)
        || text(&sh.d.config["version"], "id") != Some(VERSION)
    {
        return Err("unsupported mode or data version".into());
    }
    if !direct && !shop_action && !gain && !matches!(op, "buy" | "sell" | "reward") {
        return Err("unsupported action".into());
    }
    if !int(&state["match"], "round").is_some_and(|r| sh.d.supports_round(r))
        || int(shop, "level").is_some_and(|l| !(1..=sh.d.max_shop_level()).contains(&l))
        || !session
            && (int(shop, "level").is_none()
                || !int(own, "funds").is_some_and(|n| n >= 0)
                || !int(shop, "freeRefreshes").is_some_and(|n| n >= 0)
                || list(own, "hand").len() != HAND_SIZE
                || list(own, "temp").len() < TEMP_SIZE
                || !own["board"].is_array())
    {
        return unavailable(uncertain(
            "incomplete seat",
            &["hand", "temp", "board", "shop", "funds"],
        ));
    }
    let reward = &shop["rewardOffer"];
    if (shop_action || op == "command") && (reward.is_object() || flag(shop, "rewardPending")) {
        return Err("outstanding reward".into());
    }
    let price = int(a, "price").filter(|n| *n >= 0);
    let (target, slot) = if gain {
        (list(a, "grants").first().ok_or("empty observed grant")?, 0)
    } else if shop_action || direct {
        (&Value::Null, 0)
    } else {
        let slot = a["slot"].as_u64().ok_or("missing slot")? as usize;
        if price.is_none() && (!session || a.get("price").is_some()) {
            return Err("invalid price".into());
        }
        let row = if op == "sell" {
            let area = text(a, "area").ok_or("missing sale area")?;
            if !matches!(area, "board" | "hand") {
                return Err("invalid sale area".into());
            }
            list(own, area)
        } else if op == "reward" {
            list(reward, "slots")
        } else {
            list(shop, "slots")
        };
        let target = row.get(slot).ok_or("slot out of range")?;
        let id = text(target, "id").ok_or("missing target id")?;
        if (!session || a.get("id").is_some()) && text(a, "id") != Some(id)
            || flag(target, "sold")
            || !matches!(text(target, "kind"), Some("chess" | "item"))
        {
            return Err("stale or unavailable target".into());
        }
        if op == "buy"
            && (!int(target, "price")
                .is_some_and(|n| n >= 0 && price.is_none_or(|quote| quote == n))
                || reward.is_object()
                || flag(shop, "rewardPending"))
        {
            return Err("stale price or outstanding reward".into());
        }
        (target, slot)
    };
    if !session
        && ["hand", "temp", "board"]
            .iter()
            .flat_map(|k| list(own, k))
            .any(|p| {
                !p.is_null()
                    && (!p["uid"]
                        .as_u64()
                        .is_some_and(|n| (1..=1_000_000_000).contains(&n))
                        || (!shop_action && list(p, "items").len() != list(p, "itemUids").len()))
            })
    {
        return unavailable(uncertain(
            "missing piece or equipment identity",
            &["hand", "temp", "board"],
        ));
    }
    // seat validates the mode-legal identity and restores the current command.
    // Full-chain compatibility is required only for opening a simulation.
    let mut standalone;
    let g = if let Some(game) = candidate {
        if let Some(st) = game.diy.as_deref() {
            crate::diy::restore_view(st);
        }
        game
    } else {
        standalone = seat(sh, req)?.0;
        input::restore_ids(&mut standalone, own, false)?;
        input::restore_counters(&mut standalone, &req["stats"])?;
        &mut standalone
    };
    if let Err(reason) = g.validate_trade_buffs() {
        return unavailable(uncertain(
            &reason,
            &["hand", "temp", "board", "shop", "funds"],
        ));
    }
    let live = g.live.unwrap();
    g.live = Some(LiveView {
        projecting: true,
        unread_carrier: list(own, "hand")
            .iter()
            .any(|p| flag(p, "occupied") && text(p, "id").is_none()),
        right_half: live.right_half,
        enemy_scale: live.enemy_scale,
        enemy_attack: live.enemy_attack,
        ..Default::default()
    });
    if g.bond_choice.as_ref().is_some_and(|v| v.1.is_none()) {
        return unavailable(uncertain("bond choice unresolved", &["bonds"]));
    }
    let stats = &req["stats"];
    if session
        && text(g.command_skill().unwrap_or(&Value::Null), "unlockType")
            == Some("band_skill_load_by_coin_cost")
        && num(stats, "gold").is_none()
        && matches!(op, "buy" | "upgrade" | "refresh")
    {
        return unavailable(uncertain("missing cumulative spend", &["stats.gold"]));
    }
    if let Some(partial) = input::check_counters(g, stats, op, target)? {
        return unavailable(partial);
    }
    // The dialog is external. It supplies the next offer, including
    // remaining picks. Only newly generated offers belong in this receipt.
    g.offers.clear();
    let merges = (g.stats.merges, g.stats.item_merges);
    let before = output::holdings(g);
    let funds = g.funds;
    let rng = streams(g);
    // soldSlot already describes the ordinary purchase. Detect every other
    // change, including a forced swap that needs no random draw.
    let old_layout = g.shop.layout;
    let upgrade_price = g.shop.upgrade_price;
    let mut expected_shop = g.shop.slots.clone();
    if op == "buy" {
        if let Some(Some(card)) = expected_shop.get_mut(slot) {
            card.sold = true;
        }
    }

    action::execute(g, op, a, session, reward, target, slot, price)?;

    // A trade can unlock a different command.
    if let Err(reason) = g.validate_trade_buffs() {
        return unavailable(uncertain(
            &reason,
            &["hand", "temp", "board", "shop", "funds"],
        ));
    }
    if gain {
        g.funds = funds;
    }
    if !session && g.live.unwrap().unknown_chess > 0 {
        return unavailable(receipt::unknown_chess(g, op, a, shop));
    }
    if streams(g) != rng {
        if gain {
            return unavailable(uncertain(
                "unresolved grant effects",
                &["hand", "temp", "board"],
            ));
        }
        return unavailable(receipt::random_draw(g, op, a, session, slot));
    }
    if shop_action
        && before != output::holdings(g)
        && ["hand", "board", "temp"]
            .iter()
            .flat_map(|k| list(own, k))
            .any(|p| list(p, "items").len() != list(p, "itemUids").len())
    {
        return unavailable(uncertain(
            "equipment identity needed by shop effect",
            &["hand", "board", "temp"],
        ));
    }
    let mut result = receipt::describe(
        g,
        before,
        funds,
        stats,
        op,
        slot,
        if session {
            !shop_action && g.shop.slots != expected_shop
        } else {
            g.shop.slots != expected_shop || g.shop.upgrade_price != upgrade_price
        },
        merges,
    )?;
    if session {
        // Harness numbers chess first and equipment last. Expansion keeps
        // existing cards at their screen coordinates. The new empty cell takes
        // the old equipment index in screen order (last in Harness order).
        let expanded = op == "upgrade" && g.shop.slots.len() != expected_shop.len();
        let mapped = expanded
            && old_layout == Some((expected_shop.len().saturating_sub(1), 1))
            && g.shop.layout == Some((expected_shop.len(), 1))
            && g.shop.slots.len() == expected_shop.len() + 1
            && !expected_shop.is_empty()
            && g.shop.slots[expected_shop.len() - 1].is_none();
        let observe_slots = match op {
            "refresh" => Some("refresh draw"),
            _ if g.live.unwrap().unknown_shop => Some("random shelf"),
            "upgrade" if expanded && !mapped => Some("unknown shop layout"),
            _ => None,
        };
        if shop_action && observe_slots.is_none() && mapped {
            // The live seat and subsequent requests use device order.
            g.shop.slots.rotate_right(1);
        }
        if g.live.unwrap().unknown_shop {
            g.shop.slots.fill(None);
        } else if let Some(slot) = g.live.unwrap().unknown_slot {
            if let Some(card) = g.shop.slots.get_mut(slot) {
                *card = None;
            }
        }
        receipt::session_patch(
            g,
            req,
            op,
            shop_action,
            upgrade_price,
            observe_slots,
            &mut result,
        );
    }
    // An unrelated action never settles an earlier screen draw.
    if !gain {
        let current = g.live.as_mut().unwrap();
        current.unknown_items += live.unknown_items;
        current.unknown_chess += live.unknown_chess;
    }
    Ok((result, true))
}

pub fn transaction(sh: &Shared, req: &Value) -> Res<Value> {
    Ok(project(sh, req).unwrap_or_else(
        |reason| json!({"status":"rejected","reason":reason,"patch":{},"observe":[]}),
    ))
}

#[test]
fn sargon_discount_alone_invalidates_shop() {
    let sh = Shared::load_mode(None, "mode_single_20");
    let id = "chess_char_1_02_a";
    let mut req = json!({
        "version": VERSION,
        "state": {
            "match": {"round": 1, "stageId": "act3autochess_m09"},
            "self": {
                "bandId": "band_sargon", "funds": 10, "lp": 24,
                "hand": vec![Value::Null; HAND_SIZE], "board": [], "temp": vec![Value::Null; TEMP_SIZE],
                "shop": {"level": 3, "upgradePrice": 6, "freeRefreshes": 0,
                         "slots": [{"kind": "chess", "id": id, "price": 2}]}
            }
        },
        "action": {"op": "buy", "slot": 0, "id": id, "price": 2},
        "stats": {"counters": {"command:discount": 1}, "extra": {}}
    });
    let ordinary = project(&sh, &req).unwrap();
    assert_eq!(ordinary["status"], "exact", "{ordinary}");
    req["stats"]["counters"]["command:discount"] = json!(2);
    let discounted = project(&sh, &req).unwrap();
    assert_eq!(discounted["status"], "partial", "{discounted}");
    assert_eq!(discounted["observe"], json!(["shop"]));
    assert_eq!(discounted["patch"]["soldSlot"], 0);
}
