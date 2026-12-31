//! Fight a prep's candidate layouts on copies of the seat and commit the best one.
//! For evaluation and real play. Training rollouts use the direct proposal: every prep here costs tens of battles.
use crate::game::{Game, Plan};
use crate::placement::{plan, snapshot, Proposal};
use crate::waves::field::WaveJs;
use crate::rng::Rng;
use crate::battle::preview;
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

/// A settled candidate, its prep already ended.
struct Entry<'d> {
    seat: Game<'d>,
    plan: Plan,
    source: String,
    /// Layers the layout itself earns, read before the prep ends and moves the bonds.
    pos: f64,
}

impl<'d> Entry<'d> {
    fn new(mut seat: Game<'d>, plan: Plan, source: String) -> Self {
        let pos = snapshot::prep_positional(&seat, &plan::board_plan(&seat));
        // The hook may draw. The match's own streams would show the candidate what is about to happen.
        let own = seed(&seat, 1 << 16);
        for (i, rng) in [&mut seat.rng_shop, &mut seat.rng_waves, &mut seat.rng_draft, &mut seat.rng_bots, &mut seat.rng_meta].into_iter().enumerate() {
            *rng = Rng::new(own.wrapping_add((i as u32 + 1).wrapping_mul(0x9e37_79b9)));
        }
        // Some commanders draw their battle from the match seed, which would show the fight to come as well.
        seat.seed = own;
        crate::game::preview_prep_end(&mut seat);
        Self { seat, plan, source, pos }
    }
}

/// Derived apart from the match's own battles, so no candidate sees the fight that follows.
pub(crate) fn seed(g: &Game, i: usize) -> u32 {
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
        let sim = crate::battle::sim_ctx();
        let rules = &crate::battle::boss_rules(g.d, &sim);
        let level_time = rules["levelTime"].get(g.round.to_string()).and_then(Value::as_f64).filter(|x| *x > 0.0)
            .unwrap_or_else(|| rules["overtimeAfterReal"].as_f64().unwrap_or(120.0));
        Self {
            waves, boss, level_time,
            hidden: boss && Some(g.round) == g.d.hidden_round() && g.round != g.d.boss_round(),
            time_scale: crate::realfix::timing::boss_time_scale(rules, g.d.is_solo()),
        }
    }

    /// Battle `i` of every candidate uses the same seed and wave.
    fn fight(&self, e: &mut Entry, i: usize) -> Option<[f64; 5]> {
        let sim = crate::battle::sim_ctx();
        let seed = seed(&e.seat, i);
        let wave = &self.waves[i % self.waves.len()];
        // The settled board includes the summons the layout fielded.
        let plan = plan::board_plan(&e.seat);
        if self.boss {
            preview::boss(&mut e.seat, &sim, wave, &plan, seed, self.hidden, None)
        } else {
            Some(preview::normal(&mut e.seat, &sim, wave, &plan, seed, None))
        }
    }

    fn score(&self, pos: f64, res: &[[f64; 5]]) -> f64 {
        if self.boss {
            leader_score(res, self.time_scale, self.level_time)
        } else {
            normal_score(res, pos, 1.0)
        }
    }
}

pub(crate) fn leader_score(res: &[[f64; 5]], ts: f64, lt: f64) -> f64 {
    res.iter().map(|x| x[0] + if x[1] != 0.0 { 0.5 * (1.0 - (x[2] / ts) / lt).max(0.0) } else { 0.0 }).sum::<f64>() / res.len().max(1) as f64
}

pub(crate) fn normal_score(res: &[[f64; 5]], pos: f64, w: f64) -> f64 {
    res.iter().map(|x| -w * x[0] + 0.5 * (x[2] + x[4] + pos) + 0.001 * x[3]).sum::<f64>() / res.len().max(1) as f64
}

/// The candidate that beats number 0, or 0 itself: (winner, score gained, candidates compared).
/// `late` is asked before every battle. A candidate cut off while screening is left out, and the final comparison uses only
/// the battles all finalists fought. None when there was no time to compare number 0 with anything.
fn contest(
    count: usize, screen: usize, budget: Budget, late: &dyn Fn() -> bool,
    fight: &mut dyn FnMut(usize, usize) -> Option<[f64; 5]>, score: &dyn Fn(usize, &[[f64; 5]]) -> f64,
) -> Option<(usize, f64, usize)> {
    let mut res: Vec<Vec<[f64; 5]>> = vec![vec![]; count];
    let mut field = vec![];
    'screen: for c in 0..count {
        for i in 0..screen {
            if late() { break 'screen; }
            let Some(row) = fight(c, i) else { continue 'screen };
            res[c].push(row);
        }
        field.push(c);
    }
    let compared = field.len();
    if compared < 2 || field[0] != 0 { return None; }
    field[1..].sort_by(|&a, &b| score(b, &res[b]).total_cmp(&score(a, &res[a])));
    field.truncate(budget.finalists.max(2));
    'confirm: for i in screen..budget.screen + budget.confirm {
        for &c in &field {
            if late() { break 'confirm; }
            let Some(row) = fight(c, i) else { break 'confirm };
            res[c].push(row);
        }
    }
    let shared = field.iter().map(|&c| res[c].len()).min()?;
    let scores: Vec<f64> = field.iter().map(|&c| score(c, &res[c][..shared])).collect();
    let mut best = 0;
    for i in 1..field.len() { if scores[i] > scores[best] { best = i; } }
    Some((field[best], scores[best] - scores[0], compared))
}

/// Replace the proposal only when another layout scores strictly higher over the same battles.
/// `gain` records the difference and `source` the winner and the number of layouts compared.
/// `settle` puts a layout on a copy of the seat and says whether the game accepts it.
/// Every candidate ends the prep on its own copy before it fights, as the match does after the layout.
/// Past `deadline` no battle starts, and the proposal stands when nothing was compared with it.
pub(crate) fn choose(
    g: &Game, answer: &mut Proposal, start: &Plan, budget: Budget, arena: &Arena,
    settle: &dyn Fn(&mut Game, &Plan) -> bool, deadline: Option<Instant>, tiles: Option<&[crate::game::Key]>,
) {
    let late = || deadline.is_some_and(|t| Instant::now() >= t);
    let screen = budget.screen.max(arena.waves.len().min(4));
    let first = (answer.source.as_str().unwrap_or("proposal").to_owned(), answer.plan.clone());
    if late() { return; }
    let mut offers = vec![first];
    offers.extend(crate::placement::positional::adjustments(g, &answer.plan, tiles)
        .into_iter().map(|p| ("positional".to_owned(), p)));
    offers.push(("start".to_owned(), start.clone()));
    offers.append(&mut answer.alternatives);
    let mut seen = HashSet::new();
    let mut entries: Vec<Entry> = vec![];
    for (source, plan) in offers {
        if entries.len() >= budget.candidates || late() { break; }
        if !seen.insert(plan::sig_of(&plan)) { continue; }
        let mut seat = g.clone();
        if !settle(&mut seat, &plan) {
            // A rejected proposal keeps its usual fallback path.
            if entries.is_empty() { return; }
            continue;
        }
        entries.push(Entry::new(seat, plan, source));
    }
    let pos: Vec<f64> = entries.iter().map(|e| e.pos).collect();
    let Some((best, gain, compared)) = contest(entries.len(), screen, budget, &late,
        &mut |c, i| arena.fight(&mut entries[c], i), &|c, res| {
            let score = arena.score(pos[c], res);
            // Break ties only when another prep can still pay out.
            if arena.boss && g.d.supports_round(g.round + 1) { score + 1e-9 * pos[c] } else { score }
        }) else { return };
    let winner = entries.swap_remove(best);
    answer.gain = if gain.is_finite() { json!(crate::jsmath::fixed_num(gain, 3)) } else { Value::Null };
    answer.source = json!(format!("rehearsal:{}/{compared}", winner.source));
    if best > 0 {
        answer.plan = winner.plan;
        answer.fallback = Value::Null;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// `time` battles can start. Candidate `c` scores `worth[c]` in every battle.
    fn run(worth: &[f64], budget: Budget, time: usize) -> (Option<(usize, f64, usize)>, Vec<usize>) {
        let started = Cell::new(0);
        let mut fought = vec![0; worth.len()];
        let out = contest(worth.len(), budget.screen, budget, &|| started.get() >= time,
            &mut |c, i| { assert_eq!(fought[c], i); fought[c] += 1; started.set(started.get() + 1); Some([worth[c], 0.0, 0.0, 0.0, 0.0]) },
            &|_, res| res.iter().map(|x| x[0]).sum::<f64>() / res.len() as f64);
        (out, fought)
    }

    #[test]
    fn rehearsal_budget_bounds() {
        assert!(Budget::new(1, 6).is_err() && Budget::new(65, 6).is_err());
        assert!(Budget::new(16, 0).is_err() && Budget::new(16, 65).is_err());
        let b = Budget::new(16, 1).unwrap();
        assert_eq!((b.screen, b.confirm), (1, 0));
    }

    #[test]
    fn rehearsal_picks_only_a_strictly_better_layout() {
        let b = Budget::new(16, 6).unwrap();
        assert_eq!(run(&[1.0, 1.0, 0.5], b, usize::MAX).0, Some((0, 0.0, 3)));
        let (out, fought) = run(&[1.0, 0.0, 3.0, 2.0, 2.5, 0.5], b, usize::MAX);
        assert_eq!(out, Some((2, 2.0, 6)));
        // The proposal and the three best of the others fight on.
        assert_eq!(fought, [6, 2, 6, 6, 6, 2]);
    }

    #[test]
    fn rehearsal_deadline_never_compares_unequal_battles() {
        let b = Budget::new(16, 6).unwrap();
        assert_eq!(run(&[1.0, 2.0], b, 0), (None, vec![0, 0]));
        // Cut off while the second or third layout is being screened.
        assert_eq!(run(&[1.0, 2.0], b, 3), (None, vec![2, 1]));
        assert_eq!(run(&[1.0, 2.0, 9.0], b, 5), (Some((1, 1.0, 2)), vec![2, 2, 1]));
        // A better third battle of the proposal alone does not count.
        let started = Cell::new(0);
        let out = contest(2, 2, b, &|| started.get() >= 5, &mut |c, i| {
            started.set(started.get() + 1);
            Some([if c == 1 { 2.0 } else if i == 2 { 100.0 } else { 1.0 }, 0.0, 0.0, 0.0, 0.0])
        }, &|_, res| res.iter().map(|x| x[0]).sum::<f64>() / res.len() as f64);
        assert_eq!((started.get(), out), (5, Some((1, 1.0, 2))));
    }
}
