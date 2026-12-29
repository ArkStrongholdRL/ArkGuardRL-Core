//! server/sim/content/bonds/core.js. Shared core effects also back the regulation variants.
use super::{
    atk_of, bb_of, bond_layers, bond_record, buff_params, direct_mods, effect_record,
    effective_bond_layers, gain_layers, is_member, nb, on_field, on_layers, passive_buff, reached,
    revived_by, tagged, unit_at_k, unit_bonds, DmgInfo, N4,
};
use crate::sim::content::{items, kits, tokens};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffFn, BuffRef, BuffSpec, Flags, Kind, Mods, Refresh, Side, UId};
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

/// core.js onUnitHit(battle, unit, fn): one shared `hit` hook dispatching to the handlers of the damage's source
type UnitHits = std::cell::RefCell<Vec<(usize, Vec<crate::sim::hooks::HookFn>)>>;
fn on_unit_hit(b: &mut Battle, unit: usize, f: crate::sim::hooks::HookFn) {
    let st: Rc<UnitHits> = match b.ext.get("bonds:core:hit") { Some(x) => x.clone().downcast::<UnitHits>().unwrap(), None => {
        let m: Rc<UnitHits> = Rc::new(Default::default());
        b.ext.insert("bonds:core:hit", m.clone());
        let s2 = m.clone();
        b.on("hit", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let src = match c.source { Some(s) => s, None => return };
            let list = s2.borrow().iter().find(|x| x.0 == src).map(|x| x.1.clone());
            if let Some(list) = list { for f in list { f(bt, c); } }
        }), 0.0, Owner::None, false);
        m
    } };
    let mut g = st.borrow_mut();
    match g.iter_mut().find(|x| x.0 == unit) { Some(x) => x.1.push(f), None => g.push((unit, vec![f])) }
}
/// core.js installKjerag(battle, pid, bb, members): members deal ×base; vs 寒冷 / 冻结 enemies ×(ex + per·L) instead
/// (the 6-member cold wind needs reached(power_bond_char_cnt), which 规程 passes as 0: never on version data)
pub(super) fn install_kjerag_core(b: &mut Battle, pid: &str, bb: &serde_json::Map<String, Value>, members: &[usize]) {
    let base = kits::num(bb.get("base_damage_scale"), 1.0);
    for &u in members { passive_buff(b, u, "bond:kjerag", vec![("dmgDealtMul".into(), base)]); }
    let (ex, per) = (kits::num(bb.get("base_ex_damage_scale"), base), kits::num(bb.get("ex_damage_scale_per_stack"), 0.0));
    for &u in members {
        let p = pid.to_string();
        on_unit_hit(b, u, Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let t = match c.target { Some(t) => t, None => return };
            if bt.units[t].side != Side::Enemy || !bt.units[t].alive { return; }
            let d = match &c.info { Some(d) => d.clone(), None => return };
            let f = bt.units[t].s().flags;
            if !f.has("cold") && !f.has("freeze") { return; }
            let target = ex + per * bond_layers(bt, &p, "kjeragShip");
            if base > 0.0 && target > 0.0 { d.borrow_mut().mul *= target / base; }
        }));
    }
}
/// core.js prdConstant(p): the pseudo-random-distribution constant C whose long-run proc rate with P(n) = min(1, C·n)
/// equals p (bisection, 50 steps; cached in JS — a pure function of p)
fn prd_constant(p: f64) -> f64 {
    if !(p > 0.0) { return 0.0; }
    if p >= 1.0 { return 1.0; }
    let rate = |c: f64| {
        let (mut exp, mut not_yet) = (0.0f64, 1.0f64);
        let n_max = (1.0 / c).ceil() + 1.0;
        let mut n = 1.0;
        while n <= n_max && not_yet > 0.0 {
            let pn = crate::jsmath::min(1.0, n * c);
            exp += n * not_yet * pn;
            not_yet *= 1.0 - pn;
            n += 1.0;
        }
        if exp > 0.0 { 1.0 / exp } else { 1.0 }
    };
    let (mut lo, mut hi) = (0.0f64, p);
    for _ in 0..50 { let mid = (lo + hi) / 2.0; if rate(mid) < p { lo = mid; } else { hi = mid; } }
    (lo + hi) / 2.0
}
/// core.js siracusaRolls(dmg): splash, sourceless, element, dot / periodic / addition / item / hpLoss and bond:* hits do not roll
fn siracusa_rolls(d: &DmgInfo) -> bool {
    if d.is_splash || d.sourceless || d.typ == "element" || d.typ == "elemental" { return false; }
    !d.tags.iter().any(|t| matches!(t.as_str(), "dot" | "periodic" | "addition" | "item" | "hpLoss") || t.starts_with("bond:"))
}
/// core.js onUnitDamaged(battle, unit, fn): one shared `damaged` hook dispatching to the handlers of the damage's source
fn on_unit_damaged(b: &mut Battle, unit: usize, f: crate::sim::hooks::HookFn) {
    let st: Rc<UnitHits> = match b.ext.get("bonds:core:damaged") { Some(x) => x.clone().downcast::<UnitHits>().unwrap(), None => {
        let m: Rc<UnitHits> = Rc::new(Default::default());
        b.ext.insert("bonds:core:damaged", m.clone());
        let s2 = m.clone();
        b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let src = match c.source { Some(s) => s, None => return };
            let list = s2.borrow().iter().find(|x| x.0 == src).map(|x| x.1.clone());
            if let Some(list) = list { for f in list { f(bt, c); } }
        }), 0.0, Owner::None, false);
        m
    } };
    let mut g = st.borrow_mut();
    match g.iter_mut().find(|x| x.0 == unit) { Some(x) => x.1.push(f), None => g.push((unit, vec![f])) }
}
/// core.js installSiracusa(battle, pid, bb, members) (盟约; V3_1_1's bondeffect_siracusa): a member's deployment → ASPD
/// for base + per·L s; at 6 also 隐匿 for as long; then a hit by a member that is hidden or was within end_duration s of
/// its stealth ending rolls a PRD proc (shared counter) for base_damage + damage_per_stack·L true damage and fear
pub(super) fn install_siracusa_core(b: &mut Battle, pid: &str, bb: &serde_json::Map<String, Value>, members: Vec<usize>) {
    let members = Rc::new(members);
    let six = reached(b, pid, "siracusaShip", nb(bb, "power_bond_char_cnt"));
    let end = nb(bb, "end_duration");
    // unit.mem.siraStealthEnd (only this installer reads it): unit → time (∞ while the stealth runs)
    let stealth_end: Rc<std::cell::RefCell<Vec<(usize, f64)>>> = Default::default();
    { let (p, m, bb, se) = (pid.to_string(), members.clone(), bb.clone(), stealth_end.clone());
      b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if m.contains(&u) => u, _ => return };
        let l = bond_layers(bt, &p, "siracusaShip");
        let dur = nb(&bb, "base_duration") + nb(&bb, "duration_per_stack") * l;
        if !(dur > 0.0) { return; }
        let mut bs = BuffSpec::new("bond:siracusa"); bs.duration = Some(dur);
        bs.mods = Some(vec![("aspd".into(), nb(&bb, "base_attack_speed") + nb(&bb, "attack_speed_per_stack") * l)]);
        bt.add_buff(u, bs);
        if !six { return; }
        { let mut g = se.borrow_mut(); match g.iter_mut().find(|x| x.0 == u) { Some(x) => x.1 = f64::INFINITY, None => g.push((u, f64::INFINITY)) } }
        let off: BuffFn = { let se = se.clone(); Rc::new(move |b3: &mut Battle, uu: UId, _bf: &crate::sim::BuffRef, _dt: f64| {
            let now = b3.time; let mut g = se.borrow_mut(); match g.iter_mut().find(|x| x.0 == uu) { Some(x) => x.1 = now, None => g.push((uu, now)) }
        }) };
        let mut st = BuffSpec::new("bond:siracusa:stealth"); st.duration = Some(dur);
        st.flags = Some(Flags::of(&["stealth"])); st.status = Some("stealth".into());
        st.on_expire = Some(off.clone()); st.on_remove = Some(off);
        bt.add_buff(u, st);
      }), 0.0, Owner::None, false); }
    if !six { return; }
    let c = prd_constant(nb(bb, "prob"));
    if !(c > 0.0) { return; }
    let n = Rc::new(std::cell::Cell::new(0.0f64));
    for &u in members.iter() {
        let (p, bb, se, n) = (pid.to_string(), bb.clone(), stealth_end.clone(), n.clone());
        on_unit_damaged(b, u, Rc::new(move |bt: &mut Battle, cx: &mut Ctx| {
            let (src, t) = match (cx.source, cx.target) { (Some(s), Some(t)) => (s, t), _ => return };
            if bt.units[t].side != Side::Enemy || !bt.units[t].alive { return; }
            let ok = match &cx.info { Some(d) => siracusa_rolls(&d.borrow()), None => false };
            if !ok { return; }
            // num(u.mem.siraStealthEnd, -Infinity): the ∞ of a running stealth is not finite → -∞ (the flag decides then)
            let se_t = se.borrow().iter().find(|x| x.0 == src).map(|x| x.1).filter(|x| x.is_finite()).unwrap_or(f64::NEG_INFINITY);
            let hidden = bt.units[src].s().flags.has("stealth") || bt.time <= se_t + end + 1e-9;
            if !hidden { return; }
            n.set(n.get() + 1.0);
            if !(bt.rng.next() < crate::jsmath::min(1.0, c * n.get())) { return; }
            n.set(0.0);
            let amount = nb(&bb, "base_damage") + nb(&bb, "damage_per_stack") * bond_layers(bt, &p, "siracusaShip");
            if amount > 0.0 { bt.deal_damage(Some(src), t, crate::sim::attack::DmgOpts { amount, typ: "true".into(), can_dodge: Some(false), tags: vec!["bond:siracusa".into()], ..Default::default() }); }
            let fear = nb(&bb, "fear");
            if bt.units[t].alive && fear > 0.0 { bt.apply_status(t, "fear", crate::sim::status::StatusOpts { duration: Some(fear), source: Some(src), ..Default::default() }); }
        }));
    }
}
/// devices.js kjeragColdWind(battle, pid, bb) → startColdWind: every `interval` s (first gust after one interval) every
/// live, unhidden enemy becomes 寒冷 for base_time + time_per_stack × the live 谢拉格 layers (no owner, not holding the battle)
pub(super) fn kjerag_cold_wind(b: &mut Battle, pid: &str, bb: &serde_json::Map<String, Value>) {
    let iv = kits::num(bb.get("bond_eff_kjerag[storm].interval"), 0.0);
    let base = kits::num(bb.get("bond_eff_kjerag[storm].base_time"), 0.0);
    let per = kits::num(bb.get("bond_eff_kjerag[storm].time_per_stack"), 0.0);
    if !(iv > 0.0) { return; }
    let p = pid.to_string();
    let gust: Rc<dyn Fn(&mut Battle)> = Rc::new(move |bt: &mut Battle| {
        if bt.finished { return; }
        let dur = base + per * effective_bond_layers(bt, &p, "kjeragShip");
        if !(dur > 0.0) { return; }
        for e in bt.enemies.clone() {
            if !bt.units[e].alive || bt.units[e].hidden { continue; }
            bt.apply_status(e, "cold", crate::sim::status::StatusOpts { duration: Some(dur), source: None, ..Default::default() });
        }
    });
    b.after(iv, Rc::new(move |bt: &mut Battle, _s: &crate::sim::hooks::SchedRef| {
        gust(bt);
        let g2 = gust.clone();
        bt.every(iv, Rc::new(move |bt2: &mut Battle, _s2: &crate::sim::hooks::SchedRef| g2(bt2)), Owner::None, false);
    }), Owner::None, false);
}

/// core.js installKazimierz(battle, pid, bb, members): every deployment of one of the player's operators (initial ones
/// included) → members ATK +atk_when_born, total ≤ base_max_atk_when_born + max_atk_when_born_per_stack·L
pub(super) fn install_kazimierz_core(b: &mut Battle, pid: &str, bb: &serde_json::Map<String, Value>, members: &Rc<Vec<usize>>) {
    let deploys = Rc::new(std::cell::Cell::new(0.0f64));
    let apply: Rc<dyn Fn(&mut Battle)> = { let (p, m, bb, d) = (pid.to_string(), members.clone(), bb.clone(), deploys.clone()); Rc::new(move |bt: &mut Battle| {
        let cap = nb(&bb, "base_max_atk_when_born") + nb(&bb, "max_atk_when_born_per_stack") * bond_layers(bt, &p, "kazimierzShip");
        let bonus = crate::jsmath::max(0.0, crate::jsmath::min(cap, d.get() * nb(&bb, "atk_when_born")));
        if !(bonus > 0.0) { return; }
        for &u in m.iter() { passive_buff(bt, u, "bond:kazimierz", direct_mods(bonus, 0.0, 0.0)); }
    }) };
    { let (p, d, a) = (pid.to_string(), deploys.clone(), apply.clone());
      b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if bt.units[u].kind != Kind::Op || bt.units[u].owner_id.as_deref() != Some(p.as_str()) { return; }
        d.set(d.get() + 1.0);
        a(bt);
      }), 0.0, Owner::None, false); }
    on_layers(b, pid, "kazimierzShip", apply);
}
/// core.js installKazimierz(battle, pid, bb, members) (V3_1_1's bondeffect_kazimierz): the deploy ATK bonus, then at 6:
/// blocking members pulse 真实伤害 + stun around them every damage_interval s, and non-blocking members' NORMAL damage
/// carries a source-less true ADDITION hit of pure_atk_scale × ATK
pub(super) fn install_kazimierz(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "kazimierzShip", eff, "act2autochess_bond_eff_kazimierz");
    let members = Rc::new(members);
    install_kazimierz_core(b, pid, &bb, &members);
    if !reached(b, pid, "kazimierzShip", nb(&bb, "power_bond_char_cnt")) { return; }
    let iv = nb(&bb, "damage_interval");
    let radius = nb(&bb, "range_radius");
    let scale = nb(&bb, "damage_atk_scale");
    let stun = nb(&bb, "stun");
    if iv > 0.0 && scale > 0.0 {
        let (m, bb1) = (members.clone(), bb.clone());
        b.every(iv, Rc::new(move |bt: &mut Battle, _s| {
            let mem: Vec<usize> = m.iter().copied().collect();
            for u in mem {
                if !on_field(bt, u) || bt.units[u].blocking.is_empty() { continue; }
                let (x, y) = (bt.units[u].x, bt.units[u].y);
                let hits = bt.foes_in_radius(x, y, radius, false);
                if hits.is_empty() { continue; }
                let amount = scale * atk_of(bt, u);
                for e in hits {
                    if !bt.units[e].alive { continue; }
                    bt.deal_damage(Some(u), e, crate::sim::attack::DmgOpts {
                        amount, typ: "true".into(), attack_type: Some("NORMAL".into()), apply_way: Some("NONE".into()),
                        is_splash: true, can_dodge: Some(false), tags: vec!["bond:kazimierz".into()], ..Default::default()
                    });
                    if bt.units[e].alive && stun > 0.0 {
                        bt.apply_status(e, "stun", crate::sim::status::StatusOpts { duration: Some(stun), source: Some(u), ..Default::default() });
                    }
                }
            }
            let _ = &bb1;
        }), Owner::None, false);
    }
    let pure = nb(&bb, "pure_atk_scale");
    if !(pure > 0.0) { return; }
    let (m, bb1) = (members.clone(), bb.clone());
    b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.source { Some(u) if m.contains(&u) => u, _ => return };
        let t = match c.target { Some(t) if bt.units[t].side == Side::Enemy && bt.units[t].alive => t, _ => return };
        let d = match &c.info { Some(d) => d.clone(), None => return };
        {
            let x = d.borrow();
            if tagged(&x, "hpLoss") || x.attack_type != "NORMAL" || x.typ == "element" || tagged(&x, "bond:kazimierz") { return; }
        }
        if !bt.units[u].blocking.is_empty() { return; }
        let amount = pure * atk_of(bt, u);
        let _ = &bb1;
        bt.deal_damage_req(None, Some(u), t, crate::sim::attack::DmgOpts {
            amount, typ: "true".into(), attack_type: Some("ADDITION".into()), apply_way: Some("NONE".into()),
            calculation: Some("precomputed".into()), can_dodge: Some(false), origin: Some(d.clone()),
            tags: vec!["bond:kazimierz".into()], ..Default::default()
        }, None);
    }), 0.0, Owner::None, false);
}

/// core.js yanyouShare(): the 炎佑 stat share parsed from 炎's 「总和的30%」 (text only; default 0.3, clamped to (0, 10])
fn yanyou_share(b: &Battle) -> f64 {
    let rec = bond_record(b, "yanShip");
    let text = rec.and_then(|r| r.get("effectDesc")).and_then(|x| x.as_str()).filter(|s| !s.is_empty())
        .or_else(|| rec.and_then(|r| r.get("desc")).and_then(|x| x.as_str())).unwrap_or("").to_string();
    let mut v = f64::NAN;
    if let Some(i) = text.find("总和的") {
        let rest = text[i + "总和的".len()..].trim_start();
        let bytes = rest.as_bytes();
        let (mut end, mut dot) = (0usize, false);
        while end < bytes.len() {
            let c = bytes[end] as char;
            if c.is_ascii_digit() { end += 1; } else if c == '.' && !dot { dot = true; end += 1; } else { break; }
        }
        if end > 0 { if let Ok(x) = rest[..end].parse::<f64>() { v = x; } }
    }
    let share = v / 100.0;
    if share > 0.0 && share <= 10.0 { share } else { 0.3 }
}
/// core.js installYan(battle, pid, bb, members) (V3_1_1's bondeffect_yan): members ATK +(base_atk + atk_per_stack·L);
/// 6: at battle start summon a 炎佑 with 30 % of the real 炎 operators' ATK / max HP sums; 9: two 炎佑, ATK ×atk,
/// damage taken ×(1 − damage_resistance) (the [spawn] blackboard merged when the main buff lacks power_bond_char_cnt)
pub(super) fn install_yan(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    const KEY: &str = "act1autochess_bond_eff_yan";
    const SPAWN: &str = "act1autochess_bond_eff_yan[spawn]";
    let mut bb = bb_of(b, "yanShip", eff, KEY);
    if !(nb(&bb, "power_bond_char_cnt") > 0.0) {
        let spawn = buff_params(bond_record(b, "yanShip"), SPAWN).or_else(|| buff_params(effect_record(b, eff).as_ref(), SPAWN));
        if let Some(sp) = spawn { for (k, v) in sp { bb.insert(k, v); } }
    }
    let members = Rc::new(members);
    let (p, m, bb1) = (pid.to_string(), members.clone(), bb.clone());
    let apply: Rc<dyn Fn(&mut Battle)> = Rc::new(move |bt: &mut Battle| {
        let mods = direct_mods(nb(&bb1, "base_atk") + nb(&bb1, "atk_per_stack") * bond_layers(bt, &p, "yanShip"), 0.0, 0.0);
        for &u in m.iter() { passive_buff(bt, u, "bond:yan", mods.clone()); }
    });
    apply(b);
    on_layers(b, pid, "yanShip", apply);
    if !reached(b, pid, "yanShip", nb(&bb, "power_bond_char_cnt")) { return; }
    let ex = reached(b, pid, "yanShip", nb(&bb, "ex_bond_char_cnt"));
    let (p2, bb2) = (pid.to_string(), bb.clone());
    b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
        let (mut atk, mut hp) = (0.0, 0.0);
        for &u in bt.ally_units.iter() {
            if bt.units[u].kind != Kind::Op || bt.units[u].owner_id.as_deref() != Some(p2.as_str()) || !on_field(bt, u) { continue; }
            // PRTS: the sums count real 炎 operators only (unitBonds: the def's bonds + item-granted ones, no 调和)
            if !unit_bonds(bt, u).iter().any(|x| x == "yanShip") { continue; }
            let s = bt.units[u].s().clone();
            atk += if s.atk.is_finite() { s.atk } else { 0.0 };
            hp += if s.max_hp.is_finite() { s.max_hp } else { 0.0 };
        }
        if !(hp > 0.0) { return; }
        let share = yanyou_share(bt);
        let count = if ex { 2.0 } else { 1.0 };
        let atk_mul = if ex { kits::num(bb2.get("atk"), 1.0) } else { 1.0 };
        let dmg_taken = if ex { crate::jsmath::max(0.0, 1.0 - nb(&bb2, "damage_resistance")) } else { 1.0 };
        let out = tokens::spawn_yanyou(bt, &p2, atk * share, hp * share, atk_mul, dmg_taken, count);
        for y in out { bt.units[y].mem.insert("bondYan".into(), true.into()); }
    }), 0.0, Owner::None, true);
}
/// core.js installSargon syncAtk(u): each live 'bond:sargon' stack adds ATK +base_atk (directMods) through bond:sargon:atk
fn sargon_sync_atk(bt: &mut Battle, u: usize, atk_stacks: bool, per_atk: f64) {
    if !atk_stacks { return; }
    let n = bt.units[u].buffs.iter().filter(|b| b.borrow().key == "bond:sargon").count() as f64;
    if n > 0.0 && bt.units[u].alive {
        let mut bs = BuffSpec::new("bond:sargon:atk"); bs.mods = Some(direct_mods(per_atk * n, 0.0, 0.0));
        bs.persist = true; bs.allow_dead = true; bs.refresh = Some(Refresh::Replace);
        bt.add_buff(u, bs);
    } else if bt.units[u].find_buff("bond:sargon:atk").is_some() { bt.remove_buff_key(u, "bond:sargon:atk"); }
}
/// core.js installSargon(battle, pid, bb, members) (V3_1_1's bondeffect_sargon): a member's skill start gives every
/// on-field member an independent 'bond:sargon' stack (ASPD + base_attack_speed, base_time + time_per_stack·L s, ≤
/// max_buff_stack_cnt); 6: each stack also ATK +base_atk. The band_narant share path is absent from V3_1_1's data.
pub(super) fn install_sargon(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    const SHARE: &str = "act2autochess_bond_eff_sargon[share]";
    let bb = bb_of(b, "sargonShip", eff, "act1autochess_bond_eff_sargon");
    let cur_eff = bond_record(b, "sargonShip").and_then(|r| r.get("effectId")).and_then(|x| x.as_str()).map(|s| s.to_string());
    let share = buff_params(bond_record(b, "sargonShip"), SHARE)
        .or_else(|| cur_eff.as_deref().and_then(|e| effect_record(b, e)).and_then(|rec| buff_params(Some(&rec), SHARE)));
    let band = b.players.iter().find(|p| p.player_id == pid).and_then(|p| p.band_id.clone());
    let narant = share.is_some() && band.as_ref().map(|bd| share.as_ref().and_then(|s| s.get("valid_in_band")).and_then(|x| x.as_str()) == Some(bd.as_str())).unwrap_or(false);
    let main_bb = if narant { share.clone().unwrap_or_default() } else { bb.clone() };
    let six_need = main_bb.get("power_bond_char_cnt").filter(|x| x.is_number()).and_then(|x| x.as_f64()).unwrap_or(6.0);
    let six = reached(b, pid, "sargonShip", six_need);
    let invalid = bb.get("invalid_in_band").and_then(|x| x.as_str()).map(|v| band.as_deref() == Some(v)).unwrap_or(false);
    let atk_stacks = six && !narant && !invalid;
    let max_stacks = crate::jsmath::max(1.0, kits::num(main_bb.get("max_buff_stack_cnt"), 25.0).floor());
    let per_atk = nb(&bb, "base_atk");
    let members = Rc::new(members);
    let (p, m, main1) = (pid.to_string(), members.clone(), main_bb.clone());
    b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if m.contains(&u) => u, _ => return };
        let _ = u;
        let l = bond_layers(bt, &p, "sargonShip");
        let dur = nb(&main1, "base_time") + nb(&main1, "time_per_stack") * l;
        if dur > 0.0 {
            let aspd = nb(&main1, "base_attack_speed");
            let mem: Vec<usize> = m.iter().copied().collect();
            for mm in mem {
                if !on_field(bt, mm) { continue; }
                let mut bs = BuffSpec::new("bond:sargon"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Independent); bs.max_stacks = Some(max_stacks);
                bs.mods = Some(vec![("aspd".into(), aspd)]);
                let onf: BuffFn = Rc::new(move |bt2: &mut Battle, u2: UId, _bf: &BuffRef, _dt: f64| { sargon_sync_atk(bt2, u2 as usize, atk_stacks, per_atk); });
                bs.on_expire = Some(onf.clone()); bs.on_remove = Some(onf);
                bt.add_buff(mm, bs);
                sargon_sync_atk(bt, mm, atk_stacks, per_atk);
            }
        }
        // narant && six: lendAround(battle, unit, share, L) — items.lendItemEffects is not ported and the share
        // blackboard is absent in V3_1_1 data, so this branch is unreachable here.
    }), 0.0, Owner::None, false);
}
/// core.js installLaterano(battle, pid, bb, members) (bondeffect_laterano): a member's ammo skill start has its
/// ammo raised to floor(ammo × (1 + base_ammo_percent + ammo_percent_per_stack·L)) (priority −10, after kit changes);
/// 6: each ammo used by a member gives all members ATK +atk_per_consume (≤ max_atk_for_consume)
pub(super) fn install_laterano(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "lateranoShip", eff, "act1autochess_bond_eff_laterano");
    let members = Rc::new(members);
    { let (p, m, bb1) = (pid.to_string(), members.clone(), bb.clone());
      b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if m.contains(&u) => u, _ => return };
        let (kind, left) = match bt.units[u].skill.as_ref() { Some(s) => (s.kind.clone(), s.ammo_left), None => return };
        if kind != "ammo" || !(left > 0.0) { return; }
        let mul = 1.0 + nb(&bb1, "base_ammo_percent") + nb(&bb1, "ammo_percent_per_stack") * bond_layers(bt, &p, "lateranoShip");
        let n = (left * mul + 1e-9).floor();
        if n.is_finite() && n > left { if let Some(s) = bt.units[u].skill.as_mut() { s.ammo_left = n; } }
      }), -10.0, Owner::None, false); }
    if !reached(b, pid, "lateranoShip", nb(&bb, "power_bond_char_cnt")) { return; }
    let per = nb(&bb, "atk_per_consume");
    if !(per > 0.0) { return; }
    let cap = bb.get("max_atk_for_consume").filter(|x| x.is_number()).and_then(|x| x.as_f64()).unwrap_or(f64::INFINITY);
    let used = Rc::new(std::cell::Cell::new(0.0f64));
    let bonus = Rc::new(std::cell::Cell::new(0.0f64));
    let (m, ucell, bcell) = (members.clone(), used.clone(), bonus.clone());
    b.on("ammoUsed", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if m.contains(&u) => u, _ => return };
        let _ = u;
        if bcell.get() >= cap { return; }
        ucell.set(ucell.get() + 1.0);
        let b2 = crate::jsmath::min(cap, ucell.get() * per);
        bcell.set(b2);
        for &mm in m.iter() { passive_buff(bt, mm, "bond:laterano:ammo", direct_mods(b2, 0.0, 0.0)); }
    }), 0.0, Owner::None, false);
}

// ---- 阿戈尔 (core.js installEgir / devour)
/// core.js egirStart(battle): devour passes still to run, the depth of the one resolving, the 5-tier revive batches
#[derive(Default)]
struct EgirStart { passes: std::cell::Cell<i32>, depth: std::cell::Cell<i32>, flush: std::cell::RefCell<Vec<Rc<dyn Fn(&mut Battle)>>> }
fn egir_start(b: &mut Battle) -> Rc<EgirStart> {
    match b.ext.get("bonds:egir:start") { Some(x) => x.clone().downcast().unwrap(), None => { let m: Rc<EgirStart> = Rc::new(Default::default()); b.ext.insert("bonds:egir:start", m.clone()); m } }
}
/// core.js boardCol(u): the column on the player's own board (a mirrored player counts from the field's right)
fn board_col(b: &Battle, u: usize) -> i32 { let x = &b.units[u]; if x.player.map(|p| b.players[p].mirror).unwrap_or(false) { -x.tile_c } else { x.tile_c } }
/// core.js egirDownAtStart(battle, u): an operator forced out at the 联防 deployment, still lying on its tile
fn egir_down_at_start(b: &Battle, u: usize) -> bool {
    let x = &b.units[u];
    x.kind == Kind::Op && !x.alive && x.remove_reason.as_deref() == Some(crate::sim::FORCED_EXIT) && x.carry.get("down").and_then(|v| v.as_bool()) == Some(true) && b.is_down(u)
}
/// devour opAtTile(r, c): the living operator there (whoever owns it), else one lying there since the 联防 start
fn egir_op_at(b: &Battle, r: i32, c: i32) -> Option<usize> {
    if let Some(a) = unit_at_k(b, r, c) {
        let x = &b.units[a];
        if x.side == Side::Ally && x.kind != Kind::Device { return if x.kind == Kind::Op && x.alive { Some(a) } else { None }; }
    }
    b.ally_units.iter().copied().find(|&a| b.is_down(a) && { let x = &b.units[a]; x.body.unwrap_or((x.tile_r, x.tile_c)) == (r, c) }).filter(|&d| egir_down_at_start(b, d))
}
const EGIR_TRENCH: &str = "act1autochess_equip_acarm078_global_buff";
/// devour targets(u): the tile in front (with the trench item: the four around it)
fn egir_targets(b: &Battle, u: usize) -> Vec<usize> {
    let x = &b.units[u];
    let (r, c, d) = (x.tile_r, x.tile_c, x.dir);
    if x.items.iter().any(|id| buff_params(items::item_record(b, id).as_ref(), EGIR_TRENCH).is_some()) {
        N4.iter().filter_map(|&(dr, dc)| egir_op_at(b, r + dr, c + dc)).collect()
    } else {
        let (fr, fc) = crate::game::front_of(r, c, d);
        egir_op_at(b, fr, fc).into_iter().collect()
    }
}
/// support tierOf(u)
fn tier_of_unit(b: &Battle, u: usize) -> f64 {
    let x = &b.units[u];
    if x.kind == Kind::Op { let d = x.def.op(); return crate::jsmath::max(1.0, kits::num(d.v.get("tier").filter(|v| !v.is_null()).or(d.raw.get("tier")), 1.0).floor()); }
    match x.owner_unit { Some(o) => tier_of_unit(b, o), None => 1.0 }
}
fn fin0(v: f64) -> f64 { if v.is_finite() { v } else { 0.0 } }
/// battle.dealHPLose({ source: t, credit: m, target: t, amount, type: 'phys', tags }): a 物理流失 (less the target's DEF)
fn egir_hp_lose(b: &mut Battle, t: usize, m: usize, amount: f64) -> f64 {
    let dmg = Rc::new(std::cell::RefCell::new(crate::sim::attack::make_damage_info(&crate::sim::attack::DmgOpts { amount, typ: "phys".into(), attack_type: Some("NORMAL".into()),
        tags: vec!["hpLoss".into(), "bond:egir:devour".into()], no_sp: true, ..Default::default() })));
    if !b.units[t].alive || !(amount > 0.0) { return 0.0; }
    let s = b.units[t].s().clone();
    let lost = crate::sim::attack::mitigate(amount, "phys", &s, 0.0, 0.0, 0.0, 0.0, 0.0);
    if !lost.is_finite() || !(lost > 0.0) { return 0.0; }
    if b.leader_hit_cancelled(t, lost) { return 0.0; }
    b.apply_hp_decrease(Some(t), Some(m), t, dmg, lost, false)
}
/// core.js devour(battle, pid, bb, members): the battle-start marks (version data: bottom row first, then board-left), the
/// markers' base ATK (最终加算) / block count (/ trench HP) gains, then one 物理流失 per mark and the devoured tiers as layers
fn devour(b: &mut Battle, pid: &str, bb: &serde_json::Map<String, Value>, members: &[usize]) {
    let mut order: Vec<usize> = members.iter().copied().filter(|&u| on_field(b, u) || egir_down_at_start(b, u)).collect();
    order.sort_by(|&a, &c| (b.units[a].tile_r, board_col(b, a), b.units[a].id).cmp(&(b.units[c].tile_r, board_col(b, c), b.units[c].id)));
    let mut marked_by: Vec<(usize, Vec<usize>)> = vec![];
    let mut marks: Vec<(usize, usize)> = vec![];
    for &m in &order {
        let trench = b.units[m].items.iter().find_map(|id| buff_params(items::item_record(b, id).as_ref(), EGIR_TRENCH));
        let mut mine: Vec<usize> = vec![];
        let mut seen = vec![m];
        let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::from(vec![m]);
        let mut guard = 0;
        while !queue.is_empty() && guard < 64 {
            let x = queue.pop_front().unwrap();
            for t in egir_targets(b, x) {
                if seen.contains(&t) { continue; }
                if marked_by.iter().find(|e| e.0 == t).map(|e| e.1.contains(&m)).unwrap_or(false) { continue; }
                seen.push(t);
                mine.push(t);
                if is_member(b, t, "egirShip") { queue.push_back(t); }
            }
            guard += 1;
        }
        marked_by.push((m, mine.clone()));
        if mine.is_empty() { continue; }
        let (mut atk, mut block) = (0.0, 0.0);
        for &t in &mine { atk += fin0(b.units[t].base.atk); block += fin0(b.units[t].base.block_cnt); marks.push((m, t)); }
        let mut mods: Mods = vec![];
        if let Some(tr) = &trench {
            let eq = tr.get("equip_chess_id").and_then(|x| x.as_str());
            // id.replace(/_[ab]$/, '') === trench.equip_chess_id
            let base_id = |id: &str| -> String { if id.ends_with("_a") || id.ends_with("_b") { id[..id.len() - 2].to_string() } else { id.to_string() } };
            if b.units[m].items.iter().any(|id| Some(base_id(id).as_str()) == eq) {
                mods.push(("hpFlat".into(), mine.iter().fold(0.0, |n, &t| n + fin0(b.units[t].base.max_hp))));
            }
        }
        if atk > 0.0 { mods.push(("atkFinal".into(), atk)); }
        if block > 0.0 { mods.push(("blockCnt".into(), block)); }
        if !mods.is_empty() { passive_buff(b, m, "bond:egir:devour", mods); }
    }
    let amount = nb(bb, "damage_value");
    let mut dep: Vec<(usize, u64)> = vec![];
    for &(_, t) in &marks { if !dep.iter().any(|x| x.0 == t) { dep.push((t, b.units[t].deploy_seq)); } }
    let mut layered: Vec<usize> = vec![];
    for &(m, t) in &marks {
        let d0 = dep.iter().find(|x| x.0 == t).map(|x| x.1);
        if !b.units[t].alive || Some(b.units[t].deploy_seq) != d0 { continue; }
        let restored = b.kind == "unite" && b.units[t].carry.get("hpPct").and_then(|x| x.as_f64()).map(|h| h.is_finite() && h > 0.0).unwrap_or(false);
        if amount > 0.0 && !restored { egir_hp_lose(b, t, m, amount); }
        if !layered.contains(&t) {
            layered.push(t);
            let n = tier_of_unit(b, t);
            gain_layers(b, pid, &["egirShip".to_string()], n, true, Some(m), "bond", f64::INFINITY, None);
        }
    }
}
/// core.js installEgir(battle, pid, bb, members): members max HP +(base + per·L); the battle-start devour; 6: the first
/// knock-out of up to max_free_respawn_cnt members redeploys them at once (the devour's knock-outs by board position once
/// every pass is over)
pub(super) fn install_egir(b: &mut Battle, pid: &str, bb: serde_json::Map<String, Value>, members: Vec<usize>) {
    install_egir_core(b, pid, bb, members, true);
}
/// core.js installEgir with opts.respawn (false for regulation.js installEgir2: no free redeploys)
pub(super) fn install_egir_core(b: &mut Battle, pid: &str, bb: serde_json::Map<String, Value>, members: Vec<usize>, respawn: bool) {
    let members = Rc::new(members);
    let apply: Rc<dyn Fn(&mut Battle)> = { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone()); Rc::new(move |bt: &mut Battle| {
        let mods = direct_mods(0.0, 0.0, nb(&bb, "base_max_hp") + nb(&bb, "max_hp_per_stack") * bond_layers(bt, &p, "egirShip"));
        for &u in m.iter() { passive_buff(bt, u, "bond:egir", mods.clone()); }
    }) };
    apply(b);
    on_layers(b, pid, "egirShip", apply);
    let max = if respawn && reached(b, pid, "egirShip", nb(&bb, "power_bond_char_cnt")) { crate::jsmath::max(0.0, nb(&bb, "max_free_respawn_cnt").floor()) } else { 0.0 };
    let start = egir_start(b);
    start.passes.set(start.passes.get() + 1);
    { let (s, p, bb, m) = (start.clone(), pid.to_string(), bb.clone(), members.clone());
      b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
        s.depth.set(s.depth.get() + 1);
        devour(bt, &p, &bb, &m);
        s.depth.set(s.depth.get() - 1);
        s.passes.set(s.passes.get() - 1);
        if s.passes.get() <= 0 { let fl: Vec<Rc<dyn Fn(&mut Battle)>> = std::mem::take(&mut *s.flush.borrow_mut()); for f in fl { f(bt); } }
      }), 0.0, Owner::None, true); }
    if !(max > 0.0) { return; }
    let knocked: Rc<std::cell::RefCell<Vec<usize>>> = Rc::new(Default::default());
    let batch: Rc<std::cell::RefCell<Vec<usize>>> = Rc::new(Default::default());
    let revives = Rc::new(std::cell::Cell::new(0.0f64));
    let revive: Rc<dyn Fn(&mut Battle, usize)> = { let r = revives.clone(); Rc::new(move |bt: &mut Battle, u: usize| { if bt.redeploy(u, true, None, false) { r.set(r.get() + 1.0); } }) };
    { let (m, k, bat, rv, revs) = (members.clone(), knocked.clone(), batch.clone(), revive.clone(), revives.clone());
      start.flush.borrow_mut().push(Rc::new(move |bt: &mut Battle| {
        for &u in m.iter() {
            if bt.units[u].kind != Kind::Op || k.borrow().contains(&u) || !egir_down_at_start(bt, u) { continue; }
            k.borrow_mut().push(u);
            bat.borrow_mut().push(u);
        }
        // (upstream 5e4c3fb4, the official reborn_mask): a member 不屈 has already claimed (its stand-up
        // banked, indomPending) is skipped.
        let mut list: Vec<usize> = std::mem::take(&mut *bat.borrow_mut()).into_iter().filter(|&x| !bt.units[x].alive && !bt.units[x].removed
            && !crate::jsv::truthy(bt.units[x].mem.get("indomPending"))).collect();
        // egirReviveScan: board-left first, bottom first inside a column, then id
        list.sort_by(|&a, &c| (board_col(bt, a), bt.units[a].tile_r, bt.units[a].id).cmp(&(board_col(bt, c), bt.units[c].tile_r, bt.units[c].id)));
        for u in list { if revs.get() >= max { break; } rv(bt, u); }
      })); }
    let (m, s) = (members, start);
    b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if c.reason.as_deref() != Some("killed") || revived_by(c) || !m.contains(&u) || bt.units[u].kind != Kind::Op || knocked.borrow().contains(&u) { return; }
        knocked.borrow_mut().push(u);
        if s.depth.get() > 0 { batch.borrow_mut().push(u); return; }
        if revives.get() >= max || bt.units[u].alive || bt.units[u].removed { return; }
        revive(bt, u);
    }), 11.0, Owner::None, false);
}

/// core.js installVictoria(battle, pid, bb, members): members carrying equipment deal ×(base + per-stack · layers); at the
/// power tier, +ATK per item carried (normal / golden)
pub(super) fn install_victoria(b: &mut Battle, pid: &str, bb: serde_json::Map<String, Value>, members: Vec<usize>) {
    let (base, per) = (kits::num(bb.get("base_damage_scale"), 1.0), kits::num(bb.get("damage_scale_per_stack"), 0.0));
    let (p1, m1) = (pid.to_string(), members.clone());
    let apply: Rc<dyn Fn(&mut Battle)> = Rc::new(move |bt: &mut Battle| {
        let mul = base + per * bond_layers(bt, &p1, "victoriaShip");
        for &u in &m1 { if !bt.units[u].items.is_empty() { passive_buff(bt, u, "bond:victoria", vec![("dmgDealtMul".into(), mul)]); } }
    });
    apply(b);
    on_layers(b, pid, "victoriaShip", apply);
    if !reached(b, pid, "victoriaShip", kits::num(bb.get("power_bond_char_cnt"), 0.0)) { return; }
    let normal = kits::num(bb.get("atk_normal_equip"), 0.0);
    let golden = normal + kits::num(bb.get("atk_golden_equip"), 0.0);
    for u in members {
        let ids = b.units[u].items.clone();
        if ids.is_empty() { continue; }
        let mut add = kits::num(bb.get("power_atk"), 0.0);
        if bb.get("power_atk").map(|x| x.is_null()).unwrap_or(true) { for id in &ids { add += if id.ends_with("_b") { golden } else { normal }; } }
        if add > 0.0 { passive_buff(b, u, "bond:victoria:atk", direct_mods(add, 0.0, 0.0)); }
    }
}
