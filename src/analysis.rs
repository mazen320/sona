//! Acoustic telemetry and automated QA verdict engine so AI agents can
//! objectively inspect, measure, and iterate on rendered audio without guessing.

use crate::dsp::{
    AudioBuffer, effects::measure_lufs, fft::{Complex, fft_in_place, hann_window}, linear_to_db,
};
use crate::json::Json;

#[derive(Debug, Clone)]
pub struct BandEnergy {
    pub sub_20_60: f64,
    pub bass_60_250: f64,
    pub low_mid_250_500: f64,
    pub mid_500_2k: f64,
    pub high_mid_2k_6k: f64,
    pub air_6k_20k: f64,
}

#[derive(Debug, Clone)]
pub struct AudioEvent {
    pub t_start_ms: f64,
    pub t_end_ms: f64,
    pub kind: String,    // "clip_span" | "click" | "onset"
    pub channel: String, // "L" | "R" | "LR" | "mix"
    pub severity: f64,
    pub detail: String,
}

impl AudioEvent {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("t_start_ms", Json::num(round1(self.t_start_ms))),
            ("t_end_ms", Json::num(round1(self.t_end_ms))),
            ("kind", Json::str(&self.kind)),
            ("channel", Json::str(&self.channel)),
            ("severity", Json::num(round3(self.severity))),
            ("detail", Json::str(&self.detail)),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct CompareCell {
    pub t_start_ms: f64,
    pub t_end_ms: f64,
    pub band_lo_hz: f64,
    pub band_hi_hz: f64,
    pub delta_db: f64,
    pub likely_cause: String,
}

impl CompareCell {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("t_start_ms", Json::num(round1(self.t_start_ms))),
            ("t_end_ms", Json::num(round1(self.t_end_ms))),
            ("band_lo_hz", Json::num(round1(self.band_lo_hz))),
            ("band_hi_hz", Json::num(round1(self.band_hi_hz))),
            ("delta_db", Json::num(round1(self.delta_db))),
            ("likely_cause", Json::str(&self.likely_cause)),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct VerifyCheck {
    pub expr: String,
    pub passed: bool,
    pub measured: String,
    pub threshold: String,
    pub failing_intervals_ms: Vec<[f64; 2]>,
}

impl VerifyCheck {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("expr", Json::str(&self.expr)),
            ("passed", Json::Bool(self.passed)),
            ("measured", Json::str(&self.measured)),
            ("threshold", Json::str(&self.threshold)),
            (
                "failing_intervals_ms",
                Json::arr(self.failing_intervals_ms.iter().map(|&[a, b]| {
                    Json::Array(vec![Json::num(round1(a)), Json::num(round1(b))])
                })),
            ),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub passed: bool,
    pub checks: Vec<VerifyCheck>,
}

impl VerifyReport {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("passed", Json::Bool(self.passed)),
            (
                "checks",
                Json::arr(self.checks.iter().map(VerifyCheck::to_json)),
            ),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct AcousticReport {
    pub duration_sec: f64,
    pub coverage_sec: f64,
    pub window_from_ms: f64,
    pub window_to_ms: f64,
    pub sample_rate: u32,
    pub frames: usize,
    pub peak_dbfs: f64,
    pub true_peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub crest_factor_db: f64,
    pub integrated_lufs: f64,
    pub dc_offset: f64,
    pub clipping_samples: usize,
    pub hf_diff_max: f64,
    pub hf_diff_p99: f64,
    pub silent: bool,
    pub spectral_centroid_hz: f64,
    pub spectral_rolloff_hz: f64,
    pub zero_crossing_rate: f64,
    pub stereo_correlation: f64,
    pub stereo_width: f64,
    pub bands_db: BandEnergy,
    pub onsets_ms: Vec<f64>,
    pub events: Vec<AudioEvent>,
    pub verdict: String, // "pass" | "warn" | "fail"
    pub notes: Vec<String>,
}

impl AcousticReport {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("duration_sec", Json::num(round3(self.duration_sec))),
            ("coverage_sec", Json::num(round3(self.coverage_sec))),
            ("window_from_ms", Json::num(round1(self.window_from_ms))),
            ("window_to_ms", Json::num(round1(self.window_to_ms))),
            ("sample_rate", Json::num(self.sample_rate as f64)),
            ("frames", Json::num(self.frames as f64)),
            ("peak_dbfs", Json::num(round2(self.peak_dbfs))),
            ("true_peak_dbfs", Json::num(round2(self.true_peak_dbfs))),
            ("rms_dbfs", Json::num(round2(self.rms_dbfs))),
            ("crest_factor_db", Json::num(round2(self.crest_factor_db))),
            ("integrated_lufs", Json::num(round2(self.integrated_lufs))),
            ("dc_offset", Json::num(round4(self.dc_offset))),
            ("clipping_samples", Json::num(self.clipping_samples as f64)),
            ("hf_diff_max", Json::num(round4(self.hf_diff_max))),
            ("hf_diff_p99", Json::num(round4(self.hf_diff_p99))),
            ("clipped", Json::Bool(self.clipping_samples > 0)),
            ("silent", Json::Bool(self.silent)),
            (
                "spectral_centroid_hz",
                Json::num(round1(self.spectral_centroid_hz)),
            ),
            (
                "spectral_rolloff_hz",
                Json::num(round1(self.spectral_rolloff_hz)),
            ),
            (
                "zero_crossing_rate",
                Json::num(round4(self.zero_crossing_rate)),
            ),
            (
                "stereo_correlation",
                Json::num(round3(self.stereo_correlation)),
            ),
            ("stereo_width", Json::num(round3(self.stereo_width))),
            (
                "bands_db",
                Json::obj([
                    ("sub_20_60hz", Json::num(round1(self.bands_db.sub_20_60))),
                    ("bass_60_250hz", Json::num(round1(self.bands_db.bass_60_250))),
                    (
                        "low_mid_250_500hz",
                        Json::num(round1(self.bands_db.low_mid_250_500)),
                    ),
                    ("mid_500_2khz", Json::num(round1(self.bands_db.mid_500_2k))),
                    (
                        "high_mid_2k_6khz",
                        Json::num(round1(self.bands_db.high_mid_2k_6k)),
                    ),
                    ("air_6k_20khz", Json::num(round1(self.bands_db.air_6k_20k))),
                ]),
            ),
            (
                "onsets_ms",
                Json::arr(self.onsets_ms.iter().map(|&t| Json::num(round1(t)))),
            ),
            (
                "events",
                Json::arr(self.events.iter().map(AudioEvent::to_json)),
            ),
            ("verdict", Json::str(&self.verdict)),
            (
                "notes",
                Json::arr(self.notes.iter().map(|s| Json::str(s.as_str()))),
            ),
        ])
    }
}

/// Parse time literal into milliseconds (`"250ms"`, `"0.25s"`, or plain number treated as ms).
pub fn parse_time_ms(raw: &str) -> Result<f64, String> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(v) = s.strip_suffix("ms") {
        v.trim()
            .parse::<f64>()
            .map_err(|_| format!("Invalid time '{}'", raw))
    } else if let Some(v) = s.strip_suffix('s') {
        v.trim()
            .parse::<f64>()
            .map(|sec| sec * 1000.0)
            .map_err(|_| format!("Invalid time '{}'", raw))
    } else {
        s.parse::<f64>()
            .map_err(|_| format!("Invalid time '{}': use e.g. 250ms or 0.5s", raw))
    }
}

/// Frame-exact time-range slice preserving absolute `(from_ms, to_ms)` bounds.
pub fn slice_range(
    buf: &AudioBuffer,
    from_ms: Option<f64>,
    to_ms: Option<f64>,
) -> Result<(AudioBuffer, f64, f64), String> {
    let total_ms = buf.duration_sec() * 1000.0;
    let start_ms = from_ms.unwrap_or(0.0).max(0.0);
    let end_ms = to_ms.unwrap_or(total_ms).min(total_ms);
    if !start_ms.is_finite() || !end_ms.is_finite() || end_ms <= start_ms {
        return Err(format!(
            "Invalid time window [{:.1}ms .. {:.1}ms] for {:.1}ms audio",
            start_ms, end_ms, total_ms
        ));
    }
    let sr = buf.sample_rate as f64;
    let s0 = ((start_ms * 0.001 * sr).floor() as usize).min(buf.len());
    let s1 = ((end_ms * 0.001 * sr).ceil() as usize)
        .max(s0 + 1)
        .min(buf.len());
    let actual_from = s0 as f64 / sr * 1000.0;
    let actual_to = s1 as f64 / sr * 1000.0;
    Ok((
        AudioBuffer {
            sample_rate: buf.sample_rate,
            left: buf.left[s0..s1].to_vec(),
            right: buf.right[s0..s1].to_vec(),
        },
        actual_from,
        actual_to,
    ))
}

pub fn analyze(buf: &AudioBuffer) -> AcousticReport {
    analyze_with_offset(buf, 0.0)
}

/// Analyze a frame-exact time range `[from_ms, to_ms]` with absolute timestamps.
pub fn analyze_window(
    buf: &AudioBuffer,
    from_ms: Option<f64>,
    to_ms: Option<f64>,
) -> Result<(AudioBuffer, AcousticReport), String> {
    let (sliced, abs_from, _) = slice_range(buf, from_ms, to_ms)?;
    let report = analyze_with_offset(&sliced, abs_from);
    Ok((sliced, report))
}

fn analyze_with_offset(buf: &AudioBuffer, offset_ms: f64) -> AcousticReport {
    let n = buf.len();
    let sr = buf.sample_rate as f64;
    if n == 0 {
        return AcousticReport {
            duration_sec: 0.0,
            coverage_sec: 0.0,
            window_from_ms: offset_ms,
            window_to_ms: offset_ms,
            sample_rate: buf.sample_rate,
            frames: 0,
            peak_dbfs: -120.0,
            true_peak_dbfs: -120.0,
            rms_dbfs: -120.0,
            crest_factor_db: 0.0,
            integrated_lufs: -120.0,
            dc_offset: 0.0,
            clipping_samples: 0,
            hf_diff_max: 0.0,
            hf_diff_p99: 0.0,
            silent: true,
            spectral_centroid_hz: 0.0,
            spectral_rolloff_hz: 0.0,
            zero_crossing_rate: 0.0,
            stereo_correlation: 1.0,
            stereo_width: 0.0,
            bands_db: BandEnergy {
                sub_20_60: -120.0,
                bass_60_250: -120.0,
                low_mid_250_500: -120.0,
                mid_500_2k: -120.0,
                high_mid_2k_6k: -120.0,
                air_6k_20k: -120.0,
            },
            onsets_ms: Vec::new(),
            events: Vec::new(),
            verdict: "fail".to_string(),
            notes: vec!["Buffer is empty (0 frames)".to_string()],
        };
    }

    let mut peak = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut sum_dc = 0.0f64;
    let mut clipping_samples = 0usize;
    let mut sum_lr = 0.0f64;
    let mut sum_ll = 0.0f64;
    let mut sum_rr = 0.0f64;
    let mut sum_mid_sq = 0.0f64;
    let mut sum_side_sq = 0.0f64;
    let mut zc = 0usize;
    let mut prev_mono = 0.0f64;

    for i in 0..n {
        let l = buf.left[i] as f64;
        let r = buf.right[i] as f64;
        let al = l.abs();
        let ar = r.abs();
        if al > peak {
            peak = al;
        }
        if ar > peak {
            peak = ar;
        }
        if al >= 0.999 || ar >= 0.999 {
            clipping_samples += 1;
        }
        sum_sq += 0.5 * (l * l + r * r);
        sum_dc += 0.5 * (l + r);
        sum_lr += l * r;
        sum_ll += l * l;
        sum_rr += r * r;
        let mid = 0.5 * (l + r);
        let side = 0.5 * (l - r);
        sum_mid_sq += mid * mid;
        sum_side_sq += side * side;
        if i > 0 && ((prev_mono >= 0.0 && mid < 0.0) || (prev_mono < 0.0 && mid >= 0.0)) {
            zc += 1;
        }
        prev_mono = mid;
    }

    let rms = (sum_sq / n as f64).sqrt();
    let peak_dbfs = linear_to_db(peak);
    let true_peak_dbfs = linear_to_db(estimate_true_peak(buf, peak));
    let rms_dbfs = linear_to_db(rms);
    let crest_factor_db = (peak_dbfs - rms_dbfs).max(0.0);
    let dc_offset = sum_dc / n as f64;
    let integrated_lufs = measure_lufs(buf);
    let silent = peak < 1e-4;
    let zero_crossing_rate = zc as f64 / n as f64;

    let corr_denom = (sum_ll * sum_rr).sqrt();
    let stereo_correlation = if corr_denom > 1e-12 {
        (sum_lr / corr_denom).clamp(-1.0, 1.0)
    } else {
        1.0
    };
    let stereo_width = if (sum_mid_sq + sum_side_sq) > 1e-12 {
        (sum_side_sq / (sum_mid_sq + sum_side_sq)).sqrt().clamp(0.0, 1.0)
    } else {
        0.0
    };

    // Average power spectrum via overlapping 2048-pt FFT frames spanning 100% of the buffer
    // (evenly strided for long tracks so late harshness is never missed).
    let mono = buf.mono_mix();
    let fft_size = 2048usize;
    let bins = fft_size / 2 + 1;
    let window = hann_window(fft_size);
    let max_pos = mono.len().saturating_sub(fft_size);
    let hop = if max_pos == 0 {
        1024usize
    } else {
        (max_pos / 255).max(1024usize)
    };
    let mut avg_power = vec![0.0f64; bins];
    let mut frames_counted = 0usize;
    let mut work = vec![Complex::default(); fft_size];

    let mut pos = 0usize;
    loop {
        for i in 0..fft_size {
            let s = mono.get(pos + i).copied().unwrap_or(0.0) as f64;
            work[i] = Complex::new(s * window[i], 0.0);
        }
        fft_in_place(&mut work);
        for b in 0..bins {
            let mag = work[b].mag() / (fft_size as f64 * 0.25);
            avg_power[b] += mag * mag;
        }
        frames_counted += 1;
        if pos + fft_size >= mono.len() || frames_counted >= 256 {
            break;
        }
        pos = (pos + hop).min(max_pos);
    }
    if frames_counted > 0 {
        for p in &mut avg_power {
            *p /= frames_counted as f64;
        }
    }

    let hz_per_bin = sr / fft_size as f64;
    let mut weighted_freq = 0.0f64;
    let mut total_mag = 0.0f64;
    let mut total_power = 0.0f64;
    for (b, &pwr) in avg_power.iter().enumerate().skip(1) {
        let mag = pwr.sqrt();
        weighted_freq += (b as f64 * hz_per_bin) * mag;
        total_mag += mag;
        total_power += pwr;
    }
    let spectral_centroid_hz = if total_mag > 1e-12 {
        weighted_freq / total_mag
    } else {
        0.0
    };

    let mut cum_power = 0.0f64;
    let mut spectral_rolloff_hz = 0.0f64;
    for (b, &pwr) in avg_power.iter().enumerate().skip(1) {
        cum_power += pwr;
        if cum_power >= 0.85 * total_power {
            spectral_rolloff_hz = b as f64 * hz_per_bin;
            break;
        }
    }

    let band_db = |lo: f64, hi: f64| -> f64 {
        let mut p = 0.0;
        let mut cnt = 0usize;
        for (b, &pwr) in avg_power.iter().enumerate().skip(1) {
            let f = b as f64 * hz_per_bin;
            if f >= lo && f < hi {
                p += pwr;
                cnt += 1;
            }
        }
        if cnt == 0 || p <= 1e-12 {
            -120.0
        } else {
            10.0 * (p / cnt as f64).log10()
        }
    };

    let bands_db = BandEnergy {
        sub_20_60: band_db(20.0, 60.0),
        bass_60_250: band_db(60.0, 250.0),
        low_mid_250_500: band_db(250.0, 500.0),
        mid_500_2k: band_db(500.0, 2000.0),
        high_mid_2k_6k: band_db(2000.0, 6000.0),
        air_6k_20k: band_db(6000.0, 20000.0),
    };

    let onsets_ms: Vec<f64> = detect_onsets(&mono, buf.sample_rate)
        .into_iter()
        .map(|t| t + offset_ms)
        .collect();
    let (hf_diff_max, hf_diff_p99, click_events) = detect_hf_diff_and_clicks(buf, offset_ms);
    let clip_events = detect_clip_spans(buf, offset_ms);
    let mut events = Vec::new();
    events.extend(clip_events);
    events.extend(click_events);
    for &t in &onsets_ms {
        events.push(AudioEvent {
            t_start_ms: t,
            t_end_ms: t,
            kind: "onset".to_string(),
            channel: "mix".to_string(),
            severity: 1.0,
            detail: "transient onset".to_string(),
        });
    }
    events.sort_by(|a, b| a.t_start_ms.total_cmp(&b.t_start_ms));

    // Automated QA verdict + actionable agent hints
    let mut notes = Vec::new();
    let mut fail = false;
    let mut warn = false;

    if silent {
        fail = true;
        notes.push("FAIL: Output is silent (peak < -80 dBFS). Check envelope/gain/cutoff.".to_string());
    }
    if clipping_samples > 0 {
        fail = true;
        notes.push(format!(
            "FAIL: {} clipped sample(s) (>= -0.01 dBFS). Add `|> limit(-1dB)` or lower gain.",
            clipping_samples
        ));
    }
    if dc_offset.abs() > 0.02 {
        warn = true;
        notes.push(format!(
            "WARN: Significant DC offset ({:.3}). Add `|> hpf(25Hz)`.",
            dc_offset
        ));
    }
    if !silent && peak_dbfs < -18.0 {
        warn = true;
        notes.push(format!(
            "WARN: Quiet peak ({:.1} dBFS). Consider `|> normalize(-14LUFS) |> limit(-1dB)`.",
            peak_dbfs
        ));
    }
    if stereo_correlation < -0.25 {
        warn = true;
        notes.push(format!(
            "WARN: Phase cancellation risk (stereo correlation {:.2}). Narrow stereo width.",
            stereo_correlation
        ));
    }
    let tail_frames = (buf.sample_rate as usize / 100).max(1).min(n);
    let tail_rms = stereo_rms(buf, n - tail_frames, n);
    let end_rms = stereo_rms(buf, n - (tail_frames / 5).max(1), n);
    let first_peak = buf.left[0].abs().max(buf.right[0].abs()) as f64;
    let seam = (buf.left[0] - buf.left[n - 1])
        .abs()
        .max((buf.right[0] - buf.right[n - 1]).abs()) as f64;
    let loop_boundary = first_peak > 0.5 * tail_rms && seam < 0.15 * tail_rms;
    if tail_rms > 0.075 && tail_rms > 0.35 * rms && end_rms > 0.7 * tail_rms && !loop_boundary {
        warn = true;
        notes.push("WARN: Abrupt ending with a loud final 10 ms. Add a short fade-out.".to_string());
    }
    if notes.is_empty() {
        let tone_desc = if spectral_centroid_hz < 500.0 {
            "warm/sub-heavy"
        } else if spectral_centroid_hz < 2200.0 {
            "balanced"
        } else {
            "bright/crisp"
        };
        notes.push(format!(
            "PASS: Clean render — {} timbre (centroid {:.0} Hz), {:.1} LUFS, {:.1} dBFS peak, 0 clipping.",
            tone_desc, spectral_centroid_hz, integrated_lufs, peak_dbfs
        ));
    }

    let verdict = if fail {
        "fail"
    } else if warn {
        "warn"
    } else {
        "pass"
    }
    .to_string();

    AcousticReport {
        duration_sec: buf.duration_sec(),
        coverage_sec: buf.duration_sec(),
        window_from_ms: offset_ms,
        window_to_ms: offset_ms + buf.duration_sec() * 1000.0,
        sample_rate: buf.sample_rate,
        frames: n,
        peak_dbfs,
        true_peak_dbfs,
        rms_dbfs,
        crest_factor_db,
        integrated_lufs,
        dc_offset,
        clipping_samples,
        hf_diff_max,
        hf_diff_p99,
        silent,
        spectral_centroid_hz,
        spectral_rolloff_hz,
        zero_crossing_rate,
        stereo_correlation,
        stereo_width,
        bands_db,
        onsets_ms,
        events,
        verdict,
        notes,
    }
}

/// Detect per-channel clipping spans (>= 0.999) merged within 2 ms.
fn detect_clip_spans(buf: &AudioBuffer, offset_ms: f64) -> Vec<AudioEvent> {
    let sr = buf.sample_rate as f64;
    let merge_gap = ((sr * 0.002) as usize).max(1);
    let mut out = Vec::new();
    for (ch_name, ch) in [("L", &buf.left), ("R", &buf.right)] {
        let mut span_start: Option<usize> = None;
        let mut span_last = 0usize;
        let mut span_peak = 0.0f64;
        for (i, &s) in ch.iter().enumerate() {
            let a = (s as f64).abs();
            if a >= 0.999 {
                if span_start.is_none() {
                    span_start = Some(i);
                    span_peak = a;
                } else if i > span_last + merge_gap {
                    let s0 = span_start.unwrap();
                    out.push(AudioEvent {
                        t_start_ms: offset_ms + s0 as f64 / sr * 1000.0,
                        t_end_ms: offset_ms + span_last as f64 / sr * 1000.0,
                        kind: "clip_span".to_string(),
                        channel: ch_name.to_string(),
                        severity: linear_to_db(span_peak),
                        detail: format!("{} clipped ({} samples)", ch_name, span_last - s0 + 1),
                    });
                    span_start = Some(i);
                    span_peak = a;
                } else {
                    span_peak = span_peak.max(a);
                }
                span_last = i;
            }
        }
        if let Some(s0) = span_start {
            out.push(AudioEvent {
                t_start_ms: offset_ms + s0 as f64 / sr * 1000.0,
                t_end_ms: offset_ms + span_last as f64 / sr * 1000.0,
                kind: "clip_span".to_string(),
                channel: ch_name.to_string(),
                severity: linear_to_db(span_peak),
                detail: format!("{} clipped ({} samples)", ch_name, span_last - s0 + 1),
            });
        }
    }
    out.truncate(32);
    out
}

/// Compute high-frequency discontinuity metric (`hf_diff`: 2nd-difference magnitude)
/// and isolate sharp sample-level click/static discontinuities (>6x local floor).
fn detect_hf_diff_and_clicks(buf: &AudioBuffer, offset_ms: f64) -> (f64, f64, Vec<AudioEvent>) {
    let n = buf.len();
    if n < 3 {
        return (0.0, 0.0, Vec::new());
    }
    let sr = buf.sample_rate as f64;
    let mut max_d2 = 0.0f64;
    let mut diffs = Vec::with_capacity(n.saturating_sub(2));
    for i in 1..n - 1 {
        let dl = (buf.left[i + 1] as f64 - 2.0 * buf.left[i] as f64 + buf.left[i - 1] as f64).abs() * 0.25;
        let dr = (buf.right[i + 1] as f64 - 2.0 * buf.right[i] as f64 + buf.right[i - 1] as f64).abs() * 0.25;
        let d = dl.max(dr);
        if d > max_d2 {
            max_d2 = d;
        }
        diffs.push(d);
    }

    // 99th percentile on strided sample (<= 8192 points for speed)
    let stride = (diffs.len() / 8192).max(1);
    let mut sample: Vec<f64> = diffs.iter().step_by(stride).copied().collect();
    sample.sort_by(|a, b| a.total_cmp(b));
    let p99_idx = ((sample.len() as f64 * 0.99) as usize).min(sample.len().saturating_sub(1));
    let hf_diff_p99 = sample.get(p99_idx).copied().unwrap_or(0.0);

    // Click detection: sharp discontinuity (>0.18) standing out >5x above surrounding 4ms rms floor.
    let mut clicks = Vec::new();
    let debounce = ((sr * 0.008) as usize).max(16);
    let ctx_win = ((sr * 0.002) as usize).max(8);
    let mut last_click: Option<usize> = None;
    for (idx, &d) in diffs.iter().enumerate() {
        if d < 0.18 {
            continue;
        }
        if last_click.map(|p| idx < p + debounce).unwrap_or(false) {
            continue;
        }
        let lo = idx.saturating_sub(ctx_win);
        let hi = (idx + ctx_win).min(diffs.len());
        let mut sum = 0.0;
        let mut cnt = 0usize;
        for (k, &v) in diffs[lo..hi].iter().enumerate() {
            let abs_k = lo + k;
            if abs_k.abs_diff(idx) > 2 {
                sum += v;
                cnt += 1;
            }
        }
        let local_mean = if cnt > 0 { sum / cnt as f64 } else { 0.0 };
        if d > (local_mean * 5.0).max(0.18) {
            let sample_idx = idx + 1;
            let t_ms = offset_ms + sample_idx as f64 / sr * 1000.0;
            clicks.push(AudioEvent {
                t_start_ms: t_ms,
                t_end_ms: t_ms,
                kind: "click".to_string(),
                channel: "LR".to_string(),
                severity: d,
                detail: format!("HF click/discontinuity (hf_diff={:.3})", d),
            });
            last_click = Some(idx);
            if clicks.len() >= 24 {
                break;
            }
        }
    }
    (max_d2, hf_diff_p99, clicks)
}

fn stereo_rms(buf: &AudioBuffer, start: usize, end: usize) -> f64 {
    let power: f64 = buf.left[start..end]
        .iter()
        .zip(&buf.right[start..end])
        .map(|(&l, &r)| (l as f64).powi(2) + (r as f64).powi(2))
        .sum();
    (power / (2 * (end - start)) as f64).sqrt()
}

/// Estimate 4x true peak with three fractional phases of a windowed-sinc FIR.
fn estimate_true_peak(buf: &AudioBuffer, sample_peak: f64) -> f64 {
    const TAPS: usize = 12;
    let phases: [[f64; TAPS]; 3] = std::array::from_fn(|phase| {
        let mut taps = std::array::from_fn(|tap| {
            let x = tap as f64 - 5.0 - (phase + 1) as f64 * 0.25;
            let angle = std::f64::consts::PI * x;
            angle.sin() / angle * (0.5 + 0.5 * (angle / 6.0).cos())
        });
        let sum: f64 = taps.iter().sum();
        taps.iter_mut().for_each(|tap| *tap /= sum);
        taps
    });

    let mut peak = sample_peak;
    let mut samples = [[0.0; TAPS]; 2];
    for (dest, channel) in samples.iter_mut().zip([&buf.left, &buf.right]) {
        for (slot, &sample) in dest[6..].iter_mut().zip(channel) {
            *slot = sample as f64;
        }
    }
    for i in 0..buf.len() {
        let next = i + 6;
        samples[0].rotate_left(1);
        samples[1].rotate_left(1);
        samples[0][TAPS - 1] = buf.left.get(next).copied().unwrap_or(0.0) as f64;
        samples[1][TAPS - 1] = buf.right.get(next).copied().unwrap_or(0.0) as f64;
        for taps in &phases {
            for channel in &samples {
                let interpolated: f64 = channel.iter().zip(taps).map(|(s, c)| s * c).sum();
                peak = peak.max(interpolated.abs());
            }
        }
    }
    peak
}

/// Simple energy-flux transient onset detector (returns up to 32 onset times in ms).
fn detect_onsets(mono: &[f32], sample_rate: u32) -> Vec<f64> {
    let win = ((sample_rate as f64 * 0.010) as usize).max(32); // 10ms energy frames
    if mono.len() < win * 2 {
        return Vec::new();
    }
    let mut energies = Vec::with_capacity(mono.len() / win);
    for chunk in mono.chunks(win) {
        let e: f64 = chunk.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / chunk.len() as f64;
        energies.push(e.sqrt());
    }
    let max_e = energies.iter().copied().fold(0.0f64, f64::max);
    if max_e < 1e-4 {
        return Vec::new();
    }
    let thresh = max_e * 0.14;
    let min_gap_frames = 5usize; // 50ms debounce
    let mut onsets = Vec::new();
    let mut last_idx: Option<usize> = None;

    for i in 0..energies.len() {
        let prev = if i == 0 { 0.0 } else { energies[i - 1] };
        let flux = energies[i] - prev;
        if flux > thresh {
            if last_idx.map(|l| i >= l + min_gap_frames).unwrap_or(true) {
                onsets.push(i as f64 * (win as f64 / sample_rate as f64) * 1000.0);
                last_idx = Some(i);
                if onsets.len() >= 32 {
                    break;
                }
            }
        }
    }
    onsets
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

#[derive(Debug, Clone)]
pub struct CompareReport {
    pub overall_match_pct: f64,
    pub perceptual_match_pct: f64,
    pub spectral_similarity_pct: f64,
    pub envelope_similarity_pct: f64,
    pub lag_ms: f64,
    pub delta_lufs: f64,
    pub delta_peak_dbfs: f64,
    pub delta_centroid_hz: f64,
    pub delta_duration_sec: f64,
    pub delta_stereo_width: f64,
    pub worst_cells: Vec<CompareCell>,
    pub reference: AcousticReport,
    pub candidate: AcousticReport,
    pub hints: Vec<String>,
}

impl CompareReport {
    pub fn to_json(&self) -> Json {
        Json::obj([
            (
                "overall_match_pct",
                Json::num(round1(self.overall_match_pct)),
            ),
            (
                "perceptual_match_pct",
                Json::num(round1(self.perceptual_match_pct)),
            ),
            (
                "spectral_similarity_pct",
                Json::num(round1(self.spectral_similarity_pct)),
            ),
            (
                "envelope_similarity_pct",
                Json::num(round1(self.envelope_similarity_pct)),
            ),
            ("lag_ms", Json::num(round1(self.lag_ms))),
            ("delta_lufs", Json::num(round2(self.delta_lufs))),
            ("delta_peak_dbfs", Json::num(round2(self.delta_peak_dbfs))),
            ("delta_centroid_hz", Json::num(round1(self.delta_centroid_hz))),
            (
                "delta_duration_sec",
                Json::num(round3(self.delta_duration_sec)),
            ),
            (
                "delta_stereo_width",
                Json::num(round3(self.delta_stereo_width)),
            ),
            (
                "worst_cells",
                Json::arr(self.worst_cells.iter().map(CompareCell::to_json)),
            ),
            (
                "hints",
                Json::arr(self.hints.iter().map(|h| Json::str(h.as_str()))),
            ),
            ("reference", self.reference.to_json()),
            ("candidate", self.candidate.to_json()),
        ])
    }
}

/// Measure average Wiener spectral flatness (0.0 = pure harmonic/tonal, 1.0 = broadband white noise).
pub fn spectral_flatness(buf: &AudioBuffer) -> f64 {
    if buf.is_empty() {
        return 0.0;
    }
    let mono = buf.mono_mix();
    let fft_size = 1024usize;
    let bins = fft_size / 2 + 1;
    let window = hann_window(fft_size);
    let mut work = vec![Complex::default(); fft_size];
    let slices = 8usize;
    let mut sum_flat = 0.0f64;
    let mut counted = 0usize;

    for s in 0..slices {
        let start = if mono.len() > fft_size {
            s * (mono.len() - fft_size) / slices.max(1)
        } else {
            0
        };
        let mut energy = 0.0;
        for i in 0..fft_size {
            let v = mono.get(start + i).copied().unwrap_or(0.0) as f64;
            energy += v * v;
            work[i] = Complex::new(v * window[i], 0.0);
        }
        if energy < 1e-7 {
            continue;
        }
        fft_in_place(&mut work);
        let mut log_sum = 0.0;
        let mut arith_sum = 0.0;
        let active_bins = bins.saturating_sub(2).max(1);
        for b in 2..bins {
            let p = (work[b].re * work[b].re + work[b].im * work[b].im).max(1e-18);
            log_sum += p.ln();
            arith_sum += p;
        }
        let geom = (log_sum / active_bins as f64).exp();
        let arith = arith_sum / active_bins as f64;
        if arith > 1e-18 {
            sum_flat += (geom / arith).clamp(0.0, 1.0);
            counted += 1;
        }
    }
    if counted == 0 {
        0.0
    } else {
        (sum_flat / counted as f64).clamp(0.0, 1.0)
    }
}

const TIME_SLICES: usize = 32;
const FREQUENCY_BANDS: usize = 40;

/// Measure aligned time-frequency power on a shared frequency axis, including
/// separate energy totals for 3–6, 6–10, and 10–16 kHz.
fn spectral_fingerprint(buf: &AudioBuffer) -> ([f64; TIME_SLICES * FREQUENCY_BANDS], [f64; 3]) {
    let mut grid = [0.0; TIME_SLICES * FREQUENCY_BANDS];
    let mut highs = [0.0; 3];
    let mut total_power = 0.0;
    if buf.is_empty() {
        return (grid, highs);
    }
    let fft_size = (buf.sample_rate as usize / 24).clamp(256, 8192).next_power_of_two();
    let window = hann_window(fft_size);
    let mut work = vec![Complex::default(); fft_size];
    let hz_per_bin = buf.sample_rate as f64 / fft_size as f64;
    let log_span = (24_000.0_f64 / 20.0).ln();
    let bands: Vec<_> = (1..=fft_size / 2)
        .map(|bin| {
            let hz = bin as f64 * hz_per_bin;
            let band = (((hz / 20.0).ln() / log_span * FREQUENCY_BANDS as f64) as usize)
                .min(FREQUENCY_BANDS - 1);
            (bin, hz, band)
        })
        .take_while(|&(_, hz, _)| hz <= 24_000.0)
        .collect();

    for (slice, row) in grid.chunks_exact_mut(FREQUENCY_BANDS).enumerate() {
        for window_index in 0..2 {
            let fraction = (slice * 4 + window_index * 2 + 1) as f64 / (4 * TIME_SLICES) as f64;
            let center = (fraction * buf.len() as f64) as usize;
            for (i, (slot, &weight)) in work.iter_mut().zip(&window).enumerate() {
                *slot = match (center + i).checked_sub(fft_size / 2) {
                    Some(idx) if idx < buf.len() => Complex::new(
                        buf.left[idx] as f64 * weight,
                        buf.right[idx] as f64 * weight,
                    ),
                    _ => Complex::default(),
                };
            }
            fft_in_place(&mut work);
            for &(bin, hz, band) in &bands {
                // Packing L/R into the real/imaginary inputs preserves their
                // combined power in the sum of the mirrored bins.
                let a = work[bin];
                let b = work[fft_size - bin];
                let power = a.re * a.re + a.im * a.im + b.re * b.re + b.im * b.im;
                row[band] += power;
                total_power += power;
                match hz {
                    3_000.0..6_000.0 => highs[0] += power,
                    6_000.0..10_000.0 => highs[1] += power,
                    10_000.0..16_000.0 => highs[2] += power,
                    _ => {}
                }
            }
        }
        row.iter_mut().for_each(|power| *power = power.powf(0.3));
    }
    if total_power > 0.0 {
        highs.iter_mut().for_each(|value| *value /= total_power);
    }
    (grid, highs)
}

fn envelope_fingerprint(buf: &AudioBuffer) -> [f64; 128] {
    std::array::from_fn(|slice| {
        let n = buf.len();
        let start = slice * n / 128;
        let end = ((slice + 1) * n / 128).max(start + 1).min(n);
        if start < end { stereo_rms(buf, start, end) } else { 0.0 }
    })
}

fn onset_similarity(reference: &[f64], candidate: &[f64]) -> f64 {
    let count = reference.len() + candidate.len();
    if count == 0 {
        return 1.0;
    }
    // Match distinct events in order, giving partial credit for small offsets.
    let (mut r, mut c, mut agreement) = (0, 0, 0.0);
    while r < reference.len() && c < candidate.len() {
        let offset = candidate[c] - reference[r];
        if offset.abs() < 45.0 {
            agreement += 1.0 - offset.abs() / 45.0;
            r += 1;
            c += 1;
        } else if offset < 0.0 {
            c += 1;
        } else {
            r += 1;
        }
    }
    2.0 * agreement / count as f64
}

fn cosine_sim(a: &[f64], b: &[f64]) -> f64 {
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 1e-18 || nb <= 1e-18 {
        0.0
    } else {
        (dot / (na.sqrt() * nb.sqrt())).clamp(0.0, 1.0)
    }
}

/// Compare a candidate audio buffer against a reference buffer (2D STFT + envelope + tonality similarity).
pub fn compare(reference: &AudioBuffer, candidate: &AudioBuffer) -> CompareReport {
    compare_with_offset(reference, candidate, 0.0)
}

/// Compare two audio buffers over a shared absolute time range `[from_ms, to_ms]`.
pub fn compare_window(
    reference: &AudioBuffer,
    candidate: &AudioBuffer,
    from_ms: Option<f64>,
    to_ms: Option<f64>,
) -> Result<(AudioBuffer, AudioBuffer, CompareReport), String> {
    let (ref_slice, abs_from, _) = slice_range(reference, from_ms, to_ms)?;
    let (cand_slice, _, _) = slice_range(candidate, from_ms, to_ms)?;
    let rep = compare_with_offset(&ref_slice, &cand_slice, abs_from);
    Ok((ref_slice, cand_slice, rep))
}

fn compare_with_offset(
    reference: &AudioBuffer,
    candidate: &AudioBuffer,
    offset_ms: f64,
) -> CompareReport {
    let ref_rep = analyze_with_offset(reference, offset_ms);
    let cand_rep = analyze_with_offset(candidate, offset_ms);

    let (ref_grid, ref_highs) = spectral_fingerprint(reference);
    let (cand_grid, cand_highs) = spectral_fingerprint(candidate);
    let tf_sim = cosine_sim(&ref_grid, &cand_grid).powf(1.12);
    let hf_gap = ref_highs
        .iter()
        .zip(cand_highs)
        .map(|(&r, c)| {
            // Ignore near-inaudible residuals while measuring rolloff in each band.
            ((r + 0.001) / (c + 0.001)).log10().abs()
        })
        .sum::<f64>();
    let hf_similarity = (-0.25 * hf_gap).exp();

    let tonality_gap = (spectral_flatness(reference) - spectral_flatness(candidate)).abs();
    let tonality_penalty = ((tonality_gap - 0.15).max(0.0) * 0.85).min(0.45);
    let spec_sim = (tf_sim * hf_similarity - tonality_penalty).max(0.0) * 100.0;
    let shape = cosine_sim(&envelope_fingerprint(reference), &envelope_fingerprint(candidate));
    let attacks = onset_similarity(&ref_rep.onsets_ms, &cand_rep.onsets_ms);
    let env_sim = shape * (0.72 + 0.28 * attacks) * 100.0;

    let delta_lufs = cand_rep.integrated_lufs - ref_rep.integrated_lufs;
    let delta_peak = cand_rep.peak_dbfs - ref_rep.peak_dbfs;
    let delta_centroid = cand_rep.spectral_centroid_hz - ref_rep.spectral_centroid_hz;
    let delta_dur = cand_rep.duration_sec - ref_rep.duration_sec;
    let delta_width = cand_rep.stereo_width - ref_rep.stereo_width;

    let duration_ratio = ref_rep.duration_sec.min(cand_rep.duration_sec)
        / ref_rep.duration_sec.max(cand_rep.duration_sec).max(f64::MIN_POSITIVE);
    let loudness_similarity = (-delta_lufs.abs() / 24.0).exp();
    let width_similarity = (-delta_width.abs()).exp();
    let overall = (0.74 * spec_sim + 0.26 * env_sim)
        * duration_ratio.sqrt()
        * loudness_similarity.powf(0.35)
        * width_similarity.powf(0.35);

    let mut hints = Vec::new();
    if delta_centroid > 350.0 {
        hints.push(format!(
            "Candidate is brighter than reference (+{:.0} Hz centroid): lower `lpf()` cutoff or reduce high harmonics.",
            delta_centroid
        ));
    } else if delta_centroid < -350.0 {
        hints.push(format!(
            "Candidate is darker than reference ({:.0} Hz centroid): raise `lpf()` cutoff, brighten timbre, or add `drive()`.",
            delta_centroid
        ));
    }
    if delta_lufs.abs() > 2.5 && ref_rep.integrated_lufs > -90.0 && cand_rep.integrated_lufs > -90.0 {
        hints.push(format!(
            "Loudness delta is {:+.1} LUFS: target `|> normalize({:.1}LUFS)` to match reference.",
            delta_lufs, ref_rep.integrated_lufs
        ));
    }
    if delta_dur.abs() > 0.15 {
        hints.push(format!(
            "Duration differs by {:+.2}s (ref {:.2}s vs candidate {:.2}s): adjust `duration` directive.",
            delta_dur, ref_rep.duration_sec, cand_rep.duration_sec
        ));
    }
    if hf_similarity < 0.8 {
        hints.push("High-frequency energy differs across the 3–16 kHz bands.".to_string());
    }
    if env_sim < 75.0 {
        hints.push(format!(
            "Temporal envelope differs ({:.1}% match): tune `env(a, d, s, r)` attack/decay shape or onset rhythm.",
            env_sim
        ));
    }
    if delta_width.abs() > 0.2 {
        hints.push(format!(
            "Stereo width differs by {:+.2}: adjust `width()` or `chorus()`/`reverb()` mix.",
            delta_width
        ));
    }
    if hints.is_empty() {
        hints.push(format!(
            "Match summary ({:.1}% overall): spectral timbre {:.1}%, envelope {:.1}%.",
            overall, spec_sim, env_sim
        ));
    }

    let (perceptual_match_pct, _) = crate::decompile::perceptual_similarity(reference, candidate);
    let lag_ms = estimate_lag_ms(reference, candidate);
    let worst_cells = compute_worst_cells(reference, candidate, offset_ms, 8);
    if lag_ms.abs() >= 6.0 {
        hints.push(format!(
            "Timing offset detected: candidate is {:+.1} ms {} reference.",
            lag_ms,
            if lag_ms > 0.0 { "behind" } else { "ahead of" }
        ));
    }

    CompareReport {
        overall_match_pct: overall,
        perceptual_match_pct,
        spectral_similarity_pct: spec_sim,
        envelope_similarity_pct: env_sim,
        lag_ms,
        delta_lufs,
        delta_peak_dbfs: delta_peak,
        delta_centroid_hz: delta_centroid,
        delta_duration_sec: delta_dur,
        delta_stereo_width: delta_width,
        worst_cells,
        reference: ref_rep,
        candidate: cand_rep,
        hints,
    }
}

/// Estimate timing lag in ms via 1ms stereo-RMS envelope cross-correlation (-120ms..+120ms).
/// Positive lag means candidate occurs AFTER reference.
fn estimate_lag_ms(reference: &AudioBuffer, candidate: &AudioBuffer) -> f64 {
    let env_1ms = |buf: &AudioBuffer| -> Vec<f64> {
        let step = ((buf.sample_rate as f64 * 0.001).round() as usize).max(1);
        let frames = buf.len() / step;
        (0..frames.min(4000))
            .map(|k| stereo_rms(buf, k * step, ((k + 1) * step).min(buf.len())))
            .collect()
    };
    let a = env_1ms(reference);
    let b = env_1ms(candidate);
    if a.len() < 8 || b.len() < 8 {
        return 0.0;
    }
    let max_lag = 120isize.min((a.len().min(b.len()) / 2) as isize);
    let mut best_lag = 0isize;
    let mut best_corr = -1.0f64;
    for lag in -max_lag..=max_lag {
        let mut dot = 0.0;
        let mut na = 0.0;
        let mut nb = 0.0;
        for i in 0..a.len() {
            let j = i as isize + lag;
            if j >= 0 && (j as usize) < b.len() {
                let va = a[i];
                let vb = b[j as usize];
                dot += va * vb;
                na += va * va;
                nb += vb * vb;
            }
        }
        let denom = (na * nb).sqrt();
        if denom > 1e-12 {
            let c = dot / denom;
            if c > best_corr + 1e-6 || ((c - best_corr).abs() <= 1e-6 && lag.abs() < best_lag.abs()) {
                best_corr = c;
                best_lag = lag;
            }
        }
    }
    best_lag as f64
}

/// Calibrated stereo time-frequency comparison on a shared absolute timeline.
/// Returns up to `max_cells` largest signed dB deltas (`candidate - reference`).
fn compute_worst_cells(
    reference: &AudioBuffer,
    candidate: &AudioBuffer,
    offset_ms: f64,
    max_cells: usize,
) -> Vec<CompareCell> {
    let shared_dur = reference.duration_sec().max(candidate.duration_sec());
    if shared_dur <= 1e-4 {
        return Vec::new();
    }
    const BANDS: [(f64, f64); 6] = [
        (20.0, 80.0),
        (80.0, 250.0),
        (250.0, 750.0),
        (750.0, 2000.0),
        (2000.0, 6000.0),
        (6000.0, 16000.0),
    ];
    let n_slices = ((shared_dur / 0.04).ceil() as usize).clamp(4, 16);
    let slice_sec = shared_dur / n_slices as f64;

    let slice_band_db = |buf: &AudioBuffer, t0: f64, t1: f64| -> [f64; 6] {
        if buf.is_empty() {
            return [-90.0; 6];
        }
        let sr = buf.sample_rate as f64;
        let center = ((0.5 * (t0 + t1) * sr) as usize).min(buf.len().saturating_sub(1));
        let fft_size = ((t1 - t0) * sr).clamp(256.0, 2048.0).ceil() as usize;
        let fft_size = fft_size.next_power_of_two().clamp(256, 2048);
        let window = hann_window(fft_size);
        let mut work = vec![Complex::default(); fft_size];
        let half = fft_size / 2;
        for (i, (slot, &w)) in work.iter_mut().zip(&window).enumerate() {
            let idx = (center + i).checked_sub(half);
            *slot = match idx {
                Some(k) if k < buf.len() => {
                    Complex::new(buf.left[k] as f64 * w, buf.right[k] as f64 * w)
                }
                _ => Complex::default(),
            };
        }
        fft_in_place(&mut work);
        let hz_per_bin = sr / fft_size as f64;
        let norm = (fft_size as f64 * 0.25).powi(2);
        let mut band_pwr = [0.0f64; 6];
        let mut band_cnt = [0usize; 6];
        for bin in 1..=half {
            let hz = bin as f64 * hz_per_bin;
            let a = work[bin];
            let b = work[fft_size - bin];
            // Combined stereo power (L^2 + R^2) / 2
            let pwr = 0.5 * (a.re * a.re + a.im * a.im + b.re * b.re + b.im * b.im) / norm;
            for (bi, &(lo, hi)) in BANDS.iter().enumerate() {
                if hz >= lo && hz < hi {
                    band_pwr[bi] += pwr;
                    band_cnt[bi] += 1;
                    break;
                }
            }
        }
        let mut out = [-90.0; 6];
        for bi in 0..6 {
            if band_cnt[bi] > 0 {
                let mean_p = band_pwr[bi] / band_cnt[bi] as f64;
                out[bi] = if mean_p > 1e-9 {
                    (10.0 * mean_p.log10()).clamp(-90.0, 6.0)
                } else {
                    -90.0
                };
            }
        }
        out
    };

    let mut cells = Vec::new();
    for s in 0..n_slices {
        let t0 = s as f64 * slice_sec;
        let t1 = (s + 1) as f64 * slice_sec;
        let r_db = slice_band_db(reference, t0, t1);
        let c_db = slice_band_db(candidate, t0, t1);
        for (bi, &(lo, hi)) in BANDS.iter().enumerate() {
            // Skip cells that are near-silent in both clips
            if r_db[bi] < -72.0 && c_db[bi] < -72.0 {
                continue;
            }
            let delta = c_db[bi] - r_db[bi];
            if delta.abs() < 3.0 {
                continue;
            }
            let likely_cause = if s == 0 && t1 <= 0.08 {
                if delta > 0.0 {
                    "early transient too hot -> soften env(attack) or lower transient()".to_string()
                } else {
                    "missing early transient -> tighten env(attack) or add click/transient()".to_string()
                }
            } else if hi <= 250.0 {
                if delta > 0.0 {
                    "excess low/sub energy -> raise hpf() or cut eq(low)".to_string()
                } else {
                    "weak low/sub energy -> boost eq(low) or add sub/kick layer".to_string()
                }
            } else if lo >= 2000.0 {
                if delta > 0.0 {
                    "excess high/air brightness -> lower lpf() cutoff or cut eq(high)".to_string()
                } else {
                    "dull high-end -> raise lpf() cutoff, boost eq(high), or add drive()".to_string()
                }
            } else if s >= (n_slices * 2) / 3 {
                if delta > 0.0 {
                    "tail too loud/long -> shorten env(decay) or lower reverb() mix".to_string()
                } else {
                    "tail dies too early -> lengthen env(decay) or add reverb()".to_string()
                }
            } else if delta > 0.0 {
                "mid-band resonance too strong -> cut eq(mid) or narrow bpf()/q".to_string()
            } else {
                "missing mid-band body -> boost eq(mid) or add oscillator/modes() harmonic".to_string()
            };
            cells.push(CompareCell {
                t_start_ms: offset_ms + t0 * 1000.0,
                t_end_ms: offset_ms + t1 * 1000.0,
                band_lo_hz: lo,
                band_hi_hz: hi,
                delta_db: delta,
                likely_cause,
            });
        }
    }
    cells.sort_by(|a, b| b.delta_db.abs().total_cmp(&a.delta_db.abs()));
    cells.truncate(max_cells);
    cells
}

/// Evaluate comma-separated deterministic audio assertions against an `AcousticReport`.
/// Examples: `"clip=0,no_clicks,lufs=-16..-12,peak<-1.0,hf_diff<0.35,not_silent,pass"`.
pub fn verify_report(report: &AcousticReport, rules: &str) -> Result<VerifyReport, String> {
    let mut checks = Vec::new();
    for raw in rules.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        let low = raw.to_ascii_lowercase();
        let check = match low.as_str() {
            "pass" | "qa_pass" => VerifyCheck {
                expr: raw.to_string(),
                passed: report.verdict == "pass",
                measured: report.verdict.clone(),
                threshold: "pass".to_string(),
                failing_intervals_ms: Vec::new(),
            },
            "not_silent" | "audible" => VerifyCheck {
                expr: raw.to_string(),
                passed: !report.silent,
                measured: format!("{:.1} dBFS", report.peak_dbfs),
                threshold: "peak >= -80 dBFS".to_string(),
                failing_intervals_ms: if report.silent {
                    vec![[report.window_from_ms, report.window_to_ms]]
                } else {
                    Vec::new()
                },
            },
            "no_clip" | "no_clips" | "clip=0" | "clips=0" => {
                let intervals: Vec<[f64; 2]> = report
                    .events
                    .iter()
                    .filter(|e| e.kind == "clip_span")
                    .map(|e| [e.t_start_ms, e.t_end_ms])
                    .collect();
                VerifyCheck {
                    expr: raw.to_string(),
                    passed: report.clipping_samples == 0,
                    measured: format!("{} samples", report.clipping_samples),
                    threshold: "0 samples".to_string(),
                    failing_intervals_ms: intervals,
                }
            }
            "no_clicks" | "clicks=0" | "click=0" => {
                let intervals: Vec<[f64; 2]> = report
                    .events
                    .iter()
                    .filter(|e| e.kind == "click")
                    .map(|e| [e.t_start_ms, e.t_end_ms])
                    .collect();
                VerifyCheck {
                    expr: raw.to_string(),
                    passed: intervals.is_empty(),
                    measured: format!("{} clicks (hf_diff_max={:.3})", intervals.len(), report.hf_diff_max),
                    threshold: "0 clicks".to_string(),
                    failing_intervals_ms: intervals,
                }
            }
            _ => eval_metric_assertion(raw, &low, report)?,
        };
        checks.push(check);
    }
    if checks.is_empty() {
        return Err("Empty --verify expression".to_string());
    }
    let passed = checks.iter().all(|c| c.passed);
    Ok(VerifyReport { passed, checks })
}

fn eval_metric_assertion(raw: &str, low: &str, report: &AcousticReport) -> Result<VerifyCheck, String> {
    let (metric, op, rhs) = if let Some(idx) = low.find("<=") {
        (&low[..idx], "<=", &low[idx + 2..])
    } else if let Some(idx) = low.find(">=") {
        (&low[..idx], ">=", &low[idx + 2..])
    } else if let Some(idx) = low.find('<') {
        (&low[..idx], "<", &low[idx + 1..])
    } else if let Some(idx) = low.find('>') {
        (&low[..idx], ">", &low[idx + 1..])
    } else if let Some(idx) = low.find('=') {
        (&low[..idx], "=", &low[idx + 1..])
    } else {
        return Err(format!(
            "Unknown verify assertion '{}': expected e.g. clip=0, no_clicks, lufs=-16..-12, peak<-1.0, hf_diff<0.35",
            raw
        ));
    };
    let metric = metric.trim();
    let rhs = rhs.trim();
    let click_count = report.events.iter().filter(|e| e.kind == "click").count() as f64;
    let (val, unit, intervals): (f64, &str, Vec<[f64; 2]>) = match metric {
        "lufs" | "integrated_lufs" => (report.integrated_lufs, "LUFS", Vec::new()),
        "peak" | "peak_dbfs" => (report.peak_dbfs, "dBFS", Vec::new()),
        "true_peak" | "true_peak_dbfs" => (report.true_peak_dbfs, "dBTP", Vec::new()),
        "rms" | "rms_dbfs" => (report.rms_dbfs, "dBFS", Vec::new()),
        "clip" | "clips" | "clipping_samples" => (
            report.clipping_samples as f64,
            "samples",
            report
                .events
                .iter()
                .filter(|e| e.kind == "clip_span")
                .map(|e| [e.t_start_ms, e.t_end_ms])
                .collect(),
        ),
        "click" | "clicks" => (
            click_count,
            "clicks",
            report
                .events
                .iter()
                .filter(|e| e.kind == "click")
                .map(|e| [e.t_start_ms, e.t_end_ms])
                .collect(),
        ),
        "hf_diff" | "hf_diff_max" => (report.hf_diff_max, "", Vec::new()),
        "hf_diff_p99" => (report.hf_diff_p99, "", Vec::new()),
        "duration" | "dur" => (report.duration_sec, "s", Vec::new()),
        "centroid" | "spectral_centroid_hz" => (report.spectral_centroid_hz, "Hz", Vec::new()),
        "corr" | "stereo_correlation" => (report.stereo_correlation, "", Vec::new()),
        other => return Err(format!("Unknown verify metric '{}'", other)),
    };

    let parse_f = |s: &str| -> Result<f64, String> {
        s.trim()
            .trim_end_matches("lufs")
            .trim_end_matches("dbfs")
            .trim_end_matches("dbtp")
            .trim_end_matches("db")
            .trim_end_matches("hz")
            .trim_end_matches('s')
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("Invalid numeric threshold '{}' in '{}'", s, raw))
    };

    let (passed, threshold) = if op == "=" && rhs.contains("..") {
        let mut parts = rhs.splitn(2, "..");
        let lo = parse_f(parts.next().unwrap_or(""))?;
        let hi = parse_f(parts.next().unwrap_or(""))?;
        (val >= lo && val <= hi, format!("{lo}..{hi} {unit}").trim().to_string())
    } else {
        let target = parse_f(rhs)?;
        let ok = match op {
            "<" => val < target,
            "<=" => val <= target,
            ">" => val > target,
            ">=" => val >= target,
            "=" => (val - target).abs() <= 1e-6,
            _ => false,
        };
        (ok, format!("{op} {target} {unit}").trim().to_string())
    };

    Ok(VerifyCheck {
        expr: raw.to_string(),
        passed,
        measured: format!("{:.3} {unit}", val).trim().to_string(),
        threshold,
        failing_intervals_ms: if passed { Vec::new() } else { intervals },
    })
}
