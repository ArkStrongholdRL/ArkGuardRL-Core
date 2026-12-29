//! server/sim/content/enemies/leaders.js
use super::{AbUnitFn, Ability, EnemyAb};
use super::archetypes::{
    arts_barrier, blink_forward, cd_skill, free_all_prisoners, low_hp_buff, max_targets, nth_attack_status,
    on_hit_status, path_keys_ahead, reborn_all, reborn_full, reborn_with, reborn_x, resist_ab, splash_attack,
    splash_attack_each, unbalanced,
};
use super::helpers::{
    ab_fn, all_targets, allies_all, area_allies, area_allies_in_tiles, area_allies_plus, area_selectable,
    aura_allies, by_priority, hurt, hurt_with, nth_of, skb, sknum, sort_by_then_aggro, spawn_fn, step_of,
    target_and_area, targets_near, tick_fn, unbalanced_now, watch_deaths, with_turn,
};
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// 弧光锋卫: while 失衡, 无来源 true damage every interval
pub(super) fn unbalanced_bleed(ab: &EnemyAb) -> Ability {
    let v = ab.t(&["unbalanced_bleed.damage"]).unwrap_or(0.0);
    let iv = step_of(Some(ab.t(&["unbalanced_bleed.interval"]).unwrap_or(0.0)), 0.066);
    Ability { tick: tick_fn(move |bt, e, a, dt| {
        if !(v > 0.0 && iv > 0.0) || !unbalanced_now(bt, e) { a.set("bleed", 0.into()); return; }
        let mut acc = a.getn("bleed") + dt;
        let mut guard = 0;
        while acc >= iv - 1e-9 && bt.units[e].alive && guard < 8 {
            guard += 1; acc -= iv;
            bt.deal_damage(None, e, crate::sim::attack::DmgOpts { amount: v, typ: "true".into(), can_dodge: Some(false), sourceless: true, tags: vec!["dot".into(), "periodic".into(), "unbalanced".into()], ..Default::default() });
        }
        a.set("bleed", acc.into());
    }), ..Default::default() }
}

pub(super) fn cqbw(b: &Battle, e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("C4").cloned();
    let rr = b.units[e].base.range_radius;
    let r = skb(s.as_ref(), "range_radius", rr); let scale = skb(s.as_ref(), "atk_scale", 1.0);
    cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let l = targets_near(bt, e2, r); let l = by_priority(bt, e2, l);
        let n = if bt.units[e2].hp_ratio() < 0.5 { 2 } else { 1 };
        for &t in l.iter().take(n) {
            let (x, y) = (bt.units[t].x, bt.units[t].y);
            bt.after(1.0, Rc::new(move |b2: &mut Battle, _s| {
                let area = area_allies(b2, e2, x, y, 1.0);
                for u in target_and_area(b2, t, area) { let atk = b2.units[e2].s().atk; hurt(b2, e2, u, atk * scale, "phys"); }
            }), crate::sim::hooks::Owner::None, false);
        }
    }), false, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !targets_near(bt, e2, r).is_empty()))).map(|a| with_turn(b, a, "enemy_1504_cqbw", "C4", true)).into_iter().collect()
}

/// leaders.js kitDekght(ab): rage when the other 凋零骑士 / 腐败骑士 dies
fn dekght_partner(ab: &EnemyAb) -> Ability {
    let rage = vec![("atkPct".to_string(), ab.t(&["triggerrage.atk"]).unwrap_or(0.0)), ("aspd".to_string(), ab.t(&["triggerrage.attack_speed"]).unwrap_or(0.0)), ("moveMul".to_string(), 1.0 + ab.t(&["triggerrage.move_speed"]).unwrap_or(0.0))];
    Ability { spawn: spawn_fn(|bt, e2, _a| watch_deaths(bt, e2)),
        other_death: ab_fn(move |c, bt, e2, a| {
            let u = match c.unit { Some(u) => u, None => return false };
            if a.getb("raged") || u == e2 || !bt.units[u].def_id.contains("enemy_1513_dekght") { return false; }
            a.set("raged", true.into());
            let mut bs = BuffSpec::new("ab:rage"); bs.mods = Some(rage.clone()); bs.persist = true; bs.visible = true; bt.add_buff(e2, bs);
            false
        }), ..Default::default() }
}

pub(super) fn dekght2(b: &Battle, e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let rage = vec![("atkPct".to_string(), ab.t(&["triggerrage.atk"]).unwrap_or(0.0)), ("aspd".to_string(), ab.t(&["triggerrage.attack_speed"]).unwrap_or(0.0)), ("moveMul".to_string(), 1.0 + ab.t(&["triggerrage.move_speed"]).unwrap_or(0.0))];
    let partner = Ability { spawn: spawn_fn(|bt, e2, _a| watch_deaths(bt, e2)),
        other_death: ab_fn(move |c, bt, e2, a| {
            let u = match c.unit { Some(u) => u, None => return false };
            if a.getb("raged") || u == e2 || !bt.units[u].def_id.contains("enemy_1513_dekght") { return false; }
            a.set("raged", true.into());
            let mut bs = BuffSpec::new("ab:rage"); bs.mods = Some(rage.clone()); bs.persist = true; bs.visible = true; bt.add_buff(e2, bs);
            false
        }), ..Default::default() };
    let s = ab.sk.get("TripleAttack").cloned();
    let (delay, scale) = (skb(s.as_ref(), "dekght_2[aoe].interval", 0.0), skb(s.as_ref(), "dekght_2[aoe].atk_scale", 1.0));
    let rr = b.units[e].base.range_radius; let r = if rr != 0.0 && !rr.is_nan() { rr } else { 2.5 };
    let mut out = vec![partner, max_targets(2.0)];
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let l = targets_near(bt, e2, r); let l = by_priority(bt, e2, l);
        for &t in l.iter().take(3) {
            let (tr, tc) = (bt.units[t].tile_r, bt.units[t].tile_c);
            bt.after(delay, Rc::new(move |b2: &mut Battle, _s| {
                if !b2.units[e2].alive { return; }
                let area = area_allies_plus(b2, e2, tr, tc);
                for u in target_and_area(b2, t, area) { let atk = b2.units[e2].s().atk; hurt(b2, e2, u, atk * scale, "arts"); }
            }), crate::sim::hooks::Owner::Unit(e2), false);
        }
    }), false, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !targets_near(bt, e2, r).is_empty()))) { out.push(with_turn(b, a, "enemy_1513_dekght_2", "TripleAttack", true)); }
    out
}

/// leaders.js segDist(px, py, ax, ay, bx, by): distance from p to the segment a–b
fn seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let (dx, dy) = (bx - ax, by - ay); let l = dx * dx + dy * dy;
    let t = if l > 0.0 { crate::jsmath::max(0.0, crate::jsmath::min(1.0, ((px - ax) * dx + (py - ay) * dy) / l)) } else { 0.0 };
    crate::sim::detmath::hypot(px - (ax + t * dx), py - (ay + t * dy))
}

/// leaders.js doubleHit(on, extra): a second normal hit on the same target (same type, defIgnorePct from `pen`)
fn double_hit(on: Rc<dyn Fn() -> bool>, pen: Option<Rc<dyn Fn(&Battle, Option<UId>, UId) -> f64>>) -> Ability {
    Ability { dealt: ab_fn(move |c, bt, e, _a| {
        if !on() { return false; }
        let t = match c.target { Some(t) if bt.units[t].alive => t, _ => return false };
        let atk = bt.units[e].s().atk;
        let ty = c.info.as_ref().map(|d| d.borrow().typ.clone()).unwrap_or_else(|| "phys".into());
        let dip = pen.as_ref().map(|f| f(bt, c.target, e)).unwrap_or(0.0);
        bt.deal_damage(Some(e), t, crate::sim::attack::DmgOpts { amount: atk, typ: ty, can_dodge: Some(true), tags: vec!["enemyAbility".into(), "secondHit".into()], def_ignore_pct: dip, ..Default::default() });
        false
    }), ..Default::default() }
}

/// leaders.js kitMace(ab) 锏: 抵抗; DEF penetration against its blocker; 【速杀】 blinks through its blocker hitting those on
/// the way; 【肆虐风雪】 AoE (the attack's turn); KO ⇒ second form: stealth, more penetration, double hits, 【瞬息杀机】 at every
/// ClearSp.hp_ratio of max HP lost (SP cleared + disarm around it)
pub(super) fn mace(b: &Battle, ab: &EnemyAb) -> Vec<Ability> {
    use std::cell::Cell;
    let pen1 = ab.t(&["DefPenetrate.enemy_blkswb_t_2.def_penetrate"]).unwrap_or(0.0);
    let pen2 = ab.t(&["DefPenetrate.enemy_blkswb_t_2[reborn].def_penetrate"]).unwrap_or(pen1);
    let (cr, cdur, crr) = (ab.t(&["ClearSp.hp_ratio"]).unwrap_or(0.0), ab.t(&["ClearSp.duration"]).unwrap_or(0.0), ab.t(&["ClearSp.range_radius"]).unwrap_or(0.0));
    let form2 = Rc::new(Cell::new(false));
    let next = Rc::new(Cell::new(1.0f64));
    let pen_on: Rc<dyn Fn(&Battle, Option<UId>, UId) -> f64> = { let f = form2.clone(); Rc::new(move |bt: &Battle, t: Option<UId>, e: UId| if t.is_some() && t == bt.units[e].blocked_by { if f.get() { pen2 } else { pen1 } } else { 0.0 }) };
    let mut out = vec![resist_ab(ab, &[])];
    let (p1, f1, n1) = (pen_on.clone(), form2.clone(), next.clone());
    out.push(Ability {
        hit_out: ab_fn(move |c, bt, e, _a| {
            let p = p1(bt, c.target, e);
            if let Some(d) = &c.info { if d.borrow().is_attack && p > 0.0 { let v = crate::jsmath::min(1.0, d.borrow().def_ignore_pct + p); d.borrow_mut().def_ignore_pct = v; } }
            false
        }),
        taken: ab_fn(move |_c, bt, e, _a| {
            if !f1.get() || !(cr > 0.0) { return false; }
            let mut guard = 0;
            while bt.units[e].alive && bt.units[e].hp_ratio() <= n1.get() - cr + 1e-9 && n1.get() - cr > 1e-9 && { let g = guard; guard += 1; g < 64 } {
                let prev = n1.get();
                n1.set(prev - cr);
                if n1.get() == prev { break; }
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for u in area_allies(bt, e, x, y, crr) {
                    let ok = bt.units[u].skill.as_ref().map(|s| !s.no_skill && s.kind != "passive" && !s.active).unwrap_or(false) && bt.skill_sp_cost(u) > 0.0;
                    if ok { let s = bt.units[u].skill.as_mut().unwrap(); s.sp = 0.0; s.charges = 0.0; }
                    if cdur > 0.0 { bt.apply_status(u, "disarm", crate::sim::status::StatusOpts { duration: Some(cdur), source: Some(e), ..Default::default() }); }
                }
            }
            false
        }),
        ..Default::default() });
    let f2 = form2.clone();
    out.push(double_hit(Rc::new(move || f2.get()), Some(pen_on.clone())));
    // 【速杀】: its blocker is hit; the others on the way (within 0.5 of the blink segment) as an area selection
    let blink = |s: Option<Value>| -> AbUnitFn {
        let (dist, sc) = (skb(s.as_ref(), "dist", 1.5), skb(s.as_ref(), "atk_scale", 1.0));
        Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
            let bl = bt.units[e].blocked_by;
            let from = match blink_forward(bt, e, dist) { Some(f) => f, None => return };
            for u in allies_all(bt) {
                let (ux, uy, ex, ey) = (bt.units[u].x, bt.units[u].y, bt.units[e].x, bt.units[e].y);
                if Some(u) != bl && (seg_dist(ux, uy, from.0, from.1, ex, ey) > 0.5 || !area_selectable(bt, e, u)) { continue; }
                let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * sc, "phys");
            }
        })
    };
    let circle = |s: Option<Value>| -> AbUnitFn {
        let (r, sc) = (skb(s.as_ref(), "range_radius", 0.0), skb(s.as_ref(), "atk_scale", 1.0));
        Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            for u in area_allies(bt, e, x, y, r) { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * sc, "phys"); }
        })
    };
    let in_r = |s: Option<Value>| -> f64 { let v = skb(s.as_ref(), "range_radius", 0.0); if v != 0.0 && !v.is_nan() { v } else { 0.0 } };
    for (pk, second) in [("Blink", false), ("Blink2", true)] {
        let s = ab.sk.get(pk).cloned();
        let f = form2.clone();
        if let Some(a) = cd_skill(s.as_ref(), blink(s.clone()), false, Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| f.get() == second && bt.units[e].blocked_by.is_some()))) { out.push(a); }
    }
    for (pk, second) in [("CircleAttack", false), ("CircleAttack2", true)] {
        let s = ab.sk.get(pk).cloned();
        let (f, r) = (form2.clone(), in_r(s.clone()));
        if let Some(a) = cd_skill(s.as_ref(), circle(s.clone()), false, Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| f.get() == second && !targets_near(bt, e, r).is_empty()))) {
            out.push(with_turn(b, a, "enemy_1525_blkswb", pk, true));
        }
    }
    let (f3, n3) = (form2.clone(), next.clone());
    out.push(reborn_all(ab.t(&["Reborn.duration"]).unwrap_or(0.0), 1.0, ab.t(&["Reborn.invincible"]).unwrap_or(0.0), false, None, Some(Rc::new(move |bt: &mut Battle, e: UId| {
        f3.set(true); n3.set(1.0);
        let mut bs = BuffSpec::new("ab:stealth"); bs.flags = Some(Flags::of(&["stealth"])); bs.persist = true; bt.add_buff(e, bs);
    }))));
    out
}

/// leaders.js kitWolfLord(ab) 扎罗，“狼之主”: first form −Passive.damage_resistance damage taken, not stunnable, 【溶血骇惧】
/// (FearCage: up to max_target operators −ASPD and a growing HP loss; cured once it lost hp_ratio_offset of its HP; its SP
/// stands still while one is caught); KO ⇒ a Reborn.duration s 重生 (HP refills, 【远古威慑】) ⇒ second form: ranged double
/// hits within WOLF_RANGE, ATK / BAT up, invincible at first, 【远古威慑】 on
pub(super) fn wolf_lord(b: &Battle, ab: &EnemyAb) -> Vec<Ability> {
    use std::cell::Cell;
    const WOLF_RANGE: f64 = 1.25; const WOLF_AWE_RADIUS: f64 = 1.5; const WOLF_AWE_ASPD: f64 = -50.0;
    const CAGE: &str = "ab:fearCage";
    let fc = ab.sk.get("FearCage").cloned();
    let form2 = Rc::new(Cell::new(false));
    let caught_n = Rc::new(Cell::new(0.0f64));
    let wait_until = Rc::new(Cell::new(f64::NEG_INFINITY));
    let any_caught = |bt: &Battle| allies_all(bt).into_iter().any(|u| bt.units[u].find_buff(CAGE).is_some());
    let cure = |bt: &mut Battle| { for u in allies_all(bt) { if let Some(d) = bt.units[u].find_buff(CAGE) { bt.remove_buff(u, &d); } } };
    let awe = |bt: &mut Battle, e: UId| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for u in aura_allies(bt, x, y, WOLF_AWE_RADIUS) {
            let mut bs = BuffSpec::new("ab:ancientAwe"); bs.duration = Some(0.2 + 0.1); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), WOLF_AWE_ASPD)]); bs.visible = true;
            bt.add_buff(u, bs);
        }
    };
    let dres = ab.t(&["Passive.damage_resistance"]).unwrap_or(0.0);
    let (fsp, fwait, cut) = (skb(fc.as_ref(), "sp", 0.0), skb(fc.as_ref(), "duration_wait", 0.0), skb(fc.as_ref(), "hp_ratio_offset", 0.2).abs());
    let has_fc = fc.is_some();
    let (f1, c1, w1) = (form2.clone(), caught_n.clone(), wait_until.clone());
    let mut out = vec![Ability {
        spawn: spawn_fn(move |bt, e, _a| {
            if let Some(x) = super::ab_of_opt(bt, e) { let mut x = x.borrow_mut(); let mut im = x.immune.clone().unwrap_or_default(); if !im.iter().any(|s| s == "stun") { im.push("stun".into()); } x.immune = Some(im); }
            let mut bs = BuffSpec::new("ab:wolfGuard"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("dmgTakenMul".into(), 1.0 - dres)]); bt.add_buff(e, bs);
        }),
        iv: 0.1,
        tick: tick_fn(move |bt, e, _a, dt| {
            if f1.get() { awe(bt, e); return; }
            if !has_fc { return; }
            let mut n = 0.0;
            for u in allies_all(bt) {
                let d = match bt.units[u].find_buff(CAGE) { Some(d) => d, None => continue };
                let (src, hp0) = { let x = d.borrow(); (x.data.get("src").and_then(|v| v.as_u64()), x.data.get("hp0").and_then(|v| v.as_f64()).unwrap_or(f64::NAN)) };
                if src != Some(e as u64) { continue; }
                if bt.units[e].hp_ratio() <= hp0 - cut + 1e-9 { bt.remove_buff(u, &d); } else { n += 1.0; }
            }
            // P.cast: the FearCage skill (tagged at attach)
            let cast = super::ab_of_opt(bt, e).and_then(|x| x.borrow().list.iter().find(|a| a.st.borrow().get("tag").and_then(|v| v.as_str()) == Some("wolfCast")).cloned());
            if let Some(cast) = cast {
                if n < c1.get() {
                    cast.set("left", (cast.getn("left") - fsp * (c1.get() - n)).into());
                    if n == 0.0 { w1.set(bt.time + fwait); }
                }
                if n > 0.0 || bt.time < w1.get() { cast.set("left", (cast.getn("left") + dt).into()); }
            }
            c1.set(n);
        }),
        ..Default::default() }];
    // 【溶血骇惧】 every spCost s, first form only, never during its 静默; cast in the attack's turn
    if let Some(s) = fc.clone() {
        let (sp, cd, icd) = (sknum(Some(&s), "sp"), sknum(Some(&s), "cd"), sknum(Some(&s), "icd"));
        let (maxt, aspd) = (skb(Some(&s), "max_target", 3.0), skb(Some(&s), "attack_speed", 0.0));
        let (ramp, peak) = (crate::jsmath::max(1.0, skb(Some(&s), "duration_bleed", 40.0)), skb(Some(&s), "hp_ratio", 0.0));
        let fire: AbUnitFn = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
            let mut l: Vec<UId> = all_targets(bt, e).into_iter().filter(|&u| bt.units[u].kind == Kind::Op && bt.units[u].find_buff(CAGE).is_none()).collect();
            bt.rng.shuffle(&mut l);
            let take = if maxt.is_finite() { crate::jsmath::max(0.0, maxt) as usize } else { l.len() };
            l.truncate(take.min(l.len()));
            for u in l {
                let mut bs = BuffSpec::new(CAGE); bs.refresh = Some(Refresh::Replace); bs.visible = true; bs.interval = 1.0;
                bs.data.insert("src".into(), json!(e as u64)); let hr = bt.units[e].hp_ratio(); bs.data.insert("hp0".into(), json!(hr)); bs.data.insert("t0".into(), json!(bt.time));
                bs.mods = Some(vec![("aspd".into(), aspd)]);
                bs.on_tick = Some(Rc::new(move |b2: &mut Battle, unit: UId, buff: &BuffRef, _dt: f64| {
                    if !b2.units[e].alive || b2.units[e].removed { b2.remove_buff(unit, buff); return; }
                    let t0 = buff.borrow().data.get("t0").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let k = crate::jsmath::min(1.0, (b2.time - t0) / ramp);
                    let mh = b2.units[unit].s().max_hp;
                    b2.deal_hp_lose(unit, mh * peak * k, Some(e), vec![], false);
                }));
                bt.add_buff(u, bs);
            }
        });
        let (f2, w2) = (form2.clone(), wait_until.clone());
        let cond: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool> = Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
            !f2.get() && !any_caught(bt) && bt.time >= w2.get() && all_targets(bt, e).into_iter().any(|u| bt.units[u].kind == Kind::Op)
        });
        let a = Ability { sil: false, cd: Some(if sp != 0.0 && !sp.is_nan() { sp } else { cd }), icd: if sp != 0.0 && !sp.is_nan() { sp } else { icd }, fire: Some(fire), cond: Some(cond), pr: sknum(Some(&s), "pr"), ..Default::default() };
        a.set("tag", "wolfCast".into());
        out.push(with_turn(b, a, "enemy_1535_wlfmster", "FearCage", true));
    }
    let f3 = form2.clone();
    out.push(double_hit(Rc::new(move || f3.get()), None));
    let rdur = ab.t(&["Reborn.duration"]);
    let (ratk, rbat) = (ab.t(&["Passive2.atk"]).unwrap_or(0.0), ab.t(&["Passive2.base_attack_time"]).unwrap_or(0.0));
    let f4 = form2.clone();
    out.push(reborn_x(rdur.unwrap_or(0.0), 1.0, ab.t(&["Passive2.invincible_time"]).unwrap_or(0.0), false,
        Some(Rc::new(move |bt: &mut Battle, e: UId| {
            cure(bt);
            bt.remove_buff_key(e, "ab:wolfGuard");
            if let Some(x) = super::ab_of_opt(bt, e) { if let Some(im) = x.borrow_mut().immune.as_mut() { im.retain(|s| s != "stun"); } }
        })),
        Some(Rc::new(move |bt: &mut Battle, e: UId, t: f64| {
            let dur = rdur.unwrap_or(1.0);
            let mh = bt.units[e].s().max_hp;
            bt.units[e].hp = crate::jsmath::max(1.0, mh * crate::jsmath::min(1.0, t / crate::jsmath::max(bt.dt, dur)));
            awe(bt, e);
        })),
        Some(Rc::new(move |bt: &mut Battle, e: UId| {
            f4.set(true);
            bt.units[e].mem.insert("_profileMelee".into(), json!(false));
            bt.units[e].base.range_radius = crate::jsmath::max(if bt.units[e].base.range_radius.is_nan() { 0.0 } else { bt.units[e].base.range_radius }, WOLF_RANGE);
            let bat = bt.units[e].base.bat; let bat = if bat != 0.0 && !bat.is_nan() { bat } else { 1.0 };
            let mut bs = BuffSpec::new("ab:wolfRage"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("atkPct".into(), ratk), ("batPct".into(), rbat / bat)]); bt.add_buff(e, bs);
        }))));
    out
}

pub(super) fn ymgds(ab: &EnemyAb) -> Vec<Ability> {
    let st = ab.t(&["StunAfterUnbalance.stun"]).unwrap_or(0.0); vec![unbalanced(Rc::new(move |bt, e, _a, _x| { if st > 0.0 { bt.apply_status(e, "stun", crate::sim::status::StatusOpts { duration: Some(st), ..Default::default() }); } }))]
}

pub(super) fn crowns(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("blink").cloned(); let dist = skb(s.as_ref(), "dist", 1.5);
    cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| { blink_forward(bt, e, dist); }), true, Some(Rc::new(|bt: &mut Battle, e: UId, _a: &Rc<Ability>| bt.units[e].blocked_by.is_some()))).into_iter().collect()
}

/// 拥霜羽兽: no air targets; unbalanced once ⇒ no attack, unblockable, faster (castSlot: display only)
pub(super) fn xdpeng(ab: &EnemyAb) -> Vec<Ability> {
    let ms = ab.t(&["speed.move_speed"]).unwrap_or(0.0);
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }), ..Default::default() },
        unbalanced(Rc::new(move |bt: &mut Battle, e: UId, a: &Rc<Ability>, _x: f64| {
            if a.getb("done") { return; }
            a.set("done", true.into());
            bt.units[e].eprofile.no_attack = true;
            let mut bs = BuffSpec::new("ab:noEgg"); bs.persist = true; bs.visible = true; bs.flags = Some(Flags::of(&["unblockable"])); bs.mods = Some(vec![("moveMul".into(), 1.0 + ms)]);
            bt.add_buff(e, bs);
        })),
    ]
}

/// 喷气人: blocked → 飞行模式 for TakeOff.duration s (float, unblockable, 失衡免疫, faster), braking up / landing
pub(super) fn balloon(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("TakeOff").cloned();
    let (dur, ms) = (skb(s.as_ref(), "duration", 0.0), skb(s.as_ref(), "balloon_s[fly].move_speed", 0.0));
    const BRAKE_UP: f64 = 1.5; const LANDING: f64 = 1.333;
    cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let mut bs = BuffSpec::new("ab:takeoff"); bs.duration = Some(dur); bs.flags = Some(Flags::of(&["unblockable", "float", "noDisplace"])); bs.mods = Some(vec![("moveMul".into(), 1.0 + ms)]); bs.visible = true;
        bs.on_expire = Some(Rc::new(move |b2: &mut Battle, _u: UId, _bf: &BuffRef, _dt: f64| {
            if b2.units[e2].alive { let mut l = BuffSpec::new("ab:landing"); l.duration = Some(LANDING); l.flags = Some(Flags::of(&["unblockable"])); l.mods = Some(vec![("moveMul".into(), 0.1)]); b2.add_buff(e2, l); }
        }));
        bt.add_buff(e2, bs);
        let mut br = BuffSpec::new("ab:takeoffBrake"); br.duration = Some(BRAKE_UP); br.mods = Some(vec![("moveMul".into(), 0.1)]); bt.add_buff(e2, br);
    }), false, Some(Rc::new(|bt: &mut Battle, e2: UId, _a: &Rc<Ability>| bt.units[e2].blocked_by.is_some()))).into_iter().collect()
}

/// leaders.js kitWarden: 狱警形态 (ranged arts, RES up, every (sp+1)th attack stuns several) → 杀手形态 (frees prisoners, armour piercing)
pub(super) fn jakill(ab: &EnemyAb) -> Vec<Ability> {
    let en = |k: &str| ab.t(&[&format!("enhance.{}", k)]).unwrap_or(0.0);
    let (e_res, e_def, e_atk, e_bat, e_ms) = (en("magic_resistance"), en("def"), en("atk"), en("base_attack_time"), en("move_speed"));
    let (iron, pierce) = (ab.sk.get("ironsandstorm").cloned(), ab.sk.get("armorpiercing").cloned());
    let pen = pierce.as_ref().and_then(|p| p.get("bb")).and_then(|bb| bb.get("def_penetrate")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0);
    let ptimes = crate::jsmath::min(64.0, pierce.as_ref().and_then(|p| p.get("bb")).and_then(|bb| bb.get("times")).and_then(|x| x.as_f64()).filter(|v| v.is_finite()).unwrap_or(1.0));
    let (iron_max, iron_stun) = (skb(iron.as_ref(), "max_target", 1.0), skb(iron.as_ref(), "stun", 0.0));
    let p: Rc<RefCell<(bool, f64, bool)>> = Default::default(); // (killer, n, power)
    let (p1, p2, p3, p4, p5) = (p.clone(), p.clone(), p.clone(), p.clone(), p.clone());
    let (iron1, pierce1, iron2, pierce2) = (iron.clone(), pierce.clone(), iron.is_some(), pierce.is_some());
    vec![Ability {
        spawn: spawn_fn(move |bt, e, _a| {
            super::ab_of(bt, e).borrow_mut().atk_type = Some("arts".into());
            bt.units[e].mem.insert("_profileMelee".into(), false.into());
            let mut bs = BuffSpec::new("ab:warden"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("resFlat".into(), e_res)]); bt.add_buff(e, bs);
        }),
        before: ab_fn(move |_c, _bt, _e, _a| {
            let mut st = p1.borrow_mut();
            let s = if st.0 { pierce1.as_ref() } else { iron1.as_ref() };
            st.2 = s.is_some() && (st.1 + 1.0) % nth_of(s) == 0.0;
            false
        }),
        hit_out: ab_fn(move |c, _bt, _e, _a| {
            let st = p2.borrow();
            if let Some(d) = &c.info { if st.0 && st.2 && d.borrow().is_attack { let v = crate::jsmath::min(1.0, d.borrow().def_ignore_pct + pen); d.borrow_mut().def_ignore_pct = v; } }
            false
        }),
        dealt: ab_fn(move |c, bt, e, _a| {
            let (killer, power) = { let st = p3.borrow(); (st.0, st.2) };
            if !killer || !power || !pierce2 { return false; }
            let t = match c.target { Some(t) => t, None => return false };
            let mut i = 1.0;
            while i < ptimes && bt.units[t].alive {
                let atk = bt.units[e].s().atk;
                bt.deal_damage(Some(e), t, crate::sim::attack::DmgOpts { amount: atk, typ: "phys".into(), def_ignore_pct: pen, can_dodge: Some(true), is_skill: true, tags: vec!["enemyAbility".into(), "armorPiercing".into()], ..Default::default() });
                i += 1.0;
            }
            false
        }),
        attack: ab_fn(move |c, bt, e, _a| {
            let (killer, power) = { let mut st = p4.borrow_mut(); st.1 += 1.0; (st.0, st.2) };
            if !power || killer || !iron2 { return false; }
            let rr = { let r = bt.units[e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 2.0 } };
            let near = targets_near(bt, e, rr);
            let mut l = by_priority(bt, e, near);
            for &t in &c.targets { if !l.contains(&t) { l.insert(0, t); } }
            let n = if iron_max.is_nan() { 0 } else { iron_max.max(0.0) as usize };
            for &u in l.iter().take(n) { if bt.units[u].alive { bt.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(iron_stun), source: Some(e), ..Default::default() }); } }
            false
        }),
        ..Default::default() },
        reborn_with(ab.t(&["reborn.duration"]).unwrap_or(0.0), Some(Rc::new(|bt: &mut Battle, _e: UId| free_all_prisoners(bt))), Some(Rc::new(move |bt: &mut Battle, e: UId| {
            { let mut st = p5.borrow_mut(); st.0 = true; st.1 = 0.0; }
            super::ab_of(bt, e).borrow_mut().atk_type = None;
            bt.units[e].mem.insert("_profileMelee".into(), true.into());
            bt.remove_buff_key(e, "ab:warden");
            let bat = { let b0 = bt.units[e].base.bat; if b0 != 0.0 && !b0.is_nan() { b0 } else { 1.0 } };
            let mut bs = BuffSpec::new("ab:killer"); bs.persist = true; bs.visible = true;
            bs.mods = Some(vec![("defFlat".into(), e_def), ("atkFlat".into(), e_atk), ("batPct".into(), e_bat / bat), ("moveFlat".into(), e_ms)]);
            bt.add_buff(e, bs);
        }))),
    ]
}

/// leaders.js kitUglyThing: splash / melee rage attacks; KO → stun blast 2.17 s in; 大祭司 (no attack, unblockable, burning)
pub(super) fn mcmstr(ab: &EnemyAb) -> Vec<Ability> {
    const MCM_RANGE: f64 = 2.5; const MCM_BOMB_DELAY: f64 = 2.17; const MCM_BOMB_RADIUS: f64 = 3.0;
    let rage = ab.t(&["combat.attack@mcmstr_rage_attack.atk_scale"]).unwrap_or(1.0);
    let bomb = ab.sk.get("bomb[reborning]").cloned();
    let (b_scale, b_stun) = (skb(bomb.as_ref(), "atk_scale", 0.0), skb(bomb.as_ref(), "stun", 0.0));
    let (spd, rdef, rres, rdmg) = (ab.t(&["bird_run.move_speed"]).unwrap_or(0.0), ab.t(&["bird_run.def"]), ab.t(&["bird_run.magic_resistance"]), ab.t(&["bird_run.damage"]).unwrap_or(0.0));
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| {
            let r = bt.units[e].base.range_radius; bt.units[e].base.range_radius = crate::jsmath::max(if r != 0.0 && !r.is_nan() { r } else { 0.0 }, MCM_RANGE);
            bt.units[e].mem.insert("_canTarget".into(), "noFly".into());
        }), ..Default::default() },
        splash_attack(1.0, rage, true, 1, 0.0, false, false),
        reborn_with(ab.t(&["reborn.duration"]).unwrap_or(0.0), Some(Rc::new(move |bt: &mut Battle, e: UId| {
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            bt.after(MCM_BOMB_DELAY, Rc::new(move |b2: &mut Battle, _h: &crate::sim::hooks::SchedRef| {
                if !b2.units[e].alive || b2.units[e].removed { return; }
                for u in area_allies(b2, e, x, y, MCM_BOMB_RADIUS) {
                    let atk = b2.units[e].s().atk; hurt(b2, e, u, atk * b_scale, "phys");
                    if b2.units[u].alive && b_stun > 0.0 { b2.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(b_stun), source: Some(e), ..Default::default() }); }
                }
            }), crate::sim::hooks::Owner::Unit(e), false);
        })), Some(Rc::new(move |bt: &mut Battle, e: UId| {
            bt.units[e].eprofile.no_attack = true;
            let (bd, br) = (bt.units[e].base.def, bt.units[e].base.res);
            let mut bs = BuffSpec::new("ab:pilot"); bs.persist = true; bs.visible = true; bs.flags = Some(Flags::of(&["unblockable"])); bs.interval = 1.0;
            bs.mods = Some(vec![("moveMul".into(), 1.0 + spd), ("defFlat".into(), rdef.map(|v| v - bd).unwrap_or(0.0)), ("resFlat".into(), rres.map(|v| v - br).unwrap_or(0.0))]);
            bs.on_tick = Some(Rc::new(move |b2: &mut Battle, u: UId, _bf: &BuffRef, _dt: f64| {
                if rdmg > 0.0 { b2.deal_damage(None, u, crate::sim::attack::DmgOpts { amount: rdmg, typ: "true".into(), can_dodge: Some(false), tags: vec!["enemyAbility".into(), "pilotBurn".into()], ..Default::default() }); }
            }));
            bt.add_buff(e, bs);
        }))),
    ]
}

/// leaders.js 碎骨: ATK up below half; no air targets; unblocked grenades (26 %, 3×3) + DEF down 5 s
pub(super) fn skulsr(ab: &EnemyAb) -> Vec<Ability> {
    let dd = -ab.t(&["defdown.def"]).unwrap_or(0.0);
    vec![
        low_hp_buff(ab.t(&["atkup.hp_ratio"]).unwrap_or(0.5), vec![("atkPct".into(), ab.t(&["atkup.atk"]).unwrap_or(0.0))], "ab:lowhp"),
        Ability { spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }), ..Default::default() },
        splash_attack_each(0.26, 1.0, true, 1, 0.0, false, false, Some(Rc::new(move |bt: &mut Battle, e2: UId, u: UId| {
            if dd != 0.0 && !dd.is_nan() { bt.apply_status(u, "defDown", crate::sim::status::StatusOpts { duration: Some(5.0), source: Some(e2), value: Some(dd), ..Default::default() }); }
        }))),
    ]
}

/// leaders.js “庞贝”: 4 targets, burning DoT on hit, ASPD up below half, self-blast every interval while blocked
pub(super) fn lslime(ab: &EnemyAb) -> Vec<Ability> {
    let (dmg, iv, dur) = (ab.t(&["dot.damage"]).unwrap_or(0.0), ab.t(&["dot.interval"]).unwrap_or(1.0), ab.t(&["dot.duration"]).unwrap_or(0.0));
    let (blast_iv, blast) = (ab.t(&["rangedamage.interval"]).unwrap_or(10.0), ab.t(&["rangedamage.attack@damage"]).unwrap_or(0.0));
    vec![max_targets(4.0), low_hp_buff(ab.t(&["selfbuff.hp_ratio"]).unwrap_or(0.5), vec![("aspd".into(), ab.t(&["selfbuff.attack_speed"]).unwrap_or(0.0))], "ab:lowhp"),
        Ability { dealt: ab_fn(move |c, bt, e2, _a| {
            if !(dur > 0.0) { return false; }
            let t = match c.target { Some(t) => t, None => return false };
            let mut bs = BuffSpec::new("ab:burnDot"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.interval = iv; bs.visible = true;
            bs.on_tick = Some(Rc::new(move |b2: &mut Battle, u: UId, _bf: &BuffRef, _dt: f64| { b2.deal_damage(Some(e2), u, crate::sim::attack::DmgOpts { amount: dmg, typ: "arts".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into()], ..Default::default() }); }));
            bt.add_buff(t, bs);
            false
        }), ..Default::default() },
        Ability { tick: tick_fn(move |bt, e2, a, dt| {
            if bt.units[e2].blocked_by.is_none() { a.set("held", 0.into()); return; }
            if !bt.units[e2].can_act() { return; }
            let held = a.getn("held") + dt; a.set("held", held.into());
            if held + 1e-9 < blast_iv { return; }
            a.set("held", 0.into());
            let (x, y) = (bt.units[e2].x, bt.units[e2].y);
            for u in area_allies(bt, e2, x, y, 1.4) { if !bt.units[u].is_flying() { hurt_with(bt, e2, u, blast, "arts", false, &["splash"]); } }
        }), ..Default::default() },
    ]
}

/// leaders.js: StunAttack (attack turn) — a lob at a not-stunned unit in range: phys + stun
pub(super) fn rockman(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("StunAttack").cloned();
    let (sc, stun) = (skb(s.as_ref(), "atk_scale", 1.0), skb(s.as_ref(), "stun", 0.0));
    let rr = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(2.5);
    fn cands(bt: &mut Battle, e2: UId, r: f64) -> Vec<UId> { targets_near(bt, e2, r).into_iter().filter(|&u| !bt.units[u].s().flags.has("stun")).collect() }
    let a = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let l = cands(bt, e2, rr); let l = by_priority(bt, e2, l);
        let t = match l.first() { Some(&t) => t, None => return };
        bt.add_projectile(crate::sim::projectiles::ProjSpec { from: e2, from_xy: None, target: t, speed: 8.0, source: Some(e2), hit_dead: false, visual: "lob",
            on_hit: Rc::new(move |b2: &mut Battle, tg: Option<UId>, _x: f64, _y: f64| {
                let tg = match tg { Some(x) if b2.units[x].alive => x, _ => return };
                let atk = b2.units[e2].s().atk; hurt(b2, e2, tg, atk * sc, "phys");
                if b2.units[tg].alive { b2.apply_status(tg, "stun", crate::sim::status::StatusOpts { duration: Some(stun), source: Some(e2), ..Default::default() }); }
            }) });
    }), false, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !cands(bt, e2, rr).is_empty())));
    a.map(|a| with_turn(_b, a, "enemy_2003_rockman", "StunAttack", true)).into_iter().collect()
}

/// leaders.js “遗弃者”: each attack stacks ATK / ASPD; the stack resets after checker.delay s without one
pub(super) fn axetro(ab: &EnemyAb) -> Vec<Ability> {
    let (cap, atk, aspd, delay) = (ab.t(&["atkup.max_stack_cnt"]).unwrap_or(1.0), ab.t(&["atkup.atk"]).unwrap_or(0.0), ab.t(&["atkup.attack_speed"]).unwrap_or(0.0), ab.t(&["checker.delay"]).unwrap_or(4.0));
    vec![Ability {
        attack: ab_fn(move |_c, bt, e2, a| {
            a.set("last", bt.time.into());
            let mut bs = BuffSpec::new("ab:axeStack"); bs.refresh = Some(Refresh::Stack); bs.stacks = Some(1.0); bs.max_stacks = Some(cap); bs.persist = true; bs.mods = Some(vec![("atkPct".into(), atk), ("aspd".into(), aspd)]);
            bt.add_buff(e2, bs);
            false
        }),
        iv: 0.5,
        tick: tick_fn(move |bt, e2, a, _dt| {
            let last = a.st.borrow().get("last").and_then(|x| x.as_f64());
            if let Some(l) = last { if bt.time - l >= delay { a.st.borrow_mut().remove("last"); bt.remove_buff_key(e2, "ab:axeStack"); } }
        }), ..Default::default() }]
}

/// leaders.js “墓碑”: no air targets; splash 3×3; operators' ATK / DEF halved and redeploy doubled; DP drains; a shield skill
pub(super) fn flking(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("refreshshield").cloned();
    let hr = skb(s.as_ref(), "hp_ratio", 0.0);
    let mut out = vec![
        Ability { spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }), ..Default::default() },
        splash_attack(ab.t(&["atkdown.atk_scale"]).unwrap_or(1.0), 1.0, true, 1, 0.0, false, false),
        Ability { iv: 0.5, tick: tick_fn(|bt, _e2, _a, _dt| {
            for u in allies_all(bt) {
                let mut bs = BuffSpec::new("ab:tombstone"); bs.duration = Some(0.5 + 0.1); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("atkMul".into(), 0.5), ("defMul".into(), 0.5)]); bs.visible = true; bt.add_buff(u, bs);
                let mut r = BuffSpec::new("ab:tombRedeploy"); r.duration = Some(0.6); r.refresh = Some(Refresh::Replace); r.persist = true; r.mods = Some(vec![("redeployMul".into(), 2.0)]); bt.add_buff(u, r);
            }
        }), ..Default::default() },
        Ability { tick: tick_fn(|bt, _e2, _a, dt| { let pids: Vec<String> = bt.players.iter().map(|p| p.player_id.clone()).collect(); let v = -0.5 * bt.flags.dp_per_sec * dt; for p in pids { bt.add_dp(Some(&p), v); } }), ..Default::default() },
    ];
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { let sh = bt.units[e2].s().max_hp * hr; let mut bs = BuffSpec::new("ab:tombShield"); bs.shield = Some(sh); bs.persist = true; bt.add_buff(e2, bs); }), false, None) { out.push(a); }
    out
}

/// leaders.js “邪魔的利刃”: 国度 — the 3×3 around it: ASPD down; attacks on units there ×DamageUp.atk_scale
pub(super) fn smgrd(ab: &EnemyAb) -> Vec<Ability> {
    let (aspd, sc) = (ab.t(&["BlackFog.attack_speed"]).unwrap_or(0.0), ab.t(&["DamageUp.atk_scale"]).unwrap_or(1.0));
    vec![Ability { iv: 0.5,
        tick: tick_fn(move |bt, e2, _a, _dt| {
            let (r, c) = (crate::jsmath::round(bt.units[e2].y) as i32, crate::jsmath::round(bt.units[e2].x) as i32);
            let l: Vec<UId> = allies_all(bt).into_iter().filter(|&a| { let u = &bt.units[a]; !u.hidden && (u.tile_r - r).abs().max((u.tile_c - c).abs()) <= 1 }).collect();
            for u in l { let mut bs = BuffSpec::new("ab:blackFog"); bs.duration = Some(0.6); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), aspd)]); bs.visible = true; bt.add_buff(u, bs); }
        }),
        hit_out: ab_fn(move |c, bt, e2, _a| {
            let (t, d) = match (c.target, &c.info) { (Some(t), Some(d)) => (t, d.clone()), _ => return false };
            let (r, cc) = (crate::jsmath::round(bt.units[e2].y) as i32, crate::jsmath::round(bt.units[e2].x) as i32);
            if d.borrow().is_attack && bt.units[t].side == Side::Ally && (bt.units[t].tile_r - r).abs().max((bt.units[t].tile_c - cc).abs()) <= 1 { d.borrow_mut().amount *= sc; }
            false
        }), ..Default::default() }]
}

/// leaders.js 蚀沙: arts barrier (DEF up while it holds), damage up below half; DriftSand / SandStorm attack-turn skills
pub(super) fn mousek(_b: &Battle, ab: &EnemyAb) -> Vec<Ability> {
    let (bar, _r) = arts_barrier(ab.t(&["shield.dynamic"]).unwrap_or(0.0), "ab:sandDef", Some(vec![("defFlat".into(), ab.t(&["defup.def"]).unwrap_or(0.0))]));
    let (ds, ss) = (ab.sk.get("DriftSand").cloned(), ab.sk.get("SandStorm").cloned());
    let dsd = skb(ds.as_ref(), "damage", 0.0);
    let (sdur, satk, sdmg) = (skb(ss.as_ref(), "duration", 0.0), skb(ss.as_ref(), "atk", 0.0), skb(ss.as_ref(), "damage", 0.0));
    let mut out = vec![bar, low_hp_buff(ab.t(&["enrage.hp_ratio"]).unwrap_or(0.5), vec![("dmgDealtMul".into(), ab.t(&["enrage.damage_scale"]).unwrap_or(1.0))], "ab:lowhp")];
    let has = Rc::new(|bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !all_targets(bt, e2).is_empty());
    if let Some(a) = cd_skill(ds.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let l = all_targets(bt, e2);
        let l = sort_by_then_aggro(bt, l, |b3, p, q| b3.units[q].s().max_hp - b3.units[p].s().max_hp);
        let t = match l.first() { Some(&t) => t, None => return };
        let (r, c) = (bt.units[t].tile_r, bt.units[t].tile_c);
        for u in area_allies_in_tiles(bt, e2, r, c, true, 1) { hurt(bt, e2, u, dsd, "phys"); }
    }), false, Some(has.clone())) { out.push(with_turn(_b, a, "enemy_1509_mousek", "DriftSand", true)); }
    if let Some(a) = cd_skill(ss.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let l = all_targets(bt, e2);
        let l = sort_by_then_aggro(bt, l, |b3, p, q| b3.units[p].s().max_hp - b3.units[q].s().max_hp);
        let t = match l.first() { Some(&t) => t, None => return };
        let (x, y) = (bt.units[t].x, bt.units[t].y);
        for u in area_allies(bt, e2, x, y, 1.0) {
            let mut bs = BuffSpec::new("ab:sandStorm"); bs.duration = Some(sdur); bs.refresh = Some(Refresh::Replace); bs.interval = 1.0; bs.visible = true; bs.mods = Some(vec![("atkPct".into(), satk)]);
            bs.on_tick = Some(Rc::new(move |b2: &mut Battle, x2: UId, _bf: &BuffRef, _dt: f64| { b2.deal_damage(Some(e2), x2, crate::sim::attack::DmgOpts { amount: sdmg, typ: "arts".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into(), "sandStorm".into()], ..Default::default() }); }));
            bt.add_buff(u, bs);
        }
    }), false, Some(has)) { out.push(with_turn(_b, a, "enemy_1509_mousek", "SandStorm", true)); }
    out
}

/// leaders.js 泥岩: refreshed arts barrier (HP / ASPD while up), stacking ATK per attack
pub(super) fn mdrock(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("RefreshShield").cloned();
    let amount = s.as_ref().map(|x| skb(Some(x), "dynamic", 0.0)).unwrap_or(ab.t(&["shield.dynamic"]).unwrap_or(0.0));
    let pick = |k: &str| s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get(k)).filter(|v| !v.is_null()).and_then(|v| v.as_f64()).or_else(|| ab.t(&[&format!("shield.{}", k)])).unwrap_or(0.0);
    let (hp, aspd) = (pick("max_hp"), pick("attack_speed"));
    let (bar, refresh) = arts_barrier(amount, "ab:rockPower", Some(vec![("hpPct".into(), hp), ("aspd".into(), aspd)]));
    // (upstream bef1a5a6, round 107 kit audit; PRTS 泥岩(敌方) 「攻击成功时获得1层攻击力+60%的永久增益（当次
    // 攻击也能受到增益影响，增益最多叠加6层）」, buff template enemy_mdrock_s_1[charge] one ATK MULTIPLIER stack of the blackboard
    // value per attack): each stack is the whole charge.attack (+0.6), added in beforeAttack so the strike it comes with
    // already has it.
    let ch = ab.t(&["charge.attack@enemy_mdrock_s_1[charge].atk"]).unwrap_or(0.0);
    let charge = ab_fn(move |_c, bt, e2, _a| {
        let mut bs = BuffSpec::new("ab:rockCharge"); bs.refresh = Some(Refresh::Stack); bs.stacks = Some(1.0); bs.max_stacks = Some(6.0); bs.persist = true; bs.mods = Some(vec![("atkPct".into(), ch)]);
        bt.add_buff(e2, bs); false
    });
    let mut out = vec![bar, Ability { before: charge, ..Default::default() }];
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| refresh(bt, e2)), false, None) { out.push(a); }
    out
}

/// leaders.js 陷落雪祀: cold on hit + a 3-target arts chain; ChainBuff (attack turn, silenceable) speeds up a chain of enemies
pub(super) fn smsha(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let (cold, n, fall, jr) = (ab.t(&["Attack.attack@freeze"]).unwrap_or(0.0), ab.t(&["Attack.attack@chain.max_target"]).unwrap_or(1.0), ab.t(&["Attack.attack@chain.atk_scale"]).unwrap_or(1.0), ab.t(&["Attack.attack@projectile_range"]).unwrap_or(1.6));
    let cb = ab.sk.get("ChainBuff").cloned();
    let jump = cb.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("projectile_range")).and_then(|v| v.as_f64()).unwrap_or(jr);
    let (max, cdur, cms, caspd) = (skb(cb.as_ref(), "chain.max_target", 3.0), skb(cb.as_ref(), "duration", 0.0), skb(cb.as_ref(), "move_speed", 0.0), skb(cb.as_ref(), "attack_speed", 0.0));
    let rr = { let r = _b.units[_e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 3.5 } };
    let mut out = vec![on_hit_status("cold", Some(cold)), Ability { dealt: ab_fn(move |c, bt, e2, _a| {
        let mut prev = match c.target { Some(t) => t, None => return false };
        let mut hit = vec![prev];
        let mut k = 1.0;
        while k < n {
            let (px, py) = (bt.units[prev].x, bt.units[prev].y);
            let nx = match area_allies(bt, e2, px, py, jr).into_iter().find(|u| !hit.contains(u)) { Some(x) => x, None => break };
            hit.push(nx);
            let atk = bt.units[e2].s().atk; hurt(bt, e2, nx, atk * crate::detmath::powi(fall, k), "arts");
            if bt.units[nx].alive && cold > 0.0 { bt.apply_status(nx, "cold", crate::sim::status::StatusOpts { duration: Some(cold), source: Some(e2), ..Default::default() }); }
            prev = nx; k += 1.0;
        }
        false
    }), ..Default::default() }];
    fn near(bt: &mut Battle, e2: UId, x: f64, y: f64, r: f64, seen: &[UId]) -> Option<UId> {
        let mut l: Vec<UId> = bt.enemies_in_radius(x, y, r, false).into_iter().filter(|&o| o != e2 && !seen.contains(&o)).collect();
        l.sort_by(|&p, &q| crate::sim::queries::js_chain(&[crate::detmath::hypot(bt.units[p].x - x, bt.units[p].y - y) - crate::detmath::hypot(bt.units[q].x - x, bt.units[q].y - y), bt.units[p].spawn_seq as f64 - bt.units[q].spawn_seq as f64]));
        l.first().copied()
    }
    if let Some(a) = cd_skill(cb.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let mut seen: Vec<UId> = vec![];
        let (ex, ey) = (bt.units[e2].x, bt.units[e2].y);
        let mut cur = near(bt, e2, ex, ey, rr, &seen);
        while let Some(cu) = cur {
            if seen.len() as f64 >= max { break; }
            seen.push(cu);
            let mut bs = BuffSpec::new("ab:chainBuff"); bs.duration = Some(cdur); bs.refresh = Some(Refresh::Replace); bs.visible = true; bs.mods = Some(vec![("moveMul".into(), 1.0 + cms), ("aspd".into(), caspd)]);
            bt.add_buff(cu, bs);
            let (cx, cy) = (bt.units[cu].x, bt.units[cu].y);
            cur = near(bt, e2, cx, cy, jump, &seen);
        }
    }), true, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { let (x, y) = (bt.units[e2].x, bt.units[e2].y); bt.enemies_in_radius(x, y, rr, false).into_iter().any(|o| o != e2) }))) { out.push(with_turn(_b, a, "enemy_2050_smsha", "ChainBuff", true)); }
    out
}

/// leaders.js 纠缠藤蔓: every (sp+1)th attack stuns; terrain damage leaves it 脆弱
pub(super) fn smgia(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("StunAttack").cloned();
    let stun = s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("stun")).and_then(|v| v.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0);
    let (lim, sc) = (ab.t(&["Weak.weak[limit]"]).unwrap_or(0.0), ab.t(&["Weak.damage_scale"]).unwrap_or(1.0));
    vec![nth_attack_status(nth_of(s.as_ref()), "stun", stun, false), Ability { taken: ab_fn(move |c, bt, e2, _a| {
        if !(lim > 0.0) || !(c.amount > 0.0) || !c.info.as_ref().map(|d| d.borrow().tags.iter().any(|t| t == "terrain")).unwrap_or(false) { return false; }
        let mut bs = BuffSpec::new("ab:natureWeak"); bs.duration = Some(lim); bs.refresh = Some(Refresh::Replace); bs.visible = true; bs.mods = Some(vec![("dmgTakenMul".into(), sc)]);
        bt.add_buff(e2, bs); false
    }), ..Default::default() }]
}

/// leaders.js “复仇者”: ATK up below half; 重生 once (hp_ratio, invincible); Rush when unblocked with prey on its path
pub(super) fn reid(ab: &EnemyAb) -> Vec<Ability> {
    let atk = ab.t(&["AtkUp.atk", "atkup.atk"]).unwrap_or(0.0);
    let rush = ab.sk.get("Rush").cloned();
    let (rd, rms) = (skb(rush.as_ref(), "duration", 0.0), skb(rush.as_ref(), "move_speed", 0.0));
    fn prey(bt: &mut Battle, e2: UId) -> Vec<UId> { let keys = path_keys_ahead(bt, e2); targets_near(bt, e2, 3.0).into_iter().filter(|&u| bt.units[u].ground && keys.contains(&(bt.units[u].tile_r * crate::sim::COLS + bt.units[u].tile_c))).collect() }
    let mut out = vec![low_hp_buff(ab.t(&["atkup.hp_ratio"]).unwrap_or(0.5), vec![("atkPct".into(), atk)], "ab:lowhp"),
        reborn_full(ab.t(&["Reborn.duration"]).unwrap_or(0.0), ab.t(&["Reborn.hp_ratio"]).unwrap_or(0.5), ab.t(&["Reborn.invincible"]).unwrap_or(0.0), None, None)];
    if let Some(a) = cd_skill(rush.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
        let mut bs = BuffSpec::new("ab:rush"); bs.duration = Some(rd); bs.refresh = Some(Refresh::Replace); bs.visible = true; bs.mods = Some(vec![("moveMul".into(), 1.0 + rms)]); bt.add_buff(e2, bs);
    }), false, Some(Rc::new(|bt: &mut Battle, e2: UId, _a: &Rc<Ability>| bt.units[e2].blocked_by.is_none() && !prey(bt, e2).is_empty()))) { out.push(a); }
    out
}

/// leaders.js 雪孩子: displaced into a wall / high ground ⇒ hitWall.value true damage (sourceless)
pub(super) fn xdsnow(ab: &EnemyAb) -> Vec<Ability> {
    let v = ab.t(&["hitWall.value"]).unwrap_or(0.0);
    vec![unbalanced(Rc::new(move |bt: &mut Battle, e: UId, a: &Rc<Ability>, _x: f64| {
        let (dx, dy) = (bt.units[e].x - a.getn("lx"), bt.units[e].y - a.getn("ly"));
        let d = crate::detmath::hypot(dx, dy);
        if !(d > 0.0) { return; }
        let (r, c) = (crate::jsmath::round(bt.units[e].y + (dy / d) * 0.6) as i32, crate::jsmath::round(bt.units[e].x + (dx / d) * 0.6) as i32);
        if bt.grid.is_low(r, c) && bt.grid.ground_passable(r, c, false) { return; }
        if bt.units[e].alive && v > 0.0 { bt.deal_damage(None, e, crate::sim::attack::DmgOpts { amount: v, typ: "true".into(), can_dodge: Some(false), is_skill: true, tags: vec!["enemyAbility".into(), "wallHit".into()], ..Default::default() }); }
    }))]
}

/// leaders.js kitTranslator 转译基底·α: every hit is cancelled; the 4th phys / 4th arts hit (or a block) picks a form after 2 s
pub(super) fn mpplai(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    const CHANGE: f64 = 2.0;
    const IMMUNE: [&str; 6] = ["stun", "sleep", "cold", "freeze", "levitate", "fear"];
    let tv = |k: &str| ab.t(&[k]).unwrap_or(0.0);
    let dms = { let m = _b.units[_e].def.enemy().move_speed; if m != 0.0 && !m.is_nan() { m } else { 1.0 } };
    let bat = { let x = _b.units[_e].base.bat; if x != 0.0 && !x.is_nan() { x } else { 1.0 } };
    let form_mods = |pre: &str| -> Mods { vec![("hpFlat".into(), tv(&format!("{}.max_hp", pre))), ("atkFlat".into(), tv(&format!("{}.atk", pre))), ("defFlat".into(), tv(&format!("{}.def", pre))),
        ("resFlat".into(), tv(&format!("{}.magic_resistance", pre))), ("moveMul".into(), crate::jsmath::max(0.0, 1.0 + tv(&format!("{}.move_speed", pre)) / dms)),
        ("batPct".into(), tv(&format!("{}.base_attack_time", pre)) / bat), ("massFlat".into(), tv(&format!("{}.mass_level", pre)))] };
    let (m_fu, m_sh, m_yo) = (form_mods("Mode_Fuchou_Passive"), form_mods("Mode_Shushi_Passive"), form_mods("Mode_Youling_Passive"));
    let (pmax, amax, anger_atk) = ({ let v = tv("Passive.phy_max_count"); if v != 0.0 { v } else { 4.0 } }, { let v = tv("Passive.magic_max_count"); if v != 0.0 { v } else { 4.0 } }, tv("Mode_Fuchou_Anger.atk"));
    #[derive(Default)] struct P { phys: f64, arts: f64, form: Option<&'static str>, done: bool, anger: bool }
    let st: Rc<RefCell<P>> = Default::default();
    let finish: Rc<dyn Fn(&mut Battle, UId)> = { let st = st.clone(); Rc::new(move |bt: &mut Battle, e2: UId| {
        let form = { let p = st.borrow(); if !bt.units[e2].alive || p.done { return; } p.form.unwrap() };
        st.borrow_mut().done = true;
        bt.remove_buff_key(e2, "ab:origin");
        super::ab_of(bt, e2).borrow_mut().immune = None;
        let mods = match form { "fuchou" => m_fu.clone(), "shushi" => m_sh.clone(), _ => m_yo.clone() };
        let mut bs = BuffSpec::new("ab:form"); bs.persist = true; bs.visible = true; bs.mods = Some(mods); if form == "youling" { bs.flags = Some(Flags::of(&["unblockable"])); }
        bt.add_buff(e2, bs);
        if form != "youling" {
            let melee = form == "fuchou";
            let ep = &mut bt.units[e2].eprofile; ep.no_attack = false; ep.dmg_type = Some(if melee { "phys" } else { "arts" }.into()); ep.max_targets = if melee { 1.0 } else { 2.0 };
            bt.units[e2].mem.insert("_profileMelee".into(), melee.into());
            bt.units[e2].atk_cd = 0.0;
        }
        bt.units[e2].route.pts = None;
    }) };
    let change: Rc<dyn Fn(&mut Battle, UId, &'static str)> = { let st = st.clone(); Rc::new(move |bt: &mut Battle, e2: UId, form: &'static str| {
        if st.borrow().form.is_some() || !bt.units[e2].alive { return; }
        st.borrow_mut().form = Some(form);
        let f2 = finish.clone();
        let mut bs = BuffSpec::new("ab:change"); bs.duration = Some(CHANGE); bs.persist = true; bs.flags = Some(Flags::of(&["noMove"]));
        bs.on_expire = Some(Rc::new(move |b3: &mut Battle, _u: UId, _bf: &BuffRef, _dt: f64| f2(b3, e2)));
        bt.add_buff(e2, bs);
        super::set_form(bt, e2, &format!("translator_{}", form));
    }) };
    let (s1, s2, s3, s4, c1, c2) = (st.clone(), st.clone(), st.clone(), st.clone(), change.clone(), change.clone());
    vec![Ability {
        spawn: spawn_fn(|bt, e2, _a| {
            let mut bs = BuffSpec::new("ab:origin"); bs.persist = true; bs.flags = Some(Flags::of(&["noDisplace"])); bt.add_buff(e2, bs);
            super::ab_of(bt, e2).borrow_mut().immune = Some(IMMUNE.iter().map(|x| x.to_string()).collect());
        }),
        hit_in: ab_fn(move |c, bt, e2, _a| {
            if s1.borrow().done { return false; }
            let src = c.source.or(c.credit);
            let ty = c.info.as_ref().map(|d| d.borrow().typ.clone()).unwrap_or_default();
            if s1.borrow().form.is_none() && src.map(|x| bt.units[x].side == Side::Ally).unwrap_or(false) {
                if ty == "phys" { let n = { let mut p = s1.borrow_mut(); p.phys += 1.0; p.phys }; if n >= pmax { c1(bt, e2, "fuchou"); } }
                else if ty == "arts" { let n = { let mut p = s1.borrow_mut(); p.arts += 1.0; p.arts }; if n >= amax { c1(bt, e2, "shushi"); } }
            }
            if let Some(d) = &c.info { d.borrow_mut().cancel = true; }
            false
        }),
        killed: ab_fn(move |_c, bt, e2, _a| { if s2.borrow().done { return false; } bt.units[e2].hp = crate::jsmath::max(1.0, bt.units[e2].hp); true }),
        blocked: ab_fn(move |_c, bt, e2, _a| { c2(bt, e2, "youling"); let _ = &s3; false }),
        tick: tick_fn(move |bt, e2, _a, _dt| {
            { let p = s4.borrow(); if p.form != Some("fuchou") || !p.done { return; } }
            let on = bt.units[e2].hp_ratio() < 0.5;
            if on == s4.borrow().anger { return; }
            s4.borrow_mut().anger = on;
            if on { let mut bs = BuffSpec::new("ab:anger"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("atkPct".into(), anger_atk)]); bt.add_buff(e2, bs); }
            else { bt.remove_buff_key(e2, "ab:anger"); }
        }),
        ..Default::default() }]
}

fn finish_charge(b: &mut Battle, e: UId, a: &Ability) {
    b.remove_buff_key(e, "ab:charging");
    if let Some(cd) = a.cd { a.set("left", a.getn("left").max(cd).into()); }
    if b.units[e].alive {
        b.units[e].atk_cd = b.units[e].s().interval;
        b.units[e].swing = false;
        b.units[e].swing_targets = None;
    }
}

/// leaders.js 腐败骑士: plus-shaped hits; ChargeAttack on its blocker (the swing's turn); rage when 凋零骑士 dies
pub(super) fn dekght(_b: &Battle, ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("ChargeAttack").cloned();
    let dur = skb(s.as_ref(), "duration", 0.0);
    let sc = s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("dekght[aoe].atk_scale").or(bb.get("atk_scale"))).and_then(|v| v.as_f64()).unwrap_or(1.0);
    let mut out = vec![dekght_partner(ab), Ability { before: ab_fn(|c, bt, e2, _a| {
        if let Some(&t) = c.targets.first() { let (r, cc) = (bt.units[t].tile_r, bt.units[t].tile_c); for u in area_allies_in_tiles(bt, e2, r, cc, true, 1) { if !c.targets.contains(&u) { c.targets.push(u); } } }
        false
    }), ..Default::default() }];
    let timer = Rc::new(std::cell::Cell::new(None::<crate::sim::hooks::SchedRef>));
    let pending = timer.clone();
    if let Some(mut a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, ability: &Rc<Ability>| {
        let t = match bt.units[e2].blocked_by { Some(t) => t, None => return };
        let (r, cc) = (bt.units[t].tile_r, bt.units[t].tile_c);
        let mut bs = BuffSpec::new("ab:charging"); bs.duration = Some(dur); bs.visible = true; bs.flags = Some(Flags::of(&["disarm"])); bt.add_buff(e2, bs);
        let active = pending.clone();
        let skill = ability.clone();
        let handle = bt.after(dur, Rc::new(move |b2: &mut Battle, _h: &crate::sim::hooks::SchedRef| {
            active.take();
            let cut = !b2.units[e2].alive || b2.units[e2].s().flags.has("stun");
            finish_charge(b2, e2, &skill);
            if cut { return; }
            for u in area_allies_in_tiles(b2, e2, r, cc, true, 1) { let atk = b2.units[e2].s().atk; hurt(b2, e2, u, atk * sc, "phys"); }
        }), crate::sim::hooks::Owner::Unit(e2), false);
        pending.set(Some(handle));
    }), false, Some(Rc::new(|bt: &mut Battle, e2: UId, _a: &Rc<Ability>| bt.units[e2].blocked_by.map(|k| bt.units[k].alive).unwrap_or(false)))) {
        a.status = ab_fn(move |c, bt, e, skill| {
            if matches!(c.status.as_deref(), Some("stun" | "freeze" | "sleep" | "levitate")) {
                if let Some(handle) = timer.take() {
                    handle.borrow_mut().cancelled = true;
                    finish_charge(bt, e, skill);
                }
            }
            false
        });
        out.push(with_turn(_b, a, "enemy_1513_dekght", "ChargeAttack", false));
    }
    out
}

/// leaders.js kitXi “自在”: arts cross on the nearest unit; 破桎而出 barrier blast; KO ⇒ form 2 (ATK up, double hits, 2 crosses)
pub(super) fn xi(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let (cross, sb, sb2) = (ab.sk.get("CrossAttack").cloned(), ab.sk.get("ShieldBurst").cloned(), ab.sk.get("ShieldBurstReborn").cloned());
    let form2 = Rc::new(std::cell::Cell::new(false));
    let csc = skb(cross.as_ref(), "atk_scale", 1.0);
    fn burst(s: Option<Value>) -> AbUnitFn {
        let (dur, r, dynv, sc) = (skb(s.as_ref(), "duration", 0.0), skb(s.as_ref(), "range_radius", 0.0), skb(s.as_ref(), "dynamic", 0.0), skb(s.as_ref(), "atk_scale", 0.0));
        Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
            let mut bs = BuffSpec::new("ab:xiShield"); bs.duration = Some(dur); bs.shield = Some(dynv); bs.visible = true;
            bs.on_expire = Some(Rc::new(move |b2: &mut Battle, _u: UId, _bf: &BuffRef, _dt: f64| {
                if !b2.units[e].alive { return; }
                let (x, y) = (b2.units[e].x, b2.units[e].y);
                for u in area_allies(b2, e, x, y, r) { let atk = b2.units[e].s().atk; hurt(b2, e, u, atk * sc, "arts"); }
            }));
            bt.add_buff(e, bs);
        })
    }
    let (f1, f2, f3, f4, f5) = (form2.clone(), form2.clone(), form2.clone(), form2.clone(), form2.clone());
    let ratk = ab.t(&["reborn.atk"]).unwrap_or(0.0);
    let mut out = vec![reborn_all(ab.t(&["reborn.duration"]).unwrap_or(0.0), 1.0, ab.t(&["reborn.invincible"]).unwrap_or(0.0), true,
        Some(Rc::new(|bt: &mut Battle, e: UId| { bt.remove_buff_key(e, "ab:xiShield"); })),
        Some(Rc::new(move |bt: &mut Battle, e: UId| {
            f1.set(true);
            let mut bs = BuffSpec::new("ab:xiReborn"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("atkPct".into(), ratk)]); bt.add_buff(e, bs);
            if let Some(abx) = super::ab_of_opt(bt, e) { let l = abx.borrow().list.clone(); for a in l { if a.st.borrow().get("tag").and_then(|x| x.as_str()) == Some("xiS2") { a.set("left", a.icd.into()); } } }
        })))];
    if let Some(a) = cd_skill(sb.as_ref(), burst(sb.clone()), false, Some(Rc::new(move |_bt: &mut Battle, _e: UId, _a: &Rc<Ability>| !f2.get()))) { out.push(with_turn(_b, a, "enemy_1517_xi", "ShieldBurst", false)); }
    if sb2.is_some() { if let Some(a) = cd_skill(sb2.as_ref(), burst(sb2.clone()), false, Some(Rc::new(move |_bt: &mut Battle, _e: UId, _a: &Rc<Ability>| f3.get()))) { a.set("tag", "xiS2".into()); out.push(with_turn(_b, a, "enemy_1517_xi", "ShieldBurstReborn", false)); } }
    out.push(Ability { dealt: ab_fn(move |c, bt, e, _a| {
        if !f4.get() { return false; }
        let t = match c.target { Some(t) if bt.units[t].alive => t, _ => return false };
        let ty = c.info.as_ref().map(|d| d.borrow().typ.clone()).unwrap_or_else(|| "phys".into());
        let atk = bt.units[e].s().atk;
        bt.deal_damage(Some(e), t, crate::sim::attack::DmgOpts { amount: atk, typ: ty, can_dodge: Some(true), tags: vec!["enemyAbility".into(), "secondHit".into()], ..Default::default() });
        false
    }), ..Default::default() });
    fn cross_at(bt: &mut Battle, e: UId, t: UId, sc: f64) {
        let (r0, c0) = (bt.units[t].tile_r, bt.units[t].tile_c);
        for u in area_allies_in_tiles(bt, e, r0, c0, true, 2) { if bt.units[u].tile_r == r0 || bt.units[u].tile_c == c0 { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * sc, "arts"); } }
    }
    if let Some(a) = cd_skill(cross.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let l = all_targets(bt, e);
        let (ex, ey) = (bt.units[e].x, bt.units[e].y);
        let l = sort_by_then_aggro(bt, l, move |b3, p, q| crate::detmath::hypot(b3.units[p].x - ex, b3.units[p].y - ey) - crate::detmath::hypot(b3.units[q].x - ex, b3.units[q].y - ey));
        if l.is_empty() { return; }
        cross_at(bt, e, l[0], csc);
        if f5.get() && l.len() > 1 { cross_at(bt, e, *l.last().unwrap(), csc); }
    }), false, Some(Rc::new(|bt: &mut Battle, e: UId, _a: &Rc<Ability>| !all_targets(bt, e).is_empty()))) { out.push(with_turn(_b, a, "enemy_1517_xi", "CrossAttack", true)); }
    out
}
