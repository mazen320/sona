# AGENTS.md — Instructions for Orca, Claude Code, Codex (GPT), and Coding Agents

This repository is **`sona`** (`v1.0.0`) — a zero-dependency, pure safe-Rust (`#![forbid(unsafe_code)]`) bidirectional procedural audio, SFX & music synthesis engine (**Code → Audio**, **Audio → Editable Code** via Hybrid Auto-DDSP/Bank/CMA-ES, **Perceptual Judge & Blind A/B Taste Learner**, **Physical Waveguide Synthesis**, **Agent-Vision Telemetry**, **Zero-Asset Physics Lab**, and **Multi-Take Sound Machines**).

---

## Core Invariants (NEVER Break These)

1. **Zero external Rust crates**: `[dependencies]` in `Cargo.toml` and `crates/sona-wasm/Cargo.toml` MUST stay empty. Pure `std` only.
2. **100% Safe Rust**: Keep `#![forbid(unsafe_code)]`.
3. **Public open-source repo**: `https://github.com/mazen320/sona` — never commit personal credentials, local temp WAVs, or machine-specific secrets.
4. **No ear-destroying static/clipping**:
   - All presets and examples must pass strict QA (`verdict == "pass"`, `clipping_samples == 0`).
   - Always finish patches with `|> normalize(-14LUFS) |> limit(-1.2dB)` (or `-15LUFS` / `-1.5dB` for full songs).
   - Keep `effects::limit()` using its 5 ms sliding-window lookahead (never revert to 1-sample hard-step limiting).
5. **Windows build tip**: Stop any background `sona.exe` (e.g. `sona studio`) before `cargo build --release`, otherwise Windows locks the binary:
   ```powershell
   Get-Process sona -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
   ```
6. **Communication style**: The user prefers **ADHD-friendly responses** — short, bold keywords up front, bulleted, scannable, zero walls of text.

---

## Repo Map

| Path | Role |
|---|---|
| `src/dsp/mod.rs` | `AudioBuffer`, note/chord parser (`parse_chord_hz`), `MAX_BUFFER_FRAMES` OOM guard |
| `src/dsp/shaped.rs` | `voice()` (harmonic formant synth) & `texture()` (band-split noise): forward half of `ddsp::bank`, shared knot maths so fitted models print sample-exact |
| `src/dsp/generators.rs` | `sine`, `saw`, `supersaw`, `sub_bass`, `pulse`, `tri`, `noise`, `fm`, `pluck`, `chirp`, `kick`, `snare`, `hat`, `bell`, `modal`, `pad`, `partials`, `residual`, `acid303_sequence` |
| `src/dsp/effects.rs` | `envelope`, `fade`, `svf_filter`, `ladder`, `eq`, `transient`, `formant`, `comb`, `haas`, `compress`, `sidechain`, `seamless`, `drive`, `bitcrush`, `chorus`, `delay`, `reverb` (allpass + 4-ch FDN), `trim` (2 ms de-click), `normalize`, `limit` (5 ms lookahead), `pitch_resample` |
| `src/dsl/` | Lexer, recursive-descent parser (`MAX_PARSE_DEPTH=64`), evaluator (`eval.rs`), `param` declarations, `dsl_reference()` |
| `src/analysis.rs` | ITU-R BS.1770 LUFS, 6-band FFT energy, spectral centroid/flatness, 16×24 2D STFT `compare()` |
| `src/decompile/` | Psychoacoustic judge (`score.rs`), editable `Recipe` space, CMA-ES / gradient search (`--mode smart` / `--mode ddsp`), DDSP bank decompiler (`bank.rs`, `--mode bank`) |
| `src/ddsp/` | Experimental differentiable DSP: exact spectral-loss gradients, `Recipe` twin, 128-param modes/glides/voice/texture bank that emits `modes()`/`voice()`/`texture()` (see `RESEARCH_DDSP.md`, `cargo bench --bench ddsp -- bankmode`) |
| `src/reverse.rs` | Audio → Code (`--mode hifi` 40-partial SMS, `--mode synth` classic patches) |
| `src/png.rs` | Pure-Rust PNG encoder for 1120×580 acoustic proofs & split-screen compare diffs |
| `src/pack.rs` | QA-gated `sona pack` + TypeScript (`--ts`), Godot 4 (`--gd`), Unity C# (`--cs`) codegen |
| `src/studio_server.rs` + `studio/index.html` | Embedded local Web Studio (`sona studio --port 4410`) with `/api/render` & `/api/reverse` |
| `crates/sona-wasm/` + `web/` | Zero-dep `web/sona.wasm` + client-side playground (`web/index.html`) + zero-asset arcade demo (`web/demo.html`) |
| `src/presets.rs` | 28 built-in presets (`sfx`, `ui`, `game`, `music`, `ambient`) |
| `examples/` | Standalone `.sona` scripts including full tracks (`midnight_pulse.sona`, `berlin_warehouse.sona`) |
| `tests/integration.rs` & `tests/stress.rs` | 42 tests (36 integration + 6 adversarial stress tests); unit tests live beside the code |

---

## Essential Commands

```powershell
# Run full test suite (must be 0 warnings, all passing)
cargo test --release --locked

# Build release binary (~600 KB)
cargo build --release

# Rebuild zero-dep WebAssembly bundle (web/sona.wasm)
.\scripts\build-wasm.ps1

# Render + inspect a preset or script
.\target\release\sona.exe render --preset sfx-cinematic-braam -o $env:TEMP\out.wav --png $env:TEMP\proof.png --json

# Launch local Studio
.\target\release\sona.exe studio --port 4410
```

> Note: Adding/removing presets in `src/presets.rs` or files in `examples/` requires updating the count assertions in `tests/integration.rs` (`PRESETS.len()` and `summary.assets.len()`).

---

## Active Roadmap (Great Tasks for Parallel Orca Agents)

1. **`REVERSE WAV` A/B Button + Transient-Aware SMS**
   - Add an `ORIGINAL` vs `REVERSED` A/B toggle in `studio/index.html` and `web/index.html`.
   - Preserve sharp drum/percussion onsets in `src/reverse.rs` Hi-Fi SMS mode.
   - Add a button to send a reversed WAV straight into `seq(..., voice=...)` as a playable instrument.
2. **MIDI → `.sona` Importer (`sona import track.mid -o track.sona`)**
   - Pure-Rust SMF Type 0/1 parser (zero crates!) converting MIDI tracks into clean `.sona` `seq()` + `bpm` + multi-track `mix()`.
3. **Studio Jam Mode & Stem Export**
   - Playable computer keyboard / drum pad in `studio/index.html` + `web/index.html`.
   - `sona stems song.sona -o ./stems/` — export top-level `let` bindings as individual WAV stems for Ableton / FL Studio.
4. **Auto-Mix Doctor (`sona doctor track.wav`)**
   - Automated mix critique: detect sub/mid imbalance, excessive HF harshness (`hf_diff`), phase issues, and print exact `.sona` `eq()`/`gain()` fix lines.
5. **Pre-Public / Community Polish**
   - Keep `README.md` synced as new DSP modules & presets land.
   - Add more procedural SFX packs & "Recreate This Sound" community benchmarks.
