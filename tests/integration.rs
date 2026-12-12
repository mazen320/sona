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
    assert_eq!(PRESETS.len(), 28);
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
    assert_eq!(tool_arr.len(), 9);
    assert!(tool_arr.iter().any(|tool| tool.get("name").and_then(json::Json::as_str) == Some("sona_judge")));
    let judge = mcp::handle_jsonrpc_line(
        r#"{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"sona_judge","arguments":{"preset":"ui-click","role":"ui-click"}}}"#,
    ).unwrap();
    let result = judge.get("result").unwrap();
    assert_eq!(result.get("isError").and_then(json::Json::as_bool), Some(false));
    assert!(result.to_compact_string().contains("psychoacoustic_score"));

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
    let cs_file = tmp.join("SonaAudioPack.cs");

    let summary = sona::pack::build_pack(&sona::pack::PackOptions {
        input_dir: std::path::PathBuf::from("examples"),
        out_dir: out_dir.clone(),
        with_png: false,
        strict: true,
        ts_out: Some(ts_file.clone()),
        gd_out: Some(gd_file.clone()),
        cs_out: Some(cs_file.clone()),
        base_url: "/sfx".to_string(),
        sample_rate: None,
    })
    .expect("pack examples should pass strict QA");

    assert_eq!(summary.assets.len(), 6);
    assert_eq!(summary.failed, 0);
    assert!(out_dir.join("manifest.json").exists());

    let ts = std::fs::read_to_string(&ts_file).unwrap();
    assert!(ts.contains("export type SonaSoundId ="));
    assert!(ts.contains("export class SonaAudioPack"));
    assert!(ts.contains("\"startup_chime\""));

    let gd = std::fs::read_to_string(&gd_file).unwrap();
    assert!(gd.contains("class_name SonaAudioPack"));
    assert!(gd.contains("const STARTUP_CHIME"));

    let cs = std::fs::read_to_string(&cs_file).unwrap();
    assert!(cs.contains("public enum SonaSoundId"));
    assert!(cs.contains("public static class SonaAudioPack"));
    assert!(cs.contains("StartupChime"));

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
        cs_out: None,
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
        ("laser", 88.0, 72.0, "duration 0.35s; chirp(1800Hz, 180Hz, curve=exp) |> env(2ms, 220ms, 0, 80ms) |> normalize(-14LUFS) |> limit(-1dB)"),
        ("wood_knock", 88.0, 72.0, "duration 0.35s; modal(380Hz, material=wood, decay=180ms, strike=0.8) |> normalize(-14LUFS) |> limit(-1dB)"),
        ("bell_chime", 88.0, 72.0, "duration 0.65s; bell(E6, decay=380ms) |> reverb(room=0.45, mix=0.25) |> normalize(-14LUFS) |> limit(-1dB)"),
        ("major_chord", 72.0, 60.0, "duration 0.9s; pad(\"Dmaj\", detune=6, voices=3) |> env(20ms, 450ms, 0.25, 250ms) |> lpf(3200Hz) |> normalize(-16LUFS) |> limit(-1dB)"),
    ];
    // The compact synth models a chord with a single archetype.
    for (label, min_hifi, min_synth, src) in cases {
        let target = dsl::render_source(src, &RenderOptions::default()).unwrap();
        // Verify BOTH Hi-Fi SMS mode and compact Synth mode
        let hifi = sona::reverse::reverse_audio(
            &target,
            &sona::reverse::ReverseOptions {
                mode: sona::reverse::ReverseMode::HiFi,
                max_iters: 1,
                effort: 0.25,
                label: label.to_string(),
            },
        )
        .expect("hifi reverse succeeded");
        assert!(
            hifi.comparison.overall_match_pct >= min_hifi,
            "[{} hifi] match too low: {:.1}%",
            label,
            hifi.comparison.overall_match_pct
        );

        let res = sona::reverse::reverse_audio(
            &target,
            &sona::reverse::ReverseOptions {
                mode: sona::reverse::ReverseMode::Synth,
                max_iters: 48,
                effort: 0.25,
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
            res.comparison.overall_match_pct >= min_synth,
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

#[test]
fn test_sidechain_ducking_attenuates_pad_on_kick() {
    // 120 BPM => 0.5s per beat; 0.25b = 0.125s; kick hits at t=0.0s and t=0.5s
    let code = r#"
duration 1.0s
bpm 120
let kick_sig = pattern("X...X...", kick(155Hz, 44Hz, 120ms), step=0.25b)
let pad_dry = sine(220Hz) * 0.5
pad_dry |> sidechain(kick_sig, threshold=-24dB, ratio=8, attack=2ms, release=80ms)
"#;
    let ducked = dsl::render_source(code, &RenderOptions::default()).expect("render sidechain");
    let sr = ducked.sample_rate as usize;
    // Measure RMS right on the second kick transient (0.50s..0.58s) vs between kicks (0.30s..0.45s)
    let rms = |start_s: f32, end_s: f32| -> f32 {
        let i0 = (start_s * sr as f32) as usize;
        let i1 = ((end_s * sr as f32) as usize).min(ducked.len());
        let sum: f32 = ducked.left[i0..i1].iter().map(|s| s * s).sum();
        (sum / (i1 - i0).max(1) as f32).sqrt()
    };
    let on_kick = rms(0.51, 0.57);
    let between_kicks = rms(0.32, 0.45);
    assert!(
        on_kick < between_kicks * 0.55,
        "sidechain did not duck pad on kick: on_kick={:.4}, between_kicks={:.4}",
        on_kick,
        between_kicks
    );
}

#[test]
fn test_swing_and_humanize_groove() {
    let straight_code = r#"
duration 1.0s
bpm 120
pattern("x.x.x.x.", hat(40ms), step=0.25b, swing=0.0)
"#;
    let swung_code = r#"
duration 1.0s
bpm 120
pattern("x.x.x.x.", hat(40ms), step=0.25b, swing=0.35)
"#;
    let seq_human_code = r#"
duration 1.0s
bpm 120
seq("C4 E4 G4 B4", step=0.5b, synth="pluck", swing=0.25, humanize=12ms)
"#;
    let straight = dsl::render_source(straight_code, &RenderOptions::default()).unwrap();
    let swung = dsl::render_source(swung_code, &RenderOptions::default()).unwrap();
    assert_ne!(straight.left, swung.left, "swing=0.35 should shift odd steps relative to straight");

    let h1 = dsl::render_source(
        seq_human_code,
        &RenderOptions {
            seed_override: Some(11),
            ..RenderOptions::default()
        },
    )
    .unwrap();
    let h1_repeat = dsl::render_source(
        seq_human_code,
        &RenderOptions {
            seed_override: Some(11),
            ..RenderOptions::default()
        },
    )
    .unwrap();
    let h2 = dsl::render_source(
        seq_human_code,
        &RenderOptions {
            seed_override: Some(99),
            ..RenderOptions::default()
        },
    )
    .unwrap();
    assert_eq!(h1.left, h1_repeat.left, "humanize must be 100% deterministic for same seed");
    assert_ne!(h1.left, h2.left, "different seeds with humanize should produce micro-groove variation");
}

#[test]
fn test_acid303_glide_and_accent() {
    let plain = dsl::render_source(
        r#"
bpm 136
seq("F2 F2 G#2 C3", step=0.25b, synth="acid", cutoff=600Hz, res=0.7, env_mod=2400Hz)
  |> normalize(-14LUFS) |> limit(-1.5dB)
"#,
        &RenderOptions::default(),
    )
    .expect("plain acid");

    let accented_slide = dsl::render_source(
        r#"
bpm 136
seq("F2 F2! ~G#2! ~C3!", step=0.25b, synth="acid", cutoff=600Hz, res=0.7, env_mod=2400Hz)
  |> normalize(-14LUFS) |> limit(-1.5dB)
"#,
        &RenderOptions::default(),
    )
    .expect("accented slide acid");

    let r_plain = analysis::analyze(&plain);
    let r_acc = analysis::analyze(&accented_slide);
    assert_eq!(r_acc.verdict, "pass");
    assert_ne!(plain.left, accented_slide.left);
    // Accents boost filter envelope modulation -> higher spectral centroid!
    assert!(
        r_acc.spectral_centroid_hz > r_plain.spectral_centroid_hz,
        "TB-303 accents should brighten filter centroid: plain={} vs acc={}",
        r_plain.spectral_centroid_hz,
        r_acc.spectral_centroid_hz
    );
}

#[test]
fn test_supersaw_sub_and_3band_eq() {
    let flat = dsl::render_source(
        r#"
duration 0.5s
mix(supersaw(A3, voices=7, detune=20, width=0.9), sub(A1) * 0.4)
  |> eq(low=0dB, mid=0dB, high=0dB)
"#,
        &RenderOptions::default(),
    )
    .expect("flat supersaw+sub");

    let bright_eq = dsl::render_source(
        r#"
duration 0.5s
mix(supersaw(A3, voices=7, detune=20, width=0.9), sub(A1) * 0.4)
  |> eq(low=-8dB, mid=0dB, high=10dB, low_freq=180Hz, high_freq=4000Hz)
"#,
        &RenderOptions::default(),
    )
    .expect("bright eq");

    let r_flat = analysis::analyze(&flat);
    let r_bright = analysis::analyze(&bright_eq);
    assert!(r_flat.stereo_width > 0.1, "supersaw should produce wide stereo image");
    assert!(
        r_bright.spectral_centroid_hz > r_flat.spectral_centroid_hz + 350.0,
        "high-shelf boost + low-shelf cut should raise spectral centroid: flat={} vs bright={}",
        r_flat.spectral_centroid_hz,
        r_bright.spectral_centroid_hz
    );
}

#[test]
fn test_seq_custom_audio_voice_pitching() {
    let low_melody = dsl::render_source(
        r#"
duration 0.3s
bpm 120
let my_bell = modal(C4, material=glass, decay=180ms, strike=0.8)
seq("C3 E3 G3", step=0.5b, voice=my_bell, root=C4) |> normalize(-14LUFS) |> limit(-1.5dB)
"#,
        &RenderOptions::default(),
    )
    .expect("custom voice low");

    let high_melody = dsl::render_source(
        r#"
duration 0.3s
bpm 120
let my_bell = modal(C4, material=glass, decay=180ms, strike=0.8)
seq("C5 E5 G5", step=0.5b, voice=my_bell, root=C4) |> normalize(-14LUFS) |> limit(-1.5dB)
"#,
        &RenderOptions::default(),
    )
    .expect("custom voice high");

    let r_low = analysis::analyze(&low_melody);
    let r_high = analysis::analyze(&high_melody);
    assert_eq!(r_high.verdict, "pass");
    assert!(
        r_high.spectral_centroid_hz > r_low.spectral_centroid_hz * 1.4,
        "custom voice pitching did not shift pitch up: low={} vs high={}",
        r_low.spectral_centroid_hz,
        r_high.spectral_centroid_hz
    );
}

#[test]
fn test_sfx_dsp_transient_formant_comb_and_haas() {
    let buf = dsl::render_source(
        r#"
duration 0.6s
supersaw(90Hz, voices=5, detune=20, width=0.5)
  |> transient(attack=1.2, sustain=-0.2)
  |> formant("growl", mix=0.8, shift=0.9)
  |> comb(240Hz, feedback=0.72, damp=0.4, mix=0.5)
  |> haas(12ms, mix=0.75)
  |> fade(0ms, 12ms)
  |> normalize(-14LUFS)
  |> limit(-1.2dB)
"#,
        &RenderOptions::default(),
    )
    .expect("layered SFX DSP chain renders clean");
    let report = analysis::analyze(&buf);
    assert_eq!(report.verdict, "pass");
    assert_eq!(report.clipping_samples, 0);
    assert!(report.stereo_width > 0.15, "haas should produce stereo width");
}

#[test]
fn test_compare_penalizes_muffling_and_misaligned_audio() {
    use sona::dsp::{effects, generators};

    let sr = 48_000;
    let block = sr as usize / 4;
    let render = |frequencies: &[f64]| {
        let mut out = AudioBuffer::silence(sr, block * frequencies.len());
        for (i, &frequency) in frequencies.iter().enumerate() {
            let mut note = generators::saw(sr, block, frequency);
            effects::envelope(&mut note, 0.003, 0.11, 0.0, 0.06);
            out.mix_at(&note, i * block, 0.65);
        }
        out
    };
    let reference = render(&[330.0, 196.0, 660.0, 440.0]);
    let mut reconstruction = render(&[330.3, 196.2, 659.5, 440.3]);
    reconstruction.scale(0.98);
    let as_wav = |buf: &AudioBuffer| {
        wav::decode_wav(&wav::encode_wav(buf, WavFormat::Pcm16)).unwrap()
    };
    let reference = as_wav(&reference);
    let faithful = analysis::compare(&reference, &as_wav(&reconstruction)).overall_match_pct;
    assert!(faithful > 95.0, "faithful copy scored {faithful:.1}%");

    let mut muffled = reference.clone();
    for _ in 0..4 {
        effects::svf_filter(&mut muffled, effects::FilterMode::LowPass, 2_500.0, 0.707);
    }
    effects::normalize_lufs(&mut muffled, analysis::analyze(&reference).integrated_lufs);
    let mut shifted = reference.clone();
    shifted.left.rotate_right(block / 2);
    shifted.right.rotate_right(block / 2);
    let shuffled = render(&[660.0, 440.0, 330.0, 196.0]);
    let unrelated = render(&[91.0, 72.0, 83.0, 113.0]);
    for (name, candidate) in [
        ("muffled", muffled),
        ("shifted", shifted),
        ("shuffled", shuffled),
        ("unrelated", unrelated),
    ] {
        let score = analysis::compare(&reference, &as_wav(&candidate)).overall_match_pct;
        assert!(score < 78.0 && faithful - score > 20.0, "{name} scored {score:.1}% vs {faithful:.1}%");
    }
}

#[test]
fn test_reverse_rejects_audio_over_twelve_seconds() {
    let sr = 8_000;
    let input = AudioBuffer::silence(sr, sr as usize * 12 + 1);
    for mode in [sona::reverse::ReverseMode::HiFi, sona::reverse::ReverseMode::Synth] {
        let options = sona::reverse::ReverseOptions { mode, ..Default::default() };
        let err = sona::reverse::reverse_audio(&input, &options).unwrap_err();
        assert!(err.contains("limited to 12 seconds"), "{err}");
    }
}

#[test]
fn test_duration_frame_cap_uses_effective_sample_rate() {
    for source in [
        "rate 192000; duration 31s; silence()",
        "rate 192000; silence(dur=31s)",
        "rate 192000; silence(duration=62b)",
    ] {
        let err = dsl::render_source(source, &RenderOptions::default()).unwrap_err();
        assert!(err.contains("maximum safe buffer length"), "{err}");
    }
    let opts = RenderOptions { sample_rate_override: Some(192_000), ..Default::default() };
    let err = dsl::render_source("rate 44100; duration 31s; silence()", &opts).unwrap_err();
    assert!(err.contains("maximum safe buffer length"), "{err}");
    let boundary = dsl::render_source("rate 192000; duration 30s; silence()", &RenderOptions::default()).unwrap();
    assert_eq!(boundary.len(), sona::dsp::MAX_BUFFER_FRAMES);
}

#[test]
fn test_qa_warns_about_chopped_tail_and_estimates_intersample_peak() {
    use sona::dsp::{effects, generators};

    let sr = 48_000;
    let mut tone = generators::sine(sr, sr as usize / 4, sr as f64 / 4.0, 0.125);
    tone.scale(0.95);
    let report = analysis::analyze(&tone);
    assert_eq!(report.verdict, "warn", "{:?}", report.notes);
    assert!(report.notes.iter().any(|note| note.contains("Abrupt ending")));
    assert!(report.true_peak_dbfs > report.peak_dbfs + 2.5);
    assert_eq!(report.clipping_samples, 0);
    effects::fade(&mut tone, 0.015, 0.015);
    let report = analysis::analyze(&tone);
    assert_eq!(report.verdict, "pass", "{:?}", report.notes);
}

#[test]
fn test_dsp_pan_chorus_partial_culling_and_resample() {
    use sona::dsp::{Rng, effects, generators};

    let mut stereo = AudioBuffer { sample_rate: 48_000, left: vec![0.375], right: vec![-0.625] };
    effects::pan(&mut stereo, 0.0);
    assert_eq!((stereo.left[0], stereo.right[0]), (0.375, -0.625));
    let mut mono = AudioBuffer::from_mono(48_000, vec![0.5]);
    effects::pan(&mut mono, 0.7);
    assert!((mono.left[0].powi(2) + mono.right[0].powi(2) - 0.5).abs() < 1e-6);

    let mut impulse = AudioBuffer::silence(8_000, 8_000);
    impulse.left[6_000] = 1.0;
    effects::chorus(&mut impulse, 1.0, 20.0, 1.0);
    assert!((impulse.left[6_000] - 0.5).abs() < 1e-6);
    assert!(impulse.left[6_001] > 0.9);

    let bell = generators::bell(8_000, 1_000, 4_000.0, 0.2);
    assert!(bell.left.iter().all(|&sample| sample == 0.0));
    let mut rng = Rng::new(1);
    let partials = generators::partials(8_000, 1_000, "NaN:100;2000:100", 2.0, 1.0, 0.0, &mut rng);
    assert!(partials.left.iter().all(|&sample| sample == 0.0));

    let low = generators::sine(48_000, 4_800, 1_000.0, 0.0);
    let high = generators::sine(48_000, 4_800, 18_000.0, 0.0);
    let low = effects::pitch_resample(&low, 4.0, 4_800);
    let high = effects::pitch_resample(&high, 4.0, 4_800);
    let power = |buf: &AudioBuffer| buf.left[100..1_000].iter().map(|s| s * s).sum::<f32>();
    assert!(power(&high) < power(&low) * 0.001);
}

#[test]
fn test_limiter_ramps_into_isolated_peak_at_high_sample_rate() {
    use sona::dsp::{db_to_linear, effects};

    let sr = 192_000;
    let transient = 1_100;
    let mut input = vec![0.25; 2_000];
    input[transient] = 2.0;
    let mut buf = AudioBuffer::from_mono(sr, input);
    effects::limit(&mut buf, -1.2);
    let ceiling = db_to_linear(-1.2) as f32;
    assert!((buf.left[transient] - ceiling).abs() < 1e-6);
    let gain_delta = (buf.left[transient] / 2.0 - buf.left[transient - 1] / 0.25).abs();
    assert!(gain_delta < 1e-4, "gain snapped by {gain_delta}");
    assert_eq!(buf.left[100], 0.25);
    assert!(buf.left[transient - 800] < 0.249, "attack should start 5 ms out");
}

#[test]
fn test_fit_sound_machine_predicts_unseen_strike() {
    use sona::machine::{FitOptions, fit_sound_machine};

    // Synthesize a 3-mode resonant metal bowl independently at soft (v=0.25), medium (v=0.5), hard (v=1.0)
    let sr = 48_000u32;
    let frames = (sr as f64 * 1.2) as usize;
    let synth_take = |force: f64| -> AudioBuffer {
        let modes = [
            (440.0, 0.30, 0.25 + 0.55 * force),
            (710.0, 0.20, 0.10 + 0.35 * force),
            (1130.0, 0.14, 0.03 + 0.20 * force),
        ];
        let mut mono = vec![0.0f32; frames];
        let lead = 480usize; // 10ms silence lead-in
        for i in lead..frames {
            let t = (i - lead) as f64 / sr as f64;
            let attack = (t / (0.0012 - 0.0004 * force)).min(1.0);
            let mut sum = 0.0;
            for &(hz, tau, amp) in &modes {
                sum += amp * attack * (-t / tau).exp() * (2.0 * std::f64::consts::PI * hz * t).sin();
            }
            mono[i] = (sum * 0.6) as f32;
        }
        AudioBuffer::from_mono(sr, mono)
    };

    let soft = vec![synth_take(0.0), synth_take(0.05)];
    let hard = vec![synth_take(0.95), synth_take(1.0)];
    let held_out_medium = synth_take(0.5);

    let fit = fit_sound_machine(
        &soft,
        &hard,
        &FitOptions {
            label: "test_bowl".to_string(),
            ..FitOptions::default()
        },
    )
    .expect("fit sound machine");

    assert!(fit.line_count < 25, "expected <25 readable lines, got {}", fit.line_count);
    assert!(!fit.code.contains("partials("), "must not embed partials() tables");
    assert!(!fit.code.contains("residual("), "must not embed residual() tables");
    assert!(fit.modes.len() >= 3, "expected at least 3 recovered modes");

    // Verify all 3 fundamental modal frequencies are recovered within 3 Hz
    for expected_hz in [440.0, 710.0, 1130.0] {
        let best_err = fit
            .modes
            .iter()
            .map(|m| (m.hz - expected_hz).abs())
            .fold(f64::INFINITY, f64::min);
        assert!(
            best_err < 3.0,
            "mode {} Hz not accurately recovered (closest error {:.2} Hz, modes={:?})",
            expected_hz,
            best_err,
            fit.modes.iter().map(|m| m.hz).collect::<Vec<_>>()
        );
    }

    // Render predicted unseen medium strike at force=0.5 and verify strict QA + high match
    let predicted = dsl::render_source(
        &fit.code,
        &RenderOptions {
            vars: vec![("force".to_string(), "0.5".to_string())],
            ..RenderOptions::default()
        },
    )
    .expect("render predicted strike");
    let qa = analysis::analyze(&predicted);
    assert_eq!(qa.verdict, "pass", "QA failed: {:?}", qa.notes);
    assert_eq!(qa.clipping_samples, 0);

    let cmp = analysis::compare(&held_out_medium, &predicted);
    assert!(
        cmp.overall_match_pct >= 55.0,
        "predicted medium strike match too low: {:.1}%",
        cmp.overall_match_pct
    );
}

#[test]
fn test_v07_pitch_modulated_oscillators_and_modes_bank() {
    // 1. Pitch-modulated square laser zap + vibrato sine + sweeping FM
    let laser_code = r#"
duration 350ms
let zap = square(ramp(1400Hz, 120Hz, exp), pw=0.45) |> env(1ms, 300ms)
let lead = sine(lfo(7Hz, 430Hz, 450Hz)) |> env(5ms, 280ms) |> gain(-8dB)
let fm_drop = fm(ramp(880Hz, 220Hz), ratio=1.5, index=3.5, decay=180ms) |> env(1ms, 240ms) |> gain(-10dB)
mix(zap, lead, fm_drop) |> normalize(-14LUFS) |> limit(-1.2dB)
"#;
    let laser = dsl::render_source(laser_code, &RenderOptions::default()).expect("render pitch-mod");
    let qa = analysis::analyze(&laser);
    assert_eq!(qa.verdict, "pass", "pitch-mod QA failed: {:?}", qa.notes);
    assert_eq!(qa.clipping_samples, 0);

    // Verify pitch actually swept down (first 40ms brighter than last 100ms)
    let sr = laser.sample_rate as usize;
    let early = AudioBuffer {
        sample_rate: laser.sample_rate,
        left: laser.left[..sr / 20].to_vec(),
        right: laser.right[..sr / 20].to_vec(),
    };
    let late = AudioBuffer {
        sample_rate: laser.sample_rate,
        left: laser.left[sr / 5..(sr / 5 + sr / 10).min(laser.len())].to_vec(),
        right: laser.right[sr / 5..(sr / 5 + sr / 10).min(laser.len())].to_vec(),
    };
    assert!(
        analysis::analyze(&early).spectral_centroid_hz > analysis::analyze(&late).spectral_centroid_hz + 400.0,
        "square ramp should sweep downward in frequency"
    );

    // 2. Custom inharmonic mode bank (`modes`) + Nyquist culling safety
    let chime_code = r#"
duration 900ms
modes(520Hz, ratios="1, 2.756, 5.404, 8.933, 99.0", decays="0.7, 0.45, 0.25, 0.14, 0.1", amps="1, 0.55, 0.28, 0.12, 1.0", attack=1ms, spread=0.45)
  |> fade(out=60ms) |> normalize(-14LUFS) |> limit(-1.2dB)
"#;
    let chime = dsl::render_source(chime_code, &RenderOptions::default()).expect("render modes");
    let cqa = analysis::analyze(&chime);
    assert_eq!(cqa.verdict, "pass", "modes QA failed: {:?}", cqa.notes);
    assert_eq!(cqa.clipping_samples, 0);
    assert!(cqa.stereo_width > 0.05, "spread should produce stereo width");
}

#[test]
fn test_v07_psychoacoustic_ears_and_smart_decompiler() {
    let target_code = r#"
duration 160ms
seed 7
let click = noise(white, dur=18ms) |> bpf(3200Hz, q=1.8) |> env(0.5ms, 14ms)
let body = sine(640Hz) |> env(0.5ms, 95ms) |> gain(-3dB)
mix(click, body) |> normalize(-14LUFS) |> limit(-1.2dB)
"#;
    let target = dsl::render_source(target_code, &RenderOptions::default()).expect("render target");

    // Identical sound scores ~100% perceptually; totally unrelated sound scores much lower
    let self_cmp = analysis::compare(&target, &target);
    assert!(
        self_cmp.perceptual_match_pct > 99.0,
        "identical perceptual score should be >99%, got {:.1}%",
        self_cmp.perceptual_match_pct
    );

    let unrelated = dsl::render_source("duration 160ms\nsaw(90Hz) |> normalize(-14LUFS) |> limit(-1.2dB)", &RenderOptions::default()).unwrap();
    let diff_cmp = analysis::compare(&target, &unrelated);
    assert!(
        diff_cmp.perceptual_match_pct < 65.0,
        "unrelated sound perceptual score should be <65%, got {:.1}%",
        diff_cmp.perceptual_match_pct
    );

    // Fast smart decompiler run (`effort: 0.08`) must emit <=15 readable lines, no partials(), pass QA, and score cleanly
    let res = sona::reverse::reverse_audio(
        &target,
        &sona::reverse::ReverseOptions {
            mode: sona::reverse::ReverseMode::Smart,
            max_iters: 48,
            effort: 0.08,
            label: "click_body".to_string(),
        },
    )
    .expect("smart decompile succeeded");

    let lines = res.code.lines().filter(|l| !l.trim().is_empty()).count();
    assert!(lines <= 15, "expected <=15 readable lines, got {}\n{}", lines, res.code);
    assert!(!res.code.contains("partials("), "smart mode must never dump partials()");
    assert!(!res.code.contains("residual("), "smart mode must never dump residual()");
    assert!(
        res.comparison.perceptual_match_pct >= 65.0,
        "smart decompile perceptual match too low: {:.1}%\ncode:\n{}",
        res.comparison.perceptual_match_pct,
        res.code
    );
    let qa = analysis::analyze(&res.reconstructed);
    assert_eq!(qa.verdict, "pass", "reconstructed smart audio failed QA: {:?}", qa.notes);
    assert_eq!(qa.clipping_samples, 0);
}

#[test]
fn test_ddsp_decompiler_beats_chance_and_passes_qa() {
    // Three layers, three onsets, a pitch sweep: nothing here is a template.
    let target_code = r#"
duration 260ms
seed 7
let zap = square(ramp(1400Hz, 260Hz), pw=0.3, dur=120ms) |> env(1ms, 110ms) |> gain(-6dB)
let body = sine(180Hz) |> env(1ms, 200ms)
let air = at(40ms, noise(white) |> bpf(5200Hz, q=1.2) |> env(1ms, 60ms) |> gain(-8dB))
mix(zap, body, air) |> normalize(-14LUFS) |> limit(-1.2dB)
"#;
    let target = dsl::render_source(target_code, &RenderOptions::default()).expect("render target");
    let res = sona::reverse::reverse_audio(
        &target,
        &sona::reverse::ReverseOptions {
            mode: sona::reverse::ReverseMode::parse("ddsp").unwrap(),
            max_iters: 0,
            effort: 0.05,
            label: "zap".to_string(),
        },
    )
    .expect("ddsp decompile succeeded");
    let lines = res.code.lines().filter(|l| !l.trim().is_empty()).count();
    assert!(lines <= 15 && !res.code.contains("partials("), "unreadable output:
{}", res.code);
    assert!(
        res.comparison.perceptual_match_pct >= 70.0,
        "perceptual match {:.1}%
{}",
        res.comparison.perceptual_match_pct,
        res.code
    );
    let qa = analysis::analyze(&res.reconstructed);
    assert_eq!(qa.verdict, "pass", "QA failed: {:?}", qa.notes);
    assert_eq!(qa.clipping_samples, 0);
}

#[test]
fn test_v08_agent_vision_telemetry_zoom_compare_and_verify() {
    // 1. Late high-frequency tone at 8.5s in a 10s buffer must be detected (old 256-frame cap stopped at ~6s).
    let sr = 44_100u32;
    let total = sr as usize * 10;
    let mut late = sona::dsp::AudioBuffer::silence(sr, total);
    let tone_start = sr as usize * 8 + sr as usize / 2;
    for i in tone_start..total {
        let t = i as f64 / sr as f64;
        let s = (0.4 * (std::f64::consts::TAU * 8000.0 * t).sin()) as f32;
        late.left[i] = s;
        late.right[i] = s;
    }
    let late_rep = analysis::analyze(&late);
    assert!(late_rep.coverage_sec >= 9.9, "expected full coverage, got {}", late_rep.coverage_sec);
    assert!(
        late_rep.bands_db.air_6k_20k > -55.0,
        "late 8kHz tone at 8.5s should be visible in air band, got {:.1} dB",
        late_rep.bands_db.air_6k_20k
    );

    // 2. Timestamped clip_span + click detection + hf_diff + absolute timestamps on --from/--to zoom.
    let mut dirty = dsl::render_source(
        "duration 500ms; sine(440Hz) |> env(5ms, 450ms) |> gain(-6dB)",
        &RenderOptions::default(),
    )
    .expect("render clean tone");
    // Inject a 1-sample click at 250ms and a left-channel clip span at 320..322ms.
    let click_i = (sr as f64 * 0.250) as usize;
    dirty.left[click_i] = 0.92;
    dirty.right[click_i] = 0.92;
    let clip0 = (sr as f64 * 0.320) as usize;
    let clip1 = (sr as f64 * 0.322) as usize;
    for i in clip0..clip1 {
        dirty.left[i] = 1.0;
    }
    let (_, zoom_rep) = analysis::analyze_window(&dirty, Some(200.0), Some(400.0)).expect("zoom window");
    assert!((zoom_rep.window_from_ms - 200.0).abs() < 1.0);
    assert!((zoom_rep.window_to_ms - 400.0).abs() < 1.0);
    assert!(zoom_rep.hf_diff_max > 0.35, "expected high hf_diff_max, got {}", zoom_rep.hf_diff_max);
    assert!(
        zoom_rep.events.iter().any(|e| e.kind == "click" && (e.t_start_ms - 250.0).abs() < 2.0),
        "expected click event at ~250ms, got {:?}",
        zoom_rep.events
    );
    assert!(
        zoom_rep
            .events
            .iter()
            .any(|e| e.kind == "clip_span" && e.channel == "L" && (e.t_start_ms - 320.0).abs() < 2.0),
        "expected L clip_span at ~320ms, got {:?}",
        zoom_rep.events
    );

    // 3. Deterministic --verify assertions catch failures with exact intervals and pass clean renders.
    let v_fail = analysis::verify_report(&zoom_rep, "clip=0,no_clicks,hf_diff<0.35").expect("verify fail");
    assert!(!v_fail.passed);
    assert!(v_fail.checks.iter().all(|c| !c.passed));
    assert!(!v_fail.checks[0].failing_intervals_ms.is_empty());

    let clean = dsl::render_source(
        "duration 400ms; sine(330Hz) |> env(5ms, 320ms) |> fade(out=30ms) |> normalize(-14LUFS) |> limit(-1.2dB)",
        &RenderOptions::default(),
    )
    .expect("render clean");
    let clean_rep = analysis::analyze(&clean);
    let v_pass = analysis::verify_report(&clean_rep, "pass,clip=0,no_clicks,lufs=-16..-12,peak<-1.0")
        .expect("verify pass");
    assert!(v_pass.passed, "expected clean render to pass verify: {:?}", v_pass.checks);

    // 4. Compare reports timing lag_ms, localized worst_cells, and renders signed-residual compare PNG.
    let delayed = dsl::render_source(
        "duration 400ms; at(35ms, sine(330Hz) |> env(5ms, 320ms)) |> lpf(180Hz) |> fade(out=30ms) |> normalize(-14LUFS) |> limit(-1.2dB)",
        &RenderOptions::default(),
    )
    .expect("render delayed");
    let cmp = analysis::compare(&clean, &delayed);
    assert!(
        (cmp.lag_ms - 35.0).abs() <= 4.0,
        "expected ~+35ms lag, got {:.1}ms",
        cmp.lag_ms
    );
    assert!(!cmp.worst_cells.is_empty(), "expected localized worst_cells");
    let diff_png = sona::png::render_compare_png(&clean, &delayed, &cmp, "ZOOM COMPARE TEST", None);
    assert!(diff_png.starts_with(b"\x89PNG\r\n\x1a\n"));
}


/// Strongest bin between `lo` and `hi` Hz in a 4096-point window at `at` seconds.
fn peak_hz(buf: &AudioBuffer, at: f64, lo: f64, hi: f64) -> f64 {
    let n = 4096;
    let sr = buf.sample_rate as f64;
    let start = (at * sr) as usize;
    let mut bins: Vec<Complex> = (0..n)
        .map(|i| {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
            Complex::new(w * buf.left.get(start + i).copied().unwrap_or(0.0) as f64, 0.0)
        })
        .collect();
    fft_in_place(&mut bins);
    let k = ((lo / sr * n as f64) as usize..(hi / sr * n as f64) as usize).max_by(|&a, &b| bins[a].mag().total_cmp(&bins[b].mag())).unwrap();
    k as f64 * sr / n as f64
}

fn assert_clean(buf: &AudioBuffer, what: &str) {
    let qa = analysis::analyze(buf);
    assert_eq!(qa.verdict, "pass", "{what}: QA {:?}", qa.notes);
    assert_eq!(qa.clipping_samples, 0, "{what} clips");
    assert!(qa.hf_diff_max < 0.18, "{what}: hf_diff {}", qa.hf_diff_max);
}

#[test]
fn test_v09_voice_texture_and_gliding_modes() {
    let opts = RenderOptions::default();
    let render = |code: &str| dsl::render_source(code, &opts).unwrap_or_else(|e| panic!("{e}\n{code}"));

    // voice(): pitch knots, vowel formants, breath; `tune` moves pitch only.
    let sing = |tune: f64| {
        render(&format!(
            "duration 800ms\nvoice(\"196>196>196\", formants=\"a\", breath=0.2, attack=30ms, decay=1.2s, tune={tune}) |> normalize(-14LUFS) |> limit(-1.2dB)"
        ))
    };
    let (low, high) = (sing(1.0), sing(2.0));
    assert_clean(&low, "voice");
    assert!((peak_hz(&low, 0.2, 150.0, 260.0) - 196.0).abs() < 12.0);
    assert!((peak_hz(&high, 0.2, 300.0, 500.0) - 392.0).abs() < 12.0);
    let curve = render("duration 600ms\nvoice(ramp(150Hz, 300Hz), formants=\"700>400, 1200>2200, 2600\", widths=\"80,90,120\", gains=\"0,-4,-10dB\", level=\"-12>0>-6dB\", tilt=0.8) |> fade(in=0ms, out=40ms) |> normalize(-14LUFS) |> limit(-1.2dB)");
    assert_clean(&curve, "voice curve");
    let (from, to) = (peak_hz(&curve, 0.02, 100.0, 200.0), peak_hz(&curve, 0.45, 200.0, 330.0));
    assert!((135.0..175.0).contains(&from) && (235.0..300.0).contains(&to), "pitch curve {from} -> {to}");

    // texture(): band knots, colour and decay.
    let rain = render("duration 900ms\ntexture(bands=\"-6>-20>-40, -3>-18, 0>-12>-36, -6, -12>-30dB\", color=pink, decay=700ms, seed=7) |> normalize(-14LUFS) |> limit(-1.2dB)");
    assert_clean(&rain, "texture");
    let centroid = |color: &str| analysis::analyze(&render(&format!("duration 500ms\ntexture(10, color={color}, seed=3) |> normalize(-14LUFS) |> limit(-1.2dB)"))).spectral_centroid_hz;
    assert!(centroid("brown") < centroid("white") * 0.6, "colour should tilt the bands");
    assert!(dsl::render_source("texture(color=plaid)", &opts).is_err());

    // modes(): onset delays the strike, glide bends the pitch.
    let thump = render("duration 700ms\nmodes(150Hz, ratios=\"1\", decays=\"0.8\", glide=0.4, glide_time=60ms, onset=100ms) |> normalize(-14LUFS) |> limit(-1.2dB)");
    assert_clean(&thump, "gliding modes");
    let silent = thump.left[..(0.095 * 44_100.0) as usize].iter().all(|v| v.abs() < 1e-6);
    assert!(silent, "onset must keep the start silent");
    let (start, end) = (peak_hz(&thump, 0.1, 40.0, 400.0), peak_hz(&thump, 0.45, 40.0, 400.0));
    assert!(start > 85.0 && (end - 60.0).abs() < 12.0, "glide {start} -> {end}");
}

#[test]
fn test_v09_bank_decompiles_voice_and_foley_to_editable_layers() {
    let sung = dsl::render_source(
        r#"
duration 700ms
seed 9
let src = saw(arc(150Hz, 235Hz, 170Hz, pos=0.4))
let f1 = src |> bpf(ramp(760Hz, 300Hz), q=7)
let f2 = src |> bpf(ramp(1180Hz, 2250Hz), q=11) |> gain(-4dB)
let f3 = src |> bpf(2650Hz, q=14) |> gain(-9dB)
mix(f1, f2, f3) |> env(40ms, 600ms, 0.45, 90ms) |> normalize(-16LUFS) |> limit(-1.2dB)
"#,
        &RenderOptions::default(),
    )
    .unwrap();
    let preset = |n: &str| dsl::render_source(PRESETS.iter().find(|p| p.name == n).unwrap().code, &RenderOptions::default()).unwrap();
    // (target, layer that must appear, floor for the perceptual match). The
    // gradient decompiler (`--mode ddsp`, effort 0.1) scores 54 and 63 here.
    for (name, target, layer, floor) in [("sung vowel", sung, "voice(", 72.0), ("sword clash", preset("sfx-sword-clash"), "modes(", 67.0)] {
        let res = sona::reverse::reverse_audio(
            &target,
            &sona::reverse::ReverseOptions { mode: sona::reverse::ReverseMode::parse("bank").unwrap(), max_iters: 0, effort: 0.05, label: name.into() },
        )
        .unwrap();
        let code = &res.code;
        assert!(code.contains(layer) && !code.contains("partials("), "{name}:\n{code}");
        assert!(code.contains("param tune") && code.contains("|> normalize("), "{name} not editable:\n{code}");
        assert!(res.comparison.perceptual_match_pct >= floor, "{name}: {:.1}%\n{code}", res.comparison.perceptual_match_pct);
        assert_clean(&res.reconstructed, name);
        // The knob is live: retuning changes the sound and stays clean.
        let opts = RenderOptions { vars: vec![("tune".into(), "1.5".into())], ..RenderOptions::default() };
        let tuned = dsl::render_source(code, &opts).unwrap();
        assert_clean(&tuned, name);
        let moved = tuned.left.iter().zip(&res.reconstructed.left).any(|(a, b)| (a - b).abs() > 1e-3);
        assert!(moved, "{name}: tune knob did nothing");
    }
}

#[test]
fn gated_layers_and_waveguide_render_cleanly() {
    let render = |code: &str| dsl::render_source(code, &RenderOptions::default()).unwrap();
    for layer in ["modes(480Hz, onset=15ms", "texture(4, seed=9", "voice(196Hz, formants=\"a\""] {
        let open = render(&format!("duration 300ms\n{layer})"));
        let cut = render(&format!("duration 300ms\n{layer}, gate=200ms, release=15ms)"));
        assert_eq!(open.left[..8820], cut.left[..8820]);
        assert!(cut.left[9482..].iter().chain(&cut.right[9482..]).all(|&v| v == 0.0));
        let mid = 9151;
        assert!((cut.left[mid] - 0.5 * open.left[mid]).abs() <= 0.002 * open.left[mid].abs() + 1e-7);
    }
    for name in ["pipe", "waveguide"] {
        let audio = render(&format!(
            "duration 950ms\nseed 5\n{name}(D4, jet=0.62, breath=0.15, bright=0.7, vibrato=9, decay=2s) |> normalize(-14LUFS) |> limit(-1.2dB)"
        ));
        assert_clean(&audio, name);
        assert_eq!((audio.left[0], audio.left[audio.len() - 1]), (0.0, 0.0));
        assert!(analysis::analyze(&audio).hf_diff_max < 0.04);
    }
}

#[test]
fn auto_beats_prior_single_family_scores_with_qa_and_live_knobs() {
    use sona::reverse::{ReverseMode, ReverseOptions, reverse_audio};
    // Freeze the v0.9.0 floors, and also run the live single-family
    // decompilers on a short example won by each branch of the hybrid.
    for (name, ddsp, bank) in [
        ("ui-wood-tap", 82.2, 66.1),
        ("game-laser", 76.7, 64.2),
        ("game-footstep", 70.7, 41.0),
        ("sfx-kill-confirm", 64.8, 71.0),
    ] {
        let opts = RenderOptions::default();
        let audio = dsl::render_source(PRESETS.iter().find(|p| p.name == name).unwrap().code, &opts).unwrap();
        let result = reverse_audio(&audio, &ReverseOptions {
            mode: ReverseMode::parse("auto").unwrap(), effort: 0.1, ..Default::default()
        }).unwrap();
        let score = result.comparison.perceptual_match_pct;
        assert!(score > ddsp && score > bank, "{name}: {score}");
        if matches!(name, "game-laser" | "ui-wood-tap") {
            for mode in [ReverseMode::Bank, ReverseMode::Ddsp] {
                let fallback = reverse_audio(&audio, &ReverseOptions { mode, effort: 0.1, ..Default::default() }).unwrap();
                let baseline = fallback.comparison.perceptual_match_pct;
                assert!(score > baseline, "{name}: auto {score}, {mode:?} {baseline}");
            }
        }
        assert!(!result.code.contains("partials(") && result.code.contains("param tune"));
        assert_clean(&result.reconstructed, name);
        let printed = dsl::render_source(&result.code, &opts).unwrap();
        assert_eq!(printed.left, result.reconstructed.left);
        assert_eq!(printed.right, result.reconstructed.right);
        let moved = dsl::render_source(&result.code, &RenderOptions { vars: vec![("tune".into(), "0.8".into())], ..opts }).unwrap();
        assert!(printed.left.iter().zip(&moved.left).any(|(x, y)| (x - y).abs() > 0.001));
    }
}

#[test]
fn auto_handles_short_low_rate_input_and_rejects_silence() {
    use sona::decompile::auto;
    let note = dsl::render_source("rate 8000\nduration 40ms\nsine(480Hz) |> fade(in=1ms, out=10ms)", &Default::default()).unwrap();
    let fit = auto::decompile(&note, 0.01).unwrap();
    let audio = dsl::render_source(&fit.code, &Default::default()).unwrap();
    assert_eq!(audio.sample_rate, 8000);
    assert_clean(&audio, "short low-rate note");
    assert!(auto::decompile(&AudioBuffer::silence(8000, 400), 0.1).is_err());
}
