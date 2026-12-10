# CLAUDE.md

Read **`AGENTS.md`** first — it contains the full repo map, zero-dependency safe-Rust invariants, exact Windows build/test commands, and the prioritized Orca multi-agent roadmap.

## Quick Rules for Claude Code / Orca Sessions
- **Always stop `sona.exe` before building on Windows**: `Get-Process sona -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue`.
- **Always run before finishing a task**:
  1. `cargo test --release --locked` (0 warnings, all tests pass)
  2. `cargo build --release`
  3. `.\scripts\build-wasm.ps1` (whenever `src/` or `crates/sona-wasm/` changes)
- **Listen with data**: When touching DSP or presets, render to WAV + PNG, inspect the spectrogram PNG, verify `verdict == "pass"` and `clipping_samples == 0`, and check high-frequency derivative spikes (`hf_diff`) so headphones never hear static or clicks.
- **Keep responses ADHD-friendly**: short, bold keywords up front, scannable bullets, no walls of text.
- **Public open-source repo**: never commit secrets, API keys, or local temp artifacts.
