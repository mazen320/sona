//! Planned split-complex FFT with two-for-one real frames and the matching adjoint.

use std::f64::consts::PI;

/// Twiddles and bit-reversal for one power-of-two size. Radix-2, in place.
pub struct Fft {
    pub n: usize,
    twiddle: Vec<(Vec<f64>, Vec<f64>)>,
    rev: Vec<u32>,
}

impl Fft {
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 2, "FFT size must be a power of two");
        let bits = n.trailing_zeros();
        Fft {
            n,
            twiddle: (0..bits)
                .map(|stage| {
                    let half = 1usize << stage;
                    (0..half)
                        .map(|k| {
                            let a = -PI * k as f64 / half as f64;
                            (a.cos(), a.sin())
                        })
                        .unzip()
                })
                .collect(),
            rev: (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect(),
        }
    }

    /// Unnormalised forward transform, `X[k] = sum x[n] e^{-2 pi i k n / N}`.
    pub fn forward(&self, re: &mut [f64], im: &mut [f64]) {
        let n = self.n;
        let (re, im) = (&mut re[..n], &mut im[..n]);
        for (i, &j) in self.rev.iter().enumerate() {
            let j = j as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        // Pairs of radix-2 stages fused into radix-4 passes; the first pair has
        // no twiddles, and an odd stage count ends with one radix-2 pass.
        let stages = self.twiddle.len();
        let mut stage = 0;
        if stages >= 2 {
            for (r, i) in re.chunks_exact_mut(4).zip(im.chunks_exact_mut(4)) {
                let (ar, ai, br, bi) = (r[0] + r[1], i[0] + i[1], r[0] - r[1], i[0] - i[1]);
                let (cr, ci, dr, di) = (r[2] + r[3], i[2] + i[3], r[2] - r[3], i[2] - i[3]);
                r.copy_from_slice(&[ar + cr, br + di, ar - cr, br - di]);
                i.copy_from_slice(&[ai + ci, bi - dr, ai - ci, bi + dr]);
            }
            stage = 2;
        }
        while stage + 1 < stages {
            self.radix4(stage, re, im);
            stage += 2;
        }
        if stage < stages {
            let half = 1usize << stage;
            let (cos, sin) = &self.twiddle[stage];
            for (r, i) in re.chunks_exact_mut(2 * half).zip(im.chunks_exact_mut(2 * half)) {
                let (ra, rb) = r.split_at_mut(half);
                let (ia, ib) = i.split_at_mut(half);
                for k in 0..half {
                    let tr = rb[k] * cos[k] - ib[k] * sin[k];
                    let ti = rb[k] * sin[k] + ib[k] * cos[k];
                    (rb[k], ib[k]) = (ra[k] - tr, ia[k] - ti);
                    ra[k] += tr;
                    ia[k] += ti;
                }
            }
        }
    }

    /// Stages `stage` and `stage + 1` in one pass over memory.
    fn radix4(&self, stage: usize, re: &mut [f64], im: &mut [f64]) {
        let h = 1usize << stage;
        let (wc, ws) = (&self.twiddle[stage].0[..h], &self.twiddle[stage].1[..h]);
        let (vc, vs) = (&self.twiddle[stage + 1].0[..h], &self.twiddle[stage + 1].1[..h]);
        for (r, i) in re.chunks_exact_mut(4 * h).zip(im.chunks_exact_mut(4 * h)) {
            let (r0, r2) = r.split_at_mut(2 * h);
            let (i0, i2) = i.split_at_mut(2 * h);
            let ((r0, r1), (r2, r3)) = (r0.split_at_mut(h), r2.split_at_mut(h));
            let ((i0, i1), (i2, i3)) = (i0.split_at_mut(h), i2.split_at_mut(h));
            let (r1, r2, r3) = (&mut r1[..h], &mut r2[..h], &mut r3[..h]);
            let (i0, i1, i2, i3) = (&mut i0[..h], &mut i1[..h], &mut i2[..h], &mut i3[..h]);
            for k in 0..h {
                let (tr, ti) = (r1[k] * wc[k] - i1[k] * ws[k], r1[k] * ws[k] + i1[k] * wc[k]);
                let (ur, ui) = (r3[k] * wc[k] - i3[k] * ws[k], r3[k] * ws[k] + i3[k] * wc[k]);
                let (ar, ai, br, bi) = (r0[k] + tr, i0[k] + ti, r0[k] - tr, i0[k] - ti);
                let (cr, ci, dr, di) = (r2[k] + ur, i2[k] + ui, r2[k] - ur, i2[k] - ui);
                let (cr, ci) = (cr * vc[k] - ci * vs[k], cr * vs[k] + ci * vc[k]);
                // The upper half of the second stage's twiddles is -i times the lower.
                let (dr, di) = (dr * vs[k] + di * vc[k], di * vs[k] - dr * vc[k]);
                (r0[k], i0[k], r2[k], i2[k]) = (ar + cr, ai + ci, ar - cr, ai - ci);
                (r1[k], i1[k], r3[k], i3[k]) = (br + dr, bi + di, br - dr, bi - di);
            }
        }
    }

    /// Unnormalised inverse, `x[n] = sum X[k] e^{+2 pi i k n / N}`: a forward
    /// transform with the real and imaginary rails swapped.
    pub fn inverse(&self, re: &mut [f64], im: &mut [f64]) {
        self.forward(im, re);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_definition_and_inverts() {
        for n in [2usize, 4, 8, 16, 32, 64, 128] {
            let fft = Fft::new(n);
            let a: Vec<f64> = (0..n).map(|i| (i as f64 * 0.7).sin()).collect();
            let b: Vec<f64> = (0..n).map(|i| (i as f64 * 1.3).cos()).collect();
            let (mut re, mut im) = (a.clone(), b.clone());
            fft.forward(&mut re, &mut im);
            for k in 0..n {
                let (mut r, mut i) = (0.0, 0.0);
                for t in 0..n {
                    let (s, c) = (-2.0 * PI * (k * t % n) as f64 / n as f64).sin_cos();
                    r += a[t] * c - b[t] * s;
                    i += a[t] * s + b[t] * c;
                }
                assert!((re[k] - r).abs() < 1e-10 && (im[k] - i).abs() < 1e-10, "{n} bin {k}");
            }
            fft.inverse(&mut re, &mut im);
            for i in 0..n {
                assert!((re[i] / n as f64 - a[i]).abs() < 1e-12 && (im[i] / n as f64 - b[i]).abs() < 1e-12);
            }
        }
    }
}
