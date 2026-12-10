# sona

**A ~600 KB pure-Rust bidirectional procedural audio, SFX & synth engine built for AI agents — Code → Audio AND Audio → Code.**

[![Live WASM Studio](https://img.shields.io/badge/Try_Live-WASM_Studio-38e0c4?style=for-the-badge)](https://mazen320.github.io/sona/)
[![Zero-Asset Demo](https://img.shields.io/badge/Play_Live-0KB_Audio_Arcade-a86cff?style=for-the-badge)](https://mazen320.github.io/sona/demo.html)
[![Zero Deps](https://img.shields.io/badge/Rust_Deps-0_Crates-f5b642?style=for-the-badge)](#architecture)
[![Safe Rust](https://img.shields.io/badge/unsafe-forbidden-38e0c4?style=for-the-badge)](#architecture)

Zero external crates. Zero Python. Zero ffmpeg. Zero GPU. Zero neural networks.  
Write a few lines of Unix-pipe `.sona` code to synthesize **procedural game SFX, UI sounds, and synth loops** in milliseconds — **or drop ANY `.wav` file into `sona reverse`** to reverse-engineer it back into **editable, parameterized `.sona` code** in ~35 ms (100×–500× smaller than WAV, up to **97.5% 2D STFT match**).

Ships as a single safe-Rust binary (`#![forbid(unsafe_code)]`) with **CLI**, **MCP server (7 tools)**, **Agent Skill (`SKILL.md`)**, **28 built-in presets**, an **embedded interactive Web Studio**, a **372 KB zero-dependency WebAssembly build (`web/sona.wasm`)**, and a **Zero-Asset Playable Browser Arcade (`web/demo.html`)** with 0 KB of audio files.

![sona Reverse Synthesis Proof: Windows tada.wav (285 KB) -> Hi-Fi SMS 40-partial .sona script (95.3% 2D STFT match in 35 ms, 106x smaller)](docs/reverse_tada_proof.png)

| Layered Cinematic Braam (`75 ms`, `0` clip) | Sci-Fi Railgun (`17 ms`, `0` clip) |
|---|---|
| ![Layered Cinematic Braam spectrogram](docs/sfx_cinematic_braam.png) | ![Sci-Fi Railgun spectrogram](docs/sfx_railgun_shot.png) |

| Full 62s 136 BPM Acid Techno (`744 ms`, `83×` real-time) | Interactive Web Studio (`sona studio` + Live WASM) |
|---|---|
| ![Berlin Warehouse Acid Techno proof](docs/berlin_warehouse_proof.png) | ![sona Web Studio](docs/studio_preview.png) |

---

## Why sona?

Coding agents can build entire apps, games, and videos — yet audio is still a blind spot:
- Generative audio models require 6–12 GB weights + GPUs and are non-deterministic.
- Headless DAWs / ffmpeg scripts are fragile and bloated.
- Even when an agent writes raw DSP, it has **no ears** to catch clipping, mud, or silence.

**`sona` solves both halves:**
1. **Studio-grade pure-Rust DSP DSL (`.sona`)**: PolyBLEP oscillators, **JP-8000 `supersaw`**, **TB-303 `acid` sequencer with `~` glide & `!` accents**, FM, Karplus-Strong pluck, physical `modal` resonators, TR-808/909 drums, **`transient` shaper**, **3-band `formant` filter**, **damped stereo `comb` resonator**, **3-band parametric `eq`**, **2× oversampled Moog `ladder`**, **`sidechain` ducking**, **`swing`/`humanize` groove**, **custom pitched `seq(voice=...)`**, **allpass-diffused Hadamard FDN stereo `reverb`**, **ITU-R BS.1770 LUFS normalization**, and a **5 ms lookahead brickwall mastering limiter**.
2. **Acoustic Self-Verification ("Eyes for Audio")**: every render outputs structured JSON telemetry (`integrated_lufs`, `peak_dbfs`, `clipping_samples`, `spectral_centroid_hz`, 6-band energy, onset times, stereo correlation, `verdict: pass|warn|fail`) plus a **1120×580 Inferno spectrogram PNG** returned inline over MCP so multimodal agents can inspect transients, balance, and tails directly.

---

## Quick Start

### Build from source (compiles offline in ~6s, zero crate downloads)

```bash
cargo build --release
# Binary: target/release/sona (~600 KB stripped)
```

### Render, Reverse, Mutate, Pack & Watch

```bash
# List all 28 built-in presets (SFX, UI, Game/Foley, Music, Ambient)
sona presets

# Render a layered SFX or full track + visual proof PNG + QA JSON
sona render --preset sfx-cinematic-braam -o braam.wav --png braam.png --json
sona render --preset music-berlin-techno -o techno.wav --png techno.png --json

# REVERSE SYNTHESIS (Audio -> Editable Code!):
#   --mode hifi  (default): 40-partial Spectral Modeling Synthesis (90-97.5% 2D STFT match in ~20-50 ms)
#   --mode synth          : compact classic synth patch (bell, modal, chirp, kick, chord)
sona reverse tada.wav --mode hifi -o tada.sona --png proof.png
sona reverse notify.wav --mode synth -o notify.sona --png proof_synth.png

# MUTATE SOUND DNA: sweep live `param` knobs & seeds into QA-verified variations
sona mutate notify.sona --count 8 -o ./variations/

# Override live `param` knobs directly from CLI
sona render examples/berlin_warehouse.sona --var acid_cutoff=1400Hz --var acid_res=0.75 -o custom.wav

# Compare any two WAVs (2D STFT spectral + envelope match % + diff PNG + DSP tuning hints)
sona compare reference.wav candidate.wav --png diff.png --json

# QA-gated game asset pack + TypeScript, Godot 4 GDScript & Unity C# typed bindings
sona pack ./examples -o ./dist-audio --ts ./src/audio.ts --gd ./audio_pack.gd --cs ./SonaAudioPack.cs --strict

# Live hot-reload watcher (recompiles modified .sona files & regenerates bindings on save)
sona watch ./examples -o ./dist-audio --cs ./Assets/Scripts/SonaAudioPack.cs
```

### Launch the Embedded Interactive Web Studio

```bash
sona studio --port 4410
# Open http://127.0.0.1:4410/
```

Includes all **28 presets**, drag-and-drop **WAV → `.sona` Reverse Synthesis**, auto-generated **Live `param` Macro Sliders**, scrubbable stereo waveform, real-time Web Audio FFT analyzer, ear-safe master `VOL`, acoustic QA HUD, and 1-click WAV/PNG export — embedded inside the single binary.

### Zero-Install WebAssembly Studio & 0 KB Audio Demo

Try it directly in your browser (100% client-side, zero servers):
- **Live WASM Studio**: https://mazen320.github.io/sona/
- **Zero-Asset Arcade & Foley Demo**: https://mazen320.github.io/sona/demo.html

```js
import { loadSona } from './web/sona-wasm.js';

const sona = await loadSona('./web/sona.wasm');
const out = sona.render({
  code: 'bell(E6) |> reverb(room=0.5, mix=0.3) |> normalize(-14LUFS) |> limit(-1.2dB)',
  sample_rate: 44100,
  seed: 42,
});
console.log(out.analysis.verdict, out.analysis.integrated_lufs); // "pass", -14
```

---

## Connect to Coding Agents (MCP + Skill + Multi-Agent Ready)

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
- `sona_reverse` — **Audio → Code**: reverse-engineers any WAV file on disk into editable, parameterized `.sona` code + returns match %, compression ratio, and an inline split-screen Reference vs Reconstructed PNG
- `sona_inspect` — analyzes any WAV file on disk + optional visual proof PNG
- `sona_compare` — compares a candidate WAV or inline `.sona` script against a reference WAV/preset (2D STFT + envelope match %, deltas, and DSP tuning hints)
- `sona_presets` — lists all 28 presets or returns full `.sona` source
- `sona_validate` — fast syntax + semantic dry-run validation
- `sona_dsl_reference` — concise language & mastering cheat sheet

Also ships with [`SKILL.md`](SKILL.md), [`AGENTS.md`](AGENTS.md), and [`CLAUDE.md`](CLAUDE.md).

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

### Built-in DSP Inventory (`v0.6.0` — 100% Pure Safe Rust)

| Category | Primitives |
|---|---|
| **Oscillators & Noise** | `sine`, `saw` (PolyBLEP), `supersaw` (7-voice stereo detuned stack), `sub` (punchy analog sub), `square`/`pulse` (DC-compensated PolyBLEP), `tri`, `noise(white\|pink\|brown)` |
| **Physical, Synth & SMS** | `modal` (`wood`/`glass`/`ceramic`/`metal`/`marimba`/`stone`), `pluck` (Karplus-Strong), `fm`, `chirp` (exp/lin), `bell`, `pad` (stereo chord stack), `partials` (40-partial SMS), `residual` |
| **Percussion & Foley** | `kick`, `snare` (band-limited wires), `hat` (PolyBLEP TR-808 6-osc metallic cluster) |
| **Sequencing & Groove** | `seq` (`acid` TB-303 w/ `~` slide & `!` accent, `supersaw`, `sub`, `pluck`, `saw`, `fm`, `bell`, or custom pitched `voice=my_sound`), `pattern` (velocity grid `X/x/o/g`), `swing`, `humanize`, `mix`, `at`, `repeat`, `stereo` |
| **Modulation Curves** | `ramp(start, end)`, `arc(start, peak, end, pos)`, `lfo(rate, min, max, shape)` |
| **Sculpting & Dynamics** | `transient` (attack/sustain shaper), `formant` (3-band resonant filter), `comb` (damped metallic stereo resonator), `eq` (3-band RBJ parametric), `lpf`/`hpf`/`bpf`/`notch` (ZDF SVF), `ladder` (2× oversampled 4-pole Moog), `compress`, `sidechain`/`duck`, `seamless`, `drive`, `bitcrush`, `normalize` (ITU-R BS.1770 LUFS), `limit` (5 ms lookahead brickwall) |
| **Space & Width** | `reverb` (2-stage allpass diffuser + 4-ch Hadamard FDN), `delay` (stereo/ping-pong), `chorus`, `haas` (psychoacoustic widener), `tremolo`, `pan`, `width`, `reverse`, `trim` (2 ms de-click), `loop` |

Run `sona docs` for the complete DSL reference.

---

## Benchmarks (Release Build, Single Thread)

Measured on Windows 11 (x86_64, 44.1 kHz stereo):

| Asset | Duration | Render Time | Real-Time Factor |
|---|---:|---:|---:|
| `sfx-ui-taptic` | 0.55 s | **4.9 ms** | **112×** |
| `sfx-kill-confirm` | 0.85 s | **10.3 ms** | **82×** |
| `sfx-railgun-shot` | 1.60 s | **16.7 ms** | **96×** |
| `sfx-cinematic-braam` | 3.40 s | **75.3 ms** | **45×** |
| `music-berlin-techno` (full 36-bar song) | 61.76 s | **744.4 ms** | **83×** |
| `sona reverse tada.wav --mode hifi` | 1.61 s | **34.8 ms** | **95.3% STFT match** |

---

## Architecture

```text
src/
├── dsp/
│   ├── mod.rs         # Stereo AudioBuffer, ModCurve (ramp/arc/lfo), note/chord parser, RNG
│   ├── generators.rs  # PolyBLEP oscs, supersaw, sub, TB-303 acid, FM, pluck, modal, drums, SMS partials
│   ├── effects.rs     # ZDF SVF, Moog Ladder, 3-band EQ, transient, formant, comb, haas, sidechain, FDN reverb, 5ms lookahead limiter
│   └── fft.rs         # Radix-2 Cooley-Tukey FFT & STFT frames
├── dsl/               # Lexer, depth-guarded parser, param directives, memory-bounded evaluator
├── analysis.rs        # ITU-R BS.1770 LUFS, 6-band FFT, 16x24 2D STFT comparison & QA verdict
├── reverse.rs         # Bidirectional Audio -> Code (40-partial SMS Hi-Fi + compact Synth modes)
├── pack.rs            # QA-gated sound pack compiler + TypeScript, Godot 4 & Unity C# codegen
├── png.rs             # Pure-Rust compressed PNG + Inferno spectrogram & split-screen compare HUD
├── wav.rs             # Overflow-safe PCM16, Float32, Float64 & WAVE_FORMAT_EXTENSIBLE codec
├── presets.rs         # 28 curated SFX, UI, Game, Music & Ambient .sona presets
├── mcp.rs             # JSON-RPC 2.0 MCP stdio server (7 tools + inline PNG proofs)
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
