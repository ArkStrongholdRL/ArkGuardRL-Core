//! 矩兽 and 后兽.
use super::{fire, cond, sk, sign, mem_b, alive_enemies};
use crate::sim::content::enemy_timing;
use crate::sim::content::enemies::{Ability, EnemyAb};
use crate::sim::content::enemies::archetypes::{blink_forward, timed, timed_c};
use crate::sim::content::enemies::helpers::{
    ab_fn, allies_all, area_allies, hurt, hurt_with, lp_loss, rtv, skb, sknum, spawn_fn, tick_fn, watch_deaths,
};
use crate::sim::unit::{BuffSpec, Flags, Refresh, UId};
use crate::sim::Battle;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

const BEAST: &str = "enemy_2124_dyjsfg";
const TAIL: &str = "enemy_2123_dyjsww";

const BLINK_DIST: f64 = 2.0;
const PUNISH_RADIUS: f64 = 1.5;

/// the 'move' / 'appear' legs carry a tile (JS `L.c != null`)
fn leg_pos(l: &crate::sim::ai::Leg) -> bool { l.t == "move" || l.t == "appear" }

pub(super) fn kit_beast(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let low = rtv(ab, "Huge.enemy_dyjsfg_low_damage_resistance.damage_resistance", 0.35);
    let high = rtv(ab, "Huge.enemy_dyjsfg_high_damage_resistance.damage_resistance", 0.9);
    let (tram_r, tram_s, tram_iv) = (rtv(ab, "Trample.range_radius", 1.6), rtv(ab, "Trample.atk_scale", 1.0), rtv(ab, "Trample.interval", 2.5));
    let love = rtv(ab, "OutOfControll.atk_scale", 2.0);
    let resist = -rtv(ab, "Huge.one_minus_status_resistance", -0.8);
    let (o_move, o_atk, o_block) = (rtv(ab, "Overload.move_speed", 2.0), rtv(ab, "Overload.atk", 0.5), rtv(ab, "Overload.block_volume", 1.0));
    let combat = sk(ab, "CombatAoe");
    vec![
        Some(Ability {
            spawn: spawn_fn(move |bt, e, _a| {
                bt.units[e].eprofile.no_attack = true;
                let v = if resist > 0.0 { crate::jsmath::min(1.0, resist) } else { 0.5 };
                // 矩兽 comes alone: level_act3autochess_h07_11 / _s name no 后兽 (enemyDbRefs, waves, branches). Spawning one here
                // (from the handbook link only) gave the field its 【自化】: every escort it touched hit all allies (全场) + 1 LP.
                bt.apply_status(e, "resist", crate::sim::status::StatusOpts { source: Some(e), value: Some(v), ..Default::default() });
            }),
            tick: tick_fn(move |bt, e, a, dt| {
                // no hp_ratio key on this record: overload once below half health [ASSUMED]
                if !a.getb("over") && bt.units[e].hp_ratio() < 0.5 {
                    a.set("over", true.into());
                    let mut bs = BuffSpec::new("reg:overload"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("moveMul".into(), o_move), ("atkPct".into(), o_atk)]); bt.add_buff(e, bs);
                    // SH_REAL_FIXES=beast: 【非命】 "自身占用阻挡数、攻击力与移动速度提升" — Overload.block_volume is added (最终攻势
                    // h07_11's weight 2 → 3). Off = the remake's assignment (→ 1).
                    let w0 = bt.units[e].block_weight;
                    if crate::realfix::on(crate::realfix::BEAST) { bt.units[e].block_weight += o_block; } else { bt.units[e].block_weight = o_block; }
                    if crate::realfix::trace_on() { let (w1, hr) = (bt.units[e].block_weight, bt.units[e].hp_ratio()); crate::realfix::trace(bt, json!({ "k": "beastOverload", "fix": crate::realfix::on(crate::realfix::BEAST), "before": w0, "after": w1, "hpRatio": hr })); }
                }
                let t = a.getn("tram") + dt;
                if t + 1e-9 < tram_iv { a.set("tram", t.into()); return; }
                a.set("tram", 0.0.into());
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for u in area_allies(bt, e, x, y, tram_r) { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * tram_s, "phys"); }
            }),
            hit_in: ab_fn(move |c, bt, e, _a| {
                // SH_REAL_FIXES=beast: 【明力】 "受到的物理与法术伤害大幅降低" — true damage passes uncut. Off = every type cut.
                let other = c.info.as_ref().map(|d| { let t = &d.borrow().typ; t != "phys" && t != "arts" }).unwrap_or(false);
                let pass = other && crate::realfix::on(crate::realfix::BEAST);
                let stopped = bt.units[e].blocked_by.is_some() || bt.units[e].s().flags.has("noMove") || bt.units[e].route.wait_left.map(|w| w > 0.0).unwrap_or(false);
                let dr = if stopped { low } else { high };
                if other && crate::realfix::trace_on() {
                    let (typ, amt) = c.info.as_ref().map(|d| (d.borrow().typ.clone(), d.borrow().amount)).unwrap_or_default();
                    crate::realfix::trace(bt, json!({ "k": "beastHit", "fix": pass, "typ": typ, "amount": amt, "cut": if pass { 0.0 } else { dr } }));
                }
                if pass { return false; }
                if let Some(d) = &c.info { d.borrow_mut().mul *= crate::jsmath::max(0.0, 1.0 - dr); }
                false
            }),
            death: ab_fn(move |_c, bt, e, _a| {
                if enemy_timing::enabled("beast_end") {
                    enemy_timing::beast_end(bt, e, TAIL, love);
                    return false;
                }
                for u in allies_all(bt) { if bt.units[u].alive { let atk = bt.units[e].s().atk; hurt_with(bt, e, u, atk * love, "phys", true, &[]); } }
                for o in alive_enemies(bt) {
                    if !bt.units[o].alive || o == e || bt.units[o].def_id == TAIL { continue; }
                    bt.units[o].counted = false; bt.units[o].in_total = false;
                    bt.kill(o, None);
                }
                false
            }),
            ..Default::default()
        }),
        if enemy_timing::enabled("beast_block") {
            combat.as_ref().map(|s| enemy_timing::beast_block(
                skb(Some(s), "range_radius", 1.6), skb(Some(s), "combat_atk_scale", 2.0), sknum(Some(s), "cd"),
            ))
        } else { timed_c(combat.as_ref(), {
            let s = combat.clone();
            fire(move |bt, e| {
                let r = skb(s.as_ref(), "range_radius", 1.6);
                let scale = skb(s.as_ref(), "combat_atk_scale", 2.0);
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for u in area_allies(bt, e, x, y, r) { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * scale, "phys"); }
            })
        }, false, cond(|bt, e| bt.units[e].blocked_by.is_some())) },
    ]
}

/// aimAt(unit, y, x): the current leg heads for (y, x)
fn aim_at(b: &mut Battle, u: UId, y: f64, x: f64) {
    let rt = &mut b.units[u].route;
    if rt.legs.is_empty() { return; }
    let i = rt.leg_idx.min(rt.legs.len() - 1);
    let (r, c) = (crate::jsmath::round(y), crate::jsmath::round(x));
    let l = &rt.legs[i];
    if l.t == "move" && l.r == r && l.c == c { return; }
    let fin = i == rt.legs.len() - 1;
    rt.legs[i] = crate::sim::ai::Leg { t: "move", r, c, time: 0.0, fin };
    rt.pts = None;
}

fn enter_form2(b: &mut Battle, e: UId) {
    if mem_b(b, e, "regForm2") { return; }
    b.units[e].mem.insert("regForm2".into(), json!(true));
    b.remove_buff_key(e, "reg:untarget");
    let (x, y) = (b.units[e].x, b.units[e].y);
    for o in alive_enemies(b) { if o != e { aim_at(b, o, y, x); } }
}

pub(super) fn kit_tail(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let radius = rtv(ab, "ReturnToDust.range_radius", 1.5);
    let atk_step = rtv(ab, "ReturnToDust.atk", 0.2);
    let max_stack = rtv(ab, "ReturnToDust.max_stack_cnt", 20.0);
    let arts_scale = rtv(ab, "ReturnToDust.atk_scale", 0.5);
    let life = rtv(ab, "ReturnToDust.life_value", 1.0);
    let level_iv = rtv(ab, "LevelUp.interval", 500.0);
    let (blink, punish, doom) = (sk(ab, "Blink"), sk(ab, "Punishment"), sk(ab, "GlobalDoom"));
    let touched: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(vec![]));
    vec![
        Some(Ability {
            spawn: spawn_fn(|bt, e, _a| {
                bt.units[e].eprofile.no_attack = true;
                let mut bs = BuffSpec::new("reg:untarget"); bs.persist = true; bs.flags = Some(Flags::of(&["untargetable"])); bt.add_buff(e, bs);
                watch_deaths(bt, e);
            }),
            tick: tick_fn(move |bt, e, a, dt| {
                let lv = a.getn("level") + dt; a.set("level", lv.into());
                if !mem_b(bt, e, "regForm2") && lv + 1e-9 >= level_iv { enter_form2(bt, e); }
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for o in bt.enemies_in_radius(x, y, radius, false) {
                    let id = bt.units[o].id;
                    if !bt.units[o].alive || o == e || bt.units[o].def_id == BEAST || touched.borrow().contains(&id) { continue; }
                    touched.borrow_mut().push(id);
                    bt.units[o].counted = false; bt.units[o].in_total = false; bt.units[o].lpr = 0.0;
                    bt.leak(o);
                    if life > 0.0 { lp_loss(bt, life, "returnToDust", Some(e)); }
                    // 全场: every ally, hidden ones included [ASSUMED]
                    for u in allies_all(bt) { if bt.units[u].alive { let atk = bt.units[e].s().atk; hurt_with(bt, e, u, atk * arts_scale, "arts", true, &[]); } }
                    let n = crate::jsmath::min(max_stack, a.getn("stacks") + 1.0); a.set("stacks", n.into());
                    let mut bs = BuffSpec::new("reg:dust"); bs.persist = true; bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("atkPct".into(), atk_step * n)]); bt.add_buff(e, bs);
                }
            }),
            other_death: ab_fn(|c, bt, e, _a| { if let Some(u) = c.unit { if bt.units[u].def_id == BEAST { enter_form2(bt, e); } } false }),
            ..Default::default()
        }),
        timed(blink.as_ref(), { let s = blink.clone(); fire(move |bt, e| tail_blink(bt, e, s.as_ref())) }, false),
        timed(punish.as_ref(), { let s = punish.clone(); fire(move |bt, e| tail_punish(bt, e, s.as_ref())) }, false),
        timed(doom.as_ref(), {
            let s = doom.clone();
            fire(move |bt, e| {
                let loss = skb(s.as_ref(), "value", -50.0).abs();
                if loss > 0.0 { lp_loss(bt, loss, "globalDoom", Some(e)); }
                bt.units[e].counted = false; bt.units[e].in_total = false;
                bt.kill(e, None);
            })
        }, false),
    ]
}

fn tail_blink(b: &mut Battle, e: UId, s: Option<&Value>) {
    let from_x = b.units[e].x;
    if blink_forward(b, e, BLINK_DIST).is_none() { return; }
    let dx = sign(b.units[e].x - from_x);
    let ally_dur = skb(s, "enemy_dyjsww_blink_buff[ally].duration", 30.0);
    let enemy_dur = skb(s, "enemy_dyjsww_blink_buff[enemy].duration", 30.0);
    let ally_aspd = skb(s, "enemy_dyjsww_blink_buff[ally].attack_speed", -50.0);
    let enemy_move = skb(s, "enemy_dyjsww_blink_buff[enemy].move_speed", 2.0);
    if dx == 0.0 { return; }
    for u in allies_all(b) {
        let hv = match b.units[u].dir { crate::game::Dir::Right => 1.0, crate::game::Dir::Left => -1.0, _ => 0.0 };
        if hv != 0.0 && sign(hv) == -dx {
            let mut bs = BuffSpec::new("enemy_dyjsww_blink_buff[ally]"); bs.duration = Some(ally_dur); bs.mods = Some(vec![("aspd".into(), ally_aspd)]); b.add_buff(u, bs);
        }
    }
    for o in alive_enemies(b) {
        if o == e || b.units[o].def_id == BEAST { continue; }
        let rt = &b.units[o].route;
        let sg = match rt.legs.get(rt.leg_idx) { Some(l) if leg_pos(l) => sign(l.c - b.units[o].x), _ => 0.0 };
        if sg == dx {
            let mut bs = BuffSpec::new("enemy_dyjsww_blink_buff[enemy]"); bs.duration = Some(enemy_dur); bs.mods = Some(vec![("moveMul".into(), enemy_move)]); b.add_buff(o, bs);
        }
    }
}

fn tail_punish(b: &mut Battle, e: UId, s: Option<&Value>) {
    let mut best: Option<(UId, f64)> = None;
    for u in allies_all(b) {
        if (b.units[u].y - b.units[e].y).abs() >= 0.5 { continue; }
        let d = (b.units[u].x - b.units[e].x).abs();
        let better = match best { None => true, Some((o, bd)) => d < bd || (d == bd && b.units[u].id < b.units[o].id) };
        if better { best = Some((u, d)); }
    }
    let best = match best { Some(x) => x.0, None => return };
    let amount = b.units[e].s().atk * skb(s, "atk_scale", 1.0);
    let (x, y) = (b.units[best].x, b.units[best].y);
    let hit = area_allies(b, e, x, y, PUNISH_RADIUS);
    let list: Vec<UId> = if b.units[best].alive { std::iter::once(best).chain(hit.into_iter().filter(|&u| u != best)).collect() } else { hit };
    for u in list { hurt(b, e, u, amount, "arts"); }
}
