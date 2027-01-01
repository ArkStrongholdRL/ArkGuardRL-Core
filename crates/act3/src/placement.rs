//! The optional second placement decision, after built-in layout, links and temp resolution.
//! A provider sees a snapshot and a separate sampling seed. Only the engine can change the board.
pub mod generator;
pub mod model;
pub mod plan;
pub mod snapshot;
pub(crate) mod positional;

use crate::game::{Board, Dir, Game, Kind, Piece, Plan};
use crate::teach;
use crate::waves::field::{normal_wave, selected_boss_wave};
use plan::{apply_plan, board_plan, gen_check, plan_out, realize_plan, sig_of, summon_change};
use snapshot::{prep_positional, state_of, summon_info};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

/// The same wave selection drives provider lookup and the request it receives.
/// A normal wave takes precedence if both fields are populated.
pub fn round_kind(g: &Game) -> Option<bool> {
    if g.wave.is_some() { Some(false) } else { g.boss_wave.as_ref().map(|_| true) }
}

pub fn is_leader(g: &Game) -> bool {
    round_kind(g) == Some(true)
}

pub(crate) fn scorer_pick(
    g: &mut Game, rng: &mut teach::TeachRng, cfg: &teach::PickCfg,
) -> Result<Option<(bool, bool, f64)>, String> {
    let Some(p) = teach::pick_noeval(g, rng, cfg)? else { return Ok(None) };
    let applied = p.changed && apply_plan(g, &plan_out(&p.pick), 4);
    Ok(Some((p.changed, applied, p.v_pick - p.v_start)))
}

pub(crate) fn pick_failure(round: i64, error: &str) -> Value {
    json!([round, -1, 0, 0, error.chars().take(200).collect::<String>()])
}

pub fn recorded_plans(rows: &[Value]) -> Result<BTreeMap<i64, Plan>, String> {
    let mut plans = BTreeMap::new();
    for row in rows {
        let r = row["round"].as_i64().filter(|&r| r > 0).ok_or("missing layout round")?;
        if plans.insert(r, parse_plan(&row["plan"])?).is_some() {
            return Err(format!("duplicate layout in round {r}"));
        }
    }
    Ok(plans)
}

/// Derive the counter from accepted history so save/restore never counts a round twice.
pub fn fallback_count(rows: &[Value]) -> usize {
    rows.iter().filter(|row| !row["fallback"].is_null()).count()
}

static LOG_PLANS: LazyLock<bool> = LazyLock::new(|| std::env::var("SH_PLANS").as_deref() == Ok("1"));

/// Board-local scoring capability. No game, seed or mutable state is exposed to a model.
pub struct Prep<'a> {
    pub(crate) score: &'a dyn Fn(&Plan) -> [f64; 2],
    pub(crate) offers: &'a dyn Fn(&Plan) -> Vec<Plan>,
}

pub(crate) fn with_prep<T>(g: &Game, tiles: Option<&[crate::game::Key]>, f: impl FnOnce(&Prep<'_>) -> T) -> T {
    f(&Prep {
        score: &|plan| positional::phases(g, plan),
        offers: &|plan| positional::candidates(g, plan, tiles, true),
    })
}

pub struct Request<'a> {
    pub round: i64,
    pub boss: bool,
    pub seed: u32,
    pub state: Value,
    pub summons: Value,
    pub current: &'a Plan,
    pub(crate) game_seed: u32,
    pub prep: &'a Prep<'a>,
    pub(crate) positional: &'a dyn Fn(&Plan) -> f64,
}

pub struct Proposal {
    pub plan: Plan,
    pub gain: Value,
    pub mode: Value,
    pub source: Value,
    pub fallback: Value,
    /// Other layouts worth fighting, best first. Only read when the provider asks for a rehearsal.
    pub alternatives: Vec<(String, Plan)>,
}

impl Proposal {
    pub fn new(plan: Plan, source: &str) -> Self {
        Self { plan, source: json!(source), gain: Value::Null, mode: Value::Null, fallback: Value::Null, alternatives: vec![] }
    }
}

pub trait PlacementProvider {
    /// Keep teacher battles and hidden-stage probes out of this provider's turns.
    fn direct_only(&self, _boss: bool) -> bool { false }

    /// Log the initial layout directly when this round needs no inference.
    fn keep_current(&self, _boss: bool) -> bool { false }

    /// Fight the candidate layouts before committing one. None commits the proposal as it is.
    fn rehearsal(&self, _boss: bool) -> Option<crate::rehearsal::Budget> { None }

    fn propose(&mut self, request: Request<'_>) -> Result<Proposal, String>;

    /// Record the moves that actually succeeded, with pre-move stack IDs for replay.
    fn applied(&mut self, _round: i64, _plan: &Plan, _fallback: &Value) {}
}

/// Use the same row representation as the live API. Reject lossy numeric conversions.
pub fn parse_plan(value: &Value) -> Result<Plan, String> {
    let rows = value.as_array().ok_or("expected a layout array")?;
    let mut plan = Vec::with_capacity(rows.len());
    for row in rows {
        let a = row.as_array().filter(|a| a.len() == 3).ok_or("expected [uid, row,col, direction]")?;
        let uid = a[0].as_u64().and_then(|u| u32::try_from(u).ok()).ok_or("invalid uid")?;
        let (r, c) = a[1].as_str().and_then(|s| s.split_once(',')).ok_or("invalid tile")?;
        let tile = (r.parse().map_err(|_| "invalid row")?, c.parse().map_err(|_| "invalid column")?);
        let dir = a[2].as_str().and_then(crate::game::Dir::parse).ok_or("invalid direction")?;
        plan.push((uid, tile, dir));
    }
    Ok(plan)
}

// Validate identities before realize_plan pools summons by (owner, type). Only an off-board
// stack can supply multiple rows, and returning a fielded token cannot increase its budget.
fn validate_sources<'a>(board: &Board, stacks: impl Iterator<Item = &'a Piece>, plan: &Plan) -> Result<(), String> {
    let has_owner = |p: &Piece| board.v.iter().any(|(_, owner)| {
        owner.kind == Kind::Chess && Some(owner.uid) == p.owner_uid
    });
    let mut remaining = HashMap::new();
    for (tile, piece) in &board.v {
        let movable_token = piece.kind == Kind::Token && has_owner(piece);
        if !movable_token {
            let row = plan.iter().find(|row| row.0 == piece.uid)
                .ok_or_else(|| format!("missing piece {}", piece.uid))?;
            if piece.kind != Kind::Chess && (row.1 != *tile || row.2 != piece.dir.unwrap_or(Dir::Right)) {
                return Err(format!("piece {} may not move", piece.uid));
            }
        }
        remaining.insert(piece.uid, 1);
    }
    for stack in stacks.filter(|p| p.kind == Kind::Token && has_owner(p)) {
        remaining.insert(stack.uid, stack.count.unwrap_or(1).max(1));
    }
    let mut occupied = HashSet::new();
    for &(uid, tile, _) in plan {
        let copies = remaining.get_mut(&uid).ok_or_else(|| format!("unavailable piece {uid}"))?;
        if *copies == 0 { return Err(format!("too many copies of {uid}")); }
        *copies -= 1;
        if !occupied.insert(tile) { return Err(format!("tile {},{} taken twice", tile.0, tile.1)); }
    }
    Ok(())
}

// A plan may involve several swaps or splitting summon stacks. Never expose a partial move.
pub(crate) fn apply(g: &mut Game, plan: &Plan) -> Result<(), String> {
    validate_sources(&g.board, g.hand.iter().chain(&g.temp).flatten(), plan)?;
    let mut next = g.clone();
    if summon_change(&next, plan) {
        realize_plan(&mut next, plan)?;
    } else {
        let rows = plan_out(plan);
        if let Some(reason) = gen_check(&mut next, rows.as_array().unwrap()) { return Err(reason); }
        if !apply_plan(&mut next, &rows, 8) { return Err("apply".into()); }
    }
    *g = next;
    Ok(())
}

pub(crate) fn propose(
    g: &mut Game, provider: &mut dyn PlacementProvider, start: &Plan, boss: bool,
) -> Result<Proposal, String> {
    let wave = if boss {
        selected_boss_wave(g)
    } else {
        normal_wave(g.d, &g.setup, g.round)
    };
    let seed = (g.seed ^ 0x2545f491).wrapping_mul(2654435761)
        ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9);
    let state = state_of(g, &wave, boss);
    let summons = summon_info(g);
    with_prep(g, None, |prep| provider.propose(Request {
        round: g.round, boss, seed, game_seed: g.seed,
        state, summons, prep,
        current: start, positional: &|plan| prep_positional(g, plan),
    }))
}

pub fn decide(g: &mut Game, provider: &mut dyn PlacementProvider) -> Result<Option<Value>, String> {
    let Some(boss) = round_kind(g) else { return Ok(None) };
    if !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) {
        return Ok(None);
    }
    let start = board_plan(g);
    if provider.keep_current(boss) {
        provider.applied(g.round, &start, &Value::Null);
        return Ok(None);
    }
    let mut answer = match propose(g, provider, &start, boss) {
        Ok(answer) => answer,
        Err(reason) => {
            provider.applied(g.round, &start, &json!(reason));
            return Err(reason);
        }
    };
    if let Some(budget) = provider.rehearsal(boss) {
        let wave = if boss { selected_boss_wave(g) } else { normal_wave(g.d, &g.setup, g.round) };
        let arena = crate::rehearsal::Arena::new(g, boss, vec![wave]);
        // The game's own moves settle summons and reject anything it would not allow.
        let settle = |seat: &mut Game, plan: &Plan| sig_of(plan) == sig_of(&start) || apply(seat, plan).is_ok();
        crate::rehearsal::choose(g, &mut answer, &start, budget, &arena, &settle, None, None);
    }
    let changed = sig_of(&answer.plan) != sig_of(&start);
    let mut applied = false;
    if changed {
        match apply(g, &answer.plan) {
            Ok(()) => applied = true,
            Err(reason) => answer.fallback = json!(format!("illegal: {reason}")),
        }
    }
    provider.applied(g.round, if applied { &answer.plan } else { &start }, &answer.fallback);
    let mut rec = json!([g.round, changed as u8, applied as u8, answer.gain,
                         answer.mode, answer.source, answer.fallback]);
    if *LOG_PLANS {
        let fields = rec.as_array_mut().unwrap();
        fields.push(plan_out(&answer.plan));
        fields.push(json!(g.board.v.iter().filter(|x| x.1.kind == Kind::Token).count()));
    }
    Ok(Some(rec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_round_requires_a_wave_and_prefers_normal() {
        let d = crate::data::Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut g = Game::new(&d, 137);
        g.wave = None;
        g.boss_wave = None;
        assert_eq!(round_kind(&g), None);
        assert!(!is_leader(&g));
        let wave = crate::waves::Wave { template_id: None, spawns: vec![], time_limit: 60.0, pick: None };
        g.boss_wave = Some(wave.clone());
        assert!(is_leader(&g));
        g.wave = Some(wave);
        assert_eq!(round_kind(&g), Some(false));
        g.boss_wave = None;
        assert_eq!(round_kind(&g), Some(false));
    }

    #[test]
    fn replay_rejects_ambiguous_rounds_and_counts_only_fallbacks() {
        let good = json!({"round": 1, "plan": [], "fallback": null});
        let bad = json!({"round": 2, "plan": [], "fallback": "illegal: missing piece"});
        assert_eq!(fallback_count(&[good.clone(), bad.clone()]), 1);
        assert_eq!(recorded_plans(&[good.clone(), bad]).unwrap().len(), 2);
        assert!(recorded_plans(&[good.clone(), good]).is_err());
        assert!(recorded_plans(&[json!({"round": 0, "plan": []})]).is_err());
    }

    #[test]
    fn summon_rows_consume_the_original_uids_and_keep_fixed_pieces() {
        let owner = Piece {
            uid: 1, kind: Kind::Chess, id: 0, items: vec![], count: None, owner_uid: None,
            pool_copies: 0, bought_round: 0, meta: Default::default(), dir: Some(Dir::Right),
            defer_merge: false, pending_fusion: false, merged_into: None,
        };
        let token = Piece { uid: 2, kind: Kind::Token, owner_uid: Some(1), count: Some(1), ..owner.clone() };
        let stack = Piece { uid: 3, count: Some(2), dir: None, ..token.clone() };
        let fixed = Piece { uid: 4, owner_uid: None, ..token.clone() };
        let item = Piece { uid: 5, kind: Kind::Item, ..owner.clone() };
        let board = Board { v: vec![((9, 2), owner), ((9, 3), token), ((9, 4), fixed), ((9, 5), item)] };
        let check = |p: &Plan| validate_sources(&board, std::iter::once(&stack), p);
        let row = |uid, col| (uid, (9, col), Dir::Right);
        // Return the fielded token and deploy both copies from the original stack.
        let legal = vec![row(1, 2), row(4, 4), row(5, 5), row(3, 6), row(3, 7)];
        assert!(check(&legal).is_ok());
        for extra in [row(1, 2), row(1, 8), row(3, 8), row(2, 7)] {
            let mut plan = legal.clone();
            plan.push(extra);
            assert!(check(&plan).is_err());
        }
        let mut plan = legal.clone();
        plan.extend([row(2, 8), row(2, 9)]);
        assert!(check(&plan).is_err());
        for i in [1, 2] {
            let mut plan = legal.clone();
            plan[i].2 = Dir::Left;
            assert!(check(&plan).is_err());
            plan.remove(i);
            assert!(check(&plan).is_err());
        }
    }
}
