//! Hard deployment constraints for stationary leaders and coordinated lane
//! defense. Only board geometry, incoming public waves and roster stats enter.
use super::*;

struct Domain {
    index: usize,
    positions: Vec<usize>,
    tiles: Cells,
}

impl Field<'_> {
    fn contact_paths_ok(&self, e: Edge, guards: Cells, leader: bool) -> bool {
        self.wave.lanes.iter().all(|l| {
            l.prefix(e.tile, e.near, leader)
                .is_none_or(|prefix| prefix & guards != 0)
        })
    }
    // A joint assignment: place the healers, reserve distinct cells for the
    // interceptors, and only then assign ranged damage to protected positions.
    fn fortify(&self, tactic: usize) -> Option<Vec<usize>> {
        let (aim, hold, heal, spread) = [
            (1., 0.24, 0.36, 0.),
            (0.8, 0.60, 0.48, 0.04),
            (0.8, 0.24, 0.65, 0.14),
        ][tactic];
        let mut possible = 0;
        let mut front = 0;
        let mut anchor = 0;
        let mut healer = false;
        let mut pinned = self.fixed;
        for (i, u) in self.units.iter().enumerate() {
            let base = u.edges[self.base[i]];
            if u.pinned {
                pinned |= base.tile;
            }
            if u.info.heal {
                healer = true;
                continue;
            }
            if u.power <= 0. {
                continue;
            }
            anchor |= base.tile;
            for e in &u.edges {
                if e.legal && e.giant > 0. {
                    possible |= e.tile;
                    if u.info.block > 0. {
                        front |= e.tile;
                    }
                }
            }
        }
        let flow = self.wave.lanes.iter().map(|l| l.count).fold(1f32, f32::max);
        let mut domains = vec![];
        let mut guard_possible = 0;
        for (i, u) in self.units.iter().enumerate() {
            let attack = !u.info.heal && u.power > 0.;
            let mut list = vec![];
            let mut tiles = 0;
            for (j, chunk) in u.edges.chunks_exact(4).enumerate() {
                let mut best = (f32::NEG_INFINITY, 0);
                for (d, &e) in chunk.iter().enumerate() {
                    let z = j * 4 + d;
                    if !e.legal || (!u.pinned && e.tile & pinned != 0) || (attack && e.giant == 0.)
                    {
                        continue;
                    }
                    let align =
                        0.6 * flag(z == self.base[i]) + 0.22 * flag(z / 4 == self.base[i] / 4);
                    let mut rank = align + 0.18 * e.human + 0.2 * e.rule + 0.1 * e.safe;
                    if u.info.heal {
                        rank += heal
                            * (size(e.hit & possible)
                                + 1.7 * size(e.hit & front)
                                + size(e.hit & anchor));
                        rank -= spread * size(e.near & front);
                        if e.hit & possible == 0 && possible != 0 {
                            continue;
                        }
                    } else {
                        rank +=
                            aim * (flag(e.skill & self.wave.body != 0) + e.giant.min(6.) * 0.22);
                        for l in &self.wave.lanes {
                            let w = l.count / flow;
                            rank += w
                                * (hold * flag(e.tile & l.mask != 0) * u.info.block.min(3.)
                                    + size(l.mask & e.hit) / l.path.len() as f32);
                        }
                        rank -= spread * size(e.near & anchor);
                    }
                    if u.info.heal {
                        list.push((rank, z));
                    } else if rank > best.0 {
                        best = (rank, z);
                    }
                    tiles |= e.tile;
                }
                if best.0.is_finite() {
                    list.push(best);
                }
            }
            if list.is_empty() {
                return None;
            }
            if u.info.block > 0. {
                guard_possible |= tiles;
            }
            list.sort_by(|a, b| b.0.total_cmp(&a.0));
            domains.push(Domain {
                index: i,
                positions: list.into_iter().map(|(_, z)| z).collect(),
                tiles,
            });
        }
        domains.sort_by_key(|d| {
            let u = &self.units[d.index];
            (
                if u.info.heal {
                    0
                } else if u.info.block > 0. {
                    1
                } else if u.power > 0. {
                    2
                } else {
                    3
                },
                d.tiles.count_ones(),
            )
        });
        let mut plan = self.base.clone();
        let mut budget = 2100;
        let last = domains
            .iter()
            .position(|d| !self.units[d.index].info.heal)
            .unwrap_or(domains.len());
        let all_heal = if healer { 0 } else { Cells::MAX };
        struct State {
            free: Cells,
            healed: Cells,
            guards: Cells,
        }
        fn solve(
            f: &Field,
            order: &[Domain],
            s: State,
            p: &mut [usize],
            limit: &mut i32,
            healers: usize,
            possible: Cells,
        ) -> bool {
            if order.is_empty() {
                return true;
            }
            if *limit <= 0 {
                return false;
            }
            let i = order[0].index;
            let u = &f.units[i];
            'places: for &z in &order[0].positions {
                let e = u.edges[z];
                if e.tile & s.free == 0 {
                    continue;
                }
                if !u.info.heal && u.power > 0. {
                    if e.tile & s.healed == 0 {
                        continue;
                    }
                    if !u.melee && !f.contact_paths_ok(e, s.guards, true) {
                        continue;
                    }
                }
                *limit -= 1;
                if *limit < 0 {
                    return false;
                }
                let healed = if u.info.heal {
                    s.healed | e.hit
                } else {
                    s.healed
                };
                let free = s.free & !e.tile;
                let guards = if u.info.block > 0. {
                    s.guards | e.tile
                } else {
                    s.guards
                };
                if healers <= 1 {
                    // Reject a placement immediately if it strands a subsequent
                    // attacker, or occupies the only tile of a pinned operator.
                    let mut union = 0;
                    for a in &order[1..] {
                        let v = &f.units[a.index];
                        let mut tiles = a.tiles & free;
                        if !v.info.heal && v.power > 0. {
                            tiles &= healed;
                        }
                        if tiles == 0 {
                            continue 'places;
                        }
                        union |= tiles;
                    }
                    if (union.count_ones() as usize) + 1 < order.len() {
                        continue;
                    }
                    if u.info.heal && possible != 0 && healed & possible & free == 0 {
                        continue;
                    }
                }
                p[i] = z;
                if solve(
                    f,
                    &order[1..],
                    State {
                        free,
                        healed,
                        guards,
                    },
                    p,
                    limit,
                    healers.saturating_sub(1),
                    possible,
                ) {
                    return true;
                }
            }
            false
        }
        solve(
            self,
            &domains,
            State {
                free: !self.fixed,
                healed: all_heal,
                guards: 0,
            },
            &mut plan,
            &mut budget,
            last,
            guard_possible,
        )
        .then_some(plan)
    }

    // Fix a front line first. All subsequent assignments see the *same*
    // intercept point, preceding cell, reserve and air routes on that lane.
    fn defended(&self, base: &[usize], bias: f32) -> Option<Vec<usize>> {
        let n = self.units.len();
        let m = self.tiles.len();
        let mut guards = 0;
        let mut protected = 0;
        let mut fixed = self.fixed;
        let mut rear_fire = 0;
        let mut healer = 0;
        for (u, &z) in self.units.iter().zip(base) {
            let e = u.edges[z];
            if u.info.block > 0. {
                guards |= e.tile;
            }
            if u.pinned || u.info.block > 0. {
                fixed |= e.tile;
            }
            if !u.loadout.mobile {
                if u.info.heal {
                    healer |= e.hit;
                } else if u.info.block == 0. {
                    rear_fire |= e.hit;
                }
            }
        }
        for l in &self.wave.lanes {
            if let Some(&a) = l.path.iter().find(|&&pt| pt & guards != 0) {
                protected |= a;
            }
        }
        let weight = self
            .wave
            .lanes
            .iter()
            .chain(&self.wave.flying)
            .map(|l| l.pressure)
            .sum::<f32>()
            .max(0.1);
        let mut costs = vec![f32::INFINITY; n * m];
        let mut best = vec![0; n * m];
        for (i, u) in self.units.iter().enumerate() {
            for (z, &e) in u.edges.iter().enumerate() {
                if !e.legal {
                    continue;
                }
                if u.info.block > 0. || u.pinned {
                    if z / 4 != base[i] / 4 {
                        continue;
                    }
                } else if e.tile & fixed != 0 {
                    continue;
                }
                let mut merit = 0.7 * flag(z == base[i])
                    + 0.52 * flag(z / 4 == base[i] / 4)
                    + 0.38 * e.human
                    + 0.25 * e.rule
                    + e.safe * 1.3;
                if u.loadout.mobile {
                    merit += 0.8 * flag(z == base[i]) - 0.2 * e.lane;
                } else if u.info.heal {
                    merit += 1.4 * size(e.hit & protected) + 0.6 * size(e.hit & guards);
                    for (j, v) in self.units.iter().enumerate() {
                        if j != i
                            && !v.info.immune
                            && !v.loadout.mobile
                            && e.hit & v.edges[base[j]].tile != 0
                        {
                            merit += 0.4 + 0.45 * v.power;
                        }
                    }
                } else {
                    for (l, fly) in self
                        .wave
                        .lanes
                        .iter()
                        .map(|l| (l, false))
                        .chain(self.wave.flying.iter().map(|l| (l, true)))
                    {
                        if fly && !u.fly {
                            continue;
                        }
                        let w = l.pressure / weight;
                        let guard = if fly {
                            None
                        } else {
                            l.path.iter().position(|&pt| pt & guards != 0)
                        };
                        let k = guard
                            .unwrap_or_else(|| ((l.path.len() - 1) as f32 * bias).round() as usize);
                        let stop = l.path[k];
                        let prev = if k > 0 { l.path[k - 1] } else { 0 };
                        let fire = flag(stop & e.hit != 0) + 1.5 * flag(prev & e.hit != 0);
                        let skill = flag(e.skill & (prev | stop) != 0);
                        let hits = size(e.hit & l.mask);
                        let mobile_boss = l.packs.iter().any(|q| q.boss);
                        let speed = if mobile_boss {
                            2.3
                        } else if fly {
                            1.65
                        } else {
                            1.
                        };
                        let approach =
                            l.path[..=k].iter().filter(|&&a| a & e.hit != 0).count() as f32;
                        let first = e.tile & stop != 0;
                        merit += speed
                            * w
                            * (0.48 * hits
                                + 0.62 * skill
                                + 0.31 * approach
                                + fire * if first { 0.15 } else { 1.2 });
                        if !first && rear_fire & stop == 0 && stop & e.hit != 0 {
                            merit += w * 1.35;
                        }
                    }
                    merit += flag(!u.info.immune && e.tile & healer != 0) * 0.68;
                    if self.wave.body != 0 {
                        merit +=
                            8. * flag(e.giant > 0.) + 1.2 * flag(e.skill & self.wave.body != 0);
                    }
                    merit += 0.16 * self.relations(base, i, z);
                }
                if guards != 0 && u.rear(e) && !self.contact_paths_ok(e, guards, self.wave.leader) {
                    merit -= 8.;
                }
                let k = i * m + z / 4;
                if -merit < costs[k] {
                    costs[k] = -merit;
                    best[k] = z;
                }
            }
        }
        let selected = student::assign(&costs, n, m)?;
        Some(
            selected
                .iter()
                .enumerate()
                .map(|(i, &j)| best[i * m + j])
                .collect(),
        )
    }

    pub(super) fn violations(&self, p: &[usize]) -> [i32; 3] {
        let mut heal = 0;
        let mut medics = false;
        let mut front = 0;
        let mut rear = 0;
        for (u, &z) in self.units.iter().zip(p) {
            let e = u.edges[z];
            if u.info.block > 0. {
                front |= e.tile;
            }
            if u.info.heal && !u.loadout.mobile {
                heal |= e.hit;
                medics = true;
            } else if u.info.block == 0. && !u.loadout.mobile && u.power > 0. {
                rear |= e.hit;
            }
        }
        let mut v = [0; 3];
        for (u, &z) in self.units.iter().zip(p) {
            let e = u.edges[z];
            if self.wave.body != 0 {
                if u.info.heal || u.power <= 0. {
                    continue;
                }
                v[0] += i32::from(e.giant == 0.);
                v[1] += i32::from(medics && e.tile & heal == 0);
                v[2] += i32::from(!u.melee && !self.contact_paths_ok(e, front, true));
            } else if front != 0 && u.rear(e) {
                let defended = if rear == 0 { front } else { front & rear };
                v[2] += i32::from(!self.contact_paths_ok(e, defended, false));
            }
        }
        v
    }
    pub(super) fn coordinated(&self, opts: &mut Vec<(&'static str, Vec<usize>)>) {
        let original = self.violations(&self.base);
        let mut add = |name, p: Vec<usize>| {
            if !opts.iter().any(|(_, q)| q == &p) {
                opts.push((name, p));
            }
        };
        if self.wave.body != 0 {
            for (j, name) in ["fort", "hold", "cluster"].into_iter().enumerate() {
                if let Some(p) = self.fortify(j) {
                    if self.violations(&p) == [0; 3] {
                        add(name, p);
                    }
                }
            }
        }
        let valid = |p: &[usize]| {
            self.violations(p)
                .iter()
                .zip(original)
                .all(|(&x, y)| x <= y)
        };
        if let Some(p) = self.defended(&self.base, 0.55) {
            if valid(&p) {
                add("intercept", p);
            }
        }
        let mut extra = vec![];
        for (name, p) in opts.iter() {
            let (tag, ratio) = match *name {
                "red" => ("entry", 0.25),
                "blue" => ("exit", 0.78),
                "cross" => ("junction", 0.54),
                _ => continue,
            };
            if let Some(x) = self.defended(p, ratio) {
                if valid(&x)
                    && !opts.iter().any(|(_, q)| q == &x)
                    && !extra.iter().any(|(_, q)| q == &x)
                {
                    extra.push((tag, x));
                }
            }
        }
        opts.extend(extra);
    }
}
