//! Retrieve an intact layout for a similar composition and stage. Its field is
//! adapted to the current legal tiles. The records contain no identities of
//! players, game seeds or outcomes of the request being served.
use super::*;
use crate::lpfeat::{LpEval, LpTab, LpUnit};

pub(super) type Pattern = (usize, i32, f32, Vec<(usize, usize, usize)>);
pub(super) type Library = HashMap<String, Vec<Pattern>>;

pub(super) struct Context<'a> {
    pub patterns: [Option<&'a Pattern>; 2],
    pub similarity: [f32; 2],
    table: &'a LpTab,
    ops: Vec<LpUnit>,
    bonds: &'a Value,
    pub composition: [f32; 8],
    base: [f32; 2],
}

impl<'a> Context<'a> {
    pub fn new(
        lib: &'a Library,
        g: &'a GenRs,
        s: &'a Value,
        f: &Feats,
        field: &Field,
    ) -> Option<Self> {
        let table = g.tab.lp.as_ref()?;
        let mut ops = vec![];
        for &i in &f.fsl {
            if f.kind[i] != K_FIELD {
                continue;
            }
            let p = &f.pieces[i];
            ops.push(LpUnit {
                form: p["id"].as_str()?.to_string(),
                t: p["t"].as_f64(),
                items: strs(&p["it"]),
                rec_bonds: g.tab.rec_of(p).map(|r| strs(&r["bonds"])),
            });
        }
        let mut composition = [0f32; 8];
        for b in s["bonds"].as_object()?.values() {
            if num(&b[1]) < 1. {
                continue;
            }
            composition[0] += 1. / 8.;
            composition[1] = composition[1].max(num(&b[0]) / 8.);
            composition[2] = composition[2].max(num(&b[2]) / 600.);
            composition[3] += flag(num(&b[1]) >= 2.) * 0.25;
        }
        let mut ids = [0u8; 192];
        let mut roles = [0u8; 5];
        for u in &field.units {
            ids[u.sid.min(191)] += 1;
            roles[u.info.role.min(4)] += 1;
            composition[4] += u.elite / 8.;
            composition[5] += u.items / 9.;
            composition[6] += u.tier / 40.;
            composition[7] += flag(u.holder != 0 || u.info.prep != 0. || u.info.copy != 0) / 4.;
        }
        let mut patterns = [None; 2];
        let mut similarity = [-100f32; 2];
        let group = format!("{}/{}", s["stage"].as_str()?, field.wave.phase);
        let n = ops.len() as f32;
        if let Some(rows) = lib.get(&group) {
            for p in rows {
                let (src, boss, weight, units) = p;
                if *src > 1 || units.is_empty() {
                    continue;
                }
                let mut taken = [0u8; 5];
                let mut exact = 0.;
                let mut role_match = 0.;
                for &(id, role, _) in units {
                    if id >= ids.len() || role >= roles.len() {
                        continue;
                    }
                    if ids[id] > 0 {
                        exact += 1.;
                    }
                    if taken[role] < roles[role] {
                        taken[role] += 1;
                        role_match += 1.;
                    }
                }
                let count = units.len() as f32;
                let same_boss = field.wave.leader && *boss == field.boss_id as i32;
                let v = (2. * exact + role_match) / (n.max(count)) - 0.23 * (n - count).abs()
                    + 0.55 * flag(same_boss)
                    + 0.24 * weight.sqrt();
                if v > similarity[*src] {
                    similarity[*src] = v;
                    patterns[*src] = Some(p);
                }
            }
        }
        let mut ctx = Self {
            ops,
            patterns,
            similarity,
            table,
            bonds: &s["bonds"],
            composition,
            base: [0.; 2],
        };
        ctx.base = ctx.layers(field, &field.base);
        Some(ctx)
    }

    fn layers(&self, f: &Field, p: &[usize]) -> [f32; 2] {
        let at: Vec<_> = p
            .iter()
            .map(|&z| {
                let t = f.tiles[z / 4];
                (t / NC, t % NC, z % 4)
            })
            .collect();
        let kind = match f.round {
            15 => "hidden",
            14 => "final",
            _ => "normal",
        };
        let mut e = LpEval::new(self.table, &self.ops, &at, Some(self.bonds), f.round, kind);
        let (perm, temp) = e.sums();
        [perm as f32, temp as f32]
    }

    pub fn extra(&self, f: &Field, p: &[usize], src: &str, gs: &mut Vec<f32>) {
        for name in [
            "mimic", "manual", "sustain", "salvo", "relay", "raise", "focus", "rescue",
        ] {
            gs.push(flag(src == name));
        }
        let new = if p == f.base {
            self.base
        } else {
            self.layers(f, p)
        };
        let diff = new[0] - self.base[0];
        gs.extend_from_slice(&[
            self.base[0] / 80.,
            self.base[1] / 40.,
            new[0] / 80.,
            new[1] / 40.,
            diff / 32.,
            (new[1] - self.base[1]) / 16.,
            flag(diff > 0.1),
            flag(diff < -0.1),
        ]);
        gs.extend(self.composition);
        for (i, pt) in self.patterns.iter().enumerate() {
            let mut geom = [0.; 4];
            if let Some((_, _, _, slots)) = pt {
                geom[0] = self.similarity[i] / 4.;
                for (u, &z) in f.units.iter().zip(p) {
                    let tile = f.tiles[z / 4];
                    for &(sid, role, j) in slots {
                        let (r, c) = (j / 4 / 9 + 8, j / 4 % 9 + 2);
                        if r as i32 * NC + c as i32 != tile {
                            continue;
                        }
                        geom[1] += 0.125;
                        geom[2] += flag(u.info.role == role) * 0.125;
                        geom[3] += flag(u.sid == sid) * 0.25 + flag(z % 4 == j % 4) * 0.0625;
                    }
                }
            }
            gs.extend(geom);
        }
    }
}
