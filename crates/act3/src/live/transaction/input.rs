//! Restore observed identities and counters on the engine seat.
use super::{chess, int, list, num, receipt::uncertain, seat, text, Game, Res, Shared, TACTICS};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(in crate::live) fn restore_ids(g: &mut Game, own: &Value, shop_action: bool) -> Res<()> {
    // seat() normally assigns synthetic ids to attachments. A real return must
    // retain the original item (including any pending promotion in the caller).
    let mut ids = BTreeSet::new();
    let mut tiles = BTreeSet::new();
    for area in ["hand", "temp", "board"] {
        for v in list(own, area).iter().filter(|v| !v.is_null()) {
            if shop_action && super::flag(v, "occupied") && text(v, "id").is_none() {
                continue;
            }
            let uid = |v: &Value| {
                v.as_u64()
                    .filter(|n| (1..=1_000_000_000).contains(n))
                    .map(|n| n as u32)
                    .ok_or("invalid uid")
            };
            let id = uid(&v["uid"])?;
            if !ids.insert(id) {
                return Err("duplicate uid".into());
            }
            if area == "board" && !tiles.insert((int(v, "row"), int(v, "col"))) {
                return Err("duplicate tile".into());
            }
            let p = g.piece_mut(id).ok_or("missing piece")?;
            if let Some(meta) = v["meta"].as_object() {
                p.meta.extend(meta.clone());
            }
            let items = list(v, "itemUids");
            if p.items.len() != items.len() {
                if shop_action {
                    // Zero is reserved for an attachment the reader did not identify.
                    for item in &mut p.items {
                        item.uid = 0;
                    }
                    continue;
                }
                return Err("missing itemUids".into());
            }
            for (item, x) in p.items.iter_mut().zip(items) {
                item.uid = uid(x)?;
                if !ids.insert(item.uid) {
                    return Err("duplicate item uid".into());
                }
            }
        }
    }
    g.uid_seq = ids.last().copied().unwrap_or(0).max(
        int(own, "uidBase")
            .unwrap_or(0)
            .try_into()
            .map_err(|_| "uidBase")?,
    );
    if g.uid_seq > 1_000_000_000 {
        return Err("invalid uidBase".into());
    }
    Ok(())
}

pub(super) fn check_counters(
    g: &Game,
    stats: &Value,
    op: &str,
    target: &Value,
) -> Res<Option<Value>> {
    // A zero counter must be supplied explicitly by a caller starting a
    // fresh round/game. Missing history is not evidence of a first purchase.
    let buffs = g
        .band_meta_row()
        .map(|v| list(v, "buffs"))
        .unwrap_or_default();
    for buff in buffs {
        let need = match text(buff, "key") {
            Some(
                "refresh_shop_count_gain_coin_bond_char_chess" | "n_round_refresh_cnt_gain_coin",
            ) if op == "refresh" => {
                if int(stats, "refreshes").is_none() {
                    return Ok(Some(uncertain(
                        "missing refresh history",
                        &["stats.refreshes"],
                    )));
                }
                if text(buff, "key") == Some("n_round_refresh_cnt_gain_coin") {
                    continue;
                }
                if !stats["extra"].is_object() {
                    return Ok(Some(uncertain("missing grant history", &["stats.extra"])));
                }
                "counters"
            }
            Some("shop_up_bond_refresh_once" | "up_shop_next_refresh_must_present_bond_char")
                if matches!(op, "refresh" | "upgrade") =>
            {
                "counters"
            }
            Some("buy_bond_char_cnt_gain_equip") if op == "buy" => "counters",
            Some("gain_bond_cnt_shop_up_discount")
                if matches!(op, "buy" | "reward" | "upgrade" | "gain") =>
            {
                "counters"
            }
            Some("sell_char_swap_shop_char") if op == "sell" => "extra",
            Some(
                "promote_char_extra_award"
                | "promote_equip_extra_award"
                | "buy_bond_char_gain_coin"
                | "round_start_gain_coin_by_bond_char_chess_buy",
            ) if matches!(op, "buy" | "sell" | "reward" | "gain") => "extra",
            _ => continue,
        };
        if !stats[need].is_object() {
            return Ok(Some(uncertain(
                "missing command counters",
                &["hand", "temp", "board", "shop"],
            )));
        }
    }
    if !stats["counters"].is_object() && op != "sell" && text(target, "kind") == Some("chess") {
        let cid = chess(g.d, text(target, "id").ok_or("missing id")?)?;
        if g.d
            .ch(cid)
            .garrisons
            .iter()
            .filter_map(|k| g.d.garrison(k))
            .any(|r| {
                matches!(
                    r.effect_key.as_str(),
                    "SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT" | "SERVER_ADD_BOND_UPGRADE_LAYER"
                )
            })
        {
            return Ok(Some(uncertain(
                "missing gain history",
                &["hand", "board", "temp", "freeRefreshes"],
            )));
        }
    }
    Ok(None)
}

pub(super) fn restore_counters(g: &mut Game, stats: &Value) -> Res<()> {
    if let Some(extra) = stats["extra"].as_object() {
        for (key, value) in extra {
            let n = value
                .as_f64()
                .filter(|n| *n >= 0.)
                .ok_or("invalid round counter")?;
            g.rc.extra.retain(|(k, _)| k != key);
            g.rc.extra.push((key.clone(), n));
        }
    }
    if let Some(counters) = stats["counters"].as_object() {
        for (key, value) in counters {
            g.set_counter(key, value.as_f64().ok_or("invalid counter")?);
        }
    }
    Ok(())
}

pub(in crate::live) fn import<'d>(sh: &'d Shared, req: &Value) -> Res<Game<'d>> {
    let (mut game, _) = seat(sh, req)?;
    let g = &mut game;
    let own = &req["state"]["self"];
    let stats = &req["stats"];
    restore_ids(g, own, true)?;
    restore_counters(g, stats)?;
    g.stats.gold = num(stats, "gold").unwrap_or(0.);
    restore_observed(g, own, &Value::Null)?;
    Ok(game)
}

pub(in crate::live) fn restore_observed(g: &mut Game, own: &Value, stats: &Value) -> Res<()> {
    if stats.is_object() {
        super::restore_stats(g, stats);
        if stats["extra"].is_object() {
            g.rc.extra.clear();
        }
        if stats["counters"].is_object() {
            g.counters.clear();
        }
        restore_counters(g, stats)?;
        g.stats.gold = num(stats, "gold").unwrap_or(g.stats.gold);
    }
    if let Some(band) =
        text(own, "bandId").filter(|b| !b.is_empty() && Some(*b) != g.band_id.as_deref())
    {
        g.d.validate_band_identity(band)?;
        g.band_id = Some(band.into());
        g.sync_command();
    }
    if let Some(field) = text(own, "deployField") {
        g.live.as_mut().unwrap().right_half = field == "bossRight";
    }
    if let Some(n) = int(own, "deployCap") {
        g.deploy_cap_bonus = n - g.d.deploy_cap();
    }
    if let Some(n) = num(own, "funds") {
        g.funds = n;
    }
    if let Some(n) = num(own, "lp") {
        g.lp = n;
    }
    if own["commandMarks"].is_array() {
        g.command_marks = list(own, "commandMarks").to_vec();
    }
    for (kind, key) in TACTICS {
        if !own["tacticUpgrades"].is_object() {
            continue;
        }
        g.effects
            .retain(|e| e.get("key").and_then(Value::as_str) != Some(key));
        if let Some(n) = int(&own["tacticUpgrades"], kind).filter(|n| *n > 0) {
            let effect = json!({"id":key,"key":key,"battle":false,"counter":n});
            g.add_effect(effect.as_object().unwrap().clone());
        }
    }
    Ok(())
}
