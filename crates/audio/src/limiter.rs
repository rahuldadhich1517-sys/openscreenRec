/// Soft-knee limiter with envelope follower and hyperbolic tangent saturation curve.
/// Guarantees output remains strictly in [-1.0, 1.0] with zero harsh digital clipping.
pub struct SoftLimiter {
    sample_rate: f32,
    threshold: f32,
    envelope: f32,
    attack_coeff: f32,
    release_coeff: f32,
}

impl SoftLimiter {
    pub fn new(sample_rate: u32, threshold_db: f32) -> Self {
        let sr = sample_rate as f32;
        // Threshold in linear amplitude, default -1.0 dBFS ≈ 0.891
        let threshold = 10.0f32.powf(threshold_db / 20.0).clamp(0.5, 0.99);

        // 1.5ms attack, 60ms release
        let attack_time = 0.0015;
        let release_time = 0.060;

        let attack_coeff = (-1.0 / (attack_time * sr)).exp();
        let release_coeff = (-1.0 / (release_time * sr)).exp();

        Self {
            sample_rate: sr,
            threshold,
            envelope: 0.0,
            attack_coeff,
            release_coeff,
        }
    }

    /// Process a stereo frame [L, R] in-place with soft-limiting.
    #[inline]
    pub fn process_frame(&mut self, left: &mut f32, right: &mut f32) {
        let peak = left.abs().max(right.abs());

        // Update envelope follower
        if peak > self.envelope {
            self.envelope = self.attack_coeff * self.envelope + (1.0 - self.attack_coeff) * peak;
        } else {
            self.envelope = self.release_coeff * self.envelope + (1.0 - self.release_coeff) * peak;
        }

        // Gain reduction if envelope exceeds threshold
        let gain = if self.envelope > self.threshold {
            let excess = self.envelope - self.threshold;
            let comp = self.threshold + (1.0 - self.threshold) * (excess / (1.0 - self.threshold)).tanh();
            (comp / self.envelope).min(1.0)
        } else {
            1.0
        };

        *left *= gain;
        *right *= gain;

        // Final safety soft-saturation knee to guarantee |sample| <= 1.0 under all transients
        *left = Self::soft_saturate(*left, self.threshold);
        *right = Self::soft_saturate(*right, self.threshold);
    }

    /// Process a slice of interleaved stereo samples in-place.
    pub fn process_interleaved(&mut self, buffer: &mut [f32]) {
        for chunk in buffer.chunks_exact_mut(2) {
            let (first, second) = chunk.split_at_mut(1);
            self.process_frame(&mut first[0], &mut second[0]);
        }
    }

    #[inline(always)]
    fn soft_saturate(x: f32, t: f32) -> f32 {
        let abs_x = x.abs();
        if abs_x <= t {
            x
        } else {
            let sign = if x < 0.0 { -1.0 } else { 1.0 };
            let headroom = 1.0 - t;
            let excess = (abs_x - t) / headroom;
            sign * (t + headroom * excess.tanh())
        }
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }
}

impl Default for SoftLimiter {
    fn default() -> Self {
        Self::new(48000, -1.0)
    }
}
