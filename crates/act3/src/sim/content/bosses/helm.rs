//! 假想敌：胄 (boss_1 / boss_8), 刺胄之弹, 斩胄之剑 and 破胄之锤.
use super::{
    Tpl, to_goal_m, spawn, branch_spawn, summon_mods, token_hits, sk, skill_ab, nearest_of, aggro_key, aggro_cmp,
};
use crate::sim::content::enemies::{ab_of_opt, attach, Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    ab_fn, all_targets, allies_all, area_allies_in_tiles, can_cast, hit_count, set_hits, skb, sknum, spawn_fn, step_toward, targets_near, tick_fn,
};
use crate::sim::hooks::Owner;
use crate::sim::unit::{BuffSpec, Flags, Kind, Refresh, Side, UId};
use crate::sim::{Battle, Pending};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

const SHELL_KEY: &str = "enemy_9016_acstmr";
/// share of a blade's damage taken that 胄 loses (PART_TRANSFER); 锤's attack scale; the hand of each blade (template branch names)
const BLADE_TRANSFER: f64 = 1.0;
fn blade_atk_scale(key: &str) -> Option<f64> { if key == "enemy_9015_acstmb" { Some(1.5) } else { None } }
fn blade_hand(key: &str) -> Option<&'static str> { match key { "enemy_9014_acstma" => Some("left_hand"), "enemy_9015_acstmb" => Some("right_hand"), _ => None } }

/// branchRoute(tpl, name): the extra route of a template branch's first spawn
fn branch_route(tpl: &Tpl, name: &str) -> Option<Value> {
    let t = tpl.as_ref()?;
    let s = t.get("branches")?.get(name)?.as_array()?.first()?.as_array()?.first()?.clone();
    let i = s.get("routeIndex")?.as_u64()? as usize;
    t.get("extraRoutes")?.get(i).cloned().filter(|r| crate::jsv::truthy(Some(r)))
}
fn ops_only(b: &Battle, l: Vec<UId>) -> Vec<UId> { l.into_iter().filter(|&u| b.units[u].kind == Kind::Op).collect() }

/// stunBlast(b, src, by, r, c, stun, dot, dur, kind): stun + phys DoT on the 3×3 around (r, c), credited to `src`, selected by `by`
fn stun_blast(b: &mut Battle, src: UId, by: UId, r: i32, c: i32, stun: f64, dot: f64, dur: f64, kind: &'static str) {
    for u in area_allies_in_tiles(b, by, r, c, false, 1) {
        if stun > 0.0 { b.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(stun), source: Some(src), ignore_select: true, ..Default::default() }); }
        if dot > 0.0 && dur > 0.0 {
            let mut bs = BuffSpec::new(&format!("boss:{}Dot", kind)); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.interval = 1.0; bs.visible = true;
            bs.on_tick = Some(Rc::new(move |bt: &mut Battle, unit: UId, _bf: &crate::sim::BuffRef, _dt: f64| {
                bt.deal_damage(Some(src), unit, crate::sim::attack::DmgOpts { amount: dot, typ: "phys".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into(), kind.into()], ..Default::default() });
            }));
            b.add_buff(u, bs);
        }
    }
}
/// list.sort((p, q) => sign * (p.s.atk − q.s.atk) || aggroCmp(p, q))[0]
fn by_atk(b: &mut Battle, l: Vec<UId>, desc: bool) -> Option<UId> {
    let mut k: Vec<(UId, f64, (f64, f64))> = l.into_iter().map(|u| { let a = b.units[u].s().atk; (u, a, aggro_key(b, u)) }).collect();
    k.sort_by(|p, q| crate::sim::queries::js_chain(&[if desc { q.1 - p.1 } else { p.1 - q.1 }, aggro_cmp(p.2, q.2)]));
    k.first().map(|x| x.0)
}

/// fireShell(b, boss, target): a 刺胄之弹 from `boss` to the target's tile
fn fire_shell(b: &mut Battle, boss: UId, target: UId) -> Option<UId> {
    let (tr, tc) = (b.units[target].tile_r, b.units[target].tile_c);
    let (bx, by) = (b.units[boss].x, b.units[boss].y);
    let route = json!({ "motion": "FLY", "start": [by, bx], "end": [tr, tc], "steps": [{ "t": "wait", "s": 99999 }] });
    let p = Pending { time: 0.0, enemy_key: SHELL_KEY.to_string(), route_index: 0, route, mods: summon_mods(b, None, SHELL_KEY), source_player_id: None, bounty: Value::Null,
        tag: Some("part".into()), owner_player_id: b.units[boss].owner_id.clone(), pos: Some((by, bx)), seq: 0, count_in_total: Some(false), counted: false, in_total: false, precounted: false };
    let sh = b.spawn_enemy(SHELL_KEY, &p, false)?;
    if let Some(ab) = ab_of_opt(b, sh) { ab.borrow_mut().mem.insert("shell".into(), json!({ "tr": tr, "tc": tc, "boss": boss })); }
    Some(sh)
}

pub(super) fn kit_helm(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>, tpl: &Tpl) -> Vec<Ability> {
    let a0 = ab.borrow();
    let (s1, s2) = (sk(&a0, "1"), sk(&a0, "2"));
    let (low_ratio, low_scale) = (a0.t(&["1.hp_ratio"]).unwrap_or(0.0), a0.t(&["1.damage_scale"]).unwrap_or(1.0));
    let range = move |bt: &Battle| { let r = bt.units[e].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 8.0 } };
    let shell_targets = move |bt: &mut Battle| { let r = range(bt); let l = targets_near(bt, e, r); ops_only(bt, l) };
    let mut out = vec![Ability {
        spawn: spawn_fn(|bt, e2, _a| { if let Some(x) = ab_of_opt(bt, e2) { x.borrow_mut().atk_type = Some("arts".into()); } }),
        before: ab_fn(move |c, bt, e2, _a| { let r = range(bt); let l = targets_near(bt, e2, r); if let Some(i) = bt.rng.pick_idx(l.len()) { c.targets = vec![l[i]]; } false }),
        iv: 0.25,
        tick: tick_fn(move |bt, e2, a, _dt| {
            if a.getb("low") || !(bt.units[e2].hp_ratio() < low_ratio) { return; }
            a.set("low", true.into());
            let mut bs = BuffSpec::new("boss:helmGuard"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("physTakenMul".into(), low_scale), ("artsTakenMul".into(), low_scale)]); bt.add_buff(e2, bs);
        }),
        ..Default::default()
    }];
    if let Some(s) = s1 {
        out.push(skill_ab(b, e, &s, Some("1"), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【灭顶之灾】
            let l = shell_targets(bt);
            if let Some(t) = by_atk(bt, l, true) { fire_shell(bt, e2, t); }
        }), Some(Rc::new(move |bt: &mut Battle, _e: UId, _a: &Rc<Ability>| !shell_targets(bt).is_empty()))));
    }
    if let Some(s) = s2 {
        let tpl = tpl.clone();
        let s0 = s.clone();
        out.push(skill_ab(b, e, &s0, None, Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【死亡集群】
            let hm = skb(Some(&s), "summon.hp_ratio", 0.0);
            let hp_mul = if hm > 0.0 { Some(hm) } else { None };
            let bs = s.get("bs");
            let key = bs.and_then(|x| x.get("enemy_key")).and_then(|x| x.as_str()).unwrap_or("enemy_1005_yokai").to_string();
            let branch = bs.and_then(|x| x.get("branch_id")).and_then(|x| x.as_str()).unwrap_or("boss_summon_enemy").to_string();
            let mods = summon_mods(bt, hp_mul, &key);
            let (x, y) = (bt.units[e2].x, bt.units[e2].y);
            let m2 = mods.clone();
            let fb = move |b3: &mut Battle| -> Vec<UId> { let r = to_goal_m(b3, x, y, "FLY"); let m = summon_mods(b3, hp_mul, &key); let _ = &m2; spawn(b3, &key, r, Some((y, x)), None, None, m).into_iter().collect() };
            let drones = branch_spawn(bt, &tpl, &branch, 0, &mods, Some((x, y)), Some(&fb));
            let ratio = skb(Some(&s), "hp_ratio", 0.0);
            let def_id = bt.units[e2].def_id.clone();
            for d in drones {
                let di = def_id.clone();
                attach(bt, d, vec![Ability { death: ab_fn(move |c, b3, _d, _a| {
                    if c.reason.as_deref() != Some("killed") || !(ratio > 0.0) { return false; }
                    let boss = if b3.units[e2].alive { Some(e2) } else { b3.enemies.iter().copied().find(|&o| b3.units[o].alive && b3.units[o].is_boss && b3.units[o].def_id == di) };
                    let by = c.killer.filter(|&k| b3.units[k].side == Side::Ally);
                    if let Some(bo) = boss { let base = b3.units[bo].s().max_hp; b3.deal_hp_lose_from(bo, base * ratio, by, vec![], false, true, None); }
                    false
                }), ..Default::default() }]);
            }
        }), None));
    }
    out
}

/// SH_REAL_FIXES=shellzone: one tick of 刺胄之弹's blast zone (PRTS 爆炸模式: "the blast leaves a zone over itself and the 8 tiles
/// around for killed.duration s that every second deals killed.value no-source physical damage to the operators in it, each hit
/// followed by a killed.stun stun"; acstmr talent killed.stun 2.1 / duration 10 / value 400): the units in the 3×3 now — selected
/// as stunBlast does (area_allies_in_tiles of the shell, a flying unit, so an airborne 起飞 one is in) — take `dot` physical
/// (无法闪避, ignoreSelect, credited to 胄 as the DoT was) and then a `stun` s stun
fn shell_zone_tick(b: &mut Battle, src: UId, by: UId, r: i32, c: i32, dot: f64, stun: f64, i: u64) {
    let l = area_allies_in_tiles(b, by, r, c, false, 1);
    if crate::realfix::trace_on() { crate::realfix::trace(b, json!({ "k": "shellTick", "i": i, "n": l.len() })); }
    for u in l {
        if !b.units[u].alive { continue; }
        if dot > 0.0 { b.deal_damage(Some(src), u, crate::sim::attack::DmgOpts { amount: dot, typ: "phys".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into(), "helmShell".into()], ..Default::default() }); }
        if stun > 0.0 && b.units[u].alive { b.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(stun), source: Some(src), ignore_select: true, ..Default::default() }); }
    }
}
/// SH_REAL_FIXES=shellzone: the zone's ticks — at the blast and every second after while less than `dur` s have passed (duration
/// 10: ticks at 0, 1, …, 9 s, ten hits of `dot` as the old 10 s DoT; the last stun ends at 9 + killed.stun s)
fn shell_zone(b: &mut Battle, src: UId, by: UId, r: i32, c: i32, dur: f64, dot: f64, stun: f64) {
    if !(dur > 0.0) { return; }
    shell_zone_tick(b, src, by, r, c, dot, stun, 0);
    let more = ((dur - 1e-9).ceil() as i64 - 1).max(0) as u64;
    if more == 0 { return; }
    b.every(1.0, Rc::new(move |bt: &mut Battle, st: &crate::sim::hooks::SchedRef| {
        let i = st.borrow().count;
        shell_zone_tick(bt, src, by, r, c, dot, stun, i);
        if i >= more { st.borrow_mut().cancelled = true; }
    }), Owner::None, false);
}

pub(super) fn kit_shell(ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let a0 = ab.borrow();
    let (stun, dot) = (a0.t(&["killed.duration"]).unwrap_or(0.0), a0.t(&["killed.value"]).unwrap_or(0.0));
    let tick_stun = a0.t(&["killed.stun"]).unwrap_or(0.0);
    vec![Ability {
        spawn: spawn_fn(|bt, e2, _a| {
            let h = token_hits(bt, e2); set_hits(bt, e2, h); hit_count(bt, e2, true, false);
            if crate::realfix::trace_on() { let hits = bt.units[e2].base.max_hp; crate::realfix::trace(bt, json!({ "k": "shellHits", "fix": crate::realfix::on(crate::realfix::SUMMONEXCL), "hits": hits, "mods": bt.units[e2].mods.get("hpMul").cloned() })); }
            let mut bs = BuffSpec::new("boss:shellGuard"); bs.persist = true; bs.flags = Some(Flags::of(&["noDisplace"])); bt.add_buff(e2, bs);
        }),
        tick: tick_fn(move |bt, e2, a, dt| {
            let s = match ab_of_opt(bt, e2).and_then(|x| x.borrow().mem.get("shell").cloned()) { Some(s) => s, None => return };
            if a.getb("done") { return; }
            let (tr, tc) = (s["tr"].as_f64().unwrap(), s["tc"].as_f64().unwrap());
            let sp = bt.units[e2].s().move_speed * crate::sim::MOVE_SCALE * dt;
            if !step_toward(bt, e2, tc, tr, sp) { return; }
            a.set("done", true.into());
            let boss = s["boss"].as_u64().map(|x| x as UId).filter(|&o| bt.units[o].alive).unwrap_or(e2);
            if crate::realfix::on(crate::realfix::SHELLZONE) {
                shell_zone(bt, boss, e2, tr as i32, tc as i32, stun, dot, tick_stun);
            } else {
                if crate::realfix::trace_on() { let n = area_allies_in_tiles(bt, e2, tr as i32, tc as i32, false, 1).len(); crate::realfix::trace(bt, json!({ "k": "shellBlast", "fix": false, "n": n })); }
                stun_blast(bt, boss, e2, tr as i32, tc as i32, stun, dot, stun, "helmShell");
            }
            bt.kill(e2, None);
        }),
        ..Default::default()
    }]
}

struct BladeP { state: &'static str, home: (f64, f64), hits: f64, target: (f64, f64) }

pub(super) fn kit_blade(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>, tpl: &Tpl) -> Vec<Ability> {
    let a0 = ab.borrow();
    let s = sk(&a0, "1");
    let bbn = { let s = s.clone(); move |k: &str| s.as_ref().and_then(|x| x.get("bb")).and_then(|x| x.get(k)).and_then(|x| x.as_f64()) };
    let hand = blade_hand(&b.units[e].def_id);
    let p = Rc::new(RefCell::new(BladeP { state: "hover", home: (b.units[e].x, b.units[e].y), hits: 0.0, target: (0.0, 0.0) }));
    let leader = move |bt: &Battle| nearest_of(bt, e, |bt, o| bt.units[o].is_boss && bt.units[o].def_id.contains("enemy_9013_acstmk"));
    let hover = |bt: &mut Battle, e2: UId, on: bool| {
        if on { let mut bs = BuffSpec::new("boss:hover"); bs.persist = true; bs.visible = true; bs.flags = Some(Flags::of(&["invulnerable", "untargetable"])); bt.add_buff(e2, bs); }
        else { bt.remove_buff_key(e2, "boss:hover"); }
    };
    let replace: Rc<dyn Fn(&mut Battle, UId)> = { let p = p.clone(); let tpl = tpl.clone(); Rc::new(move |bt: &mut Battle, e2: UId| {
        p.borrow_mut().state = "gone";
        bt.units[e2].motion = "FLY".into();
        let origin = hand.and_then(|h| branch_route(&tpl, &format!("{}_origin", h)));
        let home = p.borrow().home;
        let (route, pos) = match origin { Some(r) => (r, None), None => (json!({ "motion": "FLY", "start": [home.1, home.0], "end": [home.1, home.0], "steps": [{ "t": "wait", "s": 99999 }] }), Some((home.1, home.0))) };
        let un = &bt.units[e2];
        let pd = Pending { time: 0.0, enemy_key: un.def_id.clone(), route_index: 0, route, mods: un.mods.clone(), source_player_id: None, bounty: Value::Null,
            tag: un.tag.clone(), owner_player_id: un.owner_id.clone(), pos, seq: 0, count_in_total: Some(false), counted: false, in_total: false, precounted: false };
        let key = un.def_id.clone();
        if let Some(n) = bt.spawn_enemy(&key, &pd, false) { let mh = bt.units[n].s().max_hp; bt.units[n].hp = crate::jsmath::min(mh, bt.units[e2].hp); }
        bt.kill(e2, None);
    }) };
    let shot_down: Rc<dyn Fn(&mut Battle, UId)> = { let p = p.clone(); let replace = replace.clone(); let bbn = bbn.clone(); Rc::new(move |bt: &mut Battle, e2: UId| {
        p.borrow_mut().state = "down";
        bt.units[e2].motion = "WALK".into();
        let stun = bbn("stun").unwrap_or(0.0);
        bt.apply_status(e2, "stun", crate::sim::status::StatusOpts { duration: Some(stun), source: None, force: true, ..Default::default() });
        let mut bs = BuffSpec::new("boss:downed"); bs.duration = Some(crate::jsmath::min(bbn("special_stun_duration").unwrap_or(stun), stun)); bs.visible = true;
        bs.mods = Some(vec![("dmgTakenMul".into(), bbn("damage_scale").unwrap_or(1.0))]);
        let (p2, r2) = (p.clone(), replace.clone());
        bs.on_expire = Some(Rc::new(move |b3: &mut Battle, _u: UId, _bf: &crate::sim::BuffRef, _dt: f64| { if b3.units[e2].alive && p2.borrow().state == "down" { r2(b3, e2); } }));
        bt.add_buff(e2, bs);
    }) };
    let (p1, p2) = (p.clone(), p.clone());
    let (bb1, bb2) = (bbn.clone(), bbn.clone());
    let rep2 = replace.clone();
    let mut out = vec![Ability {
        spawn: spawn_fn(move |bt, e2, _a| {
            hover(bt, e2, true);
            let mut bs = BuffSpec::new("boss:anchor"); bs.persist = true; bs.flags = Some(Flags::of(&["noMove", "selfBound", "unblockable", "noDisplace"])); bt.add_buff(e2, bs);
            if let Some(sc) = blade_atk_scale(&bt.units[e2].def_id) { bt.units[e2].eprofile.atk_scale = sc; }
            bt.units[e2].mem.insert("_canTarget".into(), json!("noFly"));
        }),
        before: ab_fn(|c, bt, e2, _a| {
            let r = { let r = bt.units[e2].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 1.6 } };
            let l: Vec<UId> = targets_near(bt, e2, r).into_iter().filter(|&u| !bt.units[u].is_flying()).collect();
            if !l.is_empty() { c.targets = l; }
            false
        }),
        taken: ab_fn(move |c, bt, e2, _a| {
            if c.amount > 0.0 {
                if let Some(l) = leader(bt) {
                    let src = c.source.or(c.credit).filter(|&u| bt.units[u].side == Side::Ally);
                    let from = c.info.as_ref().map(|d| d.borrow().clone());
                    bt.deal_hp_lose_from(l, c.amount * BLADE_TRANSFER, src, vec![], true, false, from.as_ref());
                }
            }
            if p1.borrow().state == "dive" && bt.units[e2].alive {
                let h = { let mut q = p1.borrow_mut(); q.hits += 1.0; q.hits };
                if h >= bb1("max_hit_cnt").unwrap_or(f64::INFINITY) { shot_down(bt, e2); }
            }
            false
        }),
        tick: tick_fn(move |bt, e2, _a, dt| {
            if p2.borrow().state != "dive" || !can_cast(bt, e2, false) { return; }
            let t = p2.borrow().target;
            let sp = bt.units[e2].s().move_speed * crate::sim::MOVE_SCALE * dt;
            if !step_toward(bt, e2, t.1, t.0, sp) { return; }
            let src = leader(bt).unwrap_or(e2);
            stun_blast(bt, src, e2, t.0 as i32, t.1 as i32, bb2("stun").unwrap_or(0.0), bb2("dot_damage").unwrap_or(0.0), bb2("dot_duration").unwrap_or(0.0), "bladeDive");
            rep2(bt, e2);
        }),
        ..Default::default()
    }];
    if let Some(sv) = s {
        let (pc, pf) = (p.clone(), p.clone());
        let tpl = tpl.clone();
        out.push(Ability { cd: Some(sknum(Some(&sv), "cd")), icd: sknum(Some(&sv), "icd"), pr: sknum(Some(&sv), "pr"),
            cond: Some(Rc::new(move |bt: &mut Battle, _e2: UId, _a: &Rc<Ability>| { if pc.borrow().state != "hover" { return false; } let l = all_targets(bt, e); !ops_only(bt, l).is_empty() })),
            fire: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【掷剑】/【掷锤】
                let l = ops_only(bt, allies_all(bt));
                let t = match by_atk(bt, l, false) { Some(t) => t, None => return };
                { let mut q = pf.borrow_mut(); q.state = "dive"; q.hits = 0.0; q.target = (bt.units[t].tile_r as f64, bt.units[t].tile_c as f64); }
                hover(bt, e2, false);
                let mut bs = BuffSpec::new("boss:sortie"); bs.persist = true; bs.flags = Some(Flags::of(&["disarm"])); bt.add_buff(e2, bs);
                if let Some(bl) = hand.and_then(|h| branch_route(&tpl, &format!("{}_blink", h))) {
                    if let Some(st) = bl.get("start").and_then(|x| x.as_array()) { bt.units[e2].x = st[1].as_f64().unwrap_or(f64::NAN); bt.units[e2].y = st[0].as_f64().unwrap_or(f64::NAN); }
                }
            })), ..Default::default() });
    }
    out
}
