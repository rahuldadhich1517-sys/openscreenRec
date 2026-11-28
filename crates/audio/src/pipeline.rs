use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use crate::format_conv::{decode_samples, normalize_channels_to_stereo};
use crate::resampler::{create_resampler, AudioResampler};
use crate::types::*;

pub const TARGET_SAMPLE_RATE: u32 = 48000;
pub const TARGET_CHANNELS: usize = 2;

/// A normalized audio chunk ready for mixing.
/// Format: 48,000 Hz, 2-channel stereo, interleaved 32-bit float [-1.0, 1.0].
#[derive(Debug, Clone)]
pub struct NormalizedAudioChunk {
    pub samples: Vec<f32>,
    pub frame_count: usize,
    /// Absolute position on master 48 kHz timeline (in audio frames)
    pub timeline_frame_start: u64,
    pub timestamp_100ns: i64,
    pub device_type: AudioDeviceType,
    pub is_discontinuity: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StreamPipelineStats {
    pub input_packets: u64,
    pub input_frames: u64,
    pub output_frames: u64,
    pub lead_in_silence_frames: u64,
    pub gap_silence_frames: u64,
    pub discontinuities: u64,
}

/// Pipeline that ingests raw WASAPI `AudioPacket`s from a single source,
/// decodes format, normalizes channels to stereo, streams through a 48 kHz resampler,
/// and aligns onto the common QPC timeline.
pub struct AudioStreamPipeline {
    device_type: AudioDeviceType,
    source_format: AudioFormat,
    resampler: Box<dyn AudioResampler>,
    recording_start_qpc_100ns: i64,
    total_emitted_frames: u64,
    has_received_first_packet: bool,
    prev_dev_pos: Option<u64>,
    prev_frames: u32,
    stats: StreamPipelineStats,
    pause_flag: Option<Arc<AtomicBool>>,
    total_paused_100ns: Option<Arc<AtomicI64>>,
    // Reusable scratch vectors to eliminate allocations in the real-time path
    decode_scratch: Vec<f32>,
    channel_scratch: Vec<f32>,
    resample_scratch: Vec<f32>,
}

impl AudioStreamPipeline {
    pub fn new(
        device_type: AudioDeviceType,
        source_format: AudioFormat,
        recording_start_qpc_100ns: i64,
        high_quality_resampling: bool,
    ) -> Self {
        Self::new_with_pause(
            device_type,
            source_format,
            recording_start_qpc_100ns,
            high_quality_resampling,
            None,
            None,
        )
    }

    pub fn new_with_pause(
        device_type: AudioDeviceType,
        source_format: AudioFormat,
        recording_start_qpc_100ns: i64,
        high_quality_resampling: bool,
        pause_flag: Option<Arc<AtomicBool>>,
        total_paused_100ns: Option<Arc<AtomicI64>>,
    ) -> Self {
        let resampler = create_resampler(
            source_format.sample_rate,
            TARGET_SAMPLE_RATE,
            TARGET_CHANNELS,
            high_quality_resampling,
        );

        Self {
            device_type,
            source_format,
            resampler,
            recording_start_qpc_100ns,
            total_emitted_frames: 0,
            has_received_first_packet: false,
            prev_dev_pos: None,
            prev_frames: 0,
            stats: StreamPipelineStats::default(),
            pause_flag,
            total_paused_100ns,
            decode_scratch: Vec::with_capacity(4096),
            channel_scratch: Vec::with_capacity(4096),
            resample_scratch: Vec::with_capacity(4096),
        }
    }

    /// Process one incoming AudioPacket, emitting a NormalizedAudioChunk.
    pub fn process_packet(&mut self, packet: &AudioPacket) -> Option<NormalizedAudioChunk> {
        // Discard packets captured during paused state and reset device position tracking
        if let Some(ref pf) = self.pause_flag {
            if pf.load(Ordering::Relaxed) {
                self.prev_dev_pos = None;
                return None;
            }
        }

        self.stats.input_packets += 1;
        self.stats.input_frames += packet.frame_count as u64;

        if packet.flags.is_data_discontinuity {
            self.stats.discontinuities += 1;
        }

        // 1. Decode raw bytes to f32
        self.decode_scratch.clear();
        if packet.flags.is_silent {
            let total_samples = packet.frame_count as usize * packet.format.channels as usize;
            self.decode_scratch.resize(total_samples, 0.0);
        } else {
            decode_samples(&packet.data, &packet.format, &mut self.decode_scratch);
        }

        // 2. Channel normalization to stereo (2-ch)
        self.channel_scratch.clear();
        normalize_channels_to_stereo(
            &self.decode_scratch,
            packet.format.channels as usize,
            &mut self.channel_scratch,
        );

        // 3. Streaming resampling to 48,000 Hz
        self.resample_scratch.clear();
        self.resampler
            .process(&self.channel_scratch, &mut self.resample_scratch);

        let resampled_frames = self.resample_scratch.len() / TARGET_CHANNELS;
        if resampled_frames == 0 {
            return None;
        }

        // 4. QPC Timeline Alignment with Pause Compensation
        let paused_100ns = self
            .total_paused_100ns
            .as_ref()
            .map(|p| p.load(Ordering::Relaxed))
            .unwrap_or(0);
        let effective_qpc = packet.timestamp.qpc_100ns.saturating_sub(paused_100ns);

        let expected_timeline_frame = if effective_qpc > self.recording_start_qpc_100ns {
            let elapsed_100ns = effective_qpc - self.recording_start_qpc_100ns;
            ((elapsed_100ns as u128 * TARGET_SAMPLE_RATE as u128) / 10_000_000) as u64
        } else {
            0
        };

        // Track hardware device_position continuity
        let mut hardware_gap_48k = 0u64;
        if let Some(prev) = self.prev_dev_pos {
            let expected = prev + self.prev_frames as u64;
            if packet.timestamp.device_position > expected {
                let dropped_source_frames = packet.timestamp.device_position - expected;
                hardware_gap_48k = ((dropped_source_frames as u128 * TARGET_SAMPLE_RATE as u128)
                    / self.source_format.sample_rate as u128) as u64;
            }
        }
        self.prev_dev_pos = Some(packet.timestamp.device_position);
        self.prev_frames = packet.frame_count;

        let mut output_samples = Vec::new();
        let chunk_start_frame;

        if !self.has_received_first_packet {
            self.has_received_first_packet = true;
            let lead_in_frames = expected_timeline_frame;
            chunk_start_frame = 0;

            // If audio started after recording anchor, pad initial lead-in silence
            if lead_in_frames > 0 {
                let silence_samples = (lead_in_frames as usize) * TARGET_CHANNELS;
                output_samples.resize(silence_samples, 0.0);
                self.stats.lead_in_silence_frames += lead_in_frames;
                self.total_emitted_frames += lead_in_frames;
            }
        } else {
            chunk_start_frame = self.total_emitted_frames;

            // If driver dropped frames between packets, pad silence immediately to restore 1:1 timeline alignment
            if hardware_gap_48k > 0 {
                let silence_samples = (hardware_gap_48k as usize) * TARGET_CHANNELS;
                output_samples.resize(silence_samples, 0.0);
                self.stats.gap_silence_frames += hardware_gap_48k;
                self.total_emitted_frames += hardware_gap_48k;
            } else {
                // Check for missing audio intervals / gaps (> 10ms = 480 frames)
                let gap = expected_timeline_frame as i64 - self.total_emitted_frames as i64;
                if gap > 480 || (packet.flags.is_data_discontinuity && gap > 0) {
                    let gap_frames = gap as u64;
                    let silence_samples = (gap_frames as usize) * TARGET_CHANNELS;
                    output_samples.resize(silence_samples, 0.0);
                    self.stats.gap_silence_frames += gap_frames;
                    self.total_emitted_frames += gap_frames;
                }
            }
        }

        output_samples.extend_from_slice(&self.resample_scratch);
        let total_frames = output_samples.len() / TARGET_CHANNELS;
        self.total_emitted_frames += resampled_frames as u64;
        self.stats.output_frames += total_frames as u64;

        Some(NormalizedAudioChunk {
            samples: output_samples,
            frame_count: total_frames,
            timeline_frame_start: chunk_start_frame,
            timestamp_100ns: effective_qpc,
            device_type: self.device_type,
            is_discontinuity: packet.flags.is_data_discontinuity,
        })
    }

    pub fn stats(&self) -> &StreamPipelineStats {
        &self.stats
    }

    pub fn source_format(&self) -> &AudioFormat {
        &self.source_format
    }

    pub fn total_emitted_frames(&self) -> u64 {
        self.total_emitted_frames
    }
}
