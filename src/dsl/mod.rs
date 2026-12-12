//! Public `.sona` DSL entry points and built-in agent reference documentation.

pub mod ast;
pub mod eval;
pub mod lexer;
pub mod parser;

use crate::dsp::AudioBuffer;
pub use ast::{ParamDef, Unit};
pub use eval::RenderOptions;

pub fn render_source(src: &str, opts: &RenderOptions) -> Result<AudioBuffer, String> {
    let program = parser::parse(src)?;
    eval::eval_program(&program, opts)
}

pub fn extract_params(src: &str) -> Result<Vec<ParamDef>, String> {
    let program = parser::parse(src)?;
    Ok(program.params)
}

pub fn unit_suffix(unit: Unit) -> &'static str {
    match unit {
        Unit::None => "",
        Unit::Hz => "Hz",
        Unit::KHz => "kHz",
        Unit::Sec => "s",
        Unit::Ms => "ms",
        Unit::Db => "dB",
        Unit::Lufs => "LUFS",
        Unit::Percent => "%",
        Unit::Beats => "b",
    }
}

pub fn validate_source(src: &str) -> Result<(), String> {
    let program = parser::parse(src)?;
    // Fast dry-run check at low sample rate so semantic errors are caught too
    let opts = RenderOptions {
        sample_rate_override: Some(8_000),
        ..RenderOptions::default()
    };
    eval::eval_program(&program, &opts)?;
    Ok(())
}

pub fn dsl_reference() -> &'static str {
    r#"# sona DSL Quick Reference

## Directives (top of script)
- `bpm 120`            — tempo for beats (`1b`, `0.25b`) and `seq`/`pattern`
- `duration 1.5s`      — default generator duration (`s`, `ms`, `b`)
- `rate 44100`         — sample rate in Hz (default 44100)
- `seed 42`            — deterministic RNG seed for noise/plucks/pads
- `param name = 440Hz (110Hz..1760Hz)` — live macro knob overridable via `--var name=...`, Studio sliders, and `sona mutate`

## Units & Musical Notes
- Frequencies: `440Hz`, `2.4kHz`, or bare note names: `C4`, `F#5`, `Bb2`, `A3`
- Time: `1.2s`, `45ms`, `0.5b` (beats)
- Loudness/Gain: `-6dB`, `-14LUFS`, `50%`, or linear floats (`0.5`)

## Generators
- `sine(freq|curve, phase=0)`                — pure sine oscillator (supports `ramp`/`arc`/`lfo` pitch curves)
- `saw(freq|curve)`                          — anti-aliased PolyBLEP sawtooth (supports pitch curves)
- `supersaw(freq, voices=7, detune=18, width=0.85)` — JP-8000 stereo detuned supersaw stack
- `sub(freq)`                                — clean punchy analog sub bass
- `square(freq|curve, pw=0.5)` / `pulse(...)` — anti-aliased PolyBLEP pulse (supports pitch curves)
- `tri(freq|curve)`                          — anti-aliased triangle (supports pitch curves)
- `noise(white | pink | brown)`              — stereo decorrelated noise
- `fm(carrier, ratio=2, index=3, decay=0.3s)`— phase-modulation FM synth
- `pluck(note|freq, decay=0.993, bright=0.7)`— Karplus-Strong physical string
- `pipe(note|freq, breath=0.12, jet=0.45, bright=0.65, vibrato=0, decay=1.5s)` / `waveguide` — open bore with a fractional-delay tuned loop. Breath, jet hardness and brightness are 0..1; vibrato is excursion in cents (0..60), decay is the nominal time to fall 40 dB
- `chirp(start, end, curve=exp|lin)`         — pitch sweep (lasers/risers/UI)
- `kick(freq=155Hz, end=44Hz, decay=180ms, punch=0.7)`
- `snare(tone=195Hz, snappy=0.75, decay=160ms)`
- `hat(decay=55ms, metallic=0.8)`            — TR-808 6-osc metallic hi-hat
- `bell(freq|note, decay=450ms)`             — harmonic chime/bell
- `modal(freq|note, material=wood|glass|ceramic|metal|marimba|stone, decay=250ms, strike=0.7)` — physical modal resonator
- `modes(base, ratios="1,2.76,5.4", decays="0.6,0.4,0.2", amps="1,0.5,0.25", decay=1.0, attack=1ms, spread=0.15, onset=0ms, glide=1, glide_time=0.25*dur, glide_curve=settle)` / `resonator` — Nyquist-safe inharmonic bank. `decays` = seconds to fall 40 dB. `onset` delays the strike. `glide` approaches a pitch ratio along `glide^(1-e^(-t/glide_time))`; `glide_curve=exp` reaches that ratio in `glide_time` at constant octaves/second
- `modes`, `texture`, and `voice` accept `gate=200ms, release=15ms`: begin a smooth cutoff 200 ms from layer start (including any onset delay), reach silence at 215 ms. No gate by default; release defaults to 15 ms, minimum 1 ms
- `voice(pitch|"220>240>210"|curve, formants="a"|"520>700, 1500, 2500", widths="60,80,100", gains="0,-6,-12dB", level="-12>0>-6dB", tilt=0.6, breath=0, attack=0ms, decay=none, tune=1)` — harmonic vocal/formant synth: pitch knots (Hz, `>` = over time) or a `ramp`/`arc`/`lfo` curve; formants are a vowel (`a e i o u`) or Hz knots per formant (`,` separates formants, `>` moves one over time); `widths` are half-widths in Hz; `level`/`gains` in dB (knots interpolate in dB); harmonic `n` is scaled by `n^-tilt`; `breath` adds formant-shaped noise; `tune` shifts pitch but not formants. Emitted by `sona reverse --mode bank`
- `texture(bands=8 | "-6>-20>-40, 0>-12, -18dB", color=white|pink|brown|blue|violet|dB-per-octave, decay=none, attack=0ms, seed=random)` — sculpted multi-band noise for Foley/ambience: noise split into log-spaced bands (120 Hz–14 kHz) that sum back to white; each band is a dB gain or `>`-separated dB knots over time (knots crowd towards the attack); `color` tilts around 1 kHz. Emitted by `sona reverse --mode bank`
- `pad("Cmaj7", detune=12, voices=4)`        — lush stereo chord pad
- `partials(spec, pitch=1.0, bright=1.0, width=0.35)` — 40-partial Spectral Modeling additive synth (emitted by `sona reverse --mode hifi`)
- `residual(env_spec)`                       — stochastic transient/breath residual layer paired with `partials()`
- `seq("F2 F2! ~G#2 C3!", step=0.25b, synth=acid|supersaw|sub|pluck|saw|sine|square|fm|bell, swing=0, humanize=0ms)` — supports `~` TB-303 glide, `!` accent, or custom audio `voice=my_sound, root=C4`
- `pattern("X...x..x..x.o...", sound, step=0.25b, swing=0, humanize=0ms)` — X=1.0, x=0.85, o=0.55, g=0.30

## Parameter Modulation Curves (pass into filter cutoffs!)
- `ramp(200Hz, 4800Hz, curve=exp|lin)`       — smooth frequency sweep
- `arc(250Hz, 3400Hz, 280Hz, pos=0.35)`      — rise to peak, then fall back
- `lfo(2Hz, 300Hz, 2600Hz, shape=sine|tri|saw)` — cyclic filter LFO modulation

## Composition & Mixing
- `let name = expr`                          — bind reusable audio layers
- `a + b`, `a - b`, `a * 0.5`, `a * -6dB`    — mix, scale, or ring-modulate (`a * b`)
- `mix(a, b, c)`                             — sum multiple signals
- `at(120ms, signal)`                        — place signal at exact time offset
- `repeat(4, 150ms, signal)`                 — repeat signal at fixed interval
- `stereo(left, right)`                      — combine two signals into L/R

## Pipe Processors (`|>`)
- `env(attack=5ms, decay=180ms, sustain=0.0, release=60ms)`
- `fade(in=10ms, out=50ms)`
- `lpf(cutoff, q=0.707)` / `hpf(...)` / `bpf(...)` / `notch(...)` (ZDF SVF)
- `eq(low=0dB, mid=0dB, high=0dB, low_freq=140Hz, mid_freq=1000Hz, high_freq=6500Hz)` — 3-band RBJ parametric EQ
- `transient(attack=0.6, sustain=0.0)`       — dual-envelope SPL-style transient punch shaper
- `formant("a"|"e"|"i"|"o"|"u"|"growl"|"metal", mix=0.85, shift=1.0)` — 3-band resonant formant bank
- `comb(freq=220Hz, feedback=0.72, damp=0.35, mix=0.55)` — damped stereo metallic comb resonator
- `haas(delay=12ms, mix=0.75)`               — psychoacoustic Haas stereo widener
- `ladder(cutoff, res=0.45)`                 — 4-pole Moog-style nonlinear LPF
- `drive(amount=2.0)`                        — warm analog tanh saturation
- `bitcrush(bits=8, rate=11025Hz)`           — retro quantization & decimation
- `gain(-6dB)` / `pan(-1..1)` / `width(0..2)`
- `chorus(rate=1.2Hz, depth=4.5ms, mix=0.4)`
- `delay(time=220ms, feedback=0.35, mix=0.35, pingpong=true)`
- `reverb(room=0.55, damp=0.45, mix=0.30)`   — 4-ch Hadamard FDN stereo reverb
- `tremolo(rate=5Hz, depth=0.5)`
- `reverse()` / `trim(start, end)` / `loop(2)`
- `compress(threshold=-16dB, ratio=4, attack=8ms, release=80ms, makeup=2dB)` — studio bus compressor
- `sidechain(trigger, threshold=-18dB, ratio=6, release=120ms, attack=3ms)` — rhythmic envelope ducker (alias `duck`)
- `seamless(crossfade=180ms)`                — equal-power tail-to-head loop crossfade
- `normalize(-14LUFS)` or `normalize(-1dB)` — optional `ceiling=-1.2dB` caps the gain before limiting to preserve transient shape
- `limit(-1dB)`                              — brickwall true-peak limiter

## Audio -> Code (`sona reverse --mode ...`)
- `auto` — compare gradient-tuned recipes and screened banks on the Bark judge, return the highest-scoring clean editable script. Up to 2.5 s after trimming; use `--effort 0.1` on native, reduced search in WASM
- `hifi` (SMS `partials()`), `synth` (one classic patch), `smart` / `ddsp` (<=15-line layered decompile)
- `bank` — 64-128 param DDSP bank fitted by exact gradients, printed as editable `modes()` (with `onset=`/`glide=`), `voice()` and `texture()` layers plus `tune`/`length` knobs. Best for voices, plates, bells and impact Foley; single-threaded, also in WASM

## Best Practices for AI Agents
- Always end mastering chains with `|> normalize(-14LUFS) |> limit(-1dB)` (or `-16LUFS` for ambient).
- Inspect the returned acoustic JSON + PNG spectrogram to verify brightness, clipping=0, and transient shape.
"#
}
