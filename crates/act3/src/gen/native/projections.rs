//! Memoize independent projections inside a single placement request.
//! All rows still go through attention after local encodings are updated.
//! Nothing persists across boards, models or calls to place_snapshot.
use super::*;

#[derive(Default)]
pub(super) struct Rows {
    previous: Vec<f32>,
    values: Vec<f32>,
    indices: Vec<usize>,
    xs: Vec<f32>,
    ys: Vec<f32>,
}
impl Rows {
    // Copy the exact inputs, including any occupancy and layer changes.
    // The same row index always belongs to the same operator or grid cell.
    #[inline(always)]
    pub(super) fn project(
        &mut self,
        rows: usize,
        input: &[f32],
        out: &mut [f32],
        project: impl FnOnce(usize, &[f32], &mut [f32]),
    ) {
        if rows == 0 {
            return;
        }
        let k = input.len() / rows;
        let d = out.len() / rows;
        debug_assert_eq!(k * rows, input.len());
        debug_assert_eq!(d * rows, out.len());
        if self.previous.len() != input.len() || self.values.len() != out.len() {
            project(rows, input, out);
            self.previous = input.to_vec();
            self.values = out.to_vec();
            return;
        }
        self.indices.clear();
        self.xs.clear();
        let mut cursor = 0;
        for (i, (a, b)) in self
            .previous
            .chunks_exact_mut(k)
            .zip(input.chunks_exact(k))
            .enumerate()
        {
            if a != b {
                // Copy contiguous unchanged spans directly to the caller.
                out[cursor..i * d].copy_from_slice(&self.values[cursor..i * d]);
                cursor = (i + 1) * d;
                self.indices.push(i);
                self.xs.extend_from_slice(b);
                a.copy_from_slice(b);
            }
        }
        out[cursor..].copy_from_slice(&self.values[cursor..]);
        let m = self.indices.len();
        if m == 0 {
            return;
        }
        self.ys.resize(m * d, 0.);
        project(m, &self.xs, &mut self.ys);
        for (&i, v) in self.indices.iter().zip(self.ys.chunks_exact(d)) {
            self.values[i * d..(i + 1) * d].copy_from_slice(v);
            out[i * d..(i + 1) * d].copy_from_slice(v);
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    pub tile: std::cell::RefCell<Rows>,
    pub piece: std::cell::RefCell<Rows>,
    pub qkv: std::cell::RefCell<Rows>,
    pub position: std::cell::RefCell<Rows>,
}

/// Two independent projections with the same activation as the decoder.
/// Keep the standard model and trace layouts intact.
#[inline(always)]
pub(super) unsafe fn token<I: Isa>(
    m: usize,
    x: &[f32],
    h: &mut [f32],
    a: &Lin,
    b: &Lin,
    lean: bool,
    cache: &std::cell::RefCell<Rows>,
) {
    let compute = |r: usize, v: &[f32], out: &mut [f32]| {
        let mut hidden = vec![0f32; r * a.w.o];
        I::gemm(v, r, &a.w, Some(&a.b), &mut hidden);
        if lean {
            fastmath::gelu(&mut hidden);
        } else {
            I::gelu(&mut hidden);
        }
        I::gemm(&hidden, r, &b.w, Some(&b.b), out);
    };
    if lean {
        cache.borrow_mut().project(m, x, h, compute);
    } else {
        compute(m, x, h);
    }
}
