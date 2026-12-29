//! server/sim/content/bosses.js. ids::boss_kit resolves the enemy key to a
//! kit name. on_spawn attaches its abilities before patrol and mirror hooks.
mod deer;
mod gun;
mod helm;
mod lion;
mod pipe;
mod quintus;
mod spring;

#[cfg(test)]
mod tests;

pub(crate) use gun::lock_gun_target;
pub use pipe::{echo_hit, set_echo_form};

use super::enemies::{ab_of, attach, AbUnitFn, Ability, EnemyAb};
use super::enemies::helpers::{sknum, tick_fn};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffSpec, Flags, UId};
use crate::sim::{Battle, Pending};
use serde_json::{json, Map, Value};
use std::rc::Rc;

const ASPD_FLOOR: f64 = 20.0;

/// the season's 补给线 effects (tokenHits: a leader token's hits without their supplyHpMul share when they exclude it)
const SUPPLY_EFFECTS: [&str; 2] = ["aceffect_enemy_2", "aceffect_enemy_2_2"];

pub fn install(b: &mut Battle) {
    super::enemies::install(b);
    b.on("enemySpawn", Rc::new(|bt: &mut Battle, c: &mut Ctx| { if let Some(e) = c.enemy { on_spawn(bt, e); } }), 90.0, Owner::None, false);
    // "最终攻势中，敌方领袖不会受到侵蚀损伤": leaders ignore erosion gauge damage
    b.on("elementHit", Rc::new(|bt: &mut Battle, c: &mut Ctx| {
        if let (Some(t), Some(d)) = (c.target, &c.info) { if bt.units[t].is_boss && d.borrow().element.as_deref() == Some("erosion") { d.borrow_mut().cancel = true; } }
    }), 100.0, Owner::None, false);
}

fn on_spawn(b: &mut Battle, e: UId) {
    let key = b.units[e].def_id.clone();
    let kit = match super::ids::boss_kit(b, &key) { Some(k) => k, None => return };
    if super::ids::boss_self_bound(b, &key) {
        let mut bs = BuffSpec::new("boss:selfBound"); bs.persist = true; bs.flags = Some(Flags::of(&["noMove", "selfBound", "unblockable"])); b.add_buff(e, bs);
    } else {
        // (upstream f02c37d1, round 97 §37.436, GitHub #1022): bosses.js REGULATION_SELF_BOUND — 规程's
        // 假想敌：械 「持有自缚、不可阻挡、失衡免疫、被传送免疫」, 假想敌：茧 「持有自缚、不可阻挡、失衡免疫」 and 后兽 「自缚」 (PRTS) hold
        // noMove + selfBound and the rest of their line (失衡免疫 = noDisplace); a 自缚 unit is no teleport target (余 S2,
        // 克莱门莎's cabin, clemnt.rs cannot_carry). Kept apart from SELF_BOUND, which the bot's field layout keys on.
        let extra: Option<&[&str]> = match key.as_str() {
            "enemy_9029_acfnc" | "enemy_9029_acfnc_2" | "enemy_9035_acspider" | "enemy_9035_acspider_2" => Some(&["noMove", "selfBound", "unblockable", "noDisplace"]),
            "enemy_2123_dyjsww" => Some(&["noMove", "selfBound"]),
            _ => None,
        };
        if let Some(fl) = extra { let mut bs = BuffSpec::new("boss:selfBound"); bs.persist = true; bs.flags = Some(Flags::of(fl)); b.add_buff(e, bs); }
    }
    let tpl = template_of(b);
    let ab = ab_of(b, e);
    let list: Vec<Ability> = match kit.as_str() {
        "kitLucien" | "lucienCore" => super::encounters::lucien(b, e, &ab.borrow(), kit == "kitLucien"),
        "kitPipe" => pipe::kit_pipe(b, e, &ab, &tpl),
        "kitString" => pipe::kit_string(b, e, &ab, &tpl),
        "kitEcho" => pipe::kit_echo(&ab),
        "kitGun" => gun::kit_gun(b, e, &ab),
        "kitHelm" => helm::kit_helm(b, e, &ab, &tpl),
        "kitShell" => helm::kit_shell(&ab),
        "kitBlade" => helm::kit_blade(b, e, &ab, &tpl),
        "kitQuintus" => quintus::kit_quintus(b, &ab, &tpl),
        "kitLion" => lion::kit_lion(b, e, &ab),
        "kitEquip" => lion::kit_equip(),
        "kitDeer" => deer::kit_deer(b, e, &ab),
        "kitSpring" => spring::kit_spring(b, e, &ab),
        k => match super::regbosses::kit(b, e, k, &ab) { Some(l) => l, None => todo!("boss kit {} ({})", k, key) },
    };
    attach(b, e, list);
    // patrol loop for leaders / parts
    if let Some(raw) = raw_route_of(b, e, &tpl) {
        if raw.get("steps").and_then(|x| x.as_array()).map(|a| a.iter().any(|s| s.get("t").and_then(|x| x.as_str()) == Some("patrol"))).unwrap_or(false) {
            attach(b, e, vec![patrol_loop()]);
        }
    }
    // mirrored leader for 2 players (boss_battle_multi_player)
    if b.units[e].is_boss || b.units[e].tag.as_deref() == Some("boss") { mirror(b, e, &tpl); }
}

/// mirror(b, e, tpl): on a pair field (≥ 2 players) a leader of a template with a `boss_battle_multi_player` branch gets
/// its mirrored copy from that branch (铳, 卢西恩) — once per leader key, on the branch's route, with the leader's mods;
/// skipped when the field already has two of them, when versionRules.bossMirrorShare is false or opts.bossMirror false
fn mirror(b: &mut Battle, e: UId, tpl: &Tpl) {
    if b.data.raw.get("game").and_then(|g| g.get("versionRules")).and_then(|r| r.get("bossMirrorShare")) == Some(&Value::Bool(false)) { return; }
    let tplv = match tpl.as_ref() { Some(t) => t.clone(), None => return };
    let br = match tplv.get("branches").and_then(|x| x.get("boss_battle_multi_player")).and_then(|x| x.as_array()) { Some(a) if !a.is_empty() => a.clone(), _ => return };
    let key = b.units[e].def_id.clone();
    let done: Vec<String> = b.ext.get("bosses:mirrored").and_then(|x| x.clone().downcast::<Vec<String>>().ok()).map(|x| (*x).clone()).unwrap_or_default();
    if done.contains(&key) || b.opts.get("bossMirror") == Some(&Value::Bool(false)) { return; }
    if b.players.len() < 2 || b.units[e].mem.get("mirror").is_some() { return; }
    let mut done2 = done; done2.push(key.clone()); b.ext.insert("bosses:mirrored", Rc::new(done2));
    let mods = b.units[e].mods.clone();
    for s in br[0].as_array().cloned().unwrap_or_default() {
        let k = s.get("key").or_else(|| s.get("enemyKey")).and_then(|x| x.as_str()).unwrap_or("").to_string();
        if k != key { continue; }
        let t = s.get("time").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let route = s.get("routeIndex").and_then(|x| x.as_u64()).and_then(|i| tplv.get("extraRoutes").and_then(|r| r.get(i as usize)).cloned()).filter(|r| !r.is_null()).unwrap_or(Value::Null);
        let (k2, mods2) = (k.clone(), mods.clone());
        let f: crate::sim::hooks::SchedFn = Rc::new(move |bt: &mut Battle, _r| {
            let n = bt.enemies.iter().filter(|&&o| bt.units[o].alive && bt.units[o].def_id == k2 && bt.units[o].is_boss).count();
            if n >= 2 { return; } // the match already did it
            if let Some(u) = spawn(bt, &k2, route.clone(), None, Some("boss".into()), None, mods2.clone()) { bt.units[u].mem.insert("mirror".into(), Value::Bool(true)); }
        });
        let dt = crate::jsmath::max(0.0, t - b.time);
        b.after(dt, f, Owner::None, false);
    }
}

fn patrol_loop() -> Ability {
    Ability { tick: tick_fn(|bt, e, _a, _dt| {
        let r = &mut bt.units[e].route;
        if r.legs.len() < 2 { return; }
        if r.leg_idx >= r.legs.len() - 1 { r.leg_idx = 0; r.pts = None; r.wait_left = None; }
    }), ..Default::default() }
}

type Tpl = Option<Rc<Value>>;

/// templateOf(b): the wave template the battle was built from (opts.waveTemplate|template|templateId|waveId)
pub fn template_of(b: &mut Battle) -> Tpl {
    if let Some(t) = b.ext.get("bosses:tpl") { return t.clone().downcast::<Tpl>().ok().map(|x| (*x).clone()).unwrap_or(None); }
    let mut out: Tpl = None;
    for k in ["waveTemplate", "template", "templateId", "waveId"] {
        let cand = match b.opts.get(k) { Some(v) if crate::jsv::truthy(Some(v)) => v.clone(), _ => continue };
        let t = match &cand { Value::String(id) => b.data.raw.get("game").and_then(|g| g.get("waves")).and_then(|w| w.get(id)).cloned(), o => Some(o.clone()) };
        if let Some(t) = t.filter(|t| t.is_object()) { out = Some(Rc::new(t)); break; }
    }
    if out.is_none() { todo!("templateOf: inferring the template from the routes"); }
    b.ext.insert("bosses:tpl", Rc::new(out.clone()));
    out
}

/// rawRouteOf(b, e, tpl): the template route the enemy walks (matched on its compiled legs)
fn raw_route_of(b: &Battle, e: UId, tpl: &Tpl) -> Option<Value> {
    let tpl = tpl.as_ref()?;
    let legs = &b.units[e].route.legs;
    let sig = |l: &crate::sim::ai::Leg| (l.t, l.r, l.c, l.time);
    let mine: Vec<_> = legs.iter().map(sig).collect();
    let mut all: Vec<Value> = tpl.get("routes").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    all.extend(tpl.get("extraRoutes").and_then(|x| x.as_array()).cloned().unwrap_or_default());
    for r in all {
        if r.is_null() { continue; }
        let c = crate::sim::ai::compile_route(&crate::sim::ai::normalize_route(&r), Some(b.rect));
        if c.iter().map(sig).collect::<Vec<_>>() == mine { return Some(r); }
    }
    None
}

/// toGoal(b, x, y, motion): a route from (x, y) to the nearest goal
fn to_goal(b: &Battle, x: f64, y: f64) -> Value { to_goal_m(b, x, y, "WALK") }
fn to_goal_m(b: &Battle, x: f64, y: f64, motion: &str) -> Value {
    let ends = b.grid.special_tiles("end");
    let mut best = ends.first().map(|p| (p.0 as f64, p.1 as f64)).unwrap_or((crate::jsmath::round(y), crate::jsmath::round(x)));
    let mut bd = f64::INFINITY;
    for p in &ends { let d = crate::sim::detmath::hypot(p.0 as f64 - y, p.1 as f64 - x); if d < bd { bd = d; best = (p.0 as f64, p.1 as f64); } }
    json!({ "motion": motion, "start": [y, x], "end": [best.0, best.1], "checkpoints": [] })
}

/// b.spawnEnemy(key, { route, pos, tag, countInTotal, mods }) of a content spawn
fn spawn(b: &mut Battle, key: &str, route: Value, pos: Option<(f64, f64)>, tag: Option<String>, count_in_total: Option<bool>, mods: Value) -> Option<UId> {
    let p = Pending { time: 0.0, enemy_key: key.to_string(), route_index: 0, route, mods, source_player_id: None, bounty: Value::Null, tag, owner_player_id: None,
        pos, seq: 0, count_in_total, counted: false, in_total: false, precounted: false };
    b.spawn_enemy(key, &p, false)
}

/// branchSpawn(b, tpl, name, phaseIdx, { fallback, mods, at })
fn branch_spawn(b: &mut Battle, tpl: &Tpl, name: &str, phase_idx: usize, mods: &Value, at: Option<(f64, f64)>, fallback: Option<&dyn Fn(&mut Battle) -> Vec<UId>>) -> Vec<UId> {
    let br = tpl.as_ref().and_then(|t| t.get("branches")).and_then(|x| x.get(name)).and_then(|x| x.as_array()).cloned().filter(|a| !a.is_empty());
    let br = match br { Some(x) => x, None => return match fallback { Some(f) => f(b), None => vec![] } };
    let tpl = tpl.as_ref().unwrap();
    let phase = br[phase_idx.min(br.len() - 1)].as_array().cloned().unwrap_or_default();
    let mut out = vec![];
    for s in phase {
        if !s.is_object() { continue; }
        if let Some(a) = s.get("action").filter(|x| crate::jsv::truthy(Some(x))) { if a.as_str().map(|x| x.to_uppercase()) != Some("SPAWN".into()) { continue; } }
        if s.get("slot").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false) && b.opts.get("slotKeys").is_some() { todo!("branchSpawn slotKeys"); }
        let key = match s.get("key").filter(|x| crate::jsv::truthy(Some(x))).or(s.get("enemyKey")).and_then(|x| x.as_str()) { Some(k) => k.to_string(), None => continue };
        if !key.starts_with("enemy_") { continue; }
        let route = s.get("routeIndex").and_then(|i| i.as_u64()).and_then(|i| tpl.get("extraRoutes").and_then(|r| r.get(i as usize))).cloned().filter(|r| !r.is_null());
        let want = match s.get("count") { None | Some(Value::Null) => 1.0, Some(Value::Number(n)) => crate::jsmath::max(1.0, n.as_f64().unwrap()), _ => 1.0 };
        let cap = crate::jsmath::min(crate::sim::MAX_ALIVE_ENEMIES as f64, want);
        let mut i = 0.0;
        while i < cap {
            i += 1.0;
            if b.enemies.len() >= crate::sim::MAX_ALIVE_ENEMIES { todo!("branchSpawn at MAX_ALIVE_ENEMIES"); }
            let (r, pos) = match (&route, at) { (Some(r), _) => (r.clone(), None), (None, Some((x, y))) => (to_goal(b, x, y), Some((y, x))), (None, None) => (Value::Null, None) };
            let tag = s.get("tag").and_then(|x| x.as_str()).map(|x| x.to_string());
            let cit = if s.get("unharmful").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false) { Some(false) } else { None };
            match spawn(b, &key, r, pos, tag, cit, mods.clone()) { Some(u) => out.push(u), None => break }
        }
    }
    out
}

/// summonMods(b, hpRatio): the round's enemy effects for a leader's mid-fight summon
pub(super) fn summon_mods(b: &Battle, hp_ratio: Option<f64>, key: &str) -> Value {
    let s = b.flags.raw.get("enemyScale").filter(|x| x.is_object());
    let s = match s { Some(s) => s, None => return match hp_ratio { Some(h) if h != 0.0 && !h.is_nan() => json!({ "hpMul": h }), _ => Value::Null } };
    // SH_REAL_FIXES=summonexcl: under SH_ENEMY_BUFFS the round's scale carries `byKey`, the real buffs with each excluded key's own
    // enemy_exclude (waves/scale.rs boss_flag_scale); a summon whose key is there takes its own HP / ATK multipliers (刺胄之弹 and 余音
    // skip 补给线 / 攻坚装备XXXVII / LIX's HP). Without the fix (or the key) the round's multipliers, as before.
    let own = if crate::realfix::on(crate::realfix::SUMMONEXCL) { s.get("byKey").and_then(|m| m.get(key)).filter(|x| x.is_object()) } else { None };
    let hm = own.unwrap_or(s).get("hpMul").and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(1.0);
    let hr = hp_ratio.filter(|h| *h != 0.0 && !h.is_nan()).unwrap_or(1.0);
    // { ...s, hpMul }: every round field (aspdAdd, roundEnemyExcludeEffect, supplyHpMul …) rides along
    let mut m: Map<String, Value> = s.as_object().cloned().unwrap_or_default();
    m.insert("hpMul".into(), json!(hm * hr));
    if crate::realfix::on(crate::realfix::SUMMONEXCL) { m.remove("byKey"); }
    for k in ["atkMul", "speedMul", "aspdAdd"] {
        if let Some(a) = own.and_then(|o| o.get(k)).filter(|x| x.is_number()) { m.insert(k.into(), a.clone()); }
    }
    Value::Object(m)
}

/// tokenHits(b, e2): a leader token's hits (× the round's HP, without supplyHpMul when the season's 补给线 excludes it)
fn token_hits(b: &Battle, e: UId) -> f64 {
    let s = b.units[e].mods.get("supplyHpMul").and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
    let key = &b.units[e].def_id;
    let exempt = || SUPPLY_EFFECTS.iter().any(|id| {
        let rec = b.data.raw.get("game").and_then(|g| g.get("effects")).and_then(|x| x.get(*id));
        rec.and_then(|r| r.get("buffs")).and_then(|x| x.as_array()).map(|a| a.iter().any(|x| x.get("bbStr").and_then(|s| s.get("enemy_exclude")).and_then(|s| s.as_str()).unwrap_or("").split('|').any(|k| k == key))).unwrap_or(false)
    });
    if s.is_finite() && s > 0.0 && s != 1.0 && exempt() { b.units[e].base.max_hp / s } else { b.units[e].base.max_hp }
}

/// aspdFloor(b, e, extra): an enemy whose data attack speed is 0 gets the floor (or the talent stacks in `extra`); a round's
/// additive attack speed (spawns.js `base.aspd = def.aspd + aspdAdd`) stays on top of it: the buff subtracts `def.aspd`
fn aspd_floor(b: &mut Battle, e: UId, extra: f64) {
    let raw = b.units[e].def.enemy().raw.get("stats").and_then(|s| s.get("aspd")).map(|v| v.as_f64().unwrap_or(f64::NAN)).unwrap_or(f64::NAN);
    if !(raw == 0.0) { return; }
    let da = b.units[e].def.enemy().aspd;
    let def_aspd = if da.is_finite() { da } else { b.units[e].base.aspd };
    let mut bs = BuffSpec::new("boss:aspd"); bs.persist = true;
    bs.mods = Some(vec![("aspd".into(), crate::jsmath::max(ASPD_FLOOR, raw + extra) - def_aspd)]);
    b.add_buff(e, bs);
}

fn sk(ab: &EnemyAb, k: &str) -> Option<Value> { ab.sk.get(k).cloned() }
/// a cooldown ability of skill `s` with the attack-turn fields of atkSkill(e, prefabKey)
fn skill_ab(b: &Battle, e: UId, s: &Value, pk: Option<&str>, fire: AbUnitFn, cond: Option<Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool>>) -> Ability {
    let mut a = Ability { cd: Some(sknum(Some(s), "cd")), icd: sknum(Some(s), "icd"), pr: sknum(Some(s), "pr"), fire: Some(fire), cond, ..Default::default() };
    if let Some(pk) = pk { a.atk = true; a.clip = super::ids::boss_attack_skill_clip(b, &b.units[e].def_id, pk); }
    a
}

/// nearestOf(b, e, pred)
fn nearest_of(b: &Battle, e: UId, pred: impl Fn(&Battle, UId) -> bool) -> Option<UId> {
    let mut best = None; let mut bd = f64::INFINITY;
    for &o in &b.enemies { if !b.units[o].alive || o == e || !pred(b, o) { continue; } let d = crate::sim::detmath::hypot(b.units[o].x - b.units[e].x, b.units[o].y - b.units[e].y); if d < bd { bd = d; best = Some(o); } }
    best
}

/// targeting.js aggroCmp(a, b): taunt (higher first), then the latest arrival
fn aggro_key(b: &mut Battle, u: UId) -> (f64, f64) { let t = b.units[u].s().taunt; let x = &b.units[u]; (if t == 0.0 { 0.0 } else { t }, if x.aggro_seq != 0 { x.aggro_seq as f64 } else { x.deploy_seq as f64 }) }
fn aggro_cmp(a: (f64, f64), c: (f64, f64)) -> f64 { if a.0 != c.0 { return c.0 - a.0; } c.1 - a.1 }
