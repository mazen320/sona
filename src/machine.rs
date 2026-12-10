//! Multi-take physical object Sound Machine fitter ("5 Sounds In -> 1 Sound Machine Out").
//!
//! Takes multiple recordings of a resonant object (e.g., `soft` + `hard` strikes)
//! and compiles them into a single <25-line human-readable `.sona` script with
//! shared body modes and velocity-responsive controls (`force`, `damping`, `size`, `room`).
//! Zero embedded samples, zero per-frame frequency tables, 100% safe std-only Rust.

use std::f64::consts::PI;

use crate::dsp::{
    AudioBuffer,
    fft::{Complex, fft_in_place, hann_window},
};
use crate::json::Json;

const TARGET_RATE: u32 = 48_000;
const DURATION_SEC: f64 = 1.2;
const TARGET_FRAMES: usize = 57_600; // 48000 * 1.2
const MAX_MODES: usize = 8;
const FFT_SIZE: usize = 32_768;

#[derive(Debug, Clone)]
pub struct FittedMode {
    pub hz: f64,
    pub tau_sec: f64,
    pub soft_gain: f64,
    pub hard_gain: f64,
}

#[derive(Debug, Clone)]
pub struct StrikeProfile {
    pub attack_ms: f64,
    pub noise_gain: f64,
    pub cutoff_hz: f64,
}

#[derive(Debug, Clone)]
pub struct FitOptions {
    pub label: String,
    pub duration_sec: Option<f64>,
    pub max_modes: usize,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            label: "object".to_string(),
            duration_sec: None,
            max_modes: MAX_MODES,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FitResult {
    pub code: String,
    pub modes: Vec<FittedMode>,
    pub soft_strike: StrikeProfile,
    pub hard_strike: StrikeProfile,
    pub soft_take_count: usize,
    pub hard_take_count: usize,
    pub line_count: usize,
}

impl FitResult {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("code", Json::str(&self.code)),
            ("line_count", Json::num(self.line_count as f64)),
            ("soft_takes", Json::num(self.soft_take_count as f64)),
            ("hard_takes", Json::num(self.hard_take_count as f64)),
            (
                "modes",
                Json::arr(self.modes.iter().map(|m| {
                    Json::obj([
                        ("hz", Json::num((m.hz * 100.0).round() / 100.0)),
                        ("tau_sec", Json::num((m.tau_sec * 10000.0).round() / 10000.0)),
                        (
                            "soft_gain",
                            Json::num((m.soft_gain * 10000.0).round() / 10000.0),
                        ),
                        (
                            "hard_gain",
                            Json::num((m.hard_gain * 10000.0).round() / 10000.0),
                        ),
                    ])
                })),
            ),
            (
                "soft_strike",
                Json::obj([
                    (
                        "attack_ms",
                        Json::num((self.soft_strike.attack_ms * 1000.0).round() / 1000.0),
                    ),
                    (
                        "noise_gain",
                        Json::num((self.soft_strike.noise_gain * 10000.0).round() / 10000.0),
                    ),
                    ("cutoff_hz", Json::num(self.soft_strike.cutoff_hz.round())),
                ]),
            ),
            (
                "hard_strike",
                Json::obj([
                    (
                        "attack_ms",
                        Json::num((self.hard_strike.attack_ms * 1000.0).round() / 1000.0),
                    ),
                    (
                        "noise_gain",
                        Json::num((self.hard_strike.noise_gain * 10000.0).round() / 10000.0),
                    ),
                    ("cutoff_hz", Json::num(self.hard_strike.cutoff_hz.round())),
                ]),
            ),
        ])
    }
}

/// Fit a reusable physical strike `.sona` Sound Machine from `soft` takes and optional `hard` takes.
pub fn fit_sound_machine(
    soft_takes: &[AudioBuffer],
    hard_takes: &[AudioBuffer],
    opts: &FitOptions,
) -> Result<FitResult, String> {
    if soft_takes.is_empty() {
        return Err("At least one soft/primary take is required for `sona fit`.".to_string());
    }

    let mut aligned_soft = Vec::with_capacity(soft_takes.len());
    for (idx, buf) in soft_takes.iter().enumerate() {
        aligned_soft.push(
            align_take(buf)
                .map_err(|e| format!("soft take #{}: {}", idx + 1, e))?,
        );
    }

    let mut aligned_hard = Vec::with_capacity(hard_takes.len());
    for (idx, buf) in hard_takes.iter().enumerate() {
        aligned_hard.push(
            align_take(buf)
                .map_err(|e| format!("hard take #{}: {}", idx + 1, e))?,
        );
    }

    let has_hard = !aligned_hard.is_empty();
    let split = aligned_soft.len();
    let mut all_signals: Vec<&[f64]> = Vec::with_capacity(aligned_soft.len() + aligned_hard.len());
    for s in &aligned_soft {
        all_signals.push(s.as_slice());
    }
    for h in &aligned_hard {
        all_signals.push(h.as_slice());
    }

    let max_modes = opts.max_modes.clamp(1, MAX_MODES);
    let freqs = detect_persistent_frequencies(&all_signals, split, max_modes)?;

    let mut measured = Vec::with_capacity(freqs.len());
    for &hz in &freqs {
        let (tau, levels) = measure_modal_decay_and_levels(&all_signals, hz);
        measured.push((hz, tau, levels));
    }

    let mut scale = 0.0f64;
    for (_, _, levels) in &measured {
        let m = median(&levels[..split]);
        if m > scale {
            scale = m;
        }
    }
    if scale <= 1e-8 {
        return Err("Detected resonant modes have negligible energy.".to_string());
    }

    let mut modes = Vec::with_capacity(measured.len());
    for (hz, tau, levels) in measured {
        let soft_g = median(&levels[..split]) / scale;
        let hard_g = if has_hard {
            median(&levels[split..]) / scale
        } else {
            soft_g
        };
        modes.push(FittedMode {
            hz,
            tau_sec: tau,
            soft_gain: soft_g,
            hard_gain: hard_g,
        });
    }

    let soft_refs: Vec<&[f64]> = aligned_soft.iter().map(|v| v.as_slice()).collect();
    let mut soft_strike = estimate_strike(&soft_refs, &modes, scale);
    let hard_strike = if has_hard {
        let hard_refs: Vec<&[f64]> = aligned_hard.iter().map(|v| v.as_slice()).collect();
        let mut hs = estimate_strike(&hard_refs, &modes, scale);
        // Constrain noisy onset estimates to a physically plausible shorter, brighter hard contact.
        hs.attack_ms = hs
            .attack_ms
            .clamp(soft_strike.attack_ms * 0.55, soft_strike.attack_ms * 0.85);
        soft_strike.cutoff_hz = soft_strike.cutoff_hz.min(8500.0);
        hs.cutoff_hz = hs.cutoff_hz.max((1.18 * soft_strike.cutoff_hz).round());
        hs
    } else {
        // Synthesize sensible force response when only a single take group is supplied.
        let mut hs = soft_strike.clone();
        hs.attack_ms = (soft_strike.attack_ms * 0.72).clamp(0.35, 5.0);
        hs.noise_gain = (soft_strike.noise_gain * 1.35).min(0.35);
        hs.cutoff_hz = (soft_strike.cutoff_hz * 1.25).clamp(2200.0, 12000.0);
        for m in &mut modes {
            m.hard_gain = m.soft_gain * 1.85;
        }
        hs
    };

    let dur = opts.duration_sec.unwrap_or(DURATION_SEC).clamp(0.15, 6.0);
    let code = emit_patch(&opts.label, dur, &modes, &soft_strike, &hard_strike);
    let line_count = code.lines().filter(|l| !l.trim().is_empty()).count();

    Ok(FitResult {
        code,
        modes,
        soft_strike,
        hard_strike,
        soft_take_count: aligned_soft.len(),
        hard_take_count: aligned_hard.len(),
        line_count,
    })
}

/// Find the first sustained strike edge, remove lead-in silence, and resample to 48 kHz mono.
fn align_take(buf: &AudioBuffer) -> Result<Vec<f64>, String> {
    let rate = buf.sample_rate;
    if rate == 0 || buf.len() < (rate as usize / 50).max(16) {
        return Err("Expected at least 20 ms of recorded audio".to_string());
    }

    let mono_f32 = buf.mono_mix();
    let mut signal: Vec<f64> = mono_f32.iter().map(|&s| s as f64).collect();
    let dc = median(&signal);
    for s in &mut signal {
        *s -= dc;
    }

    let peak = signal.iter().fold(0.0f64, |acc, &v| acc.max(v.abs()));
    if peak < 1e-4 {
        return Err("Recording is silent".to_string());
    }

    // Moving-average local power for onset detection
    let width = ((rate as usize) / 8000).max(2);
    let half_w = width / 2;
    let n = signal.len();
    let mut prefix = Vec::with_capacity(n + 1);
    prefix.push(0.0f64);
    for &s in &signal {
        prefix.push(prefix[prefix.len() - 1] + s * s);
    }
    let mut power = Vec::with_capacity(n);
    for i in 0..n {
        let lo = i.saturating_sub(half_w);
        let hi = (i + width - half_w).min(n);
        let cnt = (hi - lo).max(1) as f64;
        power.push((prefix[hi] - prefix[lo]) / cnt);
    }

    let noise_floor_p = quantile(&power, 0.2);
    let threshold = (0.018 * peak).max(5.0 * noise_floor_p.max(0.0).sqrt());
    let thresh_sq = threshold * threshold;
    let edge = power
        .iter()
        .position(|&p| p >= thresh_sq)
        .ok_or_else(|| "Could not isolate a strike above the recording noise".to_string())?;

    let seg_len = ((rate as f64 * DURATION_SEC).round() as usize).max(1);
    let seg_end = (edge + seg_len).min(n);
    let mut segment: Vec<f64> = signal[edge..seg_end].to_vec();

    // Anti-alias windowed-sinc low-pass before downsampling if input rate > 48 kHz
    if rate > TARGET_RATE {
        let cutoff = 0.45 * (TARGET_RATE as f64) / (rate as f64);
        let mut kernel = Vec::with_capacity(129);
        let mut ksum = 0.0;
        for t in -64i32..=64i32 {
            let x = t as f64;
            let sinc = if t == 0 {
                1.0
            } else {
                let a = 2.0 * PI * cutoff * x;
                a.sin() / a
            };
            let w = 0.5 * (1.0 - (2.0 * PI * (t + 64) as f64 / 128.0).cos());
            let v = 2.0 * cutoff * sinc * w;
            kernel.push(v);
            ksum += v;
        }
        if ksum.abs() > 1e-12 {
            for v in &mut kernel {
                *v /= ksum;
            }
        }
        let mut filtered = vec![0.0f64; segment.len()];
        for i in 0..segment.len() {
            let mut acc = 0.0;
            for (k_idx, &kv) in kernel.iter().enumerate() {
                let src = i as isize + (k_idx as isize - 64);
                if src >= 0 && (src as usize) < segment.len() {
                    acc += segment[src as usize] * kv;
                }
            }
            filtered[i] = acc;
        }
        segment = filtered;
    }

    // Linear interpolation to TARGET_FRAMES @ 48 kHz (zero-padded past end)
    let mut out = vec![0.0f64; TARGET_FRAMES];
    let ratio = rate as f64 / TARGET_RATE as f64;
    let max_idx = segment.len().saturating_sub(1);
    for (i, slot) in out.iter_mut().enumerate() {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        if idx >= segment.len() {
            *slot = 0.0;
        } else if idx >= max_idx {
            *slot = segment[max_idx];
        } else {
            let frac = pos - idx as f64;
            *slot = segment[idx] * (1.0 - frac) + segment[idx + 1] * frac;
        }
    }
    Ok(out)
}

/// Prefer persistent frequency peaks that recur across endpoint take groups.
fn detect_persistent_frequencies(
    signals: &[&[f64]],
    split: usize,
    max_modes: usize,
) -> Result<Vec<f64>, String> {
    let body_len = (TARGET_RATE as usize) / 4; // 250 ms
    let bins = FFT_SIZE / 2 + 1;
    let mut spectra = Vec::with_capacity(signals.len());
    let mut work = vec![Complex::default(); FFT_SIZE];

    for sig in signals {
        for slot in &mut work {
            *slot = Complex::default();
        }
        let copy_len = body_len.min(sig.len());
        for i in 0..copy_len {
            let ramp = if i < 240 { i as f64 / 239.0 } else { 1.0 };
            let exp_win = (-(i as f64) / (0.16 * TARGET_RATE as f64)).exp();
            work[i] = Complex::new(sig[i] * ramp * exp_win, 0.0);
        }
        fft_in_place(&mut work);
        let mut mag = Vec::with_capacity(bins);
        let mut max_m = 0.0f64;
        for b in 0..bins {
            let m = work[b].mag();
            if m > max_m {
                max_m = m;
            }
            mag.push(m);
        }
        if max_m > 1e-18 {
            for m in &mut mag {
                *m /= max_m;
            }
        }
        spectra.push(mag);
    }

    let mut combined = vec![0.0f64; bins];
    let groups: Vec<&[Vec<f64>]> = if split < spectra.len() {
        vec![&spectra[..split], &spectra[split..]]
    } else {
        vec![&spectra[..]]
    };

    let mut col_vals = Vec::with_capacity(spectra.len());
    for b in 0..bins {
        let mut best = 0.0f64;
        for g in &groups {
            col_vals.clear();
            for s in *g {
                col_vals.push(s[b]);
            }
            let med = median(&col_vals);
            if med > best {
                best = med;
            }
        }
        combined[b] = best;
    }

    // Collect local maxima
    let mut peaks: Vec<usize> = Vec::new();
    for k in 1..(bins - 1) {
        if combined[k] > combined[k - 1] && combined[k] >= combined[k + 1] {
            peaks.push(k);
        }
    }
    peaks.sort_by(|&a, &b| {
        combined[b]
            .partial_cmp(&combined[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let distance = ((24.0 * FFT_SIZE as f64 / TARGET_RATE as f64).round() as usize).max(3);
    let mut selected: Vec<f64> = Vec::new();
    for k in peaks {
        let hz = k as f64 * TARGET_RATE as f64 / FFT_SIZE as f64;
        if !(90.0..=8500.0).contains(&hz) || combined[k] < 0.008 {
            continue;
        }
        if selected.iter().any(|&prev| (hz - prev).abs() < 25.0) {
            continue;
        }
        let lo = k.saturating_sub(distance);
        let hi = (k + distance).min(bins - 1);
        if combined[k] < 1.22 * combined[lo].max(combined[hi]) {
            continue;
        }
        let left = combined[k - 1].max(1e-12).ln();
        let peak = combined[k].max(1e-12).ln();
        let right = combined[k + 1].max(1e-12).ln();
        let denom = left - 2.0 * peak + right;
        let offset = if denom.abs() > 1e-12 {
            (0.5 * (left - right) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        selected.push((k as f64 + offset) * TARGET_RATE as f64 / FFT_SIZE as f64);
        if selected.len() >= max_modes {
            break;
        }
    }

    if selected.is_empty() {
        return Err("No persistent body modes found in the recordings.".to_string());
    }
    selected.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Ok(selected)
}

/// Estimate shared modal decay constant `tau` and per-take onset amplitude via windowed complex projection.
fn measure_modal_decay_and_levels(signals: &[&[f64]], hz: f64) -> (f64, Vec<f64>) {
    let window = 960usize; // 20 ms
    let hop = 480usize; // 10 ms
    let taper = hann_window(window);
    let taper_sum: f64 = taper.iter().sum::<f64>().max(1.0);

    let mut cos_osc = Vec::with_capacity(window);
    let mut sin_osc = Vec::with_capacity(window);
    for i in 0..window {
        let phase = -2.0 * PI * hz * i as f64 / TARGET_RATE as f64;
        cos_osc.push(taper[i] * phase.cos());
        sin_osc.push(taper[i] * phase.sin());
    }

    let mut starts = Vec::new();
    let mut s = 240usize;
    while s < (TARGET_RATE as usize) / 2 {
        starts.push(s);
        s += hop;
    }
    let times: Vec<f64> = starts
        .iter()
        .map(|&st| (st as f64 + window as f64 * 0.5) / TARGET_RATE as f64)
        .collect();

    let mut slopes = Vec::with_capacity(signals.len());
    let mut levels = Vec::with_capacity(signals.len());

    for sig in signals {
        let mut env = Vec::with_capacity(starts.len());
        for &st in &starts {
            let mut re = 0.0;
            let mut im = 0.0;
            for i in 0..window {
                let sample = sig.get(st + i).copied().unwrap_or(0.0);
                re += sample * cos_osc[i];
                im += sample * sin_osc[i];
            }
            env.push(2.0 * (re * re + im * im).sqrt() / taper_sum);
        }

        let local_peak = env
            .iter()
            .take(4)
            .copied()
            .fold(0.0f64, f64::max);

        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for (&t, &e) in times.iter().zip(&env) {
            if t < 0.34 && e > local_peak * 0.12 && e > 1e-12 {
                xs.push(t);
                ys.push(e.ln());
            }
        }
        let tau = if xs.len() >= 3 {
            let slope = linear_regression_slope(&xs, &ys).min(-1.0);
            (-1.0 / slope).clamp(0.012, 0.45)
        } else {
            0.014
        };
        slopes.push(tau);

        let mut init_est = Vec::with_capacity(2);
        for idx in 0..2.min(env.len()) {
            init_est.push(env[idx] * (times[idx] / tau).exp());
        }
        levels.push(median(&init_est));
    }

    (median(&slopes), levels)
}

/// Remove the fitted modal sinusoids from the first 20 ms via least squares to isolate broadband contact noise.
fn contact_residual(signal: &[f64], modes: &[FittedMode]) -> Vec<f64> {
    let n = 960usize.min(signal.len());
    let k = modes.len();
    let cols = 2 * k;
    if cols == 0 || n == 0 {
        return signal[..n].to_vec();
    }

    // Build basis columns (cos, sin) for each mode over n samples
    let mut basis = vec![vec![0.0f64; n]; cols];
    for (m_idx, mode) in modes.iter().enumerate() {
        for i in 0..n {
            let angle = 2.0 * PI * mode.hz * (i as f64) / TARGET_RATE as f64;
            basis[m_idx][i] = angle.cos();
            basis[k + m_idx][i] = angle.sin();
        }
    }

    // Normal equations: (A^T A + ridge*I) x = A^T y
    let mut ata = vec![vec![0.0f64; cols]; cols];
    let mut aty = vec![0.0f64; cols];
    for r in 0..cols {
        let mut rhs = 0.0;
        for i in 0..n {
            rhs += basis[r][i] * signal[i];
        }
        aty[r] = rhs;
        for c in r..cols {
            let mut dot = 0.0;
            for i in 0..n {
                dot += basis[r][i] * basis[c][i];
            }
            ata[r][c] = dot;
            ata[c][r] = dot;
        }
        ata[r][r] += 1e-6;
    }

    let coeffs = solve_linear_system(&mut ata, &mut aty);
    let mut residual = signal[..n].to_vec();
    for (c, &coef) in coeffs.iter().enumerate() {
        for i in 0..n {
            residual[i] -= coef * basis[c][i];
        }
    }
    residual
}

fn estimate_strike(signals: &[&[f64]], modes: &[FittedMode], scale: f64) -> StrikeProfile {
    let mut attacks = Vec::with_capacity(signals.len());
    let mut noises = Vec::with_capacity(signals.len());
    let mut cutoffs = Vec::with_capacity(signals.len());

    let res_len = 384usize; // 8 ms
    let res_fft = 512usize;
    let res_win = hann_window(res_len);
    let mut work = vec![Complex::default(); res_fft];

    for sig in signals {
        // Attack time via 1 ms smoothed local energy over first 12 ms
        let seg_len = 576usize.min(sig.len());
        let mut pwr = vec![0.0f64; seg_len];
        for i in 0..seg_len {
            let lo = i.saturating_sub(24);
            let hi = (i + 24).min(seg_len);
            let mut sum = 0.0;
            for j in lo..hi {
                sum += sig[j] * sig[j];
            }
            pwr[i] = sum / (hi - lo).max(1) as f64;
        }
        let search_end = 384usize.min(seg_len);
        let mut peak_idx = 0usize;
        let mut peak_val = -1.0f64;
        for (i, &p) in pwr[..search_end].iter().enumerate() {
            if p > peak_val {
                peak_val = p;
                peak_idx = i;
            }
        }
        let edge = pwr[..=peak_idx]
            .iter()
            .position(|&p| p >= peak_val * 0.22)
            .unwrap_or(0);
        attacks.push((1000.0 * (edge + 36) as f64 / TARGET_RATE as f64).clamp(0.35, 5.0));

        let residual = contact_residual(sig, modes);
        let rlen = res_len.min(residual.len());
        let rms = if rlen > 0 {
            (residual[..rlen].iter().map(|&x| x * x).sum::<f64>() / rlen as f64).sqrt()
        } else {
            0.0
        };
        noises.push((1.2 * rms / scale).clamp(0.008, 0.28));

        for slot in &mut work {
            *slot = Complex::default();
        }
        for i in 0..rlen {
            work[i] = Complex::new(residual[i] * res_win[i], 0.0);
        }
        fft_in_place(&mut work);

        let mut w_freq = 0.0;
        let mut w_sum = 0.0;
        for b in 1..=(res_fft / 2) {
            let f = b as f64 * TARGET_RATE as f64 / res_fft as f64;
            if f > 1400.0 && f < 12000.0 {
                let p = work[b].re * work[b].re + work[b].im * work[b].im + 1e-20;
                w_freq += f * p;
                w_sum += p;
            }
        }
        let centroid = if w_sum > 0.0 { w_freq / w_sum } else { 4000.0 };
        cutoffs.push((1.35 * centroid).clamp(2200.0, 11000.0));
    }

    StrikeProfile {
        attack_ms: median(&attacks),
        noise_gain: median(&noises),
        cutoff_hz: median(&cutoffs).round(),
    }
}

fn format_interp(low: f64, high: f64, decimals: usize) -> String {
    let diff = high - low;
    format!("{low:.decimals$} + ({diff:.decimals$}) * force")
}

fn emit_patch(
    label: &str,
    duration_sec: f64,
    modes: &[FittedMode],
    soft: &StrikeProfile,
    hard: &StrikeProfile,
) -> String {
    let clean_label: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut lines = vec![
        format!("# {} physical strike (compiled by `sona fit`)", clean_label.trim()),
        format!("rate {}", TARGET_RATE),
        format!("duration {:.2}s", duration_sec),
        "seed 51".to_string(),
        "param force = 0.5 (0..1.5)".to_string(),
        "param damping = 1 (0.5..4)".to_string(),
        "param size = 1 (0.75..1.5)".to_string(),
        "param room = 0.06 (0..0.35)".to_string(),
        format!("let contact_ms = {}", format_interp(soft.attack_ms, hard.attack_ms, 3)),
        format!("let brightness = {}", format_interp(soft.cutoff_hz, hard.cutoff_hz, 0)),
        "let strike = noise(white) |> hpf(1200Hz) |> lpf(brightness)".to_string(),
        format!(
            "  |> env(0.25ms, contact_ms * 0.003, 0) |> gain({})",
            format_interp(soft.noise_gain, hard.noise_gain, 4)
        ),
    ];

    for (idx, m) in modes.iter().enumerate() {
        let weight = format_interp(m.soft_gain, m.hard_gain, 4);
        lines.push(format!(
            "let mode{} = sine({:.2} / size) |> env(contact_ms / 1000, {:.4} / damping, 0) |> gain({})",
            idx + 1,
            m.hz,
            4.5 * m.tau_sec,
            weight
        ));
    }

    let body: Vec<String> = (1..=modes.len()).map(|i| format!("mode{}", i)).collect();
    lines.push(format!(
        "mix(strike, {}) |> reverb(0.35, 0.55, room)",
        body.join(", ")
    ));
    lines.push("  |> normalize(-14LUFS) |> limit(-1.2dB)".to_string());
    lines.join("\n") + "\n"
}

fn linear_regression_slope(xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len() as f64;
    if n < 2.0 {
        return -1.0;
    }
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (&x, &y) in xs.iter().zip(ys) {
        let dx = x - mx;
        num += dx * (y - my);
        den += dx * dx;
    }
    if den.abs() < 1e-18 { -1.0 } else { num / den }
}

/// Gaussian elimination with partial pivoting for small symmetric normal matrices (<= 16x16).
fn solve_linear_system(a: &mut [Vec<f64>], b: &mut [f64]) -> Vec<f64> {
    let n = b.len();
    for i in 0..n {
        let mut pivot = i;
        let mut max_val = a[i][i].abs();
        for r in (i + 1)..n {
            if a[r][i].abs() > max_val {
                max_val = a[r][i].abs();
                pivot = r;
            }
        }
        if max_val < 1e-15 {
            continue;
        }
        if pivot != i {
            a.swap(i, pivot);
            b.swap(i, pivot);
        }
        let diag = a[i][i];
        for r in (i + 1)..n {
            let factor = a[r][i] / diag;
            a[r][i] = 0.0;
            for c in (i + 1)..n {
                a[r][c] -= factor * a[i][c];
            }
            b[r] -= factor * b[i];
        }
    }

    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let mut sum = b[i];
        for c in (i + 1)..n {
            sum -= a[i][c] * x[c];
        }
        x[i] = if a[i][i].abs() > 1e-15 {
            sum / a[i][i]
        } else {
            0.0
        };
    }
    x
}

fn median(values: &[f64]) -> f64 {
    quantile(values, 0.5)
}

fn quantile(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pos = q.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = pos - lo as f64;
        sorted[lo] * (1.0 - frac) + sorted[hi] * frac
    }
}
