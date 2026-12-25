//! Parameters consumed by the economy garrison handlers in effects.rs.
//! List enum fields separately from open-ended strings such as pool and bond IDs.
use super::Rule;

const fn rule(
    key: &'static str,
    bb: &'static [&'static str],
    strings: &'static [&'static str],
    enums: &'static [(&'static str, &'static [&'static str])],
) -> Rule {
    Rule { key, bb, strings, enums }
}

const METHODS: &[&str] = &["shoplv", "round_gain_char", "hand_count", "same_row", "same_bond_diff_lv"];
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
    rule("SERVER_ADD_BOND_CHESS_ALL", &["count"], &[], &[]),
    rule("SERVER_ADD_BOND", &["count"], &["bond"], &[]),
    rule("SERVER_ADD_BOND_METHOD", &["multi", "max"], &["bond"], &[("add_method", METHODS)]),
    rule("SERVER_ADD_BOND_ACTIVATED_MOST_LAYER", &["count"], &[], &[]),
    rule("SERVER_ADD_BOND_IN_HAND", &["count"], &[], &[]),
    rule("SERVER_ADD_BOND_POSITION", &["count"], &[], &[("dir", DIRECTIONS)]),
    // The sell-price variant reads multi only. Upstream also ignores bb.count.
    rule("SERVER_ADD_BOND_POSITION_COUNT_SELL_PRICE", &["multi"], &[], &[("dir", DIRECTIONS)]),
    rule("SERVER_ADD_BOND_ROUND_COIN_COST", &["count", "layer", "max"], &["bond"], &[]),
    rule("SERVER_ADD_REFRESH_CNT_MULTIPLIER_BOND_LAYER", &["multiplier", "max_layer"], &["bond"], &[]),
    rule("SERVER_GAIN_BOND_LAYER_BY_REFRESH_CNT", &["refresh_cnt", "layer"], &["bond"], &[]),
    rule("SERVER_CHESS_PRICE", &["price"], &[], &[]),
    rule("SERVER_GAIN_EQUIP", &["count"], &["chess"], &[]),
    rule("SERVER_GAIN_FREE_REFRESH_COUNT", &["count"], &[], &[]),
    rule("SERVER_POOL_EQUIP", &["count"], &["pool"], &[]),
    rule("SERVER_POOL_CHAR", &["count", "check_count"], &["pool"], &[("conditionkey", SAME_ROW)]),
    rule("SERVER_MOST_BOND", &["check_count"], &[], &[("conditionkey", SAME_ROW)]),
    rule("SERVER_ONCE_GOLD", &["count"], &[], &[]),
    rule("SERVER_SELL_CHESS_GAIN_SPECIAL_GOODS", &[], SHOP_POOLS, &[]),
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
    rule("SERVER_ADD_ACTIVATED_BOND_BY_ALIVE_CHAR", &["count", "max_count"], &["bond"], &[]),
    rule("SERVER_CONVERT_TEMP_BOND", &["count"], &["bond"], &[]),
    rule("SERVER_CONVERT_TEMP_BOND_BY_BOND_CHAR", &["count"], &["bond", "bond2"], &[]),
    rule("SERVER_ADD_BOND_BOARD_SELL_PRICE", &["multi", "max"], &["bond"], &[]),
    rule("SERVER_ADD_BOND_BOARD_EQUIP_CHAR", &["count"], &["bond"], &[]),
];
