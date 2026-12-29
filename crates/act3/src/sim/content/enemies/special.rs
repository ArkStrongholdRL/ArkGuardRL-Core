//! server/sim/content/enemies/special.js
use super::{Ability, EnemyAb, ab_of_opt};
use super::archetypes::{
    block_weight, cd_skill, death_boom_st, ep, front_guard, nth_attack_power, nth_attack_status,
    unbalanced,
};
use super::helpers::{
    ab_fn, all_targets, allies_all, area_allies, area_allies_in_tiles, aura_buff, aura_selectable, by_priority,
    elem, expose, grant_hit_shield, hurt, hurt_with, nth_of, on_terrain, skb, sknum, spawn_fn, targets_near,
    tick_fn, with_turn,
};
use crate::sim::content::{PLUGIN_TIMES_MAX, enemy_timing, kits};
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) fn def_decay(ab: &EnemyAb) -> Ability {
    let max = ab.t(&["def_reduce.max_stack_cnt"]).unwrap_or(0.0); let def = ab.t(&["def_reduce.def"]).unwrap_or(0.0); let res = ab.t(&["def_reduce.magic_resistance"]).unwrap_or(0.0);
    Ability { taken: ab_fn(move |_c, bt, e, _a| {
        if !(max > 0.0) { return false; }
        let mut bs = BuffSpec::new("ab:defDecay"); bs.refresh = Some(Refresh::Stack); bs.stacks = Some(1.0); bs.max_stacks = Some(max); bs.persist = true;
        bs.mods = Some(vec![("defFlat".into(), def / max), ("resFlat".into(), res / max)]);
        bt.add_buff(e, bs);
        false
    }), ..Default::default() }
}

pub(super) fn infection_arts() -> Ability {
    Ability { hit_out: ab_fn(|c, bt, e, _a| {
        let d = match &c.info { Some(d) => d.clone(), None => return false };
        if d.borrow().is_attack && on_terrain(bt, e, "infection") { d.borrow_mut().typ = "arts".into(); }
        false
    }), ..Default::default() }
}

/// special.js kitFirstAoe(ab): block weight 3; the first attack that lands splashes ATK × scale phys around its target (radius 1)
pub(super) fn first_aoe(ab: &EnemyAb) -> Vec<Ability> {
    let scale = ab.t(&["AOEAttack.atk_scale"]).unwrap_or(0.0);
    vec![block_weight(3.0), Ability {
        before: ab_fn(|_c, _bt, _e, a| { if !a.getb("done") && !a.getb("cast") { a.set("cast", true.into()); } false }),
        dealt: ab_fn(move |c, bt, e, a| {
            if a.getb("done") { return false; }
            a.set("done", true.into());
            let t = match c.target { Some(t) => t, None => return false };
            let (x, y) = (bt.units[t].x, bt.units[t].y);
            for u in bt.allies_in_radius(x, y, 1.0, None, false) {
                if u != t { let atk = bt.units[e].s().atk; hurt_with(bt, e, u, atk * scale, "phys", true, &["aoeAttack"]); }
            }
            false
        }),
        ..Default::default()
    }]
}

/// special.js kitRush(ab): 萨卡兹穿刺手 accelerates while walking; the first hit after that deals moveSpeed × scale
pub(super) fn rush(ab: &EnemyAb) -> Ability {
    let ms = ab.t(&["rush.dlancer_t[trigger].move_speed"]).unwrap_or(0.0);
    let iv = ab.t(&["rush.dlancer_t[trigger].interval"]).unwrap_or(0.5);
    let max = ab.t(&["rush.dlancer_t[trigger].trig_cnt"]).unwrap_or(0.0).max(0.0).floor();
    let scale = ab.t(&["firstattack.atk_scale"]).unwrap_or(0.0);
    fn held(b: &Battle, e: UId) -> bool { b.units[e].buffs.iter().any(|x| { let s = x.borrow(); s.status.as_deref() == Some("stun") || s.status.as_deref() == Some("bind") }) }
    fn stop(b: &mut Battle, e: UId, a: &Ability) { a.set("on", false.into()); a.set("n", 0.0.into()); b.remove_buff_key(e, "ab:rush"); }
    Ability { iv: 0.1,
        spawn: spawn_fn(|bt, e, a| { let on = bt.units[e].blocked_by.is_none() && !held(bt, e); a.set("on", on.into()); a.set("n", 0.0.into()); a.set("tries", 0.0.into()); a.set("acc", 0.0.into()); }),
        tick: tick_fn(move |bt, e, a, dt| {
            if held(bt, e) { if a.getb("on") { stop(bt, e, a); } return; }
            if !a.getb("on") { if bt.units[e].blocked_by.is_none() { a.set("on", true.into()); a.set("tries", 0.0.into()); a.set("acc", 0.0.into()); } return; }
            if a.getn("tries") >= max || !(iv > 0.0) { return; }
            let mut acc = a.getn("acc") + dt; let (mut tries, mut n) = (a.getn("tries"), a.getn("n"));
            let mut grew = false; let mut guard = 0;
            while acc >= iv - 1e-9 && tries < max && guard < 8 { guard += 1; acc -= iv; tries += 1.0; n += 1.0; grew = true; }
            a.set("acc", acc.into()); a.set("tries", tries.into()); a.set("n", n.into());
            if grew { let mut bs = BuffSpec::new("ab:rush"); bs.mods = Some(vec![("moveMul".into(), 1.0 + ms * n)]); bs.persist = true; bt.add_buff(e, bs); }
        }),
        dealt: ab_fn(move |c, bt, e, a| {
            if !a.getb("on") { return false; }
            let amount = bt.units[e].s().move_speed * scale;
            stop(bt, e, a);
            if let Some(t) = c.target { if bt.units[t].alive && amount > 0.0 {
                bt.deal_damage(Some(e), t, crate::sim::attack::DmgOpts { amount, typ: "phys".into(), can_dodge: Some(false), is_skill: true, no_sp: true, tags: vec!["enemyAbility".into(), "rush".into()], ..Default::default() });
            } }
            false
        }),
        ..Default::default() }
}

/// special.js kitExposeOnHit(ab): its attackers are exposed
pub(super) fn expose_on_hit(ab: &EnemyAb) -> Ability {
    let (dur, scale) = (ab.t(&["Expose.weak[limit]"]).unwrap_or(0.0), ab.t(&["Expose.damage_scale"]).unwrap_or(1.0));
    Ability { sil: true, taken: ab_fn(move |c, bt, _e, _a| {
        if let Some(s) = c.source { if bt.units[s].side == Side::Ally && bt.units[s].alive && bt.units[s].kind != Kind::Device { expose(bt, s, dur, scale); } }
        false
    }), ..Default::default() }
}

/// special.js kitChimera(ab): on infection terrain its attacks turn arts, plus the 源石污染 aura (SP recovery, 50 true / 0.5 s)
pub(super) fn chimera(ab: &EnemyAb) -> Ability {
    let (dmg, spr) = (ab.t(&["OrigAura.damage"]).unwrap_or(0.0), ab.t(&["OrigAura.sp_recover_ratio"]).unwrap_or(0.0));
    fn activate(bt: &mut Battle, e: UId, a: &Ability) {
        if a.getb("on") || !on_terrain(bt, e, "infection") { return; }
        a.set("on", true.into());
        if let Some(x) = super::ab_of_opt(bt, e) { x.borrow_mut().atk_type = Some("arts".into()); }
    }
    Ability { iv: 0.25,
        hit_out: ab_fn(|c, bt, e, a| {
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if d.borrow().is_attack && !a.getb("on") { activate(bt, e, a); if a.getb("on") { d.borrow_mut().typ = "arts".into(); } }
            false
        }),
        tick: tick_fn(move |bt, e, a, _dt| {
            activate(bt, e, a);
            if !a.getb("on") { return; }
            let mut acc = a.getn("acc") + 0.25;
            let pulse = acc >= 0.5 - 1e-9;
            if pulse { acc -= 0.5; }
            a.set("acc", acc.into());
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            for u in bt.allies_in_radius(x, y, 1.2, None, false) {
                let mut bs = BuffSpec::new("ab:originium"); bs.duration = Some(0.35); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("spRecoveryMul".into(), crate::jsmath::max(0.0, 1.0 + spr))]); bs.visible = true; bt.add_buff(u, bs);
                let at = bt.units[u].mem.get("chimeraAt").and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY);
                if !pulse || !(dmg > 0.0) || bt.time - at < 0.5 - 1e-6 { continue; }
                bt.units[u].mem.insert("chimeraAt".into(), bt.time.into());
                bt.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: dmg, typ: "true".into(), can_dodge: Some(false), sourceless: true, attack_type: Some("BUFF".into()), apply_way: Some("NONE".into()), tags: vec!["dot".into(), "pollution".into()], ..Default::default() });
            }
        }),
        ..Default::default() }
}

fn bounded_count(v: Option<&Value>, max: f64, fallback: f64) -> f64 { match v.and_then(|x| x.as_f64()).filter(|n| n.is_finite()) { Some(n) => crate::jsmath::min(max, crate::jsmath::max(0.0, n)), None => fallback } }
/// special.js enemy_10027_vtsk “帝国的甲胄”: entrance barrage on the highest-HP unit; ranged ×atk_scale_range; 3-hit charge attack
pub(super) fn vtsk(ab: &EnemyAb) -> Vec<Ability> {
    let (ap, mc) = (ab.sk.get("Appear").cloned(), ab.sk.get("MultiCombat").cloned());
    let n = bounded_count(ap.as_ref().and_then(|s| s.get("bb")).and_then(|b| b.get("times")).or(Some(&json!(0))), PLUGIN_TIMES_MAX, 0.0);
    let rng = ab.t(&["range.attack@atk_scale_range"]).unwrap_or(1.0);
    let mut out = vec![Ability {
        spawn: spawn_fn(move |bt, e, _a| {
            if enemy_timing::enabled("barrage") {
                enemy_timing::barrage(bt, e, n as usize);
                return;
            }
            bt.after(0.5, Rc::new(move |b2: &mut Battle, _s| {
                if !b2.units[e].alive || n == 0.0 { return; }
                let mut l = all_targets(b2, e);
                l.sort_by(|p, q| crate::sim::queries::js_chain(&[b2.units[*q].hp - b2.units[*p].hp]));
                let lock = match l.first() { Some(&x) => x, None => return };
                let mut i = 0.0;
                while i < n {
                    let (r, c) = (b2.units[lock].tile_r, b2.units[lock].tile_c);
                    let mut t = area_allies_in_tiles(b2, e, r, c, false, 1);
                    t.sort_by(|p, q| crate::sim::queries::js_chain(&[b2.units[*q].hp - b2.units[*p].hp]));
                    if let Some(&t) = t.first() { let atk = b2.units[e].s().atk; hurt(b2, e, t, atk, "phys"); }
                    i += 1.0;
                }
            }), crate::sim::hooks::Owner::Unit(e), false);
        }),
        hit_out: ab_fn(move |c, bt, e, _a| { if let Some(d) = &c.info { if d.borrow().is_attack && c.target != bt.units[e].blocked_by { d.borrow_mut().amount *= rng; } } false }),
        ..Default::default()
    }];
    if let Some(m) = mc {
        let times = bounded_count(m.get("bb").and_then(|b| b.get("times")).or(Some(&json!(1))), PLUGIN_TIMES_MAX, 1.0);
        out.push(Ability { cd: Some(sknum(Some(&m), "cd")), icd: sknum(Some(&m), "icd"), pr: sknum(Some(&m), "pr"),
            fire: Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| { if let Some(x) = ab_of_opt(bt, e) { x.borrow_mut().mem.insert("multi".into(), json!(times)); } })),
            dealt: ab_fn(|c, bt, e, _a| {
                let ab = match ab_of_opt(bt, e) { Some(x) => x, None => return false };
                let m = ab.borrow().mem.get("multi").and_then(|x| x.as_f64()).unwrap_or(0.0);
                if !(m > 1.0) { return false; }
                ab.borrow_mut().mem.insert("multi".into(), json!(0));
                let t = match c.target { Some(t) => t, None => return false };
                let mut i = 1.0;
                while i < m { let atk = bt.units[e].s().atk; hurt(bt, e, t, atk, "phys"); i += 1.0; }
                false
            }), ..Default::default() });
    }
    out
}

pub(super) fn snslime(_b: &Battle, _e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let r = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(1.25);
    vec![death_boom_st(ab.t(&["boom.atk_scale"]).unwrap_or(0.0), "phys", r, Some(("cold", ab.t(&["boom.freeze"]).unwrap_or(0.0))))]
}

pub(super) fn sotisd(ab: &EnemyAb) -> Vec<Ability> {
    let n = ab.t(&["taunt.taunt_level"]).unwrap_or(0.0);
    vec![Ability { spawn: spawn_fn(move |bt, e, _a| { if n != 0.0 && !n.is_nan() { let mut bs = BuffSpec::new("ab:taunt"); bs.mods = Some(vec![("taunt".into(), n)]); bs.persist = true; bt.add_buff(e, bs); } }), ..Default::default() }]
}

pub(super) fn lrrook(ab: &EnemyAb) -> Vec<Ability> {
    let (r, share) = (ab.t(&["takeDmg.range_radius"]).unwrap_or(1.7), ab.t(&["takeDmg.damage_scale"]).unwrap_or(0.0));
    vec![Ability {
        spawn: spawn_fn(move |bt, _e, a| { a.set("r", json!(r)); a.set("share", json!(share)); let n = bt.mem.get("enemies:chalices").and_then(|x| x.as_f64()).unwrap_or(0.0) + 1.0; bt.mem.insert("enemies:chalices".into(), json!(n)); }),
        death: ab_fn(|_c, bt, _e, _a| { let n = crate::jsmath::max(0.0, bt.mem.get("enemies:chalices").and_then(|x| x.as_f64()).unwrap_or(1.0) - 1.0); bt.mem.insert("enemies:chalices".into(), json!(n)); false }),
        ..Default::default()
    }]
}

pub(super) fn lysdb(ab: &EnemyAb) -> Vec<Ability> {
    let n = ab.t(&["Shield.max_block_damage_cnt"]).unwrap_or(0.0);
    vec![Ability { spawn: spawn_fn(move |bt, e, _a| grant_hit_shield(bt, e, n)), ..Default::default() }]
}

pub(super) fn mncrer(ab: &EnemyAb) -> Vec<Ability> {
    let (r, hs) = (ab.t(&["Boom.projectile_range"]).unwrap_or(1.0), ab.t(&["Boom.heal_scale"]).unwrap_or(0.0));
    vec![Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        let amt = bt.units[e].s().atk * hs; let (x, y) = (bt.units[e].x, bt.units[e].y);
        for o in bt.enemies_in_radius(x, y, r, false) { if o != e { bt.heal(e, o, amt, crate::sim::attack::HealOpts::default()); } }
        false
    }), ..Default::default() }]
}

pub(super) fn dseed(ab: &EnemyAb) -> Vec<Ability> {
    let r = ab.t(&["Passive.hp_ratio"]).unwrap_or(0.0);
    vec![Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.no_attack = true; let mut bs = BuffSpec::new("ab:dseed"); bs.persist = true; bs.flags = Some(Flags::of(&["selfBound", "noMove", "unblockable", "noDisplace"])); bt.add_buff(e, bs); }),
        iv: 1.0,
        tick: tick_fn(move |bt, e, _a, _dt| { if r > 0.0 { let mh = bt.units[e].s().max_hp; bt.deal_hp_lose(e, mh * r, None, vec![], false); } }),
        ..Default::default()
    }]
}

/// special.js: locks the highest max-HP ally in range, then 10 shots (0.5 s) at the highest HP% one on its 9 tiles
pub(super) fn stmgun(_b: &Battle, ab: &EnemyAb) -> Vec<Ability> {
    const CANNON_EVERY: f64 = 0.5; const CANNON_SHOTS: i32 = 10;
    const CANNON_IMMUNE: [&str; 5] = ["stun", "freeze", "cold", "levitate", "sleep"];
    fn in_range(bt: &mut Battle, e: UId) -> Vec<UId> {
        let reach = { let r = bt.units[e].base.range_radius; (if r != 0.0 && !r.is_nan() { r } else { 0.0 }) + crate::sim::ALLY_COLLIDER_RADIUS + 1e-9 };
        all_targets(bt, e).into_iter().filter(|&a| crate::detmath::hypot(bt.units[a].x - bt.units[e].x, bt.units[a].y - bt.units[e].y) <= reach).collect()
    }
    let s = ab.sk.get("Cannon").cloned();
    let scale = s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("atk_scale")).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let a = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let mut list = in_range(bt, e);
        list.sort_by(|&p, &q| { let (mp, mq) = (bt.units[p].s().max_hp, bt.units[q].s().max_hp); crate::sim::queries::js_chain(&[mq - mp]) });
        let lock = match list.first() { Some(&l) => l, None => return };
        let (r0, c0) = (crate::jsmath::round(bt.units[lock].y) as i32, crate::jsmath::round(bt.units[lock].x) as i32);
        let mut bs = BuffSpec::new("ab:cannon"); bs.duration = Some(CANNON_SHOTS as f64 * CANNON_EVERY); bs.flags = Some(Flags::of(&["noDisplace"])); bt.add_buff(e, bs);
        let abr = super::ab_of(bt, e);
        let had: Vec<String> = abr.borrow().immune.clone().unwrap_or_default();
        { let mut im = had.clone(); for k in CANNON_IMMUNE { if !im.iter().any(|x| x == k) { im.push(k.into()); } } abr.borrow_mut().immune = Some(im); }
        for i in 1..=CANNON_SHOTS {
            let (abr, had) = (abr.clone(), had.clone());
            bt.after(i as f64 * CANNON_EVERY, Rc::new(move |b2: &mut Battle, _h: &crate::sim::hooks::SchedRef| {
                if !b2.units[e].alive { return; }
                if i == CANNON_SHOTS { abr.borrow_mut().immune = Some(had.clone()); }
                let mut cands: Vec<UId> = allies_all(b2).into_iter().filter(|&a| {
                    let (ar, ac) = (crate::jsmath::round(b2.units[a].y) as i32, crate::jsmath::round(b2.units[a].x) as i32);
                    (ar - r0).abs() <= 1 && (ac - c0).abs() <= 1 }).collect();
                cands.retain(|&a| aura_selectable(b2, a) && !(b2.units[a].s().flags.has("liftoff") && b2.evades_ground(Some(e), a)));
                cands.sort_by(|&p, &q| crate::sim::queries::js_chain(&[b2.units[q].hp_ratio() - b2.units[p].hp_ratio()]));
                if let Some(&t) = cands.first() { let atk = b2.units[e].s().atk; hurt(b2, e, t, atk * scale, "arts"); }
            }), crate::sim::hooks::Owner::Unit(e), false);
        }
    }), false, Some(Rc::new(|bt: &mut Battle, e: UId, _a: &Rc<Ability>| !in_range(bt, e).is_empty())));
    a.map(|a| with_turn(_b, a, "enemy_1273_stmgun_2", "Cannon", true)).into_iter().collect()
}

/// special.js 心虚设计师: neural to its blocker every s; front damage − (faces the blocker, else the walk)
pub(super) fn crshd(ab: &EnemyAb) -> Vec<Ability> {
    let ratio = ab.t(&["block.ep_damage_ratio"]).unwrap_or(0.0);
    vec![
        Ability { iv: 1.0, tick: tick_fn(move |bt, e, _a, _dt| { if let Some(k) = bt.units[e].blocked_by { let atk = bt.units[e].s().atk; elem(bt, e, k, "neural", atk * ratio); } }), ..Default::default() },
        front_guard(ab.t(&["weakness.damage_resistance"]).unwrap_or(0.0), Rc::new(|bt: &mut Battle, e: UId, a: &Rc<Ability>| { // faceCrshd (e.facing: display only)
            let blk = bt.units[e].blocked_by.filter(|&k| bt.units[k].alive);
            let dx = match blk { Some(k) => bt.units[k].x - bt.units[e].x, None => bt.units[e].x - a.getn("px") };
            if dx.abs() > 1e-6 { a.set("facing", (if dx > 0.0 { 1.0 } else { -1.0 }).into()); }
            a.set("px", bt.units[e].x.into());
        })),
    ]
}

pub(super) fn rager(ab: &EnemyAb) -> Vec<Ability> {
    let v = ab.t(&["periodic_damage.damage"]).unwrap_or(0.0);
    vec![Ability { iv: 1.0, tick: tick_fn(move |bt, e, _a, _dt| { if v > 0.0 { bt.deal_damage(None, e, crate::sim::attack::DmgOpts { amount: v, typ: "true".into(), can_dodge: Some(false), sourceless: true, tags: vec!["dot".into(), "periodic".into()], ..Default::default() }); } }), ..Default::default() }]
}

pub(super) fn icebrk(ab: &EnemyAb) -> Vec<Ability> {
    let sc = ab.t(&["atkup.atk_scale"]).unwrap_or(1.0);
    vec![Ability { hit_out: ab_fn(move |c, bt, _e, _a| { if let (Some(d), Some(t)) = (&c.info, c.target) { if d.borrow().is_attack && bt.units[t].s().flags.has("freeze") { d.borrow_mut().amount *= sc; } } false }), ..Default::default() }]
}

pub(super) fn mlasrt(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("PowerAttack").cloned();
    let sc = s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("atk_scale")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(1.0);
    vec![ep("erosion", ab.t(&["EpDamage.attack@ep_damage_ratio"]).unwrap_or(0.0)), nth_attack_power(nth_of(s.as_ref()), sc, None, 0.0)]
}

/// special.js 咸鳞汁推荐者: fast with the barrel; the first unsilenced attack: a big hit + a buff zone for enemies
pub(super) fn wintun(ab: &EnemyAb) -> Vec<Ability> {
    const BARREL_RADIUS: f64 = 1.5;
    let s = ab.sk.get("BlockedBoom").cloned();
    let ms = ab.t(&["1.move_speed"]).unwrap_or(1.0);
    let (bs_, life, aspd, prob) = (skb(s.as_ref(), "blockee_atk_scale", 1.0), skb(s.as_ref(), "fixed_duration", 0.0), skb(s.as_ref(), "attack_speed", 0.0), skb(s.as_ref(), "prob", 0.0));
    vec![Ability { sil: true,
        spawn: spawn_fn(move |bt, e, _a| { let mut b0 = BuffSpec::new("ab:barrel"); b0.persist = true; b0.mods = Some(vec![("moveMul".into(), ms)]); bt.add_buff(e, b0); }),
        hit_out: ab_fn(move |c, _bt, _e, a| { if let Some(d) = &c.info { if !a.getb("done") && d.borrow().is_attack { d.borrow_mut().amount *= bs_; } } false }),
        attack: ab_fn(move |_c, bt, e, a| {
            if a.getb("done") { return false; }
            a.set("done", true.into());
            bt.remove_buff_key(e, "ab:barrel");
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            let left = Rc::new(std::cell::Cell::new(life));
            bt.every(0.5, Rc::new(move |b2: &mut Battle, h: &crate::sim::hooks::SchedRef| {
                for o in b2.enemies_in_radius(x, y, BARREL_RADIUS, false) { aura_buff(b2, o, "ab:barrelZone", 0.5, vec![("aspd".into(), aspd), ("dodgePhys".into(), prob)]); }
                left.set(left.get() - 0.5);
                if left.get() <= 0.0 { h.borrow_mut().cancelled = true; }
            }), crate::sim::hooks::Owner::None, false);
            false
        }),
        ..Default::default() }]
}

/// special.js 圣堂剑士: every SkillTrigger.interval s (≤ 5 times) a permanent speed / ATK stack
pub(super) fn hlchgr(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("ForeverEnhance").cloned();
    let (msa, atka) = (skb(s.as_ref(), "move_speed_add", 0.0), skb(s.as_ref(), "atk_add", 0.0));
    vec![Ability { iv: ab.t(&["SkillTrigger.interval"]).unwrap_or(6.0), tick: tick_fn(move |bt, e, a, _dt| {
        let n = a.getn("n") + 1.0; a.set("n", n.into());
        if n > 5.0 { return; }
        let mut bs = BuffSpec::new("ab:enhance"); bs.refresh = Some(Refresh::Stack); bs.stacks = Some(1.0); bs.max_stacks = Some(5.0); bs.persist = true;
        bs.mods = Some(vec![("moveFlat".into(), msa * bt.units[e].base.move_speed), ("atkPct".into(), atka)]);
        bt.add_buff(e, bs);
    }), ..Default::default() }]
}

/// special.js 水遁忍者: spinning phase (silenceable): phys AoE every interval; 失衡 stops it; no attack while spinning
pub(super) fn ymgtop(ab: &EnemyAb) -> Vec<Ability> {
    let st = ab.sk.get("SwitchModeTrigger").cloned();
    let (cd, icd) = (st.as_ref().map(|x| sknum(Some(x), "cd")).unwrap_or(60.0), st.as_ref().map(|x| sknum(Some(x), "icd")).unwrap_or(10.0));
    let (dur, iv, r, sc) = (ab.t(&["EndRotate.rotate_duration"]).unwrap_or(0.0), ab.t(&["RotateDamage.interval"]).unwrap_or(1.0), ab.t(&["RotateDamage.attack@range_radius"]).unwrap_or(1.0), ab.t(&["RotateDamage.attack@atk_scale"]).unwrap_or(1.0));
    let until = Rc::new(std::cell::Cell::new(0.0f64));
    let (u1, u2, u3, u4) = (until.clone(), until.clone(), until.clone(), until.clone());
    vec![
        Ability { sil: true, cd: Some(cd), icd, iv,
            fire: Some(Rc::new(move |bt: &mut Battle, _e: UId, _a: &Rc<Ability>| u1.set(bt.time + dur))),
            tick: tick_fn(move |bt, e, _a, _dt| {
                let f = bt.units[e].s().flags;
                if !(u2.get() > bt.time) || f.has("stun") || f.has("sleep") || f.has("disarm") { return; }
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for u in area_allies(bt, e, x, y, r) { if !bt.units[u].is_flying() { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * sc, "phys"); } }
            }), ..Default::default() },
        Ability { tick: tick_fn(move |bt, e, _a, _dt| { bt.units[e].eprofile.no_attack = u3.get() > bt.time; }), ..Default::default() },
        unbalanced(Rc::new(move |bt: &mut Battle, _e: UId, _a: &Rc<Ability>, _x: f64| { if u4.get() > bt.time { u4.set(0.0); } })),
    ]
}

/// special.js 澪: double hits; every (sp+1)th attack ×PowerAttack.atk_scale on both
pub(super) fn ymgprc(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("PowerAttack").cloned();
    let sc = s.as_ref().and_then(|x| x.get("bb")).and_then(|bb| bb.get("atk_scale")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(1.0);
    let n = nth_of(s.as_ref());
    vec![
        Ability {
            spawn: spawn_fn(|_bt, _e, a| { a.set("n", 0.into()); a.set("power", false.into()); }),
            before: ab_fn(move |_c, _bt, e, a| { let p = (a.getn("n") + 1.0) % n == 0.0; a.set("power", p.into()); let _ = e; false }),
            hit_out: ab_fn(move |c, _bt, _e, a| { if let Some(d) = &c.info { if a.getb("power") && d.borrow().is_attack { d.borrow_mut().amount *= sc; } } false }),
            attack: ab_fn(|_c, _bt, _e, a| { let k = a.getn("n") + 1.0; a.set("n", k.into()); false }),
            ..Default::default() },
        Ability { dealt: ab_fn(move |c, bt, e, _a| {
            let power = super::ab_of_opt(bt, e).and_then(|abx| abx.borrow().list.first().cloned()).map(|p| p.getb("power")).unwrap_or(false);
            if let Some(t) = c.target { if bt.units[t].alive { let atk = bt.units[e].s().atk; bt.deal_damage(Some(e), t, crate::sim::attack::DmgOpts { amount: atk * if power { sc } else { 1.0 }, typ: "phys".into(), can_dodge: Some(false), is_skill: false, tags: vec!["enemyAbility".into()], ..Default::default() }); } }
            false
        }), ..Default::default() },
    ]
}

/// special.js 异质裂兽·α: taunt +1; M0 shield (damage taken ×(1 − dr), ASPD up, a barrier)
pub(super) fn rkmbst(ab: &EnemyAb) -> Vec<Ability> {
    let (dr, aspd, ratio) = (ab.t(&["M0Shield.damage_resistance"]).unwrap_or(0.0), ab.t(&["M0Shield.attack_speed"]).unwrap_or(0.0), ab.t(&["M0Shield.init_shield_hp_ratio"]).unwrap_or(0.0));
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| { let mut bs = BuffSpec::new("ab:taunt"); bs.mods = Some(vec![("taunt".into(), 1.0)]); bs.persist = true; bt.add_buff(e, bs); }), ..Default::default() },
        Ability { spawn: spawn_fn(move |bt, e, _a| {
            let mut bs = BuffSpec::new("ab:m0"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("dmgTakenMul".into(), 1.0 - dr), ("aspd".into(), aspd)]); bt.add_buff(e, bs);
            let sh = bt.units[e].s().max_hp * ratio;
            if sh > 0.0 { let mut b2 = BuffSpec::new("ab:m0barrier"); b2.shield = Some(sh); b2.persist = true; bt.add_buff(e, b2); }
        }), ..Default::default() },
    ]
}

/// special.js kitParrot: 近地悬浮; sprints when first hit; stun / sleep / 缚地 grounds it (unblockable) for Stun.duration
pub(super) fn parrot(ab: &EnemyAb) -> Vec<Ability> {
    let down = ab.t(&["Stun.duration"]).unwrap_or(0.0);
    let (rd, rms) = (ab.t(&["M0SpeedUp.duration"]).unwrap_or(0.0), ab.t(&["M0SpeedUp.move_speed"]).unwrap_or(1.0));
    fn set_float(bt: &mut Battle, e: UId, on: bool) { if on { let mut bs = BuffSpec::new("ab:float"); bs.flags = Some(Flags::of(&["unblockable", "float", "noDisplace"])); bs.persist = true; bt.add_buff(e, bs); } else { bt.remove_buff_key(e, "ab:float"); } }
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| set_float(bt, e, true)), ..Default::default() },
        Ability {
            taken: ab_fn(move |_c, bt, e, a| {
                if a.getb("ran") || a.getb("down") { return false; }
                a.set("ran", true.into());
                let mut bs = BuffSpec::new("ab:parrotRun"); bs.duration = Some(rd); bs.mods = Some(vec![("moveMul".into(), rms)]); bt.add_buff(e, bs);
                false
            }),
            status: ab_fn(move |c, bt, e, a| {
                let st = c.status.clone().unwrap_or_default();
                if st == "freeze" { a.set("chill", true.into()); return false; }
                if a.getb("down") || !(st == "stun" || st == "sleep" || st == "groundbind") { return false; }
                a.set("down", true.into());
                set_float(bt, e, false);
                bt.remove_buff_key(e, "ab:parrotRun");
                let mut bs = BuffSpec::new("ab:parrotDown"); bs.flags = Some(Flags::of(&["unblockable"])); bs.persist = true; bt.add_buff(e, bs);
                if down > 0.0 { bt.apply_status(e, "stun", crate::sim::status::StatusOpts { duration: Some(down), ..Default::default() }); }
                false
            }),
            tick: tick_fn(|bt, e, a, _dt| {
                if a.getb("chill") && !bt.units[e].s().flags.has("freeze") { a.set("chill", false.into()); bt.apply_status(e, "stun", crate::sim::status::StatusOpts { duration: Some(0.05), ..Default::default() }); }
                let f = bt.units[e].s().flags;
                if a.getb("down") && !f.has("stun") && !f.has("groundbind") {
                    a.set("down", false.into());
                    bt.remove_buff_key(e, "ab:parrotDown");
                    bt.remove_buff_key(e, "ab:parrotRun");
                    set_float(bt, e, true);
                }
            }),
            ..Default::default() },
    ]
}

/// special.js kitNazg: its attack hits everyone around it (+ allies on infection tiles while it stands on one)
pub(super) fn lrnazg(_b: &Battle, _e: UId) -> Vec<Ability> {
    let rr = _b.units[_e].def.enemy().raw.get("stats").and_then(|x| x.get("rawRangeRadius")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan())
        .unwrap_or_else(|| { let r = _b.units[_e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 1.3 } });
    vec![Ability { before: ab_fn(move |c, bt, e2, _a| {
        let mut l = targets_near(bt, e2, rr);
        if on_terrain(bt, e2, "infection") { for u in allies_all(bt) { if !l.contains(&u) && on_terrain(bt, u, "infection") && bt.can_target_ally(e2, u, true) { l.push(u); } } }
        if !l.is_empty() { c.targets = by_priority(bt, e2, l); }
        false
    }), ..Default::default() }]
}

/// special.js 自制投石机: 索敌不受阻挡; each attack is a volley of `times` stones hit_interval apart, each splashing 1.5
pub(super) fn mnctpt(ab: &EnemyAb) -> Vec<Ability> {
    let n = crate::jsmath::max(1.0, bounded_count(ab.t.get("Attack.attack@times"), 100.0, 1.0).floor()) as usize;
    let interval = ab.t(&["Attack.attack@hit_interval"]).unwrap_or(0.3);
    let (pr, bound) = (ab.t(&["Attack.attack@projectile_range"]).unwrap_or(0.5), ab.t(&["Attack.attack@offset_bound"]).unwrap_or(3.0));
    type Aim = Rc<RefCell<(Option<UId>, f64, f64)>>;
    let aim: Rc<RefCell<Option<Aim>>> = Default::default();
    let a2 = aim.clone();
    fn splash(bt: &mut Battle, e: UId, x: f64, y: f64, r: f64, skip: Option<UId>) {
        if !(r > 0.0) { return; }
        for u in area_allies(bt, e, x, y, r) { if Some(u) == skip { continue; } let atk = bt.units[e].s().atk; bt.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: atk, typ: "phys".into(), is_attack: true, is_splash: true, tags: vec!["catapult:stone".into()], ..Default::default() }); }
    }
    fn stone(bt: &mut Battle, e: UId, aim: &Aim, radius: f64, in_play: bool, bound: f64) {
        let (t, mut x, mut y) = *aim.borrow();
        let t = t.filter(|&t| bt.units[t].alive);
        if in_play {
            if let Some(t) = t { x = bt.units[t].x; y = bt.units[t].y; let mut a = aim.borrow_mut(); a.1 = x; a.2 = y; }
            let span = if bound > 0.0 { bound } else { 0.0 };
            x += (bt.rng.next() * 2.0 - 1.0) * span; y += (bt.rng.next() * 2.0 - 1.0) * span;
            splash(bt, e, x, y, radius, None);
            return;
        }
        if let Some(t) = t { x = bt.units[t].x; y = bt.units[t].y; let mut a = aim.borrow_mut(); a.1 = x; a.2 = y; }
        let mut skip = None;
        if let Some(t) = t { if bt.can_target_ally(e, t, true) { let atk = bt.units[e].s().atk; bt.deal_damage(Some(e), t, crate::sim::attack::DmgOpts { amount: atk, typ: "phys".into(), is_attack: true, tags: vec!["catapult:stone".into()], ..Default::default() }); skip = Some(t); } }
        splash(bt, e, x, y, radius, skip);
    }
    vec![Ability {
        // (0.4.1 also sets profile.shot = 'lob': the 'atk' event's kind, display only)
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.block_free = true; bt.units[e].mem.insert("_deferHit".into(), true.into()); }),
        before: ab_fn(move |c, bt, e, _a| {
            match c.targets.first().copied() {
                Some(t) => { *aim.borrow_mut() = Some(Rc::new(RefCell::new((Some(t), bt.units[t].x, bt.units[t].y)))); }
                None => { if aim.borrow().is_none() { let (x, y) = (bt.units[e].x, bt.units[e].y); *aim.borrow_mut() = Some(Rc::new(RefCell::new((None, x, y)))); } }
            }
            false
        }),
        attack: ab_fn(move |_c, bt, e, _a| {
            let a = match a2.borrow().clone() { Some(a) => a, None => { let (x, y) = (bt.units[e].x, bt.units[e].y); Rc::new(RefCell::new((None, x, y))) } };
            let in_play = bt.units[e].buffs.iter().any(|b| b.borrow().key == "inPlay");
            let radius = if in_play { pr } else { 1.5 };
            for i in 0..n {
                if i == 0 || !(interval > 0.0) { stone(bt, e, &a, radius, in_play, bound); }
                else { let a3 = a.clone(); bt.after(interval * i as f64, Rc::new(move |b2: &mut Battle, _h: &crate::sim::hooks::SchedRef| stone(b2, e, &a3, radius, in_play, bound)), crate::sim::hooks::Owner::None, false); }
            }
            false
        }),
        ..Default::default() }]
}

/// 简饲源石虫: below half HP runs (faster, unblockable block_free_time s)
pub(super) fn trslim(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("StartRun").cloned();
    let (dur, ms) = (skb(s.as_ref(), "block_free_time", 0.0), skb(s.as_ref(), "move_speed", 0.0));
    cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| {
        let mut bs = BuffSpec::new("ab:run"); bs.duration = Some(dur); bs.mods = Some(vec![("moveMul".into(), 1.0 + ms)]); bs.flags = Some(Flags::of(&["unblockable"])); bs.visible = true;
        bt.add_buff(e, bs);
    }), true, Some(Rc::new(|bt: &mut Battle, e: UId, _a: &Rc<Ability>| bt.units[e].hp_ratio() < 0.5))).into_iter().collect()
}

pub(super) fn hammer(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("stuncombat"); vec![nth_attack_status(nth_of(s), "stun", s.map(|x| kits::num(x["bb"].get("stun"), 0.0)).unwrap_or(0.0), true)]
}
