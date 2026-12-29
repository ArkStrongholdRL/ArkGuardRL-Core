//! “萨米的意志” (boss_7).
use super::{sk, skill_ab};
use crate::sim::content::enemies::{attack_turn_skill, Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    all_targets, by_priority, can_cast, field_allies, hurt, lp_loss, skb, spawn_fn, tick_fn,
};
use crate::sim::unit::{BuffSpec, UId};
use crate::sim::Battle;
use std::cell::RefCell;
use std::rc::Rc;

struct DeerP { low: bool, acc: f64, held_until: f64, turn: i64 }

/// fairOrder(b, e, list, P): the engine priority (one player: byPriority)
/// fairOrder(b, e, list, P): the engine's priority (blocker → taunt → latest deployed), and on a pair field the top tier taken
/// in turns between the players' units, starting with the next player each call (`turn` = P.turn) [ASSUMED fairness rule]
fn fair_order(b: &mut Battle, e: UId, l: Vec<UId>, turn: &mut i64) -> Vec<UId> {
    let l = by_priority(b, e, l);
    if b.players.len() < 2 || l.len() < 2 { return l; }
    let blocked_by = b.units[e].blocked_by;
    let key = |b: &mut Battle, u: UId| -> (i32, f64) { (if blocked_by == Some(u) { 0 } else { 1 }, { let t = b.units[u].s().taunt; if t.is_nan() { 0.0 } else { t } }) };
    let top = key(b, l[0]);
    let (mut tier, mut rest) = (vec![], vec![]);
    for &u in &l { if key(b, u) == top { tier.push(u); } else { rest.push(u); } }
    let ids: Vec<Option<String>> = b.players.iter().map(|p| Some(p.player_id.clone())).collect();
    *turn = (*turn + 1).rem_euclid(ids.len() as i64);
    let mut queues: Vec<std::collections::VecDeque<UId>> = ids.iter().map(|pid| tier.iter().copied().filter(|&u| b.units[u].owner_id == *pid).collect()).collect();
    let mut out: Vec<UId> = vec![];
    let mut k = 0usize;
    while out.len() < tier.len() && k < tier.len() * ids.len() + ids.len() {
        let q = &mut queues[(*turn as usize + k) % ids.len()];
        if let Some(u) = q.pop_front() { out.push(u); }
        k += 1;
    }
    for &u in &tier { if !out.contains(&u) { out.push(u); } }
    out.extend(rest);
    out
}

pub(super) fn kit_deer(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let a0 = ab.borrow();
    let dr = a0.t(&["Madness.damage_resistance"]).unwrap_or(0.0);
    let atk_n = a0.t(&["Madness.enemy_smdeer_mad[attack].max_cnt"]).unwrap_or(1.0);
    let sk_n = a0.t(&["Madness.enemy_smdeer_mad[skill].max_target"]).unwrap_or(1.0);
    let (lasso, doom) = (sk(&a0, "Lasso"), sk(&a0, "Doom"));
    let p = Rc::new(RefCell::new(DeerP { low: false, acc: f64::INFINITY, held_until: 0.0, turn: -1 }));
    let (p1, p2) = (p.clone(), p.clone());
    let mut out = vec![Ability {
        spawn: spawn_fn(|bt, e2, _a| { bt.units[e2].eprofile.no_attack = true; }),
        tick: tick_fn(move |bt, e2, _a, dt| {
            if !p1.borrow().low && bt.units[e2].hp_ratio() < 0.5 {
                p1.borrow_mut().low = true;
                let mut bs = BuffSpec::new("boss:madness"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("physTakenMul".into(), 1.0 - dr), ("artsTakenMul".into(), 1.0 - dr)]); bt.add_buff(e2, bs);
            }
            if !can_cast(bt, e2, false) { return; }
            p1.borrow_mut().acc += dt;
            let iv = bt.units[e2].s().interval;
            if p1.borrow().acc < iv || bt.time < p1.borrow().held_until { return; }
            let l = all_targets(bt, e2);
            let cands = { let mut t = p1.borrow().turn; let r = fair_order(bt, e2, l, &mut t); p1.borrow_mut().turn = t; r };
            if cands.is_empty() { return; }
            p1.borrow_mut().acc = 0.0;
            if let Some(cast) = attack_turn_skill(bt, e2, false) { p1.borrow_mut().held_until = bt.time + if cast.clip > 0.0 { cast.clip } else { 0.0 }; return; }
            let want = if p1.borrow().low { atk_n } else { 1.0 };
            let mut cols: Vec<i32> = vec![];
            for t in cands { let c = bt.units[t].tile_c; if !cols.contains(&c) { cols.push(c); } if cols.len() as f64 >= want { break; } }
            for c in cols { // 【冰凌】 the whole column
                let hit: Vec<UId> = field_allies(bt, e2).into_iter().filter(|&u| bt.units[u].tile_c == c).collect();
                for u in hit { let atk = bt.units[e2].s().atk; bt.deal_damage(Some(e2), u, crate::sim::attack::DmgOpts { amount: atk, typ: "phys".into(), is_attack: true, ..Default::default() }); }
            }
            bt.units[e2].last_attack_at = bt.time;
            bt.units[e2].ustats.attacks += 1.0;
        }),
        ..Default::default()
    }];
    if let Some(s) = lasso {
        let s0 = s.clone();
        out.push(skill_ab(b, e, &s0, Some("Lasso"), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【自然涌动】
            let n = if p2.borrow().low { sk_n } else { skb(Some(&s), "max_target", 1.0) };
            let dur = skb(Some(&s), "projectile_life_time", 0.0);
            let sc = skb(Some(&s), "atk_scale", 0.0);
            let l = all_targets(bt, e2);
            let l = { let mut t = p2.borrow().turn; let r = fair_order(bt, e2, l, &mut t); p2.borrow_mut().turn = t; r };
            let k = (n.max(0.0).floor() as usize).min(l.len());
            for t in l.into_iter().take(k) {
                bt.apply_status(t, "stun", crate::sim::status::StatusOpts { duration: Some(dur), source: Some(e2), ..Default::default() });
                let mut bs = BuffSpec::new("boss:surge"); bs.duration = Some(dur); bs.interval = 1.0; bs.visible = true;
                bs.on_tick = Some(Rc::new(move |b3: &mut Battle, unit: UId, _bf: &crate::sim::BuffRef, _dt: f64| {
                    let atk = b3.units[e2].s().atk;
                    b3.deal_damage(Some(e2), unit, crate::sim::attack::DmgOpts { amount: atk * sc, typ: "arts".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into()], ..Default::default() });
                }));
                bt.add_buff(t, bs);
            }
        }), Some(Rc::new(move |bt: &mut Battle, _e2: UId, _a: &Rc<Ability>| !all_targets(bt, e).is_empty()))));
    }
    if let Some(s) = doom {
        let s0 = s.clone();
        out.push(skill_ab(b, e, &s0, Some("Doom"), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| {
            let sc = skb(Some(&s), "atk_scale", 0.0);
            for u in field_allies(bt, e2) { let atk = bt.units[e2].s().atk; hurt(bt, e2, u, atk * sc, "arts"); }
            lp_loss(bt, skb(Some(&s), "value", 0.0).abs(), "samiDoom", Some(e2));
        }), None));
    }
    out
}
