//! server/sim/content/enemies/archetypes.js
use super::{AbUnitFn, Ability, EnemyAb, set_form};
use super::helpers::{
    ChildOpts, ab_fn, allies_all, area_allies, area_allies_in_tiles, aura_buff, aura_selectable, can_cast,
    elem, hit_count, hurt, hurt_with, set_hits, sknum, spawn_children, spawn_fn, step_toward, tick_fn,
    unbalanced_now, zone,
};
use crate::sim::content::{enemy_timing, ids};
use crate::sim::hooks::Ctx;
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

pub(super) fn unblockable() -> Ability {
    Ability { spawn: spawn_fn(|bt, e, _a| { let mut bs = BuffSpec::new("ab:unblockable"); bs.flags = Some(Flags::of(&["unblockable"])); bs.persist = true; bt.add_buff(e, bs); }), ..Default::default() }
}

/// times(artsOnly): 频次 — maxHp = hits (the data's max HP × the spawn's HP multiplier, without supplyHpMul)
pub(super) fn times(arts_only: bool) -> Ability {
    Ability { spawn: spawn_fn(move |bt, e, _a| {
        let s = bt.units[e].mods.get("supplyHpMul").and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
        let mh = bt.units[e].base.max_hp / if s.is_finite() && s > 0.0 { s } else { 1.0 };
        set_hits(bt, e, mh);
        hit_count(bt, e, true, arts_only);
    }), ..Default::default() }
}

pub(super) fn death_spawn(key: Option<String>, cnt: f64) -> Ability {
    Ability { death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() == Some("killed") { if let Some(k) = &key { if cnt > 0.0 { spawn_children(bt, e, k, cnt, ChildOpts::default()); } } }
        false
    }), ..Default::default() }
}

/// refraction(res, hpPct): 折射 RES while not silenced (silence-aware: the tick runs under silence)
pub(super) fn refraction(res: f64, hp_pct: f64) -> Ability {
    Ability { tick: tick_fn(move |bt, e, a, _dt| {
        let on = !bt.units[e].s().flags.has("silence");
        if hp_pct != 0.0 && !on && !a.getb("hpLost") { a.set("hpLost", true.into()); set_form(bt, e, "stopped"); }
        let cur = a.st.borrow().get("on").and_then(|x| x.as_bool());
        if Some(on) == cur { return; }
        a.set("on", on.into());
        if on {
            let mut bs = BuffSpec::new("ab:refraction"); bs.persist = true; bs.visible = true;
            bs.mods = Some(if hp_pct != 0.0 && !a.getb("hpLost") { vec![("resFlat".into(), res), ("hpPct".into(), hp_pct)] } else { vec![("resFlat".into(), res)] });
            bt.add_buff(e, bs);
        } else { bt.remove_buff_key(e, "ab:refraction"); }
    }), ..Default::default() }
}

const STEALTH_RESTORE: f64 = 3.0;
/// stealth(): 隐匿 (its restore time by ab.key: STEALTH_RESTORE_BY_KEY, exported — content/ids.rs)
pub(super) fn stealth() -> Ability {
    Ability { spawn: spawn_fn(move |bt, e, _a| {
        let key = super::ab_of_opt(bt, e).map(|x| x.borrow().key.clone()).unwrap_or_default();
        let mut n = ids::stealth_restore(bt, &key);
        let duck = ids::duck_stealth_restore(bt);
        if bt.units[e].tag.as_deref() == Some("duck") && n.unwrap_or(STEALTH_RESTORE) < duck { n = Some(duck); }
        let mut bs = BuffSpec::new("ab:stealth"); bs.flags = Some(Flags::of(&["stealth"])); bs.persist = true;
        if let Some(n) = n { bs.data.insert("stealthRestore".into(), n.into()); }
        bt.add_buff(e, bs);
    }), ..Default::default() }
}

/// deathBoom({ scale, type, r, noAir }): a blast on the allies within r it can select (silenceable)
pub(super) fn death_boom(scale: f64, typ: &'static str, r: f64) -> Ability { death_boom_st(scale, typ, r, None) }
/// deathBoom({ scale, type, r, status: { key, dur } })
pub(super) fn death_boom_st(scale: f64, typ: &'static str, r: f64, status: Option<(&'static str, f64)>) -> Ability {
    Ability { sil: true, death: ab_fn(move |c, bt, e, _a| {
        if c.reason.as_deref() != Some("killed") { return false; }
        let atk = bt.units[e].s().atk;
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for u in area_allies(bt, e, x, y, r) {
            if bt.units[u].is_flying() { continue; }
            if scale > 0.0 { hurt(bt, e, u, atk * scale, typ); }
            if let Some((key, dur)) = status { if bt.units[u].alive { bt.apply_status(u, key, crate::sim::status::StatusOpts { duration: Some(dur), source: Some(e), ..Default::default() }); } }
        }
        false
    }), ..Default::default() }
}

/// enemyAura(r, key, mods): every iv s the other enemies within r get `mods` (silenceable)
pub(super) fn enemy_aura(r: f64, key: &'static str, mods: Mods) -> Ability {
    Ability { sil: true, iv: 0.5, tick: tick_fn(move |bt, e, _a, _dt| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for o in bt.enemies_in_radius(x, y, r, false) { if o != e { aura_buff(bt, o, key, 0.5, mods.clone()); } }
    }), ..Default::default() }
}

/// selfFear(ab): below half HP once — a self fear and a 5 s unblockable run
pub(super) fn self_fear(ab: &EnemyAb) -> Ability {
    let fear = ab.t(&["SelfFear.fear"]).unwrap_or(0.0); let ms = ab.t(&["SelfFear.move_speed"]).unwrap_or(0.0); let sd = ab.t(&["SelfFear.speed_duration"]).unwrap_or(0.0);
    Ability { taken: ab_fn(move |_c, bt, e, a| {
        if a.getb("done") || !(bt.units[e].hp_ratio() < 0.5) { return false; }
        a.set("done", true.into());
        if fear > 0.0 { bt.apply_status(e, "fear", crate::sim::status::StatusOpts { duration: Some(fear), source: Some(e), ..Default::default() }); }
        if ms > 0.0 && sd > 0.0 { let mut bs = BuffSpec::new("ab:fearRun"); bs.duration = Some(sd); bs.mods = Some(vec![("moveMul".into(), ms)]); bs.flags = Some(Flags::of(&["unblockable"])); bt.add_buff(e, bs); }
        false
    }), ..Default::default() }
}

/// archetypes.js unbalanced(onMove): a move beyond its own speed (pushed / pulled) calls onMove(extra)
pub(super) fn unbalanced(on_move: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>, f64)>) -> Ability {
    Ability { tick: tick_fn(move |bt, e, a, dt| {
        let (px, py, hid) = { let st = a.st.borrow(); (st.get("px").and_then(|x| x.as_f64()), st.get("py").and_then(|x| x.as_f64()), st.get("hid").and_then(|x| x.as_bool()).unwrap_or(false)) };
        let (x, y, h) = (bt.units[e].x, bt.units[e].y, bt.units[e].hidden);
        a.set("px", x.into()); a.set("py", y.into()); a.set("hid", h.into());
        let (px, py) = match (px, py) { (Some(px), Some(py)) => (px, py), _ => return };
        if hid || h { return; }
        let own = bt.units[e].s().move_speed * crate::sim::MOVE_SCALE * dt * 1.5 + 1e-3;
        let extra = crate::detmath::hypot(x - px, y - py) - own;
        a.set("lx", px.into()); a.set("ly", py.into());
        if extra > 0.05 { on_move(bt, e, a, extra); }
    }), ..Default::default() }
}

/// archetypes.js rebirthCleanse(b, e): drop what operators / devices / statuses put on it (persist and enemy-given stay)
pub fn rebirth_cleanse(b: &mut Battle, e: UId) {
    let list: Vec<BuffRef> = b.units[e].buffs.clone();
    for x in list {
        let (persist, src, status, key) = { let x = x.borrow(); (x.persist, x.source, x.status.clone(), x.key.clone()) };
        if persist || src.map(|s| b.units[s].side == Side::Enemy).unwrap_or(false) { continue; }
        // INFECTION_BUFF, and SPEEDUP_BUFF (devices.js' 规程 tile_speedup child: no talent `persist` buff, 0.4.1)
        if src.is_some() || status.is_some() || key == "terrain:infection" || key == "terrain:speedup" { b.remove_buff(e, &x); }
    }
}

fn rebirth_cooldowns(b: &Battle, e: UId) {
    if let Some(ab) = super::ab_of_opt(b, e) { for s in ab.borrow().list.iter() { if s.cd.is_some() { s.set("left", s.icd.into()); } } }
}

/// archetypes.js husk({ hits, delay, stealthy, unblock, key }): a knock-out ⇒ 1 s 重生 ⇒ an N-hit ember for `delay` s ⇒ revive
pub(super) fn husk(hits: f64, delay: f64, stealthy: bool, unblock: bool, key: &'static str) -> Ability { husk_with(hits, delay, stealthy, unblock, key, None) }
pub(super) fn husk_with(hits: f64, delay: f64, stealthy: bool, unblock: bool, key: &'static str, on_husk: Option<Rc<dyn Fn(&mut Battle, UId)>>) -> Ability {
    let revive = move |bt: &mut Battle, e: UId, a: &Rc<Ability>| {
        if !bt.units[e].alive || a.st.borrow().get("state").and_then(|x| x.as_str()) != Some("husk") { return; }
        a.set("state", Value::Null);
        hit_count(bt, e, false, false);
        bt.units[e].base.max_hp = a.getn("max");
        bt.units[e].mark_dirty();
        let _ = bt.units[e].s();
        bt.units[e].hp = bt.units[e].s().max_hp;
        bt.units[e].eprofile.no_attack = a.getb("noAtk");
        bt.remove_buff_key(e, key);
        bt.remove_buff_key(e, &format!("{}:reborn", key));
        bt.units[e].route.pts = None;
        bt.units[e].atk_cd = 0.0;
        set_form(bt, e, "revived");
    };
    let revive = Rc::new(revive);
    Ability { killed: ab_fn(move |_c, bt, e, a| {
        let state = a.st.borrow().get("state").and_then(|x| x.as_str()).map(|s| s.to_string());
        if state.as_deref() == Some("husk") && bt.time < a.getn("rebornUntil") { bt.units[e].hp = bt.units[e].s().max_hp; return true; }
        if state.as_deref() == Some("husk") || !(hits > 0.0) || !(delay > 0.0) { return false; }
        a.set("state", "husk".into());
        a.set("rebornUntil", (bt.time + 1.0).into());
        bt.units[e].unbalance_until = f64::NEG_INFINITY;
        a.set("noAtk", bt.units[e].eprofile.no_attack.into());
        if !a.st.borrow().contains_key("max") { let m = bt.units[e].base.max_hp; a.set("max", m.into()); }
        rebirth_cleanse(bt, e);
        bt.units[e].eprofile.no_attack = true;
        bt.units[e].last_attack_at = f64::NEG_INFINITY;
        set_hits(bt, e, hits);
        hit_count(bt, e, true, false);
        // The Prop mode starts invisible. Releasing the old form's blocker
        // after attaching its successor would create a spurious stealthOff.
        let release_first = enemy_timing::enabled("ember")
            && matches!(bt.units[e].def_id.as_str(), "enemy_1288_duskls" | "enemy_1288_duskls_2");
        if release_first { bt.unblock(e); }
        let mut fl = vec!["disarm"]; if stealthy { fl.push("stealth"); } if unblock { fl.push("unblockable"); }
        let mut bs = BuffSpec::new(key); bs.visible = true; bs.persist = true; bs.flags = Some(Flags::of(&fl)); bt.add_buff(e, bs);
        let mut bs = BuffSpec::new(&format!("{}:reborn", key)); bs.duration = Some(1.0); bs.flags = Some(Flags::of(&["invulnerable", "untargetable", "unblockable", "noMove", "noDisplace"])); bt.add_buff(e, bs);
        if !release_first { bt.unblock(e); }
        bt.units[e].route.pts = None;
        set_form(bt, e, "husk");
        let a1 = a.clone();
        let oh = on_husk.clone();
        bt.after(1.0, Rc::new(move |b2: &mut Battle, _s| { if b2.units[e].alive && a1.st.borrow().get("state").and_then(|x| x.as_str()) == Some("husk") { rebirth_cooldowns(b2, e); if let Some(f) = &oh { f(b2, e); } } }), crate::sim::hooks::Owner::Unit(e), false);
        let (a2, rv) = (a.clone(), revive.clone());
        bt.after(1.0 + delay, Rc::new(move |b2: &mut Battle, _s| rv(b2, e, &a2)), crate::sim::hooks::Owner::Unit(e), false);
        true
    }), ..Default::default() }
}

/// archetypes.js onHitStatus(key, dur, value): a status on every attack hit
pub(super) fn on_hit_status(key: &'static str, dur: Option<f64>) -> Ability {
    Ability { dealt: ab_fn(move |c, bt, e, _a| { if let (Some(d), Some(t)) = (dur, c.target) { if d > 0.0 { bt.apply_status(t, key, crate::sim::status::StatusOpts { duration: Some(d), source: Some(e), ..Default::default() }); } } false }), ..Default::default() }
}

/// archetypes.js runWhenHit(v): the first damage taken → a persistent move speed buff
pub(super) fn run_when_hit(v: f64) -> Ability {
    Ability { taken: ab_fn(move |_c, bt, e, a| {
        if a.getb("on") || !(v > 0.0) { return false; }
        a.set("on", true.into());
        let mut bs = BuffSpec::new("ab:duckRun"); bs.persist = true; bs.mods = Some(vec![("moveMul".into(), 1.0 + v)]); bt.add_buff(e, bs);
        false
    }), ..Default::default() }
}

/// archetypes.js nthAttackPower(n, scale, el, ratio): every nth attack ×scale (and an element rider)
pub(super) fn nth_attack_power(n: f64, scale: f64, el: Option<&'static str>, ratio: f64) -> Ability {
    Ability {
        spawn: spawn_fn(|_bt, _e, a| { a.set("n", 0.into()); a.set("power", false.into()); }),
        before: ab_fn(move |_c, _bt, _e, a| { let p = (a.getn("n") + 1.0) % n == 0.0; a.set("power", p.into()); false }),
        hit_out: ab_fn(move |c, _bt, _e, a| { if let Some(d) = &c.info { if a.getb("power") && d.borrow().is_attack { d.borrow_mut().amount *= scale; } } false }),
        dealt: ab_fn(move |c, bt, e, a| { if let (true, Some(el), Some(t)) = (a.getb("power"), el, c.target) { if ratio > 0.0 { let atk = bt.units[e].s().atk; elem(bt, e, t, el, atk * ratio); } } false }),
        attack: ab_fn(|_c, _bt, _e, a| { let n = a.getn("n") + 1.0; a.set("n", n.into()); false }),
        ..Default::default() }
}

/// archetypes.js faceCrowd: faces the side with more deployed operators (ties keep the facing)
pub(super) fn face_crowd() -> Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>)> {
    Rc::new(|bt: &mut Battle, e: UId, a: &Rc<Ability>| {
        let (mut l, mut r) = (0, 0);
        let ex = bt.units[e].x;
        for u in allies_all(bt) { if bt.units[u].kind != Kind::Op { continue; } let x = bt.units[u].x; if x > ex + 1e-6 { r += 1; } else if x < ex - 1e-6 { l += 1; } }
        if r != l { a.set("facing", (if r > l { 1.0 } else { -1.0 }).into()); }
    })
}

/// archetypes.js artsBarrier(amount, { key, whileUp }): an arts-only barrier (its mods while it holds); `refresh` re-arms it
pub(super) fn arts_barrier(amount: f64, key: &'static str, while_up: Option<Mods>) -> (Ability, Rc<dyn Fn(&mut Battle, UId)>) {
    let left = Rc::new(std::cell::Cell::new(0.0));
    let refresh: Rc<dyn Fn(&mut Battle, UId)> = { let left = left.clone(); Rc::new(move |bt: &mut Battle, e: UId| {
        left.set(amount);
        let mut bs = BuffSpec::new(key); bs.persist = true; bs.visible = true; bs.mods = while_up.clone();
        let l2 = left.clone();
        bs.injury_fn = Some(Rc::new(move |_b2: &mut Battle, ev: &mut crate::sim::attack::InjuryEvent| {
            if ev.typ != "arts" || !(l2.get() > 0.0) { return; }
            let take = crate::jsmath::min(l2.get(), ev.amount);
            l2.set(l2.get() - take);
            ev.amount -= take;
            if l2.get() > 1e-6 { return; }
            l2.set(0.0);
            let bf = ev.buff.clone();
            ev.defer(Rc::new(move |b3: &mut Battle| { b3.remove_buff(e, &bf); }));
        }));
        bt.add_buff(e, bs);
    }) };
    let r2 = refresh.clone();
    (Ability { spawn: spawn_fn(move |bt, e, _a| { if amount > 0.0 { r2(bt, e); } }), ..Default::default() }, refresh)
}

/// archetypes.js pathKeysAhead(e): the tile keys its current move leg crosses (its own tile first), sampled every quarter tile
pub(super) fn path_keys_ahead(b: &Battle, e: UId) -> Vec<i32> {
    let u = &b.units[e];
    let mut keys = vec![crate::jsmath::round(u.y) as i32 * crate::sim::COLS + crate::jsmath::round(u.x) as i32];
    let pts = match &u.route.pts { Some(p) => p.clone(), None => return keys };
    let (mut x, mut y) = (u.x, u.y);
    for i in u.route.pt_idx..pts.len() {
        let p = pts[i];
        let n = crate::jsmath::max(1.0, (crate::detmath::hypot(p.0 - x, p.1 - y) * 4.0).ceil()) as i64;
        for k in 1..=n { let kk = crate::jsmath::round(y + ((p.1 - y) * k as f64) / n as f64) as i32 * crate::sim::COLS + crate::jsmath::round(x + ((p.0 - x) * k as f64) / n as f64) as i32; if !keys.contains(&kk) { keys.push(kk); } }
        x = p.0; y = p.1;
    }
    keys
}

/// archetypes.js freeAllPrisoners(b): every confined enemy is freed
pub(super) fn free_all_prisoners(b: &mut Battle) {
    let alive: Vec<UId> = b.enemies.iter().copied().filter(|&o| b.units[o].alive).collect();
    for o in alive {
        let list = super::ab_of_opt(b, o).map(|ab| ab.borrow().list.clone()).unwrap_or_default();
        for x in list { if let Some(f) = x.liberate.clone() { if !x.getb("free") { f(b, o, &x); } } }
    }
}

/// archetypes.js splashAttack({ scale, meleeScale, unblocked, tiles, radius, noAir, dodge }): unblocked (or always) a splash
/// round its attack's target (tiles: the 3×3 box, else a radius), blocked the melee scale
pub(super) fn splash_attack(scale: f64, melee_scale: f64, unblocked: bool, tiles: i32, radius: f64, no_air: bool, dodge: bool) -> Ability { splash_attack_each(scale, melee_scale, unblocked, tiles, radius, no_air, dodge, None) }
type OnEach = Option<Rc<dyn Fn(&mut Battle, UId, UId)>>;
pub(super) fn splash_attack_each(scale: f64, melee_scale: f64, unblocked: bool, tiles: i32, radius: f64, no_air: bool, dodge: bool, on_each: OnEach) -> Ability {
    let oe2 = on_each.clone();
    Ability {
        dealt: ab_fn(move |c, bt, e, a| { if let (true, Some(f), Some(t)) = (a.getb("splash"), &oe2, c.target) { if bt.units[t].alive { f(bt, e, t); } } false }),
        before: ab_fn(move |_c, bt, e, a| { let sp = !unblocked || bt.units[e].blocked_by.is_none(); a.set("splash", sp.into()); bt.units[e].eprofile.atk_scale = if sp { scale } else { melee_scale }; false }),
        hit_out: ab_fn(move |c, bt, e, a| {
            let t = match c.target { Some(t) => t, None => return false };
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            if !a.getb("splash") || !d.borrow().is_attack { return false; }
            let typ = d.borrow().typ.clone();
            let area = if tiles > 0 { let (r, cc) = (bt.units[t].tile_r, bt.units[t].tile_c); area_allies_in_tiles(bt, e, r, cc, false, tiles) } else { let (x, y) = (bt.units[t].x, bt.units[t].y); area_allies(bt, e, x, y, radius) };
            for u in area {
                if u == t || (no_air && bt.units[u].is_flying()) { continue; }
                let atk = bt.units[e].s().atk;
                if bt.units[u].alive && atk * scale > 0.0 { bt.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: atk * scale, typ: typ.clone(), can_dodge: Some(dodge), is_skill: true, tags: vec!["enemyAbility".into(), "splash".into()], ..Default::default() }); }
                if let Some(f) = &on_each { if bt.units[u].alive { f(bt, e, u); } }
            }
            false
        }), ..Default::default() }
}

/// archetypes.js lowHpBuff(ratio, mods, key): below `ratio` HP once, a persistent buff
pub(super) fn low_hp_buff(ratio: f64, mods: Mods, key: &'static str) -> Ability {
    Ability { taken: ab_fn(move |_c, bt, e, a| {
        if a.getb("on") || !(bt.units[e].hp_ratio() < ratio) { return false; }
        a.set("on", true.into());
        let mut bs = BuffSpec::new(key); bs.mods = Some(mods.clone()); bs.persist = true; bs.visible = true; bt.add_buff(e, bs);
        false
    }), ..Default::default() }
}

/// archetypes.js frontGuard(cut, face): phys / arts damage from allies on its facing side × (1 − cut); `face` turns it
pub(super) fn front_guard(cut: f64, face: Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>)>) -> Ability {
    Ability {
        spawn: spawn_fn(|bt, e, a| { a.set("facing", (-1.0).into()); a.set("px", bt.units[e].x.into()); }),
        tick: tick_fn(move |bt, e, a, _dt| face(bt, e, a)),
        hit_in: ab_fn(move |c, bt, e, a| {
            let s = match c.source { Some(s) if bt.units[s].side == Side::Ally => s, _ => return false };
            let d = match &c.info { Some(d) => d.clone(), None => return false };
            let ty = d.borrow().typ.clone();
            if (ty != "phys" && ty != "arts") || !(cut > 0.0) { return false; }
            if (bt.units[s].x - bt.units[e].x) * a.getn("facing") > 1e-6 { d.borrow_mut().mul *= crate::jsmath::max(0.0, 1.0 - cut); }
            false
        }), ..Default::default() }
}

/// archetypes.js prisoner(ab, { freeAll })
pub(super) fn prisoner(ab: &EnemyAb, free_all: bool) -> Ability {
    let t = |k: &str| ab.t(&[k]).unwrap_or(0.0);
    let times = crate::jsmath::max(1.0, crate::jsmath::round(ab.t(&["confinement.times"]).unwrap_or(4.0)));
    let (c_aspd, c_def) = (t("confinement.attack_speed"), t("confinement.def"));
    let (l_atk, l_dp, l_res, l_hp) = (t("liberty.atk"), t("liberty.def_penetrate"), t("liberty.magic_resistance"), t("liberty.hp_recovery_per_sec"));
    let liberate: AbUnitFn = Rc::new(move |bt: &mut Battle, e: UId, a: &Rc<Ability>| {
        if a.getb("free") || !bt.units[e].alive { return; }
        a.set("free", true.into());
        bt.remove_buff_key(e, "ab:confined");
        let mut bs = BuffSpec::new("ab:liberty"); bs.persist = true; bs.visible = true;
        bs.mods = Some(vec![("atkPct".into(), l_atk), ("defIgnorePct".into(), l_dp), ("resFlat".into(), l_res), ("hpRegen".into(), l_hp)]);
        bt.add_buff(e, bs);
        set_form(bt, e, "liberty");
        if free_all && !bt.mem.contains_key("enemies:freedAll") {
            // "第一次解放时同时解放全场敌人"
            bt.mem.insert("enemies:freedAll".into(), true.into());
            let alive: Vec<UId> = bt.enemies.iter().copied().filter(|&o| bt.units[o].alive).collect();
            for o in alive {
                let list = super::ab_of_opt(bt, o).map(|ab| ab.borrow().list.clone()).unwrap_or_default();
                for x in list { if let Some(f) = x.liberate.clone() { if !x.getb("free") { f(bt, o, &x); } } }
            }
        }
    });
    let lib2 = liberate.clone();
    Ability {
        liberate: Some(liberate),
        spawn: spawn_fn(move |bt, e, a| {
            a.set("n", 0.into()); a.set("free", false.into());
            let mut bs = BuffSpec::new("ab:confined"); bs.persist = true; bs.visible = true;
            bs.mods = Some(vec![("aspd".into(), c_aspd), ("defFlat".into(), c_def)]);
            bt.add_buff(e, bs);
        }),
        before: ab_fn(move |_c, bt, e, a| {
            if a.getb("free") { return false; }
            let n = a.getn("n") + 1.0; a.set("n", n.into());
            if n >= times { lib2(bt, e, a); } else if n == times - 1.0 { set_form(bt, e, "warning"); }
            false
        }),
        ..Default::default()
    }
}

/// archetypes.js blockWeight(n)
pub(super) fn block_weight(n: f64) -> Ability { Ability { spawn: spawn_fn(move |bt, e, _a| { bt.units[e].block_weight = n; }), ..Default::default() } }
/// archetypes.js ep(el, ratio): element damage on every attack hit
pub(super) fn ep(el: &'static str, ratio: f64) -> Ability {
    Ability { dealt: ab_fn(move |c, bt, e, _a| { if ratio > 0.0 { if let Some(t) = c.target { let atk = bt.units[e].s().atk; elem(bt, e, t, el, atk * ratio); } } false }), ..Default::default() }
}

/// archetypes.js nthAttackStatus(n, key, dur, sil)
/// (upstream 2642b104), for a silenceable one (sil: 粉碎攻坚手 / 组长 and 码头水手 / 水手长's stuncombat): the
/// ability is no longer switched off by silence — attacks keep charging the count while silenced, the count stops at the
/// trigger (n − 1) and waits, and the first attack after the silence ends fires the status (then the count restarts at 0).
pub(super) fn nth_attack_status(n: f64, key: &'static str, dur: f64, sil: bool) -> Ability {
    if sil {
        return Ability { sil: false,
            spawn: spawn_fn(|_bt, _e, a| a.set("n", 0.0.into())),
            attack: ab_fn(move |c, bt, e, a| {
                let cnt = a.getn("n");
                if cnt < n - 1.0 { a.set("n", (cnt + 1.0).into()); return false; }
                if bt.units[e].s().flags.has("silence") { return false; }
                a.set("n", 0.0.into());
                nth_status_fire(c, bt, e, key, dur);
                false
            }),
            ..Default::default() };
    }
    Ability { sil,
        spawn: spawn_fn(|_bt, _e, a| a.set("n", 0.0.into())),
        attack: ab_fn(move |c, bt, e, a| {
            let k = a.getn("n") + 1.0; a.set("n", k.into());
            if k % n != 0.0 { return false; }
            nth_status_fire(c, bt, e, key, dur);
            false
        }),
        ..Default::default() }
}

/// nthAttackStatus's trigger: the status on every attacked target still alive and on the deployment it was attacked on
fn nth_status_fire(c: &mut Ctx, bt: &mut Battle, e: UId, key: &'static str, dur: f64) {
    let deps = c.extra.get("targetDeployments").and_then(|x| x.as_array()).cloned();
    for t in c.targets.clone() {
        let moved = deps.as_ref().map(|d| d.iter().find(|p| p[0].as_u64() == Some(t as u64)).and_then(|p| p[1].as_u64()) != Some(bt.units[t].deploy_seq)).unwrap_or(false);
        if !bt.units[t].alive || !(dur > 0.0) || moved { continue; }
        bt.apply_status(t, key, crate::sim::status::StatusOpts { duration: Some(dur), source: Some(e), ..Default::default() });
    }
}

/// archetypes.js allyAura(r, key, mods): a visible timed buff on every ally within r (隐匿 ones included)
pub(super) fn ally_aura(r: f64, key: &'static str, mods: Mods) -> Ability {
    Ability { sil: true, iv: 0.5, tick: tick_fn(move |bt, e, _a, _dt| {
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        for u in bt.allies_in_radius(x, y, r, None, false) { let mut bs = BuffSpec::new(key); bs.duration = Some(0.6); bs.refresh = Some(Refresh::Replace); bs.mods = Some(mods.clone()); bs.visible = true; bt.add_buff(u, bs); }
    }), ..Default::default() }
}

/// archetypes.js maxTargets(n)
pub(super) fn max_targets(n: f64) -> Ability { Ability { spawn: spawn_fn(move |bt, e, _a| { if n > 1.0 { bt.units[e].eprofile.max_targets = n; } }), ..Default::default() } }
/// archetypes.js dmgZone(b, src, x, y, r, life, iv, amount, type, kind): `amount` per tick to the allies areaAllies picks
/// (src None: a sourceless zone)
pub fn dmg_zone(b: &mut Battle, src: Option<UId>, x: f64, y: f64, r: f64, life: f64, iv: f64, amount: f64, typ: &'static str, kind: &'static str) { dmg_zone_air(b, src, x, y, r, life, iv, amount, typ, kind, false) }
/// dmgZone(…, { noAir }): a flying ally standing in it is skipped
pub fn dmg_zone_air(b: &mut Battle, src: Option<UId>, x: f64, y: f64, r: f64, life: f64, iv: f64, amount: f64, typ: &'static str, kind: &'static str, no_air: bool) {
    zone(b, x, y, r, life, iv, Rc::new(move |bt: &mut Battle, units: Vec<UId>| {
        for u in units {
            if !bt.units[u].alive || !(amount > 0.0) { continue; }
            bt.deal_damage(src, u, crate::sim::attack::DmgOpts { amount, typ: typ.into(), can_dodge: Some(false), is_skill: true, tags: vec!["enemyAbility".into(), kind.into()], ..Default::default() });
        }
    }), Some(Rc::new(move |bt: &mut Battle, zx: f64, zy: f64, zr: f64| {
        let list = bt.allies_in_radius(zx, zy, zr, None, false);
        let l: Vec<UId> = list.into_iter().filter(|&a| aura_selectable(bt, a) && !(bt.units[a].s().flags.has("liftoff") && bt.evades_ground(src, a))).collect();
        l.into_iter().filter(|&a| !(no_air && bt.units[a].is_flying())).collect()
    })));
}

/// archetypes.js pollution(b, src, x, y, r, life, low, high): 【污染秽蚀】 true damage per second (ground low, else high)
pub fn pollution(b: &mut Battle, src: UId, x: f64, y: f64, r: f64, life: f64, low: f64, high: f64) {
    zone(b, x, y, r, life, 1.0, Rc::new(move |bt: &mut Battle, units: Vec<UId>| {
        for u in units {
            let v = if bt.units[u].ground { low } else { high };
            let at = bt.units[u].mem.get("pollutedAt").and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY);
            if !(v > 0.0) || bt.time - at < 1.0 - 1e-6 { continue; }
            bt.units[u].mem.insert("pollutedAt".into(), bt.time.into());
            hurt_with(bt, src, u, v, "true", true, &["pollution"]);
        }
    }), None);
}

/// archetypes.js kitPolluted(ab): death → 【污染秽蚀】 zone
pub(super) fn polluted(ab: &EnemyAb) -> Ability {
    let (r, life, low, high) = (ab.t(&["PollutedDie.projectile_range"]).unwrap_or(1.0), ab.t(&["PollutedDie.projectile_life_time"]).unwrap_or(0.0), ab.t(&["PollutedDie.polluted_damage_low"]).unwrap_or(0.0), ab.t(&["PollutedDie.polluted_damage_high"]).unwrap_or(0.0));
    Ability { sil: true, death: ab_fn(move |c, bt, e, _a| { if c.reason.as_deref() == Some("killed") { let (x, y) = (bt.units[e].x, bt.units[e].y); pollution(bt, e, x, y, r, life, low, high); } false }), ..Default::default() }
}

/// archetypes.js skill(s, fire, { cond, sil }): a cooldown ability (cd / icd from the skill table)
pub(crate) fn cd_skill(s: Option<&Value>, fire: AbUnitFn, sil: bool, cond: Option<Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool>>) -> Option<Ability> {
    let s = s?;
    Some(Ability { sil, cd: Some(sknum(Some(s), "cd")), icd: sknum(Some(s), "icd"), fire: Some(fire), cond, pr: sknum(Some(s), "pr"), ..Default::default() })
}

/// regulation.js timed(sk, fire, { sil }): spEvery when only an SP cost, else a cooldown skill
pub(crate) fn timed(s: Option<&Value>, fire: AbUnitFn, sil: bool) -> Option<Ability> { timed_c(s, fire, sil, None) }
/// timed(sk, fire, { sil, cond })
pub(crate) fn timed_c(s: Option<&Value>, fire: AbUnitFn, sil: bool, cond: Option<Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool>>) -> Option<Ability> {
    let sv = s?;
    let (sp, cd) = (sknum(Some(sv), "sp"), sknum(Some(sv), "cd"));
    if sp > 0.0 && !(cd > 0.0) {
        return Some(Ability { tick: tick_fn(move |bt, e, a, dt| {
            if !can_cast(bt, e, sil) { return; }
            let acc = a.getn("spacc") + dt; a.set("spacc", acc.into());
            if acc + 1e-9 < sp { return; }
            a.set("spacc", 0.0.into());
            fire(bt, e, a);
        }), sil, ..Default::default() });
    }
    if cd > 0.0 { return cd_skill(s, fire, sil, cond); }
    None
}

/// archetypes.js reborn({ dur }): the first knock-out ⇒ a `dur` s 重生 (invulnerable, untargetable, stunned) ⇒ form2 at full HP
pub(super) fn reborn(dur: f64) -> Ability { reborn_with(dur, None, None) }
pub(super) fn reborn_with(dur: f64, on_ko: RebornCb, on_reborn: RebornCb) -> Ability { reborn_inv(dur, 0.0, on_ko, on_reborn) }
type RebornCb = Option<Rc<dyn Fn(&mut Battle, UId)>>;
/// archetypes.js reborn({ dur, onKo, onReborn }) (hpRatio 1, no invincibility, no `during`)
pub(super) fn reborn_inv(dur: f64, invincible: f64, on_ko: RebornCb, on_reborn: RebornCb) -> Ability { reborn_full(dur, 1.0, invincible, on_ko, on_reborn) }
pub(super) fn reborn_full(dur: f64, hp_ratio: f64, invincible: f64, on_ko: RebornCb, on_reborn: RebornCb) -> Ability { reborn_all(dur, hp_ratio, invincible, false, on_ko, on_reborn) }
pub(super) fn reborn_all(dur: f64, hp_ratio: f64, invincible: f64, inv_untargetable: bool, on_ko: RebornCb, on_reborn: RebornCb) -> Ability { reborn_x(dur, hp_ratio, invincible, inv_untargetable, on_ko, None, on_reborn) }
/// reborn({ …, during }): `during(b, e, t)` every tick of the 重生 (t = seconds since the knock-out)
pub(super) fn reborn_x(dur: f64, hp_ratio: f64, invincible: f64, inv_untargetable: bool, on_ko: RebornCb, during: Option<Rc<dyn Fn(&mut Battle, UId, f64)>>, on_reborn: RebornCb) -> Ability {
    const KEY: &str = "ab:reborn";
    let finish: Rc<dyn Fn(&mut Battle, UId, &Ability)> = Rc::new(move |bt: &mut Battle, e: UId, a: &Ability| {
        if !bt.units[e].alive || a.st.borrow().get("state").and_then(|x| x.as_str()) != Some("reborn") { return; }
        a.set("state", "form2".into());
        bt.remove_buff_key(e, KEY);
        bt.units[e].eprofile.no_attack = a.getb("noAtk");
        if let Some(f) = &on_reborn { let f = f.clone(); bt.safe("enemies:onReborn", |b2| f(b2, e)); }
        let mh = bt.units[e].s().max_hp; bt.units[e].hp = crate::jsmath::max(1.0, mh * crate::jsmath::max(0.0, crate::jsmath::min(1.0, hp_ratio)));
        if invincible > 0.0 { let mut bs = BuffSpec::new("ab:reborn:inv"); bs.duration = Some(invincible); bs.visible = true; bs.flags = Some(if inv_untargetable { Flags::of(&["invulnerable", "untargetable"]) } else { Flags::of(&["invulnerable"]) }); bt.add_buff(e, bs); }
        bt.units[e].route.pts = None;
        bt.units[e].atk_cd = 0.0;
        rebirth_cooldowns(bt, e);
        set_form(bt, e, "form2");
    });
    Ability { killed: ab_fn(move |_c, bt, e, a| {
        if a.st.borrow().get("state").map(|x| !x.is_null()).unwrap_or(false) { return false; }
        a.set("state", "reborn".into());
        a.set("t0", bt.time.into());
        a.set("noAtk", bt.units[e].eprofile.no_attack.into());
        bt.units[e].unbalance_until = f64::NEG_INFINITY;
        rebirth_cleanse(bt, e);
        let mh = bt.units[e].s().max_hp; bt.units[e].hp = crate::jsmath::min(1.0, mh);
        if let Some(f) = &on_ko { let f = f.clone(); bt.safe("enemies:onKo", |b2| f(b2, e)); }
        if !(dur > 0.0) { finish(bt, e, a); return true; }
        bt.units[e].eprofile.no_attack = true;
        let mut bs = BuffSpec::new(KEY); bs.duration = Some(dur); bs.visible = true; bs.persist = true;
        bs.flags = Some(Flags::of(&["invulnerable", "untargetable", "unblockable", "noMove", "stun"]));
        if let Some(d) = during.clone() {
            let a3 = a.clone();
            bs.on_tick = Some(Rc::new(move |b2: &mut Battle, _u: UId, _b: &BuffRef, _dt: f64| { let t = b2.time - a3.getn("t0"); d(b2, e, t); }));
        }
        let (f2, a2) = (finish.clone(), a.clone());
        bs.on_expire = Some(Rc::new(move |b2: &mut Battle, _u: UId, _b: &BuffRef, _dt: f64| f2(b2, e, &a2)));
        bt.add_buff(e, bs);
        set_form(bt, e, "reborn");
        true
    }), ..Default::default() }
}

/// archetypes.js noAirTargets(): e.profile.canTarget = not flying
pub(super) fn no_air_targets() -> Ability { Ability { spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_canTarget".into(), "noFly".into()); }), ..Default::default() } }
/// archetypes.js bleed(ab): its hits make the target bleed (arts per second)
pub(super) fn bleed(ab: &EnemyAb) -> Ability {
    let (dmg, dur) = (ab.t(&["Bleeding.attack@bleeding_damage"]).unwrap_or(0.0), ab.t(&["Bleeding.attack@duration"]).unwrap_or(0.0));
    Ability { dealt: ab_fn(move |c, bt, e, _a| {
        if !(dmg > 0.0 && dur > 0.0) { return false; }
        let t = match c.target { Some(t) => t, None => return false };
        let mut bs = BuffSpec::new("ab:bleed"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Replace); bs.interval = 1.0; bs.visible = true;
        bs.on_tick = Some(Rc::new(move |b2: &mut Battle, u: UId, _b: &BuffRef, _dt: f64| { b2.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: dmg, typ: "arts".into(), can_dodge: Some(false), ignore_select: true, tags: vec!["enemyAbility".into(), "bleed".into()], ..Default::default() }); }));
        bt.add_buff(t, bs);
        false
    }), ..Default::default() }
}

/// archetypes.js blinkForward(b, e, dist): blink past the blocker along the path
pub(crate) fn blink_forward(b: &mut Battle, e: UId, dist: f64) -> Option<(f64, f64)> {
    if unbalanced_now(b, e) { return None; }
    let from = (b.units[e].x, b.units[e].y);
    let mut left = dist;
    let pts = b.units[e].route.pts.clone();
    let pi = b.units[e].route.pt_idx;
    if let Some(p) = pts.filter(|p| pi < p.len()) {
        let mut i = pi;
        while left > 1e-9 && i < p.len() {
            let q = p[i];
            let d = crate::detmath::hypot(q.0 - b.units[e].x, q.1 - b.units[e].y);
            if d <= left { b.units[e].x = q.0; b.units[e].y = q.1; left -= d; i += 1; } else { step_toward(b, e, q.0, q.1, left); left = 0.0; }
        }
    } else if let Some(l) = b.units[e].route.legs.get(b.units[e].route.leg_idx).cloned() {
        if l.t == "move" || l.t == "appear" { step_toward(b, e, l.c, l.r, dist); }
    }
    let (r, c) = (crate::jsmath::round(b.units[e].y) as i32, crate::jsmath::round(b.units[e].x) as i32);
    if !b.grid.ground_passable(r, c, false) && b.units[e].motion != "FLY" { b.units[e].x = from.0; b.units[e].y = from.1; return None; }
    let mut bs = BuffSpec::new("ab:blink"); bs.duration = Some(1.0); bs.flags = Some(Flags::of(&["invulnerable", "unblockable"])); b.add_buff(e, bs);
    b.units[e].route.pts = None;
    Some(from)
}

/// archetypes.js statue(ab): melee when blocked; the first knock-out ⇒ an unblockable statue for `dur` s ⇒ an arts flyer
pub(super) fn statue(ab: &EnemyAb) -> Ability {
    let dur = ab.t(&["stone.duration"]).unwrap_or(0.0);
    let (d, r) = (ab.t(&["stone.def"]).unwrap_or(0.0), ab.t(&["stone.magic_resistance"]).unwrap_or(0.0));
    Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].mem.insert("_profileMelee".into(), true.into()); }),
        killed: ab_fn(move |_c, bt, e, a| {
            if a.getb("done") || !(dur > 0.0) { return false; }
            a.set("done", true.into());
            let no_atk = bt.units[e].eprofile.no_attack;
            rebirth_cleanse(bt, e);
            rebirth_cooldowns(bt, e);
            bt.units[e].eprofile.no_attack = true;
            let mh = bt.units[e].s().max_hp; bt.units[e].hp = mh;
            if let Some(x) = super::ab_of_opt(bt, e) { let mut x = x.borrow_mut(); let mut im = x.immune.clone().unwrap_or_default(); if !im.iter().any(|s| s == "levitate") { im.push("levitate".into()); } x.immune = Some(im); }
            set_form(bt, e, "stone");
            let mut bs = BuffSpec::new("ab:stone"); bs.duration = Some(dur); bs.visible = true; bs.flags = Some(Flags::of(&["noMove", "selfBound", "unblockable", "noDisplace"]));
            bs.mods = Some(vec![("defFlat".into(), d), ("resFlat".into(), r)]);
            bs.on_expire = Some(Rc::new(move |b2: &mut Battle, _u: UId, _b: &BuffRef, _dt: f64| {
                if !b2.units[e].alive { return; }
                b2.units[e].motion = "FLY".into();
                b2.units[e].eprofile.no_attack = no_atk;
                b2.units[e].mem.insert("_profileMelee".into(), false.into());
                b2.units[e].eprofile.dmg_type = Some("arts".into());
                b2.units[e].mem.insert("_canTarget".into(), "noFly".into());
                let mut bs = BuffSpec::new("ab:flight"); bs.persist = true; bs.flags = Some(Flags::of(&["noDisplace"])); b2.add_buff(e, bs);
                b2.units[e].route.pts = None;
                set_form(b2, e, "fly");
            }));
            bt.add_buff(e, bs);
            true
        }), ..Default::default() }
}

/// archetypes.js resist(immune): 抵抗 from the spawn (+ status immunities)
pub(super) fn resist_ab(ab: &EnemyAb, immune: &'static [&'static str]) -> Ability {
    let v = -ab.t(&["Buff.one_minus_status_resistance"]).unwrap_or(-0.5);
    let val = if v > 0.0 { crate::jsmath::min(1.0, v) } else { 0.5 };
    Ability { spawn: spawn_fn(move |bt, e, _a| {
        bt.apply_status(e, "resist", crate::sim::status::StatusOpts { source: Some(e), value: Some(val), ..Default::default() });
        if !immune.is_empty() { if let Some(x) = super::ab_of_opt(bt, e) { let mut x = x.borrow_mut(); let mut im = x.immune.clone().unwrap_or_default(); for k in immune { if !im.iter().any(|s| s == k) { im.push(k.to_string()); } } x.immune = Some(im); } }
    }), ..Default::default() }
}
