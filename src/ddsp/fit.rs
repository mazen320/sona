//! Gradient replacements for the CMA-ES stages of the decompiler.

use super::loss::{SpectralLoss, Weights};
use super::optim::{Found, adam, lbfgs};
use super::recipe::Twin;
use crate::decompile::recipe::Recipe;

/// Gradient evaluations per stage.
#[derive(Debug, Clone, Copy)]
pub struct Schedule {
    /// Transport-assisted Adam: find the right partials and onsets.
    pub coarse: usize,
    /// Adam on the judge itself.
    pub fine: usize,
    /// L-BFGS on the judge with sharper corners.
    pub polish: usize,
    pub lr: f64,
}

/// Tune every gene of `start` without changing its structure.
pub fn refine(twin: &Twin, loss: &SpectralLoss, start: &Recipe, s: Schedule) -> (Recipe, Found) {
    let eval = |x: &[f64], w: &Weights| {
        let mut r = start.clone();
        r.set_genes(x);
        twin.value_and_grad(&r, loss, w)
    };
    let scale = start.gene_scales();
    let bounds = (0.0, 1.0);
    let judge = Weights { smooth: 0.1, ..Weights::judge() };
    let mut at = Found { x: start.genes(), value: f64::INFINITY, steps: 0 };
    let mut steps = 0;
    if s.coarse > 0 {
        at = adam(|x| eval(x, &Weights::coarse()), &at.x, &scale, bounds, s.lr, s.coarse);
        steps += at.steps;
    }
    if s.fine > 0 {
        let lr = if s.coarse > 0 { 0.6 * s.lr } else { s.lr };
        at = adam(|x| eval(x, &judge), &at.x, &scale, bounds, lr, s.fine);
        steps += at.steps;
    }
    if s.polish > 0 {
        at = lbfgs(|x| eval(x, &Weights { smooth: 0.02, ..judge }), &at.x, &scale, bounds, s.polish);
        steps += at.steps;
    }
    let mut best = start.clone();
    best.set_genes(&at.x);
    (best, Found { steps, ..at })
}
