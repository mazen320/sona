---
name: Preset / Sound Pack Submission
about: Submit a new .sona SFX, UI chime, or music track preset (no Rust required!)
title: "[Preset] "
labels: preset
---

### Sound Description
- **Category**: `sfx` / `ui` / `game` / `music` / `ambient`
- **Inspired by / Use Case**:

### `.sona` Script
```sona
# Paste your .sona script here (include live `param` knobs & end with normalize + limit!)
```

### QA Verification
Run `sona render patch.sona -o test.wav --png proof.png --json`:
- [ ] `verdict == "pass"`
- [ ] `clipping_samples == 0`
- [ ] Attached `proof.png` spectrogram below
