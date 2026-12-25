//! The key vocabulary shared by dispatch and tools/coverage.py. Only the
//! mapping is embedded. Amounts, timing, targets and upgrade chains belong to
//! the loaded game data. A handler has a Rust type even when several upstream
//! keys name the same operation.
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Rule {
    Action(Action),
    Passive(Passive),
    Battle(BattleRule),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub(super) enum Action {
    Discount,
    RerollSlot,
    Copy,
    GrowLayers,
    Promote,
    Gold,
    Trigger,
    UpgradeTier,
    TakeSome,
    TakeAll,
    Sell,
    RefreshHigher,
    RefreshBoard,
    RefreshBond,
    RerollItem,
    ReplaceByBond,
    GrantByBond,
    MarkChess,
    MarkTile,
    Chest,
    MarkItem,
    ExtraTrigger,
    RaiseLayerCap,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub(super) enum Passive {
    SetIncome,
    CarryFunds,
    PeriodicGrant,
    GrantChess,
    GrantFromPool,
    GrantItem,
    AddLayers,
    RoundCost,
    UseCost,
    BuyCost,
    LevelDiscount,
    BuyPrice,
    BuyIncome,
    BuyReward,
    LevelRefresh,
    RefreshGrant,
    RefreshIncome,
    MergeChess,
    MergeItems,
    ReplaceSold,
    Draft,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub(super) enum BattleRule {
    GlobalBuff,
    Map,
    ReplaceBond,
    ReplaceEnemies,
}

/// These are only valid in effects referenced by a tag, never as an
/// independently usable command. Some names occur in both vocabularies.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub(super) enum Mark {
    Upgrade,
    ShareItems,
    Buff,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registry {
    pub(super) buffs: HashMap<String, Rule>,
    marks: HashMap<String, Mark>,
    pub(super) unsupported: HashMap<String, String>,
    pub(super) fields: HashMap<String, Vec<String>>,
}

pub(super) static RULES: LazyLock<Registry> = LazyLock::new(|| {
    serde_json::from_str(include_str!("rules.json"))
        .expect("invalid commander registry in band/rules.json")
});

pub(super) fn rule(buff: &Value) -> Option<Rule> {
    RULES.buffs.get(super::st(buff, "key")?).copied()
}

pub(super) fn mark(buff: &Value) -> Option<Mark> {
    RULES.marks.get(super::st(buff, "key")?).copied()
}

pub(super) fn passive(buff: &Value) -> Option<Passive> {
    match rule(buff)? {
        Rule::Passive(p) => Some(p),
        _ => None,
    }
}
