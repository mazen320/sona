use sona::analysis;
use sona::dsl::{self, RenderOptions};
use sona::dsp::{AudioBuffer, fft::{Complex, fft_in_place}, parse_chord_hz, parse_note_hz};
use sona::json;
use sona::mcp;
use sona::png;
use sona::presets::PRESETS;
use sona::wav::{self, WavFormat};

#[test]
fn test_note_and_chord_parsing() {
    let a4 = parse_note_hz("A4").unwrap();
    assert!((a4 - 440.0).abs() < 1e-6);
    let c4 = parse_note_hz("C4").unwrap();
    assert!((c4 - 261.625565).abs() < 1e-3);
    let fsharp5 = parse_note_hz("F#5").unwrap();
    assert!((fsharp5 - 739.9888).abs() < 1e-2);
    let bb2 = parse_note_hz("Bb2").unwrap();
    assert!((bb2 - 116.5409).abs() < 1e-2);

    let cmaj7 = parse_chord_hz("Cmaj7", 3).unwrap();
    assert_eq!(cmaj7.len(), 4);
    let explicit = parse_chord_hz("C4+E4+G4", 4).unwrap();
    assert_eq!(explicit.len(), 3);
}

#[test]
fn test_fft_detects_exact_sine_frequency() {
    let sr = 8192.0;
    let n = 1024usize;
    let target_hz = 1024.0; // exact bin = 128
    let mut buf: Vec<Complex> = (0..n)
        .map(|i| {
            let v = (2.0 * std::f64::consts::PI * target_hz * i as f64 / sr).sin();
            Complex::new(v, 0.0)
        })
        .collect();
    fft_in_place(&mut buf);

    let mut peak_bin = 0;
    let mut peak_mag = 0.0;
    for (b, c) in buf.iter().take(n / 2).enumerate() {
        let m = c.mag();
        if m > peak_mag {
            peak_mag = m;
            peak_bin = b;
        }
    }
    assert_eq!(peak_bin, 128);
}

#[test]
fn test_json_roundtrip() {
    let input = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"sona_render","arguments":{"seed":42,"nested":[1,true,null,"hi\n\"there\""]}}}"#;
    let parsed = json::parse(input).expect("valid JSON");
    assert_eq!(parsed.get("id").and_then(|v| v.as_u64()), Some(7));
    assert_eq!(
        parsed
            .get("params")
            .and_then(|p| p.get("arguments"))
            .and_then(|a| a.get("seed"))
            .and_then(|s| s.as_u64()),
        Some(42)
    );
    let serialized = parsed.to_compact_string();
    let reparsed = json::parse(&serialized).expect("re-parse");
    assert_eq!(parsed, reparsed);
}

#[test]
fn test_all_20_presets_compile_clean_and_pass_qa() {
    assert_eq!(PRESETS.len(), 20);
    for preset in PRESETS {
        let buf = dsl::render_source(preset.code, &RenderOptions::default())
            .unwrap_or_else(|e| panic!("Preset '{}' failed: {}", preset.name, e));
        let report = analysis::analyze(&buf);
        assert!(
            !report.silent,
            "Preset '{}' rendered silent",
            preset.name
        );
        assert_eq!(
            report.clipping_samples, 0,
            "Preset '{}' clipped ({} samples)",
            preset.name, report.clipping_samples
        );
        assert_eq!(
            report.verdict, "pass",
            "Preset '{}' did not pass QA: {:?}",
            preset.name, report.notes
        );
    }
}

#[test]
fn test_unused_audio_expression_is_rejected() {
    let bad = "sine(440Hz)\nsine(880Hz)";
    let err = dsl::render_source(bad, &RenderOptions::default()).unwrap_err();
    assert!(
        err.contains("unused audio expression"),
        "unexpected error: {}",
        err
    );
}

#[test]
fn test_v02_modal_modulation_compress_and_seamless() {
    for mat in &["wood", "glass", "ceramic", "metal", "marimba", "stone"] {
        let code = format!(
            "duration 0.35s; modal(440Hz, material={}, decay=180ms) |> normalize(-14LUFS) |> limit(-1dB)",
            mat
        );
        let buf = dsl::render_source(&code, &RenderOptions::default()).unwrap();
        let report = analysis::analyze(&buf);
        assert_eq!(report.verdict, "pass", "modal {} failed: {:?}", mat, report.notes);
    }

    let mod_code = r#"
duration 1.2s
saw(110Hz)
  |> ladder(cutoff=lfo(2Hz, 200Hz, 3000Hz, shape=tri), res=0.5)
  |> compress(threshold=-14dB, ratio=4, makeup=2dB)
  |> seamless(crossfade=150ms)
  |> normalize(-14LUFS)
  |> limit(-1dB)
"#;
    let buf = dsl::render_source(mod_code, &RenderOptions::default()).unwrap();
    let report = analysis::analyze(&buf);
    assert_eq!(report.verdict, "pass");
    // Seamless folded 150ms tail into head -> duration ~ 1.05s
    assert!(report.duration_sec > 1.0 && report.duration_sec < 1.12);
}

#[test]
fn test_deterministic_seeding() {
    let code = r#"
duration 0.4s
seed 12345
pluck(A3, decay=0.992) + noise(pink) * 0.1 |> reverb(room=0.4, mix=0.25) |> limit(-1dB)
"#;
    let a = dsl::render_source(code, &RenderOptions::default()).unwrap();
    let b = dsl::render_source(code, &RenderOptions::default()).unwrap();
    assert_eq!(a.left, b.left);
    assert_eq!(a.right, b.right);
}

#[test]
fn test_wav_pcm16_and_f32_roundtrip() {
    let code = r#"duration 0.25s; sine(440Hz) |> gain(-3dB)"#;
    let buf = dsl::render_source(code, &RenderOptions::default()).unwrap();

    let wav16 = wav::encode_wav(&buf, WavFormat::Pcm16);
    let dec16 = wav::decode_wav(&wav16).unwrap();
    assert_eq!(dec16.sample_rate, buf.sample_rate);
    assert_eq!(dec16.len(), buf.len());
    for i in 0..buf.len() {
        assert!((dec16.left[i] - buf.left[i]).abs() < 0.001);
    }

    let wav32 = wav::encode_wav(&buf, WavFormat::Float32);
    let dec32 = wav::decode_wav(&wav32).unwrap();
    assert_eq!(dec32.left, buf.left);
}

#[test]
fn test_png_proof_generation_valid_signature_and_chunks() {
    let buf = dsl::render_source(PRESETS[0].code, &RenderOptions::default()).unwrap();
    let report = analysis::analyze(&buf);
    let bytes = png::render_proof_png(&buf, &report, "TEST PROOF");
    // Valid PNG magic header
    assert_eq!(&bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    // Contains IHDR, IDAT, IEND
    assert!(bytes.windows(4).any(|w| w == b"IHDR"));
    assert!(bytes.windows(4).any(|w| w == b"IDAT"));
    assert!(bytes.windows(4).any(|w| w == b"IEND"));
    assert!(bytes.len() > 2_000, "PNG unexpectedly tiny: {}", bytes.len());
}

#[test]
fn test_qa_catches_clipping_and_silence() {
    let silent = AudioBuffer::silence(44_100, 4_410);
    let r_silent = analysis::analyze(&silent);
    assert!(r_silent.silent);
    assert_eq!(r_silent.verdict, "fail");

    let hot = dsl::render_source("duration 0.2s; sine(440Hz) * 3.0", &RenderOptions::default()).unwrap();
    let r_hot = analysis::analyze(&hot);
    assert!(r_hot.clipping_samples > 100);
    assert_eq!(r_hot.verdict, "fail");
}

#[test]
fn test_mcp_protocol_initialize_list_and_render() {
    // 1. initialize
    let init = mcp::handle_jsonrpc_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
    )
    .expect("initialize response");
    assert_eq!(
        init.get("result")
            .and_then(|r| r.get("serverInfo"))
            .and_then(|s| s.get("name"))
            .and_then(|n| n.as_str()),
        Some("sona")
    );

    // 2. tools/list
    let tools = mcp::handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
        .expect("tools/list response");
    let tool_arr = match tools.get("result").and_then(|r| r.get("tools")) {
        Some(json::Json::Array(a)) => a,
        _ => panic!("expected tools array"),
    };
    assert_eq!(tool_arr.len(), 7);

    // 3. tools/call sona_render with inline PNG proof
    let render = mcp::handle_jsonrpc_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"sona_render","arguments":{"preset":"ui-click","include_proof_image":true}}}"#,
    )
    .expect("render response");
    let content = match render.get("result").and_then(|r| r.get("content")) {
        Some(json::Json::Array(a)) => a,
        _ => panic!("expected content array"),
    };
    assert_eq!(content.len(), 2); // text JSON + inline base64 PNG image
    assert_eq!(content[1].get("type").and_then(|v| v.as_str()), Some("image"));
    assert_eq!(
        content[1].get("mimeType").and_then(|v| v.as_str()),
        Some("image/png")
    );
}

#[test]
fn test_pipe_followed_by_binary_add_preserves_chords() {
    let lofi = sona::presets::find_preset("music-lofi-chord").unwrap();
    let buf = dsl::render_source(lofi.code, &RenderOptions::default()).unwrap();
    let report = analysis::analyze(&buf);
    assert_eq!(report.verdict, "pass");
    // Warm filtered jazz chords should have spectral centroid well below 1500 Hz (not 6kHz static!)
    assert!(
        report.spectral_centroid_hz < 1500.0,
        "music-lofi-chord centroid too bright ({:.0} Hz) — chords missing?",
        report.spectral_centroid_hz
    );
}

#[test]
fn test_all_example_scripts_pass_qa() {
    for path in &[
        "examples/sci_fi_portal.sona",
        "examples/boss_impact.sona",
        "examples/lofi_beat.sona",
        "examples/startup_chime.sona",
    ] {
        let code = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
        let buf = dsl::render_source(&code, &RenderOptions::default())
            .unwrap_or_else(|e| panic!("{} failed: {}", path, e));
        let report = analysis::analyze(&buf);
        assert_eq!(
            report.verdict, "pass",
            "Example {} did not pass QA: {:?}",
            path, report.notes
        );
    }
}

#[test]
fn test_compare_identical_and_different_sounds() {
    let kick = dsl::render_source("duration 0.5s; kick(freq=55Hz) |> limit(-1dB)", &RenderOptions::default()).unwrap();
    let bell = dsl::render_source("duration 0.5s; bell(E6) |> limit(-1dB)", &RenderOptions::default()).unwrap();

    let self_cmp = analysis::compare(&kick, &kick);
    assert!(self_cmp.overall_match_pct > 99.9, "self match was {}", self_cmp.overall_match_pct);
    assert!(self_cmp.delta_lufs.abs() < 0.01);

    let diff_cmp = analysis::compare(&kick, &bell);
    assert!(
        diff_cmp.spectral_similarity_pct < 70.0,
        "kick vs high bell should differ spectrally: {}",
        diff_cmp.spectral_similarity_pct
    );
    assert!(diff_cmp.delta_centroid_hz > 1000.0);
    assert!(!diff_cmp.hints.is_empty());

    // MCP sona_compare using reference_preset + inline code
    let resp = mcp::handle_jsonrpc_line(
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"sona_compare","arguments":{"reference_preset":"ui-confirm","code":"duration 0.35s; bell(C6) |> limit(-1dB)"}}}"#,
    )
    .expect("mcp compare response");
    assert_eq!(
        resp.get("result").and_then(|r| r.get("isError")).and_then(|b| b.as_bool()),
        Some(false)
    );
}

#[test]
fn test_pack_builds_manifest_ts_gd_and_enforces_qa_gate() {
    let tmp = std::env::temp_dir().join(format!("sona_pack_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let out_dir = tmp.join("dist");
    let ts_file = tmp.join("audio.ts");
    let gd_file = tmp.join("audio.gd");

    let summary = sona::pack::build_pack(&sona::pack::PackOptions {
        input_dir: std::path::PathBuf::from("examples"),
        out_dir: out_dir.clone(),
        with_png: false,
        strict: true,
        ts_out: Some(ts_file.clone()),
        gd_out: Some(gd_file.clone()),
        base_url: "/sfx".to_string(),
        sample_rate: None,
    })
    .expect("pack examples should pass strict QA");

    assert_eq!(summary.assets.len(), 4);
    assert_eq!(summary.failed, 0);
    assert!(out_dir.join("manifest.json").exists());

    let ts = std::fs::read_to_string(&ts_file).unwrap();
    assert!(ts.contains("export type SonaSoundId ="));
    assert!(ts.contains("export class SonaAudioPack"));
    assert!(ts.contains("\"startup_chime\""));

    let gd = std::fs::read_to_string(&gd_file).unwrap();
    assert!(gd.contains("class_name SonaAudioPack"));
    assert!(gd.contains("const STARTUP_CHIME"));

    // Now test QA gate rejection on a clipping file
    let bad_dir = tmp.join("bad_src");
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(bad_dir.join("clipped.sona"), "duration 0.2s; sine(440Hz) * 4.0").unwrap();
    let err = sona::pack::build_pack(&sona::pack::PackOptions {
        input_dir: bad_dir,
        out_dir: tmp.join("bad_out"),
        with_png: false,
        strict: false,
        ts_out: None,
        gd_out: None,
        base_url: "/sfx".to_string(),
        sample_rate: None,
    })
    .err()
    .expect("clipping pack should fail QA gate");
    assert!(err.contains("QA Gate FAILED"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_param_directives_and_var_overrides() {
    let code = r#"
duration 0.25s
param pitch = 440Hz (110Hz..1760Hz)
param cutoff = 2000Hz (200Hz..8000Hz)
sine(pitch) |> lpf(cutoff) |> limit(-1dB)
"#;
    let params = dsl::extract_params(code).expect("extract params");
    assert_eq!(params.len(), 2);
    assert_eq!(params[0].name, "pitch");
    assert_eq!(params[0].min, Some(110.0));
    assert_eq!(params[0].max, Some(1760.0));

    let low = dsl::render_source(
        code,
        &RenderOptions {
            vars: vec![("pitch".to_string(), "220Hz".to_string())],
            ..RenderOptions::default()
        },
    )
    .unwrap();
    let high = dsl::render_source(
        code,
        &RenderOptions {
            vars: vec![("pitch".to_string(), "1320Hz".to_string())],
            ..RenderOptions::default()
        },
    )
    .unwrap();
    let r_low = analysis::analyze(&low);
    let r_high = analysis::analyze(&high);
    assert!(
        r_high.spectral_centroid_hz > r_low.spectral_centroid_hz + 700.0,
        "param override did not shift pitch: low={} vs high={}",
        r_low.spectral_centroid_hz,
        r_high.spectral_centroid_hz
    );
}

#[test]
fn test_reverse_audio_synthesizes_high_match_editable_sona_code() {
    let cases = [
        ("laser", "duration 0.35s; chirp(1800Hz, 180Hz, curve=exp) |> env(2ms, 220ms, 0, 80ms) |> normalize(-14LUFS) |> limit(-1dB)"),
        ("wood_knock", "duration 0.35s; modal(380Hz, material=wood, decay=180ms, strike=0.8) |> normalize(-14LUFS) |> limit(-1dB)"),
        ("bell_chime", "duration 0.65s; bell(E6, decay=380ms) |> reverb(room=0.45, mix=0.25) |> normalize(-14LUFS) |> limit(-1dB)"),
        ("major_chord", "duration 0.9s; pad(\"Dmaj\", detune=6, voices=3) |> env(20ms, 450ms, 0.25, 250ms) |> lpf(3200Hz) |> normalize(-16LUFS) |> limit(-1dB)"),
    ];
    for (label, src) in cases {
        let target = dsl::render_source(src, &RenderOptions::default()).unwrap();
        // Verify BOTH Hi-Fi SMS mode and compact Synth mode
        let hifi = sona::reverse::reverse_audio(
            &target,
            &sona::reverse::ReverseOptions {
                mode: sona::reverse::ReverseMode::HiFi,
                max_iters: 1,
                label: label.to_string(),
            },
        )
        .expect("hifi reverse succeeded");
        assert!(
            hifi.comparison.overall_match_pct >= 88.0,
            "[{} hifi] match too low: {:.1}%",
            label,
            hifi.comparison.overall_match_pct
        );

        let res = sona::reverse::reverse_audio(
            &target,
            &sona::reverse::ReverseOptions {
                mode: sona::reverse::ReverseMode::Synth,
                max_iters: 48,
                label: label.to_string(),
            },
        )
        .expect("reverse_audio succeeded");
        // Regression guard: tonal audio must NEVER collapse to filtered-noise static!
        assert_ne!(
            res.archetype, "filtered-noise",
            "[{}] tonal sound must not pick filtered-noise static!",
            label
        );
        assert!(
            res.comparison.overall_match_pct >= 72.0,
            "[{}] match too low: {:.1}% (archetype={})\ncode:\n{}",
            label,
            res.comparison.overall_match_pct,
            res.archetype,
            res.code
        );
        // Generated code must declare live `param` knobs and compile cleanly!
        let params = dsl::extract_params(&res.code).expect("valid generated .sona");
        assert!(!params.is_empty(), "[{}] should emit param declarations", label);
        // Split-screen comparison PNG must be valid PNG!
        let diff_png = png::render_compare_png(
            &target,
            &res.reconstructed,
            &res.comparison,
            label,
            Some("TEST"),
        );
        assert_eq!(&diff_png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }
}
