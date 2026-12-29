//! Fight a prep's candidate layouts on copies of the seat and commit the best one.
//! For evaluation and real play. Training rollouts use the direct proposal: every prep here costs tens of battles.
use crate::game::Game;
use crate::placement::Proposal;
use crate::teach::{self, Eval, Plan, TeachCfg, Teacher, WaveJs};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Instant;

/// Every candidate fights `screen` battles, then the leading `finalists` fight `confirm` more.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub candidates: usize,
    pub screen: usize,
    pub finalists: usize,
    pub confirm: usize,
}

impl Budget {
    pub fn new(candidates: usize, battles: usize) -> Result<Self, String> {
        if !(2..=64).contains(&candidates) || !(1..=64).contains(&battles) {
            return Err("rehearsal: candidates 2-64, battles 1-64".into());
        }
        let screen = battles.min(2);
        Ok(Self { candidates, screen, finalists: 4, confirm: battles - screen })
    }
}

struct Entry<'d> {
    seat: Game<'d>,
    plan: Plan,
    source: String,
    all: Eval,
    score: f64,
}

/// Derived apart from the match's own battles, so no candidate sees the fight that follows.
fn seed(g: &Game, i: usize) -> u32 {
    g.seed.wrapping_mul(7919) ^ (g.round as u32).wrapping_mul(31337)
        ^ (i as u32 + 1).wrapping_mul(104729) ^ 0x5245_4831
}

/// What a prep is fought against. A live preview can leave several waves possible, a simulated match has one.
pub(crate) struct Arena {
    pub waves: Vec<WaveJs>,
    pub boss: bool,
    pub hidden: bool,
    time_scale: f64,
    level_time: f64,
}

impl Arena {
    pub fn new(g: &Game, boss: bool, waves: Vec<WaveJs>) -> Self {
        let sim = crate::env::sim_ctx();
        let rules = &sim.data.raw["game"]["bossRules"];
        let level_time = rules["levelTime"].get(g.round.to_string()).and_then(Value::as_f64).filter(|x| *x > 0.0)
            .unwrap_or_else(|| rules["overtimeAfterReal"].as_f64().unwrap_or(120.0));
        Self {
            waves, boss, level_time,
            hidden: boss && Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round(),
            time_scale: teach::boss_time_scale(rules, g.d.is_solo()),
        }
    }

    /// Battle `i` of every candidate uses the same seed and wave.
    fn fight(&self, e: &mut Entry, i: usize) {
        let sim = crate::env::sim_ctx();
        let seed = [seed(&e.seat, i)];
        let wave = &self.waves[i % self.waves.len()];
        let mut teacher = Teacher::new(TeachCfg { pn: 0.0, bn: 0, bb: 0, s: 1, lam: 0.5, boss_low_lp: 0.0 }, false);
        // The settled board, including the summons the layout fielded.
        let plan = teach::board_plan(&e.seat);
        let result = if self.boss {
            teacher.eval_boss(&mut e.seat, &sim, wave, &plan, &seed, self.hidden)
        } else {
            Some(teacher.eval_normal(&mut e.seat, &sim, wave, &plan, &seed))
        };
        let Some(result) = result else { return };
        e.all.pos = result.pos;
        e.all.res.extend(result.res);
        e.score = if self.boss {
            teach::leader_score(&e.all, self.time_scale, self.level_time)
        } else {
            teach::normal_score(&e.all, 1.0)
        };
    }
}

/// Replace the proposal only when another layout scores strictly higher over the same battles.
/// `gain` records the difference and `source` the winner and the number of layouts fought.
/// `settle` puts a layout on a copy of the seat and says whether the game accepts it.
/// At `deadline` the best layout so far wins. Layouts are only compared over battles all of them fought.
pub(crate) fn choose(
    g: &Game, answer: &mut Proposal, start: &Plan, budget: Budget, arena: &Arena,
    settle: &dyn Fn(&mut Game, &Plan) -> bool, deadline: Option<Instant>,
) {
    let late = || deadline.is_some_and(|t| Instant::now() >= t);
    let screen = budget.screen.max(arena.waves.len().min(4));
    let first = (answer.source.as_str().unwrap_or("proposal").to_owned(), answer.plan.clone());
    let mut offers = vec![first, ("start".to_owned(), start.clone())];
    offers.append(&mut answer.alternatives);
    let mut seen = HashSet::new();
    let mut field: Vec<Entry> = vec![];
    for (source, plan) in offers {
        if field.len() >= budget.candidates || (!field.is_empty() && late()) { break; }
        if !seen.insert(teach::sig_of(&plan)) { continue; }
        let mut seat = g.clone();
        if !settle(&mut seat, &plan) {
            // A rejected proposal keeps its usual fallback path.
            if field.is_empty() { return; }
            continue;
        }
        let mut e = Entry { seat, plan, source, all: Eval { v: 0.0, res: vec![], pos: 0.0 }, score: f64::NEG_INFINITY };
        for i in 0..screen { arena.fight(&mut e, i); }
        field.push(e);
    }
    let n = field.len();
    if n < 2 { return; }
    let baseline = field.remove(0);
    field.sort_by(|a, b| b.score.total_cmp(&a.score));
    field.truncate(budget.finalists.saturating_sub(1));
    field.insert(0, baseline);
    for i in screen..budget.screen + budget.confirm {
        if late() { break; }
        for e in &mut field { arena.fight(e, i); }
    }
    let mut best = 0;
    for i in 1..field.len() { if field[i].score > field[best].score { best = i; } }
    let gain = field[best].score - field[0].score;
    let winner = field.swap_remove(best);
    answer.gain = if gain.is_finite() { json!(crate::jsmath::fixed_num(gain, 3)) } else { Value::Null };
    answer.source = json!(format!("rehearsal:{}/{n}", winner.source));
    if best > 0 {
        answer.plan = winner.plan;
        answer.fallback = Value::Null;
    }
}
