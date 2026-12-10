---
name: sona
description: Synthesize, inspect, and iterate on procedural sound effects, UI audio, game foley, and music beds locally using the zero-dependency pure-Rust `sona` CLI or MCP server.
---

# sona — Procedural Audio & Sound Design for Coding Agents

Use `sona` whenever a project needs crisp, deterministic, zero-dependency audio assets (UI clicks, chimes, notifications, game SFX, foley, risers, ambient drones, or synth loops) — without Python, ffmpeg, DAWs, or multi-GB GPU audio models.

## Core Loop (Design -> Render -> Inspect -> Iterate)

1. **Start from a preset or write a `.sona` script** using Unix-style pipe syntax (`|>`).
2. **Render + generate visual acoustic proof**:
   - Via MCP: call `sona_render(code=..., output_wav="assets/click.wav", include_proof_image=true)`
   - Via CLI: `sona render patch.sona -o assets/click.wav --png proof.png --json`
3. **Inspect the returned acoustic QA telemetry AND spectrogram PNG**:
   - Confirm `verdict == "pass"` and `clipping_samples == 0`.
   - Check `integrated_lufs` (`-14 LUFS` for UI/music, `-12 LUFS` for punchy SFX, `-16 LUFS` for ambient).
   - Check `spectral_centroid_hz` (low < 600 Hz = warm/sub; 600–2200 Hz = balanced; > 2500 Hz = bright/crisp).
   - Visually inspect the PNG spectrogram to verify attack crispness, decay tail, and harmonic cleanliness.
4. **Always master cleanly**: end every `.sona` patch with `|> normalize(-14LUFS) |> limit(-1dB)`.

## Useful Commands

```bash
# List all 28 built-in studio presets
sona presets

# Compile soft + hard strike recordings into one editable <25-line Sound Machine
sona fit --soft soft_1.wav soft_2.wav --hard hard_1.wav hard_2.wav --name metal_bowl -o bowl.sona --json

# Render a preset directly to WAV + visual proof PNG + JSON report
sona render --preset ui-confirm -o public/sfx/confirm.wav --png /tmp/confirm.png --json

# Render inline .sona code (with optional live param overrides)
sona render -e 'bell(E6) |> reverb(room=0.4, mix=0.25) |> normalize(-14LUFS) |> limit(-1dB)' -o chime.wav
sona render patch.sona --var pitch=520Hz --var space=0.4 -o custom.wav

# Experimental: reverse-synthesize a short WAV (<= 12s) into editable .sona code
sona reverse reference.wav --mode hifi -o sound.sona --png proof.png
sona reverse reference.wav --mode synth -o compact.sona --png proof_synth.png

# Generate a QA-verified variation pack from param sliders
sona mutate sound.sona --count 8 -o ./variations/

# QA-gated game/app asset pack with TypeScript, Godot 4 GDScript, and Unity C# bindings
sona pack ./sfx-src -o ./public/sfx --ts ./src/audio.ts --gd ./audio_pack.gd --cs ./SonaAudioPack.cs --strict

# Hot-reload watch mode for live game-dev sound design
sona watch ./sfx-src -o ./public/sfx --cs ./Assets/Scripts/SonaAudioPack.cs

# Inspect or compare WAV files
sona inspect ./public/sfx/confirm.wav --png /tmp/inspect.png --json
sona compare reference.wav candidate.wav --png /tmp/diff.png --json

# Launch the interactive local Web Studio (with drag-and-drop WAV->Code + live param sliders)
sona studio --port 4410
```

## MCP Configuration (Cursor / Claude Code / Codex / OpenCode)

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
