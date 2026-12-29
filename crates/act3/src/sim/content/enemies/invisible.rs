//! server/sim/content/enemies/invisible.js
use super::{Ability, EnemyAb};
use super::archetypes::{cd_skill, stealth};
use super::helpers::{
    ab_fn, allies_all, aura_buff, by_priority, direct_shot_pick, elem, hurt, js_sign, skb, spawn_fn,
    targets_near, tick_fn, with_turn,
};
use crate::sim::content::kits;
use crate::sim::unit::*;
use crate::sim::Battle;
use std::cell::RefCell;
use std::rc::Rc;

const ACBUNN_TARGETS: usize = 3;
/// invisible.js kitCrossbow(ab): 重弩突袭者 stealth + 直击 (a row / column bolt: arts + stun; the attack's turn)
/// (upstream 133201de round 109, PRTS 特殊机制 §直击): only while not blocked, along its whole row / column,
/// 迷彩 ignored, 隐匿 not (direct_shot_pick), and the bolt flies at projectile_enemy_msnip's `speed` 5.
pub(super) fn crossbow(b: &Battle, ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("CrossAttack").cloned();
    fn aligned(bt: &mut Battle, e: UId) -> Vec<UId> {
        let (ex, ey) = (bt.units[e].x, bt.units[e].y);
        allies_all(bt).into_iter().filter(|&u| direct_shot_pick(bt, e, u) && ((bt.units[u].y - ey).abs() < 0.5 || (bt.units[u].x - ex).abs() < 0.5)).collect()
    }
    fn nearest(bt: &Battle, e: UId, mut l: Vec<UId>) -> Option<UId> {
        let (ex, ey) = (bt.units[e].x, bt.units[e].y);
        l.sort_by(|p, q| { let dp = crate::detmath::hypot(bt.units[*p].x - ex, bt.units[*p].y - ey); let dq = crate::detmath::hypot(bt.units[*q].x - ex, bt.units[*q].y - ey); dp.partial_cmp(&dq).unwrap_or(std::cmp::Ordering::Equal) });
        l.first().copied()
    }
    let (scale, stun) = (skb(s.as_ref(), "atk_scale", 1.0), skb(s.as_ref(), "stun", 0.0));
    let mut out = vec![stealth()];
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let l = aligned(bt, e);
        let t = match nearest(bt, e, l) { Some(t) => t, None => return };
        let dx = js_sign(crate::jsmath::round(bt.units[t].x - bt.units[e].x)); let dy = js_sign(crate::jsmath::round(bt.units[t].y - bt.units[e].y));
        let mut bs = BuffSpec::new("ab:revealed"); bs.duration = Some(2.5); bs.flags = Some(Flags::of(&["reveal"])); bt.add_buff(e, bs);
        let mut bs = BuffSpec::new("ab:aim"); bs.duration = Some(2.5); bs.flags = Some(Flags::of(&["noMove", "disarm"])); bt.add_buff(e, bs);
        bt.after(1.4, Rc::new(move |b2: &mut Battle, _s| {
            if !b2.units[e].alive || b2.units[e].hidden { return; }
            let f = b2.units[e].s().flags; if f.has("stun") || f.has("silence") { return; }
            let l = aligned(b2, e);
            let l: Vec<UId> = l.into_iter().filter(|&u| js_sign(crate::jsmath::round(b2.units[u].x - b2.units[e].x)) == dx && js_sign(crate::jsmath::round(b2.units[u].y - b2.units[e].y)) == dy).collect();
            let tt = match nearest(b2, e, l) { Some(t) => t, None => return };
            b2.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: tt, speed: 5.0, source: Some(e), hit_dead: false, visual: "enemy",
                on_hit: Rc::new(move |b3: &mut Battle, tgt: Option<UId>, _x: f64, _y: f64| {
                    let t = match tgt { Some(t) if b3.units[t].alive => t, _ => return };
                    let atk = b3.units[e].s().atk; hurt(b3, e, t, atk * scale, "arts");
                    if stun > 0.0 && b3.units[t].alive { b3.apply_status(t, "stun", crate::sim::status::StatusOpts { duration: Some(stun), source: Some(e), ..Default::default() }); }
                }) });
        }), crate::sim::hooks::Owner::Unit(e), false);
    }), true, Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| bt.units[e].blocked_by.is_none() && !aligned(bt, e).is_empty()))) { out.push(with_turn(b, a, "enemy_1404_msnip", "CrossAttack", true)); }
    out
}

pub(super) fn shadow_blade(ab: &EnemyAb) -> Vec<Ability> {
    let bat = kits::num(ab.t.get("traitAbility.base_attack_time"), 0.0);
    vec![stealth(), Ability { iv: 0.5, tick: tick_fn(move |bt, e, _a, _dt| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let partner = bt.enemies_in_radius(x, y, 3.0, false).into_iter().find(|&o| bt.units[o].def_id.contains("enemy_1174_duholy"));
        let r = partner.and_then(|p| super::ab_of_opt(bt, p)).map(|x| x.borrow().t(&["traitAbility.range_radius"]).unwrap_or(1.1)).unwrap_or(1.1);
        if let Some(p) = partner { if crate::detmath::hypot(bt.units[p].x - x, bt.units[p].y - y) <= r + 1e-9 && bt.units[e].base.bat > 0.0 { let bb = bt.units[e].base.bat; aura_buff(bt, e, "ab:shadowSync", 0.5, vec![("batPct".into(), bat / bb)]); } }
    }), ..Default::default() }]
}

/// invisible.js kitShadowKiller(ab): its 隐匿 turning on brings the mark — the next attack ×InvisibleCombat.atk_scale
pub(super) fn shadow_killer(ab: &EnemyAb) -> Ability {
    let scale = { let v = ab.sk.get("InvisibleCombat").and_then(|s| s.get("bb")).and_then(|b| b.get("atk_scale")).and_then(|x| x.as_f64()).unwrap_or(0.0); if v != 0.0 && !v.is_nan() { v } else { 1.0 } };
    Ability {
        spawn: spawn_fn(|_bt, _e, a| { a.set("power", true.into()); a.set("on", true.into()); }),
        tick: tick_fn(|bt, e, a, _dt| { let on = bt.enemy_stealthed(e); if on && !a.getb("on") { a.set("power", true.into()); } a.set("on", on.into()); }),
        hit_out: ab_fn(move |c, _bt, _e, a| { if let Some(d) = &c.info { if a.getb("power") && d.borrow().is_attack { d.borrow_mut().amount *= scale; } } false }),
        attack: ab_fn(|_c, _bt, _e, a| { a.set("power", false.into()); false }),
        ..Default::default()
    }
}

/// invisible.js kitJazz: stealth; revealed → attacks its blocker only + 狂欢式演奏 channel on one target
pub(super) fn cnvsax(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("fire").cloned();
    let rr = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(2.5);
    let mut out = vec![stealth(), Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.no_attack = true; bt.units[e].mem.insert("_profileMelee".into(), true.into()); }),
        tick: tick_fn(|bt, e, _a, _dt| { let st = bt.enemy_stealthed(e); bt.units[e].eprofile.no_attack = st; }),
        ..Default::default() }];
    if s.is_some() {
        let (dur, iv, scale, ratio) = (skb(s.as_ref(), "enemy_cnvsax[cd].duration", 0.0), skb(s.as_ref(), "hit_interval", 0.5), skb(s.as_ref(), "atk_scale", 0.0), skb(s.as_ref(), "ep_damage_ratio", 0.0));
        let chan: Rc<RefCell<Option<crate::sim::hooks::SchedRef>>> = Default::default();
        let c2 = chan.clone();
        let a = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, a: &Rc<Ability>| {
            let l = targets_near(bt, e2, rr); let l = by_priority(bt, e2, l);
            let t = match l.first() { Some(&t) => t, None => return };
            if !(dur > 0.0) || !(iv > 0.0) { return; }
            let n = crate::jsmath::max(1.0, (dur / iv + 1e-9).floor());
            let mut bs = BuffSpec::new("ab:channel"); bs.duration = Some(dur); bs.flags = Some(Flags::of(&["disarm"]));
            let buff = bt.add_buff(e2, bs);
            let k = Rc::new(std::cell::Cell::new(0.0));
            let (a2, c3) = (a.clone(), chan.clone());
            let h = bt.every(iv, Rc::new(move |b2: &mut Battle, h: &crate::sim::hooks::SchedRef| {
                let end = |b3: &mut Battle| {
                    h.borrow_mut().cancelled = true; *c3.borrow_mut() = None;
                    if let Some(bf) = &buff { b3.remove_buff(e2, bf); }
                    if let Some(cd) = a2.cd { let l = crate::jsmath::max(a2.getn("left"), cd); a2.set("left", l.into()); }
                };
                let f = b2.units[e2].s().flags;
                if !b2.units[e2].alive || f.has("silence") || f.has("stun") || !b2.units[t].alive || !b2.units[t].deployed { end(b2); return; }
                let atk = b2.units[e2].s().atk;
                hurt(b2, e2, t, atk * scale, "arts");
                let atk = b2.units[e2].s().atk;
                elem(b2, e2, t, "burn", atk * ratio);
                k.set(k.get() + 1.0);
                if k.get() >= n { end(b2); }
            }), crate::sim::hooks::Owner::Unit(e2), false);
            *chan.borrow_mut() = Some(h);
        }), true, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
            !bt.enemy_stealthed(e2) && !c2.borrow().as_ref().map(|h| !h.borrow().cancelled).unwrap_or(false) && !targets_near(bt, e2, rr).is_empty()
        })));
        if let Some(a) = a { out.push(with_turn(_b, a, "enemy_10034_cnvsax", "fire", true)); }
    }
    out
}

/// invisible.js kitBoneSpike: stealth; 索敌不受阻挡; no air targets; while stealthed it hits 3 targets
pub(super) fn acbunn() -> Vec<Ability> {
    vec![stealth(), Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.block_free = true; bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }),
        before: ab_fn(|c, bt, e, _a| {
            if !bt.enemy_stealthed(e) { return false; }
            let r = bt.units[e].base.range_radius + crate::sim::ALLY_COLLIDER_RADIUS;
            let l: Vec<UId> = targets_near(bt, e, r).into_iter().filter(|&u| !bt.units[u].is_flying()).collect();
            let l = by_priority(bt, e, l);
            if !l.is_empty() { c.targets = l.into_iter().take(ACBUNN_TARGETS).collect(); }
            false
        }), ..Default::default() }]
}
