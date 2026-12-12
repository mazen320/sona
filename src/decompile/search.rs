//! WAV -> recipe: layered template tournament, refinement (CMA-ES or gradient),
//! structural evolution, then pruning. Deterministic for a given target and effort.

use super::recipe::*;
use super::score::{Distance, Fingerprint, distance};
use crate::analysis;
use crate::ddsp::fit::{self, Schedule};
use crate::ddsp::loss::SpectralLoss;
use crate::ddsp::recipe::Twin;
use crate::dsl::{self, RenderOptions};
use crate::dsp::fft::{Complex, fft_in_place, hann_window};
use crate::dsp::{AudioBuffer, Rng};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// How continuous parameters are tuned once a structure is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// Derivative-free, through the full DSL renderer.
    CmaEs,
    /// Adam + L-BFGS on exact gradients (`crate::ddsp`).
    Gradient,
}

pub struct Target {
    pub audio: AudioBuffer,
    pub print: Fingerprint,
    pub ctx: Ctx,
    pub loss: SpectralLoss,
    feat: Features,
}

/// Rough measurements used only to start the search in sensible places.
struct Features {
    peaks: Vec<(f64, f64)>,
    start_hz: f64,
    end_hz: f64,
    hits: Vec<Hit>,
    pulses: Vec<(u8, f64)>,
    decay: f64,
    attack: f64,
    centroid: f64,
}

struct Hit {
    at: f64,
    len: f64,
    peaks: Vec<f64>,
}

pub struct Decompiled {
    pub code: String,
    pub audio: AudioBuffer,
    pub distance: Distance,
    pub evals: usize,
    pub pruned: usize,
    pub seconds: f64,
}

pub fn render(code: &str, sr: u32, vars: &[(&str, &str)]) -> Result<AudioBuffer, String> {
    dsl::render_source(
        code,
        &RenderOptions {
            sample_rate_override: Some(sr),
            seed_override: None,
            vars: vars.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        },
    )
}

fn threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("SONA_DECOMPILER_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
            .max(1)
    })
}

/// Order-preserving parallel map, so results never depend on thread timing.
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    if items.is_empty() {
        return Vec::new();
    }
    let next = AtomicUsize::new(0);
    let out: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads().min(items.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    *out[i].lock().unwrap() = Some(f(i, item));
                }
            });
        }
    });
    out.into_iter().map(|m| m.into_inner().unwrap().expect("job ran")).collect()
}

fn spectrum(x: &[f32], center: usize, n: usize) -> Vec<f64> {
    let w = hann_window(n);
    let mut b: Vec<Complex> = (0..n)
        .map(|i| {
            let k = (center + i) as isize - (n / 2) as isize;
            let v = if k >= 0 { x.get(k as usize).copied().unwrap_or(0.0) } else { 0.0 };
            Complex::new(v as f64 * w[i], 0.0)
        })
        .collect();
    fft_in_place(&mut b);
    b[..n / 2].iter().map(Complex::mag).collect()
}

fn peak_hz(m: &[f64], k: usize, hz: f64) -> f64 {
    let (a, b, c) = (m[k - 1], m[k], m[k + 1]);
    let d = a - 2.0 * b + c;
    (k as f64 + if d.abs() > 1e-12 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 }) * hz
}

impl Target {
    pub fn describe(&self) -> String {
        let hits: Vec<String> = self
            .feat
            .hits
            .iter()
            .map(|h| format!("{:.0}ms(+{:.0})", h.at * 1e3, h.len * 1e3))
            .collect();
        format!("hits {} pulses {:?}", hits.join(" "), self.feat.pulses)
    }
}

impl Features {
    fn new(buf: &AudioBuffer) -> Self {
        let x = buf.mono_mix();
        let sr = buf.sample_rate as f64;
        let hop = ((sr * 0.0025) as usize).max(1);
        let env: Vec<f64> = x
            .chunks(hop)
            .map(|c| (c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / c.len() as f64).sqrt())
            .collect();
        let (pk, peak) = env
            .iter()
            .enumerate()
            .fold((0, 1e-9), |a, (i, &v)| if v > a.1 { (i, v) } else { a });
        let sec = hop as f64 / sr;
        let above = |db: f64| env.iter().rposition(|&v| v > peak * 10f64.powf(db / 20.0)).unwrap_or(pk);
        let decay = ((above(-26.0).saturating_sub(pk)) as f64 * sec).max(0.004);
        let start = env.iter().position(|&v| v > peak * 0.1).unwrap_or(0);
        let attack = (pk.saturating_sub(start) as f64 * sec).max(0.0005);

        let bands = |i: usize| -> Vec<f64> {
            let m = spectrum(&x, i * hop, 512);
            let mut out = vec![0.0; 20];
            for (b, v) in m.iter().enumerate().skip(1) {
                out[(((b as f64).log2() * 2.5) as usize).min(19)] += v * v;
            }
            out.iter().map(|v| v.powf(0.2)).collect()
        };
        let mut flux = vec![0.0; env.len()];
        let mut prev: [Vec<f64>; 3] = std::array::from_fn(|_| vec![0.0; 20]);
        for (i, f) in flux.iter_mut().enumerate() {
            let now = bands(i);
            *f = now.iter().zip(&prev[0]).map(|(a, b)| (a - b).max(0.0)).sum();
            prev.rotate_left(1);
            prev[2] = now;
        }
        let top = flux.iter().copied().fold(1e-9, f64::max);
        let mut onsets: Vec<(f64, f64)> = Vec::new();
        for i in 1..flux.len().saturating_sub(1) {
            let near = &flux[i.saturating_sub(5)..(i + 6).min(flux.len())];
            if flux[i] > 0.15 * top && near.iter().all(|v| *v <= flux[i]) {
                onsets.push(((i as f64 - 1.5).max(0.0) * sec, flux[i]));
            }
        }
        onsets.sort_by(|a, b| b.1.total_cmp(&a.1));
        onsets.truncate(5);

        onsets.sort_by(|a, b| a.0.total_cmp(&b.0));
        let first = start as f64 * sec;
        if onsets.first().is_none_or(|o| o.0 > first + 0.012) {
            onsets.insert(0, (first, 0.0));
        }
        let hits: Vec<Hit> = onsets
            .iter()
            .enumerate()
            .map(|(k, o)| {
                let i = ((o.0 / sec) as usize).min(env.len().saturating_sub(1));
                let stop = onsets
                    .get(k + 1)
                    .map_or(env.len(), |n| ((n.0 / sec) as usize).min(env.len()))
                    .max((i + 1).min(env.len()));
                let top = env[i..stop].iter().copied().fold(1e-9, f64::max);
                let len = env[i..stop].iter().rposition(|&v| v > 0.16 * top).unwrap_or(0) + 1;
                let m = spectrum(&x, i * hop + 1200, 2048);
                let hz = sr / 2048.0;
                let mut p: Vec<(f64, f64)> = (2..600)
                    .filter(|&b| m[b] > m[b - 1] && m[b] >= m[b + 1])
                    .map(|b| (m[b], peak_hz(&m, b, hz)))
                    .collect();
                p.sort_by(|a, b| b.0.total_cmp(&a.0));
                Hit {
                    at: if k == 0 { 0.0 } else { o.0 },
                    len: len as f64 * sec,
                    peaks: p.iter().take(4).map(|v| v.1).collect(),
                }
            })
            .collect();
        let gaps: Vec<f64> = hits.windows(2).map(|w| w[1].at - w[0].at).collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
        let mut pulses: Vec<(u8, f64)> = hits[1..]
            .iter()
            .map(|h| (2, h.at))
            .filter(|p| p.1 > 0.015)
            .collect();
        if (2..4).contains(&gaps.len()) && gaps.iter().all(|g| (g - mean).abs() < 0.12 * mean + 0.004) {
            pulses = vec![(hits.len() as u8, mean)];
        }

        let n = 4096;
        let bin = sr / n as f64;
        let mut peaks: Vec<(f64, f64)> = Vec::new();
        let last = above(-30.0).max(pk) * hop;
        for k in 0..8 {
            let m = spectrum(&x, last * k / 7, n);
            let top = m.iter().copied().fold(1e-9, f64::max);
            for b in 4..((13_000.0 / bin) as usize).min(n / 2 - 2) {
                if m[b] > m[b - 1] && m[b] >= m[b + 1] && m[b] > 0.06 * top {
                    let (f, w) = (peak_hz(&m, b, bin), m[b].sqrt());
                    match peaks.iter_mut().find(|p| (p.0 / f).log2().abs() < 0.04) {
                        Some(p) => {
                            if w > p.1 {
                                p.0 = f;
                            }
                            p.1 = p.1.max(w);
                        }
                        None => peaks.push((f, w)),
                    }
                }
            }
        }
        peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
        peaks.truncate(12);

        let dominant = |at: usize| {
            let m = spectrum(&x, at, 1024);
            let b = (2..500).max_by(|&a, &b| m[a].total_cmp(&m[b])).unwrap_or(10);
            peak_hz(&m, b, sr / 1024.0).clamp(35.0, 11_000.0)
        };
        let (mut num, mut den) = (0.0, 1e-9);
        for (b, v) in spectrum(&x, pk * hop, 4096).iter().enumerate() {
            num += v * b as f64 * bin;
            den += v;
        }
        Features {
            peaks,
            start_hz: dominant(start * hop + 300),
            end_hz: dominant(above(-18.0) * hop),
            hits,
            pulses,
            decay,
            attack,
            centroid: (num / den).clamp(80.0, 12_000.0),
        }
    }
}

impl Target {
    /// Trims leading silence and caps length to short SFX (<= 2.5 s).
    pub fn new(mut audio: AudioBuffer) -> Result<Self, String> {
        const MAX_SECONDS: f64 = 2.5;
        let peak = audio.peak_linear();
        if peak < 1e-4 {
            return Err("silent input".into());
        }
        let loud = |i: usize, k: f64| audio.left[i].abs().max(audio.right[i].abs()) as f64 > peak * k;
        let first = (0..audio.len()).find(|&i| loud(i, 0.003)).unwrap_or(0);
        let pad = (audio.sample_rate as f64 * 0.001) as usize;
        let start = if first > 4 * pad { first - pad } else { 0 };
        let tail = (0..audio.len()).rposition(|i| loud(i, 0.001)).unwrap_or(0) + 4 * pad;
        let end = tail
            .min(audio.len())
            .min(start + (MAX_SECONDS * audio.sample_rate as f64) as usize);
        audio.left = audio.left[start..end].to_vec();
        audio.right = audio.right[start..end].to_vec();

        let rep = analysis::analyze(&audio);
        let feat = Features::new(&audio);
        let print = Fingerprint::new(&audio);
        let target_lufs = if rep.integrated_lufs.is_finite() {
            // Match the reference's actual loudness unless the reference itself was clipped above -1.5 dBFS.
            let safe_cap = (rep.integrated_lufs - rep.peak_dbfs - 1.5).min(-8.0);
            let desired = rep.integrated_lufs.min(safe_cap);
            ((desired * 2.0).round() / 2.0).clamp(-30.0, -8.0)
        } else {
            -14.0
        };
        let ctx = Ctx {
            dur: ((audio.duration_sec() * 1000.0).ceil() / 1000.0).max(0.02),
            lufs: target_lufs,
            bright_hz: (2f64.powf(print.centroid_oct() as f64) * 1.3).clamp(800.0, 6500.0),
            weight_hz: (2f64.powf(print.centroid_oct() as f64) * 0.7).clamp(90.0, 1500.0),
        };
        let mono: Vec<f64> = audio.mono_mix().iter().map(|v| *v as f64).collect();
        let loss = SpectralLoss::new(&mono, audio.sample_rate);
        Ok(Target { audio, print, ctx, loss, feat })
    }

    pub fn eval(&self, r: &Recipe) -> f64 {
        match render(&self.ctx.emit_unmastered(r), self.audio.sample_rate, &[]) {
            Ok(b) => {
                let d = distance(&self.print, &Fingerprint::new(&b)).total as f64;
                if d.is_finite() { d } else { 99.0 }
            }
            Err(_) => 99.0,
        }
    }

    fn seed_layer(&self, l: &mut Layer, rng: &mut Rng) {
        let f = &self.feat;
        for g in &mut l.g {
            *g = unit(rng);
        }
        let hit = if chance(rng, 0.5) { &f.hits[0] } else { pick(rng, &f.hits) };
        let mut jitter = |v: f64, s: f64| v * (s * rng.next_bipolar()).exp();
        let decay = jitter(f.decay.min(hit.len * 2.0).max(0.004), 0.9);
        let attack = jitter(f.attack, 0.8);
        let sweep = jitter(1.0, 0.1);
        let centroid = jitter(f.centroid, 0.7);
        let held = jitter(hit.len, 0.2);
        let partial = match unit(rng) {
            v if v < 0.45 && !hit.peaks.is_empty() => *pick(rng, &hit.peaks),
            v if v < 0.92 && !f.peaks.is_empty() => {
                let r = unit(rng);
                f.peaks[((r * r * f.peaks.len() as f64) as usize).min(f.peaks.len() - 1)].0
            }
            _ => f.centroid,
        };
        l.g[DEC] = self.ctx.decay_gene(decay);
        l.g[ATT] = unlog(if chance(rng, 0.6) { 0.001 } else { attack }, ATTACK.0, ATTACK.1);
        l.g[GAIN] = 1.0 - 0.4 * unit(rng);
        l.g[OFF] = (hit.at / (self.ctx.dur * 0.95)).min(0.95);
        l.g[DUR] = self
            .ctx
            .dur_gene(if l.gated { held } else { self.ctx.dur * (0.25 + 0.75 * unit(rng)) });
        if l.repeat > 1 {
            let (n, gap) = *pick(rng, &f.pulses);
            l.repeat = n;
            l.g[REP] = unlog(gap, REPEAT.0, REPEAT.1);
            l.g[OFF] = 0.0;
        }
        let set = |v: f64| unlog(v, FREQ.0, FREQ.1);
        match l.kind {
            Kind::Chirp | Kind::SawSweep | Kind::SquareSweep => {
                l.g[F] = set(f.start_hz * sweep);
                l.g[F2] = set(if chance(rng, 0.6) { f.end_hz } else { partial });
            }
            Kind::Modes => {
                let mut sorted_peaks: Vec<f64> = f.peaks.iter().map(|p| p.0).collect();
                sorted_peaks.sort_by(|a, b| a.total_cmp(b));
                let base = sorted_peaks
                    .iter()
                    .copied()
                    .find(|&hz| hz >= 80.0 && hz <= 4000.0)
                    .unwrap_or(partial.clamp(80.0, 4000.0));
                l.g[F] = set(base);
                let upper: Vec<f64> = sorted_peaks
                    .iter()
                    .copied()
                    .filter(|&hz| hz > base * 1.15 && hz < base * 12.0)
                    .collect();
                if let Some(&p2) = upper.first() {
                    let r2 = (p2 / base).clamp(1.15, 4.5);
                    l.g[F2] = unlog(r2, 1.15, 4.5);
                    if let Some(&p3) = upper.iter().find(|&&hz| hz > p2 * 1.15) {
                        let r3_rel = (p3 / p2).clamp(1.15, 3.2);
                        l.g[F3] = unlog(r3_rel, 1.15, 3.2);
                    }
                }
            }
            Kind::Kick => {
                l.g[F] = set(f.end_hz.min(400.0));
                l.g[F2] = 0.3 + 0.4 * unit(rng);
            }
            k if k.is_noise() && k != Kind::Snare => l.g[F] = unlog(centroid, NOISE_FREQ.0, NOISE_FREQ.1),
            _ => l.g[F] = set(partial),
        }
    }

    fn seed_flags(&self, l: &mut Layer, rng: &mut Rng) {
        l.gated = l.kind.gateable() && chance(rng, 0.3);
        l.filtered = !l.kind.is_noise() && chance(rng, 0.2);
        l.repeat = if !self.feat.pulses.is_empty() && chance(rng, 0.35) { 2 } else { 1 };
    }

    fn patch_layer(&self, r: &Recipe, mut l: Layer, rng: &mut Rng) -> Layer {
        let Ok(now) = render(&self.ctx.emit_unmastered(r), self.audio.sample_rate, &[]) else {
            return l;
        };
        let gaps = self.print.missing_in(&Fingerprint::new(&now));
        if gaps.is_empty() {
            return l;
        }
        let u = unit(rng);
        let (band, at, _) = gaps[((u * u * 14.0) as usize).min(gaps.len() - 1)];
        let near = |list: &mut dyn Iterator<Item = f64>| {
            list.filter(|f| (f / band).log2().abs() < 0.09)
                .min_by(|a, b| (a / band).log2().abs().total_cmp(&(b / band).log2().abs()))
        };
        let hz = near(&mut self.feat.hits.iter().flat_map(|h| h.peaks.iter().copied()))
            .or_else(|| near(&mut self.feat.peaks.iter().map(|p| p.0)))
            .unwrap_or(band);
        l.g[F] = if l.kind.is_noise() && l.kind != Kind::Snare {
            unlog(hz, NOISE_FREQ.0, NOISE_FREQ.1)
        } else {
            unlog(hz, FREQ.0, FREQ.1)
        };
        if matches!(l.kind, Kind::Kick | Kind::Chirp | Kind::SawSweep | Kind::SquareSweep) {
            l.g[F2] = if l.kind == Kind::Kick { 0.1 } else { l.g[F] };
        }
        let hit = self.feat.hits.iter().rev().find(|h| h.at <= at + 0.03).map_or(0.0, |h| h.at);
        l.g[OFF] = (hit / (self.ctx.dur * 0.95)).min(0.95);
        l.g[GAIN] = 0.45 + 0.4 * unit(rng);
        l
    }

    fn seed_recipe(&self, r: &mut Recipe, rng: &mut Rng) {
        for l in &mut r.layers {
            self.seed_flags(l, rng);
            self.seed_layer(l, rng);
        }
        let k = (unit(rng) * r.layers.len() as f64) as usize % r.layers.len();
        r.layers[k].g[OFF] = 0.0;
        r.layers[k].g[GAIN] = 1.0;
    }
}

/// CMA-ES over 0..1 genes starting at `x0`. Returns `(best, value, evals)`.
pub fn cma(
    f: impl Fn(&[f64]) -> f64,
    x0: &[f64],
    scale: &[f64],
    sigma0: f64,
    budget: usize,
    rng: &mut Rng,
) -> (Vec<f64>, f64, usize) {
    let n = x0.len();
    if n == 0 {
        return (Vec::new(), f(x0), 1);
    }
    let nf = n as f64;
    let lambda = (4 + (3.0 * nf.ln()) as usize).max(4);
    let mu = lambda / 2;
    let mut w: Vec<f64> = (0..mu)
        .map(|i| ((lambda as f64 + 1.0) / 2.0).ln() - ((i + 1) as f64).ln())
        .collect();
    let ws: f64 = w.iter().sum();
    w.iter_mut().for_each(|v| *v /= ws);
    let mueff = 1.0 / w.iter().map(|v| v * v).sum::<f64>();
    let cc = (4.0 + mueff / nf) / (nf + 4.0 + 2.0 * mueff / nf);
    let cs = (mueff + 2.0) / (nf + mueff + 5.0);
    let c1 = 2.0 / ((nf + 1.3).powi(2) + mueff);
    let cmu = (1.0 - c1).min(2.0 * (mueff - 2.0 + 1.0 / mueff) / ((nf + 2.0).powi(2) + mueff));
    let damps = 1.0 + 2.0 * (((mueff - 1.0) / (nf + 1.0)).sqrt() - 1.0).max(0.0) + cs;
    let chi = nf.sqrt() * (1.0 - 1.0 / (4.0 * nf) + 1.0 / (21.0 * nf * nf));

    let mut gauss = || {
        let u = unit(rng).max(1e-300);
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * unit(rng)).cos()
    };
    let mut mean = x0.to_vec();
    let mut sigma = sigma0;
    let mut cov = vec![vec![0.0; n]; n];
    (0..n).for_each(|i| cov[i][i] = scale[i] * scale[i]);
    let (mut pc, mut ps) = (vec![0.0; n], vec![0.0; n]);
    let (mut best, mut best_f) = (x0.to_vec(), f(x0));
    let (mut evals, mut generation, mut stale) = (1, 0, 0);
    let mut chol = vec![vec![0.0; n]; n];
    (0..n).for_each(|i| chol[i][i] = scale[i]);

    while evals < budget && sigma > 4e-4 && stale < 12 + 6 * n / lambda * 4 {
        let mut pop: Vec<(f64, Vec<f64>, Vec<f64>)> = (0..lambda)
            .map(|_| {
                let z: Vec<f64> = (0..n).map(|_| gauss()).collect();
                let y: Vec<f64> = (0..n).map(|i| (0..=i).map(|j| chol[i][j] * z[j]).sum()).collect();
                let raw: Vec<f64> = (0..n).map(|i| mean[i] + sigma * y[i]).collect();
                let x: Vec<f64> = raw.iter().map(|v| v.clamp(0.0, 1.0)).collect();
                let out: f64 = raw.iter().zip(&x).map(|(a, b)| (a - b).powi(2)).sum();
                let v = f(&x);
                if v < best_f - 1e-5 {
                    stale = 0;
                }
                if v < best_f {
                    best_f = v;
                    best = x;
                }
                (v + out, y, z)
            })
            .collect();
        evals += lambda;
        generation += 1;
        stale += 1;
        pop.sort_by(|a, b| a.0.total_cmp(&b.0));
        let yw: Vec<f64> = (0..n).map(|i| (0..mu).map(|k| w[k] * pop[k].1[i]).sum()).collect();
        let zw: Vec<f64> = (0..n).map(|i| (0..mu).map(|k| w[k] * pop[k].2[i]).sum()).collect();
        for i in 0..n {
            mean[i] += sigma * yw[i];
            ps[i] = (1.0 - cs) * ps[i] + (cs * (2.0 - cs) * mueff).sqrt() * zw[i];
        }
        let psn = ps.iter().map(|v| v * v).sum::<f64>().sqrt();
        let hs = psn / (1.0 - (1.0 - cs).powi(2 * generation)).sqrt() / chi < 1.4 + 2.0 / (nf + 1.0);
        let h = if hs { 1.0 } else { 0.0 };
        for i in 0..n {
            pc[i] = (1.0 - cc) * pc[i] + h * (cc * (2.0 - cc) * mueff).sqrt() * yw[i];
        }
        for i in 0..n {
            for j in 0..=i {
                let rank_mu: f64 = (0..mu).map(|k| w[k] * pop[k].1[i] * pop[k].1[j]).sum();
                cov[i][j] = (1.0 - c1 - cmu) * cov[i][j]
                    + c1 * (pc[i] * pc[j] + (1.0 - h) * cc * (2.0 - cc) * cov[i][j])
                    + cmu * rank_mu;
                cov[j][i] = cov[i][j];
            }
        }
        sigma = (sigma * ((cs / damps) * (psn / chi - 1.0)).exp()).min(0.4);
        for i in 0..n {
            for j in 0..=i {
                let s: f64 = cov[i][j] - (0..j).map(|k| chol[i][k] * chol[j][k]).sum::<f64>();
                chol[i][j] = if i == j { s.max(1e-14).sqrt() } else { s / chol[j][j] };
            }
        }
    }
    (best, best_f, evals)
}

fn templates() -> Vec<Recipe> {
    use Kind::*;
    let sets: &[&[Kind]] = &[
        &[Square],
        &[Saw],
        &[Sine],
        &[Chirp],
        &[SquareSweep],
        &[SawSweep],
        &[Modes],
        &[Fm],
        &[Kick],
        &[Arc("pink")],
        &[SquareSweep, Modes],
        &[SawSweep, Band("pink")],
        &[Modes, Band("white")],
        &[Band("white"), Modal("ceramic")],
        &[High("white"), Sine, Sine],
        &[Band("white"), Modal("wood"), Kick],
        &[Chirp, Bell],
        &[Chirp, Band("white")],
        &[Chirp, Fm, Band("pink")],
        &[Chirp, Chirp],
        &[Arc("pink"), Sine],
        &[Sweep("pink"), Chirp],
        &[Arc("pink"), Arc("pink")],
        &[Fm, Modal("metal")],
        &[Band("white"), Fm, Fm],
        &[Saw, Saw],
        &[Square, Square],
        &[Square, Bell],
        &[Tri, Sine],
        &[Kick, Band("pink")],
        &[Kick, Low("brown"), Band("white")],
        &[Kick, Modal("metal"), Band("pink")],
        &[Modal("glass"), Modal("glass")],
        &[Bell, Bell],
        &[Sine, Sine, Sine],
        &[Modal("marimba"), Modal("marimba")],
        &[High("white"), Modal("glass"), Modal("ceramic")],
        &[Pluck, Band("white")],
        &[Snare, Kick],
        &[Sine, Sine, Sine, Sine],
        &[Bell, Sine, Sine],
        &[Hat, Sine],
    ];
    sets.iter().map(|s| Recipe::of(s)).collect()
}

/// Deliberately over-complete starts. Descent tunes all layers at once, which a
/// sampler cannot do in ~40 dimensions; pruning then removes the passengers.
fn rich_templates() -> Vec<Recipe> {
    use Kind::*;
    let sets: &[&[Kind]] = &[
        &[Band("white"), Chirp, Modes, Sine, Arc("pink")],
        &[Modes, Modes, Band("white"), Band("pink"), Sine],
        &[Square, Saw, Bell, Fm, High("white")],
        &[Sine, Sine, Sine, Sine, High("white")],
        &[Kick, Modal("metal"), Band("pink"), Band("white"), Chirp],
        &[SquareSweep, SawSweep, Modes, Band("white"), Low("brown")],
        &[Tri, Tri, Modal("wood"), Band("white"), Fm],
        &[Square, Square, Square, Modes, Sine],
    ];
    sets.iter().flat_map(|s| [Recipe::of(s), Recipe::of(s), Recipe::of(s)]).collect()
}

fn mutate(t: &Target, parent: &Recipe, rng: &mut Rng) -> Recipe {
    let mut r = parent.clone();
    let i = ((unit(rng) * r.layers.len() as f64) as usize).min(r.layers.len() - 1);
    let fresh = |rng: &mut Rng| {
        let mut l = Layer::new(*pick(rng, KINDS));
        t.seed_flags(&mut l, rng);
        t.seed_layer(&mut l, rng);
        l
    };
    match (unit(rng) * 12.0) as usize {
        0 | 1 if r.layers.len() < MAX_LAYERS && chance(rng, 0.7) => {
            let l = t.patch_layer(parent, fresh(rng), rng);
            r.layers.push(l);
        }
        0..=2 if r.layers.len() < MAX_LAYERS => r.layers.push(fresh(rng)),
        3 if r.layers.len() > 1 => {
            r.layers.remove(i);
        }
        4 | 5 => {
            let old = r.layers[i].clone();
            let mut l = fresh(rng);
            for s in [DEC, ATT, GAIN, OFF] {
                l.g[s] = old.g[s];
            }
            if l.kind.is_noise() == old.kind.is_noise() {
                l.g[F] = old.g[F];
            }
            r.layers[i] = l;
        }
        6 => r.layers[i].filtered ^= true,
        7 => r.layers[i].driven ^= true,
        8 if r.layers[i].kind.gateable() => r.layers[i].gated ^= true,
        9 => {
            if r.layers[i].repeat > 1 {
                r.layers[i].repeat = 1;
            } else if !t.feat.pulses.is_empty() {
                let (n, gap) = *pick(rng, &t.feat.pulses);
                r.layers[i].repeat = n;
                r.layers[i].g[REP] = unlog(gap, REPEAT.0, REPEAT.1);
            }
        }
        10 => {
            r.reverb = if r.reverb.is_some() { None } else { Some([0.4, 0.5, 0.2]) };
        }
        11 => match (unit(rng) * 2.0) as usize {
            0 => r.delay = if r.delay.is_some() { None } else { Some([0.5, 0.3, 0.2]) },
            _ => r.drive = if r.drive.is_some() { None } else { Some([0.4]) },
        },
        _ => r.layers[i] = fresh(rng),
    }
    r
}

#[derive(Debug, Clone)]
struct Scored {
    recipe: Recipe,
    loss: f64,
}

const PART_PRICE: f64 = 0.0035;

impl Scored {
    fn cost(&self) -> f64 {
        self.loss + PART_PRICE * self.recipe.parts() as f64
    }
}

/// Gradient counterpart of one CMA run: `sigma` picks how far to travel and
/// `steps` counts gradients (each costs two to three renders).
fn descend(t: &Target, r: &Recipe, sigma: f64, steps: usize, evals: &AtomicUsize) -> Scored {
    let schedule = if sigma >= 0.1 {
        Schedule { coarse: steps / 2, fine: steps / 2, polish: 0, lr: 0.05 }
    } else if sigma >= 0.06 {
        Schedule { coarse: 0, fine: steps, polish: 0, lr: 0.04 }
    } else {
        Schedule { coarse: 0, fine: steps / 2, polish: steps / 2, lr: 0.5 * sigma }
    };
    let twin = Twin { ctx: &t.ctx, sample_rate: t.audio.sample_rate, snap: true };
    let (recipe, found) = fit::refine(&twin, &t.loss, r, schedule);
    evals.fetch_add(found.steps, Ordering::Relaxed);
    let (before, loss) = (t.eval(r), t.eval(&recipe));
    if loss <= before { Scored { recipe, loss } } else { Scored { recipe: r.clone(), loss: before } }
}

/// How much work each stage does. Budgets are renders for CMA-ES, gradient
/// steps for the gradient engine.
struct Plan {
    starts: usize,
    screen: usize,
    template: usize,
    keep_templates: usize,
    settle: usize,
    pool: usize,
    generations: usize,
    jobs: usize,
    tries: usize,
    child: usize,
    /// Children per generation that get `settle` more work.
    promote: usize,
    finalists: usize,
    polish: usize,
    prune: usize,
    last: usize,
}

impl Plan {
    fn new(engine: Engine, effort: f64) -> Self {
        let b = |n: usize| ((n as f64 * effort) as usize).max(20);
        if engine == Engine::Gradient {
            // Short descents from many structures beat long ones from a few.
            let more = |n: f64| ((n * (effort / 0.25).sqrt()) as usize).max(8);
            return Plan {
                starts: if effort < 0.5 { 1 } else { 3 },
                screen: 8,
                template: 24,
                keep_templates: 16,
                settle: 40,
                pool: 10,
                generations: if effort <= 0.15 { (effort * 40.0) as usize } else { more(10.0) },
                jobs: 64,
                tries: 6,
                child: 10,
                promote: 16,
                finalists: 4,
                polish: more(60.0),
                prune: more(30.0),
                last: more(80.0),
            };
        }
        let step = |fast: usize, balanced: usize, full: usize| {
            if effort <= 0.15 {
                fast
            } else if effort < 0.5 {
                balanced
            } else {
                full
            }
        };
        Plan {
            starts: step(1, 2, 5),
            screen: step(6, 14, 14),
            template: b(260),
            keep_templates: step(12, 32, 32),
            settle: b(500),
            pool: step(8, 14, 14),
            generations: step(2, 4, 16),
            jobs: step(16, 36, 72),
            tries: step(4, 8, 8),
            child: b(260),
            promote: 0,
            finalists: step(4, 8, 8),
            polish: b(2200),
            prune: b(700),
            last: b(1500),
        }
    }
}

fn refine(t: &Target, e: Engine, r: &Recipe, sigma: f64, budget: usize, rng: &mut Rng, evals: &AtomicUsize) -> Scored {
    if e == Engine::Gradient {
        return descend(t, r, sigma, budget, evals);
    }
    let work = |v: &[f64]| {
        let mut c = r.clone();
        c.set_genes(v);
        t.eval(&c)
    };
    let (x, loss, n) = cma(work, &r.genes(), &r.gene_scales(), sigma, budget, rng);
    evals.fetch_add(n, Ordering::Relaxed);
    let mut recipe = r.clone();
    recipe.set_genes(&x);
    Scored { recipe, loss }
}

fn select(mut pool: Vec<Scored>, keep: usize, per_shape: usize) -> Vec<Scored> {
    pool.sort_by(|a, b| a.cost().total_cmp(&b.cost()));
    let shape = |r: &Recipe| {
        let mut k: Vec<String> = r.layers.iter().map(|l| format!("{:?}", l.kind)).collect();
        k.sort();
        k
    };
    let mut out: Vec<Scored> = Vec::new();
    for s in pool {
        if out.iter().filter(|o| shape(&o.recipe) == shape(&s.recipe)).count() < per_shape {
            out.push(s);
            if out.len() == keep {
                break;
            }
        }
    }
    out
}

/// Search effort multiplier: 0.1 = fast (~3-8s), 0.25 = balanced, 1.0 = full benchmark quality.
pub fn decompile(t: &Target, effort: f64, verbose: bool) -> Result<Decompiled, String> {
    decompile_with(t, Engine::CmaEs, effort, verbose)
}

/// `decompile` with a choice of optimiser.
pub fn decompile_with(t: &Target, engine: Engine, effort: f64, verbose: bool) -> Result<Decompiled, String> {
    let effort = effort.clamp(0.05, 3.0);
    let clock = std::time::Instant::now();
    let evals = AtomicUsize::new(0);
    let plan = Plan::new(engine, effort);
    let rng_for = |stage: u64, i: usize| Rng::new(stage * 1_000_003 + i as u64);
    let log = |stage: &str, best: &Scored| {
        if verbose {
            eprintln!(
                "  {:<10} {:6.1}s {:7} evals  loss {:.4}  {:?}",
                stage,
                clock.elapsed().as_secs_f64(),
                evals.load(Ordering::Relaxed),
                best.loss,
                best.recipe.layers.iter().map(|l| l.kind).collect::<Vec<_>>()
            );
        }
    };

    if verbose {
        eprintln!("  {}", t.describe());
    }

    // 1. Tournament: every template from several measured starting points.
    let mut bank = templates();
    if engine == Engine::Gradient {
        bank.extend(rich_templates());
    }
    let starts: Vec<usize> = (0..bank.len() * plan.starts).collect();
    let pool = par_map(&starts, |i, _| {
        let mut rng = rng_for(1, i);
        let mut r = bank[i % bank.len()].clone();
        let mut best = (f64::MAX, r.clone());
        for _ in 0..plan.screen {
            t.seed_recipe(&mut r, &mut rng);
            let v = t.eval(&r);
            if v < best.0 {
                best = (v, r.clone());
            }
        }
        evals.fetch_add(plan.screen, Ordering::Relaxed);
        refine(t, engine, &best.1, 0.14, plan.template, &mut rng, &evals)
    });
    let mut pool = select(pool, plan.keep_templates, 2);
    log("templates", &pool[0]);
    let polished = par_map(&pool, |i, s| refine(t, engine, &s.recipe, 0.06, plan.settle, &mut rng_for(2, i), &evals));
    pool.extend(polished);
    pool = select(pool, plan.pool, 2);
    log("refine", &pool[0]);

    // 2. Structural evolution: add / drop / swap parts, re-tune, keep winners.
    let mut stale = 0;
    for generation in 0..plan.generations {
        if stale == 4 {
            break;
        }
        let before = pool[0].cost();
        let jobs: Vec<usize> = (0..plan.jobs).collect();
        let kids = par_map(&jobs, |j, _| {
            let mut rng = rng_for(10 + generation as u64, j);
            let rank = unit(&mut rng);
            let parent = &pool[((rank * rank * pool.len() as f64) as usize).min(pool.len() - 1)].recipe;
            let mut best = (f64::MAX, parent.clone());
            for _ in 0..plan.tries {
                let m = mutate(t, parent, &mut rng);
                let v = t.eval(&m);
                if v < best.0 {
                    best = (v, m);
                }
            }
            evals.fetch_add(plan.tries, Ordering::Relaxed);
            refine(t, engine, &best.1, 0.07, plan.child, &mut rng, &evals)
        });
        // Successive halving: only promising children earn a real descent.
        let promising = if plan.promote > 0 { select(kids.clone(), plan.promote, 2) } else { Vec::new() };
        let grown = par_map(&promising, |j, s| {
            refine(t, engine, &s.recipe, 0.05, plan.settle, &mut rng_for(40 + generation as u64, j), &evals)
        });
        pool.extend(grown);
        pool.extend(kids);
        pool = select(pool, plan.pool, 2);
        stale = if pool[0].cost() < before - 0.003 { 0 } else { stale + 1 };
        if verbose {
            log("evolve", &pool[0]);
        }
    }

    // 3. Deep polish of the finalists.
    let finalists: Vec<Scored> = pool.into_iter().take(plan.finalists).collect();
    let jobs: Vec<(usize, f64)> = (0..finalists.len())
        .flat_map(|i| [(i, 0.03), (i, 0.08), (i, 0.15)])
        .collect();
    let mut pool = par_map(&jobs, |j, &(i, sigma)| {
        refine(t, engine, &finalists[i].recipe, sigma, plan.polish, &mut rng_for(50, j), &evals)
    });
    pool.extend(finalists);
    let mut best = select(pool, 1, 1).remove(0);
    log("polish", &best);

    // 4. Prune: delete any part whose removal barely changes what you hear.
    let mut pruned = 0;
    loop {
        let options = best.recipe.simplifications();
        if options.is_empty() {
            break;
        }
        let tried = par_map(&options, |j, r| {
            refine(t, engine, r, 0.04, plan.prune, &mut rng_for(60 + pruned as u64, j), &evals)
        });
        let next = tried.into_iter().min_by(|a, b| a.cost().total_cmp(&b.cost())).unwrap();
        if next.cost() > best.cost() {
            break;
        }
        pruned += 1;
        best = next;
    }
    let jobs: Vec<f64> = vec![0.01, 0.02, 0.04, 0.08];
    let mut last = par_map(&jobs, |j, &s| refine(t, engine, &best.recipe, s, plan.last, &mut rng_for(90, j), &evals));
    last.push(best);
    let mut best = select(last, 1, 1).remove(0);
    best.recipe.normalize_gains();
    log("prune", &best);

    // 5. Ship only what passes the same QA gate as the presets.
    let sr = t.audio.sample_rate;
    let mut code = t.ctx.emit(&best.recipe);
    let mut audio = render(&code, sr, &[])?;
    let centroid = |vars: &[(&str, &str)]| -> Result<f32, String> {
        Ok(Fingerprint::new(&render(&code, sr, vars)?).centroid_oct())
    };
    if centroid(&[("bright", "1.7")])? - centroid(&[])? < 0.12 {
        best.recipe.saturate = true;
        code = t.ctx.emit(&best.recipe);
    }
    if analysis::analyze(&audio).verdict != "pass" {
        best.recipe.fade = true;
        code = t.ctx.emit(&best.recipe);
        audio = render(&code, sr, &[])?;
    }
    check_limits(&code)?;
    let distance = distance(&t.print, &Fingerprint::new(&audio));
    Ok(Decompiled {
        code,
        audio,
        distance,
        evals: evals.into_inner(),
        pruned,
        seconds: clock.elapsed().as_secs_f64(),
    })
}
