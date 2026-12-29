//! server/sim/content/garrisons/battle.js. Ordinary triggers, layer readers and hit modifiers.
use super::regulation::{grant_bond_range, in_garrison_range, on_keys, run_child};
use super::{active_unit_bonds, bs, garrison_rec, ids, num, on_field, tier_of, It};
use crate::sim::content::bonds;
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffSpec, Kind, Mods, Refresh, Side, UId};
use crate::sim::Battle;
use std::cell::Cell;
use std::rc::Rc;

fn row_mates(b: &Battle, u: UId) -> usize { let (o, r) = (b.units[u].owner_id.clone(), b.units[u].tile_r); b.ally_units.iter().filter(|&&a| b.units[a].kind == Kind::Op && b.units[a].owner_id == o && on_field(b, a) && b.units[a].tile_r == r).count() }

fn condition_met(b: &Battle, it: &It) -> bool {
    let need = num(it.bb.get("check_count"), 0.0);
    match bs(it, "conditionkey") {
        Some("character_same_row") => row_mates(b, it.unit) as f64 >= need,
        Some("character_same_col") => { let (o, c) = (b.units[it.unit].owner_id.clone(), b.units[it.unit].tile_c); b.ally_units.iter().filter(|&&a| b.units[a].kind == Kind::Op && b.units[a].owner_id == o && on_field(b, a) && b.units[a].tile_c == c).count() as f64 >= need }
        _ => true,
    }
}
/// battle.js fireGain(battle, it)
fn fire_gain(b: &mut Battle, it: &It) -> f64 {
    if bs(it, "garrison_type") == Some("garrison_trigger_buff") { if !condition_met(b, it) { return 0.0; } run_child(b, it); return 0.0; }
    if !condition_met(b, it) { return 0.0; }
    let pid = b.units[it.unit].owner_id.clone().unwrap_or_default();
    let bonds = match bs(it, "bond_type") { Some("bond_self") => active_unit_bonds(b, it.unit), Some("bond_actived_maxstack") => bonds::top_active_bond(b, &pid).into_iter().collect(), _ => ids(bs(it, "bond_id")) };
    if bonds.is_empty() { return 0.0; }
    let mut n = match bs(it, "bond_add_type") {
        Some("by_charcount_samerow") => row_mates(b, it.unit) as f64 * num(it.bb.get("bond_add_count_multi"), num(it.bb.get("bond_add_count"), 1.0)),
        Some("by_charlevel") => tier_of(b, it.unit) * num(it.bb.get("bond_add_count"), 1.0),
        _ => num(it.bb.get("bond_add_count"), 0.0),
    };
    let whole = bs(it, "bond_type") == Some("bond_actived_maxstack") && it.cap.get().value().is_finite();
    if whole { n = crate::jsmath::min(n.floor(), crate::jsmath::max(0.0, it.cap.get().value().floor() - it.whole_used.get())); if !(n > 0.0) { return 0.0; } }
    let added = bonds::gain_layers(b, &pid, &bonds, n, true, Some(it.unit), "garrison", if whole { f64::INFINITY } else { it.cap.get().value() }, if whole { None } else { Some(&it.cap_key) });
    if whole && added > 0.0 { it.whole_used.set(it.whole_used.get() + n); }
    added
}
/// stepsOf(battle, it): floor(Σ layers of the listed active bonds / divide_num)
fn steps_of(b: &Battle, it: &It) -> f64 {
    let div = crate::jsmath::max(1.0, num(it.bb.get("divide_num"), 1.0));
    let pid = b.units[it.unit].owner_id.clone().unwrap_or_default();
    let mut sum = 0.0;
    for bd in ids(bs(it, "bond_id")) { if bonds::bond_active(b, &pid, &bd) { sum += bonds::bond_layers(b, &pid, &bd); } }
    (sum / div).floor()
}
fn apply_reader(b: &mut Battle, it: &It) {
    let k = steps_of(b, it);
    if k == it.k.get() { return; }
    it.k.set(k);
    let key = format!("gar:{}", it.gid);
    if it.key == "act2autochess_gar_eff_attrByBond_add_onstart" {
        let tl = b.units[it.unit].find_buff(&key).map(|x| x.borrow().time_left);
        if let Some(tl) = tl { if tl > 0.0 { onstart_buff(b, it, tl); } }
        return;
    }
    if it.key != "act1autochess_gar_eff_attrByBond" { todo!("garrison reader {}", it.key); }
    if k > 0.0 {
        let n = |x: &str| num(it.bb.get(x), 0.0);
        let mut m = bonds::direct_mods(n("atk") * k, n("def") * k, n("max_hp") * k);
        if n("attack_speed") != 0.0 { m.push(("aspd".into(), n("attack_speed") * k)); }
        if n("hp_recovery_per_sec") != 0.0 { m.push(("hpRegen".into(), n("hp_recovery_per_sec") * k)); }
        if n("sp_recovery_per_sec") != 0.0 { m.push(("spRecoveryFlat".into(), n("sp_recovery_per_sec") * k)); }
        passive_buff(b, it.unit, &key, m);
    } else { b.remove_buff_key(it.unit, &key); }
}
/// battle.js onstartBuff(battle, it, duration): ATK / HP flat per step for `duration` s (replace)
fn onstart_buff(b: &mut Battle, it: &It, duration: f64) {
    let k = crate::jsmath::max(0.0, it.k.get());
    let key = format!("gar:{}", it.gid);
    if !(k > 0.0) || !(duration > 0.0) { b.remove_buff_key(it.unit, &key); return; }
    let mut bs = BuffSpec::new(&key); bs.duration = Some(duration); bs.refresh = Some(Refresh::Replace);
    bs.mods = Some(vec![("atkFlat".into(), num(it.bb.get("atk"), 0.0) * k), ("hpFlat".into(), num(it.bb.get("max_hp"), 0.0) * k)]);
    b.add_buff(it.unit, bs);
}

pub(super) fn in_sleep_stun_range(b: &Battle, it: &It, target: UId) -> bool {
    // x-4 covers all nine tiles. Excluding the operator itself must not
    // cut a hole in the enemy hit area when a spring overlaps the carrier.
    if bs(it, "range_id") == Some("x-4") && b.units[target].side == Side::Enemy {
        let u = &b.units[it.unit];
        if b.body_in_range_tile(target, u.tile_r, u.tile_c) { return true; }
    }
    in_garrison_range(b, it, target)
}

/// battle.js farToothGrants() on version data: the garrison ids 远牙's (char_430_fartth) own traits grant (bbStr.give_garrison_id)
fn far_tooth_grants(b: &Battle) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let chess = match b.data.raw.get("chess").and_then(|x| x.as_object()) { Some(c) => c, None => return out };
    for c in chess.values() {
        if c.get("charId").and_then(|x| x.as_str()) != Some("char_430_fartth") { continue; }
        let gids = c.get("raw").and_then(|r| r.get("garrisonIds")).or(c.get("garrisonIds")).and_then(|x| x.as_array()).cloned().unwrap_or_default();
        for gid in gids.iter().filter_map(|x| x.as_str()) {
            if let Some(give) = garrison_rec(b, gid).and_then(|g| g.get("bbStr").and_then(|s| s.get("give_garrison_id")).and_then(|x| x.as_str()).map(|s| s.to_string())) {
                if !give.is_empty() && !out.contains(&give) { out.push(give); }
            }
        }
    }
    out
}

fn passive_buff(b: &mut Battle, u: UId, key: &str, mods: Mods) {
    let mut bs = BuffSpec::new(key); bs.mods = Some(mods); bs.persist = true; bs.allow_dead = true; bs.refresh = Some(Refresh::Replace);
    b.add_buff(u, bs);
}

pub(super) fn gain_buff(b: &mut Battle, list: Vec<Rc<It>>) {
    for it in list {
        let mut m: Mods = vec![];
        if num(it.bb.get("atk"), 0.0) > 0.0 { m.push(("atkMul".into(), num(it.bb.get("atk"), 0.0))); }
        if num(it.bb.get("max_hp"), 0.0) > 0.0 { m.push(("hpMul".into(), num(it.bb.get("max_hp"), 0.0))); }
        if num(it.bb.get("def"), 0.0) > 0.0 { m.push(("defMul".into(), num(it.bb.get("def"), 0.0))); }
        passive_buff(b, it.unit, &format!("gar:{}", it.gid), m);
    }
}

pub(super) fn global_buff(b: &mut Battle, list: Vec<Rc<It>>) {
    for it in list {
        let mut m: Mods = vec![];
        let sp = num(it.bb.get("sp_recovery_per_sec"), 0.0); if sp != 0.0 { m.push(("spRecoveryFlat".into(), sp)); }
        let (atk, hp) = (num(it.bb.get("atk"), 0.0), num(it.bb.get("max_hp"), 0.0));
        m.extend(bonds::direct_mods(atk, 0.0, hp));
        let a = num(it.bb.get("attack_speed"), 0.0); if a != 0.0 { m.push(("aspd".into(), a)); }
        passive_buff(b, it.unit, &format!("gar:{}", it.gid), m);
    }
}

pub(super) fn use_skill(b: &mut Battle, list: Vec<Rc<It>>) {
    b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        for it in list.iter().filter(|it| it.unit == u) { fire_gain(bt, it); }
    }), 0.0, Owner::None, false);
}

pub(super) fn self_kill_enemy(b: &mut Battle, list: Vec<Rc<It>>) {
    b.on("kill", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let (k, v) = match (c.killer, c.victim) { (Some(k), Some(v)) => (k, v), _ => return };
        for it in list.iter().filter(|it| it.unit == k) {
            let allies = it.desc.contains("我方干员");
            if !(bt.units[v].side == Side::Enemy || (allies && bt.units[v].side == Side::Ally && bt.units[v].kind == Kind::Op)) { continue; }
            it.cnt.set(it.cnt.get() + 1.0);
            if it.cnt.get() % crate::jsmath::max(1.0, num(it.bb.get("check_cnt"), 1.0)) == 0.0 { fire_gain(bt, it); }
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn self_dead(b: &mut Battle, list: Vec<Rc<It>>) {
    // 归溟幽灵鲨 says 替身; 风丸 (garrison_124) says 傀儡
    let swaps: Vec<Rc<It>> = list.iter().filter(|it| it.desc.contains("替身") || it.desc.contains("傀儡")).cloned().collect();
    b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        if c.reason.as_deref() != Some("killed") { return; }
        let u = match c.unit { Some(u) => u, None => return };
        for it in list.iter().filter(|it| it.unit == u) { fire_gain(bt, it); }
    }), 0.0, Owner::None, false);
    // texts with 替身 / 傀儡: also every 替身 ⇄ 本体 switch (the dollkeeper's trait.doll, read every tick)
    if !swaps.is_empty() {
        let seen: Rc<std::cell::RefCell<Vec<bool>>> = Rc::new(std::cell::RefCell::new(vec![false; swaps.len()]));
        b.on("tick", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
            for (i, it) in swaps.iter().enumerate() {
                let u = it.unit;
                let doll = crate::jsv::truthy(bt.units[u].mem.get(crate::sim::professions::TRAIT_DOLL));
                if doll == seen.borrow()[i] { continue; }
                seen.borrow_mut()[i] = doll;
                if bt.units[u].alive && bt.units[u].deployed { fire_gain(bt, it); }
            }
        }), 0.0, Owner::None, false);
    }
}

pub(super) fn on_start(b: &mut Battle, list: Vec<Rc<It>>) {
    // every deploy of the carrier (byUnit: its rows in list order); 远牙's granted trait also on each
    // 替身 ⇄ 本体 switch (dollSwap) — the grants of its own traits (farToothGrants, version data: by charId)
    let granted = far_tooth_grants(b);
    let far: Vec<Rc<It>> = list.iter().filter(|it| granted.contains(&it.gid)).cloned().collect();
    b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        for it in list.iter().filter(|it| it.unit == u) { fire_gain(bt, it); }
    }), 0.0, Owner::None, false);
    if !far.is_empty() {
        b.on("dollSwap", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let u = match c.unit { Some(u) => u, None => return };
            for it in far.iter().filter(|it| it.unit == u) { fire_gain(bt, it); }
        }), 0.0, Owner::None, false);
    }
}

pub(super) fn sleep_stun_in_range(b: &mut Battle, list: Vec<Rc<It>>) {
    b.on("statusApplied", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let t = match c.target { Some(t) => t, None => return };
        let st = c.status.as_deref().unwrap_or("");
        if (st != "sleep" && st != "stun") || !c.entered { return; }
        if !(bt.units[t].side == Side::Enemy || (bt.units[t].side == Side::Ally && bt.units[t].kind == Kind::Op)) { return; }
        for it in list.iter() {
            if !on_field(bt, it.unit) { continue; }
            let allin = bs(it, "bond_type") == Some("bond_allinrange");
            if bs(it, "range_id").map(|x| !x.is_empty()).unwrap_or(false) || allin {
                if !in_sleep_stun_range(bt, it, t) { continue; }
                if allin { grant_bond_range(bt, it); } else { fire_gain(bt, it); }
            } else if { let k = bt.units[it.unit].range_keys.clone(); on_keys(bt, t, &k) } { fire_gain(bt, it); }
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn enemy_status_in_range(b: &mut Battle, list: Vec<Rc<It>>, heal: bool) {
    // AB_FLAG_STATUS: 16 → freeze, 33 → fear (else freeze); entering the status: only a new entry (ctx.entered)
    let flag = |it: &It| if num(it.bb.get("check_ab_flag"), 16.0) == 33.0 { "fear" } else { "freeze" };
    b.on("statusApplied", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let t = match c.target { Some(t) => t, None => return };
        let st = c.status.clone().unwrap_or_default();
        if !c.entered || bt.units[t].side != Side::Enemy { return; }
        for it in list.iter() {
            if st != flag(it) || !on_field(bt, it.unit) { continue; }
            if { let k = bt.units[it.unit].range_keys.clone(); !on_keys(bt, t, &k) } { continue; }
            if heal {
                let (u, ratio) = (it.unit, num(it.bb.get("hp_ratio"), 0.0));
                for i in 0..3 { bt.after(i as f64, Rc::new(move |b2: &mut Battle, _s| { if on_field(b2, u) { let mh = b2.units[u].s().max_hp; b2.heal(u, u, mh * ratio, crate::sim::attack::HealOpts::default()); } }), Owner::None, false); }
            } else if bt.rng.next() < num(it.bb.get("prob"), 1.0) { fire_gain(bt, it); }
        }
    }), 0.0, Owner::None, false);
}

pub(super) fn install_readers(b: &mut Battle, all: &[Rc<It>]) {
    // (READERS order: attrByBond, respawnTimeByBond (todo), attrByBond_add_onstart, ab_damageScaleByBond (todo))
    let mut readers: Vec<Rc<It>> = all.iter().filter(|it| it.key == "act1autochess_gar_eff_attrByBond").cloned().collect();
    readers.extend(all.iter().filter(|it| it.key == "act2autochess_gar_eff_attrByBond_add_onstart").cloned());
    let onstart: Vec<Rc<It>> = all.iter().filter(|it| it.key == "act2autochess_gar_eff_attrByBond_add_onstart").cloned().collect();
    if !readers.is_empty() {
        let recompute = Rc::new(move |bt: &mut Battle| { for it in readers.iter() { apply_reader(bt, it); } });
        recompute(b);
        let pending = Rc::new(Cell::new(false));
        b.on("bondLayersChanged", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
            if pending.get() { return; }
            pending.set(true);
            let (p2, r2) = (pending.clone(), recompute.clone());
            bt.after(0.0, Rc::new(move |b2: &mut Battle, _s| { p2.set(false); r2(b2); }), Owner::None, false);
        }), 0.0, Owner::None, false);
        if !onstart.is_empty() {
            // byUnit(onstart): every deploy of a carrier re-reads its steps and grants the timed buff
            b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
                let u = match c.unit { Some(u) => u, None => return };
                for it in onstart.iter().filter(|it| it.unit == u) { it.k.set(steps_of(bt, it)); onstart_buff(bt, it, num(it.bb.get("duration"), 0.0)); }
            }), 0.0, Owner::None, false);
        }
    }
}

pub(super) fn install_hit_mods(b: &mut Battle, all: &[Rc<It>]) {
    let chaos: Vec<UId> = all.iter().filter(|it| it.key == "act1autochess_gar_eff_chaos").map(|it| it.unit).collect();
    if !chaos.is_empty() {
        b.on("damageCalculate", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let (s, t) = match (c.source, c.target) { (Some(s), Some(t)) => (s, t), _ => return };
            if !chaos.contains(&s) || bt.units[t].side != Side::Enemy { return; }
            let d = match &c.info { Some(d) => d.clone(), None => return };
            let typ = d.borrow().typ.clone();
            if typ == "phys" || typ == "arts" { let nt = weakness_type(bt, s, t, &d.borrow()); d.borrow_mut().typ = nt; }
        }), -10.0, Owner::None, false);
    }
}

/// weaknessType(source, target, dmg): whichever of phys / arts deals more after the target's DEF / RES and the
/// attacker's penetration; a tie keeps the type
pub fn weakness_type(b: &mut Battle, s: UId, t: UId, d: &crate::sim::attack::DamageInfo) -> String {
    let ss = b.units[s].s().clone();
    let fin = |x: f64| if x.is_finite() { x } else { 0.0 };
    let dip = fin(d.def_ignore_pct) + fin(ss.def_ignore_pct); let dif = fin(d.def_ignore_flat) + fin(ss.def_ignore_flat);
    let rip = fin(d.res_ignore_pct) + fin(ss.res_ignore_pct); let rif = fin(d.res_ignore_flat) + fin(ss.res_ignore_flat);
    let ts = b.units[t].s().clone();
    let ph = crate::sim::attack::mitigate(d.amount, "phys", &ts, dif, dip, rif, rip, 0.0);
    let ar_in = d.amount + if ts.arts_attack_addition.is_finite() { ts.arts_attack_addition } else { 0.0 };
    let ar = crate::sim::attack::mitigate(ar_in, "arts", &ts, dif, dip, rif, rip, 0.0);
    if ar > ph + 1e-9 { return "arts".into(); }
    if ph > ar + 1e-9 { return "phys".into(); }
    d.typ.clone()
}
