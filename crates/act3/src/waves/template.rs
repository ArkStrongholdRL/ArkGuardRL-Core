//! Shared template expansion for economy counts and full field actions.
use super::{class_of, enemy, gen, is_fly_key, Pick, Spawn, ACLOON};
use crate::data::Data;
use crate::jsv;
use serde_json::Value;

/// C# Math.Round(double): half to even
pub fn round_half_even(x: f64) -> f64 {
    let f = x.floor();
    let d = x - f;
    if d == 0.5 { return if f % 2.0 == 0.0 { f } else { f + 1.0 }; }
    (x + 0.5).floor()
}

fn fround(x: f64) -> f64 { x as f32 as f64 }
fn attr_power(d: &Data, key: &str) -> f64 {
    let e = match enemy(d, key) { Some(e) => e, None => return 0.0 };
    if let Some(p) = e.get("attrPower").and_then(|x| x.as_f64()) { if p.is_finite() { return p; } }
    let s = e.get("stats");
    let bf = gen(d).and_then(|g| g.get("beFactors"));
    let n = |k: &str| jsv::num_or(s.and_then(|s| s.get(k)), 0.0);
    let b = |k: &str, dd: f64| bf.and_then(|x| x.get(k)).and_then(|x| x.as_f64()).unwrap_or(dd);
    let mut p = fround(fround(fround(n("atk") * b("atk", 5.0)) + fround(n("maxHp") * b("hp", 1.0))) + fround(n("def") * b("def", 3.0)));
    p = fround(p + fround(b("res", 3.0) * n("res")));
    p
}
fn be_factor(d: &Data, key: &str) -> f64 { match enemy(d, key).and_then(|e| e.get("beFactor")).and_then(|x| x.as_f64()) { Some(v) if v.is_finite() && v > 0.0 => v, _ => 1.0 } }

pub fn replaced_count(d: &Data, tpl_key: &str, n: i64, new_key: &str) -> i64 {
    let g = gen(d);
    let mx_units = 50;
    let min = 1.max(mx_units.min(jsv::int_of(g.and_then(|g| g.get("minReplacedEnemyCount"))).unwrap_or(1)));
    let max = 1.max(mx_units.min(jsv::int_of(g.and_then(|g| g.get("maxReplacedEnemyCount"))).unwrap_or(5)));
    let origin = fround(fround(n as f64 * attr_power(d, tpl_key)) / be_factor(d, tpl_key));
    let unit = fround(attr_power(d, new_key) / be_factor(d, new_key));
    if !(unit > 0.0) { return min; }
    let ratio = fround(origin / unit);
    let r = round_half_even(ratio);
    (min as f64).max((max as f64).min(r)) as i64
}

/// waves.js templateSpawns. A flight mismatch keeps the action index for bounties
/// but emits no enemy. Other skipped rows have no action at all.
pub(super) fn template_spawns(d: &Data, tpl: &Value, pick: Option<&Pick>, mut emit: impl FnMut(usize, &Value, Option<Spawn>)) {
    let Some(list) = tpl.get("spawns").and_then(Value::as_array) else { return };
    let placeholders = d.file("factions").and_then(|f| f.get("generation")).and_then(|g| g.get("placeholders"));
    for (i, s) in list.iter().enumerate() {
        if let Some(a) = s.get("action") {
            if jsv::truthy(Some(a)) && a.as_str().map(str::to_uppercase).as_deref() != Some("SPAWN") { continue; }
        }
        let Some(original) = s.get("key").filter(|k| !k.is_null()).or_else(|| s.get("enemyKey")).and_then(Value::as_str) else { continue };
        if original == ACLOON { continue; }
        let tag = s.get("tag").and_then(Value::as_str);
        let mut key = original;
        let mut count = jsv::int_of(s.get("count")).unwrap_or(1).clamp(1, 50);
        let mut step = jsv::to_number(s.get("interval")).max(0.0);
        let placeholder = match tag {
            Some("boss" | "part") => None,
            _ => placeholders.and_then(|ps| ps.get(original)).filter(|x| x.is_object()),
        };
        if let (Some(p), Some(pk)) = (placeholder, pick) {
            let replacement = match p.get("cls").and_then(Value::as_str) {
                Some("special") => Some(pk.key.as_str()),
                Some("elite") => pk.elite.as_deref(),
                _ => pk.normal.as_deref(),
            };
            if let Some(next) = replacement.filter(|k| enemy(d, k).is_some()) {
                if is_fly_key(d, next) != jsv::truthy(p.get("fly")) {
                    emit(i, s, None);
                    continue;
                }
                let window = count as f64 * step;
                count = replaced_count(d, original, count, next);
                step = crate::jsmath::max(window / count as f64, 0.05 * window);
                key = next;
            }
        }
        if enemy(d, key).is_none() { continue; }
        let slot = match s.get("slot").and_then(Value::as_str) {
            Some(x) if !x.is_empty() => x.to_owned(),
            _ => class_of(d, key),
        };
        emit(i, s, Some(Spawn {
            time: jsv::to_number(s.get("time")).max(0.0),
            enemy_key: key.to_owned(),
            route_index: jsv::int_of(s.get("routeIndex")).unwrap_or(0),
            count, interval: if count > 1 { step } else { 0.0 }, action_index: i,
            tag: tag.map(str::to_owned), count_in_total: tag != Some("part") && !jsv::truthy(s.get("unharmful")), slot,
        }));
    }
}

pub(crate) fn normal_template(d: &Data, round: i64) -> Option<String> {
    d.round_cfg(round)?.get("template")?.as_str().map(str::to_owned)
}

/// Match the first string in JS key order if the requested leader is absent.
pub(crate) fn boss_template(d: &Data, round: i64, boss_id: &str, solo: bool) -> Option<String> {
    let map = d.round_cfg(round)?.get("bossTemplates")?.as_object()?;
    let id = map.get(boss_id).and_then(Value::as_str)
        .or_else(|| jsv::js_entries(map).into_iter().find_map(|(_, v)| v.as_str()))?;
    let variant = match (solo, id.strip_suffix("_s")) {
        (true, None) => format!("{id}_s"),
        (false, Some(base)) => base.to_owned(),
        _ => return Some(id.to_owned()),
    };
    Some(if d.rec("waves", &variant).is_some() { variant } else { id.to_owned() })
}
