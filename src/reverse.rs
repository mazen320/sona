//! Pure-Rust Inverse Audio Synthesis Engine (`sona reverse`):
//! Turns any real-world WAV recording into clean, editable, parameterized `.sona` code
//! via acoustic feature extraction + multi-archetype tournament + coordinate pattern search.

use std::f64::consts::PI;

use crate::analysis::{self, CompareReport};
use crate::dsl::{self, RenderOptions};
use crate::dsp::{
    AudioBuffer,
    fft::{Complex, fft_in_place, hann_window},
};
use crate::json::Json;

#[derive(Debug, Clone)]
pub struct ReverseOptions {
    /// Max optimization iterations (default 48; lower for instant WASM, higher for deep polish).
    pub max_iters: usize,
    /// Target title/label embedded as comment in generated `.sona` script.
    pub label: String,
}

impl Default for ReverseOptions {
    fn default() -> Self {
        Self {
            max_iters: 48,
            label: "reversed".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReverseResult {
    pub archetype: String,
    pub code: String,
    pub reconstructed: AudioBuffer,
    pub comparison: CompareReport,
    pub iterations: usize,
    pub compression_ratio: f64,
}

impl ReverseResult {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("archetype", Json::str(&self.archetype)),
            ("code", Json::str(&self.code)),
            ("iterations", Json::num(self.iterations as f64)),
            (
                "compression_ratio",
                Json::num((self.compression_ratio * 10.0).round() / 10.0),
            ),
            ("comparison", self.comparison.to_json()),
        ])
    }
}

#[derive(Debug, Clone)]
struct ExtractedFeatures {
    duration_sec: f64,
    target_lufs: f64,
    f0_start: f64,
    f0_mid: f64,
    f0_end: f64,
    attack_ms: f64,
    decay_ms: f64,
    sustain_ratio: f64,
    centroid_hz: f64,
    rolloff_hz: f64,
    stereo_width: f64,
    events: Vec<(f64, f64)>, // (time_ms, dominant_hz)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Archetype {
    TonalSaw,
    TonalSine,
    ChirpSweep,
    KickImpact,
    ModalWood,
    ModalGlass,
    ModalMetal,
    BellChime,
    FmPluck,
    NoiseShaped,
    MultiChime,
}

impl Archetype {
    fn name(self) -> &'static str {
        match self {
            Archetype::TonalSaw => "subtractive-saw",
            Archetype::TonalSine => "tonal-sine",
            Archetype::ChirpSweep => "pitch-chirp",
            Archetype::KickImpact => "kick-impact",
            Archetype::ModalWood => "modal-wood",
            Archetype::ModalGlass => "modal-glass",
            Archetype::ModalMetal => "modal-metal",
            Archetype::BellChime => "harmonic-bell",
            Archetype::FmPluck => "fm-synth",
            Archetype::NoiseShaped => "filtered-noise",
            Archetype::MultiChime => "multi-onset-chime",
        }
    }
}

/// Reverse-engineer any decoded `AudioBuffer` into editable, parameterized `.sona` code.
pub fn reverse_audio(reference: &AudioBuffer, opts: &ReverseOptions) -> Result<ReverseResult, String> {
    if reference.is_empty() {
        return Err("Cannot reverse empty audio buffer".to_string());
    }

    let ref_report = analysis::analyze(reference);
    if ref_report.silent {
        return Err("Reference audio is silent; nothing to synthesize".to_string());
    }

    let features = extract_features(reference, &ref_report);

    // Downsample reference to 22050 Hz for ultra-fast optimization search
    let search_sr = reference.sample_rate.min(22_050);
    let ref_fast = if reference.sample_rate > search_sr {
        resample_linear(reference, search_sr)
    } else {
        reference.clone()
    };

    // Build candidate archetype roster
    let mut roster = vec![
        Archetype::TonalSine,
        Archetype::TonalSaw,
        Archetype::ChirpSweep,
        Archetype::KickImpact,
        Archetype::ModalWood,
        Archetype::ModalGlass,
        Archetype::ModalMetal,
        Archetype::BellChime,
        Archetype::FmPluck,
        Archetype::NoiseShaped,
    ];
    if features.events.len() >= 2 {
        roster.push(Archetype::MultiChime);
    }

    let mut iterations = 0usize;
    let mut scored: Vec<(Archetype, [f64; 6], f64)> = Vec::new();

    // Phase 1: Broad tournament across all physical & synthesis archetypes
    for &arch in &roster {
        let g = initial_genome(arch, &features);
        let s = eval_genome(arch, &g, &features, &ref_fast, search_sr);
        iterations += 1;
        scored.push((arch, g, s));
    }

    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

    // Phase 2: Adaptive coordinate pattern search on the top 2 archetypes
    let budget = opts.max_iters.saturating_sub(iterations);
    let top_n = scored.len().min(2);
    let mut best_arch = scored[0].0;
    let mut best_genome = scored[0].1;
    let mut best_score = scored[0].2;

    for idx in 0..top_n {
        let arch = scored[idx].0;
        let mut g = scored[idx].1;
        let mut cur_score = scored[idx].2;
        let per_arch_budget = if idx == 0 {
            (budget * 2) / 3
        } else {
            budget - (budget * 2) / 3
        };
        let mut used = 0usize;

        for &step in &[0.16f64, 0.07, 0.025] {
            for dim in 0..6 {
                if used >= per_arch_budget {
                    break;
                }
                let orig = g[dim];
                let mut best_d = orig;
                for dir in [-1.0f64, 1.0] {
                    if used >= per_arch_budget {
                        break;
                    }
                    let cand = (orig + dir * step).clamp(0.0, 1.0);
                    if (cand - orig).abs() < 1e-4 {
                        continue;
                    }
                    g[dim] = cand;
                    let sc = eval_genome(arch, &g, &features, &ref_fast, search_sr);
                    iterations += 1;
                    used += 1;
                    if sc > cur_score + 0.05 {
                        cur_score = sc;
                        best_d = cand;
                    }
                }
                g[dim] = best_d;
            }
        }

        if cur_score > best_score {
            best_score = cur_score;
            best_arch = arch;
            best_genome = g;
        }
    }

    // Phase 3: Render winning `.sona` script at full reference sample rate & verify
    let code = emit_sona_code(best_arch, &best_genome, &features, &opts.label);
    let final_opts = RenderOptions {
        sample_rate_override: Some(reference.sample_rate),
        seed_override: Some(42),
        vars: Vec::new(),
    };
    let reconstructed = dsl::render_source(&code, &final_opts)?;
    let comparison = analysis::compare(reference, &reconstructed);

    let wav_est_bytes = (44 + reference.len() * 4) as f64;
    let compression_ratio = wav_est_bytes / (code.len().max(1) as f64);

    Ok(ReverseResult {
        archetype: best_arch.name().to_string(),
        code,
        reconstructed,
        comparison,
        iterations,
        compression_ratio,
    })
}

fn eval_genome(
    arch: Archetype,
    g: &[f64; 6],
    feat: &ExtractedFeatures,
    ref_fast: &AudioBuffer,
    sr: u32,
) -> f64 {
    let code = emit_sona_code(arch, g, feat, "search");
    let opts = RenderOptions {
        sample_rate_override: Some(sr),
        seed_override: Some(42),
        vars: Vec::new(),
    };
    let cand = match dsl::render_source(&code, &opts) {
        Ok(b) => b,
        Err(_) => return -100.0,
    };
    let cmp = analysis::compare(ref_fast, &cand);
    // Bonus for close spectral centroid alignment
    let cent_err = (cmp.delta_centroid_hz.abs() / (feat.centroid_hz.max(150.0))).min(2.0);
    let cent_bonus = (1.0 - cent_err * 0.5).clamp(0.0, 1.0) * 100.0;
    0.58 * cmp.spectral_similarity_pct + 0.32 * cmp.envelope_similarity_pct + 0.10 * cent_bonus
}

fn initial_genome(arch: Archetype, f: &ExtractedFeatures) -> [f64; 6] {
    let norm_freq = |hz: f64| -> f64 {
        ((hz.clamp(35.0, 5000.0) / 35.0).ln() / (5000.0_f64 / 35.0).ln()).clamp(0.0, 1.0)
    };
    let norm_cut = |hz: f64| -> f64 {
        ((hz.clamp(120.0, 14000.0) / 120.0).ln() / (14000.0_f64 / 120.0).ln()).clamp(0.0, 1.0)
    };
    let atk = (f.attack_ms / 250.0).clamp(0.0, 1.0);
    let dec = (f.decay_ms / (f.duration_sec * 1000.0).max(50.0)).clamp(0.08, 0.95);
    let rev = (f.stereo_width * 0.7).clamp(0.05, 0.55);

    match arch {
        Archetype::ChirpSweep => [
            norm_freq(f.f0_start),
            norm_freq(f.f0_end),
            norm_cut(f.rolloff_hz * 1.15),
            atk,
            dec,
            rev,
        ],
        Archetype::KickImpact => [
            norm_freq(f.f0_end.clamp(38.0, 110.0)),
            norm_freq(f.f0_start.clamp(90.0, 400.0)),
            norm_cut(f.centroid_hz * 1.8),
            0.65,
            dec,
            0.12,
        ],
        Archetype::NoiseShaped => [
            norm_cut(f.centroid_hz * 0.85),
            norm_cut(f.rolloff_hz.max(f.centroid_hz * 1.2)),
            0.35,
            atk,
            dec,
            rev,
        ],
        _ => [
            norm_freq(f.f0_mid),
            norm_cut(f.rolloff_hz.max(f.centroid_hz * 1.3)),
            f.sustain_ratio.clamp(0.0, 0.9),
            atk,
            dec,
            rev,
        ],
    }
}

fn lerp_log(t: f64, lo: f64, hi: f64) -> f64 {
    lo * (hi / lo).powf(t.clamp(0.0, 1.0))
}

fn emit_sona_code(arch: Archetype, g: &[f64; 6], f: &ExtractedFeatures, label: &str) -> String {
    let dur = f.duration_sec.clamp(0.06, 8.0);
    let lufs = f.target_lufs.clamp(-24.0, -7.0);
    let f_main = lerp_log(g[0], 35.0, 5000.0);
    let cutoff = lerp_log(g[1], 120.0, 14000.0);
    let atk_ms = (1.0 + g[3] * g[3] * 260.0).round();
    let dec_ms = (20.0 + g[4] * (dur * 950.0).max(40.0)).round();
    let rel_ms = (25.0 + (1.0 - g[4] * 0.4) * (dur * 350.0)).round().min(800.0);
    let rev_mix = (g[5] * 0.65).clamp(0.0, 0.65);

    let header = format!(
        "# Reverse-synthesized from '{}' (archetype: {})\nduration {:.2}s\nseed 42\n",
        label,
        arch.name(),
        dur
    );

    match arch {
        Archetype::TonalSine => {
            let sustain = (g[2] * 0.85).clamp(0.0, 0.85);
            format!(
                "{header}param pitch = {:.1}Hz (40Hz..4000Hz)\nparam cutoff = {:.0}Hz (150Hz..14000Hz)\nparam space = {:.2} (0..0.7)\n\nsine(pitch)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain={:.2}, release={:.0}ms)\n  |> lpf(cutoff)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                f_main, cutoff, rev_mix, atk_ms, dec_ms, sustain, rel_ms, lufs
            )
        }
        Archetype::TonalSaw => {
            let sustain = (g[2] * 0.85).clamp(0.0, 0.85);
            let cut_end = (cutoff * (0.35 + g[2] * 0.65)).max(120.0);
            format!(
                "{header}param pitch = {:.1}Hz (40Hz..3000Hz)\nparam cutoff = {:.0}Hz (150Hz..14000Hz)\nparam space = {:.2} (0..0.7)\n\nsaw(pitch)\n  |> ladder(cutoff=ramp(cutoff, {:.0}Hz, curve=exp), res=0.25)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain={:.2}, release={:.0}ms)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                f_main, cutoff, rev_mix, cut_end, atk_ms, dec_ms, sustain, rel_ms, lufs
            )
        }
        Archetype::ChirpSweep => {
            let f_start = lerp_log(g[0], 45.0, 4800.0);
            let f_end = lerp_log(g[1], 35.0, 4800.0);
            let cut = lerp_log(g[2], 200.0, 14000.0);
            format!(
                "{header}param start_hz = {:.1}Hz (45Hz..4800Hz)\nparam end_hz = {:.1}Hz (35Hz..4800Hz)\nparam cutoff = {:.0}Hz (200Hz..14000Hz)\nparam space = {:.2} (0..0.7)\n\nchirp(start_hz, end_hz, curve=exp)\n  |> lpf(cutoff)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain=0.05, release={:.0}ms)\n  |> reverb(room=0.38, damp=0.5, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                f_start, f_end, cut, rev_mix, atk_ms, dec_ms, rel_ms, lufs
            )
        }
        Archetype::KickImpact => {
            let end_hz = lerp_log(g[0], 34.0, 120.0);
            let start_hz = lerp_log(g[1], 80.0, 420.0).max(end_hz + 25.0);
            let cut = lerp_log(g[2], 300.0, 9000.0);
            let punch = (0.35 + g[3] * 0.65).clamp(0.3, 1.0);
            let k_dec = (60.0 + g[4] * (dur * 850.0)).round().clamp(50.0, 900.0);
            let noise_db = -26.0 + g[5] * 20.0;
            format!(
                "{header}param punch_hz = {:.0}Hz (80Hz..420Hz)\nparam sub_hz = {:.0}Hz (34Hz..120Hz)\nparam punch = {:.2} (0.2..1.0)\nparam cutoff = {:.0}Hz (300Hz..9000Hz)\n\nlet body = kick(freq=punch_hz, end=sub_hz, decay={:.0}ms, punch=punch)\nlet click = noise(pink) |> lpf(cutoff) |> env(attack=1ms, decay=35ms, sustain=0.0) |> gain({:.1}dB)\nmix(body, click)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                start_hz, end_hz, punch, cut, k_dec, noise_db, lufs
            )
        }
        Archetype::ModalWood | Archetype::ModalGlass | Archetype::ModalMetal => {
            let mat = match arch {
                Archetype::ModalWood => "wood",
                Archetype::ModalGlass => "glass",
                _ => "metal",
            };
            let strike = (0.25 + g[2] * 0.72).clamp(0.2, 0.98);
            let m_dec = (40.0 + g[4] * (dur * 900.0)).round().clamp(40.0, 3000.0);
            format!(
                "{header}param pitch = {:.1}Hz (80Hz..3600Hz)\nparam cutoff = {:.0}Hz (300Hz..14000Hz)\nparam strike = {:.2} (0.1..1.0)\nparam space = {:.2} (0..0.7)\n\nmodal(pitch, material={mat}, decay={:.0}ms, strike=strike)\n  |> lpf(cutoff)\n  |> reverb(room=0.42, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                f_main, cutoff, strike, rev_mix, m_dec, lufs
            )
        }
        Archetype::BellChime => {
            let b_dec = (80.0 + g[4] * (dur * 920.0)).round().clamp(60.0, 3000.0);
            format!(
                "{header}param pitch = {:.1}Hz (120Hz..4400Hz)\nparam cutoff = {:.0}Hz (400Hz..14000Hz)\nparam space = {:.2} (0..0.7)\n\nbell(pitch, decay={:.0}ms)\n  |> lpf(cutoff)\n  |> reverb(room=0.5, damp=0.4, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                f_main, cutoff, rev_mix, b_dec, lufs
            )
        }
        Archetype::FmPluck => {
            let ratio = 1.0 + (g[2] * 4.0).round() * 0.5;
            let index = 0.8 + g[3] * 6.0;
            let fm_dec = (50.0 + g[4] * (dur * 850.0)).round().clamp(40.0, 2500.0);
            format!(
                "{header}param pitch = {:.1}Hz (60Hz..3500Hz)\nparam cutoff = {:.0}Hz (300Hz..14000Hz)\nparam index = {:.2} (0.5..8.0)\nparam space = {:.2} (0..0.7)\n\nfm(pitch, ratio={:.1}, index=index, decay={:.0}ms)\n  |> lpf(cutoff)\n  |> env(attack=2ms, decay={:.0}ms, sustain=0.05, release={:.0}ms)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                f_main, cutoff, index, rev_mix, ratio, fm_dec, dec_ms, rel_ms, lufs
            )
        }
        Archetype::NoiseShaped => {
            let c0 = lerp_log(g[0], 180.0, 12000.0);
            let c1 = lerp_log(g[1], 180.0, 12000.0);
            let q = 0.7 + g[2] * 3.5;
            let color = if f.centroid_hz < 900.0 {
                "brown"
            } else if f.centroid_hz < 2800.0 {
                "pink"
            } else {
                "white"
            };
            format!(
                "{header}param cutoff_start = {:.0}Hz (180Hz..12000Hz)\nparam cutoff_end = {:.0}Hz (180Hz..12000Hz)\nparam resonance = {:.2} (0.5..5.0)\nparam space = {:.2} (0..0.7)\n\nnoise({color})\n  |> bpf(cutoff=ramp(cutoff_start, cutoff_end, curve=exp), q=resonance)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain=0.1, release={:.0}ms)\n  |> reverb(room=0.45, damp=0.5, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                c0, c1, q, rev_mix, atk_ms, dec_ms, rel_ms, lufs
            )
        }
        Archetype::MultiChime => {
            let pitch_scale = 0.75 + g[0] * 0.5;
            let note_dec = (80.0 + g[4] * 480.0).round();
            let mut body = format!(
                "{header}param tune = {:.3} (0.5..2.0)\nparam cutoff = {:.0}Hz (400Hz..14000Hz)\nparam space = {:.2} (0..0.7)\n\n",
                pitch_scale, cutoff, rev_mix
            );
            let mut names = Vec::new();
            for (idx, &(t_ms, hz)) in f.events.iter().take(6).enumerate() {
                let n = format!("n{}", idx + 1);
                if t_ms <= 8.0 {
                    body.push_str(&format!(
                        "let {n} = bell({:.1}Hz * tune, decay={:.0}ms)\n",
                        hz, note_dec
                    ));
                } else {
                    body.push_str(&format!(
                        "let {n} = at({:.0}ms, bell({:.1}Hz * tune, decay={:.0}ms))\n",
                        t_ms, hz, note_dec
                    ));
                }
                names.push(n);
            }
            body.push_str(&format!(
                "mix({})\n  |> lpf(cutoff)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1dB)\n",
                names.join(", "),
                lufs
            ));
            body
        }
    }
}

fn extract_features(buf: &AudioBuffer, report: &analysis::AcousticReport) -> ExtractedFeatures {
    let mono = buf.mono_mix();
    let sr = buf.sample_rate as f64;
    let n = mono.len();

    // Trim trailing silence to get active duration (never below 0.06s)
    let mut last_active = n;
    for i in (0..n).rev() {
        if mono[i].abs() > 0.0025 {
            last_active = (i + (sr * 0.03) as usize).min(n);
            break;
        }
    }
    let duration_sec = (last_active as f64 / sr).clamp(0.06, 8.0);

    // 5ms RMS envelope contour for attack / decay / sustain estimation
    let hop = ((sr * 0.005) as usize).max(16);
    let mut env = Vec::with_capacity(last_active / hop + 1);
    for chunk in mono[..last_active].chunks(hop) {
        let rms = (chunk.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>()
            / chunk.len() as f64)
            .sqrt();
        env.push(rms);
    }
    let (peak_idx, peak_val) = env
        .iter()
        .enumerate()
        .fold((0usize, 0.0f64), |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc });
    let attack_ms = (peak_idx as f64 * 5.0).clamp(1.0, 400.0);

    let thresh_decay = peak_val * 0.12;
    let mut decay_idx = env.len();
    for (i, &v) in env.iter().enumerate().skip(peak_idx) {
        if v <= thresh_decay {
            decay_idx = i;
            break;
        }
    }
    let decay_ms = ((decay_idx.saturating_sub(peak_idx)) as f64 * 5.0).clamp(25.0, duration_sec * 1000.0);
    let mid_idx = (peak_idx + (env.len().saturating_sub(peak_idx)) / 2).min(env.len().saturating_sub(1));
    let sustain_ratio = if peak_val > 1e-6 {
        (env[mid_idx] / peak_val).clamp(0.0, 1.0)
    } else {
        0.1
    };

    // Track F0 at start, middle, and late segment using FFT peak + harmonic autocorrelation
    let slice_len = ((sr * 0.09) as usize).max(512).min(last_active);
    let p_start = estimate_pitch(&mono[..slice_len], buf.sample_rate);
    let mid_start = ((last_active as f64 * 0.30) as usize).min(last_active.saturating_sub(slice_len));
    let p_mid = estimate_pitch(&mono[mid_start..mid_start + slice_len], buf.sample_rate);
    let end_start = ((last_active as f64 * 0.65) as usize).min(last_active.saturating_sub(slice_len));
    let p_end = estimate_pitch(&mono[end_start..end_start + slice_len], buf.sample_rate);

    let f0_start = p_start.0.clamp(38.0, 4500.0);
    let f0_mid = p_mid.0.clamp(38.0, 4500.0);
    let f0_end = p_end.0.clamp(38.0, 4500.0);

    // Extract per-onset frequencies when multiple distinct events exist
    let mut events = Vec::new();
    for &t_ms in report.onsets_ms.iter().take(6) {
        let start = ((t_ms * 0.001 * sr) as usize).min(n.saturating_sub(1));
        let end = (start + ((sr * 0.08) as usize).max(512)).min(n);
        if end > start + 64 {
            let (hz, _) = estimate_pitch(&mono[start..end], buf.sample_rate);
            events.push((t_ms, hz.clamp(80.0, 4500.0)));
        }
    }

    ExtractedFeatures {
        duration_sec,
        target_lufs: if report.integrated_lufs > -80.0 {
            report.integrated_lufs
        } else {
            -14.0
        },
        f0_start,
        f0_mid,
        f0_end,
        attack_ms,
        decay_ms,
        sustain_ratio,
        centroid_hz: report.spectral_centroid_hz.max(120.0),
        rolloff_hz: report.spectral_rolloff_hz.max(300.0),
        stereo_width: report.stereo_width,
        events,
    }
}

/// Hybrid autocorrelation + FFT peak fundamental frequency estimator -> (hz, confidence 0..1).
fn estimate_pitch(samples: &[f32], sample_rate: u32) -> (f64, f64) {
    if samples.len() < 64 {
        return (440.0, 0.0);
    }
    let sr = sample_rate as f64;

    // 1. FFT peak (excels for high frequencies > 500 Hz, bells, UI chimes)
    let fft_n = 2048usize;
    let win = hann_window(fft_n);
    let mut buf = vec![Complex::default(); fft_n];
    for i in 0..fft_n {
        let s = samples.get(i).copied().unwrap_or(0.0) as f64;
        buf[i] = Complex::new(s * win[i], 0.0);
    }
    fft_in_place(&mut buf);
    let hz_per_bin = sr / fft_n as f64;
    let min_bin = (35.0 / hz_per_bin).ceil() as usize;
    let max_bin = ((4800.0 / hz_per_bin).floor() as usize).min(fft_n / 2 - 1);

    let mut best_bin = min_bin;
    let mut best_mag = 0.0f64;
    let mut sum_mag = 0.0f64;
    for b in min_bin..=max_bin {
        let m = buf[b].mag();
        sum_mag += m;
        if m > best_mag {
            best_mag = m;
            best_bin = b;
        }
    }
    // Parabolic interpolation around FFT peak
    let fft_hz = if best_bin > min_bin && best_bin < max_bin {
        let a = buf[best_bin - 1].mag();
        let b = buf[best_bin].mag();
        let c = buf[best_bin + 1].mag();
        let denom = a - 2.0 * b + c;
        let delta = if denom.abs() > 1e-12 {
            0.5 * (a - c) / denom
        } else {
            0.0
        };
        (best_bin as f64 + delta.clamp(-0.5, 0.5)) * hz_per_bin
    } else {
        best_bin as f64 * hz_per_bin
    };

    // 2. Normalized autocorrelation (excels for rich harmonic fundamentals 40..900 Hz like saw/bass/kick)
    let min_lag = (sr / 950.0).floor().max(8.0) as usize;
    let max_lag = (sr / 38.0).ceil().min((samples.len() / 2) as f64) as usize;
    let mut ac_best_lag = 0usize;
    let mut ac_best_corr = 0.0f64;

    if max_lag > min_lag + 2 {
        let len = samples.len().min(max_lag * 2);
        let energy: f64 = samples[..len].iter().map(|&x| (x as f64) * (x as f64)).sum();
        if energy > 1e-9 {
            for lag in min_lag..max_lag {
                let mut num = 0.0f64;
                let mut e1 = 0.0f64;
                let mut e2 = 0.0f64;
                let span = len - lag;
                for i in 0..span {
                    let a = samples[i] as f64;
                    let b = samples[i + lag] as f64;
                    num += a * b;
                    e1 += a * a;
                    e2 += b * b;
                }
                let denom = (e1 * e2).sqrt();
                let corr = if denom > 1e-12 { num / denom } else { 0.0 };
                if corr > ac_best_corr {
                    ac_best_corr = corr;
                    ac_best_lag = lag;
                }
            }
        }
    }

    let spectral_peakiness = if sum_mag > 1e-12 {
        (best_mag / (sum_mag / (max_bin - min_bin + 1) as f64) / 20.0).clamp(0.0, 1.0)
    } else {
        0.0
    };

    if ac_best_lag > 0 && ac_best_corr > 0.62 && fft_hz < 1200.0 {
        let ac_hz = sr / ac_best_lag as f64;
        (ac_hz, ac_best_corr)
    } else {
        (fft_hz, spectral_peakiness.max(ac_best_corr))
    }
}

fn resample_linear(buf: &AudioBuffer, target_sr: u32) -> AudioBuffer {
    if buf.sample_rate == target_sr || buf.is_empty() {
        return buf.clone();
    }
    let ratio = buf.sample_rate as f64 / target_sr as f64;
    let out_len = ((buf.len() as f64 / ratio).round() as usize).max(1);
    let mut left = Vec::with_capacity(out_len);
    let mut right = Vec::with_capacity(out_len);
    let last = buf.len() - 1;
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = (pos as usize).min(last);
        let next = (idx + 1).min(last);
        let frac = (pos - idx as f64) as f32;
        left.push(buf.left[idx] * (1.0 - frac) + buf.left[next] * frac);
        right.push(buf.right[idx] * (1.0 - frac) + buf.right[next] * frac);
    }
    AudioBuffer {
        sample_rate: target_sr,
        left,
        right,
    }
}

// Keep unused PI warning clear if refactored
const _CHECK_PI: f64 = PI;
