//! “碎铳之簧” (法术 / 元素 / 频次护盾), the parts of 假想敌：铳.
use super::gun::{charge_targets, gun_rule, is_gun, is_spring};
use super::{sk, nearest_of, aggro_key, aggro_cmp};
use crate::sim::content::enemy_timing;
use crate::sim::content::enemies::{ab_of_opt, Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    ab_fn, area_allies, elem, hurt, nth_of, spawn_fn, step_toward, tick_fn, unbalanced_now,
};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffSpec, Flags, Side, UId};
use crate::sim::Battle;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

const SPRING_BOUNCE_FALLOFF: f64 = 0.85;
const SPRING_BOUNCE_RANGE: f64 = 2.0;
const SPRING_COMBO_HITS: usize = 10;
const SPRING_SHARE_TAG: &str = "springShare";
/// the share of a part's damage taken that its leader loses (PART_TRANSFER)
const PART_TRANSFER: f64 = 1.0;

struct SpringP { up: bool, down_at: Option<f64> }

/// transfer(b, c): a spring's damage taken passes to the highest-aggro gun, and split over the other springs
fn spring_transfer(b: &mut Battle, e: UId, amount: f64, cancelled: bool, dmg: &crate::sim::attack::DamageInfo, source: Option<UId>, credit: Option<UId>) {
    if !(amount > 0.0) || cancelled || dmg.tags.iter().any(|t| t == "hpLoss" || t == SPRING_SHARE_TAG) { return; }
    let credit = source.or(credit).filter(|&u| b.units[u].side == Side::Ally);
    let guns: Vec<UId> = b.enemies.iter().copied().filter(|&o| b.units[o].alive && is_gun(b, o)).collect();
    let mut k: Vec<(UId, (f64, f64))> = guns.into_iter().map(|g| (g, aggro_key(b, g))).collect();
    k.sort_by(|p, q| crate::sim::queries::js_chain(&[aggro_cmp(p.1, q.1)]));
    let amt = amount * PART_TRANSFER;
    if let Some(&(g, _)) = k.first() { b.deal_hp_lose_from(g, amt, credit, vec![], true, false, Some(dmg)); }
    let others: Vec<UId> = b.enemies.iter().copied().filter(|&o| b.units[o].alive && o != e && is_spring(b, o)).collect();
    let n = others.len() as f64;
    for t in others { b.deal_hp_lose_from(t, amt / n, credit, vec![SPRING_SHARE_TAG.to_string()], true, false, Some(dmg)); }
}

pub(super) fn kit_spring(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let colliders = gun_rule("SH_GUN_COLLIDERS");
    let contact = enemy_timing::enabled("contact");
    let combo = enemy_timing::enabled("combo");
    let contacts = RefCell::new(Vec::new());
    let a0 = ab.borrow();
    let key = b.units[e].def_id.clone();
    let kind: &'static str = if key.contains("9018") { "arts" } else if key.contains("9019") { "element" } else { "hits" };
    let t = |k: &str, d: f64| a0.t(&[k]).unwrap_or(d);
    let (scale, regen, shield_ratio, max_hits, atk_scale, ep) = (t("1.damage_scale", 1.0), t("1.regenerate_duration", 0.0), t("1.shield_ratio", 0.0), t("1.block_damage_max_times", 0.0), t("1.atk_scale", 0.0), t("1.ep_damage_ratio", 0.0));
    let p = Rc::new(RefCell::new(SpringP { up: false, down_at: None }));
    let drop: Rc<dyn Fn(&mut Battle)> = { let p = p.clone(); Rc::new(move |bt: &mut Battle| {
        { let mut q = p.borrow_mut(); q.up = false; q.down_at = Some(bt.time); } bt.remove_buff_key(e, "boss:springShield");
        // The 9019 / 9020 regenerate buff carries SILENCED for regenerate_duration. 9018's flags are empty.
        if kind != "arts" && regen > 0.0 {
            let mut bs = BuffSpec::new("boss:springRegen"); bs.duration = Some(regen); bs.flags = Some(Flags::of(&["silence"])); bs.status = Some("silence".into()); bs.visible = true;
            bt.add_buff(e, bs);
        }
    }) };
    let raise: Rc<dyn Fn(&mut Battle)> = { let p = p.clone(); let drop = drop.clone(); Rc::new(move |bt: &mut Battle| {
        p.borrow_mut().up = true;
        let mut bs = BuffSpec::new("boss:springShield"); bs.persist = true; bs.visible = true; bs.keep_empty_shield = true;
        if kind == "arts" { let mh = bt.units[e].s().max_hp; bs.shield = Some(mh * shield_ratio); bs.shield_type = Some(json!("arts")); }
        else if kind == "hits" { bs.shield_hits = max_hits; }
        let p1 = p.clone();
        bs.injury_fn = Some(Rc::new(move |_bt: &mut Battle, ev: &mut crate::sim::attack::InjuryEvent| {
            if !p1.borrow().up { return; }
            let normal = ev.dmg.borrow().attack_type == "NORMAL";
            if (kind == "arts" && ev.typ == "phys" && normal) || (kind == "element" && (ev.typ == "phys" || ev.typ == "arts")) { ev.amount *= scale; }
        }));
        let (p2, d2) = (p.clone(), drop.clone());
        bs.observe_fn = Some(Rc::new(move |bt: &mut Battle, ev: &crate::sim::attack::ObserveEvent| {
            if !p2.borrow().up { return; }
            let (sh, shh) = { let bf = ev.buff.borrow(); (bf.shield, bf.shield_hits) };
            if (kind == "arts" && !(sh > 1e-6)) || (kind == "hits" && !(shh > 0.0)) { d2(bt); return; }
            let src = match ev.source { Some(s) if bt.units[s].alive => s, _ => return };
            if kind != "arts" || ev.typ != "phys" || ev.dmg.borrow().attack_type != "NORMAL" { return; }
            let atk = bt.units[e].s().atk;
            let rider: Rc<dyn Fn(&mut Battle)> = Rc::new(move |b3: &mut Battle| {
                if !b3.units[src].alive { return; }
                let atk = b3.units[e].s().atk;
                if !(atk * ep > 0.0) { return; }
                b3.deal_damage(Some(e), src, crate::sim::attack::DmgOpts { amount: atk * ep, typ: "element".into(), element: Some("erosion".into()), ignore_select: true, tags: vec!["enemyAbility".into(), "springCounter".into()], ..Default::default() });
            });
            bt.deal_damage_req(None, Some(e), src, crate::sim::attack::DmgOpts { amount: atk * atk_scale, typ: "phys".into(), attack_type: Some("ADDITION".into()), apply_way: Some("NONE".into()),
                calculation: Some("precomputed".into()), ignore_select: true, tags: vec!["springCounter".into()], ..Default::default() }, Some(rider));
        }));
        bt.add_buff(e, bs);
        // actrpb_t_1[renegerate] / actrpc_t_1[regenerate] ON_BUFF_FINISH ClearEnemySp. actrpa has neither.
        if kind != "arts" {
            if let Some(ab) = ab_of_opt(bt, e) { let list = ab.borrow().list.clone(); for a in list { if a.attack.is_some() { a.set("n", json!(0)); } } }
            bt.remove_buff_key(e, "boss:springRegen");
        }
    }) };
    let (p1, r1, r2, d1) = (p.clone(), raise.clone(), raise.clone(), drop.clone());
    let mut out = vec![Ability {
        spawn: spawn_fn(move |bt, e2, _a| {
            let mut bs = BuffSpec::new("boss:springUnblockable"); bs.persist = true; bs.flags = Some(Flags::of(&["unblockable"])); bt.add_buff(e2, bs);
            r1(bt);
            if kind == "arts" {
                bt.on("modifierApplied", Rc::new(move |b3: &mut Battle, c: &mut Ctx| {
                    if c.target != Some(e) { return; }
                    let d = match &c.info { Some(d) => d.borrow().clone(), None => return };
                    spring_transfer(b3, e, c.amount, false, &d, c.source, c.credit);
                }), 0.0, Owner::Unit(e2), false);
            } else {
                let mut bs = BuffSpec::new("boss:springShare"); bs.persist = true;
                bs.observe_fn = Some(Rc::new(move |b3: &mut Battle, ev: &crate::sim::attack::ObserveEvent| { let d = ev.dmg.borrow().clone(); spring_transfer(b3, e, ev.amount, ev.cancelled, &d, ev.source, ev.credit); }));
                bt.add_buff(e2, bs);
            }
        }),
        burst: ab_fn(move |_c, bt, _e2, _a| { if kind == "element" && p1.borrow().up { d1(bt); } false }),
        tick: { let p = p.clone(); tick_fn(move |bt, e2, _a, dt| {
            let regen_now = { let q = p.borrow(); !q.up && q.down_at.map(|d| bt.time - d >= regen).unwrap_or(false) };
            if regen_now { r2(bt); }
            let ab = match ab_of_opt(bt, e2) { Some(x) => x, None => return };
            let d = match ab.borrow().mem.get("dash").filter(|x| !x.is_null()).cloned() { Some(d) => d, None => {
                contacts.borrow_mut().clear();
                return;
            } };
            if unbalanced_now(bt, e2) { return; }
            let gun = d["gun"].as_u64().map(|x| x as UId).filter(|&g| bt.units[g].alive).or_else(|| nearest_of(bt, e, |bt, o| is_gun(bt, o)));
            if let Some(g) = gun { let sp = bt.units[e2].s().move_speed * d["mul"].as_f64().unwrap_or(1.0) * crate::sim::MOVE_SCALE * dt; let (gx, gy) = (bt.units[g].x, bt.units[g].y); step_toward(bt, e2, gx, gy, sp); }
            let (x, y) = (bt.units[e2].x, bt.units[e2].y);
            let targets = charge_targets(bt, e2, x, y, colliders);
            let fresh = enemy_timing::entries(bt, &mut contacts.borrow_mut(), targets, contact);
            for u in fresh {
                let atk = bt.units[e2].s().atk;
                hurt(bt, e2, u, atk, "phys");
            }
            if bt.time >= d["until"].as_f64().unwrap_or(f64::INFINITY) { contacts.borrow_mut().clear(); ab.borrow_mut().mem.insert("dash".into(), Value::Null); bt.remove_buff_key(e2, "boss:dash"); bt.units[e2].route.pts = None; }
        }) },
        ..Default::default()
    }];
    if (kind == "element" || kind == "hits") && sk(&a0, "1").is_some() {
        let s = sk(&a0, "1").unwrap();
        let nth = nth_of(Some(&s));
        let (times, ratio, sc) = { let f = |k: &str| s.get("bb").and_then(|b| b.get(k)).and_then(|x| x.as_f64()).filter(|v| *v != 0.0 && !v.is_nan()); (f("times").unwrap_or(1.0), f("ep_damage_ratio").unwrap_or(0.0), f("atk_scale").unwrap_or(0.0)) };
        let p2 = p.clone();
        out.push(Ability { attack: ab_fn(move |c, bt, e2, a| {
            if !p2.borrow().up { return false; }
            let n = a.getn("n") + 1.0; a.set("n", n.into());
            if n % nth != 0.0 { return false; }
            let t0 = match c.targets.iter().copied().find(|&u| bt.units[u].alive) { Some(t) => t, None => return false };
            if kind == "element" { // bouncing element bullet
                let mut t = Some(t0);
                let mut hit: Vec<UId> = vec![];
                let mut k = 0.0;
                while k < times { let cur = match t { Some(x) => x, None => break };
                    hit.push(cur);
                    let atk = bt.units[e2].s().atk; elem(bt, e2, cur, "erosion", atk * ratio * crate::detmath::powi(SPRING_BOUNCE_FALLOFF, k));
                    let (px, py) = (bt.units[cur].x, bt.units[cur].y);
                    let l: Vec<UId> = area_allies(bt, e2, px, py, SPRING_BOUNCE_RANGE).into_iter().filter(|u| !hit.contains(u)).collect();
                    let mut kk: Vec<(UId, f64, (f64, f64))> = l.into_iter().map(|u| { let d = crate::sim::detmath::hypot(bt.units[u].x - px, bt.units[u].y - py); (u, d, aggro_key(bt, u)) }).collect();
                    kk.sort_by(|p, q| crate::sim::queries::js_chain(&[p.1 - q.1, aggro_cmp(p.2, q.2)]));
                    t = kk.first().map(|x| x.0);
                    k += 1.0;
                }
            } else if combo {
                enemy_timing::spring_combo(bt, e2, t0, sc, SPRING_COMBO_HITS);
            } else { // 十连击
                let mut i = 0; while i < SPRING_COMBO_HITS && bt.units[t0].alive { let atk = bt.units[e2].s().atk; hurt(bt, e2, t0, atk * sc, "phys"); i += 1; }
            }
            false
        }), ..Default::default() });
    }
    out
}
