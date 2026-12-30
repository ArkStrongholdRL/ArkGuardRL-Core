//! Shared unit network with sum and maximum pooling. It predicts value differences
//! and one contextual policy logit for each plausible complete formation.
use super::features::Features;
use super::graph::{ENEMY, GLOBAL, ITEMS, PEERS, TIMED_ENEMY, TIMED_GLOBAL, TIMED_UNIT, UNIT};
use super::*;

#[derive(Deserialize)]
struct Params {
    g: usize,
    u: usize,
    width: usize,
    emb: Vec<f32>,
    #[serde(default)]
    item: Vec<f32>,
    #[serde(default)]
    enemy: Vec<f32>,
    // (row-major [in,out], bias)
    layers: Vec<(Vec<f32>, Vec<f32>)>,
}
#[derive(Deserialize)]
#[serde(try_from = "Params")]
struct Net {
    g: usize,
    u: usize,
    width: usize,
    emb: Vec<f32>,
    item: Vec<f32>,
    enemy: Vec<f32>,
    layers: Vec<Lin>,
}
impl TryFrom<Params> for Net {
    type Error = String;
    fn try_from(p: Params) -> Result<Self, String> {
        let (g, u, h) = (p.g, p.u, p.width);
        let graph = matches!((g, u), (GLOBAL, UNIT) | (TIMED_GLOBAL, TIMED_UNIT));
        let codes = if g == TIMED_GLOBAL {
            TIMED_ENEMY
        } else {
            ENEMY
        };
        if !(graph || (matches!(g, 102 | 134) && u == 98))
            || (graph
                && (p.layers.len() != 8 || p.item.len() != 128 * 8 || p.enemy.len() != 512 * 4))
            || (!graph && !matches!(p.layers.len(), 6 | 7))
            || !(16..=256).contains(&h)
            || p.emb.len() != 192 * 16
        {
            return Err("invalid formation network dimensions".into());
        }
        let mut layers = vec![];
        let ug = if graph {
            u - ITEMS - PEERS + 15 + 8
        } else {
            u + 15
        };
        let gg = if graph { g + 3 * codes } else { g };
        for ((k, o), (v, b)) in [
            (ug, h),
            (gg, h),
            (if graph { h + PEERS * 8 } else { h }, h),
            (gg + h * 2, h),
            (h, h),
            (h, 8),
            (h, h),
            (h, 8),
        ]
        .into_iter()
        .zip(p.layers)
        {
            if v.len() != k * o || b.len() != o {
                return Err("formation projection shape".into());
            }
            let w = Packed::from_kxo(&v, k, o);
            #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
            let w = {
                let mut w = w;
                w.enable_dense();
                w
            };
            layers.push(Lin { w, b });
        }
        Ok(Self {
            g,
            u,
            width: h,
            emb: p.emb,
            item: p.item,
            enemy: p.enemy,
            layers,
        })
    }
}

fn activate(x: &mut [f32]) {
    for v in x {
        *v = v.max(0.);
    }
}

impl Net {
    unsafe fn forward<I: Isa>(&self, features: &[Features], n: usize) -> Vec<f32> {
        let (u, h, m) = (self.u, self.width, features.len());
        let graph = matches!(self.g, GLOBAL | TIMED_GLOBAL);
        let codes = if self.g == TIMED_GLOBAL {
            TIMED_ENEMY
        } else {
            ENEMY
        };
        let g = if graph { self.g + 3 * codes } else { self.g };
        let raw = if graph { u - ITEMS - PEERS } else { u };
        let mut groups = Vec::with_capacity(m * g);
        let mut inp = Vec::with_capacity(m * n * (raw + 15 + if graph { 8 } else { 0 }));
        for f in features {
            assert_eq!((f.global.len(), f.units.len()), (self.g, n * u));
            if graph {
                groups.extend_from_slice(&f.global[..self.g - codes]);
                for &id in &f.global[self.g - codes..] {
                    let k = (id as usize).min(511) * 4;
                    groups.extend_from_slice(&self.enemy[k..k + 4]);
                }
            } else {
                groups.extend_from_slice(&f.global);
            }
            for row in f.units.chunks_exact(u) {
                inp.extend_from_slice(&row[1..raw]);
                let i = (row[0] as usize).min(191);
                inp.extend_from_slice(&self.emb[i * 16..(i + 1) * 16]);
                if graph {
                    let mut sum = [0.; 8];
                    for &id in &row[raw..raw + ITEMS] {
                        let k = (id as usize).min(127) * 8;
                        for (v, b) in sum.iter_mut().zip(&self.item[k..k + 8]) {
                            *v += b;
                        }
                    }
                    inp.extend(sum);
                }
            }
        }
        let project = |x: &[f32], rows: usize, j: usize, out: &mut [f32]| {
            let l = &self.layers[j];
            I::gemm(x, rows, &l.w, Some(&l.b), out);
        };
        let mut context = vec![0.; m * h];
        let mut hidden = vec![0.; m * n * h];
        project(&inp, m * n, 0, &mut hidden);
        project(&groups, m, 1, &mut context);
        for (chunk, cond) in hidden.chunks_exact_mut(n * h).zip(context.chunks_exact(h)) {
            for row in chunk.chunks_exact_mut(h) {
                for (v, &b) in row.iter_mut().zip(cond) {
                    *v += b;
                }
            }
        }
        if self.layers.len() >= 7 {
            let mut reference = vec![0.; n * h];
            project(&hidden[..n * h], n, 6, &mut reference);
            for chunk in hidden.chunks_exact_mut(n * h) {
                for (v, &val) in chunk.iter_mut().zip(&reference) {
                    *v += val;
                }
            }
        }
        activate(&mut hidden);
        let mut z = vec![0.; m * n * h];
        if graph {
            // Sum the learned ally messages on the eight directed adjacencies.
            // Iterate set bits rather than materialising a dense N by N matrix.
            let mut msg = vec![0.; m * n * 8];
            project(&hidden, m * n, 7, &mut msg);
            let stride = h + PEERS * 8;
            let mut edges = vec![0.; m * n * stride];
            for (b, f) in features.iter().enumerate() {
                for (i, row) in f.units.chunks_exact(u).enumerate() {
                    let k = b * n + i;
                    let out = &mut edges[k * stride..(k + 1) * stride];
                    out[..h].copy_from_slice(&hidden[k * h..(k + 1) * h]);
                    for (r, &bits) in row[u - PEERS..].iter().enumerate() {
                        let mut mask = (bits as usize) & ((1 << n) - 1);
                        let offset = h + r * 8;
                        while mask != 0 {
                            let j = mask.trailing_zeros() as usize;
                            let src = (b * n + j) * 8;
                            for f in 0..8 {
                                out[offset + f] += msg[src + f] * 0.5;
                            }
                            mask &= mask - 1;
                        }
                    }
                }
            }
            project(&edges, m * n, 2, &mut z);
        } else {
            project(&hidden, m * n, 2, &mut z);
        }
        activate(&mut z);
        let mut joint = vec![0.; m * (g + 2 * h)];
        for ((pool, group), piece) in joint
            .chunks_exact_mut(g + 2 * h)
            .zip(groups.chunks_exact(g))
            .zip(z.chunks_exact(n * h))
        {
            pool[..g].copy_from_slice(group);
            let (sum, peak) = pool[g..].split_at_mut(h);
            for row in piece.chunks_exact(h) {
                for i in 0..h {
                    sum[i] += row[i] * 0.25;
                    peak[i] = peak[i].max(row[i]);
                }
            }
        }
        project(&joint, m, 3, &mut context);
        activate(&mut context);
        project(&context, m, 4, &mut hidden[..m * h]);
        activate(&mut hidden[..m * h]);
        let mut out = vec![0.; m * 8];
        project(&hidden[..m * h], m, 5, &mut out);
        out
    }

    fn score(&self, g: &GenRs, features: &[Features], n: usize) -> Vec<f32> {
        unsafe {
            match g.isa {
                #[cfg(target_arch = "aarch64")]
                IsaKind::Neon => self.forward::<Neon>(features, n),
                #[cfg(target_arch = "x86_64")]
                IsaKind::Avx2 => self.forward::<Avx2>(features, n),
                #[cfg(target_arch = "x86_64")]
                IsaKind::Avx512 => self.forward::<Avx512>(features, n),
                _ => self.forward::<Scalar>(features, n),
            }
        }
    }
}

// Only used when a full seat is present. Standalone snapshots retain the
// original policy, rather than guessing counters or economy from unit ids.
#[derive(Deserialize)]
struct PrepHead {
    #[serde(default)]
    direct: bool,
    #[serde(default)]
    hidden: Vec<[f32; 8]>,
    #[serde(default)]
    bias: Vec<f32>,
    #[serde(default)]
    readout: Vec<f32>,
    #[serde(default)]
    next: f32,
    #[serde(default)]
    clip: f32,
}
impl PrepHead {
    fn score(&self, x: &[f32; 8]) -> f32 {
        let learned = self
            .hidden
            .iter()
            .zip(&self.bias)
            .zip(&self.readout)
            .map(|((w, b), v)| v * (b + w.iter().zip(x).map(|(a, z)| a * z).sum::<f32>()).tanh())
            .sum::<f32>();
        learned + self.next * x[1]
    }
}

impl Field<'_> {
    fn prep_input(&self, p: &[usize], phases: [f64; 2]) -> [f32; 8] {
        let mut x = [0.; 8];
        x[0] = phases[0] as f32;
        x[1] = phases[1] as f32;
        x[2] = self.round as f32 / 13.;
        let mut blockers = 0;
        for (i, u) in self.units.iter().enumerate() {
            let e = u.edges[p[i]];
            if u.info.block > 0. && !u.loadout.mobile {
                blockers |= e.tile;
            }
            if u.info.heal {
                for (j, v) in self.units.iter().enumerate() {
                    let t = v.edges[p[j]].tile;
                    if i != j && !v.info.immune && e.hit & t != 0 {
                        x[3] += 1.;
                        x[4] += flag(v.info.block > 0. && t & self.wave.ground != 0);
                    }
                }
            }
        }
        for l in &self.wave.lanes {
            let weight = l.count / self.wave.count.max(1.);
            let mut seen = 0;
            let mut k = 0;
            for &tile in &l.path {
                if tile & blockers == 0 || tile & seen != 0 {
                    continue;
                }
                seen |= tile;
                let mut fire = 0.;
                for (i, u) in self.units.iter().enumerate() {
                    if u.info.heal || u.loadout.mobile {
                        continue;
                    }
                    let e = u.edges[p[i]];
                    fire += u.power * (flag(e.hit & tile != 0) + 0.25 * flag(e.skill & tile != 0));
                }
                x[5 + k] += weight * (1. + fire).ln();
                k += 1;
                if k == 2 {
                    break;
                }
            }
            x[7] += weight * flag(k == 0);
        }
        x
    }
}

#[derive(Deserialize)]
struct Rule {
    #[serde(default)]
    prep_head: Option<PrepHead>,
    #[serde(default)]
    egir: Option<egir::Head>,
    weights: [f32; 8],
    threshold: f32,
    caution: f32,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    use_nets: Vec<usize>,
    #[serde(default)]
    penalty: [f32; 3],
    #[serde(default)]
    require_feasible: bool,
    #[serde(default)]
    proposals: usize,
    #[serde(default)]
    deltas: Vec<(usize, f32)>,
}
#[derive(Deserialize)]
pub(super) struct Policy {
    nets: Vec<Net>,
    rules: Vec<Option<Rule>>,
    #[serde(default)]
    patrol: Vec<Option<Rule>>,
}
impl Model {
    pub(in super::super) fn choose(
        &self,
        g: &GenRs,
        s: &Value,
        ctx: &Ctx<'_>,
        base: &[Value],
        training: Option<u64>,
        runners: Option<&mut Vec<(&'static str, Vec<Value>)>>,
        prep: Option<&crate::placement::Prep>,
    ) -> Option<(&'static str, Vec<Value>, Option<Value>)> {
        let policy = self.policy.as_ref()?;
        if policy.nets.is_empty()
            || policy.nets.iter().any(|net| {
                net.g
                    != if self.details.as_ref().is_some_and(|x| x.arrivals) {
                        TIMED_GLOBAL
                    } else if self.details.is_some() {
                        GLOBAL
                    } else if self.templates.is_some() {
                        134
                    } else {
                        102
                    }
            })
        {
            return None;
        }
        let f = ctx.f;
        let field = self.field(g, s, f, base)?;
        let rule = policy.rule(&field)?;
        let mut options = field.options();
        // Additional independent decodes use the existing context and fixed
        // uniforms. No game seed, battle state or outcome is part of the choice.
        if rule.proposals > 0 && field.units.len() >= 3 {
            let active = g.proposal_model(s);
            let mut rng = Pcg64::new(5833);
            let n = f.fsl.len() * 2;
            let draws: Vec<_> = (0..rule.proposals.min(12))
                .map(|_| (false, (0..n).map(|_| rng.next_f64() as f32).collect()))
                .collect();
            for (tiles, dirs) in active.decode_rows(ctx, &draws) {
                let Some(plan) = g.tab.plan_of(s, f, &tiles, &dirs) else {
                    continue;
                };
                let Some(p) = field.from_plan(base, &plan) else {
                    continue;
                };
                if options.iter().any(|(_, q)| q == &p)
                    || p.iter()
                        .enumerate()
                        .any(|(i, &z)| !field.units[i].edges[z].legal)
                {
                    continue;
                }
                if g.tab.plan_legal(s, &field.to_plan(base, &p)).is_none() {
                    options.push(("proposal", p));
                }
            }
        }
        if let Some(head) = &rule.egir {
            field.egir_turns(head, &mut options);
        }
        options.retain(|(name, _)| *name == "keep" || !rule.exclude.iter().any(|s| s == name));
        if options.len() <= 1 {
            return None;
        }
        let mut inputs = Vec::new();
        if let Some((head, prep)) = rule
            .prep_head
            .as_ref()
            .zip(prep)
            .filter(|_| !field.wave.leader && (2..=13).contains(&field.round) && field.lp > 10.)
        {
            let (first, _, _) = policy.rank(g, rule, &field, &options, None, &[])?;
            let to_plan = |p: &[usize]| {
                crate::placement::parse_plan(&Value::Array(field.to_plan(base, p))).ok()
            };
            let original = to_plan(&options[first].1)?;
            let mut offers = (prep.offers)(&original);
            if head.direct && training.is_none() {
                if let Some(p) = offers.pop() {
                    let rows = crate::placement::plan::plan_out(&p);
                    return Some(("positional", rows.as_array()?.clone(), None));
                }
            } else {
                for plan in offers {
                    let rows = crate::placement::plan::plan_out(&plan);
                    let Some(p) = field.from_plan(base, rows.as_array()?) else {
                        continue;
                    };
                    if !options.iter().any(|(_, q)| *q == p)
                        && p.iter()
                            .enumerate()
                            .all(|(i, &z)| field.units[i].edges[z].legal)
                        && g.tab.plan_legal(s, &field.to_plan(base, &p)).is_none()
                    {
                        options.push(("prep52", p));
                    }
                }
                for (_, p) in &options {
                    inputs.push(field.prep_input(p, (prep.score)(&to_plan(p)?)));
                }
            }
        }
        let (chosen, scores, mut trace) =
            policy.rank(g, rule, &field, &options, training, &inputs)?;
        if !inputs.is_empty() {
            if let Some(t) = &mut trace {
                t["prep_inputs"] = json!(inputs);
                // Keep the exact action order for optional paired rehearsal labels.
                t["prep_plans"] = json!(options.iter().map(|(_, p)| field.to_plan(base, p)).collect::<Vec<_>>());
            }
        }
        if let Some(out) = runners {
            // Best score first, for a caller that compares them by battle.
            let mut order: Vec<_> = (0..options.len()).filter(|&j| j != chosen).collect();
            order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
            for j in order {
                let plan = field.to_plan(base, &options[j].1);
                if g.tab.plan_legal(s, &plan).is_none() {
                    out.push((options[j].0, plan));
                }
            }
        }
        if let Some(item) = &mut trace {
            item["state"] = s.clone();
            item["base"] = json!(base);
            if rule.egir.is_some() && field.egir_tier > 0. && !field.wave.leader {
                item["egir"] = json!(options
                    .iter()
                    .map(|(_, p)| field.egir_features(p).to_vec())
                    .collect::<Vec<_>>());
            }
        }
        if chosen == 0 && training.is_none() {
            return None;
        }
        let (name, p) = &options[chosen];
        let plan = field.to_plan(base, p);
        g.tab
            .plan_legal(s, &plan)
            .is_none()
            .then_some((*name, plan, trace))
    }
}

impl Policy {
    /// Use the actual scheduled path, with the normal round rule as fallback
    /// when the snapshot omits groups or the policy has no mobile head.
    fn rule(&self, field: &Field) -> Option<&Rule> {
        let slot = field.round as usize;
        let wave = &field.wave;
        if wave.leader && wave.body == 0 {
            if let Some(Some(rule)) = self.patrol.get(slot) {
                if wave
                    .lanes
                    .iter()
                    .chain(&wave.flying)
                    .any(|lane| lane.packs.iter().any(|pack| pack.boss))
                {
                    return Some(rule);
                }
            }
        }
        self.rules.get(slot)?.as_ref()
    }

    fn rank(
        &self,
        g: &GenRs,
        rule: &Rule,
        field: &Field,
        options: &[(&str, Vec<usize>)],
        training: Option<u64>,
        inputs: &[[f32; 8]],
    ) -> Option<(usize, Vec<f32>, Option<Value>)> {
        let constraints = rule.require_feasible || rule.penalty.iter().any(|&a| a != 0.);
        let violations: Vec<_> = if constraints {
            options.iter().map(|(_, p)| field.violations(p)).collect()
        } else {
            vec![]
        };
        let force = rule.require_feasible && violations.iter().any(|&a| a == [0; 3]);
        let features: Vec<_> = options
            .iter()
            .map(|(name, p)| field.features(p, name))
            .collect();
        let mut sums = vec![(0f32, 0f32, 0f32); options.len()];
        let mut k = 0f32;
        for (id, net) in self.nets.iter().enumerate() {
            let ensemble = rule.use_nets.is_empty() || rule.use_nets.contains(&id);
            let weight: f32 = rule
                .deltas
                .iter()
                .filter(|(i, _)| *i == id)
                .map(|(_, x)| *x)
                .sum();
            if !ensemble && weight == 0. {
                continue;
            }
            k += flag(ensemble);
            let pred = net.score(g, &features, field.units.len());
            for (j, row) in pred.chunks_exact(8).enumerate().skip(1) {
                let x = (0..8)
                    .map(|k| rule.weights[k] * (row[k] - pred[k]))
                    .sum::<f32>();
                if ensemble {
                    sums[j].0 += x;
                    sums[j].1 += x * x;
                }
                // A clipped on-policy update learns a change relative to its
                // frozen initialization, separate from ensemble uncertainty.
                sums[j].2 += x * weight;
            }
        }
        if k == 0. {
            return None;
        }
        let mut trace = None;
        let bonus = rule
            .egir
            .as_ref()
            .map(|h| field.egir_adjustments(h, options))
            .unwrap_or_default();
        let offset = rule
            .prep_head
            .as_ref()
            .zip(inputs.first())
            .map(|(h, x)| (h, h.score(x)));
        let adjust = |j: usize, v: f32| {
            let v = if let Some((head, base)) = offset {
                let limit = head.clip.max(0.);
                v + (head.score(&inputs[j]) - base).clamp(-limit, limit)
            } else {
                v
            };
            let v = v + bonus.get(j).copied().unwrap_or(0.);
            if !constraints {
                return v;
            }
            if force && violations[j] != [0; 3] {
                return -1e4;
            }
            (0..3).fold(v, |x, k| x - rule.penalty[k] * violations[j][k] as f32)
        };
        let mut best = (adjust(0, rule.threshold), 0);
        let mut scores = vec![best.0];
        for (j, (s, q, change)) in sums.into_iter().enumerate().skip(1) {
            let mean = s / k;
            let v = adjust(
                j,
                mean - rule.caution * (q / k - mean * mean).max(0.).sqrt() + change,
            );
            scores.push(v);
            if v > best.0 {
                best = (v, j);
            }
        }
        if let Some(seed) = training {
            // Only during lower-policy training: sample ONCE at prep time. The
            // environment attaches the single observed return after commitment.
            let temp = if field.wave.leader { 0.55 } else { 0.28 };
            let mut probability: Vec<f32> = scores
                .iter()
                .map(|&v| ((v - best.0) / temp).exp())
                .collect();
            let norm = probability.iter().sum::<f32>();
            let mut draw = Pcg64::new(seed as u32).next_f64() as f32;
            let n = options.len();
            let mut k = n - 1;
            for (i, q) in probability.iter_mut().enumerate() {
                *q = 0.66 * *q / norm
                    + 0.14 / n as f32
                    + 0.10 * flag(i == 0)
                    + 0.10 * flag(i == best.1);
                if draw >= 0. && draw < *q {
                    k = i;
                }
                draw -= *q;
            }
            let actions = options
                .iter()
                .map(|(name, p)| json!([name, p]))
                .collect::<Vec<_>>();
            trace = Some(json!({"actions":actions,"choice":k,"prob":probability,"scores":scores}));
            best.1 = k;
        }
        Some((best.1, scores, trace))
    }
}
impl GenRs {
    /// Training inputs from commitments already in the archive. No labels are read.
    pub fn formation_egir(&self, s: &Value, candidates: &[Value]) -> Option<Value> {
        let model = self.formation.as_ref()?;
        let policy = model.policy.as_ref()?;
        let f = self.tab.feats(s, self.has_summon()).ok()?;
        let base = candidates.first()?["plan"].as_array()?;
        let field = model.field(self, s, &f, base)?;
        let rule = policy.rule(&field)?;
        let mut options = Vec::new();
        let mut features = Vec::new();
        for (i, c) in candidates.iter().enumerate() {
            let p = field.from_plan(base, c["plan"].as_array()?)?;
            if p.len() != field.units.len() {
                return None;
            }
            features.push(field.egir_features(&p).to_vec());
            options.push((
                if i == 0 {
                    "keep"
                } else {
                    c["src"].as_str().unwrap_or("")
                },
                p,
            ));
        }
        let (_, _, trace) = policy.rank(self, rule, &field, &options, Some(0), &[])?;
        Some(json!({"x":features,"prior":trace?["scores"]}))
    }
    /// Offline comparison with a fixed list of supplied operator placements.
    /// The reference occupies slot zero, exactly as in the live policy.
    pub fn formation_rank(&self, s: &Value, candidates: &[Value]) -> Option<usize> {
        let model = self.formation.as_ref()?;
        let policy = model.policy.as_ref()?;
        let f = self.tab.feats(s, self.has_summon()).ok()?;
        let base = candidates.first()?["plan"].as_array()?;
        let field = model.field(self, s, &f, base)?;
        let rule = policy.rule(&field)?;
        let mut options = vec![];
        let mut indices = vec![];
        for (i, c) in candidates.iter().enumerate() {
            let name = if i == 0 {
                "keep"
            } else {
                c["src"].as_str().unwrap_or("")
            };
            if i > 0 && rule.exclude.iter().any(|q| q == name) {
                continue;
            }
            let p = field.from_plan(base, c["plan"].as_array()?)?;
            options.push((name, p));
            indices.push(i);
        }
        let (best, _, _) = policy.rank(self, rule, &field, &options, None, &[])?;
        indices.get(best).copied()
    }
}
