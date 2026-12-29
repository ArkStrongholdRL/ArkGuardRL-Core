//! Full field waves for previews and combat (server/match/waves.js).
pub use super::class_of;
pub use super::bounty::{boss_field_spawns, bounty_spawns, host_action, route_by_motion, with_bounties, with_bounties_side};
pub use super::scale::boss_flag_scale;
pub(crate) use super::scale::enemy_scale;
use super::scale::{real_override, round_mods};
use crate::data::Data;
use crate::game::Game;
use crate::jsv::{self, jn};
use serde_json::{json, Map, Value};

/// shared/constants.js gateOf(start, leader)
fn gate_of(start: Option<&Value>, leader: Option<bool>) -> &'static str {
    let r = match start.and_then(|s| s.get(0)).and_then(|x| x.as_f64()) { Some(r) if r.is_finite() => r, _ => return "lower" };
    let lead = leader.unwrap_or(r <= 8.0);
    let target = r + if lead { 13.0 } else { 6.0 };
    if target >= 18.0 { "upper" } else { "lower" }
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
