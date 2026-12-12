//! High-dimensional synthesis model with hand-derived adjoints.
//!
//! * `Modes`: damped partials. The gradient of a mode is the Laplace transform
//!   of the loss gradient at that mode's pole, one complex sum per mode.
//! * `Voice`: a harmonic series through moving formants. Pitch is integrated
//!   into phase, so its adjoint is a running sum from the end of the sound.
//! * `Texture`: fixed noise split into frequency bands with gain trajectories
//!   (the DDSP filtered-noise / time-varying EQ block). Linear in the gains.
//!
//! Parameters are logarithms of physical values, so one step size fits all.

use super::fft::Fft;
use super::loss::{SpectralLoss, Weights};
use super::optim::{Found, adam, lbfgs};
use crate::dsp::{Rng, TAU};
use std::fmt::Write;

/// Samples between updates of harmonic amplitudes and pitch.
const CONTROL: usize = 64;
const MAX_HARMONICS: usize = 64;
/// Parameters of one formant besides its frequency knots: bandwidth, gain.
const FORMANT_EXTRA: usize = 2;

enum Part {
    /// Per mode: ln Hz, ln decay seconds (1/e), ln amplitude.
    Modes { count: usize },
    /// ln f0 knots, ln level knots, per formant (ln Hz knots, ln bandwidth,
    /// ln gain), spectral tilt.
    Voice { pitch: usize, level: usize, formants: usize, glide: usize },
    /// `[band][knot]` ln gain over precomputed band noise.
    Texture { bands: Vec<Vec<f64>>, knots: usize },
}

impl Part {
    fn size(&self) -> usize {
        match self {
            Part::Modes { count } => 3 * count,
            Part::Voice { pitch, level, formants, glide } => pitch + level + formants * (glide + FORMANT_EXTRA) + 1,
            Part::Texture { bands, knots } => bands.len() * knots,
        }
    }
}

/// What to build the model from.
#[derive(Debug, Clone, Copy, Default)]
pub struct Shape {
    pub modes: usize,
    pub formants: usize,
    pub noise_bands: usize,
    pub noise_knots: usize,
}

pub struct Bank {
    sample_rate: u32,
    len: usize,
    parts: Vec<Part>,
}

/// Linear interpolation between knots spread over `0..len`: `(index, fraction)`.
fn knot(i: usize, len: usize, knots: usize) -> (usize, f64) {
    if knots < 2 {
        return (0, 0.0);
    }
    let p = i as f64 / len.max(2) as f64 * (knots - 1) as f64;
    let k = (p as usize).min(knots - 2);
    (k, (p - k as f64).min(1.0))
}

fn interp(v: &[f64], i: usize, len: usize) -> f64 {
    let (k, f) = knot(i, len, v.len());
    if v.len() < 2 { v[0] } else { v[k] * (1.0 - f) + v[k + 1] * f }
}

fn spread(g: &mut [f64], i: usize, len: usize, d: f64) {
    let (k, f) = knot(i, len, g.len());
    g[k] += d * (1.0 - f);
    if g.len() > 1 {
        g[k + 1] += d * f;
    }
}

/// Texture knots crowd towards the attack: knot `k` sits at `(k / last)^2`.
fn early(i: usize, len: usize) -> usize {
    ((i as f64 / len as f64).sqrt() * len as f64) as usize
}

/// Voice parameters sampled at control rate.
struct VoiceFrames {
    harmonics: usize,
    f0: Vec<f64>,
    /// `[frame * harmonics + h]`
    amp: Vec<f64>,
}

impl Bank {
    pub fn params(&self) -> usize {
        self.parts.iter().map(Part::size).sum()
    }

    /// Model plus a starting point measured from the target.
    pub fn analyse(target: &[f64], sample_rate: u32, shape: Shape) -> (Self, Vec<f64>) {
        let (sr, len) = (sample_rate as f64, target.len());
        let mut parts = Vec::new();
        let mut x = Vec::new();
        if shape.modes > 0 {
            for (hz, tau, amp) in find_modes(target, sr, shape.modes) {
                x.extend([hz.ln(), tau.ln(), amp.ln()]);
            }
            parts.push(Part::Modes { count: x.len() / 3 });
        }
        if shape.formants > 0 {
            let (pitch, level, glide) = (12, 12, 4);
            x.extend(track_pitch(target, sr, pitch).iter().map(|f| f.ln()));
            x.extend((0..level).map(|k| {
                let at = k * len / (level - 1);
                (rms(target, at, 1024) * 0.5).max(1e-4).ln()
            }));
            for j in 0..shape.formants {
                let hz = [520.0, 1500.0, 2500.0, 3500.0, 4600.0, 6200.0, 8000.0, 10_000.0][j.min(7)];
                x.extend(vec![f64::ln(hz); glide]);
                x.extend([f64::ln(150.0 + 0.05 * hz), -0.5 * j as f64]);
            }
            x.push(0.5);
            parts.push(Part::Voice { pitch, level, formants: shape.formants, glide });
        }
        if shape.noise_bands > 0 {
            let mut rng = Rng::new(42);
            let noise: Vec<f64> = (0..len).map(|_| rng.next_bipolar()).collect();
            let bands = split_bands(&noise, sr, shape.noise_bands);
            let knots = shape.noise_knots.max(2);
            // Tonal parts claim most of the energy; start the texture below it.
            let share = if parts.is_empty() { 1.0 } else { 0.3 };
            for (want, have) in split_bands(target, sr, shape.noise_bands).iter().zip(&bands) {
                x.extend((0..knots).map(|k| {
                    let u = k as f64 / (knots - 1) as f64;
                    let (at, window) = ((u * u * len as f64) as usize, (len / knots / 4).max(256));
                    (share * rms(want, at, window) / rms(have, at, window).max(1e-9)).clamp(1e-5, 100.0).ln()
                }));
            }
            parts.push(Part::Texture { bands, knots });
        }
        (Bank { sample_rate, len, parts }, x)
    }

    /// Typical step per parameter.
    pub fn scales(&self) -> Vec<f64> {
        let mut s = Vec::new();
        for p in &self.parts {
            match p {
                Part::Modes { count } => (0..*count).for_each(|_| s.extend([0.02, 1.0, 1.0])),
                Part::Voice { pitch, level, formants, glide } => {
                    s.extend(vec![0.05; *pitch]);
                    s.extend(vec![1.0; *level]);
                    for _ in 0..*formants {
                        s.extend(vec![0.5; *glide]);
                        s.extend([1.0, 1.0]);
                    }
                    s.push(1.0);
                }
                Part::Texture { .. } => s.extend(vec![1.0; p.size()]),
            }
        }
        s
    }

    fn sr(&self) -> f64 {
        self.sample_rate as f64
    }

    /// 1 ms onset ramp, as in `modes()`.
    fn ramp(&self) -> f64 {
        (0.001 * self.sr()).round()
    }

    /// Pole of a mode as `(re, im)` of one sample's rotation, if audible.
    fn pole(&self, p: &[f64]) -> Option<(f64, f64)> {
        let w = TAU * p[0].exp() / self.sr();
        let r = (-1.0 / (p[1].exp().clamp(5e-4, 10.0) * self.sr())).exp();
        (w < 0.96 * std::f64::consts::PI).then(|| (r * w.cos(), r * w.sin()))
    }

    /// Where a mode has fallen 100 dB.
    fn mode_len(&self, p: &[f64]) -> usize {
        ((11.5 * p[1].exp().clamp(5e-4, 10.0) * self.sr()) as usize + 1).min(self.len)
    }

    pub fn render(&self, x: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; self.len];
        let mut at = 0;
        for part in &self.parts {
            let p = &x[at..at + part.size()];
            at += part.size();
            match part {
                Part::Modes { .. } => {
                    let ramp = self.ramp();
                    for m in p.chunks_exact(3) {
                        let Some((c, s)) = self.pole(m) else { continue };
                        let (mut re, mut im) = (m[2].exp(), 0.0);
                        for (i, o) in out[..self.mode_len(m)].iter_mut().enumerate() {
                            *o += im * (i as f64 / ramp).min(1.0);
                            (re, im) = (re * c - im * s, re * s + im * c);
                        }
                    }
                }
                Part::Voice { pitch, level, formants, glide } => {
                    let v = self.voice(p, *pitch, *level, *formants, *glide);
                    self.sing(&v, |i, _, y, _| out[i] += y);
                }
                Part::Texture { bands, knots } => {
                    for (b, g) in bands.iter().zip(p.chunks_exact(*knots)) {
                        self.gains(g, |i, gain| out[i] += gain * b[i]);
                    }
                }
            }
        }
        out
    }

    /// `dL/dx` given `g = dL/d audio`.
    pub fn backward(&self, x: &[f64], g: &[f64]) -> Vec<f64> {
        let mut grad = vec![0.0; x.len()];
        let mut at = 0;
        for part in &self.parts {
            let range = at..at + part.size();
            at += part.size();
            let (p, d) = (&x[range.clone()], &mut grad[range]);
            match part {
                Part::Modes { .. } => p.chunks_exact(3).zip(d.chunks_exact_mut(3)).for_each(|(m, d)| self.mode_grad(m, g, d)),
                Part::Voice { pitch, level, formants, glide } => self.voice_grad(p, g, d, *pitch, *level, *formants, *glide),
                Part::Texture { bands, knots } => {
                    for ((b, p), d) in bands.iter().zip(p.chunks_exact(*knots)).zip(d.chunks_exact_mut(*knots)) {
                        // Gains are constant per control block; pull each block once.
                        for (c, (b, g)) in b.chunks(CONTROL).zip(g.chunks(CONTROL)).enumerate() {
                            let dot: f64 = b.iter().zip(g).map(|(b, g)| b * g).sum();
                            let at = early(c * CONTROL, self.len);
                            spread(d, at, self.len, dot * interp(p, at, self.len).exp());
                        }
                    }
                }
            }
        }
        grad
    }

    pub fn value_and_grad(&self, x: &[f64], loss: &SpectralLoss, w: &Weights) -> (f64, Vec<f64>) {
        let (v, g) = loss.value_and_grad(&self.render(x), w);
        (v, self.backward(x, &g))
    }

    fn gains(&self, p: &[f64], mut f: impl FnMut(usize, f64)) {
        for c in (0..self.len).step_by(CONTROL) {
            let gain = interp(p, early(c, self.len), self.len).exp();
            (c..(c + CONTROL).min(self.len)).for_each(|i| f(i, gain));
        }
    }

    /// With `z` the pole and `y = A Im z^i`: `dy/dw = A i Re z^i` and
    /// `dy/d ln r = A i Im z^i`, so two complex sums give all three slopes.
    fn mode_grad(&self, m: &[f64], g: &[f64], d: &mut [f64]) {
        let Some((c, s)) = self.pole(m) else { return };
        let ramp = self.ramp();
        let (mut re, mut im) = (m[2].exp(), 0.0);
        let (mut level, mut turn, mut fade) = (0.0, 0.0, 0.0);
        for (i, g) in g[..self.mode_len(m)].iter().enumerate() {
            let i = i as f64;
            let g = g * (i / ramp).min(1.0);
            level += g * im;
            turn += g * i * re;
            fade += g * i * im;
            (re, im) = (re * c - im * s, re * s + im * c);
        }
        d[0] = turn * TAU * m[0].exp() / self.sr();
        let tau = m[1].exp();
        d[1] = if (5e-4..10.0).contains(&tau) { fade / (tau * self.sr()) } else { 0.0 };
        d[2] = level;
    }

    /// `1 / (1 + ((f - F) / B)^2)` summed over formants, with slopes.
    fn formant(f: f64, hz: f64, width: f64) -> (f64, f64) {
        let u = (f - hz) / width;
        let r = 1.0 / (1.0 + u * u);
        (r, -2.0 * u * r * r / width)
    }

    fn voice(&self, p: &[f64], pitch: usize, level: usize, formants: usize, glide: usize) -> VoiceFrames {
        let (kp, rest) = p.split_at(pitch);
        let (kl, rest) = rest.split_at(level);
        let tilt = rest[formants * (glide + FORMANT_EXTRA)];
        let frames = self.len / CONTROL + 2;
        let f0: Vec<f64> = (0..frames).map(|c| interp(kp, c * CONTROL, self.len).exp().clamp(20.0, 4000.0)).collect();
        let low = f0.iter().copied().fold(f64::INFINITY, f64::min);
        let harmonics = ((0.45 * self.sr() / low) as usize).clamp(1, MAX_HARMONICS);
        let mut amp = vec![0.0; frames * harmonics];
        for (c, row) in amp.chunks_exact_mut(harmonics).enumerate() {
            let loud = interp(kl, c * CONTROL, self.len).exp();
            for q in rest[..formants * (glide + FORMANT_EXTRA)].chunks_exact(glide + FORMANT_EXTRA) {
                let hz = interp(&q[..glide], c * CONTROL, self.len).exp();
                let (width, gain) = (q[glide].exp(), q[glide + 1].exp());
                for (h, a) in row.iter_mut().enumerate() {
                    let f = (h + 1) as f64 * f0[c];
                    if f < 0.45 * self.sr() {
                        *a += loud * gain * Self::formant(f, hz, width).0;
                    }
                }
            }
            for (h, a) in row.iter_mut().enumerate() {
                *a *= ((h + 1) as f64).powf(-tilt);
            }
        }
        VoiceFrames { harmonics, f0, amp }
    }

    /// Runs the harmonic oscillator. Calls `f(sample, (frame, fraction), y,
    /// phasors)` with the phasor of every harmonic as `(cos, sin)` pairs.
    fn sing(&self, v: &VoiceFrames, mut f: impl FnMut(usize, (usize, f64), f64, &[(f64, f64)])) {
        let h = v.harmonics;
        let mut phase = 0.0f64;
        let mut z = vec![(0.0, 0.0); h];
        for i in 0..self.len {
            let (c, t) = (i / CONTROL, (i % CONTROL) as f64 / CONTROL as f64);
            let (s1, c1) = phase.sin_cos();
            let (mut re, mut im) = (c1, s1);
            let (a, b) = (&v.amp[c * h..(c + 1) * h], &v.amp[(c + 1) * h..(c + 2) * h]);
            let mut y = 0.0;
            for ((z, a), b) in z.iter_mut().zip(a).zip(b) {
                *z = (re, im);
                y += (a + (b - a) * t) * im;
                (re, im) = (re * c1 - im * s1, re * s1 + im * c1);
            }
            f(i, (c, t), y, &z);
            phase = (phase + TAU * (v.f0[c] + (v.f0[c + 1] - v.f0[c]) * t) / self.sr()) % TAU;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn voice_grad(&self, p: &[f64], g: &[f64], d: &mut [f64], pitch: usize, level: usize, formants: usize, glide: usize) {
        let v = self.voice(p, pitch, level, formants, glide);
        let h = v.harmonics;
        // Audio -> harmonic amplitudes at control rate, and -> phase.
        let mut d_amp = vec![0.0; v.amp.len()];
        let mut d_phase = vec![0.0; self.len];
        self.sing(&v, |i, (c, t), _, z| {
            let (a, b) = (&v.amp[c * h..(c + 1) * h], &v.amp[(c + 1) * h..(c + 2) * h]);
            let (da, db) = d_amp[c * h..(c + 2) * h].split_at_mut(h);
            let (near, far) = (g[i] * (1.0 - t), g[i] * t);
            let mut turn = 0.0;
            for (k, (re, im)) in z.iter().enumerate() {
                da[k] += near * im;
                db[k] += far * im;
                turn += (a[k] + (b[k] - a[k]) * t) * (k + 1) as f64 * re;
            }
            d_phase[i] = g[i] * turn;
        });
        // Phase is the running sum of frequency, so its adjoint runs backwards.
        let mut d_f0 = vec![0.0; v.f0.len()];
        let mut later = 0.0;
        for i in (0..self.len).rev() {
            let (c, t) = (i / CONTROL, (i % CONTROL) as f64 / CONTROL as f64);
            let pull = later * TAU / self.sr();
            d_f0[c] += pull * (1.0 - t);
            d_f0[c + 1] += pull * t;
            later += d_phase[i];
        }
        // Control rate -> knots.
        let (d_pitch, rest) = d.split_at_mut(pitch);
        let (d_level, d_rest) = rest.split_at_mut(level);
        let q = &p[pitch + level..];
        let step = glide + FORMANT_EXTRA;
        let tilt = q[formants * step];
        for (c, &f0) in v.f0.iter().enumerate() {
            let i = c * CONTROL;
            let loud = interp(&p[pitch..pitch + level], i, self.len).exp();
            for k in 0..h {
                let n = (k + 1) as f64;
                let da = d_amp[c * h + k];
                let f = n * f0;
                if da == 0.0 || f >= 0.45 * self.sr() {
                    continue;
                }
                let a = v.amp[c * h + k];
                spread(d_level, i, self.len, da * a);
                d_rest[formants * step] -= da * a * n.ln();
                let scale = da * loud * n.powf(-tilt);
                for j in 0..formants {
                    let q = &q[j * step..(j + 1) * step];
                    let d = &mut d_rest[j * step..(j + 1) * step];
                    let hz = interp(&q[..glide], i, self.len).exp();
                    let (width, gain) = (q[glide].exp(), q[glide + 1].exp());
                    let (r, slope) = Self::formant(f, hz, width);
                    d_f0[c] += scale * gain * slope * n;
                    spread(&mut d[..glide], i, self.len, -scale * gain * slope * hz);
                    // d r / d ln B = -(f - F) dr/df.
                    d[glide] -= scale * gain * slope * (f - hz);
                    d[glide + 1] += scale * gain * r;
                }
            }
            if (20.0..4000.0).contains(&f0) {
                spread(d_pitch, i, self.len, d_f0[c] * f0);
            }
        }
    }

    /// Full fit: transport-assisted Adam, the judge blended with the classic
    /// multi-resolution loss, then L-BFGS. `steps` is the total budget.
    pub fn fit(&self, x0: &[f64], loss: &SpectralLoss, steps: usize) -> Found {
        let scale = self.scales();
        let free = (f64::NEG_INFINITY, f64::INFINITY);
        let judge = Weights { smooth: 0.05, ..Weights::judge() };
        let stage = |x: &[f64], w: Weights, lr: f64, n: usize| adam(|x| self.value_and_grad(x, loss, &w), x, &scale, free, lr, n);
        let blend = Weights { convergence: 0.1, log_mag: 0.05, ..judge };
        let a = stage(x0, Weights { convergence: 0.1, ..Weights::coarse() }, 0.12, steps * 3 / 10);
        let b = stage(&a.x, blend, 0.08, steps * 5 / 10);
        let c = lbfgs(|x| self.value_and_grad(x, loss, &judge), &b.x, &scale, free, steps * 2 / 10);
        Found { steps: a.steps + b.steps + c.steps, ..c }
    }

    /// The modal part as one editable `modes(...)` call, loudest mode first.
    pub fn emit_modes(&self, x: &[f64]) -> Option<String> {
        let Some(Part::Modes { count }) = self.parts.first() else { return None };
        let mut m: Vec<&[f64]> = x[..3 * count].chunks_exact(3).filter(|m| self.pole(m).is_some()).collect();
        m.sort_by(|a, b| b[2].total_cmp(&a[2]));
        m.truncate(32);
        let first = m.first()?;
        let list = |f: &dyn Fn(&[f64]) -> f64| -> String {
            m.iter().map(|m| format!("{:.4}", f(m)).trim_end_matches('0').trim_end_matches('.').to_string()).collect::<Vec<_>>().join(",")
        };
        let mut s = String::new();
        // `modes()` quotes decay as the time to fall 40 dB (4.6 time constants).
        let _ = write!(
            s,
            "modes({:.2}Hz, ratios=\"{}\", decays=\"{}\", amps=\"{}\", spread=0)",
            first[0].exp(),
            list(&|m| (m[0] - first[0]).exp()),
            list(&|m| 4.6 * m[1].exp()),
            list(&|m| (m[2] - first[2]).exp()),
        );
        Some(s)
    }
}

fn rms(x: &[f64], center: usize, width: usize) -> f64 {
    let lo = center.saturating_sub(width / 2).min(x.len().saturating_sub(1));
    let s = &x[lo..(center + width / 2).clamp(lo + 1, x.len())];
    (s.iter().map(|v| v * v).sum::<f64>() / s.len() as f64).sqrt()
}

/// Partition of unity over log-frequency: the bands add up to the input.
fn split_bands(x: &[f64], sr: f64, count: usize) -> Vec<Vec<f64>> {
    let n = (x.len() * 2).next_power_of_two();
    let fft = Fft::new(n);
    let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
    re[..x.len()].copy_from_slice(x);
    fft.forward(&mut re, &mut im);
    let (lo, hi) = (120.0f64.ln(), 14_000.0f64.min(sr * 0.42).ln());
    let weight = |hz: f64, b: usize| {
        let p = ((hz.max(1.0).ln() - lo) / (hi - lo) * (count - 1).max(1) as f64).clamp(0.0, (count - 1) as f64);
        (1.0 - (p - b as f64).abs()).max(0.0)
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

/// Strongest `count` damped partials: peaks of a long spectrum, with decay and
/// level from a straight-line fit to each peak's log magnitude over time.
fn find_modes(x: &[f64], sr: f64, count: usize) -> Vec<(f64, f64, f64)> {
    let n = ((0.37 * sr) as usize).min(2 * x.len()).next_power_of_two().clamp(2048, 32_768);
    let fft = Fft::new(n);
    let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
    // Half a Hann window: full weight on the strike, where every mode sounds.
    for (i, (r, v)) in re.iter_mut().zip(x).enumerate() {
        *r = v * (0.5 + 0.5 * (std::f64::consts::PI * i as f64 / n as f64).cos());
    }
    fft.forward(&mut re, &mut im);
    let mag: Vec<f64> = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
    let bin = sr / n as f64;
    let mut peaks: Vec<(f64, f64)> = (3..n / 2 - 2)
        .filter(|&k| mag[k] > mag[k - 1] && mag[k] >= mag[k + 1] && k as f64 * bin > 30.0 && (k as f64) * bin < 0.45 * sr)
        .map(|k| {
            let (a, b, c) = (mag[k - 1].ln(), mag[k].ln(), mag[k + 1].ln());
            let shift = 0.5 * (a - c) / (a - 2.0 * b + c);
            ((k as f64 + if shift.is_finite() { shift.clamp(-0.5, 0.5) } else { 0.0 }) * bin, mag[k])
        })
        .collect();
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for p in peaks {
        if kept.iter().all(|k| (k.0 - p.0).abs() > 2.5 * bin) {
            kept.push(p);
            if kept.len() == count {
                break;
            }
        }
    }
    let hop = 256;
    let width = 1024;
    kept.iter()
        .map(|&(hz, _)| {
            let w = TAU * hz / sr;
            let level = |at: usize| -> f64 {
                let (mut c, mut s, mut sum) = (0.0, 0.0, 0.0);
                for (i, v) in x.iter().enumerate().skip(at).take(width) {
                    let h = 0.5 - 0.5 * (TAU * (i - at) as f64 / width as f64).cos();
                    let (sin, cos) = (w * i as f64).sin_cos();
                    c += h * v * cos;
                    s += h * v * sin;
                    sum += h;
                }
                2.0 * c.hypot(s) / sum.max(1.0)
            };
            let track: Vec<f64> = (0..40).map(|f| f * hop).take_while(|at| at + width / 2 < x.len()).map(level).collect();
            let top = track.iter().copied().fold(1e-9, f64::max);
            let used = track.iter().position(|v| *v < 0.03 * top).unwrap_or(track.len()).max(2).min(track.len().max(1));
            let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);
            for (i, v) in track[..used].iter().enumerate() {
                let (t, y) = ((i * hop + width / 2) as f64 / sr, v.max(1e-9).ln());
                sx += t;
                sy += y;
                sxx += t * t;
                sxy += t * y;
            }
            let m = used as f64;
            let slope = (m * sxy - sx * sy) / (m * sxx - sx * sx);
            let tau = if slope.is_finite() && slope < -0.5 { (-1.0 / slope).clamp(0.003, 2.0) } else { 0.5 };
            let at_zero = ((sy / m) + (sx / m) / tau).exp();
            (hz, tau, at_zero.min(4.0 * top).max(1e-6))
        })
        .collect()
}

/// Fundamental at evenly spaced knots, by normalised autocorrelation with a
/// preference for continuity and for the shortest good period.
fn track_pitch(x: &[f64], sr: f64, knots: usize) -> Vec<f64> {
    let (lo, hi) = ((sr / 600.0) as usize, (sr / 65.0) as usize);
    let width = 2 * hi;
    let curve = |at: usize| -> Vec<f64> {
        let start = at.saturating_sub(width).min(x.len().saturating_sub(width + hi + 1));
        (lo - 1..=hi + 1)
            .map(|lag| {
                let (mut ab, mut aa, mut bb) = (0.0, 1e-9, 1e-9);
                for i in start..(start + width).min(x.len().saturating_sub(lag)) {
                    ab += x[i] * x[i + lag];
                    aa += x[i] * x[i];
                    bb += x[i + lag] * x[i + lag];
                }
                ab / (aa * bb).sqrt()
            })
            .collect()
    };
    let curves: Vec<Vec<f64>> = (0..knots).map(|k| curve(k * x.len() / (knots - 1).max(1))).collect();
    let pick = |r: &[f64], near: Option<f64>| -> (f64, f64) {
        let mut best = (200.0, f64::MIN);
        for i in 1..r.len() - 1 {
            if r[i] <= r[i - 1] || r[i] < r[i + 1] {
                continue;
            }
            let d = r[i - 1] - 2.0 * r[i] + r[i + 1];
            let shift = if d.abs() > 1e-12 { (0.5 * (r[i - 1] - r[i + 1]) / d).clamp(-0.5, 0.5) } else { 0.0 };
            let hz = sr / ((lo - 1 + i) as f64 + shift);
            let jump = near.map_or(0.0, |n| (hz / n).log2().abs());
            let score = r[i] - 0.6 * jump - 0.03 * (i as f64 / lo as f64).ln_1p();
            if score > best.1 {
                best = (hz, score);
            }
        }
        best
    };
    // Start from the most periodic knot and walk outwards.
    let first: Vec<(f64, f64)> = curves.iter().map(|c| pick(c, None)).collect();
    let sure = (0..knots).max_by(|&a, &b| first[a].1.total_cmp(&first[b].1)).unwrap_or(0);
    let mut f0 = vec![first[sure].0; knots];
    for k in sure + 1..knots {
        f0[k] = pick(&curves[k], Some(f0[k - 1])).0;
    }
    for k in (0..sure).rev() {
        f0[k] = pick(&curves[k], Some(f0[k + 1])).0;
    }
    f0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{self, RenderOptions};
    use crate::dsp::generators::modes_bank;

    const SR: u32 = 44_100;

    /// Every parameter of every block against finite differences, with a
    /// quadratic loss so nothing but the synthesis adjoint is on trial.
    #[test]
    fn adjoints_match_finite_differences() {
        let mut rng = Rng::new(5);
        let noise: Vec<f64> = (0..6000).map(|_| rng.next_bipolar()).collect();
        let shape = Shape { modes: 3, formants: 3, noise_bands: 4, noise_knots: 3 };
        let (bank, x) = Bank::analyse(&noise, SR, shape);
        assert_eq!(x.len(), bank.params());
        let value = |x: &[f64]| bank.render(x).iter().zip(&noise).map(|(a, b)| 0.5 * (a - b).powi(2)).sum::<f64>();
        let g: Vec<f64> = bank.render(&x).iter().zip(&noise).map(|(a, b)| a - b).collect();
        let grad = bank.backward(&x, &g);
        for i in 0..x.len() {
            let h = 1e-6;
            let at = |s: f64| {
                let mut y = x.clone();
                y[i] += s;
                value(&y)
            };
            let want = (at(h) - at(-h)) / (2.0 * h);
            assert!((grad[i] - want).abs() < 1e-3 * want.abs().max(1.0), "param {i}: {} vs {want}", grad[i]);
        }
    }

    #[test]
    fn recovers_a_twelve_mode_strike_and_prints_it() {
        let mut rng = Rng::new(11);
        let specs: Vec<(f64, f64, f64)> = (0..12)
            .map(|i| (1.0 + 0.9 * i as f64 + 0.3 * rng.next_bipolar(), 0.5 + 0.3 * rng.next_bipolar(), 0.6 + 0.4 * rng.next_bipolar()))
            .collect();
        let audio = modes_bank(SR, 13_000, 310.0, &specs, 0.001, 1.0, 0.0);
        let target: Vec<f64> = audio.mono_mix().iter().map(|v| *v as f64).collect();
        let loss = SpectralLoss::new(&target, SR);
        let (bank, x0) = Bank::analyse(&target, SR, Shape { modes: 12, ..Shape::default() });
        let found = bank.fit(&x0, &loss, 80);
        assert!(found.value < 0.05, "loss {} from {}", found.value, loss.value(&bank.render(&x0), &Weights::judge()));
        let code = format!("duration 295ms\n{}", bank.emit_modes(&found.x).unwrap());
        let opts = RenderOptions { sample_rate_override: Some(SR), seed_override: None, vars: vec![] };
        let heard: Vec<f64> = dsl::render_source(&code, &opts).unwrap().mono_mix().iter().map(|v| *v as f64).collect();
        let d = loss.value(&heard, &Weights::judge());
        assert!(d < 0.08, "printed script drifts: {d}");
    }
}
