use std::path::Path;
use screenrec_core::error::{AppError, AppResult};
use windows::core::*;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;

use crate::mf::MediaFoundationContext;

#[inline]
fn pack_u32_pair(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

#[derive(Debug, Clone, Copy)]
pub struct VideoEncoderConfig {
    pub width: u32,
    pub height: u32,
    pub in_width: Option<u32>,
    pub in_height: Option<u32>,
    pub fps: u32,
    pub bitrate: u32,
    pub hardware_transforms: bool,
}

impl Default for VideoEncoderConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 8_000_000, // 8 Mbps
            hardware_transforms: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AudioEncoderConfig {
    pub sample_rate: u32,
    pub channels: u32,
    pub bitrate: u32,
    pub bits_per_sample: u32,
}

impl Default for AudioEncoderConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            bitrate: 192_000, // 192 kbps AAC
            bits_per_sample: 16,
        }
    }
}

/// Accumulator that buffers continuous normalized f32 samples (or raw 16-bit PCM
/// samples), converts as needed to 16-bit signed integer PCM, and emits fixed
/// 1024-frame AAC blocks.
pub struct AudioBlockAccumulator {
    buffer: Vec<i16>,
    samples_per_frame: usize,
    frames_per_block: usize,
    total_frames_written: u64,
    valid_pcm_frames: u64,
    padded_frames: u64,
    sample_rate: u32,
}

impl AudioBlockAccumulator {
    pub fn new(channels: u32, sample_rate: u32) -> Self {
        Self {
            buffer: Vec::with_capacity(1024 * channels as usize * 4),
            samples_per_frame: channels as usize,
            frames_per_block: 1024,
            total_frames_written: 0,
            valid_pcm_frames: 0,
            padded_frames: 0,
            sample_rate,
        }
    }

    /// Push f32 samples and invoke `on_block` for every full 1024-frame block ready.
    pub fn push_f32_samples<F>(&mut self, samples: &[f32], on_block: F) -> AppResult<()>
    where
        F: FnMut(&[u8], i64, i64) -> AppResult<()>,
    {
        let frame_count = (samples.len() / self.samples_per_frame) as u64;
        self.valid_pcm_frames += frame_count;

        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            let s_i16 = (clamped * 32767.0).round() as i16;
            self.buffer.push(s_i16);
        }

        self.emit_ready_blocks(on_block)
    }

    /// Push 16-bit signed PCM samples (interleaved) and invoke `on_block` for every full
    /// 1024-frame block ready (used by offline export decoding `MFAudioFormat_PCM`).
    pub fn push_i16_samples<F>(&mut self, samples: &[i16], on_block: F) -> AppResult<()>
    where
        F: FnMut(&[u8], i64, i64) -> AppResult<()>,
    {
        let frame_count = (samples.len() / self.samples_per_frame) as u64;
        self.valid_pcm_frames += frame_count;
        self.buffer.extend_from_slice(samples);
        self.emit_ready_blocks(on_block)
    }

    fn emit_ready_blocks<F>(&mut self, mut on_block: F) -> AppResult<()>
    where
        F: FnMut(&[u8], i64, i64) -> AppResult<()>,
    {
        let block_samples = self.frames_per_block * self.samples_per_frame;
        while self.buffer.len() >= block_samples {
            let block: Vec<i16> = self.buffer.drain(0..block_samples).collect();
            let byte_len = block.len() * std::mem::size_of::<i16>();
            let bytes = unsafe {
                std::slice::from_raw_parts(block.as_ptr() as *const u8, byte_len)
            };

            let pts_100ns = ((self.total_frames_written as u128 * 10_000_000u128) / (self.sample_rate as u128)) as i64;
            let next_pts_100ns = (((self.total_frames_written + self.frames_per_block as u64) as u128 * 10_000_000u128) / (self.sample_rate as u128)) as i64;
            let duration_100ns = next_pts_100ns - pts_100ns;

            on_block(bytes, pts_100ns, duration_100ns)?;
            self.total_frames_written += self.frames_per_block as u64;
        }

        Ok(())
    }

    /// Flush remaining samples, padding to a full 1024-frame block with silence
    pub fn finalize<F>(&mut self, mut on_block: F) -> AppResult<()>
    where
        F: FnMut(&[u8], i64, i64) -> AppResult<()>,
    {
        let block_samples = self.frames_per_block * self.samples_per_frame;
        if !self.buffer.is_empty() {
            let unpadded_frames = self.buffer.len() / self.samples_per_frame;
            let pad_frames = self.frames_per_block.saturating_sub(unpadded_frames);
            self.padded_frames += pad_frames as u64;

            self.buffer.resize(block_samples, 0i16);
            let byte_len = self.buffer.len() * std::mem::size_of::<i16>();
            let bytes = unsafe {
                std::slice::from_raw_parts(self.buffer.as_ptr() as *const u8, byte_len)
            };

            let pts_100ns = ((self.total_frames_written as u128 * 10_000_000u128) / (self.sample_rate as u128)) as i64;
            let next_pts_100ns = (((self.total_frames_written + self.frames_per_block as u64) as u128 * 10_000_000u128) / (self.sample_rate as u128)) as i64;
            let duration_100ns = next_pts_100ns - pts_100ns;

            on_block(bytes, pts_100ns, duration_100ns)?;
            self.total_frames_written += self.frames_per_block as u64;
            self.buffer.clear();
        }

        Ok(())
    }

    pub fn total_frames_written(&self) -> u64 {
        self.total_frames_written
    }

    pub fn valid_pcm_frames(&self) -> u64 {
        self.valid_pcm_frames
    }

    pub fn padded_frames(&self) -> u64 {
        self.padded_frames
    }

    pub fn buffered_frames(&self) -> usize {
        self.buffer.len() / self.samples_per_frame
    }

    /// Trim buffered audio samples so the total frames (written + buffered) do not exceed max_frames.
    /// If total_frames_written already exceeds or equals max_frames, any pending buffer is cleared.
    pub fn trim_to_max_frames(&mut self, max_frames: u64) {
        if self.total_frames_written >= max_frames {
            let discarded_frames = (self.buffer.len() / self.samples_per_frame) as u64;
            self.valid_pcm_frames = self.valid_pcm_frames.saturating_sub(discarded_frames);
            self.buffer.clear();
        } else {
            let max_buffered = (max_frames - self.total_frames_written) as usize;
            let max_samples = max_buffered * self.samples_per_frame;
            if self.buffer.len() > max_samples {
                let discarded_samples = self.buffer.len() - max_samples;
                let discarded_frames = (discarded_samples / self.samples_per_frame) as u64;
                self.valid_pcm_frames = self.valid_pcm_frames.saturating_sub(discarded_frames);
                self.buffer.truncate(max_samples);
            }
        }
    }
}

pub struct Mp4VideoEncoder {
    _mf_ctx: MediaFoundationContext,
    sink_writer: IMFSinkWriter,
    video_stream_index: u32,
    audio_stream_index: Option<u32>,
    audio_accumulator: Option<AudioBlockAccumulator>,
    _dxgi_manager: Option<IMFDXGIDeviceManager>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frame_duration_100ns: i64,
    is_finalized: bool,
    frame_count: u64,
    audio_sample_count: u64,
    audio_valid_pcm_frames: u64,
    audio_padded_frames: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTransformRecord {
    pub stream_index: u32,
    pub stream_kind: String,
    pub transform_index: u32,
    pub category: String,
    pub clsid: Option<String>,
    pub friendly_name: Option<String>,
    pub hardware_url: Option<String>,
    /// True only when `MFT_ENUM_HARDWARE_URL_Attribute` is present and non-empty.
    pub hardware_mft_confirmed: bool,
    /// Value of `MF_SA_D3D11_AWARE` only (never falls back to `MF_SA_D3D_AWARE`).
    /// `Some(true)` indicates D3D11 interface support, not proof of hardware decoding or DXVA execution.
    pub d3d11_aware: Option<bool>,
    /// Value of `MF_SA_D3D_AWARE` (legacy D3D9 DXVA awareness) only.
    /// `Some(true)` indicates D3D9 interface support, not proof of hardware decoding or DXVA execution.
    pub dxva_d3d9_aware: Option<bool>,
    pub is_async: bool,
}

#[derive(Clone)]
pub struct ExportEncoderOptions {
    pub video_config: VideoEncoderConfig,
    pub audio_config: Option<AudioEncoderConfig>,
    pub input_video_subtype: GUID,
    pub input_stride: Option<i32>,
    pub frame_rate_num: u32,
    pub frame_rate_den: u32,
    pub dxgi_manager: Option<IMFDXGIDeviceManager>,
}

pub type Mp4MediaEncoder = Mp4VideoEncoder;

impl Mp4VideoEncoder {
    /// Create video-only encoder (backward compatible)
    pub fn create<P: AsRef<Path>>(
        output_path: P,
        config: VideoEncoderConfig,
        d3d11_device: Option<&ID3D11Device>,
    ) -> AppResult<Self> {
        Self::create_with_audio(output_path, config, None, d3d11_device)
    }

    /// Create multiplexed MP4 encoder supporting Video (H.264) and optional Audio (AAC)
    pub fn create_with_audio<P: AsRef<Path>>(
        output_path: P,
        video_config: VideoEncoderConfig,
        audio_config: Option<AudioEncoderConfig>,
        d3d11_device: Option<&ID3D11Device>,
    ) -> AppResult<Self> {
        Self::create_internal(
            output_path,
            video_config,
            audio_config,
            d3d11_device,
            None,
            MFVideoFormat_RGB32,
            None,
            video_config.fps.max(1),
            1,
            true,
            false,
        )
    }

    /// Create an offline export MP4 encoder reusing OpenScreenRec's H.264/AAC type builders,
    /// `AudioBlockAccumulator`, and `IMFSinkWriter` pipeline with explicit MPEG-4 container
    /// authoring and optional shared `IMFDXGIDeviceManager`.
    pub fn create_for_export<P: AsRef<Path>>(
        output_path: P,
        options: ExportEncoderOptions,
        d3d11_device: Option<&ID3D11Device>,
    ) -> AppResult<Self> {
        Self::create_internal(
            output_path,
            options.video_config,
            options.audio_config,
            d3d11_device,
            options.dxgi_manager,
            options.input_video_subtype,
            options.input_stride,
            options.frame_rate_num.max(1),
            options.frame_rate_den.max(1),
            false,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_internal<P: AsRef<Path>>(
        output_path: P,
        video_config: VideoEncoderConfig,
        audio_config: Option<AudioEncoderConfig>,
        d3d11_device: Option<&ID3D11Device>,
        shared_dxgi_manager: Option<IMFDXGIDeviceManager>,
        input_video_subtype: GUID,
        input_stride: Option<i32>,
        frame_rate_num: u32,
        frame_rate_den: u32,
        low_latency: bool,
        explicit_mpeg4_container: bool,
    ) -> AppResult<Self> {
        // Ensure COM MTA is initialized on the encoder thread
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }

        let mf_ctx = MediaFoundationContext::init()?;

        // Ensure parent directory exists
        if let Some(parent) = output_path.as_ref().parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        // Configure attributes
        let mut attributes = None;
        unsafe {
            MFCreateAttributes(&mut attributes, 6)
                .map_err(|e| AppError::Encoder(format!("Failed to create MF attributes: {:?}", e)))?;
        }
        let attributes = attributes.ok_or_else(|| AppError::Encoder("No MF attributes created".to_string()))?;

        // Enable hardware transform preference + rate-throttling override
        unsafe {
            let hw_pref = if video_config.hardware_transforms { 1 } else { 0 };
            let _ = attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hw_pref);
            let _ = attributes.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);
            if low_latency {
                let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            if explicit_mpeg4_container {
                attributes
                    .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
                    .map_err(|e| AppError::Encoder(format!("Failed to set MF_TRANSCODE_CONTAINERTYPE: {:?}", e)))?;
            }
        }

        // Configure DXGI Device Manager (shared export manager if provided, else wrap D3D11 device)
        let mut dxgi_manager = None;
        if let Some(mgr) = shared_dxgi_manager {
            unsafe {
                attributes
                    .SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &mgr)
                    .map_err(|e| AppError::Encoder(format!("Failed to bind shared MF_SINK_WRITER_D3D_MANAGER: {:?}", e)))?;
            }
            dxgi_manager = Some(mgr);
        } else if let Some(device) = d3d11_device {
            let mut reset_token = 0u32;
            let mut manager: Option<IMFDXGIDeviceManager> = None;
            let hr = unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager) };
            if hr.is_ok() {
                if let Some(mgr) = manager {
                    let reset_hr = unsafe { mgr.ResetDevice(device, reset_token) };
                    if reset_hr.is_ok() {
                        let _ = unsafe { attributes.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &mgr) };
                        dxgi_manager = Some(mgr);
                    }
                }
            }
        }

        // Create Sink Writer from URL
        let path_str = crate::mf::path_to_mf_url_string(output_path.as_ref())
            .ok_or_else(|| AppError::Encoder("Invalid UTF-8 path".to_string()))?;
        let hstring_path = HSTRING::from(path_str.as_str());

        let sink_writer: IMFSinkWriter = unsafe {
            MFCreateSinkWriterFromURL(PCWSTR(hstring_path.as_ptr()), None, Some(&attributes))
                .map_err(|e| AppError::Encoder(format!("Failed to create MF Sink Writer from URL: {:?}", e)))?
        };

        // 1. Configure Video Output Media Type (H.264 video stream)
        let out_video_type = unsafe {
            MFCreateMediaType()
                .map_err(|e| AppError::Encoder(format!("Failed to create output video media type: {:?}", e)))?
        };

        unsafe {
            out_video_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| AppError::Encoder(format!("Failed to set video major type: {:?}", e)))?;
            out_video_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| AppError::Encoder(format!("Failed to set H.264 subtype: {:?}", e)))?;
            out_video_type.SetUINT32(&MF_MT_AVG_BITRATE, video_config.bitrate)
                .map_err(|e| AppError::Encoder(format!("Failed to set bitrate: {:?}", e)))?;
            out_video_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(video_config.width, video_config.height))
                .map_err(|e| AppError::Encoder(format!("Failed to set frame size: {:?}", e)))?;
            out_video_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(frame_rate_num, frame_rate_den))
                .map_err(|e| AppError::Encoder(format!("Failed to set frame rate: {:?}", e)))?;
            out_video_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1))
                .map_err(|e| AppError::Encoder(format!("Failed to set pixel aspect ratio: {:?}", e)))?;
            out_video_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| AppError::Encoder(format!("Failed to set progressive interlace: {:?}", e)))?;
        }

        let video_stream_index = unsafe {
            sink_writer.AddStream(&out_video_type)
                .map_err(|e| AppError::Encoder(format!("Failed to add video stream to sink writer: {:?}", e)))?
        };

        // 2. Configure Video Input Media Type (RGB32 for live capture, or NV12/RGB32 for export)
        let in_video_type = unsafe {
            MFCreateMediaType()
                .map_err(|e| AppError::Encoder(format!("Failed to create input video media type: {:?}", e)))?
        };

        let in_w = video_config.in_width.unwrap_or(video_config.width);
        let in_h = video_config.in_height.unwrap_or(video_config.height);

        unsafe {
            in_video_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| AppError::Encoder(format!("Failed to set input major type: {:?}", e)))?;
            in_video_type.SetGUID(&MF_MT_SUBTYPE, &input_video_subtype)
                .map_err(|e| AppError::Encoder(format!("Failed to set input video subtype: {:?}", e)))?;
            in_video_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(in_w, in_h))
                .map_err(|e| AppError::Encoder(format!("Failed to set input frame size: {:?}", e)))?;
            in_video_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(frame_rate_num, frame_rate_den))
                .map_err(|e| AppError::Encoder(format!("Failed to set input frame rate: {:?}", e)))?;
            in_video_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1))
                .map_err(|e| AppError::Encoder(format!("Failed to set input aspect ratio: {:?}", e)))?;
            in_video_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| AppError::Encoder(format!("Failed to set input interlace mode: {:?}", e)))?;
            if let Some(stride) = input_stride {
                let _ = in_video_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, stride as u32);
            }

            sink_writer.SetInputMediaType(video_stream_index, &in_video_type, None)
                .map_err(|e| AppError::Encoder(format!("Failed to set video input media type on sink writer: {:?}", e)))?;
        }

        // 3. Configure Audio Streams if requested
        let mut audio_stream_index = None;
        let mut audio_accumulator = None;

        if let Some(audio_cfg) = audio_config {
            // Output audio type: AAC-LC
            let out_audio_type = unsafe {
                MFCreateMediaType()
                    .map_err(|e| AppError::Encoder(format!("Failed to create audio output media type: {:?}", e)))?
            };

            unsafe {
                out_audio_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio major type: {:?}", e)))?;
                out_audio_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio subtype AAC: {:?}", e)))?;
                out_audio_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, audio_cfg.channels)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio channels: {:?}", e)))?;
                out_audio_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio_cfg.sample_rate)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio sample rate: {:?}", e)))?;
                out_audio_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio bits per sample: {:?}", e)))?;
                out_audio_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, audio_cfg.bitrate / 8)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio bitrate: {:?}", e)))?;
                let _ = out_audio_type.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29);
            }

            let a_stream_idx = unsafe {
                sink_writer.AddStream(&out_audio_type)
                    .map_err(|e| AppError::Encoder(format!("Failed to add audio stream to sink writer: {:?}", e)))?
            };

            // Input audio type: Uncompressed 16-bit PCM
            let in_audio_type = unsafe {
                MFCreateMediaType()
                    .map_err(|e| AppError::Encoder(format!("Failed to create audio input media type: {:?}", e)))?
            };

            let block_align = audio_cfg.channels * (audio_cfg.bits_per_sample / 8);
            let avg_bytes_per_sec = audio_cfg.sample_rate * block_align;

            unsafe {
                in_audio_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input major type: {:?}", e)))?;
                in_audio_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input subtype PCM: {:?}", e)))?;
                in_audio_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, audio_cfg.channels)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input channels: {:?}", e)))?;
                in_audio_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio_cfg.sample_rate)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input sample rate: {:?}", e)))?;
                in_audio_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, audio_cfg.bits_per_sample)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input bits per sample: {:?}", e)))?;
                in_audio_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input block alignment: {:?}", e)))?;
                in_audio_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg_bytes_per_sec)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input avg bytes per sec: {:?}", e)))?;

                sink_writer.SetInputMediaType(a_stream_idx, &in_audio_type, None)
                    .map_err(|e| AppError::Encoder(format!("Failed to set audio input media type: {:?}", e)))?;
            }

            audio_stream_index = Some(a_stream_idx);
            audio_accumulator = Some(AudioBlockAccumulator::new(audio_cfg.channels, audio_cfg.sample_rate));
        }

        // 4. Begin Writing (must be called after all streams are added and input types set)
        unsafe {
            sink_writer.BeginWriting()
                .map_err(|e| AppError::Encoder(format!("SinkWriter BeginWriting failed: {:?}", e)))?;
        }

        // Frame duration in 100ns units (e.g. 10_000_000 / 30 = 333,333)
        let frame_duration_100ns = ((10_000_000u128 * frame_rate_den as u128) / (frame_rate_num as u128)) as i64;

        screenrec_core::log_diagnostic(
            "Encoder initialized.",
            &format!(
                "H.264 {}x{} @ {} fps, video bitrate: {} kbps, audio stream: {:?}",
                video_config.width, video_config.height, video_config.fps, video_config.bitrate / 1000,
                audio_stream_index
            ),
        );

        Ok(Self {
            _mf_ctx: mf_ctx,
            sink_writer,
            video_stream_index,
            audio_stream_index,
            audio_accumulator,
            _dxgi_manager: dxgi_manager,
            width: video_config.width,
            height: video_config.height,
            fps: video_config.fps,
            frame_duration_100ns,
            is_finalized: false,
            frame_count: 0,
            audio_sample_count: 0,
            audio_valid_pcm_frames: 0,
            audio_padded_frames: 0,
        })
    }

    /// Write a captured D3D11 texture directly to the hardware encoder via DXGI Surface Buffer
    pub fn write_texture_frame(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp_100ns: i64,
        is_discontinuity: bool,
    ) -> AppResult<()> {
        self.write_texture_frame_with_lease(texture, timestamp_100ns, is_discontinuity, None)
    }

    pub fn write_texture_frame_with_lease(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp_100ns: i64,
        is_discontinuity: bool,
        lease_unknown: Option<&windows::core::IUnknown>,
    ) -> AppResult<()> {
        const LEASE_ATTACHMENT_GUID: windows::core::GUID =
            windows::core::GUID::from_u128(0x7c8e2f10_5a31_4c92_9b4d_8e1a2b3c4d5e);

        if self.is_finalized {
            return Err(AppError::Encoder("Cannot write frame to finalized encoder".to_string()));
        }

        unsafe {
            // Create DXGI surface buffer wrapping the D3D11 texture
            let buffer: IMFMediaBuffer = MFCreateDXGISurfaceBuffer(
                &ID3D11Texture2D::IID,
                texture,
                0,
                BOOL(0),
            ).map_err(|e| AppError::Encoder(format!("MFCreateDXGISurfaceBuffer failed: {:?}", e)))?;

            if let Some(unknown) = lease_unknown {
                let dxgi_buf: IMFDXGIBuffer = buffer
                    .cast()
                    .map_err(|e| AppError::Encoder(format!("IMFDXGIBuffer cast failed: {:?}", e)))?;
                dxgi_buf
                    .SetUnknown(&LEASE_ATTACHMENT_GUID, unknown)
                    .map_err(|e| AppError::Encoder(format!("IMFDXGIBuffer::SetUnknown failed: {:?}", e)))?;
            }

            // DXGI surface buffer must have its current length set to the surface byte length
            let max_len = buffer.GetMaxLength()
                .map_err(|e| AppError::Encoder(format!("GetMaxLength failed: {:?}", e)))?;
            buffer.SetCurrentLength(max_len)
                .map_err(|e| AppError::Encoder(format!("SetCurrentLength failed: {:?}", e)))?;

            // Create sample and attach buffer
            let sample: IMFSample = MFCreateSample()
                .map_err(|e| AppError::Encoder(format!("MFCreateSample failed: {:?}", e)))?;

            sample.AddBuffer(&buffer)
                .map_err(|e| AppError::Encoder(format!("Failed to add buffer to sample: {:?}", e)))?;
            sample.SetSampleTime(timestamp_100ns)
                .map_err(|e| AppError::Encoder(format!("Failed to set sample time: {:?}", e)))?;
            sample.SetSampleDuration(self.frame_duration_100ns)
                .map_err(|e| AppError::Encoder(format!("Failed to set sample duration: {:?}", e)))?;

            if is_discontinuity {
                let _ = sample.SetUINT32(&MFSampleExtension_Discontinuity, 1);
            }

            self.sink_writer.WriteSample(self.video_stream_index, &sample)
                .map_err(|e| AppError::Encoder(format!("SinkWriter WriteSample (video) failed: {:?}", e)))?;
        }

        if self.frame_count == 0 {
            screenrec_core::log_diagnostic(
                "First video frame submitted to encoder.",
                &format!("PTS: {} (100ns)", timestamp_100ns),
            );
        }

        self.frame_count += 1;
        Ok(())
    }

    /// Write a decoded video `IMFSample` directly to the encoder while preserving its
    /// source presentation timestamp and duration (or `fallback_duration_100ns` if unset).
    pub fn write_video_sample(
        &mut self,
        sample: &IMFSample,
        fallback_duration_100ns: i64,
    ) -> AppResult<()> {
        if self.is_finalized {
            return Err(AppError::Encoder(
                "Cannot write video sample to finalized encoder".to_string(),
            ));
        }

        unsafe {
            if let Ok(dur) = sample.GetSampleDuration() {
                if dur <= 0 && fallback_duration_100ns > 0 {
                    let _ = sample.SetSampleDuration(fallback_duration_100ns);
                }
            } else if fallback_duration_100ns > 0 {
                let _ = sample.SetSampleDuration(fallback_duration_100ns);
            }

            self.sink_writer
                .WriteSample(self.video_stream_index, sample)
                .map_err(|e| {
                    AppError::Encoder(format!("SinkWriter WriteSample (video sample) failed: {:?}", e))
                })?;
        }

        self.frame_count += 1;
        Ok(())
    }

    /// Push audio samples to the audio accumulator and write complete AAC blocks
    pub fn write_audio_samples(&mut self, samples: &[f32]) -> AppResult<()> {
        if self.is_finalized {
            return Err(AppError::Encoder("Cannot write audio to finalized encoder".to_string()));
        }

        let a_stream_idx = match self.audio_stream_index {
            Some(idx) => idx,
            None => return Ok(()), // Audio disabled on this recording
        };

        if let Some(mut accum) = self.audio_accumulator.take() {
            let sink_writer = &self.sink_writer;
            let audio_sample_count = &mut self.audio_sample_count;

            let result = accum.push_f32_samples(samples, |pcm_bytes, pts_100ns, duration_100ns| {
                write_pcm_block_to_sink_writer(
                    sink_writer,
                    a_stream_idx,
                    pcm_bytes,
                    pts_100ns,
                    duration_100ns,
                )?;
                *audio_sample_count += 1;
                Ok(())
            });

            self.audio_accumulator = Some(accum);
            result?;
        }

        Ok(())
    }

    /// Push decoded 16-bit interleaved PCM samples (`i16`) to the audio accumulator and write
    /// complete 1024-frame AAC blocks (used by offline export).
    pub fn write_audio_i16_samples(&mut self, samples: &[i16]) -> AppResult<()> {
        if self.is_finalized {
            return Err(AppError::Encoder(
                "Cannot write audio to finalized encoder".to_string(),
            ));
        }

        let a_stream_idx = match self.audio_stream_index {
            Some(idx) => idx,
            None => return Ok(()),
        };

        if let Some(mut accum) = self.audio_accumulator.take() {
            let sink_writer = &self.sink_writer;
            let audio_sample_count = &mut self.audio_sample_count;

            let result = accum.push_i16_samples(samples, |pcm_bytes, pts_100ns, duration_100ns| {
                write_pcm_block_to_sink_writer(
                    sink_writer,
                    a_stream_idx,
                    pcm_bytes,
                    pts_100ns,
                    duration_100ns,
                )?;
                *audio_sample_count += 1;
                Ok(())
            });

            self.audio_accumulator = Some(accum);
            result?;
        }

        Ok(())
    }

    pub fn collect_active_transform_records(&self) -> Vec<ActiveTransformRecord> {
        let mut results = Vec::new();
        let ex: windows::core::Result<IMFSinkWriterEx> = self.sink_writer.cast();
        if let Ok(sink_writer_ex) = ex {
            let streams = match self.audio_stream_index {
                Some(a_idx) => vec![(self.video_stream_index, "Video"), (a_idx, "Audio")],
                None => vec![(self.video_stream_index, "Video")],
            };

            for (s_idx, s_name) in streams {
                let mut transform_index = 0u32;
                loop {
                    let mut category = GUID::zeroed();
                    let mut transform: Option<IMFTransform> = None;
                    let hr = unsafe {
                        sink_writer_ex.GetTransformForStream(
                            s_idx,
                            transform_index,
                            Some(&mut category),
                            &mut transform,
                        )
                    };
                    if hr.is_err() {
                        break;
                    }
                    if let Some(t) = transform {
                        results.push(inspect_imf_transform(s_idx, s_name, transform_index, category, &t));
                    }
                    transform_index += 1;
                }
            }
        }
        results
    }

    pub fn get_active_transforms(&self) -> Vec<String> {
        self.collect_active_transform_records()
            .into_iter()
            .map(|rec| {
                let mut desc = format!(
                    "Stream {} ({}) Transform [{}]: Category {}",
                    rec.stream_index, rec.stream_kind, rec.transform_index, rec.category
                );
                if let Some(ref clsid) = rec.clsid {
                    desc.push_str(&format!(", CLSID: {}", clsid));
                }
                if let Some(ref url) = rec.hardware_url {
                    desc.push_str(&format!(", Hardware URL: {}", url));
                }
                desc.push_str(&format!(", Async: {}", rec.is_async));
                desc
            })
            .collect()
    }

    pub fn get_active_transform_info(&self) -> Option<String> {
        let list = self.get_active_transforms();
        if list.is_empty() {
            None
        } else {
            Some(list.join("; "))
        }
    }

    /// Abort encoding without finalizing `IMFSinkWriter` (used when cancelling or cleaning up a failed staging file).
    pub fn abort(&mut self) {
        self.is_finalized = true;
    }

    /// Finalize and close the MP4 file, flushing remaining audio/video frames and writing moov header
    pub fn finalize(&mut self) -> AppResult<u64> {
        if !self.is_finalized {
            self.is_finalized = true;
            if self.frame_count == 0 {
                return Err(AppError::Encoder(
                    "Cannot finalize recording: 0 video frames were captured".to_string(),
                ));
            }

            // Flush any remaining audio in accumulator
            if let Some(a_stream_idx) = self.audio_stream_index {
                if let Some(mut accum) = self.audio_accumulator.take() {
                    let sink_writer = &self.sink_writer;
                    let audio_sample_count = &mut self.audio_sample_count;

                    let flush_res = accum.finalize(|pcm_bytes, pts_100ns, duration_100ns| {
                        write_pcm_block_to_sink_writer(
                            sink_writer,
                            a_stream_idx,
                            pcm_bytes,
                            pts_100ns,
                            duration_100ns,
                        )?;
                        *audio_sample_count += 1;
                        Ok(())
                    });

                    self.audio_valid_pcm_frames = accum.valid_pcm_frames();
                    self.audio_padded_frames = accum.padded_frames();
                    self.audio_accumulator = Some(accum);
                    flush_res?;
                }

                // Signal end-of-segment on the audio stream so Media Foundation's AAC MFT
                // drains even a lone 1024-frame access unit reliably before Finalize().
                if self.audio_sample_count > 0 {
                    unsafe {
                        self.sink_writer
                            .NotifyEndOfSegment(a_stream_idx)
                            .map_err(|e| {
                                AppError::Encoder(format!(
                                    "SinkWriter NotifyEndOfSegment (audio) failed: {:?}",
                                    e
                                ))
                            })?;
                    }
                }
            }

            screenrec_core::log_diagnostic(
                "Encoder finalization started.",
                &format!(
                    "Flushing and writing moov atom for {} video frames, {} audio samples",
                    self.frame_count, self.audio_sample_count
                ),
            );

            unsafe {
                self.sink_writer.Finalize()
                    .map_err(|e| AppError::Encoder(format!("SinkWriter Finalize failed: {:?}", e)))?;
            }

            screenrec_core::log_diagnostic(
                "Encoder finalization completed.",
                &format!("Successfully finalized {} frames", self.frame_count),
            );
        }
        Ok(self.frame_count)
    }

    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    pub fn audio_sample_count(&self) -> u64 {
        self.audio_sample_count
    }

    pub fn get_total_audio_frames(&self) -> u64 {
        if let Some(ref a) = self.audio_accumulator {
            a.total_frames_written() + a.buffered_frames() as u64
        } else {
            0
        }
    }

    /// Trim any buffered audio samples so total frames do not exceed max_audio_frames.
    pub fn trim_audio_to_max_frames(&mut self, max_audio_frames: u64) {
        if let Some(ref mut a) = self.audio_accumulator {
            a.trim_to_max_frames(max_audio_frames);
        }
    }

    pub fn audio_valid_pcm_frames(&self) -> u64 {
        if let Some(ref a) = self.audio_accumulator {
            a.valid_pcm_frames()
        } else {
            self.audio_valid_pcm_frames
        }
    }

    pub fn audio_padded_frames(&self) -> u64 {
        if let Some(ref a) = self.audio_accumulator {
            a.padded_frames()
        } else {
            self.audio_padded_frames
        }
    }

    pub fn audio_total_packetized_frames(&self) -> u64 {
        self.audio_sample_count.saturating_mul(1024)
    }
}

impl Drop for Mp4VideoEncoder {
    fn drop(&mut self) {
        if !self.is_finalized && self.frame_count > 0 {
            let _ = self.finalize();
        }
    }
}

/// Extract `MF_SA_D3D11_AWARE` and `MF_SA_D3D_AWARE` independently without falling back
/// from `MF_SA_D3D11_AWARE` to the legacy D3D9 `MF_SA_D3D_AWARE` attribute.
pub fn extract_d3d_awareness(attribs: &IMFAttributes) -> (Option<bool>, Option<bool>) {
    let d3d11_aware = unsafe { attribs.GetUINT32(&MF_SA_D3D11_AWARE) }
        .ok()
        .map(|aware| aware != 0);
    let dxva_d3d9_aware = unsafe { attribs.GetUINT32(&MF_SA_D3D_AWARE) }
        .ok()
        .map(|aware| aware != 0);
    (d3d11_aware, dxva_d3d9_aware)
}

pub(crate) fn inspect_imf_transform(
    stream_index: u32,
    stream_kind: &str,
    transform_index: u32,
    category: GUID,
    transform: &IMFTransform,
) -> ActiveTransformRecord {
    let mut clsid = None;
    let mut friendly_name = None;
    let mut hardware_url = None;
    let mut d3d11_aware = None;
    let mut dxva_d3d9_aware = None;
    let mut is_async = false;

    if let Ok(attribs) = unsafe { transform.GetAttributes() } {
        if let Ok(guid) = unsafe { attribs.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) } {
            clsid = Some(format!("{:?}", guid));
        }

        let mut name_buf = [0u16; 260];
        let mut name_len = 0u32;
        if unsafe { attribs.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name_buf, Some(&mut name_len)) }.is_ok()
        {
            let s = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            if !s.is_empty() {
                friendly_name = Some(s);
            }
        }

        let mut hw_buf = [0u16; 260];
        let mut hw_len = 0u32;
        if unsafe { attribs.GetString(&MFT_ENUM_HARDWARE_URL_Attribute, &mut hw_buf, Some(&mut hw_len)) }.is_ok()
        {
            let s = String::from_utf16_lossy(&hw_buf[..hw_len as usize]);
            if !s.is_empty() {
                hardware_url = Some(s);
            }
        }

        (d3d11_aware, dxva_d3d9_aware) = extract_d3d_awareness(&attribs);

        if let Ok(async_val) = unsafe { attribs.GetUINT32(&MF_TRANSFORM_ASYNC) } {
            is_async = async_val != 0;
        }
    }

    let hardware_mft_confirmed = hardware_url.is_some();
    ActiveTransformRecord {
        stream_index,
        stream_kind: stream_kind.to_string(),
        transform_index,
        category: format!("{:?}", category),
        clsid,
        friendly_name,
        hardware_url,
        hardware_mft_confirmed,
        d3d11_aware,
        dxva_d3d9_aware,
        is_async,
    }
}

fn write_pcm_block_to_sink_writer(
    sink_writer: &IMFSinkWriter,
    audio_stream_index: u32,
    pcm_bytes: &[u8],
    pts_100ns: i64,
    duration_100ns: i64,
) -> AppResult<()> {
    unsafe {
        let buffer: IMFMediaBuffer = MFCreateMemoryBuffer(pcm_bytes.len() as u32)
            .map_err(|e| AppError::Encoder(format!("MFCreateMemoryBuffer failed: {:?}", e)))?;

        let mut p_data: *mut u8 = std::ptr::null_mut();
        let mut max_len = 0u32;
        let mut cur_len = 0u32;
        buffer
            .Lock(&mut p_data, Some(&mut max_len), Some(&mut cur_len))
            .map_err(|e| AppError::Encoder(format!("IMFMediaBuffer Lock failed: {:?}", e)))?;
        std::ptr::copy_nonoverlapping(pcm_bytes.as_ptr(), p_data, pcm_bytes.len());
        let _ = buffer.Unlock();
        buffer
            .SetCurrentLength(pcm_bytes.len() as u32)
            .map_err(|e| AppError::Encoder(format!("IMFMediaBuffer SetCurrentLength failed: {:?}", e)))?;

        let sample: IMFSample = MFCreateSample()
            .map_err(|e| AppError::Encoder(format!("MFCreateSample failed: {:?}", e)))?;
        sample
            .AddBuffer(&buffer)
            .map_err(|e| AppError::Encoder(format!("Failed to add audio buffer to sample: {:?}", e)))?;
        sample
            .SetSampleTime(pts_100ns)
            .map_err(|e| AppError::Encoder(format!("Failed to set audio sample time: {:?}", e)))?;
        sample
            .SetSampleDuration(duration_100ns)
            .map_err(|e| AppError::Encoder(format!("Failed to set audio sample duration: {:?}", e)))?;

        sink_writer
            .WriteSample(audio_stream_index, &sample)
            .map_err(|e| AppError::Encoder(format!("SinkWriter WriteSample (audio) failed: {:?}", e)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_audio_block_accumulator_framing_and_padding() {
        let mut accum = AudioBlockAccumulator::new(2, 48000);
        let mut emitted_blocks = Vec::new();

        // 1. Push 500 stereo frames (1000 samples) -> should not emit yet (< 1024 frames)
        let samples_chunk1 = vec![0.5f32; 1000];
        accum.push_f32_samples(&samples_chunk1, |bytes, pts, dur| {
            emitted_blocks.push((bytes.to_vec(), pts, dur));
            Ok(())
        }).unwrap();
        assert_eq!(emitted_blocks.len(), 0);

        // 2. Push 600 stereo frames (1200 samples) -> total 1100 frames -> emits 1 block (1024 frames)
        let samples_chunk2 = vec![-0.5f32; 1200];
        accum.push_f32_samples(&samples_chunk2, |bytes, pts, dur| {
            emitted_blocks.push((bytes.to_vec(), pts, dur));
            Ok(())
        }).unwrap();
        assert_eq!(emitted_blocks.len(), 1);
        assert_eq!(emitted_blocks[0].0.len(), 1024 * 2 * 2); // 1024 frames * 2 channels * 2 bytes = 4096 bytes
        assert_eq!(emitted_blocks[0].1, 0); // PTS 0
        assert_eq!(emitted_blocks[0].2, 213_333); // Duration for 1024 frames @ 48kHz (21.333ms)

        // 3. Finalize -> remaining 76 frames padded to 1024 frames with zeros
        accum.finalize(|bytes, pts, dur| {
            emitted_blocks.push((bytes.to_vec(), pts, dur));
            Ok(())
        }).unwrap();
        assert_eq!(emitted_blocks.len(), 2);
        assert_eq!(emitted_blocks[1].0.len(), 4096);
        assert_eq!(emitted_blocks[1].1, 213_333);
        assert_eq!(accum.total_frames_written(), 2048);
    }

    #[test]
    fn test_audio_block_accumulator_trim_to_max_frames() {
        let mut accum = AudioBlockAccumulator::new(2, 48000);
        let mut emitted_blocks = Vec::new();

        // Push 1100 frames (1 block emitted = 1024 frames, 76 frames buffered)
        let samples = vec![0.1f32; 1100 * 2];
        accum.push_f32_samples(&samples, |bytes, pts, dur| {
            emitted_blocks.push((bytes.to_vec(), pts, dur));
            Ok(())
        }).unwrap();
        assert_eq!(emitted_blocks.len(), 1);
        assert_eq!(accum.total_frames_written(), 1024);
        assert_eq!(accum.buffered_frames(), 76);

        // Case A: Trim to 1024 (i.e. max_frames <= total_frames_written) -> clears pending buffer
        accum.trim_to_max_frames(1024);
        assert_eq!(accum.buffered_frames(), 0);
        // Finalize should emit NO additional block
        accum.finalize(|bytes, pts, dur| {
            emitted_blocks.push((bytes.to_vec(), pts, dur));
            Ok(())
        }).unwrap();
        assert_eq!(emitted_blocks.len(), 1);

        // Case B: Push 50 frames into fresh accum, trim to 30 frames -> buffer truncated to 30
        let mut accum2 = AudioBlockAccumulator::new(2, 48000);
        accum2.push_f32_samples(&vec![0.2f32; 50 * 2], |_, _, _| Ok(())).unwrap();
        assert_eq!(accum2.buffered_frames(), 50);
        accum2.trim_to_max_frames(30);
        assert_eq!(accum2.buffered_frames(), 30);
        let mut padded = false;
        accum2.finalize(|bytes, _, _| {
            padded = true;
            assert_eq!(bytes.len(), 1024 * 2 * 2);
            Ok(())
        }).unwrap();
        assert!(padded);
        assert_eq!(accum2.total_frames_written(), 1024);
    }

    #[test]
    fn test_audio_block_accumulator_push_i16_samples() {
        let mut accum = AudioBlockAccumulator::new(2, 48000);
        let mut emitted = Vec::new();
        let samples = vec![1234i16; 1100 * 2];
        accum
            .push_i16_samples(&samples, |bytes, pts, dur| {
                emitted.push((bytes.len(), pts, dur));
                Ok(())
            })
            .unwrap();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0], (1024 * 2 * 2, 0, 213_333));
        assert_eq!(accum.buffered_frames(), 76);
        assert_eq!(accum.valid_pcm_frames(), 1100);
    }

    #[test]
    fn test_encoder_hardware_and_software_modes() {
        let temp_dir = std::env::temp_dir().join("openscreenrec_enc_test");
        let _ = std::fs::create_dir_all(&temp_dir);

        // Test 1: Hardware preferred mode
        let hw_file = temp_dir.join("test_hw_mode.mp4");
        let cfg_hw = VideoEncoderConfig {
            width: 1280,
            height: 720,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 4_000_000,
            hardware_transforms: true,
        };
        let encoder_hw = Mp4VideoEncoder::create(&hw_file, cfg_hw, None);
        assert!(encoder_hw.is_ok(), "Hardware-preferred encoder creation failed");

        // Test 2: Software explicit mode
        let sw_file = temp_dir.join("test_sw_mode.mp4");
        let cfg_sw = VideoEncoderConfig {
            width: 1280,
            height: 720,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 4_000_000,
            hardware_transforms: false,
        };
        let encoder_sw = Mp4VideoEncoder::create(&sw_file, cfg_sw, None);
        assert!(encoder_sw.is_ok(), "Software-explicit encoder creation failed");

        // Cleanup
        drop(encoder_hw);
        drop(encoder_sw);
        let _ = std::fs::remove_file(hw_file);
        let _ = std::fs::remove_file(sw_file);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn test_encoder_resolution_scaling_creation() {
        let temp_dir = std::env::temp_dir().join("openscreenrec_scale_test");
        let _ = std::fs::create_dir_all(&temp_dir);

        // Input 1600x900 -> Output 1280x720 (720p downscaling)
        let scale_file = temp_dir.join("test_scale_720p.mp4");
        let cfg_scale = VideoEncoderConfig {
            width: 1280,
            height: 720,
            in_width: Some(1600),
            in_height: Some(900),
            fps: 30,
            bitrate: 3_000_000,
            hardware_transforms: true,
        };
        let encoder = Mp4VideoEncoder::create(&scale_file, cfg_scale, None);
        assert!(encoder.is_ok(), "Resolution scaling encoder configuration failed: {:?}", encoder.err());

        drop(encoder);
        let _ = std::fs::remove_file(scale_file);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    fn create_test_d3d11_device_and_texture(
        width: u32,
        height: u32,
    ) -> (ID3D11Device, ID3D11Texture2D) {
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
        };

        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .unwrap();
            let device = device.unwrap();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
            (device, tex.unwrap())
        }
    }

    #[test]
    fn test_live_recording_finalization_pause_resume_short_partial_and_repeat_abort() {
        let temp_dir = std::env::temp_dir().join(format!(
            "openscreenrec_live_finalize_reg_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let (device, tex) = create_test_d3d11_device_and_texture(320, 240);
        let v_cfg = VideoEncoderConfig {
            width: 320,
            height: 240,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 1_000_000,
            hardware_transforms: false,
        };

        // 1. Live A/V recording finalization + final partial AAC block + repeated finalize()
        let live_mp4 = temp_dir.join("live_av_partial.mp4");
        {
            let mut enc = Mp4VideoEncoder::create_with_audio(
                &live_mp4,
                v_cfg,
                Some(AudioEncoderConfig::default()),
                Some(&device),
            )
            .unwrap();
            for i in 0..15i64 {
                enc.write_texture_frame(&tex, i * 333_333, i == 0).unwrap();
            }
            // 2000 stereo frames = 1 full 1024-frame block + 976 partial -> padded to 2048
            let pcm_f32: Vec<f32> = (0..2000)
                .flat_map(|i| {
                    let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48_000.0)).sin() * 0.4;
                    [s, s]
                })
                .collect();
            enc.write_audio_samples(&pcm_f32).unwrap();
            assert_eq!(enc.finalize().unwrap(), 15);
            // Repeated finalize() must be idempotent
            assert_eq!(enc.finalize().unwrap(), 15);
            assert_eq!(enc.audio_sample_count(), 2);
            assert_eq!(enc.audio_valid_pcm_frames(), 2000);
            assert_eq!(enc.audio_padded_frames(), 48);
        }
        let audit_live = crate::trimmer::audit_trimmed_mp4_via_mf(&live_mp4).unwrap();
        assert_eq!(audit_live.video_frame_count, 15);
        assert_eq!(audit_live.audio_packet_count, 2);
        assert_eq!(audit_live.audio_decoded_pcm_frames, 2048);

        // 2. Pause/resume discontinuity followed by finalization
        let pause_mp4 = temp_dir.join("live_pause_resume.mp4");
        {
            let mut enc = Mp4VideoEncoder::create_with_audio(
                &pause_mp4,
                v_cfg,
                Some(AudioEncoderConfig::default()),
                Some(&device),
            )
            .unwrap();
            for i in 0..10i64 {
                enc.write_texture_frame(&tex, i * 333_333, i == 0).unwrap();
            }
            // Simulate pause gap (skip 0.5s on timeline, mark resume discontinuity)
            for i in 0..10i64 {
                enc.write_texture_frame(&tex, 8_333_330 + i * 333_333, i == 0)
                    .unwrap();
            }
            let pcm_f32 = vec![0.1f32; 3072 * 2];
            enc.write_audio_samples(&pcm_f32).unwrap();
            assert_eq!(enc.finalize().unwrap(), 20);
        }
        let audit_pause = crate::trimmer::audit_trimmed_mp4_via_mf(&pause_mp4).unwrap();
        assert_eq!(audit_pause.video_frame_count, 20);
        assert!(audit_pause.video_monotonic);
        assert_eq!(audit_pause.audio_packet_count, 3);
        assert_eq!(audit_pause.audio_decoded_pcm_frames, 3072);

        // 3. Short live recording (< 1024 audio samples -> lone partial AAC block)
        let short_mp4 = temp_dir.join("live_short_single_aac.mp4");
        {
            let mut enc = Mp4VideoEncoder::create_with_audio(
                &short_mp4,
                v_cfg,
                Some(AudioEncoderConfig::default()),
                Some(&device),
            )
            .unwrap();
            for i in 0..5i64 {
                enc.write_texture_frame(&tex, i * 333_333, i == 0).unwrap();
            }
            let pcm_f32: Vec<f32> = (0..500)
                .flat_map(|i| {
                    let s = (2.0 * std::f32::consts::PI * 880.0 * (i as f32 / 48_000.0)).sin() * 0.4;
                    [s, s]
                })
                .collect();
            enc.write_audio_samples(&pcm_f32).unwrap();
            assert_eq!(enc.finalize().unwrap(), 5);
            assert_eq!(enc.audio_sample_count(), 1);
            assert_eq!(enc.audio_valid_pcm_frames(), 500);
            assert_eq!(enc.audio_padded_frames(), 524);
        }
        let audit_short = crate::trimmer::audit_trimmed_mp4_via_mf(&short_mp4).unwrap();
        assert_eq!(audit_short.video_frame_count, 5);
        assert_eq!(audit_short.audio_packet_count, 1);
        assert_eq!(audit_short.audio_decoded_pcm_frames, 1024);

        // 4. Abort prevents Drop from finalizing
        let abort_mp4 = temp_dir.join("live_aborted.mp4");
        {
            let mut enc = Mp4VideoEncoder::create(&abort_mp4, v_cfg, Some(&device)).unwrap();
            enc.write_texture_frame(&tex, 0, true).unwrap();
            enc.abort();
            // Subsequent finalize() is a no-op since is_finalized was set by abort()
            assert_eq!(enc.finalize().unwrap(), 1);
        }
        assert!(crate::trimmer::audit_trimmed_mp4_via_mf(&abort_mp4).is_err());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
