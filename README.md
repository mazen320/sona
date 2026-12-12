# sona

**Procedural sound effects & synth audio as code, for AI agents + Zero-Asset Web Audio.**

[![Live WASM Studio](https://img.shields.io/badge/Try_Live-WASM_Studio-38e0c4?style=for-the-badge)](https://mazen320.github.io/sona/)
[![Physics Sound Lab](https://img.shields.io/badge/Play_Live-Physics_Sound_Lab-ff6b6b?style=for-the-badge)](https://mazen320.github.io/sona/physics.html)
[![Zero-Asset Demo](https://img.shields.io/badge/Play_Live-0_Audio_Files_Arcade-a86cff?style=for-the-badge)](https://mazen320.github.io/sona/demo.html)
[![Zero Deps](https://img.shields.io/badge/Rust_Deps-0_Crates-f5b642?style=for-the-badge)](#architecture)
[![Safe Rust](https://img.shields.io/badge/engine-forbid(unsafe__code)-38e0c4?style=for-the-badge)](#architecture)

Write a few lines of `.sona`, get a WAV in milliseconds:

```sona
duration 0.5s
mix(bell(E6, decay=180ms), at(70ms, bell(B6, decay=220ms)))
  |> reverb(room=0.4, mix=0.25)
  |> fade(in=0ms, out=200ms)
  |> normalize(-14LUFS)
  |> limit(-1dB)
```

- **Sound as source code.** Diff it, review it, tweak one number. The same script and seed render the same sound.
- **Agents can check their work.** Every render can return loudness, peak, clipping, brightness and a spectrogram PNG, so a model that can't hear still gets feedback.
- **No audio files to ship.** The same engine runs in the browser as a self-contained WebAssembly file.
- **Offline.** One native Rust binary with zero crates. No Python, ffmpeg, GPU or model weights.

| Layered Cinematic Braam | Sci-Fi Railgun |
|---|---|
| ![Layered Cinematic Braam spectrogram](docs/sfx_cinematic_braam.png) | ![Sci-Fi Railgun spectrogram](docs/sfx_railgun_shot.png) |

| Full 62 s acid techno track, one script | Web Studio |
|---|---|
| ![Berlin Warehouse Acid Techno proof](docs/berlin_warehouse_proof.png) | ![sona Web Studio](docs/studio_preview.png) |

---

## Is it for you?

| Great fit | Use something else |
|---|---|
| UI clicks, chimes, alerts, whooshes | Vocals, speech, realistic acoustic instruments |
| Arcade and sci-fi SFX, impacts, lasers, pickups | Film-grade foley, where a recorded library wins |
| Synth loops and stylized electronic tracks | Mixing and arranging full productions (use a DAW) |
| Many variations of one sound from a seed | A site with three static clicks (just ship the WAVs) |

**What to expect:** sounds are *synthesized*, so they sound like a good synth, not like a recording. The automatic QA catches clipping, silence, DC offset and phase problems. It cannot tell you whether a sound is *good*, so listen before you ship.

This is `v0.8`, so the language may still change between minor versions.

---

## Quick Start

**No install:** open the [live Studio](https://mazen320.github.io/sona/), pick a preset, change a number, press `Ctrl+Enter`.

**Build from source** (Rust toolchain only, no crate downloads):

```bash
git clone https://github.com/mazen320/sona && cd sona
cargo build --release
# Binary: target/release/sona
```

```bash
# List the 28 built-in presets (SFX, UI, Game/Foley, Music, Ambient)
sona presets

# Render a preset to WAV + spectrogram PNG + QA JSON
sona render --preset sfx-cinematic-braam -o braam.wav --png braam.png --json

# Same footsteps, different walk: presets with seeded layers vary naturally
sona render --preset game-footstep --seed 7 -o steps_7.wav

# Turn a script's `param` knobs from the CLI
sona render examples/berlin_warehouse.sona --var acid_cutoff=1400Hz --var acid_res=0.75 -o custom.wav

# Generate QA-checked variations of a script
sona mutate examples/startup_chime.sona --count 8 -o ./variations/

# Build a game asset pack + typed TypeScript, Godot 4 and Unity C# bindings
sona pack ./examples -o ./dist-audio --ts ./src/audio.ts --gd ./audio_pack.gd --cs ./SonaAudioPack.cs --strict

# Rebuild that pack whenever a .sona file is saved
sona watch ./examples -o ./dist-audio --cs ./Assets/Scripts/SonaAudioPack.cs
```

### Local Studio

```bash
sona studio --port 4410
# Open http://127.0.0.1:4410/
```

An editor with all 28 presets, live `param` sliders, waveform scrubbing, an FFT view, QA readouts and WAV/PNG export. Unsaved edits are autosaved in your browser and can be restored after you switch presets.

### Zero-Asset Web Audio

Ship the engine once, then synthesize sounds at runtime instead of downloading them. The [arcade demo](https://mazen320.github.io/sona/demo.html) does this for every sound, and each one opens in the Studio with **Edit in Studio**.

```js
import { loadSona } from './web/sona-wasm.js';

const sona = await loadSona('./web/sona.wasm');
const out = sona.render({
  code: 'bell(E6) |> reverb(room=0.5, mix=0.3) |> normalize(-14LUFS) |> limit(-1.2dB)',
  sample_rate: 44100,
  seed: 42,
  include_png: false,
});

const ctx = new AudioContext(); // create or resume this inside a click handler
const wav = Uint8Array.from(atob(out.wav_base64), (c) => c.charCodeAt(0));
const source = ctx.createBufferSource();
source.buffer = await ctx.decodeAudioData(wav.buffer);
source.connect(ctx.destination);
source.start();
```

Rendering runs on the calling thread. Short effects are quick, but pre-render or use a Web Worker for long tracks.

---

## Experimental: Audio → Code (`sona reverse`) & Sound Machines (`sona fit`)

### Multi-Take Physical Sound Machines (`sona fit`)

Give `sona fit` multiple recordings of a resonant object at `soft` and `hard` strike forces, and it compiles **one `<25`-line human-readable `.sona` Sound Machine** (zero embedded samples, zero frame tables) with `force`, `damping`, `size`, and `room` knobs that predicts unseen strike strengths in ~50 ms:

```bash
sona fit --soft soft_1.wav soft_2.wav --hard hard_1.wav hard_2.wav --name metal_bowl -o bowl.sona --json
sona render bowl.sona --var force=0.5 -o predicted_medium.wav   # unseen strike strength
sona render bowl.sona --var force=1.2 --var damping=2.0 -o damped_hard.wav
```

### Listening cues, reference packs & taste (`sona judge`)

```bash
sona judge click.sona --role ui-click --ref approved/ --json
sona judge --ab a.wav b.wav --pick b --taste taste.json
sona judge candidate.wav --taste taste.json
```

- `technical_ok` means the existing QA verdict is `pass`. The separate **0–100** perceptual and role scores are heuristics. Choose `auto` (default), `ui-click`, `kick`, `snare`, `sfx-impact`, `pad`, `voice` or `music`. Intentional grit, sub and sustained pitches can trigger flags. Listen before applying a suggested pipe before mastering.
- `--json` includes representative time windows, Bark-weighted sharpness (acum-like, not calibrated SPL), partial-beat roughness at 15–300 Hz, sustained 2–5 kHz excess, sub/box energy, low/mid/high mono losses, envelope, ringing and comb spacing. A script also gets a **2×** render with FIR decimation. `aliasing_db` estimates excess high-band lines supported by folded images relative to total power. Random or rate-dependent DSP can differ. WAVs and scripts that exceed 2× renderer limits report `null` with a reason, not zero aliasing.
- `--ref` takes one WAV or a directory of WAVs. Fit uses median and median absolute deviation across acoustic features, 24 Bark bands and three modulation bands. `reference.feature_z` is signed (positive = more than the reference); `reference.fixes` gives suggested edits.
- In either Studio, **Pin render**, change a macro or preset and render again. Listen to the shuffled, loudness-matched A/B pair and pick one. Picks stay in browser storage; **Export taste** saves a CLI-compatible profile. For clips over six seconds click **Analyze**. The browser API is `sona.judge({ code, role, taste })` or `sona.judge(wavBytes)`; local Studio also accepts `POST /api/judge` with the JSON request.
- CLI `--ab` logs an already auditioned choice; it does not play audio. Profiles contain feature pairs and picks, not audio. A regularized Bradley–Terry fit reports training accuracy and, from six pairs, leave-one-out accuracy (fractions, ties count half). `taste_score` is the predicted preference percentage against the profile's mean feature vector. Drivers are signed log-odds contributions, not universal quality judgments.

### Single-Clip Audio → Code (`sona reverse`)

`sona reverse` takes a short WAV and turns it into editable `.sona` code in six modes:

```bash
sona reverse hit.wav --mode auto --effort 0.1 -o hit.sona --wav fit.wav --png compare.png  # compare recipes and banks
sona reverse sword.wav --mode bank --effort 0.1 -o sword.sona --png compare.png    # 64-128 param DDSP bank -> editable modes()/voice()/texture() layers
sona reverse click.wav --mode ddsp --effort 0.08 -o click.sona --png compare.png    # pure-Rust autodiff DDSP (19x faster tuning + Wasserstein-1 pitch transport)
sona reverse click.wav --mode smart --effort 0.25 -o click.sona --png compare.png   # <=15 readable lines, 4 live param knobs (CMA-ES + Bark perceptual ears)
sona reverse chime.wav --mode hifi -o chime.sona --png compare.png                  # tracks up to 40 partials (SMS resynthesis)
sona reverse chime.wav --mode synth -o chime.sona                                   # fast compact single-archetype patch (<1s)
sona inspect hit.wav --from 0ms --to 150ms --verify "pass,clip=0,no_clicks,lufs=-16..-12" --png zoom.png
sona compare chime.wav candidate.wav --from 0ms --to 500ms --png diff.png           # perceptual match + lag_ms + worst_cells + signed residual PNG
```

- **`--mode auto`**: for up to 2.5 s of active audio. Measures onsets, harmonic energy, log pitch, echoes and note-off, then fits both DDSP recipes and layered banks. A Bark-scale judge picks the best **rendered** script that passes QA, with live `param` controls and no `partials()` dumps. Use `--effort 0.1` to reproduce the [benchmark](RESEARCH_DDSP.md). Available through MCP, Studio and `sona.reverse(bytes, 'auto')` in the browser, where a smaller single-threaded search compares one recipe and one bank.
- **`--mode ddsp` (new in `v0.8.0`)**: zero-dep pure-Rust **Differentiable DSP** (`src/ddsp/`) with mixed-mode reverse/forward autodiff across all 28 generators, analytical inverse-FFT Bark-scale psychoacoustic gradients, reverse-time reverb/delay adjoints, and Wasserstein-1 optimal transport for pitch local minima (**19× faster single-recipe tuning** vs CMA-ES, scales to 128 params). Also ships a single-threaded **`<200ms` WASM DDSP distiller** live in the browser Studio!
- **`--mode bank` (new in `v0.9.0`)**: fits the 64-128 parameter DDSP bank (moving formants, damped modes with onsets and pitch glides, band-noise texture) and prints it as clean `modes()`, `voice()` and `texture()` layers with live `tune`/`length` knobs. Beats `--mode ddsp` on voices, plates and impact Foley (mean perceptual 74.4 vs 70.0, 5.7x faster; see `RESEARCH_DDSP.md`). Single-threaded, so it also runs in the browser.
- **`--mode smart`**: multi-layer psychoacoustic decompiler (3-res STFT + Bark masking + onset flux + CMA-ES + pruning). Emits **10–14 readable lines** with 4 live `param` knobs (`tune`, `bright`, `length`, `weight`) and **zero `partials()` dumps**. Use `--effort 0.1` for fast ~3–8 s runs or `--effort 1.0` for benchmark quality.
- **Agent-Vision Telemetry (new in `v0.8.0`)**: full-file spectral coverage (`coverage_sec`), real `hf_diff_max`/`hf_diff_p99`, timestamped `events[]` (`clip_span`, `click`, `onset`) overlaid as PNG badges, frame-exact `--from`/`--to` zoom lens with adaptive FFT size, localized `compare` (`lag_ms`, `worst_cells[]`, signed residual heatmap PNG), and deterministic `--verify` assertions.
- **Works best on** short designed sounds (`<=2.5s` for `smart`, `<=12s` for `hifi`/`synth`): clicks, chimes, UI sounds, zaps, whooshes, synth hits, tonal notes.
- **Works poorly on** speech, full songs, dense rooms, and long clips.
- **Rights still apply.** Reversing someone else's recording does not make it yours.

---

## Connect to Coding Agents (MCP + Skill + Multi-Agent Ready)

### One-Line Agent Skill Install

```bash
npx skills add mazen320/sona
```

Installs [`skills/sona/SKILL.md`](skills/sona/SKILL.md) so **Claude Code**, **Codex**, and **Cursor** know how to design cohesive Sonic Design Systems, verify renders with QA/spectrograms, compile Sound Machines via `sona fit`, and wire `sona pack` bindings straight into games or web apps.

### MCP Server (`sona mcp`)

Works with **Cursor**, **Claude Code**, **Codex**, **Orca**, **OpenCode**, and any stdio MCP client (also pre-configured in [`.mcp.json`](.mcp.json)):

```json
{
  "mcpServers": {
    "sona": {
      "command": "sona",
      "args": ["mcp"]
    }
  }
}
```

Exposed MCP tools:
- `sona_render` — compiles `.sona` code or preset (with optional `vars` param overrides) → writes WAV/PNG + returns acoustic QA JSON **and inline base64 PNG spectrogram**
- `sona_fit_machine` — **Sound Machine compiler**: fits soft/hard strike WAV takes into a `<25`-line editable physical `.sona` script (`force`/`damping`/`size`/`room`) + returns preview QA
- `sona_reverse` — **experimental Audio → Code**: approximates a short WAV as editable `.sona` code + returns a similarity score and an inline split-screen Reference vs Reconstructed PNG
- `sona_inspect` — analyzes any WAV file on disk + optional visual proof PNG
- `sona_judge` — critiques `code`, `preset` or `wav_path` with optional `role`, `ref` and `taste` paths
- `sona_compare` — compares a candidate WAV or inline `.sona` script against a reference WAV/preset (similarity score, loudness/brightness deltas, and DSP tuning hints)
- `sona_presets` — lists all 28 presets or returns full `.sona` source
- `sona_validate` — fast syntax + semantic dry-run validation
- `sona_dsl_reference` — concise language & mastering cheat sheet

Also ships with [`skills/sona/SKILL.md`](skills/sona/SKILL.md), [`SKILL.md`](SKILL.md), [`AGENTS.md`](AGENTS.md), and [`CLAUDE.md`](CLAUDE.md).

---

## The `.sona` Language

```sona
# TB-303 Acid + Sidechained Kick Groove (live param knobs!)
duration 4b
bpm 136
seed 909

param acid_cutoff = 780Hz (180Hz..2800Hz)
param acid_res = 0.68 (0.2..0.85)

let kick_4bar = repeat(16, 1b, kick(168Hz, 42Hz, 128ms, punch=0.92) |> trim(0s, 200ms) |> drive(1.75))
let acid = seq(
  "F2 F2! ~G#2 F2  ~C3! F2 F#2! ~F2  F2 D#2! ~F2 G#2  ~C3! . F#2! F2",
  step=0.25b, synth="acid", cutoff=acid_cutoff, res=acid_res, env_mod=2800Hz, swing=0.12
)
  |> eq(low=-2dB, mid=2.5dB, high=1.5dB)
  |> sidechain(kick_4bar, threshold=-24dB, ratio=8, attack=2ms, release=105ms)

mix(kick_4bar, acid)
  |> reverb(room=0.45, damp=0.45, mix=0.2)
  |> normalize(-14LUFS)
  |> limit(-1.5dB)
```

### Waveguides and gated layers

`pipe()` (alias `waveguide()`) sends a jet pulse and filtered breath through an open bore. A phase-matched fractional delay tunes the fundamental. `breath`, `jet` and `bright` range from 0 to 1. `vibrato` sets depth in cents (0–60); `decay` sets nominal time to fall 40 dB, subject to bore losses and a feedback cap of 0.9985.

```sona
duration 1.2s
seed 5
pipe(D4, breath=0.15, jet=0.62, bright=0.7, vibrato=9, decay=2s)
  |> normalize(-14LUFS) |> limit(-1.2dB)
```

`modes(900Hz, ratios="1,2.3", glide=0.25, glide_time=180ms, glide_curve=exp, gate=200ms, release=15ms)` sweeps at constant octaves/second, holds the final pitch, then fades smoothly to silence at 215 ms. The default glide still settles asymptotically. `gate` is measured from layer start, including any `onset` delay. `voice()` and `texture()` accept the same optional gate and release.

For sharp attacks, `normalize(-14LUFS, ceiling=-1.2dB)` caps static gain before the lookahead limiter. This preserves dynamics even when reaching the full loudness target would require compression.

### Built-in DSP Inventory

| Category | Primitives |
|---|---|
| **Oscillators & Noise** | `sine`, `saw` (PolyBLEP), `square`/`pulse` (DC-compensated PolyBLEP), `tri` — **all support `ramp`/`arc`/`lfo` pitch curves**; `supersaw` (7-voice stereo detuned stack), `sub` (punchy analog sub), `noise(white\|pink\|brown)` |
| **Physical, Synth & SMS** | `modes` / `resonator` (custom inharmonic mode bank, Nyquist-safe, `onset=` + `glide=` pitch bends), `voice` (harmonic formant/vocal synth: pitch knots or curves, moving formants or vowels, `breath`), `texture` (multi-band sculpted noise for Foley/ambience), `modal` (`wood`/`glass`/`ceramic`/`metal`/`marimba`/`stone`), `pluck` (Karplus-Strong), `fm` (supports pitch curves), `chirp` (exp/lin), `bell`, `pad` (stereo chord stack), `partials` (40-partial SMS), `residual` |
| **Percussion & Foley** | `kick`, `snare` (band-limited wires), `hat` (PolyBLEP TR-808 6-osc metallic cluster) |
| **Sequencing & Groove** | `seq` (`acid` TB-303 w/ `~` slide & `!` accent, `supersaw`, `sub`, `pluck`, `saw`, `fm`, `bell`, or custom pitched `voice=my_sound`), `pattern` (velocity grid `X/x/o/g`), `swing`, `humanize`, `mix`, `at`, `repeat`, `stereo` |
| **Modulation Curves** | `ramp(start, end)`, `arc(start, peak, end, pos)`, `lfo(rate, min, max, shape)` |
| **Sculpting & Dynamics** | `transient` (attack/sustain shaper), `formant` (3-band resonant filter), `comb` (damped metallic stereo resonator), `eq` (3-band RBJ parametric), `lpf`/`hpf`/`bpf`/`notch` (ZDF SVF), `ladder` (2× oversampled 4-pole Moog), `compress`, `sidechain`/`duck`, `seamless`, `drive`, `bitcrush`, `normalize` (ITU-R BS.1770 LUFS), `limit` (5 ms lookahead brickwall) |
| **Space & Width** | `reverb` (2-stage allpass diffuser + 4-ch Hadamard FDN), `delay` (stereo/ping-pong), `chorus`, `haas` (psychoacoustic widener), `tremolo`, `pan`, `width`, `reverse`, `trim` (2 ms de-click), `loop` |

Run `sona docs` for the complete DSL reference.

---

## Benchmarks (Release Build)

Render time only (no file writing), median of 5 runs on one Windows 11 x86_64 desktop at 44.1 kHz stereo. Your numbers will differ.

| Asset | Duration | Render Time | Real-Time Factor |
|---|---:|---:|---:|
| `sfx-ui-taptic` | 0.42 s | 4.9 ms | 86× |
| `sfx-kill-confirm` | 1.55 s | 20.0 ms | 77× |
| `sfx-railgun-shot` | 1.49 s | 16.9 ms | 88× |
| `sfx-cinematic-braam` | 3.40 s | 74.8 ms | 45× |
| `music-berlin-techno` (full 36-bar song) | 61.76 s | 753 ms | 82× |

---

## Architecture

```text
src/
├── dsp/
│   ├── mod.rs         # Stereo AudioBuffer, ModCurve (ramp/arc/lfo), note/chord parser, RNG
│   ├── generators.rs  # PolyBLEP oscs, supersaw, sub, TB-303 acid, FM, pluck, modal, drums, SMS partials
│   ├── shaped.rs      # voice() & texture(): forward half of the DDSP bank (shared knot maths)
│   ├── effects.rs     # ZDF SVF, Moog Ladder, 3-band EQ, transient, formant, comb, haas, sidechain, FDN reverb, 5ms lookahead limiter
│   └── fft.rs         # Radix-2 Cooley-Tukey FFT & STFT frames
├── dsl/               # Lexer, depth-guarded parser, param directives, memory-bounded evaluator
├── analysis.rs        # ITU-R BS.1770 LUFS, 6-band FFT, 32x40 2D STFT + Bark perceptual comparison & QA verdict
├── judge.rs + judge/  # Listening cues, role priors, reference packs and blind taste learning
├── decompile/         # Psychoacoustic scorer (3-res STFT + Bark masking + onset flux), CMA-ES Audio Decompiler (`--mode smart`) & DDSP bank decompiler (`--mode bank`)
├── ddsp/              # Pure-Rust differentiable DSP: spectral-loss adjoints, Recipe twin, 128-param modes/glides/voice/texture bank
├── machine.rs         # Multi-take physical Sound Machine fitter (`sona fit` -> <25-line .sona)
├── reverse.rs         # Audio -> Code (multi-layer Smart Decompiler, Hi-Fi SMS & fast Synth modes)
├── pack.rs            # QA-gated sound pack compiler + TypeScript, Godot 4 & Unity C# codegen
├── png.rs             # Pure-Rust compressed PNG + Inferno spectrogram & split-screen compare HUD
├── wav.rs             # Overflow-safe PCM16, Float32, Float64 & WAVE_FORMAT_EXTENSIBLE codec
├── presets.rs         # 28 curated SFX, UI, Game, Music & Ambient .sona presets
├── mcp.rs             # JSON-RPC 2.0 MCP stdio server (9 tools + inline PNG proofs)
└── studio_server.rs   # Pure-Rust HTTP server + embedded studio/index.html
crates/sona-wasm/      # Zero-dep WebAssembly target (web/index.html + web/demo.html)
```

---

## Contributing

Contributions are super welcome — **no Rust required** to submit new `.sona` sound effects or music tracks!
- Read [`CONTRIBUTING.md`](CONTRIBUTING.md) to submit a preset or pure-Rust DSP module.
- Read [`AGENTS.md`](AGENTS.md) for the active roadmap & AI-agent workflow.
- Open a **Sound Challenge** or **Preset Submission** issue to share sounds!

## License

MIT — see [`LICENSE`](LICENSE).
