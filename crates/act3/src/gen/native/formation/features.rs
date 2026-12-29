//! Coverage, guard order, heal/attack overlaps and directed garrison edges.
//! The offline encoder and the in-process selector share this implementation.
use super::*;

pub(super) struct Features {
    pub global: Vec<f32>,
    pub units: Vec<f32>,
}

const FAMILIES: [&str; 17] = [
    "keep", "turn", "guard", "align", "swap", "body", "siege", "volley", "gate", "link", "grow",
    "cover", "human", "rule", "red", "blue", "cross",
];

impl Field<'_> {
    pub(super) fn features(&self, p: &[usize], src: &str) -> Features {
        let w = &self.wave;
        let mut gs = vec![
            self.round as f32 / 15.,
            self.lp / 25.,
            self.layers / 600.,
            self.units.len() as f32 / 8.,
            w.count / 32.,
            w.lanes.len() as f32 / 2.,
            size(w.ground) / 15.,
            size(w.air) / 15.,
            flag(w.leader),
            flag(w.shell),
            flag(w.body != 0),
            size(self.fixed) / 3.,
            flag(self.round == 15),
        ];
        gs.extend(w.enemy);
        for i in 0..16 {
            gs.push(flag(self.stage == i));
        }
        for i in 0..19 {
            gs.push(flag(self.boss_id == i && w.leader));
        }
        for action in FAMILIES {
            gs.push(flag(src == action));
        }
        let n = p.len();
        let edges: Vec<_> = p
            .iter()
            .enumerate()
            .map(|(i, &z)| self.units[i].edges[z])
            .collect();
        let mut all = 0;
        let mut blockers = 0;
        let mut healers = 0;
        let mut heal = 0;
        let mut fire = 0;
        let mut fly = 0;
        let mut guns = 0.;
        let mut direct = 0.;
        let mut human = 0.;
        let mut rule = 0.;
        let mut first = 0;
        let mut risk = 0;
        let mut protects = 0;
        let mut weak = f32::INFINITY;
        let mut best = 0f32;
        let mut weakest = f32::INFINITY;
        let mut air_power = 0.;
        let mut centres = 0;
        let mut lane_coverage = 0.;
        let mut moves = 0.;
        let mut turns = 0.;
        let mut active = 0.;
        for (i, u) in self.units.iter().enumerate() {
            let e = edges[i];
            all |= e.tile;
            if u.info.block > 0. {
                blockers |= e.tile;
            }
            if u.info.heal {
                healers |= e.tile;
                heal |= e.hit;
            } else {
                fire |= e.hit;
                if u.fly {
                    fly |= e.hit;
                }
                guns += u.power;
                direct += u.power * flag(e.giant > 0.);
                air_power += u.power * e.air;
            }
            human += e.human;
            rule += e.rule;
            moves += flag(p[i] / 4 != self.base[i] / 4);
            turns += flag(p[i] % 4 != self.base[i] % 4);
            active += u.active;
        }
        for l in &w.lanes {
            let mut protected = false;
            let mut total = 0.;
            let mut concentration = 0f32;
            for &pt in &l.path {
                if !protected {
                    if pt & blockers != 0 {
                        first |= pt;
                        protected = true;
                    }
                    risk |= pt;
                    if let Some(t) = self.tiles.iter().find(|&&t| bit(t) == pt) {
                        risk |= around(*t);
                    }
                } else {
                    protects |= pt;
                }
                let mut pow = 0.;
                for (u, e) in self.units.iter().zip(&edges) {
                    if e.hit & pt != 0 {
                        pow += u.power;
                    }
                }
                total += pow;
                concentration = concentration.max(pow);
                if pow > guns * 0.5 {
                    centres |= pt;
                }
            }
            weak = weak.min(concentration);
            best = best.max(concentration);
            weakest = weakest.min(total);
            lane_coverage += total;
        }
        if w.lanes.is_empty() {
            weak = 0.;
            weakest = 0.;
        }
        let mut xs = Vec::with_capacity(100 * n);
        let mut pose = 0.;
        let mut links = 0.;
        let mut contact = 0.;
        let mut layers = 0.;
        let mut hurt = 0.;
        let mut hpt = 0.;
        let mut unguarded = 0.;
        for (i, u) in self.units.iter().enumerate() {
            let e = edges[i];
            let z = p[i];
            let t = self.tiles[z / 4];
            let d = z % 4;
            let mut healed = 0.;
            let mut covers = 0.;
            let mut support = 0.;
            let mut friends = 0.;
            let mut join = 0.;
            let mut focused = 0.;
            let mut pos = 0.;
            let mut lp = 0.;
            let mut got = 0.;
            let mut got_pos = 0.;
            let mut maxpos = 0f32;
            let mut maxlp = 0f32;
            let mut overlap = 0.;
            let mut cloud = 0.;
            let mut nearpower = 0.;
            for (j, ally) in self.units.iter().enumerate() {
                if i == j {
                    continue;
                }
                let a = edges[j];
                let (prep, pot) = self.link(i, z, j, p[j]);
                let (backprep, backpot) = self.link(j, p[j], i, z);
                pos += prep;
                lp += pot;
                got += backpot;
                got_pos += backprep;
                maxlp = maxlp.max(self.links[i * n + j]);
                maxpos = maxpos.max(u.info.prep.abs() * ally.active);
                if u.info.copy > 0 {
                    maxpos = maxpos.max(ally.grants[u.info.copy - 1]);
                }
                if a.hit & e.tile != 0 {
                    healed += flag(ally.info.heal && !u.info.immune);
                    covers += ally.power;
                }
                if a.tile & e.hit != 0 {
                    friends += flag(!ally.info.immune);
                    support += ally.power;
                    if a.tile & first != 0 {
                        focused += ally.info.hp;
                    }
                }
                let common = size(a.hit & e.hit & w.ground);
                cloud += flag(common > 0.);
                overlap += common * ally.power;
                join += size(a.hit & e.hit & first) * ally.power;
                if a.tile & e.near != 0 {
                    nearpower += ally.power;
                }
            }
            let mut minlane = f32::INFINITY;
            let mut maxlane = 0f32;
            let mut touch = 0.;
            for lane in &w.lanes {
                let len = size(e.hit & lane.mask);
                minlane = minlane.min(len);
                maxlane = maxlane.max(len);
                touch += flag(len > 0.);
            }
            if w.lanes.is_empty() {
                minlane = 0.;
            }
            let exposed = flag(risk & e.tile != 0 && u.info.block == 0.);
            let first_guard = flag(first & e.tile != 0);
            let hitfirst = size(e.hit & first);
            let on_centre = size(e.hit & centres);
            let reach = size(e.hit & all);
            let growth = (u.grow[0] * (e.lane + on_centre + hitfirst * 2.)).min(u.cap[0])
                + (u.grow[2] * reach).min(u.cap[2]);
            let h = flag(healed > 0.);
            hpt += h * u.power;
            hurt += first_guard * (1. - h) * flag(!u.info.immune);
            unguarded += exposed * u.power;
            pose += pos;
            links += lp;
            layers += growth;
            contact += hitfirst * u.power;
            // Unit id is the first entry and has its own lookup table.
            xs.extend_from_slice(&[
                u.sid as f32,
                u.tier / 6.,
                u.elite,
                u.items / 3.,
                u.info.dps,
                u.info.hp,
                u.info.block / 3.,
                flag(u.info.heal),
                flag(u.info.immune),
                flag(u.melee),
                flag(u.fly),
                flag(u.info.crowd),
                flag(u.info.phys),
                flag(u.info.aura),
                u.info.role as f32 / 4.,
                u.power,
                u.active / 3.,
                flag(u.pinned),
                size(e.hit) / 16.,
                u.info.prep / 6.,
                u.info.copy as f32 / 3.,
                u.holder as f32 / 3.,
                maxlp / 20.,
                maxpos / 20.,
            ]);
            for g in u.grow {
                xs.push(g / 4.);
            }
            for c in u.cap {
                xs.push(c / 20.);
            }
            xs.extend_from_slice(&[
                (t / NC - 10) as f32 / 2.,
                (t % NC - 6) as f32 / 3.,
                flag(d == 0),
                flag(d == 1),
                flag(d == 2),
                flag(d == 3),
                e.lane / 8.,
                e.red / 4.,
                e.blue / 4.,
                e.air / 8.,
                e.giant / 8.,
                flag(e.giant > 0.),
                e.ground,
                e.safe,
                e.human,
                e.rule,
                e.progress,
                flag(e.tile & w.near != 0),
                flag(e.tile & risk != 0),
                flag(e.tile & protects != 0),
                flag(e.front & w.ground != 0),
                flag(e.front & all != 0),
                flag(e.back & all != 0),
                size(e.near & all) / 8.,
                nearpower / 5.,
                size(e.near & blockers) / 4.,
                reach / 8.,
                friends / 6.,
                support / 5.,
                first_guard,
                hitfirst / 2.,
                on_centre / 4.,
                minlane / 6.,
                maxlane / 8.,
                touch / 2.,
                h,
                healed / 2.,
                covers / 4.,
                focused / 2.,
                overlap / 25.,
                join / 4.,
                cloud / 6.,
                pos / 12.,
                lp / 16.,
                got / 16.,
                got_pos / 12.,
                growth / 12.,
                exposed,
                flag(e.tile & w.red != 0),
                flag(e.tile & w.blue != 0),
                u.power * e.lane / 8.,
                u.power * e.air / 8.,
                u.power * hitfirst / 2.,
                u.power * flag(e.giant > 0.),
                h * u.power,
                flag(u.info.heal) * hitfirst / 2.,
                flag(u.info.heal) * support / 5.,
                u.grow[0] * e.lane / 8.,
                u.grow[1] * e.lane / 8.,
                u.grow[2] * reach / 8.,
                flag(z / 4 != self.base[i] / 4),
                flag(z % 4 != self.base[i] % 4),
            ]);
        }
        gs.extend_from_slice(&[
            guns / 8.,
            direct / 8.,
            human / 6.,
            rule / 6.,
            size(all & heal) / 8.,
            size(healers) / 3.,
            size(blockers & w.ground) / 4.,
            size(blockers & w.ground & heal) / 4.,
            size(blockers & first) / 2.,
            size(heal & first) / 2.,
            size(centres) / 8.,
            size(fire & w.ground) / 15.,
            size(fly & w.air) / 15.,
            weak / 5.,
            best / 5.,
            weakest / 25.,
            lane_coverage / 40.,
            air_power / 25.,
            active / 15.,
            pose / 25.,
            links / 40.,
            contact / 6.,
            layers / 24.,
            hurt / 2.,
            hpt / 6.,
            unguarded / 4.,
            moves / 8.,
            turns / 8.,
            size(first & w.red) / 2.,
            size(first & w.blue) / 2.,
        ]);
        if let Some(ctx) = &self.context {
            ctx.extra(self, p, src, &mut gs);
        }
        if self.detailed {
            self.relational_features(p, &edges, &mut gs, &mut xs);
        }
        Features {
            global: gs,
            units: xs,
        }
    }
}

impl GenRs {
    /// Frame: four u32 dimensions followed by row-major f32 per candidate
    /// (global fields, then unit rows). No battle result is part of the input.
    pub fn encode_formations(&self, s: &Value) -> Option<Vec<u8>> {
        let model = self.formation.as_ref()?;
        let f = self.tab.feats(s, self.has_summon()).ok()?;
        let experience = s["actions"].is_array();
        let (parts, base) = if experience {
            (s["actions"].as_array()?, s["base"].as_array()?)
        } else {
            let a = s["cands"].as_array()?;
            (a, a.first()?["plan"].as_array()?)
        };
        let field = model.field(self, s, &f, base)?;
        let mut out = vec![];
        for c in parts {
            let x = if experience {
                let p: Vec<usize> = serde_json::from_value(c[1].clone()).ok()?;
                if p.len() != field.units.len()
                    || p.iter()
                        .enumerate()
                        .any(|(i, &z)| !field.units[i].edges.get(z).is_some_and(|e| e.legal))
                {
                    return None;
                }
                field.features(&p, c[0].as_str()?)
            } else {
                let p = field.from_plan(base, c["plan"].as_array()?)?;
                field.features(&p, c["src"].as_str().unwrap_or(""))
            };
            if out.is_empty() {
                for n in [
                    parts.len(),
                    field.units.len(),
                    x.global.len(),
                    x.units.len() / field.units.len(),
                ] {
                    out.extend_from_slice(&(n as u32).to_le_bytes());
                }
            }
            for v in x.global.iter().chain(&x.units) {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        Some(out)
    }
}
