//! server/sim/content/enemies/times.js
use super::{Ability, EnemyAb};
use super::archetypes::{cd_skill, husk_with};
use super::helpers::{
    ChildOpts, ab_fn, area_allies, grant_hit_shield, remaining_route, skb, spawn_children, spawn_fn, tick_fn,
};
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::{Value, json};
use std::rc::Rc;

// enemy_dead_spawn and enemy_dead_spawn[sfji]: SummonEnemiesFollowMyRoute.Execute draws a separate
// delay per child. The scheduler samples the offset when the child appears.
// Keep these out of the wave queue: they are not original assist entrants.
pub(super) fn ink_death_spawn(ab: &EnemyAb) -> Ability {
    let key = ab.t_s.get("DeadSpawn.enemy_key").and_then(Value::as_str).map(str::to_owned);
    let count = ab.t(&["DeadSpawn.cnt"]).unwrap_or(0.0);
    let per_attack = ab.t(&["DeadSpawn.cnt_add"]);
    Ability { death: ab_fn(move |c, bt, e, a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        let Some(key) = key.as_ref().filter(|k| !k.is_empty()) else { return false };
        // The blade variant consumes one blade per attack and always leaves at least one.
        let cnt = per_attack.map_or(count, |add| (count + add * a.getn("used")).max(1.0));
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let route = Rc::new(remaining_route(bt, e));
        for _ in 0..(cnt as usize).min(20) {
            let delay = bt.rng.range(0.0, 0.7_f32 as f64);
            let (key, route) = (key.clone(), route.clone());
            bt.after(delay, Rc::new(move |b, _| {
                let nx = x + b.rng.range(-0.5, 0.5);
                let ny = y + b.rng.range(-0.5, 0.5);
                let (r, c) = (crate::jsmath::round(ny) as i32, crate::jsmath::round(nx) as i32);
                let pos = if b.grid.ground_passable(r, c, false) { (ny, nx) } else { (y, x) };
                let opts = ChildOpts { pos: Some(pos), route: Some((*route).clone()), ..Default::default() };
                spawn_children(b, e, &key, 1.0, opts);
            }), crate::sim::hooks::Owner::None, true);
        }
        false
    }), ..Default::default() }
}

/// times.js kitBlades(ab): ATK while it holds its blades (one per attack); death: unspent blades → children
pub(super) fn blades(ab: &EnemyAb) -> Ability {
    let cnt = ab.t(&["DeadSpawn.cnt"]).unwrap_or(0.0); let atk = ab.t(&["Atkup.atk", "AtkUp.atk"]).unwrap_or(0.0);
    Ability {
        spawn: spawn_fn(move |bt, e, a| { a.set("used", 0.0.into()); if cnt > 0.0 && atk != 0.0 { let mut bs = BuffSpec::new("ab:blade"); bs.mods = Some(vec![("atkPct".into(), atk)]); bs.persist = true; bs.visible = true; bt.add_buff(e, bs); } }),
        attack: ab_fn(move |_c, bt, e, a| {
            if a.getn("used") >= cnt { return false; }
            let n = a.getn("used") + 1.0; a.set("used", n.into());
            if n < cnt { return false; }
            bt.remove_buff_key(e, "ab:blade");
            a.set("clearCd", true.into());
            false
        }),
        tick: tick_fn(|bt, e, a, _dt| { if a.getb("clearCd") { a.set("clearCd", false.into()); bt.units[e].atk_cd = 0.0; } }),
        ..ink_death_spawn(ab) }
}

/// times.js kitTeapot(ab): death spawn + an arts splash on every attack (radius 1, no flyers, dodgeable) + a death blast
pub(super) fn teapot(ab: &EnemyAb) -> Vec<Ability> {
    let ds = ink_death_spawn(ab);
    let splash = Ability {
        before: ab_fn(|_c, bt, e, a| { a.set("splash", true.into()); bt.units[e].eprofile.atk_scale = 1.0; false }),
        hit_out: ab_fn(|c, bt, e, a| {
            let t = match c.target { Some(t) => t, None => return false };
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if !a.getb("splash") || !d.borrow().is_attack { return false; }
            let typ = d.borrow().typ.clone();
            let (x, y) = (bt.units[t].x, bt.units[t].y);
            for u in area_allies(bt, e, x, y, 1.0) {
                if u == t || bt.units[u].is_flying() { continue; }
                let atk = bt.units[e].s().atk;
                if bt.units[u].alive && atk > 0.0 { bt.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: atk, typ: typ.clone(), can_dodge: Some(true), is_skill: true, tags: vec!["enemyAbility".into(), "splash".into()], ..Default::default() }); }
            }
            false
        }), ..Default::default() };
    let (aspd, dur) = (ab.t(&["DeadBoom.attack_speed"]).unwrap_or(0.0), ab.t(&["DeadBoom.duration"]).unwrap_or(0.0));
    let boom = Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        let (atk, x, y) = (bt.units[e].s().atk, bt.units[e].x, bt.units[e].y);
        let key = format!("ab:teaBoom:{}", bt.units[e].id);
        for u in area_allies(bt, e, x, y, 1.25) {
            if bt.units[u].is_flying() { continue; }
            if bt.units[u].alive && atk > 0.0 { bt.deal_damage(None, u, crate::sim::attack::DmgOpts { amount: atk, typ: "arts".into(), can_dodge: Some(false), is_skill: true, tags: vec!["enemyAbility".into(), "teaBoom".into()], ..Default::default() }); }
            if bt.units[u].alive && dur > 0.0 && aspd != 0.0 { let mut bs = BuffSpec::new(&key); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), aspd)]); bs.visible = true; bt.add_buff(u, bs); }
        }
        false
    }), ..Default::default() };
    vec![ds, splash, boom]
}

pub(super) fn sfden(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let mut v = vec![ink_death_spawn(ab)];
    let s = ab.sk.get("InvisibleShield").cloned();
    let dur = ab.t(&["InvisibleShield.duration"]).unwrap_or_else(|| skb(s.as_ref(), "duration", 0.0));
    let r = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|x| *x != 0.0).unwrap_or(2.0);
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let (x, y) = (bt.units[e2].x, bt.units[e2].y);
        for o in bt.enemies_in_radius(x, y, r, false) {
            if o == e2 || !(dur > 0.0) { continue; }
            let mut bs = BuffSpec::new("ab:veiled"); bs.duration = Some(dur); bs.flags = Some(Flags::of(&["stealth"])); bs.visible = true; bs.data.insert("stealthRestore".into(), json!(0));
            bt.add_buff(o, bs);
        }
    }), false, None) { v.push(a); }
    v
}

pub(super) fn acpupp(ab: &EnemyAb) -> Vec<Ability> {
    let block = ab.t(&["Aura.max_damage_block_cnt"]).unwrap_or(0.0);
    vec![husk_with(ab.t(&["Revive[Trigger].prop_max_hp"]).unwrap_or(f64::NAN), ab.t(&["Revive[Trigger].interval"]).unwrap_or(f64::NAN), false, true, "ab:regen", Some(Rc::new(move |bt: &mut Battle, e: UId| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for o in bt.enemies_in_radius(x, y, 1.8, false) { if o != e && block > 0.0 { grant_hit_shield(bt, o, block); } }
    })))]
}
