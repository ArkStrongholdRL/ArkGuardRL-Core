//! Shared placement features and plan decoding for caller-supplied and native models.
#[cfg(feature = "native-placement")]
mod native;
#[cfg(feature = "native-placement")]
pub use native::*;

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const T: usize = 24;
const NR: i32 = 19;
const NC: i32 = 21;
const G: usize = (NR * NC) as usize;
const GEO: usize = 7;
const K_PAD: u8 = 0;
const K_BENCH: u8 = 1;
const K_FIELD: u8 = 2;
const K_TOKEN: u8 = 3;
const C_MELEE: u8 = 0;
const C_ANY: u8 = 1;
const C_HIGH: u8 = 2;
const T_MELEE: u8 = 1;
const T_RANGED: u8 = 2;
const DIRS: [&str; 4] = ["UP", "RIGHT", "DOWN", "LEFT"];
/// model.DVEC: (dr, dc) of UP RIGHT DOWN LEFT
const DVEC: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
const NEG: f32 = -1e9;

fn di(d: &str) -> Option<usize> { DIRS.iter().position(|x| *x == d) }

/// model.SUMMON_ROWS / online.KO
const SUMMON_ROWS: usize = 64;
const KO: usize = 16;

// ---------------------------------------------------------------------------------------------------------------
// tables (export_gen_rs.py `tab`)

struct ChessRec { sid: usize, tier: Option<f64>, position: Option<String>, hitfly: bool, bonds: Vec<String>, gk: Vec<usize>, rg: Vec<(i32, i32)>, pcls: u8 }
struct TabChess { place: String, tokens: Vec<String>, owner: Vec<(i32, i32)> }
struct Tab {
    bi: HashMap<String, usize>, nbond: usize, ngk: usize, basei: HashMap<String, usize>, eki: HashMap<String, usize>, ne: usize,
    sti: HashMap<String, usize>, bosses: Vec<String>, chess: HashMap<String, ChessRec>, stages: HashMap<String, HashMap<String, Vec<(i32, i32)>>>,
    tab_chess: HashMap<String, TabChess>, tab_tokens: HashMap<String, String>, tok_inside: HashSet<String>, tok_outside: HashSet<String>, adj_token: String,
    log1p: Vec<f32>,
    /// terrain id of every board cell (G + 1: the last = off the board) per stage index (the rows of `sti`)
    terrain: Vec<Vec<u8>>,
    /// the frozen layer-potential table (`tab.lp`; None: no lp input)
    lp: Option<crate::lpfeat::LpTab>,
    /// the summon phase: token id → row of the summon embedding (online.sum_row), and each token's own range grid — its default
    /// and per summoner id (online.token_range)
    sumrow: HashMap<String, usize>, tok_range: HashMap<String, (Vec<(i32, i32)>, HashMap<String, Vec<(i32, i32)>>)>,
}

/// an export's `terrain` field (train/terrain.py export_field) → (stage names, per stage the terrain id of each board cell + an
/// off-board 0); None when the field is missing
fn terrain_field(v: &Value) -> Option<(Vec<String>, Vec<Vec<u8>>)> {
    let names = strs(v.get("stages")?);
    let cells = v.get("cells")?.as_array()?;
    let mut rows = vec![vec![0u8; G + 1]; names.len()];
    for (i, row) in rows.iter_mut().enumerate() {
        for e in cells.get(i).and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            let (j, id) = (e[0].as_u64()? as usize, e[1].as_u64()? as u8);
            if j < G { row[j] = id; }
        }
    }
    Some((names, rows))
}

fn pairs(v: &Value) -> Vec<(i32, i32)> {
    v.as_array().map(|a| a.iter().filter_map(|x| { let x = x.as_array()?; Some((x.first()?.as_f64()? as i32, x.get(1)?.as_f64()? as i32)) }).collect()).unwrap_or_default()
}
fn strs(v: &Value) -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default() }

// ---------------------------------------------------------------------------------------------------------------
// features (online.feats + features.encode_state + common.route_map, one state)

struct Feats {
    /// real slots: pieces[:T]
    sn: usize,
    sid: Vec<usize>, sf: Vec<f32>, kind: Vec<u8>, pcls: Vec<u8>, rg: Vec<Vec<(i32, i32)>>, tok: Vec<i32>, tokd: Vec<i32>, ys: Vec<i32>, ds: Vec<i32>,
    gl: Vec<f32>, ecnt: Vec<f32>, stage: usize, bossid: usize,
    tiles: Vec<i32>, tcls: Vec<u8>, route: Vec<[f32; 3]>,
    fsl: Vec<usize>, xm: Option<Vec<bool>>, prio: Vec<bool>, pinned: Vec<bool>,
    /// layer potential (a bundle with the lp table): the fielded operators' pair values lpv [P × P] (lpfeat::scaled) and holder
    /// kinds lpk [P]; empty without
    lpv: Vec<f32>, lpk: Vec<u8>,
    /// the summon phase (sm_on: the bundle has it and the state carries "summons"): the pieces in slot order (the board, the
    /// stacks' copies, the bench — online.feats' s_enc), per fielded slot late / the summoner's index in fsl (−1) / the range rule
    /// (0 none, 1 inside, 2 outside) / the summoner's range grid, per slot the summon embedding row and its plan row
    sm_on: bool, #[allow(dead_code)] pieces: Vec<Value>, late: Vec<bool>, sm_own: Vec<i32>, sm_rule: Vec<u8>, sm_grid: Vec<Vec<(i32, i32)>>, smid: Vec<usize>, rows: Vec<Row>,
}
impl Feats {
    /// online.Batch.init_cur: the summons, items and pinned owners stand where they are, the operators to place are off the board
    fn start(&self) -> (Vec<i32>, Vec<i32>) {
        let mut cur_t: Vec<i32> = (0..self.sn).map(|s| if self.kind[s] == K_TOKEN { self.tok[s] } else { -1 }).collect();
        let mut cur_d: Vec<i32> = (0..self.sn).map(|s| if self.kind[s] == K_TOKEN { self.tokd[s] } else { 0 }).collect();
        for (q, &s) in self.fsl.iter().enumerate() { if self.pinned[q] { cur_t[s] = self.ys[s]; cur_d[s] = self.ds[s]; } }
        (cur_t, cur_d)
    }
}
/// online.feats' rows: how a slot enters the plan
#[derive(Clone)]
enum Row { None, Fix(Value, String, String), Op(Value), Sm(Value) }
/// one summon copy a layout may field (online.summon_copies)
struct SmCopy { uid: Value, id: String, own: Value, at: Option<String>, j: usize }

fn tile_index(k: &str) -> Option<i32> {
    let (a, b) = k.split_once(',')?;
    Some(a.trim().parse::<i32>().ok()? * NC + b.trim().parse::<i32>().ok()?)
}
fn rc_of(k: &str) -> Option<(i32, i32)> { let (a, b) = k.split_once(',')?; Some((a.trim().parse().ok()?, b.trim().parse().ok()?)) }
fn tile_key(i: i32) -> String { format!("{},{}", i.div_euclid(NC), i.rem_euclid(NC)) }
/// features.rot (= stronghold-rs rotate_offset)
fn rot(dr: i32, dc: i32, d: &str) -> (i32, i32) {
    match d { "UP" => (dc, -dr), "LEFT" => (-dr, -dc), "DOWN" => (-dc, dr), _ => (dr, dc) }
}
/// Python str() of a JSON number in an f-string (features.route_tiles' path keys)
fn py_num(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
        Value::Number(n) => { let x = n.as_f64().unwrap(); if x.fract() == 0.0 && x.abs() < 1e16 { format!("{:.1}", x) } else { format!("{}", x) } }
        other => other.to_string(),
    }
}
fn truthy(v: Option<&Value>) -> bool { crate::jsv::truthy(v) }
fn pstr<'a>(p: &'a Value, k: &str) -> Option<&'a str> { p.get(k).and_then(|x| x.as_str()) }
fn pdir(p: &Value) -> &str { match p.get("d") { Some(Value::String(s)) if !s.is_empty() => s.as_str(), _ => "RIGHT" } }
fn is_kind(p: &Value) -> bool { truthy(p.get("kind")) }
fn at_of(p: &Value) -> Option<&str> { if truthy(p.get("at")) { p.get("at").and_then(|x| x.as_str()) } else { None } }

impl Tab {
    /// an export's `tab`; `terrain` / `lp`: the network reads that input, so its table must be there
    fn read(t: &Value, terrain: bool, lp: bool) -> Result<Tab, String> {
        let bond = strs(&t["bond"]);
        let mut chess = HashMap::new();
        for (cid, c) in t["chess"].as_object().unwrap() {
            chess.insert(cid.clone(), ChessRec { sid: c["sid"].as_u64().unwrap() as usize, tier: c["tier"].as_f64(), position: c["position"].as_str().map(|s| s.to_string()),
                hitfly: c["hitfly"].as_bool().unwrap_or(false), bonds: strs(&c["bonds"]), gk: c["gk"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as usize).collect(),
                rg: pairs(&c["rg"]), pcls: c["pcls"].as_u64().unwrap() as u8 });
        }
        let mut stages = HashMap::new();
        for (sid, st) in t["stages"].as_object().unwrap() {
            stages.insert(sid.clone(), st.as_object().unwrap().iter().map(|(k, v)| (k.clone(), pairs(v))).collect());
        }
        let mut tab_chess = HashMap::new();
        for (cid, c) in t["tab_chess"].as_object().unwrap() {
            tab_chess.insert(cid.clone(), TabChess { place: c["place"].as_str().unwrap_or("all").to_string(), tokens: strs(&c["tokens"]), owner: pairs(&c["owner"]) });
        }
        let idx = |v: &Value| -> HashMap<String, usize> { v.as_object().unwrap().iter().map(|(k, x)| (k.clone(), x.as_u64().unwrap() as usize)).collect() };
        let stages_idx = strs(&t["stages_idx"]);
        // the terrain table in the rows of stages_idx (a stage the table lacks: no terrain)
        let cells: Vec<Vec<u8>> = match t.get("terrain").and_then(terrain_field) {
            Some((names, rows)) => stages_idx.iter().map(|s| names.iter().position(|x| x == s).map(|i| rows[i].clone()).unwrap_or_else(|| vec![0u8; G + 1])).collect(),
            None if terrain => return Err("a terrain tensor without the terrain table".into()),
            None => vec![],
        };
        let lp = match (t.get("lp").filter(|x| x.is_object()), lp) {
            (Some(v), true) => Some(crate::lpfeat::LpTab::from_json(v).map_err(|e| e.to_string())?),
            (None, true) => return Err("lp weights without the lp table".into()),
            _ => None,
        };
        Ok(Tab { bi: bond.iter().enumerate().map(|(i, b)| (b.clone(), i)).collect(), nbond: bond.len(), ngk: t["ngk"].as_u64().unwrap() as usize,
            basei: idx(&t["basei"]), eki: idx(&t["eki"]), ne: t["ne"].as_u64().unwrap() as usize,
            sti: stages_idx.into_iter().enumerate().map(|(i, s)| (s, i)).collect(), bosses: strs(&t["bosses"]), chess, stages, tab_chess,
            tab_tokens: t["tab_tokens"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("all").to_string())).collect(),
            tok_inside: strs(&t["tok_inside"]).into_iter().collect(), tok_outside: strs(&t["tok_outside"]).into_iter().collect(), adj_token: t["adj_token"].as_str().unwrap().to_string(),
            log1p: t["log1p"].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap() as f32).collect()).unwrap_or_default(), terrain: cells, lp,
            sumrow: strs(&t["sumids"]).into_iter().enumerate().filter(|(i, _)| i + 1 < SUMMON_ROWS).map(|(i, k)| (k, i + 1)).collect(),
            tok_range: t.get("tok_range").and_then(|x| x.as_object()).map(|m| m.iter().map(|(k, v)| (k.clone(), (pairs(&v["g"]),
                v["v"].as_object().map(|o| o.iter().map(|(ok, ov)| (ok.clone(), pairs(ov))).collect()).unwrap_or_default()))).collect()).unwrap_or_default() })
    }
    fn rec_of<'a>(&self, p: &'a Value) -> Option<&'a Value> { p.get("rec").filter(|r| r.as_object().map(|o| !o.is_empty()).unwrap_or(false)) }
    /// online.piece_class
    fn piece_class(&self, p: &Value) -> u8 {
        match self.rec_of(p) {
            None => self.chess.get(pstr(p, "id").unwrap_or("")).map(|c| c.pcls).unwrap_or(C_ANY),
            Some(r) => {
                let pos = r.get("position").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or("ALL").to_uppercase();
                if pos == "MELEE" && r.get("placeOnRanged") != Some(&Value::Bool(true)) { C_MELEE } else { C_ANY }
            }
        }
    }
    /// online.range_row as offsets
    fn range_of(&self, p: &Value) -> Vec<(i32, i32)> {
        if let Some(r) = self.rec_of(p) { let g = pairs(r.get("rangeGrid").unwrap_or(&Value::Null)); if !g.is_empty() { return g; } }
        match self.chess.get(pstr(p, "id").unwrap_or("")) { Some(c) => c.rg.clone(), None => vec![(0, 0)] }
    }
    /// online.piece_place
    fn piece_place(&self, p: &Value) -> String {
        if pstr(p, "kind") == Some("token") { return self.tab_tokens.get(pstr(p, "id").unwrap_or("")).cloned().unwrap_or_else(|| "all".into()); }
        if self.rec_of(p).is_some() { return if self.piece_class(p) == C_MELEE { "melee".into() } else { "all".into() }; }
        self.tab_chess.get(pstr(p, "id").unwrap_or("")).map(|c| c.place.clone()).unwrap_or_else(|| "all".into())
    }
    /// online.owner_cells
    fn owner_cells(&self, owner_id: &str, token_id: &str, r: i32, c: i32, d: &str) -> Vec<(i32, i32)> {
        let adj = [(0, 1), (1, 0), (0, -1), (-1, 0)];
        let grid: Vec<(i32, i32)> = if token_id == self.adj_token { adj.to_vec() } else { self.tab_chess.get(owner_id).map(|x| x.owner.clone()).unwrap_or_default() };
        grid.iter().map(|&(dr, dc)| { let (a, b) = rot(dr, dc, d); (r + a, c + b) }).collect()
    }
    /// online.token_owners: (token piece index, owner piece indices, how) for the board summons with a range rule; how:
    /// 0 none, 1 one, 2 start, 3 pin (several candidates stay where they are)
    fn token_owners(&self, pieces: &[Value]) -> Vec<(usize, Vec<usize>, u8)> {
        let mut out = vec![];
        let field: Vec<usize> = (0..pieces.len()).filter(|&i| !is_kind(&pieces[i]) && at_of(&pieces[i]).is_some()).collect();
        for (ti, t) in pieces.iter().enumerate() {
            if pstr(t, "kind") != Some("token") || at_of(t).is_none() { continue; }
            let tid = pstr(t, "id").unwrap_or("");
            if !self.tok_inside.contains(tid) && !self.tok_outside.contains(tid) { continue; }
            let cands: Vec<usize> = field.iter().copied().filter(|&i| self.tab_chess.get(pstr(&pieces[i], "id").unwrap_or("")).map(|c| c.tokens.iter().any(|x| x == tid)).unwrap_or(false)).collect();
            if cands.is_empty() { out.push((ti, vec![], 0)); continue; }
            if cands.len() == 1 { out.push((ti, cands, 1)); continue; }
            let (tr, tc) = rc_of(at_of(t).unwrap()).unwrap_or((-99, -99));
            let inside = self.tok_inside.contains(tid);
            let fit: Vec<usize> = cands.iter().copied().filter(|&i| {
                let p = &pieces[i];
                let (pr, pc) = rc_of(at_of(p).unwrap()).unwrap_or((-99, -99));
                self.owner_cells(pstr(p, "id").unwrap_or(""), tid, pr, pc, pdir(p)).contains(&(tr, tc)) == inside
            }).collect();
            if fit.len() == 1 { out.push((ti, fit, 2)); } else { out.push((ti, cands, 3)); }
        }
        out
    }
    /// features.route_tiles
    fn route_tiles(&self, stage: &str, r: &Value) -> Result<Vec<(i32, i32)>, String> {
        let (s, e) = (r.get("s"), r.get("e"));
        if !truthy(s) || !truthy(e) { return Ok(vec![]); }
        let (s, e) = (s.unwrap(), e.unwrap());
        let gp = self.stages.get(stage).ok_or_else(|| format!("error KeyError('{}')", stage))?;
        let key = format!("{},{}->{},{}", py_num(&s[0]), py_num(&s[1]), py_num(&e[0]), py_num(&e[1]));
        if pstr(r, "m") != Some("FLY") { if let Some(p) = gp.get(&key) { return Ok(p.clone()); } }
        let f = |v: &Value| v.as_f64().unwrap_or(0.0);
        let (s0, s1, e0, e1) = (f(&s[0]), f(&s[1]), f(&e[0]), f(&e[1]));
        let n = (e0 - s0).abs().max((e1 - s1).abs());
        let n = if n == 0.0 { 1.0 } else { n };
        Ok((0..=(n as i64)).map(|k| { let k = k as f64; ((s0 + (e0 - s0) * k / n).round_ties_even() as i32, (s1 + (e1 - s1) * k / n).round_ties_even() as i32) }).collect())
    }

    /// online.token_range: a summon's own attack range (its summoner's variant, the elite's `_a` too; else the token's; else its tile)
    fn token_range(&self, tid: &str, owner_id: &str) -> Vec<(i32, i32)> {
        let (dflt, vars) = match self.tok_range.get(tid) { Some(x) => x, None => return vec![(0, 0)] };
        let alt = if owner_id.ends_with("_b") { format!("{}_a", &owner_id[..owner_id.len() - 2]) } else { owner_id.to_string() };
        for k in [owner_id, alt.as_str()] { if let Some(g) = vars.get(k).filter(|g| !g.is_empty()) { return g.clone(); } }
        if dflt.is_empty() { vec![(0, 0)] } else { dflt.clone() }
    }
    /// online.token_class
    fn token_class(&self, tid: &str) -> u8 { match self.tab_tokens.get(tid).map(|s| s.as_str()) { Some("melee") => C_MELEE, Some("high") => C_HIGH, _ => C_ANY } }
    /// online.summon_copies
    fn summon_copies(&self, s: &Value) -> Vec<SmCopy> {
        let dm: HashSet<&str> = s["deployMap"].as_array().map(|a| a.iter().filter_map(|e| e[0].as_str()).collect()).unwrap_or_default();
        let field: Vec<String> = s["pieces"].as_array().map(|a| a.iter().filter(|p| !is_kind(p) && at_of(p).map(|k| dm.contains(k)).unwrap_or(false)).map(uid_str).collect()).unwrap_or_default();
        let mut out = vec![];
        for m in s["summons"].as_array().cloned().unwrap_or_default() {
            if !field.contains(&m.get("own").map(vstr).unwrap_or_default()) || m.get("sim") == Some(&Value::Bool(false)) { continue; }
            let at = at_of(&m).map(|x| x.to_string());
            if let Some(a) = &at { if !dm.contains(a.as_str()) { continue; } }
            let n = m.get("n").and_then(|x| x.as_f64()).filter(|x| *x != 0.0).unwrap_or(1.0) as i64;
            for j in 0..n.max(1) as usize { out.push(SmCopy { uid: m["uid"].clone(), id: pstr(&m, "id").unwrap_or("").to_string(), own: m["own"].clone(), at: at.clone(), j }); }
        }
        out
    }

    fn feats(&self, s: &Value, sm: bool) -> Result<Feats, String> {
        let orig = s["pieces"].as_array().ok_or("error KeyError('pieces')")?;
        // the summon phase: the stacks' copies get slots of their own, right after the board pieces (the bench operators follow)
        let sm_on = sm && s.get("summons").map(|x| !x.is_null()).unwrap_or(false);
        let cps: Vec<SmCopy> = if sm_on { self.summon_copies(s) } else { vec![] };
        let enc: Vec<Value> = if sm_on {
            let mut v: Vec<Value> = orig.iter().filter(|p| at_of(p).is_some()).cloned().collect();
            for (ci, c) in cps.iter().enumerate() { if c.at.is_none() { v.push(json!({ "uid": ["stack", c.uid, c.j], "id": c.id, "kind": "token", "at": null, "_sm": ci })); } }
            v.extend(orig.iter().filter(|p| at_of(p).is_none()).cloned());
            v
        } else { orig.clone() };
        let pieces_all = &enc;
        let sn = pieces_all.len().min(T);
        let pieces = &pieces_all[..sn];
        let fs = 8 + self.nbond + self.ngk;
        let pos_i = |p: Option<&str>| -> usize { match p.filter(|s| !s.is_empty()).unwrap_or("ALL").to_uppercase().as_str() { "MELEE" => 0, "RANGED" => 1, _ => 2 } };
        // encode_state: static piece features
        let mut sid = vec![0usize; sn];
        let mut sf = vec![0f32; sn * fs];
        for (i, p) in pieces.iter().enumerate() {
            let row = &mut sf[i * fs..(i + 1) * fs];
            if is_kind(p) && pstr(p, "kind") != Some("chess") { row[0] = 1.0; continue; }
            let id = pstr(p, "id").unwrap_or("");
            let c = self.chess.get(id);
            let rec = self.rec_of(p);
            sid[i] = match c { Some(c) => c.sid, None => self.basei.get(id).copied().unwrap_or(0) };
            row[1] = p.get("e").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
            let t = p.get("t").and_then(|x| x.as_f64()).filter(|x| *x != 0.0).or_else(|| c.and_then(|c| c.tier).filter(|x| *x != 0.0)).unwrap_or(0.0);
            row[2] = (t / 6.0) as f32;
            row[3] = (p.get("it").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0) as f64 / 3.0) as f32;
            let (position, hitfly, bonds): (Option<String>, bool, Vec<String>) = match rec {
                Some(r) => (r.get("position").and_then(|x| x.as_str()).map(|s| s.to_string()), truthy(r.get("canHitFly")), strs(r.get("bonds").unwrap_or(&Value::Null))),
                None => match c { Some(c) => (c.position.clone(), c.hitfly, c.bonds.clone()), None => (None, false, vec![]) },
            };
            row[4 + pos_i(position.as_deref())] = 1.0;
            row[7] = if hitfly { 1.0 } else { 0.0 };
            for b in &bonds { if let Some(&j) = self.bi.get(b) { row[8 + j] = 1.0; } }
            if let Some(c) = c { for &j in &c.gk { row[8 + self.nbond + j] = 1.0; } }
        }
        // global
        let num = |k: &str| s.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let mut gl = vec![0f32; 8 + 3 * self.nbond];
        gl[0] = (num("round") / 15.0) as f32;
        gl[1] = if truthy(s.get("boss")) { 1.0 } else { 0.0 };
        gl[2] = (num("lp") / 30.0) as f32;
        gl[3] = (num("lvl") / 6.0) as f32;
        gl[4] = (num("cap") / 10.0) as f32;
        gl[5] = (num("actLayers") / 350.0) as f32;
        gl[6] = if truthy(s.get("hidden")) { 1.0 } else { 0.0 };
        if let Some(b) = s.get("bonds").and_then(|x| x.as_object()) {
            for (k, v) in b { if let Some(&j) = self.bi.get(k) { let j = 8 + 3 * j; let f = |i: usize| v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0); gl[j] = (f(0) / 6.0) as f32; gl[j + 1] = (f(1) / 3.0) as f32; gl[j + 2] = (f(2) / 200.0) as f32; } }
        }
        let mut ecnt = vec![0f32; self.ne];
        if let Some(en) = s["wave"].get("enemies").and_then(|x| x.as_object()) {
            for (k, n) in en { if let Some(&j) = self.eki.get(k) { ecnt[j] += n.as_f64().unwrap_or(0.0) as f32; } }
        }
        for v in ecnt.iter_mut() {
            *v = if *v >= 0.0 && v.fract() == 0.0 && (*v as usize) < self.log1p.len() { self.log1p[*v as usize] } else { (*v as f64).ln_1p() as f32 };
        }
        let stage_s = pstr(s, "stage").unwrap_or("");
        let stage = self.sti.get(stage_s).copied().unwrap_or(0);
        let bossid = pstr(s, "bossId").and_then(|b| self.bosses.iter().position(|x| x == b)).unwrap_or(0);
        // deploy map, sorted by tile
        let mut dmap: Vec<(i32, u8)> = vec![];
        for e in s["deployMap"].as_array().ok_or("error KeyError('deployMap')")? {
            let k = e[0].as_str().ok_or("error bad deployMap")?;
            dmap.push((tile_index(k).ok_or("error bad deployMap")?, if e[1].as_str() == Some("melee") { T_MELEE } else { T_RANGED }));
        }
        dmap.sort();
        let mut tpos: HashMap<i32, usize> = HashMap::new();
        for (j, (t, _)) in dmap.iter().enumerate() { tpos.insert(*t, j); }
        let mut kind = vec![K_PAD; sn];
        let mut pcls = vec![C_ANY; sn];
        let mut rg: Vec<Vec<(i32, i32)>> = vec![vec![(0, 0)]; sn];
        let (mut tok, mut tokd, mut ys, mut ds) = (vec![-1i32; sn], vec![0i32; sn], vec![-1i32; sn], vec![0i32; sn]);
        for p in &pieces_all[sn..] { if at_of(p).is_some() { return Err("board piece past slot 24".into()); } }
        let mut ssl: Vec<(usize, usize)> = vec![];   // (slot, copy index) of the summons the layout places
        let mut smid = vec![0usize; sn];
        let mut rows: Vec<Row> = vec![Row::None; sn];
        let id_of_uid = |u: &Value| -> String { let us = vstr(u); orig.iter().find(|p| uid_str(p) == us).and_then(|p| pstr(p, "id")).unwrap_or("").to_string() };
        for (i, p) in pieces.iter().enumerate() {
            let at = at_of(p);
            if is_kind(p) {
                let c = p.get("_sm").and_then(|x| x.as_u64()).map(|x| x as usize).or_else(|| { let us = uid_str(p); cps.iter().position(|c| c.at.is_some() && vstr(&c.uid) == us) });
                let tid = pstr(p, "id").unwrap_or("");
                if sm_on && pstr(p, "kind") == Some("token") { smid[i] = self.sumrow.get(tid).copied().unwrap_or(0); }
                if let Some(ci) = c {   // a summon the layout places: off the board until its step
                    kind[i] = K_TOKEN; pcls[i] = self.token_class(tid);
                    rg[i] = self.token_range(tid, &id_of_uid(&cps[ci].own));
                    ssl.push((i, ci)); rows[i] = Row::Sm(cps[ci].uid.clone());
                    continue;
                }
                kind[i] = if at.is_some() { K_TOKEN } else { K_PAD };
                if let Some(at) = at {
                    rows[i] = Row::Fix(p["uid"].clone(), at.to_string(), pdir(p).to_string());
                    if let Some(&j) = tile_index(at).and_then(|t| tpos.get(&t)) { tok[i] = j as i32; tokd[i] = di(pdir(p)).unwrap_or(1) as i32; }
                }
                continue;
            }
            let at = match at { None => { kind[i] = K_BENCH; pcls[i] = self.piece_class(p); rg[i] = self.range_of(p); continue; } Some(a) => a };
            pcls[i] = self.piece_class(p);
            rg[i] = self.range_of(p);
            let j = match tile_index(at).and_then(|t| tpos.get(&t)) { None => { kind[i] = K_TOKEN; rows[i] = Row::Fix(p["uid"].clone(), at.to_string(), pdir(p).to_string()); continue; } Some(&j) => j };
            kind[i] = K_FIELD; rows[i] = Row::Op(p["uid"].clone());
            let tc = dmap[j].1;
            let legal = match pcls[i] { C_MELEE => tc == T_MELEE, C_HIGH => tc == T_RANGED, _ => true };
            if !legal { pcls[i] = C_ANY; }
            ys[i] = j as i32;
            ds[i] = di(pdir(p)).unwrap_or(1) as i32;
        }
        let mut fsl: Vec<usize> = (0..sn).filter(|&i| kind[i] == K_FIELD).collect();
        if fsl.is_empty() { return Err("no operator on the board".into()); }
        let tiles: Vec<i32> = dmap.iter().map(|x| x.0).collect();
        let tcls: Vec<u8> = dmap.iter().map(|x| x.1).collect();
        let nt = tiles.len();
        let p_n = fsl.len();
        let u2s: HashMap<i64, usize> = pieces.iter().enumerate().filter_map(|(i, p)| p.get("uid").and_then(|u| u.as_i64()).map(|u| (u, i))).collect();
        let fq = |slot: usize| fsl.iter().position(|&x| x == slot);
        let (mut xm, mut prio, mut pinned): (Option<Vec<bool>>, Vec<bool>, Vec<bool>) = (None, vec![false; p_n], vec![false; p_n]);
        for (ti, own, how) in (if sm_on { vec![] } else { self.token_owners(pieces_all) }) {
            if own.is_empty() { continue; }
            if how == 3 {
                for o in own { if let Some(q) = pieces_all[o].get("uid").and_then(|u| u.as_i64()).and_then(|u| u2s.get(&u)).and_then(|&s| fq(s)) { pinned[q] = true; } }
                continue;
            }
            let o = &pieces_all[own[0]];
            let q = match o.get("uid").and_then(|u| u.as_i64()).and_then(|u| u2s.get(&u)).and_then(|&s| fq(s)) { Some(q) => q, None => continue };
            prio[q] = true;
            let x = xm.get_or_insert_with(|| vec![true; p_n * nt * 4]);
            let t = &pieces_all[ti];
            let (tr, tc) = rc_of(at_of(t).unwrap()).unwrap_or((-99, -99));
            let tid = pstr(t, "id").unwrap_or("");
            let inside = self.tok_inside.contains(tid);
            for j in 0..nt {
                let (r, c) = (tiles[j].div_euclid(NC), tiles[j].rem_euclid(NC));
                for d in 0..4 {
                    if self.owner_cells(pstr(o, "id").unwrap_or(""), tid, r, c, DIRS[d]).contains(&(tr, tc)) != inside { x[(q * nt + j) * 4 + d] = false; }
                }
            }
        }
        // Resolve paths in field coordinates first. Co-op leader requests carry a side;
        // invert Battle::board_tile for the local deploy grid and attack ranges.
        // Mirroring takes precedence over colOffset. Untagged solo inputs stay unchanged.
        let side = pstr(s, "side").filter(|_| truthy(s.get("boss")));
        let offset = num("colOffset") as i32;
        let mut m = vec![[0f32; 3]; G + 1];
        for r in s["wave"].get("routes").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            if !truthy(Some(&r)) || r.as_object().map(|o| o.is_empty()).unwrap_or(false) { continue; }
            let tl = self.route_tiles(stage_s, &r)?;
            let l = (tl.len() as i64 - 1).max(1) as f64;
            let fly = pstr(&r, "m") == Some("FLY");
            for (k, &(a, b)) in tl.iter().enumerate() {
                if !(0..NR).contains(&a) || !(0..NC).contains(&b) { continue; }
                let (a, b) = match side {
                    Some("R") => (a - crate::sim::BOSS_ROW_OFFSET, crate::sim::COLS - 1 - b),
                    Some("L") => (a - crate::sim::BOSS_ROW_OFFSET, b.saturating_sub(offset)),
                    _ => (a, b),
                };
                if !(0..NR).contains(&a) || !(0..NC).contains(&b) { continue; }
                let i = (a * NC + b) as usize;
                if fly { m[i][2] += 1.0; } else { m[i][0] += 1.0; let v = k as f64 / l; if v > m[i][1] as f64 { m[i][1] = v as f32; } }
            }
        }
        for row in m.iter_mut() { for v in row.iter_mut() { *v = half::f16::from_f32(*v).to_f32(); } }
        // layer potential (lpfeat.state_table): the fielded pieces as layerpot.ops_from_state reads them
        let (lpv, lpk) = match &self.lp {
            None => (vec![], vec![]),
            Some(lt) => {
                let units: Vec<crate::lpfeat::LpUnit> = fsl.iter().map(|&i| {
                    let p = &pieces[i];
                    crate::lpfeat::LpUnit { form: pstr(p, "id").unwrap_or("").to_string(), t: p.get("t").and_then(|x| x.as_f64()).filter(|x| *x != 0.0),
                        items: strs(p.get("it").unwrap_or(&Value::Null)), rec_bonds: self.rec_of(p).map(|r| strs(r.get("bonds").unwrap_or(&Value::Null))) }
                }).collect();
                let round = if truthy(s.get("round")) { s["round"].as_f64().unwrap_or(1.0) as i64 } else { 1 };
                let kind = if truthy(s.get("hidden")) { "hidden" } else if truthy(s.get("boss")) { "final" } else { "normal" };
                let (v, hk) = crate::lpfeat::pair_table(lt, &units, s.get("bonds"), round, kind);
                (crate::lpfeat::scaled(&v, &hk), hk)
            }
        };
        // the summon slots follow the operators
        let (mut lpv, mut lpk) = (lpv, lpk);
        let nop = fsl.len();
        let pt = nop + ssl.len();
        let (mut late, mut sm_own, mut sm_rule, mut sm_grid) = (vec![false; pt], vec![-1i32; pt], vec![0u8; pt], vec![vec![]; pt]);
        if sm_on {
            for (k, &(_, ci)) in ssl.iter().enumerate() {
                let q = nop + k;
                let c = &cps[ci];
                late[q] = true;
                let os = c.own.as_i64().and_then(|u| u2s.get(&u)).and_then(|&sl| fsl[..nop].iter().position(|&x| x == sl)).ok_or("error summoner without a slot")?;
                sm_own[q] = os as i32;
                sm_rule[q] = if self.tok_inside.contains(&c.id) { 1 } else if self.tok_outside.contains(&c.id) { 2 } else { 0 };
                if sm_rule[q] != 0 {
                    let mut g: Vec<(i32, i32)> = if c.id == self.adj_token { vec![(0, 1), (1, 0), (0, -1), (-1, 0)] } else { self.tab_chess.get(&id_of_uid(&c.own)).map(|x| x.owner.clone()).unwrap_or_default() };
                    g.truncate(KO);
                    sm_grid[q] = g;
                }
            }
            fsl.extend(ssl.iter().map(|x| x.0));
            prio = vec![false; pt]; pinned = vec![false; pt];
            if !lpk.is_empty() {   // the pair table of the operators; a summon holds and receives nothing
                let mut v2 = vec![0f32; pt * pt];
                for h in 0..nop { for w in 0..nop { v2[h * pt + w] = lpv[h * nop + w]; } }
                lpv = v2; lpk.resize(pt, 0);
            }
        }
        Ok(Feats { sn, sid, sf, kind, pcls, rg, tok, tokd, ys, ds, gl, ecnt, stage, bossid, tiles, tcls, route: m, fsl, xm, prio, pinned, lpv, lpk,
            sm_on, pieces: enc.clone(), late, sm_own, sm_rule, sm_grid, smid, rows })
    }
}

/// the 8 cells around a tile in layerpot GRIDS x-4 order (without the centre): lpfeat.O8
const O8: [(i32, i32); 8] = [(-1, -1), (-1, 0), (-1, 1), (0, -1), (0, 1), (1, -1), (1, 0), (1, 1)];

/// model.geometry: per fielded piece, deploy tile and facing [P][NT][4][GEO], the route its range covers
fn geometry(f: &Feats) -> Vec<f32> {
    let nt = f.tiles.len();
    let mut geo = vec![0f32; f.fsl.len() * nt * 4 * GEO];
    for (p, &s) in f.fsl.iter().enumerate() {
        let off = &f.rg[s];
        let n = off.len();
        for j in 0..nt {
            let (tr, tc) = (f.tiles[j] / NC, f.tiles[j] % NC);
            let sv = f.route[f.tiles[j] as usize];
            for d in 0..4 {
                let (mut cov_g, mut wsum, mut prog, mut cov_f) = (0f32, 0f32, 0f32, 0f32);
                for &(dr, dc) in off {
                    let (a, b) = match d { 0 => (dc, -dr), 1 => (dr, dc), 2 => (-dc, dr), _ => (-dr, -dc) };
                    let (rr, cc) = (tr + a, tc + b);
                    if !(0..NR).contains(&rr) || !(0..NC).contains(&cc) { continue; }
                    let v = f.route[(rr * NC + cc) as usize];
                    if v[0] > 0.0 { cov_g += 1.0; }
                    wsum += v[0];
                    if v[1] > prog { prog = v[1]; }
                    if v[2] > 0.0 { cov_f += 1.0; }
                }
                let g = &mut geo[((p * nt + j) * 4 + d) * GEO..((p * nt + j) * 4 + d + 1) * GEO];
                g.copy_from_slice(&[cov_g / 8.0, wsum / 16.0, prog, cov_f / 8.0, if sv[0] > 0.0 { 1.0 } else { 0.0 }, sv[1], n as f32 / 20.0]);
            }
        }
    }
    geo
}

// ---------------------------------------------------------------------------------------------------------------
// plans (online.plan_of / plan_legal, serve_gen start_of / plan_sig)

/// str() of a uid (a JSON number)
fn vstr(v: &Value) -> String { match v { Value::Number(n) => n.to_string(), Value::String(s) => s.clone(), other => other.to_string() } }
fn uid_str(p: &Value) -> String { p.get("uid").map(vstr).unwrap_or_else(|| "None".into()) }
fn sig(plan: &[Value]) -> String {
    let mut v: Vec<String> = plan.iter().map(|e| format!("{}@{}:{}", vstr(&e[0]), e[1].as_str().unwrap_or(""), e[2].as_str().unwrap_or(""))).collect();
    v.sort();
    v.join(" ")
}
fn start_of(s: &Value) -> Vec<Value> {
    s["pieces"].as_array().map(|a| a.iter().filter(|p| at_of(p).is_some()).map(|p| json!([p["uid"], at_of(p).unwrap(), pdir(p)])).collect()).unwrap_or_default()
}

impl Tab {
    /// online.plan_of: None when an operator was left unplaced
    fn plan_of(&self, s: &Value, f: &Feats, cur_t: &[i32], cur_d: &[i32]) -> Option<Vec<Value>> {
        let mut plan = vec![];
        if f.sm_on {   // online.plan_of with rows: the fixed pieces and the operators in slot order, then the summons fielded
            let mut late = vec![];
            for (i, r) in f.rows.iter().enumerate() {
                let (u, op) = match r { Row::None => continue, Row::Fix(u, at, d) => { plan.push(json!([u, at, d])); continue; } Row::Op(u) => (u, true), Row::Sm(u) => (u, false) };
                if cur_t[i] < 0 { if op { return None; } continue; }
                let row = json!([u, tile_key(f.tiles[cur_t[i] as usize]), DIRS[cur_d[i] as usize]]);
                if op { plan.push(row); } else { late.push(row); }
            }
            plan.extend(late);
            return Some(plan);
        }
        for (i, p) in s["pieces"].as_array()?.iter().enumerate() {
            let at = match at_of(p) { Some(a) => a, None => continue };
            if i >= T || f.kind[i] != K_FIELD { plan.push(json!([p["uid"], at, pdir(p)])); continue; }
            if cur_t[i] < 0 { return None; }
            plan.push(json!([p["uid"], tile_key(f.tiles[cur_t[i] as usize]), DIRS[cur_d[i] as usize]]));
        }
        Some(plan)
    }
    /// online.plan_legal: None when the plan passes the evaluator's checks (but the 指令 marks), else the reason
    /// online._plan_legal_sm: a state with "summons" — the operators exactly once; a board summon at most once, a stack at most
    /// once per copy, each where its class and its summoner's range (at the summoner's planned place) allow
    fn plan_legal_sm(&self, s: &Value, plan: &[Value]) -> Option<String> {
        let pieces = s["pieces"].as_array()?;
        let board: Vec<(String, &Value)> = pieces.iter().filter(|p| at_of(p).is_some()).map(|p| (uid_str(p), p)).collect();
        let bget = |u: &str| board.iter().rev().find(|x| x.0 == u).map(|x| x.1);
        let dm: HashMap<String, String> = s["deployMap"].as_array()?.iter().filter_map(|e| Some((e[0].as_str()?.to_string(), e[1].as_str()?.to_string()))).collect();
        let ops: Vec<&String> = board.iter().filter(|x| !is_kind(x.1)).map(|x| &x.0).collect();
        let sm: Vec<(String, &Value)> = s["summons"].as_array()?.iter().map(|m| (m.get("uid").map(vstr).unwrap_or_default(), m)).collect();
        let sget = |u: &str| sm.iter().rev().find(|x| x.0 == u).map(|x| x.1);
        let own_of = |u: &str| sget(u).and_then(|m| m.get("own")).map(vstr).unwrap_or_else(|| "None".into());
        let (mut used, mut occ): (Vec<(String, usize)>, Vec<String>) = (vec![], vec![]);
        let mut wh: Vec<(String, String, String)> = vec![];
        for e in plan {
            let u = vstr(&e[0]);
            let (k, d) = (e[1].as_str().unwrap_or("").to_string(), e[2].as_str().unwrap_or("").to_string());
            let on = bget(&u).is_some();
            if !on && sget(&u).map(|m| at_of(m).is_some()).unwrap_or(true) { return Some(format!("{} not on the board", u)); }
            let n = used.iter().find(|x| x.0 == u).map(|x| x.1).unwrap_or(0);
            if on && n > 0 { return Some(format!("{} twice", u)); }
            if !on {
                let m = sget(&u).unwrap();
                if !ops.contains(&&own_of(&u)) { return Some(format!("summon {} has no summoner on the board", u)); }
                if m.get("sim") == Some(&Value::Bool(false)) { return Some(format!("summon {} cannot be fielded (no battle kit)", u)); }
                let cnt = m.get("n").and_then(|x| x.as_f64()).filter(|x| *x != 0.0).unwrap_or(1.0) as usize;
                if n >= cnt { return Some(format!("summon stack {} has {} copies", u, cnt)); }
            }
            if occ.contains(&k) { return Some(format!("{} taken twice", k)); }
            if di(&d).is_none() { return Some(format!("bad dir {}", d)); }
            match used.iter_mut().find(|x| x.0 == u) { Some(x) => x.1 += 1, None => used.push((u.clone(), 1)) }
            occ.push(k.clone());
            if on { wh.retain(|x| x.0 != u); wh.push((u, k, d)); }
        }
        for (u, p) in &board {
            if used.iter().any(|x| &x.0 == u) { continue; }
            if pstr(p, "kind") == Some("token") && ops.contains(&&own_of(u)) { continue; }
            return Some("missing pieces".into());
        }
        for e in plan {
            let u = vstr(&e[0]);
            let k = e[1].as_str().unwrap_or("");
            let tok = json!({ "id": sget(&u).and_then(|m| pstr(m, "id")).unwrap_or(""), "kind": "token" });
            let p = bget(&u).unwrap_or(&tok);
            if is_kind(p) && pstr(p, "kind") != Some("token") { continue; }
            let pl = self.piece_place(p);
            let t = match dm.get(k) { None => return Some(format!("{} off the deploy map at {}", u, k)), Some(t) => t };
            if pl == "melee" && t != "melee" { return Some(format!("{} melee on {}", u, k)); }
            if pl == "high" && t == "melee" { return Some(format!("{} high on {}", u, k)); }
            if pstr(p, "kind") != Some("token") { continue; }
            let tid = pstr(p, "id").unwrap_or("");
            let own = own_of(&u);
            let (inside, outside) = (self.tok_inside.contains(tid), self.tok_outside.contains(tid));
            let w = match wh.iter().find(|x| x.0 == own) { Some(w) if inside || outside => w, _ => continue };
            let ((r, c), (tr, tc)) = (rc_of(&w.1)?, rc_of(k)?);
            let oid = bget(&own).and_then(|o| pstr(o, "id")).unwrap_or("");
            if self.owner_cells(oid, tid, r, c, &w.2).contains(&(tr, tc)) != inside { return Some(format!("summon {} out of its owner's range rule", u)); }
        }
        None
    }
    fn plan_legal(&self, s: &Value, plan: &[Value]) -> Option<String> {
        if s.get("summons").map(|x| !x.is_null()).unwrap_or(false) { return self.plan_legal_sm(s, plan); }
        let pieces = s["pieces"].as_array()?;
        let by: Vec<(String, usize)> = pieces.iter().enumerate().filter(|(_, p)| at_of(p).is_some()).map(|(i, p)| (uid_str(p), i)).collect();
        let byi = |u: &str| by.iter().rev().find(|x| x.0 == u).map(|x| x.1);
        let dm: HashMap<String, String> = s["deployMap"].as_array()?.iter().filter_map(|e| Some((e[0].as_str()?.to_string(), e[1].as_str()?.to_string()))).collect();
        let (mut seen, mut occ): (Vec<String>, Vec<String>) = (vec![], vec![]);
        let mut wh: Vec<(String, String, String)> = vec![];
        for e in plan {
            let u = vstr(&e[0]);
            let (k, d) = (e[1].as_str().unwrap_or("").to_string(), e[2].as_str().unwrap_or("").to_string());
            if byi(&u).is_none() { return Some(format!("{} not on the board", u)); }
            if seen.contains(&u) { return Some(format!("{} twice", u)); }
            if occ.contains(&k) { return Some(format!("{} taken twice", k)); }
            if di(&d).is_none() { return Some(format!("bad dir {}", d)); }
            seen.push(u.clone()); occ.push(k.clone());
            wh.retain(|x| x.0 != u);
            wh.push((u, k, d));
        }
        let mut su: Vec<&String> = seen.iter().collect(); su.sort(); su.dedup();
        let mut bu: Vec<&String> = by.iter().map(|x| &x.0).collect(); bu.sort(); bu.dedup();
        if su != bu { return Some("missing pieces".into()); }
        for (u, k, _) in &wh {
            let p = &pieces[byi(u).unwrap()];
            if is_kind(p) && pstr(p, "kind") != Some("token") { continue; }
            let pl = self.piece_place(p);
            let t = match dm.get(k) { None => return Some(format!("{} off the deploy map at {}", u, k)), Some(t) => t };
            if pl == "melee" && t != "melee" { return Some(format!("{} melee on {}", u, k)); }
            if pl == "high" && t == "melee" { return Some(format!("{} high on {}", u, k)); }
        }
        let where_ = |p: &Value| -> Option<(i32, i32, String)> { let u = uid_str(p); let w = wh.iter().find(|x| x.0 == u)?; let (r, c) = rc_of(&w.1)?; Some((r, c, w.2.clone())) };
        for (ti, own, how) in self.token_owners(pieces) {
            if how == 0 { continue; }
            let t = &pieces[ti];
            let tid = pstr(t, "id").unwrap_or("");
            let (tr, tc, _) = where_(t)?;
            let inside = self.tok_inside.contains(tid);
            let ok_any = own.iter().any(|&o| { let op = &pieces[o]; match where_(op) { Some((r, c, d)) => self.owner_cells(pstr(op, "id").unwrap_or(""), tid, r, c, &d).contains(&(tr, tc)) == inside, None => false } });
            if !ok_any { return Some(format!("summon {} out of its owner's range rule", uid_str(t))); }
        }
        None
    }
}

// ---------------------------------------------------------------------------------------------------------------
// placement by a network of the caller

/// What model.forward reads, for one state: `ints` and `floats` hold (name, shape, values). Slots are padded to T; the fielded
/// ones are listed in `fsl` (P). `tiles` are the NT deploy tiles as board cells (G of them, and one off the board).
pub struct Inputs { pub ints: Vec<(&'static str, Vec<usize>, Vec<i64>)>, pub floats: Vec<(&'static str, Vec<usize>, Vec<f32>)> }

/// the tables behind a generator's inputs and the checks of its layouts, without its weights
pub struct Placement { tab: Tab, version: String }

impl Placement {
    /// `tab`: the `tab` object of an export_gen_rs.py bundle's header
    pub fn read(tab: &Value) -> Result<Placement, String> {
        Ok(Placement { tab: Tab::read(tab, true, true)?, version: tab["version"].as_str().unwrap_or("?").to_string() })
    }
    fn inputs(&self, f: &Feats) -> Inputs {
        let (p, nt) = (f.fsl.len(), f.tiles.len());
        let pad = |v: Vec<i64>, x: i64| { let mut v = v; v.resize(T, x); v };
        let (cur_t, cur_d) = f.start();
        let wide = |v: &[i32]| v.iter().map(|&x| x as i64).collect::<Vec<_>>();
        let bytes = |v: &[u8]| v.iter().map(|&x| x as i64).collect::<Vec<_>>();
        let index = |v: &[usize]| v.iter().map(|&x| x as i64).collect::<Vec<_>>();
        let mut sf = f.sf.clone();
        sf.resize(T * sf.len() / f.sn, 0.0);
        let terrain = self.tab.terrain.get(f.stage).map(|r| bytes(r)).unwrap_or_else(|| vec![0; G + 1]);
        Inputs {
            ints: vec![("sid", vec![T], pad(index(&f.sid), 0)), ("kind", vec![T], pad(bytes(&f.kind), K_PAD as i64)), ("pcls", vec![T], pad(bytes(&f.pcls), C_ANY as i64)),
                ("smask", vec![T], pad(vec![1; f.sn], 0)), ("cur_t", vec![T], pad(wide(&cur_t), -1)), ("cur_d", vec![T], pad(wide(&cur_d), 0)),
                ("stage", vec![], vec![f.stage.min(15) as i64]), ("bossid", vec![], vec![f.bossid.min(19) as i64]), ("terrain", vec![G + 1], terrain),
                ("tiles", vec![nt], wide(&f.tiles)), ("tcls", vec![nt], bytes(&f.tcls)), ("fsl", vec![p], index(&f.fsl)), ("lpk", vec![p], bytes(&f.lpk)),
                ("prio", vec![p], f.prio.iter().map(|&x| x as i64).collect()),
                ("xmask", vec![p, nt, 4], f.xm.as_ref().map(|x| x.iter().map(|&x| x as i64).collect()).unwrap_or_else(|| vec![1; p * nt * 4]))],
            floats: vec![("sf", vec![T, sf.len() / T], sf), ("gl", vec![f.gl.len()], f.gl.clone()), ("ecnt", vec![f.ecnt.len()], f.ecnt.clone()),
                ("route", vec![G + 1, 3], f.route.iter().flatten().copied().collect()), ("geo", vec![p, nt, 4, GEO], geometry(f)), ("lpv", vec![p, p], f.lpv.clone())],
        }
    }
    /// The layout of the pieces on the state's board (teach::state_of): {"plan": [[uid, "row,col", dir]], "changed", "fallback"}.
    /// `decode` gives every slot's deploy-tile index and facing from the inputs. A layout that breaks a rule is replaced by the
    /// board as it stands, with the reason as `fallback`. The summons already standing stay, as in `GenRs::respond` without "summons".
    pub fn respond(&self, s: &Value, decode: &dyn Fn(Inputs) -> Result<(Vec<i32>, Vec<i32>), String>) -> Result<Value, String> {
        let want = crate::version::version();
        if self.version != want { return Err(format!("the placement vocabulary is for {}, this run is {}", self.version, want)); }
        let start = start_of(s);
        let stay = |why: String| json!({ "plan": start, "changed": false, "fallback": why });
        let f = match self.tab.feats(s, false) { Ok(f) => f, Err(why) => return Ok(stay(format!("feats: {}", why))) };
        let (cur_t, cur_d) = decode(self.inputs(&f))?;
        let fits = |v: &[i32], n: usize| v.len() >= f.sn && v.iter().all(|&x| x < n as i32);
        if !fits(&cur_t, f.tiles.len()) || !fits(&cur_d, 4) || cur_d.iter().any(|&d| d < 0) { return Err("the placement network's answer is out of range".into()); }
        Ok(match self.tab.plan_of(s, &f, &cur_t, &cur_d) {
            None => stay("greedy unplaced".into()),
            Some(p) => match self.tab.plan_legal(s, &p) {
                Some(why) => stay(format!("greedy {}", why)),
                None => { let changed = sig(&p) != sig(&start); json!({ "plan": p, "changed": changed, "fallback": null }) }
            },
        })
    }
}

#[cfg(all(test, feature = "native-placement"))]
mod tests {
    use super::native::{Pcg64, expf};
    #[test]
    fn coop_leader_routes_reach_local_native_geometry() {
        use super::{geometry, json, Tab, NC};
        // R14 boss_2 has a walk ending at (2,2) without a mirrored walk.
        // Add a flight on the opposite side to distinguish the two channels.
        let tab = Tab::read(&json!({
            "chess": {}, "tab_chess": {}, "tab_tokens": {}, "adj_token": "",
            "basei": {}, "eki": {}, "ngk": 0, "ne": 0,
            "stages": {"test": {"3,10->2,2": [[3,10], [3,2], [2,2]]}}
        }), false, false).unwrap();
        let mut state = json!({
            "stage": "test", "boss": true, "side": "L", "colOffset": 0,
            "deployMap": [["9,2","melee"]], "pieces": [{"uid":1,"id":"op","at":"9,2"}],
            "wave": {"routes": [
                {"m":"WALK","s":[3,10],"e":[2,2]},
                {"m":"FLY","s":[3,18],"e":[2,18]}
            ]}
        });
        let left = tab.feats(&state, false).unwrap();
        let tile = (9 * NC + 2) as usize;
        assert_eq!(left.route[tile], [1., 1., 0.]);
        assert_eq!(left.route[tile + NC as usize], [1., 0.5, 0.]);
        assert_eq!(&geometry(&left)[3..6], &[0., 1., 1.]);

        state["side"] = json!("R");
        state["colOffset"] = json!(8);
        let right = tab.feats(&state, false).unwrap();
        assert_eq!(left.tiles, right.tiles);
        assert_eq!(right.route[tile], [0., 0., 1.]);
        assert_eq!(&geometry(&right)[3..6], &[0.125, 0., 0.]);

        state["side"] = json!(null);
        let solo = tab.feats(&state, false).unwrap();
        assert_eq!(solo.route[(2 * NC + 2) as usize], [1., 1., 0.]);
        assert_eq!(solo.route[tile], [0.; 3]);
    }
    #[test]
    fn numpy_default_rng() {
        // numpy 2.4: np.random.default_rng(12345).random(4), default_rng(0).random(2), default_rng(889522291).random(2)
        let mut r = Pcg64::new(12345);
        let v: Vec<f64> = (0..4).map(|_| r.next_f64()).collect();
        assert_eq!(v, vec![0.22733602246716966, 0.31675833970975287, 0.7973654573327341, 0.6762546707509746]);
        let mut r = Pcg64::new(0);
        assert_eq!((r.next_f64(), r.next_f64()), (0.6369616873214543, 0.2697867137638703));
    }
    #[test]
    fn expf_close() {
        for i in -2000..2000 {
            let x = i as f32 * 0.0437;
            let a = expf(x);
            let b = (x as f64).exp() as f32;
            assert_eq!(a, b, "{}", x);
        }
        assert_eq!(expf(-1e9), 0.0);
    }
}
