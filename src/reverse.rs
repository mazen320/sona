//! Pure-Rust Inverse Audio Synthesis Engine (`sona reverse`):
//! Turns real-world WAV recordings into clean, musical, editable, parameterized `.sona` code
//! via acoustic feature extraction, polyphonic peak/timeline transcription, and pattern-search tuning.

use crate::analysis::{self, CompareReport};
use crate::dsl::{self, RenderOptions};
use crate::dsp::{
    AudioBuffer,
    fft::{Complex, fft_in_place, hann_window},
};
use crate::json::Json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReverseMode {
    /// Spectral Modeling Synthesis (SMS): 40-partial time-varying additive resynthesis + soft residual (clips <= 12s).
    HiFi,
    /// Ultra-compact 300-600 byte classic synth patch (`bell`, `modal`, `chirp`, `kick`, `harmonic-chord`).
    Synth,
    /// Multi-layer psychoacoustic Audio Decompiler (CMA-ES + structural evolution + pruning -> <=15 readable lines).
    Smart,
    /// Experimental: the `Smart` search tuned by exact gradients (`crate::ddsp`) instead of CMA-ES.
    Ddsp,
    /// The 64-128 parameter DDSP bank printed as `modes()` / `voice()` / `texture()` layers
    /// (voices, plates, Foley). Single-threaded, so it also runs in WASM.
    Bank,
    /// Audition screened gradient recipes and banks on the same Bark judge.
    Auto,
}

impl ReverseMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "hifi" | "hi-fi" | "sms" | "accurate" => Ok(ReverseMode::HiFi),
            "synth" | "compact" | "patch" => Ok(ReverseMode::Synth),
            "smart" | "decompile" | "clean" => Ok(ReverseMode::Smart),
            "ddsp" | "gradient" => Ok(ReverseMode::Ddsp),
            "bank" | "model" | "voice" | "foley" => Ok(ReverseMode::Bank),
            "auto" => Ok(ReverseMode::Auto),
            other => Err(format!(
                "Unknown reverse mode '{}': expected 'hifi', 'synth', 'smart', 'ddsp', 'bank', or 'auto'",
                other
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReverseOptions {
    /// Synthesis mode: `HiFi` (SMS, default), `Synth` (fast compact patch), or `Smart` (multi-layer decompiler).
    pub mode: ReverseMode,
    /// Max optimization iterations (used in `Synth` mode; default 48).
    pub max_iters: usize,
    /// Effort multiplier for `Smart` decompiler mode (0.1 = fast ~3-8s, 0.25 = balanced, 1.0 = full quality).
    pub effort: f64,
    /// Target title/label embedded as comment in generated `.sona` script.
    pub label: String,
}

impl Default for ReverseOptions {
    fn default() -> Self {
        Self {
            mode: ReverseMode::HiFi,
            max_iters: 48,
            effort: 0.25,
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
struct TimelineEvent {
    time_ms: f64,
    dur_ms: f64,
    rel_db: f64,
    peaks: Vec<(f64, f64)>, // (freq_hz, rel_db within event)
}

#[derive(Debug, Clone)]
struct ExtractedFeatures {
    duration_sec: f64,
    target_lufs: f64,
    flatness: f64,
    f0_start: f64,
    f0_mid: f64,
    f0_end: f64,
    attack_ms: f64,
    decay_ms: f64,
    sustain_ratio: f64,
    centroid_hz: f64,
    rolloff_hz: f64,
    stereo_width: f64,
    global_peaks: Vec<(f64, f64)>, // top spectral peaks (hz, rel_db)
    timeline: Vec<TimelineEvent>,  // time-segmented polyphonic note/chord events
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Archetype {
    HarmonicChord,
    PolyphonicTimeline,
    TonalSine,
    TonalSaw,
    ChirpSweep,
    KickImpact,
    ModalWood,
    ModalGlass,
    ModalMetal,
    BellChime,
    FmPluck,
    NoiseShaped,
}

impl Archetype {
    fn name(self) -> &'static str {
        match self {
            Archetype::HarmonicChord => "harmonic-chord",
            Archetype::PolyphonicTimeline => "polyphonic-timeline",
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
        }
    }
}

/// Reverse-engineer any decoded `AudioBuffer` into clean, editable, parameterized `.sona` code.
pub fn reverse_audio(reference: &AudioBuffer, opts: &ReverseOptions) -> Result<ReverseResult, String> {
    if reference.is_empty() {
        return Err("Cannot reverse empty audio buffer".to_string());
    }

    const MAX_REVERSE_SECONDS: usize = 12;
    if reference.len() > reference.sample_rate as usize * MAX_REVERSE_SECONDS {
        return Err(format!(
            "Reverse audio is limited to {} seconds (input is {:.3} seconds). Trim the audio before reversing.",
            MAX_REVERSE_SECONDS,
            reference.duration_sec()
        ));
    }

    let ref_report = analysis::analyze(reference);
    if ref_report.silent {
        return Err("Reference audio is silent; nothing to synthesize".to_string());
    }

    if opts.mode == ReverseMode::HiFi {
        return reverse_hifi_sms(reference, &ref_report, opts);
    }
    if matches!(opts.mode, ReverseMode::Smart | ReverseMode::Ddsp) {
        return reverse_smart_decompile(reference, opts);
    }
    if matches!(opts.mode, ReverseMode::Bank | ReverseMode::Auto) {
        return reverse_bank(reference, opts);
    }

    let features = extract_features(reference, &ref_report);

    // Downsample reference to 22050 Hz for fast optimization search
    let search_sr = reference.sample_rate.min(22_050);
    let ref_fast = if reference.sample_rate > search_sr {
        resample_linear(reference, search_sr)
    } else {
        reference.clone()
    };

    // Build candidate archetype roster — NEVER allow NoiseShaped on tonal audio!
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
    ];
    if features.global_peaks.len() >= 2 {
        roster.push(Archetype::HarmonicChord);
    }
    if features.timeline.len() >= 2 {
        roster.push(Archetype::PolyphonicTimeline);
    }
    if features.flatness > 0.28 {
        roster.push(Archetype::NoiseShaped);
    }

    let mut iterations = 0usize;
    let mut scored: Vec<(Archetype, [f64; 6], f64)> = Vec::new();

    // Phase 1: Broad tournament across eligible physical, tonal, & polyphonic archetypes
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

        for &step in &[0.14f64, 0.06, 0.025] {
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
    let cent_err = (cmp.delta_centroid_hz.abs() / feat.centroid_hz.max(150.0)).min(2.0);
    let cent_bonus = (1.0 - cent_err * 0.5).clamp(0.0, 1.0) * 100.0;
    0.62 * cmp.spectral_similarity_pct + 0.28 * cmp.envelope_similarity_pct + 0.10 * cent_bonus
}

fn initial_genome(arch: Archetype, f: &ExtractedFeatures) -> [f64; 6] {
    let norm_freq = |hz: f64| -> f64 {
        ((hz.clamp(35.0, 5000.0) / 35.0).ln() / (5000.0_f64 / 35.0).ln()).clamp(0.0, 1.0)
    };
    let norm_cut = |hz: f64| -> f64 {
        ((hz.clamp(150.0, 12000.0) / 150.0).ln() / (12000.0_f64 / 150.0).ln()).clamp(0.0, 1.0)
    };
    let atk = (f.attack_ms / 250.0).clamp(0.0, 1.0);
    let dec = (f.decay_ms / (f.duration_sec * 1000.0).max(50.0)).clamp(0.08, 0.95);
    let rev = (f.stereo_width * 0.65).clamp(0.06, 0.45);

    match arch {
        Archetype::HarmonicChord | Archetype::PolyphonicTimeline => [
            0.5, // tune = 1.0x exact extracted pitch
            norm_cut(f.rolloff_hz.max(f.centroid_hz * 1.6)),
            f.sustain_ratio.clamp(0.05, 0.8),
            atk,
            dec,
            rev,
        ],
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
            norm_cut(f.centroid_hz * 0.8),
            norm_cut(f.rolloff_hz.min(5500.0).max(f.centroid_hz * 1.1)),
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
    let dur = f.duration_sec.max(0.06);
    // Ear-safe loudness ceiling (-16 LUFS max so reversed patches never blast headphones)
    let lufs = f.target_lufs.clamp(-24.0, -16.0);
    let f_main = lerp_log(g[0], 35.0, 5000.0);
    let cutoff = lerp_log(g[1], 150.0, 12000.0);
    let atk_ms = (2.0 + g[3] * g[3] * 240.0).round();
    let dec_ms = (25.0 + g[4] * (dur * 950.0).max(40.0)).round();
    let rel_ms = (30.0 + (1.0 - g[4] * 0.4) * (dur * 350.0)).round().min(800.0);
    let rev_mix = (g[5] * 0.55).clamp(0.0, 0.55);

    let header = format!(
        "# Reverse-synthesized from '{}' (archetype: {})\nduration {:.2}s\nseed 42\n",
        label,
        arch.name(),
        dur
    );

    match arch {
        Archetype::HarmonicChord => {
            let tune = 0.88 + g[0] * 0.24; // centered at 1.00x
            let sustain = (g[2] * 0.85).clamp(0.05, 0.85);
            let mut body = format!(
                "{header}param tune = {:.3} (0.5..2.0)\nparam cutoff = {:.0}Hz (250Hz..12000Hz)\nparam space = {:.2} (0..0.6)\n\n",
                tune, cutoff, rev_mix
            );
            let mut names = Vec::new();
            for (idx, &(hz, rel_db)) in f.global_peaks.iter().take(6).enumerate() {
                let n = format!("p{}", idx + 1);
                body.push_str(&format!(
                    "let {n} = sine({:.1}Hz * tune) |> gain({:.1}dB)\n",
                    hz,
                    rel_db.clamp(-24.0, 0.0)
                ));
                names.push(n);
            }
            body.push_str(&format!(
                "mix({})\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain={:.2}, release={:.0}ms)\n  |> lpf(cutoff)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                names.join(", "),
                atk_ms,
                dec_ms,
                sustain,
                rel_ms,
                lufs
            ));
            body
        }
        Archetype::PolyphonicTimeline => {
            let tune = 0.90 + g[0] * 0.20;
            let tail_scale = 0.65 + g[4] * 0.95;
            let mut body = format!(
                "{header}param tune = {:.3} (0.5..2.0)\nparam cutoff = {:.0}Hz (300Hz..12000Hz)\nparam space = {:.2} (0..0.6)\n\n",
                tune, cutoff, rev_mix
            );
            let mut event_names = Vec::new();
            for (idx, ev) in f.timeline.iter().take(8).enumerate() {
                let en = format!("e{}", idx + 1);
                let mut partials = Vec::new();
                for &(hz, p_db) in ev.peaks.iter().take(3) {
                    partials.push(format!(
                        "sine({:.1}Hz * tune) |> gain({:.1}dB)",
                        hz,
                        p_db.clamp(-20.0, 0.0)
                    ));
                }
                let voice = if partials.len() == 1 {
                    partials[0].clone()
                } else {
                    format!("mix({})", partials.join(", "))
                };
                let ev_dec = (ev.dur_ms * tail_scale).clamp(45.0, 1400.0).round();
                let ev_atk = (atk_ms * 0.4).clamp(4.0, 45.0).round();
                let shaped = format!(
                    "({voice}) |> env(attack={:.0}ms, decay={:.0}ms, sustain=0.05, release=60ms) |> gain({:.1}dB)",
                    ev_atk,
                    ev_dec,
                    ev.rel_db.clamp(-22.0, 0.0)
                );
                if ev.time_ms <= 8.0 {
                    body.push_str(&format!("let {en} = {shaped}\n"));
                } else {
                    body.push_str(&format!(
                        "let {en} = at({:.0}ms, {shaped})\n",
                        ev.time_ms
                    ));
                }
                event_names.push(en);
            }
            body.push_str(&format!(
                "mix({})\n  |> lpf(cutoff)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                event_names.join(", "),
                lufs
            ));
            body
        }
        Archetype::TonalSine => {
            let sustain = (g[2] * 0.85).clamp(0.0, 0.85);
            format!(
                "{header}param pitch = {:.1}Hz (40Hz..4000Hz)\nparam cutoff = {:.0}Hz (150Hz..12000Hz)\nparam space = {:.2} (0..0.6)\n\nsine(pitch)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain={:.2}, release={:.0}ms)\n  |> lpf(cutoff)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                f_main, cutoff, rev_mix, atk_ms, dec_ms, sustain, rel_ms, lufs
            )
        }
        Archetype::TonalSaw => {
            let sustain = (g[2] * 0.85).clamp(0.0, 0.85);
            let cut_end = (cutoff * (0.35 + g[2] * 0.65)).max(150.0);
            format!(
                "{header}param pitch = {:.1}Hz (40Hz..3000Hz)\nparam cutoff = {:.0}Hz (150Hz..12000Hz)\nparam space = {:.2} (0..0.6)\n\nsaw(pitch)\n  |> ladder(cutoff=ramp(cutoff, {:.0}Hz, curve=exp), res=0.22)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain={:.2}, release={:.0}ms)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                f_main, cutoff, rev_mix, cut_end, atk_ms, dec_ms, sustain, rel_ms, lufs
            )
        }
        Archetype::ChirpSweep => {
            let f_start = lerp_log(g[0], 45.0, 4200.0);
            let f_end = lerp_log(g[1], 35.0, 4200.0);
            let cut = lerp_log(g[2], 200.0, 10000.0);
            format!(
                "{header}param start_hz = {:.1}Hz (45Hz..4200Hz)\nparam end_hz = {:.1}Hz (35Hz..4200Hz)\nparam cutoff = {:.0}Hz (200Hz..10000Hz)\nparam space = {:.2} (0..0.6)\n\nchirp(start_hz, end_hz, curve=exp)\n  |> lpf(cutoff)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain=0.05, release={:.0}ms)\n  |> reverb(room=0.38, damp=0.5, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                f_start, f_end, cut, rev_mix, atk_ms, dec_ms, rel_ms, lufs
            )
        }
        Archetype::KickImpact => {
            let end_hz = lerp_log(g[0], 34.0, 120.0);
            let start_hz = lerp_log(g[1], 80.0, 420.0).max(end_hz + 25.0);
            let cut = lerp_log(g[2], 280.0, 5000.0);
            let punch = (0.35 + g[3] * 0.65).clamp(0.3, 1.0);
            let k_dec = (60.0 + g[4] * (dur * 850.0)).round().clamp(50.0, 900.0);
            let noise_db = -28.0 + g[5] * 14.0;
            format!(
                "{header}param punch_hz = {:.0}Hz (80Hz..420Hz)\nparam sub_hz = {:.0}Hz (34Hz..120Hz)\nparam punch = {:.2} (0.2..1.0)\nparam cutoff = {:.0}Hz (280Hz..5000Hz)\n\nlet body = kick(freq=punch_hz, end=sub_hz, decay={:.0}ms, punch=punch)\nlet click = noise(pink) |> lpf(cutoff) |> env(attack=1ms, decay=35ms, sustain=0.0) |> gain({:.1}dB)\nmix(body, click)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                start_hz, end_hz, punch, cut, k_dec, noise_db, lufs
            )
        }
        Archetype::ModalWood | Archetype::ModalGlass | Archetype::ModalMetal => {
            let mat = match arch {
                Archetype::ModalWood => "wood",
                Archetype::ModalGlass => "glass",
                _ => "metal",
            };
            let strike = (0.25 + g[2] * 0.72).clamp(0.2, 0.95);
            let m_dec = (40.0 + g[4] * (dur * 900.0)).round().clamp(40.0, 3000.0);
            format!(
                "{header}param pitch = {:.1}Hz (80Hz..3600Hz)\nparam cutoff = {:.0}Hz (300Hz..12000Hz)\nparam strike = {:.2} (0.1..1.0)\nparam space = {:.2} (0..0.6)\n\nmodal(pitch, material={mat}, decay={:.0}ms, strike=strike)\n  |> lpf(cutoff)\n  |> reverb(room=0.42, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                f_main, cutoff, strike, rev_mix, m_dec, lufs
            )
        }
        Archetype::BellChime => {
            let b_dec = (80.0 + g[4] * (dur * 920.0)).round().clamp(60.0, 3000.0);
            format!(
                "{header}param pitch = {:.1}Hz (120Hz..4400Hz)\nparam cutoff = {:.0}Hz (400Hz..12000Hz)\nparam space = {:.2} (0..0.6)\n\nbell(pitch, decay={:.0}ms)\n  |> lpf(cutoff)\n  |> reverb(room=0.5, damp=0.4, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                f_main, cutoff, rev_mix, b_dec, lufs
            )
        }
        Archetype::FmPluck => {
            let ratio = 1.0 + (g[2] * 4.0).round() * 0.5;
            let index = 0.6 + g[3] * 4.5;
            let fm_dec = (50.0 + g[4] * (dur * 850.0)).round().clamp(40.0, 2500.0);
            format!(
                "{header}param pitch = {:.1}Hz (60Hz..3500Hz)\nparam cutoff = {:.0}Hz (300Hz..12000Hz)\nparam index = {:.2} (0.5..6.0)\nparam space = {:.2} (0..0.6)\n\nfm(pitch, ratio={:.1}, index=index, decay={:.0}ms)\n  |> lpf(cutoff)\n  |> env(attack=2ms, decay={:.0}ms, sustain=0.05, release={:.0}ms)\n  |> reverb(room=0.45, damp=0.45, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                f_main, cutoff, index, rev_mix, ratio, fm_dec, dec_ms, rel_ms, lufs
            )
        }
        Archetype::NoiseShaped => {
            // Soft pink/brown noise only + gentle lowpass ceiling so it never sounds like harsh static
            let c0 = lerp_log(g[0], 180.0, 5200.0);
            let c1 = lerp_log(g[1], 180.0, 5200.0);
            let q = 0.8 + g[2] * 2.2;
            let color = if f.centroid_hz < 1000.0 { "brown" } else { "pink" };
            format!(
                "{header}param cutoff_start = {:.0}Hz (180Hz..5200Hz)\nparam cutoff_end = {:.0}Hz (180Hz..5200Hz)\nparam resonance = {:.2} (0.6..3.5)\nparam space = {:.2} (0..0.6)\n\nnoise({color})\n  |> bpf(cutoff=ramp(cutoff_start, cutoff_end, curve=exp), q=resonance)\n  |> lpf(6500Hz)\n  |> env(attack={:.0}ms, decay={:.0}ms, sustain=0.08, release={:.0}ms)\n  |> reverb(room=0.45, damp=0.55, mix=space)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
                c0, c1, q, rev_mix, atk_ms, dec_ms, rel_ms, lufs.min(-18.0)
            )
        }
    }
}

fn extract_features(buf: &AudioBuffer, report: &analysis::AcousticReport) -> ExtractedFeatures {
    let mono = buf.mono_mix();
    let sr = buf.sample_rate as f64;
    let n = mono.len();

    let mut last_active = n;
    for i in (0..n).rev() {
        if mono[i].abs() > 0.0005 {
            last_active = (i + (sr * 0.04) as usize).min(n);
            break;
        }
    }
    let raw_dur = n as f64 / sr;
    let duration_sec = if raw_dur <= 4.0 {
        raw_dur.clamp(0.06, 4.0)
    } else {
        (last_active as f64 / sr).max(0.06)
    };
    let flatness = analysis::spectral_flatness(buf);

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
    let attack_ms = (peak_idx as f64 * 5.0).clamp(2.0, 400.0);

    let thresh_decay = peak_val * 0.12;
    let mut decay_idx = env.len();
    for (i, &v) in env.iter().enumerate().skip(peak_idx) {
        if v <= thresh_decay {
            decay_idx = i;
            break;
        }
    }
    let decay_ms =
        ((decay_idx.saturating_sub(peak_idx)) as f64 * 5.0).clamp(25.0, duration_sec * 1000.0);
    let mid_idx =
        (peak_idx + (env.len().saturating_sub(peak_idx)) / 2).min(env.len().saturating_sub(1));
    let sustain_ratio = if peak_val > 1e-6 {
        (env[mid_idx] / peak_val).clamp(0.0, 1.0)
    } else {
        0.1
    };

    let slice_len = ((sr * 0.09) as usize).max(512).min(last_active);
    let p_start = estimate_pitch(&mono[..slice_len], buf.sample_rate);
    let mid_start =
        ((last_active as f64 * 0.30) as usize).min(last_active.saturating_sub(slice_len));
    let p_mid = estimate_pitch(&mono[mid_start..mid_start + slice_len], buf.sample_rate);
    let end_start =
        ((last_active as f64 * 0.65) as usize).min(last_active.saturating_sub(slice_len));
    let p_end = estimate_pitch(&mono[end_start..end_start + slice_len], buf.sample_rate);

    let global_peaks = extract_spectral_peaks(&mono[..last_active], buf.sample_rate, 6);
    let timeline = extract_polyphonic_timeline(&mono[..last_active], buf.sample_rate, &report.onsets_ms);

    ExtractedFeatures {
        duration_sec,
        target_lufs: if report.integrated_lufs > -80.0 {
            report.integrated_lufs
        } else {
            -16.0
        },
        flatness,
        f0_start: p_start.0.clamp(38.0, 4500.0),
        f0_mid: p_mid.0.clamp(38.0, 4500.0),
        f0_end: p_end.0.clamp(38.0, 4500.0),
        attack_ms,
        decay_ms,
        sustain_ratio,
        centroid_hz: report.spectral_centroid_hz.max(120.0),
        rolloff_hz: report.spectral_rolloff_hz.max(300.0),
        stereo_width: report.stereo_width,
        global_peaks,
        timeline,
    }
}

/// Extract up to `max_peaks` well-separated prominent spectral peaks `(hz, rel_db)`.
fn extract_spectral_peaks(samples: &[f32], sample_rate: u32, max_peaks: usize) -> Vec<(f64, f64)> {
    if samples.len() < 128 {
        return Vec::new();
    }
    let fft_n = 4096usize;
    let bins = fft_n / 2 + 1;
    let win = hann_window(fft_n);
    let mut avg_mag = vec![0.0f64; bins];
    let mut work = vec![Complex::default(); fft_n];
    let hop = fft_n / 2;
    let mut pos = 0usize;
    let mut frames = 0usize;

    loop {
        for i in 0..fft_n {
            let s = samples.get(pos + i).copied().unwrap_or(0.0) as f64;
            work[i] = Complex::new(s * win[i], 0.0);
        }
        fft_in_place(&mut work);
        for b in 0..bins {
            avg_mag[b] += work[b].mag();
        }
        frames += 1;
        if pos + fft_n >= samples.len() || frames >= 32 {
            break;
        }
        pos += hop;
    }
    if frames == 0 {
        return Vec::new();
    }

    let sr = sample_rate as f64;
    let hz_per_bin = sr / fft_n as f64;
    let min_b = ((55.0 / hz_per_bin).ceil() as usize).max(2);
    let max_b = ((6500.0 / hz_per_bin).floor() as usize).min(bins - 2);

    // Collect local maxima with parabolic interpolation
    let mut candidates: Vec<(f64, f64)> = Vec::new();
    for b in min_b..max_b {
        let m = avg_mag[b];
        if m > avg_mag[b - 1] && m >= avg_mag[b + 1] && m > 1e-6 {
            let a = avg_mag[b - 1];
            let c = avg_mag[b + 1];
            let denom = a - 2.0 * m + c;
            let delta = if denom.abs() > 1e-12 {
                (0.5 * (a - c) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let hz = (b as f64 + delta) * hz_per_bin;
            candidates.push((hz, m));
        }
    }
    candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut peaks: Vec<(f64, f64)> = Vec::new();
    let max_m = candidates.first().map(|c| c.1).unwrap_or(1.0).max(1e-9);
    for (hz, m) in candidates {
        let rel_db = 20.0 * (m / max_m).max(1e-6).log10();
        if rel_db < -22.0 {
            break;
        }
        // Require at least ~1 semitone separation (ratio 1.06) to avoid muddy beating clusters
        let too_close = peaks.iter().any(|&(phz, _)| {
            let r = if hz > phz { hz / phz } else { phz / hz };
            r < 1.06
        });
        if !too_close {
            peaks.push((hz, rel_db));
            if peaks.len() >= max_peaks {
                break;
            }
        }
    }
    peaks
}

/// Segment audio into timed musical events (onset-driven or slice-driven) and transcribe each event's chord/notes.
fn extract_polyphonic_timeline(
    samples: &[f32],
    sample_rate: u32,
    onsets_ms: &[f64],
) -> Vec<TimelineEvent> {
    let sr = sample_rate as f64;
    let total_ms = (samples.len() as f64 / sr) * 1000.0;
    if total_ms < 120.0 {
        return Vec::new();
    }

    // Build start times in ms: use detected onsets if >= 2, else 6 musical slices across active span
    let mut starts_ms: Vec<f64> = if onsets_ms.len() >= 2 {
        onsets_ms.iter().copied().take(8).collect()
    } else {
        let n_slices = ((total_ms / 180.0).round() as usize).clamp(3, 6);
        (0..n_slices)
            .map(|k| k as f64 * (total_ms / n_slices as f64))
            .collect()
    };
    starts_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let mut raw_events: Vec<(f64, f64, f64, Vec<(f64, f64)>)> = Vec::new();
    let mut max_rms = 1e-9f64;

    for idx in 0..starts_ms.len() {
        let t0 = starts_ms[idx];
        let t1 = starts_ms
            .get(idx + 1)
            .copied()
            .unwrap_or(total_ms)
            .min(total_ms);
        let s0 = ((t0 * 0.001 * sr) as usize).min(samples.len().saturating_sub(1));
        let s1 = ((t1 * 0.001 * sr) as usize)
            .max(s0 + ((sr * 0.08) as usize))
            .min(samples.len());
        if s1 <= s0 + 128 {
            continue;
        }
        let seg = &samples[s0..s1];
        let rms = (seg.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / seg.len() as f64)
            .sqrt();
        if rms < 0.008 {
            continue;
        }
        if rms > max_rms {
            max_rms = rms;
        }
        let peaks = extract_spectral_peaks(seg, sample_rate, 3);
        if !peaks.is_empty() {
            raw_events.push((t0, (t1 - t0).max(80.0), rms, peaks));
        }
    }

    raw_events
        .into_iter()
        .map(|(t0, dur, rms, peaks)| TimelineEvent {
            time_ms: t0,
            dur_ms: dur,
            rel_db: 20.0 * (rms / max_rms).max(1e-4).log10(),
            peaks,
        })
        .collect()
}

/// Hybrid autocorrelation + FFT peak fundamental frequency estimator -> (hz, confidence 0..1).
fn estimate_pitch(samples: &[f32], sample_rate: u32) -> (f64, f64) {
    if samples.len() < 64 {
        return (440.0, 0.0);
    }
    let sr = sample_rate as f64;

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

/// Pure-Rust Spectral Modeling Synthesis (SMS):
/// Tracks up to 40 prominent sinusoidal partials across 24 STFT time frames + optional soft
/// time-varying residual layer for percussive/breathy textures -> editable `.sona` with live
/// `tune` (pitch shift without tempo change), `bright` (spectral tilt), and `space` knobs!
fn reverse_hifi_sms(
    reference: &AudioBuffer,
    ref_report: &analysis::AcousticReport,
    opts: &ReverseOptions,
) -> Result<ReverseResult, String> {
    let mono = reference.mono_mix();
    let sr = reference.sample_rate as f64;
    let n = mono.len();
    let dur = (n as f64 / sr).max(0.06);
    let flatness = analysis::spectral_flatness(reference);

    const TIME_SLICES: usize = 24;
    const FFT_N: usize = 2048;
    const BINS: usize = FFT_N / 2 + 1;
    const MAX_PARTIALS: usize = 40;

    let win = hann_window(FFT_N);
    let hz_per_bin = sr / FFT_N as f64;
    let min_b = ((45.0 / hz_per_bin).ceil() as usize).max(2);
    let max_b = ((11_500.0 / hz_per_bin).floor() as usize).min(BINS - 2);

    // 1. Compute 24-frame STFT magnitude spectra + per-frame RMS contour
    let mut frames_mag: Vec<Vec<f64>> = Vec::with_capacity(TIME_SLICES);
    let mut frame_rms = [0.0f64; TIME_SLICES];
    let mut work = vec![Complex::default(); FFT_N];
    let mut all_peaks: Vec<(f64, f64)> = Vec::new(); // (hz, strength)

    for t in 0..TIME_SLICES {
        let center = if TIME_SLICES > 1 {
            (t as f64 / (TIME_SLICES - 1) as f64) * (n.saturating_sub(1)) as f64
        } else {
            0.0
        };
        let start = (center as isize - (FFT_N / 2) as isize).max(0) as usize;
        let mut sq = 0.0;
        for i in 0..FFT_N {
            let s = mono.get(start + i).copied().unwrap_or(0.0) as f64;
            sq += s * s;
            work[i] = Complex::new(s * win[i], 0.0);
        }
        frame_rms[t] = (sq / FFT_N as f64).sqrt();
        fft_in_place(&mut work);

        let mut mags = vec![0.0f64; BINS];
        for b in 0..BINS {
            mags[b] = work[b].mag();
        }

        // Collect local spectral peaks from EVERY time frame so melodies, chords & sweeps are all captured
        for b in min_b..max_b {
            let m = mags[b];
            if m > mags[b - 1] && m >= mags[b + 1] && m > 1e-5 {
                let a = mags[b - 1];
                let c = mags[b + 1];
                let denom = a - 2.0 * m + c;
                let delta = if denom.abs() > 1e-12 {
                    (0.5 * (a - c) / denom).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                let hz = (b as f64 + delta) * hz_per_bin;
                all_peaks.push((hz, m));
            }
        }
        frames_mag.push(mags);
    }

    // 2. Select top MAX_PARTIALS unique frequencies across all time frames (>= 3.2% spacing)
    all_peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut chosen_hz: Vec<f64> = Vec::with_capacity(MAX_PARTIALS);
    for (hz, _) in all_peaks {
        let too_close = chosen_hz.iter().any(|&p| {
            let r = if hz > p { hz / p } else { p / hz };
            r < 1.032
        });
        if !too_close {
            chosen_hz.push(hz);
            if chosen_hz.len() >= MAX_PARTIALS {
                break;
            }
        }
    }
    chosen_hz.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    // 3. Track exact amplitude envelope (0..100) for each partial across all 24 time frames
    let mut tracks: Vec<(f64, [f64; TIME_SLICES])> = Vec::with_capacity(chosen_hz.len());
    let mut global_max = 1e-9f64;

    for &hz in &chosen_hz {
        let bin_f = hz / hz_per_bin;
        let b_lo = ((bin_f - 1.5).floor() as isize).clamp(1, (BINS - 1) as isize) as usize;
        let b_hi = ((bin_f + 1.5).ceil() as isize).clamp(b_lo as isize, (BINS - 1) as isize) as usize;
        let mut env = [0.0f64; TIME_SLICES];
        for t in 0..TIME_SLICES {
            let mut pk = 0.0f64;
            for b in b_lo..=b_hi {
                if frames_mag[t][b] > pk {
                    pk = frames_mag[t][b];
                }
            }
            env[t] = pk;
            if pk > global_max {
                global_max = pk;
            }
        }
        tracks.push((hz, env));
    }

    // Emit compact readable `partials(...)` specification string
    let mut spec_parts: Vec<String> = Vec::with_capacity(tracks.len());
    for (hz, env) in &tracks {
        let max_t = env.iter().copied().fold(0.0f64, f64::max);
        if max_t < global_max * 0.015 {
            continue;
        }
        let amps_str: Vec<String> = env
            .iter()
            .map(|&v| format!("{}", ((v / global_max) * 100.0).round().clamp(0.0, 100.0) as u32))
            .collect();
        spec_parts.push(format!("{:.1}:{}", hz, amps_str.join(",")));
    }
    let spec = spec_parts.join("; ");

    // Ear-safe loudness matched to reference (clamped to [-24, -15] LUFS)
    let lufs = if ref_report.integrated_lufs > -80.0 {
        ref_report.integrated_lufs.clamp(-24.0, -15.0)
    } else {
        -16.0
    };
    let width = ref_report.stereo_width.clamp(0.15, 0.85);

    // 4. Optional soft time-varying residual texture ONLY when source has real breath/noise/transient energy
    let include_residual = flatness > 0.14;
    let res_db = if flatness > 0.40 {
        -6.0
    } else if flatness > 0.25 {
        -13.0
    } else {
        -20.0
    };
    let max_rms = frame_rms.iter().copied().fold(1e-9f64, f64::max);
    let res_env: Vec<String> = frame_rms
        .iter()
        .map(|&r| format!("{}", ((r / max_rms) * 100.0).round().clamp(0.0, 100.0) as u32))
        .collect();
    let res_center = ref_report.spectral_centroid_hz.clamp(350.0, 4800.0);

    let code = if include_residual {
        format!(
            "# Hi-Fi SMS reverse-synthesis of '{}' ({} tracked partials + soft residual)\n\
             # Morph freely: drag `tune` for pitch-shift without speed change, edit `duration` for time-stretch!\n\
             duration {:.2}s\n\
             seed 42\n\
             param tune = 1.000 (0.5..2.0)\n\
             param bright = 1.00 (0.25..2.5)\n\
             param width = {:.2} (0..1.0)\n\
             param residual_db = {:.1}dB (-36dB..-4dB)\n\
             \n\
             let tones = partials(\"{}\", pitch=tune, bright=bright, width=width)\n\
             let tex = residual(\"{}\") |> bpf({:.0}Hz, q=0.9) |> lpf(6500Hz) |> gain(residual_db)\n\
             mix(tones, tex)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
            opts.label,
            spec_parts.len(),
            dur,
            width,
            res_db,
            spec,
            res_env.join(","),
            res_center,
            lufs
        )
    } else {
        format!(
            "# Hi-Fi SMS reverse-synthesis of '{}' ({} tracked time-varying partials)\n\
             # Morph freely: drag `tune` for pitch-shift without speed change, edit `duration` for time-stretch!\n\
             duration {:.2}s\n\
             seed 42\n\
             param tune = 1.000 (0.5..2.0)\n\
             param bright = 1.00 (0.25..2.5)\n\
             param width = {:.2} (0..1.0)\n\
             \n\
             partials(\"{}\", pitch=tune, bright=bright, width=width)\n  |> normalize({:.1}LUFS)\n  |> limit(-1.5dB)\n",
            opts.label,
            spec_parts.len(),
            dur,
            width,
            spec,
            lufs
        )
    };

    let render_opts = RenderOptions {
        sample_rate_override: Some(reference.sample_rate),
        seed_override: Some(42),
        vars: Vec::new(),
    };
    let reconstructed = dsl::render_source(&code, &render_opts)?;
    let comparison = analysis::compare(reference, &reconstructed);

    let wav_est_bytes = (44 + reference.len() * 4) as f64;
    let compression_ratio = wav_est_bytes / (code.len().max(1) as f64);

    Ok(ReverseResult {
        archetype: format!("sms-hifi ({} partials)", spec_parts.len()),
        code,
        reconstructed,
        comparison,
        iterations: 1,
        compression_ratio,
    })
}

fn reverse_bank(reference: &AudioBuffer, opts: &ReverseOptions) -> Result<ReverseResult, String> {
    let (name, fit) = if opts.mode == ReverseMode::Auto {
        ("auto", crate::decompile::auto::decompile(reference, opts.effort)?)
    } else {
        ("ddsp-bank", crate::decompile::bank::decompile(reference, opts.effort)?)
    };
    let comparison = analysis::compare(&fit.reference, &fit.audio);
    let wav_est_bytes = (44 + reference.len() * 4) as f64;
    Ok(ReverseResult {
        archetype: format!("{name} ({})", fit.model),
        compression_ratio: wav_est_bytes / (fit.code.len().max(1) as f64),
        code: fit.code,
        reconstructed: fit.audio,
        comparison,
        iterations: fit.steps,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn reverse_smart_decompile(
    reference: &AudioBuffer,
    opts: &ReverseOptions,
) -> Result<ReverseResult, String> {
    let target = crate::decompile::search::Target::new(reference.clone())?;
    use crate::decompile::search::{Engine, decompile_with};
    let (engine, label) = match opts.mode {
        ReverseMode::Ddsp => (Engine::Gradient, "decompile-ddsp"),
        _ => (Engine::CmaEs, "decompile-smart"),
    };
    let dec = decompile_with(&target, engine, opts.effort, false)?;
    let comparison = analysis::compare(&target.audio, &dec.audio);
    let wav_est_bytes = (44 + reference.len() * 4) as f64;
    let compression_ratio = wav_est_bytes / (dec.code.len().max(1) as f64);
    Ok(ReverseResult {
        archetype: format!(
            "{label} ({} evals, {} pruned)",
            dec.evals, dec.pruned
        ),
        code: dec.code,
        reconstructed: dec.audio,
        comparison,
        iterations: dec.evals,
        compression_ratio,
    })
}

#[cfg(target_arch = "wasm32")]
fn reverse_smart_decompile(
    _reference: &AudioBuffer,
    _opts: &ReverseOptions,
) -> Result<ReverseResult, String> {
    Err("The 'smart' and 'ddsp' modes require native multi-threaded CLI/MCP execution; use 'hifi' or 'synth' in WASM.".to_string())
}
