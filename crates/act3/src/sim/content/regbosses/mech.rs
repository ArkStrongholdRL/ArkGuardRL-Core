//! 假想敌：械, 齿轮 and 冲击之械.
use super::{fire, cond, sk, sign, mem_b, alive_enemies, wait_at, spawn_from};
use crate::sim::content::enemies::{AbUnitFn, Ability, EnemyAb};
use crate::sim::content::enemies::archetypes::{timed, timed_c};
use crate::sim::content::enemies::helpers::{
    ab_fn, allies_all, area_allies, can_cast, hurt, nearest_ally, rsv, rtv, skb, sknum, spawn_fn, tick_fn,
};
use crate::sim::detmath::hypot;
use crate::sim::unit::{BuffSpec, Flags, Refresh, UId};
use crate::sim::{Battle, COLS};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const MECH: &str = "enemy_9029_acfnc";
const MECH_2: &str = "enemy_9029_acfnc_2";
const GEAR: &str = "enemy_9028_acfncb";
const ARMOR: &str = "enemy_9027_acfnca";

const CHAIN_RANGE: f64 = 2.5;
const ARMOR_HIT: f64 = 0.7;
const SLAM_RADIUS: f64 = 0.9;

fn mem_f(b: &Battle, u: UId, k: &str) -> Option<f64> { b.units[u].mem.get(k).and_then(|x| x.as_f64()) }

/// toEnd(b, y, x, motion)
fn to_end(b: &Battle, y: f64, x: f64) -> Value {
    let end = b.grid.special_tiles("end").first().map(|p| json!([p.0, p.1])).unwrap_or(json!([crate::jsmath::round(y), crate::jsmath::round(x)]));
    json!({ "motion": "WALK", "start": [y, x], "end": end, "checkpoints": [] })
}

/// livingOf(b, key, bossId)
fn living_of(b: &Battle, key: &str, boss_id: Option<u32>) -> Vec<UId> {
    alive_enemies(b).into_iter().filter(|&u| b.units[u].def_id == key && boss_id.map(|id| mem_f(b, u, "regBossId") == Some(id as f64)).unwrap_or(true)).collect()
}
/// squadTargets(b, cap): 【洪流攻势】 targets (PRTS 假想敌：械): on each player's field the ally with the most block, ties to the
/// highest 仇恨 (the later deployed: targeting.js aggro), then the lower id; at most `cap` fields (SommonSquad batch_max_target 2,
/// max_target 1 per field), in player order
fn squad_targets(b: &mut Battle, cap: f64) -> Vec<UId> {
    let mut best: Vec<(String, UId, f64)> = vec![];
    let aggro = |b: &Battle, u: UId| { let x = &b.units[u]; if x.aggro_seq != 0 { x.aggro_seq as f64 } else { x.deploy_seq as f64 } };
    for u in allies_all(b) {
        let k = b.units[u].owner_id.clone().unwrap_or_default();
        let blk = b.units[u].s().block_cnt;
        let (ag, id) = (aggro(b, u), b.units[u].id);
        match best.iter_mut().find(|x| x.0 == k) {
            None => best.push((k, u, blk)),
            Some(o) => {
                let (oa, oid) = (aggro(b, o.1), b.units[o.1].id);
                if blk > o.2 || (blk == o.2 && (ag > oa || (ag == oa && id < oid))) { o.1 = u; o.2 = blk; }
            }
        }
    }
    best.sort_by(|a, c| a.0.cmp(&c.0));
    let n = crate::jsmath::max(0.0, cap);
    best.into_iter().enumerate().filter(|(i, _)| (*i as f64) < n).map(|(_, x)| x.1).collect()
}
/// Up, right, down, left of a tile (rows grow upward on the field: tiles.js deploy order).
const SQUAD_SIDES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn spawn_gear(b: &mut Battle, boss: UId, at: UId, key: &str) -> Option<UId> { let (x, y) = (b.units[at].x, b.units[at].y); spawn_gear_at(b, boss, x, y, key) }
/// spawnGear(b, boss, { x, y }, key)
fn spawn_gear_at(b: &mut Battle, boss: UId, x: f64, y: f64, key: &str) -> Option<UId> {
    if key.is_empty() { return None; }
    let r = to_end(b, y, x);
    spawn_from(b, boss, key, (y, x), r, Some("part"))
}
fn spawn_armor_pair(b: &mut Battle, boss: UId) {
    for i in 0..2 {
        let dir = if i == 0 { -1.0 } else { 1.0 };
        let (y, x) = (b.units[boss].y, b.units[boss].x + dir);
        let u = match spawn_from(b, boss, ARMOR, (y, x), wait_at(y, x, "FLY"), Some("part")) { Some(u) => u, None => continue };
        let id = b.units[boss].id;
        let m = &mut b.units[u].mem;
        m.insert("regDir".into(), json!(dir)); m.insert("regPair".into(), json!(i)); m.insert("regBossId".into(), json!(id));
    }
}
fn kill_armors(b: &mut Battle, boss_id: u32) { for u in living_of(b, ARMOR, Some(boss_id)) { b.kill(u, None); } }

pub(super) fn kit_gear(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let scale = rtv(ab, "FirstAtkDouble.damage_scale", 2.0);
    vec![Some(Ability { hit_out: ab_fn(move |c, _bt, _e, a| {
        let d = match &c.info { Some(d) => d.clone(), None => return false };
        if a.getb("used") || !d.borrow().is_attack { return false; }
        a.set("used", true.into());
        d.borrow_mut().mul *= scale;
        false
    }), ..Default::default() })]
}

#[derive(Default)]
struct ArmorSt { flying: bool, stopped: bool, pending: f64, seen: HashMap<u32, f64>, passed: HashMap<u32, bool>, pass_n: f64, slammed: bool, dmg_acc: f64, drift_stacks: f64 }

pub(super) fn kit_armor(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let speed = rtv(ab, "MoveSpeed.move_speed", 5.0);
    let thresh = rtv(ab, "Init.damage_threshold", 500.0);
    let step = rtv(ab, "Init.move_step", 0.05);
    let max_off = rtv(ab, "Init.max_offset_per_second", 0.5);
    let stacks = rtv(ab, "Falldown.max_valid_stack_cnt", 5.0);
    let slam_scale = skb(ab.sk.get("FalldownImpl"), "atk_scale", 1.0);
    let bound_aspd = skb(ab.sk.get("Bound"), "attack_speed", -100.0);
    let st = Rc::new(RefCell::new(ArmorSt::default()));
    let (s1, s2) = (st.clone(), st.clone());
    vec![
        Some(Ability {
            spawn: spawn_fn(|bt, e, _a| { let mut bs = BuffSpec::new("reg:hold"); bs.persist = true; bs.flags = Some(Flags::of(&["untargetable", "noMove"])); bt.add_buff(e, bs); }),
            tick: tick_fn(move |bt, e, _a, dt| {
                if mem_b(bt, e, "regLaunch") && !s1.borrow().flying {
                    s1.borrow_mut().flying = true;
                    bt.remove_buff_key(e, "reg:hold");
                    let mut bs = BuffSpec::new("reg:flyhold"); bs.persist = true; bs.flags = Some(Flags::of(&["noMove"])); bt.add_buff(e, bs);
                }
                if !s1.borrow().flying || s1.borrow().stopped { apply_bound(bt, e, bound_aspd); return; }
                let dir = if mem_f(bt, e, "regDir") == Some(-1.0) { -1.0 } else { 1.0 };
                let mut drift = 0.0;
                {
                    let mut s = s1.borrow_mut();
                    let pend = s.pending;
                    let take = crate::jsmath::min(pend.abs(), max_off * dt);
                    if take > 0.0 { let sg = if pend > 0.0 { 1.0 } else { -1.0 }; s.pending = pend - sg * take; drift = sg * take; }
                }
                bt.units[e].x += dir * speed * dt + drift;
                let ex = bt.units[e].x;
                for u in allies_all(bt) {
                    let s = sign(ex - bt.units[u].x);
                    let id = bt.units[u].id;
                    let mut q = s1.borrow_mut();
                    let prev = match q.seen.get(&id) { None => { q.seen.insert(id, s); continue; } Some(p) => *p };
                    if s != 0.0 && prev != 0.0 && s != prev && !q.passed.get(&id).copied().unwrap_or(false) { q.passed.insert(id, true); q.pass_n += 1.0; }
                    if s != 0.0 { q.seen.insert(id, s); }
                }
                let edge = ex < 0.2 || ex > COLS as f64 - 1.2;
                let slam = { let s = s1.borrow(); !s.slammed && (s.pass_n >= stacks || edge) };
                if slam {
                    { let mut s = s1.borrow_mut(); s.slammed = true; s.stopped = true; }
                    let (x, y) = (bt.units[e].x, bt.units[e].y);
                    for u in area_allies(bt, e, x, y, SLAM_RADIUS) { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk * slam_scale, "phys"); }
                }
                let bid = mem_f(bt, e, "regBossId");
                let boss = bt.enemies.iter().copied().find(|&o| bt.units[o].alive && Some(bt.units[o].id as f64) == bid && (bt.units[o].def_id == MECH || bt.units[o].def_id == MECH_2));
                if let Some(o) = boss { if hypot(bt.units[e].x - bt.units[o].x, bt.units[e].y - bt.units[o].y) < ARMOR_HIT { let id = bt.units[o].id; kill_armors(bt, id); } }
                apply_bound(bt, e, bound_aspd);
            }),
            taken: ab_fn(move |c, bt, e, _a| {
                if !s2.borrow().flying { return false; }
                let amt = if c.amount.is_finite() { c.amount } else { 0.0 };
                if !(amt > 0.0) || !(thresh > 0.0) { return false; }
                let dir = if mem_f(bt, e, "regDir") == Some(-1.0) { -1.0 } else { 1.0 };
                let mut s = s2.borrow_mut();
                s.dmg_acc += amt;
                let room = stacks - s.drift_stacks;
                let mut n = 0.0;
                while n < room && s.dmg_acc + 1e-9 >= thresh { s.dmg_acc -= thresh; s.drift_stacks += 1.0; s.pending -= dir * step; n += 1.0; }
                false
            }),
            ..Default::default()
        }),
        // own 【威光冲击】 (SP 45); the mech's LaunchArmor sets the same flag
        sp_every(sk(ab, "Launch"), fire(|bt, e| { bt.units[e].mem.insert("regLaunch".into(), json!(true)); })),
    ]
}

/// spEvery(sk, fire): every `sp` s while castable (regulation-bosses.js: no cooldown)
fn sp_every(s: Option<Value>, f: AbUnitFn) -> Option<Ability> {
    let s = s?;
    if !(sknum(Some(&s), "sp") > 0.0) { return None; }
    let sp = sknum(Some(&s), "sp");
    Some(Ability { tick: tick_fn(move |bt, e, a, dt| {
        if !can_cast(bt, e, false) { return; }
        let acc = a.getn("spacc") + dt; a.set("spacc", acc.into());
        if acc + 1e-9 < sp { return; }
        a.set("spacc", 0.0.into());
        f(bt, e, a);
    }), ..Default::default() })
}

/// applyBound(b, e, aspd): the lowest-id launched armor of a pair slows the allies between the two
fn apply_bound(b: &mut Battle, e: UId, aspd: f64) {
    let bid = match mem_f(b, e, "regBossId") { Some(x) => x, None => return };
    let launched: Vec<UId> = alive_enemies(b).into_iter().filter(|&u| b.units[u].def_id == ARMOR && mem_f(b, u, "regBossId") == Some(bid) && mem_b(b, u, "regLaunch")).collect();
    if launched.len() < 2 { return; }
    let (mut low, mut min_x, mut max_x) = (launched[0], b.units[launched[0]].x, b.units[launched[0]].x);
    for &u in &launched[1..] { if b.units[u].id < b.units[low].id { low = u; } if b.units[u].x < min_x { min_x = b.units[u].x; } if b.units[u].x > max_x { max_x = b.units[u].x; } }
    if low != e { return; }
    for a in allies_all(b) {
        if b.units[a].x > min_x && b.units[a].x < max_x {
            let mut bs = BuffSpec::new("reg:bound"); bs.duration = Some(0.35); bs.refresh = Some(Refresh::Replace); bs.mods = Some(vec![("aspd".into(), aspd)]); b.add_buff(a, bs);
        }
    }
}

pub(super) fn kit_mech(ab: &EnemyAb) -> Vec<Option<Ability>> {
    let half = ab.t.get("Armor.hp_ratio").and_then(|x| x.as_f64()).filter(|h| *h > 0.0).unwrap_or(0.0);
    let cut = rtv(ab, "Armor.damage_scale", 0.5);
    let gear_key = { let k = rsv(ab, "Summon.enemy_key"); if k.is_empty() { GEAR.to_string() } else { k } };
    let jumps = rtv(ab, "Summon.attack@hit_times", 0.0);
    let chain_scale = rtv(ab, "Summon.attack@chain.atk_scale", 0.8);
    let squad = sk(ab, "SommonSquad");
    // 【洪流攻势】 (PRTS 假想敌：械; acfnc[skill] SummonEnemiesAverageOnTilesToNearestEndPoint _summonCnt 4 = cnt): one
    // highest-block ally on each player's field (batch_max_target 2 fields, max_target 1 each), then one 量变之械 on each of
    // its four sides — up, right, down, left —, a side a walking enemy cannot stand on skipped
    let squad_sides = squad.as_ref().map(|s| crate::jsmath::min(SQUAD_SIDES.len() as f64, crate::jsmath::max(0.0, skb(Some(s), "cnt", 4.0)))).unwrap_or(0.0);
    let squad_fields = squad.as_ref().map(|s| skb(Some(s), "batch_max_target", 2.0)).unwrap_or(0.0);
    let gk = gear_key.clone();
    let squad_key = squad.as_ref().map(|s| s.get("bs").and_then(|x| x.get("enemy_key")).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(|x| x.to_string()).unwrap_or(gear_key.clone()));
    vec![
        Some(Ability {
            // Hidden 械 (enemy_9029_acfnc_2 description): 「出场时召唤冲击之械」. The base form has Armor.hp_ratio and summons
            // only after it falls under that ratio; the hidden record has no hp_ratio.
            spawn: spawn_fn(|bt, e, _a| { if bt.units[e].def_id == MECH_2 { spawn_armor_pair(bt, e); } }),
            tick: tick_fn(move |bt, e, a, _dt| {
                if half == 0.0 || a.getb("armed") || !(bt.units[e].hp_ratio() < half) { return; }
                a.set("armed", true.into());
                spawn_armor_pair(bt, e);
            }),
            hit_in: ab_fn(move |c, bt, e, _a| {
                if !(cut > 0.0) || cut >= 1.0 { return false; }
                let s = match c.source { Some(s) => s, None => return false };
                let side = sign(bt.units[s].x - bt.units[e].x);
                if side == 0.0 { return false; }
                let id = bt.units[e].id;
                for a in living_of(bt, ARMOR, Some(id)) {
                    if sign(bt.units[a].x - bt.units[e].x) == side { if let Some(d) = &c.info { d.borrow_mut().mul *= cut; } return false; }
                }
                false
            }),
            dealt: ab_fn(move |c, bt, e, _a| {
                let t = match c.target { Some(t) => t, None => return false };
                spawn_gear(bt, e, t, &gk);
                if !(jumps > 0.0) { return false; }
                let typ = if c.info.as_ref().map(|d| d.borrow().typ == "arts").unwrap_or(false) { "arts" } else { "phys" };
                let mut from = t;
                let mut seen = vec![bt.units[t].id];
                let mut mul = chain_scale;
                let mut i = 0.0;
                while i < jumps && i < 8.0 {
                    let n = match nearest_ally(bt, e, from, CHAIN_RANGE, &seen) { Some(n) => n, None => break };
                    seen.push(bt.units[n].id);
                    let atk = bt.units[e].s().atk;
                    hurt(bt, e, n, atk * mul, typ);
                    mul *= chain_scale;
                    from = n;
                    i += 1.0;
                }
                false
            }),
            ..Default::default()
        }),
        timed(ab.sk.get("LaunchArmor"), fire(|bt, e| { let id = bt.units[e].id; for a in living_of(bt, ARMOR, Some(id)) { bt.units[a].mem.insert("regLaunch".into(), json!(true)); } }), false),
        sp_every(sk(ab, "SkSummonArmor"), fire(|bt, e| { let id = bt.units[e].id; kill_armors(bt, id); spawn_armor_pair(bt, e); })),
        timed_c(squad.as_ref(), fire(move |bt, e| {
            if !(squad_sides > 0.0) { return; }
            let key = squad_key.clone().unwrap_or_default();
            for ally in squad_targets(bt, squad_fields) {
                let (r0, c0) = (bt.units[ally].tile_r, bt.units[ally].tile_c);
                for &(dr, dc) in SQUAD_SIDES.iter().take(squad_sides as usize) {
                    let (r, c) = (r0 + dr, c0 + dc);
                    if !bt.grid.walkable_ign(r, c, false) { continue; } // 对应地块不可通行时取消该地块的召唤
                    spawn_gear_at(bt, e, c as f64, r as f64, &key);
                }
            }
        }), false, cond(move |bt, _e| !squad_targets(bt, squad_fields).is_empty())),
    ]
}
