# sona

**A 572 KB pure-Rust procedural audio, SFX & music synthesis engine built for AI agents.**

Zero external crates. Zero Python. Zero ffmpeg. Zero GPU. Zero cloud APIs.  
Write a few lines of Unix-pipe `.sona` audio code and render studio-mastered stereo WAVs in milliseconds — complete with **ITU-R BS.1770 LUFS loudness telemetry**, **automated QA verdicts**, and **pure-Rust spectrogram + waveform PNG visual proofs** so coding agents can *see* and iterate on their own sound design.

Ships as a single **572 KB** safe-Rust binary (`#![forbid(unsafe_code)]`) with **CLI**, **MCP server**, **Agent Skill (`SKILL.md`)**, an **embedded interactive Web Studio**, and a **227 KB zero-dependency WebAssembly build (`web/sona.wasm`)** for zero-install browser playgrounds.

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
# Binary: target/release/sona (~572 KB stripped)
```

### Render a preset or custom `.sona` script

```bash
# List all 16 built-in studio presets (UI, Game/Foley, Music, Ambient)
sona presets

# Render a UI confirmation chime + spectrogram visual proof + QA JSON
sona render --preset ui-confirm -o confirm.wav --png confirm.png --json

# Render inline .sona code
sona render -e 'bell(E6) |> reverb(room=0.45, mix=0.28) |> normalize(-14LUFS) |> limit(-1dB)' -o chime.wav

# Batch-compile a folder of .sona assets for a game/app build pipeline (writes manifest.json)
sona batch ./examples -o ./dist-audio --png

# Inspect any existing WAV file on disk
sona inspect ./confirm.wav --png inspect.png --json
```

### Launch the Embedded Interactive Web Studio

```bash
sona studio --port 4410
# Open http://127.0.0.1:4410/
```

No Node, npm, or build step required — the entire dark studio UI (16 presets, live `.sona` editor, scrubbable stereo waveform, real-time Web Audio FFT analyzer, acoustic QA telemetry, and one-click WAV/PNG export) is embedded directly inside the single binary.

### Zero-Install WebAssembly Playground (227 KB, 100% Client-Side)

The entire `sona` engine (DSL compiler, DSP, LUFS QA, WAV, and PNG spectrogram renderer) also compiles to **`web/sona.wasm` (227 KB, zero crates, zero `wasm-bindgen`)** with URL-shareable patches (`#patch=...`) and ready-to-enable GitHub Pages CI (`.github/workflows/pages.yml`):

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
- `sona_render` — compiles `.sona` code or preset -> writes WAV/PNG + returns acoustic QA JSON **and inline base64 PNG spectrogram**
- `sona_inspect` — analyzes any WAV file on disk + optional visual proof PNG
- `sona_presets` — lists all 16 presets or returns full `.sona` source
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
| **Physical & Synth Voices** | `modal` (physical resonator: `wood`/`glass`/`ceramic`/`metal`/`marimba`/`stone`), `pluck` (Karplus-Strong), `fm` (decaying phase-mod), `chirp` (exp/lin sweep), `bell`, `pad` (stereo chord supersaw) |
| **Percussion & Foley** | `kick`, `snare`, `hat` (TR-808 6-osc metallic cluster) |
| **Modulation Curves** | `ramp(start, end)`, `arc(start, peak, end, pos)`, `lfo(rate, min, max, shape)` — modulate filter cutoffs live |
| **Sequencing & Composition** | `seq` (melody/chord step sequencer), `pattern` (velocity grid `X/x/o/g`), `mix`, `at`, `repeat`, `stereo`, ring-mod (`a * b`) |
| **Filters & Dynamics** | `lpf`/`hpf`/`bpf`/`notch` (Zero-Delay-Feedback SVF), `ladder` (2× oversampled 4-pole Moog), `env` (ADSR), `fade`, `compress` (studio bus compressor), `seamless` (equal-power loop crossfade), `drive`, `bitcrush`, `normalize` (ITU-R BS.1770 LUFS & peak), `limit` (brickwall true-peak) |
| **Space & Modulation** | `reverb` (4-ch Hadamard FDN stereo), `delay` (stereo/ping-pong), `chorus` (quadrature LFO), `tremolo`, `pan`, `width`, `reverse`, `trim`, `loop` |

Run `sona docs` for the complete DSL reference.

---

## Benchmarks (Release Build, Single Thread)

Measured on Windows 11 (x86_64, `rustc 1.94.1`, 44.1 kHz stereo):

| Asset | Duration | Render Time | Real-Time Factor | Binary Size |
|---|---:|---:|---:|---:|
| `ui-confirm` | 0.97 s | **6.4 ms** | **151×** | **572 KB** |
| `music-arp-synth` | 2.35 s | **17.9 ms** | **131×** | **572 KB** |
| `examples/sci_fi_portal.sona` | 2.80 s | **33.6 ms** | **83×** | **572 KB** |
| Full 4-track `examples/` batch + 4 PNGs | 12.71 s | **263.2 ms** | **48×** | **572 KB** |

---

## Architecture

```text
src/
├── dsp/
│   ├── mod.rs         # Stereo AudioBuffer, note/chord parser, SplitMix64/XorShift64* RNG
│   ├── generators.rs  # PolyBLEP oscillators, FM, Karplus-Strong, drums, pads
│   ├── effects.rs     # ADSR, ZDF SVF, Moog Ladder, Hadamard FDN reverb, LUFS, limiter
│   └── fft.rs         # Radix-2 Cooley-Tukey FFT & STFT magnitude frames
├── dsl/
│   ├── lexer.rs       # Unit-aware tokenizer (Hz, kHz, ms, s, dB, LUFS, beats, notes)
│   ├── parser.rs      # Recursive-descent parser with pipe |> & let bindings
│   └── eval.rs        # AST evaluator -> AudioBuffer
├── analysis.rs        # Acoustic telemetry, onset detection & automated QA verdict
├── png.rs             # Pure-Rust compressed PNG + Inferno spectrogram & waveform HUD
├── wav.rs             # 16-bit PCM & 32-bit float WAV encoder/decoder
├── json.rs            # RFC 8259 JSON parser/serializer + Base64
├── presets.rs         # 16 curated UI, Game, Music & Ambient .sona presets
├── mcp.rs             # JSON-RPC 2.0 MCP stdio server (inline PNG visual proofs)
└── studio_server.rs   # Pure-Rust HTTP server + embedded studio/index.html
```

---

## License

MIT — see [`LICENSE`](LICENSE).
