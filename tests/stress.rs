//! Adversarial stress tests for `sona` DSP, DSL parser, memory safety, WAV decoder, and MCP/JSON.

use std::time::Instant;

use sona::analysis;
use sona::dsl::{self, RenderOptions};
use sona::json;
use sona::mcp;
use sona::png;
use sona::wav::{self, WavFormat};

fn assert_finite_buffer(label: &str, code: &str) {
    let res = dsl::render_source(code, &RenderOptions::default());
    if let Ok(buf) = res {
        for (i, (&l, &r)) in buf.left.iter().zip(buf.right.iter()).enumerate() {
            assert!(
                l.is_finite() && r.is_finite(),
                "[{}] Non-finite sample at frame {}: L={}, R={}",
                label,
                i,
                l,
                r
            );
        }
        let report = analysis::analyze(&buf);
        let png_bytes = png::render_proof_png(&buf, &report, label);
        assert_eq!(&png_bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let wav_bytes = wav::encode_wav(&buf, WavFormat::Pcm16);
        assert!(wav_bytes.len() >= 44);
    }
}

#[test]
fn stress_dsp_extreme_parameters_never_nan_or_panic() {
    let cases = [
        ("zero_hz_sine", "duration 0.1s; sine(0Hz)"),
        ("neg_hz_sine", "duration 0.1s; sine(-440Hz)"),
        ("nyquist_saw", "duration 0.1s; saw(999999Hz)"),
        ("zero_pluck", "duration 0.1s; pluck(0Hz, decay=2.0, bright=-5)"),
        ("high_pluck", "duration 0.1s; pluck(99999Hz, decay=0.0, bright=99)"),
        ("zero_modal", "duration 0.1s; modal(0Hz, material=metal, decay=0s, strike=99)"),
        ("high_modal", "duration 0.1s; modal(99999Hz, material=wood, decay=99s, strike=-5)"),
        ("extreme_fm", "duration 0.1s; fm(0Hz, ratio=-3, index=9999, decay=0s)"),
        ("extreme_lpf", "duration 0.1s; noise(white) |> lpf(0Hz, q=9999)"),
        ("extreme_lpf_hi", "duration 0.1s; noise(white) |> lpf(999999Hz, q=-5)"),
        ("extreme_lfo_filter", "duration 0.1s; saw(110Hz) |> lpf(cutoff=lfo(9999Hz, -500Hz, 999999Hz), q=50)"),
        ("extreme_ladder", "duration 0.1s; saw(110Hz) |> ladder(cutoff=5Hz, res=99.0)"),
        ("extreme_delay", "duration 0.1s; kick() |> delay(time=0ms, feedback=99.0, mix=99.0)"),
        ("extreme_reverb", "duration 0.1s; kick() |> reverb(room=99, damp=-5, mix=99)"),
        ("extreme_compress", "duration 0.1s; saw(220Hz) |> compress(threshold=-99dB, ratio=999, attack=0ms, release=0ms, makeup=99dB)"),
        ("tiny_duration", "duration 0.0001s; sine(440Hz) |> reverb() |> seamless(500ms)"),
        ("inverted_trim", "duration 0.2s; sine(440Hz) |> trim(5s, 2s) |> reverb() |> normalize(-14LUFS)"),
        ("past_end_trim", "duration 0.2s; sine(440Hz) |> trim(10s, 20s) |> lpf(1kHz)"),
        ("empty_seq", "duration 0.2s; seq(\"\", step=0.25b)"),
        ("rests_only_seq", "duration 0.2s; seq(\". . . .\", step=0.25b)"),
        ("empty_pattern", "duration 0.2s; pattern(\"\", kick())"),
        ("frac_step", "bpm 120; seq(\"C4 E4 G4\", step=1/4, synth=bell)"),
        ("negative_directives", "bpm -120\nduration -5s\nrate 0\nseed 0\nsine(440Hz)"),
    ];
    for (label, code) in cases {
        assert_finite_buffer(label, code);
    }
}

#[test]
fn stress_wav_decoder_malformed_and_overflow_inputs() {
    let malformed: Vec<Vec<u8>> = vec![
        vec![],
        b"RIFF".to_vec(),
        b"RIFF\xff\xff\xff\xffWAVEfmt \xff\xff\xff\xff".to_vec(), // usize overflow attempt!
        {
            // Valid RIFF/WAVE but fmt with 0 channels & 0 sample rate
            let mut v = Vec::new();
            v.extend_from_slice(b"RIFF");
            v.extend_from_slice(&36u32.to_le_bytes());
            v.extend_from_slice(b"WAVE");
            v.extend_from_slice(b"fmt ");
            v.extend_from_slice(&16u32.to_le_bytes());
            v.extend_from_slice(&[0u8; 16]);
            v.extend_from_slice(b"data");
            v.extend_from_slice(&0u32.to_le_bytes());
            v
        },
        {
            // Huge chunk size near u32::MAX after valid offset
            let mut v = b"RIFF\x24\x00\x00\x00WAVEjunk".to_vec();
            v.extend_from_slice(&0xFFFF_FFF8u32.to_le_bytes());
            v.extend_from_slice(&[0u8; 16]);
            v
        },
    ];
    for (idx, bad) in malformed.iter().enumerate() {
        let res = wav::decode_wav(bad);
        assert!(res.is_err(), "Malformed WAV #{} unexpectedly succeeded", idx);
    }
}

#[test]
fn stress_heavy_30s_48khz_polyphonic_benchmark() {
    let code = r#"
bpm 126
rate 48000
duration 30s
seed 2026

let pad1 = pad("Am9", detune=14, voices=5)
  |> ladder(cutoff=lfo(0.2Hz, 350Hz, 2600Hz), res=0.45)
  |> chorus(rate=0.8Hz, depth=6ms, mix=0.4)
let sub = sine(A1) |> gain(-6dB)

mix(pad1, sub)
  |> delay(time=238ms, feedback=0.35, mix=0.25, pingpong=true)
  |> reverb(room=0.75, damp=0.4, mix=0.32)
  |> compress(threshold=-14dB, ratio=3.5, makeup=2dB)
  |> fade(0ms, 15ms)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#;
    let t0 = Instant::now();
    let buf = dsl::render_source(code, &RenderOptions::default()).expect("30s render");
    let render_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let report = analysis::analyze(&buf);
    let analyze_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let t2 = Instant::now();
    let png_bytes = png::render_proof_png(&buf, &report, "30S BENCH");
    let png_ms = t2.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "[30s @ 48kHz] render={:.1}ms, analyze={:.1}ms, png={:.1}ms ({} KB PNG), verdict={}",
        render_ms,
        analyze_ms,
        png_ms,
        png_bytes.len() / 1024,
        report.verdict
    );
    assert_eq!(report.verdict, "pass");
    assert_eq!(report.clipping_samples, 0);
}

#[test]
fn stress_mcp_malformed_and_edge_requests() {
    assert!(mcp::handle_jsonrpc_line("").is_some()); // parse error
    assert!(mcp::handle_jsonrpc_line("{bad json").is_some());
    assert!(mcp::handle_jsonrpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    let unknown = mcp::handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":9,"method":"nonexistent"}"#).unwrap();
    assert!(unknown.get("error").is_some());
}

#[test]
fn stress_recursion_depth_guards_json_and_dsl() {
    // Deep JSON nesting must return Err instead of stack-overflowing (critical on 1 MB WASM stack)
    let deep_json = format!("{}{}", "[".repeat(400), "]".repeat(400));
    let j_err = json::parse(&deep_json).expect_err("deep JSON should be rejected");
    assert!(j_err.to_lowercase().contains("depth"), "unexpected error: {}", j_err);

    // Deep DSL expression nesting must return Err instead of stack-overflowing
    let deep_dsl = format!(
        "duration 0.1s; {}sine(440Hz){}",
        "(".repeat(300),
        ")".repeat(300)
    );
    let d_err = dsl::render_source(&deep_dsl, &RenderOptions::default())
        .expect_err("deep DSL nesting should be rejected");
    assert!(d_err.to_lowercase().contains("depth"), "unexpected error: {}", d_err);
}

#[test]
fn stress_oom_bomb_guards_return_clean_errors() {
    let bombs = [
        ("huge_at_offset", "duration 0.1s; at(100000s, sine(440Hz))"),
        ("huge_repeat", "duration 0.1s; repeat(128, 1000s, sine(440Hz))"),
        (
            "chained_loop_bomb",
            "duration 1s; sine(440Hz) |> loop(32) |> loop(32) |> loop(32)",
        ),
        (
            "huge_pattern",
            &format!(
                "duration 0.1s; pattern(\"{}\", kick(), step=10s)",
                "x".repeat(1000)
            ),
        ),
    ];
    for (label, code) in bombs {
        let err = dsl::render_source(code, &RenderOptions::default())
            .expect_err(&format!("[{}] OOM bomb should be rejected", label));
        assert!(
            err.contains("maximum safe buffer"),
            "[{}] unexpected error: {}",
            label,
            err
        );
    }
}
