//! The optional second placement decision, after built-in layout, links and temp resolution.
//! A provider sees a snapshot and a separate sampling seed. Only the engine can change the board.
use crate::game::{Game, Kind};
use crate::teach::{self, Plan};
use serde_json::{json, Value};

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

// A plan may involve several swaps or splitting summon stacks. Never expose a partial move.
fn apply(g: &mut Game, plan: &Plan) -> Result<(), String> {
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
    let wave = if boss {
        let hidden = Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round();
        let bid = if hidden { &g.setup.hidden_boss_id } else { &g.boss_id };
        teach::boss_wave(g.d, &g.setup, g.round, bid.as_deref().unwrap_or_default())
    } else {
        teach::normal_wave(g.d, &g.setup, g.round)
    };
    let start = teach::board_plan(g);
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
