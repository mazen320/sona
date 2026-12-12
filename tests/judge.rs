use sona::{
    dsl::{RenderOptions, render_source},
    dsp::AudioBuffer,
    json::{self, Json},
    presets,
    wav::{WavFormat, encode_wav},
};
use std::{fs, path::Path, process::Command};

fn number(j: &Json, k: &str) -> f64 {
    j.get(k)
        .and_then(Json::as_f64)
        .unwrap_or_else(|| panic!("Missing {k}: {j}"))
}

fn run(dir: &Path, args: &[&str]) -> Json {
    let output = Command::new(env!("CARGO_BIN_EXE_sona"))
        .current_dir(dir)
        .arg("judge")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap()
}

fn preset(name: &str) -> AudioBuffer {
    render_source(
        presets::find_preset(name).unwrap().code,
        &RenderOptions::default(),
    )
    .unwrap()
}

fn add_tone(mut audio: AudioBuffer, hz: f64) -> AudioBuffer {
    audio.scale(0.18);
    for i in 0..audio.len() {
        let t = i as f64 / audio.sample_rate as f64;
        let edge = (t.min(audio.duration_sec() - t) * 100.).min(1.);
        let x = (0.38 * edge * (std::f64::consts::TAU * hz * t).sin()) as f32;
        audio.left[i] += x;
        audio.right[i] += x;
    }
    audio
}

#[test]
fn cli_separates_degradations_and_learns_held_out_taste() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("judge-{}", std::process::id()));
    fs::create_dir_all(dir.join("refs")).unwrap();
    let write = |name: &str, audio: &AudioBuffer| {
        fs::write(dir.join(name), encode_wav(audio, WavFormat::Pcm16)).unwrap();
    };
    let clean = preset("ui-confirm");
    write("refs/clean.wav", &clean);
    write("refs/copy.WAV", &clean);
    let mut inverted = clean.clone();
    for x in &mut inverted.right {
        *x = -*x;
    }
    write("phase.wav", &inverted);
    write("harsh.wav", &add_tone(clean.clone(), 3500.));
    write("mud.wav", &add_tone(clean, 33.));
    fs::write(dir.join("alias.sona"),"duration 0.6s; saw(9200Hz) |> drive(9) |> fade(in=5ms,out=25ms) |> normalize(-14LUFS) |> limit(-1.2dB)").unwrap();
    let score = |r: &Json| number(r, "psychoacoustic_score");
    let target = run(&dir, &["refs/clean.wav", "--ref", "refs"]);
    let baseline = score(&target);
    assert_eq!(number(&target, "reference_fit_score"), 100.);
    assert_eq!(number(target.get("reference").unwrap(), "count"), 2.);
    let mut scores = Vec::new();
    for (file, kind) in [
        ("harsh.wav", "ear-fatigue"),
        ("phase.wav", "mono-loss"),
        ("mud.wav", "sub-rumble"),
        ("alias.sona", "aliasing"),
    ] {
        let result = run(&dir, &[file, "--ref", "refs"]);
        let Some(Json::Array(defects)) = result.get("defects") else {
            panic!()
        };
        assert!(
            defects.iter().any(|d| d.get("kind") == Some(&Json::str(kind))),
            "{file}: {result}"
        );
        for d in defects {
            assert!(number(d, "t_start_ms") < number(d, "t_end_ms"));
            let fix = d.get("fix").and_then(Json::as_str).unwrap();
            render_source(
                &format!("duration 0.1s; sine(440Hz) |> {fix} |> normalize(-14LUFS) |> limit(-1.2dB)"),
                &RenderOptions::default(),
            )
            .unwrap();
        }
        scores.push(score(&result));
        assert!(score(&result) < baseline - 20., "{baseline} vs {file}: {result}");
        assert!(number(&result, "reference_fit_score") < 95.);
    }
    // The target preset and frequency are absent from calibration.
    let mut stats = Json::Null;
    for (i, name) in [
        "ui-error",
        "ui-notification",
        "ui-unlock",
        "ui-wood-tap",
        "game-coin",
        "game-powerup",
    ]
    .iter()
    .enumerate()
    {
        let a = preset(name);
        write("a.wav", &a);
        write("b.wav", &add_tone(a, 3100. + i as f64 * 135.));
        let (a, b, pick) = if i % 2 == 0 {
            ("a.wav", "b.wav", "a")
        } else {
            ("b.wav", "a.wav", "b")
        };
        stats = run(&dir, &["--ab", a, b, "--pick", pick, "--taste", "taste.json"]);
    }
    let taste = |file| number(&run(&dir, &[file, "--taste", "taste.json"]), "taste_score");
    let (win, lose) = (taste("refs/clean.wav"), taste("harsh.wav"));
    println!(
        "ui-confirm={baseline:.1} harsh/phase/mud/alias={scores:.1?}; held out taste={win:.1}/{lose:.1} {stats}"
    );
    assert_eq!(number(&stats, "pairs"), 6.);
    assert_eq!(number(&stats, "train_accuracy"), 1.);
    assert_eq!(number(&stats, "leave_one_out_accuracy"), 1.);
    assert!(win > 50. && win - lose > 30.);
    let saved = fs::read(dir.join("taste.json")).unwrap();
    let bad = Command::new(env!("CARGO_BIN_EXE_sona"))
        .current_dir(&dir)
        .args([
            "judge",
            "--ab",
            "a.wav",
            "b.wav",
            "--pick",
            "c",
            "--taste",
            "taste.json",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert_eq!(fs::read(dir.join("taste.json")).unwrap(), saved);
    assert!(!dir.join("taste.json.tmp").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn judge_all_builtin_scripts() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("judge-smoke-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut scores = Vec::new();
    for p in presets::PRESETS {
        fs::write(dir.join("input.sona"), p.code).unwrap();
        let report = run(&dir, &["input.sona"]);
        assert_eq!(report.get("technical_ok"), Some(&Json::Bool(true)), "{}", p.name);
        for score in [
            number(&report, "role_fit_score"),
            number(&report, "psychoacoustic_score"),
        ] {
            assert!((0.0..=100.).contains(&score), "{}: {score}", p.name);
        }
        scores.push(number(&report, "psychoacoustic_score"));
    }
    fs::remove_dir_all(dir).unwrap();
    scores.sort_by(f64::total_cmp);
    println!(
        "{} presets mean {:.1} range {:.1}..{:.1}",
        scores.len(),
        scores.iter().sum::<f64>() / scores.len() as f64,
        scores[0],
        scores.last().unwrap()
    );
    assert_eq!(scores.len(), 28);
    assert!(scores[scores.len() / 2] >= 75.);
}
