//! Spectral losses with an exact gradient with respect to every audio sample.
//!
//! Reverse mode by hand. For a frame `a[n] w[n]` with spectrum `A[k]` and power
//! `P = |A|^2`, any scalar `L(P)` pulls back to the samples as
//!
//! ```text
//! dL/da[n] = w[n] * Re sum_k 2 (dL/dP[k]) A[k] e^{+2 pi i k n / N}
//! ```
//!
//! i.e. scale each bin, one inverse FFT, window, overlap-add: O(N log N) and
//! about the price of the forward pass. Everything between `P` and `L` is plain
//! chain rule on small grids, including the masking model of `decompile::score`.

use super::fft::Fft;
use crate::decompile::score::{self, FLOOR, OCTAVES, Plan, RES};
use std::sync::Arc;

/// Which terms to add up. All terms are level-invariant, like the judge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weights {
    /// Per-resolution weight (short, medium, long window) of the three
    /// spectral terms below.
    pub res: [f64; 3],
    /// `|| |C| - |T| ||_F / || |T| ||_F`.
    pub convergence: f64,
    /// Mean `|ln |C| - ln |T||` per bin.
    pub log_mag: f64,
    /// Masked, audibility-weighted dB error on log-frequency bands.
    pub band: f64,
    /// Wasserstein-1 distance along log-frequency (octaves), per frame. Keeps a
    /// useful pitch gradient when partials do not overlap at all.
    pub transport_freq: f64,
    /// Wasserstein-1 distance of the loudness envelope along time (seconds).
    pub transport_time: f64,
    pub envelope: f64,
    pub onset: f64,
    pub centroid: f64,
    pub tonality: f64,
    /// Rounding of every `|x|` around zero, in natural-log units.
    pub smooth: f64,
}

impl Weights {
    pub const NONE: Weights = Weights {
        res: [1.0; 3],
        convergence: 0.0,
        log_mag: 0.0,
        band: 0.0,
        transport_freq: 0.0,
        transport_time: 0.0,
        envelope: 0.0,
        onset: 0.0,
        centroid: 0.0,
        tonality: 0.0,
        smooth: 0.01,
    };

    /// The classic DDSP objective: multi-resolution convergence + log magnitude.
    pub fn mss() -> Self {
        Weights { convergence: 1.0 / 3.0, log_mag: 1.0 / 3.0, ..Self::NONE }
    }

    /// `score::distance(..).total` made differentiable. Stereo width
    /// is left out, and centroid / tonality cells are weighted by the target alone.
    pub fn judge() -> Self {
        Weights {
            band: 1.0 / 36.0,
            envelope: 0.6,
            onset: 0.3,
            centroid: 0.15,
            tonality: 0.015,
            ..Self::NONE
        }
    }

    /// First stage: transport pulls far-away partials and onsets together while
    /// short windows (wide main lobes) dominate the spectral error.
    pub fn coarse() -> Self {
        Weights {
            res: [1.5, 1.0, 0.5],
            transport_freq: 0.6,
            transport_time: 4.0,
            smooth: 0.1,
            ..Self::judge()
        }
    }
}

struct Res {
    fft: Fft,
    plan: Arc<Plan>,
    window: Vec<f64>,
    hop: usize,
    /// The shortest window decays its forward mask at half rate (see `score.rs`).
    shortest: bool,
    /// `sum_b W_b[k]`: how much bin `k` counts towards the total loudness.
    bin_weight: Vec<f64>,
    target: Grid,
}

/// Loudness-normalised power of one sound at one resolution.
#[derive(Default)]
struct Grid {
    frames: usize,
    /// `[frame * bins + bin]`
    pow: Vec<f64>,
    /// `[frame * bands + band]`
    band: Vec<f64>,
    mask: Vec<f64>,
    /// Which band cell produced each mask value, and its attenuation.
    mask_src: Vec<(u32, f64)>,
    total: f64,
}

/// Complex transforms of consecutive frame pairs; empty where silent.
type Spectra = Vec<(Vec<f64>, Vec<f64>)>;

/// Differentiable distance to one fixed target.
pub struct SpectralLoss {
    pub sample_rate: u32,
    pub len: usize,
    res: Vec<Res>,
}

/// `|u|` rounded over `d`, and its slope.
fn smooth_abs(u: f64, d: f64) -> (f64, f64) {
    let r = (u * u + d * d).sqrt();
    (r - d, if r > 0.0 { u / r } else { 0.0 })
}

/// Spectrum of one of the two real frames packed into a complex transform.
#[inline]
fn split(re: &[f64], im: &[f64], k: usize, j: usize, slot: usize) -> (f64, f64) {
    if slot == 0 {
        (0.5 * (re[k] + re[j]), 0.5 * (im[k] - im[j]))
    } else {
        (0.5 * (im[k] + im[j]), 0.5 * (re[j] - re[k]))
    }
}

impl Res {
    fn bins(&self) -> usize {
        self.fft.n / 2
    }

    fn bands(&self) -> usize {
        self.plan.bands.len()
    }

    /// Overlap of frame `t` with a signal of `len` samples: `(first signal
    /// sample, range inside the window)`.
    fn overlap(&self, t: usize, len: usize) -> (usize, std::ops::Range<usize>) {
        let n = self.fft.n;
        let start = (t * self.hop) as isize - (n / 2) as isize;
        let lo = (-start).clamp(0, n as isize);
        let hi = (len as isize - start).clamp(lo, n as isize);
        (((start + lo) as usize).min(len), lo as usize..hi as usize)
    }

    fn analyse(&self, x: &[f64], mut spectra: Option<&mut Spectra>) -> Grid {
        let (n, bins, bands) = (self.fft.n, self.bins(), self.bands());
        let frames = x.len().div_ceil(self.hop) + 1;
        let mut pow = vec![0.0; frames * bins];
        let mut band = vec![0.0; frames * bands];
        let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
        for pair in (0..frames).step_by(2) {
            let mut silent = true;
            for (slot, dst) in [&mut re, &mut im].into_iter().enumerate() {
                dst.fill(0.0);
                let (at, r) = self.overlap(pair + slot, x.len());
                if pair + slot < frames {
                    let src = &x[at..at + r.len()];
                    for ((d, s), w) in dst[r.clone()].iter_mut().zip(src).zip(&self.window[r]) {
                        *d = s * w;
                        silent &= *s == 0.0;
                    }
                }
            }
            if silent {
                if let Some(s) = &mut spectra {
                    s.push((Vec::new(), Vec::new()));
                }
                continue;
            }
            self.fft.forward(&mut re, &mut im);
            for slot in 0..2.min(frames - pair) {
                let t = pair + slot;
                let row = &mut pow[t * bins..(t + 1) * bins];
                for (k, p) in row.iter_mut().enumerate().skip(1) {
                    let (fr, fi) = split(&re, &im, k, n - k, slot);
                    *p = fr * fr + fi * fi;
                }
                for (out, (first, w)) in band[t * bands..].iter_mut().zip(&self.plan.bands) {
                    *out = w.iter().zip(&row[*first..]).map(|(w, p)| *w as f64 * p).sum();
                }
            }
            if let Some(s) = &mut spectra {
                s.push((re.clone(), im.clone()));
            }
        }
        let total = band.iter().sum::<f64>().max(1e-20);
        pow.iter_mut().chain(&mut band).for_each(|v| *v /= total);
        let (mask, mask_src) = self.mask(&band, frames);
        Grid { frames, pow, band, mask, mask_src, total }
    }

    /// `score.rs` masking, remembering which cell each threshold came from so
    /// the gradient can flow through it.
    fn mask(&self, band: &[f64], frames: usize) -> (Vec<f64>, Vec<(u32, f64)>) {
        let p = &self.plan;
        let nb = self.bands();
        let time = if self.shortest { (p.mask_time as f64).sqrt() } else { p.mask_time as f64 };
        let offset = 10f64.powf(-1.8);
        let mut m = vec![0.0; frames * nb];
        let mut src = vec![(0u32, 0.0); frames * nb];
        // Raise cell `i` to `c` times cell `j` if that masks more.
        let spread = |m: &mut [f64], src: &mut [(u32, f64)], i: usize, j: usize, c: f64| {
            if m[j] * c > m[i] {
                m[i] = m[j] * c;
                src[i] = (src[j].0, src[j].1 * c);
            }
        };
        for t in 0..frames {
            for i in t * nb..(t + 1) * nb {
                m[i] = band[i] * offset;
                src[i] = (i as u32, offset);
                if t > 0 {
                    spread(&mut m, &mut src, i, i - nb, time);
                }
            }
            for k in 1..nb {
                spread(&mut m, &mut src, t * nb + k, t * nb + k - 1, p.mask_up[k] as f64);
            }
            for k in (0..nb - 1).rev() {
                spread(&mut m, &mut src, t * nb + k, t * nb + k + 1, p.mask_down[k] as f64);
            }
        }
        (m, src)
    }

    /// Masked dB error; accumulates `scale * d/d band` into `g`.
    fn band_error(&self, c: &Grid, smooth: f64, scale: f64, g: Option<&mut [f64]>) -> f64 {
        const DB: f64 = 4.343;
        let t = &self.target;
        let nb = self.bands();
        let peak = t.band.iter().copied().fold(0.0, f64::max).max(1e-20);
        let floor = peak * FLOOR as f64;
        let at = |p: &[f64], i: usize| p.get(i).copied().unwrap_or(0.0);
        let blur = |p: &[f64], i: usize| {
            let before = if i >= nb { at(p, i - nb) } else { 0.0 };
            0.25 * before + 0.5 * at(p, i) + 0.25 * at(p, i + nb)
        };
        let cells = t.band.len().max(c.band.len());
        let (mut err, mut weight) = (0.0, 0.0);
        // Partials of (err, weight) with respect to each blurred candidate cell
        // and, separately, with respect to its masking threshold.
        let mut dy = vec![(0.0, 0.0); if g.is_some() { cells } else { 0 }];
        let mut dh = dy.clone();
        for i in 0..cells {
            let (ma, mb) = (at(&t.mask, i), at(&c.mask, i));
            let hidden = ma.max(mb).max(floor);
            let (x, y) = (blur(&t.band, i) + hidden, blur(&c.band, i) + hidden);
            let m = x.max(y);
            if m < floor * 2.0 {
                continue;
            }
            let w = (m / peak).sqrt().sqrt();
            let (a, s) = smooth_abs((x / y).ln(), smooth);
            err += w * DB * a;
            weight += w;
            if !dy.is_empty() {
                let (wx, wy) = if y >= x { (0.0, 0.25 * w / y) } else { (0.25 * w / x, 0.0) };
                let ny = DB * (wy * a - w * s / y);
                dy[i] = (ny, wy);
                if mb >= ma && mb >= floor {
                    dh[i] = (ny + DB * (wx * a + w * s / x), wx + wy);
                }
            }
        }
        let weight = weight.max(1e-12);
        let mean = err / weight;
        if let Some(g) = g {
            let pull = |d: (f64, f64)| scale * (d.0 - mean * d.1) / weight;
            for i in 0..cells {
                let q = pull(dy[i]);
                if q != 0.0 {
                    for (j, c) in [(i.checked_sub(nb), 0.25), (Some(i), 0.5), (Some(i + nb), 0.25)] {
                        if let Some(g) = j.and_then(|j| g.get_mut(j)) {
                            *g += c * q;
                        }
                    }
                }
                let h = pull(dh[i]);
                if h != 0.0 && i < c.mask_src.len() {
                    let (src, coef) = c.mask_src[i];
                    g[src as usize] += h * coef;
                }
            }
        }
        mean
    }

    /// Spectral convergence and mean log-magnitude error over bins.
    fn bin_error(&self, c: &Grid, w: &Weights, scale: f64, g: Option<&mut [f64]>) -> f64 {
        let t = &self.target;
        let n = t.pow.len().max(c.pow.len());
        let peak = t.pow.iter().copied().fold(0.0, f64::max).max(1e-30);
        let floor = peak * 1e-7;
        let mag = |p: &[f64], i: usize| (p.get(i).copied().unwrap_or(0.0) + floor).sqrt();
        let (mut diff, mut norm, mut logs) = (0.0, 0.0, 0.0);
        for i in 0..n {
            let (a, b) = (mag(&t.pow, i), mag(&c.pow, i));
            diff += (b - a) * (b - a);
            norm += a * a;
            if w.log_mag != 0.0 {
                logs += smooth_abs((b / a).ln(), w.smooth).0;
            }
        }
        let (diff, norm) = (diff.sqrt().max(1e-12), norm.sqrt().max(1e-12));
        if let Some(g) = g {
            let sc = scale * w.convergence / (diff * norm);
            let lm = scale * w.log_mag / n as f64;
            for (i, g) in g.iter_mut().enumerate() {
                let (a, b) = (mag(&t.pow, i), mag(&c.pow, i));
                let mut d = sc * (b - a);
                if lm != 0.0 {
                    d += lm * smooth_abs((b / a).ln(), w.smooth).1 / b;
                }
                *g += d * 0.5 / b;
            }
        }
        w.convergence * diff / norm + w.log_mag * logs / n as f64
    }

    /// Chain grid gradients through loudness normalisation, `P = |A|^2`, the
    /// STFT, and overlap-add into `out`.
    fn backward(&self, c: &Grid, spectra: &Spectra, g_bin: &mut [f64], g_band: &[f64], out: &mut [f64]) {
        let (n, bins, bands) = (self.fft.n, self.bins(), self.bands());
        for (row, gb) in g_bin.chunks_exact_mut(bins).zip(g_band.chunks_exact(bands)) {
            for ((first, w), g) in self.plan.bands.iter().zip(gb) {
                if *g != 0.0 {
                    row[*first..].iter_mut().zip(w).for_each(|(r, w)| *r += g * *w as f64);
                }
            }
        }
        // p = P / S with S = sum P * bin_weight.
        let k: f64 = g_bin.iter().zip(&c.pow).map(|(g, p)| g * p).sum();
        let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
        for (j, (zr, zi)) in spectra.iter().enumerate() {
            if zr.is_empty() {
                continue;
            }
            re.fill(0.0);
            im.fill(0.0);
            for slot in 0..2.min(c.frames - 2 * j) {
                let t = 2 * j + slot;
                let row = &g_bin[t * bins..(t + 1) * bins];
                for b in 1..bins {
                    let q = (row[b] - k * self.bin_weight[b]) / c.total;
                    let (fr, fi) = split(zr, zi, b, n - b, slot);
                    // Hermitian halves of 2qA, the second frame on the imaginary rail.
                    let (hr, hi) = (q * fr, q * fi);
                    if slot == 0 {
                        re[b] += hr;
                        im[b] += hi;
                        re[n - b] += hr;
                        im[n - b] -= hi;
                    } else {
                        re[b] -= hi;
                        im[b] += hr;
                        re[n - b] += hi;
                        im[n - b] += hr;
                    }
                }
            }
            self.fft.inverse(&mut re, &mut im);
            for (slot, src) in [&re, &im].into_iter().enumerate() {
                let (at, r) = self.overlap(2 * j + slot, out.len());
                let dst = out[at..].iter_mut();
                for ((d, s), w) in dst.zip(&src[r.clone()]).zip(&self.window[r]) {
                    *d += s * w;
                }
            }
        }
    }
}

/// Wasserstein-1 between `t^e` and `c^e`, each normalised to unit mass, on a
/// grid with spacing `step`. Accumulates `scale * d/dc` into `g`.
fn transport(t: &[f64], c: &[f64], e: f64, step: f64, scale: f64, g: Option<&mut [f64]>) -> f64 {
    let n = t.len().max(c.len());
    let peak = t.iter().copied().fold(0.0, f64::max).max(1e-30);
    let eps = 1e-6 * peak;
    let mass = |p: &[f64], i: usize| (p.get(i).copied().unwrap_or(0.0) + eps).powf(e);
    let (st, sc) = (0..n).fold((0.0, 0.0), |s, i| (s.0 + mass(t, i), s.1 + mass(c, i)));
    let (mut gap, mut value) = (0.0, 0.0);
    let mut slope = vec![0.0; n];
    for (i, s) in slope.iter_mut().enumerate() {
        gap += mass(c, i) / sc - mass(t, i) / st;
        let (a, d) = smooth_abs(gap, 1e-3);
        value += a * step;
        *s = d * step;
    }
    if let Some(g) = g {
        for i in (0..n - 1).rev() {
            slope[i] += slope[i + 1];
        }
        let mean: f64 = (0..n).map(|i| slope[i] * mass(c, i)).sum::<f64>() / sc;
        for ((g, s), c) in g.iter_mut().zip(&slope).zip(c) {
            *g += scale * (s - mean) / sc * e * (c + eps).powf(e - 1.0);
        }
    }
    value
}

impl SpectralLoss {
    pub fn new(target: &[f64], sample_rate: u32) -> Self {
        let sample_rate = sample_rate.max(8_000);
        let res = (0..RES.len())
            .map(|r| {
                let plan = score::plan(sample_rate, r);
                let n = plan.n;
                let mut bin_weight = vec![0.0; n / 2];
                for (first, w) in &plan.bands {
                    bin_weight[*first..].iter_mut().zip(w).for_each(|(b, w)| *b += *w as f64);
                }
                let window = (0..n)
                    .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * (i as f64 + 0.5) / n as f64).cos())
                    .collect();
                let mut res = Res {
                    fft: Fft::new(n),
                    hop: (n * RES[r].1 / RES[r].0).max(1),
                    shortest: r == 0,
                    window,
                    bin_weight,
                    plan,
                    target: Grid::default(),
                };
                res.target = res.analyse(target, None);
                res
            })
            .collect();
        SpectralLoss { sample_rate, len: target.len(), res }
    }

    pub fn value(&self, x: &[f64], w: &Weights) -> f64 {
        self.run(x, w, None)
    }

    /// Loss and its exact gradient `dL/dx[t]`.
    pub fn value_and_grad(&self, x: &[f64], w: &Weights) -> (f64, Vec<f64>) {
        let mut g = vec![0.0; x.len()];
        let v = self.run(x, w, Some(&mut g));
        (v, g)
    }

    fn run(&self, x: &[f64], w: &Weights, mut grad: Option<&mut [f64]>) -> f64 {
        let want = grad.is_some();
        let mut total = 0.0;
        for (r, res) in self.res.iter().enumerate() {
            let mut spectra = Vec::new();
            let c = res.analyse(x, want.then_some(&mut spectra));
            let mut g_bin = vec![0.0; if want { c.pow.len() } else { 0 }];
            let mut g_band = vec![0.0; if want { c.band.len() } else { 0 }];
            let rw = w.res[r];
            if w.band * rw != 0.0 {
                let s = w.band * rw;
                total += s * res.band_error(&c, w.smooth, s, want.then_some(&mut g_band[..]));
            }
            if (w.convergence != 0.0 || w.log_mag != 0.0) && rw != 0.0 {
                total += rw * res.bin_error(&c, w, rw, want.then_some(&mut g_bin[..]));
            }
            if r > 0 && w.transport_freq != 0.0 {
                total += transport_freq(res, &c, 0.5 * w.transport_freq, want.then_some(&mut g_band[..]));
            }
            if r == 0 {
                total += envelope_terms(res, &c, w, want.then_some(&mut g_band[..]));
                if w.onset != 0.0 {
                    total += onset(res, &c, w, want.then_some(&mut g_band[..]));
                }
            }
            if r == 1 && w.centroid != 0.0 {
                total += centroid(res, &c, w, want.then_some(&mut g_band[..]));
            }
            if r == 2 && w.tonality != 0.0 {
                total += tonality(res, &c, w, want.then_some(&mut g_bin[..]));
            }
            if let Some(out) = grad.as_deref_mut() {
                res.backward(&c, &spectra, &mut g_bin, &g_band, out);
            }
        }
        total
    }
}

fn transport_freq(res: &Res, c: &Grid, scale: f64, mut g: Option<&mut [f64]>) -> f64 {
    let (t, nb) = (&res.target, res.bands());
    let step = (res.plan.centers[nb - 1] - res.plan.centers[0]) as f64 / (nb - 1) as f64;
    let loud: Vec<f64> = t.band.chunks_exact(nb).map(|r| r.iter().sum::<f64>().powf(0.3)).collect();
    let sum: f64 = loud.iter().sum::<f64>().max(1e-20);
    let mut v = 0.0;
    for (i, l) in loud.iter().enumerate().take(c.frames) {
        let row = i * nb..(i + 1) * nb;
        let s = scale * l / sum;
        let g = g.as_deref_mut().map(|g| &mut g[row.clone()]);
        v += s * transport(&t.band[row.clone()], &c.band[row], 0.5, step, s, g);
    }
    v
}

/// Envelope correlation and envelope transport.
fn envelope_terms(res: &Res, c: &Grid, w: &Weights, g: Option<&mut [f64]>) -> f64 {
    let nb = res.bands();
    let env = |p: &Grid| -> Vec<f64> { p.band.chunks_exact(nb).map(|r| r.iter().sum()).collect() };
    let (ea, eb) = (env(&res.target), env(c));
    let mut total = 0.0;
    let mut d_env = vec![0.0; eb.len()];
    if w.envelope != 0.0 {
        let eps = 1e-7 * ea.iter().copied().fold(0.0, f64::max);
        let at = |e: &[f64], i: usize| e.get(i).map_or(0.0, |v| (v + eps).powf(0.3));
        let (mut ab, mut aa, mut bb) = (0.0, 1e-12, 1e-12);
        for i in 0..ea.len().max(eb.len()) {
            let (x, y) = (at(&ea, i), at(&eb, i));
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        let cos = ab / (aa * bb).sqrt();
        total += w.envelope * (1.0 - cos);
        for (i, d) in d_env.iter_mut().enumerate() {
            let y = at(&eb, i);
            let dcos = at(&ea, i) / (aa * bb).sqrt() - cos * y / bb;
            *d -= w.envelope * dcos * 0.3 * y / (eb[i] + eps);
        }
    }
    if w.transport_time != 0.0 {
        let step = res.hop as f64 / res.plan.sr as f64;
        total += w.transport_time * transport(&ea, &eb, 0.5, step, w.transport_time, Some(&mut d_env));
    }
    if let Some(g) = g {
        for (row, d) in g.chunks_exact_mut(nb).zip(&d_env) {
            row.iter_mut().for_each(|v| *v += d);
        }
    }
    total
}

/// Five-tap blur: the ear fuses onsets closer than about 6 ms. Self-adjoint.
fn fuse(x: &[f64]) -> Vec<f64> {
    const KERNEL: [f64; 5] = [0.1, 0.2, 0.4, 0.2, 0.1];
    (0..x.len())
        .map(|i| (0..5).filter_map(|j| Some(KERNEL[j] * x.get((i + j).checked_sub(2)?)?)).sum())
        .collect()
}

/// Spectral-flux difference: smeared, late, missing and extra transients.
fn onset(res: &Res, c: &Grid, w: &Weights, g: Option<&mut [f64]>) -> f64 {
    let (t, nb) = (&res.target, res.bands());
    let floor = 1e-4 * t.band.iter().copied().fold(0.0, f64::max).max(1e-20);
    let lift = |p: &[f64], i: usize| (p[i] + floor).powf(0.25);
    let quiet = floor.powf(0.25);
    let before = |p: &[f64], i: usize| if i >= nb { lift(p, i - nb) } else { quiet };
    let flux = |p: &Grid| -> Vec<f64> {
        let raw: Vec<f64> = (0..p.frames)
            .map(|t| (t * nb..(t + 1) * nb).map(|i| (lift(&p.band, i) - before(&p.band, i)).max(0.0)).sum())
            .collect();
        fuse(&raw)
    };
    let (fa, fb) = (flux(t), flux(c));
    let at = |f: &[f64], i: usize| f.get(i).copied().unwrap_or(0.0);
    let soft = w.smooth * 0.25 * fa.iter().copied().fold(1e-9, f64::max);
    let (mut diff, mut sum) = (0.0, 1e-9);
    for i in 0..fa.len().max(fb.len()) {
        diff += smooth_abs(at(&fb, i) - at(&fa, i), soft).0;
        sum += at(&fa, i) + at(&fb, i);
    }
    if let Some(g) = g {
        let slope: Vec<f64> = (0..fb.len())
            .map(|i| w.onset * (smooth_abs(fb[i] - at(&fa, i), soft).1 - diff / sum) / sum)
            .collect();
        for (t, d) in fuse(&slope).into_iter().enumerate() {
            for i in t * nb..(t + 1) * nb {
                if lift(&c.band, i) > before(&c.band, i) {
                    g[i] += d * 0.25 * (c.band[i] + floor).powf(-0.75);
                    if i >= nb {
                        g[i - nb] -= d * 0.25 * (c.band[i - nb] + floor).powf(-0.75);
                    }
                }
            }
        }
    }
    w.onset * diff / sum
}

/// Spectral-centroid trajectory error in octaves, weighted by target loudness.
fn centroid(res: &Res, c: &Grid, w: &Weights, mut g: Option<&mut [f64]>) -> f64 {
    let (t, nb) = (&res.target, res.bands());
    let centers = &res.plan.centers;
    let track = |row: &[f64]| {
        let (mut num, mut den, mut e) = (0.0, 1e-12, 0.0);
        for (v, oct) in row.iter().zip(centers) {
            num += v.sqrt() * *oct as f64;
            den += v.sqrt();
            e += v;
        }
        (num / den, den, e)
    };
    let rows: Vec<_> = t
        .band
        .chunks_exact(nb)
        .zip(c.band.chunks_exact(nb))
        .map(|(a, b)| {
            let ((ca, _, ea), (cb, den, eb)) = (track(a), track(b));
            let audible = ea > 1e-7 && eb > 1e-7 && (ca - cb).abs() < 2.0;
            (if audible { ea.powf(0.3) } else { 0.0 }, cb - ca, cb, den)
        })
        .collect();
    let sum: f64 = rows.iter().map(|r| r.0).sum::<f64>().max(1e-9);
    let mut v = 0.0;
    for (i, &(l, gap, cb, den)) in rows.iter().enumerate().filter(|(_, r)| r.0 > 0.0) {
        let (a, s) = smooth_abs(gap, w.smooth);
        v += w.centroid * l * a / sum;
        if let Some(g) = g.as_deref_mut() {
            for k in 0..nb {
                let root = c.band[i * nb + k].sqrt().max(1e-9);
                g[i * nb + k] += w.centroid * l * s / sum * (centers[k] as f64 - cb) / den * 0.5 / root;
            }
        }
    }
    v
}

/// Per-octave log-flatness (tone vs. noise) at the longest window.
fn tonality(res: &Res, c: &Grid, w: &Weights, mut g: Option<&mut [f64]>) -> f64 {
    let (t, bins) = (&res.target, res.bins());
    const DB: f64 = 3.0103 / std::f64::consts::LN_2;
    const EPS: f64 = 3e-4;
    let mean = |s: &[f64]| s.iter().sum::<f64>() / s.len() as f64;
    let flat = |s: &[f64], mean: f64| DB * s.iter().map(|v| (v / mean + EPS).ln()).sum::<f64>() / s.len() as f64;
    let mut cells = Vec::new();
    let mut sum = 1e-9;
    for i in 0..t.frames.min(c.frames) {
        for (o, &(lo, up)) in res.plan.octaves.iter().enumerate() {
            if up <= lo + 4 || o >= OCTAVES {
                continue;
            }
            let range = i * bins + lo..i * bins + up;
            let (a, b) = (&t.pow[range.clone()], &c.pow[range.clone()]);
            let (ma, mb) = (mean(a), mean(b));
            if ma <= 1e-14 || mb <= 1e-14 {
                continue;
            }
            let ear = score::ear_weight(80.0 * 2f32.powi(o as i32)) as f64;
            let weight = (ma * a.len() as f64 * ear).powf(0.4);
            sum += weight;
            cells.push((range, weight, flat(b, mb) - flat(a, ma), mb));
        }
    }
    let mut v = 0.0;
    for (range, weight, gap, mean) in cells {
        let (a, s) = smooth_abs(gap, w.smooth * 4.343);
        v += w.tonality * weight * a / sum;
        if let Some(g) = g.as_deref_mut() {
            let b = &c.pow[range.clone()];
            let n = b.len() as f64;
            let common = b.iter().map(|v| v / mean / (v / mean + EPS)).sum::<f64>() / n;
            let k = w.tonality * weight * s / sum * DB / n / mean;
            for (g, v) in g[range].iter_mut().zip(b) {
                *g += k * (1.0 / (v / mean + EPS) - common);
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Rng;

    fn sound(f: f64, noise: f64, seed: u64) -> Vec<f64> {
        let mut rng = Rng::new(seed);
        (0..5000)
            .map(|i| {
                let t = i as f64 / 44_100.0;
                let e = (-t * 30.0).exp() * (t * 800.0).min(1.0);
                e * ((std::f64::consts::TAU * f * t).sin() + noise * rng.next_bipolar())
            })
            .collect()
    }

    /// Directional derivative against central differences for every term alone.
    #[test]
    fn sample_gradient_matches_finite_differences() {
        let loss = SpectralLoss::new(&sound(700.0, 0.3, 1), 44_100);
        let x = sound(930.0, 0.5, 2);
        let dir = sound(1500.0, 1.0, 3);
        let none = Weights { smooth: 0.05, ..Weights::NONE };
        let cases = [
            ("convergence", Weights { convergence: 1.0, ..none }),
            ("log_mag", Weights { log_mag: 1.0, ..none }),
            ("band", Weights { band: 1.0, ..none }),
            ("transport_freq", Weights { transport_freq: 1.0, ..none }),
            ("transport_time", Weights { transport_time: 1.0, ..none }),
            ("envelope", Weights { envelope: 1.0, ..none }),
            ("onset", Weights { onset: 1.0, ..none }),
            ("centroid", Weights { centroid: 1.0, ..none }),
            ("tonality", Weights { tonality: 1.0, ..none }),
            ("judge", Weights::judge()),
            ("coarse", Weights::coarse()),
        ];
        for (name, w) in cases {
            let (v, g) = loss.value_and_grad(&x, &w);
            assert!((v - loss.value(&x, &w)).abs() < 1e-12, "{name}");
            let h = 1e-6;
            let at = |s: f64| loss.value(&x.iter().zip(&dir).map(|(a, d)| a + s * d).collect::<Vec<_>>(), &w);
            let want = (at(h) - at(-h)) / (2.0 * h);
            let got: f64 = g.iter().zip(&dir).map(|(a, b)| a * b).sum();
            assert!((got - want).abs() < 1e-4 * want.abs().max(1e-3), "{name}: {got} vs {want}");
        }
    }

    #[test]
    fn level_does_not_matter_and_identity_is_zero() {
        let x = sound(700.0, 0.3, 1);
        let loss = SpectralLoss::new(&x, 44_100);
        let quiet: Vec<f64> = x.iter().map(|v| v * 0.1).collect();
        for w in [Weights::judge(), Weights::mss(), Weights::coarse()] {
            assert!(loss.value(&x, &w).abs() < 1e-6, "{:?}", loss.value(&x, &w));
            assert!(loss.value(&quiet, &w).abs() < 1e-6);
        }
    }

    /// The differentiable judge must be the judge, not something like it.
    #[test]
    fn smooth_judge_tracks_the_real_one() {
        use crate::decompile::score::{Fingerprint, distance};
        use crate::dsp::AudioBuffer;
        let buf = |x: &[f64]| AudioBuffer::from_mono(44_100, x.iter().map(|v| *v as f32).collect());
        let t = sound(700.0, 0.3, 1);
        let loss = SpectralLoss::new(&t, 44_100);
        let w = Weights { smooth: 1e-5, ..Weights::judge() };
        for c in [sound(930.0, 0.5, 2), sound(705.0, 0.1, 4), sound(200.0, 2.0, 5)] {
            let want = distance(&Fingerprint::new(&buf(&t)), &Fingerprint::new(&buf(&c))).total as f64;
            let got = loss.value(&c, &w);
            assert!((got - want).abs() < 0.1 * want, "{got} vs {want}");
        }
    }
}
