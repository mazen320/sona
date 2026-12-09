# sona

**A 539 KB pure-Rust bidirectional procedural audio engine built for AI agents — Code → Audio AND Audio → Code.**

Zero external crates. Zero Python. Zero ffmpeg. Zero GPU. Zero neural networks.  
Write a few lines of Unix-pipe `.sona` audio code and render studio-mastered stereo WAVs in milliseconds — **or drop ANY real-world `.wav` file into `sona reverse`** and watch it reverse-engineer the sound back into **~400 bytes of editable, parameterized `.sona` code** in under 500 ms (500× smaller than WAV, with up to **97.6% perceptual match** and a split-screen spectrogram diff proof!).

Ships as a single **539 KB** safe-Rust binary (`#![forbid(unsafe_code)]`) with **CLI**, **MCP server (7 tools)**, **Agent Skill (`SKILL.md`)**, an **embedded interactive Web Studio**, a **283 KB zero-dependency WebAssembly build (`web/sona.wasm`)** with drag-and-drop WAV→Code & auto-generated live synth macro sliders, and a **Zero-Asset Playable Browser Demo (`web/demo.html`)** with 0 KB of audio files.

![sona Reverse Synthesis Proof: Windows tada.wav (285 KB) -> Hi-Fi SMS 40-partial .sona script (95.3% 2D STFT match in 35 ms, 106x smaller)](docs/reverse_tada_proof.png)

![sona Web Studio](docs/studio_preview.png)

---

## Why sona?

Coding agents build entire web apps, games, prototypes, and video pipelines — yet audio is still a blind spot:
- Generative audio models need 6–12 GB weights + GPUs and are non-deterministic.
- Headless DAWs / ffmpeg scripts are fragile and bloated.
- Even when an agent writes raw DSP, it has **no ears** to tell whether the result clipped, sounded muddy, or rendered silent.

**`sona` fixes both halves of the problem:**
1. **Declarative pipe-based audio DSL (`.sona`)** with real DSP built from first principles: anti-aliased PolyBLEP oscillators, FM, Karplus-Strong physical modeling, TR-808 metallic hats, stereo chord pads, melodic & drum step sequencers, Zero-Delay-Feedback SVF & 2× oversampled Moog ladder filters, 4-channel Hadamard FDN stereo reverb, ping-pong delay, K-weighted LUFS normalization, and brickwall true-peak limiting.
2. **Acoustic Self-Verification ("Eyes for Audio")**: every render outputs structured JSON telemetry (`integrated_lufs`, `peak_dbfs`, `clipping_samples`, `spectral_centroid_hz`, 6-band energy, onset times, stereo correlation, `verdict: pass|warn|fail`) plus a **1120×580 visual proof PNG** returned inline over MCP so multimodal agents can inspect transients, harmonic balance, and decay tails directly.

| Pure-Rust Proof: `music-arp-synth` (17.9 ms) | Pure-Rust Proof: `sci_fi_portal.sona` (33.6 ms) |
|---|---|
| ![music-arp-synth spectrogram](docs/proof_music_arp.png) | ![sci-fi portal spectrogram](docs/proof_sci_fi_portal.png) |

---

## Quick Start

### Build from source (compiles offline in ~6s, zero crate downloads)

```bash
cargo build --release
# Binary: target/release/sona (~495 KB stripped)
```

### Render, Reverse-Synthesize, Mutate, Compare & Pack `.sona` Assets

```bash
# List all 20 built-in studio presets (UI, Game/Foley, Music, Ambient)
sona presets

# Render a UI confirmation chime + spectrogram visual proof + QA JSON
sona render --preset ui-confirm -o confirm.wav --png confirm.png --json

# REVERSE SYNTHESIS (Audio -> Code!):
#   --mode hifi  (default): 40-partial Spectral Modeling Synthesis (90-97.5% 2D STFT match in ~20-50 ms, pitch/time decoupled!)
#   --mode synth          : ultra-compact ~400B classic synth patch (bell, modal, chirp, kick, harmonic-chord)
sona reverse tada.wav --mode hifi -o tada.sona --png proof.png
sona reverse notify.wav --mode synth -o notify.sona --png proof_synth.png

# MUTATE SOUND DNA: sweep `param` sliders & seeds to generate 8 distinct, QA-verified variations
sona mutate notify.sona --count 8 -o ./variations/

# Override live `param` knobs directly from CLI
sona render notify.sona --var start_hz=1400Hz --var space=0.45 -o custom.wav

# Compare any two WAVs (perceptual spectral + envelope similarity + split-screen diff PNG + DSP hints)
sona compare reference.wav candidate.wav --png diff.png --json

# QA-gated asset pack build + zero-dep TypeScript, Godot 4 GDScript & Unity C# bindings
sona pack ./examples -o ./dist-audio --ts ./src/audio.ts --gd ./audio_pack.gd --cs ./SonaAudioPack.cs --strict

# Live hot-reload asset watcher (recompiles modified .sona files & regenerates bindings on save)
sona watch ./examples -o ./dist-audio --ts ./src/audio.ts --cs ./Assets/Scripts/SonaAudioPack.cs

# Inspect any existing WAV file on disk
sona inspect ./confirm.wav --png inspect.png --json
```

### Launch the Embedded Interactive Web Studio

```bash
sona studio --port 4410
# Open http://127.0.0.1:4410/
```

No Node, npm, or build step required — the entire dark studio UI (20 presets, live `.sona` editor, scrubbable stereo waveform, real-time Web Audio FFT analyzer, acoustic QA telemetry, and one-click WAV/PNG export) is embedded directly inside the single binary.

### Zero-Install WebAssembly Playground & Zero-Asset Demo (247 KB, 100% Client-Side)

The entire `sona` engine (DSL compiler, DSP, LUFS QA, WAV, and PNG spectrogram renderer) also compiles to **`web/sona.wasm` (247 KB, zero crates, zero `wasm-bindgen`)** with URL-shareable patches (`#patch=...`), a playable **Zero-Asset Arcade & Physical Foley Showcase (`web/demo.html` — 0 KB audio files)**, and GitHub Pages + cross-platform CI/Release workflows:

```bash
# Build web/sona.wasm
./scripts/build-wasm.sh        # or .\scripts\build-wasm.ps1 on Windows

# Use directly in any browser app (no bundler required)
```

```js
import { loadSona } from './web/sona-wasm.js';

const sona = await loadSona('./web/sona.wasm');
const out = sona.render({
  code: 'bell(E6) |> reverb(room=0.5, mix=0.3) |> normalize(-14LUFS) |> limit(-1dB)',
  sample_rate: 44100,
  seed: 42,
});
console.log(out.analysis.verdict, out.analysis.integrated_lufs); // "pass", -14
```

---

## Connect to Coding Agents (MCP + Skill)

### MCP Server (`sona mcp`)

Works with **Cursor**, **Claude Code**, **Codex**, **OpenCode**, and any MCP client over stdio:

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
- `sona_render` — compiles `.sona` code or preset (with optional `vars` param overrides) -> writes WAV/PNG + returns acoustic QA JSON **and inline base64 PNG spectrogram**
- `sona_reverse` — **Audio → Code**: reverse-engineers any WAV file on disk into editable, parameterized `.sona` code + returns match %, compression ratio, and an inline split-screen Reference vs Reconstructed PNG
- `sona_inspect` — analyzes any WAV file on disk + optional visual proof PNG
- `sona_compare` — compares a candidate WAV or inline `.sona` script against a reference WAV/preset (spectral + envelope match %, deltas, and DSP tuning hints)
- `sona_presets` — lists all 20 presets or returns full `.sona` source
- `sona_validate` — fast syntax + semantic dry-run validation
- `sona_dsl_reference` — concise language & mastering cheat sheet

Also ships with [`SKILL.md`](SKILL.md) following the open Agent Skills standard.

---

## The `.sona` Language

```sona
# Crisp modern UI confirmation chime
duration 0.9s
seed 42

let root  = bell(C6, decay=260ms) |> gain(-3dB)
let fifth = at(65ms, bell(G6, decay=340ms) |> gain(-4dB))
let tick  = noise(white)
  |> bpf(3400Hz, q=3.2)
  |> env(attack=1ms, decay=14ms, sustain=0.0)
  |> gain(-14dB)

mix(root, fifth, tick)
  |> reverb(room=0.35, damp=0.45, mix=0.22)
  |> normalize(-14LUFS)
  |> limit(-1dB)
```

### Built-in DSP Inventory (100% Pure Safe Rust)

| Category | Primitives |
|---|---|
| **Oscillators & Noise** | `sine`, `saw` (PolyBLEP), `square`/`pulse` (DC-compensated PolyBLEP), `tri`, `noise(white\|pink\|brown)` |
| **Physical & Synth Voices** | `modal` (physical resonator: `wood`/`glass`/`ceramic`/`metal`/`marimba`/`stone`), `pluck` (Karplus-Strong), `fm` (decaying phase-mod), `chirp` (exp/lin sweep), `bell`, `pad` (stereo chord supersaw), `partials` (40-partial Spectral Modeling additive synth), `residual` (stochastic transient/breath noise) |
| **Percussion & Foley** | `kick`, `snare`, `hat` (TR-808 6-osc metallic cluster) |
| **Modulation Curves** | `ramp(start, end)`, `arc(start, peak, end, pos)`, `lfo(rate, min, max, shape)` — modulate filter cutoffs live |
| **Sequencing & Composition** | `seq` (melody/chord step sequencer w/ `swing` & `humanize`), `pattern` (velocity grid `X/x/o/g` w/ `swing` & `humanize`), `mix`, `at`, `repeat`, `stereo`, ring-mod (`a * b`) |
| **Filters & Dynamics** | `lpf`/`hpf`/`bpf`/`notch` (Zero-Delay-Feedback SVF), `ladder` (2× oversampled 4-pole Moog), `env` (ADSR), `fade`, `compress` (studio bus compressor), `sidechain`/`duck` (rhythmic envelope ducker), `seamless` (equal-power loop crossfade), `drive`, `bitcrush`, `normalize` (ITU-R BS.1770 LUFS & peak), `limit` (brickwall true-peak) |
| **Space & Modulation** | `reverb` (4-ch Hadamard FDN stereo), `delay` (stereo/ping-pong), `chorus` (quadrature LFO), `tremolo`, `pan`, `width`, `reverse`, `trim`, `loop` |

Run `sona docs` for the complete DSL reference.

---

## Benchmarks (Release Build, Single Thread)

Measured on Windows 11 (x86_64, `rustc 1.94.1`, 44.1 kHz stereo):

| Asset | Duration | Render Time | Real-Time Factor | Binary Size |
|---|---:|---:|---:|---:|
| `ui-confirm` | 0.97 s | **6.4 ms** | **151×** | **495 KB** |
| `music-arp-synth` | 2.35 s | **17.9 ms** | **131×** | **495 KB** |
| `examples/sci_fi_portal.sona` | 2.80 s | **33.6 ms** | **83×** | **495 KB** |
| `sona pack examples --ts --gd --strict` (4 tracks) | 12.71 s | **241.1 ms** | **53×** | **495 KB** |
| Heavy 30s @ 48 kHz polyphonic stress test | 30.00 s | **582.4 ms** | **51×** | **495 KB** |
| WASM sustained throughput (40 full renders + PNGs) | — | **88.3 ms avg** | — | **247 KB** |

---

## Architecture

```text
src/
├── dsp/
│   ├── mod.rs         # Stereo AudioBuffer, ModCurve (sweep/arc/lfo), note/chord parser, RNG
│   ├── generators.rs  # PolyBLEP oscillators, FM, Karplus-Strong, physical modal resonator, drums, pads
│   ├── effects.rs     # ADSR, ZDF SVF, Moog Ladder, Bus Compressor, Seamless Loop, Hadamard FDN reverb, LUFS
│   └── fft.rs         # Radix-2 Cooley-Tukey FFT & STFT magnitude frames
├── dsl/
│   ├── lexer.rs       # Unit-aware tokenizer (Hz, kHz, ms, s, dB, LUFS, beats, notes)
│   ├── parser.rs      # Depth-guarded recursive-descent parser with pipe |> & let bindings
│   └── eval.rs        # Memory-bounded AST evaluator -> AudioBuffer
├── analysis.rs        # Acoustic telemetry, spectral/envelope comparison & automated QA verdict
├── pack.rs            # QA-gated sound pack compiler + TypeScript & Godot 4 GDScript codegen
├── png.rs             # Pure-Rust compressed PNG + Inferno spectrogram & waveform HUD
├── wav.rs             # Overflow-safe 16-bit PCM & 32-bit float WAV encoder/decoder
├── json.rs            # Depth-guarded RFC 8259 JSON parser/serializer + Base64
├── presets.rs         # 20 curated UI, Game, Music & Ambient .sona presets
├── mcp.rs             # JSON-RPC 2.0 MCP stdio server (6 tools + inline PNG visual proofs)
└── studio_server.rs   # Pure-Rust HTTP server + embedded studio/index.html
crates/sona-wasm/      # Zero-dep 247 KB WebAssembly target (web/index.html + web/demo.html)
```

---

## License

MIT — see [`LICENSE`](LICENSE).
