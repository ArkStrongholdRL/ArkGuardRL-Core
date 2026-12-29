//! Directed operator relationships and incoming traffic. A graph edge refers
//! to a particular ally in stable field order, never just an aggregate count.
use super::*;
pub(super) const UNIT: usize = 190;
pub(super) const GLOBAL: usize = 248;
pub(super) const PEERS: usize = 8;
pub(super) const ITEMS: usize = 4;
pub(super) const ENEMY: usize = 8;
const WAVES: usize = 16;
pub(super) const TIMED_GLOBAL: usize = GLOBAL + 10 * WAVES;
pub(super) const TIMED_UNIT: usize = UNIT + 3 * WAVES;
pub(super) const TIMED_ENEMY: usize = ENEMY + WAVES;

impl Unit {
    fn attacker(&self) -> bool {
        !self.info.heal && self.power > 0.
    }
    fn fixed(&self) -> bool {
        !self.loadout.mobile
    }
    pub(super) fn rear(&self, e: Edge) -> bool {
        self.fixed()
            && self.info.block <= 0.
            && (self.info.heal || (self.attacker() && (!self.melee || e.high)))
    }
    fn damage(&self, pack: &schedule::Pack) -> f32 {
        if !self.attacker() {
            return 0.;
        }
        let st = &self.loadout.kit.stats;
        if !self.loadout.known {
            return self.power;
        }
        let atk = if self.info.phys {
            (st[0] - pack.defense).max(st[0] * 0.05)
        } else {
            st[0] * (1. - pack.res / 100.).max(0.05)
        };
        atk * st[7] / st[4].max(0.2) / 500.
    }
}

fn lane_ids(l: &Lane) -> [f32; 2] {
    // Most numerous distinct enemies, ties kept in spawn order.
    let mut counts: Vec<(usize, f32)> = vec![];
    for q in &l.packs {
        if let Some(z) = counts.iter_mut().find(|z| z.0 == q.id) {
            z.1 += q.n;
        } else {
            counts.push((q.id, q.n));
        }
    }
    counts.sort_by(|a, b| b.1.total_cmp(&a.1));
    std::array::from_fn(|i| counts.get(i).map_or(0., |k| k.0 as f32))
}

fn time_features(l: &Lane, fly: bool) -> [f32; 12] {
    let mut f = [0.; 12];
    let n = l.packs.iter().map(|q| q.n).sum::<f32>().max(1.);
    for q in &l.packs {
        let w = q.n / n;
        f[0] += q.n / 25.;
        f[1] += w * (1. + q.hp / 3000.).ln() / 2.;
        f[2] += w * q.defense / 600.;
        f[3] += w * q.res / 60.;
        f[4] += w * flag(q.elite || q.bulk > 1.);
        f[5] += w * (q.range / 3.).min(2.);
        f[6] += w * q.tile_time() / 4.;
        f[7] += w * q.start / 40.;
        f[8] += w * q.last() / 50.;
        // Number in the front of the wave and the later reinforcement density.
        let early = if q.start > 12. {
            0.
        } else if q.step > 0. {
            (1. + ((12. - q.start) / q.step).floor()).min(q.n)
        } else {
            q.n
        };
        f[9] += early / n;
        f[10] += flag(q.boss);
    }
    f[11] = flag(fly);
    f
}

#[derive(Default)]
struct Contact {
    first: Cells,
    prior: Cells,
    backup: Cells,
    fire: f32,
    approach: f32,
    reserve: f32,
    shield: f32,
    synergy: f32,
    healed: f32,
    weight: f32,
    time: f32,
    rear: f32,
}
impl Field<'_> {
    pub(super) fn relational_features(
        &self,
        p: &[usize],
        edges: &[Edge],
        g: &mut Vec<f32>,
        units: &mut Vec<f32>,
    ) {
        let n = p.len();
        let w = &self.wave;
        let mut rows = vec![[0f32; UNIT - 98]; n];
        let mut team = [0.; 26];
        let mut peers = vec![[0u16; PEERS]; n];
        let mut enemy = [0.; ENEMY];
        let mut lanes = [[0.; 20]; 4];
        let mut heals = 0;
        let mut guards = 0;
        let mut support = 0;
        let mut any_rear = false;
        let mut total_power = 0.;
        let mut stationary = 0.;
        let mut aimed = 0.;
        let mut exposed = 0.;
        let mut accepted = 0.;
        let mut healed = 0.;
        let mut can_heal = false;
        let mut pressure = 0f32;
        let mut damage = 0.;
        let mut hps = 0.;
        for (i, u) in self.units.iter().enumerate() {
            let e = edges[i];
            let kit = &u.loadout.kit;
            let s = kit.stats;
            let ready = (s[8] - s[9]).max(0.);
            let r = &mut rows[i];
            r[..24].copy_from_slice(&[
                s[0] / 1000.,
                s[1] / 4000.,
                s[2] / 600.,
                s[3] / 50.,
                s[4] / 2.,
                s[5] / 150.,
                s[6] / 3.,
                s[7] / 2.,
                s[8] / 50.,
                s[9] / 50.,
                s[10] / 35.,
                s[11],
                s[12],
                s[13] / 2.,
                s[14] / 100.,
                s[15],
                ready / 40.,
                flag(u.loadout.mobile),
                flag(u.loadout.known),
                u.loadout.aura_speed / 20.,
                u.loadout.radius / 4.,
                u.loadout.boost - 1.,
                size(e.skill) / 20.,
                flag(e.high),
            ]);
            r[80..84].copy_from_slice(&u.loadout.items);
            if u.info.heal && u.fixed() {
                heals |= e.hit;
                can_heal = true;
                hps += s[0] / s[4].max(0.2) / 500.;
            }
            if u.info.block > 0. {
                guards |= e.tile;
            }
            if u.attacker() && u.fixed() && u.info.block == 0. {
                support |= e.hit;
                any_rear = true;
            }
            total_power += u.power;
            stationary += u.power * flag(u.fixed());
        }
        team[0] = flag(w.scheduled);
        team[1] = w.flying.len() as f32 / 2.;
        team[2] = self.units.iter().filter(|u| u.loadout.mobile).count() as f32 / 4.;
        team[3] = hps / 3.;
        let total_weight = w
            .lanes
            .iter()
            .chain(&w.flying)
            .map(|l| l.pressure)
            .sum::<f32>();
        let mut fire_min = f32::INFINITY;
        let mut stops = 0;
        let mut danger = 0;
        let mut halt = 0;
        let mut hweight = 0.;
        for (slot, (l, air)) in w
            .lanes
            .iter()
            .map(|l| (l, false))
            .chain(w.flying.iter().map(|l| (l, true)))
            .enumerate()
        {
            let mut a = Contact::default();
            let weight = if total_weight > 0. {
                l.pressure / total_weight
            } else {
                1. / w.lanes.len().max(1) as f32
            };
            a.weight = weight;
            let mut before = 0;
            let mut guarded = 0;
            let mut point = None;
            if !air {
                for (k, &pt) in l.path.iter().enumerate() {
                    if pt & guards == 0 {
                        continue;
                    }
                    if a.first == 0 {
                        a.first = pt;
                        point = Some(k);
                        a.prior = if k == 0 { 0 } else { l.path[k - 1] };
                    } else if pt != a.first && a.backup == 0 {
                        a.backup = pt;
                    }
                    if !any_rear || support & pt != 0 {
                        guarded |= pt;
                    }
                }
            }
            let limit = point.unwrap_or(l.path.len() - 1);
            for &pt in &l.path[..=limit] {
                before |= pt;
            }
            stops |= a.first;
            halt |= a.prior;
            let mut peak = 0f32;
            let mut best_zone = 0;
            let mut multi = 0.;
            let mut cover = 0.;
            for &pt in &l.path {
                let mut pow = 0.;
                let mut count = 0;
                for (u, &e) in self.units.iter().zip(edges) {
                    if (!air || u.fly) && u.fixed() && u.attacker() && pt & e.hit != 0 {
                        pow += u.power;
                        count += 1;
                    }
                }
                if pow > peak {
                    peak = pow;
                    best_zone = pt;
                }
                multi += flag(count >= 2);
                cover += flag(count > 0);
            }
            let mass = l.packs.iter().map(|q| q.n).sum::<f32>().max(1.);
            let span = l.path.len() as f32;
            for q in &l.packs {
                a.time += (q.start + q.tile_time() * limit as f32) * q.n / mass;
            }
            let mut focus_count = 0.;
            for (i, u) in self.units.iter().enumerate() {
                let e = edges[i];
                let r = &mut rows[i];
                let fixed = u.fixed();
                let attack = fixed && u.attacker() && (!air || u.fly);
                let last = e.tile == a.first;
                let back = u.rear(e);
                let hit = flag(e.hit & a.first != 0);
                let near = flag(e.hit & a.prior != 0);
                let contact = hit + 1.5 * near;
                let reach = size(e.hit & l.mask) / span;
                let skill = size(e.skill & l.mask) / span;
                let stop = flag(last);
                let mut mitigated = 0.;
                let mut timed = 0.;
                let ready = (u.loadout.kit.stats[8] - u.loadout.kit.stats[9]).max(0.);
                let duration = u.loadout.kit.stats[10].max(1.);
                for q in &l.packs {
                    mitigated += u.damage(q) * q.n / mass;
                    let arrival = q.tile_time() * limit as f32;
                    timed += q.n / mass
                        * flag(
                            q.last() + arrival >= ready && q.start + arrival <= ready + duration,
                        );
                }
                if slot < 4 {
                    let offset = 48 + slot * 8;
                    r[offset..offset + 8].copy_from_slice(&[
                        reach,
                        skill,
                        stop,
                        contact * 0.4,
                        flag(e.tile == a.backup),
                        flag(e.tile & l.mask != 0),
                        mitigated * reach * flag(attack),
                        timed * skill * flag(!air || u.fly),
                    ]);
                }
                r[24] += weight * contact * 0.4;
                r[25] += weight * stop;
                r[26] += weight * flag(e.tile == a.backup);
                r[27] += weight * flag(e.hit & best_zone != 0);
                r[28] += weight * reach * mitigated * flag(attack);
                r[29] += weight * skill * flag(!air || u.fly);
                r[30] += weight * flag(air && u.fly) * reach;
                r[31] += weight * flag(l.packs.iter().any(|q| q.boss)) * reach;
                r[32] += weight * flag(e.tile & a.prior != 0);
                if last {
                    a.shield += u.info.block;
                    a.healed += flag(e.tile & heals != 0 && !u.info.immune);
                }
                if attack && !last {
                    a.fire += hit * mitigated;
                    a.approach += mitigated * size(before & e.hit) / (limit as f32 + 1.);
                    a.reserve += mitigated * size(l.mask & !before & e.hit) / span;
                    a.synergy += contact * mitigated;
                    focus_count += hit;
                }
                if air {
                    continue;
                }
                let needs = if w.leader {
                    fixed && u.attacker() && !u.melee
                } else {
                    back
                };
                if let Some(prefix) = l.prefix(e.tile, e.near, w.leader) {
                    let safe = prefix & if w.leader { guards } else { guarded };
                    if needs {
                        r[33] += weight;
                        r[34] += weight * flag(safe == 0);
                        r[35] += flag(safe == 0) * 0.5;
                        if safe == 0 {
                            danger |= e.tile;
                            exposed += weight * u.power;
                            a.rear += 1.;
                        }
                    }
                    if needs && safe != 0 {
                        for (j, &ally) in edges.iter().enumerate() {
                            if i != j && ally.tile & safe != 0 {
                                peers[j][2] |= 1 << i;
                                peers[i][3] |= 1 << j;
                            }
                        }
                    }
                }
            }
            if slot < 4 {
                enemy[slot * 2..slot * 2 + 2].copy_from_slice(&lane_ids(l));
                lanes[slot][..12].copy_from_slice(&time_features(l, air));
                lanes[slot][12..].copy_from_slice(&[
                    a.shield / 3.,
                    flag(a.backup != 0),
                    a.healed,
                    a.fire / 3.,
                    a.approach / 3.,
                    a.reserve / 3.,
                    multi / span,
                    a.rear / 3.,
                ]);
            }
            let effective = if air { peak } else { a.fire + 0.5 * a.approach };
            fire_min = fire_min.min(effective);
            pressure = pressure.max(weight);
            damage += weight * effective;
            hweight += weight * a.healed;
            team[4] += weight * flag(a.first != 0);
            team[5] += weight * flag(a.backup != 0);
            team[6] += weight * a.synergy / 6.;
            team[7] += weight * multi / span;
            team[8] += weight * cover / span;
            team[9] += weight * a.rear / 3.;
            team[10] += weight * flag(focus_count >= 2.);
            team[11] += weight * a.time / 40.;
            team[12] += weight * a.reserve / 3.;
            team[13] += weight * peak / 5.;
            team[14] += weight * a.approach / 3.;
        }
        for (i, u) in self.units.iter().enumerate() {
            let e = edges[i];
            let r = &mut rows[i];
            let target = u.fixed() && !u.info.immune;
            let healing = target && e.tile & heals != 0;
            let miss = u.attacker() && e.hit & w.body == 0;
            if u.attacker() {
                aimed += flag(!miss) * u.power;
                accepted += flag(healing) * u.power;
                healed += flag(e.tile & heals != 0) * u.power;
            }
            r[36] = flag(healing);
            r[37] = flag(e.skill & w.body != 0);
            r[38] = flag(e.hit & stops != 0 && e.tile & stops == 0);
            r[39] = size(e.skill & (stops | halt)) * 0.5;
            r[40] = flag(e.tile & danger != 0);
            r[41] = flag(u.attacker() && can_heal && e.tile & heals == 0);
            r[42] = flag(miss && w.body != 0);
            for (j, v) in self.units.iter().enumerate() {
                if i == j {
                    continue;
                }
                let f = edges[j];
                if u.info.heal && f.tile & e.hit != 0 && u.fixed() && v.fixed() && !v.info.immune {
                    peers[i][0] |= 1 << j;
                    peers[j][1] |= 1 << i;
                    r[43] += v.power / 5.;
                    r[44] += flag(f.tile & stops != 0) * 0.5;
                }
                if u.attacker() && v.attacker() && u.fixed() && v.fixed() {
                    let common = e.hit & f.hit;
                    if common & (stops | halt | w.body) != 0 {
                        peers[i][4] |= 1 << j;
                        r[45] += v.power / 5.;
                    }
                    if common & (w.ground | if u.fly && v.fly { w.air } else { 0 }) != 0 {
                        peers[i][7] |= 1 << j;
                    }
                }
                if (u.info.aura && e.hit & f.tile != 0)
                    || (u.loadout.aura_speed > 0. && e.near & f.tile != 0)
                    || (u.loadout.kit.stats[15] > 0. && e.skill & f.tile != 0)
                {
                    peers[i][5] |= 1 << j;
                    r[46] += v.power / 5.;
                }
                let (a, b) = self.link(i, p[i], j, p[j]);
                if a + b > 0. {
                    peers[i][6] |= 1 << j;
                }
                if e.hit & f.tile != 0 && v.info.block > 0. {
                    r[47] += v.info.hp / 3.;
                }
            }
        }
        team[15..].copy_from_slice(&[
            pressure,
            damage / 5.,
            hweight,
            if fire_min.is_finite() {
                fire_min / 3.
            } else {
                0.
            },
            size(danger) / 3.,
            exposed / 3.,
            stationary / 8.,
            aimed / total_power.max(0.1),
            accepted / total_power.max(0.1),
            flag(can_heal) * (total_power - healed) / 5.,
            flag(w.body != 0) * (total_power - aimed) / 5.,
        ]);
        // Hide proposal provenance. These positions formerly identified an action
        // family and could turn an offline solver label into a shortcut.
        g[55..72].fill(0.);
        g[102..110].fill(0.);
        for (k, l) in w.lanes.iter().chain(w.flying.iter()).take(4).enumerate() {
            let ids = lane_ids(l);
            for j in 0..2 {
                let q = l.packs.iter().filter(|q| q.id == ids[j] as usize);
                let count = q.clone().map(|p| p.n).sum::<f32>();
                let mean = q.map(|p| (p.start + p.last()) * 0.5 * p.n).sum::<f32>() / count.max(1.);
                g[55 + 4 * k + j * 2] = count / 25.;
                g[55 + 4 * k + j * 2 + 1] = mean / 40.;
            }
            g[102 + 2 * k] = l.pressure / total_weight.max(1.);
            g[103 + 2 * k] = l.path.len() as f32 / 15.;
        }
        g.extend(team);
        g.extend(lanes.into_iter().flatten());
        if let Some(groups) = w.arrivals.as_ref() {
            let mut ids = [0f32; WAVES];
            let mut schedule = [0f32; WAVES * 9];
            let mut coverage = vec![[0f32; WAVES * 3]; n];
            // Align one slot per public group, not one per path or enemy id.
            // Repeated groups on one lane therefore have independent windows.
            for (k, arrival) in groups.iter().take(WAVES).enumerate() {
                let q = &arrival.pack;
                ids[k] = q.id as f32;
                let air = arrival.air;
                let stationary = arrival.area != 0;
                let mut overlap = 0u32;
                let mut seen = 0u32;
                let length = if stationary {
                    1
                } else {
                    arrival.path.len().max(1)
                };
                let mut power = 0.;
                // Compute the common stopping tile once for the entire squad.
                let stop = if air || q.boss || arrival.part {
                    None
                } else {
                    arrival.path.iter().position(|pt| pt & guards != 0)
                };
                for j in 0..length {
                    let tile = if stationary {
                        arrival.area
                    } else {
                        arrival.path.get(j).copied().unwrap_or_default()
                    };
                    let mut count = 0;
                    let mut local = 0.;
                    for (i, (u, &e)) in self.units.iter().zip(edges).enumerate() {
                        if !u.fixed() || (air && !u.fly && !u.info.heal) {
                            continue;
                        }
                        let hit = tile & e.hit != 0;
                        let offset = k * 3;
                        let r = &mut coverage[i][offset..offset + 3];
                        let importance = if stop == Some(j) {
                            1.
                        } else {
                            1. / length as f32
                        };
                        if hit {
                            r[0] += importance;
                            if u.attacker() {
                                count += 1;
                                local += u.power;
                                r[1] += importance * u.damage(q);
                            }
                        }
                        if tile & e.skill != 0 {
                            let st = &u.loadout.kit.stats;
                            let ready = (st[8] - st[9]).max(0.);
                            let pass = q.tile_time() * j as f32;
                            let timing = stationary
                                || (q.last() + pass >= ready
                                    && q.start + pass <= ready + st[10].max(1.));
                            r[2] += importance * (0.5 + 0.5 * flag(timing));
                        }
                    }
                    seen += u32::from(count > 0);
                    overlap += u32::from(count >= 2);
                    power += local / length as f32;
                }
                let tag = if q.boss {
                    1.
                } else if arrival.part {
                    0.75
                } else if air {
                    0.5
                } else if q.elite {
                    0.25
                } else {
                    0.
                };
                schedule[k * 9..(k + 1) * 9].copy_from_slice(&[
                    q.n / 15.,
                    q.start / 45.,
                    q.last() / 60.,
                    arrival.route as f32 / 12.,
                    (arrival.origin.0 - 10) as f32 / 4.,
                    (arrival.origin.1 - 6) as f32 / 5.,
                    tag,
                    (seen + overlap) as f32 / (length * 2) as f32,
                    power / 5.,
                ]);
            }
            g.extend(schedule);
            g.extend(enemy);
            g.extend(ids);
            let old = std::mem::take(units);
            units.reserve(n * TIMED_UNIT);
            for (i, base) in old.chunks_exact(98).enumerate() {
                units.extend_from_slice(base);
                units.extend_from_slice(&rows[i][..80]);
                units.extend_from_slice(&coverage[i]);
                units.extend_from_slice(&rows[i][80..84]);
                units.extend(peers[i].iter().map(|&x| x as f32));
            }
            debug_assert_eq!(g.len(), TIMED_GLOBAL);
            debug_assert_eq!(units.len(), n * TIMED_UNIT);
            return;
        }
        g.extend(enemy);
        let old = std::mem::take(units);
        units.reserve(n * UNIT);
        for (i, base) in old.chunks_exact(98).enumerate() {
            for j in 0..PEERS {
                rows[i][84 + j] = peers[i][j] as f32;
            }
            units.extend_from_slice(base);
            units.extend_from_slice(&rows[i]);
        }
        debug_assert_eq!(g.len(), GLOBAL);
        debug_assert_eq!(units.len(), n * UNIT);
    }
}
