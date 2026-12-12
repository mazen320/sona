//! The search space: a layered recipe that always prints as short, readable `.sona`.

use crate::dsp::Rng;
use std::fmt::Write;

pub const MAX_LAYERS: usize = 5;
pub const MAX_LINES: usize = 15;
pub const MAX_PARAMS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sine,
    Tri,
    Saw,
    Square,
    SawSweep,
    SquareSweep,
    Chirp,
    Fm,
    Bell,
    Modes,
    Modal(&'static str),
    Kick,
    Pluck,
    Band(&'static str),
    Sweep(&'static str),
    Arc(&'static str),
    High(&'static str),
    Low(&'static str),
    Hat,
    Snare,
}
use Kind::*;

pub const KINDS: &[Kind] = &[
    Sine, Tri, Saw, Square, SawSweep, SquareSweep, Chirp, Fm, Bell, Modes,
    Modal("wood"), Modal("marimba"), Modal("glass"), Modal("ceramic"), Modal("metal"), Modal("stone"),
    Kick, Pluck,
    Band("white"), Band("pink"), Sweep("white"), Sweep("pink"), Arc("pink"),
    High("white"), Low("pink"), Low("brown"), Hat, Snare,
];

// Gene slots. Every gene lives in 0..1; `Ctx` maps it to a physical range.
pub const F: usize = 0;
pub const F2: usize = 1;
pub const P: usize = 2;
pub const DEC: usize = 3;
pub const ATT: usize = 4;
pub const GAIN: usize = 5;
pub const OFF: usize = 6;
pub const DUR: usize = 7;
pub const SUS: usize = 8;
pub const MD: usize = 9;
pub const CUT: usize = 10;
pub const REP: usize = 11;
pub const F3: usize = 12;
pub const POS: usize = 13;
pub const DRV: usize = 14;
pub const GENES: usize = 15;

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub kind: Kind,
    /// Explicit `dur=` plus sustain/release: held notes and hard-stopped beeps.
    pub gated: bool,
    pub repeat: u8,
    pub filtered: bool,
    pub driven: bool,
    pub g: [f64; GENES],
}

impl Kind {
    pub fn is_noise(self) -> bool {
        matches!(self, Band(_) | Sweep(_) | Arc(_) | High(_) | Low(_) | Hat | Snare)
    }
    /// Generators that carry their own decay and take no `env()`.
    pub(crate) fn self_decaying(self) -> bool {
        matches!(self, Bell | Modes | Modal(_) | Kick | Pluck | Hat | Snare)
    }
    pub fn gateable(self) -> bool {
        !self.self_decaying() && !matches!(self, Chirp | SawSweep | SquareSweep)
    }
}

impl Layer {
    pub fn new(kind: Kind) -> Self {
        let mut g = [0.5; GENES];
        g[OFF] = 0.0;
        Layer { kind, gated: false, repeat: 1, filtered: false, driven: false, g }
    }

    pub fn slots(&self) -> Vec<usize> {
        let mut s = vec![GAIN, OFF];
        s.extend_from_slice(match self.kind {
            Sine | Tri | Saw => &[F, DEC, ATT][..],
            Square => &[F, P, DEC, ATT],
            SawSweep => &[F, F2, DUR, DEC, ATT],
            SquareSweep => &[F, F2, P, DUR, DEC, ATT],
            Chirp => &[F, F2, DUR, DEC, ATT],
            Fm => &[F, F2, P, MD, DEC, ATT],
            Bell => &[F, DEC],
            Modes => &[F, F2, F3, P, MD, DEC],
            Modal(_) | Pluck => &[F, DEC, P],
            Kick => &[F, F2, DEC, P],
            Band(_) | High(_) | Low(_) => &[F, P, DEC, ATT],
            Sweep(_) => &[F, F2, P, DUR, DEC, ATT],
            Arc(_) => &[F, F2, F3, POS, P, DUR, DEC, ATT],
            Hat => &[DEC, P],
            Snare => &[F, DEC, P],
        });
        if self.gated {
            s.push(SUS);
            if !s.contains(&DUR) {
                s.push(DUR);
            }
        }
        if self.repeat > 1 {
            s.push(REP);
        }
        if self.filtered {
            s.push(CUT);
        }
        if self.driven {
            s.push(DRV);
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub layers: Vec<Layer>,
    pub drive: Option<[f64; 1]>,
    pub delay: Option<[f64; 3]>,
    pub reverb: Option<[f64; 3]>,
    /// Closing fade; only used when QA flags an abrupt ending.
    pub fade: bool,
    /// `bright` also adds harmonics. For pure tones, where an EQ has nothing to lift.
    pub saturate: bool,
}

/// Facts about the target that fix scale, not style.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub dur: f64,
    pub lufs: f64,
    /// Where the `weight` and `bright` shelves act, relative to this sound.
    pub weight_hz: f64,
    pub bright_hz: f64,
}

fn log(g: f64, lo: f64, hi: f64) -> f64 {
    lo * (hi / lo).powf(g.clamp(0.0, 1.0))
}
pub fn unlog(v: f64, lo: f64, hi: f64) -> f64 {
    ((v / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0)
}

/// Three significant digits, no trailing zeros: numbers a person would type.
fn num(v: f64) -> String {
    if v.abs() < 1e-9 {
        return "0".into();
    }
    let digits = (2 - v.abs().log10().floor() as i32).clamp(0, 3) as usize;
    let s = format!("{v:.digits$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}
fn hz(v: f64) -> String {
    format!("{}Hz", if v < 1000.0 { num(v) } else { format!("{:.0}", (v / 10.0).round() * 10.0) })
}
fn pitch(v: f64) -> String {
    let s = if v < 1000.0 { format!("{v:.1}") } else { format!("{v:.0}") };
    format!("{}Hz*tune", s.trim_end_matches(".0"))
}
fn ms(sec: f64) -> String {
    format!("{}ms", num(sec * 1000.0))
}

pub const FREQ: (f64, f64) = (30.0, 12_000.0);
pub const NOISE_FREQ: (f64, f64) = (80.0, 14_000.0);
pub const MIN_DECAY: f64 = 0.003;
pub const REPEAT: (f64, f64) = (0.015, 0.4);
pub const ATTACK: (f64, f64) = (0.0003, 0.4);

impl Ctx {
    pub fn dur_gene(&self, sec: f64) -> f64 {
        unlog(sec, 0.005, self.dur.max(0.01))
    }

    /// Decays never outlast the sound, so the `length` knob always has an effect.
    fn max_decay(&self) -> f64 {
        (1.2 * self.dur).max(0.04)
    }
    pub fn decay(&self, g: f64) -> f64 {
        log(g, MIN_DECAY, self.max_decay())
    }
    pub fn decay_gene(&self, sec: f64) -> f64 {
        unlog(sec, MIN_DECAY, self.max_decay())
    }

    fn layer(&self, l: &Layer, noise_tune: bool) -> String {
        let g = &l.g;
        let f = log(g[F], FREQ.0, FREQ.1);
        let nf = log(g[F], NOISE_FREQ.0, NOISE_FREQ.1);
        let decay = self.decay(g[DEC]);
        let dur = log(g[DUR], 0.005, self.dur.max(0.01));
        let gate = if l.gated && l.kind.gateable() {
            format!(", dur={}*length", ms(dur))
        } else {
            String::new()
        };
        let q = log(g[P], 0.5, 9.0);
        let unit = 0.05 + 0.95 * g[P];
        let noise_pitch = if noise_tune { "*tune" } else { "" };
        let mut s = match l.kind {
            Sine => format!("sine({}{gate})", pitch(f)),
            Tri => format!("tri({}{gate})", pitch(f)),
            Saw => format!("saw({}{gate})", pitch(f)),
            Square => format!("square({}, pw={}{gate})", pitch(f), num(0.08 + 0.42 * g[P])),
            SawSweep => format!(
                "saw(ramp({}, {}, exp), dur={}*length)",
                pitch(f),
                pitch(log(g[F2], FREQ.0, FREQ.1)),
                ms(dur)
            ),
            SquareSweep => format!(
                "square(ramp({}, {}, exp), pw={}, dur={}*length)",
                pitch(f),
                pitch(log(g[F2], FREQ.0, FREQ.1)),
                num(0.08 + 0.42 * g[P]),
                ms(dur)
            ),
            Chirp => format!(
                "chirp({}, {}, dur={}*length)",
                pitch(f),
                pitch(log(g[F2], FREQ.0, FREQ.1)),
                ms(dur)
            ),
            Fm => format!(
                "fm({}, ratio={}, index={}*bright, decay={}*length{gate})",
                pitch(f),
                num(log(g[F2], 0.25, 9.0)),
                num(log(g[P], 0.1, 12.0)),
                ms(self.decay(g[MD]).max(0.005))
            ),
            Bell => format!("bell({}, decay={}*length)", pitch(f), ms(decay.max(0.05))),
            Modes => {
                let r2 = log(g[F2], 1.15, 4.5);
                let r3 = r2 * log(g[F3], 1.15, 3.2);
                let a2 = 0.1 + 0.9 * g[P];
                let a3 = (0.05 + 0.75 * g[MD]).min(a2 + 0.15);
                format!(
                    "modes({}, ratios=\"1,{},{}\", decays=\"1,0.68,0.42\", amps=\"1,{},{}\", decay={}*length)",
                    pitch(f),
                    num(r2),
                    num(r3),
                    num(a2),
                    num(a3),
                    ms(decay.max(0.015))
                )
            }
            Modal(m) => format!(
                "modal({}, material={m}, decay={}*length, strike={}*bright)",
                pitch(f),
                ms(decay.max(0.012)),
                num(unit)
            ),
            Kick => format!(
                "kick({}, {}, decay={}*length, punch={})",
                pitch(f * log(g[F2], 1.0, 12.0)),
                pitch(f),
                ms(decay.max(0.03)),
                num(1.3 * g[P])
            ),
            Pluck => format!(
                "pluck({}, decay={}, bright={}*bright) |> env(attack=0ms, decay={}*length)",
                pitch(f.min(5000.0)),
                0.998,
                num(unit),
                ms(decay)
            ),
            Band(c) => format!("noise({c}{gate}) |> bpf({}*bright{noise_pitch}, q={})", hz(nf), num(q)),
            High(c) => format!("noise({c}{gate}) |> hpf({}*bright{noise_pitch}, q={})", hz(nf), num(log(g[P], 0.5, 3.0))),
            Low(c) => format!("noise({c}{gate}) |> lpf({}*bright{noise_pitch}, q={})", hz(nf), num(log(g[P], 0.5, 3.0))),
            Sweep(c) => format!(
                "noise({c}, dur={}*length) |> bpf(ramp({}*bright{noise_pitch}, {}*bright{noise_pitch}), q={})",
                ms(dur),
                hz(nf),
                hz(log(g[F2], NOISE_FREQ.0, NOISE_FREQ.1)),
                num(q)
            ),
            Arc(c) => format!(
                "noise({c}, dur={}*length) |> bpf(arc({}*bright, {}*bright, {}*bright, pos={}), q={})",
                ms(dur),
                hz(nf),
                hz(log(g[F2], NOISE_FREQ.0, NOISE_FREQ.1)),
                hz(log(g[F3], NOISE_FREQ.0, NOISE_FREQ.1)),
                num(0.05 + 0.9 * g[POS]),
                num(q)
            ),
            Hat => format!("hat(decay={}*length, metallic={})", ms(decay.max(0.015)), num(g[P])),
            Snare => format!(
                "snare({}, snappy={}*bright, decay={}*length)",
                pitch(f.clamp(60.0, 1200.0)),
                num(1.4 * g[P]),
                ms(decay.max(0.03))
            ),
        };
        if l.driven {
            let _ = write!(s, " |> drive({})", num(log(g[DRV], 0.3, 8.0)));
        }
        if l.filtered {
            let _ = write!(s, " |> lpf({}*bright)", hz(log(g[CUT], 150.0, 16_000.0)));
        }
        if !l.kind.self_decaying() {
            let attack = log(g[ATT], ATTACK.0, ATTACK.1);
            // A slow swell is part of the length; a click-free edge is not.
            let attack = format!("{}{}", ms(attack), if attack > 0.015 { "*length" } else { "" });
            if l.gated && l.kind.gateable() {
                let _ = write!(
                    s,
                    " |> env(attack={attack}, decay={}*length, sustain={}, release={})",
                    ms(decay),
                    num(g[SUS]),
                    ms((dur * 0.2).min(0.015))
                );
            } else {
                let _ = write!(s, " |> env(attack={attack}, decay={}*length)", ms(decay));
            }
        }
        let db = -36.0 + 36.0 * g[GAIN];
        if db < -0.25 {
            let _ = write!(s, " |> gain({}dB)", num((db * 10.0).round() / 10.0));
        }
        if l.repeat > 1 {
            s = format!("repeat({}, {}*length, {s})", l.repeat, ms(log(g[REP], REPEAT.0, REPEAT.1)));
        }
        let off = g[OFF] * self.dur * 0.95;
        if off > 0.0015 { format!("at({}*length, {s})", ms(off)) } else { s }
    }

    pub fn emit(&self, r: &Recipe) -> String {
        self.emit_mastered(r, false, -1.5)
    }

    pub(super) fn emit_ddsp(&self, r: &Recipe) -> String {
        self.emit_mastered(r, true, -1.2)
    }

    fn emit_mastered(&self, r: &Recipe, noise_tune: bool, ceiling: f64) -> String {
        let crop = if noise_tune {
            format!("|> trim(0ms, {}) ", ms(self.dur))
        } else {
            String::new()
        };
        let saturate = if r.saturate { "|> drive((bright-1)*3) " } else { "" };
        let fade = if r.fade { "|> fade(in=0ms, out=40ms) " } else { "" };
        format!(
            "{}  {crop}{saturate}|> eq(low=weight, high=(bright-1)*10dB, low_freq={}, high_freq={})\n  {fade}|> normalize({}LUFS) |> limit({ceiling}dB)\n",
            self.emit_body(r, noise_tune),
            hz(self.weight_hz),
            hz(self.bright_hz),
            num(self.lufs)
        )
    }

    /// Everything above the mastering lines. Those are neutral at default knobs
    /// and the score ignores level, so the search skips rendering them.
    pub fn emit_unmastered(&self, r: &Recipe) -> String {
        self.emit_body(r, false)
    }

    fn emit_body(&self, r: &Recipe, noise_tune: bool) -> String {
        let names = layer_names(r, self);
        let body: Vec<String> = r
            .layers
            .iter()
            .zip(&names)
            .map(|(l, n)| format!("let {n} = {}", self.layer(l, noise_tune)))
            .collect();
        let uses = |k: &str| body.iter().any(|b| b.contains(k));
        let mut out = format!("duration {}ms\n", num(self.dur * 1000.0));
        if r.layers.iter().any(|l| l.kind.is_noise() || matches!(l.kind, Modal(_) | Pluck)) {
            out.push_str("seed 42\n");
        }
        if uses("*tune") {
            out.push_str("param tune = 1 (0.5..2)\n");
        }
        out.push_str("param bright = 1 (0.4..2.5)\n");
        out.push_str("param length = 1 (0.4..1.6)\n");
        out.push_str("param weight = 0dB (-12dB..12dB)\n");
        for line in &body {
            out.push_str(line);
            out.push('\n');
        }
        let _ = write!(out, "mix({})", names.join(", "));
        if let Some([a]) = r.drive {
            let _ = write!(out, " |> drive({})", num(log(a, 0.3, 8.0)));
        }
        out.push('\n');
        let mut fx = Vec::new();
        if let Some([t, fb, mx]) = r.delay {
            fx.push(format!(
                "|> delay({}*length, feedback={}, mix={})",
                ms(log(t, 0.012, 0.3)),
                num(0.75 * fb),
                num(0.05 + 0.65 * mx)
            ));
        }
        if let Some([room, damp, mx]) = r.reverb {
            fx.push(format!(
                "|> reverb(room={}, damp={}, mix={})",
                num(0.05 + 0.9 * room),
                num(0.05 + 0.9 * damp),
                num(0.03 + 0.6 * mx)
            ));
        }
        if !fx.is_empty() {
            let _ = writeln!(out, "  {}", fx.join(" "));
        }
        out
    }
}

/// Name layers by what they do, so the script reads like a designer wrote it.
fn layer_names(r: &Recipe, ctx: &Ctx) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for l in &r.layers {
        let decay = ctx.decay(l.g[DEC]);
        let f = log(l.g[F], FREQ.0, FREQ.1);
        let base = match l.kind {
            Kick => "thump",
            _ if l.kind.is_noise() && decay < 0.035 => "click",
            Hat => "sizzle",
            Snare => "snap",
            Low(_) => "rumble",
            Sweep(_) | Arc(_) => "whoosh",
            _ if l.kind.is_noise() => "air",
            Chirp => "sweep",
            SawSweep | SquareSweep => "zap",
            _ if decay < 0.03 => "tick",
            Fm => "zing",
            Bell | Modes | Modal("glass" | "metal") => "ring",
            Modal(_) => "knock",
            Pluck => "string",
            _ if f < 160.0 => "sub",
            Saw | Square => "buzz",
            _ if decay > 0.6 * ctx.dur => "tail",
            _ => "tone",
        };
        let n = names.iter().filter(|x| x.trim_end_matches(char::is_numeric) == base).count();
        names.push(if n == 0 { base.into() } else { format!("{base}{}", n + 1) });
    }
    names
}

impl Recipe {
    pub fn of(kinds: &[Kind]) -> Self {
        Recipe {
            layers: kinds.iter().map(|&k| Layer::new(k)).collect(),
            drive: None,
            delay: None,
            reverb: None,
            fade: false,
            saturate: false,
        }
    }

    pub fn genes(&self) -> Vec<f64> {
        let mut v = Vec::new();
        for l in &self.layers {
            v.extend(l.slots().iter().map(|&s| l.g[s]));
        }
        v.extend(self.drive.iter().flatten());
        v.extend(self.delay.iter().flatten());
        v.extend(self.reverb.iter().flatten());
        v
    }

    /// Same balance with the loudest layer at 0 dB, for tidier numbers. Only
    /// equivalent while nothing level-dependent follows the mix.
    pub fn normalize_gains(&mut self) {
        let top = self.layers.iter().map(|l| l.g[GAIN]).fold(0.0, f64::max);
        if self.drive.is_none() {
            self.layers.iter_mut().for_each(|l| l.g[GAIN] += 1.0 - top);
        }
    }

    /// Initial step per gene, relative to the global sigma.
    pub fn gene_scales(&self) -> Vec<f64> {
        let mut v = Vec::new();
        for l in &self.layers {
            v.extend(l.slots().iter().map(|&s| match s {
                F | F2 if matches!(l.kind, Chirp | Kick | SawSweep | SquareSweep) => 0.4,
                F2 | F3 if l.kind == Modes => 0.35,
                F if !l.kind.is_noise() => 0.07,
                OFF => 0.25,
                _ => 1.0,
            }));
        }
        v.resize(self.genes().len(), 1.0);
        v
    }

    pub fn set_genes(&mut self, v: &[f64]) {
        let mut it = v.iter().copied();
        let mut next = || it.next().expect("gene count").clamp(0.0, 1.0);
        for l in &mut self.layers {
            for s in l.slots() {
                l.g[s] = next();
            }
        }
        self.drive.iter_mut().flatten().for_each(|x| *x = next());
        self.delay.iter_mut().flatten().for_each(|x| *x = next());
        self.reverb.iter_mut().flatten().for_each(|x| *x = next());
    }

    /// Structural cost: extra parts must earn their place.
    pub fn parts(&self) -> usize {
        let flags = |l: &Layer| {
            2 + usize::from(l.g[OFF] > 0.0)
                + usize::from(l.gated)
                + usize::from(l.repeat > 1)
                + usize::from(l.filtered)
                + usize::from(l.driven)
        };
        self.layers.iter().map(flags).sum::<usize>()
            + usize::from(self.drive.is_some())
            + usize::from(self.delay.is_some())
            + usize::from(self.reverb.is_some())
    }

    /// Every recipe reachable by deleting exactly one part.
    pub fn simplifications(&self) -> Vec<Recipe> {
        let mut out = Vec::new();
        let mut push = |f: &dyn Fn(&mut Recipe)| {
            let mut r = self.clone();
            f(&mut r);
            if r != *self {
                out.push(r);
            }
        };
        if self.layers.len() > 1 {
            for i in 0..self.layers.len() {
                push(&|r| {
                    r.layers.remove(i);
                });
            }
        }
        push(&|r| r.reverb = None);
        push(&|r| r.delay = None);
        push(&|r| r.drive = None);
        for i in 0..self.layers.len() {
            push(&|r| r.layers[i].filtered = false);
            push(&|r| r.layers[i].driven = false);
            push(&|r| r.layers[i].gated = false);
            push(&|r| r.layers[i].repeat = 1);
            push(&|r| r.layers[i].g[OFF] = 0.0);
        }
        out
    }
}

pub fn unit(rng: &mut Rng) -> f64 {
    0.5 + 0.5 * rng.next_bipolar()
}
pub fn pick<'a, T>(rng: &mut Rng, xs: &'a [T]) -> &'a T {
    &xs[((unit(rng) * xs.len() as f64) as usize).min(xs.len() - 1)]
}
pub fn chance(rng: &mut Rng, p: f64) -> bool {
    unit(rng) < p
}

/// Readability limits checked on the final decompiled text.
pub fn check_limits(code: &str) -> Result<(usize, usize), String> {
    let lines = code.lines().filter(|l| !l.trim().is_empty()).count();
    let params = code.lines().filter(|l| l.trim_start().starts_with("param ")).count();
    if lines > MAX_LINES || params > MAX_PARAMS {
        return Err(format!("{lines} lines / {params} params exceeds the budget"));
    }
    if code.contains("partials(") || code.contains("residual(") {
        return Err("number dump in output".into());
    }
    Ok((lines, params))
}
