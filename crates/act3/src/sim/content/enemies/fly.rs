//! server/sim/content/enemies/fly.js
use super::{Ability, EnemyAb};
use super::archetypes::{cd_skill, enemy_aura, self_fear};
use super::helpers::{
    ChildOpts, ab_fn, all_targets, area_allies, area_allies_in_tiles, by_priority, expose, field_allies, hurt,
    hurt_with, skb, sknum, spawn_children, spawn_fn, targets_near, tick_fn, unbalanced_now, with_turn,
};
use crate::sim::content::kits;
use crate::sim::hooks::Ctx;
use crate::sim::unit::*;
use crate::sim::Battle;
use std::cell::RefCell;
use std::rc::Rc;

const SEED_SPEED: f64 = 10.0;
/// fly.js kitBlackCloud(ab, e): 假想敌：黑云 devours ≤ 3 normal flyers for ammo, fires it all at random allies (FireWeapon: the attack's turn)
pub(super) fn black_cloud(b: &Battle, e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let k = ab.sk.get("KillOthers").cloned(); let f = ab.sk.get("FireWeapon").cloned();
    let max_ammo = crate::jsmath::max(1.0, kits::num(b.units[e].def.enemy().raw.get("sp").and_then(|s| s.get("maxSp")), 3.0));
    let grab_r = (if k.is_some() { skb(k.as_ref(), "range_radius", 1.5) } else { 1.5 }) * 2.5;
    let dur = if k.is_some() { skb(k.as_ref(), "duration", 4.0) } else { 4.0 };
    let gain = skb(k.as_ref(), "sp", 1.0);
    let ammo = Rc::new(std::cell::Cell::new(0.0));
    fn prey(bt: &mut Battle, e: UId, r: f64) -> Vec<UId> {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        bt.enemies_in_radius(x, y, r, false).into_iter().filter(|&o| { let u = &mut bt.units[o]; o != e && u.alive && !u.hidden && u.is_flying() && matches!(&u.def, Def::Enemy(d) if d.rank == "NORMAL") && !u.is_boss && u.find_buff("ab:devoured").is_none() }).collect()
    }
    let mut out = vec![];
    let a1 = ammo.clone();
    if let Some(a) = cd_skill(k.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let mut list = prey(bt, e2, grab_r);
        let (ex, ey) = (bt.units[e2].x, bt.units[e2].y);
        list.sort_by(|p, q| { let dp = crate::detmath::hypot(bt.units[*p].x - ex, bt.units[*p].y - ey); let dq = crate::detmath::hypot(bt.units[*q].x - ex, bt.units[*q].y - ey); dp.partial_cmp(&dq).unwrap_or(std::cmp::Ordering::Equal) });
        list.truncate(3);
        if list.is_empty() { return; }
        let mut bs = BuffSpec::new("ab:grabbing"); bs.duration = Some(dur); bs.flags = Some(Flags::of(&["bind", "noMove"])); bt.add_buff(e2, bs);
        let a2 = a1.clone();
        bt.after(0.5, Rc::new(move |b2: &mut Battle, _s| {
            if !b2.units[e2].alive { return; }
            for &o in &list {
                if !b2.units[o].alive { continue; }
                let mut bs = BuffSpec::new("ab:devoured"); bs.duration = Some(dur); bs.visible = true; bs.flags = Some(Flags::of(&["bind", "noMove", "disarm"])); b2.add_buff(o, bs);
                let a3 = a2.clone();
                b2.after(dur, Rc::new(move |b3: &mut Battle, _s| {
                    if !b3.units[o].alive || !b3.units[e2].alive { return; }
                    a3.set(crate::jsmath::min(max_ammo, a3.get() + gain));
                    b3.kill(o, None);
                }), crate::sim::hooks::Owner::Unit(e2), false);
            }
        }), crate::sim::hooks::Owner::Unit(e2), false);
    }), true, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !prey(bt, e2, grab_r).is_empty()))) { out.push(a); }
    let (a4, a5) = (ammo.clone(), ammo.clone());
    let scale = skb(f.as_ref(), "atk_scale", 1.0); let fsp = sknum(f.as_ref(), "sp");
    if let Some(a) = cd_skill(f.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let hits = crate::jsmath::min(max_ammo, a4.get().floor());
        if !(hits > 0.0) { return; }
        a4.set(0.0);
        let mut i = 0.0;
        while i < hits {
            let l = all_targets(bt, e2);
            let t = match bt.rng.pick_idx(l.len()) { Some(j) => l[j], None => break };
            let atk = bt.units[e2].s().atk; hurt(bt, e2, t, atk * scale, "phys");
            i += 1.0;
        }
    }), true, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| a5.get() >= crate::jsmath::max(1.0, fsp) && !all_targets(bt, e2).is_empty()))) { out.push(with_turn(b, a, "enemy_9009_acfort", "FireWeapon", true)); }
    out
}

/// fly.js kitSteal(ab): “萨科塔之眼” — self fear below half; its attack steals ammo instead of hitting (no flyer targets)
pub(super) fn steal(ab: &EnemyAb) -> Vec<Ability> {
    let n = ab.t(&["DamageOrBullet.attack@minus_bullet"]).unwrap_or(1.0);
    vec![self_fear(ab), Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }),
        hit_out: ab_fn(move |c, bt, _e, _a| {
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if !d.borrow().is_attack { return false; }
            let t = match c.target { Some(t) => t, None => return false };
            let ammo_skill = bt.units[t].skill.as_ref().map(|s| s.active && s.kind == "ammo" && s.ammo_left > 0.0).unwrap_or(false);
            if ammo_skill {
                let left = { let s = bt.units[t].skill.as_mut().unwrap(); s.ammo_left = crate::jsmath::max(0.0, s.ammo_left - n); s.ammo_left };
                if left <= 0.0 { bt.skill_end(t, "ammo"); }
            } else if bt.units[t].trait_ammo.map(|a| a > 0.0).unwrap_or(false) {
                // (t.trait && t.trait.ammo) > 0: a 猎手's trait ammo (None = undefined)
                let a = bt.units[t].trait_ammo.unwrap();
                bt.units[t].trait_ammo = Some(crate::jsmath::max(0.0, a - n));
            } else { return false; }
            d.borrow_mut().cancel = true;
            false
        }), ..Default::default() }]
}

/// fly.js kitRoar: selfFear + 祈祷邀约 (every non-flying ally: ASPD for `duration` s)
pub(super) fn hllevi(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("Roar").cloned();
    let mut v = vec![self_fear(ab)];
    let s2 = s.clone();
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let (dur, aspd) = (skb(s2.as_ref(), "duration", 0.0), skb(s2.as_ref(), "attack_speed", 0.0));
        for u in field_allies(bt, e) { if !bt.units[u].is_flying() { let mut bs = BuffSpec::new("ab:roar"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Extend); bs.mods = Some(vec![("aspd".into(), aspd)]); bs.visible = true; bt.add_buff(u, bs); } }
    }), true, None) { v.push(a); }
    v
}

/// fly.js kitShell: each attack's shell lands SHELL_FLIGHT s later on the target's spot
pub(super) fn emppnt() -> Vec<Ability> {
    const SHELL_FLIGHT: f64 = 3.0; const SHELL_REACH: f64 = 1.2 + crate::sim::ALLY_COLLIDER_RADIUS;
    vec![Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_deferHit".into(), true.into()); }),
        attack: ab_fn(move |c, bt, e, _a| {
            let atk = bt.units[e].s().atk * bt.units[e].eprofile.atk_scale;
            for t in c.targets.clone() {
                let (x, y) = (bt.units[t].x, bt.units[t].y);
                bt.after(SHELL_FLIGHT, Rc::new(move |b2: &mut Battle, _s: &crate::sim::hooks::SchedRef| {
                    for u in area_allies(b2, e, x, y, SHELL_REACH) {
                        if !b2.units[u].alive || !(atk > 0.0) { continue; }
                        b2.deal_damage(None, u, crate::sim::attack::DmgOpts { amount: atk, typ: "phys".into(), can_dodge: Some(false), is_skill: false, tags: vec!["enemyAbility".into(), "shell".into()], ..Default::default() });
                    }
                }), crate::sim::hooks::Owner::None, false);
            }
            false
        }), ..Default::default() }]
}

/// fly.js kitExposeOnDeath
pub(super) fn hummbd(ab: &EnemyAb) -> Vec<Ability> {
    let (dur, sc, r) = (ab.t(&["Expose.weak[limit]"]).unwrap_or(0.0), ab.t(&["Expose.damage_scale"]).unwrap_or(1.0), ab.t(&["Expose.range_radius"]).unwrap_or(1.0));
    vec![Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for u in bt.allies_in_radius(x, y, r, None, false) { expose(bt, u, dur, sc); }
        false
    }), ..Default::default() }]
}

/// fly.js 枯朽萃聚使徒: BornBugs spawns 3 枯朽之种
pub(super) fn wdarft(ab: &EnemyAb) -> Vec<Ability> {
    cd_skill(ab.sk.get("BornBugs"), Rc::new(|bt: &mut Battle, e: UId, _a: &Rc<Ability>| { spawn_children(bt, e, "enemy_1269_nhfly", 3.0, ChildOpts::default()); }), false, None).into_iter().collect()
}

/// fly.js 枯朽之种: no attack; dives as a projectile on the nearest unit in range and bursts
pub(super) fn nhfly() -> Vec<Ability> {
    vec![Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.no_attack = true; }),
        tick: tick_fn(|bt, e, a, _dt| {
            if a.getb("shot") || unbalanced_now(bt, e) { return; }
            let rr = { let r = bt.units[e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 1.0 } };
            let mut l = targets_near(bt, e, rr);
            let (ex, ey) = (bt.units[e].x, bt.units[e].y);
            l.sort_by(|&p, &q| crate::sim::queries::js_chain(&[crate::detmath::hypot(bt.units[p].x - ex, bt.units[p].y - ey) - crate::detmath::hypot(bt.units[q].x - ex, bt.units[q].y - ey)]));
            let target = match l.first() { Some(&t) => t, None => return };
            let atk = bt.units[e].s().atk;
            let mut bs = BuffSpec::new("ab:dive"); bs.flags = Some(Flags::of(&["noMove", "untargetable", "invulnerable", "unblockable"])); bt.add_buff(e, bs);
            a.set("shot", true.into());
            let shot = bt.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target, speed: SEED_SPEED, source: Some(e), hit_dead: true, visual: "arrow",
                on_hit: Rc::new(move |b2: &mut Battle, hit: Option<UId>, x: f64, y: f64| {
                    b2.units[e].x = x; b2.units[e].y = y;
                    if let Some(h) = hit { hurt(b2, e, h, atk, "phys"); }
                    b2.kill(e, None);
                }) });
            // it rides its shot; a cleared shot (逻各斯 S3) kills it
            bt.on("tick", Rc::new(move |b2: &mut Battle, _c: &mut Ctx| {
                if !b2.units[e].alive { return; }
                match b2.projectiles.iter().find(|p| p.seq == shot).map(|p| (p.x, p.y)) { None => b2.kill(e, None), Some((x, y)) => { b2.units[e].x = x; b2.units[e].y = y; } }
            }), 0.0, crate::sim::hooks::Owner::Unit(e), false);
        }), ..Default::default() }]
}

/// fly.js kitBombd: no normal attack; ONE bomb (target + its 8 tiles), then ×move_speed; a stun before the release re-arms it
pub(super) fn bombd(ab: &EnemyAb) -> Vec<Ability> {
    const BOMBD_RELEASE: f64 = 8.0 / 30.0; const BOMBD_POST_DELAY: f64 = 0.667;
    let s = ab.sk.get("boomb").cloned();
    let ms = s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("move_speed")).and_then(|v| v.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0);
    let cd = s.as_ref().map(|x| kits::num(x.get("cd"), 1.0)).unwrap_or(1.0);
    let reach = |bt: &Battle, e: UId| { let r = bt.units[e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 2.0 } };
    type Pending = Rc<RefCell<Option<(Rc<Ability>, crate::sim::hooks::SchedRef)>>>;
    let pending: Pending = Default::default();
    let interrupt: Rc<dyn Fn(&mut Battle, UId)> = { let p = pending.clone(); Rc::new(move |bt: &mut Battle, e: UId| {
        let (a, rel) = match p.borrow_mut().take() { Some(x) => x, None => return };
        rel.borrow_mut().cancelled = true;
        bt.units[e].pause_until = bt.time;
        a.set("left", crate::jsmath::max(bt.dt, cd).into());
    }) };
    let finish = move |bt: &mut Battle, e: UId| {
        if !bt.units[e].alive { return; }
        bt.units[e].pause_until = bt.time;
        if ms > 0.0 { let mut bs = BuffSpec::new("ab:bombRun"); bs.mods = Some(vec![("moveMul".into(), ms)]); bs.persist = true; bt.add_buff(e, bs); }
    };
    let (p1, p2, i1, i2) = (pending.clone(), pending.clone(), interrupt.clone(), interrupt.clone());
    let mut out = vec![Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.no_attack = true; }),
        tick: tick_fn(move |bt, e, _a, _dt| { if p1.borrow().is_some() && bt.units[e].s().flags.has("stun") { i1(bt, e); } }),
        ..Default::default() }];
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, a: &Rc<Ability>| {
        let r = reach(bt, e);
        let l = targets_near(bt, e, r); let l = by_priority(bt, e, l);
        let t = match l.first() { Some(&t) => t, None => return };
        a.set("left", 1e300.into()); // 仅能触发一次 (a.cd = a.left = Infinity)
        let pu = crate::jsmath::max(bt.units[e].pause_until, bt.time + BOMBD_RELEASE + 10.0 + BOMBD_POST_DELAY);
        bt.units[e].pause_until = pu;
        let flags = Rc::new(std::cell::Cell::new((false, false))); // (landed, waited)
        let (p3, i3, f1) = (p2.clone(), i2.clone(), flags.clone());
        let rel = bt.after(BOMBD_RELEASE, Rc::new(move |b2: &mut Battle, _h: &crate::sim::hooks::SchedRef| {
            if p3.borrow().is_some() && b2.units[e].alive && b2.units[e].s().flags.has("stun") { i3(b2, e); return; }
            *p3.borrow_mut() = None;
            if !b2.units[e].alive { return; }
            let atk = b2.units[e].s().atk;
            super::set_form(b2, e, "bombed");
            let f2 = f1.clone(); let f3 = f1.clone();
            b2.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: t, speed: crate::sim::projectiles::speed_of("droneBomb"), source: Some(e), hit_dead: true, visual: "droneBomb",
                on_hit: Rc::new(move |b3: &mut Battle, tg: Option<UId>, x: f64, y: f64| {
                    let (r, c) = match tg { Some(t) => (b3.units[t].tile_r, b3.units[t].tile_c), None => (crate::jsmath::round(y) as i32, crate::jsmath::round(x) as i32) };
                    if let Some(t) = tg { hurt(b3, e, t, atk, "phys"); }
                    for u in area_allies_in_tiles(b3, e, r, c, false, 1) { if Some(u) != tg { hurt_with(b3, e, u, atk, "phys", false, &["splash"]); } }
                    let (_l, w) = f2.get(); f2.set((true, w)); if w { finish(b3, e); }
                }) });
            b2.after(BOMBD_POST_DELAY, Rc::new(move |b3: &mut Battle, _h: &crate::sim::hooks::SchedRef| { let (l, _w) = f3.get(); f3.set((l, true)); if l { finish(b3, e); } }), crate::sim::hooks::Owner::Unit(e), false);
        }), crate::sim::hooks::Owner::Unit(e), false);
        *p2.borrow_mut() = Some((a.clone(), rel));
    }), false, Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| { let r = reach(bt, e); !targets_near(bt, e, r).is_empty() }))) { out.push(a); }
    out
}

pub(super) fn mrfly(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let r = _b.units[_e].base.range_radius; vec![enemy_aura(if r != 0.0 && !r.is_nan() { r } else { 2.5 }, "ab:mrfly", vec![("resFlat".into(), ab.t(&["magdef_add.magic_resistance"]).unwrap_or(0.0))])]
}
