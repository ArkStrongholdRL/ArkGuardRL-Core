//! server/sim/content/enemies/helpers.js
use super::{AbFn, AbTickFn, AbUnitFn, Ability, EnemyAb};
use crate::sim::content::{ids, kits};
use crate::sim::hooks::Ctx;
use crate::sim::unit::*;
use crate::sim::{Battle, Pending};
use serde_json::{Value, json};
use std::rc::Rc;

pub(crate) fn spawn_fn(f: impl Fn(&mut Battle, UId, &Rc<Ability>) + 'static) -> Option<AbUnitFn> { Some(Rc::new(f)) }
pub(crate) fn ab_fn(f: impl Fn(&mut Ctx, &mut Battle, UId, &Rc<Ability>) -> bool + 'static) -> Option<AbFn> { Some(Rc::new(f)) }
pub(crate) fn tick_fn(f: impl Fn(&mut Battle, UId, &Rc<Ability>, f64) + 'static) -> Option<AbTickFn> { Some(Rc::new(f)) }
/// remainingRoute(e): the rest of an enemy's route from where it stands
pub fn remaining_route(b: &Battle, e: UId) -> Value {
    let u = &b.units[e];
    let here = json!([u.y, u.x]);
    let motion = if u.motion == "FLY" { "FLY" } else { "WALK" };
    let r = &u.route;
    if r.legs.is_empty() { return json!({ "motion": motion, "start": here, "end": here, "checkpoints": [] }); }
    let mut steps = vec![];
    let mut end: Option<Value> = None;
    for i in r.leg_idx..r.legs.len() {
        let l = &r.legs[i];
        if l.fin { end = Some(json!([l.r, l.c])); break; }
        match l.t {
            "move" => steps.push(json!({ "t": "move", "p": [l.r, l.c] })),
            "wait" => steps.push(json!({ "t": "wait", "s": if i == r.leg_idx && r.wait_left.is_some() { r.wait_left.unwrap() } else { l.time } })),
            "disappear" => steps.push(json!({ "t": "disappear" })),
            "appear" => steps.push(json!({ "t": "appear", "p": [l.r, l.c] })),
            _ => {}
        }
    }
    let end = end.unwrap_or_else(|| { let last = r.legs.last().unwrap(); if last.t == "move" || last.t == "appear" { json!([last.r, last.c]) } else { json!([crate::jsmath::round(u.y), crate::jsmath::round(u.x)]) } });
    let mut route = json!({ "motion": motion, "start": here, "end": end, "checkpoints": [] });
    if !steps.is_empty() { route["steps"] = Value::Array(steps); }
    route
}

/// modsWithoutBounty(mods)
fn mods_without_bounty(m: &Value) -> Value {
    match m { Value::Object(o) if o.contains_key("bountyId") || o.contains_key("bountyCoins") => { let mut c = o.clone(); c.remove("bountyId"); c.remove("bountyCoins"); Value::Object(c) } o => o.clone() }
}

/// spawnChildren opts { route, pos, countInTotal, mods }
/// Walking children use their own record for leaks and kills (upstream ad759774, 94a24b42).
/// Stationary 血珀 explicitly sets count_in_total to false.
#[derive(Default, Clone)]
pub struct ChildOpts { pub route: Option<Value>, pub pos: Option<(f64, f64)>, pub count_in_total: Option<bool>, pub mods: Option<Value> }
/// spawnChildren(b, parent, key, n, opts): n enemies at the parent's position that continue its route
pub fn spawn_children(b: &mut Battle, parent: UId, key: &str, n: f64, o: ChildOpts) -> Vec<UId> {
    let route = o.route.clone().unwrap_or_else(|| remaining_route(b, parent));
    let cnt = crate::jsmath::max(0.0, crate::jsmath::min(20.0, n.floor())) as usize;
    let inherited = o.mods.as_ref().filter(|m| !m.is_null()).is_none();
    let mut mods = mods_without_bounty(o.mods.as_ref().filter(|m| !m.is_null()).unwrap_or(&b.units[parent].mods));
    if inherited && crate::realfix::on(crate::realfix::CHILDEXCL) { child_own_mods(b, key, &mut mods); }
    let mut out = vec![];
    for i in 0..cnt {
        let off = if cnt > 1 { (i as f64 - (cnt as f64 - 1.0) / 2.0) * 0.2 } else { 0.0 };
        let (py, px) = (b.units[parent].y, b.units[parent].x);
        let pos = o.pos.unwrap_or((py, px + off));
        let p = Pending { time: 0.0, enemy_key: key.to_string(), route_index: 0, route: route.clone(), mods: mods.clone(), source_player_id: b.units[parent].source_player_id.clone(),
            bounty: Value::Null, tag: None, owner_player_id: b.units[parent].owner_id.clone(), pos: Some(pos), seq: 0, count_in_total: o.count_in_total, counted: false, in_total: false, precounted: false };
        if let Some(c) = b.spawn_enemy(key, &p, false) { out.push(c); }
    }
    out
}

/// SH_REAL_FIXES=childexcl: a child's HP / ATK multipliers from the round's real effects minus those whose enemy_exclude names
/// the child's key (using the battle's effect data), in place of the parent's. supplyHpMul goes (the real product already
/// holds 补给线 when it applies), and so does the remake's roundEnemyExcludeEffect, whose other effect — no round speed / attack
/// speed for an excluded key — is kept by hand. Nothing changes without SH_ENEMY_BUFFS.
fn child_own_mods(b: &Battle, key: &str, mods: &mut Value) {
    let list = match crate::sim::enemy_schedule::real_effect_list(b.round) { Some(l) => l, None => return };
    let Some(effs) = b.data.raw.get("game").and_then(|g| g.get("effects")) else { return };
    let (hp, atk) = crate::sim::enemy_stats::product(effs, list, key);
    if !mods.is_object() { *mods = json!({}); }
    let m = mods.as_object_mut().unwrap();
    let round_excluded = m.get("roundEnemyExcludeEffect").and_then(|x| x.as_str())
        .and_then(|id| effs.get(id)).and_then(|r| r.get("buffs")).and_then(|x| x.get(0)).map(|bf| crate::sim::enemy_stats::excludes(bf, key)).unwrap_or(false);
    m.remove("roundEnemyExcludeEffect"); m.remove("supplyHpMul");
    if round_excluded { m.remove("speedMul"); m.remove("aspdAdd"); }
    m.insert("hpMul".into(), json!(hp)); m.insert("atkMul".into(), json!(atk));
    if let Some(mo) = crate::sim::enemy_stats::real_motion(effs, b.mode_id.as_deref().unwrap_or(""), b.round, key) { crate::sim::enemy_stats::set_motion(m, mo); }
}

/// setHits(e, n): a 频次 unit's hits (maxHp := hits, full)
pub fn set_hits(b: &mut Battle, e: UId, n: f64) {
    let h = crate::jsmath::max(1.0, crate::jsmath::round(n));
    b.units[e].base.max_hp = h;
    b.units[e].mark_dirty();
    let _ = b.units[e].s();
    b.units[e].hp = h;
}

/// hitCount(b, e, on, artsOnly)
pub fn hit_count(b: &mut Battle, e: UId, on: bool, arts_only: bool) {
    if !on { b.remove_buff_key(e, "ab:hitCount"); return; }
    let mut bs = BuffSpec::new("ab:hitCount"); bs.persist = true; bs.flags = Some(Flags::of(&[if arts_only { "hitCountArts" } else { "hitCount" }]));
    b.add_buff(e, bs);
}

/// grantHitShield(battle, enemy, count): blocks `count` phys / arts hits
pub fn grant_hit_shield(b: &mut Battle, e: UId, count: f64) {
    if !count.is_finite() || !(count > 0.0) { return; }
    if let Some(h) = b.units[e].find_buff("ab:hitShield") { { let mut x = h.borrow_mut(); x.shield_hits = crate::jsmath::max(x.shield_hits, count); } b.units[e].mark_dirty(); return; }
    let mut bs = BuffSpec::new("ab:hitShield"); bs.shield_hits = count; bs.shield_type = Some(json!(["phys", "arts"]));
    b.add_buff(e, bs);
}

/// onTerrain(b, u, terrain)
pub(super) fn on_terrain(b: &Battle, u: UId, t: &str) -> bool {
    let (r, c) = (crate::jsmath::round(b.units[u].y) as i32, crate::jsmath::round(b.units[u].x) as i32);
    b.grid.tile(r, c).terrain.as_deref() == Some(t)
}

/// helpers.js hurt(b, src, tgt, amount, type): an enemy ability's damage (no dodge, skill)
pub fn hurt(b: &mut Battle, src: UId, t: UId, amount: f64, typ: &str) -> f64 {
    if !b.units[t].alive || !(amount > 0.0) { return 0.0; }
    b.deal_damage(Some(src), t, crate::sim::attack::DmgOpts { amount, typ: typ.into(), can_dodge: Some(false), is_skill: true, tags: vec!["enemyAbility".into()], ..Default::default() })
}

/// targeting.js auraSelectable / areaSelectable
pub(super) fn aura_selectable(b: &mut Battle, a: UId) -> bool {
    { let u = &b.units[a]; if !u.alive || !u.deployed || u.hidden || u.kind == Kind::Device { return false; } }
    let f = b.units[a].s().flags; !(f.has("untargetable") || f.has("sleep") || f.has("stealth"))
}

pub fn area_allies(b: &mut Battle, src: UId, x: f64, y: f64, r: f64) -> Vec<UId> {
    let list = b.allies_in_radius(x, y, r, None, false);
    filter_area_allies(b, src, list)
}

pub(in crate::sim::content) fn filter_area_allies(b: &mut Battle, src: UId, list: Vec<UId>) -> Vec<UId> {
    list.into_iter().filter(|&a| aura_selectable(b, a) && !(b.units[a].s().flags.has("liftoff") && b.evades_ground(Some(src), a))).collect()
}

/// auraBuff(b, u, key, iv, mods)
pub(super) fn aura_buff(b: &mut Battle, u: UId, key: &str, iv: f64, mods: Mods) {
    let mut bs = BuffSpec::new(key); bs.duration = Some(iv + 0.1); bs.refresh = Some(Refresh::Replace); bs.mods = Some(mods); b.add_buff(u, bs);
}

pub(crate) fn unbalanced_now(b: &Battle, e: UId) -> bool { b.time < b.units[e].unbalance_until - 1e-9 }
/// steps.js stepOf(key, value, fallback) for an official interval (no sub-tick table entry needed)
pub(super) fn step_of(v: Option<f64>, fallback: f64) -> f64 {
    match v { None => fallback, Some(n) if !(n > 0.0) => n, Some(n) => { if n < (1.0 / 30.0) / 10.0 { todo!("stepOf below a tenth of a tick"); } n } }
}

/// targeting.js aggroCmp(a, b): higher taunt first, then the later deployment (aggroSeq || deploySeq)
fn aggro_cmp(b: &mut Battle, x: UId, y: UId) -> f64 {
    let (tx, ty) = (b.units[x].s().taunt, b.units[y].s().taunt);
    let (tx, ty) = (if tx.is_nan() { 0.0 } else { tx }, if ty.is_nan() { 0.0 } else { ty });
    if tx != ty { return ty - tx; }
    let sq = |b: &Battle, u: UId| if b.units[u].aggro_seq != 0 { b.units[u].aggro_seq as f64 } else { b.units[u].deploy_seq as f64 };
    sq(b, y) - sq(b, x)
}

/// allTargets sorted by a key then aggroCmp (stable, as Array.prototype.sort with a consistent comparator)
pub(super) fn sort_by_then_aggro(b: &mut Battle, mut l: Vec<UId>, key: impl Fn(&mut Battle, UId, UId) -> f64) -> Vec<UId> {
    // insertion sort keeps it stable and lets the comparator borrow the battle mutably
    for i in 1..l.len() { let mut j = i; while j > 0 { let (p, q) = (l[j - 1], l[j]); let c = { let k = key(b, p, q); if k != 0.0 { k } else { aggro_cmp(b, p, q) } }; if c > 0.0 { l.swap(j - 1, j); j -= 1; } else { break; } } }
    l
}

/// hurt(b, src, tgt, amount, type, { ignoreSelect, tags })
pub fn hurt_with(b: &mut Battle, src: UId, t: UId, amount: f64, typ: &str, ignore_select: bool, tags: &[&str]) -> f64 {
    if !b.units[t].alive || !(amount > 0.0) { return 0.0; }
    let mut tg = vec!["enemyAbility".to_string()]; tg.extend(tags.iter().map(|x| x.to_string()));
    b.deal_damage(Some(src), t, crate::sim::attack::DmgOpts { amount, typ: typ.into(), can_dodge: Some(false), is_skill: true, ignore_select, tags: tg, ..Default::default() })
}

/// helpers.js elem(b, src, tgt, el, amount): element gauge damage
pub fn elem(b: &mut Battle, src: UId, t: UId, el: &str, amount: f64) -> f64 {
    if !b.units[t].alive || !(amount > 0.0) { return 0.0; }
    b.deal_damage(Some(src), t, crate::sim::attack::DmgOpts { amount, typ: "element".into(), element: Some(el.into()), tags: vec!["enemyAbility".into()], ..Default::default() })
}

/// helpers.js nthOf(s): sp + 1, else NTH_ATTACK (3)
pub(crate) fn nth_of(s: Option<&Value>) -> f64 { match s.map(|x| kits::num(x.get("sp"), 0.0)) { Some(sp) if sp > 0.0 => sp + 1.0, _ => 3.0 } }
/// helpers.js expose(b, u, dur, scale)
pub fn expose(b: &mut Battle, u: UId, dur: f64, scale: f64) {
    if !b.units[u].alive || !(dur > 0.0) { return; }
    let mut bs = BuffSpec::new("ab:exposed"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Extend); bs.mods = Some(vec![("dmgTakenMul".into(), scale)]); bs.visible = true;
    b.add_buff(u, bs);
}

/// helpers.js zone(b, { x, y, r, life, iv, tick, pick }): every iv s, tick on the allies in the area until life runs out
pub fn zone(b: &mut Battle, x: f64, y: f64, r: f64, life: f64, iv: f64, tick: Rc<dyn Fn(&mut Battle, Vec<UId>)>, pick: Option<Rc<dyn Fn(&mut Battle, f64, f64, f64) -> Vec<UId>>>) {
    let left = Rc::new(std::cell::Cell::new(life));
    b.every(iv, Rc::new(move |bt: &mut Battle, h: &crate::sim::hooks::SchedRef| {
        let units = match &pick { Some(p) => p(bt, x, y, r), None => bt.allies_in_radius(x, y, r, None, false) };
        tick(bt, units);
        left.set(left.get() - iv);
        if left.get() <= 1e-6 { h.borrow_mut().cancelled = true; }
    }), crate::sim::hooks::Owner::None, false);
}

/// helpers.js canCast(e, sil, b): alive, on the field, not stunned, not silenced (sil), not 失衡
pub fn can_cast(b: &mut Battle, e: UId, sil: bool) -> bool {
    if !b.units[e].alive || b.units[e].hidden { return false; }
    let f = b.units[e].s().flags;
    !f.has("stun") && !(sil && f.has("silence")) && !unbalanced_now(b, e)
}

pub(crate) fn rtv(ab: &EnemyAb, k: &str, d: f64) -> f64 { kits::num(ab.t.get(k), d) }
pub(crate) fn rsv(ab: &EnemyAb, k: &str) -> String { ab.t_s.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string() }
pub(crate) fn skb(s: Option<&Value>, k: &str, d: f64) -> f64 { kits::num(s.and_then(|x| x.get("bb")).and_then(|b| b.get(k)), d) }
pub(crate) fn sknum(s: Option<&Value>, k: &str) -> f64 { kits::num(s.and_then(|x| x.get(k)), 0.0) }
/// helpers.js attackSkillOf(key, prefabKey, own): the attack-turn fields of an attack-class skill (ENEMY_ATTACK_SKILL_CLIP, ids.rs)
pub(super) fn with_turn(b: &Battle, mut a: Ability, key: &str, pk: &str, own: bool) -> Ability {
    if let Some(clip) = ids::attack_skill_clip(b, key, pk) { a.atk = true; a.clip = clip; a.own = own; }
    a
}

/// battle.allies(): deployed allies (no devices)
pub(crate) fn allies_all(b: &Battle) -> Vec<UId> { b.ally_units.iter().copied().filter(|&a| b.units[a].alive && b.units[a].deployed && b.units[a].kind != Kind::Device).collect() }
/// helpers.js stayRoute(e, secs)
pub(super) fn stay_route(b: &Battle, e: UId) -> Value {
    let p = json!([crate::jsmath::round(b.units[e].y), crate::jsmath::round(b.units[e].x)]);
    json!({ "motion": if b.units[e].motion == "FLY" { "FLY" } else { "WALK" }, "start": p, "end": p, "steps": [{ "t": "wait", "s": 99999 }] })
}

/// regulation.js nearestAlly(b, src, from, range, seen)
pub(crate) fn nearest_ally(b: &mut Battle, src: UId, from: UId, range: f64, seen: &[u32]) -> Option<UId> {
    let (fx, fy) = (b.units[from].x, b.units[from].y);
    let mut best: Option<UId> = None; let mut bd = range;
    for u in area_allies(b, src, fx, fy, range) {
        if seen.contains(&b.units[u].id) { continue; }
        let d = crate::detmath::hypot(b.units[u].x - fx, b.units[u].y - fy);
        if d > range + 1e-9 { continue; }
        if best.is_none() || d < bd - 1e-9 || ((d - bd).abs() <= 1e-9 && b.units[u].id < b.units[best.unwrap()].id) { best = Some(u); bd = d; }
    }
    best
}

/// helpers.js watchDeaths(b, e)
pub(crate) fn watch_deaths(b: &mut Battle, e: UId) {
    let v = b.mem.entry("enemies:deathWatch".to_string()).or_insert(json!([]));
    if let Some(a) = v.as_array_mut() { if !a.iter().any(|x| x.as_u64() == Some(e as u64)) { a.push(json!(e)); } }
}

/// helpers.js BOOM_RADIUS (deathBoom's default radius)
pub(super) const BOOM_RADIUS: f64 = 1.25;
/// helpers.js hurt(b, src, tgt, amount, type, { isSkill, tags }): an enemy ability's damage (no dodge)
pub(super) fn hurt_tagged(b: &mut Battle, src: UId, t: UId, amount: f64, typ: &str, is_skill: bool, tags: &[&str]) -> f64 {
    if !b.units[t].alive || !(amount > 0.0) { return 0.0; }
    let mut tg = vec!["enemyAbility".to_string()]; tg.extend(tags.iter().map(|x| x.to_string()));
    b.deal_damage(Some(src), t, crate::sim::attack::DmgOpts { amount, typ: typ.into(), can_dodge: Some(false), is_skill, tags: tg, ..Default::default() })
}

/// helpers.js directShotPick(e, u) (upstream 133201de round 109, DESIGN §37.508; PRTS 特殊机制 §直击 「此技能
/// 仅自身未被阻挡，且所在行列（基于射线，碰撞判定）存在…我方单位时可触发；此技能发射的弹道碰撞半径0.3（无视迷彩）」, the shots' client selectors
/// `_forceIgnoreCamouflage` 1): what a ranged pick of `e` may take (canTargetAlly), a 迷彩 ally included — a 隐匿 one still not
pub(super) fn direct_shot_pick(b: &mut Battle, e: UId, u: UId) -> bool {
    b.can_target_ally(e, u, false) && !(b.units[u].s().flags.has("stealth") && (b.units[e].blocked_by != Some(u) || b.units[e].eprofile.block_free))
}

pub(super) fn js_sign(x: f64) -> f64 { if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 } }
/// helpers.js allTargets(b, e): the allies it could target at range
pub(crate) fn all_targets(b: &mut Battle, e: UId) -> Vec<UId> { let l = allies_all(b); l.into_iter().filter(|&a| b.can_target_ally(e, a, true)).collect() }
/// helpers.js stepToward(u, tx, ty, dist)
pub(crate) fn step_toward(b: &mut Battle, u: UId, tx: f64, ty: f64, dist: f64) -> bool {
    let (dx, dy) = (tx - b.units[u].x, ty - b.units[u].y);
    use crate::sim::fixed;
    let d = fixed::length(dx, dy);
    if d <= dist + 1e-9 { b.units[u].x = tx; b.units[u].y = ty; return true; }
    b.units[u].x = fixed::offset(b.units[u].x, dx, d, dist); b.units[u].y = fixed::offset(b.units[u].y, dy, d, dist);
    false
}

/// helpers.js targetsNear(b, e, r): the allies within r it could target at range
pub(crate) fn targets_near(b: &mut Battle, e: UId, r: f64) -> Vec<UId> { let (x, y) = (b.units[e].x, b.units[e].y); let l = b.allies_in_radius(x, y, r, None, false); l.into_iter().filter(|&a| b.can_target_ally(e, a, true)).collect() }
pub(crate) fn by_priority(b: &mut Battle, e: UId, mut l: Vec<UId>) -> Vec<UId> { b.sort_ally_targets(e, &mut l); l }
/// helpers.js areaAlliesInTiles(b, src, r, c, 'plus', 1)
pub(super) fn area_allies_plus(b: &mut Battle, src: UId, r: i32, c: i32) -> Vec<UId> {
    let near: Vec<UId> = allies_all(b).into_iter().filter(|&a| !b.units[a].hidden && (b.units[a].tile_r - r).abs() + (b.units[a].tile_c - c).abs() <= 1).collect();
    near.into_iter().filter(|&u| aura_selectable(b, u) && !(b.units[u].s().flags.has("liftoff") && b.evades_ground(Some(src), u))).collect()
}

/// helpers.js targetAndArea(t, area)
pub(super) fn target_and_area(b: &Battle, t: UId, area: Vec<UId>) -> Vec<UId> {
    if b.units[t].alive && b.units[t].deployed { let mut v = vec![t]; v.extend(area.into_iter().filter(|&u| u != t)); v } else { area }
}

/// targeting.js areaSelectable(src, a): auraSelectable + no 起飞 ally for a ground src
pub(super) fn area_selectable(b: &mut Battle, src: UId, a: UId) -> bool { aura_selectable(b, a) && !(b.units[a].s().flags.has("liftoff") && b.evades_ground(Some(src), a)) }
/// helpers.js auraAllies(b, src, x, y, r): the allies within r a buff aura of `src` takes (auraSelectable)
pub(super) fn aura_allies(b: &mut Battle, x: f64, y: f64, r: f64) -> Vec<UId> { let l = b.allies_in_radius(x, y, r, None, false); l.into_iter().filter(|&a| aura_selectable(b, a)).collect() }
/// helpers.js lpLoss(b, amount, reason, source): a leader's 扣除目标生命 (hook 'lpLoss'; the running total feeds result.lpLoss)
pub fn lp_loss(b: &mut Battle, amount: f64, reason: &str, source: Option<UId>) {
    if !(amount > 0.0) { return; }
    let t = b.mem.get("enemies:lpLoss").and_then(|x| x.as_f64()).unwrap_or(0.0) + amount;
    b.mem.insert("enemies:lpLoss".into(), json!(t));
    let mut c = crate::sim::hooks::Ctx { amount, reason: Some(reason.to_string()), source, ..Default::default() };
    b.emit("lpLoss", &mut c);
}

/// helpers.js areaAlliesInTiles(b, src, r, c, shape, n): allies whose tile is within `n` of (r, c) ('plus' Manhattan, 'box'
/// Chebyshev; no hidden ones), as an area selection of `src`
pub fn area_allies_in_tiles(b: &mut Battle, src: UId, r: i32, c: i32, plus: bool, n: i32) -> Vec<UId> {
    let l: Vec<UId> = allies_all(b).into_iter().filter(|&a| {
        let u = &b.units[a];
        if u.hidden { return false; }
        let (dr, dc) = ((u.tile_r - r).abs(), (u.tile_c - c).abs());
        if plus { dr + dc <= n } else { dr.max(dc) <= n }
    }).collect();
    l.into_iter().filter(|&a| aura_selectable(b, a) && !(b.units[a].s().flags.has("liftoff") && b.evades_ground(Some(src), a))).collect()
}

/// helpers.js fieldAllies(b, src): every ally a whole-field ability of `src` selects (areaSelectable)
pub fn field_allies(b: &mut Battle, src: UId) -> Vec<UId> {
    let l = allies_all(b);
    l.into_iter().filter(|&a| aura_selectable(b, a) && !(b.units[a].s().flags.has("liftoff") && b.evades_ground(Some(src), a))).collect()
}
