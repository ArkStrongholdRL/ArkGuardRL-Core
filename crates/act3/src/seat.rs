//! ArkGuardRL: a match driven from outside (crates/act3-python). `run_game_seat` hands every decision with more than one
//! candidate to a `Seat`, shows it the loop's state at each round start, and can start from such a state and / or from an
//! edited lineup (`apply_start`).
use crate::data::Data;
use crate::econ::cands::Cand;
use crate::econ::tokens::Toks;
use crate::env::RoundState;
use crate::game::*;
use crate::rng::{derive_seed, Rng};
use serde_json::Value;

pub trait Seat<'d> {
    /// the chosen candidate's index
    fn choose(&mut self, g: &Game<'d>, phase: &str, tok: Toks, cands: &[Cand]) -> usize;
    /// before anything of the round has run (after `start` was applied)
    fn round_start(&mut self, s: RoundState<'d>);
}

/// where a match begins when it is not a fresh one
pub struct From<'d> { pub state: Option<RoundState<'d>>, pub start: Option<Value> }

/// a RoundState that may cross threads
pub struct SendState(RoundState<'static>);
// SAFETY: as serve::SendGame: the only non-Send field of a Game is its field-model cache (an Rc), emptied by `of` on the
// thread that owns the state and by `get` before a clone leaves. The rest is owned data or &'static Data.
unsafe impl Send for SendState {}
impl SendState {
    pub fn of(mut s: RoundState<'static>) -> SendState { *s.g.fm_cache.get_mut() = None; SendState(s) }
    pub fn get(&self) -> RoundState<'static> { self.0.clone() }
    pub fn round(&self) -> i64 { self.0.r }
}

fn num(v: &Value, k: &str) -> Option<f64> { v.get(k).and_then(|x| x.as_f64()) }

/// The match's future draws (shop, drafts, grants, battles) from another seed; map, leaders, waves and bans stay.
pub fn reseed(g: &mut Game, seed: u32) {
    let seed = if seed == 0 { 1 } else { seed };
    g.seed = seed;
    let mk = |n: &str| Rng::new(derive_seed(seed, n));
    g.rng_shop = mk("shop"); g.rng_waves = mk("waves"); g.rng_draft = mk("draft"); g.rng_bots = mk("bots"); g.rng_meta = mk("meta");
}

fn field(g: &mut Game, uid: u32, at: &Value) -> Result<(), String> {
    if let Some(a) = at.as_array() {
        let n = |i: usize| a.get(i).and_then(|x| x.as_i64()).map(|x| x as i32).ok_or_else(|| "at: expected [row, column, facing?]".to_string());
        let dir = a.get(2).and_then(|x| x.as_str()).and_then(Dir::parse).unwrap_or(Dir::Right);
        return g.move_to_board(uid, n(0)?, n(1)?, dir).map_err(|e| format!("tile {}: {}", at, e));
    }
    for r in FIELD_R0..=FIELD_R1 { for c in FIELD_C0..=FIELD_C1 {
        if !g.board.has((r, c)) && g.move_to_board(uid, r, c, Dir::Right).is_ok() { return Ok(()); }
    } }
    Err(format!("no tile takes it (deployed {} of {})", g.deploy_count(), g.deploy_cap()))
}

/// Change the match before round `r` starts, with the game's own acquire / place / equip actions:
///   {"seed", "round" (fresh match only), "clear": true, "lp", "funds", "level", "layers": {bond: n},
///    "diy": [{"id": charId, "tier", "skill"}] (fresh match only: the 自选 brought, instead of the policy's choice),
///    "pieces": [{"id" (a brought 自选 operator by its charId), "golden", "at": "hand" (default) | "field" | [row, col, facing], "items": [id, …]}]}
/// Acquire triggers stay silent, and `layers` is set last. Returns the round to start at.
pub fn apply_start(g: &mut Game, d: &Data, r: i64, fresh: bool, v: &Value) -> Result<i64, String> {
    let o = v.as_object().ok_or("start: not an object")?;
    if let Some(k) = o.keys().find(|k| !["seed", "round", "clear", "lp", "funds", "level", "layers", "diy", "pieces"].contains(&k.as_str())) { return Err(format!("start: unknown key {:?}", k)); }
    if !fresh && v.get("diy").is_some() { return Err("start.diy: only for a fresh match".into()); }
    if let Some(s) = v.get("seed").and_then(|x| x.as_u64()) { reseed(g, s as u32); }
    let mut r = r;
    if let Some(n) = v.get("round").and_then(|x| x.as_i64()) {
        if !fresh && n != r { return Err(format!("start.round: the saved state is at round {}", r)); }
        if n < 1 || n > d.boss_round() { return Err(format!("start.round: 1–{}", d.boss_round())); }
        r = n; g.preps_ended = n - 1; g.round = n - 1;
    }
    let phase = std::mem::replace(&mut g.phase, Phase::Prep);
    let ready = std::mem::replace(&mut g.ready, false);
    if v.get("clear").and_then(|x| x.as_bool()) == Some(true) {
        for uid in g.all_chess() { let _ = g.sell(uid); }
        g.offers.clear(); g.hand = Default::default(); g.temp = vec![None; g.temp.len().min(TEMP_SIZE).max(TEMP_SIZE)]; g.temp_due.clear();
        g.board = Board::default(); g.econ_links.clear(); g.layers.clear();
        g.recompute();
    }
    if let Some(l) = v.get("level").and_then(|x| x.as_i64()) {
        if l < 1 || l > d.max_shop_level() { return Err(format!("start.level: 1–{}", d.max_shop_level())); }
        g.shop.level = l; g.shop.upgrade_price = d.upgrade_base(l).unwrap_or(0.0);
    }
    for (i, p) in v.get("pieces").and_then(|x| x.as_array()).into_iter().flatten().enumerate() {
        let id = p.get("id").and_then(|x| x.as_str()).unwrap_or("");
        let at = |e: String| format!("start.pieces[{}] {}: {}", i, id, e);
        let brought = || g.diy.as_ref().and_then(|s| s.roster.iter().find(|p| s.cand(p).char_id == id).map(|p| p.base));
        let c = d.cid(id).or_else(brought).ok_or_else(|| at("unknown piece, or a 自选 operator not in start.diy".into()))?;
        let c = if p.get("golden").and_then(|x| x.as_bool()) == Some(true) { d.golden_chess(d.base_chess(c)).ok_or_else(|| at("no elite form".into()))? } else { c };
        let uid = g.acquire_chess(c, "start", true, true).ok_or_else(|| at("cannot be gained in this match (disabled or an unpicked 自选 slot)".into()))?;
        match p.get("at") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s == "hand" => {}
            Some(x) if x == "field" || x.is_array() => field(g, uid, x).map_err(at)?,
            Some(x) => return Err(at(format!("at: {}", x))),
        }
        for it in p.get("items").and_then(|x| x.as_array()).into_iter().flatten() {
            let ii = it.as_str().and_then(|s| d.iid(s)).ok_or_else(|| at(format!("unknown item {}", it)))?;
            let iu = g.acquire_item(ii, "start", true, false, false, false).ok_or_else(|| at(format!("item {} cannot be gained", it)))?;
            g.equip(iu, uid).map_err(|e| at(format!("item {}: {}", it, e)))?;
        }
    }
    if let Some(l) = v.get("layers").and_then(|x| x.as_object()) {
        for (b, n) in l { let b = d.bid(b).ok_or_else(|| format!("start.layers: unknown bond {}", b))?; g.set_layers(b, n.as_f64().unwrap_or(0.0)); }
    }
    if let Some(x) = num(v, "funds") { g.funds = x; }
    if let Some(x) = num(v, "lp") { g.lp = x; }
    g.phase = phase; g.ready = ready;
    g.recompute();
    Ok(r)
}
