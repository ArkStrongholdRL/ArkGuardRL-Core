//! server/sim/content/enemies/passengers.js
use super::{Ability, EnemyAb};
use super::helpers::{ab_fn, can_cast, spawn_fn, tick_fn};
use crate::sim::unit::*;
use crate::sim::Battle;
use std::cell::RefCell;
use std::rc::Rc;

/// passengers.js passengerBus(ab, camel): picks up the ground enemies within 0.5 (≤ max), carries them hidden, drops them at its death
pub(super) fn passenger_bus(ab: &EnemyAb, camel: bool) -> Ability {
    let max = if camel { ab.t(&["bus.max_cnt", "Bus.max_cnt"]) } else { ab.t(&["Bus.max_cnt", "bus.max_cnt"]) }.unwrap_or(if camel { 5.0 } else { 4.0 });
    let speed = ab.t(&["bus.move_speed"]).unwrap_or(-0.2);
    let pass: Rc<RefCell<Vec<UId>>> = Default::default();
    let seats = Rc::new(std::cell::Cell::new(0usize));
    let carried_by = |bt: &Battle, p: UId, e: UId| bt.units[p].mem.get("carrier").and_then(|x| x.as_u64()) == Some(e as u64);
    let (p1, p2, s1, s2) = (pass.clone(), pass.clone(), seats.clone(), seats.clone());
    Ability {
        spawn: spawn_fn(move |bt, e, _a| { if camel { bt.units[e].mem.insert("moveSpeedFloor".into(), 0.1.into()); bt.units[e].mark_dirty(); } }),
        tick: tick_fn(move |bt, e, _a, _dt| {
            let keep: Vec<UId> = p1.borrow().iter().copied().filter(|&p| {
                if bt.units[p].alive && carried_by(bt, p, e) { return true; }
                if carried_by(bt, p, e) { bt.units[p].mem.remove("carrier"); }
                false
            }).collect();
            *p1.borrow_mut() = keep;
            let f = bt.units[e].s().flags;
            let picking = can_cast(bt, e, false) && !f.has("freeze") && !f.has("sleep") && !f.has("levitate");
            if picking {
                let mut __li = 0usize; while __li < bt.enemies.len() { let p = bt.enemies[__li]; __li += 1;
                    if p1.borrow().len() as f64 >= max { break; }
                    let ok = { let u = &bt.units[p]; p != e && u.alive && u.deployed && !u.hidden && !u.mem.contains_key("carrier")
                        && !(u.is_boss || matches!(&u.def, Def::Enemy(d) if d.rank == "BOSS")) && !matches!(&u.def, Def::Enemy(d) if d.tags.iter().any(|t| t == "machine")) && u.motion != "FLY"
                        && crate::detmath::hypot(u.x - bt.units[e].x, u.y - bt.units[e].y) <= 0.5 + 1e-9 };
                    if !ok { continue; }
                    bt.units[p].mem.insert("carrier".into(), (e as u64).into());
                    bt.units[p].swing = false;
                    bt.cut_attack_stand(p);
                    bt.set_hidden(p, true);
                    p1.borrow_mut().push(p);
                }
            }
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            for &p in p1.borrow().iter() { bt.units[p].x = x; bt.units[p].y = y; bt.units[p].moving = false; }
            let n = p1.borrow().len();
            if camel && s1.get() != n {
                s1.set(n);
                let mut bs = BuffSpec::new("ab:busSpeed"); bs.persist = true; bs.mods = Some(vec![("moveMul".into(), crate::jsmath::max(0.0, 1.0 + speed * n as f64))]); bt.add_buff(e, bs);
            }
        }),
        death: ab_fn(move |_c, bt, e, _a| { // unload
            let list = std::mem::take(&mut *p2.borrow_mut());
            for p in list {
                if carried_by(bt, p, e) { bt.units[p].mem.remove("carrier"); }
                if !bt.units[p].alive { continue; }
                if camel { let (ex, ey) = (bt.units[e].x, bt.units[e].y); let dx = bt.rng.range(-0.2, 0.2); bt.units[p].x = ex + dx; let dy = bt.rng.range(-0.2, 0.2); bt.units[p].y = ey + dy; }
                else { bt.units[p].x = crate::jsmath::round(bt.units[e].x); bt.units[p].y = crate::jsmath::round(bt.units[e].y); }
                bt.clamp_pos(p);
                let (legs, li) = if camel { (bt.units[e].route.legs.clone(), bt.units[e].route.leg_idx) } else { (bt.units[p].route.legs.clone(), bt.units[p].route.leg_idx) };
                let mut i = li;
                if legs.get(i).map(|l| l.t == "wait").unwrap_or(false) { i += 1; }
                bt.units[p].route = crate::sim::ai::RouteState { legs: legs.get(i..).map(|x| x.to_vec()).unwrap_or_default(), version: -1, ..Default::default() };
                bt.units[p].swing = false;
                bt.units[p].atk_stand_until = f64::NEG_INFINITY;
                bt.set_hidden(p, false);
            }
            s2.set(0);
            false
        }),
        ..Default::default() }
}
