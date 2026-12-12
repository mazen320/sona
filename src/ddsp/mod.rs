//! Differentiable DSP (experimental): exact gradients from a perceptual
//! spectral loss back to synthesis parameters, in plain safe Rust.
//!
//! * `loss`: the decompiler's own judge, the classic multi-resolution STFT loss
//!   and spectral transport, each with `dL/d sample` through the inverse FFT
//! * `recipe`: differentiable twin of editable `Recipe`s (reverse mode through
//!   the loss and mix bus, forward mode inside each layer)
//! * `bank`: 64-128 parameter modal / harmonic / filtered-noise model with
//!   hand-derived adjoints
//! * `optim`: Adam and L-BFGS over a box
//! * `fit`: drop-in replacement for the CMA-ES refinement stage
//!
//! See `RESEARCH_DDSP.md` for the maths, measurements and open questions.

pub mod bank;
pub mod dual;
pub mod fft;
pub mod fit;
pub mod loss;
pub mod optim;
pub mod recipe;
