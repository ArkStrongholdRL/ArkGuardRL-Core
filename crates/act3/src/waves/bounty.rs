//! waves.js bountyPlan — retain template action indices while retiming spawns.
use super::class_of;
use super::field::{preview_info, WaveJs};
use super::scale::{enemy_scale, real_override, round_mods};
use crate::data::Data;
use crate::jsv::{self, jn};
use serde_json::{json, Map, Value};

/// routeByMotion(routes, fly, side)
pub fn route_by_motion(routes: &[Value], fly: bool, side: Option<&str>) -> i64 {
    let ok = |r: &Value| { let m = r.get("motion").and_then(|x| x.as_str()); if fly { m == Some("FLY") } else { m != Some("FLY") && m != Some("E_NUM") } };
    if let Some(sd) = side.filter(|s| *s == "L" || *s == "R") {
        if let Some(j) = routes.iter().position(|r| ok(r) && r.get("end").and_then(|e| e.get(1)).and_then(|x| x.as_f64()).map(|c| if sd == "R" { c > 10.0 } else { c < 10.0 }).unwrap_or(false)) { return j as i64; }
    }
    routes.iter().position(|r| ok(r)).map(|i| i as i64).unwrap_or(0)
}
/// hostAction(gd, wave, { fly }): (template action index, the template spawn)
pub fn host_action(d: &Data, wave: &WaveJs, fly: bool) -> Option<(usize, Value)> {
    let tpl = wave.template_id.as_ref().and_then(|t| d.rec("waves", t))?;
    let list = tpl.get("spawns").and_then(|x| x.as_array())?;
    let ts = d.file("factions").and_then(|f| f.get("templateSlots"));
    let want = ts.and_then(|t| t.get(if fly { "NF" } else { "N" })).and_then(|x| x.as_str());
    let mut first: Option<usize> = None;
    for (i, s) in list.iter().enumerate() {
        if !s.is_object() { continue; }
        if let Some(a) = s.get("action") { if jsv::truthy(Some(a)) && a.as_str().map(|x| x.to_uppercase()).unwrap_or_default() != "SPAWN" { continue; } }
        if first.is_none() { first = Some(i); }
        if want.is_some() && s.get("key").filter(|v| !v.is_null()).or_else(|| s.get("enemyKey")).and_then(|x| x.as_str()) == want { return Some((i, s.clone())); }
    }
    first.map(|i| (i, list[i].clone()))
}

/// withBounties(gd, round, wave, bounties, playerId): the wave's specs (host actions re-timed around the bounty units) + bounty specs
pub fn with_bounties(d: &Data, round: i64, wave: &WaveJs, bounties: &[crate::game::Bounty], pid: &str) -> Vec<Value> { with_bounties_side(d, round, wave, bounties, pid, None) }
/// withBounties(gd, round, wave, bounties, playerId, { side })
pub fn with_bounties_side(d: &Data, round: i64, wave: &WaveJs, bounties: &[crate::game::Bounty], pid: &str, side: Option<&str>) -> Vec<Value> {
    let (specs, retime) = bounty_plan(d, round, wave, bounties, pid, side);
    let mut out = vec![];
    for s in &wave.spawns {
        let rt = if s.get("tag").and_then(|x| x.as_str()) != Some("bounty") { s.get("actionIndex").and_then(|x| x.as_u64()).and_then(|ai| retime.iter().find(|r| r.0 == ai as usize)) } else { None };
        let rt = match rt { Some(r) => r, None => { out.push(s.clone()); continue; } };
        for &(start, len) in &rt.3 {
            let mut x = s.as_object().unwrap().clone();
            x.insert("time".into(), jn(rt.1 + start as f64 * rt.2)); x.insert("count".into(), json!(len)); x.insert("interval".into(), jn(if len > 1 { rt.2 } else { 0.0 }));
            out.push(Value::Object(x));
        }
    }
    out.extend(specs);
    out
}
/// bossFieldSpawns(gd, round, wave, [the solo seat]): the one-seat leader field's spawn list (the boss rehearsal and the field).
/// Insert bounties into the left escort action and retime its spawns (upstream 9b60d899).
pub fn boss_field_spawns(d: &Data, round: i64, wave: &WaveJs, bounties: &[crate::game::Bounty], pid: &str) -> Vec<Value> {
    with_bounties_side(d, round, wave, bounties, pid, Some("L"))
}
/// bountySpawns(gd, round, wave, bounties, playerId, { side }): the bounty specs alone
pub fn bounty_spawns(d: &Data, round: i64, wave: &WaveJs, bounties: &[crate::game::Bounty], pid: &str, side: Option<&str>) -> Vec<Value> { bounty_plan(d, round, wave, bounties, pid, side).0 }
type Retime = Vec<(usize, f64, f64, Vec<(usize, usize)>)>;
/// bountyPlan(gd, round, wave, bounties, playerId, side): (specs, retime)
fn bounty_plan(d: &Data, round: i64, wave: &WaveJs, bounties: &[crate::game::Bounty], pid: &str, side: Option<&str>) -> (Vec<Value>, Retime) {
    let scale = enemy_scale(d, round);
    let routes = wave.routes.as_array().cloned().unwrap_or_default();
    // groups: host action index → (host, items)
    let mut groups: Vec<(i64, Option<(usize, Value)>, Vec<(&crate::game::Bounty, Value, bool, i64)>)> = vec![];
    for b in bounties {
        let c = if b.card.is_object() { b.card.clone() } else { json!({}) };
        let ek = match c.get("enemyKey").and_then(|x| x.as_str()) { Some(k) if crate::waves::enemy(d, k).is_some() => k.to_string(), _ => continue };
        let fly = crate::waves::is_fly_key(d, &ek);
        let host = host_action(d, wave, fly);
        let key = host.as_ref().map(|h| h.0 as i64).unwrap_or(-1);
        let n = 1.max(20.min(jsv::int_of(c.get("count")).unwrap_or(1)));
        match groups.iter_mut().find(|g| g.0 == key) { Some(g) => g.2.push((b, c, fly, n)), None => groups.push((key, host, vec![(b, c, fly, n)])) }
    }
    let mut specs = vec![];
    let mut retime: Retime = vec![];
    for (_, host, items) in &groups {
        let hs = host.as_ref().map(|h| &h.1);
        let time = hs.map(|s| { let x = jsv::to_number(s.get("time")); if x.is_nan() { 0.0 } else { crate::jsmath::max(0.0, x) } }).unwrap_or(4.0);
        let window = hs.map(|s| { let c = 1.max(jsv::int_of(s.get("count")).unwrap_or(1)) as f64; let iv = jsv::to_number(s.get("interval")); c * if iv.is_nan() { 0.0 } else { crate::jsmath::max(0.0, iv) } }).unwrap_or(0.0);
        let act = host.as_ref().and_then(|h| wave.actions.iter().find(|a| a.index == h.0));
        let own = match act { Some(a) if a.valid && a.server => crate::jsmath::min(50.0, a.count as f64) as usize, _ => 0 };
        // the list: 0 = own unit, k ≥ 1 = bounty item k − 1
        let mut sp: Vec<usize> = vec![];
        for (k, it) in items.iter().enumerate() { for _ in 0..it.3 { sp.push(k + 1); } }
        let list: Vec<usize> = if own > 0 {
            let mut l = vec![0usize; own];
            for (i, &x) in sp.iter().enumerate() { let at = ((i + 1) * l.len()) / (sp.len() + 1); l.insert(at, x); }
            l
        } else { sp.clone() };
        let step = if window > 0.0 { crate::jsmath::max(window / list.len() as f64, 0.05 * window) } else { 0.0 };
        // runsOf
        let mut runs: Vec<(usize, usize, usize)> = vec![]; // (v, start, len)
        for (j, &v) in list.iter().enumerate() { match runs.last_mut() { Some(r) if r.0 == v => r.2 += 1, _ => runs.push((v, j, 1)) } }
        if let (Some(h), true) = (host, own > 0) { retime.push((h.0, time, step, runs.iter().filter(|r| r.0 == 0).map(|r| (r.1, r.2)).collect())); }
        for &(v, start, len) in &runs {
            if v == 0 { continue; }
            let (b, c, fly, _) = &items[v - 1];
            let ek = c["enemyKey"].as_str().unwrap();
            let mut route_index = hs.and_then(|s| jsv::int_of(s.get("routeIndex"))).unwrap_or_else(|| route_by_motion(&routes, *fly, side));
            let r = routes.get(route_index.max(0) as usize);
            let motion_ok = r.map(|r| { let m = r.get("motion").and_then(|x| x.as_str()); if *fly { m == Some("FLY") } else { m != Some("FLY") && m != Some("E_NUM") } }).unwrap_or(false);
            let side_ok = !matches!(side, Some("L") | Some("R")) || r.and_then(|r| r.get("end")).and_then(|e| e.get(1)).and_then(|x| x.as_f64()).map(|c| if side == Some("R") { c > 10.0 } else { c < 10.0 }).unwrap_or(false);
            if !motion_ok || !side_ok { route_index = route_by_motion(&routes, *fly, side); }
            let mut mods = round_mods(&scale, false);
            real_override(d, round, ek, false, &mut mods);
            mods.insert("slot".into(), json!(class_of(d, ek))); mods.insert("bountyId".into(), json!(b.id));
            let mut spec = Map::new();
            spec.insert("time".into(), jn(time + start as f64 * step)); spec.insert("enemyKey".into(), json!(ek)); spec.insert("routeIndex".into(), json!(route_index));
            spec.insert("count".into(), json!(len)); spec.insert("interval".into(), jn(if len > 1 { step } else { 0.0 }));
            spec.insert("mods".into(), Value::Object(mods)); spec.insert("tag".into(), json!("bounty")); spec.insert("ownerPlayerId".into(), json!(pid));
            spec.insert("preview".into(), preview_info(d, ek, routes.get(route_index.max(0) as usize), false, Some(wave.leader)));
            if let Some(h) = host { spec.insert("actionIndex".into(), json!(h.0)); }
            let coin = jsv::to_number(c.get("coin"));
            if c.get("payout").and_then(|x| x.as_str()) != Some("perfect") && coin > 0.0 { spec.insert("bounty".into(), json!({ "coins": coin.trunc() as i64, "ownerPlayerId": pid })); }
            specs.push(Value::Object(spec));
        }
    }
    (specs, retime)
}

#[test]
fn one_bounty_splits_the_host_without_stretching_its_spawn_window() {
    let d = Data::load(&crate::data::version_dir(), "mode_single_20");
    let wave = WaveJs {
        template_id: Some("act3autochess_02".into()),
        actions: vec![super::field::Action { index: 0, count: 3, valid: true, server: true }],
        spawns: vec![json!({"actionIndex": 0, "time": 3, "interval": 5, "count": 3})],
        routes: json!([]), time_limit: 60.0, overrides: json!({}), leader: false,
    };
    let bonus = crate::game::Bounty {
        id: "bonus".into(), card: json!({"enemyKey": "enemy_1007_slime", "coin": 2}),
        rounds_left: 1, chooser: None, econ_pick: None,
    };
    let spawns = with_bounties(&d, 2, &wave, &[bonus], "seat");
    // The host has three spawns in 15 seconds. Insert the bounty after the first.
    assert_eq!(spawns.len(), 3);
    assert_eq!(spawns[0]["count"], 1);
    assert_eq!(spawns[1]["count"], 2);
    assert_eq!(spawns[1]["time"], 10.5);
    assert_eq!(spawns[1]["interval"], 3.75);
    assert_eq!(spawns[2]["time"], 6.75);
    assert_eq!(spawns[2]["bounty"]["ownerPlayerId"], "seat");
}
