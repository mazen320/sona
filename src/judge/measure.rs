//! Stereo STFT: keep side energy even for a completely cancelled mono fold.
use crate::{decompile::score, dsp::AudioBuffer};
use std::f64::consts::PI;

pub(super) const BANDS: usize = 24;

pub(super) fn db(power: f64) -> f64 {
    10. * power.clamp(1e-10, 1e10).log10()
}

#[derive(Clone, Default)]
pub(super) struct Moment {
    pub value: f64,
    pub ms: f64,
}

impl Moment {
    fn observe(&mut self, value: f64, ms: f64) {
        if value > self.value {
            *self = Self { value, ms };
        }
    }
}

#[derive(Default)]
pub(super) struct Metrics {
    pub duration: f64,
    pub sharpness: f64,
    pub roughness: f64,
    pub fatigue: f64,
    pub sustained_ms: f64,
    pub sub: f64,
    pub boxy: f64,
    pub bass: f64,
    pub air: f64,
    pub loss: [f64; 3],
    pub envelope: [f64; 3],
    pub attack_ms: f64,
    pub motion: f64,
    pub ringing: f64,
    pub ring_hz: f64,
    pub comb_hz: f64,
    pub bark: [f64; BANDS],
    pub modulation: [f64; 3],
    pub sharp_at: Moment,
    pub rough_at: Moment,
    pub fatigue_at: Moment,
    pub sub_at: Moment,
    pub box_at: Moment,
    pub phase_at: [Moment; 3],
    pub ring_at: Moment,
    pub comb_at: Moment,
    pub alias_at: Moment,
    pub alias_db: Option<f64>,
    pub window_ms: f64,
}

// Bark-specific loudness approximation; 1 acum near a 1 kHz narrow band.
// Not a calibrated DIN measurement: digital files carry no playback SPL.
fn sharpness(power: &[f64; BANDS]) -> f64 {
    let max = power.iter().copied().fold(0., f64::max);
    let (mut total, mut weighted) = (0., 0.);
    for (k, &p) in power.iter().enumerate() {
        if p <= max * 1e-5 {
            continue;
        }
        let z = k as f64 + 0.5;
        let g = if z <= 15.8 {
            1.
        } else {
            0.15 * (0.42 * (z - 15.8)).exp() + 0.85
        };
        let loudness = p.powf(0.23);
        total += loudness;
        weighted += loudness * z * g;
    }
    0.11 * weighted / total.max(1e-20)
}

#[derive(Clone, Copy, Default)]
struct Bin {
    power: f64,
    left: f64,
    mid: f64,
}

// Pack two real channels into one complex FFT and unpack conjugate pairs.
fn spectrum(plan: &score::Plan, re: &mut [f32], im: &mut [f32], bins: &mut [Bin]) {
    plan.fft(re, im);
    for (k, bin) in bins.iter_mut().enumerate() {
        let j = (plan.n - k) % plan.n;
        let (a, b, c, d) = (re[k] as f64, im[k] as f64, re[j] as f64, im[j] as f64);
        let (lr, li, rr, ri) = (a + c, b - d, b + d, c - a);
        let left = lr * lr + li * li;
        *bin = Bin {
            left,
            power: left + rr * rr + ri * ri,
            mid: 0.5 * ((lr + rr).powi(2) + (li + ri).powi(2)),
        };
    }
}

// In the squared analytic envelope, two partials a,b contribute a beat of
// amplitude 2ab at |fa-fb|. Weight those modulation lines per ear by the
// Plomp–Levelt dissonance curve (Sethares parametrization). Keep strong local
// peaks only: counting every Hann skirt would make a pure tone beat with itself.
fn modulation(bins: &[Bin], hz: f64, total: f64) -> [f64; 3] {
    let mut peaks = Vec::new();
    for k in 1..bins.len() - 1 {
        let p = bins[k].power;
        if p > 0.001 * total && p > bins[k - 1].power && p >= bins[k + 1].power {
            let (l, r) = (bins[k - 1].power.sqrt(), bins[k + 1].power.sqrt());
            let f = (k as f64 + (r - l) / (l + r + p.sqrt())) * hz;
            peaks.push((f, bins[k]));
        }
    }
    let mut bands = [0.; 3];
    for (i, &(f, a)) in peaks.iter().enumerate() {
        for &(g, b) in &peaks[i + 1..] {
            let delta = g - f;
            if delta > 300. {
                break;
            }
            if delta < 15. {
                continue;
            }
            let x = 0.24 * delta / (0.0207 * f + 18.96);
            let weight = ((-3.5 * x).exp() - (-5.75 * x).exp()) / 0.181;
            let beat = (a.left * b.left).sqrt() + ((a.power - a.left) * (b.power - b.left)).sqrt();
            let group = if delta < 45. {
                0
            } else if delta < 120. {
                1
            } else {
                2
            };
            bands[group] += 3. * beat * weight / total; // 2ab × Hann ENBW (1.5 bins)
        }
    }
    bands
}

// Zero-phase Blackman-windowed low-pass at 0.45 × native sample rate.
// Symmetry removes group delay. Keep both the decimated passband and the
// rejected image, which would fold onto the same bins under naive decimation.
fn decimate(high: &AudioBuffer) -> (AudioBuffer, AudioBuffer) {
    const R: usize = 48;
    let taps: Vec<_> = (0..=R)
        .map(|i| {
            let x = i as f64 * PI;
            if i == 0 {
                return 0.45;
            }
            let a = x / R as f64;
            ((0.45 * x).sin() / x * (0.42 + 0.5 * a.cos() + 0.08 * (2. * a).cos())) as f32
        })
        .collect();
    let mut pass = AudioBuffer::silence(high.sample_rate / 2, high.len().div_ceil(2));
    let mut image = pass.clone();
    for (x, y, z) in [
        (&high.left, &mut pass.left, &mut image.left),
        (&high.right, &mut pass.right, &mut image.right),
    ] {
        let mut padded = vec![0.; x.len() + 2 * R];
        padded[R..R + x.len()].copy_from_slice(x);
        for (i, out) in y.iter_mut().enumerate() {
            let block = &padded[2 * i..=2 * i + 2 * R];
            *out = block[R] * taps[0]
                + (1..=R)
                    .map(|k| taps[k] * (block[R - k] + block[R + k]))
                    .sum::<f32>();
            z[i] = block[R] - *out;
        }
    }
    (pass, image)
}

// Only count excess high-band lines also supported by an above-Nyquist
// image. Magnitudes, not sample subtraction: phase shifts and independent
// random draws at different rates must not register as full-scale aliases.
fn folded(native: &[Bin], clean: &[Bin], image: &[Bin]) -> f64 {
    let mut energy = 0.;
    for k in native.len() / 4..native.len() * 9 / 10 {
        let p = native[k].power;
        if p <= native[k - 1].power || p < native[k + 1].power || p < 2. * clean[k].power {
            continue;
        }
        let floor = (2..=6)
            .map(|j| native[k - j].power + native[k + j].power)
            .sum::<f64>()
            / 10.;
        if p > floor * 12. {
            let excess = (p.sqrt() - clean[k].power.sqrt()).powi(2);
            energy += 1.5 * excess.min(image[k].power);
        }
    }
    energy
}

fn envelope(audio: &AudioBuffer, m: &mut Metrics) {
    let sr = audio.sample_rate as usize;
    let energy = |i: usize| (audio.left[i] as f64).powi(2) + (audio.right[i] as f64).powi(2);
    let peak = (0..audio.len()).map(energy).fold(0., f64::max);
    let start = (0..audio.len()).find(|&i| energy(i) > peak * 0.001).unwrap_or(0);
    let first = (start..audio.len())
        .find(|&i| energy(i) > peak * 0.5)
        .unwrap_or(start);
    m.attack_ms = (first - start) as f64 * 1000. / sr as f64;
    let length = audio.len() - start;
    let split = [
        start,
        start + (sr / 20).min(length / 4),
        start + length * 3 / 4,
        audio.len(),
    ];
    for (out, w) in m.envelope.iter_mut().zip(split.windows(2)) {
        *out = (w[0]..w[1]).map(energy).sum::<f64>() / (w[1] - w[0]).max(1) as f64;
    }
    let max = m.envelope.iter().copied().fold(1e-20, f64::max);
    m.envelope = m.envelope.map(|v| db(v / max).max(-60.));
}

// A delayed copy produces a ripple in log power. Search the real cepstrum
// for its delay, then require actual repeated troughs. The flatness gate
// excludes harmonic series, whose inter-partial gaps are not comb notches.
fn comb_spacing(s: &[f64], plan: &score::Plan, hz: f64) -> f64 {
    let end = s.len().min((10000. / hz) as usize);
    let s = &s[..end];
    let mean = s.iter().sum::<f64>() / end as f64;
    if mean == 0. {
        return 0.;
    }
    let mut re = vec![0.; plan.n];
    let mut im = vec![0.; plan.n];
    let mut avg = 0.;
    for (k, &v) in s.iter().enumerate() {
        re[k] = db(v / mean) as f32;
        avg += re[k] / end as f32;
    }
    if avg < -14. {
        return 0.;
    }
    for x in &mut re[..end] {
        *x -= avg;
    }
    plan.fft(&mut re, &mut im);
    let first = (plan.sr / 1500.).ceil() as usize;
    let delay = (first..plan.n / 7)
        .max_by(|&i, &j| re[i].abs().total_cmp(&re[j].abs()))
        .unwrap();
    if re[delay].abs() < 1.8 * end as f32 {
        return 0.;
    }
    let gap = plan.n as f64 / delay as f64;
    let offset = if re[delay] > 0. { 0.5 } else { 1. };
    let mut deep = 0;
    let mut total = 0;
    for j in 0..(end as f64 / gap) as usize {
        let k = ((j as f64 + offset) * gap).round() as usize;
        let half = (gap / 2.).floor() as usize;
        if k + half >= end {
            break;
        }
        let bottom = s[k - 1].min(s[k]).min(s[k + 1]);
        let shoulder = s[k - half].min(s[k + half]);
        if shoulder > 5. * bottom && shoulder > mean * 0.01 {
            deep += 1;
        }
        total += 1;
    }
    if deep >= 5 && deep * 2 >= total {
        gap * hz
    } else {
        0.
    }
}

pub(super) fn validate(audio: &AudioBuffer) -> Result<(), String> {
    if audio.is_empty()
        || audio.len() != audio.right.len()
        || !(8000..=192000).contains(&audio.sample_rate)
        || audio
            .left
            .iter()
            .chain(&audio.right)
            .any(|x| !x.is_finite() || x.abs() > 1e6)
    {
        return Err("Judge needs finite, nonempty audio at 8–192 kHz".into());
    }
    Ok(())
}

pub(super) fn measure(audio: &AudioBuffer, high: Option<&AudioBuffer>) -> Metrics {
    let sr = audio.sample_rate;
    let plan = score::plan(sr, 2);
    let n = plan.n;
    let hop = n / 2;
    let hz = sr as f64 / n as f64;
    let mut m = Metrics {
        duration: audio.duration_sec(),
        window_ms: 1000. / hz,
        ..Default::default()
    };
    envelope(audio, &mut m);
    let oversampled = high.map(decimate);
    let window: Vec<_> = (0..n)
        .map(|i| (0.5 - 0.5 * (2. * PI * i as f64 / n as f64).cos()) as f32)
        .collect();
    let weights: Vec<_> = (0..=n / 2)
        .map(|k| {
            let f = (hz * k as f64) as f32;
            (
                (score::bark(f) as usize).min(BANDS - 1),
                score::ear_weight(f) as f64,
            )
        })
        .collect();
    let mut re = vec![0.; n];
    let mut im = vec![0.; n];
    let mut bins = vec![Bin::default(); n / 2 + 1];
    let (mut clean, mut image) = (bins.clone(), bins.clone());
    let mut summed = [vec![0.; bins.len()], vec![0.; bins.len()]];
    let mut persistence = vec![0usize; bins.len()];
    let mut loudest = vec![Moment::default(); bins.len()];
    let mut prev = [0.; BANDS];
    let (mut count, mut sustained, mut longest) = (0usize, 0usize, 0usize);
    let (mut all, mut alias, mut level_sum) = (0., 0., 0.);
    let (mut wide, mut mono) = ([0.; 3], [0.; 3]);
    let gate = (audio.peak_linear() * n as f64).powi(2) * 1e-7;
    let mut tilt = [0.; 4];
    for center in (0..audio.len() + hop / 2).step_by(hop) {
        let mut transform = |source: &AudioBuffer, out: &mut [Bin]| {
            for i in 0..n {
                let j = (center + i).wrapping_sub(hop);
                re[i] = window[i] * source.left.get(j).copied().unwrap_or(0.);
                im[i] = window[i] * source.right.get(j).copied().unwrap_or(0.);
            }
            spectrum(&plan, &mut re, &mut im, out);
        };
        transform(audio, &mut bins);
        let power = bins.iter().map(|b| b.power).sum::<f64>();
        if power <= gate {
            sustained = 0;
            continue;
        }
        let ms = center as f64 * 1000. / sr as f64;
        if let Some((pass, rejected)) = &oversampled {
            transform(pass, &mut clean);
            transform(rejected, &mut image);
            let excess = folded(&bins, &clean, &image);
            alias += excess;
            m.alias_at.observe(excess, ms);
        }
        let mut bark = [0.; BANDS];
        let mut bands = [0.; 4];
        let (mut stereo, mut mid) = ([0.; 3], [0.; 3]);
        let (mut sub, mut boxy) = (0., 0.);
        for (k, bin) in bins.iter().enumerate() {
            let f = k as f64 * hz;
            let p = bin.power;
            summed[0][k] += bin.left;
            summed[1][k] += p - bin.left;
            let (z, w) = weights[k];
            bark[z] += p * w;
            let group = if f < 250. {
                0
            } else if f < 4000. {
                1
            } else {
                2
            };
            stereo[group] += p;
            mid[group] += bin.mid;
            if f < 60. {
                sub += p;
            }
            if f < 250. {
                m.bass += p;
            } else if f < 500. {
                boxy += p;
                bands[0] += p;
            } else if f < 2000. {
                bands[1] += p;
            } else if f < 5000. {
                bands[2] += p;
            } else {
                bands[3] += p;
            }
            if f >= 800.
                && p > power * 0.08
                && p > bins[k - 1].power
                && k + 1 < bins.len()
                && p >= bins[k + 1].power
            {
                persistence[k] += 1;
                loudest[k].observe(p, ms);
            }
        }
        for j in 0..3 {
            wide[j] += stereo[j];
            mono[j] += mid[j];
            m.phase_at[j].observe(stereo[j] - mid[j], ms);
        }
        for j in 0..4 {
            tilt[j] += bands[j];
        }
        m.comb_at.observe(power, ms);
        if bands[2] > power * 0.28 {
            sustained += 1;
            if sustained > longest {
                longest = sustained;
                m.fatigue_at.ms = ms - (sustained - 1) as f64 * m.window_ms / 4.;
            }
        } else {
            sustained = 0;
        }
        m.sub_at.observe(sub, ms);
        m.box_at.observe(boxy, ms);
        m.sub += sub;
        m.boxy += boxy;
        let level = power.sqrt();
        let sharp = sharpness(&bark);
        m.sharp_at.observe(sharp * level, ms);
        m.sharpness += sharp * level;
        let mods = modulation(&bins, hz, power);
        m.rough_at.observe(mods.iter().sum::<f64>() * level, ms);
        for (out, v) in m.modulation.iter_mut().zip(mods) {
            *out += v * level;
        }
        let norm = bark.iter().sum::<f64>().max(1e-20);
        for j in 0..BANDS {
            m.bark[j] += bark[j];
            if count > 0 {
                m.motion += (bark[j] / norm - prev[j]).abs() * 0.5;
            }
            prev[j] = bark[j] / norm;
        }
        all += power;
        level_sum += level;
        count += 1;
    }
    if all == 0. {
        return m;
    }
    if high.is_some() {
        m.alias_db = Some(db(alias / all));
    }
    m.sharpness /= level_sum;
    m.modulation = m.modulation.map(|x| x / level_sum);
    m.roughness = m.modulation.iter().sum::<f64>().min(1.);
    m.motion /= count.saturating_sub(1).max(1) as f64;
    m.sustained_ms = (longest as f64 * m.window_ms / 2.).min(m.duration * 1000.);
    m.sub /= all;
    m.bass /= all;
    m.boxy /= all;
    m.air = tilt[3] / all;
    // Interpolate log power/octave between flanking regions (1 and ~9 kHz).
    let lower = ((tilt[0] + tilt[1]) / 3.).max(all * 0.001);
    let upper = (tilt[3] / 2.).max(all * 0.001);
    m.fatigue = db((tilt[2] / 1.322) / (lower * upper).sqrt());
    let norm = m.bark.iter().sum::<f64>().max(1e-20);
    m.bark = m.bark.map(|v| db(v / norm).max(-55.));
    for j in 0..3 {
        if wide[j] > all * 0.001 {
            m.loss[j] = -db((mono[j] / wide[j]).min(1.));
        }
    }
    for (k, frames) in persistence.iter().enumerate() {
        let fraction = *frames as f64 / count as f64;
        if fraction > m.ringing {
            m.ringing = fraction;
            m.ring_hz = hz * k as f64;
            m.ring_at.ms = loudest[k].ms;
        }
    }
    if count >= 5 {
        for channel in summed {
            m.comb_hz = comb_spacing(&channel, &plan, hz);
            if m.comb_hz > 0. {
                break;
            }
        }
    }
    m
}
