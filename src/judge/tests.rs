use super::*;

fn tone(freqs: &[f64]) -> AudioBuffer {
    AudioBuffer::from_mono(
        44100,
        (0..44100)
            .map(|i| {
                freqs
                    .iter()
                    .map(|f| (std::f64::consts::TAU * f * i as f64 / 44100.).sin() * 0.2)
                    .sum::<f64>() as f32
            })
            .collect(),
    )
}

#[test]
fn sharpness_tracks_bark_position() {
    let low = measure::measure(&tone(&[1000.]), None);
    let high = measure::measure(&tone(&[9000.]), None);
    assert!((0.7..1.5).contains(&low.sharpness));
    assert!(high.sharpness > 3. * low.sharpness);
}

#[test]
fn roughness_peaks_inside_critical_band() {
    let rough = |b| measure::measure(&tone(&[1000., b]), None).roughness;
    assert!(rough(1040.) > 0.5);
    assert!(rough(1040.) > rough(1004.) + 0.4);
    assert!(rough(1040.) > rough(1400.) + 0.4);
}

#[test]
fn fold_down_tracks_affected_band_only() {
    let mut audio = tone(&[120., 6000.]);
    for (r, b) in audio.right.iter_mut().zip(tone(&[120.]).left) {
        *r -= 2. * b;
    }
    let m = measure::measure(&audio, None);
    assert!(m.loss[0] > 30. && m.loss[2] < 0.1);
}

#[test]
fn aliasing_requires_folded_energy() {
    let alias = |src| {
        judge_source(src, &RenderOptions::default(), "auto")
            .unwrap()
            .metrics
            .alias_db
            .unwrap()
    };
    let clean = alias("duration 0.4s; sine(9200Hz) |> gain(-9dB)");
    let bright = alias("duration 0.4s; saw(9200Hz) |> drive(9) |> gain(-9dB)");
    assert!(clean < -55. && bright > -28., "clean={clean}, bright={bright}");
}

#[test]
fn priors_reward_stable_clicks_and_gently_beating_pads() {
    let short = "duration 90ms; sine(1200Hz) |> fade(in=1ms,out=70ms)";
    let fit = |src, role| {
        judge_source(src, &RenderOptions::default(), role)
            .unwrap()
            .role_fit_score
    };
    assert!(fit(short, "ui-click") > fit(short, "pad") + 20.);
    let pad = "duration 2s; mix(sine(440Hz), sine(443Hz)) |> fade(in=300ms,out=500ms)";
    assert!(fit(pad, "pad") > fit(pad, "ui-click") + 20.);
}

#[test]
fn detects_comb_in_one_channel_but_not_harmonic_gaps() {
    let metrics = |source| {
        let audio = render_source_for_test(source);
        measure::measure(&audio, None)
    };
    let comb = metrics("noise(white) |> haas(delay=5ms, mix=0.5)");
    assert!((comb.comb_hz - 200.).abs() < 5., "spacing {}", comb.comb_hz);
    assert_eq!(metrics("saw(440Hz)").comb_hz, 0.);
    assert_eq!(metrics("noise(white)").comb_hz, 0.);
    assert!(metrics("sine(3500Hz)").ringing > 0.85);
}

fn render_source_for_test(source: &str) -> AudioBuffer {
    dsl::render_source(
        &format!("duration 1s; {source} |> fade(in=5ms,out=80ms) |> normalize(-14LUFS) |> limit(-1.2dB)"),
        &RenderOptions::default(),
    )
    .unwrap()
}

#[test]
fn timestamps_follow_the_sustained_region_not_louder_short_burst() {
    let mut audio = tone(&[3500.]);
    for ch in [&mut audio.left, &mut audio.right] {
        ch[1200..22050].fill(0.);
        for v in &mut ch[..1200] {
            *v *= 3.;
        }
    }
    let report = judge_audio(&audio, "voice").unwrap();
    let fatigue = report
        .defects
        .iter()
        .find(|d| d.get("kind") == Some(&Json::str("ear-fatigue")))
        .unwrap();
    assert!(fatigue.get("t_start_ms").and_then(Json::as_f64).unwrap() > 450.);
}

#[test]
fn unavailable_alias_check_is_not_a_clean_bill_of_health() {
    let opts = RenderOptions {
        sample_rate_override: Some(192000),
        ..Default::default()
    };
    let script = judge_source("duration 20ms; sine(440Hz)", &opts, "auto").unwrap();
    assert!(script.metrics.alias_db.is_none());
    assert!(script.alias_note.contains("limit"));
    let silent = judge_audio(&AudioBuffer::silence(8000, 1), "auto").unwrap();
    assert!(!silent.technical_ok);
    assert_eq!(silent.psychoacoustic_score, 0.);
    assert!(judge_audio(&AudioBuffer::from_mono(44100, vec![f32::NAN]), "auto").is_err());
}
