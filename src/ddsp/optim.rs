//! First-order optimisers over a box: Adam to travel, L-BFGS to land.

/// `x <- clamp(x)` bounds shared by every coordinate.
pub type Bounds = (f64, f64);

#[derive(Debug, Clone)]
pub struct Found {
    pub x: Vec<f64>,
    pub value: f64,
    /// Gradient evaluations spent.
    pub steps: usize,
}

/// Projected Adam with a cosine-decayed step. `scale` is the per-coordinate
/// step relative to `lr`. Returns the best point visited.
pub fn adam(
    mut f: impl FnMut(&[f64]) -> (f64, Vec<f64>),
    x0: &[f64],
    scale: &[f64],
    bounds: Bounds,
    lr: f64,
    steps: usize,
) -> Found {
    const B1: f64 = 0.85;
    const B2: f64 = 0.98;
    let n = x0.len();
    let mut x = x0.to_vec();
    let (mut m, mut v) = (vec![0.0; n], vec![0.0; n]);
    let mut best = Found { x: x.clone(), value: f64::INFINITY, steps };
    for t in 0..steps {
        let (value, g) = f(&x);
        if value < best.value {
            best.value = value;
            best.x.clone_from(&x);
        }
        let rate = lr * (0.05 + 0.95 * 0.5 * (1.0 + (std::f64::consts::PI * t as f64 / steps as f64).cos()));
        let (c1, c2) = (1.0 - B1.powi(t as i32 + 1), 1.0 - B2.powi(t as i32 + 1));
        for i in 0..n {
            let g = if g[i].is_finite() { g[i] } else { 0.0 };
            m[i] = B1 * m[i] + (1.0 - B1) * g;
            v[i] = B2 * v[i] + (1.0 - B2) * g * g;
            let step = rate * scale[i] * (m[i] / c1) / ((v[i] / c2).sqrt() + 1e-9);
            x[i] = (x[i] - step).clamp(bounds.0, bounds.1);
        }
    }
    best
}

/// Projected L-BFGS with Armijo backtracking, preconditioned by `scale`.
pub fn lbfgs(
    mut f: impl FnMut(&[f64]) -> (f64, Vec<f64>),
    x0: &[f64],
    scale: &[f64],
    bounds: Bounds,
    steps: usize,
) -> Found {
    const MEMORY: usize = 10;
    let n = x0.len();
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    // Optimise z = x / scale, so curvature is comparable across coordinates.
    let to_x = |z: &[f64]| -> Vec<f64> { z.iter().zip(scale).map(|(z, s)| (z * s).clamp(bounds.0, bounds.1)).collect() };
    let mut eval = |z: &[f64]| {
        let (v, g) = f(&to_x(z));
        (v, g.iter().zip(scale).map(|(g, s)| g * s).collect::<Vec<f64>>())
    };
    let project = |z: Vec<f64>| -> Vec<f64> { to_x(&z).iter().zip(scale).map(|(x, s)| x / s).collect() };
    let mut z: Vec<f64> = x0.iter().zip(scale).map(|(x, s)| x / s).collect();
    let (mut value, mut g) = eval(&z);
    let mut used = 1;
    let mut pairs: Vec<(Vec<f64>, Vec<f64>)> = Vec::new();
    while used < steps {
        // A coordinate pinned at its bound stays there while the slope agrees.
        let free: Vec<f64> = (0..n)
            .map(|i| {
                let x = z[i] * scale[i];
                let pinned = (x <= bounds.0 && g[i] > 0.0) || (x >= bounds.1 && g[i] < 0.0);
                if pinned { 0.0 } else { 1.0 }
            })
            .collect();
        let mut d: Vec<f64> = g.iter().zip(&free).map(|(g, f)| -g * f).collect();
        let mut alpha = Vec::new();
        for (s, y) in pairs.iter().rev() {
            let a = dot(s, &d) / dot(s, y);
            d.iter_mut().zip(y).for_each(|(d, y)| *d -= a * y);
            alpha.push(a);
        }
        match pairs.last() {
            Some((s, y)) => {
                let h = dot(s, y) / dot(y, y);
                d.iter_mut().for_each(|d| *d *= h);
            }
            None => {
                let size = dot(&d, &d).sqrt().max(1e-12);
                d.iter_mut().for_each(|d| *d *= 0.01 / size);
            }
        }
        for ((s, y), a) in pairs.iter().zip(alpha.iter().rev()) {
            let b = dot(y, &d) / dot(s, y);
            d.iter_mut().zip(s).for_each(|(d, s)| *d += (a - b) * s);
        }
        d.iter_mut().zip(&free).for_each(|(d, f)| *d *= f);
        let slope = dot(&d, &g);
        if slope >= -1e-12 {
            if pairs.is_empty() {
                break;
            }
            pairs.clear();
            continue;
        }
        let mut t = 1.0;
        let mut next = None;
        while used < steps && t > 1e-4 {
            let trial = project(z.iter().zip(&d).map(|(z, d)| z + t * d).collect());
            let (v, gt) = eval(&trial);
            used += 1;
            if v <= value + 1e-4 * t * slope {
                next = Some((trial, v, gt));
                break;
            }
            t *= 0.35;
        }
        let Some((trial, v, gt)) = next else {
            if pairs.is_empty() {
                break;
            }
            pairs.clear();
            continue;
        };
        let s: Vec<f64> = trial.iter().zip(&z).map(|(a, b)| a - b).collect();
        let y: Vec<f64> = gt.iter().zip(&g).map(|(a, b)| a - b).collect();
        if dot(&s, &y) > 1e-10 * dot(&y, &y).max(1e-300) {
            pairs.push((s, y));
            if pairs.len() > MEMORY {
                pairs.remove(0);
            }
        }
        let gain = value - v;
        (z, value, g) = (trial, v, gt);
        if gain < 1e-7 * value.abs() {
            break;
        }
    }
    Found { x: to_x(&z), value, steps: used }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rosenbrock(x: &[f64]) -> (f64, Vec<f64>) {
        let (a, b) = (1.0 - x[0], x[1] - x[0] * x[0]);
        (a * a + 100.0 * b * b, vec![-2.0 * a - 400.0 * x[0] * b, 200.0 * b])
    }

    #[test]
    fn lbfgs_solves_rosenbrock_and_respects_bounds() {
        let free = lbfgs(rosenbrock, &[-1.2, 1.0], &[1.0; 2], (-5.0, 5.0), 200);
        assert!(free.value < 1e-8 && (free.x[0] - 1.0).abs() < 1e-3, "{free:?}");
        // With x <= 0.5 the constrained optimum is (0.5, 0.25).
        let boxed = lbfgs(rosenbrock, &[-0.2, 0.1], &[1.0; 2], (-0.5, 0.5), 200);
        assert!((boxed.x[0] - 0.5).abs() < 1e-3 && (boxed.x[1] - 0.25).abs() < 1e-3, "{boxed:?}");
    }

    #[test]
    fn adam_descends_a_badly_scaled_bowl() {
        let f = |x: &[f64]| (x[0] * x[0] + 1e4 * x[1] * x[1], vec![2.0 * x[0], 2e4 * x[1]]);
        let r = adam(f, &[0.8, -0.6], &[1.0; 2], (-1.0, 1.0), 0.05, 200);
        assert!(r.value < 1e-2, "{r:?}");
    }
}
