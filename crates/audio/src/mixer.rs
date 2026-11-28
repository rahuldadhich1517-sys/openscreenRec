use crate::limiter::SoftLimiter;
use crate::pipeline::{NormalizedAudioChunk, TARGET_CHANNELS, TARGET_SAMPLE_RATE};
use crossbeam_channel::{bounded, Receiver, Sender, TryRecvError};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct MixedAudioChunk {
    pub samples: Vec<f32>,
    pub frame_count: usize,
    pub timeline_frame: u64,
    pub timestamp_100ns: i64,
    pub peak_level: f32,
    pub rms_level: f32,
}

#[derive(Debug, Clone)]
pub struct MixerStats {
    pub total_mixed_frames: u64,
    pub total_mic_frames: u64,
    pub total_sys_frames: u64,
    pub peak_amplitude: f32,
    pub limiter_engagements: u64,
    pub underruns: u64,
}

/// Dynamic controls for the real-time audio mixer.
/// Thread-safe lock-free updates via atomic primitives.
pub struct MixerControls {
    mic_gain_bits: AtomicU32,
    sys_gain_bits: AtomicU32,
    master_gain_bits: AtomicU32,
    mic_muted: AtomicBool,
    sys_muted: AtomicBool,
}

impl MixerControls {
    pub fn new() -> Self {
        Self {
            mic_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            sys_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            master_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            mic_muted: AtomicBool::new(false),
            sys_muted: AtomicBool::new(false),
        }
    }

    pub fn set_mic_gain(&self, gain: f32) {
        self.mic_gain_bits
            .store(gain.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get_mic_gain(&self) -> f32 {
        f32::from_bits(self.mic_gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_sys_gain(&self, gain: f32) {
        self.sys_gain_bits
            .store(gain.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get_sys_gain(&self) -> f32 {
        f32::from_bits(self.sys_gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_master_gain(&self, gain: f32) {
        self.master_gain_bits
            .store(gain.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get_master_gain(&self) -> f32 {
        f32::from_bits(self.master_gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_mic_muted(&self) -> bool {
        self.mic_muted.load(Ordering::Relaxed)
    }

    pub fn set_sys_muted(&self, muted: bool) {
        self.sys_muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_sys_muted(&self) -> bool {
        self.sys_muted.load(Ordering::Relaxed)
    }
}

pub struct AudioMixer {
    controls: Arc<MixerControls>,
    output_rx: Receiver<MixedAudioChunk>,
    stop_signal: Arc<AtomicBool>,
    worker_handle: Option<JoinHandle<MixerStats>>,
}

impl AudioMixer {
    pub fn start(
        mic_rx: Receiver<NormalizedAudioChunk>,
        sys_rx: Receiver<NormalizedAudioChunk>,
        recording_start_qpc_100ns: i64,
        output_capacity: usize,
    ) -> Self {
        Self::start_with_pause(
            mic_rx,
            sys_rx,
            recording_start_qpc_100ns,
            output_capacity,
            None,
            None,
        )
    }

    pub fn start_with_pause(
        mic_rx: Receiver<NormalizedAudioChunk>,
        sys_rx: Receiver<NormalizedAudioChunk>,
        recording_start_qpc_100ns: i64,
        output_capacity: usize,
        pause_flag: Option<Arc<AtomicBool>>,
        total_paused_100ns: Option<Arc<AtomicI64>>,
    ) -> Self {
        let controls = Arc::new(MixerControls::new());
        let controls_clone = Arc::clone(&controls);
        let stop_signal = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_signal);

        let (output_tx, output_rx) = bounded(output_capacity.max(64));

        let worker_handle = thread::Builder::new()
            .name("screenrec-audio-mixer".to_string())
            .spawn(move || {
                run_mixer_worker(
                    mic_rx,
                    sys_rx,
                    output_tx,
                    controls_clone,
                    recording_start_qpc_100ns,
                    stop_clone,
                    pause_flag,
                    total_paused_100ns,
                )
            })
            .expect("Failed to spawn audio mixer worker");

        Self {
            controls,
            output_rx,
            stop_signal,
            worker_handle: Some(worker_handle),
        }
    }

    pub fn controls(&self) -> &Arc<MixerControls> {
        &self.controls
    }

    pub fn output_receiver(&self) -> &Receiver<MixedAudioChunk> {
        &self.output_rx
    }

    pub fn stop(&mut self) -> MixerStats {
        self.stop_signal.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker_handle.take() {
            handle.join().unwrap_or(MixerStats {
                total_mixed_frames: 0,
                total_mic_frames: 0,
                total_sys_frames: 0,
                peak_amplitude: 0.0,
                limiter_engagements: 0,
                underruns: 0,
            })
        } else {
            MixerStats {
                total_mixed_frames: 0,
                total_mic_frames: 0,
                total_sys_frames: 0,
                peak_amplitude: 0.0,
                limiter_engagements: 0,
                underruns: 0,
            }
        }
    }
}

impl Drop for AudioMixer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_mixer_worker(
    mic_rx: Receiver<NormalizedAudioChunk>,
    sys_rx: Receiver<NormalizedAudioChunk>,
    output_tx: Sender<MixedAudioChunk>,
    controls: Arc<MixerControls>,
    recording_start_qpc_100ns: i64,
    stop_signal: Arc<AtomicBool>,
    pause_flag: Option<Arc<AtomicBool>>,
    total_paused_100ns: Option<Arc<AtomicI64>>,
) -> MixerStats {
    let mut stats = MixerStats {
        total_mixed_frames: 0,
        total_mic_frames: 0,
        total_sys_frames: 0,
        peak_amplitude: 0.0,
        limiter_engagements: 0,
        underruns: 0,
    };

    let mut limiter = SoftLimiter::new(TARGET_SAMPLE_RATE, -1.0);

    // Sliding ring queues for samples aligned by absolute timeline frame
    let mut mic_buffer: VecDeque<f32> = VecDeque::with_capacity(TARGET_SAMPLE_RATE as usize);
    let mut sys_buffer: VecDeque<f32> = VecDeque::with_capacity(TARGET_SAMPLE_RATE as usize);

    let mut master_timeline_pos = 0u64;

    // Output block size: 480 frames = 10 ms at 48 kHz
    let block_size = 480usize;

    while !stop_signal.load(Ordering::Relaxed) {
        // If recording is currently paused, do not advance master_timeline_pos or synthesize silence
        if let Some(ref pf) = pause_flag {
            if pf.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
        }
        // Drain incoming mic packets
        loop {
            match mic_rx.try_recv() {
                Ok(chunk) => {
                    stats.total_mic_frames += chunk.frame_count as u64;
                    // If chunk has frames before master_timeline_pos, skip already-mixed frames
                    if chunk.timeline_frame_start < master_timeline_pos {
                        let already_mixed = (master_timeline_pos - chunk.timeline_frame_start) as usize;
                        let skip_samples = (already_mixed * TARGET_CHANNELS).min(chunk.samples.len());
                        mic_buffer.extend(chunk.samples[skip_samples..].iter().copied());
                    } else if chunk.timeline_frame_start > master_timeline_pos + (mic_buffer.len() / TARGET_CHANNELS) as u64 {
                        let gap = (chunk.timeline_frame_start - (master_timeline_pos + (mic_buffer.len() / TARGET_CHANNELS) as u64)) as usize;
                        mic_buffer.extend(std::iter::repeat(0.0).take(gap * TARGET_CHANNELS));
                        mic_buffer.extend(chunk.samples);
                    } else {
                        mic_buffer.extend(chunk.samples);
                    }
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }

        // Drain incoming system audio packets
        loop {
            match sys_rx.try_recv() {
                Ok(chunk) => {
                    stats.total_sys_frames += chunk.frame_count as u64;
                    // If chunk has frames before master_timeline_pos, skip already-mixed frames
                    if chunk.timeline_frame_start < master_timeline_pos {
                        let already_mixed = (master_timeline_pos - chunk.timeline_frame_start) as usize;
                        let skip_samples = (already_mixed * TARGET_CHANNELS).min(chunk.samples.len());
                        sys_buffer.extend(chunk.samples[skip_samples..].iter().copied());
                    } else if chunk.timeline_frame_start > master_timeline_pos + (sys_buffer.len() / TARGET_CHANNELS) as u64 {
                        let gap = (chunk.timeline_frame_start - (master_timeline_pos + (sys_buffer.len() / TARGET_CHANNELS) as u64)) as usize;
                        sys_buffer.extend(std::iter::repeat(0.0).take(gap * TARGET_CHANNELS));
                        sys_buffer.extend(chunk.samples);
                    } else {
                        sys_buffer.extend(chunk.samples);
                    }
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }

        // Check how many frames we can mix
        let mic_avail = mic_buffer.len() / TARGET_CHANNELS;
        let sys_avail = sys_buffer.len() / TARGET_CHANNELS;
        let avail_frames = mic_avail.max(sys_avail);

        if avail_frames >= block_size {
            let frames_to_mix = block_size;
            let mut mixed_samples = Vec::with_capacity(frames_to_mix * TARGET_CHANNELS);

            let mic_gain = if controls.is_mic_muted() {
                0.0
            } else {
                controls.get_mic_gain()
            };
            let sys_gain = if controls.is_sys_muted() {
                0.0
            } else {
                controls.get_sys_gain()
            };
            let master_gain = controls.get_master_gain();

            let mut block_peak = 0.0f32;
            let mut block_sum_sq = 0.0f32;

            for _ in 0..frames_to_mix {
                let mic_l = mic_buffer.pop_front().unwrap_or(0.0) * mic_gain;
                let mic_r = mic_buffer.pop_front().unwrap_or(0.0) * mic_gain;

                let sys_l = sys_buffer.pop_front().unwrap_or(0.0) * sys_gain;
                let sys_r = sys_buffer.pop_front().unwrap_or(0.0) * sys_gain;

                let mut out_l = (mic_l + sys_l) * master_gain;
                let mut out_r = (mic_r + sys_r) * master_gain;

                if out_l.abs() > 0.891 || out_r.abs() > 0.891 {
                    stats.limiter_engagements += 1;
                }

                limiter.process_frame(&mut out_l, &mut out_r);

                let p = out_l.abs().max(out_r.abs());
                if p > block_peak {
                    block_peak = p;
                }
                block_sum_sq += out_l * out_l + out_r * out_r;

                mixed_samples.push(out_l);
                mixed_samples.push(out_r);
            }

            if block_peak > stats.peak_amplitude {
                stats.peak_amplitude = block_peak;
            }

            let rms = (block_sum_sq / (frames_to_mix * TARGET_CHANNELS) as f32).sqrt();

            let timestamp_100ns = recording_start_qpc_100ns
                + ((master_timeline_pos as u128 * 10_000_000) / TARGET_SAMPLE_RATE as u128) as i64;

            let chunk = MixedAudioChunk {
                samples: mixed_samples,
                frame_count: frames_to_mix,
                timeline_frame: master_timeline_pos,
                timestamp_100ns,
                peak_level: block_peak,
                rms_level: rms,
            };

            master_timeline_pos += frames_to_mix as u64;
            stats.total_mixed_frames += frames_to_mix as u64;

            let _ = output_tx.send_timeout(chunk, Duration::from_millis(100));
        } else {
            // Check if timeline is falling behind wall clock (e.g. device disconnected or silent loopback)
            let mut raw_qpc: i64 = 0;
            let mut qpf: i64 = 0;
            unsafe {
                let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut raw_qpc);
                let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut qpf);
            }
            if qpf > 0 {
                let now_qpc_100ns = (raw_qpc as i128 * 10_000_000 / qpf as i128) as i64;
                let paused_100ns = total_paused_100ns.as_ref().map(|p| p.load(Ordering::Relaxed)).unwrap_or(0);
                let active_now_100ns = now_qpc_100ns.saturating_sub(paused_100ns);
                let elapsed_100ns = active_now_100ns.saturating_sub(recording_start_qpc_100ns);
                let expected_timeline_frame = ((elapsed_100ns.max(0) as u128 * TARGET_SAMPLE_RATE as u128) / 10_000_000) as u64;

                // If hardware is lagging behind real time by more than 2 blocks (20ms) and no buffers are available:
                if expected_timeline_frame > master_timeline_pos + (block_size as u64 * 2) {
                    // Synthesize silence block to preserve A/V synchrony during device disconnection or loopback silence
                    let frames_to_mix = block_size;
                    let silence_samples = vec![0.0f32; frames_to_mix * TARGET_CHANNELS];
                    let timestamp_100ns = recording_start_qpc_100ns
                        + ((master_timeline_pos as u128 * 10_000_000) / TARGET_SAMPLE_RATE as u128) as i64;

                    let chunk = MixedAudioChunk {
                        samples: silence_samples,
                        frame_count: frames_to_mix,
                        timeline_frame: master_timeline_pos,
                        timestamp_100ns,
                        peak_level: 0.0,
                        rms_level: 0.0,
                    };

                    master_timeline_pos += frames_to_mix as u64;
                    stats.total_mixed_frames += frames_to_mix as u64;
                    stats.underruns += 1;

                    let _ = output_tx.send_timeout(chunk, Duration::from_millis(50));
                    continue;
                }
            }

            // Sleep briefly to yield CPU when waiting for next audio buffers
            thread::sleep(Duration::from_millis(2));
        }
    }

    // Drain any remaining packets from incoming channels on shutdown
    while let Ok(chunk) = mic_rx.try_recv() {
        stats.total_mic_frames += chunk.frame_count as u64;
        if chunk.timeline_frame_start < master_timeline_pos {
            let already_mixed = (master_timeline_pos - chunk.timeline_frame_start) as usize;
            let skip_samples = (already_mixed * TARGET_CHANNELS).min(chunk.samples.len());
            mic_buffer.extend(chunk.samples[skip_samples..].iter().copied());
        } else if chunk.timeline_frame_start > master_timeline_pos + (mic_buffer.len() / TARGET_CHANNELS) as u64 {
            let gap = (chunk.timeline_frame_start - (master_timeline_pos + (mic_buffer.len() / TARGET_CHANNELS) as u64)) as usize;
            mic_buffer.extend(std::iter::repeat(0.0).take(gap * TARGET_CHANNELS));
            mic_buffer.extend(chunk.samples);
        } else {
            mic_buffer.extend(chunk.samples);
        }
    }

    while let Ok(chunk) = sys_rx.try_recv() {
        stats.total_sys_frames += chunk.frame_count as u64;
        if chunk.timeline_frame_start < master_timeline_pos {
            let already_mixed = (master_timeline_pos - chunk.timeline_frame_start) as usize;
            let skip_samples = (already_mixed * TARGET_CHANNELS).min(chunk.samples.len());
            sys_buffer.extend(chunk.samples[skip_samples..].iter().copied());
        } else if chunk.timeline_frame_start > master_timeline_pos + (sys_buffer.len() / TARGET_CHANNELS) as u64 {
            let gap = (chunk.timeline_frame_start - (master_timeline_pos + (sys_buffer.len() / TARGET_CHANNELS) as u64)) as usize;
            sys_buffer.extend(std::iter::repeat(0.0).take(gap * TARGET_CHANNELS));
            sys_buffer.extend(chunk.samples);
        } else {
            sys_buffer.extend(chunk.samples);
        }
    }

    // Flush any remaining samples on shutdown
    while !mic_buffer.is_empty() || !sys_buffer.is_empty() {
        let frames_left = (mic_buffer.len() / TARGET_CHANNELS).max(sys_buffer.len() / TARGET_CHANNELS);
        if frames_left == 0 {
            break;
        }
        let chunk_frames = frames_left.min(block_size);
        let mut mixed_samples = Vec::with_capacity(chunk_frames * TARGET_CHANNELS);

        let mic_gain = if controls.is_mic_muted() { 0.0 } else { controls.get_mic_gain() };
        let sys_gain = if controls.is_sys_muted() { 0.0 } else { controls.get_sys_gain() };
        let master_gain = controls.get_master_gain();

        let mut block_peak = 0.0f32;
        let mut block_sum_sq = 0.0f32;

        for _ in 0..chunk_frames {
            let mic_l = mic_buffer.pop_front().unwrap_or(0.0) * mic_gain;
            let mic_r = mic_buffer.pop_front().unwrap_or(0.0) * mic_gain;
            let sys_l = sys_buffer.pop_front().unwrap_or(0.0) * sys_gain;
            let sys_r = sys_buffer.pop_front().unwrap_or(0.0) * sys_gain;

            let mut out_l = (mic_l + sys_l) * master_gain;
            let mut out_r = (mic_r + sys_r) * master_gain;

            limiter.process_frame(&mut out_l, &mut out_r);

            let p = out_l.abs().max(out_r.abs());
            if p > block_peak { block_peak = p; }
            block_sum_sq += out_l * out_l + out_r * out_r;

            mixed_samples.push(out_l);
            mixed_samples.push(out_r);
        }

        let rms = (block_sum_sq / (chunk_frames * TARGET_CHANNELS) as f32).sqrt();
        let timestamp_100ns = recording_start_qpc_100ns
            + ((master_timeline_pos as u128 * 10_000_000) / TARGET_SAMPLE_RATE as u128) as i64;

        let chunk = MixedAudioChunk {
            samples: mixed_samples,
            frame_count: chunk_frames,
            timeline_frame: master_timeline_pos,
            timestamp_100ns,
            peak_level: block_peak,
            rms_level: rms,
        };

        master_timeline_pos += chunk_frames as u64;
        stats.total_mixed_frames += chunk_frames as u64;
        let _ = output_tx.send_timeout(chunk, Duration::from_millis(100));
    }

    stats
}
