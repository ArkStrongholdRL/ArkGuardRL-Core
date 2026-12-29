//! 阿利斯泰尔，帝国余晖 (boss_6) and equipment.
use super::{sk, skill_ab};
use crate::sim::content::ids;
use crate::sim::content::enemies::{Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    ab_fn, area_allies_in_tiles, can_cast, field_allies, hurt, lp_loss, skb, sknum, spawn_fn, targets_near, tick_fn,
};
use crate::sim::unit::{BuffSpec, Flags, UId};
use crate::sim::{Battle, Pending};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

/// enemy SP per second [ASSUMED]; 莫非王土 delay after each 王权号令 [ASSUMED]; the equipment keys
const ENEMY_SP_PER_SEC: f64 = 1.0;
const ANIMATE_DELAY: f64 = 2.0;
const EQUIP_KEYS: [&str; 3] = ["enemy_10028_vtswd", "enemy_10029_vtshld", "enemy_10030_vtwand"];

/// Math.sign
fn js_sign(v: f64) -> f64 { if v > 0.0 { 1.0 } else if v < 0.0 { -1.0 } else { v } }

struct LionP { sp: f64, adv: bool, next_anim: Option<f64>, wand: bool }

pub(super) fn kit_lion(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let a0 = ab.borrow();
    let (eq, eq_a, st, st_a, su) = (sk(&a0, "equip"), sk(&a0, "equipA"), sk(&a0, "store"), sk(&a0, "storeA"), sk(&a0, "Suicide"));
    let p = Rc::new(RefCell::new(LionP { sp: 0.0, adv: false, next_anim: None, wand: false }));
    let disarm = b.data.get_enemy("enemy_10030_vtwand").and_then(|d| d.talent.get("1.disarmed_duration").and_then(|x| x.as_f64())).unwrap_or(0.0);
    let range = move |bt: &Battle| { let r = bt.units[e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 3.4 } };
    let cost = match &eq { Some(s) => { let sp = sknum(Some(s), "sp"); if sp > 0.0 { sp } else { 25.0 } } None => f64::INFINITY };
    let equipment = |bt: &Battle| { let mut l: Vec<UId> = bt.enemies.iter().copied().filter(|&q| bt.units[q].alive && EQUIP_KEYS.contains(&bt.units[q].def_id.as_str())).collect(); l.sort_by_key(|&q| bt.units[q].spawn_seq); l };
    let atk_of = |s: &Option<Value>| s.as_ref().and_then(|x| x.get("bb")).and_then(|x| x.get("atk_scale")).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0);
    let decree = { let p = p.clone(); let (eq, eq_a) = (eq.clone(), eq_a.clone()); move |bt: &mut Battle, e2: UId| -> bool { // 【王权号令】
        let skv = if p.borrow().adv && eq_a.is_some() { eq_a.clone() } else { eq.clone() };
        let r = range(bt);
        let l = targets_near(bt, e2, r);
        let t = match bt.rng.pick_idx(l.len()) { Some(i) => l[i], None => return false };
        let (r0, c0) = (bt.units[t].tile_r, bt.units[t].tile_c);
        let tiles = [(r0, c0), (r0 + 1, c0), (r0 - 1, c0), (r0, c0 + 1), (r0, c0 - 1)];
        let sc = atk_of(&skv);
        for u in area_allies_in_tiles(bt, e2, r0, c0, true, 1) { let atk = bt.units[e2].s().atk; hurt(bt, e2, u, atk * sc, "phys"); }
        let taken = equipment(bt);
        let free: Vec<(i32, i32)> = tiles.iter().copied().filter(|&(r, c)| bt.grid.in_rect(r, c) && bt.grid.is_low(r, c) && bt.grid.ground_passable(r, c, false) && bt.unit_at(r, c).is_none()
            && !taken.iter().any(|&q| crate::jsmath::round(bt.units[q].y) as i32 == r && crate::jsmath::round(bt.units[q].x) as i32 == c)).collect();
        if let Some(i) = bt.rng.pick_idx(free.len()) {
            let spot = free[i];
            let key = EQUIP_KEYS[bt.rng.pick_idx(EQUIP_KEYS.len()).unwrap()];
            let route = json!({ "motion": "FLY", "start": [spot.0, spot.1], "end": [spot.0, spot.1], "steps": [{ "t": "wait", "s": 99999 }] });
            let pd = Pending { time: 0.0, enemy_key: key.to_string(), route_index: 0, route, mods: Value::Null, source_player_id: None, bounty: Value::Null,
                tag: Some("part".into()), owner_player_id: bt.units[e2].owner_id.clone(), pos: Some((spot.0 as f64, spot.1 as f64)), seq: 0, count_in_total: Some(false), counted: false, in_total: false, precounted: false };
            bt.spawn_enemy(key, &pd, false);
        }
        true
    } };
    let animate = { let p = p.clone(); let (st, st_a) = (st.clone(), st_a.clone()); move |bt: &mut Battle, e2: UId| { // 【莫非王土】
        let adv = p.borrow().adv && st_a.is_some();
        let n = if adv { skb(st_a.as_ref(), "max_target", 2.0) } else { 1.0 };
        let skv = if adv { st_a.clone() } else { st.clone() };
        let l = equipment(bt);
        // equipment.slice(-n): the latest n (slice(-0) is all of them)
        let k = n.trunc();
        let start = if k == 0.0 || k.is_nan() { 0 } else if k > 0.0 { l.len().saturating_sub(k as usize) } else { (-k as usize).min(l.len()) };
        for q in l[start..].to_vec() {
            match bt.units[q].def_id.as_str() {
                "enemy_10028_vtswd" => {
                    let r = range(bt);
                    let ts = targets_near(bt, e2, r);
                    if let Some(i) = bt.rng.pick_idx(ts.len()) { let atk = bt.units[e2].s().atk; hurt(bt, e2, ts[i], atk * atk_of(&skv), "phys"); }
                }
                "enemy_10029_vtshld" => {
                    let sd = { let s = js_sign(bt.units[q].x - bt.units[e2].x); if s == 0.0 || s.is_nan() { -1.0 } else { s } };
                    let bbf = |k: &str| skv.as_ref().and_then(|x| x.get("bb")).and_then(|x| x.get(k)).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0);
                    let mut bs = BuffSpec::new("boss:vest"); bs.shield = Some(bbf("dynamic")); bs.persist = true; bs.visible = true;
                    bs.data.insert("side".into(), json!(sd)); bs.data.insert("cut".into(), json!(bbf("damage_resistance")));
                    bt.add_buff(e2, bs);
                }
                _ => { p.borrow_mut().wand = true; }
            }
            bt.kill(q, None);
        }
    } };
    let (p1, p2, p3, p4, pc, pf) = (p.clone(), p.clone(), p.clone(), p.clone(), p.clone(), p.clone());
    let adv = (a0.t(&["advance.hp_ratio"]).unwrap_or(0.0), a0.t(&["advance.def"]).unwrap_or(0.0), a0.t(&["advance.magic_resistance"]).unwrap_or(0.0));
    let mut out = vec![Ability {
        tick: tick_fn(move |bt, e2, _a, dt| {
            if !p1.borrow().adv && bt.units[e2].hp_ratio() <= adv.0 {
                p1.borrow_mut().adv = true;
                let mut bs = BuffSpec::new("boss:advance"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("defPct".into(), adv.1), ("resFlat".into(), adv.2)]); bt.add_buff(e2, bs);
            }
            if !can_cast(bt, e2, false) { return; }
            p1.borrow_mut().sp += dt * ENEMY_SP_PER_SEC;
            if equipment(bt).is_empty() { p1.borrow_mut().next_anim = None; return; }
            if p1.borrow().next_anim.is_none() { p1.borrow_mut().next_anim = Some(bt.time + ANIMATE_DELAY); }
            if bt.time >= p1.borrow().next_anim.unwrap() { animate(bt, e2); p1.borrow_mut().next_anim = Some(bt.time + if cost.is_finite() { cost } else { ANIMATE_DELAY }); }
        }),
        hit_in: ab_fn(|c, bt, e2, _a| { // vest: damage from its side ×(1 − damage_resistance) while the barrier holds
            let v = match bt.units[e2].find_buff("boss:vest") { Some(v) => v, None => return false };
            let (sh, side, cut) = { let v = v.borrow(); (v.shield, v.data.get("side").and_then(|x| x.as_f64()).unwrap_or(f64::NAN), v.data.get("cut").and_then(|x| x.as_f64()).unwrap_or(0.0)) };
            if let Some(s) = c.source { if sh > 0.0 && js_sign(bt.units[s].x - bt.units[e2].x) == side { if let Some(d) = &c.info { d.borrow_mut().mul *= 1.0 - cut; } } }
            false
        }),
        hit_out: ab_fn(move |c, _bt, _e2, _a| { if p2.borrow().wand { if let Some(d) = &c.info { if d.borrow().is_attack { d.borrow_mut().typ = "arts".into(); } } } false }),
        dealt: ab_fn(move |c, bt, e2, _a| {
            if !p3.borrow().wand { return false; }
            p3.borrow_mut().wand = false;
            if disarm > 0.0 { if let Some(t) = c.target { bt.apply_status(t, "disarm", crate::sim::status::StatusOpts { duration: Some(disarm), source: Some(e2), ..Default::default() }); } }
            false
        }),
        ..Default::default()
    }];
    let _ = p4;
    if let Some(s) = &eq {
        out.push(Ability { cd: Some(0.0), icd: 0.0, pr: sknum(Some(s), "pr"), atk: true, clip: ids::boss_attack_skill_clip(b, &b.units[e].def_id, "equip"),
            cond: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { if pc.borrow().sp < cost { return false; } let r = range(bt); !targets_near(bt, e2, r).is_empty() })),
            fire: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { if decree(bt, e2) { pf.borrow_mut().sp = 0.0; } })), ..Default::default() });
    }
    if let Some(s) = su {
        let s0 = s.clone();
        out.push(skill_ab(b, e, &s0, Some("Suicide"), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【斥退】
            let sc = skb(Some(&s), "atk_scale", 0.0);
            for u in field_allies(bt, e2) { let atk = bt.units[e2].s().atk; hurt(bt, e2, u, atk * sc, "arts"); }
            lp_loss(bt, skb(Some(&s), "value", 0.0).abs(), "repel", Some(e2));
        }), None));
    }
    out
}

pub(super) fn kit_equip() -> Vec<Ability> {
    vec![Ability { spawn: spawn_fn(|bt, e2, _a| { let mut bs = BuffSpec::new("boss:equip"); bs.persist = true; bs.flags = Some(Flags::of(&["invulnerable", "untargetable", "noMove"])); bt.add_buff(e2, bs); }), ..Default::default() }]
}
