//! Historical rollout augmentation. Alternate bosses share a checkpoint and append
//! training steps, while the primary game keeps its own board and score.
use super::{BranchOut, Branches, RoundState, Session};

pub(super) struct Plan<'d> {
    snapshot: RoundState<'d>,
    trunk_n: usize,
    primary: String,
    weight: f64,
    extra: Vec<(String, f64)>,
}

impl<'d> Plan<'d> {
    pub(super) fn capture(run: &Session<'d, '_, '_, '_>, state: &RoundState<'d>) -> Option<Self> {
        if !run.cfg.real
            || run.stake.is_some()
            || run.teacher.is_some()
            || run.replay.is_some()
            || run.seat.is_some()
        {
            return None;
        }
        let (listed, other) = hc_branch_cfg().as_ref()?;
        let primary = state.g.setup.hidden_boss_id.clone()?;
        let all = state
            .g
            .d
            .boss_weights(true)
            .into_iter()
            .map(|x| x.0)
            .collect::<Vec<_>>();
        let seed = (run.seed ^ 0x51ed_270b).wrapping_mul(2_654_435_761);
        let (weight, extra) = if let Some(n) = hc_branch_random() {
            sample(&primary, all, seed, n)
        } else {
            weighted(&primary, all, seed, listed, *other)
        };
        Some(Self {
            snapshot: state.clone(),
            trunk_n: run.steps.len(),
            primary,
            weight,
            extra,
        })
    }

    pub(super) fn play(self, run: &mut Session<'d, '_, '_, '_>) -> Branches {
        let mut branches = Branches {
            trunk_n: self.trunk_n,
            prim_n: run.steps.len(),
            hc0: self.primary,
            w0: self.weight,
            extra: Vec::new(),
        };
        for (hc, w) in self.extra {
            let start = run.steps.len();
            let mut alternate = self.snapshot.clone();
            alternate.g.setup.hidden_boss_id = Some(hc.clone());
            let first_detail = alternate.report.det.len();
            alternate.play_round(run, None);
            let real = alternate
                .real_output(run)
                .0
                .expect("branch requires real battles");
            branches.extra.push(BranchOut {
                hc,
                w,
                start,
                n: run.steps.len() - start,
                real,
                detail: alternate.report.det.split_off(first_detail),
            });
        }
        branches
    }
}

fn sample(
    primary: &str,
    mut pool: Vec<String>,
    mut seed: u32,
    count: usize,
) -> (f64, Vec<(String, f64)>) {
    pool.retain(|id| id != primary);
    let mut extra = Vec::new();
    while extra.len() + 1 < count && !pool.is_empty() {
        seed = seed.wrapping_mul(2_654_435_761).wrapping_add(0x9e37_79b9);
        let i = ((seed >> 7) as usize) % pool.len();
        extra.push(pool.remove(i));
    }
    let weight = 1.0 / (1 + extra.len()) as f64;
    (weight, extra.into_iter().map(|id| (id, weight)).collect())
}

fn weighted(
    primary: &str,
    all: Vec<String>,
    seed: u32,
    listed: &[(String, f64)],
    other: f64,
) -> (f64, Vec<(String, f64)>) {
    // When the primary is already in the list, select one unlisted boss for '*'.
    // Otherwise the primary itself fills that role.
    let weight = |id: &str| listed.iter().find(|x| x.0 == id).map_or(other, |x| x.1);
    let mut plan: Vec<_> = listed
        .iter()
        .map(|x| &x.0)
        .filter(|id| all.contains(id))
        .collect();
    if other > 0.0 && plan.iter().any(|id| id.as_str() == primary) {
        let others: Vec<_> = all.iter().filter(|id| !plan.contains(id)).collect();
        if !others.is_empty() {
            plan.push(others[(seed >> 7) as usize % others.len()]);
        }
    }
    (
        weight(primary),
        plan.into_iter()
            .filter(|id| id.as_str() != primary)
            .map(|id| (id.clone(), weight(id)))
            .collect(),
    )
}
/// SH_HC_BRANCH=<bossId>:<w>,…,*:<w> (training): the hidden cores each game also plays from the Hidden
/// Core round's start (the listed ones, and `*` = one of the others: the game's own when it drew one, else one from the seed's
/// hash), with their weights in the trunk's return (ppo_attn); (listed, weight of `*`) or None
/// SH_HC_BRANCH=random:N (2026-12-14; training uses random:2, the reward the mean of the two): N hidden cores per game — its own
/// and N − 1 others from the seed — each with weight 1 / N, no core weighted on its own
fn hc_branch_random() -> Option<usize> {
    static C: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *C.get_or_init(|| {
        let v = std::env::var("SH_HC_BRANCH").ok()?;
        let n: usize = v.trim().strip_prefix("random:")?.trim().parse().ok()?;
        assert!(n >= 1, "SH_HC_BRANCH=random:N needs N ≥ 1");
        Some(n)
    })
}
fn hc_branch_cfg() -> &'static Option<(Vec<(String, f64)>, f64)> {
    static C: std::sync::OnceLock<Option<(Vec<(String, f64)>, f64)>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let v = std::env::var("SH_HC_BRANCH").ok()?;
        if hc_branch_random().is_some() {
            return Some((vec![], 1.0));
        }
        let mut listed = vec![];
        let mut other = 0.0;
        for e in v.split(',') {
            let (b, x) = e
                .split_once(':')
                .unwrap_or_else(|| panic!("SH_HC_BRANCH={}: expected bossId:weight,…,*:weight", v));
            let x: f64 = x
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("SH_HC_BRANCH={}: bad weight {}", v, x));
            if b.trim() == "*" {
                other = x;
            } else {
                listed.push((b.trim().to_string(), x));
            }
        }
        let tot: f64 = listed.iter().map(|x| x.1).sum::<f64>() + other;
        if (tot - 1.0).abs() > 1e-6 {
            panic!("SH_HC_BRANCH={}: the weights sum to {}, not 1", v, tot);
        }
        Some((listed, other))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bosses() -> Vec<String> {
        ["a", "b", "c"].into_iter().map(str::to_owned).collect()
    }
    #[test]
    fn random_branch_counts_primary_and_never_duplicates_it() {
        assert_eq!(sample("b", bosses(), 0, 1), (1.0, vec![]));
        let (w, mut extra) = sample("b", bosses(), 7, 5);
        assert_eq!(w, 1.0 / 3.0);
        extra.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(extra, vec![("a".to_string(), w), ("c".to_string(), w)]);
    }
    #[test]
    fn primary_can_take_the_unlisted_weight() {
        let listed = [("c".to_string(), 0.7)];
        let (w, extra) = weighted("b", bosses(), 0, &listed, 0.3);
        assert_eq!((w, extra), (0.3, listed.to_vec()));
        let (w, extra) = weighted("c", bosses(), 0, &listed, 0.3);
        assert_eq!((w, extra), (0.7, vec![("a".to_string(), 0.3)]));
    }
}
