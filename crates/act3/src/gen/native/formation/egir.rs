//! Static, directed devour graph on the public board. No battle, time steps,
//! outcome data, private RNG or tactical use of the settlement machinery.
use super::*;

const K: usize = 34;

#[derive(Deserialize)]
pub(super) struct Head {
    // Standardization is folded into the exported coefficients.
    weights: Vec<f32>,
    clip: f32,
    #[serde(default)]
    turns: bool,
}

impl Field<'_> {
    pub(super) fn egir_features(&self, p: &[usize]) -> [f32; K * 2] {
        let n = p.len();
        let edge = |i: usize| self.units[i].edges[p[i]];
        let mut from = [usize::MAX; 16];
        let mut sources = [0usize; 16];
        let mut count = 0;
        for (i, u) in self.units.iter().enumerate() {
            if !u.egir {
                continue;
            }
            sources[count] = i;
            count += 1;
            let front = edge(i).front;
            if let Some(t) = (0..n).find(|&j| edge(j).tile & front != 0) {
                from[i] = t;
            }
        }
        // A cycle's first source has priority. Continue through Egir only.
        // Summons are never considered operators or destinations of an edge.
        sources[..count].sort_unstable_by_key(|&i| self.tiles[p[i] / 4]);
        let mut closure = [0u16; 16];
        let mut incoming = [0u8; 16];
        let mut transfer = [0f32; 16];
        let mut block = [0f32; 16];
        for &i in &sources[..count] {
            let mut j = from[i];
            while j < n && j != i && closure[i] & (1 << j) == 0 && closure[j] & (1 << i) == 0 {
                closure[i] |= 1 << j;
                incoming[j] += 1;
                let u = &self.units[j];
                transfer[i] += u.base_atk / 1000.;
                block[i] += u.base_block;
                j = from[j];
            }
        }
        let mut a = [0f32; K * 2];
        let mut first = 0;
        let mut cover = 0;
        let mut protection = 0;
        let mut healer = 0;
        let mut stable = [1f32; 16];
        let mut revive_need = 0.;
        let mut support = [0f32; 16];
        for (i, u) in self.units.iter().enumerate() {
            let e = edge(i);
            if incoming[i] > 0 {
                // A smooth exposure feature, not a forecast of who will die.
                let st = &u.loadout.kit.stats;
                let bulk = st[1]
                    * if u.egir {
                        1.35 + 0.01 * self.egir_layers
                    } else {
                        1.
                    };
                let exposure =
                    (incoming[i] as f32 * (5000. - st[2]).max(250.) / (bulk + 500.)).min(2.);
                let risk = ((exposure - 0.45) * 1.2).clamp(0., 1.);
                if u.egir {
                    revive_need += risk;
                }
                let exposed = risk
                    * if u.egir && self.egir_tier >= 2. {
                        0.35
                    } else {
                        1.
                    };
                stable[i] = 1. - exposed;
                a[0] += u.tier;
                a[1] += 1.;
                a[2] += incoming[i] as f32 - 1.;
                a[3] += u.tier * flag(u.egir);
                a[4] += u.tier * flag(!u.egir);
                a[5] += u.power * exposed;
                a[6] += u.info.block * e.ground * exposed;
                a[7] += flag(u.info.heal) * exposed;
                a[8] += u.items * exposed;
                a[9] += u.elite * exposed;
                a[10] += exposure.min(1.);
                a[11] += transfer[i] * exposed;
                a[12] += flag(!u.egir) * exposed;
                a[13] += u.power * exposed * e.lane.min(5.);
            }
            if stable[i] >= 0.5 {
                if u.info.heal {
                    healer |= e.hit;
                } else {
                    cover |= e.hit;
                }
                if u.info.block > 0. || (u.melee && block[i] > 0.) {
                    protection |= e.tile;
                }
            }
        }
        a[14] = (revive_need - 3f32).max(0.);
        let weight = self
            .wave
            .lanes
            .iter()
            .map(|l| l.count.max(1.))
            .sum::<f32>()
            .max(1.);
        for lane in &self.wave.lanes {
            let part = lane.count.max(1.) / weight;
            if let Some(&tile) = lane.path.iter().find(|&&t| protection & t != 0) {
                first |= tile;
                a[15] += part;
                a[16] += part * flag(tile & healer != 0);
                a[17] += part * flag(tile & cover != 0);
                for (i, u) in self.units.iter().enumerate() {
                    let e = edge(i);
                    if e.tile == tile {
                        a[18] += part * (u.info.block + block[i]).min(6.);
                        a[19] += part * transfer[i].min(4.);
                    }
                    if !u.info.heal && e.hit & tile != 0 {
                        support[i] += part;
                    }
                }
            }
        }
        for (i, u) in self.units.iter().enumerate() {
            let e = edge(i);
            let load = transfer[i];
            let available = load * stable[i];
            let atk = available * flag(!u.info.heal);
            a[20] += load;
            a[21] = a[21].max(available);
            a[22] += flag(closure[i].count_ones() > 1);
            a[23] += available * flag(e.tile & healer != 0 && !u.info.immune);
            a[24] += atk * e.lane.min(6.);
            a[25] += atk * support[i];
            a[26] += atk * (size(e.skill & self.wave.ground)).min(8.);
            a[27] += atk * flag(u.info.crowd);
            a[28] += atk * flag(u.fly) * e.air.min(6.);
            a[29] += atk * flag(u.melee) * e.ground;
            a[30] += available * flag(u.info.heal) * size(e.hit & first);
            a[31] += flag(incoming[i] > 0) * stable[i] * u.tier;
            a[32] += atk / u.loadout.kit.stats[4].max(0.6);
            a[33] += available * flag(u.egir) * u.elite;
        }
        if self.egir_tier >= 2. {
            a.copy_within(0..K, K);
        }
        a
    }

    pub(super) fn egir_adjustments(&self, head: &Head, options: &[(&str, Vec<usize>)]) -> Vec<f32> {
        if self.wave.leader || self.egir_tier < 1. || head.weights.len() != K * 2 {
            return vec![];
        }
        let base = self.egir_features(&options[0].1);
        let limit = head.clip.max(0.);
        options
            .iter()
            .map(|(_, p)| {
                self.egir_features(p)
                    .iter()
                    .zip(base)
                    .zip(&head.weights)
                    .map(|((&v, b), w)| (v - b) * w)
                    .sum::<f32>()
                    .clamp(-limit, limit)
            })
            .collect()
    }

    // Only re-orient eligible operators on already legal tiles. Reward
    // concentrating transferred attack on guarded routes, while keeping
    // fragile healers and sole blockers out of a chain.
    pub(super) fn egir_turns(&self, head: &Head, options: &mut Vec<(&'static str, Vec<usize>)>) {
        if !head.turns || self.wave.leader || self.egir_tier < 1. {
            return;
        }
        let score = |p: &[usize], growth: f32| {
            let a = self.egir_features(p);
            let mut v = growth * a[0]
                - 0.33 * a[2]
                - 0.70 * a[5]
                - 0.35 * a[6]
                - 1.25 * a[7]
                - 0.60 * a[11]
                - 0.85 * a[14]
                + 1.1 * a[15]
                + 0.48 * a[16]
                + 0.25 * a[18]
                + 0.12 * a[19]
                + 0.10 * a[21]
                + 0.13 * a[23]
                + 0.070 * a[24]
                + 0.32 * a[25]
                + 0.043 * a[26]
                + 0.15 * a[27]
                + 0.08 * a[30]
                + 0.12 * a[32];
            for (i, u) in self.units.iter().enumerate() {
                if !u.egir {
                    continue;
                }
                let e = u.edges[p[i]];
                v += 0.07 * e.human
                    + 0.045 * e.rule
                    + 0.055 * e.lane * u.power
                    + 0.035 * size(e.skill & self.wave.ground) * u.power;
                if u.info.heal {
                    for (j, t) in self.units.iter().enumerate() {
                        v += 0.25 * flag(t.edges[p[j]].tile & e.hit != 0 && !t.info.immune);
                    }
                }
            }
            v
        };
        for (start, style, growth) in [
            ("keep", "egir-guard", 0.06),
            ("keep", "egir-chain", 0.31),
            ("focus", "egir-lane", 0.12),
        ] {
            let Some((_, mut p)) = options.iter().find(|(k, _)| *k == start).cloned() else {
                continue;
            };
            let mut best = score(&p, growth);
            for _ in 0..2 {
                let mut changed = false;
                for (i, u) in self.units.iter().enumerate() {
                    if !u.egir || u.pinned {
                        continue;
                    }
                    let old = p[i];
                    let mut choice = old;
                    for z in old / 4 * 4..old / 4 * 4 + 4 {
                        if z == old || !u.edges[z].legal {
                            continue;
                        }
                        p[i] = z;
                        let v = score(&p, growth);
                        if v > best + 0.001 {
                            choice = z;
                            best = v;
                        }
                    }
                    p[i] = choice;
                    changed |= choice != old;
                }
                if !changed {
                    break;
                }
            }
            if !options.iter().any(|(_, q)| q == &p) {
                options.push((style, p));
            }
        }
    }
}
