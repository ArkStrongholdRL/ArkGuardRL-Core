//! One-pass operator assignment. Training and inference share the exact edge enumeration.
use super::*;

const H: usize = 32;
type Hidden = [f32; H];
type Input = [f32; 16];

#[derive(serde::Deserialize)]
pub(super) struct Student {
    unit: [Hidden; 16],
    edge: [Hidden; 16],
    sid: Vec<Hidden>,
    cell: Vec<Hidden>,
    stage: Vec<Hidden>,
    bias: Hidden,
    out: Hidden,
    interaction: Option<Interaction>,
    rounds: Option<Vec<u64>>,
}

#[derive(serde::Deserialize)]
struct Interaction {
    mix: [Hidden; H],
    team: [Hidden; H],
    rival: [Hidden; H],
    refine: [Hidden; H],
}

struct Board {
    slots: Vec<usize>,
    ids: Vec<usize>,
    units: Vec<Input>,
    // (row, tile * 4 + direction, board index, edge features)
    edges: Vec<(usize, usize, usize, Input)>,
}

fn eligible(s: &Value) -> bool {
    s["boss"] == false
        && !truthy(s.get("hidden"))
        && !s["summons"].as_array().is_some_and(|a| !a.is_empty())
}

fn board(c: &Ctx) -> Board {
    let f = c.f;
    let (ct, _) = f.start();
    let nt = f.tiles.len();
    let mut b = Board {
        slots: vec![],
        ids: vec![],
        units: vec![],
        edges: vec![],
    };
    let fs = f.sf.len() / f.sn;
    for (p, &s) in f.fsl.iter().enumerate() {
        if ct[s] != -1 {
            continue;
        }
        let row = b.slots.len();
        b.slots.push(s);
        b.ids.push(f.sid[s]);
        let mut u = [0.; 16];
        u[..8].copy_from_slice(&f.sf[s * fs..s * fs + 8]);
        u[8..14].copy_from_slice(&f.gl[..6]);
        u[14] = f.pcls[s] as f32;
        u[15] = f.rg[s].len() as f32 / 20.;
        b.units.push(u);
        for (j, &t) in f.tiles.iter().enumerate() {
            let tc = f.tcls[j];
            if ct.contains(&(j as i32))
                || !matches!((f.pcls[s], tc), (C_ANY, 1 | 2) | (C_MELEE, 1) | (C_HIGH, 2))
            {
                continue;
            }
            for d in 0..4 {
                let z = j * 4 + d;
                let k = p * nt * 4 + z;
                if f.xm.as_ref().is_some_and(|m| !m[k]) {
                    continue;
                }
                let mut e = [0.; 16];
                e[..7].copy_from_slice(&c.geo[k * GEO..k * GEO + GEO]);
                e[7..10].copy_from_slice(&f.route[t as usize]);
                e[10] = (t / NC - 9) as f32 / 9.;
                e[11] = (t % NC - 10) as f32 / 10.;
                e[12 + d] = 1.;
                b.edges.push((row, z, t as usize, e));
            }
        }
    }
    b
}

impl GenRs {
    pub fn student_example(&self, s: &Value, target: &Value) -> Option<Value> {
        if !eligible(s) {
            return None;
        }
        let f = self.tab.feats(s, self.has_summon()).ok()?;
        let b = board(&self.ctx(&f));
        if b.slots.is_empty() {
            return None;
        }
        let mut y = vec![];
        for (i, &slot) in b.slots.iter().enumerate() {
            let uid = if f.sm_on {
                match &f.rows[slot] {
                    Row::Op(u) => u,
                    _ => return None,
                }
            } else {
                &s["pieces"][slot]["uid"]
            };
            let a = target.as_array()?.iter().find(|a| &a[0] == uid)?;
            let t = tile_index(a[1].as_str()?)?;
            let z = f.tiles.iter().position(|&x| x == t)? * 4 + di(a[2].as_str()?)?;
            y.push(b.edges.iter().position(|&(r, v, _, _)| r == i && v == z)?);
        }
        Some(json!({"stage":f.stage,"sid":b.ids,"unit":b.units,"edges":b.edges,"y":y}))
    }
}

fn accumulate(h: &mut Hidden, x: &Input, w: &[Hidden; 16]) {
    for (&v, a) in x.iter().zip(w) {
        if v != 0. {
            for k in 0..H {
                h[k] += v * a[k];
            }
        }
    }
}

#[inline]
fn add_project(dest: &mut Hidden, src: &Hidden, w: &[Hidden; H]) {
    for (v, row) in src.iter().zip(w) {
        if *v != 0. {
            for k in 0..H {
                dest[k] += v * row[k];
            }
        }
    }
}

impl Student {
    pub(super) fn propose(&self, g: &GenRs, s: &Value, c: &Ctx) -> Option<Vec<Value>> {
        if !eligible(s) {
            return None;
        }
        if let Some(rounds) = &self.rounds {
            if !rounds.contains(&s["round"].as_u64()?) {
                return None;
            }
        }
        let f = c.f;
        let b = board(c);
        let n = b.slots.len();
        let nt = f.tiles.len();
        if n == 0 || n > nt {
            return None;
        }
        let mut context = self.bias;
        let stage = self.stage.get(f.stage)?;
        for k in 0..H {
            context[k] += stage[k];
        }
        for &id in &b.ids {
            let v = self.sid.get(id)?;
            for k in 0..H {
                context[k] += v[k] / n as f32;
            }
        }
        let mut units = vec![context; n];
        for (i, h) in units.iter_mut().enumerate() {
            accumulate(h, &b.units[i], &self.unit);
            for k in 0..H {
                h[k] += self.sid[b.ids[i]][k];
            }
        }
        if let Some(m) = &self.interaction {
            let mut team = [0.; H];
            for h in &units {
                for k in 0..H {
                    team[k] += h[k].max(0.) / n as f32;
                }
            }
            let mut shared = [0.; H];
            add_project(&mut shared, &team, &m.team);
            for h in &mut units {
                let mut merged = shared;
                add_project(&mut merged, h, &m.mix);
                *h = merged;
            }
        }
        let mut costs = vec![f32::INFINITY; n * nt];
        let mut dirs = vec![0; n * nt];
        let mut pool = vec![[0.; H]; nt];
        let mut counts = vec![0usize; nt];
        let mut activations = Vec::with_capacity(b.edges.len());
        for &(i, z, t, e) in &b.edges {
            let mut h = units[i];
            accumulate(&mut h, &e, &self.edge);
            let cell = self.cell.get(t)?;
            for k in 0..H {
                h[k] = (h[k] + cell[k]).max(0.);
            }
            if self.interaction.is_some() {
                for k in 0..H {
                    pool[z / 4][k] += h[k];
                }
                counts[z / 4] += 1;
            }
            activations.push(h);
        }
        if let Some(m) = &self.interaction {
            for (v, count) in pool.iter_mut().zip(counts) {
                if count == 0 {
                    continue;
                }
                let mut avg = *v;
                for x in &mut avg {
                    *x /= count as f32;
                }
                *v = [0.; H];
                add_project(v, &avg, &m.rival);
            }
        }
        for ((i, z, _, _), h) in b.edges.into_iter().zip(activations) {
            let final_h = if let Some(m) = &self.interaction {
                let mut v = pool[z / 4];
                add_project(&mut v, &h, &m.refine);
                v
            } else {
                h
            };
            let mut score = 0.;
            for k in 0..H {
                score += self.out[k] * final_h[k].max(0.);
            }
            let ix = i * nt + z / 4;
            if -score < costs[ix] {
                costs[ix] = -score;
                dirs[ix] = (z % 4) as i32;
            }
        }
        let (mut ct, mut cd) = f.start();
        for (i, j) in assign(&costs, n, nt)?.into_iter().enumerate() {
            ct[b.slots[i]] = j as i32;
            cd[b.slots[i]] = dirs[i * nt + j];
        }
        let plan = g.tab.plan_of(s, f, &ct, &cd)?;
        g.tab.plan_legal(s, &plan).is_none().then_some(plan)
    }
}

// Rectangular Hungarian algorithm. Missing edges cost infinity. Columns are scanned in
// board order, so equal scores have a deterministic resolution even for duplicate units.
pub(super) fn assign(cost: &[f32], n: usize, m: usize) -> Option<Vec<usize>> {
    let mut u = vec![0.; n + 1];
    let mut v = vec![0.; m + 1];
    let mut owner = vec![0; m + 1];
    let mut prev = vec![0; m + 1];
    for i in 1..=n {
        owner[0] = i;
        let mut j = 0;
        let mut seen = vec![false; m + 1];
        let mut slack = vec![f32::INFINITY; m + 1];
        loop {
            seen[j] = true;
            let r = owner[j];
            let (mut delta, mut next) = (f32::INFINITY, 0);
            for k in 1..=m {
                if seen[k] {
                    continue;
                }
                let x = cost[(r - 1) * m + k - 1] - u[r] - v[k];
                if x < slack[k] {
                    slack[k] = x;
                    prev[k] = j;
                }
                if slack[k] < delta {
                    delta = slack[k];
                    next = k;
                }
            }
            if !delta.is_finite() {
                return None;
            }
            for k in 0..=m {
                if seen[k] {
                    u[owner[k]] += delta;
                    v[k] -= delta;
                } else {
                    slack[k] -= delta;
                }
            }
            j = next;
            if owner[j] == 0 {
                break;
            }
        }
        while j != 0 {
            owner[j] = owner[prev[j]];
            j = prev[j];
        }
    }
    let mut result = vec![0; n];
    for j in 1..=m {
        if owner[j] != 0 {
            result[owner[j] - 1] = j - 1;
        }
    }
    Some(result)
}
