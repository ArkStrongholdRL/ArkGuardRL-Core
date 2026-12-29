//! server/sim/content/bonds.js. Install core effects in player order, then regulation extras,
//! Arcane reveal and add-on hooks. A command may replace the effect of an active bond.
mod addon;
mod core;
mod layers;
mod regulation;

pub use layers::{
    add_layers, add_temp_layers, effective_bond_layers, gain_layers, on_layers, remove_temp_layers,
    restore_unite_temp_layers, temp_bond_layers, temp_layers, top_active_bond,
};

use crate::sim::hooks::Ctx;
use crate::sim::unit::{BuffSpec, Kind, Mods, Refresh};
use crate::sim::Battle;
use serde_json::Value;

/// support bondState / bondTier / bondActive / bondLayers (the player's battle input `bonds`)
pub fn bond_state<'a>(b: &'a Battle, pid: &str, id: &str) -> Option<&'a Value> { b.players.iter().find(|p| p.player_id == pid)?.bonds.get(id).filter(|x| x.is_object()) }
pub fn bond_tier(b: &Battle, pid: &str, id: &str) -> f64 {
    match bond_state(b, pid, id) { Some(s) if crate::jsv::truthy(s.get("active")) => crate::jsmath::max(1.0, crate::sim::fin(s.get("tier"), 1.0).floor()), _ => 0.0 }
}
pub fn bond_active(b: &Battle, pid: &str, id: &str) -> bool { bond_tier(b, pid, id) >= 1.0 }
/// support bondLayers: effective battle layers (permanent + temporary, also while inactive) — battle.effectiveBondLayers
pub fn bond_layers(b: &Battle, pid: &str, id: &str) -> f64 { effective_bond_layers(b, pid, id) }
/// `this.data.regulationLayers && this.data.rawBond(id)?.noStack`: a bond without layers (绝技, 独行, 调和, 协防干员). The
/// data is version data of the 规程 family (regulationLayers true; see misc.rs).
pub fn no_stack(b: &Battle, id: &str) -> bool { crate::jsv::truthy(bond_record(b, id).and_then(|r| r.get("noStack"))) }

/// support buffParams(rec, key)
pub fn buff_params(rec: Option<&Value>, key: &str) -> Option<serde_json::Map<String, Value>> {
    for bf in rec?.get("buffs").and_then(|x| x.as_array())? {
        if !bf.is_object() { continue; }
        let bk = bf.get("key").and_then(|x| x.as_str());
        let bbk = bf.get("bbStr").and_then(|x| x.get("key")).and_then(|x| x.as_str());
        if bk == Some(key) || bbk == Some(key) {
            let mut p = bf.get("bb").and_then(|x| x.as_object()).cloned().unwrap_or_default();
            if let Some(s) = bf.get("bbStr").and_then(|x| x.as_object()) { for (k, v) in s { p.insert(k.clone(), v.clone()); } }
            return Some(p);
        }
    }
    None
}
pub fn bond_record<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> { b.data.raw.get("game").and_then(|g| g.get("bonds")).and_then(|x| x.get(id)) }

const CORE: [&str; 8] = ["yanShip", "sargonShip", "victoriaShip", "kjeragShip", "lateranoShip", "egirShip", "siracusaShip", "kazimierzShip"];
const EXTRA: [(&str, &str); 4] = [
    ("ursusShip", "bondeffect_ursus"),
    ("iberiaShip", "bondeffect_iberia"),
    ("lethaniaShip", "bondeffect_lethania"),
    ("docShip", "bondeffect_doc"),
];
const ADDON: [&str; 11] = ["preciShip", "swiftShip", "skillfulShip", "arcaneShip", "steadShip", "deputShip", "raidShip", "indomShip", "emptyShip", "soloShip", "suntShip"];

pub fn install(b: &mut Battle) {
    // core.js install (INSTALLERS order) + regulation installExtra
    let pids: Vec<String> = b.players.iter().map(|p| p.player_id.clone()).collect();
    for pid in &pids {
        for id in CORE {
            if !bond_active(b, pid, id) { continue; }
            let members: Vec<usize> = b.ally_units.iter().copied().filter(|&u| b.units[u].owner_id.as_deref() == Some(pid.as_str()) && b.units[u].kind == Kind::Op && is_member(b, u, id)).collect();
            if members.is_empty() { continue; }
            let mut eff = bond_record(b, id).and_then(|r| r.get("effectId").and_then(|x| x.as_str()).map(|s| s.to_string())).unwrap_or_default();
            // playerBondRecord: a 规程 指令 may swap the effect (input.bondEffectOverrides[effectId]).
            if let Some(replacement) = b.players.iter().find(|p| &p.player_id == pid)
                .and_then(|p| p.input.get("bondEffectOverrides"))
                .and_then(|o| o.get(&eff))
                .and_then(|x| x.as_str()) {
                eff = replacement.to_string();
            }
            match eff.as_str() {
                "bondeffect_sargon_2" => regulation::install_sargon2(b, pid, &eff, members),
                "bondeffect_kjerag_2" => regulation::install_kjerag2(b, pid, &eff, members),
                "bondeffect_yan_2" => regulation::install_yan2(b, pid, &eff, members),
                "bondeffect_siracusa_2" => regulation::install_siracusa2(b, pid, &eff, members),
                "bondeffect_kazimierz_2" => regulation::install_kazimierz2(b, pid, &eff, members),
                "bondeffect_victoria_2" => regulation::install_victoria2(b, pid, &eff, members),
                "bondeffect_egir_2" => regulation::install_egir2(b, pid, &eff, members),
                _ if id == "yanShip" => core::install_yan(b, pid, &eff, members),
                _ if id == "sargonShip" => core::install_sargon(b, pid, &eff, members),
                _ if id == "kazimierzShip" => core::install_kazimierz(b, pid, &eff, members),
                _ if id == "lateranoShip" => core::install_laterano(b, pid, &eff, members),
                _ if id == "egirShip" && eff != "bondeffect_egir_2" => {
                    // core.js install: the bond record's 盟约 buff, else the effect record's (key act1autochess_bond_eff_egir)
                    let key = "act1autochess_bond_eff_egir";
                    let bb = buff_params(bond_record(b, id), key).or_else(|| buff_params(effect_record(b, &eff).as_ref(), key));
                    match bb { Some(bb) => core::install_egir(b, pid, bb, members), None => todo!("core bond battle effect {} without its buff ({})", id, eff) }
                }
                _ if id == "victoriaShip" && !eff.starts_with("bondeffect_victoria_2") => {
                    // core.js install: the bond record's 盟约 buff, else the effect record's (legacy key act1autochess_bond_eff_victoria)
                    let key = "act1autochess_bond_eff_victoria";
                    let bb = buff_params(bond_record(b, id), key).or_else(|| buff_params(effect_record(b, &eff).as_ref(), key));
                    match bb { Some(bb) => core::install_victoria(b, pid, bb, members), None => todo!("core bond battle effect {} without its buff ({})", id, eff) }
                }
                _ if id == "kjeragShip" && eff != "bondeffect_kjerag_2" => {
                    // V3_1_1 (bondeffect_kjerag, buff env_gbuff_new with bbStr.key act1autochess_bond_eff_kjerag): core.js
                    // installKjerag with the bond record's 盟约 buff, else the effect record's
                    let key = "act1autochess_bond_eff_kjerag";
                    let bb = buff_params(bond_record(b, id), key).or_else(|| buff_params(effect_record(b, &eff).as_ref(), key));
                    match bb {
                        Some(bb) => {
                            core::install_kjerag_core(b, pid, &bb, &members);
                            if reached(b, pid, "kjeragShip", super::kits::num(bb.get("power_bond_char_cnt"), 0.0)) { core::kjerag_cold_wind(b, pid, &bb); }
                        }
                        None => todo!("core bond battle effect {} without its buff ({})", id, eff),
                    }
                }
                _ if id == "siracusaShip" && eff != "bondeffect_siracusa_2" => {
                    // V3_1_1 (bondeffect_siracusa, bbStr.key act2autochess_bond_eff_siracusa): core.js installSiracusa
                    let key = "act2autochess_bond_eff_siracusa";
                    let bb = buff_params(bond_record(b, id), key).or_else(|| buff_params(effect_record(b, &eff).as_ref(), key));
                    match bb { Some(bb) => core::install_siracusa_core(b, pid, &bb, members), None => todo!("core bond battle effect {} without its buff ({})", id, eff) }
                }
                _ => todo!("core bond battle effect {} ({})", id, eff),
            }
        }
    }
    // regulation.js installExtra: per player, the active extra bonds with members (bondMembers: operators)
    for pid in &pids {
        for (id, eff) in EXTRA {
            if !bond_active(b, pid, id) { continue; }
            let cur = bond_record(b, id).and_then(|r| r.get("effectId").and_then(|x| x.as_str()).map(|s| s.to_string()));
            if cur.as_deref().map(|c| c != eff).unwrap_or(false) { continue; }
            let members: Vec<usize> = b.ally_units.iter().copied().filter(|&u| b.units[u].owner_id.as_deref() == Some(pid.as_str()) && b.units[u].kind == Kind::Op && is_member(b, u, id)).collect();
            if members.is_empty() { continue; }
            match id {
                "lethaniaShip" => super::lethania::install(b, pid, members), "docShip" => regulation::install_doc(b, pid, cur.as_deref().unwrap_or(eff), members),
                "ursusShip" => regulation::install_ursus(b, pid, cur.as_deref().unwrap_or(eff), members),
                "iberiaShip" => regulation::install_iberia(b, pid, cur.as_deref().unwrap_or(eff), members),
                o => todo!("regulation extra bond {}", o),
            }
        }
    }
    // addon.js → addon/battle.js install: installArcaneExtra, then the add-on states
    regulation::install_arcane_extra(b);
    addon::install_addon(b, &pids);
}

pub fn effect_record(b: &Battle, id: &str) -> Option<Value> { b.data.raw.get("game").and_then(|g| g.get("effects")).and_then(|x| x.get(id)).cloned() }
/// regulation.js bbOf(bondId, effectId, key): the bond record's buff, else the effect record's, else {}
fn bb_of(b: &Battle, bond: &str, eff: &str, key: &str) -> serde_json::Map<String, Value> {
    buff_params(bond_record(b, bond), key).or_else(|| buff_params(effect_record(b, eff).as_ref(), key)).unwrap_or_default()
}
/// regulation.js scaled(bb, baseKey, perKey, L, maxKey)
fn scaled(bb: &serde_json::Map<String, Value>, base: &str, per: &str, l: f64, max: &str) -> f64 {
    let mut v = nb(bb, base) + nb(bb, per) * l;
    if let Some(c) = bb.get(max).and_then(|x| x.as_f64()) { if c != 0.0 { v = crate::jsmath::min(v, c); } }
    v
}
fn on_field(b: &Battle, u: usize) -> bool { b.units[u].alive && b.units[u].deployed }

// ---- regulation.js helpers shared by the 规程 effects below
type DmgInfo = crate::sim::attack::DamageInfo;
/// regulation.js tagged(dmg, tag)
fn tagged(d: &DmgInfo, tag: &str) -> bool { d.tags.iter().any(|t| t == tag) }

/// regulation.js arcaneRiderSkips(dmg): a cancelled modifier, 流失, or attack type ADDITION (addition / bond:arcane tags)
fn arcane_rider_skips(d: &DmgInfo) -> bool {
    // The rider follows damage to HP only: building an element gauge does not count, elemental damage to HP does.
    if d.typ == "element" && crate::realfix::on(crate::realfix::ARCANEHP) { return true; }
    d.cancel || tagged(d, "hpLoss") || d.attack_type == "ADDITION" || tagged(d, "addition") || tagged(d, "bond:arcane")
}
/// regulation.js kazimierzRiderDefers / arcaneRiderDefers(dmg): element, dot and periodic hits get the rider next tick
fn rider_defers(d: &DmgInfo) -> bool { d.typ == "element" || d.typ == "elemental" || tagged(d, "dot") || tagged(d, "periodic") }
/// regulation.js inRadius(u, x, y, r)
fn in_radius(b: &Battle, u: usize, x: f64, y: f64, r: f64) -> bool { let (dx, dy) = (b.units[u].x - x, b.units[u].y - y); dx * dx + dy * dy <= r * r + 1e-9 }
/// num(u.s.atk)
fn atk_of(b: &mut Battle, u: usize) -> f64 { let a = b.units[u].s().atk; if a.is_finite() { a } else { 0.0 } }
fn revived_by(c: &Ctx) -> bool { c.extra.get("revivedBy").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false) }
/// support isGroundOp(u): a melee-position operator
fn is_ground_op(b: &Battle, u: usize) -> bool { b.units[u].kind == Kind::Op && b.units[u].def.op().position == "MELEE" }
/// support isRangedOp(u) (origin/dev 8772b8fc): 「远程干员」 — an operator of position RANGED, or one
/// that may also stand on a ranged tile (simdata `placeOnRanged`, else shared/highGround.js meleeOnHighGround of its record)
fn is_ranged_op(b: &Battle, u: usize) -> bool {
    if b.units[u].kind != Kind::Op { return false; }
    let d = b.units[u].def.op();
    d.position == "RANGED" || d.v.get("placeOnRanged") == Some(&Value::Bool(true)) || melee_on_high_ground(&d.raw)
}
/// shared/highGround.js meleeOnHighGround(rec): a MELEE record with `placeOnRanged: true` (build-data's flag) or whose trait
/// without a module (`traitBase || trait`) reads 「可以放置于远程位」 (the 推击手 / 钩索师 branch trait)
fn melee_on_high_ground(rec: &Value) -> bool {
    if rec.get("position").and_then(|x| x.as_str()) != Some("MELEE") { return false; }
    if rec.get("placeOnRanged") == Some(&Value::Bool(true)) { return true; }
    let t = rec.get("traitBase").filter(|x| crate::jsv::truthy(Some(x))).or_else(|| rec.get("trait"));
    t.and_then(|t| t.get("desc")).and_then(|x| x.as_str()).map(|s| s.contains("可以放置于远程位")).unwrap_or(false)
}

const N4: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const N8: [(i32, i32); 8] = [(1, -1), (1, 0), (1, 1), (0, -1), (0, 1), (-1, -1), (-1, 0), (-1, 1)];
/// battle.unitAt(r, c): `_occ[r * COLS + c]` (no bounds check in JS: out-of-row offsets wrap)
fn unit_at_k(b: &Battle, r: i32, c: i32) -> Option<usize> {
    let k = r * crate::sim::COLS + c;
    if k < 0 || k as usize >= b.occ.len() { return None; }
    b.occ[k as usize].filter(|&u| b.units[u].alive)
}

/// support unitBonds(u): the def's bonds (+ the bonds its items grant: todo)
pub fn unit_bonds(b: &Battle, u: usize) -> Vec<String> {
    if b.units[u].kind != Kind::Op { return vec![]; }
    let mut out = b.units[u].def.op().bonds.clone();
    // grantedBondsByMorph (official mode): 变形同构体 (canGiveBond) + another item's giveBondId
    let items = b.units[u].items.clone();
    if items.len() >= 2 {
        let recs: Vec<Value> = items.iter().filter_map(|id| super::items::item_record(b, id)).collect();
        if recs.iter().any(|r| crate::jsv::truthy(r.get("canGiveBond"))) {
            for r in &recs {
                if crate::jsv::truthy(r.get("canGiveBond")) { continue; }
                if let Some(id) = r.get("giveBondId").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) { if bond_record(b, id).is_some() && !out.iter().any(|x| x == id) { out.push(id.to_string()); } }
            }
        }
    }
    out
}
/// support isMember(battle, u, bondId)
pub fn is_member(b: &Battle, u: usize, id: &str) -> bool {
    let own = unit_bonds(b, u);
    if own.iter().any(|x| x == id) { return true; }
    CORE.contains(&id) && own.iter().any(|x| x == "maniShip") && b.units[u].owner_id.as_deref().map(|p| bond_active(b, p, "maniShip")).unwrap_or(false)
}
/// support directMods({ atk, def, hp }) under DIRECT_BONUS_STACKING 'add'
pub fn direct_mods(atk: f64, def: f64, hp: f64) -> Mods {
    let mut m: Mods = vec![];
    for (k, v) in [("atkPct", atk), ("defPct", def), ("hpPct", hp)] { if v.is_finite() && v != 0.0 { m.push((k.into(), v)); } }
    m
}
fn passive_buff(b: &mut Battle, u: usize, key: &str, mods: Mods) {
    let mut bs = BuffSpec::new(key); bs.mods = Some(mods); bs.persist = true; bs.allow_dead = true; bs.refresh = Some(Refresh::Replace);
    b.add_buff(u, bs);
}
fn nb(bb: &serde_json::Map<String, Value>, k: &str) -> f64 { super::kits::num(bb.get(k), 0.0) }

/// regulation.js reached(battle, pid, bondId, cnt): the bond's count (or the tier of that threshold) reaches cnt
fn reached(b: &Battle, pid: &str, id: &str, cnt: f64) -> bool {
    let st = match bond_state(b, pid, id) { Some(s) => s, None => return false };
    if !crate::jsv::truthy(st.get("active")) { return false; }
    if !(cnt > 0.0) { return false; }
    if super::kits::num(st.get("count"), 0.0) >= cnt { return true; }
    let pos = bond_record(b, id).and_then(|r| r.get("thresholds").and_then(|x| x.as_array())).and_then(|th| th.iter().position(|x| x.as_f64() == Some(cnt)));
    match pos { Some(i) => bond_tier(b, pid, id) >= (i + 1) as f64, None => false }
}

pub fn passive_buff_pub(b: &mut Battle, u: usize, key: &str, mods: Mods) { passive_buff(b, u, key, mods); }
pub fn reached_pub(b: &Battle, pid: &str, id: &str, cnt: f64) -> bool { reached(b, pid, id, cnt) }
