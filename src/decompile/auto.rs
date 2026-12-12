//! A bounded hybrid search. The two families share one target and loss, but
//! compete on the actual mastered, re-parsed scripts using the Bark judge.
mod screen;

use super::bank::{Fitted, SHAPES, budget};
use super::recipe::{ATT, ATTACK, Ctx, DEC, DRV, DUR, F, F2, FREQ, GAIN, Kind, Layer, MD, NOISE_FREQ, OFF, P, Recipe, unlog};
use super::score::{Fingerprint, distance};
use crate::analysis::analyze;
use crate::ddsp::{
    bank::Bank,
    fit::{Schedule, refine},
    loss::{SpectralLoss, Weights},
    optim::adam,
    recipe::Twin,
};
use crate::dsl::{RenderOptions, render_source};
use crate::dsp::AudioBuffer;
use screen::Screen;

struct Target {
    mono: Vec<f64>,
    sr: u32,
    ctx: Ctx,
    loss: SpectralLoss,
    print: Fingerprint,
    screen: Screen,
    echo: Option<f64>,
}

struct Candidate {
    code: String,
    audio: AudioBuffer,
    model: String,
    score: f64,
}

type Best = Option<Candidate>;

fn keep(best: &mut Best, candidate: Best) {
    if let Some(c) = candidate {
        if best.as_ref().is_none_or(|b| b.score < c.score) {
            *best = Some(c);
        }
    }
}

impl Target {
    fn judge(&self, model: &str, code: String, audio: AudioBuffer, qa: &crate::analysis::AcousticReport) -> Best {
        if qa.verdict != "pass"
            || qa.clipping_samples != 0
            || qa.events.iter().any(|e| e.kind == "click")
            || audio.left.iter().chain(&audio.right).any(|v| !v.is_finite())
        {
            return None;
        }
        let score = distance(&self.print, &Fingerprint::new(&audio)).score();
        score.is_finite().then(|| Candidate { model: model.into(), code, audio, score })
    }

    /// Evaluate exactly what the user will hear. A failed render or QA check
    /// disqualifies the candidate, never a reason to weaken the judge.
    fn audition(&self, model: &str, code: String) -> Best {
        let mut code = code;
        if !code.contains("param ") {
            code = format!("param shade = 0dB (-9dB..9dB)\n{}", code.replace("|> normalize", "|> eq(high=shade) |> normalize"));
        }
        if self.sr != 44_100 && !code.lines().any(|l| l.starts_with("rate ")) {
            code = format!("rate {}\n{code}", self.sr);
        }
        let opts = RenderOptions { sample_rate_override: Some(self.sr), ..Default::default() };
        let mut best = None;
        for edge in ["fade(in=0.2ms, out=2ms)", "hpf(25Hz) |> fade(in=1ms, out=12ms)"] {
            let mut code = code.replace("|> normalize", &format!("|> {edge} |> normalize"));
            let mut audio = render_source(&code, &opts).ok()?;
            let mut qa = analyze(&audio);
            if qa.hf_diff_max > 0.16 && self.sr >= 32000 {
                code = code.replace("|> fade(in=", "|> lpf(10500Hz) |> fade(in=");
                audio = render_source(&code, &opts).ok()?;
                qa = analyze(&audio);
            }
            if qa.peak_dbfs > -1.3 {
                let clean = code.replace("-14LUFS)", "-14LUFS, ceiling=-1.2dB)");
                if let Ok(uncompressed) = render_source(&clean, &opts) {
                    let qa = analyze(&uncompressed);
                    keep(&mut best, self.judge(model, clean, uncompressed, &qa));
                }
            }
            keep(&mut best, self.judge(model, code, audio, &qa));
            if best.is_some() {
                break;
            }
        }
        best
    }

    fn recipes(&self) -> Vec<Recipe> {
        let s = &self.screen;
        let sr = self.sr as f64;
        let mut recipes = vec![];
        let layer = |kind: Kind, hz: f64, at: f64, decay: f64, level: f64| {
            let mut l = Layer::new(kind);
            let range = if kind.is_noise() { NOISE_FREQ } else { FREQ };
            l.g[F] = unlog(hz, range.0, range.1);
            l.g[DEC] = self.ctx.decay_gene(decay);
            l.g[DUR] = self.ctx.dur_gene(decay * 1.2);
            l.g[ATT] = unlog(0.002, ATTACK.0, ATTACK.1);
            l.g[GAIN] = (1.0 + level.max(1e-5).log10() * 20.0 / 36.0).clamp(0.0, 1.0);
            l.g[OFF] = (at / (0.95 * self.ctx.dur)).clamp(0.0, 1.0);
            l
        };
        let mut strikes = Recipe::of(&[]);
        let bass = s.hits.iter().all(|h| h.hz < 180.0);
        for h in &s.hits {
            let at = h.start as f64 / sr;
            if bass {
                let mut kick = layer(Kind::Kick, h.hz * 0.65, at, h.decay / 4.0, h.level);
                kick.g[F2] = unlog(2.2, 1.0, 12.0);
                kick.g[P] = 0.35;
                kick.filtered = true;
                kick.g[super::recipe::CUT] = unlog(4.0 * h.hz, 150.0, 16000.0);
                strikes.layers.push(kick);
                let mut noise = layer(Kind::Band("pink"), 1600.0, at + 0.012, h.decay * 0.45, 0.5 * h.level);
                noise.g[P] = 0.33;
                strikes.layers.push(noise);
            } else {
                let mut hit = layer(Kind::Modal(h.material), h.hz, at, h.decay, h.level);
                hit.g[P] = 0.75;
                strikes.layers.push(hit);
            }
        }
        if s.gate_ms < self.ctx.dur * 900.0 || s.hits.len() > 1 {
            strikes.reverb = Some([0.3, 0.55, 0.23]);
        }
        if !bass && s.hits.len() > 1 {
            // Mallet width and noise seed interact: try a softer excitation
            // as well. The brightness control moves several modes at once.
            let mut soft = strikes.clone();
            for layer in &mut soft.layers {
                layer.g[P] = 0.55;
                layer.g[GAIN] = 0.9;
            }
            recipes.push(soft);
        }
        recipes.push(strikes);
        if let Some((hz, slope)) = s.sweep {
            let dur = (0.001 * (s.gate_ms + s.release_ms)).min(3.6 / slope.abs());
            let end = hz * (slope * dur).exp();
            let mut chirp = layer(Kind::Chirp, hz, 0.0, dur * 0.85, 1.0);
            chirp.g[F2] = unlog(end, FREQ.0, FREQ.1);
            chirp.g[DUR] = self.ctx.dur_gene(dur);
            let mut sweep = Recipe::of(&[]);
            sweep.layers.push(chirp);
            recipes.push(sweep.clone());
            sweep.layers[0].driven = true;
            sweep.layers[0].g[DRV] = 0.55;
            let mut side = layer(Kind::Fm, (hz * end).sqrt(), 0.0, dur * 0.45, 0.35);
            side.g[MD] = self.ctx.decay_gene(dur * 0.55);
            side.g[P] = 0.78;
            sweep.layers.push(side);
            sweep.delay = Some([unlog(self.echo.unwrap_or(dur * 0.2), 0.012, 0.3), 0.32, 0.25]);
            recipes.push(sweep);
        } else if !bass {
            let mut tones = Recipe::of(&[]);
            for h in &s.hits {
                let mut tone = layer(Kind::Sine, h.hz, h.start as f64 / sr, h.decay, h.level);
                tone.gated = true;
                tone.g[super::recipe::SUS] = 0.08;
                tones.layers.push(tone);
            }
            let first = &s.hits[0];
            if s.noise > 0.2 {
                tones.layers.push(layer(Kind::Band("white"), first.hz * 1.5, 0.0, first.decay, 0.6));
            }
            recipes.push(tones);
        }
        recipes
    }

    fn fit_recipe(&self, recipe: Recipe, steps: usize) -> (Best, usize) {
        let mut best = self.audition("recipe", self.ctx.emit_ddsp(&recipe));
        let twin = Twin { ctx: &self.ctx, sample_rate: self.sr, snap: true };
        let schedule = Schedule { coarse: steps / 4, fine: steps / 2, polish: steps / 4, lr: 0.016 };
        let (mut r, found) = refine(&twin, &self.loss, &recipe, schedule);
        keep(&mut best, self.audition("recipe", self.ctx.emit_ddsp(&r)));
        if !cfg!(target_arch = "wasm32") && self.ctx.dur < 0.8 && r.layers.iter().all(|l| matches!(l.kind, Kind::Modal(_))) {
            // Integer mallet lengths change which excitation samples a mode
            // receives. Search the printed controls locally after descent.
            let opts = RenderOptions { sample_rate_override: Some(self.sr), ..Default::default() };
            let rate = |r: &Recipe| {
                let code = self.ctx.emit_ddsp(r);
                render_source(code.split("|> normalize").next().unwrap(), &opts)
                    .map_or(0.0, |a| distance(&self.print, &Fingerprint::new(&a)).score())
            };
            if rate(&recipe) > rate(&r) {
                r = recipe;
            }
            let mut score = rate(&r);
            for scale in [1.0, 0.4] {
                if let Some(mut verb) = r.reverb {
                    for (j, size) in [0.14, 0.18, 0.09].into_iter().enumerate() {
                        let mut picked = verb[j];
                        let center = picked;
                        for dir in [-1.0, 1.0] {
                            verb[j] = (center + scale * size * dir).clamp(0.0, 1.0);
                            r.reverb = Some(verb);
                            let s = rate(&r);
                            if s > score {
                                picked = verb[j];
                                score = s;
                            }
                        }
                        verb[j] = picked;
                        r.reverb = Some(verb);
                    }
                }
                for i in 0..r.layers.len() {
                    for (slot, step) in [(P, 0.07), (DEC, 0.06), (F, 0.001), (GAIN, 0.07), (OFF, 0.001 / self.ctx.dur)] {
                        let center = r.layers[i].g[slot];
                        let mut picked = center;
                        for dir in [-1.0, 1.0] {
                            r.layers[i].g[slot] = (center + step * scale * dir).clamp(0.0, 1.0);
                            let s = rate(&r);
                            if s > score {
                                picked = r.layers[i].g[slot];
                                score = s;
                            }
                        }
                        r.layers[i].g[slot] = picked;
                    }
                }
            }
            keep(&mut best, self.audition("recipe", self.ctx.emit_ddsp(&r)));
        }
        (best, found.steps)
    }

    fn bank(&self, name: &str) -> (Bank, Vec<f64>) {
        let s = &self.screen;
        let (mut b, mut x) = match name {
            "strikes" | "delayed" => {
                let pad = if name == "delayed" { (self.sr as f64 * 0.0015) as usize } else { 0 };
                let starts: Vec<_> = s.hits.iter().map(|h| h.start + pad).collect();
                Bank::strikes(&self.mono, self.sr, &starts, 32 / starts.len())
            }
            "mallets" => {
                let hits: Vec<_> = s.hits.iter().map(|h| (h.start, h.hz, h.decay, h.level, h.material)).collect();
                Bank::resonances(&self.mono, self.sr, &hits)
            }
            "sweep" | "echo" => {
                let (hz, slope) = s.sweep.unwrap();
                let echo = if name == "echo" { self.echo } else { None };
                Bank::sweep(&self.mono, self.sr, hz, slope, (s.gate_ms + s.release_ms) * 0.001, echo)
            }
            "impact" => {
                let shape = crate::ddsp::bank::Shape { modes: 28, glides: 1, noise_bands: 9, noise_knots: 10, formants: 0 };
                Bank::analyse(&self.mono, self.sr, shape)
            }
            _ => {
                let family = if name == "gated" { "plate" } else { name };
                let shape = SHAPES.iter().find(|(n, _)| family == *n).expect("known bank family").1;
                Bank::analyse(&self.mono, self.sr, shape)
            }
        };
        if matches!(name, "gated" | "sweep" | "echo" | "strikes" | "impact") {
            b.set_gate(&mut x, s.gate_ms * 0.001, s.release_ms * 0.001);
        }
        (b, x)
    }

    fn families(&self) -> Vec<&'static str> {
        let s = &self.screen;
        let mut names = vec![];
        if self.echo.is_some() {
            names.push("echo");
        }
        if s.sweep.is_some() {
            names.push("sweep");
        }
        if s.hits.len() > 1 {
            names.push("strikes");
            if s.hits.iter().any(|h| h.hz >= 180.0) {
                names.push("mallets");
                names.push("delayed");
            }
        }
        if s.harmonicity > 0.6 && s.transient < 0.08 {
            names.push("voice");
        }
        if s.transient > 0.45 || s.noise > 0.8 {
            names.push("texture");
        }
        names.extend(["plate", "gated"]);
        if s.hits.len() == 1 && s.sweep.is_none() {
            names.push("impact");
        }
        if !names.contains(&"texture") {
            names.push("texture");
        }
        names.push("foley");
        names
    }

    fn fit_banks(&self, effort: f64) -> (Best, usize) {
        let mut names = self.families();
        let (screen, finish) = if cfg!(target_arch = "wasm32") {
            names.truncate(1);
            (5, 14)
        } else {
            if self.mono.len() > 160_000 {
                names.truncate(2);
            }
            budget(effort)
        };
        let mut first = parallel(names, |name| {
            let (b, x) = self.bank(name);
            let found = b.fit(&x, &self.loss, screen);
            let heard = self.audition(name, b.emit(&found.x, self.ctx.lufs));
            (name, b, found, heard)
        });
        let mut steps = first.iter().map(|p| p.2.steps).sum::<usize>();
        let score = |b: &Best| b.as_ref().map_or(0.0, |c| c.score);
        first.sort_by(|a, b| score(&b.3).total_cmp(&score(&a.3)));
        first.truncate(if self.screen.hits.len() > 1 && self.ctx.dur < 0.8 { 4 } else { 2 });
        let mut best = None;
        for (candidate, used) in parallel(first, |(name, b, f, mut heard)| {
            let found = b.fit(&f.x, &self.loss, finish);
            keep(&mut heard, self.audition(name, b.emit(&found.x, self.ctx.lufs)));
            let mut used = found.steps;
            if !cfg!(target_arch = "wasm32") {
                // A small, pure judge descent after the blended loss. Keep
                // every earlier finalist: optimizer loss is only a proxy.
                let polished = adam(
                    |x| b.value_and_grad(x, &self.loss, &Weights::judge()),
                    &found.x,
                    &b.scales(),
                    (f64::NEG_INFINITY, f64::INFINITY),
                    0.022,
                    finish / 3,
                );
                keep(&mut heard, self.audition(name, b.emit(&polished.x, self.ctx.lufs)));
                used += polished.steps;
            }
            (heard, used)
        }) {
            steps += used;
            keep(&mut best, candidate);
        }
        (best, steps)
    }
}

// Keep reductions ordered (including ties), independent of thread scheduling.
fn parallel<T: Send, U: Send>(jobs: Vec<T>, run: impl Fn(T) -> U + Sync) -> Vec<U> {
    #[cfg(target_arch = "wasm32")]
    return jobs.into_iter().map(run).collect();
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::scope(|scope| {
        let workers: Vec<_> = jobs.into_iter().map(|job| scope.spawn(|| run(job))).collect();
        workers.into_iter().map(|w| w.join().expect("auto fit")).collect()
    })
}

pub fn decompile(reference: &AudioBuffer, effort: f64) -> Result<Fitted, String> {
    let sr = reference.sample_rate;
    if !(8000..=192000).contains(&sr)
        || reference.left.len() != reference.right.len()
        || reference.left.iter().chain(&reference.right).any(|s| !s.is_finite())
    {
        return Err("auto expects finite, equal-length channels at 8–192 kHz".into());
    }
    let (reference, _) = super::prepare(reference.clone(), 2.5)?;
    let print = Fingerprint::new(&reference);
    let mut mono: Vec<_> = reference.mono_mix().into_iter().map(f64::from).collect();
    if mono.iter().all(|v| v.abs() < 1e-7) {
        return Err("auto needs an audible mono signal".into());
    }
    mono.resize(mono.len().max(sr as usize / 20), 0.0);
    let ctx = Ctx {
        dur: mono.len() as f64 / sr as f64,
        lufs: -14.0,
        weight_hz: (2f64.powf(print.centroid_oct() as f64) * 0.7).clamp(90.0, 1500.0),
        bright_hz: (2f64.powf(print.centroid_oct() as f64) * 1.3).clamp(800.0, 6500.0),
    };
    let screen = screen::measure(&mono, sr as f64);
    let echo = screen.sweep.and_then(|_| screen::echo(&mono, sr as f64));
    let loss = SpectralLoss::new(&mono, sr);
    let target = Target { mono, sr, ctx, loss, print, screen, echo };
    let mut recipes = target.recipes();
    let depth = if cfg!(target_arch = "wasm32") {
        recipes = vec![recipes.pop().unwrap()];
        4
    } else {
        28 + (200.0 * effort.clamp(0.01, 1.0)) as usize
    };
    let mut jobs = vec![None];
    jobs.extend(recipes.into_iter().map(Some));
    let mut best = None;
    let mut steps = 0;
    for (candidate, used) in parallel(jobs, |job| match job {
        Some(recipe) => target.fit_recipe(recipe, depth),
        None => target.fit_banks(effort),
    }) {
        steps += used;
        keep(&mut best, candidate);
    }
    // The gradient graph is mono. Estimate the radiated width once, then
    // audition the stereo version; some thin strikes sound better centered.
    if let Some(c) = &best {
        if c.code.contains("spread=0)") {
            let (side, total) = reference.left.iter().zip(&reference.right).fold((0.0, 0.0), |(s, t), (&l, &r)| {
                (s + f64::from(l - r).powi(2), t + 2.0 * (f64::from(l).powi(2) + f64::from(r).powi(2)))
            });
            let spread = (2.0 * (side / total.max(1e-12)).sqrt()).min(0.8);
            if spread > 0.005 {
                let code = c.code.replace("spread=0)", &format!("spread={spread:.3})"));
                if let Ok(audio) = render_source(&code, &RenderOptions::default()) {
                    let qa = analyze(&audio);
                    let stereo = target.judge(&c.model, code, audio, &qa);
                    keep(&mut best, stereo);
                }
            }
        }
    }
    let Candidate { audio, code, model, .. } = best.ok_or("auto: no fitted script passed audio QA")?;
    Ok(Fitted { reference, audio, code, model, steps })
}
