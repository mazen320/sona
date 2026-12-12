//! High-dimensional synthesis model with hand-derived adjoints.
//!
//! * `Modes`: damped partials, each starting at its own onset. The gradient of
//!   a mode is the Laplace transform of the loss gradient at that mode's pole,
//!   one complex sum per mode.
//! * `Glides`: damped partials whose pitch approaches `ratio` along
//!   `ratio^(1 - e^(-t/T))` (a falling sub, a rising zap). Phase is a running
//!   sum, so the slopes of ratio and `T` are running sums too.
//! * `Voice`: a harmonic series through moving formants. Pitch is integrated
//!   into phase, so its adjoint is a running sum from the end of the sound.
//! * `Texture`: fixed noise split into frequency bands with gain trajectories
//!   (the DDSP filtered-noise / time-varying EQ block). Linear in the gains.
//!
//! Parameters are logarithms of physical values, so one step size fits all.
//! The forward maths of `Voice` and `Texture` lives in `dsp::shaped`, and every
//! block prints as one editable DSL call (`modes`, `voice`, `texture`), so
//! [`Bank::emit`] writes a script that renders what was fitted.

use super::fft::Fft;
use super::loss::{SpectralLoss, Weights};
use super::optim::{Found, adam, lbfgs};
use crate::dsp::shaped::{CONTROL, cutoff, early, formant, interp, knot, sing, split_bands, voice_frames};
use crate::dsp::TAU;
use std::fmt::Write;

/// Parameters of one formant besides its frequency knots: bandwidth, gain.
const FORMANT_EXTRA: usize = 2;
/// Per gliding mode: ln Hz, ln decay, ln amplitude, ln end ratio, ln glide time.
const GLIDE: usize = 5;
/// Decay range (1/e seconds) that `modes()` can print: 4 ms to 15 s to -40 dB.
const MIN_TAU: f64 = 0.004 / 4.6;
const MAX_TAU: f64 = 15.0 / 4.6;
/// `modes(glide=)` accepts 1/20 to 20.
const MAX_LN_RATIO: f64 = 2.995_732_273_553_991;
const GLIDE_TIME: (f64, f64) = (1e-3, 10.0);
/// Noise seed of the texture block; printed as `texture(seed=42)`.
pub const TEXTURE_SEED: u64 = 42;

enum Part {
    /// Per mode: ln Hz, ln decay seconds (1/e), ln amplitude. Onsets in samples
    /// come from analysis and stay fixed.
    Modes { onsets: Vec<usize> },
    Glides { onsets: Vec<usize> },
    /// ln f0 knots, ln level knots, per formant (ln Hz knots, ln bandwidth,
    /// ln gain), spectral tilt.
    Voice { pitch: usize, level: usize, formants: usize, glide: usize },
    /// `[band][knot]` ln gain over precomputed band noise.
    Texture { bands: Vec<Vec<f64>>, knots: usize },
}

impl Part {
    fn size(&self) -> usize {
        match self {
            Part::Modes { onsets } => 3 * onsets.len(),
            Part::Glides { onsets } => GLIDE * onsets.len(),
            Part::Voice { pitch, level, formants, glide } => pitch + level + formants * (glide + FORMANT_EXTRA) + 1,
            Part::Texture { bands, knots } => bands.len() * knots,
        }
    }
}

/// What to build the model from.
#[derive(Debug, Clone, Copy, Default)]
pub struct Shape {
    pub modes: usize,
    /// Gliding modes, searched in the sub, mid and high bands in that order.
    pub glides: usize,
    pub formants: usize,
    pub noise_bands: usize,
    pub noise_knots: usize,
}

pub struct Bank {
    sample_rate: u32,
    len: usize,
    parts: Vec<Part>,
    gated: bool,
    sweep: bool,
}

fn spread(g: &mut [f64], i: usize, len: usize, d: f64) {
    let (k, f) = knot(i, len, g.len());
    g[k] += d * (1.0 - f);
    if g.len() > 1 {
        g[k + 1] += d * f;
    }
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
        self.parts.iter().map(Part::size).sum::<usize>() + if self.gated { 2 } else { 0 }
    }

    /// Model plus a starting point measured from the target.
    pub fn analyse(target: &[f64], sample_rate: u32, shape: Shape) -> (Self, Vec<f64>) {
        let (sr, len) = (sample_rate as f64, target.len());
        let mut parts = Vec::new();
        let mut x = Vec::new();
        // Glides first, so fixed modes are not spent on the range a glide sweeps.
        let glides = if shape.glides > 0 { find_glides(target, sr, shape.glides) } else { Vec::new() };
        let swept: Vec<(f64, f64)> = glides
            .iter()
            .filter(|g| g[3].abs() > 0.05)
            .map(|g| {
                let (a, b) = (g[0].exp(), (g[0] + g[3]).exp());
                (a.min(b) / 1.1, a.max(b) * 1.1)
            })
            .collect();
        if shape.modes > 0 {
            let found = find_modes(target, sr, shape.modes, &swept);
            for &(hz, tau, amp, _) in &found {
                x.extend([hz.ln(), tau.ln(), amp.ln()]);
            }
            parts.push(Part::Modes { onsets: found.iter().map(|m| m.3).collect() });
        }
        if !glides.is_empty() {
            for g in &glides {
                x.extend(&g[..GLIDE]);
            }
            parts.push(Part::Glides { onsets: glides.iter().map(|g| g[GLIDE] as usize).collect() });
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
            let bands = crate::dsp::shaped::band_noise(sample_rate, len, shape.noise_bands, TEXTURE_SEED);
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
        (Bank { sample_rate, len, parts, gated: false, sweep: false }, x)
    }

    /// Append a shared, trainable note-off. Applying this to the sum is
    /// equivalent to applying it to each printed layer, including the noise.
    pub fn set_gate(&mut self, x: &mut Vec<f64>, gate: f64, release: f64) {
        if self.gated {
            x.truncate(x.len() - 2);
        }
        self.gated = true;
        x.extend([gate.max(0.0001).ln(), release.max(0.001).ln()]);
    }

    /// Seed an exponential chirp and its overtones from the fitted log-Hz
    /// ridge. Each can subsequently bend and decay independently.
    pub(crate) fn sweep(target: &[f64], sr: u32, hz: f64, slope: f64, seconds: f64, echo: Option<f64>) -> (Self, Vec<f64>) {
        let shape = Shape { noise_bands: 8, noise_knots: 9, ..Shape::default() };
        let (mut bank, mut x) = Self::analyse(target, sr, shape);
        let time = seconds.min(2.9 / slope.abs()).max(0.002);
        let ratio = (slope * time).clamp(-2.9, 2.9);
        let mut onsets = Vec::new();
        let amp = rms(target, 0, (0.04 * sr as f64) as usize).max(1e-5);
        for h in [1.0, 2.0, 3.0, 5.0, 7.0] {
            if hz * h * ratio.exp().max(1.0) < 0.46 * sr as f64 {
                onsets.push(0);
                x.extend([(hz * h).ln(), (seconds / 4.0).ln(), (amp / h).ln(), ratio, time.ln()]);
            }
        }
        if let Some(delay) = echo {
            for h in [1.0, 3.0] {
                let onset = (delay * sr as f64).round() as usize;
                if onset < target.len() && hz * h * ratio.exp().max(1.0) < 0.46 * sr as f64 {
                    onsets.push(onset);
                    x.extend([(hz * h).ln(), (seconds / 4.0).ln(), (0.25 * amp / h).ln(), ratio, time.ln()]);
                }
            }
        }
        bank.parts.push(Part::Glides { onsets });
        bank.sweep = true;
        (bank, x)
    }

    /// Fit the spectrum of each strike in isolation. Otherwise a quiet
    /// second note (or a note beyond the first FFT window) loses its modes.
    pub(crate) fn strikes(target: &[f64], sr: u32, starts: &[usize], count: usize) -> (Self, Vec<f64>) {
        let shape = Shape { noise_bands: 8, noise_knots: 12, ..Shape::default() };
        let (mut bank, mut x) = Self::analyse(target, sr, shape);
        let mut onsets = vec![];
        for (i, &start) in starts.iter().enumerate() {
            let stop = starts.get(i + 1).copied().unwrap_or(target.len());
            if stop <= start + 512 || stop > target.len() {
                continue;
            }
            for (hz, tau, amp, _) in find_modes(&target[start..stop], sr as f64, count, &[]) {
                onsets.push(start);
                x.extend([hz.ln(), tau.ln(), amp.ln()]);
            }
        }
        bank.parts.push(Part::Modes { onsets });
        (bank, x)
    }

    /// A different prior for mallet hits. Seed ratios and relative damping
    /// from the material, then free every mode for the gradient fit.
    pub(crate) fn resonances(target: &[f64], sr: u32, hits: &[(usize, f64, f64, f64, &str)]) -> (Self, Vec<f64>) {
        let shape = Shape { noise_bands: 8, noise_knots: 12, ..Shape::default() };
        let (mut bank, mut x) = Self::analyse(target, sr, shape);
        let mut onsets = vec![];
        for &(start, hz, decay, gain, material) in hits {
            let at = start + (0.0015 * sr as f64).round() as usize;
            for &(ratio, amp, damping) in crate::dsp::generators::modal_table(material) {
                if at < target.len() && hz * ratio < 0.46 * sr as f64 {
                    onsets.push(at);
                    x.extend([(hz * ratio).ln(), (decay * damping / 4.6).max(MIN_TAU).ln(), (amp * gain).max(1e-6).ln()]);
                }
            }
        }
        bank.parts.push(Part::Modes { onsets });
        (bank, x)
    }

    /// Typical step per parameter.
    pub fn scales(&self) -> Vec<f64> {
        let mut s = Vec::new();
        for p in &self.parts {
            match p {
                Part::Modes { onsets } => onsets.iter().for_each(|_| s.extend([0.02, 1.0, 1.0])),
                Part::Glides { onsets } => onsets.iter().for_each(|_| s.extend([0.02, 1.0, 1.0, 0.3, 1.0])),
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
        if self.gated {
            s.extend([0.06, 0.6]);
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

    fn tau(p: &[f64]) -> f64 {
        p[1].exp().clamp(MIN_TAU, MAX_TAU)
    }

    /// Pole of a mode as `(re, im)` of one sample's rotation, if audible.
    fn pole(&self, p: &[f64]) -> Option<(f64, f64)> {
        let w = TAU * p[0].exp() / self.sr();
        let r = (-1.0 / (Self::tau(p) * self.sr())).exp();
        (w < 0.96 * std::f64::consts::PI).then(|| (r * w.cos(), r * w.sin()))
    }

    /// The highest pitch a gliding mode reaches stays below `modes()`'s Nyquist guard.
    fn glide_audible(&self, p: &[f64]) -> bool {
        TAU * p[0].exp() * p[3].clamp(-MAX_LN_RATIO, MAX_LN_RATIO).exp().max(1.0) / self.sr() < 0.96 * std::f64::consts::PI
    }

    /// Samples from `onset` until a mode has fallen 100 dB (or the sound ends).
    fn mode_len(&self, p: &[f64], onset: usize) -> usize {
        ((11.5 * Self::tau(p) * self.sr()) as usize + 1).min(self.len.saturating_sub(onset))
    }

    /// Walks a gliding mode: `f(sample after onset, envelope, phase,
    /// dphase / d ln ratio, dphase / d ln time)`, before the onset ramp.
    fn glide_walk(&self, m: &[f64], onset: usize, mut f: impl FnMut(usize, f64, f64, f64, f64)) {
        let sr = self.sr();
        let w0 = TAU * m[0].exp() / sr;
        let fade = (-1.0 / (Self::tau(m) * sr)).exp();
        let ln_r = m[3].clamp(-MAX_LN_RATIO, MAX_LN_RATIO);
        let time = m[4].exp().clamp(GLIDE_TIME.0, GLIDE_TIME.1);
        let fall = (-1.0 / (time * sr)).exp();
        let (mut env, mut phase, mut settle, mut by_ratio, mut by_time) = (m[2].exp(), 0.0, 1.0, 0.0, 0.0);
        for j in 0..self.mode_len(m, onset) {
            f(j, env, phase, by_ratio, by_time);
            let u = j as f64 / (time * sr);
            let bend = if self.sweep { u.min(1.0) } else { 1.0 - settle };
            let r = (ln_r * bend).exp();
            by_ratio += w0 * r * bend;
            if self.sweep {
                if u < 1.0 {
                    by_time -= w0 * r * ln_r * u;
                }
            } else {
                by_time -= w0 * r * ln_r * settle * j as f64 / (time * sr);
            }
            phase += w0 * r;
            settle *= fall;
            env *= fade;
        }
    }

    pub fn render(&self, x: &[f64]) -> Vec<f64> {
        let mut out = self.dry(x);
        self.apply_gate(x, &mut out, None);
        out
    }

    fn dry(&self, x: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; self.len];
        let mut at = 0;
        for part in &self.parts {
            let p = &x[at..at + part.size()];
            at += part.size();
            self.render_part(part, p, &mut out);
        }
        out
    }

    /// In the reverse pass `signal` is the incoming sample gradient. Accumulate
    /// dL/d(log times) before multiplying by the envelope for the inner graph.
    fn apply_gate(&self, x: &[f64], signal: &mut [f64], dry: Option<&[f64]>) -> [f64; 2] {
        let mut grad = [0.0; 2];
        if self.gated {
            let (gate, release) = (x[x.len() - 2].exp(), x[x.len() - 1].exp());
            for (i, s) in signal.iter_mut().enumerate().skip((gate * self.sr()) as usize) {
                let (a, dg, dr) = cutoff(i as f64 / self.sr(), gate, release);
                if let Some(y) = dry {
                    grad[0] += *s * y[i] * dg;
                    grad[1] += *s * y[i] * dr;
                }
                *s *= a;
            }
        }
        grad
    }

    fn render_part(&self, part: &Part, p: &[f64], out: &mut [f64]) {
        let ramp = self.ramp();
        match part {
            Part::Modes { onsets } => {
                for (m, &n0) in p.chunks_exact(3).zip(onsets) {
                    let Some((c, s)) = self.pole(m) else { continue };
                    let (mut re, mut im) = (m[2].exp(), 0.0);
                    for (j, o) in out[n0..n0 + self.mode_len(m, n0)].iter_mut().enumerate() {
                        *o += im * (j as f64 / ramp).min(1.0);
                        (re, im) = (re * c - im * s, re * s + im * c);
                    }
                }
            }
            Part::Glides { onsets } => {
                for (m, &n0) in p.chunks_exact(GLIDE).zip(onsets) {
                    if self.glide_audible(m) {
                        self.glide_walk(m, n0, |j, env, phase, _, _| out[n0 + j] += env * phase.sin() * (j as f64 / ramp).min(1.0));
                    }
                }
            }
            Part::Voice { pitch, level, formants, glide } => {
                let v = self.voice(p, *pitch, *level, *formants, *glide);
                sing(self.sr(), self.len, v.harmonics, &v.f0, &v.amp, |i, _, y, _| out[i] += y);
            }
            Part::Texture { bands, knots } => {
                for (b, g) in bands.iter().zip(p.chunks_exact(*knots)) {
                    self.gains(g, |i, gain| out[i] += gain * b[i]);
                }
            }
        }
    }

    /// `dL/dx` given `g = dL/d audio`.
    pub fn backward(&self, x: &[f64], g: &[f64]) -> Vec<f64> {
        let dry = self.gated.then(|| self.dry(x));
        self.pullback(x, g.to_vec(), dry.as_deref())
    }

    fn pullback(&self, x: &[f64], mut samples: Vec<f64>, dry: Option<&[f64]>) -> Vec<f64> {
        let mut grad = vec![0.0; x.len()];
        if self.gated {
            grad[x.len() - 2..].copy_from_slice(&self.apply_gate(x, &mut samples, dry));
        }
        let g = samples.as_slice();
        let mut at = 0;
        for part in &self.parts {
            let range = at..at + part.size();
            at += part.size();
            let (p, d) = (&x[range.clone()], &mut grad[range]);
            match part {
                Part::Modes { onsets } => {
                    for ((m, d), &n0) in p.chunks_exact(3).zip(d.chunks_exact_mut(3)).zip(onsets) {
                        self.mode_grad(m, &g[n0..], n0, d);
                    }
                }
                Part::Glides { onsets } => {
                    for ((m, d), &n0) in p.chunks_exact(GLIDE).zip(d.chunks_exact_mut(GLIDE)).zip(onsets) {
                        self.glide_grad(m, &g[n0..], n0, d);
                    }
                }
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
        let mut audio = self.dry(x);
        let dry = self.gated.then(|| audio.clone());
        self.apply_gate(x, &mut audio, None);
        let (v, g) = loss.value_and_grad(&audio, w);
        (v, self.pullback(x, g, dry.as_deref()))
    }

    fn gains(&self, p: &[f64], mut f: impl FnMut(usize, f64)) {
        for c in (0..self.len).step_by(CONTROL) {
            let gain = interp(p, early(c, self.len), self.len).exp();
            (c..(c + CONTROL).min(self.len)).for_each(|i| f(i, gain));
        }
    }

    /// With `z` the pole and `y = A Im z^i`: `dy/dw = A i Re z^i` and
    /// `dy/d ln r = A i Im z^i`, so two complex sums give all three slopes.
    /// `g` starts at the mode's onset.
    fn mode_grad(&self, m: &[f64], g: &[f64], onset: usize, d: &mut [f64]) {
        let Some((c, s)) = self.pole(m) else { return };
        let ramp = self.ramp();
        let (mut re, mut im) = (m[2].exp(), 0.0);
        let (mut level, mut turn, mut fade) = (0.0, 0.0, 0.0);
        for (i, g) in g[..self.mode_len(m, onset)].iter().enumerate() {
            let i = i as f64;
            let g = g * (i / ramp).min(1.0);
            level += g * im;
            turn += g * i * re;
            fade += g * i * im;
            (re, im) = (re * c - im * s, re * s + im * c);
        }
        d[0] = turn * TAU * m[0].exp() / self.sr();
        let tau = m[1].exp();
        d[1] = if (MIN_TAU..MAX_TAU).contains(&tau) { fade / (tau * self.sr()) } else { 0.0 };
        d[2] = level;
    }

    /// `y = A D^j sin(phase)`: amplitude and decay as for a fixed mode; pitch,
    /// ratio and glide time all act through the phase, `dy = A D^j cos(phase) dphase`.
    fn glide_grad(&self, m: &[f64], g: &[f64], onset: usize, d: &mut [f64]) {
        if !self.glide_audible(m) {
            return;
        }
        let ramp = self.ramp();
        let mut sums = [0.0; GLIDE];
        self.glide_walk(m, onset, |j, env, phase, by_ratio, by_time| {
            let g = g[j] * (j as f64 / ramp).min(1.0);
            let (s, c) = phase.sin_cos();
            let (y, turn) = (g * env * s, g * env * c);
            sums[0] += turn * phase;
            sums[1] += y * j as f64;
            sums[2] += y;
            sums[3] += turn * by_ratio;
            sums[4] += turn * by_time;
        });
        let tau = m[1].exp();
        d[0] = sums[0];
        d[1] = if (MIN_TAU..MAX_TAU).contains(&tau) { sums[1] / (tau * self.sr()) } else { 0.0 };
        d[2] = sums[2];
        d[3] = if m[3].abs() < MAX_LN_RATIO { sums[3] } else { 0.0 };
        d[4] = if (GLIDE_TIME.0..GLIDE_TIME.1).contains(&m[4].exp()) { sums[4] } else { 0.0 };
    }

    fn voice(&self, p: &[f64], pitch: usize, level: usize, formants: usize, glide: usize) -> VoiceFrames {
        let (kp, rest) = p.split_at(pitch);
        let (kl, rest) = rest.split_at(level);
        let tilt = rest[formants * (glide + FORMANT_EXTRA)];
        let frames = self.len / CONTROL + 2;
        let f0: Vec<f64> = (0..frames).map(|c| interp(kp, c * CONTROL, self.len).exp().clamp(20.0, 4000.0)).collect();
        let shapes: Vec<(Vec<f64>, f64, f64)> =
            rest[..formants * (glide + FORMANT_EXTRA)].chunks_exact(glide + FORMANT_EXTRA).map(|q| (q[..glide].to_vec(), q[glide], q[glide + 1])).collect();
        let (harmonics, f0, amp) = voice_frames(self.sr(), self.len, f0, &|i| interp(kl, i, self.len).exp(), &shapes, tilt);
        VoiceFrames { harmonics, f0, amp }
    }

    #[allow(clippy::too_many_arguments)]
    fn voice_grad(&self, p: &[f64], g: &[f64], d: &mut [f64], pitch: usize, level: usize, formants: usize, glide: usize) {
        let v = self.voice(p, pitch, level, formants, glide);
        let h = v.harmonics;
        // Audio -> harmonic amplitudes at control rate, and -> phase.
        let mut d_amp = vec![0.0; v.amp.len()];
        let mut d_phase = vec![0.0; self.len];
        sing(self.sr(), self.len, h, &v.f0, &v.amp, |i, (c, t), _, z| {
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
                    let (r, slope) = formant(f, hz, width);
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

    /// Plain-language summary, e.g. `18 modes, 2 glides, 8x8 texture, 128 params`.
    pub fn describe(&self) -> String {
        let parts: Vec<String> = self
            .parts
            .iter()
            .map(|p| match p {
                Part::Modes { onsets } => format!("{} modes", onsets.len()),
                Part::Glides { onsets } => format!("{} glides", onsets.len()),
                Part::Voice { formants, .. } => format!("voice with {formants} formants"),
                Part::Texture { bands, knots } => format!("{}x{knots} texture", bands.len()),
            })
            .collect();
        format!("{}, {} params", parts.join(", "), self.params())
    }

    /// The whole model as an editable script: one `modes()` per onset group,
    /// one per glide, then `voice()` and `texture()`, mastered to `lufs`.
    /// Layers quieter than -40 dB of the mix are left out.
    pub fn emit(&self, x: &[f64], lufs: f64) -> String {
        let sr = self.sr();
        let rms = |v: &[f64]| (v.iter().map(|s| s * s).sum::<f64>() / v.len().max(1) as f64).sqrt();
        let total = rms(&self.render(x)).max(1e-12);
        let ms = |samples: f64| format!("{}ms", trim(samples / sr * 1000.0, 2));
        let gate = if self.gated {
            format!(", gate={}*length, release={}", ms(x[x.len() - 2].exp() * sr), ms(x[x.len() - 1].exp() * sr))
        } else {
            String::new()
        };
        let mut lines: Vec<(String, String)> = Vec::new();
        let name = |base: &str, lines: &[(String, String)]| {
            let n = lines.iter().filter(|l| l.0.trim_end_matches(char::is_numeric) == base).count();
            if n == 0 { base.to_string() } else { format!("{base}{}", n + 1) }
        };
        let mut at = 0;
        for part in &self.parts {
            let p = &x[at..at + part.size()];
            at += part.size();
            match part {
                Part::Modes { onsets } => {
                    // One `modes()` per onset, to the millisecond.
                    let mut groups: Vec<(usize, Vec<&[f64]>)> = Vec::new();
                    for (m, &n0) in p.chunks_exact(3).zip(onsets) {
                        if self.pole(m).is_none() {
                            continue;
                        }
                        let key = |n: usize| (n as f64 / sr * 1000.0).round() as i64;
                        match groups.iter_mut().find(|g| key(g.0) == key(n0)) {
                            Some(g) => g.1.push(m),
                            None => groups.push((n0, vec![m])),
                        }
                    }
                    groups.sort_by_key(|g| g.0);
                    for (n0, mut m) in groups {
                        // Modes 60 dB under the loudest are inaudible; the rest
                        // print lowest first, so ratios read upwards from 1.
                        m.sort_by(|a, b| b[2].total_cmp(&a[2]));
                        let top = m[0][2];
                        m.retain(|v| v[2] - top > -6.9);
                        m.truncate(32);
                        m.sort_by(|a, b| a[0].total_cmp(&b[0]));
                        let mut solo = vec![0.0; self.len];
                        let flat: Vec<f64> = m.iter().flat_map(|v| v.iter().copied()).collect();
                        self.render_part(&Part::Modes { onsets: vec![n0; m.len()] }, &flat, &mut solo);
                        if rms(&solo) < 0.01 * total {
                            continue;
                        }
                        let list = |f: &dyn Fn(&[f64]) -> f64| m.iter().map(|v| trim(f(v), 4)).collect::<Vec<_>>().join(",");
                        // `modes()` divides by the summed amplitudes and quotes
                        // decay as the time to fall 40 dB (4.6 time constants).
                        let sum: f64 = m.iter().map(|v| (v[2] - top).exp()).sum();
                        let onset = if n0 > 0 { format!(", onset={}", ms(n0 as f64)) } else { String::new() };
                        let code = format!(
                            "modes({}Hz*tune, ratios=\"{}\", decays=\"{}\", amps=\"{}\", decay=length{onset}{gate}, spread=0) * {}",
                            trim(m[0][0].exp(), 3),
                            list(&|v| (v[0] - m[0][0]).exp()),
                            list(&|v| 4.6 * Self::tau(v)),
                            list(&|v| (v[2] - top).exp()),
                            sig(top.exp() * sum.max(1.0)),
                        );
                        lines.push((name("ring", &lines), code));
                    }
                }
                Part::Glides { onsets } => {
                    for (m, &n0) in p.chunks_exact(GLIDE).zip(onsets) {
                        let mut solo = vec![0.0; self.len];
                        self.render_part(&Part::Glides { onsets: vec![n0] }, m, &mut solo);
                        if !self.glide_audible(m) || rms(&solo) < 0.01 * total {
                            continue;
                        }
                        let ratio = m[3].clamp(-MAX_LN_RATIO, MAX_LN_RATIO).exp();
                        let onset = if n0 > 0 { format!(", onset={}", ms(n0 as f64)) } else { String::new() };
                        let curve = if self.sweep { ", glide_curve=exp" } else { "" };
                        let code = format!(
                            "modes({}Hz*tune, ratios=\"1\", decays=\"{}\", glide={}, glide_time={}{curve}{onset}{gate}, decay=length, spread=0) * {}",
                            trim(m[0].exp(), 3),
                            trim(4.6 * Self::tau(m), 4),
                            trim(ratio, if self.sweep { 7 } else { 4 }),
                            ms(m[4].exp().clamp(GLIDE_TIME.0, GLIDE_TIME.1) * sr),
                            sig(m[2].exp()),
                        );
                        lines.push((name(if ratio < 1.0 { "drop" } else { "rise" }, &lines), code));
                    }
                }
                Part::Voice { pitch, level, formants, glide } => {
                    let (kp, rest) = p.split_at(*pitch);
                    let (kl, rest) = rest.split_at(*level);
                    let step = glide + FORMANT_EXTRA;
                    // Knots that barely move print as one value.
                    let knots = |v: &[f64], digits: usize, tol: f64| -> String {
                        let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, &b| (a.0.min(b), a.1.max(b)));
                        if hi - lo < tol {
                            trim(((lo + hi) * 0.5).exp(), digits)
                        } else {
                            v.iter().map(|k| trim(k.exp(), digits)).collect::<Vec<_>>().join(">")
                        }
                    };
                    let db = |ln: f64| trim(ln * 20.0 / std::f64::consts::LN_10, 2);
                    let clamped: Vec<f64> = kp.iter().map(|k| k.clamp(20f64.ln(), 4000f64.ln())).collect();
                    let shapes: Vec<&[f64]> = rest[..formants * step].chunks_exact(step).collect();
                    let code = format!(
                        "voice(\"{}\", level=\"{}dB\", formants=\"{}\", widths=\"{}\", gains=\"{}dB\", tilt={}, tune=tune{gate})",
                        knots(&clamped, 3, 1e-4),
                        kl.iter().map(|&k| db(k)).collect::<Vec<_>>().join(">"),
                        shapes.iter().map(|q| knots(&q[..*glide], 1, 1e-3)).collect::<Vec<_>>().join(", "),
                        shapes.iter().map(|q| trim(q[*glide].exp(), 2)).collect::<Vec<_>>().join(","),
                        shapes.iter().map(|q| db(q[glide + 1])).collect::<Vec<_>>().join(","),
                        trim(rest[formants * step], 4),
                    );
                    lines.push((name("vox", &lines), code));
                }
                Part::Texture { knots, .. } => {
                    let db = |ln: f64| ln * 20.0 / std::f64::consts::LN_10;
                    let bands: Vec<String> = p
                        .chunks_exact(*knots)
                        .map(|g| {
                            // `texture()` floors gains at -100 dB.
                            let d: Vec<f64> = g.iter().map(|&v| db(v).max(-100.0)).collect();
                            let (lo, hi) = d.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, &b| (a.0.min(b), a.1.max(b)));
                            if hi - lo < 0.05 {
                                trim(d[0], 1)
                            } else {
                                d.iter().map(|v| trim(*v, 1)).collect::<Vec<_>>().join(">")
                            }
                        })
                        .collect();
                    lines.push((name("air", &lines), format!("texture(bands=\"{}dB\", seed={TEXTURE_SEED}{gate})", bands.join(", "))));
                }
            }
        }
        if lines.is_empty() {
            lines.push(("hush".into(), "silence()".into()));
        }
        let body: String = lines.iter().map(|(n, c)| format!("let {n} = {c}\n")).collect();
        let mut out = format!("// Fitted by the DDSP bank ({}). Each line is an editable layer.\n", self.describe());
        if self.sample_rate != 44_100 {
            let _ = writeln!(out, "rate {}", self.sample_rate);
        }
        let _ = writeln!(out, "duration {}ms", trim(self.len as f64 / sr * 1000.0, 4));
        if body.contains("*tune") || body.contains("=tune") {
            out.push_str("param tune = 1 (0.5..2)\n");
        }
        if body.contains("=length") || body.contains("*length") {
            out.push_str("param length = 1 (0.4..1.6)\n");
        }
        out.push_str(&body);
        let names: Vec<&str> = lines.iter().map(|l| l.0.as_str()).collect();
        let _ = writeln!(out, "mix({}) |> normalize({}LUFS) |> limit(-1.2dB)", names.join(", "), trim(lufs, 1));
        out
    }
}

/// `v` with at most `digits` decimals and no trailing zeros.
fn trim(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" { "0".into() } else { s }
}

/// Four significant digits.
fn sig(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return "0".into();
    }
    let digits = (3 - v.abs().log10().floor() as i64).clamp(0, 12) as usize;
    trim(v, digits)
}

fn rms(x: &[f64], center: usize, width: usize) -> f64 {
    let lo = center.saturating_sub(width / 2).min(x.len().saturating_sub(1));
    let s = &x[lo..(center + width / 2).clamp(lo + 1, x.len())];
    (s.iter().map(|v| v * v).sum::<f64>() / s.len() as f64).sqrt()
}

/// Strongest `count` damped partials: peaks of a long spectrum, with decay and
/// level from a straight-line fit to each peak's log magnitude over time.
fn find_modes(x: &[f64], sr: f64, count: usize, swept: &[(f64, f64)]) -> Vec<(f64, f64, f64, usize)> {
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
        // A glide covers most of the range it sweeps: two fixed modes there at most.
        let crowded = swept.iter().any(|r| (r.0..r.1).contains(&p.0) && kept.iter().filter(|k| (r.0..r.1).contains(&k.0)).count() >= 2);
        if kept.iter().all(|k| (k.0 - p.0).abs() > 2.5 * bin) && !crowded {
            kept.push(p);
            if kept.len() == count {
                break;
            }
        }
    }
    let hop = 256;
    // A 50 ms input at 8 kHz has only 400 samples. Keep the first
    // analysis window inside the signal so the decay track isn't empty.
    let width = 1024.min(x.len());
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
            // Track up to ~0.7 s; a mode whose level peaks later than 20 ms
            // starts there (a second hit, a late ring).
            let track: Vec<f64> = (0..120).map(|f| f * hop).take_while(|at| at + width / 2 < x.len()).map(level).collect();
            let peak = (0..track.len()).max_by(|&a, &b| track[a].total_cmp(&track[b])).unwrap_or(0);
            let onset = if (peak * hop) as f64 > 0.02 * sr { peak * hop } else { 0 };
            let first = if onset > 0 { peak } else { 0 };
            let top = track.iter().copied().fold(1e-9, f64::max);
            let tail = &track[first.min(track.len())..];
            let used = tail.iter().position(|v| *v < 0.03 * top).unwrap_or(tail.len()).max(2).min(tail.len().max(1));
            let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);
            for (i, v) in tail[..used].iter().enumerate() {
                let (t, y) = ((((first + i) * hop + width / 2) as f64 - onset as f64) / sr, v.max(1e-9).ln());
                sx += t;
                sy += y;
                sxx += t * t;
                sxy += t * y;
            }
            let m = used as f64;
            let slope = (m * sxy - sx * sy) / (m * sxx - sx * sx);
            let tau = if slope.is_finite() && slope < -0.5 { (-1.0 / slope).clamp(0.003, 2.0) } else { 0.5 };
            let at_zero = ((sy / m) + (sx / m) / tau).exp();
            (hz, tau, at_zero.min(4.0 * top).max(1e-6), onset)
        })
        .collect()
}

/// One gliding partial per band (sub, mid, high): the strongest peak in the
/// band over time gives start pitch, end pitch, onset, decay and level.
/// Returns `[ln Hz, ln tau, ln amp, ln ratio, ln time, onset samples]`.
fn find_glides(x: &[f64], sr: f64, count: usize) -> Vec<[f64; 6]> {
    const BANDS: [(f64, f64); 3] = [(35.0, 500.0), (500.0, 2500.0), (2500.0, 8000.0)];
    let (n, hop) = (2048, 256);
    let fft = Fft::new(n);
    let window: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()).collect();
    let gain = 2.0 / window.iter().sum::<f64>();
    let frames = (x.len().saturating_sub(n / 2) / hop).clamp(1, 400);
    let spectra: Vec<Vec<f64>> = (0..frames)
        .map(|f| {
            let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
            for (i, (r, w)) in re.iter_mut().zip(&window).enumerate() {
                *r = x.get(f * hop + i).map_or(0.0, |v| v * w);
            }
            fft.forward(&mut re, &mut im);
            (0..n / 2).map(|k| re[k].hypot(im[k])).collect()
        })
        .collect();
    let bin = sr / n as f64;
    BANDS
        .iter()
        .take(count)
        .map(|&(lo, hi)| {
            let (a, b) = (((lo / bin) as usize).max(2), ((hi.min(0.45 * sr) / bin) as usize).min(n / 2 - 2));
            // Strongest bin in the band per frame, refined by a parabola.
            let track: Vec<(f64, f64)> = spectra
                .iter()
                .map(|m| {
                    let k = (a..b.max(a + 1)).max_by(|&i, &j| m[i].total_cmp(&m[j])).unwrap_or(a);
                    let (p, q, r) = (m[k - 1].max(1e-12).ln(), m[k].max(1e-12).ln(), m[k + 1].max(1e-12).ln());
                    let shift = 0.5 * (p - r) / (p - 2.0 * q + r);
                    ((k as f64 + if shift.is_finite() { shift.clamp(-0.5, 0.5) } else { 0.0 }) * bin, m[k])
                })
                .collect();
            let peak = (0..track.len()).max_by(|&i, &j| track[i].1.total_cmp(&track[j].1)).unwrap_or(0);
            let top = track[peak].1.max(1e-12);
            // The glide starts where the band wakes up, not where it peaks.
            let start = (0..=peak).find(|&f| track[f].1 > 0.3 * top).unwrap_or(peak);
            let end = (peak..track.len()).find(|&f| track[f].1 < 0.1 * top).unwrap_or(track.len()).max(start + 1);
            let path: Vec<f64> = track[start..end].iter().map(|t| t.0.ln()).collect();
            let edge = |part: &[f64]| {
                let mut v = part.to_vec();
                v.sort_by(f64::total_cmp);
                v[v.len() / 2]
            };
            let k = path.len().clamp(1, 3);
            // Only a steady trend counts as a glide; jitter between peaks does not.
            let steps: Vec<f64> = path.windows(2).map(|w| w[1] - w[0]).filter(|d| d.abs() > 1e-9).collect();
            let net = edge(&path[path.len() - k..]) - edge(&path[..k]);
            let agree = steps.iter().filter(|d| d.signum() == net.signum()).count() as f64 / steps.len().max(1) as f64;
            let ratio = if path.len() >= 3 && agree > 0.65 && net.abs() > 0.05 { net.exp().clamp(0.06, 16.0) } else { 1.0 };
            let seconds = ((end - start) * hop) as f64 / sr;
            let onset = if start > 0 && (start * hop + n / 4) as f64 > 0.02 * sr { start * hop + n / 4 } else { 0 };
            let first = edge(&path[..k]).exp();
            [
                first.ln(),
                (seconds / std::f64::consts::LN_10).clamp(0.003, 3.0).ln(),
                (top * gain).max(1e-6).ln(),
                ratio.ln(),
                (seconds / 3.0).clamp(0.003, 2.0).ln(),
                onset.min(x.len().saturating_sub(1)) as f64,
            ]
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
    use crate::dsp::Rng;
    use crate::dsp::generators::modes_bank;

    const SR: u32 = 44_100;

    fn render(code: &str) -> Vec<f64> {
        let opts = RenderOptions { sample_rate_override: Some(SR), seed_override: None, vars: vec![] };
        dsl::render_source(code, &opts).unwrap().mono_mix().iter().map(|v| *v as f64).collect()
    }

    /// Every parameter of every block against finite differences, with a
    /// quadratic loss so nothing but the synthesis adjoint is on trial.
    #[test]
    fn adjoints_match_finite_differences() {
        let mut rng = Rng::new(5);
        let noise: Vec<f64> = (0..6000).map(|_| rng.next_bipolar()).collect();
        let shape = Shape { modes: 3, glides: 2, formants: 3, noise_bands: 4, noise_knots: 3 };
        let (bank, mut x) = Bank::analyse(&noise, SR, shape);
        assert_eq!(x.len(), bank.params());
        // Give the glides a real bend and an onset-free start for the check.
        x[9 + 3] = -0.4;
        x[9 + 5 + 3] = 0.3;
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
    fn release_and_sweep_adjoints_match_finite_differences() {
        let target = render("duration 120ms\nmix(modes(550Hz), texture(4, seed=22) * 0.2)");
        let shape = Shape { modes: 3, glides: 1, noise_bands: 4, noise_knots: 4, ..Shape::default() };
        for (mut bank, mut x) in [
            Bank::analyse(&target, SR, shape),
            Bank::sweep(&target, SR, 1220.0, -16.0, 0.06123, None),
        ] {
            bank.set_gate(&mut x, 0.07123, 0.02345);
            let grad = bank.backward(&x, &target);
            let n = x.len();
            assert_eq!(n, bank.params());
            assert_eq!(n, bank.scales().len());
            assert!(grad[n - 2].abs() > 1e-6 && grad[n - 1].abs() > 1e-6);
            for i in n - 2 - GLIDE..n {
                let value = |h| {
                    let mut p = x.clone();
                    p[i] += h;
                    bank.render(&p).iter().zip(&target).map(|(a, b)| a * b).sum::<f64>()
                };
                let fd = (value(1e-6) - value(-1e-6)) / 2e-6;
                assert!((fd - grad[i]).abs() < 1e-4 * fd.abs().max(1.0), "{i}: {fd} vs {}", grad[i]);
            }
            let code = bank.emit(&x, -14.0);
            assert!(code.contains("gate=") && code.contains("release="));
            let audio = render(code.split(" |> normalize").next().unwrap());
            assert!(audio[4200..].iter().all(|&v| v == 0.0));
            let error = bank.render(&x).iter().zip(&audio).map(|(a, b)| (a - b).powi(2)).sum::<f64>();
            let energy = audio.iter().map(|a| a * a).sum::<f64>();
            assert!(error / energy < 0.002, "{}\n{code}", error / energy);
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
        let code = bank.emit(&found.x, -14.0);
        assert!(code.contains("modes(") && !code.contains("partials("), "{code}");
        let d = loss.value(&render(&code), &Weights::judge());
        assert!(d < 0.08, "printed script drifts: {d}\n{code}");
    }

    /// The printed `voice()`, `texture()` and gliding `modes()` render what the
    /// model renders, so nothing is lost between fitting and editing.
    #[test]
    fn printed_script_renders_the_fitted_model() {
        let target = render(
            "duration 600ms\nmix(voice(\"180>240>200\", formants=\"o\"), modes(140Hz, ratios=\"1\", glide=0.5, glide_time=60ms), texture(6, decay=300ms, seed=3) * 0.2)",
        );
        let shape = Shape { modes: 4, glides: 1, formants: 4, noise_bands: 6, noise_knots: 5 };
        let (bank, x) = Bank::analyse(&target, SR, shape);
        let code = bank.emit(&x, -14.0);
        for call in ["voice(", "texture(", "glide=", "seed=42"] {
            assert!(code.contains(call), "missing {call}:\n{code}");
        }
        let model = bank.render(&x);
        // Without the limiter, which is allowed to reshape peaks.
        let heard = render(code.split(" |> normalize").next().unwrap());
        assert_eq!(model.len(), heard.len());
        // Same samples up to printed precision and the mastering gain.
        let k = model.iter().zip(&heard).map(|(a, b)| a * b).sum::<f64>() / heard.iter().map(|b| b * b).sum::<f64>();
        let err = model.iter().zip(&heard).map(|(a, b)| (a - k * b).powi(2)).sum::<f64>() / model.iter().map(|a| a * a).sum::<f64>();
        assert!(err < 2e-3, "relative error {err}\n{code}");
    }

    #[test]
    fn finds_a_late_hit_and_a_falling_sub() {
        let target = render(
            "duration 700ms\nmix(modes(900Hz, ratios=\"1,2.4\", decays=\"0.3,0.2\"), modes(1500Hz, ratios=\"1,1.7\", decays=\"0.25,0.2\", onset=250ms), modes(150Hz, ratios=\"1\", decays=\"0.6\", glide=0.4, glide_time=80ms) * 1.5)",
        );
        let loss = SpectralLoss::new(&target, SR);
        let shape = Shape { modes: 6, glides: 1, ..Shape::default() };
        let (bank, x0) = Bank::analyse(&target, SR, shape);
        let start = loss.value(&bank.render(&x0), &Weights::judge());
        let found = bank.fit(&x0, &loss, 120);
        // Quiet enough that the limiter stays out of the way.
        let code = bank.emit(&found.x, -24.0);
        assert!(code.contains("onset=2"), "late hit not placed:\n{code}");
        assert!(code.contains("glide=0."), "sub glide lost:\n{code}");
        let d = loss.value(&render(&code), &Weights::judge());
        assert!(d < 0.6 * start && d < 0.15, "{start} -> {} -> printed {d}\n{code}", found.value);
    }
}
