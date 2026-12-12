//! Pure-Rust local HTTP server serving the embedded interactive `sona` Web Studio
//! and live JSON render API (`POST /api/render`, `POST /api/judge`, `GET /api/presets`, `GET /api/health`).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Instant;

use crate::analysis;
use crate::dsl::{self, RenderOptions};
use crate::json::{self, Json, base64_encode};
use crate::png;
use crate::presets::PRESETS;
use crate::reverse::{self, ReverseMode, ReverseOptions};
use crate::wav::{self, WavFormat};

const STUDIO_HTML: &str = include_str!("../studio/index.html");

pub fn serve(host: &str, port: u16) -> Result<(), String> {
    let addr = format!("{}:{}", host, port);
    let listener = TcpListener::bind(&addr)
        .map_err(|e| format!("Failed to bind studio server on {}: {}", addr, e))?;
    eprintln!("sona studio running at http://{}/", addr);
    eprintln!("Press Ctrl+C to stop.");

    for stream in listener.incoming() {
        match stream {
            Ok(conn) => {
                thread::spawn(move || {
                    let _ = handle_connection(conn);
                });
            }
            Err(e) => eprintln!("connection error: {}", e),
        }
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream) -> Result<(), String> {
    let mut header_buf = Vec::with_capacity(4096);
    let mut byte = [0u8; 1];
    let mut content_length = 0usize;

    // Read HTTP headers up to \r\n\r\n
    loop {
        let n = stream.read(&mut byte).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.len() > 32_768 {
            break;
        }
    }

    let header_str = String::from_utf8_lossy(&header_buf);
    let mut lines = header_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_length.min(16 * 1024 * 1024)];
    if !body.is_empty() {
        stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    }

    let (route, query) = path.split_once('?').unwrap_or((path, ""));

    match (method, route) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_response(&mut stream, "200 OK", "text/html; charset=utf-8", STUDIO_HTML.as_bytes())
        }
        ("GET", "/judge.js") => write_response(
            &mut stream, "200 OK", "text/javascript; charset=utf-8", include_bytes!("../web/judge.js"),
        ),
        ("GET", "/api/health") => {
            let payload = Json::obj([
                ("status", Json::str("ok")),
                ("version", Json::str(env!("CARGO_PKG_VERSION"))),
            ])
            .to_compact_string();
            write_response(&mut stream, "200 OK", "application/json", payload.as_bytes())
        }
        ("GET", "/api/presets") => {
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
            let payload = Json::Array(list).to_compact_string();
            write_response(&mut stream, "200 OK", "application/json", payload.as_bytes())
        }
        ("GET", "/api/reference") => {
            let payload = Json::obj([("markdown", Json::str(dsl::dsl_reference()))]).to_compact_string();
            write_response(&mut stream, "200 OK", "application/json", payload.as_bytes())
        }
        ("POST", "/api/render") => handle_api_render(&mut stream, &body),
        ("POST", "/api/judge") => {
            let result = std::str::from_utf8(&body)
                .map_err(|e| e.to_string())
                .and_then(json::parse)
                .and_then(|req| crate::judge::request(&req));
            let (status, response) = match result {
                Ok(report) => ("200 OK", report),
                Err(e) => ("422 Unprocessable Entity", Json::obj([("error", Json::str(e))])),
            };
            write_response(&mut stream, status, "application/json", response.to_compact_string().as_bytes())
        }
        ("POST", "/api/reverse") => handle_api_reverse(&mut stream, &body, query),
        ("OPTIONS", _) => write_response(&mut stream, "204 No Content", "text/plain", b""),
        _ => write_response(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

fn handle_api_render(stream: &mut TcpStream, body: &[u8]) -> Result<(), String> {
    let body_str = std::str::from_utf8(body).map_err(|_| "Invalid UTF-8 body".to_string())?;
    let req = match json::parse(body_str) {
        Ok(v) => v,
        Err(e) => {
            let err = Json::obj([("error", Json::str(format!("Invalid JSON: {}", e)))]);
            return write_response(
                stream,
                "400 Bad Request",
                "application/json",
                err.to_compact_string().as_bytes(),
            );
        }
    };

    let code = match req.get("code").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => {
            let err = Json::obj([("error", Json::str("Missing 'code' field"))]);
            return write_response(
                stream,
                "400 Bad Request",
                "application/json",
                err.to_compact_string().as_bytes(),
            );
        }
    };

    let title = req
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("STUDIO PATCH");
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

    let t0 = Instant::now();
    let buf = match dsl::render_source(code, &opts) {
        Ok(b) => b,
        Err(e) => {
            let err = Json::obj([("error", Json::str(e))]);
            return write_response(
                stream,
                "422 Unprocessable Entity",
                "application/json",
                err.to_compact_string().as_bytes(),
            );
        }
    };
    let render_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let report = analysis::analyze(&buf);
    let wav_bytes = wav::encode_wav(&buf, WavFormat::Pcm16);
    let png_bytes = png::render_proof_png(&buf, &report, title);

    // Downsampled stereo envelope peaks (300 bins) for responsive interactive scrubbing UI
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
        ("render_ms", Json::num((render_ms * 100.0).round() / 100.0)),
        ("wav_bytes", Json::num(wav_bytes.len() as f64)),
        ("wav_base64", Json::str(base64_encode(&wav_bytes))),
        ("png_base64", Json::str(base64_encode(&png_bytes))),
        ("peaks_l", Json::Array(peaks_l)),
        ("peaks_r", Json::Array(peaks_r)),
        ("params", params_json),
        ("analysis", report.to_json()),
    ]);

    write_response(
        stream,
        "200 OK",
        "application/json",
        resp.to_compact_string().as_bytes(),
    )
}

fn handle_api_reverse(stream: &mut TcpStream, body: &[u8], query: &str) -> Result<(), String> {
    let (mode, effort) = if query.contains("mode=auto") {
        (ReverseMode::Auto, 0.1)
    } else if query.contains("mode=ddsp") {
        (ReverseMode::Ddsp, 0.08)
    } else if query.contains("mode=bank") {
        (ReverseMode::Bank, 0.1)
    } else if query.contains("mode=smart") {
        (ReverseMode::Smart, 0.15)
    } else if query.contains("mode=synth") {
        (ReverseMode::Synth, 0.25)
    } else {
        (ReverseMode::HiFi, 0.25)
    };
    let reference = match wav::decode_wav(body) {
        Ok(b) => b,
        Err(e) => {
            let err = Json::obj([("error", Json::str(format!("WAV decode error: {}", e)))]);
            return write_response(
                stream,
                "400 Bad Request",
                "application/json",
                err.to_compact_string().as_bytes(),
            );
        }
    };
    let t0 = Instant::now();
    let res = match reverse::reverse_audio(
        &reference,
        &ReverseOptions {
            mode,
            max_iters: 48,
            effort,
            label: "studio-upload.wav".to_string(),
        },
    ) {
        Ok(r) => r,
        Err(e) => {
            let err = Json::obj([("error", Json::str(e))]);
            return write_response(
                stream,
                "422 Unprocessable Entity",
                "application/json",
                err.to_compact_string().as_bytes(),
            );
        }
    };
    let reverse_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let badge = format!("{}X COMP", res.compression_ratio.round() as u64);
    let diff_png = png::render_compare_png(
        &reference,
        &res.reconstructed,
        &res.comparison,
        &format!("UPLOADED WAV -> {}", res.archetype),
        Some(&badge),
    );
    let resp = Json::obj([
        ("ok", Json::Bool(true)),
        ("archetype", Json::str(&res.archetype)),
        ("code", Json::str(&res.code)),
        ("reverse_ms", Json::num((reverse_ms * 100.0).round() / 100.0)),
        (
            "compression_ratio",
            Json::num((res.compression_ratio * 10.0).round() / 10.0),
        ),
        ("diff_png_base64", Json::str(base64_encode(&diff_png))),
        ("comparison", res.comparison.to_json()),
    ]);
    write_response(
        stream,
        "200 OK",
        "application/json",
        resp.to_compact_string().as_bytes(),
    )
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(), String> {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nConnection: close\r\n\r\n",
        status,
        content_type,
        body.len()
    );
    stream
        .write_all(header.as_bytes())
        .and_then(|_| stream.write_all(body))
        .and_then(|_| stream.flush())
        .map_err(|e| e.to_string())
}
