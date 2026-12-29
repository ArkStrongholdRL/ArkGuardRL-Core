//! Bounded tactics on the fixed roster. The Hungarian pass is for simultaneous
//! changes; the second pass takes account of the actual guards and other allies.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Red,
    Blue,
    Cross,
    Human,
    Rule,
    Growth,
    Rescue,
    Aim,
    Rotate,
    Safe,
}

use Style::*;

#[derive(Clone, Copy, Default)]
struct Focus {
    all: Cells,
    front: Cells,
    healed: Cells,
    first: Cells,
    attack: Cells,
    empty: Cells,
}

impl Field<'_> {
    fn focus(&self, p: &[usize], skip: usize) -> Focus {
        let mut f = Focus::default();
        for (i, u) in self.units.iter().enumerate() {
            if i == skip {
                continue;
            }
            let e = u.edges[p[i]];
            f.all |= e.tile;
            if u.info.block > 0. {
                f.front |= e.tile;
            }
            if u.info.heal {
                f.healed |= e.hit;
            } else {
                f.attack |= e.hit;
            }
        }
        for lane in &self.wave.lanes {
            if let Some(&pt) = lane.path.iter().find(|&&pt| pt & f.front != 0) {
                f.first |= pt;
            } else {
                f.empty |= lane.mask;
            }
        }
        f
    }

    fn anchor(&self, style: Style) -> Cells {
        let frac = match style {
            Red => 0.24,
            Blue => 0.73,
            _ => 0.51,
        };
        let can = self.tiles.iter().fold(0, |mask, &t| mask | bit(t));
        let mut at = 0;
        for l in &self.wave.lanes {
            let target = (l.path.len() - 1) as f32 * frac;
            if let Some((_, p)) = l
                .path
                .iter()
                .enumerate()
                .filter(|(_, p)| **p & can != 0)
                .min_by_key(|(i, _)| ((*i as f32 - target).abs() * 100.) as usize)
            {
                at |= *p;
            }
        }
        at
    }

    #[inline]
    fn merit(&self, u: &Unit, e: Edge, style: Style, f: Focus, target: Cells) -> f32 {
        let wave = &self.wave;
        let human = match style {
            Human => 5.,
            Safe => 1.7,
            _ => 0.5,
        };
        let rule = match style {
            Rule => 4.,
            Rescue => 1.2,
            _ => 0.2,
        };
        let mut score = e.human * human + e.rule * rule + e.safe * 0.6;
        let hold = flag(e.tile & target != 0);
        let enter = flag(e.tile & f.empty != 0);
        let far = flag(e.tile & wave.near == 0);
        let guarded = flag(e.tile & f.healed != 0 && !u.info.immune);
        let front = f.first | target;
        if u.info.block > 0. {
            score += (0.8 + 0.24 * u.info.block)
                * (0.85 * e.ground
                    + 1.6 * hold
                    + 1.6 * enter
                    + 0.65 * flag(e.tile & f.attack != 0)
                    + 0.85 * guarded);
        } else {
            score += 0.38 * guarded
                + if style == Safe {
                    2.2 * far - 2.6 * e.ground
                } else {
                    0.4 * far - 0.6 * e.ground
                };
        }
        if u.info.heal {
            score += 0.72 * size(f.all & e.hit)
                + 1.04 * size(e.hit & front)
                + 0.32 * size(f.front & e.hit);
        } else {
            let boss_weight = if style == Aim { 10. } else { 5. };
            let cover = match style {
                Red => 0.24 * e.lane + 0.64 * e.red,
                Blue => 0.29 * e.lane + 0.56 * e.blue,
                Cross => 0.19 * e.lane + 0.65 * e.blue.min(e.red) + 0.55 * size(e.hit & target),
                _ => 0.36 * e.lane + 0.12 * (e.red + e.blue),
            };
            let boost = (u.grow[0] + u.grow[1]).min(3.) * if style == Growth { 0.65 } else { 0.1 };
            score += u.power.min(1.8)
                * (cover
                    + size(e.hit & front) * 1.27
                    + e.air * (0.02 + 0.5 * wave.enemy[0])
                    + boss_weight * flag(e.giant > 0.)
                    + e.giant.min(3.) * 0.1);
            score += boost * (0.55 * e.lane + size(e.hit & front));
        }
        if u.info.aura || u.grow[2] > 0. {
            score += size(f.all & e.hit) * 0.7;
        }
        score
    }

    fn assemble(&self, style: Style) -> Option<Vec<usize>> {
        let (n, m) = (self.units.len(), self.tiles.len());
        let mut costs = vec![f32::INFINITY; n * m];
        let mut pick = vec![0; n * m];
        let target = self.anchor(style);
        for (i, u) in self.units.iter().enumerate() {
            let prior = if matches!(style, Human | Rule) {
                self.focus(&self.base, i)
            } else {
                Focus::default()
            };
            for (z, &e) in u.edges.iter().enumerate() {
                if !e.legal {
                    continue;
                }
                let q = i * m + z / 4;
                let mut score = self.merit(u, e, style, prior, target);
                if z == self.base[i] {
                    score += 0.55;
                }
                if score > -costs[q] {
                    costs[q] = -score;
                    pick[q] = z;
                }
            }
        }
        let cols = student::assign(&costs, n, m)?;
        Some(
            cols.iter()
                .enumerate()
                .map(|(i, &j)| pick[i * m + j])
                .collect(),
        )
    }

    // Contributions involving i; only these can change when i moves or turns.
    pub(super) fn relations(&self, p: &[usize], i: usize, z: usize) -> f32 {
        let a = &self.units[i];
        let mut v = 0.;
        let e = a.edges[z];
        for (j, b) in self.units.iter().enumerate() {
            if j == i {
                continue;
            }
            let w = p[j];
            let t = b.edges[w];
            if a.holder > 0 || a.info.prep != 0. || a.info.copy > 0 {
                let (pos, battle) = self.link(i, z, j, w);
                v += pos + battle;
            }
            if b.holder > 0 || b.info.prep != 0. || b.info.copy > 0 {
                let (pos, battle) = self.link(j, w, i, z);
                v += pos + battle;
            }
            if b.grow[2] > 0. && e.tile & t.hit != 0 {
                v += b.grow[2];
            }
            if a.grow[2] > 0. && t.tile & e.hit != 0 {
                v += a.grow[2];
            }
        }
        v
    }

    // Coordinate updates. Never break a summon's range constraint or move another
    // piece when optimizing one of the available adjacent cells.
    fn adjust(
        &self,
        mut p: Vec<usize>,
        style: Style,
        only_faces: bool,
        steps: usize,
    ) -> Vec<usize> {
        let target = if matches!(style, Blue | Red | Cross) {
            self.anchor(style)
        } else {
            0
        };
        let mut changed = 0u32;
        for _ in 0..steps {
            let mut best = (0.01, 0, 0);
            for (i, u) in self.units.iter().enumerate() {
                if changed & (1 << i) != 0 || u.pinned {
                    continue;
                }
                if style == Aim && !u.info.heal && u.edges[p[i]].giant > 0. {
                    continue;
                }
                let f = self.focus(&p, i);
                let origin = p[i];
                let rel = match style {
                    Growth => 0.95,
                    Aim => 0.035,
                    _ if self.wave.leader => 0.08,
                    _ => 0.33,
                };
                let cost = match style {
                    Rescue => 1.7,
                    Growth => 1.25,
                    Rotate => 0.22,
                    Human | Rule => 0.65,
                    _ => 0.55,
                };
                let score = |z: usize| {
                    let e = u.edges[z];
                    self.merit(u, e, style, f, target) + rel * self.relations(&p, i, z)
                };
                let prev = score(origin);
                for (z, &e) in u.edges.iter().enumerate() {
                    if z == origin
                        || !e.legal
                        || f.all & e.tile != 0
                        || (only_faces && z / 4 != origin / 4)
                    {
                        continue;
                    }
                    let mut gain =
                        score(z) - prev - cost * (if z / 4 == origin / 4 { 0.32 } else { 1. });
                    if style == Growth {
                        gain -= 1.8
                            * (u.edges[origin].ground - e.ground).max(0.)
                            * flag(u.info.block > 0.);
                    }
                    if gain > best.0 {
                        best = (gain, i, z);
                    }
                }
            }
            if best.0 <= 0.01 {
                break;
            }
            changed |= 1 << best.1;
            p[best.1] = best.2;
        }
        p
    }

    fn exchange(&self, style: Style) -> Vec<usize> {
        let p = &self.base;
        let n = p.len();
        let mut gain = 0.02;
        let mut out = p.clone();
        for i in 0..n {
            let u = &self.units[i];
            let f = self.focus(p, i);
            if u.pinned {
                continue;
            }
            for j in i + 1..n {
                let v = &self.units[j];
                if v.pinned || !u.edges[p[j]].legal || !v.edges[p[i]].legal {
                    continue;
                }
                let g = self.focus(p, j);
                let mut alt = p.clone();
                alt.swap(i, j);
                let value = |a: &[usize]| {
                    let m = self.merit(u, u.edges[a[i]], style, f, 0)
                        + self.merit(v, v.edges[a[j]], style, g, 0);
                    let rel = self.relations(a, i, a[i]) + self.relations(a, j, a[j]);
                    m + (if style == Growth { 0.95 } else { 0.12 }) * rel
                };
                let d = value(&alt) - value(p);
                if d > gain {
                    out = alt;
                    gain = d;
                }
            }
        }
        out
    }

    // Project a single exemplar onto new operators. A common template keeps
    // relative rows, the guards' line and the healer pocket together.
    fn reconstruct(&self, source: usize) -> Option<Vec<usize>> {
        let ctx = self.context.as_ref()?;
        let (_, _, _, slots) = ctx.patterns[source]?;
        let (n, m) = (self.units.len(), self.tiles.len());
        let mut cost = vec![f32::INFINITY; n * m];
        let mut pick = vec![0; n * m];
        for (i, u) in self.units.iter().enumerate() {
            let focus = self.focus(&self.base, i);
            let anchor = if source == 0 { Human } else { Rule };
            for (t, &tile) in self.tiles.iter().enumerate() {
                let mut same = [0f32; 4];
                for &(sid, role, z) in slots {
                    let dr = (z / 4 / 9) as i32 + 8 - tile / NC;
                    let dc = (z / 4 % 9) as i32 + 2 - tile % NC;
                    let dist = dr.abs() + dc.abs();
                    if dist > 2 {
                        continue;
                    }
                    let v = (if sid == u.sid {
                        12.
                    } else if role == u.info.role {
                        7.
                    } else {
                        4.
                    }) - dist as f32 * 4.;
                    for (d, x) in same.iter_mut().enumerate() {
                        *x = x.max(v + flag(d == z % 4) * 1.35);
                    }
                }
                for (d, &prior) in same.iter().enumerate() {
                    let z = t * 4 + d;
                    let e = u.edges[z];
                    if !e.legal {
                        continue;
                    }
                    let merit = prior
                        + self.merit(u, e, anchor, focus, 0) * 0.46
                        + flag(z == self.base[i]) * 0.6;
                    if merit > -cost[i * m + t] {
                        cost[i * m + t] = -merit;
                        pick[i * m + t] = z;
                    }
                }
            }
        }
        let cols = student::assign(&cost, n, m)?;
        Some(
            cols.iter()
                .enumerate()
                .map(|(i, &t)| pick[i * m + t])
                .collect(),
        )
    }

    // Try coordinated turns / one move around garrison donors and counter-
    // facing receivers. Refuse to discard an existing lane block or a giant hit.
    fn relay(&self, shift: bool) -> Vec<usize> {
        let mut q = self.base.clone();
        for _ in 0..2 {
            let mut best = (0.4, 0, 0);
            for (i, u) in self.units.iter().enumerate() {
                if u.pinned {
                    continue;
                }
                let f = self.focus(&q, i);
                let old = q[i];
                let a = u.edges[old];
                let score = |z| {
                    let e = u.edges[z];
                    let value = self.relations(&q, i, z);
                    let hit = e.lane * 0.16 + size(e.hit & f.first) * 0.9;
                    value
                        + if u.info.heal {
                            1.5 * size(e.hit & f.all)
                        } else {
                            hit * (1. + u.power) + e.air * 0.5
                        }
                };
                let prev = score(old);
                for (z, &e) in u.edges.iter().enumerate() {
                    if !e.legal || z == old || (!shift && z / 4 != old / 4) || e.tile & f.all != 0 {
                        continue;
                    }
                    if (u.info.block > 0. && e.ground < a.ground) || (a.giant > 0. && e.giant == 0.)
                    {
                        continue;
                    }
                    let v = score(z) - prev - if z / 4 != old / 4 { 2.2 } else { 0. };
                    if v > best.0 {
                        best = (v, i, z);
                    }
                }
            }
            if best.0 <= 0.4 {
                break;
            }
            q[best.1] = best.2;
        }
        q
    }

    // Spread healing across high damage operators and front blockers. If a
    // healer cannot cover the primary carry, try to fix that without moving it.
    fn sustain(&self) -> Vec<usize> {
        let mut q = self.base.clone();
        for (i, u) in self.units.iter().enumerate() {
            if !u.info.heal || u.pinned {
                continue;
            }
            let f = self.focus(&q, i);
            let value = |e: Edge| {
                let mut score = 0.;
                for (j, v) in self.units.iter().enumerate() {
                    if i == j || v.info.immune {
                        continue;
                    }
                    let tile = v.edges[q[j]].tile;
                    if tile & e.hit != 0 {
                        score += (0.6 + v.power + 1.2 * flag(f.first & tile != 0))
                            * if f.healed & tile != 0 { 0.5 } else { 1. };
                    }
                }
                score
            };
            let mut best = (value(u.edges[q[i]]) + 0.4, q[i]);
            for (z, &e) in u.edges.iter().enumerate() {
                if !e.legal || f.all & e.tile != 0 {
                    continue;
                }
                let v =
                    value(e) - 1.5 * flag(z / 4 != q[i] / 4) - flag(e.tile & self.wave.red != 0);
                if v > best.0 {
                    best = (v, z);
                }
            }
            q[i] = best.1;
        }
        q
    }

    fn contact(&self, move_one: bool) -> Vec<usize> {
        // BOSS10's aim/guard/healing constraints and V37's pressure at a first
        // block, measured on the actual allies from the base plan.
        let mut q = self.base.clone();
        let mut top = (0.16, 0, 0);
        for (i, u) in self.units.iter().enumerate() {
            if u.pinned || u.info.heal {
                continue;
            }
            let f = self.focus(&q, i);
            let a = q[i];
            let current = u.edges[a];
            let rank = |e: Edge| {
                let first = f.first | (f.empty & self.wave.blue);
                let giant = 10. * flag(e.giant > 0.);
                let pressure = size(e.hit & first) * 2.2
                    + e.lane * 0.35
                    + e.air * self.wave.enemy[0] * 1.25
                    + size(e.hit & f.attack & self.wave.ground) * 0.4;
                let guard = 1.2 * flag(e.tile & f.healed != 0 && !u.info.immune)
                    + flag(e.tile & self.wave.red == 0) * 0.45;
                giant + pressure + guard
            };
            let v = rank(current);
            let old = self.relations(&q, i, a);
            let mut best = (0.22, a);
            for (z, &e) in u.edges.iter().enumerate() {
                if !e.legal || e.tile & f.all != 0 || (!move_one && z / 4 != a / 4) || z == a {
                    continue;
                }
                if u.info.block > 0. && current.ground > e.ground {
                    continue;
                }
                let d = rank(e) - v - (if z / 4 == a / 4 { 0. } else { 1.85 });
                if d <= best.0 {
                    continue;
                }
                if !self.wave.leader && self.relations(&q, i, z) + 0.2 < old {
                    continue;
                }
                best = (d, z);
            }
            if best.1 == a {
                continue;
            }
            if !move_one {
                q[i] = best.1;
            } else if best.0 * u.power > top.0 {
                top = (best.0 * u.power, i, best.1);
            }
        }
        if move_one && top.0 > 0.16 {
            q[top.1] = top.2;
        }
        q
    }

    pub(super) fn options(&self) -> Vec<(&'static str, Vec<usize>)> {
        let mut opts = vec![("keep", self.base.clone())];
        let mut add = |name, p| {
            if !opts.iter().any(|(_, q)| *q == p) {
                opts.push((name, p))
            }
        };
        let n = self.units.len();
        add("turn", self.adjust(self.base.clone(), Rotate, true, n));
        add("guard", self.adjust(self.base.clone(), Rescue, false, 1));
        add("align", self.adjust(self.base.clone(), Human, false, 2));
        add(
            "swap",
            self.exchange(if self.wave.leader { Human } else { Growth }),
        );
        if self.wave.leader {
            if self.wave.body != 0 {
                add("body", self.adjust(self.base.clone(), Aim, false, 3));
                if let Some(x) = self.assemble(Aim) {
                    add("siege", self.adjust(x, Aim, true, n));
                }
            } else {
                let mut aim = self.base.clone();
                for (i, u) in self.units.iter().enumerate() {
                    let z = aim[i] / 4 * 4 + 1;
                    if !u.info.heal && u.edges[z].legal {
                        aim[i] = z;
                    }
                }
                add("volley", aim);
                add("gate", self.adjust(self.base.clone(), Blue, true, n));
            }
        } else {
            add("link", self.adjust(self.base.clone(), Growth, false, 1));
            add("grow", self.adjust(self.base.clone(), Growth, false, 3));
            add("cover", self.adjust(self.base.clone(), Safe, false, 2));
        }
        for (name, style) in [
            ("human", Human),
            ("rule", Rule),
            ("red", Red),
            ("blue", Blue),
            ("cross", Cross),
        ] {
            if style == Cross && self.wave.lanes.len() < 2 {
                continue;
            }
            if let Some(q) = self.assemble(style) {
                add(name, self.adjust(q, style, true, n));
            }
        }
        if self.context.is_some() {
            if let Some(p) = self.reconstruct(0) {
                add("mimic", p);
            }
            if let Some(p) = self.reconstruct(1) {
                add("manual", p);
            }
            add("sustain", self.sustain());
            add("salvo", self.contact(false));
            add("focus", self.contact(true));
            if !self.wave.leader {
                add("relay", self.relay(false));
                add("raise", self.relay(true));
            }
        }
        if self.detailed {
            self.coordinated(&mut opts);
        }
        opts
    }
}
