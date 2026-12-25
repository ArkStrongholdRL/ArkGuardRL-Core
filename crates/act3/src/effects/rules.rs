//! Resolve dispatch timing and decode layer parameters once when loading a version.
//! List enum fields separately from open-ended strings such as pool and bond IDs.
use super::{bnum, ids, layers::{Amount, Layer, Method}, require_active_of};
use crate::{data::Garrison, ev::Hook};
use serde_json::Value;

type Decode = fn(&Value, &Value) -> Layer;

pub(super) struct Rule {
    pub(super) key: &'static str,
    timing: Timing,
    decode: Option<Decode>,
    #[cfg(test)] pub(super) bb: &'static [&'static str],
    #[cfg(test)] pub(super) strings: &'static [&'static str],
    #[cfg(test)] pub(super) enums: &'static [(&'static str, &'static [&'static str])],
}

// Generic handlers follow eventType. Named hooks require a matching event.
// Temporary layer converters override SERVER_BATTLE_FIN to run at preparation start.
enum Timing { Event, Only(Hook), Override(Hook) }

impl Rule {
    const fn at(mut self, timing: Timing) -> Self {
        self.timing = timing;
        self
    }

    pub(super) fn hook(&self, event: Option<Hook>) -> Result<Option<Hook>, Hook> {
        match self.timing {
            Timing::Only(h) if event != Some(h) => Err(h),
            Timing::Override(h) => Ok(Some(h)),
            _ => Ok(event),
        }
    }

    const fn layers(mut self, decode: Decode) -> Self {
        self.decode = Some(decode);
        self
    }
}

#[cfg_attr(not(test), allow(unused_variables))]
const fn rule(
    key: &'static str,
    bb: &'static [&'static str],
    strings: &'static [&'static str],
    enums: &'static [(&'static str, &'static [&'static str])],
) -> Rule {
    Rule { key, timing: Timing::Event, decode: None, #[cfg(test)] bb, #[cfg(test)] strings, #[cfg(test)] enums }
}

impl Garrison {
    pub(crate) fn load(id: &str, raw: &Value) -> Self {
        let key = raw["effectKey"].as_str().unwrap_or("");
        let desc = raw["desc"].as_str().unwrap_or("");
        let bb = &raw["bb"];
        let strings = &raw["bbStr"];
        let condition = strings["conditionkey"].as_str();
        let event = raw["eventType"].as_str().and_then(Hook::of_garrison_event);
        let rule = RULES.iter().find(|r| r.key == key);

        Self {
            id: id.to_owned(), raw: raw.clone(), effect_key: key.to_owned(),
            bb: bb.clone(), desc: desc.to_owned(),
            source_event: rule.and(event),
            hook: rule.and_then(|r| r.hook(event).ok().flatten()),
            board_only: condition == Some("character_target_inboard"),
            same_row: (condition == Some("character_same_row")).then(|| bnum(bb.get("check_count"), 0.)),
            require_active: require_active_of(desc),
            multiple_bonds: if raw["effectType"] == "SERVER_ADD_MULTIPLE_BOND" { ids(strings.get("bond")) } else { vec![] },
            layer: rule.and_then(|r| r.decode).map(|decode| decode(bb, strings)),
        }
    }
}

fn offset(s: &Value) -> i32 { if s["dir"] == "behind" { -1 } else { 1 } }

const DIRECTIONS: &[&str] = &["front", "behind"];
// trigger_garrisons accepts all mapped garrison events except SERVER_PRICE.
const EVENTS: &[&str] = &[
    "SERVER_GAIN", "SERVER_PREP_START", "SERVER_PREP_FIN",
    "SERVER_CHESS_SOLD", "SERVER_REFRESH_SHOP", "SERVER_BATTLE_FIN",
];
const SAME_ROW: &[&str] = &["character_same_row"];
const UPGRADE: &[&str] = &["count", "delta_count", "max_count", "n"];
const SHOP_POOLS: &[&str] = &["pool1", "pool2", "pool3", "pool4", "pool5", "pool6", "max_pool"];

pub(super) static RULES: &[Rule] = &[
    rule("SERVER_ADD_BOND_CHESS_ALL", &["count"], &[], &[])
        .layers(|bb, _| Layer::Own(bnum(bb.get("count"), 0.))),
    rule("SERVER_ADD_BOND", &["count", "check_count"], &["bond"], &[("conditionkey", SAME_ROW)])
        .layers(|bb, s| Layer::Listed { bonds: ids(s.get("bond")), count: bnum(bb.get("count"), 0.) }),
    rule("SERVER_ADD_BOND_METHOD", &["multi", "max"], &["bond", "add_method"], &[])
        .layers(|bb, s| Layer::Scaled {
            bonds: ids(s.get("bond")),
            method: Method::parse(s["add_method"].as_str().unwrap_or("")),
            multi: bnum(bb.get("multi"), 1.),
            max: bb.get("max").map(|v| bnum(Some(v), 0.)),
        }),
    rule("SERVER_ADD_BOND_ACTIVATED_MOST_LAYER", &["count"], &[], &[]),
    rule("SERVER_ADD_BOND_IN_HAND", &["count"], &[], &[]),
    rule("SERVER_ADD_BOND_POSITION", &["count"], &[], &[("dir", DIRECTIONS)])
        .layers(|bb, s| Layer::Position { offset: offset(s), amount: Amount::Fixed(bnum(bb.get("count"), 0.)) }),
    // The sell-price variant reads multi only. Upstream also ignores bb.count.
    rule("SERVER_ADD_BOND_POSITION_COUNT_SELL_PRICE", &["multi"], &[], &[("dir", DIRECTIONS)])
        .layers(|bb, s| Layer::Position { offset: offset(s), amount: Amount::SellPrice(bnum(bb.get("multi"), 1.)) }),
    rule("SERVER_ADD_BOND_ROUND_COIN_COST", &["count", "layer", "max"], &["bond"], &[]),
    rule("SERVER_ADD_REFRESH_CNT_MULTIPLIER_BOND_LAYER", &["multiplier", "max_layer"], &["bond"], &[]),
    rule("SERVER_GAIN_BOND_LAYER_BY_REFRESH_CNT", &["refresh_cnt", "layer"], &["bond"], &[]).at(Timing::Only(Hook::Refresh)),
    rule("SERVER_CHESS_PRICE", &["price"], &[], &[]).at(Timing::Only(Hook::Price)),
    rule("SERVER_GAIN_EQUIP", &["count"], &["chess"], &[]),
    rule("SERVER_GAIN_FREE_REFRESH_COUNT", &["count"], &[], &[]),
    rule("SERVER_POOL_EQUIP", &["count"], &["pool"], &[]),
    rule("SERVER_POOL_CHAR", &["count", "check_count"], &["pool"], &[("conditionkey", SAME_ROW)]),
    rule("SERVER_MOST_BOND", &["check_count"], &[], &[("conditionkey", SAME_ROW)]),
    rule("SERVER_ONCE_GOLD", &["count"], &[], &[]),
    rule("SERVER_SELL_CHESS_GAIN_SPECIAL_GOODS", &[], SHOP_POOLS, &[]).at(Timing::Only(Hook::Sold)),
    rule("SERVER_TRIGGER_ANOTHER", &[], &[], &[("event", EVENTS), ("scope", &["front", "farright"])]),
    rule("SERVER_TRIGGER_FRONT_COUNT", &["count"], &[], &[("event", EVENTS)]),
    rule("SERVER_FRONT_SAME_EFFECT_PREP_FIN", &[], &[], &[]),
    rule("SERVER_SELF_SELL_PRICE_DELTA", &["count", "max"], &[], &[]),
    rule("SERVER_SELF_SELL_PRICE_FIXED", &["price"], &[], &[]),
    rule("SERVER_GAIN_RANDOM_EQUIP", &["count"], &[], &[]),
    rule("SERVER_GAIN_SPECIAL_REFRESH_BOND_CHAR", &["count"], &["bond"], &[]),
    rule("SERVER_UPGRADE_SELF_EQUIP", &[], &[], &[]),
    rule("SERVER_ADD_BOND_UPGRADE_LAYER", UPGRADE, &["bond"], &[]),
    rule("SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT", UPGRADE, &[], &[]),
    rule("SERVER_ADD_ACTIVATED_BOND_BY_ALIVE_CHAR", &["count", "max_count"], &["bond"], &[]).at(Timing::Only(Hook::BattleResult)),
    rule("SERVER_CONVERT_TEMP_BOND", &["count"], &["bond"], &[]).at(Timing::Override(Hook::PrepStart)),
    rule("SERVER_CONVERT_TEMP_BOND_BY_BOND_CHAR", &["count"], &["bond", "bond2"], &[]).at(Timing::Override(Hook::PrepStart)),
    rule("SERVER_ADD_BOND_BOARD_SELL_PRICE", &["multi", "max"], &["bond"], &[]),
    rule("SERVER_ADD_BOND_BOARD_EQUIP_CHAR", &["count"], &["bond"], &[]),
];
