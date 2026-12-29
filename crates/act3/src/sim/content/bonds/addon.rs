//! server/sim/content/bonds/addon/battle.js. Add-on passives, auras and combat hooks.
use super::{
    arcane_rider_skips, bond_layers, bond_record, bond_tier, buff_params, direct_mods, is_member,
    is_ranged_op, nb, on_field, passive_buff, rider_defers, unit_at_k, ADDON, N4, N8,
};
use crate::sim::content::kits;
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::{BuffSpec, Def, Kind, Mods, Side};
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

/// addon/battle.js per-player state: tiers, `env_gbuff_new` blackboards, members
struct AddonSt { pid: String, ops: Vec<usize>, tiers: Vec<(&'static str, f64)>, bb: Vec<(&'static str, serde_json::Map<String, Value>)>, members: Vec<(&'static str, Vec<usize>)>, pending: std::cell::Cell<bool>,
    /// 灵巧: st.auraMods (the aspd value), st.auraWide, st.aura (the units holding the buff)
    aura_mods: std::cell::Cell<Option<f64>>, aura_wide: std::cell::Cell<bool>, aura: std::cell::RefCell<Vec<usize>>,
    /// 突袭: st.raidMods (the jump buff's mods), st.raidMilestone
    raid_mods: std::cell::RefCell<Mods>, raid_milestone: std::cell::Cell<bool> }
impl AddonSt {
    fn tier(&self, id: &str) -> f64 { self.tiers.iter().find(|x| x.0 == id).map(|x| x.1).unwrap_or(0.0) }
    fn bb(&self, id: &str) -> &serde_json::Map<String, Value> { &self.bb.iter().find(|x| x.0 == id).unwrap().1 }
    fn members(&self, id: &str) -> &[usize] { self.members.iter().find(|x| x.0 == id).map(|x| x.1.as_slice()).unwrap_or(&[]) }
}
const LAYERED: [&str; 8] = ["preciShip", "swiftShip", "skillfulShip", "arcaneShip", "steadShip", "deputShip", "raidShip", "indomShip"];
fn apply_passives(b: &mut Battle, st: &AddonSt) {
    let t = st.tier("preciShip");
    if t > 0.0 {
        let bb = st.bb("preciShip").clone();
        let wide = t >= 2.0;
        let mut mods = direct_mods(nb(&bb, "base_atk") + nb(&bb, "atk_per_stack") * bond_layers(b, &st.pid, "preciShip"), 0.0, 0.0);
        if wide { mods.push(("defIgnorePct".into(), nb(&bb, "power_def_penetrate"))); mods.push(("resIgnorePct".into(), nb(&bb, "power_magic_resist_penetrate"))); }
        // (upstream #1093 a6eef3d7, r112 follow-up 8772b8fc, §37.515): tier 2's 「远程干员」 is
        // isRangedOp — position RANGED, or a MELEE operator whose branch trait lets it stand on a ranged tile (推击手 /
        // 钩索师: 温蒂, 崖心, 歌蕾蒂娅, 见行者), wherever it stands (in the official game's V3_1_1 panel 温蒂 on a road tile has the
        // buff). Tier 2's silence (the `attack` hook further down) still reads position RANGED, as upstream's.
        for &u in &st.ops { if st.members("preciShip").contains(&u) || (wide && is_ranged_op(b, u)) { passive_buff(b, u, "bond:preciShip", mods.clone()); } }
    }
    if st.tier("steadShip") > 0.0 {
        let bb = st.bb("steadShip").clone();
        let mods = direct_mods(0.0, 0.0, nb(&bb, "base_max_hp") + nb(&bb, "max_hp_per_stack") * bond_layers(b, &st.pid, "steadShip"));
        for &u in &st.ops { passive_buff(b, u, "bond:steadShip", mods.clone()); }
    }
    if st.tier("deputShip") > 0.0 {
        let bb = st.bb("deputShip").clone();
        let mut mods = direct_mods(0.0, nb(&bb, "base_def") + nb(&bb, "def_per_stack") * bond_layers(b, &st.pid, "deputShip"), 0.0);
        mods.push(("redeployMul".into(), crate::jsmath::max(0.0, 1.0 + nb(&bb, "respawn_time"))));
        for &u in &st.ops { passive_buff(b, u, "bond:deputShip", mods.clone()); }
    }
    if st.tier("raidShip") > 0.0 {
        let bb = st.bb("raidShip").clone();
        let lv = bond_layers(b, &st.pid, "raidShip");
        if lv >= kits::num(bb.get("power_bond_stack_cnt"), f64::INFINITY) {
            let mut mods: Mods = vec![("aspd".into(), nb(&bb, "power_attack_speed"))];
            if bb.get("power_cost_scale").map(|x| !x.is_null()).unwrap_or(false) { mods.push(("costMul".into(), kits::num(bb.get("power_cost_scale"), 1.0))); }
            if bb.get("power_respawn_time").map(|x| !x.is_null()).unwrap_or(false) { mods.push(("redeployMul".into(), kits::num(bb.get("power_respawn_time"), 1.0))); }
            for &u in &st.ops { passive_buff(b, u, "bond:raidShip:aspd", mods.clone()); }
            st.raid_milestone.set(true);
        }
        let rm = raid_mods(&bb, lv);
        *st.raid_mods.borrow_mut() = rm.clone();
        for &u in st.members("raidShip") {
            if let Some(bf) = b.units[u].find_buff("bond:raidShip") { bf.borrow_mut().mods = Some(rm.clone()); b.units[u].mark_dirty(); }
        }
    }
    if st.tier("arcaneShip") > 0.0 && st.bb("arcaneShip").get("base_damage_scale").map(|x| !x.is_null()).unwrap_or(false) { todo!("盟约 奥术 base_damage_scale (season one)"); }
    if st.tier("skillfulShip") > 0.0 {
        let bb = st.bb("skillfulShip");
        let lv = bond_layers(b, &st.pid, "skillfulShip");
        let v = nb(bb, "base_attack_speed") + nb(bb, "attack_speed_per_stack") * lv;
        if st.aura_mods.get() != Some(v) { st.aura_mods.set(Some(v)); }
        st.aura_wide.set(lv >= kits::num(bb.get("power_bond_stack_cnt"), f64::INFINITY));
    }
}
fn apply_static(b: &mut Battle, st: &AddonSt) {
    if st.tier("emptyShip") > 0.0 { // 协防: every operator phys / arts taken ×(1 − damage_resistance); members dealt ×scale (elite: extra)
        let bb = st.bb("emptyShip").clone();
        let taken = crate::jsmath::max(0.0, 1.0 - nb(&bb, "damage_resistance"));
        for &u in &st.ops {
            passive_buff(b, u, "bond:emptyShip", vec![("physTakenMul".into(), taken), ("artsTakenMul".into(), taken)]);
            if st.members("emptyShip").contains(&u) {
                let k = if is_elite_unit(b, u) { "damage_scale_extra" } else { "damage_scale_normal" };
                passive_buff(b, u, "bond:emptyShip:dmg", vec![("dmgDealtMul".into(), kits::num(bb.get(k), 1.0))]);
            }
        }
    }
    if st.tier("soloShip") > 0.0 { let bb = st.bb("soloShip").clone(); let mods = direct_mods(nb(&bb, "atk"), 0.0, nb(&bb, "max_hp")); for &u in st.members("soloShip") { passive_buff(b, u, "bond:soloShip", mods.clone()); } }
    if st.tier("suntShip") > 0.0 {
        let bb = st.bb("suntShip").clone();
        let mods = direct_mods(nb(&bb, "power_atk"), 0.0, 0.0);
        for &u in &st.ops {
            if !is_elite_unit(b, u) { continue; }
            passive_buff(b, u, "bond:suntShip", mods.clone());
            if st.tier("suntShip") >= 2.0 { sunt_sp_cost(b, u, &bb); }
        }
    }
}
/// addon/battle.js raidMods(bb, lv): ATK / HP (+ ASPD) of a jumped 突袭 member
fn raid_mods(bb: &serde_json::Map<String, Value>, lv: f64) -> Mods {
    let mut m = direct_mods(nb(bb, "base_atk") + nb(bb, "atk_per_stack") * lv, 0.0, nb(bb, "base_max_hp") + nb(bb, "max_hp_per_stack") * lv);
    let aspd = nb(bb, "base_attack_speed") + nb(bb, "attack_speed_per_stack") * lv;
    if aspd != 0.0 && !aspd.is_nan() { m.push(("aspd".into(), aspd)); }
    m
}
// ---- 突袭 relocation (addon/battle.js raidPoll …)
const RAID_POLL: f64 = 0.25;
const RAID_SEARCH: i32 = 2;
const RAID_TARGETS: usize = 8;
/// shared/loadoutRecord.js extendedGrid(grid, extend): the relative form of absoluteRangeKeys' rangeExtend
fn extended_grid(grid: &[(f64, f64)], extend: f64) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = vec![];
    let cells: Vec<(i32, i32)> = grid.iter().filter(|p| p.0.fract() == 0.0 && p.1.fract() == 0.0).map(|p| (p.0 as i32, p.1 as i32)).collect();
    for &c in &cells { if !out.contains(&c) { out.push(c); } }
    if extend > 0.0 && extend.is_finite() {
        let mut by_row: Vec<(i32, i32)> = vec![];
        for &(dr, dc) in &cells { match by_row.iter_mut().find(|x| x.0 == dr) { Some(x) => x.1 = x.1.max(dc), None => by_row.push((dr, dc)) } }
        for (dr, mx) in by_row { let n = extend.min(crate::sim::COLS as f64) as i32; for k in 1..=n { let c = (dr, mx + k); if !out.contains(&c) { out.push(c); } } }
    }
    out
}
/// raidReach(u): the member's range (own grid + rangeExtend) turned by its direction
fn raid_reach(b: &mut Battle, u: usize) -> Vec<(i32, i32)> {
    let ext = { let e = b.units[u].s().range_extend; if e.is_finite() { e } else { 0.0 } };
    let d = b.units[u].dir;
    extended_grid(&b.units[u].range_grid.clone(), ext).into_iter().map(|(dr, dc)| crate::game::rotate_offset(dr, dc, d)).collect()
}
/// raidBoard(battle, r, c): a board tile of a player of the field (+ the multiplayer boss / hidden exception)
fn raid_board(b: &Battle, r: i32, c: i32) -> bool {
    if (0..b.players.len()).any(|pi| b.on_own_board(Some(pi), r, c)) { return true; }
    b.mode_id.as_deref().map(|m| m.starts_with("mode_multi_")).unwrap_or(false) && (b.kind == "boss" || b.kind == "hidden")
        && r >= crate::game::FIELD_R0 + crate::sim::BOSS_ROW_OFFSET && r <= crate::game::FIELD_R1 + crate::sim::BOSS_ROW_OFFSET
        && c >= crate::game::FIELD_C0 && c <= crate::sim::COLS - 1 - crate::game::FIELD_C0
}
/// raidTile(battle, u, e, reach): the landing tile of a jump to `e`, or None
fn raid_tile(b: &mut Battle, u: usize, e: usize, reach: &[(i32, i32)]) -> Option<(i32, i32)> {
    let cols = crate::sim::COLS;
    let (er, ec) = (crate::jsmath::round(b.units[e].y) as i32, crate::jsmath::round(b.units[e].x) as i32);
    let ranged = b.units[u].def.op().position == "RANGED";
    let body = crate::sim::body::body_keys(&b.units[e]);
    let (mut r0, mut r1, mut c0, mut c1) = (i32::MAX, -1, i32::MAX, -1);
    for &k in &body { let (br, bc) = (k.div_euclid(cols), k - k.div_euclid(cols) * cols); r0 = r0.min(br); r1 = r1.max(br); c0 = c0.min(bc); c1 = c1.max(bc); }
    let path = if !ranged && b.units[u].s().block_cnt > 0.0 { Some(b.ground_path_tiles()) } else { None };
    let mut best = None; let mut bp = 2; let mut bd = f64::INFINITY; let mut bo: Option<(i32, i32)> = None;
    let dir = b.units[u].dir;
    for &k in &body {
        let br = k.div_euclid(cols); let bc = k - br * cols;
        for &(rr, rc) in reach {
            let (r, c) = (br - rr, bc - rc);
            let (dr, dc) = (r - er, c - ec);
            let wr = r.max(r0).min(r1) - r; let wc = c.max(c0).min(c1) - c;
            if wr.abs() > RAID_SEARCH || wc.abs() > RAID_SEARCH { continue; }
            if !b.grid.in_rect(r, c) || !raid_board(b, r, c) || !b.grid.can_stand(r, c, ranged) || b.is_reserved_tile(r, c) { continue; }
            let t = r * cols + c;
            let p = if path.as_ref().map(|ph| b.grid.tile(r, c).pass == "ALL" && (ph.contains(&t) || body.contains(&t))).unwrap_or(false) { 0 } else { 1 };
            let d = (dr.abs().max(dc.abs())) as f64 + 0.01 * (dr.abs() + dc.abs()) as f64;
            let o = crate::sim::summons::local_order(dr, dc, dir);
            if p < bp || (p == bp && (d < bd - 1e-9 || ((d - bd).abs() <= 1e-9 && crate::sim::summons::local_before(o, bo)))) { best = Some((r, c)); bp = p; bd = d; bo = Some(o); }
        }
    }
    best
}
/// raidGroundEnemy(u, e): a targetable ground enemy, or a 隐匿 one only its 隐匿 keeps out
fn raid_ground_enemy(b: &mut Battle, u: usize, e: usize) -> bool {
    if b.units[e].is_flying() { return false; }
    if b.can_target_enemy(Some(u), e, Some(crate::sim::queries::TargetRule { can_hit_fly: false, ..Default::default() })) { return true; }
    if !b.units[e].alive || b.units[e].hidden || !b.units[e].deployed || !b.enemy_stealthed(e) { return false; }
    let f = b.units[e].s().flags;
    if f.has("untargetable") || f.has("sleep") { return false; }
    let skip = b.units[u].profile.as_ref().and_then(|p| p.skip_enemy.clone());
    !skip.map(|s| s(b, e)).unwrap_or(false)
}
/// raidStealthInRange(battle, u)
fn raid_stealth_in_range(b: &mut Battle, u: usize) -> bool {
    let keys = b.units[u].range_keys.clone();
    let mut __li = 0usize; while __li < b.enemies.len() { let e = b.enemies[__li]; __li += 1; if b.units[e].alive && b.enemy_stealthed(e) && raid_ground_enemy(b, u, e) && kits::body_in_range(b, e, &keys) { return true; } }
    false
}
/// raidTargets(battle, u, pid, { taunt }): the player's own field's ground enemies (else the others), by path distance / id
fn raid_targets(b: &mut Battle, u: usize, pid: &str, taunt: bool) -> Vec<usize> {
    let (mut own, mut other) = (vec![], vec![]);
    let mut __li = 0usize; while __li < b.enemies.len() { let e = b.enemies[__li]; __li += 1; if !raid_ground_enemy(b, u, e) { continue; } if b.units[e].owner_id.as_deref() == Some(pid) { own.push(e); } else { other.push(e); } }
    let list = if !own.is_empty() { own } else { other };
    let mut keyed: Vec<(usize, f64, f64, f64)> = list.into_iter().map(|e| { let d = b.remaining_distance(e); let d = if d.is_finite() { d } else { 0.0 }; let tn = b.units[e].s().taunt; (e, d, if tn.is_finite() { tn } else { 0.0 }, b.units[e].id as f64) }).collect();
    keyed.sort_by(|a, c| crate::sim::queries::js_chain(&[if taunt { c.2 - a.2 } else { 0.0 }, a.1 - c.1, a.3 - c.3]));
    keyed.into_iter().map(|k| k.0).collect()
}
/// raidRefreshContact(battle, u): the enemies already on its tile are blocked now
fn raid_refresh_contact(b: &mut Battle, u: usize) {
    let mut __li = 0usize; while __li < b.enemies.len() { let e = b.enemies[__li]; __li += 1;
        if !b.units[e].alive || b.units[e].blocked_by.is_some() || b.units[e].hidden { continue; }
        if (crate::jsmath::round(b.units[e].y) as i32 - b.units[u].tile_r).abs() > 1 || (crate::jsmath::round(b.units[e].x) as i32 - b.units[u].tile_c).abs() > 1 { continue; }
        b.check_block(e);
    }
}
/// raidRedeploy(battle, u, r, c): 'raid' | 'home' | false
fn raid_redeploy(b: &mut Battle, u: usize, r: i32, c: i32) -> Option<&'static str> {
    b.retreat(u, "raid", false, false);
    if b.units[u].alive { return None; }
    if b.redeploy(u, true, Some((r, c)), true) { return Some("raid"); }
    if b.redeploy(u, true, None, true) { Some("home") } else { None }
}
/// raidPoll(battle, st)
fn raid_poll(b: &mut Battle, st: &AddonSt) {
    let bb = st.bb("raidShip").clone();
    let idle = kits::num(bb.get("no_attack_duration"), 10.0);
    let (mut plain, mut taunted): (Option<Vec<usize>>, Option<Vec<usize>>) = (None, None);
    for &u in st.members("raidShip") {
        if !on_field(b, u) || !b.units[u].can_act() { continue; }
        let seq = b.units[u].deploy_seq as f64;
        let revived = b.units[u].mem.get("raidReviveSeq").and_then(|x| x.as_f64()) == Some(seq);
        if revived { b.units[u].mem.insert("raidReviveSeq".into(), 0.into()); raid_refresh_contact(b, u); }
        if revived && b.units[u].blocking.iter().any(|&e| b.units[e].alive && b.units[e].blocked_by == Some(u)) { continue; }
        let since = crate::jsmath::max(b.units[u].last_attack_at, crate::jsmath::max(b.units[u].deployed_at, b.units[u].mem.get("bond:raidShip").and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY)));
        let (deploy_on, ready) = match b.units[u].skill.as_ref() {
            Some(sk) => { let on = sk.active && (sk.kind == "passive" || sk.sp_type == "none"); (on, !sk.no_skill && ((sk.ready() && !(sk.active && sk.is_timed())) || on)) }
            None => (false, false),
        };
        let _ = deploy_on;
        let idle_ok = b.time - since >= idle - 1e-9;
        if !(revived || ready || idle_ok) { continue; }
        if !revived {
            let keys = b.units[u].range_keys.clone();
            let rule = b.units[u].profile.as_ref().map(|p| p.rule());
            if !b.enemies_in_keys(&keys, Some(u), rule).is_empty() || raid_stealth_in_range(b, u) { continue; }
        }
        let list = if revived { if taunted.is_none() { taunted = Some(raid_targets(b, u, &st.pid, true)); } taunted.clone().unwrap() }
            else { if plain.is_none() { plain = Some(raid_targets(b, u, &st.pid, false)); } plain.clone().unwrap() };
        if list.is_empty() { continue; }
        let reach = raid_reach(b, u);
        for i in 0..list.len().min(RAID_TARGETS) {
            let tile = match raid_tile(b, u, list[i], &reach) { Some(t) => t, None => continue };
            plain = None; taunted = None;
            let res = raid_redeploy(b, u, tile.0, tile.1);
            b.units[u].mem.insert("raidReviveSeq".into(), 0.into());
            let res = match res { Some(r) => r, None => continue };
            let now = b.time; b.units[u].mem.insert("bond:raidShip".into(), now.into());
            if res == "raid" { let mut bs = BuffSpec::new("bond:raidShip"); bs.mods = Some(st.raid_mods.borrow().clone()); b.add_buff(u, bs); }
            break;
        }
    }
}
/// support isElite(u): golden chess
fn is_elite_unit(b: &Battle, u: usize) -> bool { match &b.units[u].def { Def::Op(d) => d.golden || d.id.ends_with("_b"), _ => false } }
fn sunt_sp_cost(b: &mut Battle, u: usize, bb: &serde_json::Map<String, Value>) {
    if b.units[u].skill.as_ref().map(|s| s.no_skill).unwrap_or(true) || crate::jsv::truthy(b.units[u].mem.get("bond:suntShip")) { return; }
    b.units[u].mem.insert("bond:suntShip".into(), true.into());
    let r = kits::num(bb.get("sp_ratio"), 1.0);
    b.units[u].skill.as_mut().unwrap().sp_cost_mul *= r;
}

/// 灵巧 updateAura(battle, st)
fn update_aura(b: &mut Battle, st: &AddonSt) {
    let v = match st.aura_mods.get() { Some(v) => v, None => return };
    let offs: &[(i32, i32)] = if st.aura_wide.get() { &N8 } else { &N4 };
    let mut next: Vec<usize> = vec![];
    for &m in st.members("skillfulShip") {
        let active = on_field(b, m);
        if !active && (b.units[m].remove_reason.as_deref() != Some("killed") || !b.is_down(m)) { continue; }
        if active && !next.contains(&m) { next.push(m); }
        let (r, c) = if active { (b.units[m].tile_r, b.units[m].tile_c) } else { b.rest_tile(m) };
        for &(dr, dc) in offs {
            if let Some(a) = unit_at_k(b, r + dr, c + dc) { if b.units[a].kind == Kind::Op && b.units[a].owner_id.as_deref() == Some(st.pid.as_str()) && on_field(b, a) && !next.contains(&a) { next.push(a); } }
        }
    }
    let cur = std::mem::take(&mut *st.aura.borrow_mut());
    for u in cur { if !next.contains(&u) { b.remove_buff_key(u, "bond:skillfulShip"); } }
    for &u in &next {
        match b.units[u].find_buff("bond:skillfulShip") {
            None => { let mut bs = BuffSpec::new("bond:skillfulShip"); bs.mods = Some(vec![("aspd".into(), v)]); b.add_buff(u, bs); }
            Some(bf) => { let same = bf.borrow().mods.as_ref().map(|m| m.len() == 1 && m[0].0 == "aspd" && m[0].1 == v).unwrap_or(false); if !same { bf.borrow_mut().mods = Some(vec![("aspd".into(), v)]); b.units[u].mark_dirty(); } }
        }
    }
    *st.aura.borrow_mut() = next;
}

/// addon/battle.js install (after installArcaneExtra): per-player tiers, passives, then the hooks.
/// Ported: 精准 (the tier-2 silence too: no V3_1 blackboard carries `silence`, so unverified against JS), 迅捷, 灵巧, 奥术 (the
/// act3 rider), 坚守, 助力, 突袭, 不屈, 协防, 独行, 绝技; todo: 奥术 base_damage_scale (season one).
pub(super) fn install_addon(b: &mut Battle, pids: &[String]) {
    let mut states: Vec<Rc<AddonSt>> = vec![];
    for pid in pids {
        let ops: Vec<usize> = b.ally_units.iter().copied().filter(|&u| b.units[u].kind == Kind::Op && b.units[u].owner_id.as_deref() == Some(pid.as_str())).collect();
        let mut st = AddonSt { pid: pid.clone(), ops: ops.clone(), tiers: vec![], bb: vec![], members: vec![], pending: std::cell::Cell::new(false), aura_mods: Default::default(), aura_wide: Default::default(), aura: Default::default(),
            raid_mods: Default::default(), raid_milestone: Default::default() };
        for id in ADDON {
            let t = bond_tier(b, pid, id);
            if t <= 0.0 { continue; }
            if !matches!(id, "preciShip" | "soloShip" | "arcaneShip" | "suntShip" | "skillfulShip" | "swiftShip" | "indomShip" | "steadShip" | "deputShip" | "raidShip" | "emptyShip") { todo!("add-on bond battle effect {}", id); }
            st.tiers.push((id, t));
            st.bb.push((id, buff_params(bond_record(b, id), "env_gbuff_new").unwrap_or_default()));
            st.members.push((id, ops.iter().copied().filter(|&u| is_member(b, u, id)).collect()));
        }
        if !st.tiers.is_empty() { states.push(Rc::new(st)); }
    }
    if states.is_empty() { return; }
    for st in &states { apply_passives(b, st); apply_static(b, st); }
    let states = Rc::new(states);
    let has = |id: &str| states.iter().any(|s| s.tier(id) > 0.0);
    if states.iter().any(|s| s.tier("preciShip") >= 2.0 && nb(s.bb("preciShip"), "silence") > 0.0) {
        // 精准 tier 2 (a season whose blackboard carries `silence`): a ranged operator's attack silences the enemies it targets
        let sts = states.clone();
        b.on("attack", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let a = match c.attacker { Some(a) => a, None => return };
            let st = match sts.iter().find(|s| bt.units[a].owner_id.as_deref() == Some(s.pid.as_str())) { Some(s) => s.clone(), None => return };
            if st.tier("preciShip") < 2.0 || !matches!(&bt.units[a].def, Def::Op(d) if d.position == "RANGED") { return; }
            let duration = nb(st.bb("preciShip"), "silence");
            if !(duration > 0.0) { return; }
            for t in c.targets.clone() {
                if bt.units[t].side == Side::Enemy && bt.units[t].alive { bt.apply_status(t, "silence", crate::sim::status::StatusOpts { duration: Some(duration), source: Some(a), ..Default::default() }); }
            }
        }), 0.0, Owner::None, false);
    }
    if states.iter().any(|s| s.tiers.iter().any(|t| LAYERED.contains(&t.0))) {
        let sts = states.clone();
        b.on("bondLayersChanged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let pid = c.extra.get("playerId").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let bond = c.extra.get("bondId").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let st = match sts.iter().find(|s| s.pid == pid) { Some(s) => s.clone(), None => return };
            if st.tier(&bond) <= 0.0 || !LAYERED.contains(&bond.as_str()) || st.pending.get() { return; }
            st.pending.set(true);
            bt.after(0.0, Rc::new(move |b2: &mut Battle, _s| { st.pending.set(false); apply_passives(b2, &st); if st.tier("skillfulShip") > 0.0 { update_aura(b2, &st); } }), Owner::None, false);
        }), 0.0, Owner::None, false);
    }
    // 灵巧 aura (deploy / death immediately, relocations through a cheap poll)
    if has("skillfulShip") {
        let aura: Rc<Vec<Rc<AddonSt>>> = Rc::new(states.iter().filter(|s| s.tier("skillfulShip") > 0.0).cloned().collect());
        let refresh = { let a = aura.clone(); Rc::new(move |bt: &mut Battle, pid: Option<String>| { for st in a.iter() { if pid.is_none() || pid.as_deref() == Some(st.pid.as_str()) { update_aura(bt, st); } } }) };
        let r1 = refresh.clone();
        b.on("battleStart", Rc::new(move |bt: &mut Battle, _c: &mut Ctx| r1(bt, None)), 0.0, Owner::None, false);
        for ev in ["deploy", "death"] {
            let (r2, sts) = (refresh.clone(), states.clone());
            b.on(ev, Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
                let u = match c.unit { Some(u) => u, None => return };
                if bt.units[u].kind != Kind::Op { return; }
                let oid = bt.units[u].owner_id.clone();
                if sts.iter().any(|s| oid.as_deref() == Some(s.pid.as_str()) && s.tier("skillfulShip") > 0.0) { r2(bt, oid); }
            }), 0.0, Owner::None, false);
        }
        let r3 = refresh.clone();
        b.every(0.25, Rc::new(move |bt: &mut Battle, _s| r3(bt, None)), Owner::None, false);
    }
    // 突袭: a revive arms one reselect; the 0.25 s poll jumps idle / ready members next to a ground enemy
    let raid: Vec<Rc<AddonSt>> = states.iter().filter(|s| s.tier("raidShip") > 0.0 && !s.members("raidShip").is_empty()).cloned().collect();
    if !raid.is_empty() {
        let raid = Rc::new(raid);
        let r1 = raid.clone();
        b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let u = match c.unit { Some(u) => u, None => return };
            let moved = c.extra.get("move").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false);
            // (upstream 6ff591cf): 不屈's stand-up comes through the redeploy phase with its timer already
            // at 0; its free-deploy flag, still set here (this hook is registered before 不屈's, which spends it), marks it as a
            // revive.
            let early = bt.units[u].respawn_at > bt.time + 1e-9
                || bt.units[u].mem.get("indomFreeDeploy").and_then(|x| x.as_bool()) == Some(true);
            if c.initial || moved || bt.units[u].remove_reason.as_deref() != Some("killed") || !early { return; }
            if r1.iter().any(|s| s.members("raidShip").contains(&u)) { let seq = bt.units[u].deploy_seq as f64; bt.units[u].mem.insert("raidReviveSeq".into(), seq.into()); }
        }), 0.0, Owner::None, false);
        b.every(RAID_POLL, Rc::new(move |bt: &mut Battle, _s| { for st in raid.iter() { raid_poll(bt, st); } }), Owner::None, false);
    }
    if has("swiftShip") { // 迅捷: a member's skill end → p chance of +normal_sp; at power_bond_stack_cnt layers, p chance of +power_sp
        let sts = states.clone();
        b.on("skillEnd", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let u = match c.unit { Some(u) => u, None => return };
            if bt.units[u].kind != Kind::Op || c.reason.as_deref() == Some("death") || !bt.units[u].alive || bt.units[u].skill.is_none() { return; }
            let st = match sts.iter().find(|s| bt.units[u].owner_id.as_deref() == Some(s.pid.as_str())) { Some(s) => s.clone(), None => return };
            if st.tier("swiftShip") <= 0.0 { return; }
            let bb = st.bb("swiftShip").clone();
            let lv = bond_layers(bt, &st.pid, "swiftShip");
            let p = crate::jsmath::max(0.0, crate::jsmath::min(1.0, nb(&bb, "base_prob") + nb(&bb, "prob_per_stack") * lv));
            if st.members("swiftShip").contains(&u) && bt.rng.next() < p { bt.skill_gain_sp(u, nb(&bb, "normal_sp"), "bond", false, false); }
            if lv >= kits::num(bb.get("power_bond_stack_cnt"), f64::INFINITY) && bt.rng.next() < p { bt.skill_gain_sp(u, nb(&bb, "power_sp"), "bond", false, false); }
        }), 0.0, Owner::None, false);
    }
    if has("soloShip") || states.iter().any(|s| s.tier("suntShip") >= 2.0) {
        let sts = states.clone();
        b.on("deploy", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let u = match c.unit { Some(u) => u, None => return };
            if bt.units[u].kind != Kind::Op && bt.units[u].kind != Kind::Token { return; }
            let st = match sts.iter().find(|s| bt.units[u].owner_id.as_deref() == Some(s.pid.as_str())) { Some(s) => s.clone(), None => return };
            if bt.units[u].kind == Kind::Op && st.tier("soloShip") > 0.0 && st.members("soloShip").contains(&u) && bt.units[u].skill.is_some() {
                let n = nb(st.bb("soloShip"), "sp");
                if n > 0.0 { bt.skill_gain_sp(u, n, "init", false, false); }
            }
            if bt.units[u].kind == Kind::Token && st.tier("suntShip") >= 2.0 && bt.units[u].owner_unit.map(|o| is_elite_unit(bt, o)).unwrap_or(false) { let bb = st.bb("suntShip").clone(); sunt_sp_cost(bt, u, &bb); }
        }), 0.0, Owner::None, false);
    }
    if has("indomShip") { // 不屈: a ground operator leaving (killed / retreat / merchant) → p chance to bank a free redeploy
        // (a 傀儡师 switch — hook `dollSwap` — banks the free deployment: u.mem.indomFreeDeploy)
        let sts: Rc<Vec<Rc<AddonSt>>> = states.clone();
        let sts2 = states.clone();
        let st_of = |bt: &Battle, sts: &[Rc<AddonSt>], u: usize| -> Option<Rc<AddonSt>> {
            if bt.units[u].kind != Kind::Op || bt.units[u].def.op().position != "MELEE" { return None; }
            sts.iter().find(|s| bt.units[u].owner_id.as_deref() == Some(s.pid.as_str())).filter(|s| s.tier("indomShip") > 0.0).cloned()
        };
        b.on("death", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let u = match c.unit { Some(u) => u, None => return };
            let banked = crate::jsv::truthy(bt.units[u].mem.get("indomFreeDeploy"));
            let r = c.reason.as_deref().unwrap_or("");
            if !(r == "killed" || r == "retreat" || r == "merchant") { return; }
            let st = st_of(bt, &sts, u);
            if st.is_none() && !(banked && bt.units[u].kind == Kind::Op) { return; }
            if let Some(st) = &st {
                if r == "killed" && st.tier("indomShip") >= 2.0 {
                    let sp = nb(st.bb("indomShip"), "sp");
                    if sp > 0.0 { for &o in &st.ops { if bt.units[o].alive && bt.units[o].deployed && bt.units[o].skill.is_some() { bt.skill_gain_sp(o, sp, "bond", false, false); } } }
                }
            }
            // (upstream e0910eb6, PR #1069 / DESIGN §37.491; the official card buff UNTIL_NEXT_SPAWN with
            // respawn_time 0 and cost_scale 0): no same-tick lock and no redeploy inside `death` — a hit banks a free deploy
            // (indomFreeDeploy + indomPending), sets the respawn timer to now and claims the death (revivedBy), and the
            // redeploy phase (check_redeploys, cost 0) stands the unit up where it lies, waiting while its tile is taken; a
            // second lethal hit in the same tick rolls again.
            if bt.units[u].alive || bt.units[u].removed { return; }
            let go = banked || match &st { Some(st) => { let bb = st.bb("indomShip").clone(); let p = crate::jsmath::max(0.0, crate::jsmath::min(1.0, nb(&bb, "base_prob") + nb(&bb, "prob_per_stack") * bond_layers(bt, &st.pid, "indomShip"))); bt.rng.next() < p } None => false };
            if go {
                let t = bt.time;
                let un = &mut bt.units[u];
                un.mem.insert("indomFreeDeploy".into(), true.into());
                un.mem.insert("indomPending".into(), true.into());
                un.respawn_at = crate::jsmath::min(un.respawn_at, t);
                c.extra.insert("revivedBy".into(), "bond:indomShip".into());
            }
        }), 10.0, Owner::None, false);
        b.on("dollSwap", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let u = match c.unit { Some(u) => u, None => return };
            let st = match st_of(bt, &sts2, u) { Some(s) => s, None => return };
            if !bt.units[u].alive || crate::jsv::truthy(bt.units[u].mem.get("indomFreeDeploy")) { return; }
            let bb = st.bb("indomShip").clone();
            let p = crate::jsmath::max(0.0, crate::jsmath::min(1.0, nb(&bb, "base_prob") + nb(&bb, "prob_per_stack") * bond_layers(bt, &st.pid, "indomShip")));
            if bt.rng.next() < p { bt.units[u].mem.insert("indomFreeDeploy".into(), true.into()); }
        }), 0.0, Owner::None, false);
        b.on("deploy", Rc::new(|bt: &mut Battle, c: &mut Ctx| { if let Some(u) = c.unit {
            // the banked stand-up is this deploy — the revive's time goes on mem.indomShip here
            if crate::jsv::truthy(bt.units[u].mem.get("indomPending")) {
                let t = bt.time;
                bt.units[u].mem.insert("indomPending".into(), false.into());
                bt.units[u].mem.insert("indomShip".into(), t.into());
            }
            if crate::jsv::truthy(bt.units[u].mem.get("indomFreeDeploy")) { bt.units[u].mem.insert("indomFreeDeploy".into(), false.into()); }
        } }), 0.0, Owner::None, false);
    }
    // 坚守 (tier 2) share + thorns, 奥术 rider
    let stead = states.iter().any(|s| s.tier("steadShip") >= 2.0);
    let arcane = has("arcaneShip");
    if stead {
        let sts = states.clone();
        b.on("hpDamage", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let t = match c.target { Some(t) => t, None => return };
            let share = c.info.as_ref().map(|d| d.borrow().tags.iter().any(|x| x == "bond:stead:share")).unwrap_or(false);
            if bt.units[t].side != Side::Ally || bt.units[t].kind != Kind::Op || share { return; }
            let st = match sts.iter().find(|s| bt.units[t].owner_id.as_deref() == Some(s.pid.as_str())) { Some(s) => s.clone(), None => return };
            if st.tier("steadShip") < 2.0 || st.members("steadShip").contains(&t) { return; }
            let members: Vec<usize> = st.members("steadShip").iter().copied().filter(|&m| on_field(bt, m)).collect();
            if members.is_empty() { return; }
            let ratio = crate::jsmath::max(0.0, crate::jsmath::min(1.0, nb(st.bb("steadShip"), "damage_resistance")));
            crate::sim::attack::reserve_transfer(c, ratio, "bond:stead:share", Rc::new(move |b2: &mut Battle, amount: f64, tags: &[String]| {
                let n = members.len() as f64;
                for &m in &members {
                    b2.deal_damage_req(None, None, m, crate::sim::attack::DmgOpts { amount: amount / n, typ: "true".into(), can_dodge: Some(false), calculation: Some("resolved".into()), tags: tags.to_vec(), ..Default::default() }, None);
                }
            }));
        }), -2000.0, Owner::None, false);
    }
    if stead || arcane {
        let sts = states.clone();
        b.on("damaged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
            let t = match c.target { Some(t) => t, None => return };
            let dmg = match &c.info { Some(d) => d.clone(), None => return };
            if bt.units[t].side == Side::Ally {
                if !stead || bt.units[t].kind != Kind::Op { return; }
                let st = match sts.iter().find(|s| bt.units[t].owner_id.as_deref() == Some(s.pid.as_str())) { Some(s) => s.clone(), None => return };
                if st.tier("steadShip") < 2.0 { return; }
                // (dmg.steadThorn: the thorn hits an enemy source, never an ally — it cannot reach this branch)
                let skip = { let d = dmg.borrow(); d.tags.iter().any(|x| x == "bond:stead:share" || x == "hpLoss") } || c.extra.get("type").and_then(|x| x.as_str()) == Some("element");
                if skip || !st.members("steadShip").contains(&t) { return; }
                let bb = st.bb("steadShip").clone();
                if bb.get("base_damage_value").map(|x| x.is_null()).unwrap_or(true) && bb.get("damage_value_per_stack").map(|x| x.is_null()).unwrap_or(true) { return; }
                let last = bt.units[t].mem.get("bond:steadShip:cd").and_then(|x| x.as_f64()).unwrap_or(f64::NEG_INFINITY);
                if bt.time - last < nb(&bb, "cd_duration") - 1e-9 { return; }
                let now = bt.time; bt.units[t].mem.insert("bond:steadShip:cd".into(), now.into());
                let src = match c.source { Some(s) if bt.units[s].side == Side::Enemy && bt.units[s].alive => s, _ => return };
                let amount = nb(&bb, "base_damage_value") + nb(&bb, "damage_value_per_stack") * bond_layers(bt, &st.pid, "steadShip");
                bt.deal_damage(Some(t), src, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), can_dodge: Some(false), sourceless: true, ..Default::default() });
                if bt.units[src].alive && bb.get("damage_scale").map(|x| !x.is_null()).unwrap_or(false) {
                    bt.apply_status(src, "fragile", crate::sim::status::StatusOpts { duration: Some(kits::num(bb.get("weak[limit]"), 5.0)), value: Some(kits::num(bb.get("damage_scale"), 1.0) - 1.0), source: Some(t), ..Default::default() });
                }
                return;
            }
            if !arcane || bt.units[t].side != Side::Enemy || !bt.units[t].alive { return; }
            let src = match c.source { Some(s) if bt.units[s].kind == Kind::Op => s, _ => return };
            let st = match sts.iter().find(|s| bt.units[src].owner_id.as_deref() == Some(s.pid.as_str())) { Some(s) => s.clone(), None => return };
            if st.tier("arcaneShip") <= 0.0 || !st.members("arcaneShip").contains(&src) { return; }
            // regulation.js arcaneRider (act3: no base_damage_scale): ATK snapshotted now; element / dot / periodic hits get
            // the rider one tick later (after(0)), ordinary hits in this chain
            if arcane_rider_skips(&dmg.borrow()) { return; }
            let bb = st.bb("arcaneShip");
            let scale = (nb(bb, "atk_base") + nb(bb, "atk_per_stack") * bond_layers(bt, &st.pid, "arcaneShip")).abs();
            if !(scale > 0.0) { return; }
            let amount = scale * bt.units[src].s().atk;
            let deal = Rc::new(move |b2: &mut Battle, _s: &crate::sim::hooks::SchedRef| {
                if !b2.units[t].alive || b2.units[t].removed { return; }
                b2.deal_damage(Some(src), t, crate::sim::attack::DmgOpts { amount, typ: "arts".into(), attack_type: Some("ADDITION".into()), tags: vec!["addition".into(), "bond:arcane".into()], ..Default::default() });
            });
            if rider_defers(&dmg.borrow()) { bt.after(0.0, deal, Owner::Unit(src), false); }
            else { let s: crate::sim::hooks::SchedRef = Rc::new(std::cell::RefCell::new(crate::sim::hooks::SchedState { due: 0.0, cancelled: false, count: 0 })); deal(bt, &s); }
        }), 0.0, Owner::None, false);
    }
}
