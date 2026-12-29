use super::*;

// the placement scorer (stronghold-rl train/gen/scorer_ref.Scorer, export_scorer_rs.py; 2026-12-13, placement plan step 2:
// a scorer trained on the ECON_GEN_LABEL candidates picks a normal round's layout among the generator's proposals)

struct ScNet {
    d: usize, heads: usize, nb: usize, fs: usize, fg: usize, fe: usize,
    idemb: Vec<f32>, temb: Vec<f32>, demb: Vec<f32>, semb: Vec<f32>, bemb: Vec<f32>,
    tok: (Lin, Lin), glob: (Lin, Lin), layers: Vec<Layer>, head_n: (Lin, Lin), head_b: (Lin, Lin),
    ys: [f32; 4], lam: f32, leader_w: f32,
    /// the terrain embedding [ids][d] and the bundle's terrain table (stage names, per stage G + 1 ids); None: no terrain input
    teremb: Option<Vec<f32>>, ter_stages: Vec<String>, ter: Vec<Vec<u8>>,
}
/// ECON_GEN_SCORER=<export_scorer_rs.py bundle>: the scorer; its state features come from the generator's tables (Tab::feats,
/// features.encode_state), so the run needs ECON_GEN_RS too
pub struct ScorerRs { net: ScNet, pub path: String, isa: IsaKind }

impl ScorerRs {
    pub fn load(path: &str) -> Result<ScorerRs, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("ECON_GEN_SCORER {}: {}", path, e))?;
        // SHSCORE2: the same format with trained terrain weights (so an sh_env from before the terrain input refuses it)
        if bytes.len() < 16 || (&bytes[..8] != b"SHSCORE1" && &bytes[..8] != b"SHSCORE2") { return Err(format!("ECON_GEN_SCORER {}: not an export_scorer_rs.py bundle", path)); }
        let (head, floats) = read_weights(&bytes, "ECON_GEN_SCORER", path)?;
        let cfg = &head["cfg"];
        let u = |k: &str| cfg[k].as_u64().unwrap_or_else(|| panic!("ECON_GEN_SCORER: cfg.{}", k)) as usize;
        let (d, nl, heads, nb, fs, fg, fe) = (u("d"), u("L"), u("heads"), u("nb"), u("FS"), u("FG"), u("FE"));
        if u("G") != G { return Err("ECON_GEN_SCORER: board size".into()); }
        let w = Weights::new("ECON_GEN_SCORER", &head, floats);
        let layers = w.layers(nl, d);
        let tin = 32 + fs + 16 + 4 + 1 + GEO + 2 * (32 + fs);
        let ysv: Vec<f32> = cfg["YS"].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap() as f32).collect()).unwrap_or_else(|| vec![10.0, 20.0, 10.0, 50.0]);
        let net = ScNet { d, heads, nb, fs, fg, fe,
            idemb: w.get("idemb.weight", &[nb, 32]), temb: w.get("temb.weight", &[G + 1, 16]), demb: w.get("demb.weight", &[4, 4]), semb: w.get("semb.weight", &[16, 16]), bemb: w.get("bemb.weight", &[20, 16]),
            tok: (w.lin("tok.0", tin, d), w.lin("tok.2", d, d)), glob: (w.lin("glob.0", fg + fe + 32, d), w.lin("glob.2", d, d)), layers,
            head_n: (w.lin("head_n.0", 2 * d, d), w.lin("head_n.2", d, 4)), head_b: (w.lin("head_b.0", 2 * d, d), w.lin("head_b.2", d, 3)),
            ys: [ysv[0], ysv[1], ysv[2], ysv[3]], lam: cfg["LAM"].as_f64().unwrap_or(0.5) as f32, leader_w: cfg["LEADER_W"].as_f64().unwrap_or(0.2) as f32,
            teremb: w.terrain(d),
            ter_stages: vec![], ter: vec![] };
        let mut net = net;
        if let Some(te) = &net.teremb {
            let (names, rows) = head.get("terrain").and_then(terrain_field).ok_or_else(|| format!("ECON_GEN_SCORER {}: a terrain tensor without the terrain table", path))?;
            if rows.iter().any(|r| r.iter().any(|&x| x as usize >= te.len() / d)) { return Err(format!("ECON_GEN_SCORER {}: terrain ids past the embedding", path)); }
            net.ter_stages = names; net.ter = rows;
        }
        Ok(ScorerRs { net, path: path.to_string(), isa: IsaKind::detect() })
    }

    /// the bundle has the terrain input (teremb)
    pub fn has_terrain(&self) -> bool { self.net.teremb.is_some() }

    /// the network's raw heads (normal [4], leader [3]) for each plan of a state (scorer_ref.rate before the objective);
    /// `gen` supplies the state features (its tables must have the scorer's dimensions)
    pub fn heads(&self, gen: &GenRs, s: &Value, plans: &[Vec<Value>]) -> Result<Vec<([f32; 4], [f32; 3])>, String> {
        let n = &self.net;
        let f = gen.tab.feats(s, false)?;
        if n.fs != 8 + gen.tab.nbond + gen.tab.ngk || n.fg != 8 + 3 * gen.tab.nbond || n.fe != gen.tab.ne { return Err("ECON_GEN_SCORER: the scorer's dimensions differ from the generator's tables".into()); }
        let pieces = s["pieces"].as_array().ok_or("error KeyError('pieces')")?;
        let sn = f.sn;
        let mut u2s: HashMap<String, usize> = HashMap::new();
        for (i, p) in pieces[..sn].iter().enumerate() { u2s.insert(uid_str(p), i); }
        let h16 = |v: f32| half::f16::from_f32(v).to_f32();
        // terrain row of the state's stage (features.STI.get(stage, 0): an unknown stage reads the first row)
        let ter_row: Option<&Vec<u8>> = if n.teremb.is_some() { let st = pstr(s, "stage").unwrap_or(""); n.ter.get(n.ter_stages.iter().position(|x| x == st).unwrap_or(0)) } else { None };
        let mut out = Vec::with_capacity(plans.len());
        for plan in plans {
            // features.encode_cand
            let (mut tile, mut dirs, mut front, mut behind) = (vec![-1i32; sn], vec![0usize; sn], vec![-1i32; sn], vec![-1i32; sn]);
            let mut geo = vec![0f32; sn * GEO];
            let mut at: Vec<((i32, i32), usize)> = vec![];
            for e in plan {
                let a = match e.as_array() { Some(a) if a.len() >= 3 => a, _ => continue };
                let i = match u2s.get(&vstr(&a[0])) { Some(&i) => i, None => continue };
                let (r, c) = match rc_of(&vstr(&a[1])) { Some(x) => x, None => continue };
                tile[i] = if (0..NR).contains(&r) && (0..NC).contains(&c) { r * NC + c } else { -1 };
                dirs[i] = a[2].as_str().and_then(di).unwrap_or(1);
                match at.iter_mut().find(|x| x.0 == (r, c)) { Some(x) => x.1 = i, None => at.push(((r, c), i)) }
            }
            let at_of_rc = |rc: (i32, i32)| -> i32 { at.iter().find(|x| x.0 == rc).map(|x| x.1 as i32).unwrap_or(-1) };
            for &((r, c), i) in &at {
                let dd = dirs[i];
                let dv = DVEC[dd];
                front[i] = at_of_rc((r + dv.0, c + dv.1)); behind[i] = at_of_rc((r - dv.0, c - dv.1));
                let route = |rr: i32, cc: i32| -> Option<[f32; 3]> { if (0..NR).contains(&rr) && (0..NC).contains(&cc) { Some(f.route[(rr * NC + cc) as usize]) } else { None } };
                let (mut cov_g, mut wsum, mut prog, mut cov_f) = (0f32, 0f32, 0f32, 0f32);
                for &(dr, dc) in &f.rg[i] {
                    let (a, b) = match dd { 0 => (dc, -dr), 1 => (dr, dc), 2 => (-dc, dr), _ => (-dr, -dc) };
                    if let Some(v) = route(r + a, c + b) {
                        if v[0] > 0.0 { cov_g += 1.0; wsum += v[0]; if v[1] > prog { prog = v[1]; } }
                        if v[2] > 0.0 { cov_f += 1.0; }
                    }
                }
                let g0 = route(r, c).filter(|v| v[0] > 0.0);
                let gv = [cov_g / 8.0, wsum / 16.0, prog, cov_f / 8.0, if g0.is_some() { 1.0 } else { 0.0 }, g0.map(|v| v[1]).unwrap_or(0.0), f.rg[i].len() as f32 / 20.0];
                for (k, v) in gv.iter().enumerate() { geo[i * GEO + k] = h16(*v); }
            }
            // terrain of each slot's cell (off the board: none)
            let ter: Vec<u8> = match ter_row { Some(r) => tile.iter().map(|&t| if t >= 0 { r[t as usize] } else { 0 }).collect(), None => vec![] };
            out.push(unsafe {
                match self.isa {
                    #[cfg(target_arch = "x86_64")]
                    IsaKind::Avx512 => sc_avx512(self, &f, &tile, &dirs, &front, &behind, &geo, &ter),
                    #[cfg(target_arch = "x86_64")]
                    IsaKind::Avx2 => sc_avx2(self, &f, &tile, &dirs, &front, &behind, &geo, &ter),
                    #[cfg(target_arch = "aarch64")]
                    IsaKind::Neon => self.forward::<Neon>(&f, &tile, &dirs, &front, &behind, &geo, &ter),
                    _ => self.forward::<Scalar>(&f, &tile, &dirs, &front, &behind, &geo, &ter),
                }
            });
        }
        Ok(out)
    }

    /// scorer_ref.rate's objective of a leader round: share + LEADER_W × the kill-speed head (LEADER_W from the bundle, 0.2 for
    /// v5r-era scorers, 0.5 with the linear leader objective of the ECON_GEN_LABEL_LEADER labels)
    pub fn objective_b(&self, pb: &[f32; 3]) -> f32 { pb[0] + self.net.leader_w * pb[1] }
    /// scorer_ref.rate's objective of a normal round: −LP + LAM × (layers + temp + pos), float32 as torch
    pub fn objective(&self, pn: &[f32; 4], pos: f64) -> f32 {
        let y: Vec<f32> = (0..4).map(|k| pn[k] * self.net.ys[k]).collect();
        -y[0] + self.net.lam * (y[1] + y[2] + pos as f32)
    }

    #[inline(always)]
    unsafe fn forward<I: Isa>(&self, f: &Feats, tile: &[i32], dirs: &[usize], front: &[i32], behind: &[i32], geo: &[f32], ter: &[u8]) -> ([f32; 4], [f32; 3]) {
        let n = &self.net;
        let (d, sn) = (n.d, f.sn);
        let bw = 32 + n.fs;
        let base = |s: usize, row: &mut Vec<f32>| { row.extend_from_slice(&n.idemb[f.sid[s].min(n.nb - 1) * 32..][..32]); row.extend_from_slice(&f.sf[s * n.fs..(s + 1) * n.fs]); };
        let tin = n.tok.0.i();
        let mut px = Vec::with_capacity(sn * tin);
        for s in 0..sn {
            let t0 = px.len();
            base(s, &mut px);
            let ti = if tile[s] < 0 { G } else { tile[s] as usize };
            px.extend_from_slice(&n.temb[ti * 16..][..16]);
            px.extend_from_slice(&n.demb[dirs[s] * 4..][..4]);
            px.push(if ti < G { 1.0 } else { 0.0 });
            px.extend_from_slice(&geo[s * GEO..(s + 1) * GEO]);
            for &nbr in &[front[s], behind[s]] { if nbr >= 0 { base(nbr as usize, &mut px); } else { px.extend(std::iter::repeat(0f32).take(bw)); } }
            debug_assert_eq!(px.len() - t0, tin);
        }
        let nn = 1 + sn;
        let mut x = vec![0f32; nn * d];
        {
            let mut h1 = vec![0f32; sn * d];
            I::gemm(&px, sn, &n.tok.0.w, Some(&n.tok.0.b), &mut h1);
            I::gelu(&mut h1);
            I::gemm(&h1, sn, &n.tok.1.w, Some(&n.tok.1.b), &mut x[d..]);
            // terrain: x = tok(…) + teremb(terrain of the slot's cell)
            if let Some(te) = &n.teremb {
                for s in 0..sn { let k = ter[s] as usize; for (v, w) in x[(1 + s) * d..(2 + s) * d].iter_mut().zip(&te[k * d..(k + 1) * d]) { *v += *w; } }
            }
            let mut gx = Vec::with_capacity(n.glob.0.i());
            gx.extend_from_slice(&f.gl);
            gx.extend_from_slice(&f.ecnt);
            gx.extend_from_slice(&n.semb[f.stage.min(15) * 16..][..16]);
            gx.extend_from_slice(&n.bemb[f.bossid.min(19) * 16..][..16]);
            let mut g1 = vec![0f32; d];
            I::gemm(&gx, 1, &n.glob.0.w, Some(&n.glob.0.b), &mut g1);
            I::gelu(&mut g1);
            I::gemm(&g1, 1, &n.glob.1.w, Some(&n.glob.1.b), &mut x[..d]);
        }
        // Padding slots are omitted (their keys are masked in torch).
        encode_layers::<I>(&mut x, nn, d, n.heads, &n.layers, nn, None);
        // pooled: the global token and the mean over the slots on the board
        let mut pooled = vec![0f32; 2 * d];
        pooled[..d].copy_from_slice(&x[..d]);
        let mut cnt = 0f32;
        for s in 0..sn { if tile[s] >= 0 { cnt += 1.0; for j in 0..d { pooled[d + j] += x[(1 + s) * d + j]; } } }
        let cnt = cnt.max(1.0);
        for j in 0..d { pooled[d + j] /= cnt; }
        let head = |hl: &(Lin, Lin), k: usize| -> Vec<f32> {
            let mut h1 = vec![0f32; d];
            I::gemm(&pooled, 1, &hl.0.w, Some(&hl.0.b), &mut h1);
            I::gelu(&mut h1);
            let mut y = vec![0f32; k];
            I::gemm(&h1, 1, &hl.1.w, Some(&hl.1.b), &mut y);
            y
        };
        let (yn, yb) = (head(&n.head_n, 4), head(&n.head_b, 3));
        ([yn[0], yn[1], yn[2], yn[3]], [yb[0], yb[1], yb[2]])
    }
}
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn sc_avx2(s: &ScorerRs, f: &Feats, t: &[i32], d: &[usize], fr: &[i32], bh: &[i32], g: &[f32], te: &[u8]) -> ([f32; 4], [f32; 3]) { s.forward::<Avx2>(f, t, d, fr, bh, g, te) }
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx2,fma")]
unsafe fn sc_avx512(s: &ScorerRs, f: &Feats, t: &[i32], d: &[usize], fr: &[i32], bh: &[i32], g: &[f32], te: &[u8]) -> ([f32; 4], [f32; 3]) { s.forward::<Avx512>(f, t, d, fr, bh, g, te) }

/// ECON_GEN_SCORER=<bundle>: the process's scorer (loaded on first use; a bad bundle stops the run)
pub fn scorer() -> Option<&'static ScorerRs> {
    static S: std::sync::OnceLock<Option<ScorerRs>> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let p = std::env::var("ECON_GEN_SCORER").ok().filter(|s| !s.is_empty())?;
        Some(ScorerRs::load(&p).unwrap_or_else(|e| panic!("{}", e)))
    }).as_ref()
}
