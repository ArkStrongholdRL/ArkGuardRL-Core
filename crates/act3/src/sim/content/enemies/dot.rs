//! server/sim/content/enemies/dot.js
use super::{Ability, EnemyAb};
use super::archetypes::{dmg_zone, dmg_zone_air, pollution, resist_ab, splash_attack};
use super::helpers::{ab_fn, area_allies, elem, hurt, skb, sknum, spawn_fn, tick_fn};
use crate::sim::content::kits;
use crate::sim::unit::*;
use crate::sim::Battle;
use std::rc::Rc;

/// dot.js kitTank(ab, e): ground targets only, melee ×chuang_atk_scale on its blocker, 秽蚀轰击 when its SP is full
pub(super) fn tank(b: &Battle, e: UId, ab: &EnemyAb) -> Ability {
    let melee = ab.t(&["Empty.attack@chuang_atk_scale"]).unwrap_or(1.0);
    let sk = ab.sk.get("PollutedRangedAtk").cloned();
    let raw = b.units[e].def.enemy().raw.clone();
    let spd = raw.get("sp").filter(|x| x.is_object()).cloned();
    let m0 = kits::num(spd.as_ref().and_then(|s| s.get("maxSp")), 0.0);
    let max = crate::jsmath::max(1.0, if m0 != 0.0 && !m0.is_nan() { m0 } else if sk.is_some() && sknum(sk.as_ref(), "sp") != 0.0 { sknum(sk.as_ref(), "sp") } else { ab.t(&["Empty.sp"]).unwrap_or(2.0) });
    let init = crate::jsmath::min(max, crate::jsmath::max(0.0, kits::num(spd.as_ref().and_then(|s| s.get("initSp")), 0.0)));
    let (life, low, high) = (skb(sk.as_ref(), "projectile_life_time", 0.0), skb(sk.as_ref(), "polluted_damage_low", 0.0), skb(sk.as_ref(), "polluted_damage_high", 0.0));
    Ability {
        spawn: spawn_fn(move |bt, e2, a| { a.set("sp", init.into()); a.set("skill", false.into()); bt.units[e2].mem.insert("_canTarget".into(), "groundOnly".into()); }),
        before: ab_fn(move |_c, _bt, _e2, a| { a.set("skill", (a.getn("sp") >= max).into()); false }),
        hit_out: ab_fn(move |c, bt, e2, a| { if let Some(d) = &c.info { if d.borrow().is_attack && !a.getb("skill") && c.target.is_some() && c.target == bt.units[e2].blocked_by { d.borrow_mut().amount *= melee; } } false }),
        attack: ab_fn(move |c, bt, e2, a| {
            if !a.getb("skill") { a.set("sp", crate::jsmath::min(max, a.getn("sp") + 1.0).into()); return false; }
            a.set("skill", false.into()); a.set("sp", 0.0.into());
            if let Some(&t) = c.targets.first() { let (x, y) = (bt.units[t].x, bt.units[t].y); pollution(bt, e2, x, y, 1.7, life, low, high); }
            false
        }),
        ..Default::default() }
}

/// dot.js kitDsubrl(ab, e): no attack; an arts pulse on every area ally in range each second (+ neural per pulse that lands)
pub(super) fn dsubrl(ab: &EnemyAb) -> Vec<Ability> {
    let ratio = ab.t(&["EpDamage.ep_damage_ratio"]).unwrap_or(0.0);
    vec![resist_ab(ab, &["sluggish"]), Ability {
        spawn: spawn_fn(move |bt, e2, _a| {
            bt.units[e2].eprofile.no_attack = true;
            if ratio > 0.0 {
                bt.on("damaged", Rc::new(move |b2: &mut Battle, c: &mut crate::sim::hooks::Ctx| {
                    if c.source != Some(e2) { return; }
                    let tagged = c.info.as_ref().map(|d| d.borrow().tags.iter().any(|t| t == "nestPulse")).unwrap_or(false);
                    if !tagged { return; }
                    if let Some(t) = c.target { let atk = b2.units[e2].s().atk; elem(b2, e2, t, "neural", atk * ratio); }
                }), 0.0, crate::sim::hooks::Owner::Unit(e2), false);
            }
        }),
        iv: 1.0,
        tick: tick_fn(|bt, e2, _a, _dt| {
            if bt.units[e2].hidden { return; }
            let rr = bt.units[e2].base.range_radius; let r = if rr != 0.0 && !rr.is_nan() { rr } else { 1.6 };
            let (x, y) = (bt.units[e2].x, bt.units[e2].y);
            for u in area_allies(bt, e2, x, y, r) {
                let atk = bt.units[e2].s().atk;
                if bt.units[u].alive && atk > 0.0 { bt.deal_damage(Some(e2), u, crate::sim::attack::DmgOpts { amount: atk, typ: "arts".into(), can_dodge: Some(true), is_skill: true, tags: vec!["enemyAbility".into(), "nestPulse".into()], ..Default::default() }); }
            }
        }),
        ..Default::default() }]
}

/// dot.js: no air targets; every attack splashes 1.0 (no flyers); a hit leaves a 【燃烧区域】
pub(super) fn uacann(ab: &EnemyAb) -> Vec<Ability> {
    let (r, life, v) = (ab.t(&["ProjectileBoomRange.attack@projectile_range"]).unwrap_or(1.0) * 1.5, ab.t(&["ProjectileBoomRange.attack@projectile_life_time"]).unwrap_or(0.0), ab.t(&["ProjectileBoomRange.attack@value"]).unwrap_or(0.0));
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }), ..Default::default() },
        splash_attack(1.0, 1.0, false, 0, 1.0, true, false),
        Ability { dealt: ab_fn(move |c, bt, e, _a| {
            if let Some(t) = c.target { let (x, y) = (bt.units[t].x, bt.units[t].y); dmg_zone_air(bt, Some(e), x, y, r, life, 1.0, v, "arts", "burning", true); }
            false
        }), ..Default::default() },
    ]
}

/// dot.js 鼎沸: immune 停顿; every BAT s arts + burn on every ground unit in its range
pub(super) fn cjhot(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let iv = { let x = _b.units[_e].base.bat; if x != 0.0 && !x.is_nan() { x } else { 1.0 } };
    let rr = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(1.6);
    let (sc, er) = (ab.t(&["aoe.atk_scale"]).unwrap_or(1.0), ab.t(&["aoe.ep_damage_ratio"]).unwrap_or(0.0));
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| { let abr = super::ab_of(bt, e); let mut im = abr.borrow().immune.clone().unwrap_or_default(); if !im.iter().any(|x| x == "sluggish") { im.push("sluggish".into()); } abr.borrow_mut().immune = Some(im); }), ..Default::default() },
        Ability { iv, tick: tick_fn(move |bt, e2, _a, _dt| {
            let (x, y) = (bt.units[e2].x, bt.units[e2].y);
            for u in area_allies(bt, e2, x, y, rr) {
                if bt.units[u].is_flying() { continue; }
                let atk = bt.units[e2].s().atk; hurt(bt, e2, u, atk * sc, "arts");
                let atk = bt.units[e2].s().atk; elem(bt, e2, u, "burn", atk * er);
            }
        }), ..Default::default() },
    ]
}

/// 假想敌：蚀裂: killed → a poison cloud lobbed onto its killer (sourceless zone)
pub(super) fn actoxi(ab: &EnemyAb) -> Vec<Ability> {
    let (r, life, iv, sc) = (ab.t(&["1.projectile_range"]).unwrap_or(0.8), ab.t(&["1.projectile_life_time"]).unwrap_or(0.0), ab.t(&["1.interval"]).unwrap_or(1.0), ab.t(&["1.damage_atk_scale"]).unwrap_or(0.0));
    vec![Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        let k = c.killer.filter(|&k| bt.units[k].side == Side::Ally && bt.units[k].alive);
        let atk = bt.units[e].s().atk;
        let cloud = move |b2: &mut Battle, x: f64, y: f64| dmg_zone(b2, None, x, y, r, life, iv, atk * sc, "arts", "poison");
        match k {
            Some(k) => { bt.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: k, speed: 8.0, source: None, hit_dead: true, visual: "lob",
                on_hit: Rc::new(move |b2: &mut Battle, _t: Option<UId>, x: f64, y: f64| { let (kx, ky) = (b2.units[k].x, b2.units[k].y); cloud(b2, if x.is_nan() { kx } else { x }, if y.is_nan() { ky } else { y }); }) }); }
            None => { let (x, y) = (bt.units[e].x, bt.units[e].y); cloud(bt, x, y); }
        }
        false
    }), ..Default::default() }]
}
