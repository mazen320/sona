//! Experimental single-threaded inverse synthesis for short clips.
//!
//! Analysis fixes discrete topologies and nonlinear controls. The differentiable
//! synthesizer mixes actual DSL renders, with exact STFT gradients for gain and
//! a local waveform interpolation used to refine decay in direct mode.
use super::recipe::{self, ATT, Ctx, DEC, DUR, F, F2, F3, GAIN, Kind, Layer, MD, OFF, P, Recipe};
use crate::dsl::{RenderOptions, render_source};
use crate::dsp::{
    AudioBuffer,
    fft::{Complex, fft_in_place, hann_window},
};

const RATE: u32 = 24_000;
const MAX_SECONDS: f64 = 2.0;
const STEPS: i32 = 14;
const DB_RANGE: f64 = 36.0 * std::f64::consts::LN_10 / 20.0;

#[derive(Clone, Copy)]
pub enum Strategy {
    Direct,
    Distill,
}

struct Spectrum {
    hz: f64,
    centroid: f64,
    concentration: f64,
    peaks: Vec<(f64, f64)>,
}

fn spectrum(x: &[f32], center: usize, window: &[f64]) -> Spectrum {
    let n = window.len();
    let mut bins: Vec<_> = window
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            let value = (center + i)
                .checked_sub(n / 2)
                .and_then(|j| x.get(j))
                .unwrap_or(&0.0);
            Complex::new(w * f64::from(*value), 0.0)
        })
        .collect();
    fft_in_place(&mut bins);
    let powers: Vec<_> = bins[..n / 2]
        .iter()
        .map(|v| v.re * v.re + v.im * v.im)
        .collect();
    let bin_hz = RATE as f64 / n as f64;
    let total = powers.iter().sum::<f64>().max(1e-12);
    let centroid = powers
        .iter()
        .enumerate()
        .map(|(i, p)| i as f64 * p)
        .sum::<f64>()
        * bin_hz
        / total;
    let mut indices: Vec<_> = (2..powers.len() - 1)
        .filter(|&i| powers[i] > powers[i - 1] && powers[i] >= powers[i + 1])
        .collect();
    indices.sort_unstable_by(|&a, &b| powers[b].total_cmp(&powers[a]));
    let peaks: Vec<_> = indices
        .iter()
        .take(8)
        .map(|&i| {
            let [a, b, c] = [powers[i - 1], powers[i], powers[i + 1]].map(|p| (p + 1e-16).ln());
            let delta = (0.5 * (a - c) / (a - 2.0 * b + c)).clamp(-0.5, 0.5);
            ((i as f64 + delta) * bin_hz, powers[i].sqrt())
        })
        .collect();
    let concentration = indices
        .first()
        .map_or(0.0, |&i| powers[i - 1..=i + 1].iter().sum::<f64>() / total);
    Spectrum {
        hz: peaks.first().map_or(centroid, |p| p.0),
        centroid,
        concentration,
        peaks,
    }
}

fn candidates(x: &[f32], ctx: &Ctx) -> Vec<Vec<Layer>> {
    const HOP: usize = RATE as usize / 200;
    let env: Vec<_> = x
        .chunks(HOP)
        .map(|chunk| {
            (chunk.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / chunk.len() as f64).sqrt()
        })
        .collect();
    let loudest = env.iter().copied().fold(0.0, f64::max);
    let start = env.iter().position(|&e| e > loudest * 0.04).unwrap_or(0);
    let mut starts = vec![start];
    for i in start + 1..env.len().saturating_sub(2) {
        let last = *starts.last().expect("first onset");
        if i - last >= 12
            && env[i - 3..i].iter().all(|&e| e < 0.1 * loudest)
            && env[i..i + 3].iter().copied().fold(0.0, f64::max) > 0.25 * loudest
            && env[i] > 0.06 * loudest
        {
            starts.push(i);
            if starts.len() == 4 {
                break;
            }
        }
    }

    let short = hann_window(512);
    let long = hann_window(2048);
    let secs = HOP as f64 / RATE as f64;
    starts
        .iter()
        .enumerate()
        .map(|(i, &onset)| {
            let stop = starts.get(i + 1).copied().unwrap_or(env.len());
            let pk = (onset..stop)
                .max_by(|&a, &b| env[a].total_cmp(&env[b]))
                .unwrap_or(onset);
            let tail = (pk..stop).rfind(|&j| env[j] > 0.15 * env[pk]).unwrap_or(pk);
            let duration = ((tail - onset + 1) as f64 * secs).max(0.015);
            let attack = ((pk - onset) as f64 * secs).clamp(0.001, 0.4);
            let decay = (duration - attack).max(0.008) * 2.1;
            let early = spectrum(x, onset * HOP + HOP, &short);
            let peak = spectrum(x, pk * HOP + HOP / 2, &long);
            let late_at = (tail - onset) * 2 / 3;
            let late_center = (onset + late_at) * HOP + HOP / 2;
            let late = spectrum(x, late_center, &short);
            let late_bass = spectrum(x, late_center, &long);
            let make = |kind, hz: f64, end: f64| {
                let range = if Kind::is_noise(kind) {
                    recipe::NOISE_FREQ
                } else {
                    recipe::FREQ
                };
                let mut l = Layer::new(kind);
                l.g[F] = recipe::unlog(hz.max(range.0), range.0, range.1);
                l.g[F2] = recipe::unlog(end.max(range.0), range.0, range.1);
                l.g[DUR] = ctx.dur_gene(duration);
                l.g[DEC] = ctx.decay_gene(decay);
                l.g[ATT] = recipe::unlog(attack, recipe::ATTACK.0, recipe::ATTACK.1);
                l.g[OFF] = onset as f64 * secs / (ctx.dur * 0.95);
                l.g[GAIN] = 1.0;
                l
            };
            let mut band = make(Kind::Band("white"), peak.centroid, peak.centroid);
            band.g[P] = 0.22;
            let mut sweep = make(Kind::Sweep("white"), early.centroid, late.centroid);
            sweep.g[P] = 0.28;
            let mut pink = make(
                Kind::Sweep("pink"),
                early.centroid * 0.72,
                late.centroid * 1.6,
            );
            pink.g[P] = 0.57;
            pink.g[ATT] = recipe::unlog(attack * 1.35, recipe::ATTACK.0, recipe::ATTACK.1);
            let mut choices = vec![band, sweep, pink];
            if early.centroid < 440.0 && late_bass.hz < 155.0 && late_bass.concentration > 0.5 {
                let end = late_bass.hz;
                let start = (early.hz * 1.22).max(end * 1.35);
                let mut kick = make(Kind::Kick, end, start);
                kick.g[F2] = recipe::unlog(start / end, 1.0, 12.0);
                kick.g[DEC] = ctx.decay_gene((duration - attack) / 1.6);
                kick.g[P] = 0.44;
                choices.push(kick);
            }
            if peak.hz < 400.0 && peak.centroid > 450.0 && attack < 0.03 {
                let mut snare = make(Kind::Snare, peak.hz * 0.85, peak.hz);
                snare.g[DEC] = ctx.decay_gene((duration - attack) / 1.6);
                snare.g[P] = 0.55;
                choices.push(snare);
            }
            if peak.concentration > 0.08 || early.concentration > 0.12 {
                let mut tone = make(Kind::Sine, peak.hz, peak.hz);
                tone.g[DEC] = ctx.decay_gene(decay * 0.8);
                choices.push(tone);
                choices.push(make(Kind::Saw, peak.hz, peak.hz));
                if early.concentration > 0.12
                    && late.concentration > 0.12
                    && (early.hz / late.hz).ln().abs() > 0.14
                {
                    let slope = (late.hz / early.hz).ln() / (late_at as f64 - 0.5).max(1.0);
                    let start_hz = early.hz * (-slope).exp();
                    let end_hz = start_hz * (slope * duration / secs).clamp(-2.5, 2.5).exp();
                    choices.extend(
                        [Kind::Chirp, Kind::SquareSweep, Kind::SawSweep]
                            .map(|kind| make(kind, start_hz, end_hz)),
                    );
                }
                let mut fm = make(Kind::Fm, peak.hz, peak.hz);
                fm.g[F2] = recipe::unlog(2.0, 0.25, 9.0);
                fm.g[P] = recipe::unlog(0.8, 0.1, 12.0);
                choices.push(fm);
                if let Some(&(_, strength)) = peak.peaks.first() {
                    let mut modes: Vec<_> = peak
                        .peaks
                        .iter()
                        .copied()
                        .filter(|p| p.1 > strength * 0.13)
                        .take(3)
                        .collect();
                    modes.sort_by(|a, b| a.0.total_cmp(&b.0));
                    if let [a, b, c] = modes.as_slice() {
                        let mut bank = make(Kind::Modes, a.0, b.0);
                        bank.g[F2] = recipe::unlog(b.0 / a.0, 1.15, 4.5);
                        bank.g[F3] = recipe::unlog(c.0 / b.0, 1.15, 3.2);
                        bank.g[P] = ((b.1 / a.1 - 0.1) / 0.9).clamp(0.0, 1.0);
                        bank.g[MD] = ((c.1 / a.1 - 0.05) / 0.75).clamp(0.0, 1.0);
                        choices.push(bank);
                    }
                }
            }
            choices
        })
        .collect()
}

struct Stft {
    window: Vec<f64>,
    targets: Vec<Vec<f64>>,
    work: Vec<Complex>,
    floor: f64,
}

impl Stft {
    const HOP: usize = 480;

    fn new(x: &[f32], size: usize) -> Self {
        let mut stft = Self {
            window: hann_window(size),
            targets: Vec::new(),
            work: vec![Complex::default(); size],
            floor: 0.0,
        };
        for center in (0..x.len()).step_by(Self::HOP) {
            stft.transform(x, center);
            stft.targets
                .push(stft.work.iter().map(Complex::mag).collect());
        }
        let peak = stft.targets.iter().flatten().copied().fold(0.0, f64::max);
        stft.floor = (peak * 0.003).max(1e-8);
        stft
    }

    fn transform(&mut self, x: &[f32], center: usize) {
        for (i, (slot, &w)) in self.work.iter_mut().zip(&self.window).enumerate() {
            let sample = (center + i)
                .checked_sub(self.window.len() / 2)
                .and_then(|j| x.get(j))
                .copied()
                .unwrap_or(0.0);
            *slot = Complex::new(f64::from(sample) * w, 0.0);
        }
        fft_in_place(&mut self.work);
    }

    // Two-sided, compressed-magnitude loss. Conjugate the cotangent before
    // the forward FFT to get the real part of the unnormalized inverse.
    fn loss(&mut self, x: &[f32], mut gradient: Option<&mut [f64]>) -> f64 {
        let n = self.window.len();
        let scale = 1.0 / n as f64;
        let mut loss = 0.0;
        for frame in 0..self.targets.len() {
            let center = frame * Self::HOP;
            self.transform(x, center);
            for (v, &t) in self.work.iter_mut().zip(&self.targets[frame]) {
                let mag = (v.re * v.re + v.im * v.im + self.floor * self.floor).sqrt();
                let target = (t * t + self.floor * self.floor).sqrt();
                let delta = mag.sqrt() - target.sqrt();
                loss += 0.5 * delta * delta * scale;
                if gradient.is_some() {
                    let factor = 0.5 * delta / (mag * mag.sqrt()) * scale;
                    *v = Complex::new(v.re * factor, -v.im * factor);
                }
            }
            if let Some(g) = gradient.as_deref_mut() {
                fft_in_place(&mut self.work);
                for (i, (&w, v)) in self.window.iter().zip(&self.work).enumerate() {
                    if let Some(out) = (center + i).checked_sub(n / 2).and_then(|j| g.get_mut(j)) {
                        *out += w * v.re;
                    }
                }
            }
        }
        loss
    }
}

struct Basis {
    layer: Layer,
    samples: Vec<f32>,
    norm: f64,
    initial: f64,
    error: f64,
}

fn dot(x: &[f32], y: &[f32]) -> f64 {
    x.iter()
        .zip(y)
        .map(|(&a, &b)| f64::from(a) * f64::from(b))
        .sum()
}

fn evaluate(stft: &mut [Stft], x: &[f32], mut g: Option<&mut [f64]>) -> f64 {
    stft.iter_mut().map(|s| s.loss(x, g.as_deref_mut())).sum()
}

fn fit(stft: &mut [Stft], bases: &[Basis], ids: &[usize], weights: &mut [f64], direct: bool) {
    let mut first = vec![0.0; ids.len()];
    let mut second = first.clone();
    let mut best = f64::INFINITY;
    let mut best_weights = weights.to_vec();
    let mut x = vec![0.0f32; bases[0].samples.len()];
    let mut grad = vec![0.0; x.len()];
    let gain = |p: f64| if direct { (DB_RANGE * p).exp() } else { p };
    for i in 1..=STEPS + 1 {
        x.fill(0.0);
        for (&id, &p) in ids.iter().zip(weights.iter()) {
            let a = gain(p) as f32;
            for (s, &b) in x.iter_mut().zip(&bases[id].samples) {
                *s += a * b;
            }
        }
        grad.fill(0.0);
        let loss = evaluate(stft, &x, Some(&mut grad));
        if loss < best {
            best = loss;
            best_weights.copy_from_slice(weights);
        }
        if i <= STEPS {
            for (j, (&id, p)) in ids.iter().zip(weights.iter_mut()).enumerate() {
                let g = bases[id]
                    .samples
                    .iter()
                    .zip(&grad)
                    .map(|(&b, &g)| f64::from(b) * g)
                    .sum::<f64>()
                    * if direct { DB_RANGE * gain(*p) } else { 1.0 };
                first[j] = 0.9 * first[j] + 0.1 * g;
                second[j] = 0.999 * second[j] + 0.001 * g * g;
                let update = (first[j] / (1.0 - 0.9f64.powi(i)))
                    / ((second[j] / (1.0 - 0.999f64.powi(i))).sqrt() + 1e-8);
                let rate = if direct { 0.045 } else { 0.09 };
                let (lo, hi) = if direct { (-1.0, 0.0) } else { (0.0, 3.0) };
                *p = (*p - rate * update).clamp(lo, hi);
            }
        }
    }
    for (w, p) in weights.iter_mut().zip(best_weights) {
        *w = gain(p);
    }
}

fn render_layer(ctx: &Ctx, layer: &Layer, len: usize) -> Result<Vec<f32>, String> {
    let mut recipe = Recipe::of(&[]);
    recipe.layers.push(layer.clone());
    let opts = RenderOptions {
        sample_rate_override: Some(RATE),
        ..Default::default()
    };
    let mut samples = render_source(&ctx.emit_unmastered(&recipe), &opts)?.mono_mix();
    samples.resize(len, 0.0);
    Ok(samples)
}

fn refine_decays(
    ctx: &Ctx,
    stft: &mut [Stft],
    bases: &mut [Basis],
    selected: &[(usize, f64)],
) -> Result<(), String> {
    let mut mixed = vec![0.0; bases[0].samples.len()];
    for &(id, gain) in selected {
        for (out, &sample) in mixed.iter_mut().zip(&bases[id].samples) {
            *out += sample * gain as f32;
        }
    }
    let mut gradient = vec![0.0; mixed.len()];
    for &(id, gain) in selected {
        gradient.fill(0.0);
        let loss = evaluate(stft, &mixed, Some(&mut gradient));
        let basis = &mut bases[id];
        let decay = basis.layer.g[DEC];
        let mut trial = basis.layer.clone();
        trial.g[DEC] = (decay - 0.08).max(0.0);
        let low = render_layer(ctx, &trial, mixed.len())?;
        trial.g[DEC] = (decay + 0.08).min(1.0);
        let high = render_layer(ctx, &trial, mixed.len())?;
        // Project the exact waveform cotangent onto the local secant of the
        // production synth. Use the actual rounded DSL render to accept a step.
        let slope = low
            .iter()
            .zip(high)
            .zip(&gradient)
            .map(|((&a, b), &g)| f64::from(b - a) * g)
            .sum::<f64>();
        if slope.abs() < 1e-10 {
            continue;
        }
        trial.g[DEC] = (decay - slope.signum() * 0.065).clamp(0.0, 1.0);
        let scale = gain / basis.norm;
        let rendered = render_layer(ctx, &trial, mixed.len())?;
        let candidate: Vec<_> = mixed
            .iter()
            .zip(&basis.samples)
            .zip(&rendered)
            .map(|((&out, &old), &new)| out - old * gain as f32 + new * scale as f32)
            .collect();
        if evaluate(stft, &candidate, None) < loss {
            mixed = candidate;
            basis.layer = trial;
        }
    }
    Ok(())
}

/// Fit a compact .sona patch to 15 ms–2 s of mono-compatible PCM.
/// Both paths freeze analysis-seeded pitches and filters. Direct mode also refines decay.
pub fn decompile(reference: &AudioBuffer, strategy: Strategy) -> Result<String, String> {
    let duration = reference.len() as f64 / reference.sample_rate as f64;
    if !(0.015..=MAX_SECONDS).contains(&duration)
        || !(8_000..=192_000).contains(&reference.sample_rate)
        || reference.left.len() != reference.right.len()
    {
        return Err("DDSP expects 15 ms–2 s of audio at 8–192 kHz".into());
    }
    let mono = reference.mono_mix();
    if mono.iter().any(|v| !v.is_finite()) {
        return Err("DDSP expects finite samples".into());
    }
    let ratio = reference.sample_rate as f64 / RATE as f64;
    let mut x: Vec<_> = (0..(duration * RATE as f64).round() as usize)
        .map(|i| {
            let at = i as f64 * ratio;
            let a = (at as usize).min(mono.len() - 1);
            let b = (((i + 1) as f64 * ratio) as usize).min(mono.len());
            if b > a + 1 {
                mono[a..b].iter().sum::<f32>() / (b - a) as f32
            } else {
                let mix = at.fract() as f32;
                mono[a] * (1.0 - mix) + mono[(a + 1).min(mono.len() - 1)] * mix
            }
        })
        .collect();
    let energy = dot(&x, &x);
    if !energy.is_finite() || energy / (x.len() as f64) < 1e-12 {
        return Err("DDSP needs an audible mono signal".into());
    }
    let rms = (energy / x.len() as f64).sqrt();
    for s in &mut x {
        *s = (f64::from(*s) / rms) as f32;
    }
    let ctx = Ctx {
        dur: duration,
        lufs: -14.0,
        weight_hz: 180.0,
        bright_hz: 2_500.0,
    };
    let mut stft = [Stft::new(&x, 512), Stft::new(&x, 1024)];
    let mut bases = Vec::new();
    let mut direct_ids = Vec::new();
    let mut group_ends = Vec::new();
    let mut recipe = Recipe::of(&[]);
    for group in candidates(&x, &ctx) {
        let start = bases.len();
        for layer in group {
            let mut samples = render_layer(&ctx, &layer, x.len())?;
            let norm = (dot(&samples, &samples) / samples.len() as f64).sqrt();
            if norm < 1e-8 {
                continue;
            }
            // Initialize using the local target energy across the basis support.
            let local = x
                .iter()
                .zip(&samples)
                .filter(|(_, b)| b.abs() > 0.015)
                .map(|(&s, _)| f64::from(s).powi(2))
                .sum::<f64>();
            let initial = (local / x.len() as f64).sqrt().clamp(0.05, 1.0);
            for b in &mut samples {
                *b = (f64::from(*b) / norm) as f32;
            }
            let scaled: Vec<_> = samples.iter().map(|s| *s * initial as f32).collect();
            let error = evaluate(&mut stft, &scaled, None);
            bases.push(Basis {
                layer,
                samples,
                norm,
                initial,
                error,
            });
        }
        if let Some(id) =
            (start..bases.len()).min_by(|&a, &b| bases[a].error.total_cmp(&bases[b].error))
        {
            direct_ids.push(id);
            group_ends.push(bases.len());
        }
    }
    if bases.is_empty() {
        return Err("DDSP could not seed a layer".into());
    }
    let direct = matches!(strategy, Strategy::Direct);
    let ids: Vec<_> = if direct {
        direct_ids
    } else {
        (0..bases.len()).collect()
    };
    let mut gains: Vec<_> = ids
        .iter()
        .map(|&id| {
            let initial = bases[id].initial;
            if direct {
                initial.ln() / DB_RANGE
            } else {
                initial / 4.0
            }
        })
        .collect();
    fit(&mut stft, &bases, &ids, &mut gains, direct);
    let mut selected: Vec<_> = ids.into_iter().zip(gains).collect();
    selected.sort_by(|a, b| b.1.total_cmp(&a.1));
    if direct {
        refine_decays(&ctx, &mut stft, &mut bases, &selected)?;
    } else {
        let threshold = selected[0].1 * 0.16;
        // Preserve one layer per detected event before spending the remaining
        // slots on secondary layers of the same event.
        let mut required = Vec::new();
        let mut start = 0;
        for end in group_ends {
            if let Some(index) = selected.iter().position(|p| (start..end).contains(&p.0)) {
                required.push(selected.remove(index));
            }
            start = end;
        }
        selected.retain(|p| p.1 >= threshold);
        selected.truncate(4 - required.len());
        selected.extend(required);
        let (ids, mut gains): (Vec<_>, Vec<_>) = selected.into_iter().unzip();
        fit(&mut stft, &bases, &ids, &mut gains, false);
        selected = ids.into_iter().zip(gains).collect();
    }
    selected.sort_by_key(|p| p.0);
    let max_gain = selected
        .iter()
        .map(|&(id, gain)| gain / bases[id].norm)
        .fold(1e-9, f64::max);
    recipe.layers = selected
        .into_iter()
        .map(|(id, gain)| {
            let mut layer = bases[id].layer.clone();
            layer.g[GAIN] = (1.0 + (gain / bases[id].norm / max_gain).max(1e-12).ln() / DB_RANGE)
                .clamp(0.0, 1.0);
            layer
        })
        .collect();
    recipe.fade = true;
    // A noise-only patch uses its filter centers as the pitch-like control.
    Ok(ctx.emit_ddsp(&recipe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stft_adjoint_matches_directional_difference_at_clip_edges() {
        let target: Vec<_> = (0..700).map(|i| (i as f32 * 0.03).sin()).collect();
        let input: Vec<_> = (0..700).map(|i| (i as f32 * 0.07).cos()).collect();
        let dir: Vec<_> = (0..700).map(|i| (i as f32 * 0.09).cos()).collect();
        let mut stft = Stft::new(&target, 512);
        let mut gradient = vec![0.0; input.len()];
        stft.loss(&input, Some(&mut gradient));
        let analytic: f64 = gradient
            .iter()
            .zip(&dir)
            .map(|(&g, &d)| g * f64::from(d))
            .sum();
        let perturbed = |step: f32| -> Vec<_> {
            input
                .iter()
                .zip(&dir)
                .map(|(&x, &d)| x + step * d)
                .collect()
        };
        let eps = 0.001;
        let numeric = (stft.loss(&perturbed(eps), None) - stft.loss(&perturbed(-eps), None))
            / (2.0 * f64::from(eps));
        assert!((analytic - numeric).abs() < 1e-5, "{analytic} vs {numeric}");
    }
}
