//! Decode one placement sequence or a batch of greedy and sampled candidates.
use super::*;

/// torch's float32 log σ(x) = min(x, 0) − log1p(exp(−|x|))
fn logsigmoid(x: f32) -> f32 { x.min(0.0) - (-(x.abs())).exp().ln_1p() }

impl GenRs {
    pub(super) fn ctx<'a>(&self, f: &'a Feats) -> Ctx<'a> {
        let nt = f.tiles.len();
        let fpcls: Vec<u8> = f.fsl.iter().map(|&s| f.pcls[s]).collect();
        let geo = geometry(f);
        let mut lut = vec![nt; G + 1];
        for (j, &t) in f.tiles.iter().enumerate() { lut[t as usize] = j; }
        let ter: Vec<usize> = if self.net.teremb.is_some() { f.tiles.iter().map(|&t| self.tab.terrain.get(f.stage).map(|r| r[t as usize] as usize).unwrap_or(0)).collect() } else { vec![] };
        Ctx { first: std::cell::OnceCell::new(), cache: projections::Cache::default(), f, fpcls, geo, lut, ter }
    }

    /// one decoding step at the placement (cur_t, cur_d) (deploy-tile index / facing per slot, −1 off the board)
    #[inline(always)]
    pub(super) unsafe fn step<I: Isa>(&self, c: &Ctx, cur_t: &[i32], cur_d: &[i32], trace: Option<&mut Vec<u8>>) -> StepOut {
        self.step_for::<I>(c,cur_t,cur_d,trace,None)
    }
    #[inline(always)]
    unsafe fn step_for<I: Isa>(&self, c: &Ctx, cur_t: &[i32], cur_d: &[i32], trace: Option<&mut Vec<u8>>, sample_piece: Option<f32>) -> StepOut {
        let n = &self.net;
        let f = c.f;
        let (d, sn, nt, pn) = (n.d, f.sn, f.tiles.len(), f.fsl.len());
        let placed = |s: usize| cur_t[s] >= 0;
        let rcd = |s: usize| -> (i32, i32, i32) { if placed(s) { let b = f.tiles[cur_t[s] as usize]; (b / NC, b % NC, cur_d[s]) } else { (NR, NC, 4) } };
        // piece tokens
        let pin = n.piece_in.0.i();
        let mut px = vec![0f32; sn * pin];
        for s in 0..sn {
            let row = &mut px[s * pin..(s + 1) * pin];
            let (r, cc, dd) = rcd(s);
            let mut o = 0;
            let mut put = |v: &[f32]| { row[o..o + v.len()].copy_from_slice(v); o += v.len(); };
            put(&n.idemb[f.sid[s].min(n.nb - 1) * 32..][..32]);
            put(&f.sf[s * n.fs..(s + 1) * n.fs]);
            put(&n.kemb[f.kind[s] as usize * 8..][..8]);
            put(&n.pclsemb[f.pcls[s] as usize * 8..][..8]);
            put(&[if placed(s) { 1.0 } else { 0.0 }]);
            put(&n.remb[r as usize * 16..][..16]);
            put(&n.cemb[cc as usize * 16..][..16]);
            put(&n.demb[dd as usize * 8..][..8]);
            if let Some(p) = f.fsl.iter().position(|&x| x == s) {
                if placed(s) { let g = ((p * nt + cur_t[s] as usize) * 4 + cur_d[s] as usize) * GEO; put(&c.geo[g..g + GEO]); }
            }
        }
        let nn = 1 + sn + nt;
        let mut x = vec![0f32; nn * d];
        projections::token::<I>(sn, &px, &mut x[d..(1 + sn) * d], &n.piece_in.0, &n.piece_in.1, self.lean, &c.cache.piece);
        // the summon phase: hp = piece_in(px) + sumemb(the slot's summon kind) (row 0: not a summon, zeros)
        if let (true, Some(se)) = (f.sm_on, &n.sumemb) {
            for s in 0..sn { if f.smid[s] != 0 { for (v, w) in x[(1 + s) * d..(2 + s) * d].iter_mut().zip(&se[f.smid[s] * d..(f.smid[s] + 1) * d]) { *v = *v + *w; } } }
        }
        // the slot standing on each tile (usize::MAX: none)
        let mut slot_at = vec![usize::MAX; nt];
        for s in 0..sn { if placed(s) { slot_at[cur_t[s] as usize] = s; } }
        // layer potential (model.lp_step): the pair values, the operator each placement reaches, the placed holders' reach
        let lp_on = n.lpp.is_some() && f.lpk.len() == pn;
        let (mut lf, mut fsv, mut lppz): (Vec<(usize, u32, f32, f32)>, Vec<f32>, Vec<f32>) = (vec![], vec![], vec![]);
        let inv: Vec<usize> = (0..sn).map(|s| f.fsl.iter().position(|&x| x == s).unwrap_or(pn)).collect();
        let vv = |h: usize, w: usize| -> f32 { if w < pn { f.lpv[h * pn + w] } else { 0.0 } };
        let occ_at = |rr: i32, cc: i32| -> usize {
            if !(0..NR).contains(&rr) || !(0..NC).contains(&cc) { return pn; }
            let tj = c.lut[(rr * NC + cc) as usize];
            if tj >= nt { return pn; }
            match slot_at[tj] { usize::MAX => pn, s => inv[s] }
        };
        let g_hold = |p: usize, j: usize, dd: usize| -> f32 {
            let (tr, tc) = (f.tiles[j] / NC, f.tiles[j] % NC);
            match f.lpk[p] {
                1 => vv(p, occ_at(tr + DVEC[dd].0, tc + DVEC[dd].1)),
                2 => vv(p, occ_at(tr - DVEC[dd].0, tc - DVEC[dd].1)),
                3 => { let mut a = vv(p, occ_at(tr + O8[0].0, tc + O8[0].1)); for q in 1..8 { a = a + vv(p, occ_at(tr + O8[q].0, tc + O8[q].1)); } a }
                _ => 0.0,
            }
        };
        // g_tgt [P × NT]: Σ over the placed holders h (ascending) whose reach covers tile j of V[h, p]
        let mut tgt = vec![0f32; if lp_on { pn * nt } else { 0 }];
        if lp_on {
            let mut reach: Vec<Vec<usize>> = vec![vec![]; pn];
            for h in 0..pn {
                let s = f.fsl[h];
                if !placed(s) || f.lpk[h] == 0 { continue; }
                let b = f.tiles[cur_t[s] as usize];
                let (hr, hc) = (b / NC, b % NC);
                let dv = DVEC[cur_d[s].clamp(0, 3) as usize];
                let cells: Vec<(i32, i32)> = match f.lpk[h] { 1 => vec![(hr + dv.0, hc + dv.1)], 2 => vec![(hr - dv.0, hc - dv.1)], _ => O8.iter().map(|o| (hr + o.0, hc + o.1)).collect() };
                for (rr, cc) in cells {
                    if !(0..NR).contains(&rr) || !(0..NC).contains(&cc) { continue; }
                    let tj = c.lut[(rr * NC + cc) as usize];
                    if tj < nt { reach[h].push(tj); }
                }
            }
            for p in 0..pn { for j in 0..nt { let mut a = 0f32; for h in 0..pn { if reach[h].contains(&j) { a = a + vv(h, p); } } tgt[p * nt + j] = a; } }
            // unit tokens: hp = piece_in(px) + lpp([max_q V[p,q], max_h V[h,p], g_hold / g_tgt where p stands now])
            fsv = vec![0f32; sn * 4];
            for s in 0..sn {
                let p = inv[s];
                if p >= pn { continue; }
                let (mut bh, mut bt) = (0f32, 0f32);
                for q in 0..pn { if vv(p, q) > bh { bh = vv(p, q); } if vv(q, p) > bt { bt = vv(q, p); } }
                let (rh, rt) = if placed(s) { let j = cur_t[s] as usize; (g_hold(p, j, cur_d[s] as usize), tgt[p * nt + j]) } else { (0.0, 0.0) };
                fsv[s * 4..s * 4 + 4].copy_from_slice(&[bh, bt, rh, rt]);
            }
            lppz = vec![0f32; sn * d];
            I::gemm(&fsv, sn, n.lpp.as_ref().unwrap(), None, &mut lppz);
            for (v, w) in x[d..(1 + sn) * d].iter_mut().zip(&lppz) { *v = *v + *w; }
        }
        // tile tokens: occupancy, the pieces facing into / backing onto each tile (board-index arithmetic as model.py)
        let mut occ = vec![0f32; nt];
        let mut into = vec![0f32; nt];
        let mut back = vec![0f32; nt];
        for s in 0..sn {
            if !placed(s) { continue; }
            occ[cur_t[s] as usize] += 1.0;
            let (r, cc, dd) = rcd(s);
            let dv = DVEC[dd.clamp(0, 3) as usize];
            let fb = (r + dv.0) * NC + (cc + dv.1);
            let bb = (r - dv.0) * NC + (cc - dv.1);
            for j in 0..nt { if f.tiles[j] == fb { into[j] += 1.0; } if f.tiles[j] == bb { back[j] += 1.0; } }
        }
        let tin = n.tile_in.0.i();
        let mut tx = vec![0f32; nt * tin];
        for j in 0..nt {
            let row = &mut tx[j * tin..(j + 1) * tin];
            let (tr, tc) = (f.tiles[j] / NC, f.tiles[j] % NC);
            let rt = f.route[f.tiles[j] as usize];
            row[..16].copy_from_slice(&n.remb[tr as usize * 16..][..16]);
            row[16..32].copy_from_slice(&n.cemb[tc as usize * 16..][..16]);
            row[32..40].copy_from_slice(&n.clsemb[f.tcls[j] as usize * 8..][..8]);
            row[40..46].copy_from_slice(&[rt[0] / 8.0, rt[1], rt[2] / 8.0, occ[j], into[j], back[j]]);
        }
        projections::token::<I>(nt, &tx, &mut x[(1 + sn) * d..], &n.tile_in.0, &n.tile_in.1, self.lean, &c.cache.tile);
        // terrain: ht = tile_in(tx) + teremb(terrain of the tile), before the place head's copy and the token type
        if let Some(te) = &n.teremb {
            for j in 0..nt { for (v, w) in x[(1 + sn + j) * d..(2 + sn + j) * d].iter_mut().zip(&te[c.ter[j] * d..(c.ter[j] + 1) * d]) { *v += *w; } }
        }
        // model.forward's place head reads the tile tokens before the encoder (`s.tv(ht)`, ht = tile_in(tx)), not h_t
        let ht0 = x[(1 + sn) * d..].to_vec();
        // global token
        let mut gx = Vec::with_capacity(n.glob_in.0.i());
        {
            let npl = f.fsl.iter().filter(|&&s| placed(s)).count();
            gx.extend_from_slice(&f.gl);
            gx.extend_from_slice(&f.ecnt);
            gx.extend_from_slice(&n.semb[f.stage.min(15) * 16..][..16]);
            gx.extend_from_slice(&n.bemb[f.bossid.min(19) * 16..][..16]);
            gx.push(pn as f32 / 10.0);
            gx.push(npl as f32 / 10.0);
            let mut h1 = vec![0f32; d];
            I::gemm(&gx, 1, &n.glob_in.0.w, Some(&n.glob_in.0.b), &mut h1);
            if self.lean { fastmath::gelu(&mut h1); } else { I::gelu(&mut h1); }
            I::gemm(&h1, 1, &n.glob_in.1.w, Some(&n.glob_in.1.b), &mut x[..d]);
        }
        for t in 0..nn {
            let ty = if t == 0 { 0 } else if t <= sn { 1 } else { 2 };
            for (v, w) in x[t * d..(t + 1) * d].iter_mut().zip(&n.typ[ty * d..(ty + 1) * d]) { *v += *w; }
        }
        encode_layers::<I>(&mut x, nn, d, n.heads, &n.layers, if self.lean { 1 + sn } else { nn }, Some(&c.cache));
        let mut h = vec![0f32; nn * d];
        if self.lean { fastmath::norm(&x, 1+sn, &n.norm, &mut h); }
        else { layer_norm(&x, nn, &n.norm, &mut h); }
        let hg = &h[..d];
        let hp = |s: usize| &h[(1 + s) * d..(2 + s) * d];
        // legality (model.forward + policy.step_dists): free deploy tile, class-compatible, piece not placed, the summon rule
        let free: Vec<bool> = occ.iter().map(|&v| v < 0.5).collect();
        // (a summon the layout left in the 整备区 has cur_t = −2: decided, not remaining)
        let remaining: Vec<bool> = f.fsl.iter().map(|&s| cur_t[s] == -1).collect();
        // a ranged summon: the tiles inside (rule 1) / outside (2) its summoner's range where the summoner stands now
        let rmask: Vec<Option<Vec<bool>>> = (0..pn).map(|p| {
            if !f.sm_on || f.sm_rule[p] == 0 { return None; }
            let mut inr = vec![false; nt];
            let os = f.fsl[f.sm_own[p] as usize];
            if placed(os) {
                let b = f.tiles[cur_t[os] as usize];
                let dn = DIRS[cur_d[os].clamp(0, 3) as usize];
                for &(dr, dc) in &f.sm_grid[p] {
                    let (a, b2) = rot(dr, dc, dn);
                    let (rr, cc) = (b / NC + a, b % NC + b2);
                    if !(0..NR).contains(&rr) || !(0..NC).contains(&cc) { continue; }
                    let tj = c.lut[(rr * NC + cc) as usize];
                    if tj < nt { inr[tj] = true; }
                }
            }
            Some(if f.sm_rule[p] == 1 { inr } else { inr.iter().map(|x| !x).collect() })
        }).collect();
        let legal = |p: usize, j: usize, dd: usize| -> bool {
            let (pc, tc) = (c.fpcls[p], f.tcls[j]);
            let comp = (pc == 1 && tc > 0) || (pc == 0 && tc == 1) || (pc == 2 && tc == 2);
            comp && !(f.plat[j] && f.sm_on && f.late[p]) && free[j] && remaining[p] && rmask[p].as_ref().map(|m| m[j]).unwrap_or(true) && f.xm.as_ref().map(|x| x[(p * nt + j) * 4 + dd]).unwrap_or(true)
        };
        let has: Vec<bool> = (0..pn).map(|p| remaining[p] && (0..nt).any(|j| (0..4).any(|dd| legal(p, j, dd)))).collect();
        let late = |p: usize| f.sm_on && f.late[p];
        // a summon with no legal tile is still decided (it stays); the operators first
        let mut sel: Vec<bool> = (0..pn).map(|p| remaining[p] && (has[p] || late(p))).collect();
        if (0..pn).any(|p| sel[p] && f.prio[p]) { for p in 0..pn { sel[p] = sel[p] && f.prio[p]; } }
        if f.sm_on && (0..pn).any(|p| sel[p] && !f.late[p]) { for p in 0..pn { sel[p] = sel[p] && !f.late[p]; } }
        let sp: Vec<usize> = (0..pn).filter(|&p| sel[p]).collect();
        if sp.is_empty() { return StepOut { sel, lpp: vec![NEG; pn], rows: vec![vec![]; pn], plog: vec![NEG; pn], raw: vec![vec![]; pn], lf, fs: fsv, lpgz: vec![], lppz, glog: vec![NEG; pn] }; }
        // piece head over the selectable pieces
        let mut plog = vec![NEG; pn];
        {
            let mut hin = vec![0f32; sp.len() * 2 * d];
            for (q, &p) in sp.iter().enumerate() { hin[q * 2 * d..q * 2 * d + d].copy_from_slice(hp(f.fsl[p])); hin[q * 2 * d + d..(q + 1) * 2 * d].copy_from_slice(hg); }
            let mut h1 = vec![0f32; sp.len() * d];
            I::gemm(&hin, sp.len(), &n.piece_head.0.w, Some(&n.piece_head.0.b), &mut h1);
            if self.lean { fastmath::gelu(&mut h1); } else { I::gelu(&mut h1); }
            let mut out = vec![0f32; sp.len()];
            I::gemm(&h1, sp.len(), &n.piece_head.1.w, Some(&n.piece_head.1.b), &mut out);
            for (q, &p) in sp.iter().enumerate() { plog[p] = out[q]; }
        }
        let spl: Vec<f32> = sp.iter().map(|&p| plog[p]).collect();
        let (pm, pz) = log_norm::<I>(&spl);
        let lpp: Vec<f32> = (0..pn).map(|p| if sel[p] { (plog[p] - pm) - pz } else { NEG }).collect();
        // In a stochastic decode the piece marginal is already known. Only
        // its conditional tile/facing logits can affect the sampled action.
        // Keep every row for joint greedy argmax and teacher trace export.
        let sp = if let Some(u) = sample_piece {
            let mut pw = vec![0f32; pn];
            for &p in &sp { pw[p] = expf(lpp[p]); }
            let i = inv_cdf(&pw, u);
            if sel[i] { vec![i] } else { sp }
        } else { sp };
        // place head on the legal (piece, tile, facing) entries of the selectable pieces
        let dh = n.dh;
        let mut pu = vec![0f32; sp.len() * dh];
        { let mut hin = vec![0f32; sp.len() * d]; for (q, &p) in sp.iter().enumerate() { hin[q * d..(q + 1) * d].copy_from_slice(hp(f.fsl[p])); } I::gemm(&hin, sp.len(), &n.pu.w, Some(&n.pu.b), &mut pu); }
        let mut tv = vec![0f32; nt * dh];
        if self.lean {
            c.cache.position.borrow_mut().project(nt, &ht0, &mut tv, |r, x, out| {
                I::gemm(x,r,&n.tv.w,Some(&n.tv.b),out);
            });
        } else {
            I::gemm(&ht0, nt, &n.tv.w, Some(&n.tv.b), &mut tv);
        }
        let mut gc = vec![0f32; dh];
        I::gemm(hg, 1, &n.gc.w, Some(&n.gc.b), &mut gc);
        // fr / bh of each real slot (row sn: no slot, the bias); slot_at above
        let mut frs = vec![0f32; (sn + 1) * dh];
        let mut bhs = vec![0f32; (sn + 1) * dh];
        I::gemm(&h[d..(1 + sn) * d], sn, &n.fr.w, Some(&n.fr.b), &mut frs[..sn * dh]);
        I::gemm(&h[d..(1 + sn) * d], sn, &n.bh.w, Some(&n.bh.b), &mut bhs[..sn * dh]);
        { let z = vec![0f32; d]; I::gemm(&z, 1, &n.fr.w, Some(&n.fr.b), &mut frs[sn * dh..]); I::gemm(&z, 1, &n.bh.w, Some(&n.bh.b), &mut bhs[sn * dh..]); }
        let nb = |j: usize, dd: usize, sign: i32| -> usize {
            let (rr, cc) = (f.tiles[j] / NC + sign * DVEC[dd].0, f.tiles[j] % NC + sign * DVEC[dd].1);
            if !(0..NR).contains(&rr) || !(0..NC).contains(&cc) { return sn; }
            let tj = c.lut[(rr * NC + cc) as usize];
            if tj >= nt { return sn; }
            let s = slot_at[tj];
            if s == usize::MAX { sn } else { s }
        };
        let mut ent: Vec<(usize, u32)> = vec![];   // (index into sp, td)
        let mut nbs: Vec<(usize, usize)> = vec![];  // (slot in front, slot behind), sn: none
        let mut gf: Vec<f32> = vec![];              // gfeat rows: the geometry, in front, behind
        for (q, &p) in sp.iter().enumerate() {
            for j in 0..nt {
                for dd in 0..4 {
                    if !legal(p, j, dd) { continue; }
                    ent.push((q, (j * 4 + dd) as u32));
                    let (sf_, sb) = (nb(j, dd, 1), nb(j, dd, -1));
                    nbs.push((sf_, sb));
                    gf.extend_from_slice(&c.geo[((p * nt + j) * 4 + dd) * GEO..][..GEO]);
                    gf.push(if sf_ < sn { 1.0 } else { 0.0 });
                    gf.push(if sb < sn { 1.0 } else { 0.0 });
                    if lp_on { lf.push((p, (j * 4 + dd) as u32, g_hold(p, j, dd), tgt[p * nt + j])); }
                }
            }
        }
        let mut gg = vec![0f32; ent.len() * dh];
        I::gemm(&gf, ent.len(), &n.gg.w, Some(&n.gg.b), &mut gg);
        let mut lpgz = vec![];
        if lp_on {
            let lfr: Vec<f32> = lf.iter().flat_map(|e| [e.2, e.3]).collect();
            lpgz = vec![0f32; ent.len() * dh];
            I::gemm(&lfr, ent.len(), n.lpg.as_ref().unwrap(), None, &mut lpgz);
        }
        let mut z = vec![0f32; ent.len() * dh];
        for (i, &(q, td)) in ent.iter().enumerate() {
            let (j, dd) = (td as usize / 4, td as usize % 4);
            let (sf_, sb) = nbs[i];
            let zr = &mut z[i * dh..(i + 1) * dh];
            for e in 0..dh {
                // model.forward's sum order: (((((pu + tv) + gg) [+ lpg]) + dd) + (fr + bh)) + gc
                let v = pu[q * dh + e] + tv[j * dh + e];
                let v = v + gg[i * dh + e];
                let v = if lp_on { v + lpgz[i * dh + e] } else { v };
                let v = v + n.dd[dd * dh + e];
                let v = v + (frs[sf_ * dh + e] + bhs[sb * dh + e]);
                zr[e] = v + gc[e];
            }
        }
        let nr = ent.len();
        let mut zl = vec![0f32; nr * dh];
        if self.lean {
            fastmath::norm(&z, nr, &n.ph_ln, &mut zl);
            fastmath::gelu(&mut zl);
        } else {
            layer_norm(&z, nr, &n.ph_ln, &mut zl);
            I::gelu(&mut zl);
        }
        let mut z2 = vec![0f32; nr * dh];
        I::gemm(&zl, nr, &n.ph2.w, Some(&n.ph2.b), &mut z2);
        if self.lean { fastmath::gelu(&mut z2); } else { I::gelu(&mut z2); }
        let mut ll = vec![0f32; nr];
        I::gemm(&z2, nr, &n.ph4.w, Some(&n.ph4.b), &mut ll);
        let mut rows: Vec<Vec<(u32, f32)>> = vec![vec![]; pn];
        let mut raw: Vec<Vec<(u32, f32)>> = vec![vec![]; pn];
        let mut i0 = 0;
        while i0 < nr {
            let q = ent[i0].0;
            let mut i1 = i0;
            while i1 < nr && ent[i1].0 == q { i1 += 1; }
            let (m, lz) = log_norm::<I>(&ll[i0..i1]);
            rows[sp[q]] = (i0..i1).map(|i| (ent[i].1, (ll[i] - m) - lz)).collect();
            raw[sp[q]] = (i0..i1).map(|i| (ent[i].1, ll[i])).collect();
            i0 = i1;
        }
        // the summon phase (policy._step_dists_sm): the gate of each selectable summon slot — log σ(g) on its tiles, and the stay
        // action (NT·4) with log σ(−g); without a legal tile it stays with probability 1
        let mut glog = vec![NEG; pn];
        if let (true, Some(gate)) = (f.sm_on, &n.gate) {
            let lp: Vec<usize> = sp.iter().copied().filter(|&p| f.late[p]).collect();
            if !lp.is_empty() {
                let mut hin = vec![0f32; lp.len() * 2 * d];
                for (q, &p) in lp.iter().enumerate() { hin[q * 2 * d..q * 2 * d + d].copy_from_slice(hp(f.fsl[p])); hin[q * 2 * d + d..(q + 1) * 2 * d].copy_from_slice(hg); }
                let mut out = vec![0f32; lp.len()];
                I::gemm(&hin, lp.len(), &gate.w, Some(&gate.b), &mut out);
                for (q, &p) in lp.iter().enumerate() {
                    let g = out[q];
                    glog[p] = g;
                    let (lgf, lgs) = if has[p] { (logsigmoid(g), logsigmoid(-g)) } else { (NEG, 0.0) };
                    for e in rows[p].iter_mut() { e.1 = e.1 + lgf; }
                    rows[p].push(((nt * 4) as u32, lgs));
                }
            }
        }
        if let Some(buf) = trace {
            transfer::capture(buf, c, &gx, &px, &tx, &fsv, &h, &sp, &ent, &nbs, &gf, &lf, &lpp, &rows, &glog);
        }
        StepOut { sel, lpp, rows, plog, raw, lf, fs: fsv, lpgz, lppz, glog }
    }

    /// the inputs and one decoding step of one state (sh_gen --debug, against export_gen_rs.py ref --feats): the placement of
    /// online.Batch.init_cur (summons, items, fixed pieces, pinned owners) with the first k fielded operators on their built-in
    /// tiles (export_gen_rs.py ref --step k); lpz: also the lp linears' contributions (large)
    pub fn debug_step(&self, s: &Value, k: usize, lpz: bool) -> Value {
        let f = match self.tab.feats(s, self.has_summon()) { Ok(f) => f, Err(e) => return json!({ "fb": e }) };
        let c = self.ctx(&f);
        let mut cur_t: Vec<i32> = (0..f.sn).map(|s| if f.kind[s] == K_TOKEN { f.tok[s] } else { -1 }).collect();
        let mut cur_d: Vec<i32> = (0..f.sn).map(|s| if f.kind[s] == K_TOKEN { f.tokd[s] } else { 0 }).collect();
        for (q, &sl) in f.fsl.iter().enumerate() { if (f.pinned[q] || q < k) && f.ys[sl] >= 0 { cur_t[sl] = f.ys[sl]; cur_d[sl] = f.ds[sl]; } }
        let so = unsafe { self.step::<Scalar>(&c, &cur_t, &cur_d, None) };
        let mut out = json!({ "sid": f.sid, "sf": f.sf, "kind": f.kind, "pcls": f.pcls, "tiles": f.tiles, "tcls": f.tcls, "fsl": f.fsl, "gl": f.gl, "ecnt": f.ecnt, "stage": f.stage, "bossid": f.bossid,
            "tok": f.tok, "tokd": f.tokd, "prio": f.prio, "pinned": f.pinned, "xm": f.xm.is_some(), "route": f.route.iter().map(|r| r.to_vec()).collect::<Vec<_>>(), "geo": c.geo,
            "step": k, "cur_t": cur_t, "cur_d": cur_d,
            "sel": so.sel, "plog": so.plog, "lpp": so.lpp, "raw": so.raw.iter().map(|r| r.iter().map(|x| json!([x.0, x.1])).collect::<Vec<_>>()).collect::<Vec<_>>() });
        if f.sm_on {
            let o = out.as_object_mut().unwrap();
            o.insert("late".into(), json!(f.late)); o.insert("sm_own".into(), json!(f.sm_own)); o.insert("sm_rule".into(), json!(f.sm_rule)); o.insert("smid".into(), json!(f.smid));
            o.insert("rg".into(), json!(f.fsl.iter().map(|&sl| f.rg[sl].iter().map(|x| vec![x.0, x.1]).collect::<Vec<_>>()).collect::<Vec<_>>()));
            o.insert("glog".into(), json!(so.glog));
            o.insert("rows".into(), json!(so.rows.iter().map(|r| r.iter().map(|x| json!([x.0, x.1])).collect::<Vec<_>>()).collect::<Vec<_>>()));
        }
        if !f.lpk.is_empty() {
            let o = out.as_object_mut().unwrap();
            o.insert("lpv".into(), json!(f.lpv)); o.insert("lpk".into(), json!(f.lpk));
            o.insert("lf".into(), json!(so.lf.iter().map(|e| json!([e.0, e.1, e.2, e.3])).collect::<Vec<_>>()));
            o.insert("fs".into(), json!(so.fs));
            if lpz {
                let dh = self.net.dh;
                o.insert("lpgz".into(), json!(so.lf.iter().enumerate().map(|(i, e)| json!([e.0, e.1, so.lpgz[i * dh..(i + 1) * dh].to_vec()])).collect::<Vec<_>>()));
                o.insert("lppz".into(), json!(so.lppz));
            }
        }
        out
    }

    /// place every fielded piece (serve_gen decode_mixed, one row): greedy, or sampled with the uniforms u [P][2]
    #[inline(always)]
    unsafe fn decode<I: Isa>(&self, c: &Ctx, greedy: bool, u: &[f32]) -> (Vec<i32>, Vec<i32>) {
        let f = c.f;
        let pn = f.fsl.len();
        let (mut cur_t, mut cur_d) = f.start();
        for k in 0..pn {
            let staged;
            let so = if k == 0 && self.lean && self.formation.is_some() {
                if c.first.get().is_none() {
                    let first = self.step::<I>(c, &cur_t, &cur_d, None);
                    let _ = c.first.set(first);
                }
                c.first.get().unwrap()
            } else {
                let u_piece = if !greedy && self.lean { Some(u[k*2]) } else { None };
                staged = self.step_for::<I>(c, &cur_t, &cur_d, None, u_piece);
                &staged
            };
            if !so.sel.iter().any(|x| *x) { break; }
            let (i, td) = if greedy {
                let (mut best, mut bi, mut bt) = (f32::NEG_INFINITY, 0usize, 0u32);
                let stay = (f.tiles.len() * 4) as u32;
                for p in 0..pn {
                    if !so.sel[p] { continue; }
                    // A summon's gate alone decides field or stay, then its best tile (AlphaArk v0.4.0). Weighed together, one
                    // tile's share of "field" loses to the whole of "stay". Older generators keep the decoding they shipped with.
                    let gated = self.lean && f.sm_on && f.late[p] && so.rows[p].iter().any(|e| e.0 != stay);
                    for &(td, l) in &so.rows[p] {
                        if gated && (td == stay) == (so.glog[p] >= 0.0) { continue; }
                        let v = so.lpp[p] + l; if v > best { best = v; bi = p; bt = td; }
                    }
                }
                (bi, bt)
            } else {
                // inv_cdf over the pieces, then over the chosen piece's (tile, facing) entries (the masked ones weigh 0)
                let mut pw = vec![0f32; pn];
                for p in 0..pn { if so.sel[p] { pw[p] = expf(so.lpp[p]); } }
                let i = inv_cdf(&pw, u[k * 2]);
                let row = &so.rows[i];
                let nt4 = f.tiles.len() * 4 + if f.sm_on { 1 } else { 0 };   // the summon phase: one more column, the stay action
                let mut tw = vec![0f32; nt4];
                for &(td, l) in row { tw[td as usize] = expf(l); }
                (i, inv_cdf(&tw, u[k * 2 + 1]) as u32)
            };
            let s = f.fsl[i];
            if td as usize >= f.tiles.len() * 4 { cur_t[s] = -2; cur_d[s] = 0; }   // the summon stays in the 整备区 (policy.td_place)
            else { cur_t[s] = (td / 4) as i32; cur_d[s] = (td % 4) as i32; }
        }
        (cur_t, cur_d)
    }

    /// inlined into the run_* entry points, so the whole decode (GELU, norms, softmax: their mul_add) compiles with that
    /// entry's instruction set
    #[inline(always)]
    unsafe fn decode_isa<I: Isa>(&self, c: &Ctx, rows: &[(bool, Vec<f32>)]) -> Vec<(Vec<i32>, Vec<i32>)> {
        // a plain loop: a closure (rows.iter().map(…)) is its own function, compiled without the entry's target features
        let mut out = Vec::with_capacity(rows.len());
        for (g, u) in rows { out.push(self.decode::<I>(c, *g, u)); }
        out
    }
    /// decode the rows (greedy flag, uniforms) on this CPU's instruction set (the same numbers on all of them)
    pub(super) fn decode_rows(&self, c: &Ctx, rows: &[(bool, Vec<f32>)]) -> Vec<(Vec<i32>, Vec<i32>)> {
        unsafe {
            match self.isa {
                #[cfg(target_arch = "x86_64")]
                IsaKind::Avx512 => run_avx512(self, c, rows),
                #[cfg(target_arch = "x86_64")]
                IsaKind::Avx2 => run_avx2(self, c, rows),
                #[cfg(target_arch = "aarch64")]
                IsaKind::Neon => self.decode_isa::<Neon>(c, rows),
                _ => self.decode_isa::<Scalar>(c, rows),
            }
        }
    }
}
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn run_avx2(g: &GenRs, c: &Ctx, rows: &[(bool, Vec<f32>)]) -> Vec<(Vec<i32>, Vec<i32>)> { g.decode_isa::<Avx2>(c, rows) }
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx2,fma")]
unsafe fn run_avx512(g: &GenRs, c: &Ctx, rows: &[(bool, Vec<f32>)]) -> Vec<(Vec<i32>, Vec<i32>)> { g.decode_isa::<Avx512>(c, rows) }

/// serve_gen.inv_cdf of one row: cumulative sums in f64 stored as float (torch's CPU cumsum), v = max(u, 1e-7) · total in
/// float, the first index whose sum reaches v (searchsorted, left), at most n − 1
fn inv_cdf(p: &[f32], u: f32) -> usize {
    let mut c = Vec::with_capacity(p.len());
    let mut acc = 0f64;
    for &x in p { acc += x as f64; c.push(acc as f32); }
    let v = u.max(1e-7) * c[c.len() - 1];
    c.iter().position(|&x| x >= v).unwrap_or(p.len()).min(p.len() - 1)
}
