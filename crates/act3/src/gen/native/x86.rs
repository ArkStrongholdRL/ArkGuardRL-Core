use super::{gemm_rem, Packed};
use std::arch::x86_64::*;
/// R rows × the 16 columns of one panel (2R ymm accumulators); bias added after the sum
macro_rules! blk2 { ($R:literal, $xp:expr, $wp:expr, $k:expr, $r:expr, $yp:expr, $o:expr, $p:expr, $bias:expr) => {{
    let mut a = [_mm256_setzero_ps(); 2 * $R];
    let x0 = $xp.add($r * $k);
    for kk in 0..$k {
        let w0 = _mm256_loadu_ps($wp.add(kk * 16));
        let w1 = _mm256_loadu_ps($wp.add(kk * 16 + 8));
        for q in 0..$R { let v = _mm256_set1_ps(*x0.add(q * $k + kk)); a[2 * q] = _mm256_fmadd_ps(v, w0, a[2 * q]); a[2 * q + 1] = _mm256_fmadd_ps(v, w1, a[2 * q + 1]); }
    }
    for q in 0..$R {
        let (mut v0, mut v1) = (a[2 * q], a[2 * q + 1]);
        if let Some(b) = $bias { v0 = _mm256_add_ps(v0, _mm256_loadu_ps(b.as_ptr().add($p * 16))); v1 = _mm256_add_ps(v1, _mm256_loadu_ps(b.as_ptr().add($p * 16 + 8))); }
        let yq = $yp.add(($r + q) * $o + $p * 16);
        _mm256_storeu_ps(yq, v0); _mm256_storeu_ps(yq.add(8), v1);
    }
}}; }
/// blocks of 6 rows, then 4, 2, 1 for the rest
#[target_feature(enable = "avx2,fma")]
#[inline]
pub unsafe fn gemm_avx2(x: &[f32], rows: usize, w: &Packed, bias: Option<&[f32]>, y: &mut [f32]) {
    let (k, o) = (w.k, w.o);
    assert!(x.len() >= rows * k && y.len() >= rows * o);
    let (xp, yp) = (x.as_ptr(), y.as_mut_ptr());
    for p in 0..w.np {
        let wp = w.data.as_ptr().add(p * k * 16);
        let mut r = 0;
        while r + 6 <= rows { blk2!(6, xp, wp, k, r, yp, o, p, bias); r += 6; }
        if r + 4 <= rows { blk2!(4, xp, wp, k, r, yp, o, p, bias); r += 4; }
        if r + 2 <= rows { blk2!(2, xp, wp, k, r, yp, o, p, bias); r += 2; }
        if r < rows { blk2!(1, xp, wp, k, r, yp, o, p, bias); }
    }
    gemm_rem(x, rows, w, bias, y);
}
/// R rows × two panels (32 columns, 2R zmm accumulators)
macro_rules! blk512x2 { ($R:literal, $xp:expr, $wa:expr, $wb:expr, $k:expr, $r:expr, $yp:expr, $o:expr, $p:expr, $bias:expr) => {{
    let mut a = [_mm512_setzero_ps(); 2 * $R];
    let x0 = $xp.add($r * $k);
    for kk in 0..$k {
        let w0 = _mm512_loadu_ps($wa.add(kk * 16));
        let w1 = _mm512_loadu_ps($wb.add(kk * 16));
        for q in 0..$R { let v = _mm512_set1_ps(*x0.add(q * $k + kk)); a[2 * q] = _mm512_fmadd_ps(v, w0, a[2 * q]); a[2 * q + 1] = _mm512_fmadd_ps(v, w1, a[2 * q + 1]); }
    }
    for q in 0..$R {
        let (mut v0, mut v1) = (a[2 * q], a[2 * q + 1]);
        if let Some(b) = $bias { v0 = _mm512_add_ps(v0, _mm512_loadu_ps(b.as_ptr().add($p * 16))); v1 = _mm512_add_ps(v1, _mm512_loadu_ps(b.as_ptr().add($p * 16 + 16))); }
        let yq = $yp.add(($r + q) * $o + $p * 16);
        _mm512_storeu_ps(yq, v0); _mm512_storeu_ps(yq.add(16), v1);
    }
}}; }
/// R rows × one panel (R zmm accumulators)
macro_rules! blk512 { ($R:literal, $xp:expr, $wa:expr, $k:expr, $r:expr, $yp:expr, $o:expr, $p:expr, $bias:expr) => {{
    let mut a = [_mm512_setzero_ps(); $R];
    let x0 = $xp.add($r * $k);
    for kk in 0..$k { let w0 = _mm512_loadu_ps($wa.add(kk * 16)); for q in 0..$R { a[q] = _mm512_fmadd_ps(_mm512_set1_ps(*x0.add(q * $k + kk)), w0, a[q]); } }
    for q in 0..$R {
        let mut v0 = a[q];
        if let Some(b) = $bias { v0 = _mm512_add_ps(v0, _mm512_loadu_ps(b.as_ptr().add($p * 16))); }
        _mm512_storeu_ps($yp.add(($r + q) * $o + $p * 16), v0);
    }
}}; }
/// pairs of panels in blocks of 6 rows (then 4, 2, 1), then a last single panel the same way
#[target_feature(enable = "avx512f,avx2,fma")]
#[inline]
pub unsafe fn gemm_avx512(x: &[f32], rows: usize, w: &Packed, bias: Option<&[f32]>, y: &mut [f32]) {
    let (k, o) = (w.k, w.o);
    assert!(x.len() >= rows * k && y.len() >= rows * o);
    let (xp, yp) = (x.as_ptr(), y.as_mut_ptr());
    let mut p = 0;
    while p + 2 <= w.np {
        let (wa, wb) = (w.data.as_ptr().add(p * k * 16), w.data.as_ptr().add((p + 1) * k * 16));
        let mut r = 0;
        while r + 6 <= rows { blk512x2!(6, xp, wa, wb, k, r, yp, o, p, bias); r += 6; }
        if r + 4 <= rows { blk512x2!(4, xp, wa, wb, k, r, yp, o, p, bias); r += 4; }
        if r + 2 <= rows { blk512x2!(2, xp, wa, wb, k, r, yp, o, p, bias); r += 2; }
        if r < rows { blk512x2!(1, xp, wa, wb, k, r, yp, o, p, bias); }
        p += 2;
    }
    if p < w.np {
        let wa = w.data.as_ptr().add(p * k * 16);
        let mut r = 0;
        while r + 6 <= rows { blk512!(6, xp, wa, k, r, yp, o, p, bias); r += 6; }
        if r + 4 <= rows { blk512!(4, xp, wa, k, r, yp, o, p, bias); r += 4; }
        if r + 2 <= rows { blk512!(2, xp, wa, k, r, yp, o, p, bias); r += 2; }
        if r < rows { blk512!(1, xp, wa, k, r, yp, o, p, bias); }
    }
    gemm_rem(x, rows, w, bias, y);
}

/// super::expf on 4 lanes: the same IEEE operations in the same order (no contraction), so the same bits
#[inline(always)]
unsafe fn expf4(x: __m128) -> __m128 {
    const LOG2E: f64 = std::f64::consts::LOG2_E;
    const LN2_HI: f64 = 6.93147180369123816490e-01;
    const LN2_LO: f64 = 1.90821492927058770002e-10;
    const MAGIC: f64 = 6755399441055744.0;
    let xd = _mm256_cvtps_pd(x);
    let xd = _mm256_blendv_pd(xd, _mm256_set1_pd(-200.0), _mm256_cmp_pd::<_CMP_LT_OQ>(xd, _mm256_set1_pd(-200.0)));
    let xd = _mm256_blendv_pd(xd, _mm256_set1_pd(100.0), _mm256_cmp_pd::<_CMP_GT_OQ>(xd, _mm256_set1_pd(100.0)));
    let t = _mm256_add_pd(_mm256_mul_pd(xd, _mm256_set1_pd(LOG2E)), _mm256_set1_pd(MAGIC));
    let n = _mm256_sub_pd(t, _mm256_set1_pd(MAGIC));
    let ni = _mm256_sub_epi64(_mm256_castpd_si256(t), _mm256_set1_epi64x(MAGIC.to_bits() as i64));
    let r = _mm256_sub_pd(_mm256_sub_pd(xd, _mm256_mul_pd(n, _mm256_set1_pd(LN2_HI))), _mm256_mul_pd(n, _mm256_set1_pd(LN2_LO)));
    let c = |v: f64| _mm256_set1_pd(v);
    let h = |a: __m256d, k: f64| _mm256_add_pd(c(k), _mm256_mul_pd(r, a));
    let p = _mm256_add_pd(c(1.0 / 3628800.0), _mm256_mul_pd(r, c(1.0 / 39916800.0)));
    let p = h(p, 1.0 / 362880.0);
    let p = h(p, 1.0 / 40320.0);
    let p = h(p, 1.0 / 5040.0);
    let p = h(p, 1.0 / 720.0);
    let p = h(p, 1.0 / 120.0);
    let p = h(p, 1.0 / 24.0);
    let p = h(p, 1.0 / 6.0);
    let p = h(p, 0.5);
    let p = h(p, 1.0);
    let p = h(p, 1.0);
    let scale = _mm256_slli_epi64::<52>(_mm256_add_epi64(ni, _mm256_set1_epi64x(1023)));
    _mm256_cvtpd_ps(_mm256_mul_pd(p, _mm256_castsi256_pd(scale)))
}
/// super::gelu on 8 lanes, operation for operation
#[inline(always)]
unsafe fn gelu8(v: __m256) -> __m256 {
    let sign = _mm256_set1_ps(-0.0);
    let x = _mm256_mul_ps(v, _mm256_set1_ps(std::f32::consts::FRAC_1_SQRT_2));
    let one = _mm256_set1_ps(1.0);
    let t = _mm256_div_ps(one, _mm256_fmadd_ps(_mm256_set1_ps(0.3275911), _mm256_andnot_ps(sign, x), one));
    let r = _mm256_fmadd_ps(_mm256_set1_ps(1.061405429), t, _mm256_set1_ps(-1.453152027));
    let r = _mm256_fmadd_ps(r, t, _mm256_set1_ps(1.421413741));
    let r = _mm256_fmadd_ps(r, t, _mm256_set1_ps(-0.284496736));
    let r = _mm256_fmadd_ps(r, t, _mm256_set1_ps(0.254829592));
    let nx2 = _mm256_xor_ps(_mm256_mul_ps(x, x), sign);
    let e = _mm256_set_m128(expf4(_mm256_extractf128_ps::<1>(nx2)), expf4(_mm256_castps256_ps128(nx2)));
    let y = _mm256_fmadd_ps(_mm256_mul_ps(_mm256_xor_ps(e, sign), t), r, one);
    let erf = _mm256_xor_ps(y, _mm256_and_ps(x, sign));
    _mm256_mul_ps(_mm256_mul_ps(v, _mm256_set1_ps(0.5)), _mm256_add_ps(one, erf))
}
#[target_feature(enable = "avx2,fma")]
#[inline]
pub unsafe fn gelu_avx2(v: &mut [f32]) {
    let n8 = v.len() / 8 * 8;
    let p = v.as_mut_ptr();
    let mut i = 0;
    while i < n8 { _mm256_storeu_ps(p.add(i), gelu8(_mm256_loadu_ps(p.add(i)))); i += 8; }
    for x in v[n8..].iter_mut() { *x = super::gelu(*x); }
}
#[target_feature(enable = "avx2,fma")]
#[inline]
pub unsafe fn exps_avx2(v: &mut [f32], m: f32) {
    let n4 = v.len() / 4 * 4;
    let p = v.as_mut_ptr();
    let mm = _mm_set1_ps(m);
    let mut i = 0;
    while i < n4 { _mm_storeu_ps(p.add(i), expf4(_mm_sub_ps(_mm_loadu_ps(p.add(i)), mm))); i += 4; }
    for x in v[n4..].iter_mut() { *x = super::expf(*x - m); }
}
