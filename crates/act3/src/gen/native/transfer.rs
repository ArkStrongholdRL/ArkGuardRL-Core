//! Export supervised training steps from a frozen placement generator. All
//! actions are captured before fight labels are available. The student keeps
//! the embedding tables and learns smaller projection/attention/placement heads.
use super::*;

const SN: usize = 20;
const NT: usize = 24;
const PX: usize = 195;
const TX: usize = 46;
const GX: usize = 463;
const D: usize = 192;
const COLS: usize = 12;
const WIDTH: usize = 10 + GX + SN * (PX + 6) + NT * (TX + 1) + NT * 4 * COLS + 2 * D;

fn best(lpp: &[f32], rows: &[Vec<(u32, f32)>]) -> Option<(usize, u32)> {
    let (mut score, mut best) = (f32::NEG_INFINITY, None);
    for (p, r) in rows.iter().enumerate() {
        for &(z, v) in r {
            if v + lpp[p] > score {
                score = v + lpp[p];
                best = Some((p, z));
            }
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
pub(super) fn capture(
    buf: &mut Vec<u8>,
    c: &Ctx,
    gx: &[f32],
    px: &[f32],
    tx: &[f32],
    fs: &[f32],
    h: &[f32],
    sp: &[usize],
    ent: &[(usize, u32)],
    nbs: &[(usize, usize)],
    gf: &[f32],
    lf: &[(usize, u32, f32, f32)],
    lpp: &[f32],
    rows: &[Vec<(u32, f32)>],
    gate: &[f32],
) {
    let f = c.f;
    let sn = f.sn;
    let nt = f.tiles.len();
    let Some((p, z)) = best(lpp, rows) else {
        return;
    };
    let sl = f.fsl[p];
    let mut dst = vec![0f32; WIDTH];
    let late = f.sm_on && f.late[p];
    dst[..10].copy_from_slice(&[
        sn as f32,
        nt as f32,
        sl as f32,
        if late { 1. } else { 0. },
        if late { gate[p].clamp(-20., 20.) } else { 0. },
        if z as usize == nt * 4 { 96. } else { z as f32 },
        f.stage as f32,
        f.bossid as f32,
        f.fsl.len() as f32,
        0.,
    ]);
    let mut i = 10;
    dst[i..i + GX].copy_from_slice(gx);
    i += GX;
    for s in 0..sn {
        let j = i + s * (PX + 6);
        dst[j..j + PX].copy_from_slice(&px[s * PX..(s + 1) * PX]);
        dst[j + PX..j + PX + 4].copy_from_slice(&fs[s * 4..s * 4 + 4]);
        dst[j + PX + 4] = f.smid.get(s).copied().unwrap_or(0) as f32;
    }
    for s in 0..SN {
        dst[i + s * (PX + 6) + PX + 5] = -1000.;
    }
    for (q, &s) in f.fsl.iter().enumerate() {
        dst[i + s * (PX + 6) + PX + 5] = lpp[q].max(-1000.);
    }
    i += SN * (PX + 6);
    for t in 0..nt {
        let j = i + t * (TX + 1);
        dst[j..j + TX].copy_from_slice(&tx[t * TX..(t + 1) * TX]);
        dst[j + TX] = c.ter[t] as f32;
    }
    i += NT * (TX + 1);
    for t in 0..NT * 4 {
        dst[i + t * COLS + 11] = -1000.;
    }
    for (k, &(q, td)) in ent.iter().enumerate() {
        if sp[q] != p {
            continue;
        }
        let j = i + td as usize * COLS;
        dst[j..j + 7].copy_from_slice(&gf[k * 9..k * 9 + 7]);
        dst[j + 7] = if nbs[k].0 == sn { SN } else { nbs[k].0 } as f32;
        dst[j + 8] = if nbs[k].1 == sn { SN } else { nbs[k].1 } as f32;
        dst[j + 9] = lf[k].2;
        dst[j + 10] = lf[k].3;
    }
    for &(td, score) in &rows[p] {
        if (td as usize) < nt * 4 {
            dst[i + td as usize * COLS + 11] = score;
        }
    }
    i += NT * 4 * COLS;
    dst[i..i + D].copy_from_slice(&h[..D]);
    dst[i + D..].copy_from_slice(&h[(1 + sl) * D..(2 + sl) * D]);
    buf.reserve(WIDTH * 2);
    for v in dst {
        buf.extend_from_slice(&half::f16::from_f32(v).to_bits().to_le_bytes());
    }
}

impl GenRs {
    unsafe fn transfer_isa<I: Isa>(&self, c: &Ctx, buf: &mut Vec<u8>, learner: Option<&GenRs>) {
        let f = c.f;
        let visit = learner.map(|student| (student, student.ctx(f)));
        let (mut ct, mut cd) = f.start();
        for _ in &f.fsl {
            let teacher = self.step::<I>(c, &ct, &cd, Some(buf));
            // Labels always come from the full proposal network. At collection
            // time the smaller policy may supply the prefix of the next step.
            let out = if let Some((student, ctx)) = &visit {
                student.step::<I>(ctx, &ct, &cd, None)
            } else {
                teacher
            };
            let Some((p, z)) = best(&out.lpp, &out.rows) else {
                break;
            };
            let i = f.fsl[p];
            if (z as usize) >= 4 * f.tiles.len() {
                ct[i] = -2;
                cd[i] = 0;
            } else {
                ct[i] = (z / 4) as i32;
                cd[i] = (z % 4) as i32;
            }
        }
    }
    pub fn transfer_steps(&self, s: &Value, learner: Option<&GenRs>) -> Result<Vec<u8>, String> {
        let n = &self.net;
        if n.piece_in.0.i() != PX
            || n.tile_in.0.i() != TX
            || n.glob_in.0.i() != GX
            || n.d != D
            || n.lpp.is_none()
            || n.teremb.is_none()
            || self.tab.lp.is_none()
        {
            return Err("transfer requires the 192d LP/terrain teacher".into());
        }
        let Ok(f) = self.tab.feats(s, self.has_summon()) else {
            return Ok(vec![]);
        };
        if f.sn > SN || f.tiles.len() > NT {
            return Ok(vec![]);
        }
        let c = self.ctx(&f);
        let mut data = Vec::with_capacity(WIDTH * 2 * f.fsl.len());
        unsafe {
            match self.isa {
                #[cfg(target_arch = "aarch64")]
                IsaKind::Neon => self.transfer_isa::<Neon>(&c, &mut data, learner),
                #[cfg(target_arch = "x86_64")]
                IsaKind::Avx2 => self.transfer_isa::<Avx2>(&c, &mut data, learner),
                #[cfg(target_arch = "x86_64")]
                IsaKind::Avx512 => self.transfer_isa::<Avx512>(&c, &mut data, learner),
                _ => self.transfer_isa::<Scalar>(&c, &mut data, learner),
            }
        }
        Ok(data)
    }
}
