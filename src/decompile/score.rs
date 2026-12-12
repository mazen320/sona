//! Perceptual distance between two short sounds (0 = identical, lower is better).
//!
//! * multi-resolution STFT log-magnitude error on triangular log-frequency bands,
//!   weighted by audibility so both missing and spurious energy cost something;
//!   simultaneous and forward masking hide errors the ear would not notice
//! * onset / spectral-flux error, so a smeared or late transient is punished
//! * loudness-envelope correlation
//! * spectral-centroid trajectory error in octaves
//! * per-octave tonality (noise vs. tone), which averaged magnitudes cannot see
//! * small stereo-width term
//!
//! Both signals are loudness-aligned first: a quiet copy is still the same sound.

use crate::dsp::AudioBuffer;
use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::Arc;

/// (window, hop, bands) at 44.1 kHz.
pub(crate) const RES: [(usize, usize, usize); 3] = [(256, 128, 18), (1024, 256, 48), (4096, 1024, 116)];
const F_LO: f32 = 35.0;
const F_HI: f32 = 18_000.0;
/// Dynamic range considered audible below the loudest target cell.
pub(crate) const FLOOR: f32 = 1e-5;
pub(crate) const OCTAVES: usize = 9;

pub(crate) struct Plan {
    pub(crate) n: usize,
    pub(crate) sr: f32,
    window: Vec<f32>,
    /// Per butterfly stage, contiguous cos/sin tables so the loops vectorise.
    twiddle: Vec<(Vec<f32>, Vec<f32>)>,
    rev: Vec<u32>,
    /// Per band: first bin and triangular weights (including ear weighting).
    pub(crate) bands: Vec<(usize, Vec<f32>)>,
    pub(crate) centers: Vec<f32>,
    /// Masking lost from band k-1 to k (upward) and from k+1 to k (downward).
    pub(crate) mask_up: Vec<f32>,
    pub(crate) mask_down: Vec<f32>,
    /// Forward masking kept from one frame to the next.
    pub(crate) mask_time: f32,
    /// Bin ranges of octave regions, used for tonality at the longest window.
    pub(crate) octaves: Vec<(usize, usize)>,
}

pub(crate) fn ear_weight(hz: f32) -> f32 {
    // A-weighting at 40% strength: quiet-ear contour without deleting sub bass.
    let f2 = hz * hz;
    let ra = 12194f32.powi(2) * f2 * f2
        / ((f2 + 20.6f32.powi(2))
            * ((f2 + 107.7f32.powi(2)) * (f2 + 737.9f32.powi(2))).sqrt()
            * (f2 + 12194f32.powi(2)));
    (ra * 1.2589).max(1e-4).powf(2.0 * 0.4)
}

impl Plan {
    fn new(n: usize, band_count: usize, sr: f32) -> Self {
        let bits = n.trailing_zeros();
        let hz = sr / n as f32;
        let hi = F_HI.min(sr * 0.47);
        let edge = |i: f32| F_LO * (hi / F_LO).powf(i / (band_count + 1) as f32);
        let mut bands = Vec::new();
        let mut centers = Vec::new();
        for b in 0..band_count {
            let c = edge(b as f32 + 1.0);
            let lo = edge(b as f32).min(c - 1.2 * hz);
            let up = edge(b as f32 + 2.0).max(c + 1.2 * hz);
            let first = (lo / hz).ceil().max(1.0) as usize;
            let last = ((up / hz).floor() as usize).min(n / 2 - 1);
            let w = ear_weight(c);
            let weights = (first..=last)
                .map(|k| {
                    let f = k as f32 * hz;
                    let t = if f <= c { (f - lo) / (c - lo) } else { (up - f) / (up - c) };
                    t.max(0.0) * w
                })
                .collect();
            bands.push((first, weights));
            centers.push(c.log2());
        }
        // Loud sounds hide quieter ones nearby: roughly -10 dB per Bark towards
        // higher frequencies, -25 dB per Bark towards lower ones.
        let bark = |oct: f32| {
            let f = 2f32.powf(oct);
            13.0 * (0.00076 * f).atan() + 3.5 * (f / 7500.0).powi(2).atan()
        };
        let slope = |i: usize, db: f32| 10f32.powf(-db * (bark(centers[i + 1]) - bark(centers[i])) / 10.0);
        let mask_up = (0..band_count).map(|k| if k == 0 { 0.0 } else { slope(k - 1, 10.0) }).collect();
        let mask_down = (0..band_count).map(|k| if k + 1 == band_count { 0.0 } else { slope(k, 25.0) }).collect();
        let octaves = (0..OCTAVES)
            .map(|o| {
                let lo = ((70.0 * 2f32.powi(o as i32)) / hz) as usize;
                let up = ((140.0 * 2f32.powi(o as i32)) / hz) as usize;
                (lo.max(1).min(n / 2), up.min(n / 2))
            })
            .collect();
        Plan {
            n,
            sr,
            window: (0..n)
                .map(|i| 0.5 - 0.5 * (2.0 * PI * (i as f32 + 0.5) / n as f32).cos())
                .collect(),
            twiddle: (0..bits)
                .map(|stage| {
                    let half = 1usize << stage;
                    (0..half)
                        .map(|k| {
                            let a = -std::f64::consts::PI * k as f64 / half as f64;
                            (a.cos() as f32, a.sin() as f32)
                        })
                        .unzip()
                })
                .collect(),
            rev: (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect(),
            bands,
            centers,
            mask_up,
            mask_down,
            mask_time: 0.5f32.powf(n as f32 / 4.0 / sr / 0.005),
            octaves,
        }
    }

    fn fft(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        for i in 0..n {
            let j = self.rev[i] as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        for (stage, (cos, sin)) in self.twiddle.iter().enumerate() {
            let half = 1usize << stage;
            for (r, i) in re.chunks_exact_mut(2 * half).zip(im.chunks_exact_mut(2 * half)) {
                let (ra, rb) = r.split_at_mut(half);
                let (ia, ib) = i.split_at_mut(half);
                let (ia, ib, c, s) = (&mut ia[..half], &mut ib[..half], &cos[..half], &sin[..half]);
                let (ra, rb) = (&mut ra[..half], &mut rb[..half]);
                for k in 0..half {
                    let tr = rb[k] * c[k] - ib[k] * s[k];
                    let ti = rb[k] * s[k] + ib[k] * c[k];
                    rb[k] = ra[k] - tr;
                    ib[k] = ia[k] - ti;
                    ra[k] += tr;
                    ia[k] += ti;
                }
            }
        }
    }
}

/// log2 good to ~0.01, from the float's own exponent; enough for a flatness mean.
fn fast_log2(v: f32) -> f32 {
    let bits = v.to_bits();
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    (bits >> 23) as i32 as f32 - 128.0 + (2.0 - m * (1.0 / 3.0)) * m - 2.0 / 3.0
}

type PlanKey = (u32, usize);
thread_local! {
    static PLANS: RefCell<HashMap<PlanKey, Arc<Plan>>> = RefCell::new(HashMap::new());
}

pub(crate) fn plan(sr: u32, r: usize) -> Arc<Plan> {
    PLANS.with(|p| {
        p.borrow_mut()
            .entry((sr, r))
            .or_insert_with(|| {
                let scale = (sr as f32 / 44_100.0).log2().round() as i32;
                let n = ((RES[r].0 as f32 * 2f32.powi(scale)) as usize).clamp(64, 16_384);
                Arc::new(Plan::new(n, RES[r].2, sr as f32))
            })
            .clone()
    })
}

/// Everything the distance needs to know about one sound.
pub struct Fingerprint {
    sr: u32,
    /// `[resolution][frame][band]` ear-weighted power, normalised to unit loudness.
    grids: [Vec<Vec<f32>>; 3],
    /// Level below which each cell is hidden by louder neighbours.
    masks: [Vec<Vec<f32>>; 3],
    /// `[frame][octave]` = (power, log-flatness in dB).
    tonality: Vec<[(f32, f32); OCTAVES]>,
    width: f32,
}

impl Fingerprint {
    pub fn new(buf: &AudioBuffer) -> Self {
        let x = buf.mono_mix();
        let mut tonality = Vec::new();
        let mut grids: [Vec<Vec<f32>>; 3] = Default::default();
        for (r, grid) in grids.iter_mut().enumerate() {
            let p = plan(buf.sample_rate.max(8_000), r);
            let hop = (p.n * RES[r].1 / RES[r].0).max(1);
            let frames = x.len().div_ceil(hop) + 1;
            let (mut re, mut im) = (vec![0.0f32; p.n], vec![0.0f32; p.n]);
            let mut pow = vec![0.0f32; p.n / 2 + 1];
            for pair in (0..frames).step_by(2) {
                // Two real frames per complex FFT.
                for (slot, dst) in [&mut re, &mut im].into_iter().enumerate() {
                    let start = ((pair + slot) * hop) as isize - (p.n / 2) as isize;
                    for i in 0..p.n {
                        let k = start + i as isize;
                        dst[i] = if k >= 0 && (k as usize) < x.len() {
                            x[k as usize] * p.window[i]
                        } else {
                            0.0
                        };
                    }
                }
                p.fft(&mut re, &mut im);
                for slot in 0..2 {
                    if pair + slot >= frames {
                        break;
                    }
                    for k in 1..p.n / 2 {
                        let (ar, ai, br, bi) = (re[k], im[k], re[p.n - k], im[p.n - k]);
                        let (fr, fi) = if slot == 0 {
                            (ar + br, ai - bi)
                        } else {
                            (ai + bi, br - ar)
                        };
                        pow[k] = 0.25 * (fr * fr + fi * fi);
                    }
                    grid.push(
                        p.bands
                            .iter()
                            .map(|(first, w)| {
                                w.iter().zip(&pow[*first..]).map(|(a, b)| a * b).sum::<f32>()
                            })
                            .collect(),
                    );
                    if r == 2 {
                        tonality.push(std::array::from_fn(|o| {
                            let (lo, up) = p.octaves[o];
                            if up <= lo + 4 {
                                return (0.0, 0.0);
                            }
                            let s = &pow[lo..up];
                            let mean = s.iter().sum::<f32>() / s.len() as f32;
                            if mean <= 1e-14 {
                                return (0.0, 0.0);
                            }
                            let log = s.iter().map(|v| fast_log2(v / mean + 3e-4)).sum::<f32>() / s.len() as f32;
                            let c = 80.0 * 2f32.powi(o as i32);
                            (mean * s.len() as f32 * ear_weight(c), log * 3.0103)
                        }));
                    }
                }
            }
        }
        // Loudness-align using ear-weighted energy of each resolution.
        for grid in &mut grids {
            let total: f32 = grid.iter().flatten().sum();
            let g = 1.0 / total.max(1e-20);
            grid.iter_mut().flatten().for_each(|v| *v *= g);
        }
        let masks = std::array::from_fn(|r| {
            let p = plan(buf.sample_rate.max(8_000), r);
            // A masker hides what sits ~18 dB under it at its own frequency.
            let offset = 10f32.powf(-1.8);
            let mut prev = vec![0.0f32; p.centers.len()];
            let time = if r == 0 { p.mask_time.sqrt() } else { p.mask_time };
            grids[r]
                .iter()
                .map(|row| {
                    let mut m: Vec<f32> = row.iter().zip(&prev).map(|(v, q)| (v * offset).max(q * time)).collect();
                    for k in 1..m.len() {
                        m[k] = m[k].max(m[k - 1] * p.mask_up[k]);
                    }
                    for k in (0..m.len() - 1).rev() {
                        m[k] = m[k].max(m[k + 1] * p.mask_down[k]);
                    }
                    prev.copy_from_slice(&m);
                    m
                })
                .collect()
        });
        let t_total: f32 = tonality.iter().flatten().map(|v| v.0).sum::<f32>().max(1e-20);
        tonality.iter_mut().flatten().for_each(|v| v.0 /= t_total);

        let (mut mid, mut side) = (0.0f32, 0.0f32);
        for (&l, &r) in buf.left.iter().zip(&buf.right) {
            mid += (l + r) * (l + r);
            side += (l - r) * (l - r);
        }
        Fingerprint {
            sr: buf.sample_rate.max(8_000),
            grids,
            masks,
            tonality,
            width: (side / (mid + side).max(1e-12)).sqrt(),
        }
    }

    /// Energy-weighted mean spectral centroid in log2(Hz).
    pub fn centroid_oct(&self) -> f32 {
        let p = plan(self.sr, 1);
        let (mut num, mut den) = (0.0, 0.0);
        for row in &self.grids[1] {
            for (v, c) in row.iter().zip(&p.centers) {
                let w = v.powf(0.5);
                num += w * c;
                den += w;
            }
        }
        num / den.max(1e-12)
    }

    /// Seconds until the loudness envelope falls below -30 dB of its peak for good.
    pub fn effective_len(&self) -> f32 {
        let env = self.envelope();
        let peak = env.iter().copied().fold(0.0, f32::max);
        let last = env.iter().rposition(|&e| e > peak * 1e-3).unwrap_or(0);
        let p = plan(self.sr, 0);
        (last + 1) as f32 * (p.n / 2) as f32 / self.sr as f32
    }

    /// Ear-weighted energy below `oct` (log2 Hz) against everything above, in dB.
    pub fn low_balance_db(&self, oct: f32) -> f32 {
        let p = plan(self.sr, 1);
        let (mut low, mut high) = (1e-6, 1e-6);
        for (v, c) in self.grids[1].iter().flat_map(|row| row.iter().zip(&p.centers)) {
            *(if *c < oct { &mut low } else { &mut high }) += v;
        }
        10.0 * (low / high).log10()
    }

    /// Where `self` has energy that `other` lacks, at semitone-ish resolution:
    /// `(Hz, first second it is missing, amount)` per band, biggest first.
    pub fn missing_in(&self, other: &Fingerprint) -> Vec<(f64, f64, f64)> {
        let p = plan(self.sr, 2);
        let hop = (p.n / 4) as f64 / self.sr as f64;
        let zero = vec![0.0; p.centers.len()];
        let gap = |t: usize, k: usize| -> f64 {
            let have = other.grids[2].get(t).unwrap_or(&zero)[k].max(other.masks[2].get(t).unwrap_or(&zero)[k]);
            (self.grids[2][t][k] as f64).powf(0.3) - (have as f64).powf(0.3)
        };
        let mut out: Vec<(f64, f64, f64)> = (0..p.centers.len())
            .map(|k| {
                let g: Vec<f64> = (0..self.grids[2].len()).map(|t| gap(t, k).max(0.0)).collect();
                let top = g.iter().copied().fold(0.0, f64::max);
                let first = g.iter().position(|v| *v > 0.5 * top).unwrap_or(0);
                (2f64.powf(p.centers[k] as f64), first as f64 * hop, g.iter().sum())
            })
            .collect();
        out.sort_by(|a, b| b.2.total_cmp(&a.2));
        out
    }

    fn envelope(&self) -> Vec<f32> {
        self.grids[0].iter().map(|row| row.iter().sum()).collect()
    }

    fn flux(&self, floor: f32) -> Vec<f32> {
        let bands = self.grids[0].first().map_or(0, Vec::len);
        let mut prev = vec![0.0f32; bands];
        let raw: Vec<f32> = self.grids[0]
            .iter()
            .map(|row| {
                let mut f = 0.0;
                for (v, p) in row.iter().zip(&mut prev) {
                    let l = (v + floor).powf(0.25) - floor.powf(0.25);
                    f += (l - *p).max(0.0);
                    *p = l;
                }
                f
            })
            .collect();
        // ~±6 ms tolerance: the ear fuses onsets closer than that.
        let at = |i: isize| if i < 0 { 0.0 } else { raw.get(i as usize).copied().unwrap_or(0.0) };
        (0..raw.len() as isize)
            .map(|i| 0.1 * at(i - 2) + 0.2 * at(i - 1) + 0.4 * at(i) + 0.2 * at(i + 1) + 0.1 * at(i + 2))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Distance {
    /// Mean audible log-spectral error in dB for the 6/23/93 ms windows.
    pub spec_db: [f32; 3],
    pub onset: f32,
    pub envelope: f32,
    pub centroid_oct: f32,
    pub tonality: f32,
    pub width: f32,
    pub total: f32,
}

impl Distance {
    /// Friendly 0..100 similarity.
    pub fn score(&self) -> f64 {
        100.0 * (-(self.total as f64)).exp()
    }
}

/// Mean |dB| error over time-frequency cells, weighted by the louder of the two.
/// Cells hidden below either sound's masking threshold cost nothing.
fn grid_error(t: &Fingerprint, c: &Fingerprint, r: usize) -> f32 {
    let (a, b) = (&t.grids[r], &c.grids[r]);
    let bands = a.first().map_or(0, Vec::len);
    let peak = a.iter().flatten().copied().fold(0.0f32, f32::max).max(1e-20);
    let floor = peak * FLOOR;
    let zero = vec![0.0f32; bands];
    let (mut err, mut weight) = (0.0f32, 0.0f32);
    for i in 0..a.len().max(b.len()) {
        fn at<'a>(g: &'a [Vec<f32>], i: Option<usize>, zero: &'a [f32]) -> &'a [f32] {
            i.and_then(|i| g.get(i)).map_or(zero, Vec::as_slice)
        }
        let (before, after) = (i.checked_sub(1), Some(i + 1));
        let (a0, a1, a2) = (at(a, before, &zero), at(a, Some(i), &zero), at(a, after, &zero));
        let (b0, b1, b2) = (at(b, before, &zero), at(b, Some(i), &zero), at(b, after, &zero));
        let (ma, mb) = (at(&t.masks[r], Some(i), &zero), at(&c.masks[r], Some(i), &zero));
        for k in 0..bands {
            let hidden = ma[k].max(mb[k]).max(floor);
            let x = 0.25 * a0[k] + 0.5 * a1[k] + 0.25 * a2[k] + hidden;
            let y = 0.25 * b0[k] + 0.5 * b1[k] + 0.25 * b2[k] + hidden;
            let m = x.max(y);
            if m < floor * 2.0 {
                continue;
            }
            let w = (m / peak).sqrt().sqrt();
            err += w * 4.343 * (x / y).ln().abs();
            weight += w;
        }
    }
    err / weight.max(1e-12)
}

pub fn distance(target: &Fingerprint, cand: &Fingerprint) -> Distance {
    let spec_db: [f32; 3] = std::array::from_fn(|r| grid_error(target, cand, r));

    let cell_peak = target.grids[0].iter().flatten().copied().fold(0.0, f32::max);
    let (fa, fb) = (target.flux(cell_peak * 1e-4), cand.flux(cell_peak * 1e-4));
    let (mut diff, mut sum) = (0.0, 1e-9);
    for i in 0..fa.len().max(fb.len()) {
        let (x, y) = (fa.get(i).unwrap_or(&0.0), fb.get(i).unwrap_or(&0.0));
        diff += (x - y).abs();
        sum += x + y;
    }
    let onset = diff / sum;

    let (ea, eb) = (target.envelope(), cand.envelope());
    let (mut ab, mut aa, mut bb) = (0.0, 1e-12, 1e-12);
    for i in 0..ea.len().max(eb.len()) {
        let x = ea.get(i).unwrap_or(&0.0).powf(0.3);
        let y = eb.get(i).unwrap_or(&0.0).powf(0.3);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    let envelope = 1.0 - (ab / (aa.sqrt() * bb.sqrt())).clamp(0.0, 1.0);

    let centers = &plan(target.sr, 1).centers;
    let track = |row: &[f32]| {
        let (mut num, mut den, mut e) = (0.0f32, 0.0f32, 0.0f32);
        for (v, c) in row.iter().zip(centers) {
            let w = v.sqrt();
            num += w * c;
            den += w;
            e += v;
        }
        (num / den.max(1e-12), e)
    };
    let (mut cerr, mut cw) = (0.0, 1e-9);
    for (x, y) in target.grids[1].iter().zip(&cand.grids[1]) {
        let ((ca, pa), (cb, pb)) = (track(x), track(y));
        let w = pa.max(pb).powf(0.3);
        // Frames silent on one side are already charged by the spectral terms.
        if pa > 1e-7 && pb > 1e-7 {
            cerr += w * (ca - cb).abs().min(2.0);
            cw += w;
        }
    }

    let (mut terr, mut tw) = (0.0, 1e-9);
    for (x, y) in target.tonality.iter().zip(&cand.tonality) {
        for (a, b) in x.iter().zip(y) {
            let w = a.0.min(b.0).powf(0.4);
            terr += w * (a.1 - b.1).abs();
            tw += w;
        }
    }

    let mut d = Distance {
        spec_db,
        onset,
        envelope,
        centroid_oct: cerr / cw,
        tonality: terr / tw,
        width: (target.width - cand.width).abs(),
        total: 0.0,
    };
    d.total = (spec_db[0] + spec_db[1] + spec_db[2]) / 3.0 / 12.0
        + 0.30 * d.onset
        + 0.60 * d.envelope
        + 0.15 * d.centroid_oct
        + 0.015 * d.tonality
        + 0.08 * d.width;
    d
}
