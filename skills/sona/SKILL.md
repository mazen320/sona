---
name: sona
description: Procedural sound design, sonic design systems, and adaptive audio synthesis using the zero-dependency `sona` CLI and MCP engine. Use when adding sound effects, UI audio, adaptive soundtracks, or physical Sound Machines to games, web apps, or code-driven video without downloading external WAV assets.
---

# sona — Procedural Sound Design & Sonic Design Systems

Use `sona` to synthesize, verify, and integrate **100% editable, zero-asset procedural audio** (`.sona` scripts -> WAV + TypeScript / Godot 4 / Unity C# bindings) locally with zero API keys and zero external audio downloads.

## Core Rules (Always Follow)

1. **Zero clipping, zero headphone static:**
   - Every standalone SFX or UI cue MUST end with `|> normalize(-14LUFS) |> limit(-1.2dB)`.
   - Every full track or music loop MUST end with `|> normalize(-15LUFS) |> limit(-1.5dB)`.
   - Verify EVERY rendered asset with `sona inspect` (or `sona_inspect` MCP) and require `verdict == "pass"` and `clipping_samples == 0`.
2. **Design a Sonic System, not random disconnected beeps:**
   - Before writing individual cues, pick a **shared theme palette** (root key/scale, shared `param warmth`, `param punch`, `param room`, and consistent brightness ceiling) so every button, hover, impact, confirm, error, and music cue belongs to ONE cohesive audio identity.
3. **Never ship without listening/measuring:**
   - Use `sona_inspect` / `sona_compare` to check spectral centroid, LUFS loudness, onsets, and stereo correlation. If an asset sounds thin, harsh, or abruptly cut off, edit the `.sona` recipe and re-render until it passes cleanly.

---

## Workflow 1: Sound-Design an Entire Silent Game or App

When asked to *"give this game/app complete sound design"* or *"add UI audio"*:

1. **Audit the codebase first:**
   - Scan input handlers, UI interactions, physics collisions, pickups, transitions, state changes, and scene loops.
   - Produce a concise **Audio Cue Sheet** (e.g., `ui_hover`, `ui_click`, `ui_confirm`, `ui_error`, `player_jump`, `hit_metal`, `pickup_coin`, `bgm_explore`).
2. **Create `audio/sona/` source scripts with a cohesive Sonic Design System:**
   - Put every sound in `audio/sona/<cue_name>.sona`.
   - Declare live `param` knobs (`param intensity = 0.7 (0..1)`, `param warmth = 0.5 (0..1)`) so variations and future tweaks take 1 line.
   - For repeatable hits/footsteps/pickups, render seeded variations (`sona mutate` or `--seed`) so players never hear robotic machine-gun repetition.
3. **Build the QA-gated asset pack + engine bindings in one command:**
   - Web / TypeScript / Phaser / Three.js:
     ```bash
     sona pack audio/sona -o public/audio --ts src/audio/soundPack.ts --base-url /audio --strict
     ```
   - Godot 4:
     ```bash
     sona pack audio/sona -o res/audio --gd scripts/sound_pack.gd --strict
     ```
   - Unity C#:
     ```bash
     sona pack audio/sona -o Assets/Audio/Generated --cs Assets/Scripts/SoundPack.cs --strict
     ```
4. **Wire into the app/game:**
   - Import the generated helper (`soundPack.ts` / `sound_pack.gd` / `SoundPack.cs`) and trigger cues at the exact interaction hooks.
   - Never commit unverified or clipping audio.

---

## Workflow 2: Compile Real Recordings into a Sound Machine (`sona fit`)

When the user provides recorded takes of a real object (e.g., soft and hard hits on a mug, desk, bowl, or drum):

```bash
sona fit --soft soft_1.wav soft_2.wav --hard hard_1.wav hard_2.wav --name ceramic_mug -o audio/sona/ceramic_mug.sona --json
```

Or via MCP tool `sona_fit_machine`.

- Extracts shared modal resonances across takes + velocity-controlled contact attack.
- Outputs a **<25-line human-readable `.sona` Sound Machine** with `param force`, `param damping`, `param size`, and `param room` — zero embedded samples.
- Render unseen velocities immediately with `--var force=0.5`, `--var force=1.2`, `--var damping=2.2`.

---

## Workflow 3: Reverse-Engineer or Match a Reference WAV

```bash
sona reverse reference.wav --mode synth -o audio/sona/ref.sona --png diff.png --json
sona compare reference.wav candidate.wav --png compare.png --json
```

- Start with `sona_presets` (28 built-in presets across `sfx`, `ui`, `game`, `music`, `ambient`) or `sona_dsl_reference` when crafting custom layered recipes (`sine`, `saw`, `supersaw`, `sub`, `fm`, `pluck`, `modal`, `bell`, `chirp`, `kick`, `snare`, `hat`, `noise`, `svf_filter`, `ladder`, `eq`, `transient`, `formant`, `comb`, `haas`, `sidechain`, `reverb`, `seq`, `pattern`).
- Iterate using `sona_compare` hints (`delta_centroid_hz`, `delta_lufs`, `envelope_similarity_pct`) until the sound matches intent and passes QA.

---

## Quick Verification Checklist

- [ ] Every `.sona` file validates cleanly (`sona check`)
- [ ] `sona pack ... --strict` exits 0 with **0 warnings / 0 failures / 0 clipping samples**
- [ ] Generated engine bindings (`--ts` / `--gd` / `--cs`) compile and are wired to real app/game events
- [ ] All audio source lives as readable `.sona` files in git (0 mystery binary downloads)
