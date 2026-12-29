//! Public placement inputs and position features used by training and live play.
use super::plan::summon_no_sim;
use crate::data::{BId, CId};
use crate::game::{key_str, Dir, Game, Key, Kind, Piece, Plan};
use crate::jsv::{self, jn, Nan0};
use crate::waves::field::WaveJs;
use serde_json::{json, Map, Value};

/// the seat's summons for a layout: one entry per summon on the board ({uid, id, own: its summoner's uid | null, n: 1, at, d}) and
/// per stack in the 整备区 / the overflow queue ({uid, id, own, n: copies, at: null, loc: "hand" | "temp"}); "sim": false marks a
/// kind the battle engine cannot field (SUMMON_NO_SIM)
pub fn summon_info(g: &Game) -> Value {
    let d = g.d;
    let mut out: Vec<Value> = vec![];
    let mark = |mut v: Value, tid: u16| { if summon_no_sim(d, tid) { v["sim"] = json!(false); } v };
    for (k, p) in &g.board.v {
        if p.kind == Kind::Token { out.push(mark(json!({ "uid": p.uid, "id": d.token_ids[p.id as usize], "own": p.owner_uid, "n": 1, "at": key_str(*k), "d": p.dir.unwrap_or(Dir::Right).as_str() }), p.id)); }
    }
    for (loc, row) in [("hand", &g.hand[..]), ("temp", &g.temp[..])] {
        for p in row.iter().flatten() {
            if p.kind == Kind::Token { out.push(mark(json!({ "uid": p.uid, "id": d.token_ids[p.id as usize], "own": p.owner_uid, "n": p.count.unwrap_or(1).max(1), "at": null, "loc": loc }), p.id)); }
        }
    }
    Value::Array(out)
}

/// teacher2 stateOf diyRec: a 自选 piece (ECON_DIY) carries `rec` — the operator's bonds / position / range of the seat's
/// data view (the data file's slot record has none); train/features.py reads them over the slot's
fn with_diy_rec(d: &crate::data::Data, c: CId, mut v: Value) -> Value {
    let r = &d.ch(c).raw;
    if r.get("diyFor").map(|x| x.is_string()).unwrap_or(false) {
        v.as_object_mut().unwrap().insert("rec".into(), json!({ "bonds": r.get("bonds").filter(|x| x.is_array()).cloned().unwrap_or(json!([])),
            "stats": r.get("stats"), "skill": r.get("skill"), "attackKind": r.get("attackKind"), "dmgType": r.get("dmgType"),
            "subProfessionId": r.get("subProfessionId"), "position": r.get("position").cloned().unwrap_or(Value::Null), "canHitFly": jsv::truthy(r.get("canHitFly")), "rangeGrid": r.get("rangeGrid").cloned().unwrap_or(Value::Null) }));
    }
    v
}

/// Public preparation schedule only. Per row: enemy, route, start, count, interval, kind.
/// No combat RNG, action scores, future states or simulator calls.
pub fn formation_groups(wave: &WaveJs) -> Value {
    Value::Array(wave.spawns.iter().map(|sp| {
        json!([sp["enemyKey"], sp["routeIndex"], sp["time"], sp["count"], sp["interval"], sp["tag"]])
    }).collect())
}

/// stateOf(m, ps, boss)
pub fn state_of(g: &mut Game, wave: &WaveJs, boss: bool) -> Value {
    let d = g.d;
    let mut pieces = vec![];
    for (k, p) in &g.board.v {
        if p.kind == Kind::Chess { pieces.push(with_diy_rec(d, p.id, json!({ "uid": p.uid, "id": d.ch(p.id).id, "e": if d.ch(p.id).is_golden { 1 } else { 0 }, "t": d.chess_tier(p.id), "it": p.items.iter().map(|i| json!(d.it(i.id).id)).collect::<Vec<_>>(), "at": key_str(*k), "d": p.dir.unwrap_or(Dir::Right).as_str() }))); }
        else { pieces.push(json!({ "uid": p.uid, "id": if p.kind == Kind::Token { json!(d.token_ids[p.id as usize]) } else { json!(d.it(p.id).id) }, "kind": if p.kind == Kind::Token { "token" } else { "item" }, "at": key_str(*k), "d": p.dir.unwrap_or(Dir::Right).as_str() })); }
    }
    for p in g.hand.iter().flatten() { if p.kind == Kind::Chess { pieces.push(with_diy_rec(d, p.id, json!({ "uid": p.uid, "id": d.ch(p.id).id, "e": if d.ch(p.id).is_golden { 1 } else { 0 }, "t": d.chess_tier(p.id), "it": p.items.iter().map(|i| json!(d.it(i.id).id)).collect::<Vec<_>>(), "at": null }))); } }
    let mut bonds = Map::new();
    for (i, b) in g.bonds.iter().enumerate() { if let Some(s) = b { if s.count != 0.0 || s.layers != 0.0 { bonds.insert(d.bond(i as BId).id.clone(), json!([jn(s.count), s.tier, jn(s.layers)])); } } }
    let mut counts = Map::new();
    for sp in &wave.spawns { if let Some(ek) = sp.get("enemyKey").and_then(|x| x.as_str()) { let c = sp.get("count").and_then(|x| x.as_f64()).filter(|x| *x != 0.0).unwrap_or(1.0); let v = counts.get(ek).and_then(|x| x.as_f64()).unwrap_or(0.0) + c; counts.insert(ek.to_string(), jn(v)); } }
    let routes: Vec<Value> = wave.routes.as_array().cloned().unwrap_or_default().iter().map(|r| if r.is_object() {
        let mut o = Map::new();
        for (k, src) in [("m", "motion"), ("s", "start"), ("e", "end"), ("c", "checkpoints")] { if let Some(x) = r.get(src) { o.insert(k.into(), x.clone()); } }
        Value::Object(o) } else { Value::Null }).collect();
    let hidden = boss && Some(g.round) == d.hidden_round() && g.round != d.boss_round();
    let act: f64 = g.bonds.iter().flatten().filter(|s| s.active).map(|s| s.layers).sum();
    let mut layers = Map::new();
    for (b, v) in &g.layers { layers.insert(d.bond(*b).id.clone(), jn(*v)); }
    let dm: Vec<Value> = g.deploy_map_now().iter().map(|(k, m)| json!([key_str(*k), if *m { "melee" } else { "ranged" }])).collect();
    let mut state = json!({ "round": g.round, "boss": boss, "hidden": hidden, "stage": g.stage_id, "bossId": if hidden { g.setup.hidden_boss_id.clone() } else { g.boss_id.clone() }, "lp": jn(g.lp), "actLayers": jn(act),
        "lvl": g.shop.level, "cap": g.deploy_cap(), "band": g.band_id, "P": null, "pieces": pieces, "bonds": bonds, "layers": layers, "deployMap": dm,
        "wave": { "id": wave.template_id, "enemies": counts, "routes": routes, "groups": formation_groups(wave) } });
    if let (true, Some((side, offset))) = (boss, g.coop_boss_side) {
        state["side"] = json!(side);
        state["colOffset"] = json!(offset);
    }
    state
}

/// prepPositional(ps, gd, pieces, plan): the positional prep-phase layers of a layout
pub fn prep_positional(g: &Game, plan: &Plan) -> f64 {
    let d = g.d;
    let active: Vec<BId> = g.bonds.iter().enumerate().filter(|(_, b)| b.map(|s| s.active).unwrap_or(false)).map(|(i, _)| i as BId).collect();
    // at: key → (piece, r, c, dir), plan order
    let mut at: Vec<(Key, Piece, Dir)> = vec![];
    for &(u, k, dir) in plan {
        let p = match g.board.v.iter().find(|x| x.1.uid == u) { Some(x) => x.1.clone(), None => continue };
        if p.kind != Kind::Chess { continue; }
        match at.iter_mut().find(|x| x.0 == k) { Some(x) => { x.1 = p; x.2 = dir; } None => at.push((k, p, dir)) }
    }
    let bonds_of = |p: &Piece| d.ch(p.id).bonds.iter().copied().filter(|b| active.contains(b)).count() as f64;
    let gars = |p: &Piece| -> Vec<&crate::data::Garrison> { d.ch(p.id).garrisons.iter().filter_map(|gid| d.garrison(gid)).collect() };
    let front = |k: Key, dir: Dir, n: i32| -> Option<&(Key, Piece, Dir)> { let (a, b) = dir.vec(); let t = (k.0 + a * n, k.1 + b * n); at.iter().find(|x| x.0 == t) };
    let add_bond = |g2: &crate::data::Garrison| -> f64 {
        let list: Vec<String> = g2.raw.get("bbStr").and_then(|s| s.get("bond")).and_then(|x| x.as_str()).unwrap_or("").split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
        list.iter().filter(|b| d.bid(b).map(|i| active.contains(&i)).unwrap_or(false)).count() as f64 * crate::jsv::to_number(g2.bb.get("count")).nan0()
    };
    let position = |x: &(Key, Piece, Dir), g2: &crate::data::Garrison, amount: f64| -> f64 {
        let mut n = bonds_of(&x.1) * amount;
        let dirn = if g2.raw.get("bbStr").and_then(|s| s.get("dir")).and_then(|v| v.as_str()) == Some("behind") { -1 } else { 1 };
        if let Some(o) = front(x.0, x.2, dirn) { if o.1.uid != x.1.uid { n += bonds_of(&o.1) * amount; } }
        n
    };
    let mut total = 0.0;
    for x in &at {
        for g2 in gars(&x.1) {
            let k = g2.effect_key.as_str();
            let cnt = crate::jsv::to_number(g2.bb.get("count")).nan0();
            if k == "SERVER_ADD_BOND_POSITION" { total += position(x, g2, cnt); }
            else if k == "SERVER_ADD_BOND_POSITION_COUNT_SELL_PRICE" {
                let sp = d.ch(x.1.id).sell_price.filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(1.0);
                let multi = { let m = crate::jsv::to_number(g2.bb.get("multi")); if m != 0.0 && !m.is_nan() { m } else { 1.0 } };
                total += position(x, g2, sp * multi);
            } else if k == "SERVER_FRONT_SAME_EFFECT_PREP_FIN" || k == "SERVER_FRONT_SAME_EFFECT_PREP_START" {
                let ev = if k.ends_with("FIN") { "SERVER_PREP_FIN" } else { "SERVER_PREP_START" };
                let o = match front(x.0, x.2, 1) { Some(o) => o, None => continue };
                for h in gars(&o.1) {
                    if h.raw.get("eventType").and_then(|v| v.as_str()) != Some(ev) { continue; }
                    if h.effect_key == "SERVER_ADD_BOND" { total += add_bond(h); }
                    else if h.effect_key == "SERVER_ADD_BOND_POSITION" { total += position(x, h, crate::jsv::to_number(h.bb.get("count")).nan0()); }
                }
            } else if k == "SERVER_TRIGGER_ANOTHER" {
                let o = match front(x.0, x.2, 1) { Some(o) => o, None => continue };
                for h in gars(&o.1) { if h.raw.get("eventType").and_then(|v| v.as_str()) == Some("SERVER_GAIN") && h.effect_key == "SERVER_ADD_BOND" { total += add_bond(h); } }
            }
        }
    }
    total
}
