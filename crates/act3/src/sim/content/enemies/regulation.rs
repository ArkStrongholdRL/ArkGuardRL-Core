//! server/sim/content/enemies/regulation.js
use super::{AbUnitFn, Ability, EnemyAb};
use super::archetypes::{
    block_weight, cd_skill, death_boom_st, ep, no_air_targets, reborn, refraction, stealth, timed,
    timed_c,
};
use super::helpers::{
    BOOM_RADIUS, ChildOpts, ab_fn, allies_all, area_allies, area_allies_in_tiles, area_selectable,
    aura_selectable, can_cast, direct_shot_pick, elem, field_allies, hurt, hurt_tagged, nearest_ally, nth_of,
    remaining_route, rsv, rtv, skb, spawn_children, spawn_fn, stay_route, step_toward, targets_near, tick_fn,
    unbalanced_now, watch_deaths,
};
use crate::sim::content::{enemy_timing, kits};
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// regulation.js replaceLater(b, e, key, delay): the replacement spawns at the death position after `delay` (holds the battle)
fn replace_later(b: &mut Battle, e: UId, key: &str, delay: f64) {
    if key.is_empty() { return; }
    let o = ChildOpts { pos: Some((b.units[e].y, b.units[e].x)), route: Some(remaining_route(b, e)), ..Default::default() };
    if !(delay > 0.0) { spawn_children(b, e, key, 1.0, o); return; }
    let k = key.to_string();
    b.after(delay, Rc::new(move |bt: &mut Battle, _s| { spawn_children(bt, e, &k, 1.0, o.clone()); }), crate::sim::hooks::Owner::None, true);
}

pub(super) fn death_rattle(ab: &EnemyAb) -> Ability {
    let key = ab.t_s.get("deathrattle.enemy_key").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let delay = kits::num(ab.t.get("deathrattle.delay"), 1.0);
    Ability { death: ab_fn(move |c, bt, e, _a| { if c.reason.as_deref() == Some("killed") { replace_later(bt, e, &key, delay); } false }), ..Default::default() }
}

/// regulation.js kitKrgrg: a death blast (arts, cold, freeze) + bleed while 失衡
pub(super) fn krgrg(ab: &EnemyAb) -> Vec<Ability> {
    let tv = |k: &str, d: f64| kits::num(ab.t.get(k), d);
    let (scale, cold, freeze, bleed, iv) = (tv("boom.atk_scale", 1.0), tv("boom.cold", 0.0), tv("boom.freeze", 0.0), tv("unbalanced_bleed.damage", 0.0), tv("unbalanced_bleed.interval", 0.066));
    vec![
        Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
            if c.reason.as_deref() != Some("killed") { return false; }
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            for u in area_allies(bt, e, x, y, 1.25) {
                if scale > 0.0 { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * scale, "arts"); }
                if !bt.units[u].alive { continue; }
                if cold > 0.0 { bt.apply_status(u, "cold", crate::sim::status::StatusOpts { duration: Some(cold), source: Some(e), ..Default::default() }); }
                if freeze > 0.0 && bt.units[u].alive { bt.apply_status(u, "freeze", crate::sim::status::StatusOpts { duration: Some(freeze), source: Some(e), ..Default::default() }); }
            }
            false
        }), ..Default::default() },
        Ability { tick: tick_fn(move |bt, e, a, dt| {
            if !(bleed > 0.0) || !(iv > 0.0) || !unbalanced_now(bt, e) { return; }
            let mut acc = a.getn("acc") + dt;
            let mut n = 0;
            while n < 4 && acc + 1e-9 >= iv && bt.units[e].alive { n += 1; acc -= iv; a.set("acc", acc.into()); bt.deal_hp_lose(e, bleed, None, vec![], false); }
            a.set("acc", acc.into());
        }), ..Default::default() },
    ]
}

/// regulation.js replaceLater(b, e, key, delay, n)
fn replace_later_n(b: &mut Battle, e: UId, key: &str, delay: f64, n: f64) {
    if key.is_empty() || !(n > 0.0) { return; }
    let o = ChildOpts { pos: Some((b.units[e].y, b.units[e].x)), route: Some(remaining_route(b, e)), ..Default::default() };
    if !(delay > 0.0) { spawn_children(b, e, key, n, o); return; }
    let k = key.to_string();
    b.after(delay, Rc::new(move |bt: &mut Battle, _s| { spawn_children(bt, e, &k, n, o.clone()); }), crate::sim::hooks::Owner::None, true);
}

/// regulation.js kitChghmr 战线推进者: the first attack after each block has ATK ×sheltr ×(1+atk), before DEF (0.4.1: the
/// amount, no longer the final multiplier)
pub(super) fn chghmr(ab: &EnemyAb) -> Ability {
    let sheltr = rtv(ab, "DmgUp.sheltr_atk_scale", 2.5);
    let atk = skb(ab.sk.get("PowerHit"), "atk", 0.8);
    Ability { sil: true,
        blocked: ab_fn(|_c, _bt, _e, a| { a.set("armed", true.into()); false }),
        hit_out: ab_fn(move |c, _bt, _e, a| {
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if !a.getb("armed") || !d.borrow().is_attack { return false; }
            a.set("armed", false.into());
            d.borrow_mut().amount *= sheltr * (1.0 + atk);
            false
        }), ..Default::default() }
}

/// (upstream bef1a5a6 §37.504 + 133201de §37.508, PRTS 残党乐团管乐家 天赋): one stack every 0.5 s while
/// unblocked, as a FINAL_ADDITION (atkFinal, after the ATK percentages; buff template enemy_ltnclr[boost_atk]), and no stun —
/// the 10 s stun belongs to 沉郁变奏 (enemy_ltnclr[effect_ctlr], the Depressed audio state), which this mode has no signal
/// for.
pub(super) fn ltnclr(ab: &EnemyAb) -> Ability {
    let (flat, cap) = (rtv(ab, "atkboostCore.atk", 30.0), rtv(ab, "atkboostCore.max_stack_count", 30.0));
    let check = 0.5;
    Ability {
        tick: tick_fn(move |bt, e, a, dt| {
            if bt.units[e].blocked_by.is_some() { return; }
            let acc = a.getn("acc") + dt;
            if acc + 1e-9 < check { a.set("acc", acc.into()); return; }
            a.set("acc", (acc - check).into());
            let st = crate::jsmath::min(cap, a.getn("stacks") + 1.0); a.set("stacks", st.into());
            let mut bs = BuffSpec::new("reg:boost"); bs.persist = true; bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("atkFinal".into(), flat * st)]); bt.add_buff(e, bs);
        }),
        dealt: ab_fn(|_c, bt, e, a| {
            if !(a.getn("stacks") > 0.0) { return false; }
            a.set("stacks", 0.0.into());
            bt.remove_buff_key(e, "reg:boost");
            false
        }), ..Default::default() }
}

/// JS Number(v) of a data value (undefined → NaN, null → 0, a numeric string → its number)
fn js_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN, Some(Value::Null) => 0.0, Some(Value::Bool(b)) => if *b { 1.0 } else { 0.0 },
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => { let t = s.trim(); if t.is_empty() { 0.0 } else { t.parse::<f64>().unwrap_or(f64::NAN) } }
        _ => f64::NAN,
    }
}

/// regulation.js kitWingnt “投石机” / “榴弹炮”: the first attack throws one snowball (rawRangeRadius, else 2.5; a 'lob' shell,
/// hitDead) whose landing deals ATK × first_atk_scale phys on the plus-1 cross of tiles there; then melee only
pub(super) fn wingnt(ab: &EnemyAb) -> Ability {
    let scale = rtv(ab, "FirstAttack.attack@first_atk_scale", 1.5);
    Ability {
        spawn: spawn_fn(|bt, e, _a| {
            let reach = js_number(bt.units[e].def.enemy().raw.get("stats").and_then(|s| s.get("rawRangeRadius")));
            bt.units[e].base.range_radius = if reach.is_finite() && reach > 0.0 { reach } else { 2.5 };
            bt.units[e].mem.insert("_profileMelee".into(), false.into());
            bt.units[e].mem.insert("_deferHit".into(), true.into());
        }),
        attack: ab_fn(move |c, bt, e, a| {
            if a.getb("thrown") { return false; }
            a.set("thrown", true.into());
            let atk = bt.units[e].s().atk * scale;
            bt.units[e].mem.insert("_profileMelee".into(), true.into());
            bt.units[e].mem.remove("_deferHit");
            bt.units[e].base.range_radius = 0.0;
            for t in c.targets.clone() {
                bt.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: t, speed: crate::sim::projectiles::speed_of("lob"), source: Some(e), hit_dead: true, visual: "lob",
                    on_hit: Rc::new(move |b2: &mut Battle, _t: Option<UId>, x: f64, y: f64| {
                        let (r, col) = (crate::jsmath::round(y) as i32, crate::jsmath::round(x) as i32);
                        for u in area_allies_in_tiles(b2, e, r, col, true, 1) { hurt_tagged(b2, e, u, atk, "phys", false, &["splash", "snowball"]); }
                    }) });
            }
            false
        }), ..Default::default() }
}

/// 马特奥的近卫 直击 (CrossBomb) by the official rules — upstream bef1a5a6 (round 107 kit audit) + 133201de
/// (round 109), PRTS 马特奥的近卫 「此技能仅自身未被阻挡，且所在行列（基于射线，碰撞判定）存在…我方单位时可触发」 「向目标方向发射2枚爆破弹，
/// 每枚爆破弹击中首个目标时爆炸，对1.1半径内的我方单位造成…物理伤害」: only while unblocked, the nearest ally it can target in its row
/// or column (direct_shot_pick: 迷彩 included, no reach — FarthestPointMovement `distance` 0) sets the direction; each of the
/// `times` bombs (BDGUAD_GAP 0.1 s apart: MultiRangedAttack `triggerDelta`) flies at BDGUAD_SPEED (5) at the first such ally
/// that way and bursts there for `atk_scale` × ATK physical on every ally within `projectile_range` (the burst radius, 1.1);
/// [ASSUMED upstream] a stun / silence or its death cancels the bombs not yet thrown.
const BDGUAD_GAP: f64 = 0.1;
const BDGUAD_SPEED: f64 = 5.0;
fn cross_bomb(sk: Option<Value>) -> Option<Ability> {
    fn aim(b: &mut Battle, e: UId) -> Option<UId> {
        let mut best: Option<UId> = None; let mut bd = f64::INFINITY;
        for u in allies_all(b) {
            if !direct_shot_pick(b, e, u) { continue; }
            let (dx, dy) = (b.units[u].x - b.units[e].x, b.units[u].y - b.units[e].y);
            if !(dy.abs() < 0.5 || dx.abs() < 0.5) { continue; }
            let d = crate::detmath::hypot(dx, dy);
            if best.is_none() || d < bd - 1e-9 || ((d - bd).abs() <= 1e-9 && b.units[u].id < b.units[best.unwrap()].id) { best = Some(u); bd = d; }
        }
        best
    }
    let radius = skb(sk.as_ref(), "projectile_range", 1.1);
    let times = crate::jsmath::max(1.0, crate::jsmath::min(4.0, skb(sk.as_ref(), "times", 2.0)));
    let scale = skb(sk.as_ref(), "atk_scale", 0.5);
    let fire: AbUnitFn = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let t = match aim(bt, e) { Some(t) => t, None => return };
        let (dx, dy) = axis_to(bt.units[e].x, bt.units[e].y, bt.units[t].x, bt.units[t].y);
        let throw_bomb: Rc<dyn Fn(&mut Battle)> = Rc::new(move |b2: &mut Battle| {
            if !b2.units[e].alive || b2.units[e].hidden { return; }
            let f = b2.units[e].s().flags; if f.has("stun") || f.has("silence") { return; }
            let u = match first_on_line(b2, e, dx, dy, &|b3: &mut Battle, o: UId| direct_shot_pick(b3, e, o)) { Some(u) => u, None => return };
            let atk = b2.units[e].s().atk * scale;
            b2.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: u, speed: BDGUAD_SPEED, source: Some(e), hit_dead: true, visual: "enemy",
                on_hit: Rc::new(move |b3: &mut Battle, _t: Option<UId>, x: f64, y: f64| {
                    for v in area_allies(b3, e, x, y, radius) { hurt_tagged(b3, e, v, atk, "phys", true, &["crossBomb"]); }
                }) });
        });
        if enemy_timing::enabled("cross") {
            enemy_timing::cross_shots(bt, e, true, times as usize, throw_bomb);
            return;
        }
        throw_bomb(bt);
        let mut i = 1.0;
        while i < times { let tb = throw_bomb.clone(); bt.after(BDGUAD_GAP * i, Rc::new(move |b2: &mut Battle, _s| tb(b2)), crate::sim::hooks::Owner::Unit(e), false); i += 1.0; }
    });
    let cond: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool> = Rc::new(|bt: &mut Battle, e: UId, _a: &Rc<Ability>| bt.units[e].blocked_by.is_none() && aim(bt, e).is_some());
    let mut skill = cd_skill(sk.as_ref(), fire, true, Some(cond))?;
    if enemy_timing::enabled("cross") { skill.clip = enemy_timing::BOMB_CLIP; }
    Some(skill)
}

pub(super) fn bdguad(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("CrossBomb").cloned();
    let dr = rtv(ab, "DmgResist.damage_resistance", 0.4);
    let mut out = vec![];
    if let Some(a) = cross_bomb(sk) { out.push(a); }
    out.push(Ability { hit_in: ab_fn(move |c, bt, e, _a| {
        if bt.units[e].blocked_by.is_some() { return false; }
        if let Some(d) = &c.info { let t = d.borrow().typ.clone(); if t == "phys" || t == "arts" { d.borrow_mut().mul *= crate::jsmath::max(0.0, 1.0 - dr); } }
        false
    }), ..Default::default() });
    out
}

pub(super) fn lrmzrd(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("summonFireball").cloned();
    let scale = skb(sk.as_ref(), "atk_scale", 1.0);
    let max_n = skb(sk.as_ref(), "max_projectile_count", 3.0);
    let frags: Rc<RefCell<Vec<(f64, f64)>>> = Default::default();
    let f1 = frags.clone();
    let mut out = vec![Ability { tick: tick_fn(move |bt, e, _a, dt| {
        let list = f1.borrow().clone();
        if list.is_empty() { return; }
        let mut next = vec![];
        for (ang, sc) in list {
            let ang = ang + 2.0 * dt;
            let x = bt.units[e].x + crate::detmath::cos(ang) * 1.0;
            let y = bt.units[e].y + crate::detmath::sin(ang) * 1.0;
            let mut spent = false;
            if let Some(&u) = area_allies(bt, e, x, y, 0.4).first() { let a = bt.units[e].s().atk; hurt(bt, e, u, a * sc, "arts"); spent = true; }
            if !spent { next.push((ang, sc)); }
        }
        *f1.borrow_mut() = next;
    }), ..Default::default() }];
    let f2 = frags.clone();
    if let Some(a) = timed(sk.as_ref(), Rc::new(move |_bt: &mut Battle, _e: UId, _a: &Rc<Ability>| {
        let n = f2.borrow().len() as f64;
        if n >= max_n { return; }
        f2.borrow_mut().push((n * 2.094, scale));
    }), false) { out.push(a); }
    out
}

pub(super) fn accrit(ab: &EnemyAb) -> Ability {
    let (scale, dur) = (rtv(ab, "CriticalHit.damage_scale", 2.0), rtv(ab, "CriticalHit.duration", 5.0));
    let seen: Rc<RefCell<Vec<u32>>> = Default::default();
    Ability { hit_out: ab_fn(move |c, bt, _e, _a| {
        let t = match c.target { Some(t) => t, None => return false };
        let d = match &c.info { Some(d) => d.clone(), None => return false };
        let id = bt.units[t].id;
        if seen.borrow().contains(&id) { return false; }
        seen.borrow_mut().push(id);
        d.borrow_mut().mul *= scale;
        if dur > 0.0 { let mut bs = BuffSpec::new("reg:crit"); bs.duration = Some(dur); bs.flags = Some(Flags::of(&["healFree", "noHeal"])); bt.add_buff(t, bs); }
        false
    }), ..Default::default() }
}

fn on_killed(f: impl Fn(&mut Battle, UId) + 'static, sil: bool) -> Ability {
    Ability { sil, death: ab_fn(move |c, bt, e, _a| { if c.reason.as_deref() == Some("killed") { f(bt, e); } false }), ..Default::default() }
}

pub(super) fn dklord(ab: &EnemyAb) -> Ability {
    let key = rsv(ab, "deathrattle.enemy_key"); let delay = rtv(ab, "deathrattle.delay", 1.0);
    let (step, cap) = (rtv(ab, "aura.atk", 0.0), rtv(ab, "aura.max_valid_stack_cnt", 6.0));
    let k2 = key.clone();
    Ability {
        tick: tick_fn(move |bt, e, _a, _dt| {
            if k2.is_empty() || !(step > 0.0) { return; }
            let n = crate::jsmath::min(cap, bt.enemies.iter().filter(|&&o| bt.units[o].alive && bt.units[o].def_id == k2).count() as f64);
            if n > 0.0 { let mut bs = BuffSpec::new("reg:lord"); bs.duration = Some(0.35); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("atkPct".into(), step * n)]); bt.add_buff(e, bs); }
            else { bt.remove_buff_key(e, "reg:lord"); }
        }),
        death: ab_fn(move |c, bt, e, _a| { if c.reason.as_deref() == Some("killed") { replace_later_n(bt, e, &key, delay, 1.0); } false }),
        ..Default::default() }
}

pub(super) fn dkmage(ab: &EnemyAb) -> Vec<Ability> {
    let ratio = rtv(ab, "epdamage.attack@ep_damage_ratio", 0.0);
    let jumps = crate::jsmath::max(0.0, rtv(ab, "epdamage.attack@max_target", 4.0) - 1.0);
    let scale = rtv(ab, "epdamage.attack@chain.atk_scale", 0.85);
    let range = rtv(ab, "epdamage.attack@projectile_range", 1.6);
    let key = rsv(ab, "deathrattle.enemy_key"); let delay = rtv(ab, "deathrattle.delay", 1.0);
    let mut out = vec![];
    if ratio > 0.0 { out.push(ep("apoptosis", ratio)); }
    out.push(Ability { dealt: ab_fn(move |c, bt, e, _a| {
        let t = match c.target { Some(t) => t, None => return false };
        if !(jumps > 0.0) { return false; }
        let mut from = t; let mut seen = vec![bt.units[t].id]; let mut mul = scale;
        let mut i = 0.0;
        while i < jumps && i < 8.0 {
            let nxt = match nearest_ally(bt, e, from, range, &seen) { Some(n) => n, None => break };
            seen.push(bt.units[nxt].id);
            let a = bt.units[e].s().atk; hurt(bt, e, nxt, a * mul, "arts");
            if ratio > 0.0 { let a = bt.units[e].s().atk; elem(bt, e, nxt, "apoptosis", a * ratio * mul); }
            mul *= scale; from = nxt; i += 1.0;
        }
        false
    }), ..Default::default() });
    out.push(on_killed(move |bt, e| replace_later_n(bt, e, &key, delay, 1.0), false));
    out
}

pub(super) fn dsfull(ab: &EnemyAb) -> Ability {
    let (p1, p2, mul, cnt) = (rtv(ab, "0.prob1", 0.2), rtv(ab, "0.prob2", 0.5), rtv(ab, "0.move_speed", 2.0), rtv(ab, "0.cnt", 1.0));
    let (k1, k2, k3) = (rsv(ab, "0.enemy_1"), rsv(ab, "0.enemy_2"), rsv(ab, "0.enemy_3"));
    on_killed(move |bt, e| {
        let r = bt.rng.next();
        let key = if r < p1 { &k1 } else if r < p1 + p2 { &k2 } else { &k3 };
        if key.is_empty() { return; }
        let o = ChildOpts { pos: Some((bt.units[e].y, bt.units[e].x)), route: Some(remaining_route(bt, e)), ..Default::default() };
        for k in spawn_children(bt, e, key, cnt, o) { let mut bs = BuffSpec::new("reg:fast"); bs.persist = true; bs.mods = Some(vec![("moveMul".into(), mul)]); bt.add_buff(k, bs); }
    }, false)
}

pub(super) fn harchn(ab: &EnemyAb) -> Vec<Ability> {
    let key = rsv(ab, "deathrattle.enemy_key"); let cnt = rtv(ab, "deathrattle.cnt", 4.0); let delay = rtv(ab, "deathrattle.delay", 0.2);
    let sk = ab.sk.get("SummonToken").cloned();
    let k2 = key.clone();
    let mut out = vec![on_killed(move |bt, e| replace_later_n(bt, e, &key, delay, cnt), true)];
    let k = sk.as_ref().and_then(|s| s.get("bs")).and_then(|b| b.get("enemy_key")).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string()).unwrap_or(k2);
    let n = skb(sk.as_ref(), "cnt", 1.0);
    if let Some(a) = timed(sk.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let o = ChildOpts { pos: Some((bt.units[e].y, bt.units[e].x)), route: Some(remaining_route(bt, e)), ..Default::default() };
        spawn_children(bt, e, &k, n, o);
    }), true) { out.push(a); }
    out
}

pub(super) fn acrefd(ab: &EnemyAb) -> Vec<Ability> {
    let (res, radius, bonus) = (rtv(ab, "refracting.magic_resistance", 70.0), rtv(ab, "refracting.range_radius", 1.2), rtv(ab, "refracting.acrefd[magic-resistance].magic_resistance", 10.0));
    vec![refraction(res, 0.0), on_killed(move |bt, e| {
        if !(bonus > 0.0) { return; }
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let mut best: Option<UId> = None;
        for o in bt.enemies_in_radius(x, y, radius, false) {
            if !bt.units[o].alive || o == e { continue; }
            let better = match best { None => true, Some(bb) => { let (ro, rb) = (bt.units[o].s().res, bt.units[bb].s().res); ro < rb || (ro == rb && bt.units[o].id < bt.units[bb].id) } };
            if better { best = Some(o); }
        }
        if let Some(bb) = best { let mut bs = BuffSpec::new("reg:res"); bs.persist = true; bs.mods = Some(vec![("resFlat".into(), bonus)]); bt.add_buff(bb, bs); }
    }, true)]
}

pub(super) fn lfkght3(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("AtkDesWeaken").cloned();
    let (dur, atk) = (skb(sk.as_ref(), "duration", 25.0), skb(sk.as_ref(), "atk", -0.5));
    let mut out = vec![reborn(rtv(ab, "reborn.duration", 5.0))];
    if let Some(a) = timed(sk.as_ref(), Rc::new(move |bt: &mut Battle, _e: UId, _a: &Rc<Ability>| {
        let mut best: Option<UId> = None;
        for u in allies_all(bt) {
            let better = match best { None => true, Some(bb) => { let (x, y) = (bt.units[u].s().atk, bt.units[bb].s().atk); x > y || (x == y && bt.units[u].id < bt.units[bb].id) } };
            if better { best = Some(u); }
        }
        // the cut shows on that operator as the 'weaken' status icon (0.4.1); the fx is cosmetic
        if let Some(bb) = best { let mut bs = BuffSpec::new("reg:weaken"); bs.duration = Some(dur); bs.mods = Some(vec![("atkPct".into(), atk)]); bs.visible = true; bs.status = Some("weaken".into()); bt.add_buff(bb, bs); }
    }), true) { out.push(a); }
    out
}

pub(super) fn acrefm(ab: &EnemyAb) -> Vec<Ability> {
    let (res, aspd, dur) = (rtv(ab, "refracting.magic_resistance", 70.0), rtv(ab, "refracting.attack_speed", -50.0), rtv(ab, "refracting.duration", 3.0));
    vec![refraction(res, 0.0), Ability { sil: true, taken: ab_fn(move |c, bt, _e, _a| {
        let arts = c.info.as_ref().map(|d| d.borrow().typ == "arts").unwrap_or(false);
        let s = match c.source { Some(s) if arts && bt.units[s].alive => s, _ => return false };
        if !(dur > 0.0) { return false; }
        let mut bs = BuffSpec::new("reg:refslow"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), aspd)]); bt.add_buff(s, bs);
        false
    }), ..Default::default() }]
}

/// 【责罚】's range (PRTS 萨卡兹子裔责罚者 「自身半径1.0范围内存在我方单位时可触发」; upstream PUNISH_RADIUS)
const PUNISH_RADIUS: f64 = 1.0;
/// regulation.js kitDfat 萨卡兹子裔责罚者 / 惩戒者: spCost 3 reads as the 4th attack (nthOf); Attack.enemy_key replaces it on
/// death (no delay).
/// (upstream 45f4a49c / PR #1084, the damage, and the 责罚者 part of 2642b104 / PR #1085, the charging,
/// merged by hand in ada7ab81; DESIGN §37.498 / §37.499): every strike that lands charges 【责罚】 (silenced or not — the
/// ability is no longer switched off by silence); once charged, its next attack turn casts it instead of striking when an
/// ally is within PUNISH_RADIUS (1.0): every ally there, the one it was about to strike too, takes 100 % ATK physical skill
/// damage and `stun` s of 晕眩 (not on a deployment the hit replaced), the strike is cancelled (targets cleared) and the
/// attack interval restarts as after a strike; with nobody in that radius the attack goes ahead and the skill stays
/// charged; silence blocks the cast only, so the first attack turn after a silence casts.
pub(super) fn dfat(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("StunAttack").cloned();
    let n = nth_of(sk.as_ref()); let dur = skb(sk.as_ref(), "stun", 4.0);
    let key = rsv(ab, "Attack.enemy_key");
    vec![Ability {
        spawn: spawn_fn(|_bt, _e, a| a.set("n", 0.0.into())),
        before: ab_fn(move |c, bt, e, a| {
            if a.getn("n") < n - 1.0 || bt.units[e].s().flags.has("silence") { return false; }
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            let allies = area_allies(bt, e, x, y, PUNISH_RADIUS);
            if allies.is_empty() { return false; }
            a.set("n", 0.0.into());
            c.targets.clear();
            let iv = bt.units[e].s().interval; bt.units[e].atk_cd = iv;
            let atk = bt.units[e].s().atk;
            for u in allies {
                if !bt.units[u].alive { continue; }
                let seq = bt.units[u].deploy_seq;
                hurt(bt, e, u, atk, "phys");
                if bt.units[u].alive && bt.units[u].deploy_seq == seq && dur > 0.0 { bt.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(dur), source: Some(e), ..Default::default() }); }
            }
            false
        }),
        // a strike that landed charges the skill, silenced or not
        attack: ab_fn(move |_c, _bt, _e, a| { let k = a.getn("n"); if k < n - 1.0 { a.set("n", (k + 1.0).into()); } false }),
        ..Default::default() }, on_killed(move |bt, e| replace_later_n(bt, e, &key, 0.0, 1.0), false)]
}

pub(super) fn acpara(ab: &EnemyAb) -> Ability {
    let key = rsv(ab, "Aura.enemy_key"); let radius = rtv(ab, "Aura.range_radius", 1.5);
    Ability { sil: true, spawn: spawn_fn(|bt, e, _a| watch_deaths(bt, e)),
        other_death: ab_fn(move |c, bt, e, _a| {
            let v = match c.unit { Some(v) => v, None => return false };
            if c.reason.as_deref() != Some("killed") || v == e || bt.units[v].side != Side::Enemy || key.is_empty() { return false; }
            if bt.units[v].def_id == key { return false; }
            if crate::detmath::hypot(bt.units[v].x - bt.units[e].x, bt.units[v].y - bt.units[e].y) > radius + 1e-9 { return false; }
            let o = ChildOpts { pos: Some((bt.units[v].y, bt.units[v].x)), route: Some(remaining_route(bt, e)), ..Default::default() };
            spawn_children(bt, e, &key, 1.0, o);
            false
        }), ..Default::default() }
}

/// addProjectile({ from: e, to: { x, y }, speed, visual, source, onHit }): a shot at a fixed point (no target: tseq 0)
fn add_point_projectile(b: &mut Battle, from: UId, to: (f64, f64), speed: f64, visual: &'static str, source: Option<UId>, on_hit: crate::sim::projectiles::ProjHit) -> u64 {
    let (fx, fy) = (b.units[from].x, b.units[from].y);
    let (fx, fy) = (if fx.is_finite() { fx } else { 0.0 }, if fy.is_finite() { fy } else { 0.0 });
    let fin = |v: f64, d: f64| if v.is_finite() { v } else { d };
    b.proj_seq += 1;
    let seq = b.proj_seq;
    b.projectiles.push(crate::sim::projectiles::Projectile { x: fx, y: fy, target: None, tseq: 0, tx: fin(to.0, fx), ty: fin(to.1, fy),
        speed: if speed.is_finite() && speed >= 0.0 { speed } else { crate::sim::projectiles::PROJECTILE_SPEED }, on_hit, hit_dead: false, age: 0.0, max_age: 10.0,
        source: source.or(Some(from)), speed_changeable: visual != "none" && !visual.is_empty(), removable: visual != "none" && !visual.is_empty(), slowed: None, seq, id: seq });
    seq
}

/// the nearest of `l` to (x, y) (ties by id), `bd` the starting bound
fn nearest_by_id(b: &Battle, l: &[UId], x: f64, y: f64, bd0: f64) -> Option<UId> {
    let mut best: Option<UId> = None; let mut bd = bd0;
    for &u in l {
        let d = crate::detmath::hypot(b.units[u].x - x, b.units[u].y - y);
        if best.is_none() || d < bd - 1e-9 || ((d - bd).abs() <= 1e-9 && b.units[u].id < b.units[best.unwrap()].id) { best = Some(u); bd = d; }
    }
    best
}

/// kitSnsbr 雪怪小队: an attack on a frozen target × atkup.atk_scale (the amount)
pub(super) fn snsbr(ab: &EnemyAb) -> Ability {
    let scale = rtv(ab, "atkup.atk_scale", 1.0);
    Ability { hit_out: ab_fn(move |c, bt, _e, _a| {
        let d = match &c.info { Some(d) => d.clone(), None => return false };
        if !d.borrow().is_attack { return false; }
        let t = match c.target { Some(t) => t, None => return false };
        if !bt.units[t].s().flags.has("freeze") { return false; }
        d.borrow_mut().amount *= scale;
        false
    }), ..Default::default() }
}

const SOUL_VORTEX: &str = "enemy_1428_lrsoul";
const SOUL_CAP: f64 = 3.0;
/// the atk_boost trigger interval and the laser's lifetime [ASSUMED] 1 s
const LASER_STEP: f64 = 1.0;
/// e.mem.soulLaser: the running laser { acc, ramp, cap, step, scale, line }
struct SoulLaser { acc: f64, ramp: f64, cap: f64, step: f64, scale: f64, line: Vec<UId> }
fn soul_range(b: &Battle, e: UId) -> f64 { let r = b.units[e].base.range_radius; if r > 0.0 { r } else { 1.7 } }
/// regulation.js nearestVortex(b, e, range)
fn nearest_vortex(b: &Battle, e: UId, range: f64) -> Option<UId> {
    let l: Vec<UId> = b.enemies.iter().copied().filter(|&o| b.units[o].alive && o != e && b.units[o].def_id == SOUL_VORTEX).collect();
    let (ex, ey) = (b.units[e].x, b.units[e].y);
    let l: Vec<UId> = l.into_iter().filter(|&o| crate::detmath::hypot(b.units[o].x - ex, b.units[o].y - ey) <= range + 1e-9).collect();
    nearest_by_id(b, &l, ex, ey, range)
}

/// regulation.js laserLine(b, e, target): the whole row (or column) of the dominant axis wizard → target
fn laser_line(b: &mut Battle, e: UId, t: UId) -> Vec<UId> {
    let (ex, ey, tx, ty) = (b.units[e].x, b.units[e].y, b.units[t].x, b.units[t].y);
    let horizontal = (tx - ex).abs() >= (ty - ey).abs();
    field_allies(b, e).into_iter().filter(|&u| if horizontal { (b.units[u].y - ty).abs() < 0.5 } else { (b.units[u].x - tx).abs() < 0.5 }).collect()
}

/// regulation.js laserTarget(b, e): the nearest ally it could target in range
fn laser_target(b: &mut Battle, e: UId) -> Option<UId> {
    let range = soul_range(b, e);
    let l = targets_near(b, e, range);
    let (ex, ey) = (b.units[e].x, b.units[e].y);
    nearest_by_id(b, &l, ex, ey, f64::INFINITY)
}

/// regulation.js laserDamage(b, e, line, scale, ramp): ATK × scale × (1 + ramp) arts on every living ally of the line
fn laser_damage(b: &mut Battle, e: UId, line: &[UId], scale: f64, ramp: f64) {
    let amount = b.units[e].s().atk * scale * (1.0 + ramp);
    for &u in line { if !b.units[u].alive { continue; } hurt_tagged(b, e, u, amount, "arts", true, &["laser"]); }
}

/// kitLrwzrd 聚焦 / 棱镜魂灵残迹: captures a 魂灵漩涡 in range (an InstantKill, no bounty) up to SOUL_CAP; its Laser spends every
/// stack on a line through the nearest target, ramping by atk_step each LASER_STEP up to atk_ladder × stacks (no attacks meanwhile)
pub(super) fn lrwzrd(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("Laser").cloned();
    let (ladder, scale, step) = (skb(sk.as_ref(), "atk_ladder", 0.25), skb(sk.as_ref(), "atk_scale", 0.4), skb(sk.as_ref(), "atk_step", 0.4));
    let laser: Rc<RefCell<Option<SoulLaser>>> = Default::default();
    let stacks: Rc<std::cell::Cell<f64>> = Default::default();
    let (l1, s1) = (laser.clone(), stacks.clone());
    let mut out = vec![Ability { tick: tick_fn(move |bt, e, _a, dt| {
        let due = {
            let mut lb = l1.borrow_mut();
            match lb.as_mut() {
                Some(ch) => {
                    ch.acc += dt;
                    if ch.acc + 1e-9 < LASER_STEP { return; }
                    ch.acc -= LASER_STEP;
                    ch.ramp = crate::jsmath::min(ch.cap, ch.ramp + ch.step);
                    Some((ch.line.clone(), ch.scale, ch.ramp, ch.cap))
                }
                None => None,
            }
        };
        if let Some((line, sc, ramp, cap)) = due {
            laser_damage(bt, e, &line, sc, ramp);
            if ramp + 1e-9 >= cap { *l1.borrow_mut() = None; bt.units[e].eprofile.no_attack = false; }
            return;
        }
        if s1.get() >= SOUL_CAP || !can_cast(bt, e, false) { return; }
        let range = soul_range(bt, e);
        let soul = match nearest_vortex(bt, e, range) { Some(s) => s, None => return };
        s1.set(s1.get() + 1.0);
        bt.units[soul].bounty = Value::Null;
        bt.kill(soul, None);
    }), ..Default::default() }];
    let (l2, s2, l3, s3) = (laser.clone(), stacks.clone(), laser.clone(), stacks.clone());
    let fire: AbUnitFn = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let n = s2.get();
        if !(n > 0.0) || l2.borrow().is_some() { return; }
        let target = match laser_target(bt, e) { Some(t) => t, None => return };
        s2.set(0.0);
        let cap = (ladder * n).abs();
        let ramp = crate::jsmath::min(step, cap);
        let line = laser_line(bt, e, target);
        laser_damage(bt, e, &line, scale, ramp);
        if ramp + 1e-9 < cap {
            *l2.borrow_mut() = Some(SoulLaser { acc: 0.0, ramp, cap, step, scale, line });
            bt.units[e].eprofile.no_attack = true;
        }
    });
    let cond: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool> = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| s3.get() > 0.0 && l3.borrow().is_none() && laser_target(bt, e).is_some());
    if let Some(a) = timed_c(sk.as_ref(), fire, false, Some(cond)) { out.push(a); }
    out
}

/// kitDthrowDeath: Attack.enemy_key replaces it `Attack.delay` s after its knock-down
fn dthrow_death(ab: &EnemyAb) -> Ability { let (k, d) = (rsv(ab, "Attack.enemy_key"), rtv(ab, "Attack.delay", 1.0)); on_killed(move |bt, e| replace_later_n(bt, e, &k, d, 1.0), false) }
fn dthrow_blast(b: &mut Battle, e: UId, atk: f64, x: f64, y: f64, radius: f64) {
    for u in area_allies(b, e, x, y, radius) { hurt_tagged(b, e, u, atk, "phys", false, &["shell"]); }
}

/// kitDthrow 萨卡兹子裔轰击者 / 毁击者: its attack is a 'bomb' shell flying to where the target stood, blowing up
/// `projectile_delay_time` s after it lands on the allies within `projectile_radius` (ATK at the throw), plus the death replacement
pub(super) fn dthrow(ab: &EnemyAb) -> Vec<Ability> {
    let delay = rtv(ab, "Attack.attack@projectile_delay_time", 4.0);
    let radius = rtv(ab, "Attack.attack@projectile_radius", 1.1);
    vec![dthrow_death(ab), Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_deferHit".into(), true.into()); }),
        attack: ab_fn(move |c, bt, e, _a| {
            let atk = bt.units[e].s().atk * bt.units[e].eprofile.atk_scale;
            for t in c.targets.clone() {
                let to = (bt.units[t].x, bt.units[t].y);
                add_point_projectile(bt, e, to, crate::sim::projectiles::speed_of("bomb"), "bomb", Some(e), Rc::new(move |b2: &mut Battle, _t: Option<UId>, x: f64, y: f64| {
                    if delay > 0.0 { b2.after(delay, Rc::new(move |b3: &mut Battle, _s| dthrow_blast(b3, e, atk, x, y, radius)), crate::sim::hooks::Owner::None, false); }
                    else { dthrow_blast(b2, e, atk, x, y, radius); }
                }));
            }
            false
        }), ..Default::default() }]
}

/// kitSpnshdDeath: Summon.cnt × Summon.enemy_key (血珀) where it fell, staying there
fn spnshd_death(ab: &EnemyAb) -> Ability {
    let (k, n) = (rsv(ab, "Summon.enemy_key"), rtv(ab, "Summon.cnt", 0.0));
    on_killed(move |bt, e| {
        if k.is_empty() || !(n > 0.0) { return; }
        let r = stay_route(bt, e);
        spawn_children(bt, e, &k, n, ChildOpts { route: Some(r), count_in_total: Some(false), ..Default::default() });
    }, false)
}

/// kitSpnshd 萨卡兹骸骨卫士长: a damage (no 流失) from an ally it may select gives that ally Summon.attack_speed for Summon.duration s
/// (one shared key, refresh 'keep'); the 血珀 deathrattle
pub(super) fn spnshd(ab: &EnemyAb) -> Vec<Ability> {
    let (aspd, dur) = (rtv(ab, "Summon.attack_speed", -40.0), rtv(ab, "Summon.duration", 5.0));
    vec![spnshd_death(ab), Ability { taken: ab_fn(move |c, bt, e, _a| {
        let s = match c.source { Some(s) => s, None => return false };
        let hp_loss = c.info.as_ref().map(|d| d.borrow().tags.iter().any(|t| t == "hpLoss")).unwrap_or(false);
        if !(dur > 0.0) || bt.units[s].side != Side::Ally || hp_loss || !area_selectable(bt, e, s) { return false; }
        let mut bs = BuffSpec::new("reg:spnshdSlow"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Keep); bs.mods = Some(vec![("aspd".into(), aspd)]); bt.add_buff(s, bs);
        false
    }), ..Default::default() }]
}

/// kitDfello 新生血裔: the attack's amount × |blocked-by-target count × scale_ratio + add_on|; heals itself heal_scale × the
/// damage dealt; the 血珀 deathrattle
pub(super) fn dfello(ab: &EnemyAb) -> Vec<Ability> {
    let (ratio, add, heal) = (rtv(ab, "DamageUp.scale_ratio", 0.2), rtv(ab, "DamageUp.add_on", 1.0), rtv(ab, "vampire.heal_scale", 2.2));
    vec![Ability {
        hit_out: ab_fn(move |c, bt, _e, _a| {
            let t = match c.target { Some(t) => t, None => return false };
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if !d.borrow().is_attack { return false; }
            let n = bt.units[t].blocking.iter().filter(|&&o| bt.units[o].alive && bt.units[o].blocked_by == Some(t)).count() as f64;
            d.borrow_mut().amount *= (n * ratio + add).abs();
            false
        }),
        dealt: ab_fn(move |c, bt, e, _a| {
            if heal > 0.0 && c.amount > 0.0 && bt.units[e].alive { let amt = c.amount * heal; bt.heal(e, e, amt, crate::sim::attack::HealOpts { self_: true, ..Default::default() }); }
            false
        }),
        ..Default::default() }, spnshd_death(ab)]
}

/// regulation.js syncRebornBlocker(b, u): the block-count bonus of `u` from the 重生造物 it holds (capped)
fn sync_reborn_blocker(b: &mut Battle, u: UId) {
    if !b.units[u].alive { return; }
    let (mut total, mut cap) = (0.0, 6.0);
    for o in b.units[u].blocking.clone() {
        let st = b.units[o].mem.get("rebornBlockStep").and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
        if !b.units[o].alive || b.units[o].blocked_by != Some(u) || !(st > 0.0) { continue; }
        total += st;
        let c = b.units[o].mem.get("rebornBlockCap").and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
        if c > 0.0 { cap = crate::jsmath::min(cap, c); }
    }
    let total = crate::jsmath::min(cap, total);
    if total > 0.0 { let mut bs = BuffSpec::new("reg:rebornBlocker"); bs.persist = true; bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("blockCnt".into(), total)]); b.add_buff(u, bs); }
    else { b.remove_buff_key(u, "reg:rebornBlocker"); }
}

/// kitRebornCreation 大君之触 / 仁慈之触 / 大君之赐 / 慷慨之赐: phys / arts taken × (1 − damage_resistance); its blocker +block_cnt per
/// copy (capped); the 补给车 auras' 凋亡 riders on its attacks
pub(super) fn reborn_creation(ab: &EnemyAb) -> Ability {
    let dr = rtv(ab, "dmg_res.damage_resistance", 0.9);
    let (block_step, block_cap) = (rtv(ab, "buff_to_blocker.block_cnt", 1.0), rtv(ab, "buff_to_blocker.max_valid_stack_cnt", 6.0));
    let mul = crate::jsmath::max(0.0, 1.0 - dr);
    let blocker: Rc<std::cell::Cell<Option<UId>>> = Default::default();
    let (k1, k2, k3, k4) = (blocker.clone(), blocker.clone(), blocker.clone(), blocker.clone());
    Ability {
        spawn: spawn_fn(move |bt, e, _a| {
            k1.set(None);
            bt.units[e].mem.insert("rebornCreation".into(), true.into());
            bt.units[e].mem.insert("rebornBlockStep".into(), json!(block_step));
            bt.units[e].mem.insert("rebornBlockCap".into(), json!(block_cap));
            let mut bs = BuffSpec::new("reg:rebornCreation"); bs.persist = true; bs.mods = Some(vec![("physTakenMul".into(), mul), ("artsTakenMul".into(), mul)]); bt.add_buff(e, bs);
        }),
        // each 补给车 aura held (one buff per cart kind) adds its own 凋亡 instance to an attack that lands
        dealt: ab_fn(|c, bt, e, _a| {
            let t = match c.target { Some(t) => t, None => return false };
            let shares: Vec<f64> = bt.units[e].buffs.iter().filter_map(|x| x.borrow().data.get("dsuplyEp").and_then(|v| v.as_f64())).filter(|s| *s > 0.0).collect();
            for s in shares { let atk = bt.units[e].s().atk; elem(bt, e, t, "apoptosis", atk * s); }
            false
        }),
        blocked: ab_fn(move |c, bt, e, _a| {
            let prev = k2.get();
            let cur = c.extra.get("blocker").and_then(|x| x.as_u64()).map(|x| x as UId).or(c.unit).or(bt.units[e].blocked_by);
            k2.set(cur);
            if let Some(p) = prev { if Some(p) != cur { sync_reborn_blocker(bt, p); } }
            if let Some(u) = cur { sync_reborn_blocker(bt, u); }
            false
        }),
        tick: tick_fn(move |bt, e, _a, _dt| {
            let cur = bt.units[e].blocked_by;
            if cur == k3.get() { return; }
            let prev = k3.get();
            k3.set(cur);
            if let Some(p) = prev { sync_reborn_blocker(bt, p); }
            if let Some(u) = cur { sync_reborn_blocker(bt, u); }
        }),
        death: ab_fn(move |_c, bt, _e, _a| {
            let prev = k4.get();
            k4.set(None);
            if let Some(p) = prev { sync_reborn_blocker(bt, p); }
            false
        }),
        ..Default::default() }
}

/// regulation.js DSUPLY_HOLD: the aura lingers this long after the last cart is gone or silenced
const DSUPLY_HOLD: f64 = 0.1;
/// kitDsuply 萨卡兹子裔补给车 / 改装补给车: no air targets; the earliest living, unsilenced, visible cart of its kind gives every 重生造物
/// ATK +`[attr_buff].atk` × min(n, cap) and an 凋亡 share × min(n, cap) on its attacks (one buff per cart kind)
pub(super) fn dsuply(ab: &EnemyAb) -> Vec<Ability> {
    let talent = |suffix: &str, d: f64| -> f64 {
        let end = format!("[attr_buff].{}", suffix);
        match ab.t.keys().find(|x| x.starts_with("aura.") && x.ends_with(&end)) { Some(k) => rtv(ab, k, d), None => d }
    };
    let atk = talent("atk", 0.1);
    let cap = crate::jsmath::max(0.0, crate::jsmath::round(talent("max_valid_stack_cnt", 5.0)));
    let share = rtv(ab, "aura.ep_damage_ratio", 0.1);
    vec![no_air_targets(), Ability { sil: true, tick: tick_fn(move |bt, e, _a, _dt| {
        let def = bt.units[e].def_id.clone();
        let mut lead: Option<UId> = None; let mut n = 0.0;
        for o in bt.enemies.clone() {
            if !bt.units[o].alive || bt.units[o].hidden || bt.units[o].def_id != def || bt.units[o].s().flags.has("silence") { continue; }
            if lead.is_none() { lead = Some(o); }
            n += 1.0;
        }
        if lead != Some(e) { return; }
        let v = crate::jsmath::min(cap, n);
        if !(v > 0.0) { return; }
        let key = format!("reg:dsuply:{}", def);
        for o in bt.enemies.clone() {
            if !bt.units[o].alive || bt.units[o].hidden || !bt.units[o].mem.get("rebornCreation").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false) { continue; }
            let mut bs = BuffSpec::new(&key); bs.duration = Some(DSUPLY_HOLD); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("atkPct".into(), atk * v)]);
            bs.data.insert("dsuplyEp".into(), json!(share * v));
            bt.add_buff(o, bs);
        }
    }), ..Default::default() }]
}

/// a spray in progress (kitWinbom a.spray)
#[derive(Clone)]
struct Spray { target: UId, dep_seq: u64, left: f64, timer: f64, pending_cd: Option<f64>, stand_until: f64 }
/// kitWinbom “喷射罐” / “喷爆罐”: each attack starts a spray of `Boom.attack@times` arts hits 1 s apart (scaled by ASPD; the next
/// spray `Boom.attack@cooldown` s after the start; CC or losing the target ends it); a silenced death blast (arts + cold)
pub(super) fn winbom(ab: &EnemyAb) -> Vec<Ability> {
    let times = crate::jsmath::max(1.0, crate::jsmath::round(rtv(ab, "Boom.attack@times", 3.0)));
    let cd = rtv(ab, "Boom.attack@cooldown", 4.0);
    let (boom_scale, boom_cold) = (rtv(ab, "Boom.atk_scale", 1.0), rtv(ab, "Boom.freeze", 10.0));
    let spray: Rc<RefCell<Option<Spray>>> = Default::default();
    let (s1, s2) = (spray.clone(), spray.clone());
    fn aspd_or(b: &mut Battle, e: UId) -> f64 { let a = b.units[e].s().aspd; crate::jsmath::max(10.0, if a != 0.0 && !a.is_nan() { a } else { 100.0 }) }
    vec![Ability {
        attack: ab_fn(move |c, bt, e, _a| {
            let t = match c.targets.first() { Some(&t) => t, None => return false };
            if !(times > 1.0) { return false; }
            let scale = 100.0 / aspd_or(bt, e);
            let dep = c.extra.get("targetDeployments").and_then(|x| x.as_array()).and_then(|l| l.iter().find(|p| p[0].as_u64() == Some(t as u64)).and_then(|p| p[1].as_u64())).unwrap_or(bt.units[t].deploy_seq);
            let iv = bt.units[e].s().interval;
            *s1.borrow_mut() = Some(Spray { target: t, dep_seq: dep, left: times - 1.0, timer: 1.0, pending_cd: Some(crate::jsmath::max(iv, cd * scale)), stand_until: bt.time + times * scale });
            false
        }),
        tick: tick_fn(move |bt, e, _a, dt| {
            let mut s = match s2.borrow().clone() { Some(s) => s, None => return };
            if let Some(pc) = s.pending_cd {
                bt.units[e].atk_cd = pc;
                s.pending_cd = None;
                bt.units[e].atk_stand_until = crate::jsmath::max(bt.units[e].atk_stand_until, s.stand_until);
                *s2.borrow_mut() = Some(s);
                return;
            }
            let f = bt.units[e].s().flags;
            if !can_cast(bt, e, false) || f.has("fear") || f.has("disarm") || (f.has("tremble") && bt.units[e].blocked_by.is_some()) {
                *s2.borrow_mut() = None; bt.cut_attack_stand(e); return;
            }
            let t = s.target;
            let rr = bt.units[e].base.range_radius;
            let rr1 = if rr != 0.0 && !rr.is_nan() { rr } else { 1.0 };
            let reach = rr1 + crate::sim::ALLY_COLLIDER_RADIUS;
            let valid = bt.units[t].alive && bt.units[t].deploy_seq == s.dep_seq && if bt.units[e].blocked_by == Some(t) { bt.units[t].deployed } else {
                bt.can_target_ally(e, t, true) && crate::detmath::hypot(bt.units[t].x - bt.units[e].x, bt.units[t].y - bt.units[e].y) <= reach + 1e-9 };
            if !valid { *s2.borrow_mut() = None; bt.cut_attack_stand(e); return; }
            let rate = aspd_or(bt, e) / 100.0;
            s.timer -= dt * rate;
            if s.timer > 1e-9 { *s2.borrow_mut() = Some(s); return; }
            s.timer += 1.0;
            s.left -= 1.0;
            let dep_seq = s.dep_seq;
            let left = s.left;
            *s2.borrow_mut() = Some(s);
            let ranged_shot = !(bt.units[e].blocked_by.is_some() && Some(t) == bt.units[e].blocked_by && rr1 < 1.0);
            bt.attack_seq += 1;
            let attack_id = bt.attack_seq;
            let hit = move |b2: &mut Battle, tt: Option<UId>, is_projectile: bool| {
                let tt = match tt { Some(x) => x, None => return };
                if !b2.units[tt].alive || b2.units[tt].deploy_seq != dep_seq { return; }
                if !b2.units[e].alive && !ranged_shot { return; }
                let amount = b2.units[e].s().atk * b2.units[e].eprofile.atk_scale;
                b2.deal_damage(Some(e), tt, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), is_attack: true, attack_id, is_projectile, ..Default::default() });
            };
            if ranged_shot && crate::detmath::hypot(bt.units[t].x - bt.units[e].x, bt.units[t].y - bt.units[e].y) > 0.75 {
                bt.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: t, speed: crate::sim::projectiles::speed_of("enemy"), source: Some(e), hit_dead: false, visual: "enemy",
                    on_hit: Rc::new(move |b2: &mut Battle, tgt: Option<UId>, _x: f64, _y: f64| hit(b2, tgt, true)) });
            } else { hit(bt, Some(t), false); }
            if left <= 0.0 {
                *s2.borrow_mut() = None;
                bt.units[e].atk_stand_until = crate::jsmath::max(bt.units[e].atk_stand_until, bt.time + 0.267);
            } else {
                bt.units[e].atk_stand_until = crate::jsmath::max(bt.units[e].atk_stand_until, bt.time + 1.0 / rate);
            }
        }),
        ..Default::default() }, death_boom_st(boom_scale, "arts", BOOM_RADIUS, if boom_cold > 0.0 { Some(("cold", boom_cold)) } else { None })]
}

/// regulation.js firstOnLine(b, e, dx, dy, ∞, pick): the ally a straight shot along (dx, dy) meets first (centre within 0.5
/// of the line, no more than a collider behind; nearest first, ties by id)
fn first_on_line(b: &mut Battle, e: UId, dx: f64, dy: f64, pick: &dyn Fn(&mut Battle, UId) -> bool) -> Option<UId> {
    let mut best: Option<UId> = None; let mut bd = f64::INFINITY;
    for u in allies_all(b) {
        if !pick(b, u) { continue; }
        let (ux, uy, ex, ey) = (b.units[u].x, b.units[u].y, b.units[e].x, b.units[e].y);
        let along = if dx != 0.0 { (ux - ex) * dx } else { (uy - ey) * dy };
        let off = if dx != 0.0 { (uy - ey).abs() } else { (ux - ex).abs() };
        if off >= 0.5 || along < -crate::sim::ALLY_COLLIDER_RADIUS { continue; }
        if best.is_none() || along < bd - 1e-9 || ((along - bd).abs() <= 1e-9 && b.units[u].id < b.units[best.unwrap()].id) { best = Some(u); bd = along; }
    }
    best
}

/// regulation.js axisTo(e, t): the unit step of the dominant axis from (ex, ey) towards (tx, ty) (a tie reads as a row)
fn axis_to(ex: f64, ey: f64, tx: f64, ty: f64) -> (f64, f64) {
    let (dx, dy) = (tx - ex, ty - ey);
    if dx.abs() >= dy.abs() { (if dx < 0.0 { -1.0 } else { 1.0 }, 0.0) } else { (0.0, if dy < 0.0 { -1.0 } else { 1.0 }) }
}

const GUNSHO_SHOTS: i32 = 3;
const GUNSHO_GAP: f64 = 0.1;
const GUNSHO_CLIP: f64 = 1.567;
const GUNSHO_BOLT_SPEED: f64 = 5.0;
/// kitGunsho 速射轻弩手 / 速射劲弩手 直击 (CrossAttack; the attack's turn, own trigger, clip GUNSHO_CLIP): toward the nearest
/// targetable ally in its row / column, 3 bolts GUNSHO_GAP apart, each at the first such ally in that direction then.
/// (upstream 133201de round 109, PRTS 特殊机制 §直击): only while it is not blocked, along its whole row /
/// column (the bolt's FarthestPointMovement `distance` 0: no reach of its own), 迷彩 ignored (direct_shot_pick).
pub(super) fn gunsho(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("CrossAttack").cloned();
    fn target(b: &mut Battle, e: UId) -> Option<UId> {
        let mut best: Option<UId> = None; let mut bd = f64::INFINITY;
        for u in allies_all(b) {
            if !direct_shot_pick(b, e, u) { continue; }
            let (dx, dy) = (b.units[u].x - b.units[e].x, b.units[u].y - b.units[e].y);
            if !(dy.abs() < 0.5 || dx.abs() < 0.5) { continue; }
            let d = crate::detmath::hypot(dx, dy);
            if best.is_none() || d < bd - 1e-9 || ((d - bd).abs() <= 1e-9 && b.units[u].id < b.units[best.unwrap()].id) { best = Some(u); bd = d; }
        }
        best
    }
    let fire: AbUnitFn = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let t = match target(bt, e) { Some(t) => t, None => return };
        let (dx, dy) = axis_to(bt.units[e].x, bt.units[e].y, bt.units[t].x, bt.units[t].y);
        let mut bs = BuffSpec::new("reg:gunshoAim"); bs.duration = Some(GUNSHO_CLIP); bs.flags = Some(Flags::of(&["noMove"])); bt.add_buff(e, bs);
        let shoot: Rc<dyn Fn(&mut Battle)> = Rc::new(move |b2: &mut Battle| {
            if !b2.units[e].alive || b2.units[e].hidden { return; }
            let f = b2.units[e].s().flags; if f.has("stun") || f.has("silence") { return; }
            let u = match first_on_line(b2, e, dx, dy, &|b3: &mut Battle, o: UId| direct_shot_pick(b3, e, o)) { Some(u) => u, None => return };
            let atk = b2.units[e].s().atk;
            b2.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: u, speed: GUNSHO_BOLT_SPEED, source: Some(e), hit_dead: false, visual: "enemy",
                on_hit: Rc::new(move |b3: &mut Battle, tgt: Option<UId>, _x: f64, _y: f64| { if let Some(h) = tgt { if b3.units[h].alive { hurt_tagged(b3, e, h, atk, "phys", true, &["crossBolt"]); } } }) });
        });
        if enemy_timing::enabled("cross") {
            enemy_timing::cross_shots(bt, e, false, GUNSHO_SHOTS as usize, shoot);
        } else {
            shoot(bt);
            for i in 1..GUNSHO_SHOTS { let s2 = shoot.clone(); bt.after(GUNSHO_GAP * i as f64, Rc::new(move |b2: &mut Battle, _s| s2(b2)), crate::sim::hooks::Owner::Unit(e), false); }
        }
    });
    let cond: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool> = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| bt.units[e].blocked_by.is_none() && target(bt, e).is_some());
    let mut out = vec![];
    // turn: { atk: true, clip: GUNSHO_CLIP, own: true }
    if let Some(mut a) = cd_skill(sk.as_ref(), fire, true, Some(cond)) { a.atk = true; a.clip = GUNSHO_CLIP; a.own = true; out.push(a); }
    out
}

const BOOMER_CLIP: f64 = 1.467;
const BOOMER_BOMB_SPEED: f64 = 5.0;
/// 上 / 右 / 下 / 左 as (dx, dy) (grid.js FOUR_WAYS; UP = row + 1)
const FOUR_DIRS: [(f64, f64); 4] = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)];
/// kitBoomer 无畏掷弹兵: once, unsilenced and unblocked, a damage (no 流失) puts it in 掷弹模式 for BOOMER_CLIP s (unblockable,
/// no attack, no move): a bomb up / right / down / left at the first targetable ally there, bursting in `projectile_range`
/// (ATK × atk_scale phys); then 轻装: move speed +Light.move_speed, 重量 Light.mass_level
/// (upstream 133201de round 109): each bomb is a projectile_enemy_boomer with `_ignoreCamouflage` 1 — a 迷彩
/// ally does not hide from it, a 隐匿 one does (direct_shot_pick).
pub(super) fn boomer(ab: &EnemyAb) -> Ability {
    let sk = ab.sk.get("Bomb").cloned();
    let (scale, radius) = (skb(sk.as_ref(), "atk_scale", 2.0), skb(sk.as_ref(), "projectile_range", 1.1));
    let (speed, mass) = (rtv(ab, "Light.move_speed", 0.7), rtv(ab, "Light.mass_level", -2.0));
    fn light(b: &mut Battle, e: UId, a: &Ability, speed: f64, mass: f64) {
        if !b.units[e].alive || a.st.borrow().get("mode").and_then(|x| x.as_str()) != Some("bomb") { return; }
        a.set("mode", "light".into());
        let mut bs = BuffSpec::new("reg:boomerLight"); bs.persist = true; bs.mods = Some(vec![("moveFlat".into(), speed), ("massFlat".into(), mass)]); b.add_buff(e, bs);
    }
    Ability { taken: ab_fn(move |c, bt, e, a| {
        let hp_loss = c.info.as_ref().map(|d| d.borrow().tags.iter().any(|t| t == "hpLoss")).unwrap_or(false);
        if a.st.borrow().get("mode").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false) || !bt.units[e].alive || !(bt.units[e].hp > 0.0) || hp_loss
            || bt.units[e].s().flags.has("silence") || bt.units[e].blocked_by.is_some() { return false; }
        a.set("mode", "bomb".into());
        let a2 = a.clone();
        let mut bs = BuffSpec::new("reg:boomerBomb"); bs.duration = Some(BOOMER_CLIP); bs.flags = Some(Flags::of(&["unblockable", "disarm", "noMove"]));
        bs.on_expire = Some(Rc::new(move |b2: &mut Battle, _u: UId, _b: &BuffRef, _dt: f64| light(b2, e, &a2, speed, mass)));
        bt.add_buff(e, bs);
        let atk = bt.units[e].s().atk * scale;
        for (dx, dy) in FOUR_DIRS {
            let t = match first_on_line(bt, e, dx, dy, &|b2: &mut Battle, u: UId| direct_shot_pick(b2, e, u)) { Some(t) => t, None => continue };
            bt.add_projectile(crate::sim::projectiles::ProjSpec { from: e, from_xy: None, target: t, speed: BOOMER_BOMB_SPEED, source: Some(e), hit_dead: true, visual: "enemy",
                on_hit: Rc::new(move |b2: &mut Battle, _t: Option<UId>, x: f64, y: f64| {
                    for u in area_allies(b2, e, x, y, radius) { hurt_tagged(b2, e, u, atk, "phys", true, &["boomerBomb"]); }
                }) });
        }
        false
    }), ..Default::default() }
}

const BOAR_LISTEN: f64 = 0.1;
const BOAR_BLOCK: f64 = 2.0;
const BOAR_CRASH_RADIUS: f64 = 0.5;
/// kitMhboar's shared rush state P
#[derive(Default)]
struct BoarRush { on: bool, tries: f64, n: f64, acc: f64 }
/// kitMhboar 狂暴凶豕兽: block weight 2; the rush listener (stun / freeze / levitate / bind end it, free and unblocked it starts),
/// its speed layers (one try every interval, the first `predelay` s fail), a landed attack during a rush adding moveSpeed ×
/// FirstAttack.atk_scale (and ending it), the crash aura on low-ground allies entering BOAR_CRASH_RADIUS while it walks
pub(super) fn mhboar(ab: &EnemyAb) -> Vec<Ability> {
    let ms = rtv(ab, "Rush.mhboar_t[trigger].move_speed", 0.333);
    let iv = rtv(ab, "Rush.mhboar_t[trigger].interval", 0.333);
    let tries = crate::jsmath::max(0.0, crate::jsmath::min(100.0, crate::jsmath::round(rtv(ab, "Rush.mhboar_t[trigger].trig_cnt", 35.0))));
    let predelay = rtv(ab, "Rush.mhboar_t_predelay.predelay", 3.0);
    let first_scale = rtv(ab, "FirstAttack.atk_scale", 600.0);
    let (crash_scale, crash_stun) = (rtv(ab, "Crash.atk_scale", 800.0), rtv(ab, "Crash.stun", 0.0));
    let p: Rc<RefCell<BoarRush>> = Default::default();
    fn held(b: &Battle, e: UId) -> bool { b.units[e].buffs.iter().any(|x| matches!(x.borrow().status.as_deref(), Some("stun") | Some("freeze") | Some("levitate") | Some("bind"))) }
    fn start(p: &RefCell<BoarRush>) { let mut x = p.borrow_mut(); x.on = true; x.tries = 0.0; x.n = 0.0; x.acc = 0.0; }
    fn stop(b: &mut Battle, e: UId, p: &RefCell<BoarRush>) { { let mut x = p.borrow_mut(); x.on = false; x.n = 0.0; } b.remove_buff_key(e, "reg:boarRush"); }
    fn hit(b: &mut Battle, e: UId, u: UId, amount: f64, tag: &str, on_applied: Option<Rc<dyn Fn(&mut Battle)>>) {
        b.deal_damage_req(Some(e), Some(e), u, crate::sim::attack::DmgOpts { amount, typ: "phys".into(), calculation: Some("precomputed".into()), apply_way: Some("MELEE".into()), attack_type: Some("NORMAL".into()),
            can_dodge: Some(false), is_skill: true, tags: vec!["enemyAbility".into(), tag.into()], ..Default::default() }, on_applied);
    }
    let (p1, p2, p3, p4) = (p.clone(), p.clone(), p.clone(), p.clone());
    let inside: Rc<RefCell<Vec<(UId, u64)>>> = Default::default();
    let (i1, i2) = (inside.clone(), inside.clone());
    vec![block_weight(BOAR_BLOCK), Ability { iv: BOAR_LISTEN,
        spawn: spawn_fn(move |bt, e, _a| { if bt.units[e].blocked_by.is_none() && !held(bt, e) { start(&p1); } }),
        tick: tick_fn(move |bt, e, _a, _dt| {
            if held(bt, e) { if p2.borrow().on { stop(bt, e, &p2); } return; }
            if !p2.borrow().on && bt.units[e].blocked_by.is_none() { start(&p2); }
        }), ..Default::default() }, Ability {
        tick: tick_fn(move |bt, e, _a, dt| {
            let grew_n = {
                let mut x = p3.borrow_mut();
                if !x.on || x.tries >= tries || !(iv > 0.0) { return; }
                x.acc += dt;
                let mut grew = false; let mut k = 0;
                while k < 8 && x.acc >= iv - 1e-9 && x.tries < tries {
                    x.acc -= iv; x.tries += 1.0;
                    if x.tries * iv >= predelay - 1e-9 { x.n += 1.0; grew = true; }
                    k += 1;
                }
                if grew { Some(x.n) } else { None }
            };
            if let Some(n) = grew_n { let mut bs = BuffSpec::new("reg:boarRush"); bs.persist = true; bs.mods = Some(vec![("moveMul".into(), 1.0 + ms * n)]); bt.add_buff(e, bs); }
        }),
        dealt: ab_fn(move |c, bt, e, _a| {
            let t = match c.target { Some(t) => t, None => return false };
            if !p4.borrow().on || !bt.units[t].alive || !(bt.units[t].hp > 0.0) { return false; }
            let amount = bt.units[e].s().move_speed * first_scale;
            let p5 = p4.clone();
            if amount > 0.0 { hit(bt, e, t, amount, "boarRush", Some(Rc::new(move |b2: &mut Battle| { if p5.borrow().on { stop(b2, e, &p5); } }))); }
            false
        }), ..Default::default() }, Ability {
        spawn: spawn_fn(move |_bt, _e, _a| { i1.borrow_mut().clear(); }),
        tick: tick_fn(move |bt, e, _a, _dt| {
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            let mut now: Vec<UId> = vec![];
            for u in area_allies(bt, e, x, y, BOAR_CRASH_RADIUS) {
                if !bt.units[u].ground { continue; }
                now.push(u);
                let seq = bt.units[u].deploy_seq;
                {
                    let mut ins = i2.borrow_mut();
                    match ins.iter_mut().find(|q| q.0 == u) { Some(q) => { if q.1 == seq { continue; } q.1 = seq; } None => ins.push((u, seq)) }
                }
                if !bt.units[e].moving { continue; }
                let amount = bt.units[e].s().move_speed * crash_scale;
                if amount > 0.0 { hit(bt, e, u, amount, "boarCrash", None); }
                if crash_stun > 0.0 && bt.units[u].alive { bt.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(crash_stun), source: Some(e), ..Default::default() }); }
            }
            i2.borrow_mut().retain(|q| now.contains(&q.0));
        }), ..Default::default() }]
}

const MNCTUR_BEGIN: f64 = 1.0;
const MNCTUR_COLLIDE: f64 = 0.45;
/// kitMnctur's P: mode (None / mark / run) and the marked tile's centre (x, y)
#[derive(Default)]
struct MncturState { mode: Option<&'static str>, to: Option<(f64, f64)> }
/// kitMnctur 神勇的帕拉杜利斯 冲锋 (rush): unblocked, with a non-flying targetable ally ahead in its moving direction on a clear
/// line, it marks that ally's tile, stands MNCTUR_BEGIN s, then charges straight there (unblockable, no attack) until it reaches
/// the tile or meets a non-flying ally within MNCTUR_COLLIDE (ATK × atk_scale_collide phys, applyWay NONE)
pub(super) fn mnctur(ab: &EnemyAb) -> Vec<Ability> {
    let sk = ab.sk.get("rush").cloned();
    let scale = rtv(ab, "CollideChar.atk_scale_collide", 2.0);
    let p: Rc<RefCell<MncturState>> = Default::default();
    fn heading(b: &Battle, e: UId) -> Option<(f64, f64)> {
        let r = &b.units[e].route;
        let pts = r.pts.as_ref()?;
        if !(r.pt_idx < pts.len()) { return None; }
        let q = pts[r.pt_idx];
        let (ex, ey) = (b.units[e].x, b.units[e].y);
        if (q.0 - ex).abs() < 1e-6 && (q.1 - ey).abs() < 1e-6 { return None; }
        Some(axis_to(ex, ey, q.0, q.1))
    }
    fn clear_line(b: &Battle, e: UId, t: UId, dx: f64) -> bool {
        let (ex, ey) = (b.units[e].x, b.units[e].y);
        let fixed = if dx != 0.0 { crate::jsmath::round(ey) } else { crate::jsmath::round(ex) } as i32;
        let from = if dx != 0.0 { crate::jsmath::round(ex) } else { crate::jsmath::round(ey) } as i32;
        let to = if dx != 0.0 { b.units[t].tile_c } else { b.units[t].tile_r };
        let step = if to >= from { 1 } else { -1 };
        let (mut i, mut k) = (from, 0);
        while k < 40 {
            if !(if dx != 0.0 { b.grid.walkable_ign(fixed, i, false) } else { b.grid.walkable_ign(i, fixed, false) }) { return false; }
            if i == to { return true; }
            i += step; k += 1;
        }
        false
    }
    fn ahead(b: &mut Battle, e: UId) -> Option<UId> {
        let (dx, dy) = heading(b, e)?;
        first_on_line(b, e, dx, dy, &|b2: &mut Battle, u: UId| {
            !b2.units[u].is_flying() && b2.can_target_ally(e, u, true)
                && (if dx != 0.0 { (b2.units[u].x - b2.units[e].x) * dx } else { (b2.units[u].y - b2.units[e].y) * dy }) > 0.0 && clear_line(b2, e, u, dx)
        })
    }
    fn finish(b: &mut Battle, e: UId, p: &RefCell<MncturState>) {
        if p.borrow().mode != Some("run") { return; }
        { let mut x = p.borrow_mut(); x.mode = None; x.to = None; }
        b.remove_buff_key(e, "reg:mncturRun");
        b.units[e].route.pts = None;
    }
    fn run(b: &mut Battle, e: UId, p: &RefCell<MncturState>) {
        if p.borrow().mode != Some("mark") { return; }
        if !b.units[e].alive || b.units[e].hidden || b.units[e].s().flags.has("stun") { let mut x = p.borrow_mut(); x.mode = None; x.to = None; return; }
        p.borrow_mut().mode = Some("run");
        let mut bs = BuffSpec::new("reg:mncturRun"); bs.flags = Some(Flags::of(&["unblockable", "disarm", "noMove"])); b.add_buff(e, bs);
        b.unblock(e);
    }
    let (p1, p2, p3) = (p.clone(), p.clone(), p.clone());
    let fire: AbUnitFn = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let t = match ahead(bt, e) { Some(t) => t, None => return };
        { let mut x = p1.borrow_mut(); x.mode = Some("mark"); x.to = Some((bt.units[t].tile_c as f64, bt.units[t].tile_r as f64)); }
        let mut bs = BuffSpec::new("reg:mncturMark"); bs.duration = Some(MNCTUR_BEGIN); bs.flags = Some(Flags::of(&["noMove"])); bt.add_buff(e, bs);
        let p4 = p1.clone();
        bt.after(MNCTUR_BEGIN, Rc::new(move |b2: &mut Battle, _s| run(b2, e, &p4)), crate::sim::hooks::Owner::Unit(e), false);
    });
    let cond: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool> = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| p2.borrow().mode.is_none() && bt.units[e].blocked_by.is_none() && ahead(bt, e).is_some());
    let mut out = vec![];
    // turn: { clip: MNCTUR_BEGIN } (its cooldown counts from the end of Skill_Begin; not attack-class)
    if let Some(mut a) = cd_skill(sk.as_ref(), fire, false, Some(cond)) { a.clip = MNCTUR_BEGIN; out.push(a); }
    out.push(Ability { tick: tick_fn(move |bt, e, _a, dt| {
        if p3.borrow().mode != Some("run") { return; }
        let to = match p3.borrow().to { Some(t) => t, None => return };
        let f = bt.units[e].s().flags;
        let still = f.has("stun") || f.has("bind") || f.has("groundbind") || unbalanced_now(bt, e);
        let mut arrived = false;
        if !still {
            let (px, py) = (bt.units[e].x, bt.units[e].y);
            let dist = bt.units[e].s().move_speed * crate::sim::MOVE_SCALE * dt;
            arrived = step_toward(bt, e, to.0, to.1, dist);
            let (r, c) = (crate::jsmath::round(bt.units[e].y) as i32, crate::jsmath::round(bt.units[e].x) as i32);
            if !bt.grid.walkable_ign(r, c, false) { bt.units[e].x = px; bt.units[e].y = py; arrived = true; }
        }
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let near: Vec<UId> = area_allies(bt, e, x, y, MNCTUR_COLLIDE).into_iter().filter(|&u| !bt.units[u].is_flying()).collect();
        if let Some(h) = nearest_by_id(bt, &near, x, y, f64::INFINITY) {
            let amount = bt.units[e].s().atk * scale;
            bt.deal_damage_req(Some(e), Some(e), h, crate::sim::attack::DmgOpts { amount, typ: "phys".into(), apply_way: Some("NONE".into()), attack_type: Some("NORMAL".into()),
                can_dodge: Some(false), is_skill: true, tags: vec!["enemyAbility".into(), "mncturRush".into()], ..Default::default() }, None);
            finish(bt, e, &p3);
            return;
        }
        if arrived { finish(bt, e, &p3); }
    }), ..Default::default() });
    out
}

/// kitDsdivi 诡核集养者 / 异光体集养者: once, a damage it survives below `0.hp_ratio` HP while unsilenced splits off one copy (the
/// skill's enemy_key, else itself) at ±offset_bound around its tile's centre (rng x then y) with its HP ratio; the copy never splits
pub(super) fn dsdivi(ab: &EnemyAb) -> Ability {
    let sk = ab.sk.get("0").cloned();
    let ratio = rtv(ab, "0.hp_ratio", 0.5);
    let bound = skb(sk.as_ref(), "offset_bound", 0.3);
    let child_key = sk.as_ref().and_then(|s| s.get("bs")).and_then(|b| b.get("enemy_key")).and_then(|x| x.as_str()).unwrap_or("").to_string();
    Ability { taken: ab_fn(move |_c, bt, e, a| {
        let split = bt.units[e].mem.get("dsdiviSplit").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false);
        if a.getb("done") || split || !bt.units[e].alive || bt.units[e].hidden || !(bt.units[e].hp > 0.0) { return false; }
        if bt.units[e].s().flags.has("silence") || !(bt.units[e].hp_ratio() < ratio) { return false; }
        a.set("done", true.into());
        let ox = (bt.rng.next() * 2.0 - 1.0) * bound;
        let oy = (bt.rng.next() * 2.0 - 1.0) * bound;
        let pos = (crate::jsmath::round(bt.units[e].y) + oy, crate::jsmath::round(bt.units[e].x) + ox);
        let key = if child_key.is_empty() { bt.units[e].def_id.clone() } else { child_key.clone() };
        let route = remaining_route(bt, e);
        let kids = spawn_children(bt, e, &key, 1.0, ChildOpts { pos: Some(pos), route: Some(route), ..Default::default() });
        for k in kids {
            bt.units[k].mem.insert("dsdiviSplit".into(), true.into());
            let mh = bt.units[k].s().max_hp; let r = bt.units[e].hp_ratio();
            bt.units[k].hp = crate::jsmath::min(mh, mh * r);
        }
        false
    }), ..Default::default() }
}

/// kitWdkght 沸血骑士团精锐: each other enemy's knock-down (reason 'killed') adds a stack of enhance.atk / enhance.attack_speed
pub(super) fn wdkght(ab: &EnemyAb) -> Ability {
    let (atk, aspd, cap) = (rtv(ab, "enhance.atk", 0.1), rtv(ab, "enhance.attack_speed", 5.0), rtv(ab, "enhance.max_stack_cnt", 10.0));
    Ability { spawn: spawn_fn(|bt, e, _a| watch_deaths(bt, e)),
        other_death: ab_fn(move |c, bt, e, _a| {
            let v = match c.unit { Some(v) => v, None => return false };
            if c.reason.as_deref() != Some("killed") || v == e || bt.units[v].side != Side::Enemy { return false; }
            let mut bs = BuffSpec::new("reg:wdkght"); bs.refresh = Some(Refresh::Stack); bs.stacks = Some(1.0); bs.max_stacks = Some(cap); bs.persist = true;
            bs.mods = Some(vec![("atkPct".into(), atk), ("aspd".into(), aspd)]);
            bt.add_buff(e, bs);
            false
        }), ..Default::default() }
}

/// regulation.js kitAgactr 炫目刀技厨师 (enemy_10229_agactr_2, the 「悬赏·特异III」 bounty), (upstream
/// 3fdb4754 / PR #1083, merged in 2a977b6a, DESIGN §37.497): PRTS 「使自身周围一定范围内地面敌人的攻击速度和法术抗性提升」 —
/// AuraAttributeUp within `range_radius` (2.5) on every ground enemy there, itself included, ignoring targetability, one aura
/// per cook (its own buff key: stackable), not silenceable: aspd +`attack_speed` (50), resFlat +`magic_resistance` (25),
/// defFlat +`def` (0: left out). [ASSUMED upstream] the 0.25 s refresh, the buff lasting iv + 0.1; its death clears it.
pub(super) fn agactr(ab: &EnemyAb) -> Vec<Ability> {
    let r = rtv(ab, "AuraAttributeUp.range_radius", 2.5);
    let (aspd, res, def) = (rtv(ab, "AuraAttributeUp.attack_speed", 0.0), rtv(ab, "AuraAttributeUp.magic_resistance", 0.0), rtv(ab, "AuraAttributeUp.def", 0.0));
    let mut mods: Mods = vec![];
    for (k, v) in [("aspd", aspd), ("resFlat", res), ("defFlat", def)] { if v != 0.0 && !v.is_nan() { mods.push((k.into(), v)); } }
    if !(r > 0.0) || mods.is_empty() { return vec![]; }
    const IV: f64 = 0.25;
    let apply: Rc<dyn Fn(&mut Battle, UId)> = Rc::new(move |bt: &mut Battle, e: UId| {
        let key = format!("reg:agactr:{}", bt.units[e].id);
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for o in bt.enemies_in_radius(x, y, r, false) {
            if bt.units[o].is_flying() { continue; }
            let mut bs = BuffSpec::new(&key); bs.duration = Some(IV + 0.1); bs.refresh = Some(Refresh::Replace); bs.mods = Some(mods.clone()); bs.visible = true; bt.add_buff(o, bs);
        }
    });
    let a2 = apply.clone();
    vec![Ability { iv: IV,
        spawn: spawn_fn(move |bt, e, _a| apply(bt, e)),
        tick: tick_fn(move |bt, e, _a, _dt| a2(bt, e)),
        death: ab_fn(|_c, bt, e, _a| {
            let key = format!("reg:agactr:{}", bt.units[e].id);
            for o in bt.enemies.clone() { if bt.units[o].alive { bt.remove_buff_key(o, &key); } }
            false
        }),
        ..Default::default() }]
}

const TUMOR_SLOW_KEY: &str = "reg:tumorSlow";
/// regulation.js kitTumor 畸变恶性瘤 (enemy_1138_tumor: the 变异沙地兽α / 岩蛛α / 巨岩蛛α splits and 巨岩蛛α's SummonToken),
/// (upstream dcdda806 / PR #1092, merged in 7aa1b775, + 260a5a2b r112, DESIGN §37.514; PRTS 「被阻挡时使阻挡单位
/// 攻击速度极大幅降低」): the unit blocking it gets aspdMul 1 + `atkSpeedDown.attack_speed` (−0.8 → ×0.2, a direct multiplier on
/// the attack speed, upstream's live-battle check 海沫 168 → 33), not stacking across several tumors on the same blocker, not
/// silenceable; synced on 'blocked' and every tick, and taken off when the block ends on any path ('unblocked', before the
/// blocker's next swing), when the tumor dies, or when its blocker changes — unless another living tumor still holds that
/// blocker.
pub(super) fn tumor(ab: &EnemyAb) -> Vec<Ability> {
    let delta = rtv(ab, "atkSpeedDown.attack_speed", -0.8);
    let mul = crate::jsmath::max(0.0, 1.0 + delta);
    if !(mul < 1.0) { return vec![]; }
    fn host_of(a: &Ability) -> Option<UId> { a.st.borrow().get("host").and_then(|x| x.as_u64()).map(|x| x as UId) }
    fn release(b: &mut Battle, e: UId, a: &Ability) {
        let prev = match host_of(a) { Some(p) => p, None => return };
        a.set("host", Value::Null);
        if b.units[prev].alive && !b.units[prev].blocking.iter().any(|&o| o != e && b.units[o].alive && b.units[o].def_id == b.units[e].def_id) { b.remove_buff_key(prev, TUMOR_SLOW_KEY); }
    }
    fn sync(b: &mut Battle, e: UId, a: &Ability, mul: f64) {
        let host = b.units[e].blocked_by.filter(|&h| b.units[h].alive);
        let cur = host_of(a);
        if cur.is_some() && cur != host { release(b, e, a); }
        if let Some(h) = host {
            a.set("host", (h as u64).into());
            if b.units[h].find_buff(TUMOR_SLOW_KEY).is_none() {
                let mut bs = BuffSpec::new(TUMOR_SLOW_KEY); bs.duration = Some(f64::INFINITY); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspdMul".into(), mul)]); b.add_buff(h, bs);
            }
        }
    }
    vec![Ability { iv: 0.0,
        blocked: ab_fn(move |_c, bt, e, a| { sync(bt, e, a, mul); false }),
        // a push / pull / hiding / block count drop ends the block before the blocker's attack this tick (DESIGN §37.514)
        unblocked: ab_fn(|_c, bt, e, a| { release(bt, e, a); false }),
        tick: tick_fn(move |bt, e, a, _dt| sync(bt, e, a, mul)),
        death: ab_fn(|_c, bt, e, a| { release(bt, e, a); false }),
        ..Default::default() }]
}

/// regulation.js kitSnslime(ab, e): the 冰爆源石虫 death blast, its radius the rawRangeRadius
pub(super) fn snslime_2(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let (scale, cold) = (rtv(ab, "boom.atk_scale", 0.0), rtv(ab, "boom.freeze", 0.0));
    let r = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|v| *v > 0.0).unwrap_or(BOOM_RADIUS);
    vec![death_boom_st(scale, "phys", r, if cold > 0.0 { Some(("cold", cold)) } else { None })]
}

/// regulation.js kitMtrbty: its first attack is a headshot (×scale, then melee); the first hit disarms / drains SP
pub(super) fn mtrbty(ab: &EnemyAb) -> Vec<Ability> {
    let (scale, disarm, sp, trap) = (rtv(ab, "shotbuff.attack@headshot_atk_scale", 1.5), rtv(ab, "shotbuff.attack@headshot_disarmed_duration", 15.0), rtv(ab, "shotbuff.attack@headshot_sp", -1.0), rtv(ab, "shotbuff.attack@headshot_trapdamage", 5000.0));
    vec![Ability {
        hit_out: ab_fn(move |c, bt, e, a| {
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if a.getb("spent") || !d.borrow().is_attack { return false; }
            a.set("spent", true.into());
            d.borrow_mut().mul *= scale;
            bt.units[e].mem.insert("_profileMelee".into(), true.into());
            false
        }),
        dealt: ab_fn(move |c, bt, e, a| {
            let u = match c.target { Some(u) => u, None => return false };
            if a.getb("paid") { return false; }
            a.set("paid", true.into());
            if disarm > 0.0 && bt.units[u].alive { bt.apply_status(u, "disarm", crate::sim::status::StatusOpts { duration: Some(disarm), source: Some(e), ..Default::default() }); }
            if sp != 0.0 { if let Some(sk) = bt.units[u].skill.as_mut() { sk.sp = crate::jsmath::max(0.0, sk.sp + sp); } }
            if trap > 0.0 && bt.units[u].kind == Kind::Device && bt.units[u].alive { hurt(bt, e, u, trap, "arts"); }
            false
        }),
        ..Default::default() }]
}

/// regulation.js kitAcblk: stealth + an aura: operators within the radius block one less
pub(super) fn acblk(ab: &EnemyAb) -> Vec<Ability> {
    let (radius, block) = (rtv(ab, "Aura.range_radius", 1.8), rtv(ab, "Aura.block_cnt", -1.0));
    vec![stealth(), Ability { tick: tick_fn(move |bt, e, _a, _dt| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let list = bt.allies_in_radius(x, y, radius, None, false);
        for u in list {
            if !aura_selectable(bt, u) || bt.units[u].kind != Kind::Op { continue; }
            let mut bs = BuffSpec::new("reg:blockdown"); bs.duration = Some(0.25 + 0.1); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("blockCnt".into(), block)]); bs.visible = true;
            bt.add_buff(u, bs);
        }
    }), ..Default::default() }]
}

pub(super) fn achest() -> Vec<Ability> {
    vec![Ability { spawn: spawn_fn(|bt, e, _a| { // regulation.js kitAchest: no attack, never moves
        bt.units[e].eprofile.no_attack = true;
        let mut bs = BuffSpec::new("reg:hostage"); bs.persist = true; bs.flags = Some(Flags::of(&["noMove"])); bt.add_buff(e, bs);
    }), ..Default::default() }]
}
