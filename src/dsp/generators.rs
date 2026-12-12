//! Anti-aliased oscillators, physical modeling, FM, percussion, noise, and chord generators.

use crate::dsp::{AudioBuffer, ModCurve, Rng, TAU, parse_chord_hz};

#[inline]
fn poly_blep(t: f64, dt: f64) -> f64 {
    if dt <= 0.0 {
        return 0.0;
    }
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

pub fn sine(sample_rate: u32, frames: usize, freq: f64, phase_offset: f64) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let dt = freq.max(0.0) / sample_rate as f64;
    let mut phase = phase_offset.rem_euclid(1.0);
    for _ in 0..frames {
        out.push((TAU * phase).sin() as f32);
        phase = (phase + dt) % 1.0;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Anti-aliased PolyBLEP sawtooth oscillator.
pub fn saw(sample_rate: u32, frames: usize, freq: f64) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let dt = (freq.max(0.0) / sample_rate as f64).min(0.49);
    let mut phase = 0.0f64;
    for _ in 0..frames {
        let mut s = 2.0 * phase - 1.0;
        s -= poly_blep(phase, dt);
        out.push(s as f32);
        phase += dt;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Anti-aliased PolyBLEP pulse/square oscillator (DC-compensated for arbitrary pulse widths).
pub fn pulse(sample_rate: u32, frames: usize, freq: f64, pw: f64) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let dt = (freq.max(0.0) / sample_rate as f64).min(0.49);
    let pw = pw.clamp(0.05, 0.95);
    let dc_offset = 2.0 * pw - 1.0;
    let mut phase = 0.0f64;
    for _ in 0..frames {
        let mut s = if phase < pw { 1.0 } else { -1.0 };
        s += poly_blep(phase, dt);
        s -= poly_blep((phase - pw).rem_euclid(1.0), dt);
        out.push(((s - dc_offset) * 0.92) as f32);
        phase += dt;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Leaky-integrated PolyBLEP triangle oscillator (clean harmonics, minimal aliasing).
pub fn triangle(sample_rate: u32, frames: usize, freq: f64) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let dt = (freq.max(0.0) / sample_rate as f64).min(0.49);
    let mut phase = 0.0f64;
    let mut last = 0.0f64;
    for _ in 0..frames {
        let mut sq = if phase < 0.5 { 1.0 } else { -1.0 };
        sq += poly_blep(phase, dt);
        sq -= poly_blep((phase + 0.5) % 1.0, dt);
        // Leaky integration scaled by 4*dt
        last = dt * 4.0 * sq + (1.0 - dt * 0.5).clamp(0.9, 0.9999) * last;
        out.push(last.clamp(-1.0, 1.0) as f32);
        phase += dt;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

#[derive(Debug, Clone, Copy)]
pub enum NoiseColor {
    White,
    Pink,
    Brown,
}

/// Deterministic white, pink (Paul Kellet filter), or brown noise.
pub fn noise(sample_rate: u32, frames: usize, color: NoiseColor, rng: &mut Rng) -> AudioBuffer {
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);

    // Slight stereo decorrelation makes noise sound natural and spacious
    let mut rng_r = rng.fork(0x517C_C1B7);

    let gen_channel = |r: &mut Rng, dst: &mut Vec<f32>| match color {
        NoiseColor::White => {
            for _ in 0..frames {
                dst.push(r.next_bipolar() as f32);
            }
        }
        NoiseColor::Pink => {
            let (mut b0, mut b1, mut b2, mut b3, mut b4, mut b5, mut b6) =
                (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            for _ in 0..frames {
                let w = r.next_bipolar();
                b0 = 0.99886 * b0 + w * 0.0555179;
                b1 = 0.99332 * b1 + w * 0.0750759;
                b2 = 0.96900 * b2 + w * 0.1538520;
                b3 = 0.86650 * b3 + w * 0.3104856;
                b4 = 0.55000 * b4 + w * 0.5329522;
                b5 = -0.7616 * b5 - w * 0.0168980;
                let pink = (b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362) * 0.11;
                b6 = w * 0.115926;
                dst.push(pink.clamp(-1.0, 1.0) as f32);
            }
        }
        NoiseColor::Brown => {
            let mut acc = 0.0f64;
            for _ in 0..frames {
                let w = r.next_bipolar();
                acc = (acc + 0.02 * w) / 1.02;
                dst.push((acc * 3.5).clamp(-1.0, 1.0) as f32);
            }
        }
    };

    gen_channel(rng, &mut left);
    gen_channel(&mut rng_r, &mut right);
    AudioBuffer {
        sample_rate,
        left,
        right,
    }
}

/// Phase-modulation FM synthesizer with exponential modulation index decay.
pub fn fm(
    sample_rate: u32,
    frames: usize,
    carrier_hz: f64,
    ratio: f64,
    index: f64,
    mod_decay_sec: f64,
) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let c_dt = carrier_hz.max(0.0) / sr;
    let m_dt = (carrier_hz * ratio).max(0.0) / sr;
    let decay_rate = if mod_decay_sec > 0.001 {
        (-4.6 / (mod_decay_sec * sr)).exp()
    } else {
        1.0
    };
    let mut c_phase = 0.0f64;
    let mut m_phase = 0.0f64;
    let mut cur_idx = index;

    for _ in 0..frames {
        let mod_sig = (TAU * m_phase).sin();
        let s = (TAU * c_phase + cur_idx * mod_sig).sin();
        out.push(s as f32);
        c_phase = (c_phase + c_dt) % 1.0;
        m_phase = (m_phase + m_dt) % 1.0;
        if mod_decay_sec > 0.001 {
            cur_idx *= decay_rate;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Karplus-Strong physical modeling plucked string with fractional delay & brightness control.
pub fn pluck(
    sample_rate: u32,
    frames: usize,
    freq: f64,
    decay: f64,
    brightness: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    let freq = freq.clamp(25.0, sample_rate as f64 * 0.4);
    let period_f = sample_rate as f64 / freq;
    let delay_len = (period_f.floor() as usize).max(2);
    let frac = (period_f - delay_len as f64).clamp(0.0, 0.999);
    let decay = decay.clamp(0.85, 0.9995);
    let bright = brightness.clamp(0.05, 0.98);

    // Filtered noise burst excitation (DC-removed so low notes stay punchy)
    let mut ring = vec![0.0f64; delay_len];
    let mut mean = 0.0;
    let mut lp = 0.0;
    for slot in &mut ring {
        let raw = rng.next_bipolar();
        lp = lp + bright * (raw - lp);
        *slot = lp;
        mean += lp;
    }
    mean /= delay_len as f64;
    for slot in &mut ring {
        *slot -= mean;
    }

    let mut out = Vec::with_capacity(frames);
    let mut idx = 0usize;
    let mut prev_out = 0.0f64;
    let mut allpass_state = 0.0f64;
    let ap_coeff = (1.0 - frac) / (1.0 + frac);

    for _ in 0..frames {
        let cur = ring[idx];
        // One-pole lowpass damping controlled by brightness
        let damped = (cur * bright + prev_out * (1.0 - bright)) * decay;
        prev_out = cur;
        // First-order Thiran allpass for accurate micro-tuning
        let tuned = ap_coeff * (damped - allpass_state) + prev_out * 0.0 + damped * (1.0 - ap_coeff)
            + allpass_state * ap_coeff;
        allpass_state = tuned;
        ring[idx] = (0.5 * damped + 0.5 * tuned).clamp(-1.5, 1.5);
        out.push(cur.clamp(-1.0, 1.0) as f32);
        idx = (idx + 1) % delay_len;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Open bore waveguide. The loop filter is a symmetric three-tap FIR (one
/// sample of phase delay) followed by a first-order Thiran allpass. Matching
/// phase at the fundamental rather than at DC keeps the top octave in tune.
#[allow(clippy::too_many_arguments)]
pub fn pipe(
    sample_rate: u32,
    frames: usize,
    freq: f64,
    breath: f64,
    jet: f64,
    bright: f64,
    vibrato: f64,
    decay: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    let finite = |v: f64, default| if v.is_finite() { v } else { default };
    let sr = sample_rate.clamp(8000, 192000) as f64;
    let hz = finite(freq, 440.0).clamp(20.0, sr * 0.2);
    let period = sr / hz;
    let frames = frames.min(crate::dsp::MAX_BUFFER_FRAMES);
    let breath = finite(breath, 0.0).clamp(0.0, 1.0);
    let jet = finite(jet, 0.5).clamp(0.0, 1.0);
    let bright = finite(bright, 0.5).clamp(0.0, 1.0);
    let decay = finite(decay, 1.0).clamp(0.02, 30.0);
    let gain = (-std::f64::consts::LN_10 * 2.0 / (hz * decay)).exp().min(0.9985);
    // Keep fractional delay in [0.5,1.5) so the allpass pole stays away
    // from the unit circle, including when the period is an integer.
    let size = (period - 1.5).floor() as usize;
    let frac = period - size as f64 - 1.0;
    let half = std::f64::consts::PI / period;
    let d = (half * frac).tan() / half.tan();
    let a = (1.0 - d) / (1.0 + d);
    let loss = (0.02 + 0.21 * (1.0 - bright)) * (period / 100.0).powi(2).min(1.0);
    let mut bore = vec![0.0; size];
    let (mut p1, mut p2, mut ap) = (0.0, 0.0, 0.0);
    let (mut air, mut dc) = (0.0, 0.0);
    let air_coeff = 1.0 - (-TAU * (800.0 + 4000.0 * bright) / sr).exp();
    let dc_coeff = 1.0 - (-TAU * 180.0 / sr).exp();
    // Vibrato modulates the radiation tap only, not the lossless feedback
    // path. The maximum slope of the variable delay sets the pitch excursion.
    let rate = 5.2;
    let depth = finite(vibrato, 0.0).clamp(0.0, 60.0);
    let excursion = (2f64.powf(depth / 1200.0) - 1.0) * sr / (TAU * rate);
    let mut tap = vec![0.0; (2.0 * excursion).ceil() as usize + 2];
    let mut out = Vec::with_capacity(frames);
    for i in 0..frames {
        let t = i as f64 / sr;
        let y = bore[i % size];
        let damp = p1 + loss * (y + p2 - 2.0 * p1);
        (p2, p1) = (p1, y);
        let reflected = a * damp + ap;
        ap = damp - a * reflected;
        // One bipolar jet pulse excites the pipe, then filtered turbulence.
        // The antisymmetric pulse carries no steady pressure into the bore.
        let phase = TAU * t * hz;
        let pulse = if phase < TAU {
            let flow = phase.sin() * (1.0 + jet * 0.78 * phase.cos());
            0.55 * ((1.0 + 2.5 * jet) * flow).tanh()
        } else {
            0.0
        };
        air += air_coeff * (rng.next_bipolar() - air);
        dc += dc_coeff * (air - dc);
        let wind = breath * 0.06 * (air - dc) * (-4.6 * t / decay).exp();
        bore[i % size] = (pulse + wind + gain * reflected).clamp(-1.0, 1.0);
        let len = tap.len();
        tap[i % len] = reflected;
        let delay = excursion * (1.0 - (TAU * rate * t).cos());
        let k = (i + len - delay.floor() as usize) % len;
        let v = tap[k] + delay.fract() * (tap[(k + len - 1) % len] - tap[k]);
        let smooth = |v: f64| {
            let u = v.min(1.0);
            u * u * (3.0 - 2.0 * u)
        };
        let env = smooth(t / 0.012) * smooth((frames - 1 - i) as f64 / (sr * 0.025));
        out.push((v.clamp(-0.95, 0.95) * env) as f32);
    }
    AudioBuffer::from_mono(sample_rate, out)
}

#[cfg(test)]
mod pipe_tests {
    use super::*;

    #[test]
    fn pipe_tracks_fractional_periods_across_octaves() {
        let mut worst = 0.0f64;
        for sr in [44100, 48000] {
            for note in [55.0, 110.0, 220.0, 261.6256, 440.0, 880.0, 1760.0, 3520.0] {
                let b = pipe(sr, sr as usize, note, 0.0, 0.45, 0.65, 0.0, 3.0, &mut Rng::new(1));
                // Estimate pitch from interpolated rising zero crossings, not
                // the (known) delay length. Exclude the attack and release.
                let crossings: Vec<_> = b.left[sr as usize / 10..sr as usize * 7 / 10]
                    .windows(2).enumerate()
                    .filter(|(_, y)| y[0] <= 0.0 && y[1] > 0.0)
                    .map(|(i, y)| i as f64 + f64::from(-y[0] / (y[1] - y[0])))
                    .collect();
                assert!(crossings.len() > 20, "{note} Hz: {}", crossings.len());
                let measured = sr as f64 * (crossings.len() - 1) as f64 / (crossings.last().unwrap() - crossings[0]);
                let cents = (1200.0 * (measured / note).log2()).abs();
                assert!(cents < 1.0, "{note} -> {measured} at {sr}: {cents} cents");
                worst = worst.max(cents);
            }
        }
        println!("pipe: worst pitch error {worst:.4} cents");
    }

    #[test]
    fn pipe_stays_bounded_at_extremes_and_releases_to_silence() {
        for v in [f64::NAN, f64::INFINITY, -1e100, 0.0, 1e100] {
            for sr in [8000, 44100, 192000] {
                let b = pipe(sr, 65536, v, v, v, v, v, v, &mut Rng::new(9));
                assert!(b.left.iter().all(|x| x.is_finite() && x.abs() <= 0.951));
                assert_eq!((b.left[0], b.left[b.len() - 1]), (0.0, 0.0));
            }
        }
        let b = pipe(44100, 44100, 440.0, 0.0, 0.8, 1.0, 0.0, 0.3, &mut Rng::new(3));
        assert!(b.peak_linear() > 0.1);
        assert!(b.left[35000..].iter().all(|x| x.abs() < 1e-4));
        assert!(pipe(8000, 0, 440.0, 0.0, 0.0, 1.0, 0.0, 1.0, &mut Rng::new(1)).is_empty());
    }
}

/// Frequency sweep (linear or exponential curve) — ideal for lasers, UI transitions, risers, impacts.
pub fn chirp(
    sample_rate: u32,
    frames: usize,
    start_hz: f64,
    end_hz: f64,
    exponential: bool,
) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let start_hz = start_hz.max(1.0);
    let end_hz = end_hz.max(1.0);
    let mut phase = 0.0f64;
    let denom = frames.max(1) as f64;

    for i in 0..frames {
        let t = i as f64 / denom;
        let freq = if exponential {
            start_hz * (end_hz / start_hz).powf(t)
        } else {
            start_hz + (end_hz - start_hz) * t
        };
        out.push((TAU * phase).sin() as f32);
        phase = (phase + freq / sr) % 1.0;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Analog/electronic kick drum synthesizer (exponential pitch drop + sub body + click transient).
pub fn kick(
    sample_rate: u32,
    frames: usize,
    start_hz: f64,
    end_hz: f64,
    decay_sec: f64,
    punch: f64,
) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let decay_sec = decay_sec.max(0.03);
    let punch = punch.clamp(0.0, 1.5);
    let mut phase = 0.0f64;

    for i in 0..frames {
        let t = i as f64 / sr;
        let pitch_env = (-t / (0.022 + 0.03 * (1.0 - punch.min(1.0)))).exp();
        let freq = end_hz + (start_hz - end_hz) * pitch_env;
        let amp_env = (-t / decay_sec).exp() * (1.0 - (-t / 0.0012).exp());
        let click = (-t / 0.003).exp() * (TAU * 1800.0 * t).sin() * 0.25 * punch;
        let body = (TAU * phase).sin() * amp_env;
        let driven = ((body + click) * (1.0 + 0.8 * punch)).tanh();
        out.push(driven as f32);
        phase = (phase + freq / sr) % 1.0;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Snare drum synthesizer (dual resonant drum body + crisp high-passed noise snap).
pub fn snare(
    sample_rate: u32,
    frames: usize,
    tone_hz: f64,
    snappy: f64,
    decay_sec: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let decay_sec = decay_sec.max(0.03);
    let snappy = snappy.clamp(0.0, 1.5);
    let mut p1 = 0.0f64;
    let mut p2 = 0.0f64;
    let mut hp_l = 0.0f64;
    let mut hp_r = 0.0f64;
    let mut lp_l = 0.0f64;
    let mut lp_r = 0.0f64;
    let mut prev_l = 0.0f64;
    let mut prev_r = 0.0f64;
    let lp_a = 1.0 - (-TAU * 8200.0 / sr).exp();
    let mut rng_r = rng.fork(0x99A1);

    for i in 0..frames {
        let t = i as f64 / sr;
        let body_env = (-t / (decay_sec * 0.45)).exp();
        let noise_env = (-t / decay_sec).exp() * (1.0 - (-t / 0.0012).exp());
        let f1 = tone_hz * (1.0 + 0.45 * (-t / 0.015).exp());
        let f2 = tone_hz * 1.58;
        let body = ((TAU * p1).sin() * 0.7 + (TAU * p2).sin() * 0.3) * body_env;
        p1 = (p1 + f1 / sr) % 1.0;
        p2 = (p2 + f2 / sr) % 1.0;

        let nl = rng.next_bipolar();
        let nr = rng_r.next_bipolar();
        // Band-limited snare wires (~1.8 kHz - 8.2 kHz): crisp snap without Nyquist static fizz
        hp_l = 0.76 * (hp_l + nl - prev_l);
        prev_l = nl;
        lp_l += lp_a * (hp_l - lp_l);

        hp_r = 0.76 * (hp_r + nr - prev_r);
        prev_r = nr;
        lp_r += lp_a * (hp_r - lp_r);

        let sl = (body * 0.68 + lp_l * noise_env * snappy * 0.62).tanh();
        let sr_s = (body * 0.68 + lp_r * noise_env * snappy * 0.62).tanh();
        left.push(sl as f32);
        right.push(sr_s as f32);
    }
    AudioBuffer {
        sample_rate,
        left,
        right,
    }
}

/// Classic TR-808 style 6-oscillator inharmonic metallic hi-hat.
pub fn hat(sample_rate: u32, frames: usize, decay_sec: f64, metallic: f64, rng: &mut Rng) -> AudioBuffer {
    const RATIOS: [f64; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let decay_sec = decay_sec.max(0.015);
    let metallic = metallic.clamp(0.0, 1.0);
    let mut phases = [0.0f64; 6];
    let mut hp1 = 0.0f64;
    let mut prev1 = 0.0f64;
    let mut hp2 = 0.0f64;
    let mut prev2 = 0.0f64;
    let mut lp = 0.0f64;
    let lp_a = 1.0 - (-TAU * 12_000.0 / sr).exp();

    for i in 0..frames {
        let t = i as f64 / sr;
        let env = (-t / decay_sec).exp() * (1.0 - (-t / 0.001).exp());
        let mut metal = 0.0;
        for (k, &f) in RATIOS.iter().enumerate() {
            let dt = (f * 3.1) / sr;
            let sq = if phases[k] < 0.5 { 1.0 } else { -1.0 }
                + poly_blep(phases[k], dt)
                - poly_blep((phases[k] + 0.5) % 1.0, dt);
            metal += sq;
            phases[k] = (phases[k] + dt) % 1.0;
        }
        metal /= 6.0;
        let raw = metal * metallic + rng.next_bipolar() * (1.0 - metallic * 0.65) * 0.45;
        // 2-stage bright high-pass + gentle 12 kHz silky air ceiling
        hp1 = 0.72 * (hp1 + raw - prev1);
        prev1 = raw;
        hp2 = 0.72 * (hp2 + hp1 - prev2);
        prev2 = hp1;
        lp += lp_a * (hp2 - lp);
        out.push((lp * env * 1.15).tanh() as f32);
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Glassy/metallic bell synthesizer (additive + FM overtones).
pub fn bell(sample_rate: u32, frames: usize, freq: f64, decay_sec: f64) -> AudioBuffer {
    let partials: &[(f64, f64, f64)] = &[
        (1.0, 1.0, 1.0),
        (2.0, 0.52, 0.72),
        (2.756, 0.34, 0.52),
        (4.07, 0.18, 0.35),
        (5.404, 0.11, 0.22),
    ];
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let decay_sec = decay_sec.max(0.05);
    let mut phases = [0.0f64; 5];

    for i in 0..frames {
        let t = i as f64 / sr;
        let attack = 1.0 - (-t / 0.002).exp();
        let mut s = 0.0;
        for (k, &(ratio, amp, d_mul)) in partials.iter().enumerate() {
            if (freq * ratio).abs() >= sr * 0.48 {
                break;
            }
            let env = (-t / (decay_sec * d_mul)).exp();
            s += (TAU * phases[k]).sin() * amp * env;
            phases[k] = (phases[k] + (freq * ratio) / sr) % 1.0;
        }
        out.push((s * attack * 0.5).clamp(-1.0, 1.0) as f32);
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Rich stereo detuned multi-voice chord pad.
pub fn pad(
    sample_rate: u32,
    frames: usize,
    chord: &str,
    detune_cents: f64,
    voices: usize,
    rng: &mut Rng,
) -> Result<AudioBuffer, String> {
    let notes = parse_chord_hz(chord, 3)
        .ok_or_else(|| format!("Unknown chord or note '{}'", chord))?;
    let voices = voices.clamp(1, 7);
    let mut left = vec![0.0f64; frames];
    let mut right = vec![0.0f64; frames];
    let sr = sample_rate as f64;
    let total_voices = (notes.len() * voices) as f64;
    let norm = 0.85 / total_voices.sqrt();

    for &note_hz in &notes {
        for v in 0..voices {
            let spread = if voices == 1 {
                0.0
            } else {
                (v as f64 / (voices - 1) as f64) * 2.0 - 1.0
            };
            let cents = spread * detune_cents;
            let f = note_hz * 2.0_f64.powf(cents / 1200.0);
            let dt = (f / sr).min(0.49);
            let mut phase = (rng.next_bipolar() + 1.0) * 0.5;
            // Stereo spread across voices
            let pan = (spread * 0.65).clamp(-1.0, 1.0);
            let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
            let gl = angle.cos() * norm;
            let gr = angle.sin() * norm;

            for i in 0..frames {
                let mut s = 2.0 * phase - 1.0;
                s -= poly_blep(phase, dt);
                // Blend warm sine fundamental so chords stay lush even before filtering
                let warm = 0.65 * s + 0.35 * (TAU * phase).sin();
                left[i] += warm * gl;
                right[i] += warm * gr;
                phase += dt;
                if phase >= 1.0 {
                    phase -= 1.0;
                }
            }
        }
    }

    Ok(AudioBuffer {
        sample_rate,
        left: left.into_iter().map(|v| v as f32).collect(),
        right: right.into_iter().map(|v| v as f32).collect(),
    })
}

/// Modes of a struck material: (frequency ratio, relative amplitude, relative decay).
pub(crate) fn modal_table(material: &str) -> &'static [(f64, f64, f64)] {
    match material.to_ascii_lowercase().as_str() {
        "wood" => &[
            (1.00, 1.00, 1.00),
            (2.76, 0.45, 0.58),
            (4.12, 0.24, 0.34),
            (5.43, 0.14, 0.22),
            (7.18, 0.08, 0.14),
        ],
        "marimba" => &[
            (1.00, 1.00, 1.00),
            (4.00, 0.42, 0.55),
            (9.98, 0.16, 0.25),
            (16.2, 0.06, 0.12),
        ],
        "glass" => &[
            (1.00, 1.00, 1.00),
            (2.32, 0.55, 0.78),
            (3.86, 0.34, 0.58),
            (5.49, 0.20, 0.42),
            (7.35, 0.12, 0.28),
            (9.21, 0.07, 0.18),
        ],
        "ceramic" => &[
            (1.00, 1.00, 1.00),
            (1.89, 0.62, 0.65),
            (3.14, 0.38, 0.40),
            (4.71, 0.22, 0.25),
            (6.48, 0.12, 0.15),
        ],
        "metal" => &[
            (1.00, 1.00, 1.00),
            (1.58, 0.72, 0.88),
            (2.41, 0.54, 0.74),
            (3.19, 0.42, 0.60),
            (4.53, 0.30, 0.46),
            (6.12, 0.22, 0.34),
            (7.89, 0.15, 0.24),
        ],
        "stone" => &[
            (1.00, 1.00, 1.00),
            (1.43, 0.65, 0.55),
            (2.19, 0.40, 0.32),
            (3.07, 0.25, 0.20),
            (4.31, 0.15, 0.12),
        ],
        _ => &[
            // Default glassy bell
            (1.00, 1.00, 1.00),
            (2.00, 0.55, 0.75),
            (2.76, 0.38, 0.55),
            (4.07, 0.20, 0.38),
            (5.40, 0.12, 0.24),
        ],
    }
}

/// Physical Modal Resonator Bank: excites a set of material-specific resonant modes
/// with a short physical strike impulse (realistic wood, glass, ceramic, metal, stone, marimba).
pub fn modal(
    sample_rate: u32,
    frames: usize,
    base_hz: f64,
    material: &str,
    decay_sec: f64,
    strike: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    let modes = modal_table(material);
    let sr = sample_rate as f64;
    let nyquist = sr * 0.46;
    let decay_sec = decay_sec.max(0.012);
    let strike = strike.clamp(0.05, 1.0);
    let strike_len = ((0.002 + (1.0 - strike) * 0.006) * sr).round() as usize;

    // Generate short physical mallet/impact exciter impulse
    let mut exciter = vec![0.0f64; frames];
    let mut lp = 0.0;
    for i in 0..strike_len.min(frames) {
        let env = (std::f64::consts::PI * (i as f64 / strike_len.max(1) as f64)).sin();
        let raw = rng.next_bipolar() * 0.6 + env * 0.8;
        lp = lp + (0.25 + 0.7 * strike) * (raw - lp);
        exciter[i] = lp * env;
    }

    let mut left = vec![0.0f64; frames];
    let mut right = vec![0.0f64; frames];

    // Bank of damped 2-pole resonators (with subtle L/R stereo modal detuning)
    for (m_idx, &(ratio, amp, d_mul)) in modes.iter().enumerate() {
        let freq = base_hz * ratio;
        if freq <= 20.0 || freq >= nyquist {
            continue;
        }
        let mode_decay = (decay_sec * d_mul).max(0.006);
        let radius = (-4.6 / (mode_decay * sr)).exp().clamp(0.5, 0.99995);

        let pan = if m_idx == 0 {
            0.0
        } else if m_idx % 2 == 0 {
            0.22
        } else {
            -0.22
        };
        let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
        let gl = angle.cos() * amp;
        let gr = angle.sin() * amp;

        let omega = TAU * freq / sr;
        let a1 = -2.0 * radius * omega.cos();
        let a2 = radius * radius;
        let gain = (1.0 - radius) * 2.4;

        let mut y1 = 0.0f64;
        let mut y2 = 0.0f64;
        for i in 0..frames {
            let y = gain * exciter[i] - a1 * y1 - a2 * y2;
            y2 = y1;
            y1 = y;
            left[i] += y * gl;
            right[i] += y * gr;
        }
    }

    // Soft-normalize resonator bank so strike amplitude stays musical
    let peak = left
        .iter()
        .chain(right.iter())
        .fold(0.0f64, |acc, &v| acc.max(v.abs()));
    let scale = if peak > 1e-6 { 0.88 / peak } else { 1.0 };

    AudioBuffer {
        sample_rate,
        left: left.into_iter().map(|v| (v * scale) as f32).collect(),
        right: right.into_iter().map(|v| (v * scale) as f32).collect(),
    }
}

/// Time-varying additive SMS partial bank synthesizer.
/// `spec` format: `"freqHz:a0,a1,a2,...; freqHz:a0,a1,...;"` where amplitudes are 0..100.
/// Supports independent real-time pitch scaling (`pitch`), spectral brightness tilt (`bright`),
/// and stereo micro-spread (`width`) without time-stretch artifacts.
pub fn partials(
    sample_rate: u32,
    frames: usize,
    spec: &str,
    pitch: f64,
    bright: f64,
    width: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    let mut left = vec![0.0f64; frames];
    let mut right = vec![0.0f64; frames];
    if frames == 0 {
        return AudioBuffer::silence(sample_rate, 0);
    }

    let sr = sample_rate as f64;
    let nyquist = sr * 0.48;
    let pitch = pitch.clamp(0.125, 8.0);
    let bright = bright.clamp(0.15, 3.0);
    let width = width.clamp(0.0, 1.0);

    // Parse partial tracks: "freq:a0,a1,a2,..."
    let mut tracks: Vec<(f64, Vec<f64>)> = Vec::new();
    for entry in spec.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((f_str, amps_str)) = entry.split_once(':') else {
            continue;
        };
        let Ok(base_hz) = f_str.trim().parse::<f64>() else {
            continue;
        };
        let hz = base_hz * pitch;
        if !(20.0..nyquist).contains(&hz) {
            continue;
        }
        let amps: Vec<f64> = amps_str
            .split(',')
            .filter_map(|s| s.trim().parse::<f64>().ok())
            .map(|v| (v.clamp(0.0, 100.0)) * 0.01)
            .collect();
        if !amps.is_empty() {
            tracks.push((hz, amps));
        }
    }

    if tracks.is_empty() {
        return AudioBuffer::silence(sample_rate, frames);
    }

    let denom_frames = (frames.saturating_sub(1)).max(1) as f64;
    for (idx, (hz, amps)) in tracks.iter().enumerate() {
        // Spectral brightness tilt around 900 Hz pivot
        let tilt = (hz / 900.0).powf((bright - 1.0) * 0.65).clamp(0.08, 4.5);
        // Subtle stereo spread for upper partials so the resynthesis feels spacious
        let pan = if idx < 2 {
            0.0
        } else if idx % 2 == 0 {
            0.35 * width
        } else {
            -0.35 * width
        };
        let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
        let gl = angle.cos() * tilt;
        let gr = angle.sin() * tilt;

        let inc = TAU * hz / sr;
        let mut phase = (rng.next_bipolar() * 0.5 + 0.5) * TAU;
        let last_a = amps.len() - 1;

        for i in 0..frames {
            let env = if last_a == 0 {
                amps[0]
            } else {
                let pos = (i as f64 / denom_frames) * last_a as f64;
                let k0 = (pos as usize).min(last_a);
                let k1 = (k0 + 1).min(last_a);
                let frac = pos - k0 as f64;
                amps[k0] * (1.0 - frac) + amps[k1] * frac
            };
            if env > 1e-4 {
                let s = phase.sin() * env;
                left[i] += s * gl;
                right[i] += s * gr;
            }
            phase += inc;
            if phase >= TAU {
                phase -= TAU;
            }
        }
    }

    // Gentle 3ms head/tail de-click fade + headroom normalization
    let fade_n = ((sr * 0.003) as usize).min(frames / 4);
    for i in 0..fade_n {
        let g = i as f64 / fade_n.max(1) as f64;
        left[i] *= g;
        right[i] *= g;
        let tail = frames - 1 - i;
        left[tail] *= g;
        right[tail] *= g;
    }

    let peak = left
        .iter()
        .chain(right.iter())
        .fold(0.0f64, |acc, &v| acc.max(v.abs()));
    let scale = if peak > 1e-6 { 0.85 / peak } else { 1.0 };

    AudioBuffer {
        sample_rate,
        left: left.into_iter().map(|v| (v * scale) as f32).collect(),
        right: right.into_iter().map(|v| (v * scale) as f32).collect(),
    }
}

/// Time-varying shaped pink-noise residual texture (for SMS transient/breath/percussion layers).
/// `env_spec` is comma-separated 0..100 amplitudes across the buffer duration.
pub fn residual(
    sample_rate: u32,
    frames: usize,
    env_spec: &str,
    rng: &mut Rng,
) -> AudioBuffer {
    let mut buf = noise(sample_rate, frames, NoiseColor::Pink, rng);
    let amps: Vec<f64> = env_spec
        .split(',')
        .filter_map(|s| s.trim().parse::<f64>().ok())
        .map(|v| (v.clamp(0.0, 100.0)) * 0.01)
        .collect();
    if amps.is_empty() || frames == 0 {
        return buf;
    }
    let last_a = amps.len() - 1;
    let denom = (frames.saturating_sub(1)).max(1) as f64;
    for i in 0..frames {
        let env = if last_a == 0 {
            amps[0]
        } else {
            let pos = (i as f64 / denom) * last_a as f64;
            let k0 = (pos as usize).min(last_a);
            let k1 = (k0 + 1).min(last_a);
            let frac = pos - k0 as f64;
            amps[k0] * (1.0 - frac) + amps[k1] * frac
        };
        buf.left[i] *= env as f32;
        buf.right[i] *= env as f32;
    }
    buf
}

/// Classic stereo detuned PolyBLEP supersaw (JP-8000 / Trance / Techno rave stack).
pub fn supersaw(
    sample_rate: u32,
    frames: usize,
    freq_hz: f64,
    voices: usize,
    detune_cents: f64,
    stereo_width: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    let voices = voices.clamp(1, 9);
    let detune_cents = detune_cents.clamp(0.0, 80.0);
    let width = stereo_width.clamp(0.0, 1.0);
    let sr = sample_rate as f64;
    let mut left = vec![0.0f64; frames];
    let mut right = vec![0.0f64; frames];
    let norm = 0.85 / (voices as f64).sqrt();

    for v in 0..voices {
        let spread = if voices == 1 {
            0.0
        } else {
            let lin = (v as f64 / (voices - 1) as f64) * 2.0 - 1.0;
            // Slightly nonlinear golden spread avoids mechanical comb beating
            lin.signum() * lin.abs().powf(1.18)
        };
        let f = (freq_hz * 2.0_f64.powf((spread * detune_cents) / 1200.0)).clamp(15.0, sr * 0.45);
        let dt = f / sr;
        let mut phase = (rng.next_bipolar() + 1.0) * 0.5;
        let pan = (spread * width).clamp(-1.0, 1.0);
        let angle = (pan + 1.0) * 0.25 * std::f64::consts::PI;
        let gl = angle.cos() * norm;
        let gr = angle.sin() * norm;

        for i in 0..frames {
            let s = (2.0 * phase - 1.0) - poly_blep(phase, dt);
            left[i] += s * gl;
            right[i] += s * gr;
            phase = (phase + dt) % 1.0;
        }
    }

    AudioBuffer {
        sample_rate,
        left: left.into_iter().map(|v| v.tanh() as f32).collect(),
        right: right.into_iter().map(|v| v.tanh() as f32).collect(),
    }
}

/// Clean punchy analog sub bass (fundamental sine + warm 2nd harmonic + micro attack pitch punch).
pub fn sub_bass(sample_rate: u32, frames: usize, freq_hz: f64) -> AudioBuffer {
    let sr = sample_rate as f64;
    let base_f = freq_hz.clamp(20.0, sr * 0.4);
    let mut out = Vec::with_capacity(frames);
    let mut phase = 0.0f64;
    for i in 0..frames {
        let t = i as f64 / sr;
        let f = base_f * (1.0 + 0.12 * (-t / 0.012).exp());
        let s = (TAU * phase).sin() + 0.18 * (TAU * 2.0 * phase).sin();
        out.push((s * 0.85) as f32);
        phase = (phase + f / sr) % 1.0;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

#[derive(Clone, Copy, Debug)]
pub struct AcidStep {
    pub freq: Option<f64>,
    pub slide: bool,
    pub accent: bool,
}

/// Authentic monophonic TB-303 Acid Sequencer with continuous phase, exponential `~` slide/glide,
/// `!` accent overdrive, and 2x-oversampled 4-pole resonant ladder filter with per-note envelope.
#[allow(clippy::too_many_arguments)]
pub fn acid303_sequence(
    sample_rate: u32,
    steps: &[AcidStep],
    step_frames: usize,
    gate: f64,
    cutoff_hz: f64,
    resonance: f64,
    env_mod_hz: f64,
    decay_sec: f64,
    drive_amt: f64,
    swing: f64,
    humanize_sec: f64,
    rng: &mut Rng,
) -> AudioBuffer {
    if steps.is_empty() || step_frames == 0 {
        return AudioBuffer::silence(sample_rate, 1);
    }
    let sr = sample_rate as f64;
    let tail = ((decay_sec * 1.5).max(0.18) * sr).round() as usize;
    let extra_groove = ((step_frames as f64 * swing) + humanize_sec * sr).ceil() as usize;
    let total_frames = steps
        .len()
        .saturating_mul(step_frames)
        .saturating_add(tail)
        .saturating_add(extra_groove)
        .min(crate::dsp::MAX_BUFFER_FRAMES);

    // Precompute exact trigger sample index for each step (with swing + humanize)
    let mut triggers: Vec<(usize, usize, AcidStep)> = Vec::with_capacity(steps.len());
    for (idx, &st) in steps.iter().enumerate() {
        let swing_off = if idx % 2 == 1 {
            (step_frames as f64 * swing).round() as isize
        } else {
            0
        };
        let hum_off = if humanize_sec > 0.0 {
            (rng.next_bipolar() * humanize_sec * sr).round() as isize
        } else {
            0
        };
        let start = ((idx * step_frames) as isize + swing_off + hum_off).max(0) as usize;
        let gate_frames = ((step_frames as f64 * gate.clamp(0.15, 1.4)).round() as usize).max(32);
        triggers.push((start, gate_frames, st));
    }

    let mut out = vec![0.0f32; total_frames];
    let mut phase = 0.0f64;
    let mut cur_freq = steps
        .iter()
        .find_map(|s| s.freq)
        .unwrap_or(55.0);
    let mut target_freq = cur_freq;

    let slide_coeff = (-1.0 / (0.055 * sr)).exp();
    let amp_atk = 1.0 - (-1.0 / (0.003 * sr)).exp();
    let amp_rel = (-1.0 / (0.032 * sr)).exp();
    let base_decay = (-1.0 / (decay_sec.clamp(0.03, 1.5) * sr)).exp();
    let accent_decay = (-1.0 / ((decay_sec * 0.65).clamp(0.025, 1.0) * sr)).exp();
    let k = (resonance.clamp(0.0, 0.92)) * 3.85;
    let drive = drive_amt.clamp(1.0, 5.0);

    // 4-pole oversampled ladder state
    let mut s1 = 0.0f64;
    let mut s2 = 0.0f64;
    let mut s3 = 0.0f64;
    let mut s4 = 0.0f64;

    let mut amp_env = 0.0f64;
    let mut filt_env = 0.0f64;
    let mut cur_accent = 0.0f64;
    let mut gate_until = 0usize;
    let mut active_slide = false;
    let mut trig_idx = 0usize;

    for i in 0..total_frames {
        while trig_idx < triggers.len() && triggers[trig_idx].0 <= i {
            let (start, gate_len, st) = triggers[trig_idx];
            trig_idx += 1;
            if let Some(f) = st.freq {
                let next_is_slide = triggers
                    .get(trig_idx)
                    .map(|(_, _, ns)| ns.freq.is_some() && ns.slide)
                    .unwrap_or(false);
                if st.slide {
                    // Exponential portamento glide from previous note, keep legato
                    target_freq = f;
                    active_slide = true;
                    if st.accent {
                        cur_accent = 1.0;
                        filt_env = filt_env.max(0.85);
                    }
                } else {
                    cur_freq = f;
                    target_freq = f;
                    active_slide = false;
                    cur_accent = if st.accent { 1.0 } else { 0.0 };
                    filt_env = 1.0;
                }
                gate_until = if next_is_slide {
                    start.saturating_add(step_frames + 32)
                } else {
                    start.saturating_add(gate_len)
                };
            }
        }

        if active_slide {
            cur_freq = slide_coeff * cur_freq + (1.0 - slide_coeff) * target_freq;
        }

        let gate_open = i < gate_until;
        let target_amp = if gate_open { 1.0 + 0.35 * cur_accent } else { 0.0 };
        if target_amp > amp_env {
            amp_env += amp_atk * (target_amp - amp_env);
        } else {
            amp_env *= amp_rel;
        }
        let f_dec = if cur_accent > 0.5 { accent_decay } else { base_decay };
        filt_env *= f_dec;

        // Continuous-phase PolyBLEP sawtooth
        let dt = (cur_freq / sr).clamp(0.0001, 0.45);
        let raw_saw = (2.0 * phase - 1.0) - poly_blep(phase, dt);
        phase = (phase + dt) % 1.0;

        // Dynamic TB-303 cutoff + accent bite
        let env_depth = env_mod_hz * (1.0 + 0.85 * cur_accent);
        let fc = (cutoff_hz + env_depth * filt_env).clamp(40.0, sr * 0.42);
        let f_norm = (std::f64::consts::PI * fc / (sr * 2.0)).min(0.45).tan();
        let g = f_norm / (1.0 + f_norm);

        // 2x oversampled 4-pole nonlinear ladder filter
        let mut y = 0.0;
        let driven_in = raw_saw * (1.0 + 0.35 * cur_accent);
        for _ in 0..2 {
            let inp = (driven_in - k * s4).tanh();
            s1 += g * (inp - s1);
            s2 += g * (s1.tanh() - s2);
            s3 += g * (s2.tanh() - s3);
            s4 += g * (s3.tanh() - s4);
            y = s4;
        }

        let shaped = (y * drive * (1.0 + 0.3 * cur_accent)).tanh() / drive.sqrt();
        out[i] = (shaped * amp_env * 0.82) as f32;
    }

    AudioBuffer::from_mono(sample_rate, out)
}

/// Sine oscillator with time-varying pitch modulation (`ramp`, `arc`, `lfo`).
pub fn sine_mod(sample_rate: u32, frames: usize, freq: &ModCurve, phase_offset: f64) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let mut phase = phase_offset.rem_euclid(1.0);
    for i in 0..frames {
        let hz = freq.sample(i, frames, sample_rate);
        let dt = if hz.is_finite() { (hz.max(0.0) / sr).min(0.49) } else { 0.0 };
        out.push((TAU * phase).sin() as f32);
        phase = (phase + dt) % 1.0;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Anti-aliased PolyBLEP sawtooth oscillator with pitch modulation.
pub fn saw_mod(sample_rate: u32, frames: usize, freq: &ModCurve) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let mut phase = 0.0f64;
    for i in 0..frames {
        let hz = freq.sample(i, frames, sample_rate);
        let dt = if hz.is_finite() { (hz.max(0.0) / sr).min(0.49) } else { 0.0 };
        let mut s = 2.0 * phase - 1.0;
        s -= poly_blep(phase, dt);
        out.push(s as f32);
        phase += dt;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Anti-aliased PolyBLEP pulse/square oscillator with pitch modulation.
pub fn pulse_mod(sample_rate: u32, frames: usize, freq: &ModCurve, pw: f64) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let pw = pw.clamp(0.05, 0.95);
    let dc_offset = 2.0 * pw - 1.0;
    let mut phase = 0.0f64;
    for i in 0..frames {
        let hz = freq.sample(i, frames, sample_rate);
        let dt = if hz.is_finite() { (hz.max(0.0) / sr).min(0.49) } else { 0.0 };
        let mut s = if phase < pw { 1.0 } else { -1.0 };
        s += poly_blep(phase, dt);
        s -= poly_blep((phase - pw).rem_euclid(1.0), dt);
        out.push(((s - dc_offset) * 0.92) as f32);
        phase += dt;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Leaky-integrated PolyBLEP triangle oscillator with pitch modulation.
pub fn triangle_mod(sample_rate: u32, frames: usize, freq: &ModCurve) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let mut phase = 0.0f64;
    let mut last = 0.0f64;
    for i in 0..frames {
        let hz = freq.sample(i, frames, sample_rate);
        let dt = if hz.is_finite() { (hz.max(0.0) / sr).min(0.49) } else { 0.0 };
        let mut sq = if phase < 0.5 { 1.0 } else { -1.0 };
        sq += poly_blep(phase, dt);
        sq -= poly_blep((phase + 0.5) % 1.0, dt);
        last = dt * 4.0 * sq + (1.0 - dt * 0.5).clamp(0.9, 0.9999) * last;
        out.push(last.clamp(-1.0, 1.0) as f32);
        phase += dt;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Phase-modulation FM synthesizer with carrier pitch modulation.
pub fn fm_mod(
    sample_rate: u32,
    frames: usize,
    carrier: &ModCurve,
    ratio: f64,
    index: f64,
    mod_decay_sec: f64,
) -> AudioBuffer {
    let mut out = Vec::with_capacity(frames);
    let sr = sample_rate as f64;
    let decay_rate = if mod_decay_sec > 0.001 {
        (-4.6 / (mod_decay_sec * sr)).exp()
    } else {
        1.0
    };
    let mut c_phase = 0.0f64;
    let mut m_phase = 0.0f64;
    let mut env = 1.0f64;
    for i in 0..frames {
        let hz = carrier.sample(i, frames, sample_rate);
        let safe_hz = if hz.is_finite() { hz.max(0.0) } else { 0.0 };
        let c_dt = (safe_hz / sr).min(0.49);
        let m_dt = ((safe_hz * ratio.max(0.0)) / sr).min(0.49);
        let mod_sig = (TAU * m_phase).sin() * index * env;
        let sample = (TAU * c_phase + mod_sig).sin();
        out.push(sample as f32);
        c_phase = (c_phase + c_dt) % 1.0;
        m_phase = (m_phase + m_dt) % 1.0;
        env *= decay_rate;
    }
    AudioBuffer::from_mono(sample_rate, out)
}

/// Compact custom inharmonic modal bank (`modes` / `resonator`) with Nyquist safety and stereo spread.
/// Each mode is `(ratio_to_base, decay_sec, amplitude)`.
pub fn modes_bank(
    sample_rate: u32,
    frames: usize,
    base_hz: f64,
    mode_specs: &[(f64, f64, f64)],
    attack_sec: f64,
    decay_scale: f64,
    spread: f64,
) -> AudioBuffer {
    modes_bank_glide(sample_rate, frames, base_hz, mode_specs, attack_sec, decay_scale, spread, Glide::default())
}

/// When a `modes()` bank starts and how its pitch moves.
#[derive(Debug, Clone, Copy)]
pub struct Glide {
    /// Silence before the strike, in seconds.
    pub onset: f64,
    /// Pitch multiplier approached over time (1 = fixed pitch).
    pub ratio: f64,
    /// Time constant of the approach, in seconds.
    pub time: f64,
}

impl Default for Glide {
    fn default() -> Self {
        Glide { onset: 0.0, ratio: 1.0, time: 0.1 }
    }
}

/// Pitch multiplier of a gliding mode `j` samples after its onset:
/// `ratio^(1 - e^(-t / time))`, the same curve `ddsp::bank` differentiates.
#[allow(clippy::too_many_arguments)]
pub fn modes_bank_glide(
    sample_rate: u32,
    frames: usize,
    base_hz: f64,
    mode_specs: &[(f64, f64, f64)],
    attack_sec: f64,
    decay_scale: f64,
    spread: f64,
    glide: Glide,
) -> AudioBuffer {
    modes_with_curve(sample_rate, frames, base_hz, mode_specs, attack_sec, decay_scale, spread, glide, false)
}

/// With `sweep`, reach the ratio at `time` at a constant speed in octaves/s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn modes_with_curve(
    sample_rate: u32,
    frames: usize,
    base_hz: f64,
    mode_specs: &[(f64, f64, f64)],
    attack_sec: f64,
    decay_scale: f64,
    spread: f64,
    glide: Glide,
    sweep: bool,
) -> AudioBuffer {
    let mut left = vec![0.0f64; frames];
    let mut right = vec![0.0f64; frames];
    let sr = sample_rate as f64;
    let nyquist = sr * 0.48;
    let attack_frames = (attack_sec.max(0.0) * sr).round() as usize;
    let spread = spread.clamp(0.0, 1.0);

    let onset = ((glide.onset.max(0.0) * sr).round() as usize).min(frames);
    let ln_ratio = if glide.ratio.is_finite() && glide.ratio > 0.0 { glide.ratio.clamp(0.05, 20.0).ln() } else { 0.0 };
    let gliding = ln_ratio.abs() > 1e-9;
    let time = glide.time.clamp(1e-4, 30.0) * sr;
    let fall = (-1.0 / time).exp();

    let mut active_gain = 0.0f64;
    for (idx, &(ratio, decay_s, amp)) in mode_specs.iter().enumerate() {
        let hz = base_hz * ratio;
        if !hz.is_finite() || hz <= 1.0 || hz * ln_ratio.exp().max(1.0) >= nyquist || !amp.is_finite() || amp.abs() <= 1e-9 {
            continue;
        }
        let tau = (decay_s * decay_scale).clamp(0.004, 15.0);
        let damp = (-4.6 / (tau * sr)).exp();
        let w = TAU * hz / sr;
        let cos_w = w.cos();
        let sin_w = w.sin();

        // Alternating subtle stereo pan for metallic shimmer without phase wash
        let pan = if spread > 0.0 && mode_specs.len() > 1 {
            let sign = if idx % 2 == 0 { -1.0 } else { 1.0 };
            let frac = (idx as f64 / (mode_specs.len() - 1) as f64) * 0.6 + 0.4;
            (sign * frac * spread).clamp(-0.9, 0.9)
        } else {
            0.0
        };
        let angle = (pan + 1.0) * 0.25 * std::f64::consts::PI;
        let gl = angle.cos() * std::f64::consts::SQRT_2;
        let gr = angle.sin() * std::f64::consts::SQRT_2;

        // Coupled-form damped resonator oscillator (fast, drift-free)
        let mut s_re = 1.0f64;
        let mut s_im = 0.0f64;
        let mut env = 1.0f64;
        let (mut phase, mut settle) = (0.0f64, 1.0f64);
        active_gain += amp.abs();

        for (j, i) in (onset..frames).enumerate() {
            let atk = if attack_frames > 0 && j < attack_frames {
                j as f64 / attack_frames as f64
            } else {
                1.0
            };
            if gliding {
                let val = phase.sin() * amp * atk * env;
                left[i] += val * gl;
                right[i] += val * gr;
                let u = if sweep { (j as f64 / time).min(1.0) } else { 1.0 - settle };
                phase += w * (ln_ratio * u).exp();
                settle *= fall;
                env *= damp;
                continue;
            }
            let val = s_im * amp * atk * env;
            left[i] += val * gl;
            right[i] += val * gr;

            let next_re = s_re * cos_w - s_im * sin_w;
            let next_im = s_re * sin_w + s_im * cos_w;
            s_re = next_re;
            s_im = next_im;
            env *= damp;
        }
    }

    let norm = if active_gain > 1.0 { 1.0 / active_gain } else { 1.0 };
    AudioBuffer {
        sample_rate,
        left: left.into_iter().map(|v| (v * norm) as f32).collect(),
        right: right.into_iter().map(|v| (v * norm) as f32).collect(),
    }
}
