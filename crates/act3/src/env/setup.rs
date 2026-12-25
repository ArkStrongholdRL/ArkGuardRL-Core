//! Match setup between the initial deal and BattleCheck. Curriculum overrides
//! use seed-derived draws so they never advance the match's RNG streams.
use super::{Cfg, Shared, PORTED_BANDS};
use crate::data::{js_str_cmp, BId, Data};
use crate::game::{Game, Phase};
use crate::pool::{banned_chess_for_bonds, eligible_bonds, SharedPool};
use serde_json::Value;
use std::sync::OnceLock;

pub(super) fn setup<'d>(
    g: &mut Game<'d>,
    sh: &'d Shared,
    cfg: &Cfg,
    seed: u32,
    start: Option<&Value>,
) -> (bool, Option<Value>) {
    if let Some(weights) = ban_w_cfg() {
        redraw_non_core(g, weights, seed);
    }
    if let Some(weights) = core_ban_w_cfg() {
        split_core_groups(g, weights, seed);
    }
    let hard_ban = cfg.hard_ban > 0.0
        && ((seed ^ 0x5bd1_e995).wrapping_mul(2_654_435_761) as f64 / 4_294_967_296.0)
            < cfg.hard_ban;
    if hard_ban {
        apply_hard_ban(g, seed);
    }
    if let Some((probability, weights)) = dyn_ban_cfg() {
        if ((seed ^ 0x6a09_e667).wrapping_mul(2_246_822_519) as f64 / 4_294_967_296.0)
            < *probability
        {
            apply_dynamic_bans(g, weights, seed);
        }
    }

    g.phase = Phase::InfoCheck;
    if let Some(start) = start {
        crate::seat::setup(g, &sh.d, start).unwrap_or_else(|e| panic!("{e}"));
    }
    let core_rec = choose_core_group(g, sh, cfg);

    g.phase = Phase::BandDraft;
    if !PORTED_BANDS.contains(&cfg.band.as_str()) {
        panic!(
            "ECON_BAND={}: this strategy's effects are not ported (ported: {})",
            cfg.band,
            PORTED_BANDS.join(", ")
        );
    }
    if !sh.d.band_ids().contains(&cfg.band) {
        panic!(
            "ECON_BAND={}: not a strategy of this mode (bot.js botPickBand is not ported)",
            cfg.band
        );
    }
    g.band_id = Some(cfg.band.clone());
    g.lp = sh.d.start_lp(&cfg.band) as f64;
    g.phase = Phase::CustomCheck;
    g.phase = Phase::BattleCheck;
    (hard_ban, core_rec)
}

fn rebuild_pool(g: &mut Game, mut drawn: Vec<BId>) {
    let d = g.d;
    drawn.sort_by(|a, b| js_str_cmp(&d.bond(*a).id, &d.bond(*b).id));
    g.banned_chess = banned_chess_for_bonds(d, &drawn, &g.static_inactive_bonds);
    g.pool = SharedPool::new(d, &g.banned_chess);
    g.disabled_bonds = drawn;
}

fn choose_core_group<'d>(g: &mut Game<'d>, sh: &'d Shared, cfg: &Cfg) -> Option<Value> {
    let Some((groups, None)) = g.bond_choice.clone() else {
        return None;
    };
    // Keep the group holding the first preferred core. Group 0 is the bot default.
    let preferences = cfg
        .core
        .as_ref()
        .map(std::slice::from_ref)
        .unwrap_or(core_group_pref());
    let pick = preferences
        .iter()
        .find_map(|id| {
            groups
                .iter()
                .position(|group| group.iter().any(|&b| sh.d.bond(b).id == *id))
        })
        .unwrap_or(0);

    #[cfg(not(feature = "legacy-tools"))]
    let record = None;
    #[cfg(feature = "legacy-tools")]
    let (pick, record) = {
        use super::legacy::{core_choice_cfg, core_group_values, CoreChoice};
        use crate::jsv::jn;
        use serde_json::json;

        let mode = core_choice_cfg();
        if mode == CoreChoice::Off {
            (pick, None)
        } else {
            let v = core_group_values(g, sh, cfg, &groups).unwrap_or_else(|| {
                panic!("SH_CORE_CHOICE needs the attention net and ECON_DIY=1 (the value is read at the 选择自编 step)")
            });
            // Probe records both values without changing the preferred group.
            let pick = if mode == CoreChoice::Model {
                usize::from(v[1] > v[0])
            } else {
                pick
            };
            let ids = groups.each_ref().map(|group| {
                group
                    .iter()
                    .map(|&b| sh.d.bond(b).id.as_str())
                    .collect::<Vec<_>>()
            });
            let record = json!({
                "pick": pick,
                "v": [jn(v[0] as f64), jn(v[1] as f64)],
                "groups": ids
            });
            (pick, Some(record))
        }
    };
    apply_core_group(g, groups, pick);
    record
}

pub(super) fn apply_core_group(g: &mut Game, groups: [Vec<BId>; 2], pick: usize) {
    let mut drawn = g.disabled_bonds.clone();
    drawn.extend_from_slice(&groups[1 - pick]);
    rebuild_pool(g, drawn);
    g.bond_choice = Some((groups, Some(pick)));
}

/// The curriculum's LCG uses only the upper 24 bits for fractional draws.
struct BanRng(u32);

impl BanRng {
    fn advance(&mut self) {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    }

    fn next(&mut self) -> f64 {
        self.advance();
        (self.0 >> 8) as f64 / 16_777_216.0
    }

    fn index(&mut self, len: usize) -> usize {
        ((self.next() * len as f64) as usize).min(len.saturating_sub(1))
    }

    /// Weighted sampling without replacement. Preserve candidate order after each draw.
    fn draw(&mut self, mut pool: Vec<(BId, f64)>, count: usize) -> Vec<BId> {
        let mut drawn = Vec::new();
        for _ in 0..count {
            let total: f64 = pool.iter().map(|x| x.1).sum();
            if pool.is_empty() || total <= 0.0 {
                break;
            }
            let mut roll = self.next() * total;
            let mut index = pool.len() - 1;
            for (i, &(_, weight)) in pool.iter().enumerate() {
                if roll < weight {
                    index = i;
                    break;
                }
                roll -= weight;
            }
            drawn.push(pool.remove(index).0);
        }
        drawn
    }
}

type Weights = Vec<(String, f64)>;

/// SH_BAN_W and SH_CORE_BAN_W change listed weights only. Other eligible bonds retain weight 1.
fn weighted_pool(d: &Data, eligible: &[BId], weights: &[(String, f64)]) -> Vec<(BId, f64)> {
    eligible
        .iter()
        .filter_map(|&b| {
            let weight = weights
                .iter()
                .find(|x| x.0 == d.bond(b).id)
                .map(|x| x.1)
                .unwrap_or(1.0);
            (weight > 0.0).then_some((b, weight))
        })
        .collect()
}

fn redraw_non_core(g: &mut Game, weights: &[(String, f64)], seed: u32) {
    let eligible: Vec<_> = eligible_bonds(g.d)
        .filter(|&b| !g.d.bond(b).is_core)
        .collect();
    let mut drawn: Vec<_> = g
        .disabled_bonds
        .iter()
        .copied()
        .filter(|b| !eligible.contains(b))
        .collect();
    let count = g.disabled_bonds.len() - drawn.len();
    let mut rng = BanRng(seed.wrapping_mul(0x2c1b_3c6d) ^ 0x297a_2d39);
    drawn.extend(rng.draw(weighted_pool(g.d, &eligible, weights), count));
    rebuild_pool(g, drawn);
}

fn split_core_groups(g: &mut Game, weights: &[(String, f64)], seed: u32) {
    let Some(([first, second], None)) = &g.bond_choice else {
        return;
    };
    let all: Vec<_> = first.iter().chain(second).copied().collect();
    let mut rng = BanRng(seed.wrapping_mul(0x165e_d3a1) ^ 0x3c6e_f372);
    let second = rng.draw(weighted_pool(g.d, &all, weights), second.len());
    let first = all.into_iter().filter(|b| !second.contains(b)).collect();
    g.bond_choice = Some(([first, second], None));
}

/// Replace only non-target bans. If none can be replaced, extend the list without a draw.
fn force_ban(drawn: &mut Vec<BId>, targets: &[BId], bond: BId, index: impl FnOnce(usize) -> usize) {
    let free: Vec<_> = (0..drawn.len())
        .filter(|&i| !targets.contains(&drawn[i]))
        .collect();
    if free.is_empty() {
        drawn.push(bond);
    } else {
        drawn[free[index(free.len())]] = bond;
    }
}

fn apply_hard_ban(g: &mut Game, seed: u32) {
    let targets: Vec<_> = ["preciShip", "arcaneShip"]
        .iter()
        .filter_map(|id| g.d.bid(id))
        .collect();
    let mut drawn = g.disabled_bonds.clone();
    let mut rng = BanRng(seed.wrapping_mul(0x27d4_eb2f));
    for &bond in &targets {
        if !drawn.contains(&bond) {
            force_ban(&mut drawn, &targets, bond, |len| {
                // Hard bans take the current full state modulo len before advancing.
                let i = rng.0 as usize % len;
                rng.advance();
                i
            });
        }
    }
    rebuild_pool(g, drawn);
}

fn apply_dynamic_bans(g: &mut Game, weights: &[(String, f64)], seed: u32) {
    let mut rng = BanRng(seed.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b);
    // The count draw is consumed even when the controller requests every target.
    let count = if rng.next() < 0.5 { 1 } else { 2 };
    let pool: Vec<_> = weights
        .iter()
        .filter_map(|(id, weight)| g.d.bid(id).map(|b| (b, *weight)))
        .filter(|x| x.1 > 0.0)
        .collect();
    let all = dyn_ban_all();
    let targets = if all {
        pool.into_iter().map(|x| x.0).collect()
    } else {
        rng.draw(pool, count)
    };

    let mut drawn = g.disabled_bonds.clone();
    let mut changed = false;
    for &bond in &targets {
        if let Some(([first, second], _)) = &mut g.bond_choice {
            if let Some(i) = first.iter().position(|&b| b == bond) {
                if all {
                    // Never move another target back to the default active group.
                    let free: Vec<_> = (0..second.len())
                        .filter(|&j| !targets.contains(&second[j]))
                        .collect();
                    if !free.is_empty() {
                        let j = free[rng.index(free.len())];
                        std::mem::swap(&mut first[i], &mut second[j]);
                    }
                } else {
                    // The ordinary draw advances even if there is no core to swap.
                    let j = rng.index(second.len());
                    if !second.is_empty() {
                        std::mem::swap(&mut first[i], &mut second[j]);
                    }
                }
                continue;
            }
            if second.contains(&bond) {
                continue;
            }
        }
        if !drawn.contains(&bond) {
            force_ban(&mut drawn, &targets, bond, |len| rng.index(len));
            changed = true;
        }
    }
    if changed {
        rebuild_pool(g, drawn);
    }
}

fn read_weights(key: &str) -> Option<Weights> {
    let value = std::env::var(key).ok()?;
    let weights: Weights = value
        .split(',')
        .filter_map(|entry| {
            let (bond, weight) = entry.split_once(':')?;
            Some((bond.trim().to_string(), weight.trim().parse().ok()?))
        })
        .collect();
    if weights.is_empty() {
        panic!("{key}={value}: expected bondId:weight,…");
    }
    Some(weights)
}

fn ban_w_cfg() -> &'static Option<Weights> {
    static WEIGHTS: OnceLock<Option<Weights>> = OnceLock::new();
    WEIGHTS.get_or_init(|| read_weights("SH_BAN_W"))
}

fn core_ban_w_cfg() -> &'static Option<Weights> {
    static WEIGHTS: OnceLock<Option<Weights>> = OnceLock::new();
    WEIGHTS.get_or_init(|| read_weights("SH_CORE_BAN_W"))
}

/// SH_CORE_GROUP lists preferred cores in priority order.
fn core_group_pref() -> &'static [String] {
    static C: OnceLock<Vec<String>> = OnceLock::new();
    C.get_or_init(|| {
        std::env::var("SH_CORE_GROUP")
            .map(|v| {
                v.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// The controller's "_all" flag is read on the first selected match, which may
/// be later than the initial read of the probabilities and weights.
fn dyn_ban_all() -> bool {
    static C: OnceLock<bool> = OnceLock::new();
    *C.get_or_init(|| {
        std::env::var("ECON_DYNBAN_FILE")
            .ok()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("_all").and_then(|x| x.as_f64()))
            .map(|x| x > 0.0)
            .unwrap_or(false)
    })
}

/// ECON_DYNBAN enables the controller. Its JSON file can override the probability
/// with "_p" and supplies the weights in bond ID order.
fn dyn_ban_cfg() -> &'static Option<(f64, Weights)> {
    static C: OnceLock<Option<(f64, Weights)>> = OnceLock::new();
    C.get_or_init(|| {
        let p: f64 = std::env::var("ECON_DYNBAN").ok()?.trim().parse().ok()?;
        if !(p > 0.0) {
            return None;
        }
        let file = std::env::var("ECON_DYNBAN_FILE").ok()?;
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("ECON_DYNBAN_FILE {file}: {e}"));
        let v: Value =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("ECON_DYNBAN_FILE {file}: {e}"));
        let mut w: Weights = v
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| !k.starts_with('_'))
                    .filter_map(|(k, x)| x.as_f64().map(|x| (k.clone(), x)))
                    .collect()
            })
            .unwrap_or_default();
        let p = v.get("_p").and_then(|x| x.as_f64()).unwrap_or(p);
        w.sort_by(|a, b| a.0.cmp(&b.0));
        Some((p, w))
    })
}

#[cfg(test)]
mod tests {
    use super::BanRng;

    #[test]
    fn fractional_draw_uses_the_high_24_bits() {
        let mut rng = BanRng(0x1234_5678);
        assert_eq!(rng.next(), 0x754327 as f64 / 16_777_216.0);
    }

    #[test]
    fn weighted_draw_keeps_order_and_stops_when_exhausted() {
        let mut rng = BanRng(0x1234_5678);
        let pool = vec![(1, 2.0), (2, 3.0), (3, 4.0), (4, 1.0)];
        assert_eq!(rng.draw(pool, 5), [2, 3, 1, 4]);
        assert_eq!(rng.0, 0x4b5c_952c);
    }
}
