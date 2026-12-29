//! 假想敌：茧 and its web.
use super::{fire, sk, wait_at, spawn_from};
use crate::sim::content::enemies::{Ability, EnemyAb};
use crate::sim::content::enemies::archetypes::timed;
use crate::sim::content::enemies::helpers::{
    ab_fn, all_targets, allies_all, can_cast, hurt, rtv, skb, spawn_fn, tick_fn,
};
use crate::sim::attack::DmgOpts;
use crate::sim::hooks::Owner;
use crate::sim::unit::{BuffSpec, Flags, Kind, Refresh, UId};
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

const WEB: &str = "enemy_9036_acweb";

/// pickByHp(b, enemy, maxTarget, batch): per board (owner, sorted), the `maxTarget` highest-HP targets; then the `batch` highest overall
fn pick_by_hp(b: &mut Battle, e: UId, max_target: f64, batch: f64) -> Vec<UId> {
    let mut by: Vec<(String, Vec<UId>)> = vec![];
    for u in all_targets(b, e) {
        let id = b.units[u].owner_id.clone().unwrap_or_default();
        match by.iter_mut().find(|x| x.0 == id) { Some(l) => l.1.push(u), None => by.push((id, vec![u])) }
    }
    by.sort_by(|p, q| crate::data::js_str_cmp(&p.0, &q.0));
    let cmp = |b: &Battle, p: &UId, q: &UId| crate::sim::queries::js_chain(&[b.units[*q].hp - b.units[*p].hp, b.units[*p].id as f64 - b.units[*q].id as f64]);
    let mut picked = vec![];
    for (_, mut l) in by {
        l.sort_by(|p, q| cmp(b, p, q));
        let n = crate::jsmath::min(l.len() as f64, max_target);
        let mut k = 0;
        while (k as f64) < n { picked.push(l[k]); k += 1; }
    }
    if picked.len() as f64 > batch {
        picked.sort_by(|p, q| cmp(b, p, q));
        picked.truncate(batch.max(0.0) as usize);
    }
    picked
}

/// SH_COCOON_FIX=1 (2026-12-13, upstream #1094 / 0e7ad8a3, DESIGN §37.516; found comparing the training env with the latest
/// remake): 假想敌·茧's dodge only the first time its HP falls strictly below each threshold (75 / 50 / 25 %), one 15 s buff per
/// threshold (several crossed at once: one refresh); off = 0.4.1's rule, which refreshes it on every tick and hit below 75 %, so
/// the dodge never ends
#[cfg(not(feature = "audit-switches"))]
const fn cocoon_fix() -> bool { true }
#[cfg(feature = "audit-switches")]
fn cocoon_fix() -> bool { static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *C.get_or_init(|| std::env::var("SH_COCOON_FIX").map(|v| v == "1").unwrap_or(false)) }

fn refresh_evade(b: &mut Battle, e: UId, ratio: f64, prob: f64, dur: f64) {
    if !(ratio > 0.0) || !(prob > 0.0) { return; }
    if cocoon_fix() {
        if !b.units[e].alive || b.units[e].hp_ratio() <= 0.0 { return; }
        let steps = ((1.0 - b.units[e].hp_ratio()) / ratio - 1e-9).ceil() - 1.0;
        let done = b.units[e].mem.get("cocoonEvadeSteps").and_then(|x| x.as_f64()).unwrap_or(0.0);
        if steps <= done { return; }
        b.units[e].mem.insert("cocoonEvadeSteps".into(), serde_json::json!(steps));
    } else {
        let steps = ((1.0 - b.units[e].hp_ratio()) / ratio + 1e-9).floor();
        if steps <= 0.0 { return; }
    }
    let mut bs = BuffSpec::new("reg:evade"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("dodgePhys".into(), prob), ("dodgeArts".into(), prob)]);
    b.add_buff(e, bs);
}

pub(super) fn kit_spider(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let max_target = rtv(ab, "Passive.attack@max_target", 3.0);
    let batch = rtv(ab, "Passive.attack@batch_max_target", 6.0);
    let poison = rtv(ab, "Poison.attack@damage", 0.0);
    let poison_dur = rtv(ab, "Poison.attack@duration", 0.0);
    let ev = (rtv(ab, "Evade.hp_ratio", 0.25), rtv(ab, "Evade.prob", 0.0), rtv(ab, "Evade.duration", 15.0));
    let p_acc = Rc::new(std::cell::Cell::new(f64::INFINITY));
    let net = sk(ab, "Net");
    let acid = sk(ab, "AcidRain");
    vec![
        Some(Ability {
            spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.no_attack = true; }),
            tick: tick_fn(move |bt, e, _a, dt| {
                refresh_evade(bt, e, ev.0, ev.1, ev.2);
                if !can_cast(bt, e, false) { return; }
                p_acc.set(p_acc.get() + dt);
                if !(p_acc.get() >= bt.units[e].s().interval) { return; }
                let targets = pick_by_hp(bt, e, max_target, batch);
                if targets.is_empty() { return; }
                p_acc.set(0.0);
                for u in targets {
                    let atk = bt.units[e].s().atk;
                    bt.deal_damage(Some(e), u, DmgOpts { amount: atk, typ: "phys".into(), is_attack: true, ..Default::default() });
                    if poison > 0.0 && poison_dur > 0.0 && bt.units[u].alive {
                        let mut bs = BuffSpec::new("reg:poison"); bs.duration = Some(poison_dur); bs.refresh = Some(Refresh::Replace); bs.interval = 1.0; bs.visible = true;
                        bs.on_tick = Some(Rc::new(move |b2: &mut Battle, unit: UId, _bf: &crate::sim::BuffRef, _dt: f64| {
                            b2.deal_damage(Some(e), unit, DmgOpts { amount: poison, typ: "arts".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into(), "poison".into()], ..Default::default() });
                        }));
                        bt.add_buff(u, bs);
                    }
                }
                bt.units[e].last_attack_at = bt.time;
                bt.units[e].ustats.attacks += 1.0;
            }),
            taken: ab_fn(move |_c, bt, e, _a| { refresh_evade(bt, e, ev.0, ev.1, ev.2); false }),
            ..Default::default()
        }),
        timed(net.as_ref(), {
            let net = net.clone();
            fire(move |bt, e| {
                let n = skb(net.as_ref(), "max_target", 2.0);
                let cap = skb(net.as_ref(), "batch_max_target", 4.0);
                let key = net.as_ref().and_then(|s| s.get("bs")).and_then(|x| x.get("enemy_key")).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).unwrap_or(WEB).to_string();
                for u in pick_by_hp(bt, e, n, cap) {
                    let (x, y) = (bt.units[u].x, bt.units[u].y);
                    spawn_from(bt, e, &key, (y, x), wait_at(y, x, "WALK"), None);
                }
            })
        }, false),
        timed(acid.as_ref(), { let s = acid.clone(); fire(move |bt, e| acid_rain(bt, e, s.as_ref())) }, false),
    ]
}

/// acidRain(b, e, sk): the board with the most operators takes true damage and an attack-speed cut every `interval` s
fn acid_rain(b: &mut Battle, e: UId, s: Option<&Value>) {
    let mut boards: Vec<(String, f64)> = vec![];
    for u in allies_all(b) {
        if b.units[u].kind != Kind::Op { continue; }
        let id = b.units[u].owner_id.clone().unwrap_or_default();
        match boards.iter_mut().find(|x| x.0 == id) { Some(x) => x.1 += 1.0, None => boards.push((id, 1.0)) }
    }
    let mut best: Option<(String, f64)> = None;
    for (id, n) in boards {
        let better = match &best { None => true, Some((bi, bn)) => n > *bn || (n == *bn && crate::data::js_str_cmp(&id, bi) == std::cmp::Ordering::Less) };
        if better { best = Some((id, n)); }
    }
    let best = match best { Some((id, n)) if n > 0.0 => id, _ => return };
    let dur = skb(s, "duration", 25.0);
    let iv = crate::jsmath::max(0.05, skb(s, "interval", 0.5));
    let dmg = skb(s, "damage", 75.0);
    let aspd = skb(s, "attack_speed", -50.0);
    let h = b.every(iv, Rc::new(move |bt: &mut Battle, h: &crate::sim::hooks::SchedRef| {
        if !bt.units[e].alive { h.borrow_mut().cancelled = true; return; }
        for u in allies_all(bt) {
            if bt.units[u].owner_id.clone().unwrap_or_default() != best { continue; }
            let mut bs = BuffSpec::new("reg:acid"); bs.duration = Some(iv + 0.15); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), aspd)]); bt.add_buff(u, bs);
            hurt(bt, e, u, dmg, "true");
        }
    }), Owner::Unit(e), false);
    b.after(dur, Rc::new(move |_bt: &mut Battle, _s| { h.borrow_mut().cancelled = true; }), Owner::Unit(e), false);
}

pub(super) fn kit_web(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let dur = rtv(ab, "Bundling.duration", 25.0);
    let ratio = rtv(ab, "Bundling.hp_ratio", 0.04);
    let taunt = rtv(ab, "Bundling.taunt_level", 1.0);
    let key_of = |b: &Battle, e: UId| format!("reg:bind:{}", b.units[e].id);
    vec![Some(Ability {
        spawn: spawn_fn(move |bt, e, _a| {
            bt.units[e].eprofile.no_attack = true;
            let mut bs = BuffSpec::new("reg:web"); bs.persist = true; bs.flags = Some(Flags::of(&["noMove", "noDisplace"])); bs.mods = Some(vec![("taunt".into(), taunt)]); bt.add_buff(e, bs);
        }),
        tick: tick_fn(move |bt, e, a, dt| {
            let mut acc = a.getn("acc") + dt;
            if acc + 1e-9 >= 1.0 { acc -= 1.0; a.set("acc", acc.into()); let mh = bt.units[e].s().max_hp; bt.deal_hp_lose(e, mh * ratio, None, vec![], false); } else { a.set("acc", acc.into()); }
            if !bt.units[e].alive { return; }
            let bind = key_of(bt, e);
            for u in allies_all(bt) {
                if (bt.units[u].x - bt.units[e].x).abs() < 0.5 && (bt.units[u].y - bt.units[e].y).abs() < 0.5 {
                    let mut bs = BuffSpec::new(&bind); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.flags = Some(Flags::of(&["disarm", "silence"])); bs.mods = Some(vec![("blockCnt".into(), -99.0)]);
                    bt.add_buff(u, bs);
                }
            }
        }),
        death: ab_fn(move |_c, bt, e, _a| { let bind = key_of(bt, e); for u in allies_all(bt) { bt.remove_buff_key(u, &bind); } false }),
        ..Default::default()
    })]
}
