//! Restore observed identities and counters on the engine seat.
use super::{chess, int, list, num, receipt::uncertain, text, Game, Res, TACTICS};
use serde_json::{json, Value};

pub(super) fn check_counters(g: &Game, stats: &Value, op: &str, target: &Value) -> Res<Option<Value>> {
    // A zero counter must be supplied explicitly by a caller starting a
    // fresh round/game. Missing history is not evidence of a first purchase.
    let buffs = g.band_meta_row().map(|v| list(v, "buffs")).unwrap_or_default();
    for buff in buffs {
        let need = match text(buff, "key") {
            Some("refresh_shop_count_gain_coin_bond_char_chess" | "n_round_refresh_cnt_gain_coin")
                if op == "refresh" =>
            {
                if int(stats, "refreshes").is_none() {
                    return Ok(Some(uncertain("missing refresh history", &["stats.refreshes"])));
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
            Some("gain_bond_cnt_shop_up_discount") if matches!(op, "buy" | "reward" | "upgrade" | "gain") => "counters",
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
            return Ok(Some(uncertain("missing command counters", &["hand", "temp", "board", "shop"])));
        }
    }
    if !stats["counters"].is_object() && op != "sell" && text(target, "kind") == Some("chess") {
        let cid = chess(g.d, text(target, "id").ok_or("missing id")?)?;
        if g.d.ch(cid).garrisons.iter().filter_map(|k| g.d.garrison(k)).any(|r| {
            matches!(r.effect_key.as_str(), "SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT" | "SERVER_ADD_BOND_UPGRADE_LAYER")
        }) {
            return Ok(Some(uncertain("missing gain history", &["hand", "board", "temp", "freeRefreshes"])));
        }
    }
    Ok(None)
}

fn restore_counters(g: &mut Game, stats: &Value) -> Res<()> {
    if let Some(extra) = stats["extra"].as_object() {
        g.rc.extra.clear();
        for (key, value) in extra {
            let n = value.as_f64().filter(|n| *n >= 0.).ok_or("invalid round counter")?;
            g.rc.extra.push((key.clone(), n));
        }
    }
    if let Some(counters) = stats["counters"].as_object() {
        g.counters.clear();
        for (key, value) in counters {
            if key == crate::band::DISCOUNTS && value.is_array() {
                g.counters.insert(key.clone(), value.clone());
            } else {
                g.set_counter(key, value.as_f64().ok_or("invalid counter")?);
            }
        }
    }
    Ok(())
}

pub(in crate::live) fn restore_observed(g: &mut Game, own: &Value, stats: &Value) -> Res<()> {
    if stats.is_object() {
        super::restore_stats(g, stats);
        restore_counters(g, stats)?;
        g.stats.gold = num(stats, "gold").unwrap_or(g.stats.gold);
    }
    if let Some(band) = text(own, "bandId").filter(|b| !b.is_empty() && Some(*b) != g.band_id.as_deref()) {
        g.d.validate_band_identity(band)?;
        g.band_id = Some(band.into());
        g.sync_command();
    }
    if own["bonds"].is_array() {
        super::super::import::restore_bonds(g, own);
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
        g.effects.retain(|e| e.get("key").and_then(Value::as_str) != Some(key));
        if let Some(n) = int(&own["tacticUpgrades"], kind).filter(|n| *n > 0) {
            let effect = json!({"id":key,"key":key,"battle":false,"counter":n});
            g.add_effect(effect.as_object().unwrap().clone());
        }
    }
    // The observed bonds, funds and counters must be in place for price probes.
    super::restore_shop(g, &own["shop"])
}
