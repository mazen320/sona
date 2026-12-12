//! Psychoacoustic perceptual scoring and multi-layer Audio -> Editable Code decompiler.
//!
//! `score` works on all targets (including WASM) with zero external crates:
//! 3-resolution STFT + A-weighting + Bark-scale simultaneous & forward masking +
//! onset spectral flux + loudness envelope + octave centroid + tonality + stereo width.
//!
//! `search` (`sona reverse --mode smart`) uses multi-threaded CMA-ES, missing-energy
//! layer seeding, structural evolution, and part pruning to emit <=15-line readable
//! `.sona` scripts with 4 live `param` knobs and zero `partials()` dumps.

pub mod ddsp;
pub mod recipe;
pub mod score;
#[cfg(not(target_arch = "wasm32"))]
pub mod search;

use crate::dsp::AudioBuffer;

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
