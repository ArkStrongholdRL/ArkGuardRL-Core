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

/// `start`'s "disabled", "stage" and "boss" (a fresh match, before the 自选 are brought)
pub fn setup(g: &mut Game, d: &Data, v: &Value) -> Result<(), String> {
    if let Some(a) = v.get("disabled").and_then(|x| x.as_array()) {
        let mut off = vec![];
        for b in a { let b = b.as_str().and_then(|b| d.bid(b)).ok_or_else(|| format!("start.disabled: unknown bond {}", b))?; if !g.static_inactive_bonds.contains(&b) { off.push(b); } }
        off.sort_by(|a, b| crate::data::js_str_cmp(&d.bond(*a).id, &d.bond(*b).id));
        g.banned_chess = crate::pool::banned_chess_for_bonds(d, &off, &g.static_inactive_bonds);
        g.pool = crate::pool::SharedPool::new(d, &g.banned_chess);
        g.disabled_bonds = off;
    }
    if let Some(x) = v.get("stage").and_then(|x| x.as_str()) {
        if d.rec("stages", x).is_none() { return Err(format!("start.stage: unknown {}", x)); }
        g.stage_id = Some(x.into()); g.setup.stage_id = Some(x.into()); g.deploy_map = None;
    }
    if let Some(x) = v.get("boss").and_then(|x| x.as_str()) {
        if d.rec("bosses", x).is_none() { return Err(format!("start.boss: unknown {}", x)); }
        g.boss_id = Some(x.into()); g.setup.boss_id = Some(x.into());
    }
    Ok(())
}

/// Change the match before round `r` starts, with the game's own acquire / place / equip actions:
///   {"seed", "round" (fresh match only), "clear": true, "lp", "funds", "level", "layers": {bond: n},
///    "diy": [{"id": charId, "tier", "skill"}] (fresh match only: the 自选 brought, instead of the policy's choice),
///    "pieces": [{"id" (a brought 自选 operator by its charId), "golden", "at": "hand" (default) | "field" | [row, col, facing], "items": [id, …]}]}
/// Acquire triggers stay silent, and `layers` is set last. Returns the round to start at.
/// A recorded match's setting (fresh match only): "disabled": [bond, …], "stage", "boss".
/// "mid": true (fresh match only) restores a recorded moment inside round `round`'s prep: the round start runs first (no draft),
/// then `apply_mid` replaces the player's side by the fields above and
///   "shop": {"slots": [{"id", "frozen", "sold"} | null, …], "upgradePrice", "freeRefreshes", "frozen"}, "offer": [id, …] (a pending
///   reward), "items": [id, …] (unequipped), "deploy": the deploy cap at least, "keep": true (no re-layout in this round), "command": {"effectId", "usable"}, "st": {"refreshes", "buys", "sells", "steps"}
pub fn apply_start(g: &mut Game, d: &Data, r: i64, fresh: bool, v: &Value) -> Result<i64, String> {
    let o = v.as_object().ok_or("start: not an object")?;
    if let Some(k) = o.keys().find(|k| !["seed", "round", "clear", "lp", "funds", "level", "layers", "diy", "pieces", "disabled", "stage", "boss", "mid", "shop", "offer", "items", "command", "st", "deploy", "keep"].contains(&k.as_str())) { return Err(format!("start: unknown key {:?}", k)); }
    if let (false, Some(k)) = (fresh, ["diy", "disabled", "stage", "boss", "mid"].iter().find(|k| v.get(**k).is_some())) { return Err(format!("start.{}: only for a fresh match", k)); }
    if !mid(v) {
        for key in ["shop", "offer", "items", "command", "st", "deploy", "keep"] {
            if v.get(key).is_some() { return Err(format!("start.{key}: requires mid=true")); }
        }
    }
    if let Some(s) = v.get("seed").and_then(|x| x.as_u64()) { reseed(g, s as u32); }
    let mut r = r;
    if let Some(n) = v.get("round").and_then(|x| x.as_i64()) {
        if !fresh && n != r { return Err(format!("start.round: the saved state is at round {}", r)); }
        if n < 1 || n > d.boss_round() { return Err(format!("start.round: 1–{}", d.boss_round())); }
        r = n; g.preps_ended = n - 1; g.round = n - 1;
    }
    if mid(v) { return Ok(r); }
    let phase = std::mem::replace(&mut g.phase, Phase::Prep);
    let ready = std::mem::replace(&mut g.ready, false);
    if v.get("clear").and_then(|x| x.as_bool()) == Some(true) {
        clear(g);
    }
    side(g, d, v)?;
    g.phase = phase; g.ready = ready;
    g.recompute();
    Ok(r)
}

/// "keep": the pieces fight round `round` on their recorded tiles (a tile refused is an error)
pub fn keep(v: &Value) -> bool { v.get("keep").and_then(|x| x.as_bool()) == Some(true) }
pub fn mid(v: &Value) -> bool { v.get("mid").and_then(|x| x.as_bool()) == Some(true) }

fn clear(g: &mut Game) {
    for uid in g.all_chess() { let _ = g.sell(uid); }
    g.offers.clear(); g.hand = Default::default(); g.temp = vec![None; TEMP_SIZE]; g.temp_due.clear();
    g.board = Board::default(); g.econ_links.clear(); g.layers.clear();
    g.recompute();
}

/// "mid": the recorded moment, once the round's prep has begun. Returns (refreshes, buys, sells, steps) of the prep so far.
pub fn apply_mid(g: &mut Game, d: &Data, v: &Value) -> Result<[i64; 4], String> {
    clear(g);
    if let Some(n) = v.get("deploy").and_then(|x| x.as_i64()) { g.deploy_cap_min = g.deploy_cap_min.max(n); }
    side(g, d, v)?;
    for it in v.get("items").and_then(|x| x.as_array()).into_iter().flatten() {
        let ii = it.as_str().and_then(|s| d.iid(s)).ok_or_else(|| format!("start.items: unknown {}", it))?;
        g.acquire_item(ii, "start", true, true, false, false).ok_or_else(|| format!("start.items: {} cannot be gained", it))?;
    }
    let (chess, items) = d.shop_slots(g.shop.level);
    g.shop.layout = Some((chess as usize, items as usize));
    let piece = |x: &Value| -> Result<(Kind, u16, f64), String> {
        let id = x.as_str().unwrap_or("");
        let own = || g.diy.as_ref().and_then(|s| s.roster.iter().find(|p| s.cand(p).char_id == id).map(|p| p.base));
        if let Some(c) = d.cid(id).or_else(own) { return Ok((Kind::Chess, c, d.ch(c).price.unwrap_or(0.0))); }
        d.iid(id).map(|i| (Kind::Item, i, d.it(i).price.unwrap_or(0.0))).ok_or_else(|| format!("start: unknown piece {}", x))
    };
    if let Some(sh) = v.get("shop") {
        let mut slots = vec![];
        for x in sh.get("slots").and_then(|x| x.as_array()).into_iter().flatten() {
            if x.is_null() { slots.push(None); continue; }
            let (kind, id, price) = piece(x.get("id").unwrap_or(&Value::Null))?;
            let flag = |k: &str| x.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
            slots.push(Some(Slot { kind, id, base_price: num(x, "basePrice").unwrap_or(price), frozen: flag("frozen"), sold: flag("sold") }));
        }
        if slots.len() > (chess + items) as usize {
            return Err(format!("start.shop: too many slots for level {}", g.shop.level));
        }
        slots.resize((chess + items) as usize, None);
        g.shop.slots = slots;
        g.shop.frozen = sh.get("frozen").and_then(|x| x.as_bool()).unwrap_or(false);
        g.shop.free_refreshes = sh.get("freeRefreshes").and_then(|x| x.as_i64()).unwrap_or(0);
        if let Some(x) = num(sh, "upgradePrice") { g.shop.upgrade_price = x; }
    }
    if let Some(a) = v.get("offer").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let slots = a.iter().map(|x| piece(x).map(|(kind, id, _)| OfferSlot {
            kind, id, price: 0.0, sold: false,
        })).collect::<Result<Vec<_>, _>>()?;
        g.offers.push(Offer {
            tier: None, source: "start".into(), label: None, slots,
            picks: None, taken: 0, due: g.preps_ended,
        });
    }
    g.recompute();
    if let Some(c) = v.get("command") { restore_command(g, c)?; }
    let n = |k: &str| v.get("st").and_then(|s| s.get(k)).and_then(Value::as_i64).unwrap_or(0).max(0);
    g.rc = RoundStats {
        refreshes: n("refreshes"), buys: n("buys"), sells: n("sells"),
        spent: n("spent") as f64, gained_chess: n("gainedChess"), arts: n("arts"),
        ..Default::default()
    };
    Ok([g.rc.refreshes, g.rc.buys, g.rc.sells, n("steps")])
}

// A greyed-out button may just mean insufficient funds. Keep that restriction
// dynamic and never disable unrelated skills on subsequent rounds.
fn restore_command(g: &mut Game, c: &Value) -> Result<(), String> {
    if let Some(id) = c.get("effectId").and_then(Value::as_str) {
        let skill = g.skill_row(id).ok_or_else(|| format!("start.command: unknown effect {id}"))?;
        g.activate_command_effect(skill);
        let cmd = g.command.as_mut().ok_or("start.command: no commander")?;
        cmd.swapped = !g.d.rec("bands", &cmd.band_id).and_then(|b| b["skills"].as_array())
            .is_some_and(|chain| chain.iter().any(|s| s["effectId"] == id));
        g.command_drafts.clear();
    }
    let Some(skill) = g.command_skill() else { return Ok(()) };
    let cmd = g.command.as_mut().unwrap();
    let index = cmd.records.iter().position(|r| Some(&r.effect_id) == cmd.current_effect_id.as_ref())
        .ok_or("start.command: missing skill record")?;
    let r = &mut cmd.records[index];
    r.round = g.round;
    r.current_cost = num(c, "currentCost").or_else(|| num(c, "cost")).unwrap_or(r.current_cost);
    let reason = c.get("reason").and_then(Value::as_str);
    let cooldown = c.get("cooldown").and_then(Value::as_i64)
        .unwrap_or(i64::from(reason == Some("cooldown")));
    r.ready_round = g.round.saturating_add(cooldown.max(0));
    let limit = skill["availCount"].as_i64().unwrap_or(0).max(0);
    if let Some(left) = c.get("usesLeft").and_then(Value::as_i64).or_else(|| (reason == Some("exhausted")).then_some(0)) {
        let used = limit - left.clamp(0, limit);
        match skill["availType"].as_str() {
            Some("ALL_LIMIT") => r.total_used = used,
            Some("ROUND_RESET") => r.used = used,
            _ => {}
        }
    }
    if c.get("usable").and_then(Value::as_bool) == Some(false)
        && reason.is_none() && g.command_reason(skill).is_none() {
        g.command.as_mut().unwrap().records[index].ready_round = g.round + 1;
    }
    Ok(())
}

/// level, pieces, layers, funds, LP
fn side(g: &mut Game, d: &Data, v: &Value) -> Result<(), String> {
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
            // a recorded tile may be closed on this field (leader rounds): any other then
            Some(x) if x.is_array() && mid(v) && !keep(v) => if field(g, uid, x).is_err() { field(g, uid, &Value::Null).map_err(at)? },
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
    g.recompute();
    Ok(())
}
