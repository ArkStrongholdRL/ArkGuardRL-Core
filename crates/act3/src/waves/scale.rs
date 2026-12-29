//! Enemy multipliers for the initial spawns, inserted bounties and leader summons.
use crate::data::Data;
use crate::jsv::{self, jn};
use crate::realfix::timing::{recorded_speed, training_speed};
use crate::sim::enemy_schedule::{blend_cfg, listed_effect, real_effect_list, BlendGuard};
use crate::sim::enemy_stats::{real_motion, set_motion};
use serde_json::{json, Map, Value};

/// (hpMul, atkMul) of enemy `key` in round r under SH_ENEMY_BUFFS ("" = an enemy no effect excludes), None when unset
fn real_mul(d: &Data, r: i64, key: &str) -> Option<(f64, f64)> {
    let list = real_effect_list(r)?;
    let effs = d.raw.get("effects").expect("effects.json");
    Some(crate::sim::enemy_stats::product(effs, list, key))
}
/// SH_ENEMY_BUFFS: a spawn's own HP / ATK multipliers (its key's exclusions); the leader keeps its pool (no hpMul)
pub(super) fn real_override(d: &Data, r: i64, key: &str, is_boss: bool, mods: &mut Map<String, Value>) {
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
pub(super) fn round_mods(scale: &Map<String, Value>, is_boss: bool) -> Map<String, Value> {
    let mut m = Map::new();
    if !is_boss { if let Some(h) = scale.get("hpMul") { m.insert("hpMul".into(), h.clone()); } }
    for (k, v) in scale { if k != "hpMul" && k != "supplyHpMul" { m.insert(k.clone(), v.clone()); } }
    if !is_boss { if let Some(sh) = scale.get("supplyHpMul").filter(|x| !x.is_null()) { m.insert("supplyHpMul".into(), sh.clone()); } }
    m
}
