# Differentiable DSP for sona: research notes (v0.8.0 R&D)

**Verdict: gradients work, and belong in v0.8.0 as the tuning engine.** They do not replace structure search.

| Question | Answer |
|---|---|
| Same recipe, same start, 7-25 genes | **19x less time** than CMA-ES, lower mean distance (0.068 in 146 ms vs 0.106 in 2.8 s) |
| 85-128 parameters | 0.4-1.2 s of gradients roughly matches or beats **~10x more** CMA-ES time |
| Full decompile, 12 sounds | **+3.4 points** at about the same time; the structure search is now the bottleneck |
| Pitch local minimum | Solved for tones (100% from 2 octaves off); improved, not solved, for saws beyond an octave |

Zero crates, safe Rust, `std` only. The maths also compiles to WASM.

Try it: `sona reverse in.wav --mode ddsp --effort 0.05 -o out.sona` (`smart` is unchanged).

## The maths

**1. Loss to samples (reverse mode, `src/ddsp/loss.rs`).** For a windowed frame with spectrum `A[k]`, `P = |A|^2`:

```text
dL/da[n] = w[n] * Re sum_k 2 (dL/dP[k]) A[k] e^{+2 pi i k n / N}
```

Scale each bin, one inverse FFT, window, overlap-add. Two real frames share each complex FFT in both directions. Loss plus gradient costs about 2.4x the loss alone.

`L` can be any function of `P`, so besides spectral convergence and log magnitude, **the decompiler's own judge (`score.rs`) is differentiated**, including its masking model. Two simplifications: no stereo-width term, and centroid/tonality cells are weighted by the target alone (within 10% of the real judge in tests).

**2. Samples to parameters.**

| Block | Method |
|---|---|
| Damped mode, `y = A Im z^i` | Two complex sums give all slopes: the Laplace transform of `dL/dx` at the mode's pole `z` |
| Pitch to phase (`bank.rs` voice) | Phase is a running sum of frequency, so its adjoint is a running sum **backwards** |
| Moving formants, band-noise EQ, envelopes | Closed-form chain rule at control rate |
| `Recipe` layers (PolyBLEP, SVF, FM, kick, ...) | Forward-mode `Dual<K>` inside each layer, dotted with `dL/dx` |
| Reverb, ping-pong delay | Signal graph run backwards in time: O(N), nothing stored |

Mixed mode is the key trick for recipes: a gene only touches its own layer, so nothing needs a tape.

`ddsp::recipe::Twin` renders what the emitted `.sona` renders, for all 28 generators.

**3. Pitch local minimum.** Spectrogram losses go flat once partials stop overlapping. Adding a **Wasserstein-1 distance along log-frequency** (a running sum, so O(bands)) keeps a slope at any distance. Share of 16 starts landing within 5 cents:

| Initial error (cents) | 100 | 400 | 700 | 1200 | 2400 |
|---|---|---|---|---|---|
| Sine, multi-resolution STFT | 100% | 100% | 100% | 88% | 44% |
| Sine, **transport then judge** | 100% | 100% | 100% | **100%** | **100%** |
| Saw, multi-resolution STFT | 81% | 62% | 25% | 12% | 0% |
| Saw, **transport then judge** | **100%** | **100%** | **100%** | **62%** | **19%** |

Transport *alone* reaches further on saws (81% at 1200, 50% at 2400) but is less reliable up close. Untested idea: a pure-transport first stage.

## Benchmarks

Ryzen 9 9950X3D, 44.1 kHz, `opt-level=3`. Another program was using 6-8 cores, so treat times as +/-20%; engines were interleaved. `perc` is `perceptual_match_pct`, `all` is `compare().overall_match_pct`.

### (a) Tuning one recipe, single thread

Eight random recipes, genes perturbed, identical start. Distance = `score::distance` (0 is perfect).

| Method | Mean ms | Evaluations | Mean distance |
|---|---|---|---|
| CMA-ES | 280 | 260 | 0.253 |
| CMA-ES | 973 | 1000 | 0.150 |
| CMA-ES | 2808 | up to 4000 | 0.106 |
| **Gradient** | **59** | 40 | 0.180 |
| **Gradient** | **146** | 110 | **0.068** |

Per recipe, 110 gradients against the longest CMA-ES run: 4 wins, 2 ties, 2 losses (one negligible).

### (b) 85-128 parameters, single thread

Same model, objective and start. CMA-ES shows the better of two step sizes for each metric. The voice target comes from a different synthesiser than the model.

| Sound (params) | Start perc / all | 60 gradients | ~500 gradients | CMA-ES, ~10x the 60-gradient time or more |
|---|---|---|---|---|
| 32-mode plate (96) | 94.1 / 96.9 | 0.7 s: 96.6 / 97.4 | 5.3 s: **98.9 / 97.5** | 9.5 s: 94.1 / 96.9 (no progress) |
| Sung vowel glide (85) | 43.9 / 68.7 | 1.2 s: 77.2 / 92.3 | 10 s: **85.2 / 94.7** | 43 s: 77.9 / 92.2 |
| Kill-confirm Foley (124) | 26.2 / 41.8 | 0.4 s: 55.5 / 67.0 | 2.9 s: **59.4** / 69.7 | 12 s: 56.0 / **70.5** |
| Sword-clash Foley (128) | 27.5 / 43.7 | 0.7 s: 61.0 / 67.6 | 6.1 s: **64.0 / 70.3** | 23 s: 57.6 / 65.5 |
| Windows Ding, real file (128) | 50.8 / 74.8 | 0.7 s: 69.3 / 79.3 | 5.6 s: **71.3 / 79.4** | 21 s: 66.9 / 78.1 |

All saved fits: 0 clipped samples. Largest sample-to-sample jump stays near or below the target's (Ding: 0.058 vs 0.037, at a very quiet level).

On the plate, spectral-peak analysis alone already scores 94. Good initialisation does most of the work there.

### (c) Full decompile to editable `.sona`, 8 threads

Eight presets plus four real Windows system sounds.

| Engine (effort) | Mean time | perc | all |
|---|---|---|---|
| CMA-ES (0.1) | 5.4 s | 63.1 | 62.3 |
| CMA-ES (0.25) | 25.1 s | 68.5 | 67.1 |
| **Gradient (0.05)** | 13.1 s | 69.6 | 66.4 |
| **Gradient (0.1)** | 21.9 s | **71.9** | 67.9 |
| **Gradient (0.25)** | 46.0 s | **73.6** | **70.7** |

Read this one soberly:

- Biggest gains are on complex sounds: kill-confirm +8.8, footstep +10.7 (gradient 0.1 vs CMA-ES 0.25).
- **No win** on `game-laser` (CMA-ES perc 82.7 vs 76.7), Windows Ding or Notify.
- CMA-ES at effort 1.0 was not measured.

## What failed or surprised

- **Swapping the optimiser into the old search** barely helped. Gains came from giving gradients their own plan: over-complete 5-layer starts that get pruned (+1.4 to +2.5 points), and brief descents for all children with a full one for the best 16.
- **More steps can be worse.** Longer schedules fell into a bad basin on one kick + metal recipe (0.85 vs 0.03). Several short starts beat one long run.
- **Foley plateaus at 59-64** because of the model, not the optimiser. Spectrograms show kill-confirm's sub sweeping down while every mode has fixed pitch and starts at t = 0. Changing only the noise seed scores 86-95, so there is headroom.
- **FFTs dominate** a gradient step. Radix-4 gave only ~20%.

## Limits

- Delay and reverb *knobs* use a waveform finite difference (their delay lines are whole samples). Gradients *through* both effects are exact.
- ~~Only the modal part of the 128-parameter model prints as code.~~ Since v0.9.0 every block prints: see below.
- The end-to-end search needs threads, so `--mode ddsp` is native-only. `ddsp::bank` and `ddsp::fit` do not.

## Recommendation for v0.8.0

1. **Set `opt-level = 3` for the native release.** Same output, about 3x faster for *both* engines. Cost: 865 KB to 1.2 MB binary. Not applied here because binary size is a product decision.
2. **Ship `--mode ddsp` as experimental**, default effort 0.05-0.1. Make it the `smart` default once `game-laser`-type sounds stop regressing.
3. **(Done in v0.9.0)** **Add two DSL primitives**, `voice(...)` (pitch curve + moving formants) and `texture(...)` (band-noise gains). The optimiser for them already exists; this unlocks editable speech-like and Foley output.
4. **(Done in v0.9.0)** **Give modes an onset and a pitch glide.** Directly targets the Foley plateau.
5. **Browser decompiling:** expose `fit::refine` from a fixed starting recipe in `sona-wasm`. At tens to hundreds of gradients it should fit in a second or so; not measured.

## Reproduce

```powershell
cargo test --release --locked
cargo bench --bench ddsp -- basin refine bank
cargo bench --bench ddsp -- decompile pick=0,1,3,4,5
# numbers above: $env:CARGO_PROFILE_BENCH_OPT_LEVEL=3; (c) also SONA_DECOMPILER_THREADS=8
```

## v0.9.0: the bank prints as `voice()`, `texture()` and gliding `modes()`

Recommendations 3 and 4 above, shipped as `sona reverse --mode bank`.

| Block | DSL | Gradient |
|---|---|---|
| Moving formants on a harmonic series | `voice("196>220>247", formants="520>700, 1500, 2500", widths=, gains=, level=, tilt=)` | unchanged, now shares its forward maths with the DSL (`dsp::shaped`) |
| Band-noise gain trajectories | `texture(bands="-6>-20>-40, 0>-12, -18dB", seed=42)` | unchanged |
| Mode onsets | `modes(..., onset=120ms)`, one call per onset group | fixed by analysis (a level track per mode), not differentiated |
| Pitch glides | `modes(150Hz, ratios="1", glide=0.4, glide_time=80ms)` | new: `f(t) = f0 * ratio^(1 - e^(-t/T))`; ratio and `T` act through the phase, so their slopes are two more running sums |

The printed script renders the fitted model to within 0.2% energy (unit test `printed_script_renders_the_fitted_model`), so nothing is lost between fitting and editing. `voice()` and `texture()` are also plain sound-design tools: vowels by name, pitch curves, `breath`, `color`, `decay`.

**Shape tournament.** Four shapes get a short fit each, `score.rs` picks one, and it gets the remaining budget:

| Shape | Blocks | Params |
|---|---|---|
| voice | 12 pitch + 12 level knots, 5 formants x 4 knots, 6x6 texture | 91 |
| plate | 32 modes with onsets, 4x4 texture | 112 |
| foley | 12 modes, 2 glides, 9x9 texture | 127 |
| texture | 7 modes, 1 glide, 10x10 texture | 126 |

**Benchmark** (`cargo bench --bench ddsp -- bankmode`, effort 0.1, opt-level 3, ddsp on 8 threads, bank on 1). Scores are of the rendered `.sona` script.

| Sound | ddsp perc / all | **bank** perc / all | bank picks |
|---|---|---|---|
| ui-click | 85.8 / 76.5 | **92.0** / 72.2 | texture |
| ui-notification | 54.8 / 56.5 | **64.0 / 83.8** | plate |
| ui-wood-tap | **82.2** / 72.2 | 66.1 / **77.3** | texture |
| game-laser | **76.7 / 94.5** | 64.2 / 86.9 | texture |
| game-coin | 74.6 / 73.4 | **84.0 / 93.8** | plate |
| game-footstep | **70.7** / 25.0 | 41.0 / **71.3** | voice |
| game-sword | 78.3 / **91.7** | **82.4** / 77.5 | texture |
| sfx-kill-confirm | 64.8 / **75.3** | **71.0** / 72.7 | plate |
| sfx-sword-clash | 63.4 / 68.3 | **73.9 / 78.2** | plate |
| sung vowel | 54.1 / 80.7 | **82.4 / 92.6** | voice |
| 32-mode plate | 64.4 / 80.5 | **96.8 / 97.0** | plate |
| **Mean** | 70.0 / 72.2 in 15.3 s | **74.4 / 82.1 in 2.7 s** | |

All 11 bank scripts: QA pass, 0 clipped samples, `hf_diff_max` 0.006-0.140.

Read soberly:

- **Wins:** voices (+28.3 perc), plates (+32.4), impact Foley (sword clash +10.5, kill-confirm +6.2), coin and notification chimes. The Foley plateau of 59-64 is broken: 71.0 and 73.9.
- **Losses:** footstep (-29.7 perc), laser (-12.5), wood tap (-16.1). These are gated noise bursts and fast sweeps that the layered recipe search expresses better. Run both modes and keep the better one.
- **Glides helped less than expected on kill-confirm.** Its sub is a kick (230 to 48 Hz in 95 ms) but the plate shape still wins: 32 fixed modes with onsets tile the sweep. The glide pays off on lasers and in the `finds_a_late_hit_and_a_falling_sub` test, where it recovers ratio 0.50 against a true 0.40 from a rough start.
- **What is left on kill-confirm:** the reference gates hard at 0.2 s and damped modes cannot stop. Next step: a `release=` (gate) on `modes()` with a differentiable stop time.
- **WASM:** `--mode bank` runs in the browser (`sona_reverse_mode(.., 4)`): sword clash in 7.0 s at effort 0.05 (opt-level `z`), perceptual 73.4.

Reproduce: `$env:CARGO_PROFILE_BENCH_OPT_LEVEL=3; $env:SONA_DECOMPILER_THREADS=8; cargo bench --bench ddsp -- bankmode effort=0.1`.
