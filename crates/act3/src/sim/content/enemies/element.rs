//! server/sim/content/enemies/element.js
use super::{Ability, EnemyAb};
use super::archetypes::{cd_skill, death_spawn, ep, nth_attack_status};
use super::helpers::{
    ab_fn, allies_all, area_allies, aura_selectable, by_priority, elem, hurt, nth_of, on_terrain, skb,
    spawn_fn, step_toward, target_and_area, targets_near, tick_fn, with_turn,
};
use crate::sim::content::kits;
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::json;
use std::rc::Rc;

/// EnemySkipWaitCheckPoint (element.js kitNucleus, upstream 133201de): a WAIT checkpoint the enemy stands at — tile (r, c) —
/// ends now (ai.js updateEnemy's wait leg), when the route goes on from it: a stay route (helpers.js stayRoute: a wait, then
/// its own tile as the end) is no checkpoint, and skipping it would leak the enemy where it stands. True = skipped.
fn skip_wait_checkpoint(rt: &mut crate::sim::ai::RouteState, r: f64, c: f64) -> bool {
    if !rt.legs.get(rt.leg_idx).map(|l| l.t == "wait").unwrap_or(false) { return false; }
    if !rt.legs[rt.leg_idx + 1..].iter().any(|l| l.t != "move" || l.r != r || l.c != c) { return false; }
    rt.wait_left = None; rt.leg_idx += 1; rt.pts = None;
    true
}

/// element.js kitNucleus(ab) 元核孽生者 / 异光体孽生者: the first damage taken starts its combat state (speed ×, neural pulse around it)
/// (upstream bef1a5a6 round 107 + 133201de round 109, DESIGN §37.508; PRTS 元核孽生者 「初始处于【待命】状态：
/// 不进行普通攻击」, the client prefab: Default mode an EmptyActiveAbility, mode "1" (临战) a MeleeAttack, dslntf_tr_1
/// ON_TAKE_DAMAGE switching to mode 1): no normal attack until its first damage (profile noAttack), then it melees its
/// blocker; the 临战 speed is the MOVE_SPEED MULTIPLIER ×(1 + `0.move_speed`) (4 → ×5, PRTS 「移动速度+400%」), and
/// EnemySkipWaitCheckPoint: a WAIT checkpoint it stands at ends at once — unless the route does not go on from it (a stay
/// route: only a move to its own tile follows).
pub(super) fn nucleus(ab: &EnemyAb) -> Ability {
    let ms = 1.0 + ab.t(&["0.move_speed"]).unwrap_or(0.0);
    let (iv, r, ratio) = (ab.t(&["1.interval"]).unwrap_or(1.0), ab.t(&["1.range_radius"]).unwrap_or(0.0), ab.t(&["1.ep_damage_ratio"]).unwrap_or(0.0));
    Ability { iv,
        spawn: spawn_fn(|bt, e, _a| bt.units[e].eprofile.no_attack = true),
        taken: ab_fn(move |_c, bt, e, a| {
            if a.getb("on") { return false; }
            a.set("on", true.into());
            bt.units[e].eprofile.no_attack = false;
            let mut bs = BuffSpec::new("ab:combat"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("moveMul".into(), ms)]); bt.add_buff(e, bs);
            let (r, c) = (crate::jsmath::round(bt.units[e].y), crate::jsmath::round(bt.units[e].x));
            skip_wait_checkpoint(&mut bt.units[e].route, r, c);
            false
        }),
        tick: tick_fn(move |bt, e, a, _dt| {
            if !a.getb("on") { return; }
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            for u in area_allies(bt, e, x, y, r) { let atk = bt.units[e].s().atk; elem(bt, e, u, "neural", atk * ratio); }
        }),
        ..Default::default() }
}

/// element.js kitDeepsea(ab, { swim }): in deep water ATK up + 隐匿; immune to 水蚀 (the deep-water tick / drowning)
pub(super) fn deepsea_swim(ab: &EnemyAb) -> Ability {
    let atk = ab.t(&["Swim.atk"]).unwrap_or(0.0);
    Ability { iv: 0.25,
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("immuneDrown".into(), true.into()); }),
        tick: tick_fn(move |bt, e, a, _dt| {
            let wet = on_terrain(bt, e, "deepsea");
            if wet && !a.getb("wet") { let mut bs = BuffSpec::new("ab:swim"); bs.mods = Some(vec![("atkPct".into(), atk)]); bs.flags = Some(Flags::of(&["stealth"])); bs.visible = true; bt.add_buff(e, bs); }
            if !wet && a.getb("wet") { bt.remove_buff_key(e, "ab:swim"); }
            if wet { bt.remove_buff_key(e, "terrain:deepsea"); }
            a.set("wet", wet.into());
        }),
        hit_in: ab_fn(|c, _bt, _e, a| {
            if let Some(d) = &c.info { if a.getb("wet") && d.borrow().tags.iter().any(|t| t == "deepsea" || t == "drown") { d.borrow_mut().cancel = true; } }
            false
        }), ..Default::default() }
}

/// element.js kitDeepsea(ab, { drown }): in deep water it takes Drown.damage per second (sourceless true BUFF damage)
fn deepsea_drown(ab: &EnemyAb) -> Ability {
    let v = ab.t(&["Drown.damage"]).unwrap_or(0.0);
    Ability { iv: 0.25,
        tick: tick_fn(move |bt, e, a, dt| {
            let wet = on_terrain(bt, e, "deepsea");
            if wet && v > 0.0 { bt.deal_damage(None, e, crate::sim::attack::DmgOpts { amount: v * dt, typ: "true".into(), can_dodge: Some(false), sourceless: true, attack_type: Some("BUFF".into()), apply_way: Some("NONE".into()), tags: vec!["dot".into(), "periodic".into(), "drown".into()], ..Default::default() }); }
            a.set("wet", wet.into());
        }), ..Default::default() }
}

/// element.js kitTidmag(ab): erosion on hit; the attack also takes the area allies on the 4 tiles around its target
pub(super) fn tidmag(ab: &EnemyAb) -> Vec<Ability> {
    vec![ep("erosion", ab.t(&["EpDamage.attack@ep_damage_ratio"]).unwrap_or(0.0)), Ability { before: ab_fn(|c, bt, e, _a| {
        let t0 = match c.targets.first() { Some(&t) => t, None => return false };
        let (r, cc) = (bt.units[t0].tile_r, bt.units[t0].tile_c);
        let mut l = c.targets.clone();
        let near: Vec<UId> = allies_all(bt).into_iter().filter(|&a| !bt.units[a].hidden && (bt.units[a].tile_r - r).abs() + (bt.units[a].tile_c - cc).abs() <= 1).collect();
        for u in near { if aura_selectable(bt, u) && !(bt.units[u].s().flags.has("liftoff") && bt.evades_ground(Some(e), u)) && !l.contains(&u) { l.push(u); } }
        c.targets = l;
        false
    }), ..Default::default() }]
}

/// element.js kitParasite(ab): taunt −1; parasitises its blocker (arts per second, element taken ×; its burst spreads)
pub(super) fn parasite(ab: &EnemyAb) -> Vec<Ability> {
    let (scale, el_mul) = (ab.t(&["1.atk_scale"]).unwrap_or(0.0), ab.t(&["1.ep_damage_scale"]).unwrap_or(1.0));
    let host: Rc<std::cell::Cell<Option<UId>>> = Default::default();
    let (h1, h2) = (host.clone(), host.clone());
    vec![Ability { spawn: spawn_fn(|bt, e, _a| { let mut bs = BuffSpec::new("ab:taunt"); bs.mods = Some(vec![("taunt".into(), -1.0)]); bs.persist = true; bt.add_buff(e, bs); }), ..Default::default() },
    Ability { iv: 0.2,
        tick: tick_fn(move |bt, e, _a, _dt| {
            let hs = bt.units[e].blocked_by.filter(|&x| bt.units[x].alive);
            if let Some(old) = h1.get() { if Some(old) != hs { bt.remove_buff_key(old, "ab:parasite"); bt.remove_buff_key(e, "ab:parasiteAttached"); h1.set(None); } }
            let hs = match hs { Some(x) if h1.get() != Some(x) => x, _ => return };
            h1.set(Some(hs));
            // ensureParasiteHook
            if !crate::jsv::truthy(bt.mem.get("enemies:parasiteHook")) {
                bt.mem.insert("enemies:parasiteHook".into(), true.into());
                bt.on("elementHit", Rc::new(|b2: &mut Battle, c: &mut crate::sim::hooks::Ctx| {
                    let t = match c.target { Some(t) => t, None => return };
                    let d = match &c.info { Some(d) => d.clone(), None => return };
                    if d.borrow().typ != "element" { return; }
                    let m = b2.units[t].find_buff("ab:parasite").map(|bf| kits::num(bf.borrow().data.get("epMul"), 1.0)).unwrap_or(1.0);
                    if m > 0.0 && m != 1.0 { d.borrow_mut().mul *= m; }
                }), 20.0, crate::sim::hooks::Owner::None, false);
            }
            let (tc, tr) = (bt.units[hs].tile_c as f64, bt.units[hs].tile_r as f64);
            let (fx, fy) = (bt.units[e].x, bt.units[e].y);
            step_toward(bt, e, tc, tr, crate::detmath::hypot(tc - fx, tr - fy));
            bt.units[e].route.pts = None;
            let mut bs = BuffSpec::new("ab:parasiteAttached"); bs.flags = Some(Flags::of(&["noMove", "selfBound"])); bt.add_buff(e, bs);
            let mut bs = BuffSpec::new("ab:parasite"); bs.visible = true; bs.interval = 1.0;
            bs.data.insert("src".into(), json!(e)); bs.data.insert("spread".into(), json!(1000.0)); bs.data.insert("epMul".into(), json!(el_mul));
            bs.on_tick = Some(Rc::new(move |b2: &mut Battle, u: UId, _b: &BuffRef, _dt: f64| {
                if b2.units[e].alive { let atk = b2.units[e].s().atk; b2.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: atk * scale, typ: "arts".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into(), "parasite".into()], ..Default::default() }); }
            }));
            bt.add_buff(hs, bs);
        }),
        death: ab_fn(move |_c, bt, e, _a| { if let Some(h) = h2.get() { bt.remove_buff_key(h, "ab:parasite"); } bt.remove_buff_key(e, "ab:parasiteAttached"); false }),
        ..Default::default() }]
}

/// element.js kitFlameVine(ab): 灼藤 — ATK ramps until its first attack (3×3 arts + burn), burn on later hits
pub(super) fn flame_vine(ab: &EnemyAb) -> Ability {
    let (add, time) = (ab.t(&["pow.add_max_atk"]).unwrap_or(0.0), ab.t(&["pow.time"]).unwrap_or(0.0));
    let (first, normal) = (ab.t(&["pow.attack@ep_damage_ratio"]).unwrap_or(0.0), ab.t(&["pow.attack@ep_damage_ratio_normal"]).unwrap_or(0.0));
    Ability { iv: 0.5,
        spawn: spawn_fn(|bt, _e, a| { a.set("t0", bt.time.into()); a.set("first", true.into()); }),
        tick: tick_fn(move |bt, e, a, _dt| {
            if !a.getb("first") || !(time > 0.0) { return; }
            let k = crate::jsmath::min(1.0, (bt.time - a.getn("t0")) / time);
            let mut bs = BuffSpec::new("ab:pow"); bs.mods = Some(vec![("atkPct".into(), add * k)]); bs.persist = true; bt.add_buff(e, bs);
        }),
        dealt: ab_fn(move |c, bt, e, a| {
            let t = match c.target { Some(t) => t, None => return false };
            if a.getb("first") {
                a.set("first", false.into());
                let (tr, tc) = (bt.units[t].tile_r, bt.units[t].tile_c);
                let near: Vec<UId> = allies_all(bt).into_iter().filter(|&x| !bt.units[x].hidden && (bt.units[x].tile_r - tr).abs().max((bt.units[x].tile_c - tc).abs()) <= 1).collect();
                let area: Vec<UId> = near.into_iter().filter(|&u| aura_selectable(bt, u) && !(bt.units[u].s().flags.has("liftoff") && bt.evades_ground(Some(e), u))).collect();
                for u in target_and_area(bt, t, area) { if u != t { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk, "arts"); } let atk = bt.units[e].s().atk; elem(bt, e, u, "burn", atk * first); }
                bt.remove_buff_key(e, "ab:pow");
            } else { let atk = bt.units[e].s().atk; elem(bt, e, t, "burn", atk * normal); }
            false
        }),
        attack: ab_fn(|_c, bt, e, _a| {
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            for o in bt.enemies_in_radius(x, y, 1.5, false) {
                if bt.units[o].def_id != "enemy_10065_ftzlc" { continue; }
                if let Some(oab) = super::ab_of_opt(bt, o) { if !oab.borrow().mem.get("ignited").and_then(|v| v.as_bool()).unwrap_or(false) { oab.borrow_mut().mem.insert("ignited".into(), true.into()); } }
            }
            false
        }),
        ..Default::default() }
}

/// element.js kitDeathEye(ab, e): apoptosis on hit + the DeathEye channel (arts per second on the locked target, then an
/// apoptosis burst on it and the allies around it; the attack's turn)
pub(super) fn death_eye(b: &Battle, e: UId, ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("DeathEye").cloned();
    let rr = b.units[e].base.range_radius; let r = if rr != 0.0 && !rr.is_nan() { rr } else { 2.5 };
    let (dur, scale, ratio) = (skb(s.as_ref(), "hit_duration", 0.0), skb(s.as_ref(), "atk_scale", 0.0), skb(s.as_ref(), "ep_damage_ratio", 0.0));
    let mut out = vec![ep("apoptosis", ab.t(&["empty.attack@ep_damage_ratio"]).unwrap_or(0.0))];
    if let Some(a) = cd_skill(s.as_ref(), Rc::new(move |bt: &mut Battle, e2: UId, a: &Rc<Ability>| {
        let l = targets_near(bt, e2, r); let l = by_priority(bt, e2, l);
        let t = match l.first() { Some(&t) => t, None => return };
        let mut bs = BuffSpec::new("ab:channel"); bs.duration = Some(dur); bs.flags = Some(Flags::of(&["disarm"])); bt.add_buff(e2, bs);
        let n = Rc::new(std::cell::Cell::new(0.0));
        let a2 = a.clone();
        bt.every(1.0, Rc::new(move |b2: &mut Battle, h: &crate::sim::hooks::SchedRef| {
            if !b2.units[e2].alive { h.borrow_mut().cancelled = true; return; }
            let stop = |b3: &mut Battle| { h.borrow_mut().cancelled = true; b3.remove_buff_key(e2, "ab:channel"); if let Some(cd) = a2.cd { let l = crate::jsmath::max(a2.getn("left"), cd); a2.set("left", l.into()); } };
            let f = b2.units[e2].s().flags;
            if f.has("stun") || f.has("silence") || !b2.units[t].alive { stop(b2); return; }
            let atk = b2.units[e2].s().atk; hurt(b2, e2, t, atk * scale, "arts");
            n.set(n.get() + 1.0);
            if n.get() >= dur {
                stop(b2);
                let (x, y) = (b2.units[t].x, b2.units[t].y);
                let area = area_allies(b2, e2, x, y, 1.0);
                for u in target_and_area(b2, t, area) { let atk = b2.units[e2].s().atk; elem(b2, e2, u, "apoptosis", atk * ratio); }
            }
        }), crate::sim::hooks::Owner::Unit(e2), false);
    }), true, Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| !targets_near(bt, e2, r).is_empty()))) { out.push(with_turn(b, a, "enemy_1275_dwlock_2", "DeathEye", true)); }
    out
}

pub(super) fn hvyslr(ab: &EnemyAb) -> Vec<Ability> {
    let s = ab.sk.get("stuncombat"); vec![nth_attack_status(nth_of(s), "stun", s.map(|x| kits::num(x["bb"].get("stun"), 0.0)).unwrap_or(0.0), true), deepsea_drown(ab)]
}

/// element.js kitSyufo: 近地悬浮 (float), erosion on hit, no air targets; stun/freeze/sleep/缚地 → 爬行模式 for good
pub(super) fn syufo(ab: &EnemyAb) -> Vec<Ability> {
    let er = ab.t(&["EpDamage.attack@ep_damage_ratio"]).unwrap_or(0.0);
    vec![
        Ability { spawn: spawn_fn(|bt, e, _a| {
            let mut bs = BuffSpec::new("ab:float"); bs.flags = Some(Flags::of(&["unblockable", "float", "noDisplace"])); bs.persist = true; bt.add_buff(e, bs);
        }), ..Default::default() },
        ep("erosion", er),
        Ability {
            spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }),
            status: ab_fn(|c, bt, e, a| {
                let st = c.status.clone().unwrap_or_default();
                if a.getb("crawl") || !(st == "stun" || st == "freeze" || st == "sleep" || st == "groundbind") { return false; }
                a.set("crawl", true.into());
                bt.remove_buff_key(e, "ab:float");
                bt.units[e].mem.insert("_profileMelee".into(), true.into());
                bt.apply_status(e, "stun", crate::sim::status::StatusOpts { duration: Some(0.5), ..Default::default() });
                false
            }), ..Default::default() },
    ]
}

pub(super) fn magmot(ab: &EnemyAb) -> Vec<Ability> {
    let ts = |k: &str| ab.t_s.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
    let mut v = tidmag(ab); v.push(death_spawn(ts("DeathRattle.enemy_key"), 1.0)); v
}

/// element.js kitIgnitable: ignited by 灼藤 → an arts death blast
pub(super) fn ftzlc(ab: &EnemyAb) -> Vec<Ability> {
    let (sc, r) = (ab.t(&["boom.atk_scale"]).unwrap_or(0.0), 1.25);
    vec![Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        if !super::ab_of_opt(bt, e).map(|x| x.borrow().mem.get("ignited").and_then(|v| v.as_bool()).unwrap_or(false)).unwrap_or(false) { return false; }
        let atk = bt.units[e].s().atk;
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for u in area_allies(bt, e, x, y, r) { if bt.units[u].is_flying() { continue; } if sc > 0.0 { hurt(bt, e, u, atk * sc, "arts"); } }
        false
    }), ..Default::default() }]
}

#[cfg(test)]
mod tests {
    use crate::sim::ai::{Leg, RouteState};
    fn leg(t: &'static str, r: f64, c: f64) -> Leg { Leg { t, r, c, time: 3.0, fin: false } }
    /// 孽生者's EnemySkipWaitCheckPoint ends a wait it stands at, but not a stay route's
    #[test]
    fn nucleus_skips_a_wait_checkpoint_not_a_stay() {
        let mut rt = RouteState { legs: vec![leg("move", 9.0, 9.0), leg("wait", 0.0, 0.0), leg("move", 9.0, 2.0)], leg_idx: 1, wait_left: Some(1.5), pts: Some(vec![]), ..Default::default() };
        assert!(super::skip_wait_checkpoint(&mut rt, 9.0, 9.0));
        assert_eq!((rt.leg_idx, rt.wait_left, rt.pts.is_none()), (2, None, true));
        assert!(!super::skip_wait_checkpoint(&mut rt, 9.0, 9.0), "a move leg is no wait");
        // a stay route: the wait, then its own tile as the end
        let mut st = RouteState { legs: vec![leg("wait", 0.0, 0.0), leg("move", 4.0, 5.0)], leg_idx: 0, wait_left: Some(900.0), ..Default::default() };
        assert!(!super::skip_wait_checkpoint(&mut st, 4.0, 5.0));
        assert_eq!((st.leg_idx, st.wait_left), (0, Some(900.0)));
        // the same wait away from that tile goes on
        assert!(super::skip_wait_checkpoint(&mut st, 4.0, 6.0));
    }
}
