//! 假想敌：铳 (boss_2 / boss_9). The gun and its springs share charge contact rules.
use super::{aspd_floor, sk, aggro_key, aggro_cmp};
use crate::sim::content::enemy_timing;
use crate::sim::content::enemies::{ab_of_opt, Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    ab_fn, all_targets, allies_all, area_allies, elem, filter_area_allies, hurt, hurt_with, skb, sknum, spawn_fn, step_toward, targets_near, tick_fn, unbalanced_now,
};
use crate::sim::unit::{BuffSpec, Flags, Kind, Refresh, UId};
use crate::sim::Battle;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;

const CHARGE_RADIUS: f64 = 0.35;
const OP_COLLIDER_RADIUS: f64 = 0.25;

const LINK_WIDTH: f64 = 0.5;

// PC achunt/S1 and actrp*/MoveToHunter use a CircleCollider2D trigger.
// Only operators have a verified character collider here. Leave tokens,
// links and trace arrival unchanged.
fn charge_overlap(kind: Kind, dx: f64, dy: f64, colliders: bool) -> bool {
    let r = if colliders && kind == Kind::Op {
        CHARGE_RADIUS + OP_COLLIDER_RADIUS
    } else {
        CHARGE_RADIUS
    };
    dx * dx + dy * dy <= r * r + 1e-9
}

pub(super) fn charge_targets(b: &mut Battle, e: UId, x: f64, y: f64, colliders: bool) -> Vec<UId> {
    if !colliders {
        return area_allies(b, e, x, y, CHARGE_RADIUS);
    }
    let mut targets = b.allies_in_radius(x, y, CHARGE_RADIUS + OP_COLLIDER_RADIUS, None, false);
    targets.retain(|&i| {
        let u = &b.units[i];
        charge_overlap(u.kind, u.x - x, u.y - y, colliders)
    });
    filter_area_allies(b, e, targets)
}

#[inline]
pub(super) fn gun_rule(name: &str) -> bool {
    !cfg!(feature = "audit-switches") || std::env::var(name).as_deref() == Ok("1")
}

#[test]
fn gun_contact_uses_both_circles_only_for_operators() {
    assert!(charge_overlap(Kind::Op, 0.6, 0., true));
    assert!(charge_overlap(Kind::Op, 0.4, 0.4, true));
    assert!(!charge_overlap(Kind::Op, 0.45, 0.45, true));
    assert!(!charge_overlap(Kind::Op, 0.4, 0., false));
    assert!(!charge_overlap(Kind::Token, 0., 0.4, true));
    assert!(charge_overlap(Kind::Token, 0., 0.35, true));
}

pub(super) fn is_gun(b: &Battle, o: UId) -> bool { b.units[o].def_id.contains("enemy_9017_achunt") }
pub(super) fn is_spring(b: &Battle, o: UId) -> bool { let k = &b.units[o].def_id; k.contains("enemy_9018_actrp") || k.contains("enemy_9019_actrp") || k.contains("enemy_9020_actrp") }

/// list.sort((p, q) => q.s.def - p.s.def || aggroCmp(p, q))[0]
fn highest_def(b: &mut Battle, l: Vec<UId>) -> Option<UId> {
    let mut k: Vec<(UId, f64, (f64, f64))> = l.into_iter().map(|u| { let d = b.units[u].s().def; (u, d, aggro_key(b, u)) }).collect();
    k.sort_by(|p, q| crate::sim::queries::js_chain(&[q.1 - p.1, aggro_cmp(p.2, q.2)]));
    k.first().map(|x| x.0)
}
/// segDist(px, py, ax, ay, bx, by)
fn seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let (dx, dy) = (bx - ax, by - ay); let l = dx * dx + dy * dy;
    let t = if l > 0.0 { crate::jsmath::max(0.0, crate::jsmath::min(1.0, ((px - ax) * dx + (py - ay) * dy) / l)) } else { 0.0 };
    crate::sim::detmath::hypot(px - (ax + t * dx), py - (ay + t * dy))
}

/// last: None = JS null (no attack yet), Some(None) = undefined (an attack without a target)
struct GunP { last: Option<Option<UId>>, n: f64, charge: Option<GunCharge> }

struct GunCharge {
    target: UId,
    deployment: u64,
    goal: (f64, f64),
    until: f64,
    search_at: f64,
    hit: Vec<(UId, u64)>,
}

// Default._attackTrigger selects one DEF_DES target at attack start.
// A change of DEF during the windup must not redirect the shot.
pub(crate) fn lock_gun_target(b: &mut Battle, e: UId, targets: &mut Vec<UId>) {
    if b.units[e].mem.contains_key("_gunTrace") {
        *targets = highest_def(b, std::mem::take(targets)).into_iter().collect();
    }
}

// Use the existing ground flow field for blocked lines. The PC component
// permits a nearby destination. Its random offset is still uncalibrated.
fn gun_goal(b: &Battle, e: UId, t: UId) -> Option<(f64, f64)> {
    let tile = |x: f64| crate::jsmath::round(x) as i32;
    let (x, y) = (b.units[e].x, b.units[e].y);
    let (tx, ty) = (b.units[t].x, b.units[t].y);
    let (r, c) = (tile(ty), tile(tx));
    if b.grid.ground_passable(r, c, false) && crate::grid::straight_clear(&b.grid, x, y, tx, ty) {
        return Some((tx, ty));
    }
    for (dr, dc) in [(0,0),(-1,0),(0,-1),(0,1),(1,0)] {
        let (nr, nc) = (r + dr, c + dc);
        if !b.grid.ground_passable(nr, nc, false) { continue; }
        if let Some(path) = b.grid.waypoints(tile(y), tile(x), nr, nc, false) {
            let &(row, col) = path.get(1).or_else(|| path.first())?;
            return Some((col as f64, row as f64));
        }
    }
    None
}

fn trace_gun(b: &mut Battle, e: UId, ch: &mut GunCharge, dt: f64) -> Option<(f64, f64)> {
    // TraceEnemy rechecks the target and destination, including redeploys.
    let t = ch.target;
    if b.units[t].deploy_seq == ch.deployment && b.units[t].ground && b.can_target_ally(e, t, true) {
        if let Some(goal) = gun_goal(b, e, t) { return Some(goal); }
    }
    if b.time + dt * 0.001 < ch.search_at { return None; }
    ch.search_at = b.time + 0.3;
    let valid = all_targets(b, e).into_iter()
        .filter(|&u| b.units[u].ground && gun_goal(b, e, u).is_some()).collect();
    ch.target = highest_def(b, valid)?;
    ch.deployment = b.units[ch.target].deploy_seq;
    gun_goal(b, e, ch.target)
}

pub(super) fn kit_gun(_b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let colliders = gun_rule("SH_GUN_COLLIDERS");
    let contact = enemy_timing::enabled("contact");
    let trace = gun_rule("SH_GUN_TRACE");
    // achunt_s_1[speed] is attached to S1, not to the common abilities.
    // The three spring passives really do carry BLOCK_FREE permanently.
    let block = gun_rule("SH_GUN_BLOCK");
    let a0 = ab.borrow();
    let hidden = a0.key.ends_with("_2");
    let step = a0.t(&["2.attack_speed"]).unwrap_or(0.0); let max_n = a0.t(&["2.max_stack_cnt"]).unwrap_or(0.0);
    let ep = a0.t(&["1.ep_damage_ratio"]).unwrap_or(0.0);
    let (ms3, sc3, dur3) = (a0.t(&["3.move_speed"]).unwrap_or(0.0), a0.t(&["3.atk_scale"]).unwrap_or(1.0), a0.t(&["3.duration"]).unwrap_or(0.0));
    let p = Rc::new(RefCell::new(GunP { last: None, n: 0.0, charge: None }));
    let range = move |bt: &Battle| { let r = bt.units[e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 2.0 } };
    let set_aspd = { let p = p.clone(); move |bt: &mut Battle| { let n = p.borrow().n; aspd_floor(bt, e, step * n); } };
    let ground_targets = |bt: &mut Battle, e2: UId| -> Vec<UId> { all_targets(bt, e2).into_iter().filter(|&u| bt.units[u].ground).collect() };
    let (sa1, sa2) = (set_aspd.clone(), set_aspd.clone());
    let (p1, p2) = (p.clone(), p.clone());
    let mut list = vec![Ability {
        spawn: spawn_fn(move |bt, e2, _a| {
            if !block {
                let mut bs = BuffSpec::new("boss:unblockable");
                bs.persist = true;
                bs.flags = Some(Flags::of(&["unblockable"]));
                bt.add_buff(e2, bs);
            }
            if trace { bt.units[e2].mem.insert("_gunTrace".into(), json!(true)); }
            sa1(bt); }),
        // 优先攻击防御力最高的单位
        before: ab_fn(move |c, bt, e2, _a| { if trace { return false; } let l = targets_near(bt, e2, range(bt)); if !l.is_empty() { if let Some(t) = highest_def(bt, l) { c.targets = vec![t]; } } false }),
        attack: ab_fn(move |c, bt, _e2, _a| {
            let t = c.targets.first().copied();
            { let mut q = p1.borrow_mut(); if Some(t) == q.last { q.n = crate::jsmath::min(max_n, q.n + 1.0); } else { q.last = Some(t); q.n = 0.0; } }
            sa2(bt); false
        }),
        dealt: ab_fn(move |c, bt, e2, _a| { if let Some(t) = c.target { let atk = bt.units[e2].s().atk; elem(bt, e2, t, "erosion", atk * ep); } false }),
        tick: tick_fn(move |bt, e2, _a, dt| {
            if p2.borrow().charge.is_none() || unbalanced_now(bt, e2) { return; }
            let (goal, until, target) = {
                let mut state = p2.borrow_mut();
                let ch = state.charge.as_mut().unwrap();
                let goal = if trace { trace_gun(bt, e2, ch, dt) } else { Some(ch.goal) };
                (goal, ch.until, ch.target)
            };
            let sp = (bt.units[e2].s().move_speed + ms3) * crate::sim::MOVE_SCALE * dt;
            let (nx, ny) = (bt.units[e2].x, bt.units[e2].y);
            let at_goal = goal.is_some_and(|(tx, ty)| step_toward(bt, e2, tx, ty, sp));
            if !bt.grid.ground_passable(crate::jsmath::round(bt.units[e2].y) as i32, crate::jsmath::round(bt.units[e2].x) as i32, false) { bt.units[e2].x = nx; bt.units[e2].y = ny; }
            let (x, y) = (bt.units[e2].x, bt.units[e2].y);
            let targets = charge_targets(bt, e2, x, y, colliders);
            let fresh = enemy_timing::entries(bt, &mut p2.borrow_mut().charge.as_mut().unwrap().hit, targets, contact);
            for u in fresh {
                let atk = bt.units[e2].s().atk;
                hurt(bt, e2, u, atk * sc3, "phys");
            }
            // Arrival uses TraceEnemy's threshold, independent of the damage circle.
            let stop = if trace {
                goal.is_some() && crate::sim::fixed::length(x - bt.units[target].x, y - bt.units[target].y) <= 0.4
            } else {
                at_goal || (x == nx && y == ny)
            };
            if stop || bt.time >= until {
                p2.borrow_mut().charge = None;
                bt.remove_buff_key(e2, "boss:charge");
                bt.units[e2].route.pts = None;
            }
        }),
        ..Default::default()
    }];
    if let Some(s1) = sk(&a0, "1") {
        let (pc, pf) = (p.clone(), p.clone());
        list.push(Ability { cd: Some(sknum(Some(&s1), "cd")), icd: sknum(Some(&s1), "icd"), pr: sknum(Some(&s1), "pr"),
            cond: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !ground_targets(bt, e2).is_empty() && pc.borrow().charge.is_none())),
            fire: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【最终之罚】 charge at the highest-DEF ground unit
                let l = ground_targets(bt, e2);
                let t = match highest_def(bt, l) { Some(t) => t, None => return };
                pf.borrow_mut().charge = Some(GunCharge {
                    target: t, deployment: bt.units[t].deploy_seq,
                    goal: (bt.units[t].x, bt.units[t].y), until: bt.time + dur3,
                    search_at: bt.time + 0.3, hit: vec![],
                });
                let mut bs = BuffSpec::new("boss:charge");
                bs.duration = Some(dur3);
                bs.visible = true;
                bs.flags = Some(Flags::of(&["noMove", "disarm", "unblockable"]));
                bt.add_buff(e2, bs);
                if block { bt.unblock(e2); }
            })), ..Default::default() });
    }
    if hidden {
        // 未尽的告解: another gun or spring keeps the reduction (refreshed on hit too)
        let m4 = a0.t(&["4.damage_scale"]).unwrap_or(1.0);
        let confession = Rc::new(move |bt: &mut Battle, e2: UId| {
            let other = bt.enemies.iter().any(|&o| o != e2 && bt.units[o].alive && (is_gun(bt, o) || is_spring(bt, o)));
            if other { let mut bs = BuffSpec::new("boss:confession"); bs.duration = Some(0.35); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("physTakenMul".into(), m4), ("artsTakenMul".into(), m4)]); bt.add_buff(e2, bs); }
            else { bt.remove_buff_key(e2, "boss:confession"); }
        });
        let (c1, c2) = (confession.clone(), confession.clone());
        list.push(Ability { iv: 0.25, tick: tick_fn(move |bt, e2, _a, _dt| c1(bt, e2)), hit_in: ab_fn(move |_c, bt, e2, _a| { c2(bt, e2); false }), ..Default::default() });
        if let Some(s3) = sk(&a0, "3") {
            let iv = s3.get("bb").and_then(|x| x.get("interval")).and_then(|x| x.as_f64()).unwrap_or(1.0);
            let val = skb(Some(&s3), "value", 0.0);
            list.push(Ability { iv, tick: tick_fn(move |bt, e2, _a, _dt| { // 【盲信之誓】 links
                let mut __li = 0usize; while __li < bt.enemies.len() { let sp = bt.enemies[__li]; __li += 1;
                    if !bt.units[sp].alive || !is_spring(bt, sp) { continue; }
                    for u in allies_all(bt) {
                        let (ux, uy, ex, ey, sx, sy) = (bt.units[u].x, bt.units[u].y, bt.units[e2].x, bt.units[e2].y, bt.units[sp].x, bt.units[sp].y);
                        if seg_dist(ux, uy, ex, ey, sx, sy) <= LINK_WIDTH { hurt_with(bt, e2, u, val, "phys", true, &["faithLink"]); }
                    }
                }
            }), ..Default::default() });
        }
        if let Some(s2) = sk(&a0, "2") {
            let (dur, mul) = (skb(Some(&s2), "dog_duration", 0.0), 1.0 + skb(Some(&s2), "move_speed", 0.0));
            list.push(Ability { cd: Some(sknum(Some(&s2), "cd")), icd: sknum(Some(&s2), "icd"), pr: sknum(Some(&s2), "pr"),
                cond: Some(Rc::new(|bt: &mut Battle, _e: UId, _a: &Rc<Ability>| bt.enemies.iter().any(|&o| bt.units[o].alive && is_spring(bt, o)))),
                fire: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【末日布道】 springs chase 铳 for the whole gain
                    let mut __li = 0usize; while __li < bt.enemies.len() { let sp = bt.enemies[__li]; __li += 1;
                        if !bt.units[sp].alive || !is_spring(bt, sp) { continue; }
                        let ab = match ab_of_opt(bt, sp) { Some(x) => x, None => continue };
                        ab.borrow_mut().mem.insert("dash".into(), json!({ "until": bt.time + dur, "mul": mul, "gun": e2 }));
                        let mut bs = BuffSpec::new("boss:dash"); bs.duration = Some(dur); bs.visible = true; bs.flags = Some(Flags::of(&["invulnerable", "noMove", "unblockable", "disarm"])); bt.add_buff(sp, bs);
                    }
                })), ..Default::default() });
        }
    }
    list
}
