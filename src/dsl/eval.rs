//! Evaluator for `.sona` AST -> stereo `AudioBuffer`.

use std::collections::HashMap;

use crate::dsp::{
    AudioBuffer, DEFAULT_SAMPLE_RATE, LfoShape, MAX_BUFFER_FRAMES, ModCurve, Rng, db_to_linear,
    effects::{self, FilterMode},
    generators::{self, NoiseColor},
    parse_chord_hz, parse_note_hz,
};
use crate::dsl::ast::{Arg, BinOp, Directive, Expr, Program, Span, Stmt, Unit};

#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub sample_rate_override: Option<u32>,
    pub seed_override: Option<u64>,
    pub vars: Vec<(String, String)>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            sample_rate_override: None,
            seed_override: None,
            vars: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
enum Value {
    Audio(AudioBuffer),
    Number(f64, Unit),
    String(String),
    Bool(bool),
    Curve(ModCurve),
}

struct EvalContext {
    sample_rate: u32,
    bpm: f64,
    duration_sec: f64,
    rng: Rng,
    vars: HashMap<String, Value>,
}

impl EvalContext {
    fn to_seconds(&self, val: f64, unit: Unit) -> f64 {
        match unit {
            Unit::Ms => val * 0.001,
            Unit::Sec | Unit::None => val,
            Unit::Beats => val * (60.0 / self.bpm.max(1.0)),
            _ => val,
        }
    }

    fn to_hz(&self, v: &Value, span: Span) -> Result<f64, String> {
        match v {
            Value::Number(n, Unit::KHz) => Ok(*n * 1000.0),
            Value::Number(n, _) => Ok(*n),
            Value::String(s) => parse_note_hz(s).ok_or_else(|| {
                format!(
                    "Line {}, col {}: '{}' is not a valid note (e.g. C4, F#5, Bb2) or frequency",
                    span.line, span.col, s
                )
            }),
            _ => Err(format!(
                "Line {}, col {}: expected frequency in Hz or note name",
                span.line, span.col
            )),
        }
    }

    fn to_gain_linear(&self, v: &Value, span: Span) -> Result<f64, String> {
        match v {
            Value::Number(n, Unit::Db) => Ok(db_to_linear(*n)),
            Value::Number(n, Unit::Percent) => Ok(*n * 0.01),
            Value::Number(n, _) => Ok(*n),
            _ => Err(format!(
                "Line {}, col {}: expected numeric gain or dB value",
                span.line, span.col
            )),
        }
    }

    fn to_num(&self, v: &Value, span: Span) -> Result<(f64, Unit), String> {
        match v {
            Value::Number(n, u) => Ok((*n, *u)),
            _ => Err(format!(
                "Line {}, col {}: expected numeric value",
                span.line, span.col
            )),
        }
    }

    fn to_curve(&self, v: &Value, span: Span) -> Result<ModCurve, String> {
        match v {
            Value::Curve(c) => Ok(c.clone()),
            _ => Ok(ModCurve::Constant(self.to_hz(v, span)?)),
        }
    }

    fn to_audio(&self, v: Value, span: Span) -> Result<AudioBuffer, String> {
        match v {
            Value::Audio(b) => Ok(b),
            _ => Err(format!(
                "Line {}, col {}: expected an audio signal",
                span.line, span.col
            )),
        }
    }
}

struct EvalArgs {
    positional: Vec<(Value, Span)>,
    named: HashMap<String, (Value, Span)>,
}

impl EvalArgs {
    fn get(&self, pos: usize, names: &[&str]) -> Option<&(Value, Span)> {
        for name in names {
            if let Some(v) = self.named.get(*name) {
                return Some(v);
            }
        }
        self.positional.get(pos)
    }

    fn get_named(&self, names: &[&str]) -> Option<&(Value, Span)> {
        for name in names {
            if let Some(v) = self.named.get(*name) {
                return Some(v);
            }
        }
        None
    }
}

pub fn eval_program(program: &Program, opts: &RenderOptions) -> Result<AudioBuffer, String> {
    let mut sample_rate = DEFAULT_SAMPLE_RATE;
    let mut bpm = 120.0f64;
    let mut duration_sec = 1.5f64;
    let mut seed = 1337u64;

    // First pass for bpm/rate/seed so duration in beats uses the declared bpm
    for dir in &program.directives {
        match *dir {
            Directive::Bpm(b, _) => bpm = b.clamp(20.0, 400.0),
            Directive::SampleRate(sr, _) => sample_rate = sr.clamp(8_000, 192_000),
            Directive::Seed(s, _) => seed = s,
            Directive::Duration(_, _, _) => {}
        }
    }
    for dir in &program.directives {
        if let Directive::Duration(val, unit, _) = *dir {
            duration_sec = match unit {
                Unit::Ms => val * 0.001,
                Unit::Beats => val * (60.0 / bpm),
                _ => val,
            }
            .clamp(0.01, 60.0);
        }
    }

    if let Some(sr) = opts.sample_rate_override {
        sample_rate = sr.clamp(8_000, 192_000);
    }
    if let Some(s) = opts.seed_override {
        seed = s;
    }

    let mut ctx = EvalContext {
        sample_rate,
        bpm,
        duration_sec,
        rng: Rng::new(seed),
        vars: HashMap::new(),
    };

    // Bind declared `param` defaults
    for p in &program.params {
        ctx.vars
            .insert(p.name.clone(), Value::Number(p.default_value, p.unit));
    }

    // Apply CLI / MCP / Studio `--var name=value` overrides
    for (name, raw_val) in &opts.vars {
        let parsed = parse_var_override(raw_val, program.params.iter().find(|p| p.name == *name).map(|p| p.unit))?;
        ctx.vars.insert(name.clone(), parsed);
    }

    let mut last_audio: Option<(AudioBuffer, Span)> = None;

    for stmt in &program.statements {
        match stmt {
            Stmt::Let { name, value, .. } => {
                let val = eval_expr(&mut ctx, value)?;
                ctx.vars.insert(name.clone(), val);
            }
            Stmt::Expr(expr) => {
                if let Some((_, prev_span)) = last_audio {
                    return Err(format!(
                        "Line {}, col {}: unused audio expression on line {} would be discarded. Bind layers with `let name = ...` or combine them using `mix(...)` or `+`.",
                        expr.span().line,
                        expr.span().col,
                        prev_span.line
                    ));
                }
                let val = eval_expr(&mut ctx, expr)?;
                match val {
                    Value::Audio(b) => last_audio = Some((b, expr.span())),
                    _ => {
                        return Err(format!(
                            "Line {}, col {}: final expression must produce an audio signal",
                            expr.span().line,
                            expr.span().col
                        ));
                    }
                }
            }
        }
    }

    last_audio.map(|(b, _)| b).ok_or_else(|| {
        "Program produced no audio output (add an audio expression at the end of the script)"
            .to_string()
    })
}

fn eval_args(ctx: &mut EvalContext, args: &[Arg]) -> Result<EvalArgs, String> {
    let mut positional = Vec::new();
    let mut named = HashMap::new();
    for arg in args {
        let val = eval_expr(ctx, &arg.value)?;
        if let Some(ref k) = arg.name {
            named.insert(k.to_ascii_lowercase(), (val, arg.span));
        } else {
            positional.push((val, arg.span));
        }
    }
    Ok(EvalArgs { positional, named })
}

fn eval_expr(ctx: &mut EvalContext, expr: &Expr) -> Result<Value, String> {
    match expr {
        Expr::Number { value, unit, .. } => Ok(Value::Number(*value, *unit)),
        Expr::String { value, .. } => Ok(Value::String(value.clone())),
        Expr::Bool { value, .. } => Ok(Value::Bool(*value)),
        Expr::Ident { name, span } => {
            if let Some(v) = ctx.vars.get(name) {
                return Ok(v.clone());
            }
            // Bare musical note identifier like C4, F#5, Bb2
            if let Some(hz) = parse_note_hz(name) {
                return Ok(Value::Number(hz, Unit::Hz));
            }
            // Common bare keyword identifiers used as enum values
            match name.as_str() {
                "white" | "pink" | "brown" | "exp" | "lin" | "sine" | "saw" | "square" | "tri"
                | "pluck" | "fm" | "bell" | "peak" | "lufs" | "wood" | "glass" | "ceramic"
                | "metal" | "marimba" | "stone" => Ok(Value::String(name.clone())),
                _ => Err(format!(
                    "Line {}, col {}: undefined identifier '{}'",
                    span.line, span.col, name
                )),
            }
        }
        Expr::UnaryNeg { expr, span } => {
            let val = eval_expr(ctx, expr)?;
            match val {
                Value::Number(n, u) => Ok(Value::Number(-n, u)),
                Value::Audio(mut b) => {
                    b.scale(-1.0);
                    Ok(Value::Audio(b))
                }
                _ => Err(format!(
                    "Line {}, col {}: cannot negate this value",
                    span.line, span.col
                )),
            }
        }
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => {
            let lv = eval_expr(ctx, left)?;
            let rv = eval_expr(ctx, right)?;
            eval_binary(ctx, *op, lv, rv, *span)
        }
        Expr::Call { name, args, span } => {
            let ea = eval_args(ctx, args)?;
            eval_call(ctx, name, &ea, *span)
        }
        Expr::Pipe {
            input,
            stage_name,
            args,
            span,
        } => {
            let inp = eval_expr(ctx, input)?;
            let buf = ctx.to_audio(inp, *span)?;
            let ea = eval_args(ctx, args)?;
            let out = eval_stage(ctx, buf, stage_name, &ea, *span)?;
            Ok(Value::Audio(out))
        }
    }
}

fn eval_binary(
    ctx: &EvalContext,
    op: BinOp,
    lv: Value,
    rv: Value,
    span: Span,
) -> Result<Value, String> {
    match (op, lv, rv) {
        (BinOp::Add, Value::Audio(mut a), Value::Audio(b)) => {
            a.add_in_place(&b);
            Ok(Value::Audio(a))
        }
        (BinOp::Sub, Value::Audio(mut a), Value::Audio(b)) => {
            a.sub_in_place(&b);
            Ok(Value::Audio(a))
        }
        (BinOp::Mul, Value::Audio(mut a), Value::Number(n, u)) => {
            let g = ctx.to_gain_linear(&Value::Number(n, u), span)? as f32;
            a.scale(g);
            Ok(Value::Audio(a))
        }
        (BinOp::Mul, Value::Number(n, u), Value::Audio(mut a)) => {
            let g = ctx.to_gain_linear(&Value::Number(n, u), span)? as f32;
            a.scale(g);
            Ok(Value::Audio(a))
        }
        (BinOp::Mul, Value::Audio(a), Value::Audio(b)) => Ok(Value::Audio(a.ring_mod(&b))),
        (BinOp::Div, Value::Audio(mut a), Value::Number(n, _)) => {
            if n.abs() < 1e-12 {
                return Err(format!("Line {}, col {}: division by zero", span.line, span.col));
            }
            a.scale((1.0 / n) as f32);
            Ok(Value::Audio(a))
        }
        (BinOp::Add, Value::Number(a, u1), Value::Number(b, u2)) => {
            Ok(Value::Number(a + b, if u1 != Unit::None { u1 } else { u2 }))
        }
        (BinOp::Sub, Value::Number(a, u1), Value::Number(b, u2)) => {
            Ok(Value::Number(a - b, if u1 != Unit::None { u1 } else { u2 }))
        }
        (BinOp::Mul, Value::Number(a, u1), Value::Number(b, u2)) => {
            Ok(Value::Number(a * b, if u1 != Unit::None { u1 } else { u2 }))
        }
        (BinOp::Div, Value::Number(a, u1), Value::Number(b, _)) => {
            if b.abs() < 1e-12 {
                return Err(format!("Line {}, col {}: division by zero", span.line, span.col));
            }
            Ok(Value::Number(a / b, u1))
        }
        _ => Err(format!(
            "Line {}, col {}: incompatible operands for {:?}",
            span.line, span.col, op
        )),
    }
}

/// Numbers separated by `sep`, ignoring unit suffixes such as `Hz` or `dB`.
fn knot_list(s: &str, sep: char) -> Vec<f64> {
    s.split(sep)
        .map(|t| t.trim().trim_end_matches(|c: char| c.is_ascii_alphabetic()).trim())
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect()
}

fn db_list(s: &str, sep: char) -> Vec<f64> {
    knot_list(s, sep).into_iter().map(db_to_linear).collect()
}

fn eval_voice(ctx: &mut EvalContext, ea: &EvalArgs, sr: u32, frames: usize) -> Result<Value, String> {
    use crate::dsp::shaped::{self, Formant, Pitch, VoiceSpec};
    let pitch = match ea.get(0, &["pitch", "freq", "note", "f0"]) {
        Some((Value::String(s), sp)) if s.contains('>') || s.contains(',') => {
            let k = knot_list(&s.replace(',', ">"), '>');
            if k.is_empty() {
                return Err(format!("Line {}, col {}: voice() pitch knots must look like \"220>230>210\"", sp.line, sp.col));
            }
            Pitch::Knots(k)
        }
        Some((v, sp)) => match ctx.to_curve(v, *sp)? {
            ModCurve::Constant(hz) => Pitch::Knots(vec![hz]),
            c => Pitch::Curve(c),
        },
        None => Pitch::Knots(vec![220.0]),
    };
    let text = |names: &[&str]| match ea.get_named(names) {
        Some((Value::String(s), _)) => Some(s.clone()),
        _ => None,
    };
    let number = |names: &[&str], default: f64| -> Result<f64, String> {
        match ea.get_named(names) {
            Some((v, sp)) => Ok(ctx.to_num(v, *sp)?.0),
            None => Ok(default),
        }
    };
    let seconds = |names: &[&str]| -> Result<Option<f64>, String> {
        match ea.get_named(names) {
            Some((v, sp)) => {
                let (n, u) = ctx.to_num(v, *sp)?;
                Ok(Some(ctx.to_seconds(n, u)))
            }
            None => Ok(None),
        }
    };
    let spec_text = text(&["formants", "vowel"]).unwrap_or_else(|| "a".to_string());
    let mut formants: Vec<Formant> = match shaped::vowel(spec_text.trim()) {
        Some(table) => table.iter().map(|&(hz, width, db)| Formant { hz: vec![hz], width, gain: db_to_linear(db) }).collect(),
        None => spec_text
            .split(',')
            .map(|f| knot_list(f, '>'))
            .filter(|k| !k.is_empty())
            .map(|hz| {
                let mean = hz.iter().sum::<f64>() / hz.len() as f64;
                Formant { hz, width: 40.0 + 0.04 * mean, gain: 1.0 }
            })
            .collect(),
    };
    if formants.is_empty() {
        return Err("voice(): formants must be a vowel (a, e, i, o, u) or Hz like \"520>700, 1500, 2500\"".to_string());
    }
    if let Some(w) = text(&["widths", "bandwidths"]) {
        for (f, w) in formants.iter_mut().zip(knot_list(&w, ',')) {
            f.width = w.max(1.0);
        }
    }
    if let Some(g) = text(&["gains"]) {
        for (f, g) in formants.iter_mut().zip(db_list(&g, ',')) {
            f.gain = g;
        }
    }
    let level = match text(&["level", "levels", "contour"]) {
        Some(l) => db_list(&l.replace(',', ">"), '>'),
        None => vec![1.0],
    };
    let spec = VoiceSpec {
        pitch,
        level: if level.is_empty() { vec![1.0] } else { level },
        formants,
        tilt: number(&["tilt"], 0.6)?.clamp(-1.0, 4.0),
        tune: number(&["tune", "transpose"], 1.0)?.clamp(0.05, 20.0),
    };
    let (attack, decay) = (seconds(&["attack"])?, seconds(&["decay"])?);
    let mut out = shaped::voice(sr, frames, &spec);
    let breath = number(&["breath", "air", "noise"], 0.0)?.clamp(0.0, 4.0);
    if breath > 0.0 {
        let air = shaped::breath(sr, frames, &spec.formants, &mut ctx.rng);
        let level: Vec<f64> = spec.level.iter().map(|v| v.max(1e-5).ln()).collect();
        for (i, (o, a)) in out.iter_mut().zip(air).enumerate() {
            *o += breath * a * shaped::interp(&level, i, frames).exp();
        }
    }
    shape_tail(&mut out, sr, attack, decay);
    Ok(Value::Audio(AudioBuffer::from_mono(sr, out.into_iter().map(|v| v as f32).collect())))
}

/// Optional linear attack and exponential decay (time to fall 40 dB).
fn shape_tail(out: &mut [f64], sr: u32, attack: Option<f64>, decay: Option<f64>) {
    let sr = sr as f64;
    let rise = attack.map_or(0.0, |a| a.max(0.0) * sr);
    let fall = decay.map(|d| (-4.6 / (d.max(0.001) * sr)).exp());
    let mut env = 1.0;
    for (i, o) in out.iter_mut().enumerate() {
        if rise > 0.0 && (i as f64) < rise {
            *o *= i as f64 / rise;
        }
        if let Some(k) = fall {
            *o *= env;
            env *= k;
        }
    }
}

fn eval_texture(ctx: &mut EvalContext, ea: &EvalArgs, sr: u32, frames: usize) -> Result<Value, String> {
    use crate::dsp::shaped;
    let mut gains: Vec<Vec<f64>> = match ea.get(0, &["bands", "gains"]) {
        Some((Value::String(s), _)) => s.split(',').map(|b| db_list(b, '>')).filter(|b| !b.is_empty()).take(32).collect(),
        Some((v, sp)) => vec![vec![1.0]; (ctx.to_num(v, *sp)?.0.round() as usize).clamp(1, 32)],
        None => vec![vec![1.0]; 8],
    };
    if gains.is_empty() {
        gains = vec![vec![1.0]; 8];
    }
    // Colour tilts the bands in dB per octave around 1 kHz.
    let color = match ea.get_named(&["color", "colour", "tilt"]) {
        Some((Value::String(s), sp)) => match s.to_ascii_lowercase().as_str() {
            "white" => 0.0,
            "pink" => -3.0,
            "brown" | "red" => -6.0,
            "blue" => 3.0,
            "violet" | "purple" => 6.0,
            other => {
                return Err(format!(
                    "Line {}, col {}: texture color '{other}' should be white, pink, brown, blue, violet or dB/octave",
                    sp.line, sp.col
                ));
            }
        },
        Some((v, sp)) => ctx.to_num(v, *sp)?.0,
        None => 0.0,
    };
    let count = gains.len();
    if color != 0.0 {
        for (b, g) in gains.iter_mut().enumerate() {
            let tilt = db_to_linear(color * (shaped::band_hz(b, count, sr as f64) / 1000.0).log2());
            g.iter_mut().for_each(|v| *v *= tilt);
        }
    }
    let seed = match ea.get_named(&["seed"]) {
        Some((v, sp)) => ctx.to_num(v, *sp)?.0.max(0.0) as u64,
        None => ctx.rng.next_u64(),
    };
    let seconds = |names: &[&str]| -> Result<Option<f64>, String> {
        match ea.get_named(names) {
            Some((v, sp)) => {
                let (n, u) = ctx.to_num(v, *sp)?;
                Ok(Some(ctx.to_seconds(n, u)))
            }
            None => Ok(None),
        }
    };
    let mut out = shaped::texture(sr, frames, &gains, seed);
    shape_tail(&mut out, sr, seconds(&["attack"])?, seconds(&["decay"])?);
    Ok(Value::Audio(AudioBuffer::from_mono(sr, out.into_iter().map(|v| v as f32).collect())))
}

fn gated(ctx: &EvalContext, ea: &EvalArgs, mut value: Value) -> Result<Value, String> {
    if let (Value::Audio(buf), Some((v, span))) = (&mut value, ea.get_named(&["gate"])) {
        let (n, u) = ctx.to_num(v, *span)?;
        let gate = ctx.to_seconds(n, u).max(0.0);
        let release = match ea.get_named(&["release"]) {
            Some((v, sp)) => {
                let (n, u) = ctx.to_num(v, *sp)?;
                ctx.to_seconds(n, u)
            }
            None => 0.015,
        };
        let sr = buf.sample_rate as f64;
        for i in (gate * sr) as usize..buf.len() {
            let a = crate::dsp::shaped::cutoff(i as f64 / sr, gate, release).0 as f32;
            buf.left[i] *= a;
            buf.right[i] *= a;
        }
    }
    Ok(value)
}

fn resolve_frames(ctx: &EvalContext, ea: &EvalArgs, span: Span) -> Result<usize, String> {
    let (seconds, span) = if let Some((v, sp)) = ea.named.get("dur").or_else(|| ea.named.get("duration")) {
        let (n, u) = ctx.to_num(v, *sp)?;
        (ctx.to_seconds(n, u).clamp(0.005, 60.0), *sp)
    } else {
        (ctx.duration_sec, span)
    };
    let frames = ((seconds * ctx.sample_rate as f64).round() as usize).max(1);
    if frames > MAX_BUFFER_FRAMES {
        return Err(format!(
            "Line {}, col {}: duration exceeds maximum safe buffer length ({} frames at {} Hz)",
            span.line, span.col, MAX_BUFFER_FRAMES, ctx.sample_rate
        ));
    }
    Ok(frames)
}

fn eval_call(ctx: &mut EvalContext, name: &str, ea: &EvalArgs, span: Span) -> Result<Value, String> {
    let sr = ctx.sample_rate;
    let frames = resolve_frames(ctx, ea, span)?;

    match name {
        "sine" => {
            let phase = match ea.get(1, &["phase"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            match ea.get(0, &["freq", "note", "f"]) {
                Some((Value::Curve(c), _)) => {
                    Ok(Value::Audio(generators::sine_mod(sr, frames, c, phase)))
                }
                Some((v, sp)) => Ok(Value::Audio(generators::sine(
                    sr,
                    frames,
                    ctx.to_hz(v, *sp)?,
                    phase,
                ))),
                None => Ok(Value::Audio(generators::sine(sr, frames, 440.0, phase))),
            }
        }
        "saw" => match ea.get(0, &["freq", "note", "f"]) {
            Some((Value::Curve(c), _)) => Ok(Value::Audio(generators::saw_mod(sr, frames, c))),
            Some((v, sp)) => Ok(Value::Audio(generators::saw(sr, frames, ctx.to_hz(v, *sp)?))),
            None => Ok(Value::Audio(generators::saw(sr, frames, 220.0))),
        },
        "square" | "pulse" => {
            let pw = match ea.get(1, &["pw", "width", "duty"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.5,
            };
            match ea.get(0, &["freq", "note", "f"]) {
                Some((Value::Curve(c), _)) => {
                    Ok(Value::Audio(generators::pulse_mod(sr, frames, c, pw)))
                }
                Some((v, sp)) => Ok(Value::Audio(generators::pulse(
                    sr,
                    frames,
                    ctx.to_hz(v, *sp)?,
                    pw,
                ))),
                None => Ok(Value::Audio(generators::pulse(sr, frames, 220.0, pw))),
            }
        }
        "tri" | "triangle" => match ea.get(0, &["freq", "note", "f"]) {
            Some((Value::Curve(c), _)) => Ok(Value::Audio(generators::triangle_mod(sr, frames, c))),
            Some((v, sp)) => Ok(Value::Audio(generators::triangle(
                sr,
                frames,
                ctx.to_hz(v, *sp)?,
            ))),
            None => Ok(Value::Audio(generators::triangle(sr, frames, 220.0))),
        },
        "noise" => {
            let color = match ea.get(0, &["color", "type"]) {
                Some((Value::String(s), _)) => match s.to_ascii_lowercase().as_str() {
                    "pink" => NoiseColor::Pink,
                    "brown" | "red" => NoiseColor::Brown,
                    _ => NoiseColor::White,
                },
                _ => NoiseColor::White,
            };
            Ok(Value::Audio(generators::noise(sr, frames, color, &mut ctx.rng)))
        }
        "fm" => {
            let ratio = match ea.get(1, &["ratio", "mod"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 2.0,
            };
            let index = match ea.get(2, &["index", "depth"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 3.0,
            };
            let mod_decay = match ea.get(3, &["mod_decay", "decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.35,
            };
            match ea.get(0, &["carrier", "freq", "note"]) {
                Some((Value::Curve(c), _)) => Ok(Value::Audio(generators::fm_mod(
                    sr, frames, c, ratio, index, mod_decay,
                ))),
                Some((v, sp)) => Ok(Value::Audio(generators::fm(
                    sr,
                    frames,
                    ctx.to_hz(v, *sp)?,
                    ratio,
                    index,
                    mod_decay,
                ))),
                None => Ok(Value::Audio(generators::fm(
                    sr, frames, 440.0, ratio, index, mod_decay,
                ))),
            }
        }
        "pipe" | "waveguide" => {
            let hz = match ea.get(0, &["freq", "note", "f"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 440.0,
            };
            let number = |i, name: &str, default| -> Result<f64, String> {
                match ea.get(i, &[name]) {
                    Some((v, sp)) => Ok(ctx.to_num(v, *sp)?.0),
                    None => Ok(default),
                }
            };
            let decay = match ea.get(5, &["decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 1.5,
            };
            Ok(Value::Audio(generators::pipe(
                sr, frames, hz, number(1, "breath", 0.12)?, number(2, "jet", 0.45)?,
                number(3, "bright", 0.65)?, number(4, "vibrato", 0.0)?, decay, &mut ctx.rng,
            )))
        }
        "pluck" => {
            let freq = match ea.get(0, &["freq", "note", "f"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 330.0,
            };
            let decay = match ea.get(1, &["decay", "damping"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.993,
            };
            let bright = match ea.get(2, &["brightness", "bright", "tone"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.72,
            };
            Ok(Value::Audio(generators::pluck(
                sr,
                frames,
                freq,
                decay,
                bright,
                &mut ctx.rng,
            )))
        }
        "supersaw" => {
            let freq = match ea.get(0, &["freq", "f", "note"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 220.0,
            };
            let voices = match ea.get(1, &["voices", "n"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0.round().max(1.0) as usize,
                None => 7,
            };
            let detune = match ea.get(2, &["detune", "cents"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 18.0,
            };
            let width = match ea.get(3, &["width", "spread"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.85,
            };
            Ok(Value::Audio(generators::supersaw(
                sr,
                frames,
                freq,
                voices,
                detune,
                width,
                &mut ctx.rng,
            )))
        }
        "sub" => {
            let freq = match ea.get(0, &["freq", "f", "note"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 55.0,
            };
            Ok(Value::Audio(generators::sub_bass(sr, frames, freq)))
        }
        "chirp" | "sweep" => {
            let start = match ea.get(0, &["start", "from"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 1200.0,
            };
            let end = match ea.get(1, &["end", "to"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 140.0,
            };
            let exp = match ea.get(2, &["curve"]) {
                Some((Value::String(s), _)) => s.to_ascii_lowercase() != "lin",
                _ => true,
            };
            Ok(Value::Audio(generators::chirp(sr, frames, start, end, exp)))
        }
        "kick" => {
            let start = match ea.get(0, &["freq", "start"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 155.0,
            };
            let end = match ea.get(1, &["end", "sub"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 44.0,
            };
            let decay = match ea.get(2, &["decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.18,
            };
            let punch = match ea.get(3, &["punch", "drive"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.7,
            };
            Ok(Value::Audio(generators::kick(
                sr, frames, start, end, decay, punch,
            )))
        }
        "snare" => {
            let tone = match ea.get(0, &["tone", "freq"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 195.0,
            };
            let snappy = match ea.get(1, &["snappy", "snap"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.75,
            };
            let decay = match ea.get(2, &["decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.16,
            };
            Ok(Value::Audio(generators::snare(
                sr,
                frames,
                tone,
                snappy,
                decay,
                &mut ctx.rng,
            )))
        }
        "hat" | "hihat" => {
            let decay = match ea.get(0, &["decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.055,
            };
            let metallic = match ea.get(1, &["metallic", "metal"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.8,
            };
            Ok(Value::Audio(generators::hat(
                sr,
                frames,
                decay,
                metallic,
                &mut ctx.rng,
            )))
        }
        "bell" => {
            let freq = match ea.get(0, &["freq", "note"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 880.0,
            };
            let decay = match ea.get(1, &["decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.45,
            };
            Ok(Value::Audio(generators::bell(sr, frames, freq, decay)))
        }
        "modal" => {
            let freq = match ea.get(0, &["freq", "note", "f"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 440.0,
            };
            let material = match ea.get(1, &["material", "mat", "type"]) {
                Some((Value::String(s), _)) => s.clone(),
                _ => "glass".to_string(),
            };
            let decay = match ea.get(2, &["decay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.25,
            };
            let strike = match ea.get(3, &["strike", "hardness", "bright"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.72,
            };
            Ok(Value::Audio(generators::modal(
                sr,
                frames,
                freq,
                &material,
                decay,
                strike,
                &mut ctx.rng,
            )))
        }
        "modes" | "resonator" => {
            let base_hz = match ea.get(0, &["base", "freq", "note", "f"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 440.0,
            };
            let parse_csv = |s: &str| -> Vec<f64> {
                s.split([',', ' ', ';'])
                    .filter(|t| !t.trim().is_empty())
                    .filter_map(|t| t.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite())
                    .collect()
            };
            let ratios = match ea.get(1, &["ratios", "modes"]) {
                Some((Value::String(s), _)) => {
                    let parsed = parse_csv(s);
                    if parsed.is_empty() {
                        vec![1.0, 2.756, 5.404]
                    } else {
                        parsed
                    }
                }
                _ => vec![1.0, 2.756, 5.404, 8.933],
            };
            let decays = match ea.get(2, &["decays"]) {
                Some((Value::String(s), _)) => parse_csv(s),
                _ => Vec::new(),
            };
            let amps = match ea.get(3, &["amps", "gains", "weights"]) {
                Some((Value::String(s), _)) => parse_csv(s),
                _ => Vec::new(),
            };
            let decay_scale = match ea.get(4, &["decay", "damping"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 1.0,
            };
            let attack_sec = match ea.get(5, &["attack"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.001,
            };
            let spread = match ea.get(6, &["spread", "width"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.15,
            };

            let specs: Vec<(f64, f64, f64)> = ratios
                .iter()
                .enumerate()
                .take(32)
                .map(|(idx, &r)| {
                    let d = decays
                        .get(idx)
                        .copied()
                        .unwrap_or_else(|| (0.65 / (1.0 + idx as f64 * 0.45)).max(0.05));
                    let a = amps
                        .get(idx)
                        .copied()
                        .unwrap_or_else(|| 1.0 / (1.0 + idx as f64 * 0.65));
                    (r, d, a)
                })
                .collect();

            let seconds = |names: &[&str], default: f64| -> Result<f64, String> {
                match ea.get_named(names) {
                    Some((v, sp)) => {
                        let (n, u) = ctx.to_num(v, *sp)?;
                        Ok(ctx.to_seconds(n, u))
                    }
                    None => Ok(default),
                }
            };
            let glide = generators::Glide {
                onset: seconds(&["onset", "delay", "at"], 0.0)?,
                ratio: match ea.get_named(&["glide", "end_ratio", "bend"]) {
                    Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                    None => 1.0,
                },
                time: seconds(&["glide_time", "glide_tau"], 0.25 * ctx.duration_sec.max(0.01))?,
            };

            let sweep = match ea.get_named(&["glide_curve"]) {
                Some((Value::String(s), _)) if s == "exp" => true,
                Some((Value::String(s), _)) if s == "settle" => false,
                Some(_) => return Err("modes(): glide_curve must be exp or settle".into()),
                None => false,
            };
            gated(ctx, ea, Value::Audio(generators::modes_with_curve(
                sr,
                frames,
                base_hz,
                &specs,
                attack_sec,
                decay_scale,
                spread,
                glide,
                sweep,
            )))
        }
        "voice" | "vox" => {
            let voice = eval_voice(ctx, ea, sr, frames)?;
            gated(ctx, ea, voice)
        }
        "texture" | "foley_noise" => {
            let texture = eval_texture(ctx, ea, sr, frames)?;
            gated(ctx, ea, texture)
        }
        "partials" | "sms" => {
            let spec = match ea.get(0, &["spec", "tracks", "data"]) {
                Some((Value::String(s), _)) => s.clone(),
                _ => {
                    return Err(format!(
                        "Line {}, col {}: partials(spec, pitch=1, bright=1, width=0.3) requires a partial track string",
                        span.line, span.col
                    ));
                }
            };
            let pitch = match ea.get(1, &["pitch", "tune"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 1.0,
            };
            let bright = match ea.get(2, &["bright", "brightness", "tilt"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 1.0,
            };
            let width = match ea.get(3, &["width", "stereo"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.3,
            };
            Ok(Value::Audio(generators::partials(
                sr,
                frames,
                &spec,
                pitch,
                bright,
                width,
                &mut ctx.rng,
            )))
        }
        "residual" => {
            let env_spec = match ea.get(0, &["env", "spec", "contour"]) {
                Some((Value::String(s), _)) => s.clone(),
                _ => "100,40,10,0".to_string(),
            };
            Ok(Value::Audio(generators::residual(
                sr,
                frames,
                &env_spec,
                &mut ctx.rng,
            )))
        }
        "ramp" => {
            let start = match ea.get(0, &["start", "from"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 200.0,
            };
            let end = match ea.get(1, &["end", "to"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 4000.0,
            };
            let exp = match ea.get(2, &["curve"]) {
                Some((Value::String(s), _)) => s.to_ascii_lowercase() != "lin",
                _ => true,
            };
            Ok(Value::Curve(ModCurve::Sweep {
                start,
                end,
                exponential: exp,
            }))
        }
        "arc" => {
            let start = match ea.get(0, &["start", "from"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 250.0,
            };
            let peak_val = match ea.get(1, &["peak", "mid", "max"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 3200.0,
            };
            let end = match ea.get(2, &["end", "to"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => start,
            };
            let peak_pos = match ea.get(3, &["pos", "at", "peak_pos"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.35,
            };
            Ok(Value::Curve(ModCurve::Arc {
                start,
                peak_val,
                end,
                peak_pos,
            }))
        }
        "lfo" => {
            let rate = match ea.get(0, &["rate", "freq"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 1.0,
            };
            let min = match ea.get(1, &["min", "lo", "from"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 200.0,
            };
            let max = match ea.get(2, &["max", "hi", "to"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 2400.0,
            };
            let shape = match ea.get(3, &["shape", "wave"]) {
                Some((Value::String(s), _)) => match s.to_ascii_lowercase().as_str() {
                    "tri" | "triangle" => LfoShape::Triangle,
                    "saw" => LfoShape::Saw,
                    _ => LfoShape::Sine,
                },
                _ => LfoShape::Sine,
            };
            let phase = match ea.get(4, &["phase"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            Ok(Value::Curve(ModCurve::Lfo {
                rate_hz: rate,
                min,
                max,
                shape,
                phase,
            }))
        }
        "pad" | "chord" => {
            let chord = match ea.get(0, &["chord", "notes", "note"]) {
                Some((Value::String(s), _)) => s.clone(),
                _ => "Cmaj7".to_string(),
            };
            let detune = match ea.get(1, &["detune"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 12.0,
            };
            let voices = match ea.get(2, &["voices"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0.round() as usize,
                None => 4,
            };
            Ok(Value::Audio(generators::pad(
                sr,
                frames,
                &chord,
                detune,
                voices,
                &mut ctx.rng,
            )?))
        }
        "silence" => Ok(Value::Audio(AudioBuffer::silence(sr, frames))),
        "mix" => {
            if ea.positional.is_empty() {
                return Err(format!(
                    "Line {}, col {}: mix() expects at least one audio argument",
                    span.line, span.col
                ));
            }
            let mut acc = AudioBuffer::silence(sr, 0);
            for (v, sp) in &ea.positional {
                let b = ctx.to_audio(v.clone(), *sp)?;
                acc.add_in_place(&b);
            }
            Ok(Value::Audio(acc))
        }
        "at" => {
            let (off_v, off_sp) = ea.get(0, &["time", "offset", "at"]).ok_or_else(|| {
                format!(
                    "Line {}, col {}: at(offset, signal) requires an offset",
                    span.line, span.col
                )
            })?;
            let (n, u) = ctx.to_num(off_v, *off_sp)?;
            let offset_sec = ctx.to_seconds(n, u).max(0.0);
            let offset_frames = (offset_sec * sr as f64).round() as usize;
            let (sig_v, sig_sp) = ea.get(1, &["signal", "sound"]).ok_or_else(|| {
                format!(
                    "Line {}, col {}: at(offset, signal) requires an audio signal",
                    span.line, span.col
                )
            })?;
            let sig = ctx.to_audio(sig_v.clone(), *sig_sp)?;
            let total = offset_frames.saturating_add(sig.len());
            if total > MAX_BUFFER_FRAMES {
                return Err(format!(
                    "Line {}, col {}: at() offset exceeds maximum safe buffer length ({} frames)",
                    span.line, span.col, MAX_BUFFER_FRAMES
                ));
            }
            let mut out = AudioBuffer::silence(sr, total);
            out.mix_at(&sig, offset_frames, 1.0);
            Ok(Value::Audio(out))
        }
        "repeat" => {
            let count = match ea.get(0, &["count", "times"]) {
                Some((v, sp)) => (ctx.to_num(v, *sp)?.0.round() as usize).clamp(1, 128),
                None => 4,
            };
            let interval_sec = match ea.get(1, &["interval", "step", "every"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u).max(0.005)
                }
                None => 60.0 / ctx.bpm,
            };
            let (sig_v, sig_sp) = ea.get(2, &["signal", "sound"]).ok_or_else(|| {
                format!(
                    "Line {}, col {}: repeat(count, interval, signal) requires a signal",
                    span.line, span.col
                )
            })?;
            let sig = ctx.to_audio(sig_v.clone(), *sig_sp)?;
            let step_frames = (interval_sec * sr as f64).round() as usize;
            let total = (count.saturating_sub(1))
                .saturating_mul(step_frames)
                .saturating_add(sig.len());
            if total > MAX_BUFFER_FRAMES {
                return Err(format!(
                    "Line {}, col {}: repeat() total length exceeds maximum safe buffer ({} frames)",
                    span.line, span.col, MAX_BUFFER_FRAMES
                ));
            }
            let mut out = AudioBuffer::silence(sr, total);
            for k in 0..count {
                out.mix_at(&sig, k * step_frames, 1.0);
            }
            Ok(Value::Audio(out))
        }
        "stereo" => {
            let (lv, lsp) = ea.get(0, &["left", "l"]).ok_or_else(|| {
                format!("Line {}, col {}: stereo(left, right) requires left signal", span.line, span.col)
            })?;
            let (rv, rsp) = ea.get(1, &["right", "r"]).ok_or_else(|| {
                format!("Line {}, col {}: stereo(left, right) requires right signal", span.line, span.col)
            })?;
            let lb = ctx.to_audio(lv.clone(), *lsp)?;
            let rb = ctx.to_audio(rv.clone(), *rsp)?;
            let n = lb.len().max(rb.len());
            let mut left = vec![0.0f32; n];
            let mut right = vec![0.0f32; n];
            for i in 0..n {
                left[i] = lb.left.get(i).copied().unwrap_or(0.0);
                right[i] = rb.right.get(i).copied().unwrap_or(0.0);
            }
            Ok(Value::Audio(AudioBuffer {
                sample_rate: sr,
                left,
                right,
            }))
        }
        "seq" => eval_seq(ctx, ea, span),
        "pattern" => eval_pattern(ctx, ea, span),
        _ => Err(format!(
            "Line {}, col {}: unknown generator or function '{}'. Try sine, saw, square, tri, noise, fm, pluck, chirp, kick, snare, hat, bell, pad, seq, pattern, mix, at, repeat, stereo.",
            span.line, span.col, name
        )),
    }
}

/// Melodic/chord step sequencer: `seq("C4 E4 G4 B4 . G4 E4 C4", step=0.25b, synth="pluck")`
fn eval_seq(ctx: &mut EvalContext, ea: &EvalArgs, span: Span) -> Result<Value, String> {
    let notes_str = match ea.get(0, &["notes", "melody"]) {
        Some((Value::String(s), _)) => s.clone(),
        _ => {
            return Err(format!(
                "Line {}, col {}: seq() requires a notes string like \"C4 E4 G4 B4\"",
                span.line, span.col
            ));
        }
    };
    let step_sec = match ea.get(1, &["step", "rate"]) {
        Some((v, sp)) => {
            let (n, u) = ctx.to_num(v, *sp)?;
            // If bare number, interpret as fraction of a beat (e.g. 0.5 or 1/4 -> beats)
            match u {
                Unit::None => n * (60.0 / ctx.bpm),
                _ => ctx.to_seconds(n, u),
            }
            .max(0.02)
        }
        None => (60.0 / ctx.bpm) * 0.5, // eighth note default
    };
    let custom_voice: Option<AudioBuffer> = match ea.get(2, &["synth", "voice", "timbre", "sample"])
    {
        Some((Value::Audio(buf), _)) => Some(buf.clone()),
        _ => None,
    };
    let synth = match ea.get(2, &["synth", "voice", "timbre"]) {
        Some((Value::String(s), _)) => s.to_ascii_lowercase(),
        _ => "pluck".to_string(),
    };
    let root_hz = match ea.get_named(&["root", "base"]) {
        Some((v, sp)) => ctx.to_hz(v, *sp)?,
        None => 261.625565, // C4 default root for custom voice pitching
    };
    let gate = match ea.get(3, &["gate", "length"]) {
        Some((v, sp)) => ctx.to_num(v, *sp)?.0.clamp(0.1, 4.0),
        None => 1.2,
    };
    let swing = match ea.get(4, &["swing"]) {
        Some((v, sp)) => ctx.to_num(v, *sp)?.0.clamp(0.0, 0.45),
        None => 0.0,
    };
    let humanize_sec = match ea.get(5, &["humanize", "jitter"]) {
        Some((v, sp)) => {
            let (n, u) = ctx.to_num(v, *sp)?;
            ctx.to_seconds(n, u).clamp(0.0, 0.05)
        }
        None => 0.0,
    };

    let tokens: Vec<&str> = notes_str.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(Value::Audio(AudioBuffer::silence(ctx.sample_rate, 1)));
    }
    let sr = ctx.sample_rate;
    let step_frames = (step_sec * sr as f64).round() as usize;

    // Dedicated monophonic TB-303 Acid engine (`synth="acid"|"acid303"|"303"`):
    // supports `~` slide/glide prefix and `!` accent suffix with per-step resonant ladder envelope!
    if custom_voice.is_none() && matches!(synth.as_str(), "acid" | "acid303" | "303") {
        let cutoff_hz = match ea.get_named(&["cutoff", "freq"]) {
            Some((v, sp)) => ctx.to_hz(v, *sp)?,
            None => 720.0,
        };
        let resonance = match ea.get_named(&["res", "resonance", "q"]) {
            Some((v, sp)) => ctx.to_num(v, *sp)?.0,
            None => 0.65,
        };
        let env_mod_hz = match ea.get_named(&["env_mod", "mod", "sweep"]) {
            Some((v, sp)) => ctx.to_hz(v, *sp)?,
            None => 2600.0,
        };
        let decay_sec = match ea.get_named(&["decay"]) {
            Some((v, sp)) => {
                let (n, u) = ctx.to_num(v, *sp)?;
                ctx.to_seconds(n, u)
            }
            None => (step_sec * 1.15).clamp(0.06, 0.45),
        };
        let drive_amt = match ea.get_named(&["drive", "overdrive"]) {
            Some((v, sp)) => ctx.to_num(v, *sp)?.0,
            None => 2.2,
        };

        let mut acid_steps = Vec::with_capacity(tokens.len());
        for tok in &tokens {
            if *tok == "." || *tok == "-" || *tok == "_" {
                acid_steps.push(generators::AcidStep {
                    freq: None,
                    slide: false,
                    accent: false,
                });
                continue;
            }
            let mut s = *tok;
            let slide = if let Some(rest) = s.strip_prefix('~') {
                s = rest;
                true
            } else {
                false
            };
            let accent = if let Some(rest) = s.strip_suffix('!') {
                s = rest;
                true
            } else {
                false
            };
            let freqs = parse_chord_hz(s, 3).ok_or_else(|| {
                format!(
                    "Line {}, col {}: invalid note '{}' in acid seq()",
                    span.line, span.col, tok
                )
            })?;
            acid_steps.push(generators::AcidStep {
                freq: freqs.first().copied(),
                slide,
                accent,
            });
        }
        return Ok(Value::Audio(generators::acid303_sequence(
            sr,
            &acid_steps,
            step_frames,
            gate,
            cutoff_hz,
            resonance,
            env_mod_hz,
            decay_sec,
            drive_amt,
            swing,
            humanize_sec,
            &mut ctx.rng,
        )));
    }

    let note_frames = ((step_sec * gate * sr as f64).round() as usize).max(64);
    let extra_groove = ((step_sec * swing + humanize_sec) * sr as f64).ceil() as usize;
    let max_voice_tail = custom_voice
        .as_ref()
        .map(|b| b.len().min(sr as usize * 4))
        .unwrap_or(note_frames)
        .max(note_frames);
    let total_frames = tokens
        .len()
        .saturating_mul(step_frames)
        .saturating_add(max_voice_tail)
        .saturating_add(extra_groove);
    if total_frames > MAX_BUFFER_FRAMES {
        return Err(format!(
            "Line {}, col {}: seq() exceeds maximum safe buffer length ({} frames)",
            span.line, span.col, MAX_BUFFER_FRAMES
        ));
    }
    let mut out = AudioBuffer::silence(sr, total_frames);

    for (idx, tok) in tokens.iter().enumerate() {
        if *tok == "." || *tok == "-" || *tok == "_" {
            continue;
        }
        let mut s = *tok;
        if let Some(rest) = s.strip_prefix('~') {
            s = rest;
        }
        let accent_boost = if let Some(rest) = s.strip_suffix('!') {
            s = rest;
            1.32f32
        } else {
            1.0f32
        };
        let freqs = parse_chord_hz(s, 4).ok_or_else(|| {
            format!(
                "Line {}, col {}: invalid note/chord '{}' in seq()",
                span.line, span.col, tok
            )
        })?;
        let swing_off = if idx % 2 == 1 {
            (step_frames as f64 * swing).round() as isize
        } else {
            0
        };
        let hum_off = if humanize_sec > 0.0 {
            (ctx.rng.next_bipolar() * humanize_sec * sr as f64).round() as isize
        } else {
            0
        };
        let vel_jitter = if humanize_sec > 0.0 {
            (1.0 + ctx.rng.next_bipolar() * 0.08) as f32
        } else {
            1.0
        };
        let pos = ((idx * step_frames) as isize + swing_off + hum_off).max(0) as usize;
        let gain = 0.7 / (freqs.len() as f64).sqrt();
        for f in freqs {
            let mut voice = if let Some(ref sample_buf) = custom_voice {
                let ratio = (f / root_hz.max(20.0)).clamp(0.125, 8.0);
                effects::pitch_resample(sample_buf, ratio, max_voice_tail)
            } else {
                match synth.as_str() {
                    "sine" => {
                        let mut b = generators::sine(sr, note_frames, f, 0.0);
                        effects::envelope(&mut b, 0.006, step_sec * 0.7, 0.15, 0.06);
                        b
                    }
                    "sub" => {
                        let mut b = generators::sub_bass(sr, note_frames, f);
                        effects::envelope(&mut b, 0.004, step_sec * 0.75, 0.35, 0.05);
                        b
                    }
                    "saw" => {
                        let mut b = generators::saw(sr, note_frames, f);
                        effects::svf_filter(&mut b, FilterMode::LowPass, (f * 5.0).min(6000.0), 1.4);
                        effects::envelope(&mut b, 0.008, step_sec * 0.65, 0.2, 0.08);
                        b
                    }
                    "supersaw" => {
                        let mut b = generators::supersaw(sr, note_frames, f, 7, 18.0, 0.85, &mut ctx.rng);
                        effects::svf_filter(&mut b, FilterMode::LowPass, (f * 6.5).min(8500.0), 1.1);
                        effects::envelope(&mut b, 0.008, step_sec * 0.75, 0.35, 0.10);
                        b
                    }
                    "square" | "chip" => {
                        let mut b = generators::pulse(sr, note_frames, f, 0.25);
                        effects::envelope(&mut b, 0.002, step_sec * 0.5, 0.25, 0.04);
                        b
                    }
                    "fm" => {
                        let mut b = generators::fm(sr, note_frames, f, 2.0, 2.8, step_sec * 0.6);
                        effects::envelope(&mut b, 0.003, step_sec * 0.8, 0.1, 0.08);
                        b
                    }
                    "bell" => generators::bell(sr, note_frames, f, step_sec * 1.1),
                    _ => {
                        let mut b = generators::pluck(sr, note_frames, f, 0.994, 0.72, &mut ctx.rng);
                        effects::fade(&mut b, 0.002, 0.025);
                        b
                    }
                }
            };
            voice.scale(gain as f32 * vel_jitter * accent_boost);
            out.mix_at(&voice, pos, 1.0);
        }
    }

    Ok(Value::Audio(out))
}

/// Step-trigger pattern sequencer: `pattern("x...x..x..x.x...", kick(), step=0.25b, swing=0.15, humanize=8ms)`
fn eval_pattern(ctx: &mut EvalContext, ea: &EvalArgs, span: Span) -> Result<Value, String> {
    let steps = match ea.get(0, &["steps", "pattern", "grid"]) {
        Some((Value::String(s), _)) => s.clone(),
        _ => {
            return Err(format!(
                "Line {}, col {}: pattern() requires a step string like \"x...x...\"",
                span.line, span.col
            ));
        }
    };
    let (sig_v, sig_sp) = ea.get(1, &["sound", "signal"]).ok_or_else(|| {
        format!(
            "Line {}, col {}: pattern(steps, sound) requires an audio sound",
            span.line, span.col
        )
    })?;
    let sound = ctx.to_audio(sig_v.clone(), *sig_sp)?;
    let step_sec = match ea.get(2, &["step", "rate"]) {
        Some((v, sp)) => {
            let (n, u) = ctx.to_num(v, *sp)?;
            match u {
                Unit::None => n * (60.0 / ctx.bpm),
                _ => ctx.to_seconds(n, u),
            }
            .max(0.015)
        }
        None => (60.0 / ctx.bpm) * 0.25, // 16th note default
    };
    let swing = match ea.get(3, &["swing"]) {
        Some((v, sp)) => ctx.to_num(v, *sp)?.0.clamp(0.0, 0.45),
        None => 0.0,
    };
    let humanize_sec = match ea.get(4, &["humanize", "jitter"]) {
        Some((v, sp)) => {
            let (n, u) = ctx.to_num(v, *sp)?;
            ctx.to_seconds(n, u).clamp(0.0, 0.05)
        }
        None => 0.0,
    };

    let chars: Vec<char> = steps.chars().filter(|c| !c.is_whitespace() && *c != '|').collect();
    let sr = ctx.sample_rate;
    let step_frames = (step_sec * sr as f64).round() as usize;
    let extra_groove = ((step_sec * swing + humanize_sec) * sr as f64).ceil() as usize;
    let total = chars
        .len()
        .saturating_mul(step_frames)
        .saturating_add(sound.len())
        .saturating_add(extra_groove);
    if total > MAX_BUFFER_FRAMES {
        return Err(format!(
            "Line {}, col {}: pattern() exceeds maximum safe buffer length ({} frames)",
            span.line, span.col, MAX_BUFFER_FRAMES
        ));
    }
    let mut out = AudioBuffer::silence(sr, total);

    for (i, ch) in chars.iter().enumerate() {
        let base_vel = match ch {
            'X' => 1.0f32,
            'x' => 0.85,
            'o' => 0.55,
            'g' => 0.3, // ghost note!
            _ => continue,
        };
        let swing_off = if i % 2 == 1 {
            (step_frames as f64 * swing).round() as isize
        } else {
            0
        };
        let hum_off = if humanize_sec > 0.0 {
            (ctx.rng.next_bipolar() * humanize_sec * sr as f64).round() as isize
        } else {
            0
        };
        let vel = if humanize_sec > 0.0 {
            (base_vel * (1.0 + ctx.rng.next_bipolar() * 0.1) as f32).clamp(0.1, 1.0)
        } else {
            base_vel
        };
        let pos = ((i * step_frames) as isize + swing_off + hum_off).max(0) as usize;
        out.mix_at(&sound, pos, vel);
    }
    Ok(Value::Audio(out))
}

fn eval_stage(
    ctx: &EvalContext,
    mut buf: AudioBuffer,
    name: &str,
    ea: &EvalArgs,
    span: Span,
) -> Result<AudioBuffer, String> {
    match name {
        "env" | "adsr" => {
            let attack = match ea.get(0, &["attack", "a"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.005,
            };
            let decay = match ea.get(1, &["decay", "d"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.15,
            };
            let sustain = match ea.get(2, &["sustain", "s"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            let release = match ea.get(3, &["release", "r"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.05,
            };
            effects::envelope(&mut buf, attack, decay, sustain, release);
            Ok(buf)
        }
        "fade" => {
            let fi = match ea.get(0, &["in"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.01,
            };
            let fo = match ea.get(1, &["out"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.05,
            };
            effects::fade(&mut buf, fi, fo);
            Ok(buf)
        }
        "lpf" | "lowpass" => {
            let cutoff = match ea.get(0, &["cutoff", "freq", "f"]) {
                Some((v, sp)) => ctx.to_curve(v, *sp)?,
                None => ModCurve::Constant(2000.0),
            };
            let q = match ea.get(1, &["q", "res"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.707,
            };
            effects::svf_filter_mod(&mut buf, FilterMode::LowPass, &cutoff, q);
            Ok(buf)
        }
        "hpf" | "highpass" => {
            let cutoff = match ea.get(0, &["cutoff", "freq", "f"]) {
                Some((v, sp)) => ctx.to_curve(v, *sp)?,
                None => ModCurve::Constant(200.0),
            };
            let q = match ea.get(1, &["q", "res"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.707,
            };
            effects::svf_filter_mod(&mut buf, FilterMode::HighPass, &cutoff, q);
            Ok(buf)
        }
        "bpf" | "bandpass" => {
            let cutoff = match ea.get(0, &["cutoff", "freq", "f"]) {
                Some((v, sp)) => ctx.to_curve(v, *sp)?,
                None => ModCurve::Constant(1000.0),
            };
            let q = match ea.get(1, &["q", "res"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 1.5,
            };
            effects::svf_filter_mod(&mut buf, FilterMode::BandPass, &cutoff, q);
            Ok(buf)
        }
        "notch" => {
            let cutoff = match ea.get(0, &["cutoff", "freq", "f"]) {
                Some((v, sp)) => ctx.to_curve(v, *sp)?,
                None => ModCurve::Constant(1000.0),
            };
            let q = match ea.get(1, &["q", "res"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 2.0,
            };
            effects::svf_filter_mod(&mut buf, FilterMode::Notch, &cutoff, q);
            Ok(buf)
        }
        "ladder" | "moog" => {
            let cutoff = match ea.get(0, &["cutoff", "freq", "f"]) {
                Some((v, sp)) => ctx.to_curve(v, *sp)?,
                None => ModCurve::Constant(1200.0),
            };
            let res = match ea.get(1, &["res", "resonance", "q"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.45,
            };
            effects::ladder_filter_mod(&mut buf, &cutoff, res);
            Ok(buf)
        }
        "compress" | "comp" => {
            let thresh = match ea.get(0, &["threshold", "thresh"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => -16.0,
            };
            let ratio = match ea.get(1, &["ratio"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 4.0,
            };
            let attack = match ea.get(2, &["attack", "a"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.008,
            };
            let release = match ea.get(3, &["release", "r"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.08,
            };
            let makeup = match ea.get(4, &["makeup", "gain"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 2.0,
            };
            effects::compress(&mut buf, thresh, ratio, attack, release, makeup);
            Ok(buf)
        }
        "sidechain" | "duck" => {
            let (trig_v, trig_sp) = ea.get(0, &["trigger", "key", "sidechain"]).ok_or_else(|| {
                format!(
                    "Line {}, col {}: sidechain(trigger, threshold=-18dB, ratio=6, release=120ms) requires a trigger audio signal",
                    span.line, span.col
                )
            })?;
            let trigger = ctx.to_audio(trig_v.clone(), *trig_sp)?;
            let thresh = match ea.get(1, &["threshold", "thresh"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => -18.0,
            };
            let ratio = match ea.get(2, &["ratio", "depth"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 6.0,
            };
            let release = match ea.get(3, &["release", "r"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.12,
            };
            let attack = match ea.get(4, &["attack", "a"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.003,
            };
            effects::sidechain(&mut buf, &trigger, thresh, ratio, attack, release);
            Ok(buf)
        }
        "seamless" => {
            let xf = match ea.get(0, &["crossfade", "fade", "time"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.18,
            };
            effects::seamless(&mut buf, xf);
            Ok(buf)
        }
        "drive" | "saturate" => {
            let amt = match ea.get(0, &["amount", "drive"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 2.0,
            };
            effects::drive(&mut buf, amt);
            Ok(buf)
        }
        "bitcrush" | "crush" => {
            let bits = match ea.get(0, &["bits"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 8.0,
            };
            let rate = match ea.get(1, &["rate", "freq"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 11025.0,
            };
            effects::bitcrush(&mut buf, bits, rate);
            Ok(buf)
        }
        "gain" | "amp" => {
            let g = match ea.get(0, &["gain", "db", "level"]) {
                Some((v, sp)) => ctx.to_gain_linear(v, *sp)?,
                None => 1.0,
            };
            buf.scale(g as f32);
            Ok(buf)
        }
        "pan" => {
            let pos = match ea.get(0, &["pos", "pan"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            effects::pan(&mut buf, pos);
            Ok(buf)
        }
        "width" => {
            let amt = match ea.get(0, &["amount", "width"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 1.3,
            };
            effects::width(&mut buf, amt);
            Ok(buf)
        }
        "chorus" => {
            let rate = match ea.get(0, &["rate"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 1.2,
            };
            let depth = match ea.get(1, &["depth"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    match u {
                        Unit::Sec => n * 1000.0,
                        _ => n,
                    }
                }
                None => 4.5,
            };
            let mix = match ea.get(2, &["mix"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.4,
            };
            effects::chorus(&mut buf, rate, depth, mix);
            Ok(buf)
        }
        "delay" | "echo" => {
            let time = match ea.get(0, &["time", "delay"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.22,
            };
            let fb = match ea.get(1, &["feedback", "fb"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.35,
            };
            let mix = match ea.get(2, &["mix"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.35,
            };
            let pingpong = match ea.get(3, &["pingpong", "pp"]) {
                Some((Value::Bool(b), _)) => *b,
                _ => true,
            };
            effects::delay(&mut buf, time, fb, mix, pingpong);
            Ok(buf)
        }
        "reverb" | "verb" => {
            let room = match ea.get(0, &["room", "size"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.55,
            };
            let damp = match ea.get(1, &["damp", "damping"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.45,
            };
            let mix = match ea.get(2, &["mix"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.3,
            };
            effects::reverb(&mut buf, room, damp, mix);
            Ok(buf)
        }
        "eq" => {
            let low_db = match ea.get(0, &["low", "bass", "lo"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            let mid_db = match ea.get(1, &["mid", "mids"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            let high_db = match ea.get(2, &["high", "treble", "hi", "air"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            let low_hz = match ea.get_named(&["low_freq", "lf"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 140.0,
            };
            let mid_hz = match ea.get_named(&["mid_freq", "mf"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 1000.0,
            };
            let high_hz = match ea.get_named(&["high_freq", "hf"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 6500.0,
            };
            effects::eq(&mut buf, low_db, mid_db, high_db, low_hz, mid_hz, high_hz);
            Ok(buf)
        }
        "transient" => {
            let attack = match ea.get(0, &["attack", "punch", "atk"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.6,
            };
            let sustain = match ea.get(1, &["sustain", "tail", "sus"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.0,
            };
            effects::transient(&mut buf, attack, sustain);
            Ok(buf)
        }
        "formant" => {
            let shape = match ea.get(0, &["vowel", "shape", "mode"]) {
                Some((Value::String(s), _)) => s.clone(),
                _ => "growl".to_string(),
            };
            let mix = match ea.get(1, &["mix"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.85,
            };
            let shift = match ea.get(2, &["shift", "scale"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 1.0,
            };
            effects::formant(&mut buf, &shape, mix, shift);
            Ok(buf)
        }
        "comb" => {
            let freq = match ea.get(0, &["freq", "f", "pitch"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 220.0,
            };
            let fb = match ea.get(1, &["feedback", "fb"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.72,
            };
            let damp = match ea.get(2, &["damp", "damping"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.35,
            };
            let mix = match ea.get(3, &["mix"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.55,
            };
            effects::comb(&mut buf, freq, fb, damp, mix);
            Ok(buf)
        }
        "haas" => {
            let delay_ms = match ea.get(0, &["delay", "time", "ms"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    match u {
                        Unit::None => n,
                        _ => ctx.to_seconds(n, u) * 1000.0,
                    }
                }
                None => 12.0,
            };
            let mix = match ea.get(1, &["mix"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.75,
            };
            effects::haas(&mut buf, delay_ms, mix);
            Ok(buf)
        }
        "tremolo" => {
            let rate = match ea.get(0, &["rate"]) {
                Some((v, sp)) => ctx.to_hz(v, *sp)?,
                None => 5.0,
            };
            let depth = match ea.get(1, &["depth"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => 0.5,
            };
            effects::tremolo(&mut buf, rate, depth);
            Ok(buf)
        }
        "reverse" => {
            effects::reverse(&mut buf);
            Ok(buf)
        }
        "trim" => {
            let start = match ea.get(0, &["start", "from"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => 0.0,
            };
            let end = match ea.get(1, &["end", "to"]) {
                Some((v, sp)) => {
                    let (n, u) = ctx.to_num(v, *sp)?;
                    ctx.to_seconds(n, u)
                }
                None => buf.duration_sec(),
            };
            effects::trim(&mut buf, start, end);
            Ok(buf)
        }
        "loop" => {
            let times = match ea.get(0, &["times", "count"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0.round() as usize,
                None => 2,
            }
            .clamp(1, 32);
            if buf.len().saturating_mul(times) > MAX_BUFFER_FRAMES {
                return Err(format!(
                    "Line {}, col {}: loop({}) exceeds maximum safe buffer length ({} frames)",
                    span.line, span.col, times, MAX_BUFFER_FRAMES
                ));
            }
            effects::repeat_loop(&mut buf, times);
            Ok(buf)
        }
        "normalize" | "norm" => {
            match ea.get(0, &["target", "lufs", "peak"]) {
                Some((Value::Number(v, Unit::Lufs), _)) => effects::normalize_lufs(&mut buf, *v),
                Some((Value::Number(v, Unit::Db), _)) => effects::normalize_peak(&mut buf, *v),
                Some((Value::Number(v, _), _)) => effects::normalize_lufs(&mut buf, *v),
                _ => effects::normalize_lufs(&mut buf, -14.0),
            }
            // Optional static headroom for high-crest percussion: don't drive
            // the downstream lookahead limiter into reshaping the attack.
            if let Some((v, sp)) = ea.get_named(&["ceiling"]) {
                let ceiling = ctx.to_num(v, *sp)?.0.min(0.0);
                if buf.peak_linear() > db_to_linear(ceiling) {
                    effects::normalize_peak(&mut buf, ceiling);
                }
            }
            Ok(buf)
        }
        "limit" | "limiter" => {
            let ceiling = match ea.get(0, &["ceiling", "threshold", "max"]) {
                Some((v, sp)) => ctx.to_num(v, *sp)?.0,
                None => -1.0,
            };
            effects::limit(&mut buf, ceiling);
            Ok(buf)
        }
        _ => Err(format!(
            "Line {}, col {}: unknown processor '|>' stage '{}'. Try env, fade, lpf, hpf, bpf, notch, ladder, drive, bitcrush, gain, pan, width, chorus, delay, reverb, tremolo, reverse, trim, loop, normalize, limit.",
            span.line, span.col, name
        )),
    }
}

fn parse_var_override(raw: &str, default_unit: Option<Unit>) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("true") {
        return Ok(Value::Bool(true));
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Ok(Value::Bool(false));
    }
    let tokens = crate::dsl::lexer::tokenize(trimmed)?;
    match tokens.as_slice() {
        [t, eof] if matches!(eof.kind, crate::dsl::lexer::TokenKind::Eof) => match &t.kind {
            crate::dsl::lexer::TokenKind::Number(v, u) => {
                let unit = if *u == Unit::None {
                    default_unit.unwrap_or(Unit::None)
                } else {
                    *u
                };
                Ok(Value::Number(*v, unit))
            }
            crate::dsl::lexer::TokenKind::String(s) | crate::dsl::lexer::TokenKind::Ident(s) => {
                Ok(Value::String(s.clone()))
            }
            _ => Err(format!("Invalid --var value '{}'", raw)),
        },
        [neg, t, eof]
            if matches!(neg.kind, crate::dsl::lexer::TokenKind::Minus)
                && matches!(eof.kind, crate::dsl::lexer::TokenKind::Eof) =>
        {
            if let crate::dsl::lexer::TokenKind::Number(v, u) = &t.kind {
                let unit = if *u == Unit::None {
                    default_unit.unwrap_or(Unit::None)
                } else {
                    *u
                };
                Ok(Value::Number(-*v, unit))
            } else {
                Err(format!("Invalid --var value '{}'", raw))
            }
        }
        _ => Ok(Value::String(trimmed.to_string())),
    }
}
