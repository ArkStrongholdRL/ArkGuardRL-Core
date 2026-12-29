//! server/sim/content/enemies/reflection.js
use super::{Ability, EnemyAb};
use super::archetypes::refraction;
use super::helpers::{aura_buff, aura_selectable, tick_fn};
use crate::sim::unit::*;
use crate::sim::Battle;

/// reflection.js kitPhalanx: 折射 + DEF per nearby same unit
pub(super) fn phalanx(b: &Battle, e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let def = ab.t(&["auraDefup.def"]).unwrap_or(0.0);
    let r = b.units[e].def.enemy().raw.get("stats").and_then(|s| s.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|x| *x != 0.0).unwrap_or(1.5);
    vec![refraction(ab.t(&["refracting.magic_resistance", "Refracting.magic_resistance"]).unwrap_or(0.0), 0.0), Ability { iv: 0.5, tick: tick_fn(move |bt, e2, _a, _dt| {
        let (x, y) = (bt.units[e2].x, bt.units[e2].y);
        let id = bt.units[e2].def_id.clone();
        let n = bt.enemies_in_radius(x, y, r, false).into_iter().filter(|&o| o != e2 && bt.units[o].def_id == id).count();
        if n > 0 { aura_buff(bt, e2, "ab:phalanx", 0.5, vec![("defFlat".into(), def * n as f64)]); }
    }), ..Default::default() }]
}

/// reflection.js kitHolyGuard(ab): refraction + an ASPD-down field next to 影刃
pub(super) fn holy_guard(ab: &EnemyAb) -> Vec<Ability> {
    let (r, aspd) = (ab.t(&["traitAbility.range_radius"]).unwrap_or(1.1), ab.t(&["traitAbility.attack_speed"]).unwrap_or(0.0));
    vec![refraction(ab.t(&["refracting.magic_resistance", "Refracting.magic_resistance"]).unwrap_or(0.0), 0.0), Ability { iv: 0.5, tick: tick_fn(move |bt, e, _a, _dt| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let on = bt.enemies_in_radius(x, y, r, false).iter().any(|&o| bt.units[o].def_id.contains("enemy_1175_dushdo"));
        if !on { return; }
        let list = bt.allies_in_radius(x, y, r, None, false);
        for u in list { if !aura_selectable(bt, u) { continue; } let mut bs = BuffSpec::new("ab:forceField"); bs.duration = Some(0.6); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), aspd)]); bs.visible = true; bt.add_buff(u, bs); }
    }), ..Default::default() }]
}
