//! Pure-Rust PNG encoder & high-resolution studio Acoustic Proof renderer
//! (Dual-channel Waveform + Log-Frequency STFT Spectrogram + Metrics HUD).
//! Zero external crates: implements CRC32, Adler32, zlib framing, 5x7 bitmap font,
//! and Inferno perceptual colormap directly in safe Rust.

use crate::analysis::{AcousticReport, CompareReport};
use crate::dsp::{AudioBuffer, fft::stft_db};

const WIDTH: usize = 1120;
const HEIGHT: usize = 580;

struct Canvas {
    w: usize,
    h: usize,
    pixels: Vec<u8>, // RGB
}

impl Canvas {
    fn new(w: usize, h: usize, bg: [u8; 3]) -> Self {
        let mut pixels = vec![0u8; w * h * 3];
        for px in pixels.chunks_exact_mut(3) {
            px.copy_from_slice(&bg);
        }
        Self { w, h, pixels }
    }

    #[inline]
    fn set(&mut self, x: usize, y: usize, color: [u8; 3]) {
        if x < self.w && y < self.h {
            let idx = (y * self.w + x) * 3;
            self.pixels[idx] = color[0];
            self.pixels[idx + 1] = color[1];
            self.pixels[idx + 2] = color[2];
        }
    }

    #[inline]
    fn blend(&mut self, x: usize, y: usize, color: [u8; 3], alpha: f32) {
        if x < self.w && y < self.h {
            let a = alpha.clamp(0.0, 1.0);
            let idx = (y * self.w + x) * 3;
            for c in 0..3 {
                let dst = self.pixels[idx + c] as f32;
                let src = color[c] as f32;
                self.pixels[idx + c] = (dst * (1.0 - a) + src * a).round() as u8;
            }
        }
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        for py in y..y1 {
            for px in x..x1 {
                self.set(px, py, color);
            }
        }
    }

    fn stroke_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
        if w == 0 || h == 0 {
            return;
        }
        for px in x..(x + w).min(self.w) {
            self.set(px, y, color);
            self.set(px, (y + h - 1).min(self.h - 1), color);
        }
        for py in y..(y + h).min(self.h) {
            self.set(x, py, color);
            self.set((x + w - 1).min(self.w - 1), py, color);
        }
    }

    fn hline(&mut self, x0: usize, x1: usize, y: usize, color: [u8; 3], alpha: f32) {
        for x in x0..x1.min(self.w) {
            self.blend(x, y, color, alpha);
        }
    }

    fn vline(&mut self, x: usize, y0: usize, y1: usize, color: [u8; 3], alpha: f32) {
        for y in y0..y1.min(self.h) {
            self.blend(x, y, color, alpha);
        }
    }

    fn draw_text(&mut self, x: usize, y: usize, text: &str, color: [u8; 3], scale: usize) {
        let mut cx = x;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch);
            for (row, &bits) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if (bits & (1 << (4 - col))) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                self.set(cx + col * scale + sx, y + row * scale + sy, color);
                            }
                        }
                    }
                }
            }
            cx += 6 * scale;
        }
    }
}

/// Render a studio-grade dark acoustic proof PNG (waveform + spectrogram + metrics HUD).
pub fn render_proof_png(buf: &AudioBuffer, report: &AcousticReport, title: &str) -> Vec<u8> {
    let mut c = Canvas::new(WIDTH, HEIGHT, [11, 13, 19]);

    // Header bar
    c.fill_rect(0, 0, WIDTH, 56, [17, 20, 30]);
    c.hline(0, WIDTH, 56, [44, 52, 72], 1.0);

    // Brand mark & title
    c.fill_rect(20, 16, 8, 24, [56, 224, 196]);
    c.draw_text(38, 17, "SONA", [236, 242, 250], 2);
    let safe_title: String = title.chars().take(36).collect();
    c.draw_text(102, 22, &safe_title.to_uppercase(), [148, 163, 184], 1);

    // Verdict pill
    let (pill_bg, pill_fg, pill_txt) = match report.verdict.as_str() {
        "pass" => ([16, 68, 54], [74, 242, 186], "QA PASS"),
        "warn" => ([78, 54, 16], [252, 202, 70], "QA WARN"),
        _ => ([84, 22, 32], [255, 107, 129], "QA FAIL"),
    };
    c.fill_rect(WIDTH - 122, 15, 100, 26, pill_bg);
    c.stroke_rect(WIDTH - 122, 15, 100, 26, pill_fg);
    c.draw_text(WIDTH - 106, 24, pill_txt, pill_fg, 1);

    // Metrics strip
    let metrics = format!(
        "DUR {:.2}S   SR {}HZ   PEAK {:.1}DB   LUFS {:.1}   CENTROID {:.0}HZ   CLIP {}   HF_DIFF {:.3}   CORR {:+.2}",
        report.duration_sec,
        report.sample_rate,
        report.peak_dbfs,
        report.integrated_lufs,
        report.spectral_centroid_hz,
        report.clipping_samples,
        report.hf_diff_max,
        report.stereo_correlation
    );
    c.draw_text(38, 41, &metrics, [175, 190, 212], 1);

    // Layout coordinates
    let plot_x = 76usize;
    let plot_w = WIDTH - 144;

    // --- PANEL 1: STEREO WAVEFORM ---
    let wf_y = 78usize;
    let wf_h = 166usize;
    c.fill_rect(plot_x, wf_y, plot_w, wf_h, [14, 17, 26]);
    c.stroke_rect(plot_x, wf_y, plot_w, wf_h, [38, 46, 66]);
    c.draw_text(plot_x + 8, wf_y - 13, "WAVEFORM (L: CYAN / R: VIOLET)", [130, 146, 170], 1);

    let wf_mid = wf_y + wf_h / 2;
    let wf_half = (wf_h as f64 * 0.45) as f64;

    // Horizontal dB graticules
    for &(label, amp) in &[("0DB", 1.0), ("-6DB", 0.5), ("-12", 0.25)] {
        let dy = (amp * wf_half) as usize;
        c.hline(plot_x + 1, plot_x + plot_w - 1, wf_mid - dy, [40, 48, 68], 0.6);
        c.hline(plot_x + 1, plot_x + plot_w - 1, wf_mid + dy, [40, 48, 68], 0.6);
        c.draw_text(plot_x - 36, wf_mid - dy - 3, label, [100, 115, 140], 1);
    }
    c.hline(plot_x + 1, plot_x + plot_w - 1, wf_mid, [62, 74, 98], 0.9);
    c.draw_text(plot_x - 24, wf_mid - 3, "0.0", [110, 126, 150], 1);

    if !buf.is_empty() {
        let total = buf.len();
        for col in 0..plot_w {
            let s0 = (col * total) / plot_w;
            let s1 = (((col + 1) * total) / plot_w).max(s0 + 1).min(total);
            let mut l_min = 0.0f32;
            let mut l_max = 0.0f32;
            let mut r_min = 0.0f32;
            let mut r_max = 0.0f32;
            let mut rms_acc = 0.0f64;
            for i in s0..s1 {
                let l = buf.left[i];
                let r = buf.right[i];
                if l < l_min { l_min = l; }
                if l > l_max { l_max = l; }
                if r < r_min { r_min = r; }
                if r > r_max { r_max = r; }
                rms_acc += 0.5 * ((l as f64) * (l as f64) + (r as f64) * (r as f64));
            }
            let rms = (rms_acc / (s1 - s0).max(1) as f64).sqrt();

            // Right channel (violet)
            let ry0 = (wf_mid as f64 - r_max.clamp(-1.0, 1.0) as f64 * wf_half) as usize;
            let ry1 = (wf_mid as f64 - r_min.clamp(-1.0, 1.0) as f64 * wf_half) as usize;
            c.vline(plot_x + col, ry0.min(ry1), ry0.max(ry1) + 1, [168, 108, 255], 0.72);

            // Left channel (cyan/mint)
            let ly0 = (wf_mid as f64 - l_max.clamp(-1.0, 1.0) as f64 * wf_half) as usize;
            let ly1 = (wf_mid as f64 - l_min.clamp(-1.0, 1.0) as f64 * wf_half) as usize;
            c.vline(plot_x + col, ly0.min(ly1), ly0.max(ly1) + 1, [56, 224, 196], 0.78);

            // Bright RMS core
            let rm_dy = (rms.clamp(0.0, 1.0) * wf_half) as usize;
            if rm_dy > 0 {
                c.vline(plot_x + col, wf_mid - rm_dy, wf_mid + rm_dy + 1, [224, 252, 248], 0.35);
            }
        }

        // Event overlays (onsets: amber, clicks: orange-red, clip_spans: bright red)
        let span_ms = (report.window_to_ms - report.window_from_ms).max(1e-3);
        for ev in &report.events {
            let f0 = ((ev.t_start_ms - report.window_from_ms) / span_ms).clamp(0.0, 1.0);
            let f1 = ((ev.t_end_ms - report.window_from_ms) / span_ms).clamp(0.0, 1.0);
            let x0 = plot_x + (f0 * (plot_w - 1) as f64) as usize;
            let x1 = plot_x + (f1 * (plot_w - 1) as f64) as usize;
            match ev.kind.as_str() {
                "clip_span" => {
                    let w = (x1.saturating_sub(x0) + 1).max(3);
                    c.fill_rect(x0, wf_y + 1, w.min(plot_x + plot_w - x0), 10, [255, 64, 88]);
                    c.vline(x0, wf_y + 1, wf_y + wf_h - 1, [255, 64, 88], 0.55);
                }
                "click" => {
                    c.fill_rect(x0.saturating_sub(1), wf_y + 1, 3, 10, [255, 132, 48]);
                    c.vline(x0, wf_y + 1, wf_y + wf_h - 1, [255, 132, 48], 0.45);
                }
                "onset" => {
                    c.vline(x0, wf_y + 1, wf_y + 12, [255, 200, 72], 0.95);
                }
                _ => {}
            }
        }
    }

    // --- PANEL 2: LOG-FREQUENCY STFT SPECTROGRAM ---
    let sp_y = 278usize;
    let sp_h = 256usize;
    c.fill_rect(plot_x, sp_y, plot_w, sp_h, [10, 10, 18]);
    let fft_size = adaptive_fft_size(buf);
    c.draw_text(
        plot_x + 8,
        sp_y - 13,
        &format!("LOG-FREQUENCY SPECTROGRAM (40HZ - 20KHZ, FFT {}, INFERNO DB)", fft_size),
        [130, 146, 170],
        1,
    );

    let mono = buf.mono_mix();
    let frames = stft_db(&mono, fft_size, plot_w);
    let nyquist = (buf.sample_rate as f64 * 0.5).max(1000.0);
    let f_min = 40.0f64;
    let f_max = nyquist.min(20_000.0);
    let log_min = f_min.ln();
    let log_max = f_max.ln();
    let bins = fft_size / 2 + 1;

    for col in 0..plot_w {
        let col_db = &frames[col];
        for row in 0..sp_h {
            // Top row = f_max, bottom row = f_min (log frequency scale)
            let norm_y = 1.0 - (row as f64 / (sp_h - 1).max(1) as f64);
            let freq = (log_min + norm_y * (log_max - log_min)).exp();
            let bin_f = (freq / nyquist) * (bins - 1) as f64;
            let b0 = (bin_f.floor() as usize).min(bins - 1);
            let b1 = (b0 + 1).min(bins - 1);
            let t = (bin_f - b0 as f64) as f32;
            let db = col_db[b0] * (1.0 - t) + col_db[b1] * t;
            // Map [-88 dB .. -6 dB] -> [0.0 .. 1.0]
            let intensity = ((db + 88.0) / 82.0).clamp(0.0, 1.0);
            c.set(plot_x + col, sp_y + row, inferno_color(intensity));
        }
    }

    // Frequency axis labels & subtle gridlines
    for &(hz, label) in &[
        (60.0, "60HZ"),
        (150.0, "150"),
        (400.0, "400"),
        (1000.0, "1KHZ"),
        (3000.0, "3KHZ"),
        (8000.0, "8KHZ"),
        (16000.0, "16K"),
    ] {
        if hz >= f_min && hz <= f_max {
            let norm = (hz.ln() - log_min) / (log_max - log_min);
            let py = sp_y + ((1.0 - norm) * (sp_h - 1) as f64) as usize;
            c.hline(plot_x + 1, plot_x + plot_w - 1, py, [255, 255, 255], 0.12);
            c.draw_text(plot_x - 42, py.saturating_sub(3), label, [130, 146, 170], 1);
        }
    }
    c.stroke_rect(plot_x, sp_y, plot_w, sp_h, [44, 54, 76]);

    // Colorbar on right of spectrogram
    let cb_x = plot_x + plot_w + 14;
    let cb_w = 14usize;
    for row in 0..sp_h {
        let intensity = 1.0 - (row as f32 / (sp_h - 1).max(1) as f32);
        let col = inferno_color(intensity);
        for dx in 0..cb_w {
            c.set(cb_x + dx, sp_y + row, col);
        }
    }
    c.stroke_rect(cb_x, sp_y, cb_w, sp_h, [48, 58, 80]);
    c.draw_text(cb_x + 18, sp_y, "-6DB", [140, 154, 178], 1);
    c.draw_text(cb_x + 18, sp_y + sp_h / 2 - 3, "-48", [140, 154, 178], 1);
    c.draw_text(cb_x + 18, sp_y + sp_h - 7, "-88", [140, 154, 178], 1);

    // Time ticks along bottom (exact absolute timestamps when zoomed)
    let ticks = 6usize;
    let from_sec = report.window_from_ms * 0.001;
    let span_sec = ((report.window_to_ms - report.window_from_ms) * 0.001).max(report.duration_sec);
    for k in 0..=ticks {
        let frac = k as f64 / ticks as f64;
        let tx = plot_x + (frac * (plot_w - 1) as f64) as usize;
        c.vline(tx, sp_y + sp_h, sp_y + sp_h + 5, [110, 126, 150], 1.0);
        let t_sec = from_sec + frac * span_sec;
        let lbl = if span_sec < 0.5 {
            format!("{:.0}MS", t_sec * 1000.0)
        } else {
            format!("{:.2}S", t_sec)
        };
        c.draw_text(tx.saturating_sub(14), sp_y + sp_h + 9, &lbl, [135, 150, 175], 1);
    }

    // Event markers along top edge of spectrogram
    let span_ms = (report.window_to_ms - report.window_from_ms).max(1e-3);
    for ev in &report.events {
        if ev.kind == "clip_span" || ev.kind == "click" {
            let f0 = ((ev.t_start_ms - report.window_from_ms) / span_ms).clamp(0.0, 1.0);
            let x0 = plot_x + (f0 * (plot_w - 1) as f64) as usize;
            let col = if ev.kind == "clip_span" { [255, 64, 88] } else { [255, 132, 48] };
            c.fill_rect(x0.saturating_sub(1), sp_y + 1, 3, 8, col);
        }
    }

    // Bottom QA note bar
    if let Some(note) = report.notes.first() {
        let short_note: String = note.chars().take(120).collect();
        c.draw_text(plot_x, HEIGHT - 18, &short_note.to_uppercase(), [172, 186, 208], 1);
    }

    encode_rgb_png(WIDTH as u32, HEIGHT as u32, &c.pixels)
}

/// Render a split-screen 1120x790 Reference vs Reconstructed Acoustic Match + Signed Residual PNG.
pub fn render_compare_png(
    reference: &AudioBuffer,
    candidate: &AudioBuffer,
    cmp: &CompareReport,
    title: &str,
    extra_badge: Option<&str>,
) -> Vec<u8> {
    let h = 790usize;
    let mut c = Canvas::new(WIDTH, h, [11, 13, 19]);

    // Header
    c.fill_rect(0, 0, WIDTH, 66, [16, 19, 28]);
    c.hline(0, WIDTH, 65, [38, 46, 66], 1.0);
    c.fill_rect(18, 16, 8, 34, [56, 224, 196]);
    c.draw_text(36, 16, "SONA // REVERSE & COMPARE PROOF", [235, 242, 255], 2);

    let sub: String = title.chars().take(48).collect();
    c.draw_text(36, 40, &sub.to_uppercase(), [135, 152, 178], 1);

    // Match score pill
    let match_pct = cmp.overall_match_pct;
    let (pill_bg, pill_fg) = if match_pct >= 85.0 {
        ([16, 78, 56], [90, 255, 190])
    } else if match_pct >= 68.0 {
        ([88, 66, 18], [255, 214, 96])
    } else {
        ([96, 24, 34], [255, 118, 132])
    };
    let pill_label = format!("MATCH {:.1}%", match_pct);
    c.fill_rect(WIDTH - 196, 14, 178, 36, pill_bg);
    c.stroke_rect(WIDTH - 196, 14, 178, 36, pill_fg);
    c.draw_text(WIDTH - 180, 25, &pill_label, pill_fg, 2);

    // Metrics strip
    let mut strip = format!(
        "PERC {:.1}%   SPEC {:.1}%   ENV {:.1}%   LAG {:+.1}MS   DLUFS {:+.1}   DCENTROID {:+.0}HZ",
        cmp.perceptual_match_pct,
        cmp.spectral_similarity_pct,
        cmp.envelope_similarity_pct,
        cmp.lag_ms,
        cmp.delta_lufs,
        cmp.delta_centroid_hz,
    );
    if let Some(badge) = extra_badge {
        strip.push_str("   ");
        strip.push_str(&badge.to_uppercase());
    }
    c.fill_rect(18, 76, WIDTH - 36, 26, [18, 22, 32]);
    c.stroke_rect(18, 76, WIDTH - 36, 26, [34, 42, 58]);
    c.draw_text(28, 85, &strip, [208, 220, 240], 1);

    let plot_x = 64usize;
    let plot_w = WIDTH - 128;

    draw_lane(
        &mut c,
        reference,
        &cmp.reference,
        plot_x,
        122,
        plot_w,
        "REFERENCE AUDIO (ORIGINAL WAV)",
        [56, 224, 196],
    );

    draw_lane(
        &mut c,
        candidate,
        &cmp.candidate,
        plot_x,
        390,
        plot_w,
        "SONA RECONSTRUCTION / CANDIDATE",
        [168, 108, 255],
    );

    // Signed spectral difference residual heatmap (CANDIDATE - REFERENCE)
    draw_residual_lane(&mut c, reference, candidate, plot_x, 656, plot_w, 96);

    if let Some(hint) = cmp.hints.first() {
        let short: String = hint.chars().take(125).collect();
        c.draw_text(plot_x, h - 18, &short.to_uppercase(), [168, 184, 208], 1);
    }

    encode_rgb_png(WIDTH as u32, h as u32, &c.pixels)
}

fn adaptive_fft_size(buf: &AudioBuffer) -> usize {
    let dur_ms = buf.duration_sec() * 1000.0;
    if dur_ms < 80.0 {
        256
    } else if dur_ms < 250.0 {
        512
    } else {
        1024
    }
}

fn draw_residual_lane(
    c: &mut Canvas,
    reference: &AudioBuffer,
    candidate: &AudioBuffer,
    plot_x: usize,
    top_y: usize,
    plot_w: usize,
    res_h: usize,
) {
    c.draw_text(
        plot_x,
        top_y - 12,
        "SIGNED SPECTRAL RESIDUAL (CYAN = CANDIDATE LOUDER / RED = CANDIDATE QUIETER, +-18DB)",
        [195, 208, 230],
        1,
    );
    c.fill_rect(plot_x, top_y, plot_w, res_h, [12, 14, 22]);
    let fft_size = adaptive_fft_size(reference).min(adaptive_fft_size(candidate));
    let ref_frames = stft_db(&reference.mono_mix(), fft_size, plot_w);
    let cand_frames = stft_db(&candidate.mono_mix(), fft_size, plot_w);
    let nyquist = (reference.sample_rate as f64 * 0.5).max(1000.0);
    let f_min = 40.0f64;
    let f_max = nyquist.min(20_000.0);
    let log_min = f_min.ln();
    let log_max = f_max.ln();
    let bins = fft_size / 2 + 1;

    for col in 0..plot_w {
        let rcol = &ref_frames[col];
        let ccol = &cand_frames[col];
        for row in 0..res_h {
            let norm_y = 1.0 - (row as f64 / (res_h - 1).max(1) as f64);
            let freq = (log_min + norm_y * (log_max - log_min)).exp();
            let bin_f = (freq / nyquist) * (bins - 1) as f64;
            let b0 = (bin_f.floor() as usize).min(bins - 1);
            let b1 = (b0 + 1).min(bins - 1);
            let t = (bin_f - b0 as f64) as f32;
            let rdb = rcol[b0] * (1.0 - t) + rcol[b1] * t;
            let cdb = ccol[b0] * (1.0 - t) + ccol[b1] * t;
            let color = if rdb < -78.0 && cdb < -78.0 {
                [14, 16, 24]
            } else {
                let d = ((cdb - rdb) / 18.0).clamp(-1.0, 1.0);
                if d >= 0.0 {
                    // Candidate louder -> dark slate to bright cyan
                    [
                        (14.0 + 42.0 * d) as u8,
                        (18.0 + 218.0 * d) as u8,
                        (28.0 + 208.0 * d) as u8,
                    ]
                } else {
                    let a = -d;
                    // Candidate quieter -> dark slate to bright coral-red
                    [
                        (16.0 + 239.0 * a) as u8,
                        (16.0 + 62.0 * a) as u8,
                        (26.0 + 74.0 * a) as u8,
                    ]
                }
            };
            c.set(plot_x + col, top_y + row, color);
        }
    }
    for &(hz, lbl) in &[(150.0, "150"), (1000.0, "1KHZ"), (6000.0, "6KHZ")] {
        if hz >= f_min && hz <= f_max {
            let norm = (hz.ln() - log_min) / (log_max - log_min);
            let py = top_y + ((1.0 - norm) * (res_h - 1) as f64) as usize;
            c.hline(plot_x + 1, plot_x + plot_w - 1, py, [255, 255, 255], 0.14);
            c.draw_text(plot_x - 42, py.saturating_sub(3), lbl, [130, 146, 170], 1);
        }
    }
    c.stroke_rect(plot_x, top_y, plot_w, res_h, [48, 58, 80]);
}

fn draw_lane(
    c: &mut Canvas,
    buf: &AudioBuffer,
    rep: &AcousticReport,
    plot_x: usize,
    top_y: usize,
    plot_w: usize,
    label: &str,
    accent: [u8; 3],
) {
    let wf_h = 68usize;
    let sp_y = top_y + wf_h + 10;
    let sp_h = 162usize;

    let title = format!(
        "{}  |  {:.2}S  |  {:.1} LUFS  |  CENTROID {:.0}HZ",
        label, rep.duration_sec, rep.integrated_lufs, rep.spectral_centroid_hz
    );
    c.draw_text(plot_x, top_y - 12, &title, accent, 1);

    // Waveform mini-lane
    c.fill_rect(plot_x, top_y, plot_w, wf_h, [14, 17, 25]);
    let mid = top_y + wf_h / 2;
    c.hline(plot_x, plot_x + plot_w, mid, [42, 50, 70], 1.0);
    let n = buf.len();
    if n > 0 {
        let half = (wf_h / 2 - 4) as f64;
        for col in 0..plot_w {
            let s0 = col * n / plot_w;
            let s1 = ((col + 1) * n / plot_w).max(s0 + 1).min(n);
            let mut mn = 0.0f32;
            let mut mx = 0.0f32;
            for i in s0..s1 {
                let m = 0.5 * (buf.left[i] + buf.right[i]);
                if m < mn { mn = m; }
                if m > mx { mx = m; }
            }
            let y0 = (mid as f64 - mx.clamp(-1.0, 1.0) as f64 * half) as usize;
            let y1 = (mid as f64 - mn.clamp(-1.0, 1.0) as f64 * half) as usize;
            c.vline(plot_x + col, y0.min(y1), y0.max(y1) + 1, accent, 0.85);
        }
    }
    c.stroke_rect(plot_x, top_y, plot_w, wf_h, [40, 48, 68]);

    // Log-frequency spectrogram mini-lane
    c.fill_rect(plot_x, sp_y, plot_w, sp_h, [10, 10, 18]);
    let mono = buf.mono_mix();
    let fft_size = adaptive_fft_size(buf);
    let frames = stft_db(&mono, fft_size, plot_w);
    let nyquist = (buf.sample_rate as f64 * 0.5).max(1000.0);
    let f_min = 40.0f64;
    let f_max = nyquist.min(20_000.0);
    let log_min = f_min.ln();
    let log_max = f_max.ln();
    let bins = fft_size / 2 + 1;

    for col in 0..plot_w {
        let col_db = &frames[col];
        for row in 0..sp_h {
            let norm_y = 1.0 - (row as f64 / (sp_h - 1).max(1) as f64);
            let freq = (log_min + norm_y * (log_max - log_min)).exp();
            let bin_f = (freq / nyquist) * (bins - 1) as f64;
            let b0 = (bin_f.floor() as usize).min(bins - 1);
            let b1 = (b0 + 1).min(bins - 1);
            let t = (bin_f - b0 as f64) as f32;
            let db = col_db[b0] * (1.0 - t) + col_db[b1] * t;
            let intensity = ((db + 88.0) / 82.0).clamp(0.0, 1.0);
            c.set(plot_x + col, sp_y + row, inferno_color(intensity));
        }
    }
    for &(hz, lbl) in &[(80.0, "80HZ"), (400.0, "400"), (1500.0, "1.5K"), (6000.0, "6KHZ")] {
        if hz >= f_min && hz <= f_max {
            let norm = (hz.ln() - log_min) / (log_max - log_min);
            let py = sp_y + ((1.0 - norm) * (sp_h - 1) as f64) as usize;
            c.hline(plot_x + 1, plot_x + plot_w - 1, py, [255, 255, 255], 0.12);
            c.draw_text(plot_x - 42, py.saturating_sub(3), lbl, [130, 146, 170], 1);
        }
    }
    c.stroke_rect(plot_x, sp_y, plot_w, sp_h, [44, 54, 76]);
}

/// Perceptually uniform Inferno colormap (black -> indigo -> magenta -> orange -> bright cream).
fn inferno_color(t: f32) -> [u8; 3] {
    const STOPS: &[(f32, [u8; 3])] = &[
        (0.00, [8, 7, 18]),
        (0.18, [44, 15, 86]),
        (0.38, [118, 28, 128]),
        (0.58, [196, 58, 96]),
        (0.76, [244, 128, 44]),
        (0.90, [252, 206, 68]),
        (1.00, [252, 252, 210]),
    ];
    let t = t.clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = ((t - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0);
            return [
                (c0[0] as f32 + (c1[0] as f32 - c0[0] as f32) * u) as u8,
                (c0[1] as f32 + (c1[1] as f32 - c0[1] as f32) * u) as u8,
                (c0[2] as f32 + (c1[2] as f32 - c0[2] as f32) * u) as u8,
            ];
        }
    }
    [252, 252, 210]
}

/// Pure-Rust PNG encoder using Paeth-free Sub filter + valid zlib stream with fast RLE/stored blocks.
fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let stride = (width as usize) * 3;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // Filter type 0 (None)
        let row_start = y * stride;
        raw.extend_from_slice(&rgb[row_start..row_start + stride]);
    }

    let compressed = zlib_compress_fast(&raw);

    let mut png = Vec::with_capacity(compressed.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    // IHDR
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // RGB color type
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);

    // IDAT
    write_png_chunk(&mut png, b"IDAT", &compressed);

    // IEND
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    crc = crc32_update(crc, chunk_type);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

/// Fast pure-Rust fixed-Huffman Deflate + Zlib compressor (shrinks dark studio PNGs ~15x!).
fn zlib_compress_fast(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() / 4 + 64);
    // Zlib header: CMF=0x78 (deflate, 32K window), FLG=0x01 (check bits valid)
    out.push(0x78);
    out.push(0x01);

    let mut bw = BitWriter::new(&mut out);
    // Single final fixed-Huffman block: BFINAL=1, BTYPE=01 (fixed)
    bw.write_bits(1, 1);
    bw.write_bits(1, 2);

    // Simple hash-table LZ77 (3-byte matches, window up to 32768)
    const HASH_SIZE: usize = 1 << 14;
    let mut head = vec![usize::MAX; HASH_SIZE];
    let mut i = 0usize;
    let n = input.len();

    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if i + 3 <= n {
            let h = (((input[i] as usize) << 8)
                ^ ((input[i + 1] as usize) << 4)
                ^ (input[i + 2] as usize))
                & (HASH_SIZE - 1);
            let prev = head[h];
            head[h] = i;

            if prev != usize::MAX && i - prev <= 32768 {
                let dist = i - prev;
                let max_len = (n - i).min(258);
                let mut len = 0usize;
                while len < max_len && input[prev + len] == input[i + len] {
                    len += 1;
                }
                if len >= 3 {
                    best_len = len;
                    best_dist = dist;
                }
            }
        }

        if best_len >= 3 {
            write_fixed_length(&mut bw, best_len);
            write_fixed_distance(&mut bw, best_dist);
            i += best_len;
        } else {
            write_fixed_literal(&mut bw, input[i] as u16);
            i += 1;
        }
    }

    // End-of-block symbol 256
    write_fixed_literal(&mut bw, 256);
    bw.flush();

    let adler = adler32(input);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    buf: u64,
    bits: u32,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self { out, buf: 0, bits: 0 }
    }
    #[inline]
    fn write_bits(&mut self, val: u32, count: u32) {
        self.buf |= (val as u64) << self.bits;
        self.bits += count;
        while self.bits >= 8 {
            self.out.push((self.buf & 0xFF) as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
    }
    #[inline]
    fn write_huff(&mut self, code: u32, len: u32) {
        // Huffman codes are MSB-first in Deflate bit stream
        let mut rev = 0u32;
        for b in 0..len {
            if (code & (1 << (len - 1 - b))) != 0 {
                rev |= 1 << b;
            }
        }
        self.write_bits(rev, len);
    }
    fn flush(&mut self) {
        if self.bits > 0 {
            self.out.push((self.buf & 0xFF) as u8);
            self.buf = 0;
            self.bits = 0;
        }
    }
}

fn write_fixed_literal(bw: &mut BitWriter, sym: u16) {
    match sym {
        0..=143 => bw.write_huff(0x30 + sym as u32, 8),
        144..=255 => bw.write_huff(0x190 + (sym as u32 - 144), 9),
        256..=279 => bw.write_huff(sym as u32 - 256, 7),
        280..=287 => bw.write_huff(0xC0 + (sym as u32 - 280), 8),
        _ => unreachable!(),
    }
}

fn write_fixed_length(bw: &mut BitWriter, len: usize) {
    const BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const EXTRA: [u32; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    let mut code = 28usize;
    for idx in 0..28 {
        if len < BASE[idx + 1] {
            code = idx;
            break;
        }
    }
    write_fixed_literal(bw, 257 + code as u16);
    if EXTRA[code] > 0 {
        bw.write_bits((len - BASE[code]) as u32, EXTRA[code]);
    }
}

fn write_fixed_distance(bw: &mut BitWriter, dist: usize) {
    const BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const EXTRA: [u32; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    let mut code = 29usize;
    for idx in 0..29 {
        if dist < BASE[idx + 1] {
            code = idx;
            break;
        }
    }
    bw.write_huff(code as u32, 5);
    if EXTRA[code] > 0 {
        bw.write_bits((dist - BASE[code]) as u32, EXTRA[code]);
    }
}

/// Crisp built-in 5x7 pixel font for HUD metrics and axes.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '-' | '—' | '–' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}
