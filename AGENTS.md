# AGENTS.md — Instructions for Orca, Claude Code, Codex (GPT), and Coding Agents

**`sona` is a sound-effect builder for games and apps. Every sound is editable code.**

Design for a 30-second first session: pick an event, hear it, tweak **Pitch / Length / Brightness**, and leave with a WAV, code snippet or agent prompt. Keep the editor, Judge, blind A/B and spectral diagnostics behind **Advanced / Code**. Demos show the sounds in use.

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
| `crates/sona-wasm/` + `web/` | Browser Studio (`index.html`, `studio.css`, `studio.js`), event pads (`pads.js`), source transformations and handoff (`patch.js`), `judge.js` and `sona-wasm.js` |
| `src/presets.rs` | 28 built-in presets (`sfx`, `ui`, `game`, `music`, `ambient`) |
| `examples/` | Standalone `.sona` scripts including full tracks (`midnight_pulse.sona`, `berlin_warehouse.sona`) |
| `tests/integration.rs`, `tests/judge.rs` & `tests/stress.rs` | Integration, Judge and stress tests; unit tests live beside the code |

---

## Essential Commands

```powershell
# Run full test suite (must be 0 warnings, all passing)
cargo test --release --locked

# Build release binary (~600 KB)
cargo build --release

# Rebuild zero-dep WebAssembly bundle (web/sona.wasm)
.\scripts\build-wasm.ps1

# Exercise Studio controls on every preset using web/sona.wasm (Node 22+)
node scripts/test-studio.mjs

# Render + inspect a preset or script
.\target\release\sona.exe render --preset sfx-cinematic-braam -o $env:TEMP\out.wav --png $env:TEMP\proof.png --json

# Launch local Studio
.\target\release\sona.exe studio --port 4410
```

> Note: Adding/removing presets in `src/presets.rs` or files in `examples/` requires updating the count assertions in `tests/integration.rs` (`PRESETS.len()` and `summary.assets.len()`).

---

## Active Roadmap

1. **Game and app workflow.** Reduce time to first sound on desktop and mobile. Test instant playback and all three sliders on every preset, including scripts without `param` declarations.
2. **Human ↔ agent handoff.** Keep previews, exports, shared links and CLI/MCP rerenders reproducible. Improve short WAV reconstruction using original/generated comparisons and onset checks.
3. **Event packs.** Build cohesive sets of UI feedback, pickups, movement and impacts. Check seed variations, loudness and transient quality across each set.
4. **Export ergonomics.** Make WAV, `.sona` and browser snippets easy to drop into real projects. Verify pack bindings in TypeScript, Godot and Unity.

**Paused:** MIDI import, DJ/jam tools, stem export and full-song DAW features. Maintain existing music examples without expanding the default workflow.
