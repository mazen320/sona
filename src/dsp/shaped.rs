//! `voice()` and `texture()`: the forward half of the differentiable model in
//! `crate::ddsp::bank`. Both share their knot maths with it, so a fitted model
//! prints as a script that renders the same samples.
//!
//! * `voice`: a harmonic series whose amplitudes are read through moving
//!   formants (Lorentzian peaks) with a spectral tilt, at control rate.
//! * `texture`: white noise split into log-spaced bands that add back up to
//!   the input, each with its own gain trajectory (time-varying EQ on noise).

use crate::ddsp::fft::Fft;
use crate::dsp::{ModCurve, Rng, TAU};

/// Samples between updates of harmonic amplitudes, pitch and band gains.
pub const CONTROL: usize = 64;
pub const MAX_HARMONICS: usize = 64;
/// Lowest gain a knot can express, so knots can be interpolated in dB.
const FLOOR: f64 = 1e-5;

/// C1 release starting at `gate` seconds from the start of the layer.
/// Returns the amplitude and its partials w.r.t. ln gate and ln release.
/// The minimum release prevents a discontinuity even for `release=0ms`.
pub fn cutoff(t: f64, gate: f64, release: f64) -> (f64, f64, f64) {
    let width = release.max(0.001);
    let u = (t - gate) / width;
    if u <= 0.0 {
        return (1.0, 0.0, 0.0);
    }
    if u >= 1.0 {
        return (0.0, 0.0, 0.0);
    }
    let slope = 6.0 * u * (1.0 - u);
    (
        (1.0 - u).powi(2) * (1.0 + 2.0 * u),
        slope * gate / width,
        if release > 0.001 { slope * u } else { 0.0 },
    )
}

/// Linear interpolation between knots spread over `0..len`: `(index, fraction)`.
pub fn knot(i: usize, len: usize, knots: usize) -> (usize, f64) {
    if knots < 2 {
        return (0, 0.0);
    }
    let p = i as f64 / len.max(2) as f64 * (knots - 1) as f64;
    let k = (p as usize).min(knots - 2);
    (k, (p - k as f64).min(1.0))
}

pub fn interp(v: &[f64], i: usize, len: usize) -> f64 {
    let (k, f) = knot(i, len, v.len());
    if v.len() < 2 { v[0] } else { v[k] * (1.0 - f) + v[k + 1] * f }
}

/// Texture knots crowd towards the attack: knot `k` sits at `(k / last)^2`.
pub fn early(i: usize, len: usize) -> usize {
    ((i as f64 / len.max(1) as f64).sqrt() * len as f64) as usize
}

/// `1 / (1 + ((f - F) / B)^2)` and its slope in `f`.
pub fn formant(f: f64, hz: f64, width: f64) -> (f64, f64) {
    let u = (f - hz) / width;
    let r = 1.0 / (1.0 + u * u);
    (r, -2.0 * u * r * r / width)
}

/// Fundamental source for `voice`.
pub enum Pitch {
    /// Hz at evenly spaced knots, interpolated in log-frequency.
    Knots(Vec<f64>),
    Curve(ModCurve),
}

pub struct Formant {
    /// Centre in Hz at evenly spaced knots (one knot = static).
    pub hz: Vec<f64>,
    /// Half-width in Hz.
    pub width: f64,
    /// Linear peak gain.
    pub gain: f64,
}

pub struct VoiceSpec {
    pub pitch: Pitch,
    /// Linear loudness knots, interpolated in dB.
    pub level: Vec<f64>,
    pub formants: Vec<Formant>,
    /// Harmonic `n` is scaled by `n^-tilt`.
    pub tilt: f64,
    /// Multiplies the pitch (not the formants).
    pub tune: f64,
}

fn ln_knots(v: &[f64]) -> Vec<f64> {
    if v.is_empty() { vec![0.0] } else { v.iter().map(|x| x.max(FLOOR).ln()).collect() }
}

/// Harmonic amplitudes and pitch at control rate: `(harmonics, f0, amp)` with
/// `amp[frame * harmonics + h]`. Shared with `ddsp::bank`.
pub fn voice_frames(sr: f64, len: usize, f0: Vec<f64>, level: &dyn Fn(usize) -> f64, formants: &[(Vec<f64>, f64, f64)], tilt: f64) -> (usize, Vec<f64>, Vec<f64>) {
    let frames = f0.len();
    let low = f0.iter().copied().fold(f64::INFINITY, f64::min);
    let harmonics = ((0.45 * sr / low) as usize).clamp(1, MAX_HARMONICS);
    let mut amp = vec![0.0; frames * harmonics];
    for (c, row) in amp.chunks_exact_mut(harmonics).enumerate() {
        let loud = level(c * CONTROL);
        for (ln_hz, ln_width, ln_gain) in formants {
            let hz = interp(ln_hz, c * CONTROL, len).exp();
            let (width, gain) = (ln_width.exp(), ln_gain.exp());
            for (h, a) in row.iter_mut().enumerate() {
                let f = (h + 1) as f64 * f0[c];
                if f < 0.45 * sr {
                    *a += loud * gain * formant(f, hz, width).0;
                }
            }
        }
        for (h, a) in row.iter_mut().enumerate() {
            *a *= ((h + 1) as f64).powf(-tilt);
        }
    }
    (harmonics, f0, amp)
}

/// Additive oscillator over control-rate frames. Calls `f(sample, (frame,
/// fraction), y, phasors)`; the phasor of harmonic `h` is `(cos, sin)`.
pub fn sing(sr: f64, len: usize, harmonics: usize, f0: &[f64], amp: &[f64], mut f: impl FnMut(usize, (usize, f64), f64, &[(f64, f64)])) {
    let h = harmonics;
    let mut phase = 0.0f64;
    let mut z = vec![(0.0, 0.0); h];
    for i in 0..len {
        let (c, t) = (i / CONTROL, (i % CONTROL) as f64 / CONTROL as f64);
        let (s1, c1) = phase.sin_cos();
        let (mut re, mut im) = (c1, s1);
        let (a, b) = (&amp[c * h..(c + 1) * h], &amp[(c + 1) * h..(c + 2) * h]);
        let mut y = 0.0;
        for ((z, a), b) in z.iter_mut().zip(a).zip(b) {
            *z = (re, im);
            y += (a + (b - a) * t) * im;
            (re, im) = (re * c1 - im * s1, re * s1 + im * c1);
        }
        f(i, (c, t), y, &z);
        phase = (phase + TAU * (f0[c] + (f0[c + 1] - f0[c]) * t) / sr) % TAU;
    }
}

/// Renders a `voice` (mono, before `breath` and `decay`).
pub fn voice(sample_rate: u32, frames: usize, spec: &VoiceSpec) -> Vec<f64> {
    let (sr, len) = (sample_rate as f64, frames);
    let count = len / CONTROL + 2;
    let f0: Vec<f64> = (0..count)
        .map(|c| {
            let hz = match &spec.pitch {
                Pitch::Knots(k) => interp(&ln_knots(k), c * CONTROL, len).exp(),
                Pitch::Curve(curve) => curve.sample((c * CONTROL).min(len), len, sample_rate),
            };
            (hz * spec.tune).clamp(20.0, 4000.0)
        })
        .collect();
    let level = ln_knots(&spec.level);
    let formants: Vec<(Vec<f64>, f64, f64)> =
        spec.formants.iter().map(|q| (ln_knots(&q.hz), q.width.max(1.0).ln(), q.gain.max(FLOOR).ln())).collect();
    let (h, f0, amp) = voice_frames(sr, len, f0, &|i| interp(&level, i, len).exp(), &formants, spec.tilt);
    let mut out = vec![0.0; len];
    sing(sr, len, h, &f0, &amp, |i, _, y, _| out[i] = y);
    out
}

/// Classic vowel formants (Hz, half-width Hz, dB).
pub fn vowel(name: &str) -> Option<[(f64, f64, f64); 4]> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" | "ah" => [(730.0, 60.0, 0.0), (1090.0, 70.0, -5.0), (2440.0, 90.0, -15.0), (3400.0, 120.0, -24.0)],
        "e" | "eh" => [(530.0, 50.0, 0.0), (1840.0, 80.0, -8.0), (2480.0, 100.0, -14.0), (3500.0, 120.0, -24.0)],
        "i" | "ee" => [(270.0, 40.0, 0.0), (2290.0, 80.0, -12.0), (3010.0, 100.0, -16.0), (3700.0, 120.0, -24.0)],
        "o" | "oh" => [(570.0, 50.0, 0.0), (840.0, 60.0, -4.0), (2410.0, 90.0, -20.0), (3400.0, 120.0, -28.0)],
        "u" | "oo" => [(300.0, 40.0, 0.0), (870.0, 60.0, -10.0), (2240.0, 90.0, -24.0), (3400.0, 120.0, -30.0)],
        _ => return None,
    })
}

/// Centre of band `b` of `count` (log-spaced from 120 Hz to 14 kHz).
pub fn band_hz(b: usize, count: usize, sr: f64) -> f64 {
    let (lo, hi) = (120.0f64.ln(), 14_000.0f64.min(sr * 0.42).ln());
    (lo + (hi - lo) * b as f64 / (count - 1).max(1) as f64).exp()
}

/// Partition of unity over log-frequency up to 14 kHz: the bands add up to the
/// input there. Above it the top band rolls off over half an octave, so noise
/// never carries harsh near-Nyquist hiss.
pub fn split_bands(x: &[f64], sr: f64, count: usize) -> Vec<Vec<f64>> {
    let count = count.max(1);
    let n = (x.len() * 2).next_power_of_two().max(2);
    let fft = Fft::new(n);
    let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
    re[..x.len()].copy_from_slice(x);
    fft.forward(&mut re, &mut im);
    let (lo, hi) = (120.0f64.ln(), 14_000.0f64.min(sr * 0.42).ln());
    let weight = |hz: f64, b: usize| {
        let p = ((hz.max(1.0).ln() - lo) / (hi - lo) * (count - 1).max(1) as f64).clamp(0.0, (count - 1) as f64);
        let above = ((hz.max(1.0).ln() - hi) / std::f64::consts::LN_2 * 2.0).clamp(0.0, 1.0);
        (1.0 - (p - b as f64).abs()).max(0.0) * (1.0 - above)
    };
    (0..count)
        .map(|b| {
            let (mut r, mut i) = (re.clone(), im.clone());
            for k in 0..n {
                let w = weight(k.min(n - k) as f64 * sr / n as f64, b) / n as f64;
                r[k] *= w;
                i[k] *= w;
            }
            fft.inverse(&mut r, &mut i);
            r.truncate(x.len());
            r
        })
        .collect()
}

/// Band-split white noise. Short sounds are split in one transform so they
/// match `ddsp::bank` sample for sample; long ones use overlapping blocks.
pub fn band_noise(sample_rate: u32, frames: usize, count: usize, seed: u64) -> Vec<Vec<f64>> {
    const ONE_SHOT: usize = 1 << 18;
    const BLOCK: usize = 1 << 15;
    let sr = sample_rate as f64;
    let mut rng = Rng::new(seed);
    let noise: Vec<f64> = (0..frames).map(|_| rng.next_bipolar()).collect();
    if frames <= ONE_SHOT {
        return split_bands(&noise, sr, count);
    }
    // Sine windows at 50% overlap keep the noise power constant.
    let mut out = vec![vec![0.0; frames]; count.max(1)];
    let hop = BLOCK / 2;
    let window = |i: usize| (std::f64::consts::PI * (i as f64 + 0.5) / BLOCK as f64).sin();
    // Blocks start half a block early so every sample is covered twice.
    let mut start = -(hop as isize);
    while start < frames as isize {
        let at = |i: usize| usize::try_from(start + i as isize).ok().filter(|&j| j < frames);
        let block: Vec<f64> = (0..BLOCK).map(|i| at(i).map_or(0.0, |j| noise[j] * window(i))).collect();
        for (o, b) in out.iter_mut().zip(split_bands(&block, sr, count)) {
            for (i, v) in b.iter().enumerate() {
                if let Some(j) = at(i) {
                    o[j] += v * window(i);
                }
            }
        }
        start += hop as isize;
    }
    out
}

/// Renders a `texture`: `gains[band]` are linear knots (interpolated in dB,
/// crowded towards the attack), applied per control block.
pub fn texture(sample_rate: u32, frames: usize, gains: &[Vec<f64>], seed: u64) -> Vec<f64> {
    let bands = band_noise(sample_rate, frames, gains.len(), seed);
    let mut out = vec![0.0; frames];
    for (b, g) in bands.iter().zip(gains) {
        let g = ln_knots(g);
        for c in (0..frames).step_by(CONTROL) {
            let gain = interp(&g, early(c, frames), frames).exp();
            for i in c..(c + CONTROL).min(frames) {
                out[i] += gain * b[i];
            }
        }
    }
    out
}

/// Formant-shaped breath noise for `voice(..., breath=)`, RMS about 0.25 per
/// unit of level before the level contour is applied.
pub fn breath(sample_rate: u32, frames: usize, formants: &[Formant], rng: &mut Rng) -> Vec<f64> {
    let sr = sample_rate as f64;
    let count = 12;
    let gains: Vec<Vec<f64>> = (0..count)
        .map(|b| {
            let hz = band_hz(b, count, sr);
            let g: f64 = formants.iter().map(|q| q.gain * formant(hz, q.hz.iter().sum::<f64>() / q.hz.len().max(1) as f64, q.width.max(1.0) * 3.0).0).sum();
            vec![g.max(FLOOR)]
        })
        .collect();
    let mut out = texture(sample_rate, frames, &gains, rng.next_u64());
    let rms = (out.iter().map(|v| v * v).sum::<f64>() / frames.max(1) as f64).sqrt();
    if rms > 1e-12 {
        out.iter_mut().for_each(|v| *v *= 0.25 / rms);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_add_back_up_below_the_rolloff() {
        let x: Vec<f64> = (0..5000).map(|i| (TAU * 440.0 * i as f64 / 44_100.0).sin() + 0.5 * (TAU * 9000.0 * i as f64 / 44_100.0).sin()).collect();
        let bands = split_bands(&x, 44_100.0, 6);
        // Away from the edges, where the transform's zero padding is felt.
        let worst = (500..4500).map(|i| (bands.iter().map(|b| b[i]).sum::<f64>() - x[i]).abs()).fold(0.0, f64::max);
        assert!(worst < 1e-3, "{worst}");
    }

    #[test]
    fn long_texture_is_finite_and_steady() {
        let gains = vec![vec![1.0]; 5];
        let out = texture(44_100, 300_000, &gains, 3);
        let rms = |s: &[f64]| (s.iter().map(|v| v * v).sum::<f64>() / s.len() as f64).sqrt();
        let (a, b) = (rms(&out[10_000..60_000]), rms(&out[200_000..250_000]));
        assert!(out.iter().all(|v| v.is_finite()));
        assert!((a / b - 1.0).abs() < 0.15, "{a} vs {b}");
    }
}
