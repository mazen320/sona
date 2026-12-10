//! 28 studio-crafted built-in `.sona` presets across SFX, UI, Game/Foley, Music, and Ambient.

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
duration 1.4s
seed 42

let root = bell(C6, decay=260ms) |> gain(-3dB)
let fifth = at(65ms, bell(G6, decay=340ms) |> gain(-4dB))
let tick = noise(white) |> bpf(3400Hz, q=3.2) |> env(attack=1ms, decay=14ms, sustain=0.0) |> gain(-14dB)

mix(root, fifth, tick)
  |> reverb(room=0.35, damp=0.45, mix=0.22)
  |> fade(in=0ms, out=650ms)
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

# The latch buffer spans the full duration so bells, echoes & reverb ring out
let latch = kick(freq=190Hz, end=68Hz, decay=75ms, punch=0.5) |> gain(-6dB)
let sparkle = at(40ms, seq("C5 E5 G5 B5", step=0.2b, synth=bell, gate=3.6))
let top = at(360ms, bell(E6, decay=240ms, dur=1.2s) |> gain(-3dB))

mix(latch, sparkle, top)
  |> delay(time=140ms, feedback=0.28, mix=0.25, pingpong=true)
  |> reverb(room=0.6, damp=0.35, mix=0.32)
  |> fade(in=0ms, out=700ms)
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
# Change `seed` for natural pickup-to-pickup variation (note timing, level & sparkle)
duration 0.65s
seed 19

let n1 = (square(B5, pw=0.35, dur=90ms) + sine(B6, dur=90ms) * 0.4)
  |> env(attack=1ms, decay=75ms, sustain=0.1, release=15ms)
let n2 = at(78ms, (square(E6, pw=0.35, dur=420ms) + bell(E6, decay=320ms, dur=420ms) * 0.7)
  |> env(attack=1ms, decay=340ms, sustain=0.0, release=50ms))

# Seeded layers: the pitch stays put, the metal "ting" lands differently every time
let coin1 = pattern("X", n1, step=20ms, humanize=4ms)
let coin2 = pattern("X", n2, step=20ms, humanize=7ms)
let ting = noise(white, dur=220ms)
  |> bpf(5400Hz, q=4.0)
  |> env(attack=2ms, decay=120ms, sustain=0.0)
  |> gain(-15dB)
let sparkle = pattern(".X", ting, step=78ms, humanize=12ms)

mix(coin1, coin2, sparkle)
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
        code: r#"# Stone & gravel foley footsteps (4 steps, every one different)
# Change `seed` for a new walk: gravel texture, timing & weight all shift slightly
duration 0.45s
seed 64

let heel = kick(freq=110Hz, end=48Hz, decay=42ms, punch=0.45) |> lpf(340Hz)
let toe = kick(freq=92Hz, end=52Hz, decay=34ms, punch=0.3) |> lpf(300Hz) |> gain(-3dB)

# Separate noise() calls draw fresh gravel from the seed instead of repeating one sample
let grit1 = at(12ms, noise(pink) |> bpf(1850Hz, q=1.4) |> env(attack=3ms, decay=68ms, sustain=0.0) |> gain(-6dB))
let grit2 = at(16ms, noise(pink) |> bpf(1620Hz, q=1.2) |> env(attack=4ms, decay=82ms, sustain=0.0) |> gain(-7dB))
let grit3 = at(10ms, noise(pink) |> bpf(2050Hz, q=1.5) |> env(attack=3ms, decay=60ms, sustain=0.0) |> gain(-6dB))
let grit4 = at(14ms, noise(pink) |> bpf(1740Hz, q=1.3) |> env(attack=4ms, decay=76ms, sustain=0.0) |> gain(-6.5dB))

mix(
  pattern("X...", mix(heel, grit1) |> pan(-0.12), step=420ms, humanize=14ms),
  pattern(".X..", mix(toe, grit2) |> pan(0.12), step=420ms, humanize=14ms),
  pattern("..X.", mix(heel, grit3) |> pan(-0.12), step=420ms, humanize=14ms),
  pattern("...X", mix(toe, grit4) |> pan(0.12), step=420ms, humanize=14ms)
)
  |> reverb(room=0.28, damp=0.65, mix=0.18)
  |> fade(in=0ms, out=250ms)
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
    Preset {
        name: "sfx-cinematic-braam",
        category: "sfx",
        description: "Layered trailer horn impact with brass supersaw, formant growl & sub drop",
        code: r#"# Layered Cinematic Trailer Braam (supersaw + formant growl + sub drop)
duration 3.4s
seed 707
param pitch = 55Hz (36Hz..82Hz)
param darkness = 1600Hz (450Hz..4200Hz)
param space = 0.48 (0.15..0.75)

let sub_drop = chirp(pitch * 2.2, pitch * 0.65, curve=exp)
  |> env(attack=6ms, decay=2.2s, sustain=0.0, release=400ms)
  |> drive(1.8)
  |> lpf(130Hz)
  |> gain(-2dB)

let brass = mix(
  supersaw(pitch, voices=7, detune=24, width=0.9),
  supersaw(pitch * 1.498, voices=5, detune=18, width=0.85) |> gain(-3dB),
  supersaw(pitch * 2.0, voices=5, detune=22, width=0.95) |> gain(-5dB)
)
  |> ladder(cutoff=arc(380Hz, darkness, 240Hz, pos=0.14), res=0.45)
  |> formant("growl", mix=0.55, shift=0.78)
  |> drive(2.1)
  |> env(attack=35ms, decay=2.4s, sustain=0.0, release=500ms)
  |> eq(low=2dB, mid=-2.5dB, high=2dB, mid_freq=550Hz)
  |> gain(-2.5dB)

let slam = kick(180Hz, 34Hz, 260ms, punch=1.1)
  |> trim(0s, 360ms)
  |> transient(attack=1.2, sustain=0.2)
  |> gain(-3dB)

let grit = noise(pink)
  |> bpf(ramp(1800Hz, 420Hz, curve=exp), q=1.8)
  |> env(attack=10ms, decay=1.3s, sustain=0.0, release=250ms)
  |> comb(pitch * 2.0, feedback=0.68, damp=0.5, mix=0.45)
  |> haas(14ms, mix=0.75)
  |> gain(-10dB)

mix(slam, sub_drop, brass, grit)
  |> reverb(room=0.84, damp=0.42, mix=space)
  |> hpf(26Hz)
  |> lpf(12000Hz)
  |> normalize(-13LUFS)
  |> limit(-1.2dB)
"#,
    },
    Preset {
        name: "sfx-railgun-shot",
        category: "sfx",
        description: "Sci-fi railgun: capacitor charge -> transient crack -> sub thump -> comb plasma tail",
        code: r#"# Sci-Fi Railgun Fire (Charge -> Crack -> Sub Thump -> Plasma Tail)
duration 1.6s
seed 303
param charge_hz = 2600Hz (1200Hz..4800Hz)
param plasma_hz = 280Hz (140Hz..620Hz)

let charge = mix(
  chirp(220Hz, charge_hz, curve=exp) |> trim(0s, 175ms) |> env(attack=95ms, decay=70ms, sustain=0.0),
  supersaw(180Hz, voices=5, detune=30, width=0.7) |> trim(0s, 175ms) |> hpf(ramp(400Hz, 3200Hz)) |> env(attack=110ms, decay=55ms, sustain=0.0) |> gain(-8dB)
) |> comb(520Hz, feedback=0.65, damp=0.35, mix=0.4) |> gain(-8dB)

let crack = at(175ms,
  mix(
    noise(pink) |> trim(0s, 140ms) |> bpf(2400Hz, q=1.1) |> env(attack=1ms, decay=75ms, sustain=0.0),
    fm(640Hz, ratio=2.7, index=6.5, decay=65ms) |> trim(0s, 110ms) |> gain(-2dB)
  )
    |> transient(attack=1.5, sustain=-0.3)
    |> drive(2.4)
    |> lpf(10500Hz)
)

let punch = at(175ms,
  kick(240Hz, 36Hz, 210ms, punch=1.2)
    |> trim(0s, 300ms)
    |> drive(1.9)
    |> eq(low=3dB, mid=-2dB, high=1dB)
    |> gain(-1dB)
)

let plasma_tail = at(185ms,
  noise(pink)
    |> trim(0s, 1.3s)
    |> bpf(ramp(3400Hz, 240Hz, curve=exp), q=1.6)
    |> comb(plasma_hz, feedback=0.82, damp=0.45, mix=0.72)
    |> env(attack=6ms, decay=1.0s, sustain=0.0, release=200ms)
    |> haas(16ms, mix=0.8)
    |> reverb(room=0.75, damp=0.45, mix=0.45)
    |> gain(-6dB)
)

mix(charge, crack, punch, plasma_tail)
  |> hpf(30Hz)
  |> lpf(13500Hz)
  |> normalize(-12.5LUFS)
  |> limit(-1.2dB)
"#,
    },
    Preset {
        name: "sfx-kill-confirm",
        category: "sfx",
        description: "Visceral FPS headshot kill-confirm (hitmarker crack + sub thump + dark metallic FM sting)",
        code: r#"# FPS Headshot Kill Confirm (hitmarker crack + chest thump + dark metallic sting)
duration 0.95s
seed 88
param pitch = 329.6Hz (180Hz..660Hz)
param bite = 0.72 (0.2..0.95)

# 1. Razor-sharp hitmarker crunch at t=0ms
let hitmarker = mix(
  modal(2450Hz, material=ceramic, decay=28ms, strike=0.98) |> trim(0s, 55ms),
  noise(pink) |> trim(0s, 32ms) |> bpf(3600Hz, q=1.8) |> env(attack=0.5ms, decay=16ms, sustain=0.0) |> gain(-3dB)
) |> transient(attack=1.45, sustain=-0.3) |> drive(1.7) |> gain(-1dB)

# 2. Punchy chest thump
let thump = kick(230Hz, 48Hz, 95ms, punch=1.05)
  |> trim(0s, 145ms)
  |> drive(1.65)
  |> eq(low=2.5dB, mid=-2dB, high=0dB)
  |> gain(-2.5dB)

# 3. Dark lethal metallic FM stab (28ms after impact, NOT a UI bell!)
let sting = at(28ms,
  mix(
    fm(pitch, ratio=1.5, index=4.6, decay=190ms) |> env(attack=2ms, decay=220ms, sustain=0.0),
    modal(pitch * 2.0, material=metal, decay=310ms, strike=0.92) |> hpf(420Hz) |> gain(-3dB),
    at(34ms, fm(pitch * 1.498, ratio=2.0, index=3.2, decay=160ms) |> env(attack=2ms, decay=240ms, sustain=0.0) |> gain(-4.5dB))
  )
    |> comb(pitch * 2.0, feedback=bite, damp=0.42, mix=0.52)
    |> drive(1.5)
    |> haas(10ms, mix=0.7)
    |> gain(-3.5dB)
)

mix(hitmarker, thump, sting)
  |> eq(low=1.5dB, mid=2dB, high=1.5dB, mid_freq=1600Hz)
  |> reverb(room=0.38, damp=0.48, mix=0.22)
  |> fade(in=0ms, out=380ms)
  |> lpf(13000Hz)
  |> normalize(-13LUFS)
  |> limit(-1.2dB)
"#,
    },
    Preset {
        name: "sfx-sword-clash",
        category: "sfx",
        description: "Metallic sword parry clash (dual modal steel rings + comb spark + room tail)",
        code: r#"# Heavy Steel Parry / Sword Clash (dual modal metal + comb spark)
duration 1.5s
seed 404
param steel_hz = 920Hz (520Hz..1800Hz)
param ring = 0.78 (0.3..0.92)

let spark = noise(pink)
  |> trim(0s, 160ms)
  |> bpf(ramp(6200Hz, 2200Hz, curve=exp), q=2.0)
  |> env(attack=1ms, decay=95ms, sustain=0.0)
  |> transient(attack=1.4, sustain=-0.3)
  |> comb(steel_hz * 2.13, feedback=ring, damp=0.3, mix=0.65)
  |> gain(-4dB)

let blade_a = modal(steel_hz, material=metal, decay=780ms, strike=0.96)
  |> hpf(480Hz)
  |> pan(-0.22)
  |> gain(-2.5dB)

let blade_b = at(9ms,
  modal(steel_hz * 1.37, material=metal, decay=640ms, strike=0.92)
    |> hpf(620Hz)
    |> comb(steel_hz * 1.5, feedback=ring * 0.85, damp=0.35, mix=0.45)
    |> pan(0.24)
    |> gain(-3.5dB)
)

let hilt_impact = kick(210Hz, 68Hz, 95ms, punch=0.85)
  |> trim(0s, 140ms)
  |> drive(1.6)
  |> gain(-6dB)

mix(spark, hilt_impact, blade_a, blade_b)
  |> eq(low=-1dB, mid=2dB, high=2.5dB, mid_freq=2200Hz)
  |> reverb(room=0.62, damp=0.36, mix=0.34)
  |> lpf(13500Hz)
  |> normalize(-13LUFS)
  |> limit(-1.2dB)
"#,
    },
    Preset {
        name: "sfx-mech-roar",
        category: "sfx",
        description: "Heavy mech/creature roar (dual formant growl/metal + pitch-swept FM + sub rumble)",
        code: r#"# Heavy Mech / Creature Roar (Formant Growl + Metallic Scrape + Sub)
duration 2.4s
seed 666
param pitch = 78Hz (45Hz..135Hz)
param throat = 0.85 (0.5..1.5)

let growl_core = mix(
  supersaw(pitch, voices=7, detune=32, width=0.85),
  fm(pitch * 1.5, ratio=1.41, index=5.2, decay=1.4s) |> gain(-3dB)
)
  |> drive(2.6)
  |> formant("growl", mix=0.88, shift=throat)
  |> ladder(cutoff=arc(260Hz, 2600Hz, 320Hz, pos=0.28), res=0.52)
  |> env(attack=85ms, decay=1.6s, sustain=0.0, release=450ms)

let hydraulic = noise(pink)
  |> bpf(arc(600Hz, 2800Hz, 420Hz, pos=0.25), q=2.4)
  |> formant("metal", mix=0.75, shift=throat * 1.1)
  |> comb(pitch * 2.0, feedback=0.72, damp=0.45, mix=0.55)
  |> env(attack=60ms, decay=1.4s, sustain=0.0, release=400ms)
  |> haas(13ms, mix=0.75)
  |> gain(-6dB)

let chest_sub = chirp(pitch * 1.3, pitch * 0.55, curve=exp)
  |> env(attack=40ms, decay=1.8s, sustain=0.0, release=350ms)
  |> lpf(120Hz)
  |> gain(-4.5dB)

mix(growl_core, hydraulic, chest_sub)
  |> eq(low=2.5dB, mid=2dB, high=-1.5dB, mid_freq=750Hz)
  |> reverb(room=0.72, damp=0.48, mix=0.38)
  |> hpf(28Hz)
  |> lpf(11000Hz)
  |> normalize(-13LUFS)
  |> limit(-1.2dB)
"#,
    },
    Preset {
        name: "sfx-ui-taptic",
        category: "sfx",
        description: "Clean organic UI confirmation double-tap (warm marimba modal + subtle bell, zero hiss)",
        code: r#"# Minimal Product UI Confirmation (warm marimba double-tap, zero hiss)
duration 0.55s
seed 12
param base_hz = 587.33Hz (330Hz..988Hz)
param warmth = 3200Hz (1200Hz..6500Hz)

let tap1 = mix(
  modal(base_hz, material=marimba, decay=110ms, strike=0.72) |> trim(0s, 180ms),
  sine(base_hz * 0.5) |> trim(0s, 60ms) |> env(attack=1ms, decay=28ms, sustain=0.0) |> gain(-10dB)
) |> transient(attack=0.45, sustain=-0.1) |> gain(-3dB)

let tap2 = at(62ms,
  mix(
    modal(base_hz * 1.498, material=marimba, decay=220ms, strike=0.78) |> trim(0s, 360ms),
    bell(base_hz * 1.498, decay=180ms) |> trim(0s, 300ms) |> gain(-9dB)
  ) |> pan(0.12)
)

mix(tap1, tap2)
  |> lpf(warmth, q=0.75)
  |> eq(low=1.5dB, mid=-1dB, high=1dB, low_freq=180Hz)
  |> reverb(room=0.24, damp=0.55, mix=0.16)
  |> normalize(-15LUFS)
  |> limit(-1.5dB)
"#,
    },
];

pub fn find_preset(name: &str) -> Option<&'static Preset> {
    PRESETS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}
