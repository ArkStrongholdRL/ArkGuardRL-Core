//! Check indirect dispatches that a recognized commander buff can still miss.
//! Validation covers references and handler selection. Battle parity needs a replay.
use super::registry::{self, Action, BattleRule, Mark, Passive, Rule};
use super::{buffs, params_of, st, Params};
use crate::data::Data;
use crate::ev::Hook;
use serde_json::Value;

pub(super) fn validate(d: &Data, buff: &Value, rule: Rule) -> Result<(), String> {
    let p = Params(buff);
    match rule {
        Rule::Action(action @ (Action::MarkChess | Action::MarkTile | Action::MarkItem)) => {
            if matches!(action, Action::MarkChess) {
                if let Some(cond) = p.text("cond").filter(|c| *c != "gold") {
                    return Err(format!("unknown mark condition {cond}"));
                }
            }
            let tag = required(p, "tag")?;
            for nested in effect_buffs(d, tag)? {
                if mark_target(nested) != Some(action) {
                    return Err(format!(
                        "tag {tag} cannot apply {} ({}) to this target",
                        st(nested, "key").unwrap_or("<missing>"),
                        battle_key(nested).unwrap_or("no bbStr.key")
                    ));
                }
            }
        }
        Rule::Action(Action::Chest) => {
            let id = required(p, "enemy_id")?;
            // install_chest is a device special case, not a generic enemy spawn.
            if id != "enemy_9038_achest" || d.rec("enemies", id).is_none() {
                return Err(format!("unsupported chest enemy_id {id}"));
            }
        }
        Rule::Action(Action::Trigger | Action::ExtraTrigger) => {
            let event = required(p, "event")?;
            if matches!(Hook::of_garrison_event(event), None | Some(Hook::Price)) {
                return Err(format!("cannot trigger garrison event {event}"));
            }
        }
        Rule::Passive(Passive::Draft) => {
            let choice = required(p, "choice_event")?;
            if !matches!(choice, "skill_change_1" | "skill_change_2") {
                return Err(format!("unknown command draft {choice}"));
            }
        }
        Rule::Action(Action::RefreshBond | Action::GrantByBond | Action::ReplaceByBond)
        | Rule::Passive(
            Passive::PeriodicGrant
            | Passive::BuyCost
            | Passive::LevelDiscount
            | Passive::BuyPrice
            | Passive::BuyIncome
            | Passive::BuyReward
            | Passive::LevelRefresh
            | Passive::RefreshGrant,
        ) => {
            validate_bond(d, required(p, "bond")?)?;
        }
        Rule::Passive(Passive::GrantChess) => {
            let id = p
                .text("chess")
                .or_else(|| p.text("chess_id"))
                .ok_or("missing chess or chess_id")?;
            if d.iid(id).is_none() && d.cid(id).is_none() {
                return Err(format!("unknown chess or item {id}"));
            }
        }
        Rule::Passive(Passive::GrantFromPool) => {
            let id = required(p, "pool")?;
            let kind = d
                .rec("choices", "pools")
                .and_then(|pools| pools.get(id))
                .and_then(|pool| st(pool, "kind"));
            if !matches!(kind, Some("chess" | "equip")) {
                return Err(format!("unknown or unsupported reward pool {id}"));
            }
        }
        Rule::Battle(BattleRule::ReplaceEnemies) => {
            for id in required(p, "enemylist")?.split(',').map(str::trim) {
                if d.rec("enemies", id).is_none() {
                    return Err(format!("unknown replacement enemy {id:?}"));
                }
            }
        }
        Rule::Battle(BattleRule::GlobalBuff) => match battle_key(buff) {
            Some(
                "attr_common_global_buff"
                | "act1autochess_band2_buff"
                | "act1autochess_band15_buff"
                | "act1autochess_band16_buff"
                | "act1autochess_band17_buff"
                | "act1autochess_band19_buff"
                | "act2autochess_band3_buff",
            ) => {}
            Some("act1autochess_band13_buff") => validate_bond(d, required(p, "bond_id")?)?,
            key => {
                return Err(format!(
                    "unsupported global bbStr.key {}",
                    key.unwrap_or("<missing>")
                ))
            }
        },
        Rule::Battle(BattleRule::ReplaceBond) => validate_replacements(d, buff)?,
        Rule::Battle(BattleRule::Map) => validate_map(d, buff)?,
        _ => {}
    }
    Ok(())
}

fn required<'a>(p: Params<'a>, field: &str) -> Result<&'a str, String> {
    p.text(field).ok_or_else(|| format!("missing {field}"))
}

fn validate_bond(d: &Data, id: &str) -> Result<(), String> {
    d.bid(id)
        .map(|_| ())
        .ok_or_else(|| format!("unknown bond {id}"))
}

fn effect_buffs<'a>(d: &'a Data, id: &str) -> Result<&'a [Value], String> {
    d.rec("effects", id)
        .map(buffs)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| format!("missing or empty effect {id}"))
}

// sim/content/misc.rs reads the selector from bbStr, not from the merged parameters.
fn battle_key(buff: &Value) -> Option<&str> {
    st(buff.get("bbStr")?, "key")
}

/// Tags name effects, so several IDs can share one handler with different values.
fn mark_target(buff: &Value) -> Option<Action> {
    match (registry::mark(buff)?, battle_key(buff)) {
        (Mark::Upgrade, None) => Some(Action::MarkChess),
        (Mark::ShareItems, None) => Some(Action::MarkItem),
        (
            Mark::Buff,
            Some(
                "act3autochess_band12_buff"
                | "act1autochess_band17_buff"
                | "act3autochess_band22_buff",
            ),
        ) => Some(Action::MarkChess),
        (Mark::Buff, Some("act3autochess_band19_buff")) => Some(Action::MarkTile),
        _ => None,
    }
}

fn validate_replacements(d: &Data, buff: &Value) -> Result<(), String> {
    // The core bond dispatcher falls back by bond ID for unknown effect IDs.
    // Check the actual direction, since reversing a swap can silently do nothing.
    let pairs = params_of(buff);
    if pairs.is_empty() {
        return Err("empty bond replacement".into());
    }
    for (source, target) in pairs {
        let dest = target
            .as_str()
            .ok_or_else(|| format!("invalid replacement for {source}"))?;
        let known = matches!(
            (source.as_str(), dest),
            ("bondeffect_yan_2", "bondeffect_yan")
                | ("bondeffect_sargon_2", "bondeffect_sargon")
                | ("bondeffect_kazimierz_2", "bondeffect_kazimierz")
                | ("bondeffect_egir", "bondeffect_egir_2")
                | ("bondeffect_victoria", "bondeffect_victoria_2")
                | ("bondeffect_kjerag", "bondeffect_kjerag_2")
                | ("bondeffect_siracusa", "bondeffect_siracusa_2")
        );
        if !known
            || !d
                .bonds
                .iter()
                .any(|b| st(&b.raw, "effectId") == Some(source.as_str()))
        {
            return Err(format!("unsupported bond replacement {source} -> {dest}"));
        }
        effect_buffs(d, dest)?;
    }
    Ok(())
}

fn validate_map(d: &Data, buff: &Value) -> Result<(), String> {
    // Only Touch's two medic kits are wired. Map device toggles need a separate round-start hook.
    let cond = required(Params(buff), "common_condition")?;
    if !matches!(
        cond,
        "condition_golden_chess_ge" | "condition_golden_chess_le"
    ) {
        return Err(format!("unsupported map condition {cond}"));
    }
    let mut enabled = false;
    for (alias, value) in params_of(buff) {
        let Some((token, _)) = alias.split_once('#') else {
            continue;
        };
        if !matches!(token, "char_605_cmedic" | "char_613_acmedc")
            || !d.token_ix.contains_key(token)
        {
            return Err(format!("unsupported map alias {alias}"));
        }
        enabled |= crate::effects::bnum(Some(&value), 0.0) > 0.0;
    }
    if !enabled {
        return Err("no enabled map character".into());
    }
    Ok(())
}

#[test]
fn tag_dispatch_uses_the_nested_handler_and_target() {
    use serde_json::json;
    let mut buff =
        json!({"key": "env_gbuff_new_with_verify", "bbStr": {"key": "act3autochess_band19_buff"}});
    assert_eq!(mark_target(&buff), Some(Action::MarkTile));
    buff["bbStr"]["key"] = json!("act1autochess_band17_buff");
    assert_eq!(mark_target(&buff), Some(Action::MarkChess));
    buff["bbStr"]["key"] = json!("unknown");
    assert_eq!(mark_target(&buff), None);
    assert_eq!(
        mark_target(&json!({"key": "auto_chess_battle_give_all_equip"})),
        Some(Action::MarkItem)
    );
}
