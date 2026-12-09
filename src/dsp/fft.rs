//! Pure-Rust Radix-2 Cooley-Tukey FFT & STFT Spectrogram computation.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    #[inline]
    pub fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    #[inline]
    pub fn mag(&self) -> f64 {
        (self.re * self.re + self.im * self.im).sqrt()
    }
}

/// In-place iterative Radix-2 Cooley-Tukey FFT. `buf.len()` MUST be a power of two.
pub fn fft_in_place(buf: &mut [Complex]) {
    let n = buf.len();
    assert!(n.is_power_of_two(), "FFT size must be power of two");
    if n <= 1 {
        return;
    }

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }

    // Butterfly stages
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = -2.0 * PI / (len as f64);
        let w_step = Complex::new(angle.cos(), angle.sin());
        for start in (0..n).step_by(len) {
            let mut w = Complex::new(1.0, 0.0);
            for k in 0..half {
                let u = buf[start + k];
                let v = buf[start + k + half];
                let t = Complex::new(w.re * v.re - w.im * v.im, w.re * v.im + w.im * v.re);
                buf[start + k] = Complex::new(u.re + t.re, u.im + t.im);
                buf[start + k + half] = Complex::new(u.re - t.re, u.im - t.im);
                w = Complex::new(
                    w.re * w_step.re - w.im * w_step.im,
                    w.re * w_step.im + w.im * w_step.re,
                );
            }
        }
        len <<= 1;
    }
}

pub fn hann_window(n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos()))
        .collect()
}

/// Compute STFT magnitude frames in dB (normalized so full-scale sine ~ 0 dB).
/// Returns `frames` vectors, each of length `fft_size / 2 + 1`.
pub fn stft_db(samples: &[f32], fft_size: usize, target_columns: usize) -> Vec<Vec<f32>> {
    assert!(fft_size.is_power_of_two());
    let bins = fft_size / 2 + 1;
    if samples.is_empty() || target_columns == 0 {
        return vec![vec![-100.0; bins]; target_columns.max(1)];
    }

    let window = hann_window(fft_size);
    let win_sum: f64 = window.iter().sum::<f64>().max(1.0);
    let scale = 2.0 / win_sum;

    let mut frames = Vec::with_capacity(target_columns);
    let mut work = vec![Complex::default(); fft_size];

    for col in 0..target_columns {
        let center = if target_columns == 1 {
            samples.len() / 2
        } else {
            (col as f64 / (target_columns - 1) as f64 * (samples.len().saturating_sub(1)) as f64)
                as usize
        };
        let half = fft_size / 2;
        for i in 0..fft_size {
            let s_idx = (center + i).checked_sub(half);
            let sample = match s_idx {
                Some(idx) if idx < samples.len() => samples[idx] as f64,
                _ => 0.0,
            };
            work[i] = Complex::new(sample * window[i], 0.0);
        }
        fft_in_place(&mut work);

        let mut col_db = Vec::with_capacity(bins);
        for bin in 0..bins {
            let mag = work[bin].mag() * scale;
            let db = if mag <= 1e-6 {
                -120.0
            } else {
                (20.0 * mag.log10()).clamp(-120.0, 6.0)
            };
            col_db.push(db as f32);
        }
        frames.push(col_db);
    }

    frames
}
