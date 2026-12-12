//! Cheap, deterministic family selection. Times are measured in the trimmed
//! signal, not the original file. No metadata or preset names enter the fit.
use crate::ddsp::fft::Fft;
use crate::dsp::{TAU, generators::modal_table};

pub(super) struct Hit {
    pub start: usize,
    pub hz: f64,
    pub level: f64,
    pub decay: f64,
    pub material: &'static str,
}

pub(super) struct Screen {
    pub hits: Vec<Hit>,
    pub harmonicity: f64,
    pub noise: f64,
    pub transient: f64,
    pub gate_ms: f64,
    pub release_ms: f64,
    pub sweep: Option<(f64, f64)>, // intercept in Hz, slope in log Hz/s
}

/// Zero-padded Hann spectrum; avoid a full-length FFT on long, quiet tails.
fn spectrum(x: &[f64], width: usize, n: usize) -> Vec<f64> {
    let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
    for (i, &v) in x.iter().take(width).enumerate() {
        re[i] = v * (0.5 - 0.5 * (TAU * i as f64 / width as f64).cos());
    }
    Fft::new(n).forward(&mut re, &mut im);
    (0..n / 2).map(|i| re[i].hypot(im[i])).collect()
}

fn peak(m: &[f64], bin: f64) -> (usize, f64) {
    let k = (1..m.len() - 1).max_by(|&a, &b| m[a].total_cmp(&m[b])).unwrap();
    let [a, b, c] = [k - 1, k, k + 1].map(|i| m[i].max(1e-12).ln());
    let d = a + c - 2.0 * b;
    let shift = if d.abs() < 1e-12 { 0.0 } else { (0.5 * (a - c) / d).clamp(-0.5, 0.5) };
    (k, (k as f64 + shift) * bin)
}

fn material(m: &[f64], f: f64) -> &'static str {
    let strength = |name: &str| {
        modal_table(name)
            .iter()
            .skip(1)
            .map(|&(r, a, _)| {
                let k = (f * r).round() as usize;
                let range = k.saturating_sub(2)..(k + 3).min(m.len());
                a * range.map(|i| m[i]).fold(0.0, f64::max)
            })
            .sum::<f64>()
    };
    ["marimba", "metal", "stone", "ceramic", "glass", "wood"].into_iter().max_by(|a, b| strength(a).total_cmp(&strength(b))).unwrap()
}

/// Robust straight-line fit in log pitch. A second tone or an echo can
/// temporarily steal the strongest bin; reject it before least squares.
fn ridge(track: &[(f64, f64)]) -> Option<(f64, f64)> {
    if track.len() < 5 {
        return None;
    }
    let mut best = Vec::new();
    for (i, &(t, y)) in track.iter().take(8).enumerate() {
        for &(u, z) in track.iter().skip(i + 3) {
            let slope = (z - y) / (u - t);
            let good: Vec<_> = track.iter().copied().filter(|&(a, b)| (b - y - slope * (a - t)).abs() < 0.035).collect();
            if good.len() > best.len() {
                best = good;
            }
        }
    }
    if best.len() < 5 || best.len() * 2 < track.len() {
        return None;
    }
    let mean = |i: fn(&(f64, f64)) -> f64| best.iter().map(i).sum::<f64>() / best.len() as f64;
    let (t, y) = (mean(|p| p.0), mean(|p| p.1));
    let slope = best.iter().map(|&(a, b)| (a - t) * (b - y)).sum::<f64>() / best.iter().map(|p| (p.0 - t).powi(2)).sum::<f64>();
    let span = best.last()?.0 - best[0].0;
    (slope.abs() * span > 0.18).then(|| ((y - slope * t).exp(), slope))
}

/// Echoes of broadband sweeps produce isolated peaks in the autocorrelation
/// of first differences. Ignore short lags (periodicity) and weak evidence.
pub(super) fn echo(x: &[f64], sr: f64) -> Option<f64> {
    let n = (2 * x.len()).next_power_of_two();
    let fft = Fft::new(n);
    let (mut re, mut im) = (vec![0.0; n], vec![0.0; n]);
    for (v, pair) in re.iter_mut().zip(x.windows(2)) {
        *v = pair[1] - pair[0];
    }
    fft.forward(&mut re, &mut im);
    for (a, b) in re.iter_mut().zip(&mut im) {
        *a = *a * *a + *b * *b;
        *b = 0.0;
    }
    fft.inverse(&mut re, &mut im);
    let lag = ((0.012 * sr) as usize..(x.len() / 2).min((0.3 * sr) as usize)).max_by(|&a, &b| re[a].total_cmp(&re[b]))?;
    (re[lag] > re[0] * 0.065).then_some(lag as f64 / sr)
}

pub(super) fn measure(x: &[f64], sr: f64) -> Screen {
    let hop = (sr * 0.002).round() as usize;
    let env: Vec<f64> = x.chunks(hop).map(|c| (c.iter().map(|a| a * a).sum::<f64>() / c.len() as f64).sqrt()).collect();
    let top = env.iter().copied().fold(1e-10, f64::max);
    let last = |threshold| env.iter().rposition(|&a| a > threshold * top).unwrap_or(0) + 1;
    let ms = 1000.0 * hop as f64 / sr;
    let active = last(0.01);
    let release_ms = ((active - last(0.08)) as f64 * ms).clamp(4.0, 30.0);
    let gate_ms = (active as f64 * ms - release_ms * 0.75).max(ms);
    let mut starts = vec![0];
    for i in 6..env.len().saturating_sub(4) {
        if i - starts.last().unwrap() < 24 || starts.len() >= 5 {
            continue;
        }
        let before = env[i - 6..i].iter().copied().fold(1e-9, f64::max);
        let after = env[i..i + 4].iter().copied().fold(0.0, f64::max);
        if after > 0.14 * top && after > 2.3 * before && env[i] > before * 1.35 {
            starts.push(i);
        }
    }
    let hits = starts
        .iter()
        .enumerate()
        .map(|(i, &at)| {
            let end = starts.get(i + 1).copied().unwrap_or(env.len());
            let e = &env[at..end];
            let level = e.iter().copied().fold(1e-10, f64::max);
            let tail = e.iter().rposition(|&v| v > level * 0.18).unwrap_or(0) + 1;
            let decay = (tail as f64 * ms * 0.0026).max(0.012);
            let start = at * hop;
            let width = ((0.045 * sr) as usize).min((end - at) * hop).max(64);
            let n = (width * 2).next_power_of_two();
            let m = spectrum(&x[start..], width, n);
            let bin = sr / n as f64;
            let (_, hz) = peak(&m, bin);
            Hit { start, hz, level: level / top, decay, material: material(&m, hz / bin) }
        })
        .collect();
    let mut track = vec![];
    let (mut harmonic, mut narrow, mut weight) = (0.0, 0.0, 1e-12);
    let width = (0.018 * sr) as usize;
    let n = (width * 2).next_power_of_two();
    for i in (0..active).step_by(3).take(64) {
        let start = i * hop;
        if start + width > x.len() {
            break;
        }
        let m = spectrum(&x[start..], width, n);
        let bin = sr / n as f64;
        let (k, hz) = peak(&m, bin);
        let power = m.iter().map(|v| v * v).sum::<f64>();
        let local = m[k.saturating_sub(3)..(k + 4).min(m.len())].iter().map(|v| v * v).sum::<f64>();
        let harmonics = m
            .iter()
            .enumerate()
            .filter(|(j, _)| {
                let h = (*j as f64 * bin / hz).round();
                (1.0..=12.0).contains(&h) && (*j as f64 - h * hz / bin).abs() <= 3.0
            })
            .map(|(_, v)| v * v)
            .sum::<f64>();
        harmonic += harmonics;
        narrow += local;
        weight += power;
        if local > 0.16 * power && hz > 100.0 && env[i] > 0.06 * top {
            track.push(((start + width / 2) as f64 / sr, hz.ln()));
        }
    }
    let energy = |n| env.iter().take(n).map(|v| v * v).sum::<f64>();
    Screen {
        hits,
        harmonicity: harmonic / weight,
        noise: 1.0 - narrow / weight,
        transient: energy(10) / energy(env.len()).max(1e-12),
        gate_ms,
        release_ms,
        sweep: ridge(&track),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_an_exponential_sweep_through_an_echo() {
        let sr = 48000;
        let mut sweep = crate::dsp::generators::chirp(sr, 12000, 2100.0, 310.0, true);
        let delay = 1968;
        let dry = sweep.clone();
        sweep.mix_at(&dry, delay, 0.24);
        let x: Vec<_> = sweep.mono_mix().into_iter().map(f64::from).collect();
        let (hz, slope) = measure(&x, sr as f64).sweep.expect("sweep ridge");
        assert!((hz - 2100.0).abs() < 45.0, "{hz}");
        assert!((slope - (310.0f64 / 2100.0).ln() / 0.25).abs() < 0.2, "{slope}");
        let lag = echo(&x, sr as f64).unwrap() * sr as f64;
        assert!((lag - delay as f64).abs() < 2.0);
    }

    #[test]
    fn estimates_note_off_and_separate_attacks_in_milliseconds() {
        let x: Vec<_> = (0..24000).map(|i| {
            let t = i as f64 / 48000.0;
            let time = if t >= 0.24 { t - 0.24 } else { t };
            let env = crate::dsp::shaped::cutoff(time, 0.12, 0.015).0;
            env * (TAU * time * 440.0).sin()
        }).collect();
        let s = measure(&x, 48000.0);
        assert_eq!(s.hits.len(), 2);
        assert!(s.hits[1].start.abs_diff(11520) < 100);
        assert!((s.gate_ms - 360.0).abs() < 15.0);
        assert!(s.harmonicity > 0.8 && s.sweep.is_none());
    }
}
