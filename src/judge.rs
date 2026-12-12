//! Interpretable listening cues, not a calibrated loudness meter or an
//! aesthetic ground truth. Keep technical QA, priors and preferences separate.
#[cfg(not(target_arch = "wasm32"))]
pub mod files;
mod measure;
mod preference;
#[cfg(test)]
mod tests;

use crate::{
    analysis,
    dsl::{self, RenderOptions},
    dsp::{AudioBuffer, MAX_BUFFER_FRAMES},
    json::Json,
};
use measure::{Metrics, validate};
pub use preference::Profile;
use preference::{Features, SCALE, named};

pub const ROLES: [&str; 8] = [
    "auto",
    "ui-click",
    "kick",
    "snare",
    "sfx-impact",
    "pad",
    "voice",
    "music",
];
pub const NOTE: &str = "Heuristic listening cues, not a guarantee of quality or alias-free audio. Creative and narrative intent still need human ears.";

fn numbers<const N: usize>(x: [f64; N]) -> Json {
    Json::arr(x.map(Json::num))
}

fn infer(m: &Metrics, onsets: usize) -> &'static str {
    if m.duration > 4. && onsets > 5 {
        "music"
    } else if m.bass > 0.64 && m.duration < 1.1 && m.envelope[2] < -8. {
        "kick"
    } else if m.duration <= 0.24 {
        "ui-click"
    } else if m.duration < 0.85 && m.air > 0.14 && m.envelope[2] < -8. {
        "snare"
    } else if m.duration < 1.3 || m.envelope[2] < -22. {
        "sfx-impact"
    } else if m.motion < 0.14 || m.attack_ms > 250. {
        "pad"
    } else if m.bass < 0.5 && m.air < 0.08 {
        "voice"
    } else {
        "music"
    }
}

fn fit_role(m: &Metrics, role: &str) -> f64 {
    let d = m.duration;
    let slow = (m.attack_ms / 100.).min(1.);
    let short = (1. - d).max(0.);
    let long = (d - 0.4).clamp(0., 1.);
    let tail = (1. + m.envelope[2] / 18.).max(0.);
    let cost = match role {
        "ui-click" => 55. * long + 25. * slow + 12. * m.motion + 15. * m.sub,
        "kick" => 55. * (0.8 - m.bass).max(0.) + 20. * slow + 12. * tail + 25. * long,
        "snare" => 35. * m.bass + 20. * slow + 15. * tail + 25. * long + 15. * (1. - 8. * m.air).max(0.),
        "sfx-impact" => 22. * slow + 20. * tail + 18. * (d - 3.).clamp(0., 1.),
        "pad" => 50. * short + 18. * (1. - slow) + 32. * (m.roughness - 0.28).max(0.) + 12. * m.motion,
        "voice" => 48. * m.sub + 26. * m.air + 22. * m.ringing + 20. * short,
        "music" => 40. * (1. - d / 4.).max(0.) + 25. * m.sub + 20. * m.ringing,
        _ => unreachable!(),
    };
    (100. - cost).clamp(0., 100.)
}

pub struct Report {
    pub technical_ok: bool,
    pub psychoacoustic_score: f64,
    pub role_fit_score: f64,
    pub role: &'static str,
    pub defects: Vec<Json>,
    metrics: Metrics,
    technical: Json,
    alias_note: String,
    reference: Option<(f64, Json)>,
    taste: Option<(f64, Json)>,
}

impl Report {
    pub fn to_json(&self) -> Json {
        let m = &self.metrics;
        let mut fields = vec![
            ("technical_ok", Json::Bool(self.technical_ok)),
            ("technical", self.technical.clone()),
            ("psychoacoustic_score", Json::num(self.psychoacoustic_score)),
            ("role", Json::str(self.role)),
            ("role_fit_score", Json::num(self.role_fit_score)),
            ("features", named(m.features())),
            (
                "metrics",
                Json::obj([
                    ("duration_sec", Json::num(m.duration)),
                    ("sharpness_acum_like", Json::num(m.sharpness)),
                    ("roughness", Json::num(m.roughness)),
                    ("fatigue_2_5k_db", Json::num(m.fatigue)),
                    ("sustained_ms", Json::num(m.sustained_ms)),
                    ("sub_below_60_fraction", Json::num(m.sub)),
                    ("box_250_500_fraction", Json::num(m.boxy)),
                    (
                        "mono_loss_db",
                        Json::obj([
                            ("low", Json::num(m.loss[0])),
                            ("mid", Json::num(m.loss[1])),
                            ("high", Json::num(m.loss[2])),
                        ]),
                    ),
                    (
                        "envelope_db",
                        Json::obj([
                            ("attack", Json::num(m.envelope[0])),
                            ("body", Json::num(m.envelope[1])),
                            ("tail", Json::num(m.envelope[2])),
                        ]),
                    ),
                    ("attack_ms", Json::num(m.attack_ms)),
                    ("ring_hz", Json::num(m.ring_hz)),
                    ("ring_persistence", Json::num(m.ringing)),
                    ("comb_spacing_hz", Json::num(m.comb_hz)),
                    ("aliasing_db", m.alias_db.map(Json::num).unwrap_or(Json::Null)),
                    ("aliasing_check", Json::str(&self.alias_note)),
                    ("bark_db", numbers(m.bark)),
                    ("modulation_15_45_120_300", numbers(m.modulation)),
                ]),
            ),
            ("defects", Json::Array(self.defects.clone())),
            ("note", Json::str(NOTE)),
        ];
        if let Some((score, detail)) = &self.reference {
            fields.push(("reference_fit_score", Json::num(*score)));
            fields.push(("reference", detail.clone()));
        }
        if let Some((score, drivers)) = &self.taste {
            fields.push(("taste_score", Json::num(*score)));
            fields.push(("taste_drivers", drivers.clone()));
        }
        Json::obj(fields)
    }

    pub fn apply_taste(&mut self, profile: &Profile) -> Result<(), String> {
        self.taste = Some(profile.predict(self.metrics.features())?);
        Ok(())
    }

    pub fn apply_references(&mut self, pack: &ReferencePack) -> Result<(), String> {
        self.reference = Some(pack.compare(&self.metrics)?);
        Ok(())
    }
}

fn evaluate(audio: &AudioBuffer, m: Metrics, requested: &str, alias_note: String) -> Result<Report, String> {
    let qa = analysis::analyze(audio);
    let role = if requested == "auto" {
        infer(&m, qa.onsets_ms.len())
    } else {
        *ROLES
            .iter()
            .find(|&&r| r == requested)
            .ok_or_else(|| format!("Unknown role '{requested}': {}", ROLES.join("|")))?
    };
    let mut defects = Vec::new();
    let mut score = 100.;
    let duration = 1000. * m.duration;
    let mut flag = |kind: &str, ms: f64, cost: f64, detail: String, fix: &str| {
        score -= cost;
        defects.push(Json::obj([
            ("kind", Json::str(kind)),
            (
                "t_start_ms",
                Json::num((ms - m.window_ms / 2.).max(0.).min(duration)),
            ),
            ("t_end_ms", Json::num((ms + m.window_ms / 2.).min(duration))),
            ("penalty", Json::num(cost)),
            ("detail", Json::str(detail)),
            ("fix", Json::str(fix)),
        ]));
    };
    if qa.clipping_samples > 0 {
        let at = qa
            .events
            .iter()
            .find(|e| e.kind == "clip_span")
            .map_or(0., |e| e.t_start_ms);
        flag(
            "clipping",
            at,
            15.,
            format!("{} clipped samples; lower gain upstream", qa.clipping_samples),
            "gain(-6dB)",
        );
    }
    if qa.silent {
        flag(
            "silence",
            0.,
            100.,
            "Check the source and envelope before mastering".into(),
            "gain(6dB)",
        );
    }
    if m.sharpness > 2.65 {
        let cost = (10. * (m.sharpness - 2.4)).min(35.) * if duration < 180. { 0.45 } else { 1. };
        flag(
            "sharpness",
            m.sharp_at.ms,
            cost,
            format!("{:.2} acum-like", m.sharpness),
            "eq(high=-4dB, high_freq=6500Hz)",
        );
    }
    let tolerance = if role == "pad" { 0.48 } else { 0.34 };
    if m.roughness > tolerance {
        flag(
            "roughness",
            m.rough_at.ms,
            38. * (m.roughness - tolerance),
            "Reduce close detuning or shorten overlap".into(),
            "transient(attack=0, sustain=-0.25)",
        );
    }
    if m.fatigue > 5. && m.sustained_ms > 145. {
        flag(
            "ear-fatigue",
            m.fatigue_at.ms,
            (2. * m.fatigue).min(40.),
            format!("{:.1} dB above tilt for {:.0} ms", m.fatigue, m.sustained_ms),
            "eq(mid=-5dB, mid_freq=3500Hz)",
        );
    }
    let sub_limit = if role == "kick" { 0.72 } else { 0.43 };
    if m.sub > sub_limit {
        flag(
            "sub-rumble",
            m.sub_at.ms,
            (80. * (m.sub - sub_limit)).min(45.),
            format!("{:.0}% below 60 Hz", m.sub * 100.),
            "hpf(45Hz)",
        );
    }
    if m.boxy > 0.55 {
        flag(
            "boxy",
            m.box_at.ms,
            36. * (m.boxy - 0.55),
            format!("{:.0}% in 250–500 Hz", m.boxy * 100.),
            "eq(mid=-4dB, mid_freq=360Hz)",
        );
    }
    for (i, band) in ["low", "mid", "high"].iter().enumerate() {
        if m.loss[i] > 6. {
            flag(
                "mono-loss",
                m.phase_at[i].ms,
                (3. * (m.loss[i] - 4.)).min(42.),
                format!(
                    "{} band loses {:.1} dB. Check polarity; audition left-only mono as a fallback",
                    band, m.loss[i]
                ),
                "pan(-1) |> width(0)",
            );
        }
    }
    if m.ringing > 0.6 && duration > 220. && role != "ui-click" {
        flag(
            "ringing",
            m.ring_at.ms,
            14. * m.ringing,
            format!("Persistent {:.0} Hz partial", m.ring_hz),
            &format!("notch({:.0}Hz, q=6)", m.ring_hz),
        );
    }
    if m.comb_hz > 0. {
        flag(
            "comb-notches",
            m.comb_at.ms,
            10.,
            format!(
                "Repeated {:.0} Hz spacing; reduce existing comb/haas mix or soften the peaks",
                m.comb_hz
            ),
            "eq(high=-2dB, high_freq=4000Hz)",
        );
    }
    if let Some(db) = m.alias_db.filter(|v| *v > -32.) {
        flag(
            "aliasing",
            m.alias_at.ms,
            (2. * (db + 34.)).min(38.),
            format!("{db:.1} dB folded lines; reduce drive or filter before distortion"),
            "lpf(6500Hz)",
        );
    }
    if matches!(role, "kick" | "snare" | "ui-click" | "sfx-impact") && m.envelope[0] < -9. {
        flag(
            "weak-attack",
            0.,
            5.,
            "Body dominates attack".into(),
            "transient(attack=0.5, sustain=-0.1)",
        );
    }
    if qa.notes.iter().any(|s| s.contains("Abrupt ending")) {
        flag(
            "abrupt-tail",
            duration,
            5.,
            "Loud end boundary".into(),
            "fade(in=1ms, out=25ms)",
        );
    }
    Ok(Report {
        technical_ok: qa.verdict == "pass",
        technical: Json::obj([
            ("verdict", Json::str(qa.verdict)),
            ("clipping_samples", Json::num(qa.clipping_samples as f64)),
            ("hf_diff_max", Json::num(qa.hf_diff_max)),
            ("notes", Json::arr(qa.notes.into_iter().map(Json::str))),
        ]),
        psychoacoustic_score: score.clamp(0., 100.),
        role_fit_score: if qa.silent { 0. } else { fit_role(&m, role) },
        role,
        defects,
        metrics: m,
        alias_note,
        reference: None,
        taste: None,
    })
}

pub fn judge_audio(audio: &AudioBuffer, role: &str) -> Result<Report, String> {
    validate(audio)?;
    evaluate(
        audio,
        measure::measure(audio, None),
        role,
        "Unavailable: WAV has no source to re-render".into(),
    )
}

pub fn judge_source(code: &str, opts: &RenderOptions, role: &str) -> Result<Report, String> {
    let audio = dsl::render_source(code, opts)?;
    validate(&audio)?;
    let high = if audio.sample_rate > 96000 || audio.len() > MAX_BUFFER_FRAMES / 2 {
        Err("2x exceeds renderer rate/frame limits".to_string())
    } else {
        let opts2 = RenderOptions {
            sample_rate_override: Some(audio.sample_rate * 2),
            ..opts.clone()
        };
        dsl::render_source(code, &opts2).and_then(|b| {
            validate(&b)?;
            if b.len().abs_diff(audio.len() * 2) > 8 {
                return Err("2x render duration changed".into());
            }
            Ok(b)
        })
    };
    let m = measure::measure(&audio, high.as_ref().ok());
    let note = match high {
        Err(e) => format!("Unavailable: {e}"),
        Ok(_) if m.alias_db.is_none() => "Unavailable: silent source".into(),
        Ok(_) => "2x FIR comparison, folded high-band tonal estimate relative to total power; rate-dependent synthesis may differ".into(),
    };
    evaluate(&audio, m, role, note)
}

#[derive(Default)]
pub struct ReferencePack(Vec<Metrics>);

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    (v[v.len() / 2] + v[(v.len() - 1) / 2]) / 2.
}

impl ReferencePack {
    pub fn add(&mut self, audio: &AudioBuffer) -> Result<(), String> {
        validate(audio)?;
        if audio.peak_linear() < 1e-4 {
            return Err("Silent reference".into());
        }
        self.0.push(measure::measure(audio, None));
        Ok(())
    }

    fn compare(&self, m: &Metrics) -> Result<(f64, Json), String> {
        if self.0.is_empty() {
            return Err("No reference WAVs".into());
        }
        let distance = |get: &dyn Fn(&Metrics) -> f64, tolerance: f64| {
            let center = median(self.0.iter().map(get).collect());
            let mad = median(self.0.iter().map(|r| (get(r) - center).abs()).collect());
            ((get(m) - center) / (1.4826 * mad).max(tolerance)).clamp(-5., 5.)
        };
        let z: Features = std::array::from_fn(|i| distance(&|r| r.features()[i], SCALE[i]));
        let bark = (0..m.bark.len())
            .map(|i| distance(&|r| r.bark[i], 8.).abs())
            .sum::<f64>()
            / m.bark.len() as f64;
        let modulation = (0..3)
            .map(|i| distance(&|r| r.modulation[i], 0.08).abs())
            .sum::<f64>()
            / 3.;
        let mean = z.iter().map(|x| x.abs()).sum::<f64>() / z.len() as f64;
        let mut hints = Vec::new();
        for (i, band, freq) in [
            (2, "mid", 3500),
            (3, "low", 65),
            (4, "mid", 360),
            (6, "high", 6500),
        ] {
            if z[i].abs() > 0.55 {
                hints.push(Json::str(format!(
                    "eq({band}={:.1}dB, {band}_freq={freq}Hz)",
                    (-2. * z[i]).clamp(-6., 6.)
                )));
            }
        }
        if z[9].abs() > 0.6 || z[10].abs() > 0.6 {
            hints.push(Json::str(format!(
                "transient(attack={:.2}, sustain={:.2})",
                -z[9] * 0.12,
                -z[10] * 0.12
            )));
        }
        if z[7] > 0.8 {
            hints.push(Json::str("width(0.65)"));
        }
        Ok((
            100. * (-0.6 * mean - 0.32 * bark - 0.25 * modulation).exp(),
            Json::obj([
                ("count", Json::num(self.0.len() as f64)),
                ("feature_z", named(z)),
                ("bark_distance", Json::num(bark)),
                ("modulation_distance", Json::num(modulation)),
                ("fixes", Json::Array(hints)),
            ]),
        ))
    }
}

/// Shared in-memory contract for Studio and WASM. No filesystem access.
pub fn request(req: &Json) -> Result<Json, String> {
    let profile = req.get("taste").map(Profile::parse).transpose()?;
    if let Some(input) = req.get("features") {
        let (score, drivers) = profile
            .ok_or("Missing taste profile")?
            .predict(preference::parse_features(input)?)?;
        return Ok(Json::obj([
            ("taste_score", Json::num(score)),
            ("taste_drivers", drivers),
        ]));
    }
    let code = match req.get("preset").and_then(Json::as_str) {
        Some(p) => crate::presets::find_preset(p).ok_or("Unknown preset")?.code,
        None => req
            .get("code")
            .and_then(Json::as_str)
            .ok_or("Missing code or preset")?,
    };
    let opts = RenderOptions {
        seed_override: req.get("seed").and_then(Json::as_u64),
        sample_rate_override: req.get("sample_rate").and_then(Json::as_u64).map(|s| s as u32),
        vars: req
            .get("vars")
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_compact_string()),
                )
            })
            .collect(),
    };
    let mut report = judge_source(
        code,
        &opts,
        req.get("role").and_then(Json::as_str).unwrap_or("auto"),
    )?;
    if let Some(profile) = profile {
        report.apply_taste(&profile)?;
    }
    Ok(report.to_json())
}
