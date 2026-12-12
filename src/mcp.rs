//! Pure-Rust Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio.
//! Exposes `sona_render`, `sona_inspect`, `sona_judge`, `sona_compare`, `sona_reverse`, `sona_fit_machine`, `sona_presets`, `sona_validate`, `sona_dsl_reference`.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

use crate::analysis;
use crate::dsl::{self, RenderOptions};
use crate::json::{self, Json, base64_encode};
use crate::machine::{self, FitOptions};
use crate::png;
use crate::presets::{PRESETS, find_preset};
use crate::reverse::{self, ReverseMode, ReverseOptions};
use crate::wav::{self, WavFormat};

pub fn run_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = line_res.map_err(|e| format!("stdin read error: {}", e))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(trimmed) {
            writeln!(out, "{}", resp.to_compact_string())
                .map_err(|e| format!("stdout write error: {}", e))?;
            out.flush().map_err(|e| format!("stdout flush error: {}", e))?;
        }
    }
    Ok(())
}

/// Pure function handling a single JSON-RPC 2.0 message (also directly unit-testable!).
pub fn handle_jsonrpc_line(line: &str) -> Option<Json> {
    let msg = match json::parse(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(rpc_error(Json::Null, -32700, &format!("Parse error: {}", e)));
        }
    };

    let id = msg.get("id").cloned();
    let method = match msg.get("method").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            return id.map(|req_id| rpc_error(req_id, -32600, "Missing method"));
        }
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| Json::obj([] as [(&str, Json); 0]));

    // Notifications (no id) do not receive responses
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Json::Null);

    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2025-11-25");
            let result = Json::obj([
                ("protocolVersion", Json::str(client_ver)),
                (
                    "capabilities",
                    Json::obj([
                        ("tools", Json::obj([("listChanged", Json::Bool(false))])),
                        ("resources", Json::obj([("listChanged", Json::Bool(false))])),
                    ]),
                ),
                (
                    "serverInfo",
                    Json::obj([
                        ("name", Json::str("sona")),
                        ("version", Json::str(env!("CARGO_PKG_VERSION"))),
                    ]),
                ),
            ]);
            Some(rpc_ok(req_id, result))
        }
        "ping" => Some(rpc_ok(req_id, Json::obj([] as [(&str, Json); 0]))),
        "tools/list" => Some(rpc_ok(req_id, Json::obj([("tools", tools_schema())]))),
        "resources/list" => Some(rpc_ok(
            req_id,
            Json::obj([(
                "resources",
                Json::arr([Json::obj([
                    ("uri", Json::str("sona://dsl-reference")),
                    ("name", Json::str("sona DSL Reference")),
                    ("mimeType", Json::str("text/markdown")),
                    (
                        "description",
                        Json::str("Complete syntax, generators, DSP effects, and mastering guide for .sona audio scripts"),
                    ),
                ])]),
            )]),
        )),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri == "sona://dsl-reference" {
                Some(rpc_ok(
                    req_id,
                    Json::obj([(
                        "contents",
                        Json::arr([Json::obj([
                            ("uri", Json::str(uri)),
                            ("mimeType", Json::str("text/markdown")),
                            ("text", Json::str(dsl::dsl_reference())),
                        ])]),
                    )]),
                ))
            } else {
                Some(rpc_error(req_id, -32602, &format!("Unknown resource '{}'", uri)))
            }
        }
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| Json::obj([] as [(&str, Json); 0]));
            let result = call_tool(name, &args);
            Some(rpc_ok(req_id, result))
        }
        _ => Some(rpc_error(
            req_id,
            -32601,
            &format!("Method not found: {}", method),
        )),
    }
}

fn call_tool(name: &str, args: &Json) -> Json {
    match name {
        "sona_render" => tool_render(args),
        "sona_inspect" => tool_inspect(args),
        "sona_judge" => match tool_judge(args) {
            Ok(report) => tool_text(&report.to_compact_string(), false),
            Err(err) => tool_text(&err, true),
        },
        "sona_compare" => tool_compare(args),
        "sona_reverse" => tool_reverse(args),
        "sona_fit_machine" => tool_fit_machine(args),
        "sona_presets" => tool_presets(args),
        "sona_validate" => tool_validate(args),
        "sona_dsl_reference" => tool_text(dsl::dsl_reference(), false),
        _ => tool_text(&format!("Unknown tool '{}'", name), true),
    }
}

fn tool_judge(args: &Json) -> Result<Json, String> {
    use crate::judge;
    let arg = |name| args.get(name).and_then(Json::as_str);
    let role = arg("role").unwrap_or("auto");
    let report = if let Some(path) = arg("wav_path") {
        judge::files::input(path, role)?
    } else {
        let code = match arg("preset") {
            Some(preset) => find_preset(preset).ok_or("Unknown preset")?.code,
            None => arg("code").ok_or("Provide wav_path, preset or code")?,
        };
        judge::judge_source(code, &RenderOptions::default(), role)?
    };
    Ok(judge::files::finish(report, arg("ref"), arg("taste"))?.to_json())
}

fn tool_render(args: &Json) -> Json {
    let source = if let Some(preset_name) = args.get("preset").and_then(|v| v.as_str()) {
        match find_preset(preset_name) {
            Some(p) => p.code.to_string(),
            None => return tool_text(&format!("Unknown preset '{}'", preset_name), true),
        }
    } else if let Some(code) = args.get("code").and_then(|v| v.as_str()) {
        code.to_string()
    } else {
        return tool_text("Provide either 'code' (.sona script) or 'preset' name", true);
    };

    let sample_rate_override = args
        .get("sample_rate")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32);
    let seed_override = args.get("seed").and_then(|v| v.as_u64());
    let include_proof_image = args
        .get("include_proof_image")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut vars = Vec::new();
    if let Some(Json::Object(entries)) = args.get("vars") {
        for (k, v) in entries {
            if let Some(s) = v.as_str() {
                vars.push((k.clone(), s.to_string()));
            } else if let Some(n) = v.as_f64() {
                vars.push((k.clone(), format!("{}", n)));
            }
        }
    }

    let opts = RenderOptions {
        sample_rate_override,
        seed_override,
        vars,
    };

    let buf = match dsl::render_source(&source, &opts) {
        Ok(b) => b,
        Err(e) => return tool_text(&format!("Compile/render error: {}", e), true),
    };

    let report = analysis::analyze(&buf);
    let wav_bytes = wav::encode_wav(&buf, WavFormat::Pcm16);
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .or_else(|| args.get("preset").and_then(|v| v.as_str()))
        .unwrap_or("MCP RENDER");

    let mut written_wav: Option<String> = None;
    if let Some(wav_path) = args.get("output_wav").and_then(|v| v.as_str()) {
        if let Some(parent) = Path::new(wav_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(wav_path, &wav_bytes) {
            return tool_text(&format!("Failed to write WAV '{}': {}", wav_path, e), true);
        }
        written_wav = Some(wav_path.to_string());
    }

    let png_bytes = if include_proof_image || args.get("output_png").is_some() {
        Some(png::render_proof_png(&buf, &report, title))
    } else {
        None
    };

    let mut written_png: Option<String> = None;
    if let (Some(png_path), Some(bytes)) = (
        args.get("output_png").and_then(|v| v.as_str()),
        png_bytes.as_ref(),
    ) {
        if let Some(parent) = Path::new(png_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(png_path, bytes) {
            return tool_text(&format!("Failed to write PNG '{}': {}", png_path, e), true);
        }
        written_png = Some(png_path.to_string());
    }

    let verify_rep = match args.get("verify").and_then(|v| v.as_str()) {
        Some(rules) => match analysis::verify_report(&report, rules) {
            Ok(v) => Some(v),
            Err(e) => return tool_text(&format!("Verify parse error: {}", e), true),
        },
        None => None,
    };

    let mut summary_fields = vec![
        ("status", Json::str("ok")),
        ("wav_bytes", Json::num(wav_bytes.len() as f64)),
        (
            "output_wav",
            written_wav.map(Json::String).unwrap_or(Json::Null),
        ),
        (
            "output_png",
            written_png.map(Json::String).unwrap_or(Json::Null),
        ),
        ("analysis", report.to_json()),
    ];
    let verify_failed = verify_rep.as_ref().map(|v| !v.passed).unwrap_or(false);
    if let Some(v) = verify_rep {
        summary_fields.push(("verify", v.to_json()));
    }
    let summary = Json::obj(summary_fields);

    let mut content = vec![Json::obj([
        ("type", Json::str("text")),
        ("text", Json::str(summary.to_pretty_string())),
    ])];

    if include_proof_image {
        if let Some(bytes) = png_bytes {
            content.push(Json::obj([
                ("type", Json::str("image")),
                ("data", Json::str(base64_encode(&bytes))),
                ("mimeType", Json::str("image/png")),
            ]));
        }
    }

    Json::obj([
        ("content", Json::Array(content)),
        ("isError", Json::Bool(verify_failed)),
    ])
}

fn tool_inspect(args: &Json) -> Json {
    let path = match args.get("wav_path").and_then(|v| v.as_str()) {
        Some(p) => p,
        None => return tool_text("Missing required argument 'wav_path'", true),
    };
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => return tool_text(&format!("Could not read '{}': {}", path, e), true),
    };
    let raw_buf = match wav::decode_wav(&bytes) {
        Ok(b) => b,
        Err(e) => return tool_text(&format!("WAV decode error: {}", e), true),
    };
    let from_ms = args.get("from_ms").and_then(|v| v.as_f64());
    let to_ms = args.get("to_ms").and_then(|v| v.as_f64());
    let (buf, report) = if from_ms.is_some() || to_ms.is_some() {
        match analysis::analyze_window(&raw_buf, from_ms, to_ms) {
            Ok(pair) => pair,
            Err(e) => return tool_text(&e, true),
        }
    } else {
        let rep = analysis::analyze(&raw_buf);
        (raw_buf, rep)
    };
    let verify_rep = match args.get("verify").and_then(|v| v.as_str()) {
        Some(rules) => match analysis::verify_report(&report, rules) {
            Ok(v) => Some(v),
            Err(e) => return tool_text(&format!("Verify parse error: {}", e), true),
        },
        None => None,
    };
    let verify_failed = verify_rep.as_ref().map(|v| !v.passed).unwrap_or(false);
    let include_img = args
        .get("include_proof_image")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let payload = if let Some(v) = verify_rep {
        Json::obj([("analysis", report.to_json()), ("verify", v.to_json())])
    } else {
        report.to_json()
    };

    let mut content = vec![Json::obj([
        ("type", Json::str("text")),
        ("text", Json::str(payload.to_pretty_string())),
    ])];

    if include_img || args.get("output_png").is_some() {
        let png_bytes = png::render_proof_png(&buf, &report, path);
        if let Some(out_png) = args.get("output_png").and_then(|v| v.as_str()) {
            let _ = fs::write(out_png, &png_bytes);
        }
        if include_img {
            content.push(Json::obj([
                ("type", Json::str("image")),
                ("data", Json::str(base64_encode(&png_bytes))),
                ("mimeType", Json::str("image/png")),
            ]));
        }
    }

    Json::obj([
        ("content", Json::Array(content)),
        ("isError", Json::Bool(verify_failed)),
    ])
}

fn tool_compare(args: &Json) -> Json {
    let ref_buf = if let Some(ref_path) = args.get("reference_wav").and_then(|v| v.as_str()) {
        let bytes = match fs::read(ref_path) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Could not read reference '{}': {}", ref_path, e), true),
        };
        match wav::decode_wav(&bytes) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Reference WAV decode error: {}", e), true),
        }
    } else if let Some(preset_name) = args.get("reference_preset").and_then(|v| v.as_str()) {
        let preset = match find_preset(preset_name) {
            Some(p) => p,
            None => return tool_text(&format!("Unknown reference preset '{}'", preset_name), true),
        };
        match dsl::render_source(preset.code, &RenderOptions::default()) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Reference render error: {}", e), true),
        }
    } else {
        return tool_text("Provide 'reference_wav' or 'reference_preset'", true);
    };

    let cand_buf = if let Some(cand_path) = args.get("candidate_wav").and_then(|v| v.as_str()) {
        let bytes = match fs::read(cand_path) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Could not read candidate '{}': {}", cand_path, e), true),
        };
        match wav::decode_wav(&bytes) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Candidate WAV decode error: {}", e), true),
        }
    } else if let Some(code) = args.get("code").and_then(|v| v.as_str()) {
        match dsl::render_source(code, &RenderOptions::default()) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Candidate compile/render error: {}", e), true),
        }
    } else if let Some(preset_name) = args.get("candidate_preset").and_then(|v| v.as_str()) {
        let preset = match find_preset(preset_name) {
            Some(p) => p,
            None => return tool_text(&format!("Unknown candidate preset '{}'", preset_name), true),
        };
        match dsl::render_source(preset.code, &RenderOptions::default()) {
            Ok(b) => b,
            Err(e) => return tool_text(&format!("Candidate render error: {}", e), true),
        }
    } else {
        return tool_text("Provide 'candidate_wav', 'code', or 'candidate_preset'", true);
    };

    let from_ms = args.get("from_ms").and_then(|v| v.as_f64());
    let to_ms = args.get("to_ms").and_then(|v| v.as_f64());
    let (r_buf, c_buf, report) = if from_ms.is_some() || to_ms.is_some() {
        match analysis::compare_window(&ref_buf, &cand_buf, from_ms, to_ms) {
            Ok(triple) => triple,
            Err(e) => return tool_text(&e, true),
        }
    } else {
        let rep = analysis::compare(&ref_buf, &cand_buf);
        (ref_buf, cand_buf, rep)
    };

    let include_img = args
        .get("include_proof_image")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut content = vec![Json::obj([
        ("type", Json::str("text")),
        ("text", Json::str(report.to_json().to_pretty_string())),
    ])];
    if include_img || args.get("output_png").is_some() {
        let png_bytes = png::render_compare_png(&r_buf, &c_buf, &report, "MCP COMPARE", None);
        if let Some(out_png) = args.get("output_png").and_then(|v| v.as_str()) {
            let _ = fs::write(out_png, &png_bytes);
        }
        if include_img {
            content.push(Json::obj([
                ("type", Json::str("image")),
                ("data", Json::str(base64_encode(&png_bytes))),
                ("mimeType", Json::str("image/png")),
            ]));
        }
    }
    Json::obj([("content", Json::Array(content)), ("isError", Json::Bool(false))])
}

fn tool_reverse(args: &Json) -> Json {
    let wav_path = match args.get("wav_path").and_then(|v| v.as_str()) {
        Some(p) => p,
        None => return tool_text("Missing required argument 'wav_path'", true),
    };
    let bytes = match fs::read(wav_path) {
        Ok(b) => b,
        Err(e) => return tool_text(&format!("Could not read '{}': {}", wav_path, e), true),
    };
    let reference = match wav::decode_wav(&bytes) {
        Ok(b) => b,
        Err(e) => return tool_text(&format!("WAV decode error: {}", e), true),
    };
    let mode = match args.get("mode").and_then(|v| v.as_str()) {
        Some(m) => match ReverseMode::parse(m) {
            Ok(v) => v,
            Err(e) => return tool_text(&e, true),
        },
        None => ReverseMode::HiFi,
    };
    let max_iters = args
        .get("max_iters")
        .and_then(|v| v.as_u64())
        .unwrap_or(48)
        .clamp(12, 160) as usize;
    let effort = args
        .get("effort")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.20)
        .clamp(0.05, 2.0);
    let label = Path::new(wav_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(wav_path)
        .to_string();

    let res = match reverse::reverse_audio(&reference, &ReverseOptions { mode, max_iters, effort, label }) {
        Ok(r) => r,
        Err(e) => return tool_text(&format!("Reverse synthesis error: {}", e), true),
    };

    if let Some(out_sona) = args.get("output_sona").and_then(|v| v.as_str()) {
        let _ = fs::write(out_sona, &res.code);
    }

    let include_img = args
        .get("include_proof_image")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut content = vec![Json::obj([
        ("type", Json::str("text")),
        ("text", Json::str(res.to_json().to_pretty_string())),
    ])];

    if include_img || args.get("output_png").is_some() {
        let badge = format!("{}X COMP", res.compression_ratio.round() as u64);
        let diff_png = png::render_compare_png(
            &reference,
            &res.reconstructed,
            &res.comparison,
            &format!("{} -> {}", wav_path, res.archetype),
            Some(&badge),
        );
        if let Some(out_png) = args.get("output_png").and_then(|v| v.as_str()) {
            let _ = fs::write(out_png, &diff_png);
        }
        if include_img {
            content.push(Json::obj([
                ("type", Json::str("image")),
                ("data", Json::str(base64_encode(&diff_png))),
                ("mimeType", Json::str("image/png")),
            ]));
        }
    }

    Json::obj([("content", Json::Array(content)), ("isError", Json::Bool(false))])
}

fn tool_fit_machine(args: &Json) -> Json {
    let read_paths = |key: &str| -> Result<Vec<String>, String> {
        let Some(val) = args.get(key) else {
            return Ok(Vec::new());
        };
        match val {
            Json::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let s = item
                        .as_str()
                        .ok_or_else(|| format!("All entries in '{}' must be file path strings", key))?;
                    out.push(s.to_string());
                }
                Ok(out)
            }
            Json::String(s) => Ok(vec![s.clone()]),
            _ => Err(format!("'{}' must be an array of WAV file paths", key)),
        }
    };

    let soft_paths = match read_paths("soft_wavs") {
        Ok(v) if !v.is_empty() => v,
        Ok(_) => return tool_text("Provide at least one path in 'soft_wavs'", true),
        Err(e) => return tool_text(&e, true),
    };
    let hard_paths = match read_paths("hard_wavs") {
        Ok(v) => v,
        Err(e) => return tool_text(&e, true),
    };

    let load_all = |paths: &[String]| -> Result<Vec<crate::dsp::AudioBuffer>, String> {
        let mut bufs = Vec::with_capacity(paths.len());
        for p in paths {
            let bytes = fs::read(p).map_err(|e| format!("Failed to read '{}': {}", p, e))?;
            let buf = wav::decode_wav(&bytes)
                .map_err(|e| format!("Failed to decode WAV '{}': {}", p, e))?;
            bufs.push(buf);
        }
        Ok(bufs)
    };

    let soft_bufs = match load_all(&soft_paths) {
        Ok(v) => v,
        Err(e) => return tool_text(&e, true),
    };
    let hard_bufs = match load_all(&hard_paths) {
        Ok(v) => v,
        Err(e) => return tool_text(&e, true),
    };

    let opts = FitOptions {
        label: args
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("object")
            .to_string(),
        duration_sec: args.get("duration_sec").and_then(|v| v.as_f64()),
        max_modes: args
            .get("max_modes")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize)
            .unwrap_or(8),
    };

    let res = match machine::fit_sound_machine(&soft_bufs, &hard_bufs, &opts) {
        Ok(r) => r,
        Err(e) => return tool_text(&e, true),
    };

    if let Some(out_path) = args.get("output_sona").and_then(|v| v.as_str()) {
        if let Some(parent) = Path::new(out_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(out_path, &res.code) {
            return tool_text(&format!("Failed writing '{}': {}", out_path, e), true);
        }
    }

    let preview_qa = match dsl::render_source(&res.code, &RenderOptions::default()) {
        Ok(buf) => analysis::analyze(&buf).to_json(),
        Err(e) => return tool_text(&format!("Preview render failed: {}", e), true),
    };

    let payload = Json::obj([
        ("fit", res.to_json()),
        ("preview_qa", preview_qa),
    ]);
    tool_text(&payload.to_pretty_string(), false)
}

fn tool_presets(args: &Json) -> Json {
    if let Some(name) = args.get("name").and_then(|v| v.as_str()) {
        return match find_preset(name) {
            Some(p) => tool_text(
                &Json::obj([
                    ("name", Json::str(p.name)),
                    ("category", Json::str(p.category)),
                    ("description", Json::str(p.description)),
                    ("code", Json::str(p.code)),
                ])
                .to_pretty_string(),
                false,
            ),
            None => tool_text(&format!("Preset '{}' not found", name), true),
        };
    }

    let cat_filter = args.get("category").and_then(|v| v.as_str());
    let items: Vec<Json> = PRESETS
        .iter()
        .filter(|p| cat_filter.map(|c| p.category.eq_ignore_ascii_case(c)).unwrap_or(true))
        .map(|p| {
            Json::obj([
                ("name", Json::str(p.name)),
                ("category", Json::str(p.category)),
                ("description", Json::str(p.description)),
            ])
        })
        .collect();
    tool_text(&Json::Array(items).to_pretty_string(), false)
}

fn tool_validate(args: &Json) -> Json {
    let code = match args.get("code").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return tool_text("Missing required argument 'code'", true),
    };
    match dsl::validate_source(code) {
        Ok(()) => tool_text(r#"{"valid": true}"#, false),
        Err(e) => tool_text(
            &Json::obj([("valid", Json::Bool(false)), ("error", Json::str(e))]).to_pretty_string(),
            true,
        ),
    }
}

fn tool_text(text: &str, is_error: bool) -> Json {
    Json::obj([
        (
            "content",
            Json::arr([Json::obj([
                ("type", Json::str("text")),
                ("text", Json::str(text)),
            ])]),
        ),
        ("isError", Json::Bool(is_error)),
    ])
}

fn rpc_ok(id: Json, result: Json) -> Json {
    Json::obj([
        ("jsonrpc", Json::str("2.0")),
        ("id", id),
        ("result", result),
    ])
}

fn rpc_error(id: Json, code: i64, message: &str) -> Json {
    Json::obj([
        ("jsonrpc", Json::str("2.0")),
        ("id", id),
        (
            "error",
            Json::obj([("code", Json::num(code as f64)), ("message", Json::str(message))]),
        ),
    ])
}

fn tools_schema() -> Json {
    Json::arr([
        Json::obj([
            ("name", Json::str("sona_judge")),
            ("description", Json::str("Judge a WAV path, preset or .sona code. Returns separate technical, psychoacoustic, role and optional reference/taste scores, with timestamped defects and DSL fixes. Only scripts support the 2x alias estimate.")),
            ("inputSchema", Json::obj([
                ("type", Json::str("object")),
                ("properties", Json::obj([
                    ("code", Json::obj([("type", Json::str("string"))])),
                    ("preset", Json::obj([("type", Json::str("string"))])),
                    ("wav_path", Json::obj([("type", Json::str("string"))])),
                    ("role", Json::obj([("type", Json::str("string")), ("enum", Json::arr(crate::judge::ROLES.map(Json::str)))])),
                    ("ref", Json::obj([("type", Json::str("string")), ("description", Json::str("Approved WAV or directory path"))])),
                    ("taste", Json::obj([("type", Json::str("string")), ("description", Json::str("Taste JSON profile path"))])),
                ])),
            ])),
        ]),
        Json::obj([
            ("name", Json::str("sona_render")),
            (
                "description",
                Json::str("Compile and render a .sona procedural audio script (or built-in preset) to WAV, run acoustic QA telemetry (LUFS, peak, spectral centroid, clipping, onsets), and return an inline spectrogram + waveform PNG visual proof."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    (
                        "properties",
                        Json::obj([
                            ("code", Json::obj([("type", Json::str("string")), ("description", Json::str(".sona DSL script source"))])),
                            ("preset", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional built-in preset name instead of code"))])),
                            ("output_wav", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to write rendered 16-bit stereo WAV"))])),
                            ("output_png", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to write spectrogram/waveform proof PNG"))])),
                            ("sample_rate", Json::obj([("type", Json::str("integer")), ("description", Json::str("Sample rate override (default 44100)"))])),
                            ("seed", Json::obj([("type", Json::str("integer")), ("description", Json::str("Deterministic RNG seed override"))])),
                            ("title", Json::obj([("type", Json::str("string")), ("description", Json::str("Title displayed on visual proof HUD"))])),
                            ("verify", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional comma-separated QA assertions (e.g. 'clip=0,no_clicks,lufs=-16..-12,peak<-1.0,hf_diff<0.35')"))])),
                            ("include_proof_image", Json::obj([("type", Json::str("boolean")), ("description", Json::str("Return inline PNG spectrogram image (default true)"))])),
                        ]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_inspect")),
            (
                "description",
                Json::str("Analyze any existing WAV file on disk (or frame-exact [from_ms, to_ms] zoom window) for LUFS loudness, true peak, timestamped clipping/click/onset events, hf_diff, spectral bands, stereo correlation, optional --verify assertions, and annotated spectrogram PNG."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    ("required", Json::arr([Json::str("wav_path")])),
                    (
                        "properties",
                        Json::obj([
                            ("wav_path", Json::obj([("type", Json::str("string")), ("description", Json::str("Path to WAV file"))])),
                            ("from_ms", Json::obj([("type", Json::str("number")), ("description", Json::str("Optional start time in ms for frame-exact zoom window"))])),
                            ("to_ms", Json::obj([("type", Json::str("number")), ("description", Json::str("Optional end time in ms for frame-exact zoom window"))])),
                            ("verify", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional comma-separated assertions (e.g. 'clip=0,no_clicks,lufs=-16..-12')"))])),
                            ("output_png", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to save proof PNG"))])),
                            ("include_proof_image", Json::obj([("type", Json::str("boolean")), ("description", Json::str("Return inline PNG spectrogram (default true)"))])),
                        ]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_compare")),
            (
                "description",
                Json::str("Compare a candidate WAV or .sona script against a reference WAV or preset (full clip or [from_ms, to_ms] window). Returns perceptual/spectral/envelope similarity, lag_ms, localized worst_cells time-frequency dB deltas, actionable hints, and optional signed-residual compare PNG."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    (
                        "properties",
                        Json::obj([
                            ("reference_wav", Json::obj([("type", Json::str("string")), ("description", Json::str("Path to reference WAV file"))])),
                            ("reference_preset", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional built-in preset name as reference"))])),
                            ("candidate_wav", Json::obj([("type", Json::str("string")), ("description", Json::str("Path to candidate WAV file"))])),
                            ("code", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional inline .sona script rendered as candidate"))])),
                            ("candidate_preset", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional built-in preset name as candidate"))])),
                            ("from_ms", Json::obj([("type", Json::str("number")), ("description", Json::str("Optional start time in ms for zoomed comparison"))])),
                            ("to_ms", Json::obj([("type", Json::str("number")), ("description", Json::str("Optional end time in ms for zoomed comparison"))])),
                            ("output_png", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to save split-screen + signed-residual compare PNG"))])),
                            ("include_proof_image", Json::obj([("type", Json::str("boolean")), ("description", Json::str("Return inline split-screen + signed-residual compare PNG (default false)"))])),
                        ]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_reverse")),
            (
                "description",
                Json::str("Inverse audio synthesis: reverse-engineer any WAV file on disk into editable, parameterized `.sona` source code using zero-ML acoustic analysis + pattern-search optimization. Returns the `.sona` script, spectral/envelope match %, compression ratio, and an inline split-screen Reference vs Reconstructed spectrogram PNG."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    ("required", Json::arr([Json::str("wav_path")])),
                    (
                        "properties",
                        Json::obj([
                            ("wav_path", Json::obj([("type", Json::str("string")), ("description", Json::str("Path to input WAV file to reverse-engineer"))])),
                            ("mode", Json::obj([("type", Json::str("string")), ("description", Json::str("Synthesis mode: 'hifi' (default, 40-partial SMS, <=12s), 'synth' (fast classic patch), 'smart' (CMA-ES psychoacoustic decompiler -> <=15 readable lines), 'ddsp' (experimental gradient-based DDSP decompiler), or 'bank' (64-128 param DDSP bank -> editable modes()/voice()/texture() layers for voices, plates & Foley)"))])),
                            ("effort", Json::obj([("type", Json::str("number")), ("description", Json::str("Search effort for 'smart'/'ddsp'/'bank' mode (0.05-2.0, default 0.20; use 0.05-0.1 for fast ddsp turnaround)"))])),
                            ("output_sona", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to write generated .sona script"))])),
                            ("output_png", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to save split-screen Reference vs Reconstructed PNG"))])),
                            ("max_iters", Json::obj([("type", Json::str("integer")), ("description", Json::str("Optimization budget (default 48)"))])),
                            ("include_proof_image", Json::obj([("type", Json::str("boolean")), ("description", Json::str("Return inline split-screen spectrogram PNG (default true)"))])),
                        ]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_fit_machine")),
            (
                "description",
                Json::str("Multi-take physical Sound Machine fitter ('5 Sounds In -> 1 Sound Machine Out'): compiles soft and hard strike WAV recordings into a single <25-line human-readable `.sona` script with shared modal resonances and editable force/damping/size/room controls."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    ("required", Json::arr([Json::str("soft_wavs")])),
                    (
                        "properties",
                        Json::obj([
                            ("soft_wavs", Json::obj([("type", Json::str("array")), ("items", Json::obj([("type", Json::str("string"))])), ("description", Json::str("Paths to soft (or primary) strike WAV takes"))])),
                            ("hard_wavs", Json::obj([("type", Json::str("array")), ("items", Json::obj([("type", Json::str("string"))])), ("description", Json::str("Optional paths to hard strike WAV takes to learn velocity response"))])),
                            ("name", Json::obj([("type", Json::str("string")), ("description", Json::str("Label for the compiled Sound Machine (default 'object')"))])),
                            ("max_modes", Json::obj([("type", Json::str("integer")), ("description", Json::str("Maximum resonant modes to extract (1-8, default 8)"))])),
                            ("duration_sec", Json::obj([("type", Json::str("number")), ("description", Json::str("Output script duration in seconds (default 1.2)"))])),
                            ("output_sona", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional path to write the compiled .sona script"))])),
                        ]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_presets")),
            (
                "description",
                Json::str("List built-in studio .sona presets (ui, game, music, ambient) or retrieve the full source code of a named preset."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    (
                        "properties",
                        Json::obj([
                            ("name", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional preset name to fetch source code"))])),
                            ("category", Json::obj([("type", Json::str("string")), ("description", Json::str("Optional category filter: ui, game, music, ambient"))])),
                        ]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_validate")),
            (
                "description",
                Json::str("Fast syntax & semantic dry-run validation of a .sona audio script."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    ("required", Json::arr([Json::str("code")])),
                    (
                        "properties",
                        Json::obj([("code", Json::obj([("type", Json::str("string")), ("description", Json::str(".sona DSL script"))]))]),
                    ),
                ]),
            ),
        ]),
        Json::obj([
            ("name", Json::str("sona_dsl_reference")),
            (
                "description",
                Json::str("Return the concise .sona DSL grammar, generators, effects, units, and mastering cheat sheet."),
            ),
            (
                "inputSchema",
                Json::obj([
                    ("type", Json::str("object")),
                    ("properties", Json::obj([] as [(&str, Json); 0])),
                ]),
            ),
        ]),
    ])
}
