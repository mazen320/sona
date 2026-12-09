//! Zero-dependency WebAssembly ABI for `sona` (runs 100% client-side in browsers).
//!
//! Exports:
//!   - `sona_alloc(len) -> ptr`
//!   - `sona_free(ptr, len)`
//!   - `sona_render(req_ptr, req_len) -> u64` (packed `(ptr << 32) | len` UTF-8 JSON)
//!   - `sona_presets() -> u64`                (packed `(ptr << 32) | len` UTF-8 JSON)
//!   - `sona_version() -> u64`                (packed `(ptr << 32) | len` UTF-8 string)

use std::alloc::{Layout, alloc, dealloc};
use std::slice;

use sona::analysis;
use sona::dsl::{self, RenderOptions};
use sona::json::{self, Json, base64_encode};
use sona::png;
use sona::presets::PRESETS;
use sona::wav::{self, WavFormat};

#[unsafe(no_mangle)]
pub extern "C" fn sona_alloc(len: usize) -> *mut u8 {
    let size = len.max(1);
    let layout = match Layout::from_size_align(size, 1) {
        Ok(l) => l,
        Err(_) => return std::ptr::null_mut(),
    };
    unsafe { alloc(layout) }
}

#[unsafe(no_mangle)]
pub extern "C" fn sona_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    let size = len.max(1);
    if let Ok(layout) = Layout::from_size_align(size, 1) {
        unsafe { dealloc(ptr, layout) }
    }
}

fn return_string(s: String) -> u64 {
    let bytes = s.into_bytes();
    let len = bytes.len();
    let ptr = sona_alloc(len);
    if ptr.is_null() {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, len);
    }
    ((ptr as u64) << 32) | (len as u64)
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
pub extern "C" fn sona_render(req_ptr: *const u8, req_len: usize) -> u64 {
    if req_ptr.is_null() || req_len == 0 {
        return return_string(
            Json::obj([("error", Json::str("Empty request"))]).to_compact_string(),
        );
    }
    let slice = unsafe { slice::from_raw_parts(req_ptr, req_len) };
    let req_str = match std::str::from_utf8(slice) {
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
    let opts = RenderOptions {
        sample_rate_override: req
            .get("sample_rate")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
        seed_override: req.get("seed").and_then(|v| v.as_u64()),
    };

    let buf = match dsl::render_source(code, &opts) {
        Ok(b) => b,
        Err(e) => {
            return return_string(Json::obj([("error", Json::str(e))]).to_compact_string());
        }
    };

    let report = analysis::analyze(&buf);
    let wav_bytes = wav::encode_wav(&buf, WavFormat::Pcm16);
    let png_bytes = png::render_proof_png(&buf, &report, title);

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
        ("wav_bytes", Json::num(wav_bytes.len() as f64)),
        ("wav_base64", Json::str(base64_encode(&wav_bytes))),
        ("png_base64", Json::str(base64_encode(&png_bytes))),
        ("peaks_l", Json::Array(peaks_l)),
        ("peaks_r", Json::Array(peaks_r)),
        ("analysis", report.to_json()),
    ]);
    return_string(resp.to_compact_string())
}
