use sona::analysis::{analyze, compare};
use sona::decompile::ddsp::{Strategy, decompile};
use sona::dsl::{RenderOptions, extract_params, render_source};
use sona::json::{Json, base64_encode};
use sona::wav::{WavFormat, decode_wav, encode_wav};
use std::time::Instant;

const CASES: &[(&str, &str)] = &[
    (
        "Pitch zap",
        "duration 340ms\nsquare(ramp(1680Hz, 190Hz, exp), pw=0.29, dur=260ms) |> env(attack=2ms, decay=250ms)",
    ),
    (
        "Metal hit",
        "duration 570ms\nmodes(463Hz, ratios=\"1,1.57,2.83,4.09\", decays=\"1,0.68,0.42,0.25\", amps=\"1,0.64,0.37,0.18\", decay=410ms)",
    ),
    (
        "Noise whoosh",
        "duration 690ms\nseed 314\nnoise(pink, dur=620ms) |> bpf(ramp(430Hz, 4800Hz, exp), q=2) |> env(attack=140ms, decay=450ms)",
    ),
    (
        "Kick",
        "duration 360ms\nkick(145Hz, 52Hz, decay=235ms, punch=0.57)",
    ),
    (
        "Snare",
        "duration 410ms\nseed 7\nsnare(184Hz, decay=225ms, snappy=0.72)",
    ),
    (
        "Vocal texture",
        "duration 730ms\nsaw(147Hz) |> formant(\"a\") |> env(attack=68ms, decay=590ms)",
    ),
    (
        "Foley hits",
        "duration 880ms\nseed 81\nlet tap = modal(337Hz, material=wood, decay=115ms)\nlet scrape = noise(pink, dur=145ms) |> bpf(790Hz, q=1.4) |> env(attack=12ms, decay=108ms)\nmix(tap, at(260ms, scrape), at(570ms, tap))",
    ),
];

fn main() -> Result<(), String> {
    let opts = RenderOptions {
        sample_rate_override: Some(44_100),
        ..Default::default()
    };
    let mut fixtures = Vec::new();
    for &(name, source) in CASES {
        let patch = format!("{source}\n|> normalize(-14LUFS) |> limit(-1.2dB)");
        let reference = render_source(&patch, &opts).map_err(|e| format!("{name}: {e}"))?;
        let wav = encode_wav(&reference, WavFormat::Pcm16);
        let reference = decode_wav(&wav)?;
        let mut results = Vec::new();
        for strategy in [Strategy::Direct, Strategy::Distill] {
            let start = Instant::now();
            let code = decompile(&reference, strategy)?;
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let candidate = render_source(&code, &opts)?;
            let score = compare(&reference, &candidate);
            let qa = analyze(&candidate);
            let params = extract_params(&code)?;
            assert_eq!(params.len(), 4, "{name}: {code}");
            assert!(code.lines().count() <= 15 && !code.contains("partials("));
            assert_eq!(qa.clipping_samples, 0);
            let mut survival = 0.0f64;
            let mut audible = 0;
            let mut passing_edits = 0;
            let mut tried = 0;
            for (knob, values) in [
                ("tune", ["0.8", "1.25"]),
                ("bright", ["0.8", "1.25"]),
                ("length", ["0.8", "1.25"]),
                ("weight", ["-4dB", "4dB"]),
            ] {
                for value in values {
                    let edit = render_source(
                        &code,
                        &RenderOptions {
                            vars: vec![(knob.into(), value.into())],
                            ..opts.clone()
                        },
                    )?;
                    let edit_qa = analyze(&edit);
                    let edit_score = compare(&reference, &edit);
                    let relative_change = candidate
                        .mono_mix()
                        .iter()
                        .zip(edit.mono_mix())
                        .map(|(&a, b)| f64::from(a - b).powi(2))
                        .sum::<f64>()
                        / candidate
                            .mono_mix()
                            .iter()
                            .map(|&v| f64::from(v).powi(2))
                            .sum::<f64>();
                    audible += usize::from(relative_change > 1e-5);
                    passing_edits +=
                        usize::from(edit_qa.verdict == "pass" && edit_qa.clipping_samples == 0);
                    tried += 1;
                    survival +=
                        (edit_score.perceptual_match_pct / score.perceptual_match_pct).min(1.0);
                }
            }
            results.push(Json::obj([
                ("code", Json::str(&code)),
                ("native_ms", Json::num(ms)),
                (
                    "perceptual_match_pct",
                    Json::num(score.perceptual_match_pct),
                ),
                ("overall_match_pct", Json::num(score.overall_match_pct)),
                ("lines", Json::num(code.lines().count() as f64)),
                (
                    "edit_survival_pct",
                    Json::num(100.0 * survival / tried as f64),
                ),
                ("edits_changed", Json::num(audible as f64)),
                ("edits_qa_pass", Json::num(passing_edits as f64)),
                ("qa", Json::str(qa.verdict)),
            ]));
        }
        fixtures.push(Json::obj([
            ("name", Json::str(name)),
            ("wav", Json::str(base64_encode(&wav))),
            ("results", Json::Array(results)),
        ]));
    }
    println!("{}", Json::Array(fixtures).to_compact_string());
    Ok(())
}
