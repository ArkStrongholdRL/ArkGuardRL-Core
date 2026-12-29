//! FP32 kernels reserved for single-decision formation bundles. No change to
//! the reference generator, which uses double precision for the reductions.
use super::Ln;

// Only negative arguments occur in softmax (after subtracting the max) and erf.
// Reduce x = n ln(2) + r, |r| < .347. The two parts of ln(2) avoid cancellation.
#[inline(always)]
fn exp_neg(x: f32) -> f32 {
    let x = x.max(-87.);
    let t = x.mul_add(std::f32::consts::LOG2_E, 12582912.);
    let n = t - 12582912.;
    let r = n.mul_add(-0.69314575, x);
    let r = n.mul_add(-1.4286068e-6, r);
    let e = (1. / 5040.0_f32)
        .mul_add(r, 1. / 720.)
        .mul_add(r, 1. / 120.)
        .mul_add(r, 1. / 24.)
        .mul_add(r, 1. / 6.)
        .mul_add(r, 0.5)
        .mul_add(r, 1.)
        .mul_add(r, 1.);
    let pow = (t.to_bits() << 23).wrapping_add(127 << 23);
    e * f32::from_bits(pow)
}

#[inline]
pub(super) fn gelu(x: &mut [f32]) {
    // mul_add must be compiled inside the FMA target. On baseline x86-64
    // a non-inlined helper otherwise does a software operation per lane.
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: the required instruction set was just checked.
        return unsafe { gelu_avx(x) };
    }
    gelu_inner(x)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn gelu_avx(x: &mut [f32]) {
    gelu_inner(x)
}

#[inline(always)]
fn gelu_inner(x: &mut [f32]) {
    for v in x {
        let z = *v * std::f32::consts::FRAC_1_SQRT_2;
        let t = 1.0 / 0.3275911f32.mul_add(z.abs(), 1.);
        let r = 1.061405429f32
            .mul_add(t, -1.453152027)
            .mul_add(t, 1.421413741)
            .mul_add(t, -0.284496736)
            .mul_add(t, 0.254829592);
        let y = (-exp_neg(-z * z) * t).mul_add(r, 1.);
        *v *= 0.5 * (1. + y.copysign(z));
    }
}

#[inline]
pub(super) fn softmax(s: &mut [f32]) {
    // mul_add must be compiled inside the FMA target. On baseline x86-64
    // a non-inlined helper otherwise does a software operation per lane.
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: the required instruction set was just checked.
        return unsafe { softmax_avx(s) };
    }
    softmax_inner(s)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn softmax_avx(s: &mut [f32]) {
    softmax_inner(s)
}

#[inline(always)]
fn softmax_inner(s: &mut [f32]) {
    let mut m = f32::NEG_INFINITY;
    for &x in s.iter() {
        m = m.max(x);
    }
    for x in s.iter_mut() {
        *x = exp_neg(*x - m);
    }
    let mut sums = [0.; 4];
    let mut c = s.chunks_exact(4);
    for row in &mut c {
        for j in 0..4 {
            sums[j] += row[j];
        }
    }
    let inv = 1. / (sums.iter().sum::<f32>() + c.remainder().iter().sum::<f32>());
    for x in s {
        *x *= inv;
    }
}

// A separate centred sum for the variance keeps nearly constant rows stable.
#[inline]
pub(super) fn norm(x: &[f32], rows: usize, ln: &Ln, y: &mut [f32]) {
    // mul_add must be compiled inside the FMA target. On baseline x86-64
    // a non-inlined helper otherwise does a software operation per lane.
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: the required instruction set was just checked.
        return unsafe { norm_avx(x, rows, ln, y) };
    }
    norm_inner(x, rows, ln, y)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn norm_avx(x: &[f32], rows: usize, ln: &Ln, y: &mut [f32]) {
    norm_inner(x, rows, ln, y)
}

#[inline(always)]
fn norm_inner(x: &[f32], rows: usize, ln: &Ln, y: &mut [f32]) {
    let d = ln.g.len();
    if d % 8 != 0 {
        return super::layer_norm(x, rows, ln, y);
    }
    let scale = 1. / d as f32;
    for (a, b) in x[..rows * d]
        .chunks_exact(d)
        .zip(y[..rows * d].chunks_exact_mut(d))
    {
        let mut sum = [0.; 8];
        for q in a.chunks_exact(8) {
            for i in 0..8 {
                sum[i] += q[i];
            }
        }
        let mean = sum.iter().sum::<f32>() * scale;
        let mut var = [0.; 8];
        for q in a.chunks_exact(8) {
            for i in 0..8 {
                let z = q[i] - mean;
                var[i] = z.mul_add(z, var[i]);
            }
        }
        let inv = 1. / (var.iter().sum::<f32>() * scale + 1e-5).sqrt();
        for i in 0..d {
            b[i] = ((a[i] - mean) * inv).mul_add(ln.g[i], ln.b[i]);
        }
    }
}
