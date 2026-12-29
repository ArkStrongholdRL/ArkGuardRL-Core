//! PlayerState.battleInput and support/meta.js contentb_info for one seat.
use crate::data::{BId, CId};
use crate::game::{Board, Game, Key, Kind, Piece};
use crate::jsv::jn;
use serde_json::{json, Map, Value};

/// the bot seat's loadout of a chess: (skillIndex, moduleId) from simdata `loadouts`, (potential, cultivate) from `cultivation`
pub struct SeatTables {
    pub loadout: std::collections::HashMap<String, (Value, Value)>, pub cultivation: std::collections::HashMap<String, Option<(i64, i64)>>,
    /// diyPickOf(chessId): the 自选 pick `{ charId, skillIndex, uniEquipId }` a slotted DIY slot fights as (PlayerState.diy) —
    /// empty for the env's bot seat (bots field no lobby roster: PlayerState.setDiy runs for humans only)
    pub diy: std::collections::HashMap<String, Value>,
    /// fieldsStandIn: the base chess ids this seat fields as their 补位 stand-in (PlayerState.standIns, a not-owned list) —
    /// empty for the env's bot seat
    pub stand_ins: std::collections::HashSet<String>,
}
impl SeatTables {
    pub fn from_simdata(raw: &Value) -> SeatTables {
        let mut loadout = std::collections::HashMap::new();
        for (k, v) in raw["loadouts"].as_object().unwrap() {
            let s = v.as_str().unwrap();
            let (a, b) = s.split_once('|').unwrap();
            loadout.insert(k.clone(), (a.parse::<i64>().map(|x| json!(x)).unwrap_or(Value::Null), if b.is_empty() { Value::Null } else { json!(b) }));
        }
        let mut cultivation = std::collections::HashMap::new();
        for (k, v) in raw["cultivation"].as_object().unwrap() { cultivation.insert(k.clone(), v.as_array().map(|a| (a[0].as_i64().unwrap(), a[1].as_i64().unwrap()))); }
        SeatTables { loadout, cultivation, diy: Default::default(), stand_ins: Default::default() }
    }
    /// fieldsStandIn(id): the base chess is in the seat's stand-ins and the data has its stand-in (gd.standIn)
    fn fields_stand_in(&self, g: &Game, c: CId) -> bool {
        if self.stand_ins.is_empty() { return false; }
        let rec = g.d.ch(c);
        if !self.stand_ins.contains(&g.d.ch(rec.base).id) { return false; }
        todo!("fieldsStandIn {}: gd.standIn (shared/standIn.js standInRecord) in the economy data", rec.id)
    }
    /// the loadout fields of a chess battle input / bench entry (player/round.js battleInput, regulationBench): `diy` (the
    /// slot's pick), else `standIn: true`, else the loadout's skill / module; then potential / 练度 (never a stand-in's)
    pub(crate) fn loadout_fields(&self, g: &Game, c: CId, u: &mut Map<String, Value>) {
        let cid = g.d.ch(c).id.as_str();
        // ECON_DIY: a slot the seat brought fights as its pick (ps.diy, crate::diy), at the operator's potential / 练度
        // (cultivationFor of its composed record; none for a prototype)
        if let (Some(p), Some(s)) = (g.diy_pick_of(c), g.diy.as_ref()) {
            let k = s.cand(&p);
            u.insert("diy".into(), json!({ "charId": k.char_id, "skillIndex": k.skill_index, "uniEquipId": k.uni_equip_id }));
            let form = &k.forms(p.si)[if c == p.golden { 1 } else { 0 }];
            // ECON_POTENTIAL: the seat's ps.ops gives every owned pick that potential (练度 stays the table's default)
            if let Some((pt, cu)) = form.cult { u.insert("potential".into(), json!(econ_potential().unwrap_or(pt))); u.insert("cultivate".into(), json!(cultivate_for(g.d, &k.char_id, cu))); }
            return;
        }
        let stand_in = if let Some(pick) = self.diy.get(cid) {
            u.insert("diy".into(), json!({ "charId": pick.get("charId"), "skillIndex": pick.get("skillIndex"), "uniEquipId": pick.get("uniEquipId") }));
            false
        } else if self.fields_stand_in(g, c) { u.insert("standIn".into(), json!(true)); true }
        else {
            let lo = self.loadout.get(cid).cloned().unwrap_or((Value::Null, Value::Null));
            u.insert("skillIndex".into(), lo.0); u.insert("moduleId".into(), lo.1);
            false
        };
        if !stand_in { if let Some(Some((pt, cu))) = self.cultivation.get(cid) {
            u.insert("potential".into(), json!(pt));
            // ECON_CULTIVATE: 练度 by the character's rarity (the seat's ps.ops)
            let cu = match g.d.ch(c).char_id.as_deref() { Some(ch) => cultivate_for(g.d, ch, *cu), None => *cu };
            u.insert("cultivate".into(), json!(cu));
        } }
    }
}

fn item_progress(g: &Game, it: &Piece) -> Option<Value> {
    let rec = &g.d.it(it.id).raw;
    let has = rec.get("buffs").and_then(|x| x.as_array()).map(|a| a.iter().any(|b| matches!(b.get("key").and_then(|x| x.as_str()), Some("sell_char_count_gain_equip_owner_bond") | Some("sell_char_count_gain_equip_owner_original")))).unwrap_or(false);
    if !has { return None; }
    let c = rec.get("params").and_then(|p| p.get("count")).and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or(8.0);
    let total = crate::jsmath::max(1.0, c.trunc());
    let n = g.counters.get(&format!("pack:{}", it.uid)).and_then(|x| x.as_f64()).filter(|x| x.is_finite());
    Some(json!({ "uid": it.uid, "id": g.d.it(it.id).id, "current": jn(n.map(|x| crate::jsmath::max(0.0, x.trunc())).unwrap_or(0.0)), "total": jn(total) }))
}

pub(crate) fn chess_unit(g: &Game, seat: &SeatTables, p: &Piece, k: Key) -> Value {
    let cid = g.d.ch(p.id).id.clone();
    let mut u = Map::new();
    u.insert("uid".into(), json!(p.uid)); u.insert("kind".into(), json!("chess")); u.insert("chessId".into(), json!(cid));
    u.insert("row".into(), json!(k.0)); u.insert("col".into(), json!(k.1)); u.insert("dir".into(), json!(p.dir.unwrap_or(crate::game::Dir::Right).as_str()));
    u.insert("items".into(), Value::Array(p.items.iter().map(|i| json!(g.d.it(i.id).id)).collect()));
    let prog: Vec<Value> = p.items.iter().filter_map(|i| item_progress(g, i)).collect();
    if !prog.is_empty() { u.insert("itemProgress".into(), Value::Array(prog)); }
    seat.loadout_fields(g, p.id, &mut u);
    Value::Object(u)
}

/// battleInput({ side: 'L', colOffset: 0 }) of `board` (the preview's detached board) with the preview's bonds
pub fn battle_input(g: &Game, seat: &SeatTables, board: &Board, bonds: &[Option<crate::game::BondState>]) -> Value {
    let mut units = vec![];
    for k in board.order() {
        let p = board.get(k).unwrap();
        match p.kind {
            Kind::Chess => units.push(chess_unit(g, seat, p, k)),
            Kind::Token => units.push(json!({ "uid": p.uid, "kind": "token", "tokenId": g.d.token_ids[p.id as usize], "row": k.0, "col": k.1, "dir": p.dir.unwrap_or(crate::game::Dir::Right).as_str(), "ownerUid": p.owner_uid })),
            _ => {}
        }
    }
    let mut input = Map::new();
    input.insert("playerId".into(), json!("ai_0")); input.insert("seat".into(), json!(0)); input.insert("side".into(), json!("L")); input.insert("colOffset".into(), json!(0));
    crate::band::battle::apply_input(g, seat, &mut units, &mut input);
    input.insert("units".into(), Value::Array(units));
    let mut bm = Map::new();
    for (i, b) in bonds.iter().enumerate() { if let Some(s) = b { bm.insert(g.d.bond(i as BId).id.clone(), json!({ "count": jn(s.count), "active": s.active, "tier": s.tier, "layers": jn(s.layers) })); } }
    input.insert("bonds".into(), Value::Object(bm));
    input.insert("bandId".into(), g.band_id.clone().map(Value::String).unwrap_or(Value::Null));
    input.insert("playerEffects".into(), Value::Array(g.effects.iter().filter(|e| e.get("battle") != Some(&json!(false))).map(|e| json!({
        "id": e.get("id").cloned().unwrap_or(Value::Null), "key": e.get("key").cloned().unwrap_or(Value::Null), "source": e.get("iconKind").cloned().unwrap_or(Value::Null),
        "params": e.get("params").cloned().unwrap_or(Value::Null), "counter": e.get("counter").cloned().unwrap_or(Value::Null), "data": e.get("data").cloned().unwrap_or(Value::Null) })).collect()));
    input.insert("deviceOverrides".into(), json!({}));
    // regulationBench(ps): the hand chess the switch garrisons may summon, when a board piece carries one
    let switch = |gid: &String| g.d.garrison(gid).map(|x| x.effect_key == "act3autochess_gar_effect_switchcharinhand[trigger]" || x.effect_key == "act3autochess_gar_effect_switchhand_triggergar").unwrap_or(false);
    let needs = board.order().into_iter().any(|k| { let p = board.get(k).unwrap(); p.kind == Kind::Chess && g.d.ch(p.id).garrisons.iter().any(|x| switch(x)) });
    if needs {
        let mut bench = vec![];
        for (i, p) in g.hand.iter().enumerate() {
            let p = match p { Some(p) if p.kind == Kind::Chess => p, _ => continue };
            let rec = g.d.ch(p.id);
            let cid = rec.id.clone();
            let mut u = Map::new();
            u.insert("uid".into(), json!(p.uid)); u.insert("kind".into(), json!("chess")); u.insert("chessId".into(), json!(cid)); u.insert("idx".into(), json!(i));
            u.insert("dir".into(), json!(p.dir.unwrap_or(crate::game::Dir::Right).as_str()));
            u.insert("items".into(), Value::Array(p.items.iter().map(|it| json!(g.d.it(it.id).id)).collect()));
            u.insert("bonds".into(), rec.raw.get("bonds").filter(|x| x.is_array()).cloned().unwrap_or(json!([])));
            let prog: Vec<Value> = p.items.iter().filter_map(|it| item_progress(g, it)).collect();
            if !prog.is_empty() { u.insert("itemProgress".into(), Value::Array(prog)); }
            // a 自选 slot's pick (`diy`) / a stand-in / the loadout, as on the board (a slot without a pick never becomes a
            // unit in the sim: Battle._createAllyFromInput)
            seat.loadout_fields(g, p.id, &mut u);
            bench.push(Value::Object(u));
        }
        input.insert("bench".into(), Value::Array(bench));
    }
    Value::Object(input)
}

/// support/meta.js contentb_info: ev.input.contentInfo of a battle of `kind`
pub fn content_info(g: &Game, kind: &str) -> Value {
    let mut hand_pieces = vec![];
    for (slot, p) in g.hand.iter().enumerate() {
        let p = match p { Some(p) if p.kind == Kind::Chess => p, _ => continue };
        let rec = g.d.ch(p.id);
        let bonds: Vec<Value> = crate::bonds::piece_bonds(g.d, p).into_iter().map(|b| json!(g.d.bond(b).id)).collect();
        let mut hp = json!({ "slot": slot, "id": rec.id, "bonds": bonds, "position": if rec.position.is_empty() { Value::Null } else { json!(rec.position.to_uppercase()) } });
        if p.uid > 0 { hp.as_object_mut().unwrap().insert("uid".into(), json!(p.uid)); } // 0.4.1 support/meta.js (handSwitch)
        hand_pieces.push(hp);
    }
    let rc = &g.rc;
    json!({ "round": g.round, "kind": kind, "shopLevel": g.shop.level, "funds": jn(g.funds),
        "handUnits": g.hand.iter().filter(|x| x.is_some()).count(), "handChess": g.hand.iter().filter(|x| x.as_ref().map(|p| p.kind == Kind::Chess).unwrap_or(false)).count(),
        "handPieces": hand_pieces,
        "roundStats": { "refreshes": rc.refreshes, "buys": rc.buys, "sells": rc.sells, "spent": (rc.spent as i64) as i32, "gainedChess": rc.gained_chess, "arts": rc.arts },
        "matchBands": g.band_id.iter().map(|b| json!(b)).collect::<Vec<_>>(), "teammates": [] })
}

/// ECON_POTENTIAL=<1–6> (stronghold-rl env_full d446d2d): every operator the seat owns (the season's chess and the 自选 pool)
/// fights at that 潜能 (the game's per-player ps.ops); None: unset or not 1–6 (潜能 6, the data's own)
pub fn econ_potential() -> Option<i64> {
    static P: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var("ECON_POTENTIAL").ok().filter(|v| v.len() == 1 && ('1'..='6').contains(&v.chars().next().unwrap())).map(|v| v.parse().unwrap()))
}

/// ECON_CULTIVATE=<rarity>=<0–3>,…,*=<0–3> (stronghold-rl env_full 9ad3e26; the regex `^([1-6*]=[0-3])(,[1-6*]=[0-3])*$`,
/// anything else ignored): (key, 练度) in order, the last of a key wins
pub fn econ_cultivate() -> Option<&'static Vec<(String, i64)>> {
    static C: std::sync::OnceLock<Option<Vec<(String, i64)>>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let v = std::env::var("ECON_CULTIVATE").ok()?;
        let ok = !v.is_empty() && v.split(',').all(|e| { let b = e.as_bytes(); b.len() == 3 && (b[0] == b'*' || (b'1'..=b'6').contains(&b[0])) && b[1] == b'=' && (b'0'..=b'3').contains(&b[2]) });
        if !ok { return None; }
        Some(v.split(',').map(|e| (e[..1].to_string(), (e.as_bytes()[2] - b'0') as i64)).collect())
    }).as_ref()
}
/// the 练度 ECON_CULTIVATE gives an operator (charId): its rarity — a data.chess record's integer `rarity`, else the 自选
/// pool's (backups.diy.operators) — as an exact key, then `*`; `dflt` when unset or no key matches
pub fn cultivate_for(d: &crate::data::Data, char_id: &str, dflt: i64) -> i64 {
    let m = match econ_cultivate() { Some(m) => m, None => return dflt };
    static RAR: std::sync::OnceLock<std::collections::HashMap<String, Option<i64>>> = std::sync::OnceLock::new();
    let rar = RAR.get_or_init(|| {
        let mut r = std::collections::HashMap::new();
        for ch in &d.chess {
            if let (Some(c), Some(x)) = (ch.char_id.as_ref(), ch.raw.get("rarity").filter(|x| x.is_i64() || x.is_u64()).and_then(|x| x.as_i64())) { r.insert(c.clone(), Some(x)); }
        }
        let b = d.file("backups").and_then(|b| b.get("diy"));
        let ops = b.and_then(|x| x.get("operators"));
        for c in b.and_then(|x| x.get("ownedPool")).and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            if let Some(c) = c.as_str() { if !r.contains_key(c) { r.insert(c.to_string(), ops.and_then(|o| o.get(c)).and_then(|o| o.get("rarity")).and_then(|x| x.as_i64())); } }
        }
        r
    });
    let key = match rar.get(char_id) { Some(Some(x)) => x.to_string(), Some(None) => "null".into(), None => return dflt };
    let find = |k: &str| m.iter().rev().find(|e| e.0 == k).map(|e| e.1);
    find(&key).or_else(|| find("*")).unwrap_or(dflt)
}
