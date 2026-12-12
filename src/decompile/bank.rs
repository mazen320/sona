//! `sona reverse --mode bank`: fits the 64-128 parameter DDSP bank
//! (`crate::ddsp::bank`) and prints it as editable `modes()`, `voice()` and
//! `texture()` layers. Single-threaded, so it also runs in WASM.
//!
//! Three model shapes compete on a short budget, the best one gets the rest:
//!
//! | Shape | Blocks | Params |
//! |---|---|---|
//! | voice | pitch + level knots, 5 moving formants, 6x6 texture | 91 |
//! | plate | 32 modes with onsets, 4x4 texture | 112 |
//! | foley | 12 modes with onsets, 2 pitch glides, 9x9 texture | 127 |
//! | texture | 7 modes, 1 pitch glide, 10x10 texture | 126 |

use crate::ddsp::bank::{Bank, Shape};
use crate::ddsp::loss::{SpectralLoss, Weights};
use crate::dsl::{RenderOptions, render_source};
use crate::dsp::AudioBuffer;

pub const SHAPES: [(&str, Shape); 4] = [
    ("voice", Shape { modes: 0, glides: 0, formants: 5, noise_bands: 6, noise_knots: 6 }),
    ("plate", Shape { modes: 32, glides: 0, formants: 0, noise_bands: 4, noise_knots: 4 }),
    ("foley", Shape { modes: 12, glides: 2, formants: 0, noise_bands: 9, noise_knots: 9 }),
    ("texture", Shape { modes: 7, glides: 1, formants: 0, noise_bands: 10, noise_knots: 10 }),
];

pub struct Fitted {
    pub code: String,
    /// The reference after trimming, which `audio` should be compared with.
    pub reference: AudioBuffer,
    /// What the printed script renders.
    pub audio: AudioBuffer,
    /// Winning shape name and its summary.
    pub model: String,
    pub steps: usize,
}

fn level_like(b: &AudioBuffer, like: &AudioBuffer) -> AudioBuffer {
    let mut b = b.clone();
    let peak = b.peak_linear().max(1e-12);
    b.scale((like.peak_linear() / peak) as f32);
    b
}

/// Gradient steps for screening each shape and for the final fit.
pub(super) fn budget(effort: f64) -> (usize, usize) {
    let e = effort.clamp(0.01, 1.0);
    ((24.0 + 40.0 * e) as usize, (90.0 + 500.0 * e) as usize)
}

pub fn decompile(reference: &AudioBuffer, effort: f64) -> Result<Fitted, String> {
    decompile_with(reference, effort, &SHAPES)
}

/// Fits each of `shapes` briefly, then refines the best.
pub fn decompile_with(reference: &AudioBuffer, effort: f64, shapes: &[(&str, Shape)]) -> Result<Fitted, String> {
    let (trimmed, lufs) = super::prepare(reference.clone(), 2.5)?;
    let sr = trimmed.sample_rate;
    let mut target: Vec<f64> = trimmed.mono_mix().iter().map(|v| *v as f64).collect();
    // Analysis windows need ~50 ms.
    let min_len = (0.05 * sr as f64) as usize;
    if target.len() < min_len {
        target.resize(min_len, 0.0);
    }
    let loss = SpectralLoss::new(&target, sr);
    let judge = Weights::judge();
    let (screen, refine) = budget(effort);
    let mut best: Option<(f64, &str, Bank, Vec<f64>)> = None;
    let mut steps = 0;
    for (name, shape) in shapes {
        let (bank, x0) = Bank::analyse(&target, sr, *shape);
        let found = bank.fit(&x0, &loss, screen);
        steps += found.steps;
        // Pick by the judge itself (`score.rs`), which the loss approximates.
        let heard = AudioBuffer::from_mono(sr, bank.render(&found.x).iter().map(|v| *v as f32).collect());
        let value = -super::perceptual_similarity(&level_like(&heard, &trimmed), &trimmed).0;
        if best.as_ref().is_none_or(|b| value < b.0) {
            best = Some((value, name, bank, found.x));
        }
    }
    let (_, name, bank, x) = best.ok_or("no model shape to fit")?;
    let found = bank.fit(&x, &loss, refine);
    steps += found.steps;
    // Keep the screened point if refining made the judge's score worse.
    let x = if loss.value(&bank.render(&found.x), &judge) <= loss.value(&bank.render(&x), &judge) { found.x } else { x };
    let code = bank.emit(&x, lufs);
    let opts = RenderOptions { sample_rate_override: Some(sr), seed_override: Some(42), vars: Vec::new() };
    let audio = render_source(&code, &opts)?;
    Ok(Fitted { code, reference: trimmed, audio, model: format!("{name}: {}", bank.describe()), steps })
}

