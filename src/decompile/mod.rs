//! Psychoacoustic perceptual scoring and multi-layer Audio -> Editable Code decompiler.
//!
//! `score` works on all targets (including WASM) with zero external crates:
//! 3-resolution STFT + A-weighting + Bark-scale simultaneous & forward masking +
//! onset spectral flux + loudness envelope + octave centroid + tonality + stereo width.
//!
//! `search` (`sona reverse --mode smart`) uses multi-threaded CMA-ES, missing-energy
//! layer seeding, structural evolution, and part pruning to emit <=15-line readable
//! `.sona` scripts with 4 live `param` knobs and zero `partials()` dumps.

pub mod auto;
pub mod bank;
pub mod ddsp;
pub mod recipe;
pub mod score;
#[cfg(not(target_arch = "wasm32"))]
pub mod search;

use crate::analysis;
use crate::dsp::AudioBuffer;

/// Trims leading and trailing silence, caps the length to `max_seconds`, and
/// picks the loudness to master to: the reference's own, lowered if it would
/// push peaks above -1.5 dBFS.
pub fn prepare(mut audio: AudioBuffer, max_seconds: f64) -> Result<(AudioBuffer, f64), String> {
    let peak = audio.peak_linear();
    if peak < 1e-4 {
        return Err("silent input".into());
    }
    let loud = |i: usize, k: f64| audio.left[i].abs().max(audio.right[i].abs()) as f64 > peak * k;
    let first = (0..audio.len()).find(|&i| loud(i, 0.003)).unwrap_or(0);
    let pad = (audio.sample_rate as f64 * 0.001) as usize;
    let start = if first > 4 * pad { first - pad } else { 0 };
    let tail = (0..audio.len()).rposition(|i| loud(i, 0.001)).unwrap_or(0) + 4 * pad;
    let end = tail.min(audio.len()).min(start + (max_seconds * audio.sample_rate as f64) as usize);
    audio.left = audio.left[start..end].to_vec();
    audio.right = audio.right[start..end].to_vec();
    let rep = analysis::analyze(&audio);
    let lufs = if rep.integrated_lufs.is_finite() {
        let safe_cap = (rep.integrated_lufs - rep.peak_dbfs - 1.5).min(-8.0);
        let desired = rep.integrated_lufs.min(safe_cap);
        ((desired * 2.0).round() / 2.0).clamp(-30.0, -8.0)
    } else {
        -14.0
    };
    Ok((audio, lufs))
}

/// Compute 0..100 psychoacoustic perceptual similarity and detailed distance breakdown.
pub fn perceptual_similarity(reference: &AudioBuffer, candidate: &AudioBuffer) -> (f64, score::Distance) {
    if reference.is_empty() || candidate.is_empty() {
        return (0.0, score::Distance::default());
    }
    let fp_ref = score::Fingerprint::new(reference);
    let fp_cand = score::Fingerprint::new(candidate);
    let dist = score::distance(&fp_ref, &fp_cand);
    (dist.score().clamp(0.0, 100.0), dist)
}
