//! The optional second placement decision, after built-in layout, links and temp resolution.
//! A provider sees a snapshot and a separate sampling seed. Only the engine can change the board.
use crate::game::{Board, Dir, Game, Kind, Piece};
use crate::teach::{self, Plan};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub struct Request<'a> {
    pub round: i64,
    pub boss: bool,
    pub seed: u32,
    pub state: Value,
    pub summons: Value,
    pub current: &'a Plan,
    pub(crate) game_seed: u32,
    pub(crate) positional: &'a dyn Fn(&Plan) -> f64,
}

pub struct Proposal {
    pub plan: Plan,
    pub gain: Value,
    pub mode: Value,
    pub source: Value,
    pub fallback: Value,
}

impl Proposal {
    pub fn new(plan: Plan, source: &str) -> Self {
        Self { plan, source: json!(source), gain: Value::Null, mode: Value::Null, fallback: Value::Null }
    }
}

pub trait PlacementProvider {
    /// Log the initial layout directly when this round needs no inference.
    fn keep_current(&self, _boss: bool) -> bool { false }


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
fn apply(g: &mut Game, plan: &Plan) -> Result<(), String> {
    validate_sources(&g.board, g.hand.iter().chain(&g.temp).flatten(), plan)?;
    let mut next = g.clone();
    if teach::summon_change(&next, plan) {
        teach::realize_plan(&mut next, plan)?;
    } else {
        let rows = teach::plan_out(plan);
        if let Some(reason) = teach::gen_check(&mut next, rows.as_array().unwrap()) { return Err(reason); }
        if !teach::apply_plan(&mut next, &rows, 8) { return Err("apply".into()); }
    }
    *g = next;
    Ok(())
}

pub fn decide(g: &mut Game, provider: &mut dyn PlacementProvider) -> Result<Option<Value>, String> {
    let boss = g.wave.is_none() && g.boss_wave.is_some();
    if (!boss && g.wave.is_none()) || !g.board.v.iter().any(|x| x.1.kind == Kind::Chess) {
        return Ok(None);
    }
    let start = teach::board_plan(g);
    if provider.keep_current(boss) {
        provider.applied(g.round, &start, &Value::Null);
        return Ok(None);
    }
    let wave = if boss {
        let hidden = Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round();
        let bid = if hidden { &g.setup.hidden_boss_id } else { &g.boss_id };
        teach::boss_wave(g.d, &g.setup, g.round, bid.as_deref().unwrap_or_default())
    } else {
        teach::normal_wave(g.d, &g.setup, g.round)
    };
    let seed = (g.seed ^ 0x2545f491).wrapping_mul(2654435761)
        ^ (g.round as u32).wrapping_add(1).wrapping_mul(0x9e3779b9);
    let request = Request {
        round: g.round, boss, seed, game_seed: g.seed,
        state: teach::state_of(g, &wave, boss), summons: teach::summon_info(g),
        current: &start, positional: &|plan| teach::prep_positional(g, plan),
    };
    let mut answer = match provider.propose(request) {
        Ok(answer) => answer,
        Err(reason) => {
            provider.applied(g.round, &start, &json!(reason));
            return Err(reason);
        }
    };
    let changed = teach::sig_of(&answer.plan) != teach::sig_of(&start);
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
    if std::env::var("SH_PLANS").as_deref() == Ok("1") {
        let fields = rec.as_array_mut().unwrap();
        fields.push(teach::plan_out(&answer.plan));
        fields.push(json!(g.board.v.iter().filter(|x| x.1.kind == Kind::Token).count()));
    }
    Ok(Some(rec))
}

#[cfg(test)]
mod tests {
    use super::*;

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
