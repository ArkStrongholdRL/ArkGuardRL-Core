//! Preparation effects. Start at dispatch.rs for hook order and recursion.
//! Band handlers live in crate::band and use the same Game and event.
mod dispatch;
mod context;
mod bonds;
mod garrisons;
mod items;
mod tactics;

pub(crate) mod layers;
mod rules;

pub(crate) use bonds::active_invest_repeat;
pub use context::{bnum, modify_price, BView};
pub use items::item_key;

#[cfg(test)]
#[path = "garrison_audit/mod.rs"]
mod garrison_audit;

#[cfg(test)]
mod layer_tests;
