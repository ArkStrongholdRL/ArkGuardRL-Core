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
    /// Optional short rollout, ending after the following PrepStart hook.
    fn max_rounds(&self) -> Option<usize> { None }
    /// Optional second decision, after the built-in layout and before the prep ends.
    fn placement(&mut self, _boss: bool) -> Option<&mut dyn crate::placement::PlacementProvider> { None }

    /// A replacement battle seed for the field about to be fought, asked once per fight.
    fn battle_seed(&mut self) -> Option<u32> { None }

    /// the chosen candidate's index
    fn choose(&mut self, g: &Game<'d>, phase: &str, tok: Toks, cands: &[Cand]) -> usize;
    /// Replay origin for this round. An imported prep starts after its recorded state was applied.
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

/// Match settings before the 自选 are brought. Only the hidden core can change on resume.
pub fn setup(g: &mut Game, d: &Data, v: &Value) -> Result<(), String> {
    if let Some(a) = v.get("disabled").and_then(|x| x.as_array()) {
        let mut off = vec![];
        for b in a { let b = b.as_str().and_then(|b| d.bid(b)).ok_or_else(|| format!("start.disabled: unknown bond {}", b))?; if !g.static_inactive_bonds.contains(&b) { off.push(b); } }
        off.sort_by(|a, b| crate::data::js_str_cmp(&d.bond(*a).id, &d.bond(*b).id));
        off.dedup();
        // An explicit ban list replaces the briefing draw. The selected group also feeds core_mask.
        if g.bond_choice.is_some() {
            let (active, banned) = crate::pool::eligible_bonds(d)
                .filter(|&b| d.bond(b).is_core && !g.static_inactive_bonds.contains(&b))
                .partition(|b| !off.contains(b));
            g.bond_choice = Some(([active, banned], Some(0)));
        }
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
    if let Some(hidden) = v.get("hidden") {
        let x = hidden.as_str().ok_or("start.hidden: expected a hidden core ID")?;
        if !d.boss_weights(true).iter().any(|(id, _)| id == x) { return Err(format!("start.hidden: not a hidden core of this mode: {}", x)); }
        // Imported preps skip open_round, so their selected wave is already in the save.
        if Some(g.round) == d.hidden_round() && g.round != d.boss_round() && g.setup.hidden_boss_id.as_deref() != Some(x) {
            g.boss_wave = Some(crate::waves::build_boss_wave(d, &g.setup, g.round, x, true));
        }
        g.setup.hidden_boss_id = Some(x.into());
    }
    Ok(())
}

/// Change the match before round `r` starts, with the game's own acquire / place / equip actions:
///   {"seed", "round" (fresh match only), "clear": true, "lp", "funds", "level", "layers": {bond: n},
///    "diy": [{"id": charId, "tier", "skill"}] (fresh match only: the 自选 brought, instead of the policy's choice),
///    "pieces": [{"id" (a brought 自选 operator by its charId), "golden", "at": "hand" (default) | "field" | [row, col, facing], "items": [id, …]}]}
/// Acquire triggers stay silent, and `layers` is set last. Returns the round to start at.
/// "hidden" can also override a saved match. "disabled", "stage" and "boss" require a fresh match.
/// "mid": true (fresh match only) restores a recorded moment inside round `round`'s prep: the round start runs first (no draft),
/// then `apply_mid` replaces the player's side by the fields above and
///   "shop": {"slots": [{"id", "frozen", "sold"} | null, …], "upgradePrice", "freeRefreshes", "frozen"}, "offer": [id, …] (a pending
///   reward), "items": [id, …] (unequipped), "deploy": the deploy cap at least, "keep": true (no re-layout in this round), "command": {"effectId", "usable"}, "st": {"refreshes", "buys", "sells", "steps"}
pub fn apply_start(g: &mut Game, d: &Data, r: i64, fresh: bool, v: &Value) -> Result<i64, String> {
    let o = v.as_object().ok_or("start: not an object")?;
    if let Some(k) = o.keys().find(|k| !["seed", "round", "clear", "lp", "funds", "level", "layers", "diy", "pieces", "disabled", "stage", "boss", "hidden", "mid", "shop", "offer", "items", "command", "st", "deploy", "keep"].contains(&k.as_str())) { return Err(format!("start: unknown key {:?}", k)); }
    if !fresh {
        if let Some(k) = ["diy", "disabled", "stage", "boss", "mid"].iter().find(|k| v.get(**k).is_some()) {
            return Err(format!("start.{}: only for a fresh match", k));
        }
        setup(g, d, v)?;
    }
    if !mid(v) {
        for key in ["shop", "offer", "items", "command", "st", "deploy", "keep"] {
            if v.get(key).is_some() { return Err(format!("start.{key}: requires mid=true")); }
        }
    }
    if let Some(s) = v.get("seed").and_then(|x| x.as_u64()) { reseed(g, s as u32); }
    let mut r = r;
    if let Some(round) = v.get("round") {
        let n = round.as_i64().ok_or("start.round: expected an integer")?;
        if !fresh && n != r { return Err(format!("start.round: the saved state is at round {}", r)); }
        let last = d.hidden_round().unwrap_or(d.boss_round()).max(d.boss_round());
        if n < 1 || n > last { return Err(format!("start.round: 1–{last}")); }
        if fresh { r = n; g.preps_ended = n - 1; g.round = n - 1; }
    }
    // ps_start_round rolls the shop. Set its level first, even when importing mid-prep.
    if let Some(l) = v.get("level").and_then(|x| x.as_i64()) {
        if l < 1 || l > d.max_shop_level() { return Err(format!("start.level: 1–{}", d.max_shop_level())); }
        if g.shop.level != l {
            g.shop.level = l;
            g.shop.upgrade_price = d.upgrade_base(l).unwrap_or(0.0);
            if !fresh && g.phase == Phase::Prep {
                let (chess, items) = d.shop_slots(l);
                g.shop.resize_slots(chess as usize, items as usize);
            }
        }
    }
    if mid(v) || (!fresh && o.keys().all(|k| matches!(k.as_str(), "round" | "seed" | "hidden"))) { return Ok(r); }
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
    let piece = |x: &Value| -> Result<(Kind, u16, f64), String> {
        let id = x.as_str().unwrap_or("");
        let own = || g.diy.as_ref().and_then(|s| s.roster.iter().find(|p| s.cand(p).char_id == id).map(|p| p.base));
        if let Some(c) = d.cid(id).or_else(own) { return Ok((Kind::Chess, c, d.ch(c).price.unwrap_or(0.0))); }
        d.iid(id).map(|i| (Kind::Item, i, d.it(i).price.unwrap_or(0.0))).ok_or_else(|| format!("start: unknown piece {}", x))
    };
    let recorded_slots = v.get("shop").and_then(|sh| sh.get("slots")).and_then(Value::as_array);
    if let Some(recorded) = recorded_slots {
        let (chess, items) = d.shop_slots(g.shop.level);
        g.shop.layout = Some((chess as usize, items as usize));
        let mut slots = vec![];
        for x in recorded {
            if x.is_null() { slots.push(None); continue; }
            let (kind, id, price) = piece(x.get("id").unwrap_or(&Value::Null))?;
            let flag = |k: &str| x.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
            slots.push(Some(Slot { kind, id, base_price: num(x, "basePrice").unwrap_or(price), quoted: false, frozen: flag("frozen"), sold: flag("sold") }));
        }
        if slots.len() > (chess + items) as usize {
            return Err(format!("start.shop: too many slots for level {}", g.shop.level));
        }
        slots.resize((chess + items) as usize, None);
        g.shop.slots = slots;
    }
    if let Some(sh) = v.get("shop") {
        g.shop.frozen = sh.get("frozen").and_then(|x| x.as_bool()).unwrap_or(false);
        if recorded_slots.is_none() {
            for slot in g.shop.slots.iter_mut().flatten() {
                if !slot.sold { slot.frozen = g.shop.frozen; }
            }
        }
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
    if let Some(c) = v.get("command") {
        crate::live::restore_command(g, c)?;
        if c.get("effectId").and_then(Value::as_str).is_some() {
            g.command_drafts.clear();
        }
    }
    g.rc = RoundStats::default();
    crate::live::restore_stats(g, &v["st"]);
    let steps = v["st"]["steps"].as_i64().unwrap_or(0).max(0);
    Ok([g.rc.refreshes, g.rc.buys, g.rc.sells, steps])
}

/// pieces, layers, funds, LP
fn side(g: &mut Game, d: &Data, v: &Value) -> Result<(), String> {
    let mut summoners = Vec::new();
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
        if p.get("summons").and_then(Value::as_bool) == Some(true) && matches!(g.find(uid), Some(Loc::Board(_))) {
            summoners.push(uid);
        }
        for it in p.get("items").and_then(|x| x.as_array()).into_iter().flatten() {
            let ii = it.as_str().and_then(|s| d.iid(s)).ok_or_else(|| at(format!("unknown item {}", it)))?;
            let iu = g.acquire_item(ii, "start", true, false, false, false).ok_or_else(|| at(format!("item {} cannot be gained", it)))?;
            g.equip(iu, uid).map_err(|e| at(format!("item {}: {}", it, e)))?;
        }
    }
    // Silent imports must not replay unrelated Gain effects. Grant each owner's
    // normal stacks only after all operator tiles and equipment are in place.
    for uid in summoners { g.grant_tokens_for(uid); }
    if let Some(l) = v.get("layers").and_then(|x| x.as_object()) {
        for (b, n) in l { let b = d.bid(b).ok_or_else(|| format!("start.layers: unknown bond {}", b))?; g.set_layers(b, n.as_f64().unwrap_or(0.0)); }
    }
    if let Some(x) = num(v, "funds") { g.funds = x; }
    if let Some(x) = num(v, "lp") { g.lp = x; }
    g.recompute();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::econ::{cands::Act, tokens::core_mask};
    use crate::env::{run_game_seat, Cfg, Shared};
    use serde_json::json;

    #[derive(Default)]
    struct Probe<'d> {
        origin: Option<RoundState<'d>>,
        first: Option<Game<'d>>,
    }

    impl<'d> Seat<'d> for Probe<'d> {
        fn round_start(&mut self, s: RoundState<'d>) { self.origin.get_or_insert(s); }

        fn choose(&mut self, g: &Game<'d>, _: &str, _: Toks, cands: &[Cand]) -> usize {
            self.first.get_or_insert_with(|| g.clone());
            cands.iter().position(|c| c.act == Act::End).unwrap_or(0)
        }
    }

    #[test]
    #[ignore = "requires V3_1_1 data, econ tables and loadout"]
    fn imported_prep_replay() {
        let sh = Shared::load(None);
        let cfg = Cfg { real: false, diy: false, teach: None, ..Cfg::from_env(false) };
        let play = |seed, state, start| {
            let mut probe = Probe::default();
            let from = From { state, start: Some(start) };
            run_game_seat(&sh, &cfg, seed, None, None, Some(&mut probe), Some(from));
            (probe.origin.unwrap(), probe.first.unwrap())
        };
        for seed in [1, 2] {
            let (origin, mut first) = play(seed, None, json!({
                "round": 4, "mid": true, "keep": true, "level": 4, "disabled": ["yanShip"],
                "shop": {"frozen": true},
                "pieces": [{"id": "chess_char_4_03_a", "at": "field"}], "st": {"refreshes": 3}
            }));
            assert_eq!(core_mask(&first), 0b11_1111_1110);
            assert_eq!(first.shop.layout, Some((5, 1)));
            assert_eq!(first.shop.slots.len(), 6);
            assert!(first.shop.slots[..5].iter().all(|s| s.as_ref().unwrap().kind == Kind::Chess));
            assert_eq!(first.shop.slots[5].as_ref().unwrap().kind, Kind::Item);

            let (_, mut loaded) = play(seed, Some(origin), json!({"seed": 7}));
            reseed(&mut first, 7);
            assert_eq!(loaded.state_json(&sh.tabs), first.state_json(&sh.tabs));
            first.ps_end_prep();
            assert_eq!(first.shop.slots.iter().flatten().count(), 6);
        }
    }
}
