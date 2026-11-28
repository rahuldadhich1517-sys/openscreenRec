use std::f32::consts::PI;

/// Trait for streaming audio resamplers that process variable-sized packets
/// and maintain internal state and phase across packet boundaries.
pub trait AudioResampler: Send {
    /// Resample interleaved audio frames from `input` into `output`.
    /// Returns the number of output samples (not frames) written.
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) -> usize;

    /// Reset internal filter history and phase to initial state.
    fn reset(&mut self);

    /// Input sample rate in Hz.
    fn input_sample_rate(&self) -> u32;

    /// Output sample rate in Hz.
    fn output_sample_rate(&self) -> u32;

    /// Number of channels.
    fn channels(&self) -> usize;
}

/// Passthrough resampler for when input and output sample rates are identical (e.g. 48kHz -> 48kHz).
/// Zero DSP overhead, direct buffer copy.
pub struct PassthroughResampler {
    sample_rate: u32,
    channels: usize,
}

impl PassthroughResampler {
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        Self {
            sample_rate,
            channels,
        }
    }
}

impl AudioResampler for PassthroughResampler {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) -> usize {
        output.extend_from_slice(input);
        input.len()
    }

    fn reset(&mut self) {}

    fn input_sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn output_sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }
}

/// 4-point Catmull-Rom cubic Hermite streaming resampler.
/// Fast, low-latency, smooth C1 continuity across arbitrary packet boundaries.
pub struct StreamingCubicResampler {
    input_rate: u32,
    output_rate: u32,
    channels: usize,
    step: f64,
    /// Fractional phase in input frames [0.0, 1.0)
    phase: f64,
    /// History buffer containing last 3 input frames per channel: [y_{-2}, y_{-1}, y_0]
    history: Vec<f32>,
    has_history: bool,
}

impl StreamingCubicResampler {
    pub fn new(input_rate: u32, output_rate: u32, channels: usize) -> Self {
        assert!(input_rate > 0 && output_rate > 0 && channels > 0);
        let step = input_rate as f64 / output_rate as f64;
        Self {
            input_rate,
            output_rate,
            channels,
            step,
            phase: 0.0,
            history: vec![0.0; channels * 3],
            has_history: false,
        }
    }

    #[inline(always)]
    fn interpolate_cubic(y0: f32, y1: f32, y2: f32, y3: f32, mu: f32) -> f32 {
        let mu2 = mu * mu;
        let a0 = -0.5 * y0 + 1.5 * y1 - 1.5 * y2 + 0.5 * y3;
        let a1 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let a2 = -0.5 * y0 + 0.5 * y2;
        let a3 = y1;
        a0 * mu * mu2 + a1 * mu2 + a2 * mu + a3
    }
}

impl AudioResampler for StreamingCubicResampler {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) -> usize {
        let in_frames = input.len() / self.channels;
        if in_frames == 0 {
            return 0;
        }

        let initial_out_len = output.len();
        let ch = self.channels;

        // Build composite buffer: history (3 frames) + current input
        let comp_len = (3 + in_frames) * ch;
        let mut composite = Vec::with_capacity(comp_len);

        if self.has_history {
            composite.extend_from_slice(&self.history);
        } else {
            // First packet: pad initial 3 frames by repeating the first frame
            for _ in 0..3 {
                composite.extend_from_slice(&input[..ch]);
            }
            self.has_history = true;
        }
        composite.extend_from_slice(input);

        let total_frames = 3 + in_frames;
        let mut curr_frame = 2usize; // points to y1 index relative to composite

        while curr_frame + 2 < total_frames {
            let mu = self.phase as f32;

            for c in 0..ch {
                let y0 = composite[(curr_frame - 1) * ch + c];
                let y1 = composite[curr_frame * ch + c];
                let y2 = composite[(curr_frame + 1) * ch + c];
                let y3 = composite[(curr_frame + 2) * ch + c];

                let sample = Self::interpolate_cubic(y0, y1, y2, y3, mu);
                output.push(sample);
            }

            self.phase += self.step;
            let advance = self.phase.floor() as usize;
            curr_frame += advance;
            self.phase -= advance as f64;
        }

        // Save last 3 frames of composite into history for next packet
        let hist_start = (total_frames - 3) * ch;
        self.history.copy_from_slice(&composite[hist_start..hist_start + 3 * ch]);

        output.len() - initial_out_len
    }

    fn reset(&mut self) {
        self.phase = 0.0;
        self.history.fill(0.0);
        self.has_history = false;
    }

    fn input_sample_rate(&self) -> u32 {
        self.input_rate
    }

    fn output_sample_rate(&self) -> u32 {
        self.output_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }
}

/// 16-point Blackman-Harris windowed sinc polyphase streaming resampler.
/// High stopband rejection (>65 dB), linear phase response, and phase continuity across packets.
pub struct StreamingSincResampler {
    input_rate: u32,
    output_rate: u32,
    channels: usize,
    step: f64,
    phase: f64,
    /// Filter half-width in input samples
    half_width: usize,
    /// History buffer containing previous input samples per channel
    history: Vec<f32>,
    has_history: bool,
    cutoff: f32,
}

impl StreamingSincResampler {
    pub fn new(input_rate: u32, output_rate: u32, channels: usize) -> Self {
        assert!(input_rate > 0 && output_rate > 0 && channels > 0);
        let step = input_rate as f64 / output_rate as f64;
        let half_width = 8; // 16-point sinc kernel
        // Anti-aliasing cutoff for downsampling
        let cutoff = if output_rate < input_rate {
            0.90 * (output_rate as f32 / input_rate as f32)
        } else {
            0.95
        };

        Self {
            input_rate,
            output_rate,
            channels,
            step,
            phase: 0.0,
            half_width,
            history: vec![0.0; channels * half_width * 2],
            has_history: false,
            cutoff,
        }
    }

    #[inline(always)]
    fn sinc(x: f32) -> f32 {
        if x.abs() < 1e-6 {
            1.0
        } else {
            let px = PI * x;
            px.sin() / px
        }
    }

    #[inline(always)]
    fn blackman_harris(x: f32, n: f32) -> f32 {
        // x in [-n, n]
        let a0 = 0.35875;
        let a1 = 0.48829;
        let a2 = 0.14128;
        let a3 = 0.01168;
        let u = (x / n + 1.0) * 0.5; // in [0, 1]
        a0 - a1 * (2.0 * PI * u).cos() + a2 * (4.0 * PI * u).cos() - a3 * (6.0 * PI * u).cos()
    }
}

impl AudioResampler for StreamingSincResampler {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) -> usize {
        let in_frames = input.len() / self.channels;
        if in_frames == 0 {
            return 0;
        }

        let initial_out_len = output.len();
        let ch = self.channels;
        let hw = self.half_width;

        // Composite buffer: history (2 * hw frames) + current input
        let hist_frames = 2 * hw;
        let mut composite = Vec::with_capacity((hist_frames + in_frames) * ch);

        if self.has_history {
            composite.extend_from_slice(&self.history);
        } else {
            for _ in 0..hist_frames {
                composite.extend_from_slice(&input[..ch]);
            }
            self.has_history = true;
        }
        composite.extend_from_slice(input);

        let total_frames = hist_frames + in_frames;
        let mut curr_frame = hw;

        while curr_frame + hw < total_frames {
            let frac = self.phase as f32;

            for c in 0..ch {
                let mut sum = 0.0f32;
                let mut weight_sum = 0.0f32;

                for k in -(hw as isize)..(hw as isize) {
                    let idx = (curr_frame as isize + k) as usize;
                    let x = composite[idx * ch + c];
                    let t = k as f32 - frac;
                    let w = Self::blackman_harris(t, hw as f32);
                    let s = Self::sinc(t * self.cutoff);
                    let weight = w * s;
                    sum += x * weight;
                    weight_sum += weight;
                }

                let sample = if weight_sum.abs() > 1e-6 {
                    sum / weight_sum
                } else {
                    sum
                };
                output.push(sample);
            }

            self.phase += self.step;
            let advance = self.phase.floor() as usize;
            curr_frame += advance;
            self.phase -= advance as f64;
        }

        // Save last hist_frames into history
        let hist_start = (total_frames - hist_frames) * ch;
        self.history.copy_from_slice(&composite[hist_start..hist_start + hist_frames * ch]);

        output.len() - initial_out_len
    }

    fn reset(&mut self) {
        self.phase = 0.0;
        self.history.fill(0.0);
        self.has_history = false;
    }

    fn input_sample_rate(&self) -> u32 {
        self.input_rate
    }

    fn output_sample_rate(&self) -> u32 {
        self.output_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }
}

/// Factory function to create an optimal resampler based on input and target sample rates.
pub fn create_resampler(
    input_rate: u32,
    output_rate: u32,
    channels: usize,
    high_quality: bool,
) -> Box<dyn AudioResampler> {
    if input_rate == output_rate {
        Box::new(PassthroughResampler::new(input_rate, channels))
    } else if high_quality {
        Box::new(StreamingSincResampler::new(input_rate, output_rate, channels))
    } else {
        Box::new(StreamingCubicResampler::new(input_rate, output_rate, channels))
    }
}
