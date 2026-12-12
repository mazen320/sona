# Browser-WASM DDSP research prototype

The prototype in `src/decompile/ddsp.rs` solves short, mono-compatible clips on one thread. Native callers use `sona::decompile::ddsp::decompile`. The WASM build exposes the same solver through `sona_reverse_mode(ptr, len, 2)` for direct fitting and flag `3` for distillation. Both flags return packed UTF-8 JSON with `{ok, code}` or `{error}`. They accept raw WAV up to 4 MiB, 15 ms–2 s, and 8–192 kHz. The Rust DSP uses safe code with zero external Rust crates. The pre-existing WASM crate retains its workspace-local `sona` dependency and raw-pointer ABI.

## Design

1. Downmix and resample to 24 kHz. Use 5 ms RMS envelopes for up to four onset groups, and interpolate FFT peaks to seed pitch, sweep endpoints, modal ratios and amplitudes, and noise band centers. The dictionary uses actual DSL renders of harmonic oscillators, FM, filtered white and pink noise, damped modal banks, and drum primitives. Pitches, filter coefficients, onset positions, and topology remain analysis-seeded.
2. At 512 and 1024 samples with a 480-sample hop, minimize the squared difference of compressed STFT magnitudes. With `m = sqrt(re² + im² + floor²)` and target magnitude `t` smoothed the same way, the complex-bin cotangent is `(sqrt(m) - sqrt(t)) * Y / (2*m*sqrt(m)*N)`. The waveform adjoint is the real unnormalized inverse FFT followed by Hann overlap-add. The dot product against each basis gives its exact linear-gain gradient. A central-difference test checks the waveform adjoint across padded frame edges.
3. **Direct** chooses one basis per detected event and uses 14 projected Adam updates on normalized log-gain genes, with the gain chain rule. It then takes a bounded decay-gene step using a waveform secant and the analytic STFT gradient. The actual rounded DSL render must lower the loss to accept the step.
4. **Distill** uses 14 Adam updates on nonnegative linear gains across all candidates, keeps the strongest fitted layer per event, spends remaining slots on the highest fitted gains, and refits the resulting four-layer mix. Both methods emit the same editable primitives, four knobs, and fixed `normalize(-14LUFS) |> limit(-1.2dB)`. The final trim prevents `at()` offsets from lengthening the result.

Harmonic and filtered-noise synthesis with spectral loss follows DDSP. Frequency gradients can be unreliable under spectral losses, and complex-pole surrogates are one way to improve them. Low-dimensional modulation discovery offers a separate precedent for editable controls. This prototype uses spectral analysis to seed nonlinear controls and the production DSL to supply waveforms. [Engel et al.](https://arxiv.org/abs/2001.04643), [Schwär and Müller](https://doi.org/10.1109/LSP.2023.3333205), [Hayes et al.](https://arxiv.org/abs/2210.14476), [Mitcheltree et al.](https://arxiv.org/abs/2510.06204).

## Benchmark

Chrome 158.0.8127.108 headless on Windows, AMD Ryzen 9 9950X3D. For each row the browser ran one first call and five repeat calls, and the median uses the five repeats. The timing includes the WASM WAV decode, solve, and serialized response. Browser initialization, transfer into WASM, scoring, and playback rendering are outside the timer. Native solve is one timed call on the same decoded PCM16 WAV. The harness requires byte-for-byte equivalent emitted code from Chrome and native Rust, then scores the patch rendered natively at 44.1 kHz using `analysis::compare`.

| Sound | Fit | Native ms | WASM median / max ms | Perceptual % | Overall % | Lines | Edit survival % |
|---|---|---:|---:|---:|---:|---:|---:|
| Pitch zap | Direct | 13.7 | 14.4 / 23.1 | 43.4 | 48.5 | 9 | 92.7 |
| Pitch zap | Distill | 21.2 | 22.5 / 23.0 | 43.3 | 48.7 | 10 | 92.7 |
| Metal hit | Direct | 28.1 | 28.7 / 29.1 | 92.1 | 99.1 | 9 | 81.3 |
| Metal hit | Distill | 43.2 | 44.5 / 45.1 | 92.1 | 99.1 | 9 | 81.3 |
| Noise whoosh | Direct | 32.7 | 32.9 / 33.0 | 45.0 | 46.9 | 10 | 93.0 |
| Noise whoosh | Distill | 50.9 | 51.6 / 52.1 | 56.9 | 71.9 | 13 | 92.8 |
| Kick | Direct | 18.5 | 19.8 / 20.6 | 87.1 | 98.6 | 9 | 93.4 |
| Kick | Distill | 27.5 | 28.3 / 28.5 | 87.1 | 98.6 | 9 | 93.4 |
| Snare | Direct | 23.2 | 24.0 / 24.1 | 25.3 | 25.0 | 9 | 97.8 |
| Snare | Distill | 35.0 | 36.3 / 36.4 | 44.3 | 60.2 | 11 | 94.5 |
| Vocal texture | Direct | 37.7 | 37.7 / 37.9 | 73.7 | 92.9 | 9 | 89.6 |
| Vocal texture | Distill | 57.7 | 60.3 / 66.0 | 75.6 | 97.4 | 11 | 88.6 |
| Foley hits | Direct | 114.9 | 121.7 / 130.9 | 55.5 | 83.7 | 12 | 78.2 |
| Foley hits | Distill | 149.9 | 151.2 / 196.0 | 53.6 | 85.8 | 13 | 79.0 |

`web/sona.wasm` is **474,403 bytes (463.2841796875 KiB, 474.403 kB)** for every row. The same-script baseline was 415,868 bytes. The increase is 58,535 bytes (14.1%). The complete recipe formatter and oscillator dictionary are reachable from the experiment.

**Edit survival** is the mean of the edited-to-default perceptual score ratio, capped at 100%, over eight independent edits. Tune, bright, and length use 0.8 and 1.25. Weight uses ±4 dB. Every default and edited render passed acoustic QA and used zero clipped samples. All 112 edits changed the rendered waveform by the harness's normalized squared-error threshold of 0.00001.

## Interpretation and v0.8.0 integration

- Source reconstruction is strongest on the modal hit and kick. Fast pitch motion exposes the limits of a two-point sweep seed. The snare is a difficult combination of a pitched transient, stochastic tail, and stereo decorrelation. High edit survival on low-scoring patches means the edit retains a low baseline. It does not establish fidelity.
- The benchmark uses deterministic, in-family procedural WAVs. Field recordings, unfamiliar synthesis, stereo phase cancellation, reverberation, and overlapping onsets need separate coverage. The 24 kHz analysis and simple downsampling limit high-frequency matching. Sparse mix selection can retain duplicate oscillator hypotheses. Gains and local decay steps are the tested differentiable controls. Fully analytic pitch, filter, and modal-decay gradients remain R&D.
- Add **Fast editable** as an experimental mode in `web/index.html`. Instantiate WASM inside a dedicated worker and send transferred WAV bytes. Use flag 3 initially, show the four extracted knobs, then render the emitted code through the existing render path. Measure end-to-end time separately from the solver so WAV decoding, patch playback rendering, and optional comparisons stay visible.
- Before making Fast editable a default, add a held-out recorded corpus and measure p95 on desktop and mobile, including the full 2 s limit and stereo inputs. Compare a moving-pitch initializer, spectral-band noise fitting, and seed-based sparse selection under the same latency and QA budgets.

Reproduce from PowerShell with Chrome installed:

```powershell
Get-Process sona -ErrorAction SilentlyContinue | Stop-Process -Force
cargo test --release --locked
.\scripts\build-wasm.ps1
node scripts/bench-ddsp-wasm.mjs 'C:/Program Files/Google/Chrome/Application/chrome.exe'
```
