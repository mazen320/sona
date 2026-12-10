# Contributing to `sona`

Thanks for helping grow **`sona`** — the zero-dependency, pure-Rust procedural audio engine!

Whether you're a **sound designer** (zero Rust required!) or a **DSP/Rust engineer**, contributions are super lightweight.

---

## 1. Contribute Sound Effects & Music Presets (No Rust Needed!)

Every `.sona` sound is ~15–40 lines of plain text.

1. Launch Studio locally:
   ```bash
   cargo run --release -- studio --port 4410
   ```
2. Design your sound with live **`param`** knobs (e.g. `param pitch = 440Hz (220Hz..880Hz)`).
3. Always end your mastering chain cleanly:
   ```sona
   |> normalize(-14LUFS)
   |> limit(-1.2dB)
   ```
4. Verify QA passes with zero clipping:
   ```bash
   sona render my_sound.sona -o test.wav --png proof.png --json
   ```
   Confirm `"verdict": "pass"` and `"clipping_samples": 0`.
5. Add your preset to `src/presets.rs` (or `examples/`) and update the preset/example count test in `tests/integration.rs`.
6. Open a PR with the generated `proof.png` spectrogram attached!

---

## 2. Contribute Pure-Rust DSP Modules

We keep `sona` **fast, tiny (~600 KB), and offline-compilable**:

- **Zero external crates** (`[dependencies]` must remain empty).
- **100% safe Rust** (`#![forbid(unsafe_code)]`).
- **Headphone-safe**: smooth parameter changes, de-click cut boundaries, and never emit `NaN`/Inf on extreme inputs.
- **Add tests** in `tests/integration.rs` (and extreme-input guards in `tests/stress.rs`).

### Local Pre-PR Checklist
```bash
cargo test --release --locked
cargo build --release
./scripts/build-wasm.sh   # or .\scripts\build-wasm.ps1 on Windows
```

---

## Ideas Welcome Right Now
- **Layered SFX & Foley Presets**: weapons, sci-fi doors, magic spells, retro chiptune SFX, risers, UI micro-interactions.
- **DSP Primitives**: granular cloud synth, stereo shimmer reverb, tape flutter/wow, multiband compressor, MIDI importer.
- **Engine Integrations**: Unity, Godot 4, Unreal, Bevy, and Three.js wrappers for `sona pack` & `web/sona.wasm`.
