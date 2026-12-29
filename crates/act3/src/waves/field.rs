//! Full field waves for previews and combat (server/match/waves.js).
pub use super::class_of;
use crate::data::Data;
use crate::game::Game;
use crate::jsv::{self, jn};
use crate::realfix::timing::{recorded_speed, training_speed};
use crate::sim::enemy_schedule::{blend_cfg, listed_effect, real_effect_list, BlendGuard};
use crate::sim::enemy_stats::{real_motion, set_motion};
use serde_json::{json, Map, Value};

/// shared/constants.js gateOf(start, leader)
fn gate_of(start: Option<&Value>, leader: Option<bool>) -> &'static str {
    let r = match start.and_then(|s| s.get(0)).and_then(|x| x.as_f64()) { Some(r) if r.is_finite() => r, _ => return "lower" };
    let lead = leader.unwrap_or(r <= 8.0);
    let target = r + if lead { 13.0 } else { 6.0 };
    if target >= 18.0 { "upper" } else { "lower" }
}

/// (hpMul, atkMul) of enemy `key` in round r under SH_ENEMY_BUFFS ("" = an enemy no effect excludes), None when unset
fn real_mul(d: &Data, r: i64, key: &str) -> Option<(f64, f64)> {
    let list = real_effect_list(r)?;
    let effs = d.raw.get("effects").expect("effects.json");
    Some(crate::sim::enemy_stats::product(effs, list, key))
}
/// SH_ENEMY_BUFFS: a spawn's own HP / ATK multipliers (its key's exclusions); the leader keeps its pool (no hpMul)
fn real_override(d: &Data, r: i64, key: &str, is_boss: bool, mods: &mut Map<String, Value>) {
    if let Some((hp, atk)) = real_mul(d, r, key) {
        if !is_boss { mods.insert("hpMul".into(), jn(hp)); }
        mods.insert("atkMul".into(), jn(atk));
        if let Some(mo) = real_motion(d.raw.get("effects").expect("effects.json"), &d.mode_id, r, key) { set_motion(mods, mo); }
    }
}

/// a leader field's flags.enemyScale (bossRules, the round's scale for mid-fight summons) under SH_ENEMY_BUFFS
pub fn boss_flag_scale(d: &Data, br: &Value, r: i64) -> Value {
    let mut base = br["enemyScale"][r.to_string()].clone();
    let table = base.get("speedMul").and_then(Value::as_f64).unwrap_or(1.0);
    let speed = training_speed(d, r, table);
    match real_mul(d, r, "") {
        Some((hp, atk)) => {
            let speed = recorded_speed(&d.mode_id, has_march(r), speed);
            let mut v = json!({ "hpMul": hp, "atkMul": atk, "speedMul": speed });
            if let Some(mo) = real_motion(d.raw.get("effects").unwrap(), &d.mode_id, r, "") { set_motion(v.as_object_mut().unwrap(), mo); }
            // SH_REAL_FIXES=summonexcl: `byKey` = the multipliers of every key some listed effect excludes (real_mul with that key),
            // so a mid-fight summon takes its own (bosses.rs summon_mods): the official buffs spare 刺胄之弹 / 余音 from 补给线 /
            // 攻坚装备XXXVII / LIX's HP as they spare them on the wave spawns (real_override). Off = the round's list with no exclusion.
            if crate::realfix::on(crate::realfix::SUMMONEXCL) {
                let mut by = Map::new();
                for k in real_excluded_keys(d, r) { if let Some((h, a)) = real_mul(d, r, &k) {
                    let mut o = json!({ "hpMul": h, "atkMul": a });
                    if let Some((s, x)) = real_motion(d.raw.get("effects").unwrap(), &d.mode_id, r, &k) { o["aspdAdd"] = jn(x); if let Some(s) = s { o["speedMul"] = jn(s); } }
                    by.insert(k, o);
                } }
                v.as_object_mut().unwrap().insert("byKey".into(), Value::Object(by));
            }
            v
        }
        None => {
            if speed != table && base.is_object() { base["speedMul"] = jn(speed); }
            base
        }
    }
}
/// the keys some effect of round r's SH_ENEMY_BUFFS list excludes (bbStr.enemy_exclude of its enemy_attribute_mul buffs), in
/// first-seen order
fn real_excluded_keys(d: &Data, r: i64) -> Vec<String> {
    let Some(list) = real_effect_list(r) else { return vec![] };
    let effs = d.raw.get("effects").expect("effects.json");
    let mut out: Vec<String> = vec![];
    for id in list {
        for b in listed_effect(id).or_else(|| effs.get(id.as_str())).and_then(|rec| rec.get("buffs")).and_then(|x| x.as_array()).into_iter().flatten() {
            let excl = b.get("bbStr").and_then(|s| s.get("enemy_exclude")).and_then(|s| s.as_str()).unwrap_or("");
            for k in excl.split('|').map(|x| x.trim()).filter(|x| !x.is_empty()) { if !out.iter().any(|o| o == k) { out.push(k.to_string()); } }
        }
    }
    out
}

fn has_march(r: i64) -> bool {
    real_effect_list(r).is_some_and(|ids| ids.iter().any(|id| id == "aceffect_enemy_1"))
}

/// gamedata baseEnemyScale(r): { hpMul, atkMul, speedMul, supplyHpMul?, aspdAdd? (≠ 0), roundEnemyExcludeEffect? } (0.4.1)
pub(crate) fn enemy_scale(d: &Data, r: i64) -> Map<String, Value> {
    let e = d.mode.get("enemyScale").and_then(|x| x.get(r.to_string())).filter(|x| x.is_object());
    let mut m = Map::new();
    let e = match e { Some(e) => e, None => { m.insert("hpMul".into(), json!(1)); m.insert("atkMul".into(), json!(1)); m.insert("speedMul".into(), json!(1)); return m; } };
    let n = |k: &str| jsv::num_or(e.get(k), 1.0);
    let speed = training_speed(d, r, n("speed"));
    // SH_ENEMY_BUFFS: per-enemy HP and ATK are applied in real_override.
    if let Some((hp, atk)) = real_mul(d, r, "") {
        m.insert("hpMul".into(), jn(hp)); m.insert("atkMul".into(), jn(atk));
        let speed = recorded_speed(&d.mode_id, has_march(r), speed);
        m.insert("speedMul".into(), jn(crate::jsmath::max(0.01, speed)));
        if let Some(mo) = real_motion(d.raw.get("effects").unwrap(), &d.mode_id, r, "") { set_motion(&mut m, mo); }
        return m;
    }
    // SH_ENEMY_BLEND: t of the way toward the other mode's multipliers on the normal rounds
    let t = BlendGuard::t();
    let other = if t > 0.0 && r < jsv::int_of(d.mode.get("bossRound")).unwrap_or(14) {
        blend_cfg().as_ref().and_then(|(mode, _, _)| d.raw.get("config").and_then(|c| c.get("modes")).and_then(|ms| ms.get(mode.as_str())))
            .and_then(|om| om.get("enemyScale")).and_then(|x| x.get(r.to_string())).filter(|x| x.is_object())
    } else { None };
    let mix = |k: &str, a: f64, def: f64| match other {
        Some(o) => a + t * (jsv::num_or(o.get(k), def) - a),
        None => a,
    };
    m.insert("hpMul".into(), jn(crate::jsmath::max(0.01, mix("hp", n("hp"), 1.0))));
    m.insert("atkMul".into(), jn(crate::jsmath::max(0.0, mix("atk", n("atk"), 1.0))));
    m.insert("speedMul".into(), jn(crate::jsmath::max(0.01, mix("speed", speed, 1.0))));
    let supply = n("supplyHp");
    if supply > 0.0 && supply != 1.0 { m.insert("supplyHpMul".into(), jn(supply)); }
    let aspd = mix("aspdAdd", jsv::num_or(e.get("aspdAdd"), 0.0), 0.0);
    if aspd != 0.0 { m.insert("aspdAdd".into(), jn(aspd)); }
    if let Some(x) = e.get("excludeEffect").filter(|x| x.is_string()) { m.insert("roundEnemyExcludeEffect".into(), x.clone()); }
    m
}
#[test]
fn solo_wave_and_leader_summons_share_training_speed() {
    let mut d = Data::load(&crate::data::version_dir(), "mode_single_20");
    d.config["version"]["id"] = json!("act3autochess@V3_1_1");
    let training = std::env::var("SH_SOLO_MOVE").as_deref() == Ok("training");
    for r in [14, 15] {
        d.mode["enemyScale"][r.to_string()]["speed"] = json!(1.0);
        let rules = json!({"enemyScale": { (r.to_string()): {"speedMul": 1.0} }});
        let wave = enemy_scale(&d, r)["speedMul"].as_f64().unwrap();
        let summon = boss_flag_scale(&d, &rules, r)["speedMul"].as_f64().unwrap();
        assert_eq!(wave, summon);
        if training { assert_eq!(wave, 1.3); }
    }
}

/// waves.js roundMods(scale, isBoss): the leader keeps everything but hpMul / supplyHpMul; the others get hpMul first and
/// supplyHpMul last (0.4.1)
fn round_mods(scale: &Map<String, Value>, is_boss: bool) -> Map<String, Value> {
    let mut m = Map::new();
    if !is_boss { if let Some(h) = scale.get("hpMul") { m.insert("hpMul".into(), h.clone()); } }
    for (k, v) in scale { if k != "hpMul" && k != "supplyHpMul" { m.insert(k.clone(), v.clone()); } }
    if !is_boss { if let Some(sh) = scale.get("supplyHpMul").filter(|x| !x.is_null()) { m.insert("supplyHpMul".into(), sh.clone()); } }
    m
}
/// previewInfo(gd, key, route, boss, leader)
pub fn preview_info(d: &Data, key: &str, route: Option<&Value>, boss: bool, leader: Option<bool>) -> Value {
    let start = route.and_then(|r| r.get("start")).and_then(|s| s.as_array()).map(|a| Value::Array(a.iter().take(2).cloned().collect()));
    let elite = super::enemy_rank(d, key).is_some_and(|r| !r.is_empty() && r != "NORMAL");
    json!({ "gate": gate_of(start.as_ref(), leader), "start": start.clone().unwrap_or(Value::Null), "fly": crate::waves::is_fly_key(d, key), "elite": elite, "boss": boss })
}

/// one action of a template (waves.js templateSpawns `actions`)
#[derive(Clone, Debug)]
pub struct Action { pub index: usize, pub count: i64, pub valid: bool, pub server: bool }
/// the Match's wave object (the parts the battle options read)
#[derive(Clone, Debug)]
pub struct WaveJs { pub template_id: Option<String>, pub spawns: Vec<Value>, pub routes: Value, pub time_limit: f64, pub overrides: Value, pub actions: Vec<Action>, pub leader: bool }

/// Add field-only data to the same spawns used for economy counts.
fn field_spawns(d: &Data, tpl: &Value, round: i64, pick: Option<&crate::waves::Pick>) -> (Vec<Value>, Vec<Action>) {
    let scale = enemy_scale(d, round);
    let routes = tpl.get("routes").and_then(Value::as_array);
    let leader = matches!(tpl.get("kind").and_then(Value::as_str), Some("boss" | "hidden"));
    let mut spawns = vec![];
    let mut actions = vec![];
    super::template_spawns(d, tpl, pick, |i, row, spawn| {
        let Some(s) = spawn else {
            actions.push(Action { index: i, count: 0, valid: false, server: false });
            return;
        };
        let is_boss = s.tag.as_deref() == Some("boss");
        let mut mods = round_mods(&scale, is_boss);
        real_override(d, round, &s.enemy_key, is_boss, &mut mods);
        // The field keeps any truthy JSON slot, while compact waves store strings.
        let slot = match row.get("slot") {
            Some(x) if !x.is_string() && jsv::truthy(Some(x)) => x.clone(),
            _ => Value::String(s.slot),
        };
        mods.insert("slot".into(), slot);
        let route = routes.and_then(|r| r.get(usize::try_from(s.route_index).ok()?));
        let preview = preview_info(d, &s.enemy_key, route, is_boss, Some(leader));
        let mut spec = Map::new();
        spec.insert("time".into(), jn(s.time));
        spec.insert("enemyKey".into(), Value::String(s.enemy_key));
        spec.insert("routeIndex".into(), json!(s.route_index));
        spec.insert("count".into(), json!(s.count));
        spec.insert("interval".into(), jn(s.interval));
        spec.insert("mods".into(), Value::Object(mods));
        spec.insert("actionIndex".into(), json!(i));
        spec.insert("preview".into(), preview);
        if let Some(tag) = s.tag { spec.insert("tag".into(), Value::String(tag)); }
        if !s.count_in_total { spec.insert("countInTotal".into(), json!(false)); }
        spawns.push(Value::Object(spec));
        actions.push(Action { index: i, count: s.count, valid: true, server: !is_boss && !jsv::truthy(row.get("group")) });
    });
    (spawns, actions)
}

#[test]
fn compact_and_field_spawns_keep_template_indices_across_a_flight_mismatch() {
    let mut d = Data::load(&crate::data::version_dir(), "mode_single_20");
    let slots = &d.file("factions").unwrap()["templateSlots"];
    let replacement = slots["E"].as_str().unwrap().to_owned();
    let mut setup = super::setup_match_waves(&d, &mut crate::rng::Rng::new(42));
    setup.picks[1].as_mut().unwrap().normal = Some(replacement.clone());
    let tpl = json!({"spawns": [
        {"key": slots["NF"]},
        {"action": "WAIT"},
        {"enemyKey": slots["N"], "count": 6, "interval": 2, "time": 3, "slot": "N"},
        {"key": slots["N"], "tag": "part", "group": 1},
    ]});
    d.raw.get_mut("waves").unwrap()["fixture"] = tpl;
    d.mode["rounds"]["1"]["template"] = json!("fixture");
    let compact = super::build_normal_wave(&d, &setup, 1);
    let field = normal_wave(&d, &setup, 1);
    assert_eq!(compact.spawns.len(), 2);
    assert_eq!(field.spawns.len(), compact.spawns.len());
    assert_eq!(compact.spawns[0].enemy_key, replacement);
    assert_eq!(compact.spawns[0].count as f64 * compact.spawns[0].interval, 12.0);
    let actions: Vec<_> = field.actions.iter().map(|a| (a.index, a.count, a.valid, a.server)).collect();
    assert_eq!(actions, [(0, 0, false, false), (2, compact.spawns[0].count, true, true), (3, 1, true, false)]);
    for (s, spec) in compact.spawns.iter().zip(&field.spawns) {
        assert_eq!(spec["enemyKey"], s.enemy_key);
        assert_eq!(spec["time"], jn(s.time));
        assert_eq!(spec["routeIndex"], s.route_index);
        assert_eq!(spec["count"], s.count);
        assert_eq!(spec["interval"], jn(s.interval));
        assert_eq!(spec["actionIndex"], s.action_index);
        assert_eq!(spec["mods"]["slot"], s.slot);
        assert_eq!(spec["tag"].as_str(), s.tag.as_deref());
        assert_eq!(spec["countInTotal"].as_bool().unwrap_or(true), s.count_in_total);
    }
}

/// buildNormalWave(gd, rng, setup, round) with the setup's pick of the round
pub fn normal_wave(d: &Data, setup: &crate::waves::Setup, round: i64) -> WaveJs {
    build_wave(d, setup, round, crate::waves::normal_template(d, round), d.combat_time_limit(round))
}

/// buildBossWave(gd, rng, setup, round, { bossId, solo: true })
pub fn boss_wave(d: &Data, setup: &crate::waves::Setup, round: i64, boss_id: &str) -> WaveJs { boss_wave_solo(d, setup, round, boss_id, true) }
/// buildBossWave(gd, rng, setup, round, { bossId, solo }): a pair field (联合模拟, solo false) takes the full template, a single
/// seat its `_s` variant
pub fn boss_wave_solo(d: &Data, setup: &crate::waves::Setup, round: i64, boss_id: &str, solo: bool) -> WaveJs {
    build_wave(d, setup, round, crate::waves::boss_template(d, round, boss_id, solo), f64::INFINITY)
}

/// Expand the template selected at round start, including the paired field in co-op.
pub(crate) fn selected_boss_wave(g: &Game) -> WaveJs {
    let wave = g.boss_wave.as_ref().expect("leader round requires a wave");
    build_wave(g.d, &g.setup, g.round, wave.template_id.clone(), f64::INFINITY)
}

fn build_wave(d: &Data, setup: &crate::waves::Setup, round: i64, template_id: Option<String>, time_limit: f64) -> WaveJs {
    let Some(tpl) = template_id.as_ref().and_then(|t| d.rec("waves", t)) else {
        return WaveJs { template_id, spawns: vec![], routes: json!([]), time_limit, overrides: json!({}), actions: vec![], leader: false };
    };
    let pick = setup.picks.get(round as usize).and_then(Option::as_ref);
    let (spawns, actions) = field_spawns(d, tpl, round, pick);
    let overrides = dev_overrides(template_id.as_deref(), tpl.get("overrides").filter(|x| x.is_object()).cloned().unwrap_or(json!({})));
    WaveJs { template_id, spawns, routes: tpl.get("routes").filter(|x| x.is_array()).cloned().unwrap_or(json!([])), time_limit,
        overrides, actions, leader: matches!(tpl.get("kind").and_then(|x| x.as_str()), Some("boss") | Some("hidden")) }
}

/// 矩兽 initially requires two block slots (upstream ce624082), even with older imports.
fn dev_overrides(template_id: Option<&str>, mut ov: Value) -> Value {
    if matches!(template_id, Some("act3autochess_h07_11") | Some("act3autochess_h07_11_s")) {
        if let Some(e) = ov.get_mut("enemy_2124_dyjsfg").and_then(|e| e.as_object_mut()) {
            let st = e.entry("stats").or_insert_with(|| json!({}));
            if let Some(st) = st.as_object_mut() { st.insert("blockCnt".into(), json!(2)); }
        }
    }
    ov
}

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
