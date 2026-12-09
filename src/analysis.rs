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
pub struct AcousticReport {
    pub duration_sec: f64,
    pub sample_rate: u32,
    pub frames: usize,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub crest_factor_db: f64,
    pub integrated_lufs: f64,
    pub dc_offset: f64,
    pub clipping_samples: usize,
    pub silent: bool,
    pub spectral_centroid_hz: f64,
    pub spectral_rolloff_hz: f64,
    pub zero_crossing_rate: f64,
    pub stereo_correlation: f64,
    pub stereo_width: f64,
    pub bands_db: BandEnergy,
    pub onsets_ms: Vec<f64>,
    pub verdict: String, // "pass" | "warn" | "fail"
    pub notes: Vec<String>,
}

impl AcousticReport {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("duration_sec", Json::num(round3(self.duration_sec))),
            ("sample_rate", Json::num(self.sample_rate as f64)),
            ("frames", Json::num(self.frames as f64)),
            ("peak_dbfs", Json::num(round2(self.peak_dbfs))),
            ("rms_dbfs", Json::num(round2(self.rms_dbfs))),
            ("crest_factor_db", Json::num(round2(self.crest_factor_db))),
            ("integrated_lufs", Json::num(round2(self.integrated_lufs))),
            ("dc_offset", Json::num(round4(self.dc_offset))),
            ("clipping_samples", Json::num(self.clipping_samples as f64)),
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
            ("verdict", Json::str(&self.verdict)),
            (
                "notes",
                Json::arr(self.notes.iter().map(|s| Json::str(s.as_str()))),
            ),
        ])
    }
}

pub fn analyze(buf: &AudioBuffer) -> AcousticReport {
    let n = buf.len();
    let sr = buf.sample_rate as f64;
    if n == 0 {
        return AcousticReport {
            duration_sec: 0.0,
            sample_rate: buf.sample_rate,
            frames: 0,
            peak_dbfs: -120.0,
            rms_dbfs: -120.0,
            crest_factor_db: 0.0,
            integrated_lufs: -120.0,
            dc_offset: 0.0,
            clipping_samples: 0,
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

    // Average power spectrum via overlapping 2048-pt FFT frames
    let mono = buf.mono_mix();
    let fft_size = 2048usize;
    let bins = fft_size / 2 + 1;
    let window = hann_window(fft_size);
    let hop = 1024usize;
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
        pos += hop;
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

    let onsets_ms = detect_onsets(&mono, buf.sample_rate);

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
        sample_rate: buf.sample_rate,
        frames: n,
        peak_dbfs,
        rms_dbfs,
        crest_factor_db,
        integrated_lufs,
        dc_offset,
        clipping_samples,
        silent,
        spectral_centroid_hz,
        spectral_rolloff_hz,
        zero_crossing_rate,
        stereo_correlation,
        stereo_width,
        bands_db,
        onsets_ms,
        verdict,
        notes,
    }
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
