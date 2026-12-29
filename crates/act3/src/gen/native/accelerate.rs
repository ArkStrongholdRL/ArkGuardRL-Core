//! Optional dense projections for formation bundles on Apple silicon.
//! Leave standard bundles on the reproducible, panel-wise path.
use super::Packed;

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn cblas_sgemm(
        layout: i32,
        trans_a: i32,
        trans_b: i32,
        m: i32,
        n: i32,
        k: i32,
        alpha: f32,
        a: *const f32,
        lda: i32,
        b: *const f32,
        ldb: i32,
        beta: f32,
        c: *mut f32,
        ldc: i32,
    );
}

impl Packed {
    pub(super) fn enable_dense(&mut self) {
        if self.o % 16 != 0 || self.o < 64 || self.k < 32 {
            return;
        }
        self.dense = vec![0.; self.k * self.o];
        for p in 0..self.np {
            for k in 0..self.k {
                let i = (p * self.k + k) * 16;
                let j = k * self.o + p * 16;
                self.dense[j..j + 16].copy_from_slice(&self.data[i..i + 16]);
            }
        }
    }

    #[inline]
    pub(super) fn dense_mm(
        &self,
        x: &[f32],
        rows: usize,
        bias: Option<&[f32]>,
        y: &mut [f32],
    ) -> bool {
        if self.dense.is_empty() || rows < 5 {
            return false;
        }
        let (k, n) = (self.k, self.o);
        let (Ok(ki), Ok(ni), Ok(mi)) = (i32::try_from(k), i32::try_from(n), i32::try_from(rows))
        else {
            return false;
        };
        assert!(x.len() >= rows * k && self.dense.len() == k * n && y.len() >= rows * n);
        // SAFETY: contiguous row-major matrices with the dimensions checked above.
        // 101 = CblasRowMajor, 111 = CblasNoTrans.
        unsafe {
            cblas_sgemm(
                101,
                111,
                111,
                mi,
                ni,
                ki,
                1.,
                x.as_ptr(),
                ki,
                self.dense.as_ptr(),
                ni,
                0.,
                y.as_mut_ptr(),
                ni,
            );
        }
        if let Some(b) = bias {
            for row in y[..rows * n].chunks_exact_mut(n) {
                for (out, &v) in row.iter_mut().zip(b) {
                    *out += v;
                }
            }
        }
        true
    }
}

/// Read a head directly from the interleaved QKV buffer. No transposed K,
/// packed weights, or per-head context copy. The dropout path is off at inference.
pub(super) fn attention(
    qkv: &[f32],
    out: &mut [f32],
    scores: &mut [f32],
    d: usize,
    hd: usize,
    nn: usize,
    nr: usize,
    scale: f32,
) {
    assert!(
        qkv.len() >= 3 * nn * d && out.len() >= nr * d && scores.len() >= nr * nn && d % hd == 0
    );
    assert!(nn >= nr && nn <= i32::MAX as usize && d <= i32::MAX as usize / 3);
    let ld = (3 * d) as i32;
    let (m, n, k) = (nr as i32, nn as i32, hd as i32);
    for a in (0..d).step_by(hd) {
        // SAFETY: each head is exactly hd consecutive elements in each token.
        // The output of Q @ K^T is contiguous; softmax is row-wise.
        unsafe {
            cblas_sgemm(
                101,
                111,
                112,
                m,
                n,
                k,
                scale,
                qkv[a..].as_ptr(),
                ld,
                qkv[d + a..].as_ptr(),
                ld,
                0.,
                scores.as_mut_ptr(),
                n,
            );
        }
        for r in scores[..nr * nn].chunks_exact_mut(nn) {
            super::fastmath::softmax(r);
        }
        unsafe {
            cblas_sgemm(
                101,
                111,
                111,
                m,
                k,
                n,
                1.,
                scores.as_ptr(),
                n,
                qkv[2 * d + a..].as_ptr(),
                ld,
                0.,
                out[a..].as_mut_ptr(),
                d as i32,
            );
        }
    }
}
