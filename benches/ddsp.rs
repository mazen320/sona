//! Measurements behind `RESEARCH_DDSP.md`.
//!
//! `cargo bench --bench ddsp -- <sections> [options] [files.wav]`
//!
//! * `basin`: pitch convergence against starting error, per loss
//! * `refine`: same recipe, same start: CMA-ES against gradients
//! * `bank`: 85-128 parameter models (`only=name`, `wav=dir` saves audio)
//! * `decompile`: end-to-end search (`pick=0,1,3` engine columns, `only=name`)
//! * `cost`, `kinds`, `scaling`: where the time goes

use sona::ddsp::bank::{Bank, Shape};
use sona::ddsp::fit::{Schedule, refine};
use sona::ddsp::loss::{SpectralLoss, Weights};
use sona::ddsp::recipe::Twin;
use sona::decompile::recipe::*;
use sona::decompile::search::{Engine, Target, cma, decompile_with, render};
use sona::dsp::{AudioBuffer, Rng};
use std::time::Instant;

const SR: u32 = 44_100;

fn mono(b: &AudioBuffer) -> Vec<f64> {
    b.mono_mix().iter().map(|v| *v as f64).collect()
}

fn random_recipe(kinds: &[Kind], rng: &mut Rng) -> Recipe {
    let mut r = Recipe::of(kinds);
    for (i, l) in r.layers.iter_mut().enumerate() {
        for g in &mut l.g {
            *g = 0.25 + 0.5 * unit(rng);
        }
        l.g[GAIN] = 0.75 + 0.25 * unit(rng);
        l.g[OFF] = if i == 0 { 0.0 } else { 0.5 * unit(rng) };
        l.g[ATT] = 0.3 * unit(rng);
    }
    r
}

fn refine_bench() {
    use Kind::*;
    let shapes: &[&[Kind]] = &[
        &[Chirp],
        &[Modes],
        &[SquareSweep, Band("white")],
        &[Band("white"), Sine, Sine],
        &[Kick, Modal("metal"), Band("pink")],
        &[Chirp, Fm, Band("pink")],
        &[SawSweep, Modes, Arc("pink")],
        &[Sine, Sine, Modes, Band("white")],
    ];
    println!("shape | genes | start | method: ms / evals / distance");
    let mut sums = [(0.0, 0.0); 8];
    for (i, kinds) in shapes.iter().enumerate() {
        let mut rng = Rng::new(500 + i as u64);
        let truth = random_recipe(kinds, &mut rng);
        let ctx = Ctx { dur: 0.3, lufs: -14.0, weight_hz: 200.0, bright_hz: 3000.0 };
        let audio = render(&ctx.emit_unmastered(&truth), SR, &[]).unwrap();
        let mut t = Target::new(audio).unwrap();
        t.ctx.dur = ctx.dur;
        let loss = SpectralLoss::new(&mono(&t.audio), SR);
        let twin = Twin { ctx: &t.ctx, sample_rate: SR, snap: true };
        let mut start = truth.clone();
        let scales = truth.gene_scales();
        let x: Vec<f64> = truth
            .genes()
            .iter()
            .zip(&scales)
            .map(|(g, s)| (g + 0.3 * s * rng.next_bipolar()).clamp(0.0, 1.0))
            .collect();
        start.set_genes(&x);
        print!("{kinds:?} | {} | {:.3} |", x.len(), t.eval(&start));
        let mut m = 0;
        let mut show = |name: &str, ms: f64, n: usize, d: f64| {
            print!(" {name} {ms:.0}ms/{n}/{d:.3}");
            sums[m].0 += ms;
            sums[m].1 += d;
            m += 1;
        };
        for budget in [260, 1000, 4000] {
            let clock = Instant::now();
            let f = |v: &[f64]| {
                let mut c = start.clone();
                c.set_genes(v);
                t.eval(&c)
            };
            let (_, d, n) = cma(f, &start.genes(), &scales, 0.1, budget, &mut Rng::new(7));
            show("cma", clock.elapsed().as_secs_f64() * 1e3, n, d);
        }
        print!(" ||");
        for s in [
            Schedule { coarse: 0, fine: 40, polish: 0, lr: 0.04 },
            Schedule { coarse: 20, fine: 20, polish: 0, lr: 0.04 },
            Schedule { coarse: 40, fine: 40, polish: 30, lr: 0.04 },
            Schedule { coarse: 100, fine: 100, polish: 50, lr: 0.04 },
            Schedule { coarse: 0, fine: 200, polish: 50, lr: 0.04 },
        ] {
            let clock = Instant::now();
            let (r, f) = refine(&twin, &loss, &start, s);
            show("grad", clock.elapsed().as_secs_f64() * 1e3, f.steps, t.eval(&r));
        }
        println!();
    }
    for (ms, d) in sums {
        println!("mean {:.0} ms  distance {:.3}", ms / shapes.len() as f64, d / shapes.len() as f64);
    }
}


fn sounds() -> Vec<(String, AudioBuffer)> {
    let names = [
        "ui-click", "ui-notification", "ui-wood-tap", "game-laser", "game-coin", "game-footstep", "game-sword",
        "sfx-kill-confirm",
    ];
    let mut out: Vec<(String, AudioBuffer)> = names
        .iter()
        .map(|n| {
            let p = sona::presets::PRESETS.iter().find(|p| p.name == *n).unwrap();
            (n.to_string(), render(p.code, SR, &[]).unwrap())
        })
        .collect();
    for path in std::env::args().skip(1).filter(|a| a.ends_with(".wav")) {
        let wav = sona::wav::decode_wav(&std::fs::read(&path).unwrap()).unwrap();
        out.push((path.rsplit('/').next().unwrap().to_string(), wav));
    }
    out
}

fn decompile_bench() {
    let all_runs = [(Engine::CmaEs, 0.1), (Engine::CmaEs, 0.25), (Engine::CmaEs, 1.0), (Engine::Gradient, 0.05), (Engine::Gradient, 0.1), (Engine::Gradient, 0.25), (Engine::Gradient, 1.0)];
    // `pick=0,1,5` selects columns; default is every quick one.
    let pick = std::env::args().find_map(|a| a.strip_prefix("pick=").map(str::to_string)).unwrap_or("0,1,3,4,5".into());
    let runs: Vec<_> = pick.split(',').map(|i| all_runs[i.parse::<usize>().unwrap()]).collect();
    let mut sums = vec![(0.0, 0.0, 0.0); runs.len()];
    let only = std::env::args().find_map(|a| a.strip_prefix("only=").map(str::to_string));
    let all: Vec<_> = sounds().into_iter().filter(|s| only.as_ref().is_none_or(|o| s.0.contains(o.as_str()))).collect();
    for (name, audio) in &all {
        let t = Target::new(audio.clone()).unwrap();
        print!("{name:18} {:.2}s", t.audio.duration_sec());
        for ((engine, effort), sum) in runs.iter().zip(&mut sums) {
            let d = decompile_with(&t, *engine, *effort, std::env::var("SONA_VERBOSE").is_ok()).unwrap();
            let c = sona::analysis::compare(&t.audio, &d.audio);
            print!(" | {:5.1}s p{:4.1} o{:4.1}", d.seconds, c.perceptual_match_pct, c.overall_match_pct);
            sum.0 += d.seconds;
            sum.1 += c.perceptual_match_pct;
            sum.2 += c.overall_match_pct;
        }
        println!();
    }
    let n = all.len() as f64;
    for (r, s) in runs.iter().zip(sums) {
        println!("{r:?}: {:.1}s perceptual {:.1} overall {:.1}", s.0 / n, s.1 / n, s.2 / n);
    }
}

/// Gradient cost of each generator and bus effect, 0.8 s, one thread.
fn kinds_bench() {
    let ctx = Ctx { dur: 0.8, lufs: -14.0, weight_hz: 200.0, bright_hz: 3000.0 };
    let t = Target::new(render("duration 800ms
saw(220Hz) |> env(1ms, 700ms)", SR, &[]).unwrap()).unwrap();
    let twin = Twin { ctx: &ctx, sample_rate: SR, snap: true };
    let time = |name: &str, r: &Recipe| {
        let clock = Instant::now();
        (0..10).for_each(|_| drop(twin.value_and_grad(r, &t.loss, &Weights::judge())));
        println!("{name:20} {:.2} ms", clock.elapsed().as_secs_f64() * 100.0);
    };
    for k in KINDS {
        time(&format!("{k:?}"), &Recipe::of(&[*k]));
    }
    let base = Recipe::of(&[Kind::Saw]);
    time("+ reverb", &Recipe { reverb: Some([0.5; 3]), ..base.clone() });
    time("+ delay", &Recipe { delay: Some([0.5; 3]), ..base.clone() });
    time("+ drive", &Recipe { drive: Some([0.5]), ..base });
}

/// Gradient throughput against thread count.
fn scaling_bench() {
    use Kind::*;
    let ctx = Ctx { dur: 0.8, lufs: -14.0, weight_hz: 200.0, bright_hz: 3000.0 };
    let r = random_recipe(&[Chirp, Modal("metal"), Band("pink"), Sine], &mut Rng::new(1));
    let t = Target::new(render(&ctx.emit_unmastered(&r), SR, &[]).unwrap()).unwrap();
    let twin = Twin { ctx: &ctx, sample_rate: SR, snap: true };
    for n in [1, 4, 8, 16, 32] {
        let run = |f: &(dyn Fn() + Sync)| {
            let clock = Instant::now();
            std::thread::scope(|s| {
                for _ in 0..n {
                    s.spawn(|| (0..50).for_each(|_| f()));
                }
            });
            clock.elapsed().as_secs_f64() * 1e3 / 50.0
        };
        let grad = run(&|| drop(twin.value_and_grad(&r, &t.loss, &Weights::judge())));
        let dsl = run(&|| {
            std::hint::black_box(t.eval(&r));
        });
        println!("{n:2} threads: {grad:.2} ms per gradient, {dsl:.2} ms per DSL eval (each thread)");
    }
}

/// Cost of one step, split into its parts.
fn cost_bench() {
    use Kind::*;
    let time = |f: &mut dyn FnMut()| {
        let clock = Instant::now();
        (0..10).for_each(|_| f());
        clock.elapsed().as_secs_f64() * 100.0
    };
    for dur in [0.1, 0.5, 1.5] {
        let ctx = Ctx { dur, lufs: -14.0, weight_hz: 200.0, bright_hz: 3000.0 };
        let r = random_recipe(&[Chirp, Modal("metal"), Band("pink")], &mut Rng::new(1));
        let t = Target::new(render(&ctx.emit_unmastered(&r), SR, &[]).unwrap()).unwrap();
        let twin = Twin { ctx: &ctx, sample_rate: SR, snap: true };
        let x = twin.render(&r);
        let w = Weights::judge();
        println!(
            "{dur}s: dsl eval {:.2} ms | twin render {:.2} | loss {:.2} | loss+grad {:.2} | full gradient {:.2}",
            time(&mut || { std::hint::black_box(t.eval(&r)); }),
            time(&mut || drop(twin.render(&r))),
            time(&mut || { std::hint::black_box(t.loss.value(&x, &w)); }),
            time(&mut || drop(t.loss.value_and_grad(&x, &w))),
            time(&mut || drop(twin.value_and_grad(&r, &t.loss, &w))),
        );
    }
}

/// How far off may the starting pitch be? Only the pitch gene is free. Success
/// is landing within 5 cents.
fn basin_bench() {
    let ctx = Ctx { dur: 0.3, lufs: -14.0, weight_hz: 200.0, bright_hz: 3000.0 };
    let twin = Twin { ctx: &ctx, sample_rate: SR, snap: true };
    let octave = std::f64::consts::LN_2 / (FREQ.1 / FREQ.0).ln();
    let long = Weights { res: [0.0, 0.0, 1.0], ..Weights::mss() };
    let judge = Weights { smooth: 0.1, ..Weights::judge() };
    let transport = Weights { transport_freq: 1.0, ..Weights::NONE };
    let plans: [(&str, Vec<Weights>); 5] = [
        ("4096-pt STFT only", vec![long]),
        ("multi-resolution STFT", vec![Weights::mss()]),
        ("masked log-bands", vec![judge]),
        ("transport only", vec![transport]),
        ("coarse (+transport) -> judge", vec![Weights::coarse(), judge]),
    ];
    let offsets = [50.0, 100.0, 200.0, 400.0, 700.0, 1200.0, 2400.0];
    for kind in [Kind::Sine, Kind::Saw] {
        println!("{kind:?}: share of 16 starts that reach the pitch, by initial error in cents {offsets:?}");
        for (name, stages) in &plans {
            let rates: Vec<String> = offsets
                .iter()
                .map(|cents| {
                    let wins = (0..16)
                        .filter(|i| {
                            let mut rng = Rng::new(900 + i);
                            let mut r = Recipe::of(&[kind]);
                            let l = &mut r.layers[0];
                            l.g[F] = unlog(200.0 * 8f64.powf(unit(&mut rng)), FREQ.0, FREQ.1);
                            l.g[ATT] = 0.2;
                            l.g[DEC] = 0.9;
                            let truth = l.g[F];
                            let loss = SpectralLoss::new(&twin.render(&r), SR);
                            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                            let mut x = truth + sign * cents / 1200.0 * octave;
                            for w in stages {
                                let f = |v: &[f64]| {
                                    let mut q = r.clone();
                                    q.layers[0].g[F] = v[0];
                                    let (v, g) = twin.value_and_grad(&q, &loss, w);
                                    (v, vec![g[q.layers[0].slots().iter().position(|s| *s == F).unwrap()]])
                                };
                                x = sona::ddsp::optim::adam(f, &[x], &[1.0], (0.0, 1.0), 0.01, 160 / stages.len()).x[0];
                            }
                            (x - truth).abs() / octave * 1200.0 < 5.0
                        })
                        .count();
                    format!("{:4.0}%", wins as f64 / 16.0 * 100.0)
                })
                .collect();
            println!("  {name:30} {}", rates.join(" "));
        }
    }
}

/// Sung "ah-ee" from a different synthesiser than the model: a PolyBLEP saw with
/// vibrato through gliding state-variable formants, plus breath.
fn sung() -> AudioBuffer {
    let code = r#"
duration 700ms
seed 9
let src = saw(arc(150Hz, 235Hz, 170Hz, pos=0.4))
let breath = noise(white) |> bpf(5200Hz, q=0.8) |> env(30ms, 640ms, 0.3, 80ms) |> gain(-30dB)
let f1 = src |> bpf(ramp(760Hz, 300Hz), q=7)
let f2 = src |> bpf(ramp(1180Hz, 2250Hz), q=11) |> gain(-4dB)
let f3 = src |> bpf(ramp(2650Hz, 3000Hz), q=14) |> gain(-9dB)
let f4 = src |> bpf(3700Hz, q=14) |> gain(-14dB)
mix(mix(f1, f2, f3, f4) |> env(40ms, 600ms, 0.45, 90ms), breath) |> normalize(-16LUFS) |> limit(-1.2dB)
"#;
    render(code, SR, &[]).unwrap()
}

/// 32 inharmonic partials from the engine's own stereo resonator bank.
fn plate() -> AudioBuffer {
    let mut rng = Rng::new(77);
    let specs: Vec<(f64, f64, f64)> = (0..32)
        .map(|i| {
            let r = (1.0 + 0.55 * i as f64) * (1.0 + 0.06 * rng.next_bipolar());
            (r, 1.3 / (1.0 + 0.08 * i as f64) * (0.6 + 0.4 * unit(&mut rng)), (0.25 + 0.75 * unit(&mut rng)) / (1.0 + 0.04 * i as f64))
        })
        .collect();
    sona::dsp::generators::modes_bank(SR, (0.8 * SR as f64) as usize, 290.0, &specs, 0.001, 1.0, 0.15)
}

fn match_level(x: &[f64], like: &AudioBuffer) -> AudioBuffer {
    let mut b = AudioBuffer::from_mono(SR, x.iter().map(|v| *v as f32).collect());
    sona::dsp::effects::normalize_lufs(&mut b, sona::dsp::effects::measure_lufs(like));
    sona::dsp::effects::limit(&mut b, -1.2);
    b
}

fn bank_bench() {
    let preset = |n: &str| render(sona::presets::PRESETS.iter().find(|p| p.name == n).unwrap().code, SR, &[]).unwrap();
    let mut cases = vec![
        ("plate (32 modes)".to_string(), plate(), Shape { modes: 32, ..Shape::default() }),
        ("sung vowel glide".to_string(), sung(), Shape { formants: 5, noise_bands: 5, noise_knots: 6, ..Shape::default() }),
        ("kill-confirm foley".to_string(), preset("sfx-kill-confirm"), Shape { modes: 20, noise_bands: 8, noise_knots: 8, ..Shape::default() }),
        ("sword-clash foley".to_string(), preset("sfx-sword-clash"), Shape { modes: 24, noise_bands: 7, noise_knots: 8, ..Shape::default() }),
    ];
    for (name, audio) in sounds().into_iter().filter(|s| s.0.ends_with(".wav")) {
        cases.push((name, audio, Shape { modes: 24, noise_bands: 7, noise_knots: 8, ..Shape::default() }));
    }
    // How much a different noise seed alone costs: the ceiling for any model
    // that does not copy the target's exact noise.
    for n in ["sfx-kill-confirm", "sfx-sword-clash"] {
        let code = sona::presets::PRESETS.iter().find(|p| p.name == n).unwrap().code;
        let opts = sona::dsl::RenderOptions { sample_rate_override: Some(SR), seed_override: Some(4242), vars: vec![] };
        let t = Target::new(preset(n)).unwrap();
        let other = Target::new(sona::dsl::render_source(code, &opts).unwrap()).unwrap();
        let c = sona::analysis::compare(&t.audio, &other.audio);
        println!("{n} with another seed: perceptual {:.1} overall {:.1}", c.perceptual_match_pct, c.overall_match_pct);
    }
    let path = std::env::args().find_map(|a| a.strip_prefix("wav=").map(str::to_string));
    let only = std::env::args().find_map(|a| a.strip_prefix("only=").map(str::to_string));
    for (name, audio, shape) in cases.into_iter().filter(|c| only.as_ref().is_none_or(|o| c.0.contains(o.as_str()))) {
        let t = Target::new(audio).unwrap();
        let target = mono(&t.audio);
        let clock = Instant::now();
        let loss = SpectralLoss::new(&target, SR);
        let (bank, x0) = Bank::analyse(&target, SR, shape);
        println!("
{name}: {:.2}s, {} params, analysis {:.0} ms", t.audio.duration_sec(), x0.len(), clock.elapsed().as_secs_f64() * 1e3);
        let judge = |x: &[f64]| {
            let b = match_level(&bank.render(x), &t.audio);
            let c = sona::analysis::compare(&t.audio, &b);
            format!("perceptual {:5.1}  overall {:5.1}", c.perceptual_match_pct, c.overall_match_pct)
        };
        println!("  start                                   {}", judge(&x0));
        let mut wall = 0.0;
        for steps in [60, 200, 500] {
            let clock = Instant::now();
            let f = bank.fit(&x0, &loss, steps);
            let ms = clock.elapsed().as_secs_f64() * 1e3;
            if steps == 200 {
                wall = ms;
            }
            println!("  ddsp    {ms:8.0} ms {:6} gradients    {}", f.steps, judge(&f.x));
            if let (Some(p), 500) = (&path, steps) {
                let file = format!("{p}/{}", name.split(' ').next().unwrap().replace(".wav", ""));
                let save = |tag: &str, b: &AudioBuffer| {
                    let bytes = sona::wav::encode_wav(b, sona::wav::WavFormat::Pcm16);
                    std::fs::write(format!("{file}_{tag}.wav"), bytes).unwrap();
                };
                save("target", &t.audio);
                save("ddsp", &match_level(&bank.render(&f.x), &t.audio));
            }
        }
        // CMA-ES on the same model, start, objective and reachable box.
        let scale = bank.scales();
        let place = |u: &[f64]| -> Vec<f64> { (0..u.len()).map(|i| x0[i] + 6.0 * scale[i] * (u[i] - 0.5)).collect() };
        let cost = |u: &[f64]| loss.value(&bank.render(&place(u)), &Weights::judge());
        let clock = Instant::now();
        cost(&vec![0.5; x0.len()]);
        let each = clock.elapsed().as_secs_f64() * 1e3;
        let same = (wall / each) as usize;
        for (budget, sigma) in [(same, 0.06), (same, 0.01), (10 * same, 0.06), (10 * same, 0.01)] {
            let clock = Instant::now();
            let (u, _, n) = cma(cost, &vec![0.5; x0.len()], &vec![1.0; x0.len()], sigma, budget, &mut Rng::new(3));
            let ms = clock.elapsed().as_secs_f64() * 1e3;
            println!("  cma-es  {ms:8.0} ms {n:6} renders s={sigma}   {}", judge(&place(&u)));
        }
    }
}

/// `--mode bank` (printed `modes()` / `voice()` / `texture()`) against the
/// gradient decompiler, on the decompile set plus a sung vowel and a plate.
/// Both scores are of the rendered `.sona` script.
fn bankmode_bench() {
    let effort = std::env::args().find_map(|a| a.strip_prefix("effort=").and_then(|v| v.parse().ok())).unwrap_or(0.1);
    let only = std::env::args().find_map(|a| a.strip_prefix("only=").map(str::to_string));
    let mut all = sounds();
    all.push(("sfx-sword-clash".into(), render(sona::presets::PRESETS.iter().find(|p| p.name == "sfx-sword-clash").unwrap().code, SR, &[]).unwrap()));
    all.push(("sung vowel".into(), sung()));
    all.push(("plate".into(), plate()));
    let auto_only = std::env::args().any(|s| s == "auto-only");
    let proofs = std::env::args().any(|s| s == "proofs");
    let mut report = String::from("sound,ddsp,bank,auto,ddsp_s,bank_s,auto_s,model,hf_diff_max\n");
    let (mut a, mut b, mut c, mut n) = ([0.0; 3], [0.0; 3], [0.0; 3], 0.0);
    for (name, audio) in all.iter().filter(|s| only.as_ref().is_none_or(|o| s.0.contains(o.as_str()))) {
        let clock = Instant::now();
        let auto = sona::decompile::auto::decompile(audio, effort).unwrap();
        let elapsed = clock.elapsed().as_secs_f64();
        let cmp = sona::analysis::compare(&auto.reference, &auto.audio);
        let qa = sona::analysis::analyze(&auto.audio);
        assert_eq!((qa.verdict.as_str(), qa.clipping_samples), ("pass", 0));
        if proofs {
            let stem: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let base = format!("target/auto-{stem}");
            let wav = sona::wav::encode_wav(&auto.audio, sona::wav::WavFormat::Pcm16);
            std::fs::write(format!("{base}.wav"), wav).unwrap();
            std::fs::write(format!("{base}.sona"), &auto.code).unwrap();
            std::fs::write(format!("{base}.png"), sona::png::render_proof_png(&auto.audio, &qa, name)).unwrap();
        }
        print!("{name:18} auto {elapsed:5.2}s p{:5.1} o{:5.1} hf {:.3} [{}]", cmp.perceptual_match_pct, cmp.overall_match_pct, qa.hf_diff_max, auto.model);
        for (s, v) in c.iter_mut().zip([elapsed, cmp.perceptual_match_pct, cmp.overall_match_pct]) {
            *s += v;
        }
        n += 1.0;
        if auto_only {
            println!();
            continue;
        }
        let t = Target::new(audio.clone()).unwrap();
        let clock = Instant::now();
        let d = decompile_with(&t, Engine::Gradient, effort, false).unwrap();
        let ds = clock.elapsed().as_secs_f64();
        let dc = sona::analysis::compare(&t.audio, &d.audio);
        let clock = Instant::now();
        let f = sona::decompile::bank::decompile(audio, effort).unwrap();
        let fs = clock.elapsed().as_secs_f64();
        let fc = sona::analysis::compare(&f.reference, &f.audio);
        if proofs {
            report.push_str(&format!(
                "{name},{:.6},{:.6},{:.6},{ds:.4},{fs:.4},{elapsed:.4},{},{:.5}\n",
                dc.perceptual_match_pct, fc.perceptual_match_pct, cmp.perceptual_match_pct, auto.model, qa.hf_diff_max
            ));
            std::fs::write("target/ddsp-benchmark.csv", &report).unwrap();
        }
        let qa = sona::analysis::analyze(&f.audio);
        println!(
            " | ddsp {ds:5.1}s p{:5.1} o{:5.1} | bank {fs:5.1}s p{:5.1} o{:5.1} clip {} hf {:.3} [{}]",
            dc.perceptual_match_pct, dc.overall_match_pct, fc.perceptual_match_pct, fc.overall_match_pct, qa.clipping_samples, qa.hf_diff_max, f.model
        );
        for (s, v) in a.iter_mut().zip([ds, dc.perceptual_match_pct, dc.overall_match_pct]) {
            *s += v;
        }
        for (s, v) in b.iter_mut().zip([fs, fc.perceptual_match_pct, fc.overall_match_pct]) {
            *s += v;
        }
    }
    println!("mean auto {:.2}s p{:.1} o{:.1}", c[0] / n, c[1] / n, c[2] / n);
    if !auto_only {
        println!("mean ddsp {:.1}s p{:.1} o{:.1} | bank {:.1}s p{:.1} o{:.1}", a[0] / n, a[1] / n, a[2] / n, b[0] / n, b[1] / n, b[2] / n);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let want = |s: &str| args.iter().any(|a| a == s);
    if want("cost") {
        cost_bench();
    }
    if want("basin") {
        basin_bench();
    }
    if want("bank") {
        bank_bench();
    }
    if want("kinds") {
        kinds_bench();
    }
    if want("scaling") {
        scaling_bench();
    }
    if want("refine") {
        refine_bench();
    }
    if want("bankmode") {
        bankmode_bench();
    }
    if want("decompile") {
        decompile_bench();
    }
}
