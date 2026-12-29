//! server/match/waves.js — setupMatchWaves and the seeded type schedule.
use super::{enemy, factions, gen, is_fly_key, Pick, Setup, ACLOON};
use crate::data::Data;
use crate::jsv;
use crate::rng::{derive_seed, Rng};
use serde_json::Value;

/// weightedPick(rng, pairs)
pub fn weighted_pick<T: Clone>(rng: &mut Rng, pairs: &[(T, f64)]) -> Option<T> {
    let w = |x: f64| if x.is_nan() { 0.0 } else { x.max(0.0) };
    let mut total = 0.0;
    for (_, x) in pairs { total += w(*x); }
    if total <= 0.0 { return pairs.first().map(|p| p.0.clone()); }
    let mut r = rng.next() * total;
    for (id, x) in pairs { r -= w(*x); if r < 0.0 { return Some(id.clone()); } }
    pairs.last().map(|p| p.0.clone())
}

fn int_or(v: Option<&Value>, dflt: i64) -> i64 { jsv::pos_int_or(v, dflt) }

fn type_count(d: &Data, ty: &str) -> i64 {
    let row = factions(d).get("types").and_then(|t| t.get(ty));
    if d.is_solo() { let s = int_or(row.and_then(|r| r.get("countSingle")), 0); if s > 0 { return s; } }
    int_or(row.and_then(|r| r.get("count")), 3)
}
fn special_type_count(d: &Data) -> i64 {
    let g = gen(d);
    if d.is_solo() { let s = int_or(g.and_then(|g| g.get("specialEnemyNumSingle")), 0); if s > 0 { return s; } }
    jsv::int_of(g.and_then(|g| g.get("specialEnemyNum"))).unwrap_or(3)
}
pub(crate) fn first_half_max(d: &Data) -> i64 { int_or(gen(d).and_then(|g| g.get("firstHalfMaxRound")), (int_or(gen(d).and_then(|g| g.get("maxLevelCnt")), 15) as f64 / 2.0).floor() as i64) }

fn entry_list(d: &Data) -> Vec<&Value> {
    let mut e: Vec<&Value> = match factions(d).get("entries").and_then(|x| x.as_object()) {
        Some(o) => jsv::js_entries(o).into_iter().map(|(_, v)| v).filter(|x| x.get("key").and_then(|k| k.as_str()).is_some()).collect(),
        None => vec![],
    };
    e.sort_by(|a, b| { let (x, y) = (a["key"].as_str().unwrap(), b["key"].as_str().unwrap()); x.cmp(y) });
    e
}

pub fn pick_round_entry(d: &Data, rng: &mut Rng, ty: &str, round: i64) -> Option<Pick> {
    let half = round <= first_half_max(d);
    let cands: Vec<&Value> = entry_list(d).into_iter().filter(|e| {
        let key = e["key"].as_str().unwrap();
        e.get("type").and_then(|t| t.as_str()) == Some(ty) && jsv::truthy(e.get("firstHalf")) == half && key != ACLOON && enemy(d, key).is_some() && !d.inactive_enemies.iter().any(|k| k == key)
    }).collect();
    if cands.is_empty() && ty != "SPECIAL" { return pick_round_entry(d, rng, "SPECIAL", round); }
    if cands.is_empty() { return None; }
    let pairs: Vec<(usize, f64)> = cands.iter().enumerate().map(|(i, e)| (i, match e.get("weight") { None | Some(Value::Null) => 1.0, Some(w) => jsv::to_number(Some(w)) })).collect();
    let idx = weighted_pick(rng, &pairs).unwrap_or(0);
    let e = cands[idx];
    let mut pick_key = |list: Option<&Value>| -> Option<String> {
        let keys: Vec<String> = jsv::arr(list).map(|a| a.iter().filter_map(|x| if let Some(s) = x.as_str() { Some(s.to_string()) } else { x.get("key").and_then(|k| k.as_str()).map(|s| s.to_string()) }).filter(|k| enemy(d, k).is_some() && k != ACLOON).collect()).unwrap_or_default();
        if keys.is_empty() { None } else { let i = (rng.next() * keys.len() as f64).floor() as usize; Some(keys[i].clone()) }
    };
    let normal = pick_key(e.get("N"));
    let elite = pick_key(e.get("E"));
    let key = e["key"].as_str().unwrap().to_string();
    let fly = match e.get("fly").and_then(|x| x.as_bool()) { Some(b) => b, None => is_fly_key(d, &key) };
    Some(Pick { round, ty: e.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string(), key, normal, elite, fly, first_half: half })
}

pub fn make_type_schedule(d: &Data, rng: &mut Rng, factions_: &[String]) -> Vec<String> {
    let g = gen(d);
    let max = 256.min(0.max(int_or(g.and_then(|g| g.get("maxLevelCnt")), 15))) as usize;
    let fill = g.and_then(|g| g.get("fillType")).and_then(|x| x.as_str()).or_else(|| g.and_then(|g| g.get("alwaysIncludedType")).and_then(|x| x.as_str())).unwrap_or("SPECIAL").to_string();
    let mut slots: Vec<String> = Vec::new();
    for t in factions_ {
        let n = type_count(d, t);
        let mut i = 0;
        while i < n && slots.len() < max { slots.push(t.clone()); i += 1; }
    }
    while slots.len() < max { slots.push(fill.clone()); }
    rng.shuffle(&mut slots);
    slots
}

pub fn setup_match_waves(d: &Data, rng: &mut Rng) -> Setup {
    let stage_ids = jsv::strs(d.mode.get("stages"));
    let pairs: Vec<(String, f64)> = stage_ids.iter().filter_map(|id| d.rec("stages", id).map(|s| (id, s))).filter(|(_, s)| s.get("active").and_then(|a| a.as_bool()) != Some(false) && jsv::to_number(s.get("weight")) > 0.0).map(|(id, s)| (id.clone(), jsv::to_number(s.get("weight")))).collect();
    // SH_STAGE_W=<stage:mult,…> (2026-12-14, the hard maps more often in training; training only via ECON_TRAIN_ONLY): each listed map's
    // weight × mult (a stage id or its short form, e.g. m09:5). The draw takes the same one random number either way.
    let pairs: Vec<(String, f64)> = pairs.into_iter().map(|(id, w)| (id.clone(), w * stage_mult(&id))).collect();
    let mut stage_id = if pairs.is_empty() { None } else { weighted_pick(rng, &pairs) };
    if stage_id.is_none() {
        let mut any: Vec<String> = d.file("stages").and_then(|s| s.as_object()).map(|o| jsv::js_keys(o).into_iter().filter(|id| d.rec("stages", id).map(|s| jsv::truthy(s.get("active"))).unwrap_or(false)).map(|s| s.to_string()).collect()).unwrap_or_default();
        any.sort();
        stage_id = any.first().cloned();
    }
    let types = factions(d).get("types").and_then(|t| t.as_object()).cloned().unwrap_or_default();
    let n = special_type_count(d);
    let mut random: Vec<String> = jsv::js_entries(&types).into_iter().map(|(_, t)| t).filter(|t| jsv::truthy(t.get("involveRandom"))).filter_map(|t| t.get("type").and_then(|x| x.as_str()).map(|s| s.to_string())).collect();
    random.sort();
    // SH_ETYPE_W=<type:mult,…> (2026-12-14, the hard enemy types more often in training — drawn at the match start, the rounds'
    // enemies then by the rules; training only via ECON_TRAIN_ONLY): the match's special enemy types are drawn one by one by weight (1 × mult) without replacement
    // instead of a uniform shuffle; the type schedule and every round's enemies then follow the rules. Unset: the shuffle.
    let chosen: Vec<String> = if etype_w_set() {
        let mut left: Vec<(String, f64)> = random.iter().map(|t| (t.clone(), etype_mult(t))).collect();
        let mut out = vec![];
        while out.len() < (n.max(0) as usize).min(random.len()) {
            let t = weighted_pick(rng, &left).unwrap(); left.retain(|x| x.0 != t); out.push(t);
        }
        out
    } else {
        let mut shuffled = random.clone();
        rng.shuffle(&mut shuffled);
        shuffled[..(n.max(0) as usize).min(shuffled.len())].to_vec()
    };
    let mut facs = chosen.clone();
    let sort_id = |t: &str| types.get(t).and_then(|r| r.get("sortId")).and_then(|x| x.as_f64()).unwrap_or(9.0);
    facs.sort_by(|a, b| { let x = sort_id(a) - sort_id(b); x.partial_cmp(&0.0).unwrap() });
    let bw = d.boss_weights(false);
    let boss_id = if bw.is_empty() { None } else { weighted_pick(rng, &bw) };
    let hw = d.boss_weights(true);
    let hidden_boss_id = if !hw.is_empty() && d.hidden_round().is_some() { weighted_pick(rng, &hw) } else { None };
    let mut srng = Rng::new(derive_seed(rng.state(), "waves:schedule"));
    let type_slots = make_type_schedule(d, &mut srng, &chosen);
    let mut picks = vec![None];
    for r in 1..=type_slots.len() { picks.push(pick_round_entry(d, &mut srng, &type_slots[r - 1], r as i64)); }
    Setup { stage_id, factions: facs, boss_id, hidden_boss_id, type_slots, picks }
}

/// SH_STAGE_W: the weight multiplier of a stage (1 when unset or not listed); `m09` matches act3autochess_m09
fn stage_mult(id: &str) -> f64 {
    static C: std::sync::OnceLock<Vec<(String, f64)>> = std::sync::OnceLock::new();
    let v = C.get_or_init(|| std::env::var("SH_STAGE_W").ok().filter(|s| !s.trim().is_empty()).map(|s| s.split(',').map(|kv| {
        let (k, m) = kv.split_once(':').expect("SH_STAGE_W: stage:mult,…");
        (k.trim().to_string(), m.trim().parse::<f64>().expect("SH_STAGE_W: a number after the colon"))
    }).collect()).unwrap_or_default());
    v.iter().find(|(k, _)| id == k || id.ends_with(&format!("_{}", k))).map(|x| x.1).unwrap_or(1.0)
}

/// SH_ETYPE_W: the draw weight multiplier of a special enemy type (factions.types key, e.g. REBORN:3); 1 when not listed
fn etype_cfg() -> &'static Option<Vec<(String, f64)>> {
    static C: std::sync::OnceLock<Option<Vec<(String, f64)>>> = std::sync::OnceLock::new();
    C.get_or_init(|| std::env::var("SH_ETYPE_W").ok().filter(|s| !s.trim().is_empty()).map(|s| s.split(',').map(|kv| {
        let (k, m) = kv.split_once(':').expect("SH_ETYPE_W: type:mult,…");
        (k.trim().to_string(), m.trim().parse::<f64>().expect("SH_ETYPE_W: a number after the colon"))
    }).collect()))
}
fn etype_w_set() -> bool { etype_cfg().is_some() }
fn etype_mult(t: &str) -> f64 { etype_cfg().as_ref().and_then(|v| v.iter().find(|x| x.0 == t)).map(|x| x.1).unwrap_or(1.0) }
