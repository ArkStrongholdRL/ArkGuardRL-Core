//! server/sim/content/bonds/regulation.js. Effect overrides, extra bonds and Arcane reveal.
use super::core::{install_egir_core, install_kazimierz_core, install_kjerag_core};
use super::{
    add_temp_layers, atk_of, bb_of, bond_layers, bond_record, buff_params, direct_mods, in_radius,
    is_ground_op, is_member, nb, on_field, on_layers, passive_buff, reached, revived_by,
    rider_defers, scaled, tagged, unit_at_k, DmgInfo, N8,
};
use crate::sim::content::{garrisons, kits, lethania, Kit, ProfileOv};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffSpec, Flags, Kind, Mods, Refresh, Side};
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

/// regulation.js DOC_REGEN_IV / DOC_REGEN_DUR: the 聚合 HP_RECOVERY_PER_SEC aura re-applied every 0.25 s for 0.5 s
const DOC_REGEN_IV: f64 = 0.25;
const DOC_REGEN_DUR: f64 = 0.5;
/// regulation.js docRecoverTarget(u, pid): 「我方单位」 — this player's deployed operators and summons
fn doc_recover_target(b: &Battle, u: usize, pid: &str) -> bool {
    let x = &b.units[u];
    x.alive && !x.removed && x.deployed && x.owner_id.as_deref() == Some(pid) && x.side == Side::Ally && (x.kind == Kind::Op || x.kind == Kind::Token)
}
/// support inRange(m, a) for an ally target: its tile key in m's range keys
fn ally_in_range(b: &Battle, m: usize, a: usize) -> bool { b.units[m].range_keys.contains(&(b.units[a].tile_r * crate::sim::COLS + b.units[a].tile_c)) }
/// regulation.js installDoc: every 0.25 s each on-field 【医】 member gives the 我方单位 in its range a 0.5 s HP-regen buff (ATK ×
/// (heal_base + per_stack × layers); 生命回复速度, not a heal); every second their element gauges recover and at the power
/// count the operators in range hold the strongest 庇护 (dropped at the next check once no member covers them)
pub(super) fn install_doc(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "docShip", eff, "act3autochess_bond_eff_doc");
    let three = reached(b, pid, "docShip", nb(&bb, "power_bond_char_cnt"));
    let pid = pid.to_string();
    let members = Rc::new(members);
    { let (pid, members, bb) = (pid.clone(), members.clone(), bb.clone());
      b.every(DOC_REGEN_IV, Rc::new(move |bt: &mut Battle, _h: &crate::sim::hooks::SchedRef| {
        let l = bond_layers(bt, &pid, "docShip");
        let heal_r = nb(&bb, "heal_base") + nb(&bb, "heal_per_stack") * l;
        if !(heal_r > 0.0) { return; }
        for &m in members.iter() {
            if !on_field(bt, m) { continue; }
            let v = heal_r * atk_of(bt, m);
            if !(v > 0.0) { continue; }
            let key = format!("bond:doc:regen:{}", bt.units[m].id);
            for i in 0..bt.ally_units.len() {
                let a = bt.ally_units[i];
                if !doc_recover_target(bt, a, &pid) || !ally_in_range(bt, m, a) { continue; }
                let mut bs = BuffSpec::new(&key); bs.duration = Some(DOC_REGEN_DUR); bs.source = Some(m); bs.mods = Some(vec![("hpRegen".into(), v)]);
                bt.add_buff(a, bs);
            }
        }
      }), crate::sim::hooks::Owner::None, false); }
    let sheltered: Rc<std::cell::RefCell<Vec<usize>>> = Default::default();
    b.every(1.0, Rc::new(move |bt: &mut Battle, _h: &crate::sim::hooks::SchedRef| {
        let l = bond_layers(bt, &pid, "docShip");
        let ep_r = nb(&bb, "ep_heal_base") + nb(&bb, "ep_heal_per_stack") * l;
        let res = if three { nb(&bb, "damage_res_base") + nb(&bb, "damage_res_per_stack") * l } else { 0.0 };
        let mut covered: Vec<(usize, f64)> = vec![];
        for &m in members.iter() {
            if !on_field(bt, m) { continue; }
            let atk = atk_of(bt, m);
            for i in 0..bt.ally_units.len() {
                let a = bt.ally_units[i];
                { let x = &bt.units[a]; if !x.alive || x.owner_id.as_deref() != Some(pid.as_str()) || !ally_in_range(bt, m, a) { continue; } }
                // no EP_RECOVERY_PER_SEC in the engine: a 1 s healElement on the same 「我方单位」 as the HP aura
                if ep_r > 0.0 && doc_recover_target(bt, a, &pid) { bt.heal_element(a, ep_r * atk, None); }
                // 庇护: 「所有干员」 only, strongest of the overlapping members
                if res > 0.0 && bt.units[a].kind == Kind::Op {
                    match covered.iter_mut().find(|x| x.0 == a) { Some(c) => { if res > c.1 { c.1 = res; } } None => covered.push((a, res)) }
                }
            }
        }
        for &(a, v) in &covered {
            passive_buff(bt, a, "bond:doc:res", vec![("dmgTakenMul".into(), crate::jsmath::max(0.0, 1.0 - v))]);
            if !sheltered.borrow().contains(&a) { sheltered.borrow_mut().push(a); }
        }
        let list = sheltered.borrow().clone();
        for a in list {
            if covered.iter().any(|x| x.0 == a) { continue; }
            bt.remove_buff_key(a, "bond:doc:res");
            sheltered.borrow_mut().retain(|&x| x != a);
        }
    }), crate::sim::hooks::Owner::None, false);
}

/// regulation.js installSargon2: member skill start → ASPD stacks for every member on the field; 6: the tile listener
/// (slow on the enemies in a member's range, periodic arts damage + bind, and a second pulse while a member's skill runs)
pub(super) fn install_sargon2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "sargonShip", eff, "act3autochess_bond_eff_sargon");
    let tile = bb_of(b, "sargonShip", eff, "act3autochess_bond_eff_sargon_power[tile_listener]");
    let pw = bb_of(b, "sargonShip", eff, "act3autochess_bond_eff_sargon_power");
    let power = reached(b, pid, "sargonShip", nb(&pw, "power_bond_char_cnt"));
    let max_stacks = crate::jsmath::max(1.0, kits::num(bb.get("max_buff_stack_cnt"), 25.0).floor());
    let members = Rc::new(members);
    let (m1, p1, bb1) = (members.clone(), pid.to_string(), bb.clone());
    b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if !m1.contains(&u) { return; }
        let l = bond_layers(bt, &p1, "sargonShip");
        let dur = nb(&bb1, "base_time") + nb(&bb1, "time_per_stack") * l;
        if !(dur > 0.0) { return; }
        for &m in m1.iter() {
            if !on_field(bt, m) { continue; }
            let mut bs = BuffSpec::new("bond:sargon"); bs.duration = Some(dur); bs.refresh = Some(Refresh::Independent); bs.max_stacks = Some(max_stacks);
            bs.mods = Some(vec![("aspd".into(), nb(&bb1, "base_attack_speed"))]);
            bt.add_buff(m, bs);
        }
    }), 0.0, Owner::None, false);
    if !power { return; }
    // One persistent sand tile per member skill cast (ON_SKILL_START → FindNearestTileInRangeToBB, WALK_ONLY); the tile
    // stays for the battle. Per enemy on sand: the slow (doubled inside a casting member's range), mag_damage (bind, then
    // the pulse) after first_trigger_interval then every interval, mag_damage_2 every 1 s while a casting member covers it.
    const SLOW: &str = "act3autochess_bond_eff_sargon_power[tile_buff][slow]";
    const MAG: &str = "act3autochess_bond_eff_sargon_power[tile_buff][mag_damage]";
    const MAG2: &str = "act3autochess_bond_eff_sargon_power[tile_buff][mag_damage_2]";
    let sg = Rc::new(SargonSand { pid: pid.to_string(), tile: tile.clone(), members: members.clone(), sand: Default::default(), tracked: Default::default() });
    let (s1, m1) = (sg.clone(), members.clone());
    b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if !m1.contains(&u) || !on_field(bt, u) { return; }
        if let Some(k) = sargon_nearest_sand(bt, &s1, u) { s1.sand.borrow_mut().push(k); }
        if !s1.sand.borrow().is_empty() { sargon_scan(bt, &s1); }
    }), 0.0, Owner::None, false);
    let (s2, m2) = (sg.clone(), members.clone());
    b.on("skillEnd", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if !m2.contains(&u) || s2.sand.borrow().is_empty() { return; }
        sargon_scan(bt, &s2);
    }), 0.0, Owner::None, false);
    let s3 = sg;
    b.on("tick", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| { if !s3.sand.borrow().is_empty() { sargon_scan(bt, &s3); } }), 0.0, Owner::None, false);
    let _ = (SLOW, MAG, MAG2);
}
/// installSargon2's sand state: the sand tile keys (Set order) and the tracked enemies (Map order) with their slow state
struct SargonSand { pid: String, tile: serde_json::Map<String, Value>, members: Rc<Vec<usize>>, sand: std::cell::RefCell<Vec<i32>>,
    tracked: std::cell::RefCell<Vec<(usize, Rc<std::cell::RefCell<(Option<bool>, Option<f64>)>>)>> }
/// regulation.js sargonSlow(tileBb, slowKey, layers, aura): clamped by slow_max, then doubled without a second clamp
fn sargon_slow(tile: &serde_json::Map<String, Value>, layers: f64, aura: bool) -> f64 {
    const SLOW: &str = "act3autochess_bond_eff_sargon_power[tile_buff][slow]";
    let mut slow = scaled(tile, &format!("{}.slow_base", SLOW), &format!("{}.slow_per_stack", SLOW), layers, &format!("{}.slow_max", SLOW));
    if aura { slow += slow; }
    slow
}
/// nearestSandTile(unit): the nearest (squared Euclidean, then row, then col) walkable non-sand tile of the range
fn sargon_nearest_sand(b: &Battle, sg: &SargonSand, u: usize) -> Option<i32> {
    let keys = &b.units[u].range_keys;
    if keys.is_empty() { return None; }
    let (ur, uc) = (b.units[u].tile_r, b.units[u].tile_c);
    let mut best: Option<(i32, i32, i32, i32)> = None; // (r, c, k, d)
    for &k in keys {
        let r = k.div_euclid(crate::sim::COLS);
        let c = k - r * crate::sim::COLS;
        if sg.sand.borrow().contains(&k) || !b.grid.walkable_ign(r, c, false) { continue; }
        let (dr, dc) = (r - ur, c - uc);
        let d = dr * dr + dc * dc;
        if best.map(|x| d < x.3 || (d == x.3 && (r < x.0 || (r == x.0 && c < x.1)))).unwrap_or(true) { best = Some((r, c, k, d)); }
    }
    best.map(|x| x.2)
}
/// castingCovers(e): a member on the field whose skill is active has `e` in its range
fn sargon_casting_covers(b: &Battle, sg: &SargonSand, e: usize) -> bool {
    for &m in sg.members.iter() {
        if !on_field(b, m) || !b.units[m].skill.as_ref().map(|s| s.active).unwrap_or(false) { continue; }
        if kits::body_in_range(b, e, &b.units[m].range_keys) { return true; }
    }
    false
}
/// pulse(e, baseKey, perKey, maxKey): sourceless BUFF arts damage of the current layers
fn sargon_pulse(b: &mut Battle, sg: &SargonSand, e: usize, mag: &str) {
    if !b.units[e].alive || b.finished { return; }
    let amount = scaled(&sg.tile, &format!("{}.magic_damage_base", mag), &format!("{}.magic_damage_per_stack", mag), bond_layers(b, &sg.pid, "sargonShip"), &format!("{}.magic_damage_max", mag));
    if !(amount > 0.0) { return; }
    b.deal_damage(None, e, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), attack_type: Some("BUFF".into()), tags: vec!["bond:sargon".into(), "periodic".into()], ..Default::default() });
}
type SargonEnemySt = Rc<std::cell::RefCell<(Option<bool>, Option<f64>)>>;
/// applySlow(e, st): (re)write the infinite slow when the aura or the slow value changed (or the buff is gone)
fn sargon_apply_slow(b: &mut Battle, sg: &SargonSand, e: usize, st: &SargonEnemySt) {
    let aura = sargon_casting_covers(b, sg, e);
    let slow = sargon_slow(&sg.tile, bond_layers(b, &sg.pid, "sargonShip"), aura);
    if st.borrow().0 == Some(aura) && st.borrow().1 == Some(slow) && b.units[e].find_buff("bond:sargon:slow").is_some() { return; }
    *st.borrow_mut() = (Some(aura), Some(slow));
    let mut bs = BuffSpec::new("bond:sargon:slow"); bs.duration = Some(f64::INFINITY); bs.refresh = Some(Refresh::Replace);
    bs.mods = Some(vec![("moveMul".into(), crate::jsmath::max(0.0, 1.0 - slow))]);
    b.add_buff(e, bs);
}
fn sargon_mine(b: &Battle, sg: &SargonSand, e: usize, st: &SargonEnemySt) -> bool {
    sg.tracked.borrow().iter().find(|x| x.0 == e).map(|x| Rc::ptr_eq(&x.1, st)).unwrap_or(false) && b.units[e].alive && !b.finished
        && crate::sim::body::body_in_keys(&b.units[e], &sg.sand.borrow())
}
/// arm(e, st): mag_damage after first_trigger_interval then every interval (bind before the pulse); mag_damage_2 every 1 s
fn sargon_arm(b: &mut Battle, sg: &Rc<SargonSand>, e: usize, st: &SargonEnemySt) {
    const MAG: &str = "act3autochess_bond_eff_sargon_power[tile_buff][mag_damage]";
    const MAG2: &str = "act3autochess_bond_eff_sargon_power[tile_buff][mag_damage_2]";
    let mag_iv = kits::num(sg.tile.get(&format!("{}.interval", MAG)), 5.0);
    let mag_first = kits::num(sg.tile.get(&format!("{}.first_trigger_interval", MAG)), mag_iv);
    if mag_first > 0.0 && mag_iv > 0.0 {
        let lp: Rc<std::cell::RefCell<Option<crate::sim::hooks::SchedFn>>> = Default::default();
        let (sg1, st1, lp1) = (sg.clone(), st.clone(), lp.clone());
        let f: crate::sim::hooks::SchedFn = Rc::new(move |bt: &mut Battle, _s| {
            if !sargon_mine(bt, &sg1, e, &st1) { return; }
            let bind = kits::num(sg1.tile.get(&format!("{}.unmovable_duration", MAG)), 0.0);
            if bind > 0.0 { bt.apply_status(e, "bind", crate::sim::status::StatusOpts { duration: Some(bind), ..Default::default() }); }
            if bt.units[e].alive { sargon_pulse(bt, &sg1, e, MAG); }
            if sargon_mine(bt, &sg1, e, &st1) { let g = lp1.borrow().clone().unwrap(); bt.after(mag_iv, g, Owner::None, false); }
        });
        *lp.borrow_mut() = Some(f.clone());
        b.after(mag_first, f, Owner::None, false);
    }
    let lp2: Rc<std::cell::RefCell<Option<crate::sim::hooks::SchedFn>>> = Default::default();
    let (sg2, st2, l2) = (sg.clone(), st.clone(), lp2.clone());
    let f2: crate::sim::hooks::SchedFn = Rc::new(move |bt: &mut Battle, _s| {
        if !sargon_mine(bt, &sg2, e, &st2) { return; }
        if sargon_casting_covers(bt, &sg2, e) { sargon_pulse(bt, &sg2, e, MAG2); }
        if sargon_mine(bt, &sg2, e, &st2) { let g = l2.borrow().clone().unwrap(); bt.after(1.0, g, Owner::None, false); }
    });
    *lp2.borrow_mut() = Some(f2.clone());
    b.after(1.0, f2, Owner::None, false);
}
/// leave(e): untrack and drop the slow
fn sargon_leave(b: &mut Battle, sg: &SargonSand, e: usize) {
    let i = match sg.tracked.borrow().iter().position(|x| x.0 == e) { Some(i) => i, None => return };
    sg.tracked.borrow_mut().remove(i);
    if b.units[e].find_buff("bond:sargon:slow").is_some() { b.remove_buff_key(e, "bond:sargon:slow"); }
}
/// scan(): track the enemies now on sand (slow + arm on entry, slow refresh after), untrack the others
fn sargon_scan(b: &mut Battle, sg: &Rc<SargonSand>) {
    if sg.sand.borrow().is_empty() { return; }
    let mut seen: Vec<usize> = vec![];
    let mut i = 0usize;
    while i < b.enemies.len() {
        let e = b.enemies[i]; i += 1;
        seen.push(e);
        let on = b.units[e].alive && crate::sim::body::body_in_keys(&b.units[e], &sg.sand.borrow());
        if !on { if sg.tracked.borrow().iter().any(|x| x.0 == e) { sargon_leave(b, sg, e); } continue; }
        let st = sg.tracked.borrow().iter().find(|x| x.0 == e).map(|x| x.1.clone());
        match st {
            None => {
                let st: SargonEnemySt = Rc::new(std::cell::RefCell::new((None, None)));
                sg.tracked.borrow_mut().push((e, st.clone()));
                sargon_apply_slow(b, sg, e, &st);
                sargon_arm(b, sg, e, &st);
            }
            Some(st) => sargon_apply_slow(b, sg, e, &st),
        }
    }
    let keys: Vec<usize> = sg.tracked.borrow().iter().map(|x| x.0).collect();
    for e in keys { if !seen.contains(&e) { sargon_leave(b, sg, e); } }
}

/// regulation.js nearestOpen(battle, fromR, fromC, radius): the nearest (Manhattan) free standable tile within `radius` (Chebyshev)
fn nearest_open(b: &Battle, fr: i32, fc: i32, radius: i32) -> Option<(i32, i32)> {
    let rc = b.rect;
    let mut best = None; let mut bd = i32::MAX;
    for r in rc.r0..=rc.r1 { for c in rc.c0..=rc.c1 {
        if (r - fr).abs().max((c - fc).abs()) > radius { continue; }
        if !b.grid.can_stand(r, c, false) { continue; }
        if b.unit_at(r, c).is_some() || b.down_on(r, c, None) { continue; }
        let d = (r - fr).abs() + (c - fc).abs();
        if d < bd { bd = d; best = Some((r, c)); }
    } }
    best
}
/// regulation.js installKjerag2: the 盟约 谢拉格 damage (without its cold wind); 6: at battle start the 雪山巨人 (the enemy
/// record enemy_9024_acsgnt as an allied token, ATK / HP by floor(layers / BondBuff.stackStep)) near the first member
pub(super) fn install_kjerag2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    const GIANT: &str = "enemy_9024_acsgnt";
    let bb = bb_of(b, "kjeragShip", eff, "act3autochess_bond_eff_kjerag");
    let mut legacy = bb.clone(); legacy.insert("power_bond_char_cnt".into(), 0.into());
    install_kjerag_core(b, pid, &legacy, &members);
    let power = bb_of(b, "kjeragShip", eff, "act3autochess_bond_eff_kjerag_power");
    let pc = power.get("power_bond_char_cnt").filter(|x| crate::jsv::truthy(Some(x))).or(bb.get("power_bond_char_cnt")).cloned();
    if !reached(b, pid, "kjeragShip", kits::num(pc.as_ref(), 0.0)) { return; }
    let p = pid.to_string();
    b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| {
        let anchor = match members.first() { Some(&a) => a, None => return };
        let tile = match nearest_open(bt, bt.units[anchor].tile_r, bt.units[anchor].tile_c, 5) { Some(t) => t, None => return };
        let raw = match bt.data.get_enemy(GIANT) { Some(e) => e.raw.clone(), None => return };
        if raw.is_null() { return; }
        let tb = raw.get("talents").and_then(|t| t.get("bb")).cloned().unwrap_or(Value::Object(Default::default()));
        let n = |k: &str, d: f64| kits::num(tb.get(k), d);
        let step = n("BondBuff.stackStep", 0.0);
        let steps = if step > 0.0 { (bond_layers(bt, &p, "kjeragShip") / step).floor() } else { 0.0 };
        let atk_mul = 1.0 + n("BondBuff.base_atk", 0.0) + n("BondBuff.attack_per_stack", 0.0) * steps;
        let hp_mul = 1.0 + n("BondBuff.base_max_hp", 0.0) + n("BondBuff.max_hp_per_stack", 0.0) * steps;
        let st = raw.get("stats").cloned().unwrap_or(Value::Object(Default::default()));
        let block_cnt = n("BlockEnemy.block_cnt", kits::num(st.get("blockCnt"), f64::NAN));
        let stats = vec![("atk".to_string(), kits::num(st.get("atk"), 0.0) * atk_mul), ("maxHp".to_string(), kits::num(st.get("maxHp"), 0.0) * hp_mul),
            ("blockCnt".to_string(), block_cnt), ("moveSpeed".to_string(), kits::num(st.get("moveSpeed"), 0.4)), ("rangeRadius".to_string(), kits::num(st.get("rangeRadius"), 2.4))];
        // def: { ...raw, id, profession CASTER, attackKind ranged, dmgType arts, canHitFly, projectile bolt, rangeGrid [[0, 0]] }
        let mut d: Value = (*raw).clone();
        for (k, v) in [("id", Value::from(GIANT)), ("profession", "CASTER".into()), ("attackKind", "ranged".into()), ("dmgType", "arts".into()), ("canHitFly", true.into()), ("projectile", "bolt".into()), ("rangeGrid", serde_json::json!([[0, 0]]))] { d[k] = v; }
        let def = Rc::new(crate::sim::summons::normalize_inline_token(GIANT, &d));
        let kit = giant_kit(&raw);
        spawn_pursuer_token(bt, anchor, def, tile.0, tile.1, stats, kit);
    }), 0.0, Owner::None, true);
}
/// battle.spawnToken(anchor, id, row, col, { def, anySource, lethaniaPursuit: true, position: { x: col, y: row }, stats, kit }):
/// an allied token of the anchor's player that pursues on continuous coordinates (no `_occ` check)
fn spawn_pursuer_token(b: &mut Battle, owner: usize, def: Rc<crate::sim::defs::OpDef>, row: i32, col: i32, stats: Vec<(String, f64)>, kit: Kit) -> Option<usize> {
    let pid = b.units[owner].owner_id.clone();
    let pi = b.player_index(pid.as_deref()).or(b.units[owner].player);
    if !b.grid.in_rect(row, col) { return None; }
    let dir = b.units[owner].dir;
    let skin = b.units[owner].skin.clone();
    let u = b.make_ally(pi, def, Kind::Token, row, col, None, dir, skin);
    b.units[u].owner_unit = Some(owner);
    b.units[u].mem.insert("lethaniaPursuit".into(), true.into()); b.units[u].leth_pursuit = true;
    b.mem.insert("_lethaniaPursuers".into(), true.into()); b.mem_bits |= 2;
    for (k, v) in &stats {
        if !v.is_finite() { continue; }
        let x = &mut b.units[u].base;
        match k.as_str() { "maxHp" => x.max_hp = *v, "atk" => x.atk = *v, "blockCnt" => x.block_cnt = *v, "moveSpeed" => x.move_speed = *v, "rangeRadius" => x.range_radius = *v, o => todo!("spawnToken stats key {}", o) }
    }
    b.setup_unit_with(u, Some(kit));
    if !b.deploy(u, crate::sim::deploy::DeployOpts { mobile_position: Some((col as f64, row as f64)), ..Default::default() }) {
        b.units[u].removed = true; b.off_owner(&Owner::Unit(u)); return None;
    }
    Some(u)
}
const GIANT_SIT: &str = "kjerag:giant:sit";
/// regulation.js giantKit(raw): 不眠雪山 — 覆雪坐定 (noMove, sit splash, FrozenBreak) ⇄ 覆雪苏醒 (pursuit, wake splash)
fn giant_kit(raw: &Value) -> Kit {
    let tb = raw.get("talents").and_then(|t| t.get("bb")).cloned().unwrap_or(Value::Null);
    let skill_bb = |key: &str| raw.get("skills").and_then(|x| x.as_array()).and_then(|a| a.iter().find(|s| s.get("prefabKey").and_then(|x| x.as_str()) == Some(key)).and_then(|s| s.get("bb").cloned())).unwrap_or(Value::Null);
    let st = raw.get("stats").cloned().unwrap_or(Value::Null);
    let radius = kits::num(st.get("rangeRadius"), 2.4);
    let sit_splash = kits::num(tb.get("BlockEnemy.attack@ability_range_radius"), 1.5);
    let wake_splash = kits::num(skill_bb("PowerAttack").get("range_radius"), 1.1);
    let wake_after = kits::num(tb.get("SwitchMode.interval"), 5.0);
    let sit_range = kits::num(skill_bb("Switch2Snowy").get("range_radius"), 0.8);
    let frozen_scale = kits::num(tb.get("FrozenBreak.atk_scale"), 3.5);
    let set_splash = |bt: &mut Battle, unit: usize, r: f64| {
        if let Some(p0) = bt.units[unit].profile.as_ref() { if p0.splash_radius != r { let mut p = (**p0).clone(); p.splash_radius = r; bt.units[unit].profile = Some(Rc::new(p)); } }
    };
    let sit = Rc::new(move |bt: &mut Battle, unit: usize| {
        bt.units[unit].mem.insert("kjeragMode".into(), "sit".into());
        bt.units[unit].mem.insert("kjeragQuiet".into(), 0.into());
        set_splash(bt, unit, sit_splash);
        // install runs before deploy, while the token is still not alive (allowDead)
        let mut bs = BuffSpec::new(GIANT_SIT); bs.persist = true; bs.refresh = Some(Refresh::Replace); bs.allow_dead = true; bs.flags = Some(Flags::of(&["noMove"]));
        bt.add_buff(unit, bs);
    });
    let wake = Rc::new(move |bt: &mut Battle, unit: usize| {
        bt.units[unit].mem.insert("kjeragMode".into(), "awake".into());
        bt.units[unit].mem.insert("kjeragQuiet".into(), 0.into());
        set_splash(bt, unit, wake_splash);
        bt.remove_buff_key(unit, GIANT_SIT);
    });
    Kit {
        trait_: Some(ProfileOv { attack: Some("ranged".into()), dmg_type: Some("arts".into()), projectile: Some("bolt".into()), can_hit_fly: Some(true), attack_range_radius: Some(radius),
            strict_attack_range: Some(true), splash_radius: Some(sit_splash), splash_scale: Some(1.0), ..Default::default() }),
        install: Some(Rc::new(move |bt: &mut Battle, unit: usize| {
            bt.units[unit].motion = "GROUND".into();
            sit(bt, unit);
            bt.on("attack", Rc::new(move |b2: &mut Battle, c: &mut Ctx| {
                if c.attacker == Some(unit) && !c.is_skill { b2.units[unit].mem.insert("kjeragQuiet".into(), 0.into()); }
            }), 0.0, Owner::Unit(unit), false);
            bt.on("hit", Rc::new(move |b2: &mut Battle, c: &mut Ctx| {
                if c.source != Some(unit) || b2.units[unit].mem.get("kjeragMode").and_then(|x| x.as_str()) != Some("sit") { return; }
                let d = match &c.info { Some(d) if !d.borrow().cancel => d.clone(), _ => return };
                let t = match c.target { Some(t) => t, None => return };
                if b2.units[t].find_buff("freeze").is_none() { return; }
                d.borrow_mut().mul *= frozen_scale;
                b2.remove_buff_key(t, "freeze");
            }), 0.0, Owner::Unit(unit), false);
            let (sit2, wake2) = (sit.clone(), wake.clone());
            bt.on("tick", Rc::new(move |b2: &mut Battle, c: &mut Ctx| {
                if !b2.units[unit].alive { return; }
                let dt = c.dt;
                if b2.units[unit].mem.get("kjeragMode").and_then(|x| x.as_str()) == Some("sit") {
                    set_splash(b2, unit, sit_splash);
                    let q = kits::num(b2.units[unit].mem.get("kjeragQuiet"), 0.0) + dt;
                    b2.units[unit].mem.insert("kjeragQuiet".into(), q.into());
                    if q + 1e-9 >= wake_after { wake2(b2, unit); }
                } else {
                    set_splash(b2, unit, wake_splash);
                    let r2 = sit_range * sit_range;
                    let mut i = 0;
                    while i < b2.enemies.len() {
                        let e = b2.enemies[i]; i += 1;
                        if !b2.units[e].alive || !b2.units[e].deployed { continue; }
                        let (dx, dy) = (b2.units[e].x - b2.units[unit].x, b2.units[e].y - b2.units[unit].y);
                        if dx * dx + dy * dy <= r2 + 1e-9 { sit2(b2, unit); break; }
                    }
                }
                lethania::pursue_ground_enemy(b2, unit, dt);
            }), 0.0, Owner::Unit(unit), false);
        })),
        ..Default::default()
    }
}

/// regulation.js rider(dmg): 流失, element (gauge / 元素伤害), ADDITION and addition / dot / periodic instances
fn rider(d: &DmgInfo) -> bool {
    tagged(d, "hpLoss") || d.typ == "element" || d.typ == "elemental" || d.attack_type == "ADDITION" || d.tags.iter().any(|t| t == "addition" || t == "dot" || t == "periodic")
}
/// regulation.js kazimierzRiderSkips(dmg): a cancelled modifier, 流失, or attack type ADDITION (addition / bond:kazimierz tags)
fn kazimierz_rider_skips(d: &DmgInfo) -> bool {
    d.cancel || tagged(d, "hpLoss") || d.attack_type == "ADDITION" || tagged(d, "addition") || tagged(d, "bond:kazimierz")
}

/// regulation.js installYan2: members ATK +(base + per·L); 6: every non-rider hit of a member adds a random element's
/// gauge (ATK × scale); 6 (enemy): every 0.5 s the enemies' burst locks run (rate) faster
/// RandomSetter [1, 6): SANITY 神经, WATER 侵蚀, FIRE 灼燃, DARK 凋亡, ANGER 狂躁 (upstream 7572afaa).
const YAN_ELEMENTS: [&str; 5] = ["neural", "erosion", "burn", "apoptosis", "rampage"];
pub(super) fn install_yan2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "yanShip", eff, "act3autochess_bond_eff_yan");
    let enemy = bb_of(b, "yanShip", eff, "act3autochess_bond_eff_yan[enemy]");
    let members = Rc::new(members);
    let apply: Rc<dyn Fn(&mut Battle)> = { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone()); Rc::new(move |bt: &mut Battle| {
        let mods = direct_mods(nb(&bb, "atk_base") + nb(&bb, "atk_per_stack") * bond_layers(bt, &p, "yanShip"), 0.0, 0.0);
        for &u in m.iter() { passive_buff(bt, u, "bond:yan", mods.clone()); }
    }) };
    apply(b);
    on_layers(b, pid, "yanShip", apply);
    { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone());
      b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.source { Some(u) if m.contains(&u) => u, _ => return };
        let t = match c.target { Some(t) if bt.units[t].side == Side::Enemy && bt.units[t].alive => t, _ => return };
        let d = match &c.info { Some(d) => d.clone(), None => return };
        if { let x = d.borrow(); rider(&x) || tagged(&x, "bond:yan") } { return; }
        if !reached(bt, &p, "yanShip", nb(&bb, "power_bond_char_cnt")) { return; }
        let scale = scaled(&bb, "ex_atk_scale_base", "ex_atk_scale_per_stack", bond_layers(bt, &p, "yanShip"), "ex_atk_scale_max");
        if !(scale > 0.0) { return; }
        let roll = (bt.rng.next() * YAN_ELEMENTS.len() as f64).floor() as usize;
        let element = YAN_ELEMENTS.get(roll).copied().unwrap_or("burn");
        let amount = scale * atk_of(bt, u);
        // battle.dealElementDamage({ source: u, target: t, amount, element, tags })
        bt.deal_damage_req(Some(u), Some(u), t, crate::sim::attack::DmgOpts { amount, typ: "element".into(), element: Some(element.into()), tags: vec!["bond:yan".into()], ..Default::default() }, None);
      }), 0.0, Owner::None, false); }
    if !reached(b, pid, "yanShip", nb(&enemy, "power_bond_char_cnt")) { return; }
    let p = pid.to_string();
    b.every(0.5, Rc::new(move |bt: &mut Battle, _s| {
        let rate = scaled(&enemy, "ep_break_recover_speed_base", "ep_break_recover_speed_per_stack", bond_layers(bt, &p, "yanShip"), "ep_break_recover_speed_max");
        if !(rate > 0.0) { return; }
        for i in 0..bt.enemies.len() {
            let e = bt.enemies[i];
            if !bt.units[e].alive { continue; }
            for bf in &bt.units[e].buffs {
                let mut x = bf.borrow_mut();
                if x.flags.map(|f| f.has("burstLock")).unwrap_or(false) && x.time_left.is_finite() { x.time_left -= 0.5 * rate; }
            }
        }
    }), Owner::None, false);
}

/// regulation.js installSiracusa2: a member's deployment → ASPD for a while; 6: a member's non-rider hit has `prob` to put a
/// random abnormal status on its target, and every second each enemy with ≥ limit abnormal states hurts the enemies around it
const SIRACUSA_STATUS: [&str; 6] = ["stun", "fear", "attract", "cold", "palsy", "groundbind"];
/// regulation.js abnormalCount(u)
fn abnormal_count(b: &mut Battle, u: usize) -> f64 {
    let f = b.units[u].s().flags;
    let mut n = 0.0;
    for k in ["stun", "cold", "fear", "attract", "groundbind"] { if f.has(k) { n += 1.0; } }
    if b.units[u].buffs.iter().any(|x| x.borrow().status.as_deref() == Some("palsy")) { n += 1.0; }
    n
}
pub(super) fn install_siracusa2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "siracusaShip", eff, "act3autochess_bond_eff_siracusa");
    let members = Rc::new(members);
    let six = reached(b, pid, "siracusaShip", nb(&bb, "power_bond_char_cnt"));
    { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone());
      b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if m.contains(&u) => u, _ => return };
        let l = bond_layers(bt, &p, "siracusaShip");
        let dur = nb(&bb, "base_duration") + nb(&bb, "duration_per_stack") * l;
        if !(dur > 0.0) { return; }
        let mut bs = BuffSpec::new("bond:siracusa"); bs.duration = Some(dur);
        bs.mods = Some(vec![("aspd".into(), nb(&bb, "base_attack_speed") + nb(&bb, "attack_speed_per_stack") * l)]);
        bt.add_buff(u, bs);
      }), 0.0, Owner::None, false); }
    if !six { return; }
    let prob = nb(&bb, "prob");
    // siracusa_power create_cd 0.2 (EnsureBlackboardDefaultValue): a member does not roll again within 0.2 s of an
    // affliction; a miss does not start the window
    let create_cd = 0.2;
    let next_at: Rc<std::cell::RefCell<Vec<(usize, f64)>>> = Default::default();
    { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone());
      b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.source { Some(u) if m.contains(&u) => u, _ => return };
        let t = match c.target { Some(t) if bt.units[t].side == Side::Enemy && bt.units[t].alive => t, _ => return };
        let d = match &c.info { Some(d) => d.clone(), None => return };
        if { let x = d.borrow(); rider(&x) || tagged(&x, "bond:siracusa") } { return; }
        let now = bt.time;
        if now + 1e-9 < next_at.borrow().iter().find(|x| x.0 == u).map(|x| x.1).unwrap_or(0.0) { return; }
        if !(bt.rng.next() < prob) { return; }
        { let mut g = next_at.borrow_mut(); match g.iter_mut().find(|x| x.0 == u) { Some(x) => x.1 = now + create_cd, None => g.push((u, now + create_cd)) } }
        let dur = scaled(&bb, "ab_buff_duration_base", "ab_buff_duration_per_stack", bond_layers(bt, &p, "siracusaShip"), "ab_buff_duration_max");
        let status = SIRACUSA_STATUS.get((bt.rng.next() * SIRACUSA_STATUS.len() as f64).floor() as usize).copied();
        if let Some(s) = status { if dur > 0.0 { bt.apply_status(t, s, crate::sim::status::StatusOpts { duration: Some(dur), source: Some(u), ..Default::default() }); } }
      }), 0.0, Owner::None, false); }
    let limit = kits::num(bb.get("abnormal_buff_count_limit"), 2.0);
    let (p, m) = (pid.to_string(), members);
    b.every(1.0, Rc::new(move |bt: &mut Battle, _s| {
        let amount = nb(&bb, "damage_value_base") + nb(&bb, "damage_value_per_stack") * bond_layers(bt, &p, "siracusaShip");
        if !(amount > 0.0) { return; }
        let credit = m.first().copied();
        // `for (const e of battle.enemies)`: the live array, by index
        let mut i = 0;
        while i < bt.enemies.len() {
            let e = bt.enemies[i];
            i += 1;
            if !bt.units[e].alive || abnormal_count(bt, e) < limit { continue; }
            let mut j = 0;
            while j < bt.enemies.len() {
                let o = bt.enemies[j];
                j += 1;
                let (ex, ey) = (bt.units[e].x, bt.units[e].y);
                if !bt.units[o].alive || !in_radius(bt, o, ex, ey, 1.1) { continue; }
                bt.deal_damage_req(None, credit, o, crate::sim::attack::DmgOpts { amount, typ: "true".into(), attack_type: Some("BUFF".into()), tags: vec!["bond:siracusa".into(), "periodic".into()], ..Default::default() }, None);
            }
        }
    }), Owner::None, false);
}

/// regulation.js installKazimierz2: the 盟约 ATK stacking; 6: a member's [ex_damage] window (ex_damage_duration, default 20 s,
/// restarted — not extended — by every new deployment and every skill cast) makes its hits carry ATK × |scale| true
/// ADDITION damage (element / dot / periodic hits: one tick later); a ground member knocked out is replaced from the bench
pub(super) fn install_kazimierz2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "kazimierzShip", eff, "act3autochess_bond_eff_kazimierz");
    let members = Rc::new(members);
    install_kazimierz_core(b, pid, &bb, &members);
    if !reached(b, pid, "kazimierzShip", nb(&bb, "power_bond_char_cnt")) { return; }
    let duration = kits::num(bb.get("ex_damage_duration"), 20.0);
    let until: Rc<std::cell::RefCell<Vec<(usize, f64)>>> = Default::default();
    let member = { let p = pid.to_string(); Rc::new(move |bt: &Battle, u: usize| bt.units[u].owner_id.as_deref() == Some(p.as_str()) && is_member(bt, u, "kazimierzShip")) };
    let open = { let un = until.clone(); Rc::new(move |u: usize, at: f64| { if duration > 0.0 { let mut g = un.borrow_mut(); match g.iter_mut().find(|x| x.0 == u) { Some(x) => x.1 = at + duration, None => g.push((u, at + duration)) } } }) };
    for &u in members.iter() { if on_field(b, u) { let da = b.units[u].deployed_at; open(u, if da.is_finite() { da } else { b.time }); } }
    { let (mb, op) = (member.clone(), open.clone());
      // a tile move also emits deploy (battle/tiles.js); ON_BUFF_START is a new deployment, not a move
      b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if crate::jsv::truthy(c.extra.get("move")) || !mb(bt, u) { return; }
        op(u, bt.time);
      }), 0.0, Owner::None, false); }
    { let (mb, op) = (member.clone(), open.clone());
      b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if !mb(bt, u) { return; }
        op(u, bt.time);
      }), 0.0, Owner::None, false); }
    { let (p, bb, mb, un) = (pid.to_string(), bb.clone(), member.clone(), until.clone());
      b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.source { Some(u) if mb(bt, u) => u, _ => return };
        let t = match c.target { Some(t) if bt.units[t].side == Side::Enemy && bt.units[t].alive => t, _ => return };
        let d = match &c.info { Some(d) => d.clone(), None => return };
        if kazimierz_rider_skips(&d.borrow()) { return; }
        let end = match un.borrow().iter().find(|x| x.0 == u) { Some(x) => x.1, None => return };
        if bt.time > end + 1e-9 { return; }
        let scale = scaled(&bb, "ex_atk_scale_base", "ex_atk_scale_per_stack", bond_layers(bt, &p, "kazimierzShip"), "ex_atk_scale_max").abs();
        if !(scale > 0.0) { return; }
        let amount = scale * atk_of(bt, u);
        let deal = Rc::new(move |b2: &mut Battle, _s: &crate::sim::hooks::SchedRef| {
            if !b2.units[t].alive || b2.units[t].removed { return; }
            b2.deal_damage_req(Some(u), Some(u), t, crate::sim::attack::DmgOpts { amount, typ: "true".into(), attack_type: Some("ADDITION".into()), tags: vec!["addition".into(), "bond:kazimierz".into()], ..Default::default() }, None);
        });
        if rider_defers(&d.borrow()) { bt.after(0.0, deal, Owner::Unit(u), false); }
        else { let s: crate::sim::hooks::SchedRef = Rc::new(std::cell::RefCell::new(crate::sim::hooks::SchedState { due: 0.0, cancelled: false, count: 0 })); deal(bt, &s); }
      }), 0.0, Owner::None, false); }
    let ops: Vec<usize> = members.iter().copied().filter(|&u| is_ground_op(b, u)).collect();
    b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if c.reason.as_deref() != Some("killed") || revived_by(c) || !ops.contains(&u) || bt.units[u].alive || bt.units[u].removed { return; }
        if !is_ground_op(bt, u) { return; }
        // 不屈 (priority 10) and 阿戈尔's free redeploy (11) run first; a unit still down is replaced from the bench
        hand_switch(bt, u, "kazimierzShip", true, f64::INFINITY, None, None);
    }), 0.0, Owner::None, false);
}

/// regulation.js handPieceUid(battle, pid, p): the inventory uid of a hand piece (the piece's own, else the bench row of the
/// same chess at the same hand index)
fn hand_piece_uid(b: &Battle, pid: &str, p: &Value) -> Option<i64> {
    let pos_int = |v: Option<&Value>| -> Option<i64> { v.and_then(|x| x.as_f64()).filter(|f| f.fract() == 0.0 && f.is_finite() && *f > 0.0).map(|f| f as i64) };
    if let Some(u) = pos_int(p.get("uid")) { return Some(u); }
    let bench = b.players.iter().find(|x| x.player_id == pid).and_then(|x| x.input.get("bench")).and_then(|x| x.as_array())?;
    let slot = kits::num(p.get("slot"), 0.0);
    let hit = bench.iter().find(|e| e.get("kind").and_then(|x| x.as_str()) == Some("chess") && e.get("chessId").is_some() && e.get("chessId") == p.get("id") && kits::num(e.get("idx"), 0.0) == slot)?;
    pos_int(hit.get("uid"))
}
/// regulation.js handSwitch(battle, dead, bondId, { meleeOnly, cap, counter, onSwitched }): the dead operator is replaced on
/// its tile by the highest-slot hand piece of the bond (each hand slot once per battle; `cap` switches per counter; a piece
/// whose inventory uid is already a unit of the battle is taken)
#[derive(Default)]
struct SwitchSt { n: std::collections::HashMap<String, f64>, taken: Vec<String> }
fn hand_switch(b: &mut Battle, dead: usize, bond: &str, melee_only: bool, cap: f64, counter: Option<&str>, on_switched: Option<&dyn Fn(&mut Battle, usize, usize)>) -> bool {
    let st: Rc<std::cell::RefCell<SwitchSt>> = match b.ext.get("bonds:reg:switch") { Some(x) => x.clone().downcast().unwrap(), None => { let m: Rc<std::cell::RefCell<SwitchSt>> = Rc::new(Default::default()); b.ext.insert("bonds:reg:switch", m.clone()); m } };
    let pid = b.units[dead].owner_id.clone().unwrap_or_default();
    let key = format!("{}|{}", pid, counter.unwrap_or(bond));
    if st.borrow().n.get(&key).copied().unwrap_or(0.0) >= cap { return false; }
    let ci = b.player_index(Some(&pid)).and_then(|i| b.players[i].input.get("contentInfo").filter(|x| x.is_object()).cloned()).unwrap_or(Value::Null);
    let mut pieces: Vec<Value> = ci.get("handPieces").and_then(|x| x.as_array()).cloned().unwrap_or_default().into_iter()
        .filter(|p| p.get("bonds").and_then(|x| x.as_array()).map(|a| a.iter().any(|x| x.as_str() == Some(bond))).unwrap_or(false)).collect();
    // num(b.slot) − num(a.slot) || String(b.id).localeCompare(String(a.id)) (slots are distinct: the id order never decides)
    let id_of = |p: &Value| -> String { match p.get("id") { Some(Value::String(s)) => s.clone(), Some(v) if !v.is_null() => v.to_string(), _ => "undefined".into() } };
    pieces.sort_by(|a, c| {
        let d = kits::num(c.get("slot"), 0.0) - kits::num(a.get("slot"), 0.0);
        if d > 0.0 { std::cmp::Ordering::Greater } else if d < 0.0 { std::cmp::Ordering::Less } else { crate::data::js_str_cmp(&id_of(c), &id_of(a)) }
    });
    let (r, c) = (b.units[dead].tile_r, b.units[dead].tile_c);
    for p in pieces {
        let slot = match p.get("slot") { Some(Value::Number(n)) => { let f = n.as_f64().unwrap_or(0.0); if f.fract() == 0.0 && f.abs() < 1e21 { format!("{}", f as i64) } else { format!("{}", f) } } Some(Value::String(s)) => s.clone(), Some(Value::Null) => "null".into(), Some(v) => v.to_string(), None => "undefined".into() };
        let slot_key = format!("{}:{}", pid, slot);
        if st.borrow().taken.contains(&slot_key) { continue; }
        if melee_only && p.get("position").and_then(|x| x.as_str()).unwrap_or("").to_uppercase() != "MELEE" { continue; }
        // the summonFromBench predicate: any ally unit with this uid (removed included); skipped before dead.removed
        let uid = hand_piece_uid(b, &pid, &p);
        if let Some(uid) = uid { if b.ally_units.iter().any(|&a| b.units[a].uid == Some(uid)) { st.borrow_mut().taken.push(slot_key); continue; } }
        b.units[dead].removed = true;
        let spawned = spawn_operator(b, &pid, &id_of(&p), r, c, uid);
        let spawned = match spawned { Some(s) => s, None => { b.units[dead].removed = false; continue; } };
        st.borrow_mut().taken.push(slot_key);
        *st.borrow_mut().n.entry(key).or_insert(0.0) += 1.0;
        if let Some(f) = on_switched { f(b, spawned, dead); }
        return true;
    }
    false
}
/// battle/players.js spawnOperator(playerId, chessId, row, col): field an operator that was not on the board (the per-battle
/// data view: the loadout another unit of that chess id has in the inputs, else the record's default)
fn spawn_operator(b: &mut Battle, pid: &str, chess_id: &str, row: i32, col: i32, uid: Option<i64>) -> Option<usize> {
    if !b.grid.in_rect(row, col) { return None; }
    if unit_at_k(b, row, col).is_some() || b.down_on(row, col, None) { return None; }
    let pi = b.player_index(Some(pid))?;
    let lo = b.players.iter().flat_map(|p| p.input.get("units").and_then(|x| x.as_array()).cloned().unwrap_or_default())
        .find(|u| u.get("kind").and_then(|x| x.as_str()) != Some("token") && u.get("chessId").and_then(|x| x.as_str()) == Some(chess_id))
        .map(|u| (u.get("skillIndex").and_then(|x| x.as_i64()), u.get("moduleId").and_then(|x| x.as_str()).map(|s| s.to_string())));
    let def = match &lo { Some((si, mi)) => b.data.get_chess(chess_id, *si, mi.as_deref()), None => b.data.get_chess(chess_id, None, None) }?;
    let dir = b.players[pi].dir;
    let u = b.make_ally(Some(pi), def, Kind::Op, row, col, uid, dir, Value::Null);
    b.setup_unit(u);
    if !b.deploy(u, crate::sim::deploy::DeployOpts { initial: false, ..Default::default() }) {
        b.units[u].removed = true;
        b.off_owner(&Owner::Unit(u));
        return None;
    }
    Some(u)
}

/// regulation.js copyEgirDevour(battle, spawned, dead): the dead member's 吞噬 gains (atkFinal / blockCnt / hpFlat) copied
/// to whoever was switched in by egir_2
fn copy_egir_devour(b: &mut Battle, spawned: usize, dead: usize) {
    let mods = match b.units[dead].find_buff("bond:egir:devour") { Some(bf) => bf.borrow().mods.clone(), None => None };
    let mods = match mods { Some(m) => m, None => return };
    let get = |k: &str| mods.iter().find(|x| x.0 == k).map(|x| x.1).filter(|v| v.is_finite()).unwrap_or(0.0);
    let mut next: Mods = vec![];
    if get("atkFinal") > 0.0 { next.push(("atkFinal".into(), get("atkFinal"))); }
    if get("blockCnt") > 0.0 { next.push(("blockCnt".into(), get("blockCnt"))); }
    if get("hpFlat") > 0.0 { next.push(("hpFlat".into(), get("hpFlat"))); }
    if !next.is_empty() { passive_buff(b, spawned, "bond:egir:devour", next); }
}
/// regulation.js installEgir2(battle, pid, effectId, members): the base installEgir without free redeploys; 6: up to
/// switch_cnt_max knocked-out members are replaced from the bench (egir2 counter), the 吞噬 gains copied to the newcomer
pub(super) fn install_egir2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "egirShip", eff, "act3autochess_bond_eff_egir");
    let members = Rc::new(members);
    install_egir_core(b, pid, bb.clone(), (*members).clone(), false);
    if !reached(b, pid, "egirShip", nb(&bb, "power_bond_char_cnt")) { return; }
    let cap = crate::jsmath::max(0.0, nb(&bb, "switch_cnt_max").floor());
    if !(cap > 0.0) { return; }
    let m = members.clone();
    b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) => u, None => return };
        if c.reason.as_deref() != Some("killed") || revived_by(c) || !m.contains(&u) || bt.units[u].kind != Kind::Op || bt.units[u].alive || bt.units[u].removed { return; }
        let on_sw = |bt2: &mut Battle, spawned: usize, dead: usize| copy_egir_devour(bt2, spawned, dead);
        hand_switch(bt, u, "egirShip", false, cap, Some("egir2"), Some(&on_sw as &dyn Fn(&mut Battle, usize, usize)));
    }), 0.0, Owner::None, false);
}

/// regulation.js installIberia: a member's (or its token's) non-rider hit on an enemy (0.2 s per member and enemy) adds a DoT
/// stack (≤ 10, ATK of the last hitter) and a slow stack; p chance of a splash around the target; the DoT ticks every second
/// (doubled at 6). The per-enemy state is the enemy's (`t.mem.iberia`: shared by every player's install).
#[derive(Default)]
struct IberiaSt { stacks: f64, until: f64, atk: f64, slow: f64, slow_until: f64, power: bool, timer: bool }
type IberiaMem = std::cell::RefCell<Vec<(usize, Rc<std::cell::RefCell<IberiaSt>>)>>;
pub(super) fn install_iberia(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    const SPEED: &str = "act3autochess_bond_eff_iberia[enemy][speed]";
    let bb = Rc::new(bb_of(b, "iberiaShip", eff, "act3autochess_bond_eff_iberia[enemy]"));
    let six = reached(b, pid, "iberiaShip", nb(&bb, "power_bond_char_cnt"));
    let mem: Rc<IberiaMem> = match b.ext.get("bonds:reg:iberia") { Some(x) => x.clone().downcast().unwrap(), None => { let m: Rc<IberiaMem> = Rc::new(Default::default()); b.ext.insert("bonds:reg:iberia", m.clone()); m } };
    let cd: Rc<std::cell::RefCell<Vec<(usize, Vec<(usize, f64)>)>>> = Rc::new(Default::default());
    let (p, m) = (pid.to_string(), Rc::new(members));
    b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let t = match c.target { Some(t) if bt.units[t].side == Side::Enemy && bt.units[t].alive => t, _ => return };
        let d = match &c.info { Some(d) => d.clone(), None => return };
        if { let x = d.borrow(); tagged(&x, "bond:iberia") || rider(&x) } { return; }
        let who = match c.source { Some(u) if m.contains(&u) => u, Some(u) if bt.units[u].kind == Kind::Token && bt.units[u].owner_unit.map(|o| m.contains(&o)).unwrap_or(false) => bt.units[u].owner_unit.unwrap(), _ => return };
        let now = bt.time;
        { let mut g = cd.borrow_mut();
          let i = match g.iter().position(|x| x.0 == t) { Some(i) => i, None => { g.push((t, vec![])); g.len() - 1 } };
          let stamp = g[i].1.iter().find(|x| x.0 == who).map(|x| x.1).unwrap_or(f64::NEG_INFINITY);
          if now < stamp { return; }
          match g[i].1.iter_mut().find(|x| x.0 == who) { Some(x) => x.1 = now + 0.2, None => g[i].1.push((who, now + 0.2)) } }
        let st = { let mut g = mem.borrow_mut(); match g.iter().find(|x| x.0 == t) { Some(x) => x.1.clone(), None => { let s: Rc<std::cell::RefCell<IberiaSt>> = Rc::new(Default::default()); g.push((t, s.clone())); s } } };
        let atk = atk_of(bt, who);
        {
            let mut s = st.borrow_mut();
            s.stacks = crate::jsmath::min(10.0, s.stacks + 1.0);
            s.until = now + kits::num(bb.get("dot_duration"), 10.0);
            s.atk = atk;
            s.power = six;
        }
        // speed and the splash sit after FilterByBlackboardValue is_power (the DoT above does not)
        if six {
            let slow = {
                let mut s = st.borrow_mut();
                let slow_max = kits::num(bb.get(&format!("{}.max_stack_cnt", SPEED)), 20.0);
                s.slow = crate::jsmath::min(slow_max, s.slow + 1.0);
                s.slow_until = now + kits::num(bb.get(&format!("{}.speed_duration", SPEED)), 10.0);
                s.slow
            };
            let mv = kits::num(bb.get(&format!("{}.move_speed", SPEED)), -0.04);
            let mut bs = BuffSpec::new("bond:iberia:slow"); bs.duration = Some(kits::num(bb.get(&format!("{}.speed_duration", SPEED)), 10.0)); bs.refresh = Some(Refresh::Replace);
            bs.mods = Some(vec![("moveMul".into(), crate::jsmath::max(0.0, 1.0 + mv * slow))]);
            bt.add_buff(t, bs);
            let prob = nb(&bb, "prob_base") + nb(&bb, "prob_per_stack") * bond_layers(bt, &p, "iberiaShip");
            if bt.rng.next() < prob {
                // AOEDamage _radius is the literal 1; damage_target_cnt 1: one random candidate (one roll when > 1)
                let amount = nb(&bb, "atk_scale") * st.borrow().atk;
                if amount > 0.0 {
                    let mut hits: Vec<usize> = vec![];
                    let mut i = 0;
                    while i < bt.enemies.len() {
                        let e = bt.enemies[i];
                        i += 1;
                        let (tx, ty) = (bt.units[t].x, bt.units[t].y);
                        if !bt.units[e].alive || e == t || !in_radius(bt, e, tx, ty, 1.0) { continue; }
                        hits.push(e);
                    }
                    if hits.len() > 1 {
                        let k = (bt.rng.next() * hits.len() as f64).floor() as usize;
                        hits = vec![hits[k]];
                    }
                    for e in hits {
                        bt.deal_damage_req(Some(who), Some(who), e, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), is_splash: true, tags: vec!["bond:iberia".into(), "addition".into()], ..Default::default() }, None);
                    }
                }
            }
        }
        // one timer for the enemy's life (expiry clears the stacks but keeps it); it keeps the first hitter as its source
        if st.borrow().timer { return; }
        st.borrow_mut().timer = true;
        let (st2, p2, bb2) = (st.clone(), p.clone(), bb.clone());
        bt.every(1.0, Rc::new(move |b2: &mut Battle, _s| {
            if !b2.units[t].alive { return; }
            let (stacks, until) = { let s = st2.borrow(); (s.stacks, s.until) };
            if !(stacks > 0.0) || b2.time > until + 1e-9 { st2.borrow_mut().stacks = 0.0; return; }
            let l = bond_layers(b2, &p2, "iberiaShip");
            let mut scale = (nb(&bb2, "dot_atk_scale_base") + nb(&bb2, "dot_atk_scale_per_stack") * l) * stacks;
            if st2.borrow().power { scale += scale; }
            if scale > 0.0 {
                let amount = scale * st2.borrow().atk;
                b2.deal_damage_req(Some(who), Some(who), t, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), tags: vec!["bond:iberia".into(), "dot".into(), "periodic".into()], ..Default::default() }, None);
            }
        }), Owner::Unit(t), false);
    }), 0.0, Owner::None, false);
}

/// regulation.js addTemp(battle, pid, bondId, n): the battle's temporary-layer ledger (battle.addTempLayers)
fn add_temp(b: &mut Battle, pid: &str, bond: &str, n: f64) -> f64 { add_temp_layers(b, pid, bond, n) }

/// regulation.js installUrsus: ATK / HP by layers; a member's (or its token's) kill of another unit → temporary layers (+ the
/// ursusexbondcnt garrison extra); damage taken partly turned into a 10 s true-damage bleed from its source; 6: the enemies a
/// member blocks take ATK × scale arts every second
pub(super) fn install_ursus(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "ursusShip", eff, "act3autochess_bond_eff_ursus");
    let members = Rc::new(members);
    let apply: Rc<dyn Fn(&mut Battle)> = { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone()); Rc::new(move |bt: &mut Battle| {
        let l = bond_layers(bt, &p, "ursusShip");
        let mods = direct_mods(nb(&bb, "atk_base") + nb(&bb, "atk_per_stack") * l, 0.0, nb(&bb, "hp_base") + nb(&bb, "hp_per_stack") * l);
        for &u in m.iter() { passive_buff(bt, u, "bond:ursus", mods.clone()); }
    }) };
    apply(b);
    on_layers(b, pid, "ursusShip", apply);
    let six = reached(b, pid, "ursusShip", nb(&bb, "power_bond_char_cnt"));
    { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone());
      b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        // ON_TARGET_KILLED: no side / faction / unit-type filter; 「击倒其他单位」 excludes the member's own finish
        if c.reason.as_deref() != Some("killed") { return; }
        let dead = match c.unit { Some(v) => v, None => return };
        let who = c.killer.and_then(|k| if bt.units[k].kind == Kind::Token { bt.units[k].owner_unit } else { Some(k) });
        let who = match who { Some(w) if w != dead && m.contains(&w) => w, _ => return };
        let _ = who;
        let n = if six { kits::num(bb.get("temp_bond_stack_cnt[power]"), 4.0) } else { kits::num(bb.get("temp_bond_stack_cnt"), 2.0) };
        let extra = garrisons::ursus_temp_extra(bt, &p);
        add_temp(bt, &p, "ursusShip", n + if extra > 0.0 { extra } else { 0.0 });
      }), 0.0, Owner::None, false); }
    // (upstream 23a5d87a): the damage cut and its 10 s bleed are the 6-member tier's (`if (!six) return`
    // moved above the `hit` listener) — the 3-member tier keeps ATK / HP and the kill layers only.
    if !six { return; }
    { let (p, m, bb) = (pid.to_string(), members.clone(), bb.clone());
      let bleeds: Rc<std::cell::RefCell<Vec<(usize, crate::sim::hooks::SchedRef)>>> = Rc::new(std::cell::RefCell::new(vec![]));
      b.on("hit", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.target { Some(u) => u, None => return };
        let d = match &c.info { Some(d) => d.clone(), None => return };
        if !m.contains(&u) { return; }
        { let x = d.borrow(); if x.typ == "true" || x.tags.iter().any(|t| t == "bond:ursus") { return; } }
        let l = bond_layers(bt, &p, "ursusShip");
        let r = scaled(&bb, "damage_one_minus_base", "damage_one_minus_per_stack", l, "damage_one_minus_max");
        let cut = crate::jsmath::max(0.0, crate::jsmath::min(kits::num(bb.get("damage_one_minus_max"), 1.0), r));
        if !(cut > 0.0) { return; }
        let (before, amount) = { let x = d.borrow(); (if x.mul.is_finite() { x.mul } else { 1.0 }, if x.amount.is_finite() { x.amount } else { 0.0 }) };
        d.borrow_mut().mul = before * (1.0 - cut);
        let bleed = (amount * before * cut).abs() / 10.0;
        let src = match c.source { Some(s) => s, None => return };
        if !(bleed > 0.0) { return; }
        if let Some(i) = bleeds.borrow().iter().position(|x| x.0 == u) { bleeds.borrow()[i].1.borrow_mut().cancelled = true; }
        let ticks = Rc::new(std::cell::Cell::new(0));
        let timer = bt.every(1.0, Rc::new(move |b2: &mut Battle, sc: &crate::sim::hooks::SchedRef| {
            ticks.set(ticks.get() + 1);
            if ticks.get() > 10 || !b2.units[u].alive || !b2.units[src].alive { sc.borrow_mut().cancelled = true; return; }
            b2.deal_damage_req(Some(src), Some(src), u, crate::sim::attack::DmgOpts { amount: bleed, typ: "true".into(), tags: vec!["bond:ursus".into(), "periodic".into()], ..Default::default() }, None);
        }), Owner::Unit(u), true);
        let mut g = bleeds.borrow_mut();
        match g.iter_mut().find(|x| x.0 == u) { Some(x) => x.1 = timer, None => g.push((u, timer)) }
      }), 0.0, Owner::None, false); }
    if !six { return; }
    let (p, m) = (pid.to_string(), members);
    b.every(1.0, Rc::new(move |bt: &mut Battle, _s| {
        let l = bond_layers(bt, &p, "ursusShip");
        let scale = nb(&bb, "atk_scale_base") + nb(&bb, "atk_scale_per_stack") * l;
        if !(scale > 0.0) { return; }
        for &u in m.iter() {
            if !on_field(bt, u) || bt.units[u].blocking.is_empty() { continue; }
            let amount = scale * { let a = bt.units[u].s().atk; if a.is_finite() { a } else { 0.0 } };
            // `for (const e of m.blocking)`: the live array, by index
            let mut i = 0;
            while i < bt.units[u].blocking.len() {
                let e = bt.units[u].blocking[i];
                i += 1;
                if !bt.units[e].alive { continue; }
                bt.deal_damage_req(Some(u), Some(u), e, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), tags: vec!["bond:ursus".into(), "periodic".into()], ..Default::default() }, None);
            }
        }
    }), Owner::None, false);
}

/// regulation.js arcaneArea(battle, need): the max 奥术 layers of the battle's players, and whether any player's count
/// reached `need` (a pair / 联防 field shares one Battle)
fn arcane_area(b: &Battle, need: f64) -> (f64, bool) {
    let (mut max_layers, mut met) = (0.0, false);
    for p in &b.players {
        let l = bond_layers(b, &p.player_id, "arcaneShip");
        if l > max_layers { max_layers = l; }
        if reached(b, &p.player_id, "arcaneShip", need) { met = true; }
    }
    (max_layers, met)
}
const ARCANE_REVEAL: &str = "bond:arcane:reveal";
/// regulation.js syncArcaneStealth(battle): 隐匿 is void (a `reveal` buff) while a powered 奥术 member's range covers the
/// enemy; leaving the range restores it
fn sync_arcane_stealth(b: &mut Battle) {
    let need = nb(&buff_params(bond_record(b, "arcaneShip"), "act3autochess_bond_eff_arcane").unwrap_or_default(), "power_bond_char_cnt");
    let mut members: Vec<usize> = vec![];
    for pi in 0..b.players.len() {
        let pid = b.players[pi].player_id.clone();
        if !reached(b, &pid, "arcaneShip", need) { continue; }
        // bondMembers(battle, pid, 'arcaneShip', { fieldOnly: true })
        for &u in &b.ally_units { if b.units[u].owner_id.as_deref() == Some(pid.as_str()) && b.units[u].kind == Kind::Op && on_field(b, u) && is_member(b, u, "arcaneShip") { members.push(u); } }
    }
    let mut i = 0usize;
    while i < b.enemies.len() {
        let e = b.enemies[i]; i += 1;
        let held = b.units[e].find_buff(ARCANE_REVEAL).is_some();
        let inside = b.units[e].alive && b.units[e].s().flags.has("stealth") && members.iter().any(|&m| kits::body_in_range(b, e, &b.units[m].range_keys));
        if inside {
            if !held { let mut bs = BuffSpec::new(ARCANE_REVEAL); bs.flags = Some(Flags::of(&["reveal"])); bs.duration = Some(f64::INFINITY); bs.refresh = Some(Refresh::Replace); b.add_buff(e, bs); }
        } else if held { b.remove_buff_key(e, ARCANE_REVEAL); }
    }
}
/// regulation.js installArcaneExtra: the act3 奥术 power clauses — only once some player of the battle reached the power count:
/// every non-element / non-流失 hit on an enemy (any source, sourceless included) steps its RES down by magic_res_add toward
/// the floor of the battle's max layers; 隐匿 void inside powered members' ranges (0.2 s poll + on stealth)
pub(super) fn install_arcane_extra(b: &mut Battle) {
    let sample = buff_params(bond_record(b, "arcaneShip"), "act3autochess_bond_eff_arcane");
    let s = match sample { Some(s) => s, None => return };
    if s.get("base_damage_scale").map(|x| !x.is_null()).unwrap_or(false) || s.get("atk_base").map(|x| x.is_null()).unwrap_or(true) { return; }
    // the blackboard is data (constant within the battle): read once here instead of on every hit
    let enemy = Rc::new(buff_params(bond_record(b, "arcaneShip"), "act3autochess_bond_eff_arcane_power[enemy]").unwrap_or_default());
    if !arcane_area(b, nb(&enemy, "power_bond_char_cnt")).1 { return; }
    b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let t = match c.target { Some(t) => t, None => return };
        if bt.units[t].side != crate::sim::Side::Enemy || !bt.units[t].alive { return; }
        { let d = match &c.info { Some(d) => d.borrow(), None => return }; if d.typ == "element" || d.typ == "elemental" || d.tags.iter().any(|x| x == "hpLoss") { return; } }
        let (l, met) = arcane_area(bt, nb(&enemy, "power_bond_char_cnt"));
        if !met { return; }
        let floor = crate::jsmath::max(kits::num(enemy.get("magic_res_max_min"), -100.0), kits::num(enemy.get("magic_res_max_base"), -30.0) + nb(&enemy, "magic_res_max_per_stack") * l);
        // the stored magic_resistance steps by magic_res_add while above the floor (a deeper floor steps once, no replay)
        let prev = kits::num(bt.units[t].mem.get("arcaneResAcc"), 0.0);
        if !(prev > floor) { return; }
        let acc = crate::jsmath::max(floor, prev + kits::num(enemy.get("magic_res_add"), -1.0));
        bt.units[t].mem.insert("arcaneResAcc".into(), acc.into());
        let mut mods: Mods = vec![("resFlat".into(), acc)];
        // The effect only adds to RES. Keep the full accumulator for subsequent RES changes,
        // but do not turn the part below zero into another damage multiplier.
        if !crate::realfix::on(crate::realfix::ARCANERES) {
            let effective = bt.units[t].base.res + acc;
            let shown = crate::jsmath::min(100.0, crate::jsmath::max(0.0, effective));
            let (legacy, engine) = ((100.0 - effective) / 100.0, (100.0 - shown) / 100.0);
            if engine > 0.0 && (legacy - engine).abs() > 1e-9 { mods.push(("artsTakenMul".into(), legacy / engine)); }
        }
        passive_buff(bt, t, "bond:arcane:res", mods);
    }), 0.0, Owner::None, false);
    b.every(0.2, Rc::new(|bt: &mut Battle, _s| sync_arcane_stealth(bt)), Owner::None, false);
    b.on("statusApplied", Rc::new(|bt: &mut Battle, c: &mut Ctx| {
        if c.status.as_deref() != Some("stealth") { return; }
        let t = match c.target { Some(t) => t, None => return };
        if bt.units[t].side != crate::sim::Side::Enemy { return; }
        sync_arcane_stealth(bt);
    }), 0.0, Owner::None, false);
}

/// regulation.js installVictoria2(battle, pid, effectId, members) (V3_1_1's bondeffect_victoria_2): members carrying
/// equipment deal ×(base_damage_scale + damage_scale_per_stack·L); 6: a member's skill start lends its equipment to the
/// 8 surrounding operators for a duration (items.lendItemEffects is not ported — that call is skipped)
pub(super) fn install_victoria2(b: &mut Battle, pid: &str, eff: &str, members: Vec<usize>) {
    let bb = bb_of(b, "victoriaShip", eff, "act3autochess_bond_eff_victoria");
    let members = Rc::new(members);
    let (base, per) = (kits::num(bb.get("base_damage_scale"), 1.0), kits::num(bb.get("damage_scale_per_stack"), 0.0));
    let (p1, m1) = (pid.to_string(), members.clone());
    let apply: Rc<dyn Fn(&mut Battle)> = Rc::new(move |bt: &mut Battle| {
        let mul = base + per * bond_layers(bt, &p1, "victoriaShip");
        for &u in m1.iter() { if !bt.units[u].items.is_empty() { passive_buff(bt, u, "bond:victoria", vec![("dmgDealtMul".into(), mul)]); } }
    });
    apply(b);
    on_layers(b, pid, "victoriaShip", apply);
    if !reached(b, pid, "victoriaShip", nb(&bb, "power_bond_char_cnt")) { return; }
    let (p2, m2, bb2) = (pid.to_string(), members.clone(), bb.clone());
    b.on("skillStart", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let u = match c.unit { Some(u) if m2.contains(&u) && !bt.units[u].items.is_empty() => u, _ => return };
        let l = bond_layers(bt, &p2, "victoriaShip");
        let duration = scaled(&bb2, "share_equip_duration_base", "share_equip_duration_per_stack", l, "share_equip_duration_max");
        if !(duration > 0.0) { return; }
        // JS: for (const a of S.alliesAround(battle, unit, S.N8)) if (S.isOp(a)) lendItemEffects(battle, unit, a, { duration });
        // items.lendItemEffects is not ported yet: keep the neighbour scan documented but skip the lend.
        let (r0, c0) = (bt.units[u].tile_r, bt.units[u].tile_c);
        let dir = bt.units[u].dir;
        let owner = bt.units[u].owner_id.clone();
        for &(dr, dc) in N8.iter() {
            let (rr, cc) = crate::game::rotate_offset(dr, dc, dir);
            let (rr, cc) = (r0 + rr, c0 + cc);
            if rr < 0 || rr >= crate::sim::ROWS || cc < 0 || cc >= crate::sim::COLS { continue; }
            if let Some(a) = bt.unit_at(rr, cc) {
                if bt.units[a].kind == Kind::Op && bt.units[a].owner_id == owner { let _ = (a, duration); }
            }
        }
    }), 0.0, Owner::None, false);
}
