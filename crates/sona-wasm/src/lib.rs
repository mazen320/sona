//! Zero-dependency WebAssembly ABI for `sona` (runs 100% client-side in browsers).
//!
//! Exports:
//!   - `sona_alloc(len) -> ptr`
//!   - `sona_free(ptr, len)`
//!   - `sona_render(req_ptr, req_len) -> u64`   (packed `(ptr << 32) | len` UTF-8 JSON)
//!   - `sona_judge(req_ptr, req_len) -> u64`    (JSON render request or raw WAV -> JSON critique)
//!   - `sona_reverse(wav_ptr, wav_len) -> u64`  (raw WAV bytes -> JSON with `.sona` code + match % + diff PNG)
//!   - `sona_presets() -> u64`                  (packed `(ptr << 32) | len` UTF-8 JSON)
//!   - `sona_version() -> u64`                  (packed `(ptr << 32) | len` UTF-8 string)

use std::cell::RefCell;
use std::collections::HashMap;

// Compile the same engine sources as the native library without a Cargo dependency.
#[path = "../../../src/lib.rs"]
mod engine;
pub use engine::*;

use crate::decompile::ddsp::{self as ddsp_fit, Strategy};
use crate::dsl::RenderOptions;
use crate::json::{Json, base64_encode};
use crate::presets::PRESETS;
use crate::reverse::{ReverseMode, ReverseOptions};
use crate::wav::WavFormat;

thread_local! {
    static BYTES: RefCell<HashMap<usize, Box<[u8]>>> = RefCell::default();
    static PATCH: RefCell<Option<dsl::ast::Program>> = const { RefCell::new(None) };
    static PCM: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

fn keep_bytes(mut bytes: Box<[u8]>) -> *mut u8 {
    let ptr = bytes.as_mut_ptr();
    BYTES.with_borrow_mut(|buffers| buffers.insert(ptr as usize, bytes));
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_alloc(len: usize) -> *mut u8 {
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(len.max(1)).is_err() {
        return std::ptr::null_mut();
    }
    bytes.resize(len.max(1), 0);
    keep_bytes(bytes.into_boxed_slice())
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_free(ptr: *mut u8, len: usize) {
    BYTES.with_borrow_mut(|buffers| {
        if buffers
            .get(&(ptr as usize))
            .is_some_and(|bytes| bytes.len() == len.max(1))
        {
            buffers.remove(&(ptr as usize));
        }
    });
}

fn read_bytes(ptr: *const u8, len: usize) -> Option<Vec<u8>> {
    BYTES.with_borrow(|buffers| Some(buffers.get(&(ptr as usize))?.get(..len)?.to_vec()))
}

fn return_string(s: String) -> u64 {
    let len = s.len();
    let ptr = keep_bytes(s.into_bytes().into_boxed_slice());
    ((ptr as u64) << 32) | len as u64
}

fn return_error(error: impl Into<String>) -> u64 {
    return_string(Json::obj([("error", Json::str(error.into()))]).to_compact_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_version() -> u64 {
    return_string(env!("CARGO_PKG_VERSION").to_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_presets() -> u64 {
    let list: Vec<Json> = PRESETS
        .iter()
        .map(|p| {
            Json::obj([
                ("name", Json::str(p.name)),
                ("category", Json::str(p.category)),
                ("description", Json::str(p.description)),
                ("code", Json::str(p.code)),
            ])
        })
        .collect();
    return_string(Json::Array(list).to_compact_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_judge(req_ptr: *const u8, req_len: usize) -> u64 {
    let Some(bytes) = read_bytes(req_ptr, req_len) else {
        return return_error("Invalid judge request buffer");
    };
    let result = if bytes.starts_with(b"RIFF") {
        wav::decode_wav(&bytes).and_then(|audio| judge::judge_audio(&audio, "auto").map(|r| r.to_json()))
    } else {
        std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())
            .and_then(json::parse)
            .and_then(|req| judge::request(&req))
    };
    match result {
        Ok(report) => return_string(report.to_compact_string()),
        Err(e) => return_error(e),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_render(req_ptr: *const u8, req_len: usize) -> u64 {
    if req_ptr.is_null() || req_len == 0 {
        return return_string(
            Json::obj([("error", Json::str("Empty request"))]).to_compact_string(),
        );
    }
    let Some(bytes) = read_bytes(req_ptr, req_len) else {
        return return_error("Invalid request buffer");
    };
    let req_str = match std::str::from_utf8(&bytes) {
        Ok(s) => s,
        Err(_) => {
            return return_string(
                Json::obj([("error", Json::str("Invalid UTF-8 request"))]).to_compact_string(),
            );
        }
    };
    let req = match json::parse(req_str) {
        Ok(v) => v,
        Err(e) => {
            return return_string(
                Json::obj([("error", Json::str(format!("Invalid JSON: {}", e)))])
                    .to_compact_string(),
            );
        }
    };
    let code = match req.get("code").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => {
            return return_string(
                Json::obj([("error", Json::str("Missing 'code' field"))]).to_compact_string(),
            );
        }
    };
    let title = req
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("WASM PATCH");
    let include_png = req
        .get("include_png")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut vars = Vec::new();
    if let Some(Json::Object(entries)) = req.get("vars") {
        for (k, v) in entries {
            if let Some(s) = v.as_str() {
                vars.push((k.clone(), s.to_string()));
            } else if let Some(n) = v.as_f64() {
                vars.push((k.clone(), format!("{}", n)));
            }
        }
    }

    let opts = RenderOptions {
        sample_rate_override: req
            .get("sample_rate")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
        seed_override: req.get("seed").and_then(|v| v.as_u64()),
        vars,
    };

    let params_json = match dsl::extract_params(code) {
        Ok(ps) => Json::Array(
            ps.into_iter()
                .map(|p| {
                    Json::obj([
                        ("name", Json::str(p.name)),
                        ("default", Json::num(p.default_value)),
                        ("unit", Json::str(dsl::unit_suffix(p.unit))),
                        ("min", p.min.map(Json::num).unwrap_or(Json::Null)),
                        ("max", p.max.map(Json::num).unwrap_or(Json::Null)),
                    ])
                })
                .collect(),
        ),
        Err(_) => Json::Array(Vec::new()),
    };

    let buf = match dsl::render_source(code, &opts) {
        Ok(b) => b,
        Err(e) => {
            return return_string(Json::obj([("error", Json::str(e))]).to_compact_string());
        }
    };

    let report = analysis::analyze(&buf);
    let wav_bytes = wav::encode_wav(&buf, WavFormat::Pcm16);
    let png_b64 = if include_png {
        Json::str(base64_encode(&png::render_proof_png(&buf, &report, title)))
    } else {
        Json::Null
    };

    let bins = 300usize;
    let mut peaks_l = Vec::with_capacity(bins);
    let mut peaks_r = Vec::with_capacity(bins);
    let total = buf.len();
    for b in 0..bins {
        let s0 = (b * total) / bins;
        let s1 = (((b + 1) * total) / bins).max(s0 + 1).min(total);
        let mut ml = 0.0f32;
        let mut mr = 0.0f32;
        for i in s0..s1 {
            ml = ml.max(buf.left[i].abs());
            mr = mr.max(buf.right[i].abs());
        }
        peaks_l.push(Json::num(((ml as f64) * 1000.0).round() / 1000.0));
        peaks_r.push(Json::num(((mr as f64) * 1000.0).round() / 1000.0));
    }

    let resp = Json::obj([
        ("ok", Json::Bool(true)),
        ("wav_bytes", Json::num(wav_bytes.len() as f64)),
        ("wav_base64", Json::str(base64_encode(&wav_bytes))),
        ("png_base64", png_b64),
        ("peaks_l", Json::Array(peaks_l)),
        ("peaks_r", Json::Array(peaks_r)),
        ("params", params_json),
        ("analysis", report.to_json()),
    ]);
    return_string(resp.to_compact_string())
}

/// Reverse-engineer raw WAV bytes into editable parameterized `.sona` code 100% client-side in WASM.
/// Defaults to `HiFi` SMS mode; use `sona_reverse_mode(ptr, len, 1)` for compact `Synth` patch mode.
#[unsafe(no_mangle)]
pub extern "C" fn sona_reverse(wav_ptr: *const u8, wav_len: usize) -> u64 {
    sona_reverse_mode(wav_ptr, wav_len, 0)
}

/// Flags 2 (direct gain genes) and 3 (fit and distill) return an experimental
/// code-only response. Flags 0 and 1 retain the existing reverse response, and
/// flag 4 fits the DDSP bank (`modes()` / `voice()` / `texture()` layers).
/// Flag 5 compares a screened bank and a short gradient recipe on the judge.
#[unsafe(no_mangle)]
pub extern "C" fn sona_reverse_mode(wav_ptr: *const u8, wav_len: usize, mode_flag: u32) -> u64 {
    if wav_ptr.is_null() || wav_len < 44 {
        return return_string(
            Json::obj([("error", Json::str("Invalid or empty WAV buffer"))]).to_compact_string(),
        );
    }
    let ddsp_strategy = match mode_flag {
        2 => Some(Strategy::Direct),
        3 => Some(Strategy::Distill),
        _ => None,
    };
    if ddsp_strategy.is_some() && wav_len > 4 * 1024 * 1024 {
        return return_string(
            Json::obj([("error", Json::str("DDSP WAV exceeds 4 MiB"))]).to_compact_string(),
        );
    }
    let Some(wav_bytes) = read_bytes(wav_ptr, wav_len) else {
        return return_error("Invalid WAV buffer");
    };
    let reference = match wav::decode_wav(&wav_bytes) {
        Ok(b) => b,
        Err(e) => {
            return return_string(
                Json::obj([("error", Json::str(format!("WAV decode failed: {}", e)))])
                    .to_compact_string(),
            );
        }
    };
    if let Some(strategy) = ddsp_strategy {
        let response = match ddsp_fit::decompile(&reference, strategy) {
            Ok(code) => Json::obj([("ok", Json::Bool(true)), ("code", Json::str(code))]),
            Err(error) => Json::obj([("error", Json::str(error))]),
        };
        return return_string(response.to_compact_string());
    }

    let (mode, effort) = match mode_flag {
        1 => (ReverseMode::Synth, 0.25),
        4 => (ReverseMode::Bank, 0.05),
        5 => (ReverseMode::Auto, 0.05),
        _ => (ReverseMode::HiFi, 0.25),
    };
    let res = match reverse::reverse_audio(
        &reference,
        &ReverseOptions {
            mode,
            max_iters: 42,
            effort,
            label: "dropped.wav".to_string(),
        },
    ) {
        Ok(r) => r,
        Err(e) => {
            return return_string(Json::obj([("error", Json::str(e))]).to_compact_string());
        }
    };

    let badge = format!("{}X COMP", res.compression_ratio.round() as u64);
    let diff_png = png::render_compare_png(
        &reference,
        &res.reconstructed,
        &res.comparison,
        &format!("DROPPED WAV -> {}", res.archetype),
        Some(&badge),
    );
    let rec_wav = wav::encode_wav(&res.reconstructed, WavFormat::Pcm16);

    let resp = Json::obj([
        ("ok", Json::Bool(true)),
        ("archetype", Json::str(&res.archetype)),
        ("code", Json::str(&res.code)),
        ("iterations", Json::num(res.iterations as f64)),
        (
            "compression_ratio",
            Json::num((res.compression_ratio * 10.0).round() / 10.0),
        ),
        ("wav_base64", Json::str(base64_encode(&rec_wav))),
        ("diff_png_base64", Json::str(base64_encode(&diff_png))),
        ("comparison", res.comparison.to_json()),
    ]);
    return_string(resp.to_compact_string())
}

/// Compile and audition a patch before replacing the current live program.
#[unsafe(no_mangle)]
pub extern "C" fn sona_impact_compile(ptr: *const u8, len: usize) -> u64 {
    let result = (|| {
        let bytes = read_bytes(ptr, len).ok_or("Invalid patch buffer")?;
        let code = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        let program = dsl::parser::parse(code)?;
        render_impact(&program, [0.65, 1.0, 1.0, 0.08])?;
        PATCH.with_borrow_mut(|patch| *patch = Some(program));
        Ok::<_, String>(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => return_error(error),
    }
}

const IMPACT_RATE: u32 = 24_000;

fn render_impact(
    program: &dsl::ast::Program,
    controls: [f32; 4],
) -> Result<crate::dsp::AudioBuffer, String> {
    let vars = ["force", "damping", "size", "room"]
        .into_iter()
        .zip(controls)
        .filter(|(name, _)| program.params.iter().any(|param| param.name == *name))
        .map(|(name, value)| (name.to_owned(), value.to_string()))
        .collect();
    dsl::eval::eval_program(
        program,
        &RenderOptions {
            sample_rate_override: Some(IMPACT_RATE),
            seed_override: None,
            vars,
        },
    )
}

/// Return packed (left-channel pointer, frames). Right channel follows left.
/// Borrowed PCM remains valid until the next successful trigger.
#[unsafe(no_mangle)]
pub extern "C" fn sona_impact_trigger(force: f32, damping: f32, size: f32, room: f32) -> u64 {
    let controls = [force, damping, size, room];
    if !controls.iter().all(|value| value.is_finite()) {
        return 0;
    }
    let Some(buffer) = PATCH.with_borrow(|patch| render_impact(patch.as_ref()?, controls).ok())
    else {
        return 0;
    };
    PCM.with_borrow_mut(|pcm| {
        pcm.clear();
        pcm.extend_from_slice(&buffer.left);
        pcm.extend_from_slice(&buffer.right);
        ((pcm.as_ptr() as u64) << 32) | buffer.len() as u64
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_impact_rate() -> u32 {
    IMPACT_RATE
}

/// Fit two uploaded takes, returning only editable source and fit metadata.
#[unsafe(no_mangle)]
pub extern "C" fn sona_impact_fit(
    soft: *const u8,
    soft_len: usize,
    hard: *const u8,
    hard_len: usize,
) -> u64 {
    let result = (|| {
        let decode = |ptr, len| {
            if len > 4 * 1024 * 1024 {
                return Err("Each take must be 4 MiB or smaller".to_string());
            }
            let bytes = read_bytes(ptr, len).ok_or("Invalid take buffer")?;
            wav::decode_wav(&bytes)
        };
        crate::machine::fit_sound_machine(
            &[decode(soft, soft_len)?],
            &[decode(hard, hard_len)?],
            &crate::machine::FitOptions {
                label: "Custom material".into(),
                duration_sec: Some(0.65),
                ..Default::default()
            },
        )
    })();
    match result {
        Ok(fit) => return_string(fit.to_json().to_compact_string()),
        Err(error) => return_error(error),
    }
}
