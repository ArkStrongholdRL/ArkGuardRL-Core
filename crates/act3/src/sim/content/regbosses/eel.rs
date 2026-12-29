//! 假想敌：鳍 and 鳍·隐.
use super::{fire, sk};
use crate::sim::content::enemy_timing;
use crate::sim::content::enemies::{Ability, EnemyAb};
use crate::sim::content::enemies::archetypes::timed;
use crate::sim::content::enemies::helpers::{
    ab_fn, can_cast, allies_all, area_allies, area_allies_in_tiles, elem, hurt, nearest_ally, rtv, skb, tick_fn,
};
use crate::sim::unit::{BuffSpec, Flags, UId};
use crate::sim::Battle;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Default)]
struct EelSt { polls: u32, cast: Option<u32>, stacks: HashMap<u32, f64>, boost: bool, weather: f64, jump: Option<(u32, f64)>, last: Option<u32> }

fn end_shield_cast(b: &mut Battle, e: UId, state: &RefCell<EelSt>) {
    if state.borrow_mut().cast.take().is_some() { b.remove_buff_key(e, "ab:channel"); }
}

fn eel_blocked(b: &mut Battle, e: UId, state: &RefCell<EelSt>) {
    end_shield_cast(b, e, state);
    if b.remove_buff_key(e, "reg:shield") > 0 { state.borrow_mut().boost = true; }
}

fn shield_tick(b: &mut Battle, e: UId, state: &RefCell<EelSt>, dt: f64, dr: f64) {
    // Node waits for the nearest tick, but frame 26 lands on the first tick
    // past 26/30 s. Scale the clip for Core's 20 Hz boss battles too.
    let wait = |seconds: f64| (seconds / dt).round().max(1.0) as u32;
    let strike = ((26.0 / 30.0) / dt + 1e-6).floor() as u32 + 1;
    let cast = state.borrow().cast;
    if b.units[e].blocked_by.is_some() {
        eel_blocked(b, e, state);
    } else if let Some(n) = cast {
        if !can_cast(b, e, false) {
            end_shield_cast(b, e, state);
        } else {
            state.borrow_mut().cast = Some(n + 1);
            if n + 1 == strike {
                let m = (1.0 - dr).max(0.0);
                let mut bs = BuffSpec::new("reg:shield");
                bs.persist = true;
                bs.mods = Some(vec![("physTakenMul".into(), m), ("artsTakenMul".into(), m)]);
                b.add_buff(e, bs);
            }
            if n + 1 >= wait(50.0 / 30.0) { end_shield_cast(b, e, state); }
        }
    }
    state.borrow_mut().polls += 1;
    let u = &b.units[e];
    if state.borrow().polls % wait(0.1) == 0 && u.blocked_by.is_none() && !u.swing
        && b.time >= u.atk_stand_until - 1e-6 && state.borrow().cast.is_none()
        && !u.has_buff("reg:shield") && can_cast(b, e, false)
    {
        state.borrow_mut().cast = Some(0);
        let mut bs = BuffSpec::new("ab:channel");
        bs.persist = true;
        bs.flags = Some(Flags::of(&["disarm"]));
        b.add_buff(e, bs);
    }
}

pub(super) fn kit_eel(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let ratio = rtv(ab, "Passive.attack@ep_damage_ratio", 0.4);
    let chain_scale = rtv(ab, "Charge.attack@chain.atk_scale", 0.0);
    let has_chain = chain_scale > 0.0;
    let shield = sk(ab, "ShieldGen");
    let dr = skb(shield.as_ref(), "damage_resistance", 0.4);
    let next_scale = skb(shield.as_ref(), "damage_scale", 1.5);
    let weather_iv = rtv(ab, "Weather.interval", 0.0);
    let (cap, bonus) = (rtv(ab, "Charge.max_stack_cnt", 5.0), rtv(ab, "Charge.atk", 0.2));
    let max_t = rtv(ab, "Charge.attack@chain.max_target", 2.0);
    let per = crate::jsmath::max(1.0, rtv(ab, "Charge.attack@selector.stack_per_extra", 1.0));
    let extra = rtv(ab, "Charge.attack@selector.extra_per_stack", 1.0);
    let range = rtv(ab, "Passive.attack@projectile_range", 1.5);
    let weather = (rtv(ab, "Weather.atk_scale", 1.0), rtv(ab, "Weather.ep_damage_ratio", 0.4));
    let st = Rc::new(RefCell::new(EelSt::default()));
    let (s1, s2, s3) = (st.clone(), st.clone(), st.clone());
    let dis = sk(ab, "Discharge");
    let blocked = st.clone();
    vec![
        Some(Ability {
            blocked: ab_fn(move |_, bt, e, _| {
                eel_blocked(bt, e, &blocked);
                false
            }),
            status: ab_fn(move |_, bt, e, _| {
                if !can_cast(bt, e, false) { end_shield_cast(bt, e, &st); }
                false
            }),
            tick: tick_fn(move |bt, e, _a, dt| {
                shield_tick(bt, e, &s1, dt, dr);
                if !(weather_iv > 0.0) { return; }
                { let mut s = s1.borrow_mut(); s.weather += dt; if s.weather + 1e-9 < weather_iv { return; } s.weather = 0.0; }
                if enemy_timing::enabled("thunder") {
                    enemy_timing::thunder(bt, e, weather.0, weather.1);
                } else if crate::realfix::on(crate::realfix::STORM) { strike_dense(bt, e, weather.0, weather.1); } else { strike_crowd(bt, e, weather.0, weather.1); }
            }),
            hit_out: ab_fn(move |c, bt, _e, _a| {
                let d = match &c.info { Some(d) => d.clone(), None => return false };
                let t = match c.target { Some(t) => t, None => return false };
                if !d.borrow().is_attack { return false; }
                let mut s = s2.borrow_mut();
                if s.boost { d.borrow_mut().mul *= next_scale; s.boost = false; }
                if !has_chain { return false; }
                let id = bt.units[t].id;
                // SH_REAL_FIXES=chargereset ("连续攻击同一目标时提升该次攻击造成的伤害，并增加跳跃次数"): the stacks count consecutive
                // attacks on one target, so an attack on another target starts again at 1 (only the last target is kept). Off =
                // the remake's per-target count that never resets (back on an earlier target it resumes its old count).
                let switched = s.last.is_some() && s.last != Some(id);
                if crate::realfix::on(crate::realfix::CHARGERESET) && s.last != Some(id) { s.stacks.clear(); }
                s.last = Some(id);
                let n = crate::jsmath::min(cap, s.stacks.get(&id).copied().unwrap_or(0.0) + 1.0);
                if crate::realfix::trace_on() { crate::realfix::trace(bt, json!({ "k": "charge", "fix": crate::realfix::on(crate::realfix::CHARGERESET), "tid": id, "n": n, "switched": switched })); }
                s.stacks.insert(id, n);
                d.borrow_mut().mul *= 1.0 + n * bonus;
                s.jump = Some((id, n));
                false
            }),
            dealt: ab_fn(move |c, bt, e, _a| {
                let t = match c.target { Some(t) => t, None => return false };
                let stacks = match s3.borrow().jump { Some((id, n)) if has_chain && id == bt.units[t].id => n, _ => return false };
                s3.borrow_mut().jump = None;
                let jumps = (max_t - 1.0) + (stacks / per).floor() * extra;
                let charge = 1.0 + stacks * bonus;
                let mut from = t;
                let mut seen = vec![bt.units[t].id];
                let mut i = 0.0;
                // SH_REAL_FIXES=chaindecay ("攻击会在多个我方单位间跳跃，每次跳跃伤害降低"; aceel_2 "每次传导都会衰减伤害"): the k-th jump
                // deals chain.atk_scale^k (0.75, 0.5625, …) of the first jump's base, arts and neural alike — as the remake's other
                // enemy chains (hidden 械 above, 黑巫师, 雪怪). Off = every jump at chain.atk_scale (the remake's).
                let decay = crate::realfix::on(crate::realfix::CHAINDECAY);
                let mut m = chain_scale;
                while i < jumps && i < 8.0 {
                    let n = match nearest_ally(bt, e, from, range, &seen) { Some(n) => n, None => break };
                    seen.push(bt.units[n].id);
                    let atk = bt.units[e].s().atk;
                    hurt(bt, e, n, atk * m * charge, "arts");
                    if crate::realfix::trace_on() { crate::realfix::trace(bt, json!({ "k": "jump", "fix": decay, "i": i, "stacks": stacks, "m": m, "arts": atk * m * charge, "neural": atk * ratio * m })); }
                    let atk = bt.units[e].s().atk;
                    elem(bt, e, n, "neural", atk * ratio * m);
                    if decay { m *= chain_scale; }
                    from = n;
                    i += 1.0;
                }
                false
            }),
            ..Default::default()
        }),
        if ratio > 0.0 { Some(Ability { dealt: ab_fn(move |c, bt, e, _a| { if let Some(t) = c.target { let atk = bt.units[e].s().atk; elem(bt, e, t, "neural", atk * ratio); } false }), ..Default::default() }) } else { None },
        timed(dis.as_ref(), {
            let s = dis.clone();
            fire(move |bt, e| {
                let r = skb(s.as_ref(), "range_radius", 1.5);
                let scale = skb(s.as_ref(), "atk_scale", 1.25);
                let ep = skb(s.as_ref(), "ep_damage_ratio", ratio);
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for u in area_allies(bt, e, x, y, r) {
                    let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * scale, "arts");
                    if ep > 0.0 { let atk = bt.units[e].s().atk; elem(bt, e, u, "neural", atk * ep); }
                }
            })
        }, true),
    ]
}

/// strikeCrowd(b, e, ab): the most crowded tile (≥ 2 allies; ties: the lowest first id) takes arts + neural
fn strike_crowd(b: &mut Battle, e: UId, scale: f64, ep: f64) {
    let mut tiles: Vec<((i32, i32), Vec<UId>)> = vec![];
    for u in allies_all(b) {
        let k = (b.units[u].tile_r, b.units[u].tile_c);
        match tiles.iter_mut().find(|x| x.0 == k) { Some(l) => l.1.push(u), None => tiles.push((k, vec![u])) }
    }
    let mut best: Option<Vec<UId>> = None;
    for (_, l) in tiles {
        if l.len() < 2 { continue; }
        let better = match &best { None => true, Some(bl) => l.len() > bl.len() || (l.len() == bl.len() && b.units[l[0]].id < b.units[bl[0]].id) };
        if better { best = Some(l); }
    }
    if crate::realfix::trace_on() {
        let n = best.as_ref().map(|l| l.len()).unwrap_or(0);
        let who: Vec<Value> = best.iter().flatten().map(|&u| json!([b.units[u].def_id, format!("{:?}", b.units[u].kind), b.units[u].tile_r, b.units[u].tile_c])).collect();
        crate::realfix::trace(b, json!({ "k": "storm", "fix": false, "n": n, "who": who }));
    }
    for u in best.unwrap_or_default() {
        let atk = b.units[e].s().atk; hurt(b, e, u, atk * scale, "arts");
        if ep > 0.0 { let atk = b.units[e].s().atk; elem(b, e, u, "neural", atk * ep); }
    }
}

/// SH_REAL_FIXES=storm: hidden 鳍's 雷暴天气 "周期性雷击站位密集的我方单位" (Weather.interval 30, atk_scale 1, ep_damage_ratio 0.4;
/// no radius in the data). The densest 3×3 of tiles (Chebyshev 1 — the season's other blast areas, 刺胄之弹 / 剑 / 锤's
/// "周围8格", and for units on tiles the same set as a radius-1.5 circle around the centre tile) takes Weather.atk_scale ×ATK
/// arts + ep_damage_ratio ×ATK neural on each unit there, selected as the leaders' other area effects (area_allies_in_tiles:
/// no 隐匿 non-blocking or airborne one for this ground leader). Centres: every tile within 1 of one of our units, in (row,
/// col) order; the first with the most units wins; at least 2 units (a lone unit is not 站位密集) [ASSUMED: the area, the
/// minimum, the tie]. Off = strike_crowd above (two units on one tile, which placement never produces).
fn strike_dense(b: &mut Battle, e: UId, scale: f64, ep: f64) {
    let mut centres: Vec<(i32, i32)> = vec![];
    for u in allies_all(b) {
        if b.units[u].hidden { continue; }
        let (r0, c0) = (b.units[u].tile_r, b.units[u].tile_c);
        for dr in -1..=1 { for dc in -1..=1 { let k = (r0 + dr, c0 + dc); if !centres.contains(&k) { centres.push(k); } } }
    }
    centres.sort();
    let mut best: Vec<UId> = vec![];
    for (r, c) in centres {
        let l = area_allies_in_tiles(b, e, r, c, false, 1);
        if l.len() > best.len() { best = l; }
    }
    if crate::realfix::trace_on() {
        let n = best.len();
        let who: Vec<Value> = best.iter().map(|&u| json!([b.units[u].def_id, format!("{:?}", b.units[u].kind), b.units[u].tile_r, b.units[u].tile_c])).collect();
        crate::realfix::trace(b, json!({ "k": "storm", "fix": true, "n": if n >= 2 { n } else { 0 }, "who": who }));
    }
    if best.len() < 2 { return; }
    for u in best {
        if !b.units[u].alive { continue; }
        let atk = b.units[e].s().atk; hurt(b, e, u, atk * scale, "arts");
        if ep > 0.0 && b.units[u].alive { let atk = b.units[e].s().atk; elem(b, e, u, "neural", atk * ep); }
    }
}
