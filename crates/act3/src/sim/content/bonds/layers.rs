//! Battle layer accounting, per-source caps and layer change subscriptions.
use super::{bond_active, bond_layers, no_stack};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::unit::Side;
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

// ---- battle/economy.js temporary layers (`battle._temporaryLayers`: Map<playerId, Map<bondId, n>>, insertion-ordered)
type TempLedger = std::cell::RefCell<Vec<(String, Vec<(String, f64)>)>>;
fn temp_ledger(b: &mut Battle) -> Rc<TempLedger> {
    match b.ext.get("battle:tempLayers") { Some(x) => x.clone().downcast::<TempLedger>().unwrap(), None => { let m: Rc<TempLedger> = Rc::new(Default::default()); b.ext.insert("battle:tempLayers", m.clone()); m } }
}
/// economy.js tempLayers(playerId, bondId): battle-local layers, separate from the permanent live copy and its 999 cap
pub fn temp_layers(b: &Battle, pid: &str, bond: &str) -> f64 {
    let l = match b.ext.get("battle:tempLayers") { Some(x) => x.clone().downcast::<TempLedger>().unwrap(), None => return 0.0 };
    let g = l.borrow();
    g.iter().find(|x| x.0 == pid).and_then(|x| x.1.iter().find(|y| y.0 == bond)).map(|y| y.1).filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0)
}
/// economy.js effectiveBondLayers(playerId, bondId): gameplay layers; temporary layers never consume permanent cap room
pub fn effective_bond_layers(b: &Battle, pid: &str, bond: &str) -> f64 {
    if no_stack(b, bond) { return 0.0; }
    // Math.max(0, Number(layers) || 0)
    let raw = b.players.iter().find(|p| p.player_id == pid).and_then(|p| p.bonds.get(bond)).and_then(|s| s.get("layers"));
    let n = crate::jsv::to_number(raw);
    crate::jsmath::max(0.0, if n.is_nan() || n == 0.0 { 0.0 } else { n }) + temp_layers(b, pid, bond)
}
/// battle/players.js (unite battles, before any content installs): restore the helper's own-battle temporary layers from
/// its input `tempLayers` ({ bondId: n }, noStack skipped, each ≤ 10000) — for the players.js port to call
#[allow(dead_code)]
pub fn restore_unite_temp_layers(b: &mut Battle, pid: &str, temp: &Value) {
    if b.kind != "unite" { return; }
    let o = match temp.as_object() { Some(o) => o, None => return };
    let mut entries: Vec<(String, f64)> = vec![];
    for (id, v) in o {
        let n = match v.as_f64() { Some(n) if n.is_finite() && n > 0.0 => n, _ => continue };
        if id.is_empty() || no_stack(b, id) { continue; }
        let n = crate::jsmath::min(1e4, n.floor());
        if n > 0.0 { entries.push((id.clone(), n)); }
    }
    if entries.is_empty() { return; }
    let l = temp_ledger(b);
    let mut g = l.borrow_mut();
    match g.iter_mut().find(|x| x.0 == pid) { Some(x) => x.1 = entries, None => g.push((pid.to_string(), entries)) }
}
/// economy.js addTempLayers(playerId, bondId, n): the actual positive gain, capped at 10000 temporary layers per bond; no
/// permanent layerGain hook (a garrison extra does not recurse)
pub fn add_temp_layers(b: &mut Battle, pid: &str, bond: &str, n: f64) -> f64 {
    if no_stack(b, bond) { return 0.0; }
    if b.finished || b.kind == "unite" || b.player_index(Some(pid)).is_none() || bond.is_empty() || !n.is_finite() || n <= 0.0 { return 0.0; }
    let cur = temp_layers(b, pid, bond);
    change_temp_layers(b, pid, bond, crate::jsmath::min(1e4 - cur, n.floor()))
}
/// economy.js removeTempLayers(playerId, bondId, n): explicit temporary-layer adjustment
#[allow(dead_code)]
pub fn remove_temp_layers(b: &mut Battle, pid: &str, bond: &str, n: f64) -> f64 {
    if b.finished || b.kind == "unite" || !n.is_finite() || n <= 0.0 { return 0.0; }
    let cur = temp_layers(b, pid, bond);
    -change_temp_layers(b, pid, bond, -crate::jsmath::min(cur, n.floor()))
}
/// economy.js _changeTempLayers(playerId, bondId, n): the ledger, the normal / boss receipt (pp.tempLayerGains = the
/// total), then `bondLayersChanged`, `tempLayerGain` (n > 0) and `tempLayerChange`
fn change_temp_layers(b: &mut Battle, pid: &str, bond: &str, n: f64) -> f64 {
    if n == 0.0 || n.is_nan() { return 0.0; }
    let total = temp_layers(b, pid, bond) + n;
    {
        let l = temp_ledger(b);
        let mut g = l.borrow_mut();
        let i = match g.iter().position(|x| x.0 == pid) { Some(i) => i, None => { g.push((pid.to_string(), vec![])); g.len() - 1 } };
        let layers = &mut g[i].1;
        if total > 0.0 { match layers.iter_mut().find(|y| y.0 == bond) { Some(y) => y.1 = total, None => layers.push((bond.to_string(), total)) } }
        else { layers.retain(|y| y.0 != bond); }
        if layers.is_empty() { g.remove(i); }
    }
    // Keep normal/boss receipts until next prep. Unite only carries the own battle's frozen ledger.
    if b.kind != "unite" {
        if let Some(pi) = b.player_index(Some(pid)) {
            let tg = &mut b.per_player[pi].temp_layer_gains;
            if total > 0.0 { tg.insert(bond.into(), total.into()); } else { tg.shift_remove(bond); }
        }
    }
    let mut c = Ctx { amount: n, ..Default::default() };
    c.extra.insert("playerId".into(), pid.into()); c.extra.insert("bondId".into(), bond.into());
    b.emit("bondLayersChanged", &mut c);
    let mut r = Ctx { amount: n, ..Default::default() };
    r.extra.insert("playerId".into(), pid.into()); r.extra.insert("bondId".into(), bond.into()); r.extra.insert("total".into(), total.into());
    if n > 0.0 { let mut g = Ctx { amount: n, extra: r.extra.clone(), ..Default::default() }; b.emit("tempLayerGain", &mut g); }
    b.emit("tempLayerChange", &mut r);
    n
}

/// regulation.js tempBondLayers(battle, pid, bondId): compatibility reader of the ledger
#[allow(dead_code)]
pub fn temp_bond_layers(b: &Battle, pid: &str, bond: &str) -> f64 { temp_layers(b, pid, bond) }

/// economy.js addLayers(playerId, bondId, n, reason, { source }): in-battle layer gains (layerGain hook may change n);
/// a written gain announces `bondLayersChanged`
pub fn add_layers(b: &mut Battle, pid: &str, bond: &str, n: f64, reason: &str, source: Option<usize>) -> f64 {
    let added = add_layers_inner(b, pid, bond, n, reason, source);
    // crate::layercap: the battle's layer-gain log, when one is attached (one map lookup otherwise)
    #[cfg(feature = "legacy-tools")]
    if let Some(l) = b.ext.get("layercap:log").cloned() { crate::layercap::note_gain(b, &l, pid, bond, n, added, reason, source); }
    added
}
fn add_layers_inner(b: &mut Battle, pid: &str, bond: &str, n: f64, reason: &str, source: Option<usize>) -> f64 {
    if !b.flags.layer_gains_enabled || !(n > 0.0) || !n.is_finite() { return 0.0; }
    if no_stack(b, bond) { return 0.0; }
    let pi = match b.player_index(Some(pid)) { Some(i) => i, None => return 0.0 };
    let has_state = b.players[pi].bonds.get(bond).map(|x| x.is_object()).unwrap_or(false);
    let live = if has_state { crate::sim::fin(b.players[pi].bonds[bond].get("layers"), 0.0) } else { crate::sim::fin(b.per_player[pi].layer_gains.get(bond), 0.0) };
    let room = |before: f64, n: f64| -> f64 { if !(n > 0.0) { return 0.0; } let bf = if before.is_finite() && before > 0.0 { before } else { 0.0 }; crate::jsmath::max(0.0, crate::jsmath::min(n, crate::player::BOND_LAYER_CAP - bf)) };
    if !(room(live, f64::INFINITY) > 0.0) { return 0.0; }
    let mut n = n;
    if b.has_hook("layerGain") {
        let tile = source.and_then(|u| { let x = &b.units[u]; let here = x.alive && x.deployed && !x.hidden; if !here && !(x.death_at == b.time && !x.alive) { return None; }
            Some(if x.side == Side::Ally { serde_json::json!([x.tile_r, x.tile_c]) } else { serde_json::json!([crate::jsmath::round(x.y), crate::jsmath::round(x.x)]) }) });
        let mut c = Ctx { source, amount: n, reason: Some(reason.into()), ..Default::default() };
        c.extra.insert("playerId".into(), pid.into()); c.extra.insert("bondId".into(), bond.into()); c.extra.insert("tile".into(), tile.unwrap_or(Value::Null));
        b.emit("layerGain", &mut c);
        n = c.amount;
        #[cfg(feature = "legacy-tools")]
        if let Some(l) = b.ext.get("layercap:log").cloned() { crate::layercap::note_hook(&l, n); }
        if !(n > 0.0) || !n.is_finite() { return 0.0; }
    }
    let add = room(live, n);
    if !(add > 0.0) { return 0.0; }
    let lg = crate::sim::fin(b.per_player[pi].layer_gains.get(bond), 0.0) + add;
    b.per_player[pi].layer_gains.insert(bond.into(), lg.into());
    if has_state { let l = crate::sim::fin(b.players[pi].bonds[bond].get("layers"), 0.0) + add; b.players[pi].bonds[bond]["layers"] = l.into(); }
    let mut c = Ctx { amount: add, ..Default::default() };
    c.extra.insert("playerId".into(), pid.into()); c.extra.insert("bondId".into(), bond.into());
    b.emit("bondLayersChanged", &mut c);
    add
}
type Caps = std::cell::RefCell<std::collections::HashMap<String, f64>>;
/// support gainLayers(battle, { playerId, bonds, n, requireActive, source, reason, cap, capKey })
pub fn gain_layers(b: &mut Battle, pid: &str, bonds: &[String], n: f64, require_active: bool, source: Option<usize>, reason: &str, cap: f64, cap_key: Option<&str>) -> f64 {
    if !b.flags.layer_gains_enabled { return 0.0; }
    let k0 = if n.is_finite() { n.floor() } else { 0.0 };
    if !(k0 > 0.0) { return 0.0; }
    let caps: Option<Rc<Caps>> = if cap_key.is_some() && cap.is_finite() {
        Some(match b.ext.get("support:layerCaps") { Some(x) => x.clone().downcast::<Caps>().unwrap(), None => { let m: Rc<Caps> = Rc::new(Default::default()); b.ext.insert("support:layerCaps", m.clone()); m } })
    } else { None };
    let mut total = 0.0;
    for bd in bonds {
        if bd.is_empty() { continue; }
        if require_active && !bond_active(b, pid, bd) { continue; }
        let mut k = k0;
        let mut ck: Option<String> = None;
        #[cfg(feature = "legacy-tools")]
        let log = b.ext.get("layercap:log").cloned();
        if let Some(c) = &caps {
            let key = format!("{}|{}", cap_key.unwrap(), bd);
            let used = c.borrow().get(&key).copied().unwrap_or(0.0);
            k = crate::jsmath::min(k, crate::jsmath::max(0.0, cap.floor() - used));
            #[cfg(feature = "legacy-tools")]
            if let Some(l) = &log { if k < k0 { crate::layercap::note_capped(b, l, pid, bd, k0, k, cap, used, cap_key.unwrap(), source); } }
            if !(k > 0.0) { continue; }
            ck = Some(key);
        }
        #[cfg(feature = "legacy-tools")]
        if let Some(l) = &log { crate::layercap::set_key(l, cap_key, cap); }
        let added = add_layers(b, pid, bd, k, reason, source);
        #[cfg(feature = "legacy-tools")]
        if let Some(l) = &log { crate::layercap::set_key(l, None, f64::INFINITY); }
        if added > 0.0 { total += added; if let (Some(key), Some(c)) = (ck, &caps) { let v = c.borrow().get(&key).copied().unwrap_or(0.0) + k; c.borrow_mut().insert(key, v); } }
    }
    total
}
/// support topActiveBond(battle, pid): the active bond with the most layers (battle.data.bondIds order breaks ties); a
/// noStack bond is never the top one
pub fn top_active_bond(b: &Battle, pid: &str) -> Option<String> {
    let ids: Vec<String> = b.data.raw.get("game").and_then(|g| g.get("bonds")).and_then(|x| x.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default();
    let mut best = None; let mut bl = -1.0;
    for id in ids { if !bond_active(b, pid, &id) || no_stack(b, &id) { continue; } let l = bond_layers(b, pid, &id); if l > bl { bl = l; best = Some(id); } }
    best
}

type LayerFns = std::cell::RefCell<(Vec<(String, Vec<Rc<dyn Fn(&mut Battle)>>)>, Vec<String>, bool)>;
/// regulation.js onLayers(battle, pid, bondId, fn) (also core.js onLayers): run fn (deferred, once per key) after a
/// `bondLayersChanged` of that bond (a written permanent gain or any temporary-layer change)
pub fn on_layers(b: &mut Battle, pid: &str, bond: &str, f: Rc<dyn Fn(&mut Battle)>) {
    let st: Rc<LayerFns> = match b.ext.get("bonds:reg:layers") { Some(x) => x.clone().downcast::<LayerFns>().unwrap(), None => { let m: Rc<LayerFns> = Rc::new(Default::default()); b.ext.insert("bonds:reg:layers", m.clone()); m } };
    let k = format!("{}|{}", pid, bond);
    { let mut g = st.borrow_mut(); match g.0.iter_mut().find(|x| x.0 == k) { Some(x) => x.1.push(f), None => g.0.push((k, vec![f])) } }
    if st.borrow().2 { return; }
    st.borrow_mut().2 = true;
    let s2 = st.clone();
    b.on("bondLayersChanged", Rc::new(move |bt: &mut Battle, c: &mut Ctx| {
        let key = format!("{}|{}", c.extra.get("playerId").and_then(|x| x.as_str()).unwrap_or(""), c.extra.get("bondId").and_then(|x| x.as_str()).unwrap_or(""));
        let list = match s2.borrow().0.iter().find(|x| x.0 == key) { Some(x) => x.1.clone(), None => return };
        if s2.borrow().1.contains(&key) { return; }
        s2.borrow_mut().1.push(key.clone());
        let s3 = s2.clone();
        bt.after(0.0, Rc::new(move |b2: &mut Battle, _s| { s3.borrow_mut().1.retain(|x| x != &key); for f in &list { f(b2); } }), Owner::None, false);
    }), -100.0, Owner::None, false);
}
