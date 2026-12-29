//! IN_BATTLE instances and ordered installer dispatch for server/sim/content/garrisons.js.
mod battle;
mod regulation;
#[cfg(test)]
mod layer_tests;

pub use battle::weakness_type;
pub use regulation::{bond_range_units, stack_max_reach, ursus_temp_extra};

use crate::sim::unit::{Kind, UId};
use crate::sim::Battle;
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;

fn num(v: Option<&Value>, d: f64) -> f64 { super::kits::num(v, d) }

// Percentages stack on the original cap. Command and trait bonuses are flat.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LayerCap {
    base: f64,
    factor: f64,
    add: f64,
}

impl LayerCap {
    fn new(base: f64, add: f64) -> Self {
        Self { base, factor: 0.0, add }
    }

    pub(crate) fn raised(self, factor: f64, add: f64) -> Self {
        Self { factor: self.factor + factor, add: self.add + add, ..self }
    }

    pub(crate) fn value(self) -> f64 {
        if self.base <= 0.0 { return f64::INFINITY; }
        scaled_cap(self.base, self.factor, self.add)
    }
}

pub(crate) fn scaled_cap(base: f64, factor: f64, add: f64) -> f64 {
    let scaled = if factor == 0.0 { base } else { (base * (1.0 + factor) - 1e-9).ceil() };
    scaled.max(0.0) + add
}

#[allow(dead_code)]
struct It { stack_applied: Cell<bool>, unit: UId, gid: String, key: String, bb: Value, bb_str: Value, payload: bool, desc: String, cap: Cell<LayerCap>, cap_key: String, cnt: Cell<f64>, whole_used: Cell<f64>, k: Cell<f64>, aura_ready: Cell<bool>, aura: std::cell::RefCell<Vec<UId>> }
/// a read-only view of one IN_BATTLE instance (crate::layercap, the battle layer-cap calculator): its unit, garrison id,
/// effect key, blackboards, the cap as it stands now (after the stack-max raisers) and its cap key
#[derive(Clone, Debug)]
pub struct GarView { pub unit: UId, pub gid: String, pub key: String, pub bb: Value, pub bb_str: Value, pub payload: bool, pub desc: String, pub cap: f64, #[cfg(feature = "legacy-tools")] pub(crate) limit: LayerCap, pub cap_key: String }
/// every instance of the battle (garrisons:all), as they stand now
pub fn view(b: &Battle) -> Vec<GarView> {
    b.ext.get("garrisons:all").and_then(|x| x.clone().downcast::<Vec<Rc<It>>>().ok()).map(|v| v.iter().map(|it| GarView {
        unit: it.unit, gid: it.gid.clone(), key: it.key.clone(), bb: it.bb.clone(), bb_str: it.bb_str.clone(), payload: it.payload, desc: it.desc.clone(), cap: it.cap.get().value(), #[cfg(feature = "legacy-tools")] limit: it.cap.get(), cap_key: it.cap_key.clone(),
    }).collect()).unwrap_or_default()
}
fn bs<'a>(it: &'a It, k: &str) -> Option<&'a str> { it.bb_str.get(k).and_then(|x| x.as_str()) }
fn ids(s: Option<&str>) -> Vec<String> { s.unwrap_or("").split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect() }
fn on_field(b: &Battle, u: UId) -> bool { b.units[u].alive && b.units[u].deployed }
fn tier_of(b: &Battle, u: UId) -> f64 { if b.units[u].kind == Kind::Op { crate::jsmath::max(1.0, num(b.units[u].def.op().v.get("tier").or(b.units[u].def.op().raw.get("tier")), 1.0).floor()) } else { todo!("tierOf a non-operator") } }

fn active_unit_bonds(b: &Battle, u: UId) -> Vec<String> { let pid = b.units[u].owner_id.clone().unwrap_or_default(); super::bonds::unit_bonds(b, u).into_iter().filter(|x| super::bonds::bond_active(b, &pid, x)).collect() }

fn make_it(b: &Battle, u: UId, g: &Value, id: &str) -> It {
    let mx = num(g.get("bb").and_then(|bb| bb.get("max_add_count_per_battle")), 0.0);
    let cap = LayerCap::new(mx, num(b.units[u].mem.get("commandLayerCapBonus"), 0.0));
    It { stack_applied: Cell::new(false), unit: u, gid: id.to_string(), key: g.get("effectKey").and_then(|x| x.as_str()).unwrap_or("").to_string(), bb: g.get("bb").cloned().unwrap_or(Value::Object(Default::default())),
        bb_str: g.get("bbStr").cloned().unwrap_or(Value::Object(Default::default())), payload: false, desc: g.get("desc").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        cap: Cell::new(cap), cap_key: format!("gar:{}:{}", id, b.units[u].id), cnt: Cell::new(0.0), whole_used: Cell::new(0.0), k: Cell::new(-1.0), aura_ready: Cell::new(false), aura: Default::default() }
}

pub fn garrison_rec(b: &Battle, id: &str) -> Option<Value> {
    let g = b.data.raw.get("game")?.get("garrisons")?;
    match g { Value::Object(m) => m.get(id).cloned(), Value::Array(a) => a.iter().find(|x| x.get("garrisonId").and_then(|y| y.as_str()) == Some(id)).cloned(), _ => None }
}
fn garrison_ids(b: &Battle, u: UId) -> Vec<String> {
    let d = b.units[u].def.op();
    d.raw.get("garrisonIds").or(d.v.get("garrisonIds")).and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
}

pub fn install(b: &mut Battle) {
    let mut all: Vec<It> = vec![];
    let mut owned: Vec<(UId, String)> = vec![];
    for i in 0..b.ally_units.len() {
        let u = b.ally_units[i];
        if b.units[u].kind != Kind::Op { continue; }
        for gid in garrison_ids(b, u) {
            let g = match garrison_rec(b, &gid) { Some(g) => g, None => continue };
            if g.get("eventType").and_then(|x| x.as_str()) != Some("IN_BATTLE") { continue; }
            let id = g.get("garrisonId").and_then(|x| x.as_str()).unwrap_or(&gid).to_string();
            if owned.iter().any(|(x, y)| *x == u && *y == id) { continue; }
            owned.push((u, id.clone()));
            all.push(make_it(b, u, &g, &id));
        }
    }
    // ADD_BOND grants (before deployment: home tiles), over the operators' own instances
    let own_n = all.len();
    for i in 0..own_n {
        let (unit, key, rune, give, desc, need) = { let it = &all[i]; let g = garrison_rec(b, &it.gid).unwrap_or(Value::Null);
            (it.unit, it.key.clone(), g.get("battleRuneKey").and_then(|x| x.as_str()).unwrap_or("").to_string(),
             it.bb_str.get("give_garrison_id").or(it.bb_str.get("give_garrion_id")).and_then(|x| x.as_str()).map(|s| s.to_string()), it.desc.clone(),
             it.bb_str.get("check_bond_id").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string())) };
        if key != "ADD_BOND" && rune != "give_garrion_to_front" { continue; }
        let g2 = match give.and_then(|id| garrison_rec(b, &id)) { Some(g) => g, None => continue };
        if g2.get("eventType").and_then(|x| x.as_str()) != Some("IN_BATTLE") { continue; }
        // grantTargets(battle, it)
        let ok = |b: &Battle, t: UId| need.as_ref().map(|n| super::bonds::is_member(b, t, n)).unwrap_or(true);
        let owner = b.units[unit].owner_id.clone();
        let ops: Vec<UId> = b.ally_units.iter().copied().filter(|&t| b.units[t].kind == Kind::Op && b.units[t].owner_id == owner && !b.units[t].removed).collect();
        let mut targets: Vec<UId> = vec![];
        if desc.contains("所有") { targets = ops.into_iter().filter(|&t| ok(b, t)).collect(); }
        else if desc.contains("同一行最右边") { todo!("ADD_BOND 同一行最右边"); }
        else {
            if desc.contains("自身和身前") && ok(b, unit) { targets.push(unit); }
            let (fr, fc) = crate::game::front_of(b.units[unit].home_r, b.units[unit].home_c, b.units[unit].dir);
            if let Some(f) = ops.into_iter().find(|&t| b.units[t].home_r == fr && b.units[t].home_c == fc) { if ok(b, f) { targets.push(f); } }
        }
        let id2 = g2.get("garrisonId").and_then(|x| x.as_str()).unwrap_or("").to_string();
        // (upstream #1089, 296bcc21, §37.509): a unit owns its own copy of a garrison id once, plus one
        // copy per OTHER granter: a copy another unit grants is owned under `<gid>@<granter unit id>:<granter gid>` and caps
        // under `gar:<gid>:<unit id>@<granter unit id>`, so each granter's copy works with its own per-battle cap — two 华法琳
        // of one form facing one operator give it two garrison_143, two 阿米娅 two garrison_235, two elite 荒芜拉普兰德 every
        // 【叙拉古】 two garrison_145_a. A self-grant (荒芜拉普兰德 to itself) keeps the plain key and adds nothing over a copy
        // it already owns.
        let granter = all[i].gid.clone();
        for t in targets {
            let from = if t != unit { Some(unit) } else { None };
            let key = match from { Some(f) => format!("{}@{}:{}", id2, b.units[f].id, granter), None => id2.clone() };
            if owned.iter().any(|(x, y)| *x == t && *y == key) { continue; }
            owned.push((t, key));
            let mut it = make_it(b, t, &g2, &id2);
            if let Some(f) = from { it.cap_key = format!("{}@{}", it.cap_key, b.units[f].id); }
            all.push(it);
        }
    }
    mark_payloads(&mut all);
    // battle._garOwned (installLate reads it; set before the empty-board return: a later bench summon still installs)
    b.ext.insert("garrisons:owned", Rc::new(std::cell::RefCell::new(owned)));
    if all.is_empty() { return; }
    let all: Vec<Rc<It>> = all.into_iter().map(Rc::new).collect();
    b.ext.insert("garrisons:all", Rc::new(all.clone()));
    dispatch_installers(b, all);
}

/// battle.js markPayloads(list): per unit, the children of its trigger_buff parents and the event-keyed rows are payloads
fn mark_payloads(all: &mut [It]) {
    let units: Vec<UId> = { let mut v: Vec<UId> = vec![]; for it in all.iter() { if !v.contains(&it.unit) { v.push(it.unit); } } v };
    for u in units {
        let child: Vec<String> = all.iter().filter(|it| it.unit == u && it.bb_str.get("garrison_type").and_then(|x| x.as_str()) == Some("garrison_trigger_buff"))
            .filter_map(|it| it.bb_str.get("garrison_trigger_buff_garrison_key").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string())).collect();
        for it in all.iter_mut().filter(|it| it.unit == u) {
            let ek = it.bb_str.get("garrison_event_key").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false);
            let gt = it.bb_str.get("garrison_type").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false);
            if child.contains(&it.gid) || (ek && !gt) { it.payload = true; }
        }
    }
}

/// battle.js installLate(battle, unit): the IN_BATTLE traits of a unit that joined after the opening install (a bench
/// summon) — no ADD_BOND grants
pub fn install_late(b: &mut Battle, unit: UId) {
    if b.units[unit].kind != Kind::Op { return; }
    let owned = match b.ext.get("garrisons:owned").and_then(|x| x.clone().downcast::<std::cell::RefCell<Vec<(UId, String)>>>().ok()) { Some(o) => o, None => return };
    let mut fresh: Vec<It> = vec![];
    for gid in garrison_ids(b, unit) {
        let g = match garrison_rec(b, &gid) { Some(g) => g, None => continue };
        if g.get("eventType").and_then(|x| x.as_str()) != Some("IN_BATTLE") { continue; }
        let id = g.get("garrisonId").and_then(|x| x.as_str()).unwrap_or(&gid).to_string();
        if owned.borrow().iter().any(|(x, y)| *x == unit && *y == id) { continue; }
        owned.borrow_mut().push((unit, id.clone()));
        fresh.push(make_it(b, unit, &g, &id));
    }
    if fresh.is_empty() { return; }
    // markPayloads(the unit's instances): a unit that joins late has no earlier instance
    mark_payloads(&mut fresh);
    let fresh: Vec<Rc<It>> = fresh.into_iter().map(Rc::new).collect();
    let mut all = b.ext.get("garrisons:all").and_then(|x| x.clone().downcast::<Vec<Rc<It>>>().ok()).map(|v| (*v).clone()).unwrap_or_default();
    all.extend(fresh.iter().cloned());
    b.ext.insert("garrisons:all", Rc::new(all));
    dispatch_installers(b, fresh);
}

/// battle.js dispatchInstallers(battle, slice): the installers by effectKey (first-seen order), then layer readers and hit modifiers
fn dispatch_installers(b: &mut Battle, all: Vec<Rc<It>>) {
    if all.is_empty() { return; }
    // dispatchInstallers: by effectKey in first-seen order
    let mut keys: Vec<String> = vec![];
    for it in &all { if !keys.contains(&it.key) { keys.push(it.key.clone()); } }
    for k in &keys {
        let list: Vec<Rc<It>> = all.iter().filter(|it| &it.key == k).cloned().collect();
        match k.as_str() {
            "GAIN_BUFF" => battle::gain_buff(b, list),
            "attr_common_global_buff" => battle::global_buff(b, list),
            "act1autochess_gar_event_useskill" => battle::use_skill(b, list),
            "act1autochess_gar_event_selfkillenemy" => battle::self_kill_enemy(b, list),
            "act3autochess_gar_effect_switchcharinhand[trigger]" => regulation::switch_from_hand(b, list),
            "act3autochess_gar_effect_ex_bond_cnt" => regulation::extra_bond_count(b, list),
            "act1autochess_gar_event_selfdead" => battle::self_dead(b, list),
            "act2autochess_gar_event_onstart" => battle::on_start(b, list),
            "act2autochess_gar_event_allyenemy_sleepstun_inrange" => battle::sleep_stun_in_range(b, list),
            // the payload of act2autochess_gar_event_onstart (snapshotAura via runChild): the child itself does not listen
            "act3autochess_gar_effect_attrbybond_inrange" => {}
            "act3autochess_gar_effect_bondstackmax" => regulation::stack_max(b, list, all.clone()),
            "act3autochess_gar_event_battlestart" => regulation::battle_start(b, list),
            "act1autochess_gar_event_enemy_abflag_inrange" => battle::enemy_status_in_range(b, list, false),
            "act1autochess_gar_event_recoverhp_enemy_abflag_inrange" => battle::enemy_status_in_range(b, list, true),
            "act3autochess_gar_effect_switchhand_triggergar" => regulation::switch_and_trigger(b, list),
            "act3autochess_gar_event_enemy_epbreak_inrange" => regulation::enemy_ep_break(b, list),
            "act1autochess_gar_event_enemykilled_inrange" => regulation::enemy_killed_in_range(b, list),
            "act3autochess_gar_effect_firstdamgecold" => regulation::first_damage_cold(b, list),
            "act3autochess_gar_effect_attackslow_inrange" => regulation::attack_slow_in_range(b, list),
            "ADD_BOND" | "NONE" | "act3autochess_gar_effect_addsp_inrange" | "act3autochess_gar_effect_minus_respawn" | "act1autochess_gar_eff_chaos" => {}
            // regulation.js: no battle installer (ursusTempExtra reads it for the 乌萨斯 bond task)
            "act3autochess_gar_effect_ursusexbondcnt" => {}
            "act1autochess_gar_eff_attrByBond" | "act2autochess_gar_eff_attrByBond_add_onstart" => {} // installReaders below
            "act3autochess_gar_event_onstart_inrange" => regulation::deploy_in_range(b, list),
            "act3autochess_gar_effect_block_eprecoverspeed_inrange" => regulation::block_ep_recovery(b, list),
            // The empty effect key and unsupported installers fail in the reference port.
            "" | "act1autochess_gar_event_consume_ammo"
            | "act1autochess_gar_event_addition_cnt"
            | "act1autochess_gar_eff_attack_enemy"
            | "act1autochess_gar_eff_respawnTimeByBond"
            | "act2autochess_gar_eff_ab_damageScaleByBond" => todo!("IN_BATTLE garrison installer {}", k),
            _ => {}
        }
    }
    battle::install_readers(b, &all);
    battle::install_hit_mods(b, &all);
}
