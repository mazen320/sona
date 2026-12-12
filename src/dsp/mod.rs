//! Core stereo audio buffer, musical theory utilities, and deterministic PRNG.

pub mod effects;
pub mod fft;
pub mod generators;
pub mod shaped;

use std::f64::consts::PI;

/// Time-varying parameter modulation curve (for filter cutoffs, sweeps, LFOs, arcs).
#[derive(Debug, Clone)]
pub enum ModCurve {
    Constant(f64),
    Sweep {
        start: f64,
        end: f64,
        exponential: bool,
    },
    Arc {
        start: f64,
        peak_val: f64,
        end: f64,
        peak_pos: f64,
    },
    Lfo {
        rate_hz: f64,
        min: f64,
        max: f64,
        shape: LfoShape,
        phase: f64,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum LfoShape {
    Sine,
    Triangle,
    Saw,
}

impl ModCurve {
    /// Sample the modulation curve at frame `frame` out of `total_frames` at `sample_rate`.
    #[inline]
    pub fn sample(&self, frame: usize, total_frames: usize, sample_rate: u32) -> f64 {
        let frac = if total_frames <= 1 {
            0.0
        } else {
            (frame as f64 / (total_frames - 1) as f64).clamp(0.0, 1.0)
        };
        match *self {
            ModCurve::Constant(v) => v,
            ModCurve::Sweep {
                start,
                end,
                exponential,
            } => {
                if exponential && start > 0.0 && end > 0.0 {
                    start * (end / start).powf(frac)
                } else {
                    start + (end - start) * frac
                }
            }
            ModCurve::Arc {
                start,
                peak_val,
                end,
                peak_pos,
            } => {
                let p = peak_pos.clamp(0.02, 0.98);
                if frac <= p {
                    let u = frac / p;
                    let smooth = u * u * (3.0 - 2.0 * u);
                    if start > 0.0 && peak_val > 0.0 {
                        start * (peak_val / start).powf(smooth)
                    } else {
                        start + (peak_val - start) * smooth
                    }
                } else {
                    let u = (frac - p) / (1.0 - p);
                    let smooth = u * u * (3.0 - 2.0 * u);
                    if peak_val > 0.0 && end > 0.0 {
                        peak_val * (end / peak_val).powf(smooth)
                    } else {
                        peak_val + (end - peak_val) * smooth
                    }
                }
            }
            ModCurve::Lfo {
                rate_hz,
                min,
                max,
                shape,
                phase,
            } => {
                let t = frame as f64 / sample_rate as f64;
                let cyc = (rate_hz * t + phase).rem_euclid(1.0);
                let norm = match shape {
                    LfoShape::Sine => 0.5 * (1.0 - (TAU * cyc).cos()),
                    LfoShape::Triangle => {
                        if cyc < 0.5 {
                            cyc * 2.0
                        } else {
                            (1.0 - cyc) * 2.0
                        }
                    }
                    LfoShape::Saw => cyc,
                };
                if min > 0.0 && max > 0.0 {
                    min * (max / min).powf(norm)
                } else {
                    min + (max - min) * norm
                }
            }
        }
    }
}

pub const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Hard safety cap on buffer length (~120s @ 48 kHz ≈ 46 MB stereo f32) to prevent OOM bombs.
pub const MAX_BUFFER_FRAMES: usize = 5_760_000;
pub const TAU: f64 = 2.0 * PI;

/// Stereo floating-point audio buffer (planar left/right channels).
#[derive(Debug, Clone)]
pub struct AudioBuffer {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl AudioBuffer {
    pub fn silence(sample_rate: u32, frames: usize) -> Self {
        Self {
            sample_rate,
            left: vec![0.0; frames],
            right: vec![0.0; frames],
        }
    }

    pub fn from_mono(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self {
            sample_rate,
            right: samples.clone(),
            left: samples,
        }
    }

    pub fn len(&self) -> usize {
        self.left.len()
    }

    pub fn is_empty(&self) -> bool {
        self.left.is_empty()
    }

    pub fn duration_sec(&self) -> f64 {
        self.len() as f64 / self.sample_rate as f64
    }

    /// Mix `other` into `self` starting at `offset_frames` with `gain`.
    /// Automatically grows `self` if `other` extends past the current end.
    pub fn mix_at(&mut self, other: &AudioBuffer, offset_frames: usize, gain: f32) {
        let needed = offset_frames + other.len();
        if needed > self.len() {
            self.left.resize(needed, 0.0);
            self.right.resize(needed, 0.0);
        }
        for i in 0..other.len() {
            self.left[offset_frames + i] += other.left[i] * gain;
            self.right[offset_frames + i] += other.right[i] * gain;
        }
    }

    pub fn add_in_place(&mut self, other: &AudioBuffer) {
        self.mix_at(other, 0, 1.0);
    }

    pub fn sub_in_place(&mut self, other: &AudioBuffer) {
        self.mix_at(other, 0, -1.0);
    }

    /// Ring-modulation (sample-by-sample multiplication of two signals).
    pub fn ring_mod(&self, other: &AudioBuffer) -> AudioBuffer {
        let n = self.len().max(other.len());
        let mut left = vec![0.0f32; n];
        let mut right = vec![0.0f32; n];
        for i in 0..n {
            let l1 = self.left.get(i).copied().unwrap_or(0.0);
            let r1 = self.right.get(i).copied().unwrap_or(0.0);
            let l2 = other.left.get(i).copied().unwrap_or(0.0);
            let r2 = other.right.get(i).copied().unwrap_or(0.0);
            left[i] = l1 * l2;
            right[i] = r1 * r2;
        }
        AudioBuffer {
            sample_rate: self.sample_rate,
            left,
            right,
        }
    }

    pub fn scale(&mut self, gain: f32) {
        for s in &mut self.left {
            *s *= gain;
        }
        for s in &mut self.right {
            *s *= gain;
        }
    }

    pub fn mono_mix(&self) -> Vec<f32> {
        (0..self.len())
            .map(|i| 0.5 * (self.left[i] + self.right[i]))
            .collect()
    }

    pub fn peak_linear(&self) -> f64 {
        let mut max_v = 0.0f64;
        for &s in self.left.iter().chain(self.right.iter()) {
            let a = (s as f64).abs();
            if a.is_finite() && a > max_v {
                max_v = a;
            }
        }
        max_v
    }
}

/// Deterministic XorShift64* PRNG seeded through SplitMix64.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let state = z ^ (z >> 31);
        Self {
            state: if state == 0 {
                0xCAFE_BABE_DEAD_BEEF
            } else {
                state
            },
        }
    }

    pub fn fork(&mut self, salt: u64) -> Self {
        let next = self.next_u64() ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Self::new(next)
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform float in [-1.0, 1.0].
    #[inline]
    pub fn next_bipolar(&mut self) -> f64 {
        let u = (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64));
        u * 2.0 - 1.0
    }
}

#[inline]
pub fn db_to_linear(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

#[inline]
pub fn linear_to_db(lin: f64) -> f64 {
    if lin <= 1e-12 {
        -120.0
    } else {
        20.0 * lin.log10()
    }
}

#[inline]
pub fn midi_to_hz(midi: f64) -> f64 {
    440.0 * 2.0_f64.powf((midi - 69.0) / 12.0)
}

/// Parse a musical note name like "C4", "F#5", "Bb2", "A0" into Hz.
pub fn parse_note_hz(note: &str) -> Option<f64> {
    let s = note.trim();
    if s.len() < 2 || s.len() > 4 {
        return None;
    }
    let bytes = s.as_bytes();
    let base = match bytes[0] {
        b'C' | b'c' => 0i32,
        b'D' | b'd' => 2,
        b'E' | b'e' => 4,
        b'F' | b'f' => 5,
        b'G' | b'g' => 7,
        b'A' | b'a' => 9,
        b'B' | b'b' => 11,
        _ => return None,
    };
    let (accidental, oct_str) = match bytes.get(1) {
        Some(b'#') => (1, &s[2..]),
        Some(b'b') => (-1, &s[2..]),
        _ => (0, &s[1..]),
    };
    let octave: i32 = oct_str.parse().ok()?;
    if !(-1..=9).contains(&octave) {
        return None;
    }
    let midi = (octave + 1) * 12 + base + accidental;
    Some(midi_to_hz(midi as f64))
}

/// Parse a chord symbol like "Cmaj7", "Am9", "F#m", "Dm7", "G7", "C4" into frequencies (Hz).
pub fn parse_chord_hz(chord: &str, default_octave: i32) -> Option<Vec<f64>> {
    let s = chord.trim();
    if s.is_empty() {
        return None;
    }
    // If it contains '+', treat as explicit chord notes like "C4+E4+G4"
    if s.contains('+') {
        let mut out = Vec::new();
        for part in s.split('+') {
            out.push(parse_note_hz(part)?);
        }
        return Some(out);
    }
    let bytes = s.as_bytes();
    let root = match bytes[0] {
        b'C' | b'c' => 0i32,
        b'D' | b'd' => 2,
        b'E' | b'e' => 4,
        b'F' | b'f' => 5,
        b'G' | b'g' => 7,
        b'A' | b'a' => 9,
        b'B' | b'b' => 11,
        _ => return None,
    };
    let (acc, rest) = match bytes.get(1) {
        Some(b'#') => (1, &s[2..]),
        Some(b'b') => (-1, &s[2..]),
        _ => (0, &s[1..]),
    };

    // Check if rest is just an octave number (single note)
    if let Ok(oct) = rest.parse::<i32>() {
        let midi = (oct + 1) * 12 + root + acc;
        return Some(vec![midi_to_hz(midi as f64)]);
    }

    let intervals: &[i32] = match rest {
        "" | "maj" => &[0, 4, 7],
        "m" | "min" => &[0, 3, 7],
        "5" => &[0, 7, 12],
        "sus2" => &[0, 2, 7],
        "sus4" => &[0, 5, 7],
        "dim" => &[0, 3, 6],
        "aug" => &[0, 4, 8],
        "7" => &[0, 4, 7, 10],
        "maj7" => &[0, 4, 7, 11],
        "m7" | "min7" => &[0, 3, 7, 10],
        "maj9" => &[0, 4, 7, 11, 14],
        "m9" | "min9" => &[0, 3, 7, 10, 14],
        "9" => &[0, 4, 7, 10, 14],
        "add9" => &[0, 4, 7, 14],
        "madd9" => &[0, 3, 7, 14],
        "6" => &[0, 4, 7, 9],
        "m6" => &[0, 3, 7, 9],
        _ => return None,
    };

    let base_midi = (default_octave + 1) * 12 + root + acc;
    Some(
        intervals
            .iter()
            .map(|&iv| midi_to_hz((base_midi + iv) as f64))
            .collect(),
    )
}
