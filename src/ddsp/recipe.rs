//! Differentiable twin of `decompile::recipe`: renders the same audio the
//! emitted `.sona` text would, and returns the gradient of a spectral loss with
//! respect to every gene.
//!
//! Mixed-mode differentiation. The loss is pulled back to one number per sample
//! in reverse mode (`loss.rs`); each layer then carries forward tangents for its
//! own few genes and contracts them against that. The Jacobian is block-sparse
//! (a gene only touches its own layer), so cost grows with the number of
//! layers, not with layers x genes.

use super::dual::{Dual, Real};
use super::loss::{SpectralLoss, Weights};
use crate::decompile::recipe::*;
use crate::dsp::effects;
use crate::dsp::generators::{self, NoiseColor};
use crate::dsp::{AudioBuffer, Rng, TAU};
use std::f64::consts::{FRAC_PI_4, PI, SQRT_2};

/// One (mono) or two (stereo) channels.
type Sig<T> = Vec<Vec<T>>;

pub struct Twin<'a> {
    pub ctx: &'a Ctx,
    pub sample_rate: u32,
    /// Round durations to whole samples exactly like the DSL. Tangents still
    /// describe the unrounded quantity; turn this off to finite-difference.
    pub snap: bool,
}

/// Evaluation record of the mix bus, kept for the backward pass.
struct Bus {
    dry: Sig<f64>,
    driven: Sig<f64>,
    delayed: Sig<f64>,
    wet: Sig<f64>,
    out: Vec<f64>,
}

fn log<T: Real>(g: T, lo: f64, hi: f64) -> T {
    (g.clamp(0.0, 1.0) * (hi / lo).ln()).exp() * lo
}

fn poly_blep<T: Real>(t: T, dt: T) -> T {
    if dt.value() <= 0.0 {
        0.0.into()
    } else if t.value() < dt.value() {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t.value() > 1.0 - dt.value() {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0.into()
    }
}

fn wrap<T: Real>(p: T) -> T {
    p - p.value().floor()
}

/// Advance past draws that a longer render would have made.
fn skip(rng: &mut Rng, draws: usize) {
    (0..draws).for_each(|_| {
        rng.next_u64();
    });
}

fn drive<T: Real>(x: T, pre: T) -> T {
    (x * pre).tanh() / pre.min(4.0).tanh()
}

#[derive(Clone, Copy)]
enum Wave<T> {
    Sine,
    Saw,
    Square(T),
    Tri,
}

#[derive(Clone, Copy)]
enum Filter {
    Low,
    High,
    Band,
}

/// Frequency as a function of the fraction of the layer elapsed.
#[derive(Clone, Copy)]
enum Curve<T> {
    Flat(T),
    Ramp(T, T),
    Arc(T, T, T, T),
}

impl<T: Real> Curve<T> {
    fn at(&self, i: usize, span: T) -> T {
        let frac = |_: ()| if span.value() > 0.0 { (T::from(i as f64) / span).clamp(0.0, 1.0) } else { 0.0.into() };
        let glide = |a: T, b: T, u: T| a * ((b / a).ln() * u).exp();
        let ease = |u: T| u * u * (-(u * 2.0) + 3.0);
        match *self {
            Curve::Flat(f) => f,
            Curve::Ramp(a, b) => glide(a, b, frac(())),
            Curve::Arc(a, mid, b, pos) => {
                let (x, p) = (frac(()), pos.clamp(0.02, 0.98));
                if x.value() <= p.value() {
                    glide(a, mid, ease(x / p))
                } else {
                    glide(mid, b, ease((x - p) / (-p + 1.0)))
                }
            }
        }
    }
}

fn filter<T: Real>(sig: &mut Sig<T>, mode: Filter, cut: Curve<T>, span: T, q: T, sr: f64) {
    let k = T::from(1.0) / q.clamp(0.15, 24.0);
    let coefs: Vec<[T; 3]> = (0..sig[0].len())
        .step_by(16)
        .map(|i| {
            let g = (cut.at(i, span).clamp(20.0, sr * 0.45) * (PI / sr)).tan();
            let a1 = T::from(1.0) / (g * (g + k) + 1.0);
            [a1, g * a1, g * g * a1]
        })
        .collect();
    for ch in sig {
        let (mut s1, mut s2) = (T::from(0.0), T::from(0.0));
        for (block, [a1, a2, a3]) in ch.chunks_mut(16).zip(&coefs) {
            for s in block {
                let v3 = *s - s2;
                let v1 = *a1 * s1 + *a2 * v3;
                let v2 = s2 + *a2 * s1 + *a3 * v3;
                s1 = v1 * 2.0 - s1;
                s2 = v2 * 2.0 - s2;
                *s = match mode {
                    Filter::Low => v2,
                    Filter::Band => v1,
                    Filter::High => *s - k * v1 - v2,
                };
            }
        }
    }
}

impl Twin<'_> {
    fn sr(&self) -> f64 {
        self.sample_rate as f64
    }

    fn samples<T: Real>(&self, sec: T) -> T {
        let n = sec * self.sr();
        if self.snap { n.snap(n.value().round()) } else { n }
    }

    fn oscillate<T: Real>(&self, wave: Wave<T>, hz: Curve<T>, span: T, count: usize) -> Vec<T> {
        let sr = self.sr();
        let mut phase = T::from(0.0);
        let mut leak = T::from(0.0);
        let flat = matches!(hz, Curve::Flat(_)).then(|| (hz.at(0, span) * (1.0 / sr)).min(0.49));
        (0..count)
            .map(|i| {
                let dt = flat.unwrap_or_else(|| (hz.at(i, span) * (1.0 / sr)).min(0.49));
                let y = match wave {
                    Wave::Sine => (phase * TAU).sin(),
                    Wave::Saw => phase * 2.0 - 1.0 - poly_blep(phase, dt),
                    Wave::Square(pw) => {
                        let s = T::from(if phase.value() < pw.value() { 1.0 } else { -1.0 });
                        (s + poly_blep(phase, dt) - poly_blep(wrap(phase - pw), dt) - (pw * 2.0 - 1.0)) * 0.92
                    }
                    Wave::Tri => {
                        let s = T::from(if phase.value() < 0.5 { 1.0 } else { -1.0 });
                        let s = s + poly_blep(phase, dt) - poly_blep(wrap(phase + 0.5), dt);
                        leak = dt * s * 4.0 + (-(dt * 0.5) + 1.0).clamp(0.9, 0.9999) * leak;
                        leak.clamp(-1.0, 1.0)
                    }
                };
                phase = wrap(phase + dt);
                y
            })
            .collect()
    }

    /// Source noise, averaged to mono when nothing downstream can tell.
    fn noise<T: Real>(&self, color: &str, count: usize, stereo: bool, rng: &mut Rng) -> Sig<T> {
        let color = match color {
            "pink" => NoiseColor::Pink,
            "brown" => NoiseColor::Brown,
            _ => NoiseColor::White,
        };
        let b = generators::noise(self.sample_rate, count, color, rng);
        let lift = |v: f64| T::from(v);
        if stereo {
            [&b.left, &b.right].map(|c| c.iter().map(|v| lift(*v as f64)).collect()).into()
        } else {
            vec![b.left.iter().zip(&b.right).map(|(l, r)| lift(0.5 * (*l as f64 + *r as f64))).collect()]
        }
    }

    /// Everything inside `at(..)` / `repeat(..)`, before the layer gain.
    fn layer<T: Real>(&self, l: &Layer, g: &[T; GENES], stereo: bool, rng: &mut Rng) -> Sig<T> {
        let (ctx, sr) = (self.ctx, self.sr());
        let hz = |s: usize| log(g[s], FREQ.0, FREQ.1);
        let noise_hz = |s: usize| log(g[s], NOISE_FREQ.0, NOISE_FREQ.1);
        let decay_of = |g: T| log(g, MIN_DECAY, (1.2 * ctx.dur).max(0.04));
        let decay = decay_of(g[DEC]);
        let dur = log(g[DUR], 0.005, ctx.dur.max(0.01));
        let f = hz(F);
        let gated = l.gated && l.kind.gateable();
        let timed = gated
            || matches!(l.kind, Kind::SawSweep | Kind::SquareSweep | Kind::Chirp | Kind::Sweep(_) | Kind::Arc(_));
        let n = self.samples(if timed { dur } else { ctx.dur.into() }).max(1.0);
        let full = n.value().ceil() as usize;
        let last = n - 1.0;
        let envelope_kind = !l.kind.self_decaying() || l.kind == Kind::Pluck;
        let attack = if l.kind == Kind::Pluck { 0.0.into() } else { log(g[ATT], ATTACK.0, ATTACK.1) };
        // Nothing audible is left after the envelope closes or the ring has
        // fallen 100 dB, so stop there.
        let tail = match l.kind {
            _ if gated => f64::INFINITY,
            _ if envelope_kind => attack.value() + decay.value(),
            Kind::Modes | Kind::Modal(_) => 0.01 + 2.5 * decay.value().max(0.015),
            _ => 11.5 * decay.value().max(0.05),
        };
        let count = full.min((tail * sr).min(1e9) as usize + if l.filtered { sr as usize / 50 } else { 2 });
        let q = log(g[P], 0.5, 9.0);
        let unit = g[P] * 0.95 + 0.05;
        let stereo_noise = stereo || l.driven;
        let shaped = |sig: Vec<T>| vec![sig];

        let mut sig: Sig<T> = match l.kind {
            Kind::Sine => shaped(self.oscillate(Wave::Sine, Curve::Flat(f), last, count)),
            Kind::Tri => shaped(self.oscillate(Wave::Tri, Curve::Flat(f), last, count)),
            Kind::Saw => shaped(self.oscillate(Wave::Saw, Curve::Flat(f), last, count)),
            Kind::Square => shaped(self.oscillate(Wave::Square(g[P] * 0.42 + 0.08), Curve::Flat(f), last, count)),
            Kind::SawSweep => shaped(self.oscillate(Wave::Saw, Curve::Ramp(f, hz(F2)), last, count)),
            Kind::SquareSweep => {
                shaped(self.oscillate(Wave::Square(g[P] * 0.42 + 0.08), Curve::Ramp(f, hz(F2)), last, count))
            }
            // `chirp` divides by the frame count, `ramp` by the last index.
            Kind::Chirp => shaped(self.oscillate(Wave::Sine, Curve::Ramp(f, hz(F2)), n, count)),
            Kind::Fm => shaped(self.fm(f, log(g[F2], 0.25, 9.0), log(g[P], 0.1, 12.0), decay_of(g[MD]).max(0.005), count)),
            Kind::Bell => shaped(self.bell(f, decay.max(0.05), count)),
            Kind::Modes => {
                let r2 = log(g[F2], 1.15, 4.5);
                let a2 = g[P] * 0.9 + 0.1;
                let a3 = g[MD] * 0.75 + 0.05;
                let a3 = if a3.value() <= a2.value() + 0.15 { a3 } else { a2 + 0.15 };
                let d = decay.max(0.015);
                let modes = [
                    (f, d, T::from(1.0)),
                    (f * r2, d * 0.68, a2),
                    (f * r2 * log(g[F3], 1.15, 3.2), d * 0.42, a3),
                ];
                self.modes(&modes, stereo, count)
            }
            Kind::Modal(m) => self.modal(f, m, decay.max(0.012), unit.clamp(0.05, 1.0), stereo, count, rng),
            Kind::Kick => shaped(self.kick(f * log(g[F2], 1.0, 12.0), f, decay.max(0.03), g[P] * 1.3, count)),
            Kind::Pluck => shaped(self.pluck(f.min(5000.0), unit.clamp(0.05, 0.98), count, rng)),
            Kind::Hat => {
                let mut own = rng.clone();
                skip(rng, full);
                shaped(self.hat(decay.max(0.015), g[P], count, &mut own))
            }
            Kind::Snare => {
                let mut own = rng.clone();
                skip(rng, full + 1);
                self.snare(f.clamp(60.0, 1200.0), g[P] * 1.4, decay.max(0.03), count, &mut own)
            }
            Kind::Band(c) | Kind::High(c) | Kind::Low(c) | Kind::Sweep(c) | Kind::Arc(c) => {
                let mut s = self.noise(c, count, stereo_noise, &mut rng.clone());
                skip(rng, full + 1);
                let gentle = log(g[P], 0.5, 3.0);
                let nf = noise_hz(F);
                let (mode, cut, q) = match l.kind {
                    Kind::High(_) => (Filter::High, Curve::Flat(nf), gentle),
                    Kind::Low(_) => (Filter::Low, Curve::Flat(nf), gentle),
                    Kind::Sweep(_) => (Filter::Band, Curve::Ramp(nf, noise_hz(F2)), q),
                    Kind::Arc(_) => (Filter::Band, Curve::Arc(nf, noise_hz(F2), noise_hz(F3), g[POS] * 0.9 + 0.05), q),
                    _ => (Filter::Band, Curve::Flat(nf), q),
                };
                filter(&mut s, mode, cut, last, q, sr);
                s
            }
        };
        if l.driven {
            let pre = log(g[DRV], 0.3, 8.0) * 2.5 + 1.0;
            sig.iter_mut().flatten().for_each(|s| *s = drive(*s, pre));
        }
        if !stereo && sig.len() == 2 {
            let right = sig.pop().unwrap();
            sig[0].iter_mut().zip(right).for_each(|(l, r)| *l = (*l + r) * 0.5);
        }
        if l.filtered {
            let cut = Curve::Flat(log(g[CUT], 150.0, 16_000.0));
            filter(&mut sig, Filter::Low, cut, last, 0.707.into(), sr);
        }
        let envelope = envelope_kind.then(|| {
            let (sustain, release) =
                if gated { (g[SUS], (dur * 0.2).min(0.015)) } else { (0.0.into(), T::from(0.05)) };
            self.envelope(attack, decay, sustain, release, n, count)
        });
        for ch in &mut sig {
            if let Some(e) = &envelope {
                ch.iter_mut().zip(e).for_each(|(s, e)| *s = *s * *e);
            }
            // The last sample carries the tangent of the layer's hard stop.
            if let Some(s) = ch.get_mut(full - 1) {
                *s = *s * (n - (full - 1) as f64);
            }
        }
        sig
    }

    fn envelope<T: Real>(&self, attack: T, decay: T, sustain: T, release: T, n: T, count: usize) -> Vec<T> {
        let limit = |x: T, hi: T| if x.value() <= hi.value() { x } else { hi };
        let a = limit(self.samples(attack), n);
        let d = limit(self.samples(decay), n - a);
        let r = limit(self.samples(release), n);
        let floor = (-4.5f64).exp();
        (0..count)
            .map(|i| {
                let i = T::from(i as f64);
                let body = if i.value() < a.value() {
                    let t = i / a;
                    t * t * (-(t * 2.0) + 3.0)
                } else if i.value() < a.value() + d.value() {
                    let curve = ((i - a) / d * -4.5).exp();
                    sustain + (-sustain + 1.0) * (curve - floor) * (1.0 / (1.0 - floor))
                } else {
                    sustain
                };
                let start = n - r;
                if r.value() > 0.0 && i.value() >= start.value() {
                    let t = -((i - start) / r) + 1.0;
                    body * t * t
                } else {
                    body
                }
            })
            .collect()
    }

    fn fm<T: Real>(&self, hz: T, ratio: T, index: T, decay: T, count: usize) -> Vec<T> {
        let sr = self.sr();
        let (dc, dm) = (hz * (1.0 / sr), hz * ratio * (1.0 / sr));
        let fade = (T::from(-4.6 / sr) / decay).exp();
        let (mut c, mut m, mut depth) = (T::from(0.0), T::from(0.0), index);
        (0..count)
            .map(|_| {
                let y = (c * TAU + depth * (m * TAU).sin()).sin();
                c = wrap(c + dc);
                m = wrap(m + dm);
                depth = depth * fade;
                y
            })
            .collect()
    }

    /// `exp(-t / tau)` as a running product.
    fn ring<T: Real>(&self, tau: T) -> T {
        (T::from(-1.0 / self.sr()) / tau).exp()
    }

    fn bell<T: Real>(&self, hz: T, decay: T, count: usize) -> Vec<T> {
        const PARTIALS: [(f64, f64, f64); 5] =
            [(1.0, 1.0, 1.0), (2.0, 0.52, 0.72), (2.756, 0.34, 0.52), (4.07, 0.18, 0.35), (5.404, 0.11, 0.22)];
        let sr = self.sr();
        let mut out = vec![T::from(0.0); count];
        for (ratio, amp, mul) in PARTIALS {
            if hz.value() * ratio >= sr * 0.48 {
                break;
            }
            self.damped(&mut out, hz * ratio, self.ring(decay * mul), T::from(amp * 0.5));
        }
        for (i, s) in out.iter_mut().enumerate() {
            *s = *s * (1.0 - (-(i as f64) / sr / 0.002).exp());
        }
        out
    }

    /// Adds `amp * damp^i * sin(w i)` by rotating a phasor.
    fn damped<T: Real>(&self, out: &mut [T], hz: T, damp: T, amp: T) {
        let w = hz * (TAU / self.sr());
        let (c, s) = (w.cos() * damp, w.sin() * damp);
        let (mut re, mut im) = (amp, T::from(0.0));
        for o in out {
            *o += im;
            (re, im) = (re * c - im * s, re * s + im * c);
        }
    }

    fn modes<T: Real>(&self, modes: &[(T, T, T)], stereo: bool, count: usize) -> Sig<T> {
        let sr = self.sr();
        let mut sig = vec![vec![T::from(0.0); count]; if stereo { 2 } else { 1 }];
        let attack = (0.001 * sr).round();
        let mut total = T::from(0.0);
        for (i, &(hz, decay, amp)) in modes.iter().enumerate() {
            if hz.value() >= sr * 0.48 {
                continue;
            }
            total += amp;
            let damp = self.ring(decay.clamp(0.004, 15.0) * (1.0 / 4.6));
            let mut one = vec![T::from(0.0); count];
            self.damped(&mut one, hz, damp, amp);
            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            let pan = side * (i as f64 / (modes.len() - 1) as f64 * 0.6 + 0.4) * 0.15;
            let (gr, gl) = ((pan + 1.0) * FRAC_PI_4).sin_cos();
            let gains = if stereo { vec![gl * SQRT_2, gr * SQRT_2] } else { vec![0.5 * (gl + gr) * SQRT_2] };
            for (ch, gain) in sig.iter_mut().zip(gains) {
                ch.iter_mut().zip(&one).for_each(|(o, s)| *o += *s * gain);
            }
        }
        let norm = if total.value() > 1.0 { T::from(1.0) / total } else { 1.0.into() };
        for ch in &mut sig {
            for (i, s) in ch.iter_mut().enumerate() {
                *s = *s * norm * (i as f64 / attack).min(1.0);
            }
        }
        sig
    }

    #[allow(clippy::too_many_arguments)]
    fn modal<T: Real>(&self, hz: T, material: &str, decay: T, strike: T, stereo: bool, count: usize, rng: &mut Rng) -> Sig<T> {
        let modes = generators::modal_table(material);
        let sr = self.sr();
        let hit = self.samples((-strike + 1.0) * 0.006 + 0.002);
        let mut exciter = vec![T::from(0.0); count];
        let mut lp = T::from(0.0);
        for (i, e) in exciter.iter_mut().enumerate().take(hit.value().ceil() as usize) {
            let env = (T::from(PI * i as f64) / hit).sin();
            let raw = env * 0.8 + rng.next_bipolar() * 0.6;
            lp += (strike * 0.7 + 0.25) * (raw - lp);
            *e = lp * env;
        }
        // Always stereo first: the generator normalises to the louder channel.
        let mut sig = vec![vec![T::from(0.0); count]; 2];
        for (i, &(ratio, amp, mul)) in modes.iter().enumerate() {
            let f = hz * ratio;
            if f.value() <= 20.0 || f.value() >= sr * 0.46 {
                continue;
            }
            let radius = self.ring((decay * mul).max(0.006) * (1.0 / 4.6)).clamp(0.5, 0.99995);
            let pan = if i == 0 { 0.0 } else if i % 2 == 0 { 0.22 } else { -0.22 };
            let (gr, gl) = ((pan + 1.0) * FRAC_PI_4).sin_cos();
            let a1 = (f * (TAU / sr)).cos() * radius * 2.0;
            let a2 = radius * radius;
            let gain = (-radius + 1.0) * 2.4 * amp;
            let (mut y1, mut y2) = (T::from(0.0), T::from(0.0));
            let (left, right) = sig.split_at_mut(1);
            for ((e, l), r) in exciter.iter().zip(&mut left[0]).zip(&mut right[0]) {
                let y = gain * *e + a1 * y1 - a2 * y2;
                (y2, y1) = (y1, y);
                *l += y * gl;
                *r += y * gr;
            }
        }
        let loud = |a: T, b: &T| if b.value().abs() > a.value().abs() { *b } else { a };
        let peak = sig.iter().flatten().fold(T::from(0.0), loud);
        let scale = match peak.value() {
            p if p > 1e-6 => T::from(0.88) / peak,
            p if p < -1e-6 => T::from(-0.88) / peak,
            _ => 1.0.into(),
        };
        sig.iter_mut().flatten().for_each(|s| *s = *s * scale);
        if !stereo {
            let right = sig.pop().unwrap();
            sig[0].iter_mut().zip(right).for_each(|(l, r)| *l = (*l + r) * 0.5);
        }
        sig
    }

    fn kick<T: Real>(&self, start: T, end: T, decay: T, punch: T, count: usize) -> Vec<T> {
        let sr = self.sr();
        let punch = punch.clamp(0.0, 1.5);
        let pitch = self.ring((-punch.min(1.0) + 1.0) * 0.03 + 0.022);
        let amp = self.ring(decay);
        let (mut phase, mut drop, mut body) = (T::from(0.0), T::from(1.0), T::from(1.0));
        (0..count)
            .map(|i| {
                let t = i as f64 / sr;
                let click = punch * ((-t / 0.003).exp() * (TAU * 1800.0 * t).sin() * 0.25);
                let tone = (phase * TAU).sin() * body * (1.0 - (-t / 0.0012).exp());
                let y = ((tone + click) * (punch * 0.8 + 1.0)).tanh();
                phase = wrap(phase + (end + (start - end) * drop) * (1.0 / sr));
                drop = drop * pitch;
                body = body * amp;
                y
            })
            .collect()
    }

    fn pluck<T: Real>(&self, hz: T, bright: T, count: usize, rng: &mut Rng) -> Vec<T> {
        const DECAY: f64 = 0.998;
        let period = T::from(self.sr()) / hz.clamp(25.0, self.sr() * 0.4);
        let len = (period.value().floor() as usize).max(2);
        let frac = (period - len as f64).clamp(0.0, 0.999);
        let mut lp = T::from(0.0);
        let mut ring: Vec<T> = (0..len)
            .map(|_| {
                let raw = T::from(rng.next_bipolar());
                lp += bright * (raw - lp);
                lp
            })
            .collect();
        let mean = ring.iter().fold(T::from(0.0), |a, b| a + *b) * (1.0 / len as f64);
        ring.iter_mut().for_each(|s| *s -= mean);
        let ap = (-frac + 1.0) / (frac + 1.0);
        let (mut prev, mut state) = (T::from(0.0), T::from(0.0));
        (0..count)
            .map(|i| {
                let slot = &mut ring[i % len];
                let cur = *slot;
                let damped = (cur * bright + prev * (-bright + 1.0)) * DECAY;
                prev = cur;
                // Same expression as the generator, whose allpass terms cancel.
                let tuned = ap * (damped - state) + damped * (-ap + 1.0) + state * ap;
                state = tuned;
                *slot = ((damped + tuned) * 0.5).clamp(-1.5, 1.5);
                cur.clamp(-1.0, 1.0)
            })
            .collect()
    }

    fn snare<T: Real>(&self, hz: T, snappy: T, decay: T, count: usize, rng: &mut Rng) -> Sig<T> {
        let sr = self.sr();
        let smooth = 1.0 - (-TAU * 8200.0 / sr).exp();
        let mut other = rng.fork(0x99A1);
        let (body_fade, wire_fade) = (self.ring(decay * 0.45), self.ring(decay));
        let (mut p1, mut p2) = (T::from(0.0), T::from(0.0));
        let (mut body_env, mut wire_env) = (T::from(1.0), T::from(1.0));
        // Per channel: high-pass state, previous input, low-pass state.
        let mut st = [[0.0f64; 3]; 2];
        let mut sig = vec![Vec::with_capacity(count), Vec::with_capacity(count)];
        for i in 0..count {
            let t = i as f64 / sr;
            let body = ((p1 * TAU).sin() * 0.7 + (p2 * TAU).sin() * 0.3) * body_env * 0.68;
            let wires = wire_env * snappy * ((1.0 - (-t / 0.0012).exp()) * 0.62);
            p1 = wrap(p1 + hz * ((1.0 + 0.45 * (-t / 0.015).exp()) / sr));
            p2 = wrap(p2 + hz * (1.58 / sr));
            body_env = body_env * body_fade;
            wire_env = wire_env * wire_fade;
            for (c, input) in [rng.next_bipolar(), other.next_bipolar()].into_iter().enumerate() {
                let [hp, prev, lp] = &mut st[c];
                *hp = 0.76 * (*hp + input - *prev);
                *prev = input;
                *lp += smooth * (*hp - *lp);
                sig[c].push((body + wires * *lp).tanh());
            }
        }
        sig
    }

    fn hat<T: Real>(&self, decay: T, metallic: T, count: usize, rng: &mut Rng) -> Vec<T> {
        const RATIOS: [f64; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];
        let sr = self.sr();
        let smooth = 1.0 - (-TAU * 12_000.0 / sr).exp();
        let fade = self.ring(decay);
        let mut phases = [0.0f64; 6];
        let z = T::from(0.0);
        let (mut h1, mut p1, mut h2, mut p2, mut lp, mut env) = (z, z, z, z, z, T::from(1.0));
        (0..count)
            .map(|i| {
                let mut metal = 0.0;
                for (p, f) in phases.iter_mut().zip(RATIOS) {
                    let dt = f * 3.1 / sr;
                    metal += if *p < 0.5 { 1.0 } else { -1.0 } + poly_blep(*p, dt) - poly_blep((*p + 0.5) % 1.0, dt);
                    *p = (*p + dt) % 1.0;
                }
                let raw = metallic * (metal / 6.0) + (-(metallic * 0.65) + 1.0) * (rng.next_bipolar() * 0.45);
                h1 = (h1 + raw - p1) * 0.72;
                p1 = raw;
                h2 = (h2 + h1 - p2) * 0.72;
                p2 = h1;
                lp += (h2 - lp) * smooth;
                let y = (lp * env * (1.15 * (1.0 - (-(i as f64) / sr / 0.001).exp()))).tanh();
                env = env * fade;
                y
            })
            .collect()
    }

    fn rng(&self) -> Rng {
        Rng::new(42)
    }

    /// Start frames of every repetition of a layer.
    fn starts(&self, l: &Layer) -> Vec<usize> {
        let off = l.g[OFF] * self.ctx.dur * 0.95;
        let off = if off > 0.0015 { self.samples(off).round() } else { 0.0 };
        let gap = self.samples(log(l.g[REP], REPEAT.0, REPEAT.1)).round();
        (0..l.repeat.max(1)).map(|k| (off + k as f64 * gap) as usize).collect()
    }

    fn gain(l: &Layer) -> f64 {
        10f64.powf((-36.0 + 36.0 * l.g[GAIN].clamp(0.0, 1.0)) / 20.0)
    }

    fn needs_stereo(r: &Recipe) -> bool {
        r.drive.is_some() || r.delay.is_some() || r.reverb.is_some()
    }

    /// Nominal length of a layer: effect tails ring on past its audible part.
    fn length(&self, l: &Layer) -> usize {
        let timed = l.gated && l.kind.gateable()
            || matches!(l.kind, Kind::SawSweep | Kind::SquareSweep | Kind::Chirp | Kind::Sweep(_) | Kind::Arc(_));
        let sec = if timed { log(l.g[DUR], 0.005, self.ctx.dur.max(0.01)) } else { self.ctx.dur };
        self.samples(sec).ceil().max(1.0) as usize
    }

    /// Runs the mix bus on dry layers.
    fn bus(&self, r: &Recipe, layers: &[Sig<f64>]) -> Bus {
        let tails = Self::needs_stereo(r);
        let end = |(l, s): (&Layer, &Sig<f64>)| {
            self.starts(l).last().unwrap() + if tails { self.length(l) } else { s[0].len() }
        };
        let len = r.layers.iter().zip(layers).map(end).max().unwrap_or(0);
        let mut dry = vec![vec![0.0; len]; if Self::needs_stereo(r) { 2 } else { 1 }];
        for (l, s) in r.layers.iter().zip(layers) {
            let gain = Self::gain(l);
            for at in self.starts(l) {
                for (c, out) in dry.iter_mut().enumerate() {
                    let src = s.get(c).unwrap_or(&s[0]);
                    out[at..].iter_mut().zip(src).for_each(|(o, v)| *o += gain * v);
                }
            }
        }
        let mut driven = dry.clone();
        if let Some([a]) = r.drive {
            let pre = 1.0 + 2.5 * log(a, 0.3, 8.0);
            driven.iter_mut().flatten().for_each(|s| *s = drive(*s, pre));
        }
        let mut delayed = driven.clone();
        if let Some(p) = r.delay {
            delayed = self.effect(&driven, |b| delay(b, p));
        }
        let mut wet = delayed.clone();
        if let Some(p) = r.reverb {
            wet = self.effect(&delayed, |b| reverb(b, p));
        }
        let out = if wet.len() == 2 {
            wet[0].iter().zip(&wet[1]).map(|(l, r)| 0.5 * (l + r)).collect()
        } else {
            wet[0].clone()
        };
        Bus { dry, driven, delayed, wet, out }
    }

    /// Run one of the engine's own stereo effects on `f64` channels.
    fn effect(&self, x: &Sig<f64>, f: impl Fn(&mut AudioBuffer)) -> Sig<f64> {
        let ch = |v: &[f64]| v.iter().map(|s| *s as f32).collect();
        let mut b = AudioBuffer { sample_rate: self.sample_rate, left: ch(&x[0]), right: ch(&x[1]) };
        f(&mut b);
        [b.left, b.right].map(|c| c.iter().map(|s| *s as f64).collect()).into()
    }

    /// Mono sum of the unmastered recipe.
    pub fn render(&self, r: &Recipe) -> Vec<f64> {
        let stereo = Self::needs_stereo(r);
        let mut rng = self.rng();
        let layers: Vec<Sig<f64>> = r.layers.iter().map(|l| self.layer(l, &l.g, stereo, &mut rng)).collect();
        self.bus(r, &layers).out
    }

    /// Loss and its gradient with respect to `r.genes()`, in the same order.
    pub fn value_and_grad(&self, r: &Recipe, loss: &SpectralLoss, w: &Weights) -> (f64, Vec<f64>) {
        let stereo = Self::needs_stereo(r);
        let mut rng = self.rng();
        let layers: Vec<Tangents> = r.layers.iter().map(|l| Tangents::new(self, l, stereo, &mut rng)).collect();
        let dry: Vec<Sig<f64>> = layers.iter().map(Tangents::values).collect();
        let bus = self.bus(r, &dry);
        let (value, g) = loss.value_and_grad(&bus.out, w);

        // Mix bus, last effect first.
        let mut g: Sig<f64> = if stereo { vec![g.iter().map(|v| 0.5 * v).collect(); 2] } else { vec![g] };
        let mut tail = Vec::new();
        if let Some(p) = r.reverb {
            tail.splice(0..0, self.effect_grad(&bus.delayed, &bus.wet, &g, p, reverb));
            reverb_adjoint(&mut g, self.sr(), p);
        }
        if let Some(p) = r.delay {
            tail.splice(0..0, self.effect_grad(&bus.driven, &bus.delayed, &g, p, delay));
            delay_adjoint(&mut g, self.sr(), p);
        }
        if let Some([a]) = r.drive {
            let pre = log(Dual::<2>::variable(a, 0), 0.3, 8.0) * 2.5 + 1.0;
            let mut da = 0.0;
            for (g, x) in g.iter_mut().flatten().zip(bus.dry.iter().flatten()) {
                let y = drive(Dual::variable(*x, 1), pre);
                da += *g * y.d[0];
                *g *= y.d[1];
            }
            tail.insert(0, da);
        }

        let mut out = Vec::new();
        for ((l, t), y) in r.layers.iter().zip(&layers).zip(&dry) {
            out.extend(self.layer_grad(l, t, y, &g));
        }
        out.extend(tail);
        (value, out)
    }

    fn layer_grad(&self, l: &Layer, t: &Tangents, y: &Sig<f64>, g: &Sig<f64>) -> Vec<f64> {
        let gain = Self::gain(l);
        let starts = self.starts(l);
        let n = y[0].len();
        // Gradient seen by the bare layer, and the pull on its start times.
        let mut seen = vec![vec![0.0; n]; y.len()];
        let (mut d_off, mut d_rep) = (0.0, 0.0);
        for (c, g) in g.iter().enumerate() {
            let src = &y[c.min(y.len() - 1)];
            let seen = &mut seen[c.min(y.len() - 1)];
            for (k, &at) in starts.iter().enumerate() {
                let g = &g[at..at + n];
                seen.iter_mut().zip(g).for_each(|(s, g)| *s += gain * g);
                // Moving a layer later replaces y(t) with y(t) - y'(t) dt.
                let pull: f64 = (0..n)
                    .map(|i| {
                        let before = if i > 0 { src[i - 1] } else { 0.0 };
                        let after = src.get(i + 1).copied().unwrap_or(0.0);
                        -0.5 * gain * g[i] * (after - before)
                    })
                    .sum();
                d_off += pull;
                d_rep += pull * k as f64;
            }
        }
        let own = t.contract(&seen);
        let sr = self.sr();
        l.slots()
            .iter()
            .map(|&s| match s {
                GAIN => {
                    let power: f64 = seen.iter().flatten().zip(y.iter().flatten()).map(|(g, y)| g * y).sum();
                    power * 36.0 / 20.0 * std::f64::consts::LN_10
                }
                OFF => d_off * self.ctx.dur * 0.95 * sr,
                REP => d_rep * log(l.g[REP], REPEAT.0, REPEAT.1) * (REPEAT.1 / REPEAT.0).ln() * sr,
                _ => own[s],
            })
            .collect()
    }

    /// Effect knobs move integer delay lines, so their slope is a difference of
    /// waveforms around the rendered one, `y`; the loss side stays exact.
    fn effect_grad(&self, x: &Sig<f64>, y: &Sig<f64>, g: &Sig<f64>, p: [f64; 3], f: fn(&mut AudioBuffer, [f64; 3])) -> Vec<f64> {
        (0..3)
            .map(|k| {
                let h = if p[k] < 0.5 { 0.01 } else { -0.01 };
                let mut q = p;
                q[k] += h;
                let moved = self.effect(x, |b| f(b, q));
                let rise = y.iter().flatten().zip(moved.iter().flatten()).map(|(a, b)| b - a);
                g.iter().flatten().zip(rise).map(|(g, d)| g * d).sum::<f64>() / h
            })
            .collect()
    }
}

fn delay_knobs([t, fb, mx]: [f64; 3]) -> (f64, f64, f64) {
    (log(t, 0.012, 0.3), 0.75 * fb, 0.05 + 0.65 * mx)
}

fn delay(b: &mut AudioBuffer, p: [f64; 3]) {
    let (time, feedback, mix) = delay_knobs(p);
    effects::delay(b, time, feedback, mix, true);
}

fn reverb_knobs([room, damp, mx]: [f64; 3]) -> (f64, f64, f64) {
    (0.05 + 0.9 * room, 0.05 + 0.9 * damp, 0.03 + 0.6 * mx)
}

fn reverb(b: &mut AudioBuffer, p: [f64; 3]) {
    let (room, damp, mix) = reverb_knobs(p);
    effects::reverb(b, room, damp, mix);
}

/// Transpose of `effects::delay` (ping-pong), in place. Both effects are linear,
/// so running their signal graph backwards in time with every arrow reversed
/// is the exact vector-Jacobian product, with nothing to store.
fn delay_adjoint(g: &mut Sig<f64>, sr: f64, p: [f64; 3]) {
    let (time, fb, mix) = delay_knobs(p);
    let len = ((time.clamp(0.005, 2.0) * sr).round() as usize).max(1);
    let dry = 1.0 - mix * 0.35;
    let (mut line_l, mut line_r) = (vec![0.0; len], vec![0.0; len]);
    let (mut lp_l, mut lp_r) = (0.0, 0.0);
    let [left, right] = &mut g[..] else { return };
    for (i, (l, r)) in left.iter_mut().zip(right).enumerate().rev() {
        let k = i % len;
        let (wl, wr) = (line_l[k], line_r[k]);
        lp_l += fb * wr;
        lp_r += fb * wl;
        line_l[k] = mix * *l + 0.65 * lp_l;
        line_r[k] = mix * *r + 0.65 * lp_r;
        lp_l *= 0.35;
        lp_r *= 0.35;
        *l = dry * *l + wl;
        *r = dry * *r + 0.5 * wr;
    }
}

/// Transpose of `effects::reverb`, in place.
fn reverb_adjoint(g: &mut Sig<f64>, sr: f64, p: [f64; 3]) {
    let (room, damp, mix) = reverb_knobs(p);
    let fb = 0.45 + room * 0.46;
    let dry = 1.0 - mix * 0.45;
    let scale = 0.65 + room * 0.75;
    let line = |ms: f64, least: usize| vec![0.0; ((ms * 0.001 * sr) as usize).max(least)];
    // `[channel][stage]` input diffusers and the four feedback lines.
    let mut diffuse = [[line(4.77, 16), line(7.31, 16)], [line(5.23, 16), line(8.17, 16)]];
    let mut lines = [29.7, 37.1, 41.9, 53.3].map(|ms| line(ms * scale, 64));
    let mut lp = [0.0; 4];
    const G: f64 = 0.58;
    let [left, right] = &mut g[..] else { return };
    for (i, (l, r)) in left.iter_mut().zip(right).enumerate().rev() {
        let out = [*l, *r];
        let w: [f64; 4] = std::array::from_fn(|c| lines[c][i % lines[c].len()]);
        // The Hadamard mixer is its own transpose.
        let h = [w[0] + w[1] + w[2] + w[3], w[0] - w[1] + w[2] - w[3], w[0] + w[1] - w[2] - w[3], w[0] - w[1] - w[2] + w[3]];
        for c in 0..4 {
            lp[c] += fb * (0.5 * h[c] + 0.55 * mix * out[c % 2]);
            let k = i % lines[c].len();
            lines[c][k] = (1.0 - damp) * lp[c];
            lp[c] *= damp;
        }
        for (c, dst) in [l, r].into_iter().enumerate() {
            let mut back = 0.5 * (w[c] + w[c + 2]);
            for stage in diffuse[c].iter_mut().rev() {
                let k = i % stage.len();
                let v = stage[k] - G * back;
                stage[k] = back + G * v;
                back = v;
            }
            *dst = dry * out[c] + back;
        }
    }
}

/// A rendered layer with tangents for the genes that shape its waveform.
enum Tangents {
    Few(Vec<usize>, Sig<Dual<4>>),
    Some(Vec<usize>, Sig<Dual<8>>),
    Many(Vec<usize>, Sig<Dual<12>>),
}

impl Tangents {
    fn new(twin: &Twin, l: &Layer, stereo: bool, rng: &mut Rng) -> Self {
        let slots: Vec<usize> = l.slots().into_iter().filter(|s| !matches!(*s, GAIN | OFF | REP)).collect();
        fn seed<const K: usize>(l: &Layer, slots: &[usize]) -> [Dual<K>; GENES] {
            let mut g = l.g.map(Dual::from);
            for (k, &s) in slots.iter().enumerate() {
                g[s] = Dual::variable(l.g[s], k);
            }
            g
        }
        match slots.len() {
            0..=4 => Tangents::Few(slots.clone(), twin.layer(l, &seed(l, &slots), stereo, rng)),
            5..=8 => Tangents::Some(slots.clone(), twin.layer(l, &seed(l, &slots), stereo, rng)),
            _ => Tangents::Many(slots.clone(), twin.layer(l, &seed(l, &slots), stereo, rng)),
        }
    }

    fn values(&self) -> Sig<f64> {
        fn strip<const K: usize>(s: &Sig<Dual<K>>) -> Sig<f64> {
            s.iter().map(|c| c.iter().map(|v| v.v).collect()).collect()
        }
        match self {
            Tangents::Few(_, s) => strip(s),
            Tangents::Some(_, s) => strip(s),
            Tangents::Many(_, s) => strip(s),
        }
    }

    /// `sum_t g[t] * d y[t] / d gene`, indexed by gene slot.
    fn contract(&self, g: &Sig<f64>) -> [f64; GENES] {
        fn dot<const K: usize>(slots: &[usize], s: &Sig<Dual<K>>, g: &Sig<f64>) -> [f64; GENES] {
            let mut sum = [0.0; K];
            for (y, g) in s.iter().flatten().zip(g.iter().flatten()) {
                sum.iter_mut().zip(&y.d).for_each(|(a, d)| *a += g * d);
            }
            let mut out = [0.0; GENES];
            slots.iter().zip(sum).for_each(|(&s, v)| out[s] = v);
            out
        }
        match self {
            Tangents::Few(k, s) => dot(k, s, g),
            Tangents::Some(k, s) => dot(k, s, g),
            Tangents::Many(k, s) => dot(k, s, g),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{self, RenderOptions};

    const SR: u32 = 44_100;

    fn ctx() -> Ctx {
        Ctx { dur: 0.15, lufs: -14.0, weight_hz: 200.0, bright_hz: 3000.0 }
    }

    /// A recipe whose numbers survive being printed with three digits.
    fn varied(kind: Kind, salt: u64) -> Recipe {
        let mut rng = Rng::new(salt);
        let mut r = Recipe::of(&[kind]);
        for g in &mut r.layers[0].g {
            *g = 0.35 + 0.3 * unit(&mut rng);
        }
        r
    }

    fn all_shapes() -> Vec<(String, Recipe)> {
        let mut out: Vec<(String, Recipe)> =
            KINDS.iter().enumerate().map(|(i, &k)| (format!("{k:?}"), varied(k, i as u64))).collect();
        let mut add = |name: &str, f: &dyn Fn(&mut Recipe)| {
            let mut r = varied(Kind::Saw, 99);
            f(&mut r);
            out.push((name.to_string(), r));
        };
        add("gated", &|r| r.layers[0].gated = true);
        add("repeat", &|r| r.layers[0].repeat = 3);
        add("filtered", &|r| r.layers[0].filtered = true);
        add("driven", &|r| r.layers[0].driven = true);
        add("bus drive", &|r| r.drive = Some([0.5]));
        add("delay", &|r| r.delay = Some([0.3, 0.5, 0.5]));
        add("reverb", &|r| r.reverb = Some([0.4, 0.5, 0.6]));
        add("stack", &|r| {
            r.layers.push(varied(Kind::Band("white"), 5).layers.remove(0));
            r.layers[1].driven = true;
            r.drive = Some([0.3]);
        });
        out
    }

    /// The twin must render what the emitted script renders.
    #[test]
    fn twin_matches_the_dsl() {
        let ctx = ctx();
        let twin = Twin { ctx: &ctx, sample_rate: SR, snap: true };
        for (name, r) in all_shapes() {
            let opts = RenderOptions { sample_rate_override: Some(SR), seed_override: None, vars: vec![] };
            let want = dsl::render_source(&ctx.emit_unmastered(&r), &opts).unwrap().mono_mix();
            let got = twin.render(&r);
            // Printing rounds to three digits, so compare spectra, not samples.
            let want: Vec<f64> = want.iter().map(|v| *v as f64).collect();
            let energy = |x: &[f64]| x.iter().map(|v| v * v).sum::<f64>();
            let level = 10.0 * (energy(&got) / energy(&want)).log10();
            let d = SpectralLoss::new(&want, SR).value(&got, &Weights::judge());
            assert!(d < 0.05 && level.abs() < 0.3, "{name}: distance {d:.4}, level {level:+.2} dB");
        }
    }

    /// `<A x, y> = <x, A' y>` for both bus effects.
    #[test]
    fn effect_adjoints_pass_the_dot_product_test() {
        let ctx = ctx();
        let twin = Twin { ctx: &ctx, sample_rate: SR, snap: true };
        let mut rng = Rng::new(3);
        let mut noise = || -> Sig<f64> { (0..2).map(|_| (0..9000).map(|_| 0.1 * rng.next_bipolar()).collect()).collect() };
        let (x, y) = (noise(), noise());
        let dot = |a: &Sig<f64>, b: &Sig<f64>| a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| a * b).sum::<f64>();
        let p = [0.3, 0.6, 0.7];
        type Pair = (fn(&mut AudioBuffer, [f64; 3]), fn(&mut Sig<f64>, f64, [f64; 3]));
        let effects: [Pair; 2] = [(delay, delay_adjoint), (reverb, reverb_adjoint)];
        for (forward, adjoint) in effects {
            let mut back = y.clone();
            adjoint(&mut back, SR as f64, p);
            let (a, b) = (dot(&twin.effect(&x, |b| forward(b, p)), &y), dot(&x, &back));
            assert!((a - b).abs() < 1e-4 * dot(&x, &x), "{a} vs {b}");
        }
    }

    /// Every gene of every generator against finite differences.
    #[test]
    fn gene_gradients_match_finite_differences() {
        let ctx = ctx();
        let twin = Twin { ctx: &ctx, sample_rate: SR, snap: false };
        let target = twin.render(&varied(Kind::SawSweep, 1234));
        let loss = SpectralLoss::new(&target, SR);
        let w = Weights { smooth: 0.1, ..Weights::judge() };
        let mut wrong = Vec::new();
        for (name, r) in all_shapes() {
            // Discrete delay lines and whole-sample starts have no derivative
            // in the strict sense; they are checked in `optim` by descending.
            if r.delay.is_some() || r.reverb.is_some() {
                continue;
            }
            let (v, g) = twin.value_and_grad(&r, &loss, &w);
            assert!((v - loss.value(&twin.render(&r), &w)).abs() < 1e-9, "{name}");
            let x = r.genes();
            let slots: Vec<usize> = r.layers.iter().flat_map(|l| l.slots()).collect();
            for i in 0..x.len() {
                if matches!(slots.get(i), Some(&OFF | &REP)) {
                    continue;
                }
                // Small enough not to step across a kink of the masking maximum.
                let h = 1e-7;
                let at = |s: f64| {
                    let (mut q, mut y) = (r.clone(), x.clone());
                    y[i] += s;
                    q.set_genes(&y);
                    loss.value(&twin.render(&q), &w)
                };
                let want = (at(h) - at(-h)) / (2.0 * h);
                if (g[i] - want).abs() >= 0.02 * want.abs().max(0.02) {
                    wrong.push(format!("{name} gene {i} (slot {:?}): {} vs {want}", slots.get(i), g[i]));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join(", "));
    }
}
