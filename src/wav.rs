//! Zero-dependency WAV encoder (16-bit PCM & 32-bit float) and decoder.

use crate::dsp::AudioBuffer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavFormat {
    Pcm16,
    Float32,
}

/// Encode stereo `AudioBuffer` to WAV bytes.
pub fn encode_wav(buf: &AudioBuffer, format: WavFormat) -> Vec<u8> {
    let channels: u16 = 2;
    let sample_rate = buf.sample_rate;
    let (audio_format, bits_per_sample): (u16, u16) = match format {
        WavFormat::Pcm16 => (1, 16),
        WavFormat::Float32 => (3, 32),
    };
    let bytes_per_sample = (bits_per_sample / 8) as u32;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * block_align as u32;
    let data_size = (buf.len() as u32) * (channels as u32) * bytes_per_sample;
    let riff_size = 36 + data_size;

    let mut out = Vec::with_capacity((44 + data_size) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");

    // fmt chunk
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&audio_format.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());

    // data chunk
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());

    match format {
        WavFormat::Pcm16 => {
            for i in 0..buf.len() {
                let l = (buf.left[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
                let r = (buf.right[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
                out.extend_from_slice(&l.to_le_bytes());
                out.extend_from_slice(&r.to_le_bytes());
            }
        }
        WavFormat::Float32 => {
            for i in 0..buf.len() {
                out.extend_from_slice(&buf.left[i].to_le_bytes());
                out.extend_from_slice(&buf.right[i].to_le_bytes());
            }
        }
    }
    out
}

/// Decode standard PCM (8/16/24/32-bit) or 32-bit float WAV bytes into a stereo `AudioBuffer`.
pub fn decode_wav(bytes: &[u8]) -> Result<AudioBuffer, String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("Not a valid RIFF/WAVE file".to_string());
    }

    let mut pos = 12usize;
    let mut audio_format: u16 = 0;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        let end = pos
            .checked_add(size)
            .ok_or_else(|| "WAV chunk size overflow".to_string())?;
        if end > bytes.len() {
            return Err("Truncated WAV chunk".to_string());
        }
        let chunk = &bytes[pos..end];
        if id == b"fmt " {
            if chunk.len() < 16 {
                return Err("Invalid fmt chunk".to_string());
            }
            audio_format = u16::from_le_bytes([chunk[0], chunk[1]]);
            channels = u16::from_le_bytes([chunk[2], chunk[3]]);
            sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            bits_per_sample = u16::from_le_bytes([chunk[14], chunk[15]]);
            // Support WAVE_FORMAT_EXTENSIBLE (0xFFFE) used by DAWs & 24/32-bit studio WAVs
            if audio_format == 0xFFFE && chunk.len() >= 40 {
                audio_format = u16::from_le_bytes([chunk[24], chunk[25]]);
            }
        } else if id == b"data" {
            data_slice = Some(chunk);
        }
        pos = end.saturating_add(size & 1); // word align
    }

    let data = data_slice.ok_or_else(|| "WAV missing data chunk".to_string())?;
    if channels == 0 || sample_rate == 0 {
        return Err("WAV missing valid fmt chunk".to_string());
    }

    let bytes_per_sample = (bits_per_sample / 8) as usize;
    if bytes_per_sample == 0 {
        return Err("Invalid WAV bits_per_sample".to_string());
    }
    let frame_bytes = bytes_per_sample * channels as usize;
    let frame_count = data.len() / frame_bytes;
    let mut left = Vec::with_capacity(frame_count);
    let mut right = Vec::with_capacity(frame_count);

    let read_sample = |slice: &[u8]| -> Result<f32, String> {
        match (audio_format, bits_per_sample) {
            (1, 8) => Ok((slice[0] as f32 - 128.0) / 128.0),
            (1, 16) => Ok(i16::from_le_bytes([slice[0], slice[1]]) as f32 / 32768.0),
            (1, 24) => {
                let raw = (slice[0] as i32) | ((slice[1] as i32) << 8) | ((slice[2] as i32) << 16);
                let signed = if raw & 0x80_0000 != 0 {
                    raw | !0xFF_FFFF
                } else {
                    raw
                };
                Ok(signed as f32 / 8_388_608.0)
            }
            (1, 32) => {
                let v = i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
                Ok((v as f64 / 2_147_483_648.0) as f32)
            }
            (3, 32) => Ok(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])),
            (3, 64) => Ok(f64::from_le_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]) as f32),
            _ => Err(format!(
                "Unsupported WAV format={} bits={}",
                audio_format, bits_per_sample
            )),
        }
    };

    for f in 0..frame_count {
        let base = f * frame_bytes;
        let s0 = read_sample(&data[base..base + bytes_per_sample])?;
        let s1 = if channels >= 2 {
            read_sample(&data[base + bytes_per_sample..base + 2 * bytes_per_sample])?
        } else {
            s0
        };
        left.push(s0);
        right.push(s1);
    }

    Ok(AudioBuffer {
        sample_rate,
        left,
        right,
    })
}
