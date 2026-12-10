//! Studio DSP processors: ADSR, ZDF SVF, Moog Ladder, Drive, Bitcrush, Chorus,
//! Ping-Pong Delay, 4-channel Hadamard FDN Reverb, ITU-R BS.1770 K-weighted LUFS normalizer,
//! and smooth brickwall true-peak limiter.

use crate::dsp::{AudioBuffer, ModCurve, TAU, db_to_linear};
use std::f64::consts::{FRAC_PI_4, PI};

/// Smooth ADSR envelope generator.
pub fn envelope(
    buf: &mut AudioBuffer,
    attack_sec: f64,
    decay_sec: f64,
    sustain: f64,
    release_sec: f64,
) {
    let n = buf.len();
    if n == 0 {
        return;
    }
    let sr = buf.sample_rate as f64;
    let a = ((attack_sec.max(0.0) * sr).round() as usize).min(n);
    let d = ((decay_sec.max(0.0) * sr).round() as usize).min(n.saturating_sub(a));
    let r = ((release_sec.max(0.0) * sr).round() as usize).min(n);
    let sustain = sustain.clamp(0.0, 1.0);
    let release_start = n.saturating_sub(r);

    for i in 0..n {
        let ad = if i < a {
            let t = i as f64 / a.max(1) as f64;
            // Smooth slight curve to prevent onset click
            t * t * (3.0 - 2.0 * t)
        } else if i < a + d {
            let t = (i - a) as f64 / d.max(1) as f64;
            // Exponential-feeling decay toward sustain
            let curve = (-4.5 * t).exp();
            sustain + (1.0 - sustain) * ((curve - (-4.5_f64).exp()) / (1.0 - (-4.5_f64).exp()))
        } else {
            sustain
        };

        let rel = if r > 0 && i >= release_start {
            let t = (i - release_start) as f64 / r.max(1) as f64;
            (1.0 - t).powi(2)
        } else {
            1.0
        };

        let g = (ad * rel) as f32;
        buf.left[i] *= g;
        buf.right[i] *= g;
    }
}

pub fn fade(buf: &mut AudioBuffer, fade_in_sec: f64, fade_out_sec: f64) {
    let n = buf.len();
    let sr = buf.sample_rate as f64;
    let fi = ((fade_in_sec.max(0.0) * sr).round() as usize).min(n);
    let fo = ((fade_out_sec.max(0.0) * sr).round() as usize).min(n);
    for i in 0..fi {
        let g = (i as f64 / fi.max(1) as f64) as f32;
        buf.left[i] *= g;
        buf.right[i] *= g;
    }
    for i in 0..fo {
        let idx = n - 1 - i;
        let g = (i as f64 / fo.max(1) as f64) as f32;
        buf.left[idx] *= g;
        buf.right[idx] *= g;
    }
}

#[derive(Debug, Clone, Copy)]
pub enum FilterMode {
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

/// Andrew Simper's Zero-Delay-Feedback (ZDF) State Variable Filter (SVF).
/// Unconditionally stable across all cutoff frequencies up to Nyquist.
pub fn svf_filter(buf: &mut AudioBuffer, mode: FilterMode, cutoff_hz: f64, q: f64) {
    svf_filter_mod(buf, mode, &ModCurve::Constant(cutoff_hz), q);
}

/// Time-varying ZDF SVF filter supporting `sweep`, `arc`, and `lfo` cutoff modulation.
pub fn svf_filter_mod(buf: &mut AudioBuffer, mode: FilterMode, cutoff: &ModCurve, q: f64) {
    let n = buf.len();
    if n == 0 {
        return;
    }
    let sr = buf.sample_rate as f64;
    let sr_u32 = buf.sample_rate;
    let q = q.clamp(0.15, 24.0);
    let k = 1.0 / q;

    let process_channel = |samples: &mut [f32]| {
        let mut ic1eq = 0.0f64;
        let mut ic2eq = 0.0f64;
        let mut a1 = 0.0;
        let mut a2 = 0.0;
        let mut a3 = 0.0;
        for (i, s) in samples.iter_mut().enumerate() {
            if (i & 15) == 0 {
                let fc = cutoff.sample(i, n, sr_u32).clamp(20.0, sr * 0.45);
                let g = (PI * fc / sr).tan();
                a1 = 1.0 / (1.0 + g * (g + k));
                a2 = g * a1;
                a3 = g * a2;
            }
            let v0 = *s as f64;
            let v3 = v0 - ic2eq;
            let v1 = a1 * ic1eq + a2 * v3;
            let v2 = ic2eq + a2 * ic1eq + a3 * v3;
            ic1eq = 2.0 * v1 - ic1eq;
            ic2eq = 2.0 * v2 - ic2eq;
            let out = match mode {
                FilterMode::LowPass => v2,
                FilterMode::BandPass => v1,
                FilterMode::HighPass => v0 - k * v1 - v2,
                FilterMode::Notch => v0 - k * v1,
            };
            *s = out as f32;
        }
    };

    process_channel(&mut buf.left);
    process_channel(&mut buf.right);
}

/// Nonlinear 4-pole Moog-style ladder lowpass filter with 2x oversampling.
pub fn ladder_filter(buf: &mut AudioBuffer, cutoff_hz: f64, resonance: f64) {
    ladder_filter_mod(buf, &ModCurve::Constant(cutoff_hz), resonance);
}

/// Time-varying 2x-oversampled 4-pole Moog ladder filter with cutoff modulation.
pub fn ladder_filter_mod(buf: &mut AudioBuffer, cutoff: &ModCurve, resonance: f64) {
    let n = buf.len();
    if n == 0 {
        return;
    }
    let sr = buf.sample_rate as f64 * 2.0;
    let sr_u32 = buf.sample_rate;
    let max_fc = buf.sample_rate as f64 * 0.42;
    let k = resonance.clamp(0.0, 0.98) * 3.85;

    let process_channel = |samples: &mut [f32]| {
        let mut s = [0.0f64; 4];
        let mut g = 0.0;
        for (i, sample) in samples.iter_mut().enumerate() {
            if (i & 15) == 0 {
                let fc = cutoff.sample(i, n, sr_u32).clamp(30.0, max_fc);
                g = (PI * fc / sr).tan();
            }
            let input = *sample as f64;
            let mut out = 0.0;
            for _ in 0..2 {
                let fb = (input - k * s[3]).tanh();
                let mut x = fb;
                for stage in &mut s {
                    let v = (x - *stage) * g / (1.0 + g);
                    let y = v + *stage;
                    *stage = (y + v).tanh();
                    x = y;
                }
                out = x;
            }
            *sample = out as f32;
        }
    };

    process_channel(&mut buf.left);
    process_channel(&mut buf.right);
}

/// Smooth feed-forward stereo studio bus compressor with soft knee and makeup gain.
pub fn compress(
    buf: &mut AudioBuffer,
    threshold_db: f64,
    ratio: f64,
    attack_sec: f64,
    release_sec: f64,
    makeup_db: f64,
) {
    let sr = buf.sample_rate as f64;
    let ratio = ratio.clamp(1.0, 20.0);
    let att = (-1.0 / (attack_sec.max(0.0005) * sr)).exp();
    let rel = (-1.0 / (release_sec.max(0.005) * sr)).exp();
    let makeup = db_to_linear(makeup_db.clamp(-12.0, 24.0));
    let knee_w = 4.0;
    let mut env_db = -90.0f64;

    for i in 0..buf.len() {
        let det = (buf.left[i].abs().max(buf.right[i].abs()) as f64).max(1e-6);
        let det_db = 20.0 * det.log10();
        if det_db > env_db {
            env_db = att * env_db + (1.0 - att) * det_db;
        } else {
            env_db = rel * env_db + (1.0 - rel) * det_db;
        }
        let over = env_db - threshold_db;
        let gr_db = if over <= -knee_w * 0.5 {
            0.0
        } else if over >= knee_w * 0.5 {
            over * (1.0 - 1.0 / ratio)
        } else {
            let x = over + knee_w * 0.5;
            (1.0 - 1.0 / ratio) * (x * x) / (2.0 * knee_w)
        };
        let gain = (db_to_linear(-gr_db) * makeup) as f32;
        buf.left[i] *= gain;
        buf.right[i] *= gain;
    }
}

/// Fold tail into head using equal-power crossfade so loops play seamlessly with zero clicks.
pub fn seamless(buf: &mut AudioBuffer, crossfade_sec: f64) {
    let n = buf.len();
    let xf = ((crossfade_sec.max(0.01) * buf.sample_rate as f64).round() as usize).min(n / 3);
    if xf < 4 {
        return;
    }
    let body_len = n - xf;
    let mut out_l = buf.left[..body_len].to_vec();
    let mut out_r = buf.right[..body_len].to_vec();

    for i in 0..xf {
        let t = i as f64 / xf as f64;
        let fade_in = (t * std::f64::consts::FRAC_PI_2).sin() as f32;
        let fade_out = (t * std::f64::consts::FRAC_PI_2).cos() as f32;
        out_l[i] = out_l[i] * fade_in + buf.left[body_len + i] * fade_out;
        out_r[i] = out_r[i] * fade_in + buf.right[body_len + i] * fade_out;
    }
    buf.left = out_l;
    buf.right = out_r;
}

/// Warm analog tanh saturation with automatic output gain compensation.
pub fn drive(buf: &mut AudioBuffer, amount: f64) {
    let amt = amount.clamp(0.0, 20.0);
    if amt <= 1e-4 {
        return;
    }
    let pre = 1.0 + amt * 2.5;
    let norm = 1.0 / (pre.min(4.0)).tanh();
    for s in buf.left.iter_mut().chain(buf.right.iter_mut()) {
        *s = (((*s as f64) * pre).tanh() * norm) as f32;
    }
}

/// Retro lo-fi bitcrusher (bit-depth quantization + sample-rate decimation).
pub fn bitcrush(buf: &mut AudioBuffer, bits: f64, rate_hz: f64) {
    let bits = bits.clamp(2.0, 24.0);
    let levels = 2.0_f64.powf(bits - 1.0);
    let step = (buf.sample_rate as f64 / rate_hz.clamp(400.0, buf.sample_rate as f64)).max(1.0);

    let process = |samples: &mut [f32]| {
        let mut acc = 0.0f64;
        let mut hold = 0.0f32;
        for s in samples.iter_mut() {
            acc += 1.0;
            if acc >= step {
                acc -= step;
                let q = ((*s as f64) * levels).round() / levels;
                hold = q.clamp(-1.0, 1.0) as f32;
            }
            *s = hold;
        }
    };
    process(&mut buf.left);
    process(&mut buf.right);
}

/// Constant-power stereo panner (-1.0 = full left, 0.0 = center, +1.0 = full right).
pub fn pan(buf: &mut AudioBuffer, position: f64) {
    let p = position.clamp(-1.0, 1.0);
    let angle = (p + 1.0) * FRAC_PI_4;
    let gl = (angle.cos() * std::f64::consts::SQRT_2) as f32;
    let gr = (angle.sin() * std::f64::consts::SQRT_2) as f32;
    for (left, right) in buf.left.iter_mut().zip(&mut buf.right) {
        *left *= gl;
        *right *= gr;
    }
}

/// Mid-Side stereo width adjustment (0.0 = mono, 1.0 = original, 2.0 = ultra wide).
pub fn width(buf: &mut AudioBuffer, amount: f64) {
    let w = amount.clamp(0.0, 2.5) as f32;
    for i in 0..buf.len() {
        let mid = 0.5 * (buf.left[i] + buf.right[i]);
        let side = 0.5 * (buf.left[i] - buf.right[i]) * w;
        buf.left[i] = mid + side;
        buf.right[i] = mid - side;
    }
}

/// Stereo quadrature-LFO chorus with linear-interpolated fractional delay.
pub fn chorus(buf: &mut AudioBuffer, rate_hz: f64, depth_ms: f64, mix: f64) {
    let sr = buf.sample_rate as f64;
    let depth_samples = (depth_ms.clamp(0.5, 20.0) * 0.001) * sr;
    let base_delay = (0.015 * sr).max(depth_samples + 1.0);
    let max_delay = (base_delay + depth_samples + 4.0).ceil() as usize;
    let mix = mix.clamp(0.0, 1.0) as f32;
    let dry = 1.0 - mix * 0.5;

    let mut dl = vec![0.0f32; max_delay];
    let mut dr = vec![0.0f32; max_delay];
    let mut w = 0usize;

    let read_frac = |line: &[f32], write_idx: usize, delay: f64| -> f32 {
        let len = line.len();
        let d_int = delay.floor() as usize;
        let frac = (delay - d_int as f64) as f32;
        let i0 = (write_idx + len - (d_int % len)) % len;
        let i1 = (i0 + len - 1) % len;
        line[i0] * (1.0 - frac) + line[i1] * frac
    };

    for i in 0..buf.len() {
        let t = i as f64 / sr;
        let lfo_l = (TAU * rate_hz * t).sin();
        let lfo_r = (TAU * rate_hz * t + PI * 0.5).sin();
        dl[w] = buf.left[i];
        dr[w] = buf.right[i];
        let wl = read_frac(&dl, w, base_delay + lfo_l * depth_samples);
        let wr = read_frac(&dr, w, base_delay + lfo_r * depth_samples);
        buf.left[i] = buf.left[i] * dry + wl * mix;
        buf.right[i] = buf.right[i] * dry + wr * mix;
        w = (w + 1) % max_delay;
    }
}

/// Stereo / ping-pong delay with feedback lowpass damping.
pub fn delay(buf: &mut AudioBuffer, time_sec: f64, feedback: f64, mix: f64, pingpong: bool) {
    let sr = buf.sample_rate as f64;
    let d_samples = ((time_sec.clamp(0.005, 2.0) * sr).round() as usize).max(1);
    let fb = feedback.clamp(0.0, 0.92) as f32;
    let mix = mix.clamp(0.0, 1.0) as f32;
    let dry = 1.0 - mix * 0.35;

    let mut line_l = vec![0.0f32; d_samples];
    let mut line_r = vec![0.0f32; d_samples];
    let mut idx = 0usize;
    let mut lp_l = 0.0f32;
    let mut lp_r = 0.0f32;

    for i in 0..buf.len() {
        let tap_l = line_l[idx];
        let tap_r = line_r[idx];
        // Gentle analog tape damping on feedback loop
        lp_l = lp_l + 0.65 * (tap_l - lp_l);
        lp_r = lp_r + 0.65 * (tap_r - lp_r);

        let in_l = buf.left[i];
        let in_r = buf.right[i];
        if pingpong {
            line_l[idx] = in_l + lp_r * fb;
            line_r[idx] = in_r * 0.5 + lp_l * fb;
        } else {
            line_l[idx] = in_l + lp_l * fb;
            line_r[idx] = in_r + lp_r * fb;
        }
        buf.left[i] = in_l * dry + tap_l * mix;
        buf.right[i] = in_r * dry + tap_r * mix;
        idx = (idx + 1) % d_samples;
    }
}

/// 4-channel Hadamard Feedback Delay Network (FDN) stereo studio reverb
/// with 2-stage allpass input diffusion, mutually prime delay lengths, and HF damping.
pub fn reverb(buf: &mut AudioBuffer, room: f64, damp: f64, mix: f64) {
    let sr = buf.sample_rate as f64;
    let room = room.clamp(0.05, 0.98);
    let damp = damp.clamp(0.05, 0.95) as f32;
    let mix = mix.clamp(0.0, 1.0) as f32;
    let dry = 1.0 - mix * 0.45;

    // 2-stage stereo input allpass diffuser smears sharp transients into lush cinema reverb
    let ap_l1_len = ((4.77 * 0.001 * sr) as usize).max(16);
    let ap_l2_len = ((7.31 * 0.001 * sr) as usize).max(16);
    let ap_r1_len = ((5.23 * 0.001 * sr) as usize).max(16);
    let ap_r2_len = ((8.17 * 0.001 * sr) as usize).max(16);
    let mut ap_l1 = vec![0.0f32; ap_l1_len];
    let mut ap_l2 = vec![0.0f32; ap_l2_len];
    let mut ap_r1 = vec![0.0f32; ap_r1_len];
    let mut ap_r2 = vec![0.0f32; ap_r2_len];
    let mut ap_idx = [0usize; 4];
    let ap_g = 0.58f32;

    // Mutually prime delay times in ms scaled by sample rate & room size
    let base_ms = [29.7, 37.1, 41.9, 53.3];
    let scale = 0.65 + room * 0.75;
    let lens: [usize; 4] = [
        ((base_ms[0] * scale * 0.001 * sr) as usize).max(64),
        ((base_ms[1] * scale * 0.001 * sr) as usize).max(64),
        ((base_ms[2] * scale * 0.001 * sr) as usize).max(64),
        ((base_ms[3] * scale * 0.001 * sr) as usize).max(64),
    ];

    let mut lines: [Vec<f32>; 4] = [
        vec![0.0; lens[0]],
        vec![0.0; lens[1]],
        vec![0.0; lens[2]],
        vec![0.0; lens[3]],
    ];
    let mut idx = [0usize; 4];
    let mut lp = [0.0f32; 4];
    let fb = (0.45 + room * 0.46) as f32;

    for i in 0..buf.len() {
        let in_l = buf.left[i];
        let in_r = buf.right[i];

        // Diffuse L & R through 2 cascaded Schroeder allpasses before entering FDN
        let d_l1 = ap_l1[ap_idx[0]];
        let v_l1 = in_l + ap_g * d_l1;
        ap_l1[ap_idx[0]] = v_l1;
        let out_l1 = d_l1 - ap_g * v_l1;
        ap_idx[0] = (ap_idx[0] + 1) % ap_l1_len;

        let d_l2 = ap_l2[ap_idx[1]];
        let v_l2 = out_l1 + ap_g * d_l2;
        ap_l2[ap_idx[1]] = v_l2;
        let diff_l = d_l2 - ap_g * v_l2;
        ap_idx[1] = (ap_idx[1] + 1) % ap_l2_len;

        let d_r1 = ap_r1[ap_idx[2]];
        let v_r1 = in_r + ap_g * d_r1;
        ap_r1[ap_idx[2]] = v_r1;
        let out_r1 = d_r1 - ap_g * v_r1;
        ap_idx[2] = (ap_idx[2] + 1) % ap_r1_len;

        let d_r2 = ap_r2[ap_idx[3]];
        let v_r2 = out_r1 + ap_g * d_r2;
        ap_r2[ap_idx[3]] = v_r2;
        let diff_r = d_r2 - ap_g * v_r2;
        ap_idx[3] = (ap_idx[3] + 1) % ap_r2_len;

        let mut x = [0.0f32; 4];
        for c in 0..4 {
            let raw = lines[c][idx[c]];
            lp[c] = raw * (1.0 - damp) + lp[c] * damp;
            x[c] = lp[c] * fb;
        }

        // Unitary 4x4 Hadamard mixing matrix (1/2 * [[1,1,1,1],[1,-1,1,-1],[1,1,-1,-1],[1,-1,-1,1]])
        let h0 = 0.5 * (x[0] + x[1] + x[2] + x[3]);
        let h1 = 0.5 * (x[0] - x[1] + x[2] - x[3]);
        let h2 = 0.5 * (x[0] + x[1] - x[2] - x[3]);
        let h3 = 0.5 * (x[0] - x[1] - x[2] + x[3]);

        lines[0][idx[0]] = diff_l * 0.5 + h0;
        lines[1][idx[1]] = diff_r * 0.5 + h1;
        lines[2][idx[2]] = diff_l * 0.5 + h2;
        lines[3][idx[3]] = diff_r * 0.5 + h3;

        for c in 0..4 {
            idx[c] = (idx[c] + 1) % lens[c];
        }

        let wet_l = (x[0] + x[2]) * 0.55;
        let wet_r = (x[1] + x[3]) * 0.55;
        buf.left[i] = in_l * dry + wet_l * mix;
        buf.right[i] = in_r * dry + wet_r * mix;
    }
}

pub fn tremolo(buf: &mut AudioBuffer, rate_hz: f64, depth: f64) {
    let sr = buf.sample_rate as f64;
    let depth = depth.clamp(0.0, 1.0);
    for i in 0..buf.len() {
        let lfo = 0.5 * (1.0 + (TAU * rate_hz * (i as f64 / sr)).sin());
        let g = (1.0 - depth + depth * lfo) as f32;
        buf.left[i] *= g;
        buf.right[i] *= g;
    }
}

/// Envelope-follower sidechain ducker: ducks `buf` whenever `trigger` exceeds `threshold_db`.
/// Ideal for pumping EDM pads/bass beneath kicks or ducking ambience beneath SFX/dialogue.
pub fn sidechain(
    buf: &mut AudioBuffer,
    trigger: &AudioBuffer,
    threshold_db: f64,
    ratio: f64,
    attack_sec: f64,
    release_sec: f64,
) {
    if buf.is_empty() || trigger.is_empty() {
        return;
    }
    let sr = buf.sample_rate as f64;
    let ratio = ratio.clamp(1.0, 20.0);
    let atk_c = (-1.0 / (attack_sec.max(0.0005) * sr)).exp();
    let rel_c = (-1.0 / (release_sec.max(0.01) * sr)).exp();
    let mut env = 0.0f64;

    for i in 0..buf.len() {
        let trig_l = trigger.left.get(i).copied().unwrap_or(0.0).abs() as f64;
        let trig_r = trigger.right.get(i).copied().unwrap_or(0.0).abs() as f64;
        let lvl = trig_l.max(trig_r);
        let coeff = if lvl > env { atk_c } else { rel_c };
        env = coeff * env + (1.0 - coeff) * lvl;

        let env_db = if env > 1e-6 { 20.0 * env.log10() } else { -120.0 };
        let gr_db = if env_db > threshold_db {
            (env_db - threshold_db) * (1.0 - 1.0 / ratio)
        } else {
            0.0
        };
        let gain = db_to_linear(-gr_db) as f32;
        buf.left[i] *= gain;
        buf.right[i] *= gain;
    }
}

pub fn reverse(buf: &mut AudioBuffer) {
    buf.left.reverse();
    buf.right.reverse();
}

pub fn trim(buf: &mut AudioBuffer, start_sec: f64, end_sec: f64) {
    let sr = buf.sample_rate as f64;
    let orig_len = buf.len();
    let s = ((start_sec.max(0.0) * sr).round() as usize).min(orig_len);
    let e = ((end_sec.max(start_sec) * sr).round() as usize).min(orig_len);
    buf.left = buf.left[s..e].to_vec();
    buf.right = buf.right[s..e].to_vec();
    // Apply a tiny 2 ms micro-fade at newly cut boundaries to prevent click discontinuities.
    let n = buf.len();
    let fade = ((0.002 * sr).round() as usize).min(n / 4);
    if fade >= 2 {
        if s > 0 {
            for i in 0..fade {
                let g = i as f32 / fade as f32;
                buf.left[i] *= g;
                buf.right[i] *= g;
            }
        }
        if e < orig_len {
            for i in 0..fade {
                let g = i as f32 / fade as f32;
                let idx = n - 1 - i;
                buf.left[idx] *= g;
                buf.right[idx] *= g;
            }
        }
    }
}

pub fn repeat_loop(buf: &mut AudioBuffer, times: usize) {
    let times = times.clamp(1, 32);
    if times == 1 || buf.is_empty() {
        return;
    }
    let max_times = (crate::dsp::MAX_BUFFER_FRAMES / buf.len()).max(1);
    let times = times.min(max_times);
    if times == 1 {
        return;
    }
    let orig_l = buf.left.clone();
    let orig_r = buf.right.clone();
    buf.left.reserve(orig_l.len() * (times - 1));
    buf.right.reserve(orig_r.len() * (times - 1));
    for _ in 1..times {
        buf.left.extend_from_slice(&orig_l);
        buf.right.extend_from_slice(&orig_r);
    }
}

/// Measure ITU-R BS.1770-4 K-weighted integrated loudness in LUFS.
pub fn measure_lufs(buf: &AudioBuffer) -> f64 {
    if buf.is_empty() {
        return -120.0;
    }
    // Pre-filter Stage 1 (high shelf +4 dB @ ~1681 Hz) + Stage 2 (RLB high-pass @ ~38 Hz)
    // Exact bilinear biquad coefficients for 48kHz / 44.1kHz approximation
    let sr = buf.sample_rate as f64;
    let shelf = biquad_high_shelf(sr, 1681.97, 0.7071752369554196, 3.999843853973347);
    let hpf = biquad_highpass(sr, 38.13547087602444, 0.5003270373238773);

    let filter_ch = |samples: &[f32]| -> Vec<f64> {
        let mut s1 = [0.0f64; 2];
        let mut s2 = [0.0f64; 2];
        let mut out = Vec::with_capacity(samples.len());
        for &v in samples {
            let y1 = shelf.tick(v as f64, &mut s1);
            let y2 = hpf.tick(y1, &mut s2);
            out.push(y2);
        }
        out
    };

    let kl = filter_ch(&buf.left);
    let kr = filter_ch(&buf.right);

    // Compute mean square across whole signal (with absolute gate at -70 LUFS)
    let block = ((0.400 * sr) as usize).max(1).min(buf.len());
    let step = ((0.100 * sr) as usize).max(1);
    let mut energies = Vec::new();
    let mut start = 0usize;
    while start + block <= buf.len() {
        let mut sum = 0.0;
        for i in start..start + block {
            sum += kl[i] * kl[i] + kr[i] * kr[i];
        }
        let mean = sum / block as f64;
        if mean > 0.0 {
            let lufs = -0.691 + 10.0 * mean.log10();
            if lufs > -70.0 {
                energies.push(mean);
            }
        }
        start += step;
    }

    if energies.is_empty() {
        // Fallback for very short SFX (< 400ms): full-buffer K-weighted mean square
        let mut sum = 0.0;
        for i in 0..buf.len() {
            sum += kl[i] * kl[i] + kr[i] * kr[i];
        }
        let mean = sum / buf.len() as f64;
        if mean <= 1e-12 {
            return -120.0;
        }
        return -0.691 + 10.0 * mean.log10();
    }

    let mean_all: f64 = energies.iter().sum::<f64>() / energies.len() as f64;
    let rel_thresh = -0.691 + 10.0 * mean_all.log10() - 10.0;
    let gated: Vec<f64> = energies
        .into_iter()
        .filter(|&e| -0.691 + 10.0 * e.log10() >= rel_thresh)
        .collect();
    let final_mean = if gated.is_empty() {
        mean_all
    } else {
        gated.iter().sum::<f64>() / gated.len() as f64
    };
    if final_mean <= 1e-12 {
        -120.0
    } else {
        -0.691 + 10.0 * final_mean.log10()
    }
}

/// Normalize buffer to target integrated LUFS (or target peak dBFS).
pub fn normalize_lufs(buf: &mut AudioBuffer, target_lufs: f64) {
    let cur = measure_lufs(buf);
    if cur <= -110.0 {
        return;
    }
    let delta_db = (target_lufs - cur).clamp(-40.0, 40.0);
    let gain = db_to_linear(delta_db) as f32;
    buf.scale(gain);
}

pub fn normalize_peak(buf: &mut AudioBuffer, target_db: f64) {
    let peak = buf.peak_linear();
    if peak <= 1e-9 {
        return;
    }
    let target_lin = db_to_linear(target_db.min(0.0));
    buf.scale((target_lin / peak) as f32);
}

/// True lookahead brickwall mastering limiter (5 ms zero-latency lookahead + smooth gain envelope).
/// Eliminates instantaneous gain-step crackle while guaranteeing peaks never exceed `ceiling_db`.
pub fn limit(buf: &mut AudioBuffer, ceiling_db: f64) {
    let n = buf.len();
    if n == 0 {
        return;
    }
    let ceiling = db_to_linear(ceiling_db.min(-0.05));
    let sr = buf.sample_rate as f64;
    let lookahead = (0.005 * sr).round().max(1.0) as usize;
    let lookahead = lookahead.min(n - 1);
    let box_len = [lookahead / 2 + 1, lookahead.div_ceil(2) + 1];
    let mut history = [vec![1.0; box_len[0]], vec![1.0; box_len[1]]];
    let mut sums = box_len.map(|len| len as f64);
    let mut peaks = std::collections::VecDeque::<(usize, f64)>::with_capacity(lookahead + 1);
    let release = 1.0 - (-1.0 / (0.065 * sr)).exp();
    let mut next = 0;
    let mut gain = 1.0;

    for i in 0..n {
        if peaks.front().is_some_and(|&(index, _)| index < i) {
            peaks.pop_front();
        }
        while next < n && next <= i + lookahead {
            let peak = buf.left[next].abs().max(buf.right[next].abs()) as f64;
            while peaks.back().is_some_and(|&(_, value)| value <= peak) {
                peaks.pop_back();
            }
            peaks.push_back((next, peak));
            next += 1;
        }

        // Every window feeding the two moving averages contains frame i.
        // Their triangular smoothing therefore reaches the required gain by i.
        let mut target = ceiling / peaks[0].1.max(ceiling);
        for (ring, sum) in history.iter_mut().zip(&mut sums) {
            if i == 0 {
                ring.fill(target);
                *sum = target * ring.len() as f64;
            }
            let slot = i % ring.len();
            *sum += target - ring[slot];
            ring[slot] = target;
            target = *sum / ring.len() as f64;
        }
        gain += release * (1.0 - gain);
        gain = gain.min(target);
        buf.left[i] = (buf.left[i] as f64 * gain) as f32;
        buf.right[i] = (buf.right[i] as f64 * gain) as f32;
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    #[inline]
    fn tick(&self, x: f64, s: &mut [f64; 2]) -> f64 {
        let y = self.b0 * x + s[0];
        s[0] = self.b1 * x - self.a1 * y + s[1];
        s[1] = self.b2 * x - self.a2 * y;
        y
    }
}

fn biquad_high_shelf(sr: f64, fc: f64, q: f64, gain_db: f64) -> Biquad {
    let a = 10.0_f64.powf(gain_db / 40.0);
    let w0 = TAU * fc / sr;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

    let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
    let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
    let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
    let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
    let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
    let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
    Biquad {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn biquad_highpass(sr: f64, fc: f64, q: f64) -> Biquad {
    let w0 = TAU * fc / sr;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);

    let b0 = (1.0 + cos_w0) * 0.5;
    let b1 = -(1.0 + cos_w0);
    let b2 = (1.0 + cos_w0) * 0.5;
    let a0 = 1.0 + alpha;
    let a1 = -2.0 * cos_w0;
    let a2 = 1.0 - alpha;
    Biquad {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn biquad_low_shelf(sr: f64, fc: f64, q: f64, gain_db: f64) -> Biquad {
    let a = 10.0_f64.powf(gain_db / 40.0);
    let w0 = TAU * fc / sr;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

    let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
    let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
    let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
    let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
    let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
    let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
    Biquad {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn biquad_peaking(sr: f64, fc: f64, q: f64, gain_db: f64) -> Biquad {
    let a = 10.0_f64.powf(gain_db / 40.0);
    let w0 = TAU * fc / sr;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);

    let b0 = 1.0 + alpha * a;
    let b1 = -2.0 * cos_w0;
    let b2 = 1.0 - alpha * a;
    let a0 = 1.0 + alpha / a;
    let a1 = -2.0 * cos_w0;
    let a2 = 1.0 - alpha / a;
    Biquad {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

/// Studio 3-band parametric EQ (low-shelf + peaking mid + high-shelf) using RBJ biquads.
pub fn eq(
    buf: &mut AudioBuffer,
    low_db: f64,
    mid_db: f64,
    high_db: f64,
    low_hz: f64,
    mid_hz: f64,
    high_hz: f64,
) {
    if buf.is_empty() {
        return;
    }
    let sr = buf.sample_rate as f64;
    let nyq = sr * 0.45;
    let low_db = low_db.clamp(-24.0, 24.0);
    let mid_db = mid_db.clamp(-24.0, 24.0);
    let high_db = high_db.clamp(-24.0, 24.0);

    let use_low = low_db.abs() > 0.01;
    let use_mid = mid_db.abs() > 0.01;
    let use_high = high_db.abs() > 0.01;
    if !use_low && !use_mid && !use_high {
        return;
    }

    let bq_low = biquad_low_shelf(sr, low_hz.clamp(25.0, nyq), 0.707, low_db);
    let bq_mid = biquad_peaking(sr, mid_hz.clamp(80.0, nyq), 1.0, mid_db);
    let bq_high = biquad_high_shelf(sr, high_hz.clamp(800.0, nyq), 0.707, high_db);

    let mut sl_l = [0.0f64; 2];
    let mut sl_r = [0.0f64; 2];
    let mut sm_l = [0.0f64; 2];
    let mut sm_r = [0.0f64; 2];
    let mut sh_l = [0.0f64; 2];
    let mut sh_r = [0.0f64; 2];

    for i in 0..buf.len() {
        let mut l = buf.left[i] as f64;
        let mut r = buf.right[i] as f64;
        if use_low {
            l = bq_low.tick(l, &mut sl_l);
            r = bq_low.tick(r, &mut sl_r);
        }
        if use_mid {
            l = bq_mid.tick(l, &mut sm_l);
            r = bq_mid.tick(r, &mut sm_r);
        }
        if use_high {
            l = bq_high.tick(l, &mut sh_l);
            r = bq_high.tick(r, &mut sh_r);
        }
        buf.left[i] = l as f32;
        buf.right[i] = r as f32;
    }
}

/// Resample an audio buffer by `ratio` (> 1.0 = higher pitch & shorter, < 1.0 = lower pitch & longer)
/// using smooth 4-point Catmull-Rom cubic interpolation for playing custom user voices in `seq()`.
pub fn pitch_resample(src: &AudioBuffer, ratio: f64, max_frames: usize) -> AudioBuffer {
    if src.is_empty() || max_frames == 0 {
        return AudioBuffer::silence(src.sample_rate, 1);
    }
    let ratio = ratio.clamp(0.125, 8.0);
    let out_len = (((src.len() as f64) / ratio).round() as usize)
        .clamp(1, max_frames.min(crate::dsp::MAX_BUFFER_FRAMES));
    // Two Butterworth sections form a fourth-order low-pass before decimation.
    let mut filtered;
    let src = if ratio > 1.0 {
        filtered = src.clone();
        let cutoff = 0.42 * src.sample_rate as f64 / ratio;
        for q in [0.541_196, 1.306_563] {
            svf_filter(&mut filtered, FilterMode::LowPass, cutoff, q);
        }
        &filtered
    } else {
        src
    };
    let n = src.len();
    let sample_at = |ch: &[f32], pos: f64| -> f32 {
        let i1 = (pos.floor() as isize).clamp(0, n as isize - 1) as usize;
        let i0 = i1.saturating_sub(1);
        let i2 = (i1 + 1).min(n - 1);
        let i3 = (i1 + 2).min(n - 1);
        let t = (pos - i1 as f64) as f32;
        let y0 = ch[i0];
        let y1 = ch[i1];
        let y2 = ch[i2];
        let y3 = ch[i3];
        let a0 = -0.5 * y0 + 1.5 * y1 - 1.5 * y2 + 0.5 * y3;
        let a1 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let a2 = -0.5 * y0 + 0.5 * y2;
        let a3 = y1;
        ((a0 * t + a1) * t + a2) * t + a3
    };
    let mut left = Vec::with_capacity(out_len);
    let mut right = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        if pos >= (n - 1) as f64 {
            left.push(0.0);
            right.push(0.0);
        } else {
            left.push(sample_at(&src.left, pos));
            right.push(sample_at(&src.right, pos));
        }
    }
    let mut out = AudioBuffer {
        sample_rate: src.sample_rate,
        left,
        right,
    };
    // Tiny 3 ms de-click fade at tail
    fade(&mut out, 0.001, 0.003);
    out
}

/// Dual-envelope SPL-style Transient Shaper: independently sculpts attack punch & tail sustain.
/// `attack` in -1.0..2.0 (positive = snappy impact), `sustain` in -1.0..1.5.
pub fn transient(buf: &mut AudioBuffer, attack: f64, sustain: f64) {
    if buf.is_empty() {
        return;
    }
    let sr = buf.sample_rate as f64;
    let atk = attack.clamp(-1.0, 2.0);
    let sus = sustain.clamp(-1.0, 1.5);

    let fast_a = (-1.0 / (0.0015 * sr)).exp();
    let fast_r = (-1.0 / (0.025 * sr)).exp();
    let slow_a = (-1.0 / (0.020 * sr)).exp();
    let slow_r = (-1.0 / (0.140 * sr)).exp();
    let gain_smooth = (-1.0 / (0.002 * sr)).exp();

    let mut env_fast = 0.0f64;
    let mut env_slow = 0.0f64;
    let mut gain = 1.0f64;

    for i in 0..buf.len() {
        let x = buf.left[i].abs().max(buf.right[i].abs()) as f64;
        env_fast = if x > env_fast {
            fast_a * env_fast + (1.0 - fast_a) * x
        } else {
            fast_r * env_fast + (1.0 - fast_r) * x
        };
        env_slow = if x > env_slow {
            slow_a * env_slow + (1.0 - slow_a) * x
        } else {
            slow_r * env_slow + (1.0 - slow_r) * x
        };
        let norm = (env_fast + env_slow + 1e-4).max(1e-4);
        let diff = (env_fast - env_slow) / norm; // >0 = transient attack, <0 = sustain/release tail
        let delta_db = if diff > 0.0 {
            diff * atk * 14.0
        } else {
            (-diff) * sus * 10.0
        };
        let target = db_to_linear(delta_db.clamp(-18.0, 18.0));
        gain = gain_smooth * gain + (1.0 - gain_smooth) * target;
        buf.left[i] = ((buf.left[i] as f64 * gain).clamp(-2.0, 2.0)) as f32;
        buf.right[i] = ((buf.right[i] as f64 * gain).clamp(-2.0, 2.0)) as f32;
    }
}

/// 3-band parallel resonant Formant Filter Bank (creature roars, mechs, vocal/choral sci-fi textures).
pub fn formant(buf: &mut AudioBuffer, shape: &str, mix: f64, shift: f64) {
    if buf.is_empty() {
        return;
    }
    let sr = buf.sample_rate as f64;
    let nyq = sr * 0.44;
    let mix = mix.clamp(0.0, 1.0);
    let shift = shift.clamp(0.4, 2.5);

    // (F1, F2, F3) center frequencies & Q values
    let (f1, f2, f3, q): (f64, f64, f64, f64) = match shape.to_ascii_lowercase().as_str() {
        "a" | "ah" => (730.0, 1090.0, 2440.0, 6.5),
        "e" | "eh" => (530.0, 1840.0, 2480.0, 7.0),
        "i" | "ee" => (270.0, 2290.0, 3010.0, 7.5),
        "o" | "oh" => (570.0, 840.0, 2410.0, 6.5),
        "u" | "oo" => (300.0, 870.0, 2240.0, 6.5),
        "growl" | "beast" | "roar" => (340.0, 880.0, 1950.0, 5.5),
        "metal" | "mech" | "robot" => (480.0, 1420.0, 3150.0, 9.0),
        _ => (600.0, 1200.0, 2500.0, 6.5),
    };

    let bq1 = biquad_peaking(sr, (f1 * shift).clamp(80.0, nyq), q, 14.0);
    let bq2 = biquad_peaking(sr, (f2 * shift).clamp(120.0, nyq), q, 12.0);
    let bq3 = biquad_peaking(sr, (f3 * shift).clamp(200.0, nyq), q, 10.0);

    let mut s1l = [0.0f64; 2];
    let mut s1r = [0.0f64; 2];
    let mut s2l = [0.0f64; 2];
    let mut s2r = [0.0f64; 2];
    let mut s3l = [0.0f64; 2];
    let mut s3r = [0.0f64; 2];

    for i in 0..buf.len() {
        let xl = buf.left[i] as f64;
        let xr = buf.right[i] as f64;
        let wl = (bq1.tick(xl, &mut s1l) + bq2.tick(xl, &mut s2l) + bq3.tick(xl, &mut s3l)) * 0.28;
        let wr = (bq1.tick(xr, &mut s1r) + bq2.tick(xr, &mut s2r) + bq3.tick(xr, &mut s3r)) * 0.28;
        buf.left[i] = (xl * (1.0 - mix) + wl.tanh() * mix) as f32;
        buf.right[i] = (xr * (1.0 - mix) + wr.tanh() * mix) as f32;
    }
}

/// Damped stereo Comb Resonator: turns impacts/noise into metallic blade rings, lasers & sci-fi chimes.
pub fn comb(buf: &mut AudioBuffer, freq_hz: f64, feedback: f64, damp: f64, mix: f64) {
    if buf.is_empty() {
        return;
    }
    let sr = buf.sample_rate as f64;
    let fb = feedback.clamp(-0.96, 0.96);
    let damp = damp.clamp(0.0, 0.92);
    let mix = mix.clamp(0.0, 1.0);
    let d_l = (sr / freq_hz.clamp(25.0, 4000.0)).round().max(4.0) as usize;
    // Slightly detuned R delay gives natural metallic stereo shimmer
    let d_r = ((d_l as f64) * 1.007).round().max(4.0) as usize;
    let mut dl = vec![0.0f64; d_l];
    let mut dr = vec![0.0f64; d_r];
    let mut il = 0usize;
    let mut ir = 0usize;
    let mut lp_l = 0.0f64;
    let mut lp_r = 0.0f64;

    for i in 0..buf.len() {
        let xl = buf.left[i] as f64;
        let xr = buf.right[i] as f64;

        let yl = dl[il];
        lp_l = yl * (1.0 - damp) + lp_l * damp;
        dl[il] = (xl + lp_l * fb).clamp(-4.0, 4.0);
        il = (il + 1) % d_l;

        let yr = dr[ir];
        lp_r = yr * (1.0 - damp) + lp_r * damp;
        dr[ir] = (xr + lp_r * fb).clamp(-4.0, 4.0);
        ir = (ir + 1) % d_r;

        buf.left[i] = (xl * (1.0 - mix * 0.5) + yl * mix * 0.75) as f32;
        buf.right[i] = (xr * (1.0 - mix * 0.5) + yr * mix * 0.75) as f32;
    }
}

/// Psychoacoustic Haas Stereo Widener (delays right channel 4-25 ms with gentle HF smoothing).
pub fn haas(buf: &mut AudioBuffer, delay_ms: f64, mix: f64) {
    if buf.is_empty() {
        return;
    }
    let sr = buf.sample_rate as f64;
    let d = ((delay_ms.clamp(2.0, 30.0) * 0.001 * sr).round() as usize).max(1);
    let mix = mix.clamp(0.0, 1.0) as f32;
    let orig_r = buf.right.clone();
    for i in 0..buf.len() {
        let delayed = if i >= d { orig_r[i - d] } else { 0.0 };
        buf.right[i] = orig_r[i] * (1.0 - mix) + delayed * mix;
    }
}
