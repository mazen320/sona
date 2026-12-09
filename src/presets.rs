//! 16 studio-crafted built-in `.sona` presets across UI SFX, Game/Foley, and Music/Ambient.

pub struct Preset {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub code: &'static str,
}

pub const PRESETS: &[Preset] = &[
    // --- UI / PRODUCT SFX ---
    Preset {
        name: "ui-confirm",
        category: "ui",
        description: "Crisp modern glass confirmation chime with subtle stereo shimmer",
        code: r#"# Crisp modern UI confirmation chime
duration 0.9s
seed 42

let root = bell(C6, decay=260ms) |> gain(-3dB)
let fifth = at(65ms, bell(G6, decay=340ms) |> gain(-4dB))
let tick = noise(white) |> bpf(3400Hz, q=3.2) |> env(attack=1ms, decay=14ms, sustain=0.0) |> gain(-14dB)

mix(root, fifth, tick)
  |> reverb(room=0.35, damp=0.45, mix=0.22)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ui-click",
        category: "ui",
        description: "Tactile ceramic physical-modeled micro-switch UI click",
        code: r#"# Tactile physical-modeled ceramic UI click
duration 0.12s
seed 7

let tap = modal(1150Hz, material=ceramic, decay=24ms, strike=0.88)
let body = chirp(820Hz, 160Hz, curve=exp, dur=24ms)
  |> env(attack=0.5ms, decay=16ms, sustain=0.0)
  |> gain(-7dB)

mix(tap, body)
  |> hpf(95Hz)
  |> normalize(-12LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ui-error",
        category: "ui",
        description: "Warm double low-pulse error / rejection alert",
        code: r#"# Soft double-thud UI error tone
duration 0.55s
seed 11

let pulse1 = (tri(210Hz) + sine(155Hz) * 0.6)
  |> lpf(900Hz, q=1.0)
  |> env(attack=4ms, decay=110ms, sustain=0.0, release=20ms)

let pulse2 = at(135ms, (tri(170Hz) + sine(128Hz) * 0.6)
  |> lpf(760Hz, q=1.0)
  |> env(attack=4ms, decay=160ms, sustain=0.0, release=30ms))

mix(pulse1, pulse2)
  |> drive(0.6)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ui-notification",
        category: "ui",
        description: "Warm plucked tri-tone desktop notification",
        code: r#"# Warm plucked tri-tone notification
bpm 136
duration 1.2s
seed 101

seq("E5 G#5 B5", step=0.25b, synth=pluck, gate=2.4)
  |> lpf(3600Hz, q=0.75)
  |> chorus(rate=1.4Hz, depth=3.5ms, mix=0.25)
  |> reverb(room=0.45, damp=0.45, mix=0.28)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ui-whoosh",
        category: "ui",
        description: "Aerodynamic Doppler filter-sweep UI transition whoosh",
        code: r#"# Aerodynamic arc-modulated filter-sweep whoosh
duration 0.7s
seed 23

let air = noise(pink)
  |> bpf(cutoff=arc(240Hz, 3400Hz, 220Hz, pos=0.42), q=2.1)
  |> env(attack=180ms, decay=380ms, sustain=0.0, release=80ms)
let body = chirp(150Hz, 580Hz, curve=exp, dur=0.58s)
  |> lpf(cutoff=arc(220Hz, 1400Hz, 200Hz, pos=0.42), q=1.2)
  |> env(attack=150ms, decay=300ms, sustain=0.0)
  |> gain(-8dB)

mix(air, body)
  |> chorus(rate=2.0Hz, depth=6ms, mix=0.35)
  |> reverb(room=0.42, damp=0.48, mix=0.26)
  |> normalize(-15LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ui-wood-tap",
        category: "ui",
        description: "Organic physical-modeled wood & marimba UI double tap",
        code: r#"# Organic physical-modeled woodblock & marimba UI tap
duration 0.42s
seed 17

let tap1 = modal(G5, material=wood, decay=95ms, strike=0.8)
let tap2 = at(85ms, modal(C6, material=marimba, decay=180ms, strike=0.72) |> gain(-2dB))

mix(tap1, tap2)
  |> reverb(room=0.28, damp=0.5, mix=0.18)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ui-unlock",
        category: "ui",
        description: "Satisfying crystalline vault/badge unlock shimmer",
        code: r#"# Crystalline unlock achievement sound
bpm 150
duration 1.6s
seed 88

let latch = kick(freq=190Hz, end=68Hz, decay=75ms, punch=0.5, dur=120ms) |> gain(-6dB)
let sparkle = at(40ms, seq("C5 E5 G5 B5 E6", step=0.2b, synth=bell, gate=2.6))

mix(latch, sparkle)
  |> delay(time=140ms, feedback=0.28, mix=0.25, pingpong=true)
  |> reverb(room=0.6, damp=0.35, mix=0.32)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#,
    },
    // --- GAME SFX & FOLEY ---
    Preset {
        name: "game-laser",
        category: "game",
        description: "Punchy sci-fi plasma laser zap with FM bite",
        code: r#"# Sci-fi plasma laser blaster
duration 0.48s
seed 55

let zap = chirp(2400Hz, 110Hz, curve=exp, dur=320ms)
  |> drive(2.4)
  |> env(attack=2ms, decay=260ms, sustain=0.0, release=40ms)

let fizz = fm(680Hz, ratio=3.7, index=4.5, decay=160ms, dur=240ms)
  |> hpf(500Hz)
  |> env(attack=1ms, decay=140ms, sustain=0.0)
  |> gain(-7dB)

mix(zap, fizz)
  |> delay(time=55ms, feedback=0.22, mix=0.2, pingpong=true)
  |> normalize(-12LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-coin",
        category: "game",
        description: "Classic arcade twin-note gold coin pickup",
        code: r#"# Crisp arcade gold coin pickup
duration 0.65s
seed 19

let n1 = (square(B5, pw=0.35, dur=90ms) + sine(B6, dur=90ms) * 0.4)
  |> env(attack=1ms, decay=75ms, sustain=0.1, release=15ms)
let n2 = at(78ms, (square(E6, pw=0.35, dur=420ms) + bell(E6, decay=320ms, dur=420ms) * 0.7)
  |> env(attack=1ms, decay=340ms, sustain=0.0, release=50ms))

mix(n1, n2)
  |> lpf(7500Hz)
  |> reverb(room=0.25, damp=0.5, mix=0.16)
  |> normalize(-13LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-explosion",
        category: "game",
        description: "Cinematic sub-bass impact explosion with debris tail",
        code: r#"# Cinematic low-end game explosion
duration 1.9s
seed 909

let sub_boom = kick(freq=135Hz, end=28Hz, decay=520ms, punch=1.2, dur=1.2s)
let blast = noise(brown)
  |> lpf(680Hz, q=1.2)
  |> drive(3.2)
  |> env(attack=3ms, decay=950ms, sustain=0.05, release=450ms)
let debris = at(35ms, noise(white)
  |> bpf(1600Hz, q=1.1)
  |> bitcrush(bits=10, rate=18000Hz)
  |> env(attack=10ms, decay=750ms, sustain=0.0, release=300ms)
  |> gain(-9dB))

mix(sub_boom, blast, debris)
  |> reverb(room=0.72, damp=0.6, mix=0.32)
  |> normalize(-11LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-powerup",
        category: "game",
        description: "Rising heroic synth arpeggio power-up fanfare",
        code: r#"# Heroic ascending power-up arpeggio
bpm 180
duration 1.3s
seed 303

let arp = seq("C4 E4 G4 B4 C5 E5 G5 C6", step=0.2b, synth=saw, gate=1.5)
  |> ladder(cutoff=3600Hz, res=0.38)
let riser = chirp(220Hz, 1760Hz, curve=exp, dur=0.9s)
  |> env(attack=80ms, decay=700ms, sustain=0.0)
  |> gain(-11dB)

mix(arp, riser)
  |> chorus(rate=1.8Hz, depth=5ms, mix=0.35)
  |> reverb(room=0.55, damp=0.35, mix=0.28)
  |> normalize(-13LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-footstep",
        category: "game",
        description: "Grounded gravel/stone foley footstep sequence",
        code: r#"# Stone & gravel foley footsteps (4 steps)
duration 0.18s
seed 64

let heel = kick(freq=110Hz, end=48Hz, decay=42ms, punch=0.45, dur=110ms) |> lpf(340Hz)
let crunch = at(12ms, noise(pink)
  |> bpf(1850Hz, q=1.4)
  |> env(attack=3ms, decay=68ms, sustain=0.0)
  |> gain(-6dB))
let step = mix(heel, crunch)

repeat(4, 420ms, step)
  |> reverb(room=0.28, damp=0.65, mix=0.18)
  |> normalize(-15LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-sword",
        category: "game",
        description: "Physical metal modal blade unsheathe & ring foley",
        code: r#"# Physical metal sword slash & steel resonance
duration 0.95s
seed 77

let slash = noise(white)
  |> bpf(cutoff=ramp(1400Hz, 4200Hz), q=2.2)
  |> env(attack=18ms, decay=150ms, sustain=0.0)
let steel = at(12ms, modal(1040Hz, material=metal, decay=680ms, strike=0.92, dur=900ms)
  |> hpf(750Hz)
  |> gain(-4dB))

mix(slash, steel)
  |> reverb(room=0.5, damp=0.3, mix=0.28)
  |> normalize(-13LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-wobble-bass",
        category: "game",
        description: "LFO-modulated resonant Moog ladder dubstep/sci-fi wobble bass",
        code: r#"# LFO-modulated resonant Moog ladder wobble bass
bpm 140
duration 2.4s
seed 303

let growl = (saw(E1) + saw(E2) * 0.5 + square(B1, pw=0.35) * 0.35)
  |> ladder(cutoff=lfo(3.5Hz, 140Hz, 2800Hz, shape=sine), res=0.68)
  |> drive(2.4)
  |> env(attack=20ms, decay=1.8s, sustain=0.6, release=180ms)
let sub = sine(E1) |> env(attack=20ms, decay=1.8s, sustain=0.7, release=180ms) |> gain(-4dB)

mix(growl, sub)
  |> compress(threshold=-14dB, ratio=4, attack=6ms, release=70ms, makeup=2dB)
  |> normalize(-12LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "game-shield-charge",
        category: "game",
        description: "Sweeping sci-fi energy shield charge & lock-in chime",
        code: r#"# Sweeping sci-fi energy shield charge-up
duration 1.6s
seed 808

let charge = pad("D5", detune=18, voices=5, dur=1.25s)
  |> ladder(cutoff=ramp(180Hz, 6800Hz, curve=exp), res=0.62)
  |> tremolo(rate=14Hz, depth=0.35)
  |> env(attack=180ms, decay=900ms, sustain=0.25, release=150ms)
let lock = at(1.1s, modal(D6, material=glass, decay=420ms, strike=0.85, dur=500ms) |> gain(-3dB))

mix(charge, lock)
  |> chorus(rate=1.8Hz, depth=5ms, mix=0.35)
  |> reverb(room=0.55, damp=0.35, mix=0.3)
  |> normalize(-13LUFS)
  |> limit(-1dB)
"#,
    },
    // --- MUSIC & AMBIENT ---
    Preset {
        name: "music-lofi-chord",
        category: "music",
        description: "Warm tape-saturated lo-fi jazz chord progression",
        code: r#"# Warm lo-fi neo-soul chord progression
bpm 84
duration 4.8s
seed 1998

let c1 = pad("Fmaj7", detune=11, voices=4, dur=1.35s) |> env(attack=40ms, decay=900ms, sustain=0.4, release=260ms)
let c2 = at(1.2s, pad("Em7", detune=11, voices=4, dur=1.35s) |> env(attack=40ms, decay=900ms, sustain=0.4, release=260ms))
let c3 = at(2.4s, pad("Dm9", detune=11, voices=4, dur=1.35s) |> env(attack=40ms, decay=900ms, sustain=0.4, release=260ms))
let c4 = at(3.6s, pad("Cmaj9", detune=11, voices=4, dur=1.45s) |> env(attack=40ms, decay=1000ms, sustain=0.35, release=320ms))
let vinyl = noise(pink) |> bpf(2600Hz, q=0.9) |> gain(-38dB)

mix(c1, c2, c3, c4)
  |> ladder(cutoff=1550Hz, res=0.22)
  |> drive(1.0)
  |> chorus(rate=0.6Hz, depth=5ms, mix=0.32)
  |> reverb(room=0.58, damp=0.55, mix=0.3)
  + vinyl
  |> normalize(-15LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "music-arp-synth",
        category: "music",
        description: "Driving cyberpunk 16th-note analog synth arpeggio",
        code: r#"# Driving cyberpunk analog synth arpeggio
bpm 124
duration 4.0s
seed 2077

let arp = seq("A2 E3 A3 C4 B3 G3 E3 D3 A2 E3 A3 C4 E4 D4 C4 B3", step=0.25b, synth=saw, gate=0.95)
  |> ladder(cutoff=2200Hz, res=0.48)
  |> drive(1.4)
  |> delay(time=181ms, feedback=0.38, mix=0.32, pingpong=true)

let bass = seq("A1 . . . G1 . . . F1 . . . E1 . . .", step=0.25b, synth=saw, gate=3.4)
  |> lpf(380Hz, q=1.1)
  |> gain(-3dB)

mix(arp, bass)
  |> reverb(room=0.45, damp=0.4, mix=0.22)
  |> normalize(-13LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "music-drum-groove",
        category: "music",
        description: "Bus-compressed punchy 2-bar electronic breakbeat loop",
        code: r#"# Pure-DSP synthesized & bus-compressed 2-bar breakbeat groove
bpm 118
duration 0.4s
seed 808

let k = kick(freq=155Hz, end=42Hz, decay=190ms, punch=0.85, dur=280ms)
let s = snare(tone=195Hz, snappy=0.85, decay=155ms, dur=240ms) |> gain(-2dB)
let h = hat(decay=48ms, metallic=0.82, dur=120ms) |> gain(-8dB)

let kicks  = pattern("X..x..x...X..x..", k, step=0.25b)
let snares = pattern("....X..g....X...", s, step=0.25b)
let hats   = pattern("xoxoxoxoxoxoxoxo", h, step=0.25b)

mix(kicks, snares, hats)
  |> loop(2)
  |> compress(threshold=-14dB, ratio=4, attack=6ms, release=65ms, makeup=3dB)
  |> drive(0.9)
  |> reverb(room=0.28, damp=0.55, mix=0.14)
  |> normalize(-12LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "music-synthwave-lead",
        category: "music",
        description: "Sweeping 80s analog synthwave brassy riff with stereo ping-pong delay",
        code: r#"# Sweeping 80s analog synthwave riff
bpm 112
duration 4.2s
seed 1984

let lead = seq("A4 . C5 D5 E5 . D5 C5 B4 . G4 . A4 . . .", step=0.5b, synth=saw, gate=1.35)
  |> ladder(cutoff=arc(650Hz, 4200Hz, 900Hz, pos=0.45), res=0.42)
  |> chorus(rate=1.3Hz, depth=5.5ms, mix=0.42)
  |> delay(time=267ms, feedback=0.35, mix=0.3, pingpong=true)

let bass = seq("A2 A2 A2 A2 F2 F2 F2 F2 G2 G2 G2 G2 E2 E2 E2 E2", step=0.5b, synth=saw, gate=0.85)
  |> ladder(cutoff=lfo(0.5Hz, 320Hz, 1200Hz), res=0.35)
  |> gain(-4dB)

mix(lead, bass)
  |> compress(threshold=-15dB, ratio=3.5, attack=10ms, release=80ms, makeup=2dB)
  |> reverb(room=0.58, damp=0.38, mix=0.28)
  |> normalize(-13LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "ambient-space-drone",
        category: "ambient",
        description: "Breathing LFO-filtered orbital drone with seamless loop crossfade",
        code: r#"# Deep breathing orbital space drone (seamlessly loopable)
duration 5.0s
seed 404

let sub = sine(C2) |> env(attack=700ms, decay=1.0s, sustain=0.75, release=900ms) |> gain(-6dB)
let shimmer = pad("Cadd9", detune=18, voices=5)
  |> ladder(cutoff=lfo(0.28Hz, 420Hz, 2100Hz, shape=sine), res=0.36)
  |> env(attack=800ms, decay=1.0s, sustain=0.65, release=900ms)
let stardust = at(500ms, seq("G5 . D6 . E6 . B5 .", step=0.5s, synth=bell, gate=2.4) |> gain(-14dB))

mix(sub, shimmer, stardust)
  |> chorus(rate=0.35Hz, depth=8ms, mix=0.45)
  |> reverb(room=0.88, damp=0.35, mix=0.52)
  |> width(1.5)
  |> seamless(crossfade=350ms)
  |> normalize(-16LUFS)
  |> limit(-1dB)
"#,
    },
    Preset {
        name: "music-midnight-pulse",
        category: "music",
        description: "Full 36-bar (70s) melodic deep house song with sidechain, swing, risers & live param knobs",
        code: include_str!("../examples/midnight_pulse.sona"),
    },
    Preset {
        name: "music-berlin-techno",
        category: "music",
        description: "Full 36-bar (62s) 136 BPM dark acid techno track with sidechained kick rumble, 303 & dub stabs",
        code: include_str!("../examples/berlin_warehouse.sona"),
    },
];

pub fn find_preset(name: &str) -> Option<&'static Preset> {
    PRESETS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}
