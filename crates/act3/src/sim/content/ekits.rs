//! Existing enemy kit API. The ID match and per-family implementations live under enemies/.
pub use super::enemies::archetypes::{dmg_zone, dmg_zone_air, pollution, rebirth_cleanse};
pub use super::enemies::helpers::{
    area_allies, area_allies_in_tiles, can_cast, elem, expose, field_allies, grant_hit_shield, hit_count, hurt,
    hurt_with, lp_loss, remaining_route, set_hits, spawn_children, zone, ChildOpts,
};
pub use super::enemies::registry::{kit_for, missing_import_flag, real_has_kit};

pub(super) use super::enemies::archetypes::{blink_forward, cd_skill};
pub(super) use super::enemies::helpers::{ab_fn, all_targets, allies_all, skb, sknum, spawn_fn, targets_near, tick_fn};
