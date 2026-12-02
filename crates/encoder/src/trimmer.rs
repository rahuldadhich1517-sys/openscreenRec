use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use screenrec_core::config::QualityPreset;
use screenrec_core::library::{
    TrimRange, TrimValidationError, TICKS_PER_SECOND_100NS, validate_trim_range,
};
use screenrec_core::{calculate_effective_bitrate, log_diagnostic};
use thiserror::Error;
use windows::core::{Interface, GUID, HSTRING, PCWSTR, PROPVARIANT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::mf::MediaFoundationContext;
use crate::sink_writer::{
    inspect_imf_transform, ActiveTransformRecord, AudioEncoderConfig, ExportEncoderOptions,
    Mp4VideoEncoder, VideoEncoderConfig,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwarePreference {
    /// Try hardware D3D11/DXGI transforms first; fall back cleanly to software MFTs if unavailable.
    Auto,
    /// Require hardware transforms (do not silently fall back to software).
    Hardware,
    /// Request software transform preference (`D3D11 = None`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 0`).
    /// This does not by itself guarantee software-only execution if an MFT ignores the preference
    /// or omits `MFT_ENUM_HARDWARE_URL_Attribute`.
    Software,
}

impl Default for HardwarePreference {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone)]
pub struct TrimPipelineConfig {
    pub source_path: PathBuf,
    pub staging_path: PathBuf,
    /// Optional `[start, end)` range in 100ns ticks relative to the source's playable timeline
    /// start (`[0, MF_PD_DURATION)`), mapped onto the shared Source Reader presentation timeline
    /// via `source_timeline_origin_100ns`.
    pub trim_range: Option<TrimRange>,
    pub hardware_preference: HardwarePreference,
    pub bitrate_override: Option<u32>,
    pub audio_bitrate: u32,
    /// Deterministic test hook simulating unavailable hardware MFT/D3D11 initialization.
    #[doc(hidden)]
    pub simulate_hardware_unavailable: bool,
    /// Deterministic test hook simulating NV12 decoder negotiation failure (forcing RGB32 fallback).
    #[doc(hidden)]
    pub simulate_nv12_negotiation_failure: bool,
}

impl TrimPipelineConfig {
    pub fn new(source_path: PathBuf, staging_path: PathBuf) -> Self {
        Self {
            source_path,
            staging_path,
            trim_range: None,
            hardware_preference: HardwarePreference::Auto,
            bitrate_override: None,
            audio_bitrate: AudioEncoderConfig::default().bitrate,
            simulate_hardware_unavailable: false,
            simulate_nv12_negotiation_failure: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceMediaProperties {
    pub duration_100ns: i64,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub has_audio: bool,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareMftStatus {
    /// Transform is positively identified as a hardware MFT via `MFT_ENUM_HARDWARE_URL_Attribute`.
    Confirmed,
    /// `MFT_ENUM_HARDWARE_URL_Attribute` was absent on inspected transform(s);
    /// absence alone does not prove software execution (for example, inbox DXVA decoders).
    NotConfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DxvaConfigMode {
    /// An `IMFDXGIDeviceManager` is bound to the Source Reader and `MF_SOURCE_READER_DISABLE_DXVA = 0`,
    /// so DXVA decoding is enabled/requested when supported.
    EnabledRequested,
    /// An `IMFDXGIDeviceManager` is bound to the Source Reader, but `MF_SOURCE_READER_DISABLE_DXVA = 1`
    /// explicitly disables DXVA decoding.
    Disabled,
    /// No `IMFDXGIDeviceManager` is bound to the Source Reader, so DXVA is unavailable through
    /// this Source Reader configuration (`MF_SOURCE_READER_DISABLE_DXVA` is ignored by Media
    /// Foundation when no D3D manager is supplied).
    UnavailableNoD3dManager,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DxvaActivationStatus {
    /// DXVA hardware decoding was positively confirmed via an explicit runtime confirmation signal.
    Confirmed,
    /// DXVA was explicitly disabled by Source Reader configuration (`MF_SOURCE_READER_DISABLE_DXVA = 1`
    /// with a bound D3D manager).
    Disabled,
    /// DXVA is unavailable because no D3D device manager is attached to the Source Reader.
    Unavailable,
    /// DXVA was enabled/requested, but Media Foundation did not provide positive confirmation
    /// of active DXVA decoding (must not be inferred from `IMFDXGIBuffer` and must not be
    /// misclassified as software decoding).
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftwareModeAuditStatus {
    /// Pipeline ran with hardware-capable configuration (`HardwarePreference::Auto` or `Hardware`).
    NotApplicable,
    /// Software configuration active (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 0`, no D3D
    /// manager attached; note that `MF_SOURCE_READER_DISABLE_DXVA` is ignored when no D3D
    /// manager is supplied) and no inspected transform exposed `MFT_ENUM_HARDWARE_URL_Attribute`.
    /// This does NOT guarantee software-only execution for transforms that omit
    /// `MFT_ENUM_HARDWARE_URL_Attribute`.
    NoHardwareMftObserved,
    /// At least one instantiated transform exposed `MFT_ENUM_HARDWARE_URL_Attribute`
    /// despite software configuration.
    HardwareMftObservedUnexpectedly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformTelemetry {
    pub hardware_preference: HardwarePreference,
    pub hardware_requested: bool,
    pub hardware_d3d11_initialized: bool,
    pub source_reader_has_d3d_manager: bool,
    pub dxva_config: DxvaConfigMode,
    pub dxva_activation: DxvaActivationStatus,
    pub decoder_hardware_mft: HardwareMftStatus,
    pub encoder_hardware_mft: HardwareMftStatus,
    pub samples_backed_by_dxgi_buffer: bool,
    pub used_software_fallback: bool,
    pub fallback_reason: Option<String>,
    pub software_mode_audit: SoftwareModeAuditStatus,
    pub negotiated_video_subtype: String,
    pub decoder_transforms: Vec<ActiveTransformRecord>,
    pub encoder_transforms: Vec<ActiveTransformRecord>,
    pub dxgi_buffer_samples: u64,
    pub cpu_memory_samples: u64,
}

/// Mapping between the caller's requested `[0, source_duration)` trim interval and the
/// shared Source Reader presentation timeline, plus the effective rebased output interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimTimelineAudit {
    pub requested_range: Option<TrimRange>,
    pub source_pd_duration_100ns: i64,
    pub source_timeline_origin_100ns: i64,
    pub source_first_video_pts_100ns: Option<i64>,
    pub source_first_audio_pts_100ns: Option<i64>,
    pub mapped_source_start_100ns: i64,
    pub mapped_source_end_100ns: i64,
    pub effective_video_source_start_100ns: i64,
    pub effective_video_source_end_100ns: i64,
    pub output_video_start_100ns: i64,
    pub output_video_duration_100ns: i64,
    pub preroll_frames_discarded: u64,
    pub used_preroll_hold_frame: bool,
    pub inferred_video_durations: u64,
    pub source_reader_video_processing_enabled: bool,
    pub source_is_vfr: bool,
    pub vfr_cadence_preserved: bool,
}

/// Pre-encode PCM sample slicing, discontinuity bridging, and AAC block padding metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrimAudit {
    pub sample_rate: u32,
    pub channels: u32,
    pub source_pcm_frames_selected: u64,
    pub leading_silence_frames_inserted: u64,
    pub gap_silence_frames_inserted: u64,
    pub discontinuities_handled: u64,
    pub valid_pcm_frames_submitted: u64,
    pub aac_trailing_padding_frames: u64,
    pub aac_packets_written: u64,
    pub selected_pcm_duration_100ns: i64,
    pub submitted_pcm_duration_100ns: i64,
    pub aac_packetized_duration_100ns: i64,
    pub aac_quantization_delta_100ns: i64,
}

/// Decoded verification summary obtained by reopening an exported MP4 through Media Foundation
/// and decoding all video and audio samples to EOF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedMp4Audit {
    pub video_frame_count: u64,
    pub video_pts_100ns: Vec<i64>,
    pub video_durations_100ns: Vec<i64>,
    pub video_total_duration_100ns: i64,
    pub video_monotonic: bool,
    pub audio_packet_count: u64,
    pub audio_decoded_pcm_frames: u64,
    pub audio_pts_100ns: Vec<i64>,
    pub audio_durations_100ns: Vec<i64>,
    pub audio_decoded_duration_100ns: i64,
    pub has_elst_box: bool,
    pub av_duration_delta_100ns: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimStage {
    Preparing,
    Decoding,
    Encoding,
    Finalizing,
    Validating,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimProgressUpdate {
    pub stage: TrimStage,
    pub progress_pct: Option<u8>,
    pub indeterminate: bool,
    pub active_decoder: Option<String>,
    pub active_encoder: Option<String>,
}

pub type TrimProgressCallback<'a> = &'a mut (dyn FnMut(TrimProgressUpdate) + 'a);

#[derive(Debug, Clone)]
pub struct TrimPipelineResult {
    pub source_properties: SourceMediaProperties,
    pub staging_path: PathBuf,
    pub video_frames_written: u64,
    pub audio_blocks_written: u64,
    pub telemetry: TransformTelemetry,
    pub timeline_audit: TrimTimelineAudit,
    pub audio_audit: Option<AudioTrimAudit>,
    pub decoded_audit: DecodedMp4Audit,
}

#[derive(Error, Debug)]
pub enum TrimmerError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Source recording not found: {0}")]
    SourceNotFound(PathBuf),

    #[error("Failed to open source MP4 via Media Foundation: {0}")]
    SourceOpenFailed(String),

    #[error("Source MP4 contains no video stream")]
    MissingVideoStream,

    #[error("Unsupported media type during Media Foundation negotiation: {0}")]
    UnsupportedMediaType(String),

    #[error("Invalid trim range: {0}")]
    InvalidTrimRange(#[from] TrimValidationError),

    #[error("Hardware transform unavailable: {0}")]
    HardwareTransformUnavailable(String),

    #[error("Media Foundation decode failed: {0}")]
    DecodeFailed(String),

    #[error("Media Foundation encode failed: {0}")]
    EncodeFailed(String),

    #[error("Failed to finalize staging MP4: {0}")]
    FinalizeFailed(String),

    #[error("Trim pipeline cancelled")]
    Cancelled,
}

struct StagingCleanupGuard<'a> {
    path: &'a Path,
    armed: bool,
}

impl<'a> StagingCleanupGuard<'a> {
    fn new(path: &'a Path) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingCleanupGuard<'_> {
    fn drop(&mut self) {
        if self.armed && self.path.exists() {
            let _ = std::fs::remove_file(self.path);
        }
    }
}

struct ExportD3D11Resources {
    device: ID3D11Device,
    dxgi_manager: IMFDXGIDeviceManager,
}

fn create_export_d3d11_resources() -> Result<ExportD3D11Resources, TrimmerError> {
    let feature_levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];

    let mut device = None;
    let mut context = None;
    let flags_with_video = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;

    let hr = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            flags_with_video,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    };

    if hr.is_err() {
        device = None;
        context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| {
                TrimmerError::HardwareTransformUnavailable(format!(
                    "D3D11CreateDevice(HARDWARE) failed: {:?}",
                    e
                ))
            })?;
        }
    }

    let device = device.ok_or_else(|| {
        TrimmerError::HardwareTransformUnavailable("No D3D11 hardware device created".to_string())
    })?;

    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }
    if let Some(ctx) = context {
        if let Ok(mt) = ctx.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
    }

    let mut reset_token = 0u32;
    let mut manager: Option<IMFDXGIDeviceManager> = None;
    unsafe {
        MFCreateDXGIDeviceManager(&mut reset_token, &mut manager).map_err(|e| {
            TrimmerError::HardwareTransformUnavailable(format!(
                "MFCreateDXGIDeviceManager failed: {:?}",
                e
            ))
        })?;
    }
    let dxgi_manager = manager.ok_or_else(|| {
        TrimmerError::HardwareTransformUnavailable(
            "MFCreateDXGIDeviceManager returned None".to_string(),
        )
    })?;

    unsafe {
        dxgi_manager.ResetDevice(&device, reset_token).map_err(|e| {
            TrimmerError::HardwareTransformUnavailable(format!(
                "IMFDXGIDeviceManager::ResetDevice failed: {:?}",
                e
            ))
        })?;
    }

    Ok(ExportD3D11Resources {
        device,
        dxgi_manager,
    })
}

fn unpack_u32_pair(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32)
}

fn subtype_label(guid: &GUID) -> &'static str {
    if *guid == MFVideoFormat_NV12 {
        "NV12"
    } else if *guid == MFVideoFormat_RGB32 {
        "RGB32"
    } else if *guid == MFVideoFormat_ARGB32 {
        "ARGB32"
    } else {
        "OTHER"
    }
}

fn create_source_reader(
    source_path: &Path,
    use_hardware: bool,
    dxgi_manager: Option<&IMFDXGIDeviceManager>,
) -> Result<IMFSourceReader, TrimmerError> {
    create_source_reader_with_video_processing(source_path, use_hardware, dxgi_manager, false)
}

fn create_source_reader_with_video_processing(
    source_path: &Path,
    use_hardware: bool,
    dxgi_manager: Option<&IMFDXGIDeviceManager>,
    enable_video_processing: bool,
) -> Result<IMFSourceReader, TrimmerError> {
    let path_str = crate::mf::path_to_mf_url_string(source_path)
        .ok_or_else(|| TrimmerError::SourceOpenFailed("Invalid UTF-8 source path".to_string()))?;
    let h_path = HSTRING::from(path_str.as_str());

    let mut attrs: Option<IMFAttributes> = None;
    unsafe {
        MFCreateAttributes(&mut attrs, 4).map_err(|e| {
            TrimmerError::SourceOpenFailed(format!("MFCreateAttributes failed: {:?}", e))
        })?;
    }
    let attrs = attrs.ok_or_else(|| {
        TrimmerError::SourceOpenFailed("MFCreateAttributes returned None".to_string())
    })?;

    unsafe {
        let hw_flag = if use_hardware { 1 } else { 0 };
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hw_flag);
        if let Some(mgr) = dxgi_manager {
            // Hardware-capable DXVA policy: bind IMFDXGIDeviceManager and explicitly enable
            // DXVA (`MF_SOURCE_READER_DISABLE_DXVA = 0`).
            // Note: MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING is mutually exclusive with
            // MF_SOURCE_READER_D3D_MANAGER (returns E_INVALIDARG); only enable
            // MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING as a color-conversion fallback
            // when native NV12/RGB32 negotiation fails without it, and never set MF_MT_FRAME_RATE
            // on Source Reader output so VFR cadence is preserved.
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 0);
            if enable_video_processing {
                let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1);
            }
            attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, mgr).map_err(|e| {
                TrimmerError::HardwareTransformUnavailable(format!(
                    "MF_SOURCE_READER_D3D_MANAGER binding failed: {:?}",
                    e
                ))
            })?;
        } else {
            // No D3D device manager is attached, so DXVA is unavailable through this Source Reader
            // configuration. Note: Media Foundation ignores `MF_SOURCE_READER_DISABLE_DXVA` when
            // `MF_SOURCE_READER_D3D_MANAGER` is not supplied; we still set it to 1 alongside
            // omitting `MF_SOURCE_READER_D3D_MANAGER` for explicitness.
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 1);
            if enable_video_processing {
                let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
            }
        }

        MFCreateSourceReaderFromURL(PCWSTR(h_path.as_ptr()), Some(&attrs))
            .map_err(|e| TrimmerError::SourceOpenFailed(format!("MFCreateSourceReaderFromURL failed: {:?}", e)))
    }
}

struct DiscoveredStreams {
    properties: SourceMediaProperties,
    video_stream_index: u32,
    audio_stream_index: Option<u32>,
    has_explicit_frame_rate: bool,
}

fn discover_streams(reader: &IMFSourceReader) -> Result<DiscoveredStreams, TrimmerError> {
    let duration_100ns = unsafe {
        reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|prop| i64::try_from(&prop).ok())
            .unwrap_or(0)
    };

    let mut video_stream_index: Option<u32> = None;
    let mut audio_stream_index: Option<u32> = None;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps_num = 30u32;
    let mut fps_den = 1u32;
    let mut has_explicit_frame_rate = false;
    let mut audio_sample_rate = None;
    let mut audio_channels = None;

    for stream_idx in 0..32u32 {
        let native_type = match unsafe { reader.GetNativeMediaType(stream_idx, 0) } {
            Ok(mt) => mt,
            Err(_) => break,
        };
        let major = match unsafe { native_type.GetGUID(&MF_MT_MAJOR_TYPE) } {
            Ok(g) => g,
            Err(_) => continue,
        };

        if major == MFMediaType_Video && video_stream_index.is_none() {
            video_stream_index = Some(stream_idx);
            if let Ok(packed_size) = unsafe { native_type.GetUINT64(&MF_MT_FRAME_SIZE) } {
                let (w, h) = unpack_u32_pair(packed_size);
                width = w;
                height = h;
            }
            if let Ok(packed_fps) = unsafe { native_type.GetUINT64(&MF_MT_FRAME_RATE) } {
                let (num, den) = unpack_u32_pair(packed_fps);
                if num > 0 && den > 0 {
                    fps_num = num;
                    fps_den = den;
                    has_explicit_frame_rate = true;
                }
            }
        } else if major == MFMediaType_Audio && audio_stream_index.is_none() {
            audio_stream_index = Some(stream_idx);
            audio_sample_rate = unsafe { native_type.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.ok();
            audio_channels = unsafe { native_type.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.ok();
        }
    }

    let video_idx = video_stream_index.ok_or(TrimmerError::MissingVideoStream)?;
    if width == 0 || height == 0 {
        return Err(TrimmerError::UnsupportedMediaType(
            "Video stream has invalid 0x0 frame dimensions".to_string(),
        ));
    }

    unsafe {
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .map_err(|e| TrimmerError::DecodeFailed(format!("Deselect streams failed: {:?}", e)))?;
        reader
            .SetStreamSelection(video_idx, true)
            .map_err(|e| TrimmerError::DecodeFailed(format!("Select video stream failed: {:?}", e)))?;
        if let Some(a_idx) = audio_stream_index {
            reader
                .SetStreamSelection(a_idx, true)
                .map_err(|e| TrimmerError::DecodeFailed(format!("Select audio stream failed: {:?}", e)))?;
        }
    }

    Ok(DiscoveredStreams {
        properties: SourceMediaProperties {
            duration_100ns,
            width,
            height,
            fps_num,
            fps_den,
            has_audio: audio_stream_index.is_some(),
            audio_sample_rate,
            audio_channels,
        },
        video_stream_index: video_idx,
        audio_stream_index,
        has_explicit_frame_rate,
    })
}

/// Inspect an MP4 file's media streams and duration directly via Media Foundation `IMFSourceReader`.
pub fn inspect_mp4_via_media_foundation(path: &Path) -> Result<SourceMediaProperties, TrimmerError> {
    if !path.is_file() {
        return Err(TrimmerError::SourceNotFound(path.to_path_buf()));
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let _mf_ctx = MediaFoundationContext::init()
        .map_err(|e| TrimmerError::SourceOpenFailed(e.to_string()))?;

    let reader = create_source_reader(path, false, None)?;
    let discovered = discover_streams(&reader)?;
    Ok(discovered.properties)
}

struct NegotiatedVideoType {
    subtype: GUID,
    stride: Option<i32>,
}

fn negotiate_reader_types(
    reader: &IMFSourceReader,
    video_idx: u32,
    audio_idx: Option<u32>,
) -> Result<NegotiatedVideoType, TrimmerError> {
    negotiate_reader_types_with_options(reader, video_idx, audio_idx, true)
}

fn negotiate_reader_types_with_options(
    reader: &IMFSourceReader,
    video_idx: u32,
    audio_idx: Option<u32>,
    allow_nv12: bool,
) -> Result<NegotiatedVideoType, TrimmerError> {
    let candidates: &[GUID] = if allow_nv12 {
        &[MFVideoFormat_NV12, MFVideoFormat_RGB32]
    } else {
        &[MFVideoFormat_RGB32]
    };
    let mut negotiated_subtype = None;
    for &candidate in candidates {
        let mt = unsafe { MFCreateMediaType() }.map_err(|e| {
            TrimmerError::UnsupportedMediaType(format!("MFCreateMediaType failed: {:?}", e))
        })?;
        unsafe {
            let _ = mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
            let _ = mt.SetGUID(&MF_MT_SUBTYPE, &candidate);
        }
        if unsafe { reader.SetCurrentMediaType(video_idx, None, &mt) }.is_ok() {
            negotiated_subtype = Some(candidate);
            break;
        }
    }

    let subtype = negotiated_subtype.ok_or_else(|| {
        TrimmerError::UnsupportedMediaType(
            "Decoder could not negotiate NV12 or RGB32 video output".to_string(),
        )
    })?;

    let current_video = unsafe { reader.GetCurrentMediaType(video_idx) }.map_err(|e| {
        TrimmerError::UnsupportedMediaType(format!("GetCurrentMediaType(video) failed: {:?}", e))
    })?;
    let actual_subtype = unsafe { current_video.GetGUID(&MF_MT_SUBTYPE) }.unwrap_or(subtype);
    let stride = unsafe { current_video.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .ok()
        .map(|v| v as i32);

    if let Some(a_idx) = audio_idx {
        let audio_cfg = AudioEncoderConfig::default();
        let block_align = audio_cfg.channels * (audio_cfg.bits_per_sample / 8);
        let avg_bytes = audio_cfg.sample_rate * block_align;
        let mt = unsafe { MFCreateMediaType() }.map_err(|e| {
            TrimmerError::UnsupportedMediaType(format!("MFCreateMediaType(audio) failed: {:?}", e))
        })?;
        unsafe {
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio major type: {:?}", e)))?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio PCM subtype: {:?}", e)))?;
            mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, audio_cfg.channels)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio channels: {:?}", e)))?;
            mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio_cfg.sample_rate)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio sample rate: {:?}", e)))?;
            mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, audio_cfg.bits_per_sample)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio bits/sample: {:?}", e)))?;
            mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio block align: {:?}", e)))?;
            mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg_bytes)
                .map_err(|e| TrimmerError::UnsupportedMediaType(format!("Audio avg bytes: {:?}", e)))?;

            reader.SetCurrentMediaType(a_idx, None, &mt).map_err(|e| {
                TrimmerError::UnsupportedMediaType(format!(
                    "Decoder could not negotiate 48kHz stereo 16-bit PCM audio output: {:?}",
                    e
                ))
            })?;
        }
    }

    Ok(NegotiatedVideoType {
        subtype: actual_subtype,
        stride,
    })
}

fn collect_reader_transforms(
    reader: &IMFSourceReader,
    video_idx: u32,
    audio_idx: Option<u32>,
) -> Vec<ActiveTransformRecord> {
    let mut records = Vec::new();
    let Ok(reader_ex) = reader.cast::<IMFSourceReaderEx>() else {
        return records;
    };

    let mut streams = vec![(video_idx, "Video")];
    if let Some(a_idx) = audio_idx {
        streams.push((a_idx, "Audio"));
    }

    for (s_idx, s_kind) in streams {
        let mut t_idx = 0u32;
        loop {
            let mut category = GUID::zeroed();
            let mut transform: Option<IMFTransform> = None;
            let hr = unsafe {
                reader_ex.GetTransformForStream(
                    s_idx,
                    t_idx,
                    Some(&mut category),
                    &mut transform,
                )
            };
            if hr.is_err() {
                break;
            }
            if let Some(t) = transform {
                records.push(inspect_imf_transform(s_idx, s_kind, t_idx, category, &t));
            }
            t_idx += 1;
        }
    }
    records
}

fn inspect_sample_memory_kind(sample: &IMFSample, dxgi_count: &mut u64, cpu_count: &mut u64) {
    if let Ok(buf) = unsafe { sample.GetBufferByIndex(0) } {
        if buf.cast::<IMFDXGIBuffer>().is_ok() {
            *dxgi_count += 1;
        } else {
            *cpu_count += 1;
        }
    }
}

/// Copy a DXVA decoder `IMFDXGIBuffer` texture subresource into a standalone D3D11 texture so
/// `IMFSourceReader` cannot overwrite the decoder surface pool while `VideoTrimTracker` holds a
/// lookahead frame or `IMFSinkWriter`'s async hardware encoder queues samples in flight.
fn isolate_dxgi_sample_if_needed(
    sample: IMFSample,
    device: Option<&ID3D11Device>,
    context: Option<&ID3D11DeviceContext>,
) -> Result<IMFSample, TrimmerError> {
    let (Some(dev), Some(ctx)) = (device, context) else {
        return Ok(sample);
    };
    let Ok(buf) = (unsafe { sample.GetBufferByIndex(0) }) else {
        return Ok(sample);
    };
    let Ok(dxgi_buf) = buf.cast::<IMFDXGIBuffer>() else {
        return Ok(sample);
    };

    unsafe {
        let mut raw_tex: *mut std::ffi::c_void = std::ptr::null_mut();
        dxgi_buf
            .GetResource(&ID3D11Texture2D::IID, &mut raw_tex)
            .map_err(|e| {
                TrimmerError::DecodeFailed(format!("IMFDXGIBuffer::GetResource failed: {:?}", e))
            })?;
        if raw_tex.is_null() {
            return Err(TrimmerError::DecodeFailed(
                "IMFDXGIBuffer::GetResource returned null".to_string(),
            ));
        }
        let src_tex = ID3D11Texture2D::from_raw(raw_tex);
        let subresource = dxgi_buf.GetSubresourceIndex().map_err(|e| {
            TrimmerError::DecodeFailed(format!("IMFDXGIBuffer::GetSubresourceIndex failed: {:?}", e))
        })?;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        src_tex.GetDesc(&mut desc);
        desc.MipLevels = 1;
        desc.ArraySize = 1;
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        desc.CPUAccessFlags = 0;
        desc.MiscFlags = 0;

        let mut dst_tex = None;
        if dev.CreateTexture2D(&desc, None, Some(&mut dst_tex)).is_err() {
            desc.BindFlags = 0;
            dev.CreateTexture2D(&desc, None, Some(&mut dst_tex)).map_err(|e| {
                TrimmerError::DecodeFailed(format!("CreateTexture2D(isolate DXVA) failed: {:?}", e))
            })?;
        }
        let dst_tex = dst_tex.ok_or_else(|| {
            TrimmerError::DecodeFailed("CreateTexture2D(isolate DXVA) returned None".to_string())
        })?;

        ctx.CopySubresourceRegion(&dst_tex, 0, 0, 0, 0, &src_tex, subresource, None);

        let new_buf = MFCreateDXGISurfaceBuffer(
            &ID3D11Texture2D::IID,
            &dst_tex,
            0,
            windows::Win32::Foundation::BOOL(0),
        )
        .map_err(|e| {
            TrimmerError::DecodeFailed(format!("MFCreateDXGISurfaceBuffer(isolate) failed: {:?}", e))
        })?;
        let max_len = new_buf.GetMaxLength().map_err(|e| {
            TrimmerError::DecodeFailed(format!("GetMaxLength(isolate) failed: {:?}", e))
        })?;
        new_buf.SetCurrentLength(max_len).map_err(|e| {
            TrimmerError::DecodeFailed(format!("SetCurrentLength(isolate) failed: {:?}", e))
        })?;

        let new_sample = MFCreateSample().map_err(|e| {
            TrimmerError::DecodeFailed(format!("MFCreateSample(isolate) failed: {:?}", e))
        })?;
        new_sample.AddBuffer(&new_buf).map_err(|e| {
            TrimmerError::DecodeFailed(format!("AddBuffer(isolate) failed: {:?}", e))
        })?;
        if let Ok(t) = sample.GetSampleTime() {
            let _ = new_sample.SetSampleTime(t);
        }
        if let Ok(d) = sample.GetSampleDuration() {
            let _ = new_sample.SetSampleDuration(d);
        }
        Ok(new_sample)
    }
}

const TICKS_PER_SEC_I128: i128 = TICKS_PER_SECOND_100NS as i128;
/// Tolerance covering integer 100ns truncation (`<= 1` tick per 48 kHz packet, up to ~2.4 samples)
/// without masking any real audio timeline gap or overlap (`>= 3` samples at 48 kHz).
const AUDIO_TIMESTAMP_TOLERANCE_100NS: i64 = 500;

/// Map a non-negative 100ns duration delta to a sample index using exact integer ceiling division:
/// `ceil(delta_100ns * sample_rate / 10_000_000)`.
///
/// For half-open `[start, end)` audio slicing:
/// - At `start`: gives the first sample index whose timestamp `>= start`.
/// - At `end`: gives the exclusive upper bound index (`i < end_idx <=> timestamp < end`).
pub fn ticks_100ns_to_sample_index_ceil(
    delta_100ns: i64,
    sample_rate: u32,
) -> Result<u64, TrimmerError> {
    if delta_100ns <= 0 {
        return Ok(0);
    }
    if sample_rate == 0 {
        return Err(TrimmerError::UnsupportedMediaType(
            "Audio sample rate must be positive".to_string(),
        ));
    }
    let num = (delta_100ns as i128)
        .checked_mul(sample_rate as i128)
        .and_then(|v| v.checked_add(TICKS_PER_SEC_I128 - 1))
        .ok_or_else(|| TrimmerError::DecodeFailed("Audio sample index overflow".to_string()))?;
    let idx = num / TICKS_PER_SEC_I128;
    u64::try_from(idx)
        .map_err(|_| TrimmerError::DecodeFailed("Audio sample index out of range".to_string()))
}

/// Convert an integer audio frame count at `sample_rate` to 100ns ticks using checked floor division.
pub fn sample_count_to_ticks_100ns(frames: u64, sample_rate: u32) -> Result<i64, TrimmerError> {
    if sample_rate == 0 {
        return Err(TrimmerError::UnsupportedMediaType(
            "Audio sample rate must be positive".to_string(),
        ));
    }
    let ticks = (frames as i128)
        .checked_mul(TICKS_PER_SEC_I128)
        .map(|v| v / (sample_rate as i128))
        .ok_or_else(|| TrimmerError::DecodeFailed("Audio duration tick overflow".to_string()))?;
    i64::try_from(ticks)
        .map_err(|_| TrimmerError::DecodeFailed("Audio duration ticks out of i64 range".to_string()))
}

/// Compute the `[start_idx, end_idx)` frame slice of a decoded PCM buffer starting at `buf_pts_100ns`
/// with `buf_frames` frames that overlaps the half-open interval `[trim_start_100ns, trim_end_100ns)`.
pub fn compute_pcm_buffer_slice(
    buf_pts_100ns: i64,
    buf_frames: u64,
    sample_rate: u32,
    trim_start_100ns: i64,
    trim_end_100ns: i64,
) -> Result<Option<(usize, usize)>, TrimmerError> {
    if buf_frames == 0 || trim_end_100ns <= trim_start_100ns || trim_end_100ns <= buf_pts_100ns {
        return Ok(None);
    }

    let delta_start = trim_start_100ns
        .checked_sub(buf_pts_100ns)
        .ok_or_else(|| TrimmerError::DecodeFailed("Audio start delta overflow".to_string()))?;
    let start_idx = ticks_100ns_to_sample_index_ceil(delta_start, sample_rate)?;
    if start_idx >= buf_frames {
        return Ok(None);
    }

    let end_idx = if trim_end_100ns == i64::MAX {
        buf_frames
    } else {
        let delta_end = trim_end_100ns
            .checked_sub(buf_pts_100ns)
            .ok_or_else(|| TrimmerError::DecodeFailed("Audio end delta overflow".to_string()))?;
        ticks_100ns_to_sample_index_ceil(delta_end, sample_rate)?.min(buf_frames)
    };

    if start_idx >= end_idx {
        return Ok(None);
    }

    let start_usize = usize::try_from(start_idx)
        .map_err(|_| TrimmerError::DecodeFailed("Audio slice start overflow".to_string()))?;
    let end_usize = usize::try_from(end_idx)
        .map_err(|_| TrimmerError::DecodeFailed("Audio slice end overflow".to_string()))?;
    Ok(Some((start_usize, end_usize)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFrameSelection {
    BeforeStart,
    PastEnd,
    Included {
        clamped_source_start_100ns: i64,
        clamped_source_end_100ns: i64,
        out_pts_100ns: i64,
        out_dur_100ns: i64,
        is_preroll_hold: bool,
    },
}

/// Evaluate `[frame_pts_100ns, frame_pts_100ns + frame_dur_100ns)` against `[trim_start_100ns, trim_end_100ns)`
/// and compute the rebased output PTS/duration relative to `trim_start_100ns`.
pub fn compute_video_frame_intersection(
    frame_pts_100ns: i64,
    frame_dur_100ns: i64,
    trim_start_100ns: i64,
    trim_end_100ns: i64,
) -> Result<VideoFrameSelection, TrimmerError> {
    if frame_dur_100ns <= 0 {
        return Err(TrimmerError::DecodeFailed(format!(
            "Invalid non-positive video frame duration: {}",
            frame_dur_100ns
        )));
    }
    let frame_end = frame_pts_100ns
        .checked_add(frame_dur_100ns)
        .ok_or_else(|| TrimmerError::DecodeFailed("Video frame end timestamp overflow".to_string()))?;

    if frame_end <= trim_start_100ns {
        return Ok(VideoFrameSelection::BeforeStart);
    }
    if frame_pts_100ns >= trim_end_100ns {
        return Ok(VideoFrameSelection::PastEnd);
    }

    let is_preroll_hold = frame_pts_100ns < trim_start_100ns;
    let clamped_start = frame_pts_100ns.max(trim_start_100ns);
    let clamped_end = frame_end.min(trim_end_100ns);
    let out_dur = clamped_end
        .checked_sub(clamped_start)
        .ok_or_else(|| TrimmerError::DecodeFailed("Video output duration overflow".to_string()))?;
    let out_pts = clamped_start
        .checked_sub(trim_start_100ns)
        .ok_or_else(|| TrimmerError::DecodeFailed("Video output PTS rebase overflow".to_string()))?;

    Ok(VideoFrameSelection::Included {
        clamped_source_start_100ns: clamped_start,
        clamped_source_end_100ns: clamped_end,
        out_pts_100ns: out_pts,
        out_dur_100ns: out_dur,
        is_preroll_hold,
    })
}

struct PendingVideoFrame {
    sample: IMFSample,
    pts_100ns: i64,
    raw_duration_100ns: Option<i64>,
}

/// Inter-frame delta spread threshold (2 ms) above which decoded source video is treated as
/// nonuniform VFR rather than integer-tick rounding of a constant frame rate.
const VFR_NONUNIFORM_DELTA_THRESHOLD_100NS: i64 = 20_000;

struct VideoTrimTracker {
    source_start_100ns: i64,
    source_end_100ns: i64,
    nominal_frame_dur_100ns: Option<i64>,
    pending: Option<PendingVideoFrame>,
    last_positive_delta_100ns: Option<i64>,
    min_source_delta_100ns: Option<i64>,
    max_source_delta_100ns: Option<i64>,
    prev_out_pts_100ns: Option<i64>,
    effective_source_start_100ns: Option<i64>,
    effective_source_end_100ns: i64,
    output_start_100ns: Option<i64>,
    output_duration_100ns: i64,
    preroll_frames_discarded: u64,
    used_preroll_hold_frame: bool,
    inferred_video_durations: u64,
}

impl VideoTrimTracker {
    fn new(
        source_start_100ns: i64,
        source_end_100ns: i64,
        nominal_frame_dur_100ns: Option<i64>,
    ) -> Self {
        Self {
            source_start_100ns,
            source_end_100ns,
            nominal_frame_dur_100ns,
            pending: None,
            last_positive_delta_100ns: None,
            min_source_delta_100ns: None,
            max_source_delta_100ns: None,
            prev_out_pts_100ns: None,
            effective_source_start_100ns: None,
            effective_source_end_100ns: source_start_100ns,
            output_start_100ns: None,
            output_duration_100ns: 0,
            preroll_frames_discarded: 0,
            used_preroll_hold_frame: false,
            inferred_video_durations: 0,
        }
    }

    fn is_source_vfr(&self) -> bool {
        match (self.min_source_delta_100ns, self.max_source_delta_100ns) {
            (Some(min_d), Some(max_d)) => max_d.saturating_sub(min_d) > VFR_NONUNIFORM_DELTA_THRESHOLD_100NS,
            _ => false,
        }
    }

    fn push_sample(
        &mut self,
        sample: IMFSample,
        pts_100ns: i64,
        raw_duration_100ns: Option<i64>,
        encoder: &mut Mp4VideoEncoder,
    ) -> Result<bool, TrimmerError> {
        if let Some(prev) = self.pending.take() {
            if pts_100ns <= prev.pts_100ns {
                return Err(TrimmerError::DecodeFailed(format!(
                    "Unexpected non-monotonic decoded video PTS: prev={}, next={}",
                    prev.pts_100ns, pts_100ns
                )));
            }
            let delta = pts_100ns
                .checked_sub(prev.pts_100ns)
                .ok_or_else(|| TrimmerError::DecodeFailed("Video delta overflow".to_string()))?;
            self.last_positive_delta_100ns = Some(delta);
            self.min_source_delta_100ns = Some(match self.min_source_delta_100ns {
                Some(m) => m.min(delta),
                None => delta,
            });
            self.max_source_delta_100ns = Some(match self.max_source_delta_100ns {
                Some(m) => m.max(delta),
                None => delta,
            });

            let resolved_dur = match prev.raw_duration_100ns {
                Some(d) => d.min(delta),
                None => {
                    self.inferred_video_durations += 1;
                    delta
                }
            };

            let reached_end = self.emit_if_intersecting(prev.sample, prev.pts_100ns, resolved_dur, encoder)?;
            if reached_end || pts_100ns >= self.source_end_100ns {
                return Ok(true);
            }
        } else if pts_100ns >= self.source_end_100ns {
            return Ok(true);
        }

        self.pending = Some(PendingVideoFrame {
            sample,
            pts_100ns,
            raw_duration_100ns,
        });
        Ok(false)
    }

    fn flush_eof(&mut self, encoder: &mut Mp4VideoEncoder) -> Result<(), TrimmerError> {
        if let Some(last) = self.pending.take() {
            let resolved_dur = match last.raw_duration_100ns {
                Some(d) => d,
                None => match self.last_positive_delta_100ns.or(self.nominal_frame_dur_100ns) {
                    Some(d) if d > 0 => {
                        self.inferred_video_durations += 1;
                        d
                    }
                    _ => {
                        return Err(TrimmerError::UnsupportedMediaType(
                            "Cannot establish presentation duration for final decoded video frame"
                                .to_string(),
                        ));
                    }
                },
            };
            let _ = self.emit_if_intersecting(last.sample, last.pts_100ns, resolved_dur, encoder)?;
        }
        Ok(())
    }

    fn emit_if_intersecting(
        &mut self,
        sample: IMFSample,
        pts_100ns: i64,
        dur_100ns: i64,
        encoder: &mut Mp4VideoEncoder,
    ) -> Result<bool, TrimmerError> {
        match compute_video_frame_intersection(
            pts_100ns,
            dur_100ns,
            self.source_start_100ns,
            self.source_end_100ns,
        )? {
            VideoFrameSelection::BeforeStart => {
                self.preroll_frames_discarded += 1;
                Ok(false)
            }
            VideoFrameSelection::PastEnd => Ok(true),
            VideoFrameSelection::Included {
                clamped_source_start_100ns,
                clamped_source_end_100ns,
                out_pts_100ns,
                out_dur_100ns,
                is_preroll_hold,
            } => {
                if let Some(prev_out) = self.prev_out_pts_100ns {
                    if out_pts_100ns <= prev_out {
                        return Err(TrimmerError::DecodeFailed(format!(
                            "Non-monotonic output video PTS: prev_out={}, next_out={}",
                            prev_out, out_pts_100ns
                        )));
                    }
                }
                if self.effective_source_start_100ns.is_none() {
                    self.effective_source_start_100ns = Some(clamped_source_start_100ns);
                    self.output_start_100ns = Some(out_pts_100ns);
                    self.used_preroll_hold_frame = is_preroll_hold;
                }

                unsafe {
                    sample
                        .SetSampleTime(out_pts_100ns)
                        .map_err(|e| TrimmerError::EncodeFailed(format!("SetSampleTime failed: {:?}", e)))?;
                    sample
                        .SetSampleDuration(out_dur_100ns)
                        .map_err(|e| TrimmerError::EncodeFailed(format!("SetSampleDuration failed: {:?}", e)))?;
                }
                encoder
                    .write_video_sample(&sample, out_dur_100ns)
                    .map_err(|e| TrimmerError::EncodeFailed(e.to_string()))?;

                self.prev_out_pts_100ns = Some(out_pts_100ns);
                self.effective_source_end_100ns = clamped_source_end_100ns;
                self.output_duration_100ns = clamped_source_end_100ns
                    .checked_sub(self.source_start_100ns)
                    .ok_or_else(|| {
                        TrimmerError::DecodeFailed("Video output duration overflow".to_string())
                    })?;

                Ok(clamped_source_end_100ns >= self.source_end_100ns)
            }
        }
    }
}

struct AudioSlicerState {
    source_start_100ns: i64,
    source_end_100ns: i64,
    sample_rate: u32,
    channels: u32,
    max_target_frames: Option<u64>,
    has_entered_interval: bool,
    contiguous_anchor_pts_100ns: i64,
    contiguous_frames_since_anchor: u64,
    submitted_frames: u64,
    source_pcm_frames_selected: u64,
    leading_silence_frames_inserted: u64,
    gap_silence_frames_inserted: u64,
    discontinuities_handled: u64,
}

impl AudioSlicerState {
    fn new(
        source_start_100ns: i64,
        source_end_100ns: i64,
        sample_rate: u32,
        channels: u32,
    ) -> Result<Self, TrimmerError> {
        let max_target_frames = if source_end_100ns == i64::MAX {
            None
        } else {
            let span = source_end_100ns
                .checked_sub(source_start_100ns)
                .ok_or_else(|| TrimmerError::DecodeFailed("Audio trim span overflow".to_string()))?;
            Some(ticks_100ns_to_sample_index_ceil(span, sample_rate)?)
        };

        Ok(Self {
            source_start_100ns,
            source_end_100ns,
            sample_rate,
            channels,
            max_target_frames,
            has_entered_interval: false,
            contiguous_anchor_pts_100ns: 0,
            contiguous_frames_since_anchor: 0,
            submitted_frames: 0,
            source_pcm_frames_selected: 0,
            leading_silence_frames_inserted: 0,
            gap_silence_frames_inserted: 0,
            discontinuities_handled: 0,
        })
    }

    fn write_silence_frames(
        &mut self,
        encoder: &mut Mp4VideoEncoder,
        frames: u64,
    ) -> Result<(), TrimmerError> {
        if frames == 0 {
            return Ok(());
        }
        let chunk_frames = 4096usize;
        let ch = self.channels as usize;
        let zero_chunk = vec![0i16; chunk_frames * ch];
        let mut remaining = frames as usize;
        while remaining > 0 {
            let n = remaining.min(chunk_frames);
            encoder
                .write_audio_i16_samples(&zero_chunk[..n * ch])
                .map_err(|e| TrimmerError::EncodeFailed(e.to_string()))?;
            remaining -= n;
        }
        self.submitted_frames = self
            .submitted_frames
            .checked_add(frames)
            .ok_or_else(|| TrimmerError::DecodeFailed("Audio frame counter overflow".to_string()))?;
        Ok(())
    }

    fn process_pcm_buffer(
        &mut self,
        buf_pts_100ns: i64,
        pcm_i16: &[i16],
        encoder: &mut Mp4VideoEncoder,
    ) -> Result<bool, TrimmerError> {
        let ch = self.channels as usize;
        if ch == 0 || pcm_i16.len() % ch != 0 {
            return Err(TrimmerError::DecodeFailed(format!(
                "PCM sample buffer length {} is not aligned to {} channels",
                pcm_i16.len(),
                self.channels
            )));
        }
        let buf_frames = (pcm_i16.len() / ch) as u64;
        if buf_frames == 0 {
            return Ok(false);
        }

        if self.has_entered_interval {
            let elapsed = sample_count_to_ticks_100ns(
                self.contiguous_frames_since_anchor,
                self.sample_rate,
            )?;
            let expected_pts = self
                .contiguous_anchor_pts_100ns
                .checked_add(elapsed)
                .ok_or_else(|| {
                    TrimmerError::DecodeFailed("Expected audio PTS overflow".to_string())
                })?;

            let backward_limit = expected_pts
                .checked_sub(AUDIO_TIMESTAMP_TOLERANCE_100NS)
                .unwrap_or(i64::MIN);
            if buf_pts_100ns < backward_limit {
                return Err(TrimmerError::DecodeFailed(format!(
                    "Unexpected audio buffer timestamp overlap/regression: expected >= {}, got {}",
                    expected_pts, buf_pts_100ns
                )));
            }

            let forward_limit = expected_pts
                .checked_add(AUDIO_TIMESTAMP_TOLERANCE_100NS)
                .unwrap_or(i64::MAX);
            if buf_pts_100ns > forward_limit {
                let gap_end = buf_pts_100ns.min(self.source_end_100ns);
                if gap_end > self.source_start_100ns {
                    let delta = gap_end
                        .checked_sub(self.source_start_100ns)
                        .ok_or_else(|| {
                            TrimmerError::DecodeFailed("Audio gap end delta overflow".to_string())
                        })?;
                    let mut target_sample =
                        ticks_100ns_to_sample_index_ceil(delta, self.sample_rate)?;
                    if let Some(max_f) = self.max_target_frames {
                        target_sample = target_sample.min(max_f);
                    }
                    let gap_frames = target_sample.saturating_sub(self.submitted_frames);
                    if gap_frames > 0 {
                        self.write_silence_frames(encoder, gap_frames)?;
                        self.gap_silence_frames_inserted = self
                            .gap_silence_frames_inserted
                            .checked_add(gap_frames)
                            .ok_or_else(|| {
                                TrimmerError::DecodeFailed("Audio gap silence overflow".to_string())
                            })?;
                        self.discontinuities_handled += 1;
                    }
                }
                self.contiguous_anchor_pts_100ns = buf_pts_100ns;
                self.contiguous_frames_since_anchor = buf_frames;
            } else {
                self.contiguous_frames_since_anchor = self
                    .contiguous_frames_since_anchor
                    .checked_add(buf_frames)
                    .ok_or_else(|| {
                        TrimmerError::DecodeFailed("Audio contiguous frame counter overflow".to_string())
                    })?;
            }
        }

        let Some((s_idx, e_idx)) = compute_pcm_buffer_slice(
            buf_pts_100ns,
            buf_frames,
            self.sample_rate,
            self.source_start_100ns,
            self.source_end_100ns,
        )?
        else {
            return Ok(buf_pts_100ns >= self.source_end_100ns);
        };

        if !self.has_entered_interval {
            self.has_entered_interval = true;
            self.contiguous_anchor_pts_100ns = buf_pts_100ns;
            self.contiguous_frames_since_anchor = buf_frames;

            let seg_offset_100ns = sample_count_to_ticks_100ns(s_idx as u64, self.sample_rate)?;
            let seg_start_100ns = buf_pts_100ns
                .checked_add(seg_offset_100ns)
                .ok_or_else(|| {
                    TrimmerError::DecodeFailed("Audio segment start PTS overflow".to_string())
                })?;

            let leading_threshold = self
                .source_start_100ns
                .checked_add(AUDIO_TIMESTAMP_TOLERANCE_100NS)
                .unwrap_or(i64::MAX);
            if seg_start_100ns > leading_threshold {
                let delta = seg_start_100ns
                    .checked_sub(self.source_start_100ns)
                    .ok_or_else(|| {
                        TrimmerError::DecodeFailed("Audio leading offset delta overflow".to_string())
                    })?;
                let mut leading_frames =
                    ticks_100ns_to_sample_index_ceil(delta, self.sample_rate)?;
                if let Some(max_f) = self.max_target_frames {
                    leading_frames = leading_frames.min(max_f);
                }
                if leading_frames > 0 {
                    self.write_silence_frames(encoder, leading_frames)?;
                    self.leading_silence_frames_inserted = self
                        .leading_silence_frames_inserted
                        .checked_add(leading_frames)
                        .ok_or_else(|| {
                            TrimmerError::DecodeFailed("Audio leading silence overflow".to_string())
                        })?;
                }
            }
        }

        let requested_take = e_idx - s_idx;
        let take_frames = match self.max_target_frames {
            Some(max_f) => requested_take.min(max_f.saturating_sub(self.submitted_frames) as usize),
            None => requested_take,
        };

        if take_frames > 0 {
            let slice_end = s_idx + take_frames;
            encoder
                .write_audio_i16_samples(&pcm_i16[s_idx * ch..slice_end * ch])
                .map_err(|e| TrimmerError::EncodeFailed(e.to_string()))?;
            let added = take_frames as u64;
            self.submitted_frames = self
                .submitted_frames
                .checked_add(added)
                .ok_or_else(|| TrimmerError::DecodeFailed("Audio submitted frames overflow".to_string()))?;
            self.source_pcm_frames_selected = self
                .source_pcm_frames_selected
                .checked_add(added)
                .ok_or_else(|| TrimmerError::DecodeFailed("Audio selected frames overflow".to_string()))?;
        }

        let reached_end = self
            .max_target_frames
            .map(|max_f| self.submitted_frames >= max_f)
            .unwrap_or(false)
            || buf_pts_100ns >= self.source_end_100ns;
        Ok(reached_end)
    }
}

fn process_decoded_audio_sample(
    slicer: &mut AudioSlicerState,
    encoder: &mut Mp4VideoEncoder,
    sample: &IMFSample,
    fallback_pts_100ns: i64,
) -> Result<bool, TrimmerError> {
    let buf_pts_100ns = unsafe { sample.GetSampleTime() }.unwrap_or(fallback_pts_100ns);
    let buffer = unsafe {
        sample.ConvertToContiguousBuffer().map_err(|e| {
            TrimmerError::DecodeFailed(format!("Audio ConvertToContiguousBuffer failed: {:?}", e))
        })?
    };

    let mut p_data: *mut u8 = std::ptr::null_mut();
    let mut cur_len = 0u32;
    unsafe {
        buffer
            .Lock(&mut p_data, None, Some(&mut cur_len))
            .map_err(|e| TrimmerError::DecodeFailed(format!("Audio buffer Lock failed: {:?}", e)))?;
    }

    let bytes_per_frame = (slicer.channels as usize) * std::mem::size_of::<i16>();
    if (cur_len as usize) % bytes_per_frame != 0 {
        unsafe {
            let _ = buffer.Unlock();
        }
        return Err(TrimmerError::DecodeFailed(format!(
            "Audio PCM buffer byte length {} is not aligned to {} bytes/frame",
            cur_len, bytes_per_frame
        )));
    }

    let sample_count = (cur_len as usize) / std::mem::size_of::<i16>();
    let mut pcm_i16 = vec![0i16; sample_count];
    if sample_count > 0 && !p_data.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(
                p_data,
                pcm_i16.as_mut_ptr() as *mut u8,
                sample_count * std::mem::size_of::<i16>(),
            );
        }
    }

    unsafe {
        let _ = buffer.Unlock();
    }

    slicer.process_pcm_buffer(buf_pts_100ns, &pcm_i16, encoder)
}

/// Classify decoder/encoder transform telemetry without conflating `MFT_ENUM_HARDWARE_URL_Attribute`
/// presence, DXVA configuration/activation, and `IMFDXGIBuffer` sample backing.
#[allow(clippy::too_many_arguments)]
pub fn classify_transform_telemetry(
    hardware_preference: HardwarePreference,
    use_hardware: bool,
    hardware_d3d11_initialized: bool,
    source_reader_has_d3d_manager: bool,
    dxva_enabled: bool,
    dxva_activation_confirmed: bool,
    used_software_fallback: bool,
    fallback_reason: Option<String>,
    negotiated_video_subtype: String,
    decoder_transforms: Vec<ActiveTransformRecord>,
    encoder_transforms: Vec<ActiveTransformRecord>,
    dxgi_buffer_samples: u64,
    cpu_memory_samples: u64,
) -> TransformTelemetry {
    let hardware_requested = hardware_preference != HardwarePreference::Software;
    let dxva_config = if !source_reader_has_d3d_manager {
        DxvaConfigMode::UnavailableNoD3dManager
    } else if dxva_enabled {
        DxvaConfigMode::EnabledRequested
    } else {
        DxvaConfigMode::Disabled
    };
    let dxva_activation = match dxva_config {
        DxvaConfigMode::UnavailableNoD3dManager => DxvaActivationStatus::Unavailable,
        DxvaConfigMode::Disabled => DxvaActivationStatus::Disabled,
        DxvaConfigMode::EnabledRequested if dxva_activation_confirmed => {
            DxvaActivationStatus::Confirmed
        }
        DxvaConfigMode::EnabledRequested => DxvaActivationStatus::Unknown,
    };

    let any_dec_hw_mft = decoder_transforms
        .iter()
        .any(|t| t.stream_kind == "Video" && t.hardware_mft_confirmed);
    let any_enc_hw_mft = encoder_transforms
        .iter()
        .any(|t| t.stream_kind == "Video" && t.hardware_mft_confirmed);

    let decoder_hardware_mft = if any_dec_hw_mft {
        HardwareMftStatus::Confirmed
    } else {
        HardwareMftStatus::NotConfirmed
    };
    let encoder_hardware_mft = if any_enc_hw_mft {
        HardwareMftStatus::Confirmed
    } else {
        HardwareMftStatus::NotConfirmed
    };

    let any_hw_mft_anywhere = decoder_transforms.iter().any(|t| t.hardware_mft_confirmed)
        || encoder_transforms.iter().any(|t| t.hardware_mft_confirmed);

    let software_mode_audit = if !use_hardware {
        if any_hw_mft_anywhere {
            SoftwareModeAuditStatus::HardwareMftObservedUnexpectedly
        } else {
            SoftwareModeAuditStatus::NoHardwareMftObserved
        }
    } else {
        SoftwareModeAuditStatus::NotApplicable
    };

    TransformTelemetry {
        hardware_preference,
        hardware_requested,
        hardware_d3d11_initialized,
        source_reader_has_d3d_manager,
        dxva_config,
        dxva_activation,
        decoder_hardware_mft,
        encoder_hardware_mft,
        samples_backed_by_dxgi_buffer: dxgi_buffer_samples > 0,
        used_software_fallback,
        fallback_reason,
        software_mode_audit,
        negotiated_video_subtype,
        decoder_transforms,
        encoder_transforms,
        dxgi_buffer_samples,
        cpu_memory_samples,
    }
}

struct ProbedSample {
    stream_index: u32,
    flags: u32,
    timestamp: i64,
    sample: Option<IMFSample>,
}

struct SourceTimelineOrigin {
    origin_100ns: i64,
    first_video_pts_100ns: Option<i64>,
    first_audio_pts_100ns: Option<i64>,
    buffered_samples: VecDeque<ProbedSample>,
}

fn probe_source_timeline_origin(
    reader: &IMFSourceReader,
    video_idx: u32,
    audio_idx: Option<u32>,
) -> Result<SourceTimelineOrigin, TrimmerError> {
    let mut first_video_pts: Option<i64> = None;
    let mut first_audio_pts: Option<i64> = None;
    let mut video_eof = false;
    let mut audio_eof = audio_idx.is_none();
    let mut buffered = VecDeque::new();

    while !( (first_video_pts.is_some() || video_eof) && (first_audio_pts.is_some() || audio_eof) ) {
        if first_video_pts.is_some() && buffered.len() >= 120 {
            break;
        }
        let mut actual_stream = 0u32;
        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample: Option<IMFSample> = None;

        unsafe {
            reader
                .ReadSample(
                    MF_SOURCE_READER_ANY_STREAM.0 as u32,
                    0,
                    Some(&mut actual_stream),
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
                .map_err(|e| TrimmerError::DecodeFailed(format!("Origin probe ReadSample failed: {:?}", e)))?;
        }

        if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
            return Err(TrimmerError::DecodeFailed(format!(
                "SourceReader stream {} reported MF_SOURCE_READERF_ERROR during timeline probe",
                actual_stream
            )));
        }

        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            if actual_stream == video_idx {
                video_eof = true;
            } else if Some(actual_stream) == audio_idx {
                audio_eof = true;
            }
        }

        if let Some(ref s) = sample {
            let pts = unsafe { s.GetSampleTime() }.unwrap_or(timestamp);
            if actual_stream == video_idx && first_video_pts.is_none() {
                first_video_pts = Some(pts);
            } else if Some(actual_stream) == audio_idx && first_audio_pts.is_none() {
                first_audio_pts = Some(pts);
            }
        }

        buffered.push_back(ProbedSample {
            stream_index: actual_stream,
            flags,
            timestamp,
            sample,
        });
    }

    let origin_100ns = match (first_video_pts, first_audio_pts) {
        (Some(v), Some(a)) => {
            if v >= 0 && a < 0 {
                v
            } else if a >= 0 && v < 0 {
                a
            } else {
                v.min(a)
            }
        }
        (Some(v), None) => v,
        (None, _) => {
            return Err(TrimmerError::DecodeFailed(
                "Source video stream yielded 0 decoded frames".to_string(),
            ));
        }
    };

    Ok(SourceTimelineOrigin {
        origin_100ns,
        first_video_pts_100ns: first_video_pts,
        first_audio_pts_100ns: first_audio_pts,
        buffered_samples: buffered,
    })
}

#[derive(Debug, Clone, Copy)]
struct ElstEntry {
    media_time: i64,
    media_rate_int: i16,
    media_rate_frac: i16,
}

fn read_moov_box_from_file(path: &Path) -> Result<Option<Vec<u8>>, TrimmerError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut offset = 0u64;
    while offset + 8 <= file_len {
        file.seek(SeekFrom::Start(offset))?;
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let sz32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = &hdr[4..8];
        let (hdr_len, total_size) = if sz32 == 1 {
            let mut ext = [0u8; 8];
            if file.read_exact(&mut ext).is_err() {
                break;
            }
            (16u64, u64::from_be_bytes(ext))
        } else if sz32 == 0 {
            (8u64, file_len.saturating_sub(offset))
        } else {
            (8u64, sz32)
        };
        if total_size < hdr_len || offset.saturating_add(total_size) > file_len {
            break;
        }
        if box_type == b"moov" {
            let payload_len = (total_size - hdr_len).min(16 * 1024 * 1024) as usize;
            let mut buf = vec![0u8; payload_len];
            file.read_exact(&mut buf)?;
            return Ok(Some(buf));
        }
        offset += total_size;
    }
    Ok(None)
}

fn parse_elst_entries(body: &[u8]) -> Result<Vec<ElstEntry>, TrimmerError> {
    if body.len() < 8 {
        return Err(TrimmerError::UnsupportedMediaType(
            "Malformed MP4 elst box".to_string(),
        ));
    }
    let version = body[0];
    let count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
    let mut entries = Vec::with_capacity(count.min(16));
    let mut pos = 8usize;
    for _ in 0..count {
        if version == 0 {
            if pos + 12 > body.len() {
                return Err(TrimmerError::UnsupportedMediaType(
                    "Truncated MP4 elst v0 entry".to_string(),
                ));
            }
            let media_time = i32::from_be_bytes([body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]]) as i64;
            let media_rate_int = i16::from_be_bytes([body[pos + 8], body[pos + 9]]);
            let media_rate_frac = i16::from_be_bytes([body[pos + 10], body[pos + 11]]);
            entries.push(ElstEntry {
                media_time,
                media_rate_int,
                media_rate_frac,
            });
            pos += 12;
        } else if version == 1 {
            if pos + 20 > body.len() {
                return Err(TrimmerError::UnsupportedMediaType(
                    "Truncated MP4 elst v1 entry".to_string(),
                ));
            }
            let media_time = i64::from_be_bytes([
                body[pos + 8],
                body[pos + 9],
                body[pos + 10],
                body[pos + 11],
                body[pos + 12],
                body[pos + 13],
                body[pos + 14],
                body[pos + 15],
            ]);
            let media_rate_int = i16::from_be_bytes([body[pos + 16], body[pos + 17]]);
            let media_rate_frac = i16::from_be_bytes([body[pos + 18], body[pos + 19]]);
            entries.push(ElstEntry {
                media_time,
                media_rate_int,
                media_rate_frac,
            });
            pos += 20;
        } else {
            return Err(TrimmerError::UnsupportedMediaType(format!(
                "Unsupported MP4 elst box version {}",
                version
            )));
        }
    }
    Ok(entries)
}

/// Inspect MP4 `moov -> trak -> edts -> elst` boxes and reject nontrivial edit lists that
/// Media Foundation's `IMFSourceReader` does not apply (`media_time > 0`, `rate != 1.0`,
/// or multi-segment edits other than a single leading empty-dwell entry followed by `media_time == 0`).
///
/// Normal OpenScreenRec recordings omit `elst` completely and pass immediately.
fn validate_mp4_edit_lists(path: &Path) -> Result<bool, TrimmerError> {
    let Some(moov) = read_moov_box_from_file(path)? else {
        return Ok(false);
    };

    fn walk_moov(slice: &[u8], depth: u8, any_elst: &mut bool) -> Result<(), TrimmerError> {
        if depth > 4 {
            return Ok(());
        }
        let mut offset = 0usize;
        while offset + 8 <= slice.len() {
            let size32 = u32::from_be_bytes([
                slice[offset],
                slice[offset + 1],
                slice[offset + 2],
                slice[offset + 3],
            ]) as usize;
            let box_type = &slice[offset + 4..offset + 8];
            let (hdr, total) = if size32 == 1 && offset + 16 <= slice.len() {
                let sz64 = u64::from_be_bytes([
                    slice[offset + 8],
                    slice[offset + 9],
                    slice[offset + 10],
                    slice[offset + 11],
                    slice[offset + 12],
                    slice[offset + 13],
                    slice[offset + 14],
                    slice[offset + 15],
                ]) as usize;
                (16usize, sz64)
            } else if size32 == 0 {
                (8usize, slice.len() - offset)
            } else {
                (8usize, size32)
            };
            if total < hdr || offset + total > slice.len() {
                break;
            }
            let body = &slice[offset + hdr..offset + total];
            if box_type == b"elst" {
                *any_elst = true;
                let entries = parse_elst_entries(body)?;
                let is_compatible = match entries.as_slice() {
                    [] => true,
                    [e] => e.media_time == 0 && e.media_rate_int == 1 && e.media_rate_frac == 0,
                    [e0, e1] => {
                        e0.media_time == -1
                            && e0.media_rate_int == 1
                            && e0.media_rate_frac == 0
                            && e1.media_time == 0
                            && e1.media_rate_int == 1
                            && e1.media_rate_frac == 0
                    }
                    _ => false,
                };
                if !is_compatible {
                    return Err(TrimmerError::UnsupportedMediaType(format!(
                        "Source MP4 contains a nontrivial edit list (elst) with {} entries (e.g. non-zero media_time or rate) that Media Foundation IMFSourceReader does not apply cleanly",
                        entries.len()
                    )));
                }
            } else if matches!(box_type, b"trak" | b"edts") {
                walk_moov(body, depth + 1, any_elst)?;
            }
            offset += total;
        }
        Ok(())
    }

    let mut any_elst = false;
    walk_moov(&moov, 0, &mut any_elst)?;
    Ok(any_elst)
}

fn mp4_contains_elst_in_moov(path: &Path) -> bool {
    let Ok(Some(moov)) = read_moov_box_from_file(path) else {
        return false;
    };
    fn scan(slice: &[u8], depth: u8) -> bool {
        if depth > 4 {
            return false;
        }
        let mut offset = 0usize;
        while offset + 8 <= slice.len() {
            let size32 = u32::from_be_bytes([
                slice[offset],
                slice[offset + 1],
                slice[offset + 2],
                slice[offset + 3],
            ]) as usize;
            let box_type = &slice[offset + 4..offset + 8];
            let (hdr, total) = if size32 == 1 && offset + 16 <= slice.len() {
                let sz64 = u64::from_be_bytes([
                    slice[offset + 8],
                    slice[offset + 9],
                    slice[offset + 10],
                    slice[offset + 11],
                    slice[offset + 12],
                    slice[offset + 13],
                    slice[offset + 14],
                    slice[offset + 15],
                ]) as usize;
                (16usize, sz64)
            } else if size32 == 0 {
                (8usize, slice.len() - offset)
            } else {
                (8usize, size32)
            };
            if total < hdr || offset + total > slice.len() {
                break;
            }
            if box_type == b"elst" {
                return true;
            }
            if matches!(box_type, b"trak" | b"edts") && scan(&slice[offset + hdr..offset + total], depth + 1) {
                return true;
            }
            offset += total;
        }
        false
    }
    scan(&moov, 0)
}

/// Reopen an exported MP4 through Media Foundation `IMFSourceReader`, decode all video and
/// audio samples to EOF, and inspect timestamps, durations, monotonicity, and `elst` presence.
pub fn audit_trimmed_mp4_via_mf(path: &Path) -> Result<DecodedMp4Audit, TrimmerError> {
    if !path.is_file() {
        return Err(TrimmerError::SourceNotFound(path.to_path_buf()));
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let _mf_ctx = MediaFoundationContext::init()
        .map_err(|e| TrimmerError::SourceOpenFailed(e.to_string()))?;

    let has_elst_box = mp4_contains_elst_in_moov(path);
    let reader = create_source_reader(path, false, None)?;
    let discovered = discover_streams(&reader)?;
    let _ = negotiate_reader_types(
        &reader,
        discovered.video_stream_index,
        discovered.audio_stream_index,
    )?;

    let mut video_pts_100ns = Vec::new();
    let mut video_durations_100ns = Vec::new();
    let mut video_monotonic = true;
    let mut audio_pts_100ns = Vec::new();
    let mut audio_durations_100ns = Vec::new();
    let mut audio_decoded_pcm_frames = 0u64;

    let mut video_done = false;
    let mut audio_done = discovered.audio_stream_index.is_none();
    let audio_cfg = AudioEncoderConfig::default();
    let bytes_per_frame = (audio_cfg.channels as usize) * std::mem::size_of::<i16>();

    while !(video_done && audio_done) {
        let stream_query = match (video_done, audio_done) {
            (false, false) => MF_SOURCE_READER_ANY_STREAM.0 as u32,
            (false, true) => discovered.video_stream_index,
            (true, false) => discovered.audio_stream_index.unwrap(),
            (true, true) => break,
        };

        let mut actual_stream = 0u32;
        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample: Option<IMFSample> = None;

        unsafe {
            reader
                .ReadSample(
                    stream_query,
                    0,
                    Some(&mut actual_stream),
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
                .map_err(|e| TrimmerError::DecodeFailed(format!("Audit ReadSample failed: {:?}", e)))?;
        }

        if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
            return Err(TrimmerError::DecodeFailed(format!(
                "Audit stream {} reported MF_SOURCE_READERF_ERROR",
                actual_stream
            )));
        }

        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            if actual_stream == discovered.video_stream_index {
                video_done = true;
            } else if Some(actual_stream) == discovered.audio_stream_index {
                audio_done = true;
            }
        }

        if let Some(s) = sample {
            if actual_stream == discovered.video_stream_index {
                let pts = unsafe { s.GetSampleTime() }.unwrap_or(timestamp);
                let dur = unsafe { s.GetSampleDuration() }.unwrap_or(0);
                if let Some(&prev) = video_pts_100ns.last() {
                    if pts <= prev {
                        video_monotonic = false;
                    }
                }
                video_pts_100ns.push(pts);
                video_durations_100ns.push(dur);
            } else if Some(actual_stream) == discovered.audio_stream_index {
                let pts = unsafe { s.GetSampleTime() }.unwrap_or(timestamp);
                let dur = unsafe { s.GetSampleDuration() }.unwrap_or(0);
                let buf = unsafe {
                    s.ConvertToContiguousBuffer().map_err(|e| {
                        TrimmerError::DecodeFailed(format!("Audit audio buffer error: {:?}", e))
                    })?
                };
                let cur_len = unsafe { buf.GetCurrentLength() }.unwrap_or(0) as u64;
                audio_decoded_pcm_frames += cur_len / (bytes_per_frame as u64);
                audio_pts_100ns.push(pts);
                audio_durations_100ns.push(dur);
            }
        }
    }

    let video_total_duration_100ns = if let (Some(&first), Some(&last), Some(&last_dur)) = (
        video_pts_100ns.first(),
        video_pts_100ns.last(),
        video_durations_100ns.last(),
    ) {
        if last_dur > 0 {
            (last - first).saturating_add(last_dur)
        } else {
            last - first
        }
    } else {
        0
    };

    let audio_decoded_duration_100ns =
        sample_count_to_ticks_100ns(audio_decoded_pcm_frames, audio_cfg.sample_rate)?;
    let av_duration_delta_100ns = if discovered.audio_stream_index.is_some() {
        Some(audio_decoded_duration_100ns - video_total_duration_100ns)
    } else {
        None
    };

    Ok(DecodedMp4Audit {
        video_frame_count: video_pts_100ns.len() as u64,
        video_pts_100ns,
        video_durations_100ns,
        video_total_duration_100ns,
        video_monotonic,
        audio_packet_count: audio_pts_100ns.len() as u64,
        audio_decoded_pcm_frames,
        audio_pts_100ns,
        audio_durations_100ns,
        audio_decoded_duration_100ns,
        has_elst_box,
        av_duration_delta_100ns,
    })
}

/// Run the native Media Foundation decode -> encode pipeline writing an H.264/AAC MP4
/// to `config.staging_path`.
pub fn run_trim_pipeline(
    config: &TrimPipelineConfig,
    cancel_flag: Option<&AtomicBool>,
) -> Result<TrimPipelineResult, TrimmerError> {
    run_trim_pipeline_with_progress(config, cancel_flag, None)
}

/// Run the native Media Foundation decode -> encode pipeline while emitting bounded
/// stage/progress updates.
pub fn run_trim_pipeline_with_progress(
    config: &TrimPipelineConfig,
    cancel_flag: Option<&AtomicBool>,
    mut on_progress: Option<TrimProgressCallback<'_>>,
) -> Result<TrimPipelineResult, TrimmerError> {
    if !config.source_path.is_file() {
        return Err(TrimmerError::SourceNotFound(config.source_path.clone()));
    }
    if config.staging_path.exists() {
        return Err(TrimmerError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "Staging path already exists: {}",
                config.staging_path.display()
            ),
        )));
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let _mf_ctx = MediaFoundationContext::init()
        .map_err(|e| TrimmerError::SourceOpenFailed(e.to_string()))?;

    match config.hardware_preference {
        HardwarePreference::Software => run_pipeline_attempt(
            config,
            false,
            false,
            None,
            cancel_flag,
            &mut on_progress,
        ),
        HardwarePreference::Hardware => run_pipeline_attempt(
            config,
            true,
            false,
            None,
            cancel_flag,
            &mut on_progress,
        ),
        HardwarePreference::Auto => {
            match run_pipeline_attempt(
                config,
                true,
                false,
                None,
                cancel_flag,
                &mut on_progress,
            ) {
                Ok(res) => Ok(res),
                Err(
                    err @ (TrimmerError::HardwareTransformUnavailable(_)
                    | TrimmerError::UnsupportedMediaType(_)
                    | TrimmerError::EncodeFailed(_)
                    | TrimmerError::DecodeFailed(_)),
                ) => {
                    let reason = err.to_string();
                    log_diagnostic(
                        "Trimmer hardware transform attempt failed; falling back to software MFTs.",
                        &reason,
                    );
                    run_pipeline_attempt(
                        config,
                        false,
                        true,
                        Some(reason),
                        cancel_flag,
                        &mut on_progress,
                    )
                }
                Err(err) => Err(err),
            }
        }
    }
}

fn emit_trim_progress(
    cb: &mut Option<TrimProgressCallback<'_>>,
    stage: TrimStage,
    progress_pct: Option<u8>,
    indeterminate: bool,
    active_decoder: &Option<String>,
    active_encoder: &Option<String>,
) {
    if let Some(ref mut f) = cb {
        f(TrimProgressUpdate {
            stage,
            progress_pct,
            indeterminate,
            active_decoder: active_decoder.clone(),
            active_encoder: active_encoder.clone(),
        });
    }
}

fn run_pipeline_attempt(
    config: &TrimPipelineConfig,
    use_hardware: bool,
    used_software_fallback: bool,
    fallback_reason: Option<String>,
    cancel_flag: Option<&AtomicBool>,
    on_progress: &mut Option<TrimProgressCallback<'_>>,
) -> Result<TrimPipelineResult, TrimmerError> {
    let mut staging_guard = StagingCleanupGuard::new(&config.staging_path);
    let active_decoder_label = Some(if use_hardware {
        "MediaFoundation (Auto/D3D11)".to_string()
    } else {
        "MediaFoundation (Software)".to_string()
    });
    let active_encoder_label = Some(if use_hardware {
        "H264 MFT (Auto/Hardware)".to_string()
    } else {
        "H264 MFT (Software)".to_string()
    });
    emit_trim_progress(
        on_progress,
        TrimStage::Preparing,
        None,
        true,
        &active_decoder_label,
        &active_encoder_label,
    );

    let result = {
        let d3d11 = if use_hardware {
            if config.simulate_hardware_unavailable {
                return Err(TrimmerError::HardwareTransformUnavailable(
                    "Simulated hardware transform unavailability".to_string(),
                ));
            }
            Some(create_export_d3d11_resources()?)
        } else {
            None
        };

        let source_reader_has_d3d_manager = d3d11.is_some();
        let dxva_enabled = source_reader_has_d3d_manager;
        let dxgi_mgr_ref = d3d11.as_ref().map(|r| &r.dxgi_manager);

        // Try direct decode without enabling Source Reader Video Processing first so no
        // unnecessary Video Processor / frame-rate conversion MFT is inserted. Only fall back
        // to enabling Video Processing (without setting MF_MT_FRAME_RATE) if direct negotiation fails.
        let mut source_reader_video_processing_enabled = false;
        let initial_reader = create_source_reader_with_video_processing(
            &config.source_path,
            use_hardware,
            dxgi_mgr_ref,
            false,
        )?;
        let initial_discovered = discover_streams(&initial_reader)?;
        let _ = validate_mp4_edit_lists(&config.source_path)?;

        if let Some(range) = config.trim_range {
            validate_trim_range(
                range.start_100ns,
                range.end_100ns,
                initial_discovered.properties.duration_100ns,
            )?;
        }

        let allow_nv12 = !config.simulate_nv12_negotiation_failure;
        let (reader, discovered, negotiated_video) = match negotiate_reader_types_with_options(
            &initial_reader,
            initial_discovered.video_stream_index,
            initial_discovered.audio_stream_index,
            allow_nv12,
        ) {
            Ok(neg) => (initial_reader, initial_discovered, neg),
            Err(TrimmerError::UnsupportedMediaType(_)) => {
                drop(initial_reader);
                source_reader_video_processing_enabled = true;
                let vp_reader = create_source_reader_with_video_processing(
                    &config.source_path,
                    use_hardware,
                    dxgi_mgr_ref,
                    true,
                )?;
                let vp_discovered = discover_streams(&vp_reader)?;
                let vp_neg = negotiate_reader_types_with_options(
                    &vp_reader,
                    vp_discovered.video_stream_index,
                    vp_discovered.audio_stream_index,
                    allow_nv12,
                )?;
                (vp_reader, vp_discovered, vp_neg)
            }
            Err(err) => return Err(err),
        };

        let is_nv12_passthrough = negotiated_video.subtype == MFVideoFormat_NV12;

        // Establish the shared Source Reader presentation timeline origin across streams
        let mut origin_probe = probe_source_timeline_origin(
            &reader,
            discovered.video_stream_index,
            discovered.audio_stream_index,
        )?;

        let (mapped_source_start_100ns, mapped_source_end_100ns) = match config.trim_range {
            Some(range) => {
                let start = origin_probe
                    .origin_100ns
                    .checked_add(range.start_100ns)
                    .ok_or_else(|| {
                        TrimmerError::DecodeFailed("Mapped trim start overflow".to_string())
                    })?;
                let end = origin_probe
                    .origin_100ns
                    .checked_add(range.end_100ns)
                    .ok_or_else(|| {
                        TrimmerError::DecodeFailed("Mapped trim end overflow".to_string())
                    })?;
                (start, end)
            }
            None => (origin_probe.origin_100ns, i64::MAX),
        };

        if let Some(range) = config.trim_range {
            if range.start_100ns > 0 {
                origin_probe.buffered_samples.clear();
                let pos = PROPVARIANT::from(mapped_source_start_100ns);
                unsafe {
                    reader
                        .SetCurrentPosition(&GUID::zeroed(), &pos)
                        .map_err(|e| {
                            TrimmerError::DecodeFailed(format!(
                                "IMFSourceReader::SetCurrentPosition({}) failed: {:?}",
                                mapped_source_start_100ns, e
                            ))
                        })?;
                }
            }
        }

        let out_w = discovered.properties.width & !1;
        let out_h = discovered.properties.height & !1;
        if out_w == 0 || out_h == 0 {
            return Err(TrimmerError::UnsupportedMediaType(
                "Output video dimensions must be >= 2x2".to_string(),
            ));
        }

        let fps_rounded = ((discovered.properties.fps_num as f64)
            / (discovered.properties.fps_den.max(1) as f64))
            .round()
            .clamp(1.0, 240.0) as u32;
        let bitrate = config.bitrate_override.unwrap_or_else(|| {
            calculate_effective_bitrate(out_w, out_h, fps_rounded, QualityPreset::Balanced, 0)
        });

        let video_cfg = VideoEncoderConfig {
            width: out_w,
            height: out_h,
            in_width: Some(discovered.properties.width),
            in_height: Some(discovered.properties.height),
            fps: fps_rounded,
            bitrate,
            hardware_transforms: use_hardware,
        };
        let audio_cfg = discovered.audio_stream_index.map(|_| AudioEncoderConfig {
            bitrate: config.audio_bitrate,
            ..AudioEncoderConfig::default()
        });

        let export_opts = ExportEncoderOptions {
            video_config: video_cfg,
            audio_config: audio_cfg,
            input_video_subtype: negotiated_video.subtype,
            input_stride: negotiated_video.stride,
            frame_rate_num: discovered.properties.fps_num,
            frame_rate_den: discovered.properties.fps_den,
            dxgi_manager: d3d11.as_ref().map(|r| r.dxgi_manager.clone()),
        };

        let mut encoder = Mp4VideoEncoder::create_for_export(
            &config.staging_path,
            export_opts,
            d3d11.as_ref().map(|r| &r.device),
        )
        .map_err(|e| TrimmerError::EncodeFailed(e.to_string()))?;

        let d3d11_context = d3d11
            .as_ref()
            .and_then(|r| unsafe { r.device.GetImmediateContext() }.ok());

        let nominal_frame_dur_100ns = if discovered.has_explicit_frame_rate
            && discovered.properties.fps_num > 0
            && discovered.properties.fps_den > 0
        {
            Some(
                ((TICKS_PER_SEC_I128 * (discovered.properties.fps_den as i128))
                    / (discovered.properties.fps_num as i128)) as i64,
            )
        } else {
            None
        };

        let mut video_tracker = VideoTrimTracker::new(
            mapped_source_start_100ns,
            mapped_source_end_100ns,
            nominal_frame_dur_100ns,
        );
        let mut audio_slicer = match audio_cfg {
            Some(cfg) => Some(AudioSlicerState::new(
                mapped_source_start_100ns,
                mapped_source_end_100ns,
                cfg.sample_rate,
                cfg.channels,
            )?),
            None => None,
        };

        let mut video_done = false;
        let mut audio_done = discovered.audio_stream_index.is_none();
        let mut dxgi_buffer_samples = 0u64;
        let mut cpu_memory_samples = 0u64;
        let expected_span_100ns = config
            .trim_range
            .map(|r| r.duration_100ns())
            .or_else(|| (discovered.properties.duration_100ns > 0).then_some(discovered.properties.duration_100ns));
        let mut max_encoding_pct = 0u8;
        let mut last_emitted_pct: Option<u8> = None;
        let mut emitted_encoding = false;

        emit_trim_progress(
            on_progress,
            TrimStage::Decoding,
            None,
            true,
            &active_decoder_label,
            &active_encoder_label,
        );

        while !(video_done && audio_done) {
            if cancel_flag.map(|f| f.load(Ordering::Acquire)).unwrap_or(false) {
                encoder.abort();
                return Err(TrimmerError::Cancelled);
            }

            let (actual_stream, flags, timestamp, sample) =
                if let Some(probed) = origin_probe.buffered_samples.pop_front() {
                    (probed.stream_index, probed.flags, probed.timestamp, probed.sample)
                } else {
                    let stream_query = match (video_done, audio_done) {
                        (false, false) => MF_SOURCE_READER_ANY_STREAM.0 as u32,
                        (false, true) => discovered.video_stream_index,
                        (true, false) => discovered.audio_stream_index.unwrap(),
                        (true, true) => break,
                    };
                    let mut actual_stream = 0u32;
                    let mut flags = 0u32;
                    let mut timestamp = 0i64;
                    let mut sample: Option<IMFSample> = None;

                    unsafe {
                        reader
                            .ReadSample(
                                stream_query,
                                0,
                                Some(&mut actual_stream),
                                Some(&mut flags),
                                Some(&mut timestamp),
                                Some(&mut sample),
                            )
                            .map_err(|e| {
                                encoder.abort();
                                TrimmerError::DecodeFailed(format!("ReadSample failed: {:?}", e))
                            })?;
                    }
                    (actual_stream, flags, timestamp, sample)
                };

            if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                encoder.abort();
                return Err(TrimmerError::DecodeFailed(format!(
                    "SourceReader stream {} reported MF_SOURCE_READERF_ERROR",
                    actual_stream
                )));
            }

            let stream_eof = (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0;

            if let Some(mf_sample) = sample {
                if actual_stream == discovered.video_stream_index && !video_done {
                    inspect_sample_memory_kind(
                        &mf_sample,
                        &mut dxgi_buffer_samples,
                        &mut cpu_memory_samples,
                    );
                    let src_pts = unsafe { mf_sample.GetSampleTime() }.unwrap_or(timestamp);
                    let raw_dur = unsafe { mf_sample.GetSampleDuration() }
                        .ok()
                        .filter(|&d| d > 0);
                    let isolated_sample = match raw_dur {
                        Some(d) if src_pts.saturating_add(d) <= mapped_source_start_100ns => {
                            mf_sample
                        }
                        _ => match isolate_dxgi_sample_if_needed(
                            mf_sample,
                            d3d11.as_ref().map(|r| &r.device),
                            d3d11_context.as_ref(),
                        ) {
                            Ok(s) => s,
                            Err(err) => {
                                encoder.abort();
                                return Err(err);
                            }
                        },
                    };
                    match video_tracker.push_sample(isolated_sample, src_pts, raw_dur, &mut encoder) {
                        Ok(done) => {
                            if !is_nv12_passthrough && video_tracker.is_source_vfr() {
                                encoder.abort();
                                return Err(TrimmerError::UnsupportedMediaType(
                                    "Source video has nonuniform VFR presentation intervals that cannot be preserved over the RGB32 fallback path (NV12 pass-through is required)".to_string(),
                                ));
                            }
                            if done {
                                video_done = true;
                            }
                            if encoder.frame_count() > 0 {
                                if let Some(span) = expected_span_100ns.filter(|&s| s > 0) {
                                    let rel = (src_pts.saturating_sub(mapped_source_start_100ns))
                                        .clamp(0, span) as i128;
                                    let raw_pct = ((rel * 85) / (span as i128)).clamp(0, 85) as u8;
                                    max_encoding_pct = max_encoding_pct.max(raw_pct);
                                    if !emitted_encoding || last_emitted_pct != Some(max_encoding_pct) {
                                        emitted_encoding = true;
                                        last_emitted_pct = Some(max_encoding_pct);
                                        emit_trim_progress(
                                            on_progress,
                                            TrimStage::Encoding,
                                            Some(max_encoding_pct),
                                            false,
                                            &active_decoder_label,
                                            &active_encoder_label,
                                        );
                                    }
                                } else if !emitted_encoding {
                                    emitted_encoding = true;
                                    emit_trim_progress(
                                        on_progress,
                                        TrimStage::Encoding,
                                        None,
                                        true,
                                        &active_decoder_label,
                                        &active_encoder_label,
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            encoder.abort();
                            return Err(err);
                        }
                    }
                } else if Some(actual_stream) == discovered.audio_stream_index && !audio_done {
                    if let Some(ref mut slicer) = audio_slicer {
                        match process_decoded_audio_sample(slicer, &mut encoder, &mf_sample, timestamp)
                        {
                            Ok(done) => {
                                if done {
                                    audio_done = true;
                                }
                            }
                            Err(err) => {
                                encoder.abort();
                                return Err(err);
                            }
                        }
                    }
                }
            }

            if stream_eof {
                if actual_stream == discovered.video_stream_index && !video_done {
                    if let Err(err) = video_tracker.flush_eof(&mut encoder) {
                        encoder.abort();
                        return Err(err);
                    }
                    video_done = true;
                } else if Some(actual_stream) == discovered.audio_stream_index {
                    audio_done = true;
                }
            }
        }

        if encoder.frame_count() == 0 {
            encoder.abort();
            return Err(TrimmerError::DecodeFailed(
                "No video frames intersected the requested trim interval".to_string(),
            ));
        }

        if let Some(ref slicer) = audio_slicer {
            if let Some(max_f) = slicer.max_target_frames {
                encoder.trim_audio_to_max_frames(max_f);
            }
        }

        if cancel_flag.map(|f| f.load(Ordering::Acquire)).unwrap_or(false) {
            encoder.abort();
            return Err(TrimmerError::Cancelled);
        }

        // Query actual instantiated MFTs before finalizing & dropping COM handles
        let decoder_transforms = collect_reader_transforms(
            &reader,
            discovered.video_stream_index,
            discovered.audio_stream_index,
        );
        let encoder_transforms = encoder.collect_active_transform_records();
        let active_decoder_summary = decoder_transforms
            .iter()
            .find(|r| r.stream_kind == "Video")
            .and_then(|r| r.friendly_name.clone().or_else(|| r.clsid.clone()))
            .or_else(|| active_decoder_label.clone());
        let active_encoder_summary = encoder_transforms
            .iter()
            .find(|r| r.stream_kind == "Video")
            .and_then(|r| r.friendly_name.clone().or_else(|| r.clsid.clone()))
            .or_else(|| active_encoder_label.clone());

        emit_trim_progress(
            on_progress,
            TrimStage::Finalizing,
            emitted_encoding.then_some(max_encoding_pct.max(88)),
            true,
            &active_decoder_summary,
            &active_encoder_summary,
        );

        let video_frames_written = encoder
            .finalize()
            .map_err(|e| TrimmerError::FinalizeFailed(e.to_string()))?;
        let audio_blocks_written = encoder.audio_sample_count();

        let audio_audit = audio_slicer.map(|slicer| {
            let valid_pcm_frames_submitted = encoder.audio_valid_pcm_frames();
            let aac_trailing_padding_frames = encoder.audio_padded_frames();
            let aac_packets_written = audio_blocks_written;
            let selected_pcm_duration_100ns =
                sample_count_to_ticks_100ns(slicer.source_pcm_frames_selected, slicer.sample_rate)
                    .unwrap_or(0);
            let submitted_pcm_duration_100ns =
                sample_count_to_ticks_100ns(valid_pcm_frames_submitted, slicer.sample_rate)
                    .unwrap_or(0);
            let aac_packetized_duration_100ns = sample_count_to_ticks_100ns(
                aac_packets_written.saturating_mul(1024),
                slicer.sample_rate,
            )
            .unwrap_or(0);

            AudioTrimAudit {
                sample_rate: slicer.sample_rate,
                channels: slicer.channels,
                source_pcm_frames_selected: slicer.source_pcm_frames_selected,
                leading_silence_frames_inserted: slicer.leading_silence_frames_inserted,
                gap_silence_frames_inserted: slicer.gap_silence_frames_inserted,
                discontinuities_handled: slicer.discontinuities_handled,
                valid_pcm_frames_submitted,
                aac_trailing_padding_frames,
                aac_packets_written,
                selected_pcm_duration_100ns,
                submitted_pcm_duration_100ns,
                aac_packetized_duration_100ns,
                aac_quantization_delta_100ns: aac_packetized_duration_100ns
                    - submitted_pcm_duration_100ns,
            }
        });

        let timeline_audit = TrimTimelineAudit {
            requested_range: config.trim_range,
            source_pd_duration_100ns: discovered.properties.duration_100ns,
            source_timeline_origin_100ns: origin_probe.origin_100ns,
            source_first_video_pts_100ns: origin_probe.first_video_pts_100ns,
            source_first_audio_pts_100ns: origin_probe.first_audio_pts_100ns,
            mapped_source_start_100ns,
            mapped_source_end_100ns: if mapped_source_end_100ns == i64::MAX {
                video_tracker.effective_source_end_100ns
            } else {
                mapped_source_end_100ns
            },
            effective_video_source_start_100ns: video_tracker
                .effective_source_start_100ns
                .unwrap_or(mapped_source_start_100ns),
            effective_video_source_end_100ns: video_tracker.effective_source_end_100ns,
            output_video_start_100ns: video_tracker.output_start_100ns.unwrap_or(0),
            output_video_duration_100ns: video_tracker.output_duration_100ns,
            preroll_frames_discarded: video_tracker.preroll_frames_discarded,
            used_preroll_hold_frame: video_tracker.used_preroll_hold_frame,
            inferred_video_durations: video_tracker.inferred_video_durations,
            source_reader_video_processing_enabled,
            source_is_vfr: video_tracker.is_source_vfr(),
            vfr_cadence_preserved: is_nv12_passthrough,
        };

        // Note: IMFSourceReader does not provide an API that positively confirms per-stream
        // DXVA hardware decode activation on inbox decoders, so `dxva_activation_confirmed`
        // remains `false` (`DxvaActivationStatus::Unknown` when DXVA is enabled, or `Disabled`
        // when MF_SOURCE_READER_DISABLE_DXVA = 1), regardless of IMFDXGIBuffer sample backing.
        let telemetry = classify_transform_telemetry(
            config.hardware_preference,
            use_hardware,
            d3d11.is_some(),
            source_reader_has_d3d_manager,
            dxva_enabled,
            false,
            used_software_fallback,
            fallback_reason,
            subtype_label(&negotiated_video.subtype).to_string(),
            decoder_transforms,
            encoder_transforms,
            dxgi_buffer_samples,
            cpu_memory_samples,
        );

        if telemetry.software_mode_audit == SoftwareModeAuditStatus::HardwareMftObservedUnexpectedly {
            log_diagnostic(
                "Warning: hardware MFT observed despite software-mode transform configuration.",
                &format!(
                    "pref={:?}, dec_hw_mft={:?}, enc_hw_mft={:?}",
                    telemetry.hardware_preference,
                    telemetry.decoder_hardware_mft,
                    telemetry.encoder_hardware_mft
                ),
            );
        }

        // Drop COM handles before reopening the staged MP4 for decoded end-to-end verification.
        drop(encoder);
        drop(reader);
        drop(d3d11_context);
        drop(d3d11);

        if cancel_flag.map(|f| f.load(Ordering::Acquire)).unwrap_or(false) {
            return Err(TrimmerError::Cancelled);
        }

        emit_trim_progress(
            on_progress,
            TrimStage::Validating,
            emitted_encoding.then_some(max_encoding_pct.max(94)),
            true,
            &active_decoder_summary,
            &active_encoder_summary,
        );

        let decoded_audit = audit_trimmed_mp4_via_mf(&config.staging_path)?;
        if decoded_audit.video_frame_count == 0 || !decoded_audit.video_monotonic {
            return Err(TrimmerError::FinalizeFailed(format!(
                "Exported MP4 failed decoded video verification (frames={}, monotonic={})",
                decoded_audit.video_frame_count, decoded_audit.video_monotonic
            )));
        }
        if let Some(ref aa) = audio_audit {
            if aa.valid_pcm_frames_submitted > 0
                && (decoded_audit.audio_decoded_pcm_frames == 0
                    || decoded_audit.audio_packet_count == 0)
            {
                return Err(TrimmerError::FinalizeFailed(format!(
                    "Selected audio ({} valid PCM frames) yielded 0 decodable output frames in exported MP4",
                    aa.valid_pcm_frames_submitted
                )));
            }
        }

        log_diagnostic(
            "Trimmer pipeline finalized.",
            &format!(
                "frames={}, audio_blocks={}, dec_audio_frames={}, origin={}, out_v_dur={}, preroll_discarded={}, hold={}, subtype={}, src_vfr={}, vfr_preserved={}, pref={:?}, hw_req={}, d3d11={}, reader_d3d_mgr={}, dxva_cfg={:?}, dxva_act={:?}, dec_hw_mft={:?}, enc_hw_mft={:?}, sw_audit={:?}, sw_fallback={}, dxgi_backed={}, dxgi_samples={}, cpu_samples={}",
                video_frames_written,
                audio_blocks_written,
                decoded_audit.audio_decoded_pcm_frames,
                timeline_audit.source_timeline_origin_100ns,
                timeline_audit.output_video_duration_100ns,
                timeline_audit.preroll_frames_discarded,
                timeline_audit.used_preroll_hold_frame,
                telemetry.negotiated_video_subtype,
                timeline_audit.source_is_vfr,
                timeline_audit.vfr_cadence_preserved,
                telemetry.hardware_preference,
                telemetry.hardware_requested,
                telemetry.hardware_d3d11_initialized,
                telemetry.source_reader_has_d3d_manager,
                telemetry.dxva_config,
                telemetry.dxva_activation,
                telemetry.decoder_hardware_mft,
                telemetry.encoder_hardware_mft,
                telemetry.software_mode_audit,
                telemetry.used_software_fallback,
                telemetry.samples_backed_by_dxgi_buffer,
                telemetry.dxgi_buffer_samples,
                telemetry.cpu_memory_samples
            ),
        );

        Ok(TrimPipelineResult {
            source_properties: discovered.properties,
            staging_path: config.staging_path.clone(),
            video_frames_written,
            audio_blocks_written,
            telemetry,
            timeline_audit,
            audio_audit,
            decoded_audit,
        })
    };

    // Inner scope dropped encoder, reader, dxgi_manager, and d3d11_device so all Windows file
    // handles to staging_path are closed before disarming or cleaning up!
    if result.is_ok() {
        staging_guard.disarm();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_integer_rational_sample_index_and_pcm_slice_boundaries() {
        // Exact sample boundaries at 48 kHz: 3 samples = 3 * 10_000_000 / 48_000 = 625 ticks
        assert_eq!(ticks_100ns_to_sample_index_ceil(0, 48_000).unwrap(), 0);
        assert_eq!(ticks_100ns_to_sample_index_ceil(1, 48_000).unwrap(), 1);
        assert_eq!(ticks_100ns_to_sample_index_ceil(208, 48_000).unwrap(), 1);
        assert_eq!(ticks_100ns_to_sample_index_ceil(624, 48_000).unwrap(), 3);
        assert_eq!(ticks_100ns_to_sample_index_ceil(625, 48_000).unwrap(), 3);
        assert_eq!(ticks_100ns_to_sample_index_ceil(626, 48_000).unwrap(), 4);
        assert_eq!(sample_count_to_ticks_100ns(48_000, 48_000).unwrap(), 10_000_000);
        assert_eq!(sample_count_to_ticks_100ns(24_000, 48_000).unwrap(), 5_000_000);

        // Buffer starting at 1_000_000 ticks with 1024 frames (~213_333 ticks):
        // Exact sample boundary: trim [1_000_625, 1_001_250) -> frames 3..6
        assert_eq!(
            compute_pcm_buffer_slice(1_000_000, 1024, 48_000, 1_000_625, 1_001_250).unwrap(),
            Some((3, 6))
        );
        // Sub-sample boundary between samples: [1_000_626, 1_001_251) -> frames 4..7
        assert_eq!(
            compute_pcm_buffer_slice(1_000_000, 1024, 48_000, 1_000_626, 1_001_251).unwrap(),
            Some((4, 7))
        );
        // Entirely before trim start -> None
        assert_eq!(
            compute_pcm_buffer_slice(0, 1024, 48_000, 1_000_000, 2_000_000).unwrap(),
            None
        );
        // Entirely at or after trim end -> None
        assert_eq!(
            compute_pcm_buffer_slice(2_000_000, 1024, 48_000, 1_000_000, 2_000_000).unwrap(),
            None
        );
    }

    #[test]
    fn test_video_frame_intersection_preroll_hold_and_end_clamp() {
        // Pre-roll frame entirely before start
        assert_eq!(
            compute_video_frame_intersection(0, 333_333, 500_000, 1_500_000).unwrap(),
            VideoFrameSelection::BeforeStart
        );
        // Pre-roll hold frame overlapping start (333_333..666_666 against 500_000..1_500_000)
        assert_eq!(
            compute_video_frame_intersection(333_333, 333_333, 500_000, 1_500_000).unwrap(),
            VideoFrameSelection::Included {
                clamped_source_start_100ns: 500_000,
                clamped_source_end_100ns: 666_666,
                out_pts_100ns: 0,
                out_dur_100ns: 166_666,
                is_preroll_hold: true,
            }
        );
        // Final frame clamped at end
        assert_eq!(
            compute_video_frame_intersection(1_333_333, 333_333, 500_000, 1_500_000).unwrap(),
            VideoFrameSelection::Included {
                clamped_source_start_100ns: 1_333_333,
                clamped_source_end_100ns: 1_500_000,
                out_pts_100ns: 833_333,
                out_dur_100ns: 166_667,
                is_preroll_hold: false,
            }
        );
        // Frame starting at or past end
        assert_eq!(
            compute_video_frame_intersection(1_500_000, 333_333, 500_000, 1_500_000).unwrap(),
            VideoFrameSelection::PastEnd
        );
    }

    #[test]
    fn test_audio_slicer_discontinuity_silence_and_backward_overlap_error() {
        let dir = std::env::temp_dir().join(format!("openscreenrec_slicer_unit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("slicer_unit.mp4");

        let mut enc = Mp4VideoEncoder::create_with_audio(
            &mp4,
            VideoEncoderConfig {
                width: 320,
                height: 240,
                fps: 30,
                hardware_transforms: false,
                ..VideoEncoderConfig::default()
            },
            Some(AudioEncoderConfig::default()),
            None,
        )
        .unwrap();

        // Trim [1_000_000, 6_000_000) (0.500s = 24_000 frames)
        let mut slicer = AudioSlicerState::new(1_000_000, 6_000_000, 48_000, 2).unwrap();

        // 1. Leading offset: first audio starts at 1_500_000 (0.050s = 2400 frames after start)
        let pcm_1024 = vec![1000i16; 1024 * 2];
        assert!(!slicer.process_pcm_buffer(1_500_000, &pcm_1024, &mut enc).unwrap());
        assert_eq!(slicer.leading_silence_frames_inserted, 2_400);
        assert_eq!(slicer.source_pcm_frames_selected, 1_024);

        // 2. Mid-stream 50ms gap: expected ~1_713_333, arrives at 2_213_333 (500_000 ticks = 2400 frames gap)
        assert!(!slicer.process_pcm_buffer(2_213_333, &pcm_1024, &mut enc).unwrap());
        assert_eq!(slicer.discontinuities_handled, 1);
        assert_eq!(slicer.gap_silence_frames_inserted, 2_400);
        assert_eq!(slicer.source_pcm_frames_selected, 2_048);

        // 3. Unexpected backward overlap -> explicit error (no silent corruption)
        let err = slicer
            .process_pcm_buffer(2_000_000, &pcm_1024, &mut enc)
            .unwrap_err();
        assert!(matches!(err, TrimmerError::DecodeFailed(_)));

        enc.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_video_tracker_infers_missing_duration_and_rejects_non_monotonic_pts() {
        let dir = std::env::temp_dir().join(format!("openscreenrec_vtracker_unit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("vtracker_unit.mp4");

        let mut enc = Mp4VideoEncoder::create_for_export(
            &mp4,
            ExportEncoderOptions {
                video_config: VideoEncoderConfig {
                    width: 320,
                    height: 240,
                    fps: 30,
                    hardware_transforms: false,
                    ..VideoEncoderConfig::default()
                },
                audio_config: None,
                input_video_subtype: MFVideoFormat_NV12,
                input_stride: None,
                frame_rate_num: 30,
                frame_rate_den: 1,
                dxgi_manager: None,
            },
            None,
        )
        .unwrap();

        let make_nv12_sample = || unsafe {
            let buf = MFCreateMemoryBuffer(320 * 240 * 3 / 2).unwrap();
            buf.SetCurrentLength(320 * 240 * 3 / 2).unwrap();
            let s = MFCreateSample().unwrap();
            s.AddBuffer(&buf).unwrap();
            s
        };

        let mut tracker = VideoTrimTracker::new(0, 1_000_000, None);
        // Frame 0 at 0 with missing duration -> inferred as 250_000 from Frame 1
        assert!(!tracker.push_sample(make_nv12_sample(), 0, None, &mut enc).unwrap());
        // Frame 1 at 250_000 -> flushes Frame 0 with inferred duration 250_000
        assert!(!tracker.push_sample(make_nv12_sample(), 250_000, None, &mut enc).unwrap());
        assert_eq!(tracker.inferred_video_durations, 1);

        // Non-monotonic Frame 2 at 200_000 < 250_000 -> explicit error
        let err = tracker
            .push_sample(make_nv12_sample(), 200_000, Some(333_333), &mut enc)
            .unwrap_err();
        assert!(matches!(err, TrimmerError::DecodeFailed(_)));

        enc.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
