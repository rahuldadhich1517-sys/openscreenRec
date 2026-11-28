use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use screenrec_core::config::QualityPreset;
use screenrec_core::library::{TrimRange, TrimValidationError, validate_trim_range};
use screenrec_core::{calculate_effective_bitrate, log_diagnostic};
use thiserror::Error;
use windows::core::{Interface, GUID, HSTRING, PCWSTR};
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
    /// Use software transforms only (`D3D11 = None`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 0`).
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
    /// Optional `[start, end)` range in 100ns ticks. Validated against source `MF_PD_DURATION`;
    /// Step 3 preserves source presentation timestamps and defers full frame-accurate boundary
    /// filtering/rebasing and PCM sample slicing to Step 4.
    pub trim_range: Option<TrimRange>,
    pub hardware_preference: HardwarePreference,
    pub bitrate_override: Option<u32>,
    pub audio_bitrate: u32,
    /// Deterministic test hook simulating unavailable hardware MFT/D3D11 initialization.
    #[doc(hidden)]
    pub simulate_hardware_unavailable: bool,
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
    /// Software configuration active (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 0`,
    /// `MF_SOURCE_READER_DISABLE_DXVA = 1`, no D3D manager) and no inspected transform
    /// exposed `MFT_ENUM_HARDWARE_URL_Attribute`. This does NOT guarantee software-only
    /// execution for transforms that omit `MFT_ENUM_HARDWARE_URL_Attribute`.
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

#[derive(Debug, Clone)]
pub struct TrimPipelineResult {
    pub source_properties: SourceMediaProperties,
    pub staging_path: PathBuf,
    pub video_frames_written: u64,
    pub audio_blocks_written: u64,
    pub telemetry: TransformTelemetry,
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
    let path_str = source_path
        .to_str()
        .ok_or_else(|| TrimmerError::SourceOpenFailed("Invalid UTF-8 source path".to_string()))?;
    let h_path = HSTRING::from(path_str);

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
            // MF_SOURCE_READER_D3D_MANAGER (returns E_INVALIDARG); use
            // MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING for DXGI pipelines.
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 0);
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1);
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
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        }

        MFCreateSourceReaderFromURL(PCWSTR(h_path.as_ptr()), Some(&attrs))
            .map_err(|e| TrimmerError::SourceOpenFailed(format!("MFCreateSourceReaderFromURL failed: {:?}", e)))
    }
}

struct DiscoveredStreams {
    properties: SourceMediaProperties,
    video_stream_index: u32,
    audio_stream_index: Option<u32>,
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
    let mut negotiated_subtype = None;
    for candidate in [MFVideoFormat_NV12, MFVideoFormat_RGB32] {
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

fn write_decoded_audio_sample(
    encoder: &mut Mp4VideoEncoder,
    sample: &IMFSample,
) -> Result<(), TrimmerError> {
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

    if !pcm_i16.is_empty() {
        encoder
            .write_audio_i16_samples(&pcm_i16)
            .map_err(|e| TrimmerError::EncodeFailed(e.to_string()))?;
    }

    Ok(())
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

/// Run the native Media Foundation decode -> encode pipeline writing an H.264/AAC MP4
/// to `config.staging_path`.
///
/// Step 3 preserves source presentation timestamps as far as the pipeline permits; full
/// `[start, end)` pre-roll hold, VFR PTS rebasing to `0`, and exact PCM sample slicing are
/// implemented in Step 4.
pub fn run_trim_pipeline(
    config: &TrimPipelineConfig,
    cancel_flag: Option<&AtomicBool>,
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
        HardwarePreference::Software => run_pipeline_attempt(config, false, false, None, cancel_flag),
        HardwarePreference::Hardware => run_pipeline_attempt(config, true, false, None, cancel_flag),
        HardwarePreference::Auto => {
            match run_pipeline_attempt(config, true, false, None, cancel_flag) {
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
                    run_pipeline_attempt(config, false, true, Some(reason), cancel_flag)
                }
                Err(err) => Err(err),
            }
        }
    }
}

fn run_pipeline_attempt(
    config: &TrimPipelineConfig,
    use_hardware: bool,
    used_software_fallback: bool,
    fallback_reason: Option<String>,
    cancel_flag: Option<&AtomicBool>,
) -> Result<TrimPipelineResult, TrimmerError> {
    let mut staging_guard = StagingCleanupGuard::new(&config.staging_path);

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

        let reader = create_source_reader(
            &config.source_path,
            use_hardware,
            d3d11.as_ref().map(|r| &r.dxgi_manager),
        )?;
        let discovered = discover_streams(&reader)?;

        if let Some(range) = config.trim_range {
            validate_trim_range(
                range.start_100ns,
                range.end_100ns,
                discovered.properties.duration_100ns,
            )?;
        }

        let negotiated_video = negotiate_reader_types(
            &reader,
            discovered.video_stream_index,
            discovered.audio_stream_index,
        )?;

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

        let fallback_frame_dur_100ns = ((10_000_000u128
            * discovered.properties.fps_den.max(1) as u128)
            / (discovered.properties.fps_num.max(1) as u128))
            as i64;

        let mut video_done = false;
        let mut audio_done = discovered.audio_stream_index.is_none();
        let mut dxgi_buffer_samples = 0u64;
        let mut cpu_memory_samples = 0u64;
        let mut prev_video_pts: Option<i64> = None;

        while !(video_done && audio_done) {
            if cancel_flag.map(|f| f.load(Ordering::Acquire)).unwrap_or(false) {
                encoder.abort();
                return Err(TrimmerError::Cancelled);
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
                    .map_err(|e| {
                        encoder.abort();
                        TrimmerError::DecodeFailed(format!("ReadSample failed: {:?}", e))
                    })?;
            }

            if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                encoder.abort();
                return Err(TrimmerError::DecodeFailed(format!(
                    "SourceReader stream {} reported MF_SOURCE_READERF_ERROR",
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

            if let Some(mf_sample) = sample {
                if actual_stream == discovered.video_stream_index {
                    inspect_sample_memory_kind(
                        &mf_sample,
                        &mut dxgi_buffer_samples,
                        &mut cpu_memory_samples,
                    );

                    // Guard strictly against negative or duplicate/non-monotonic source PTS
                    let src_pts = unsafe { mf_sample.GetSampleTime() }.unwrap_or(timestamp).max(0);
                    let safe_pts = match prev_video_pts {
                        Some(prev) if src_pts <= prev => prev + 1,
                        _ => src_pts,
                    };
                    if safe_pts != src_pts {
                        unsafe {
                            let _ = mf_sample.SetSampleTime(safe_pts);
                        }
                    }
                    prev_video_pts = Some(safe_pts);

                    if let Err(err) = encoder.write_video_sample(&mf_sample, fallback_frame_dur_100ns) {
                        encoder.abort();
                        return Err(TrimmerError::EncodeFailed(err.to_string()));
                    }
                } else if Some(actual_stream) == discovered.audio_stream_index {
                    if let Err(err) = write_decoded_audio_sample(&mut encoder, &mf_sample) {
                        encoder.abort();
                        return Err(err);
                    }
                }
            }
        }

        if encoder.frame_count() == 0 {
            encoder.abort();
            return Err(TrimmerError::DecodeFailed(
                "Source video stream yielded 0 decoded frames".to_string(),
            ));
        }

        // Query actual instantiated MFTs before finalizing & dropping COM handles
        let decoder_transforms = collect_reader_transforms(
            &reader,
            discovered.video_stream_index,
            discovered.audio_stream_index,
        );
        let encoder_transforms = encoder.collect_active_transform_records();

        let video_frames_written = encoder
            .finalize()
            .map_err(|e| TrimmerError::FinalizeFailed(e.to_string()))?;
        let audio_blocks_written = encoder.audio_sample_count();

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

        log_diagnostic(
            "Trimmer pipeline finalized.",
            &format!(
                "frames={}, audio_blocks={}, subtype={}, pref={:?}, hw_req={}, d3d11={}, reader_d3d_mgr={}, dxva_cfg={:?}, dxva_act={:?}, dec_hw_mft={:?}, enc_hw_mft={:?}, sw_audit={:?}, sw_fallback={}, dxgi_backed={}, dxgi_samples={}, cpu_samples={}",
                video_frames_written,
                audio_blocks_written,
                telemetry.negotiated_video_subtype,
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
        })
    };

    // Inner scope dropped encoder, reader, dxgi_manager, and d3d11_device so all Windows file
    // handles to staging_path are closed before disarming or cleaning up!
    if result.is_ok() {
        staging_guard.disarm();
    }
    result
}
