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
# List all 16 built-in studio presets
sona presets

# Render a preset directly to WAV + visual proof PNG + JSON report
sona render --preset ui-confirm -o public/sfx/confirm.wav --png /tmp/confirm.png --json

# Render inline .sona code
sona render -e 'bell(E6) |> reverb(room=0.4, mix=0.25) |> normalize(-14LUFS) |> limit(-1dB)' -o chime.wav

# Batch-compile a folder of .sona files into a game/app audio pack with manifest.json
sona batch ./sfx-src -o ./public/sfx --png

# Inspect any existing WAV file
sona inspect ./public/sfx/confirm.wav --png /tmp/inspect.png --json

# Launch the interactive local Web Studio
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
