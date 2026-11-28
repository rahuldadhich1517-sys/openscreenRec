use crate::types::*;

/// Decodes raw audio packet bytes into interleaved 32-bit floating point samples [-1.0, 1.0].
pub fn decode_samples(data: &[u8], format: &AudioFormat, out: &mut Vec<f32>) {
    let bytes_per_sample = (format.bits_per_sample / 8) as usize;
    if bytes_per_sample == 0 || data.is_empty() {
        return;
    }

    let total_samples = data.len() / bytes_per_sample;
    out.reserve(total_samples);

    if format.is_float {
        match format.bits_per_sample {
            32 => {
                for chunk in data.chunks_exact(4) {
                    let val = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    // Sanitize against NaN / Inf
                    let sanitized = if val.is_nan() {
                        0.0
                    } else {
                        val.clamp(-1.0, 1.0)
                    };
                    out.push(sanitized);
                }
            }
            64 => {
                for chunk in data.chunks_exact(8) {
                    let val = f64::from_le_bytes([
                        chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6],
                        chunk[7],
                    ]) as f32;
                    let sanitized = if val.is_nan() {
                        0.0
                    } else {
                        val.clamp(-1.0, 1.0)
                    };
                    out.push(sanitized);
                }
            }
            _ => {
                // Unsupported float bit depth, push zeroes
                out.resize(out.len() + total_samples, 0.0);
            }
        }
    } else {
        // Integer PCM
        match format.bits_per_sample {
            16 => {
                for chunk in data.chunks_exact(2) {
                    let val = i16::from_le_bytes([chunk[0], chunk[1]]);
                    out.push((val as f32) / 32768.0);
                }
            }
            24 => {
                for chunk in data.chunks_exact(3) {
                    let val = (chunk[0] as i32)
                        | ((chunk[1] as i32) << 8)
                        | ((chunk[2] as i8 as i32) << 16);
                    out.push((val as f32) / 8388608.0);
                }
            }
            32 => {
                for chunk in data.chunks_exact(4) {
                    let val = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    out.push((val as f32) / 2147483648.0);
                }
            }
            8 => {
                // 8-bit PCM is unsigned in WAV / Win32
                for &b in data {
                    let signed = b as f32 - 128.0;
                    out.push(signed / 128.0);
                }
            }
            _ => {
                out.resize(out.len() + total_samples, 0.0);
            }
        }
    }
}

/// Normalizes channel count to standard 2-channel stereo (interleaved [L, R, L, R]).
/// - Mono (1-ch): duplicated to L and R.
/// - Stereo (2-ch): direct passthrough.
/// - 5.1 Surround (6-ch): ITU-R BS.775 matrix downmixing.
/// - N-channels (N > 2): energy-preserving balanced downmix.
pub fn normalize_channels_to_stereo(input: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels == 0 || input.is_empty() {
        return;
    }

    let frames = input.len() / channels;
    out.reserve(frames * 2);

    match channels {
        1 => {
            // Mono to Stereo duplication
            for &sample in input {
                out.push(sample);
                out.push(sample);
            }
        }
        2 => {
            // Stereo passthrough
            out.extend_from_slice(input);
        }
        6 => {
            // 5.1 Surround: FL, FR, FC, LFE, SL, SR
            // ITU-R BS.775 coefficients: C, SL, SR scaled by 1/sqrt(2) ≈ 0.7071
            let inv_norm = 1.0f32 / (1.0 + 0.7071 + 0.7071);
            for chunk in input.chunks_exact(6) {
                let fl = chunk[0];
                let fr = chunk[1];
                let fc = chunk[2];
                let _lfe = chunk[3];
                let sl = chunk[4];
                let sr = chunk[5];

                let left = (fl + 0.7071 * fc + 0.7071 * sl) * inv_norm;
                let right = (fr + 0.7071 * fc + 0.7071 * sr) * inv_norm;

                out.push(left);
                out.push(right);
            }
        }
        n => {
            // General N-channel downmixing
            let norm = 1.0f32 / (n as f32 / 2.0).sqrt();
            for chunk in input.chunks_exact(n) {
                let mut left_sum = 0.0f32;
                let mut right_sum = 0.0f32;
                for (i, &s) in chunk.iter().enumerate() {
                    if i % 2 == 0 {
                        left_sum += s;
                    } else {
                        right_sum += s;
                    }
                }
                out.push(left_sum * norm);
                out.push(right_sum * norm);
            }
        }
    }
}
