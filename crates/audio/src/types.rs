use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioDeviceType {
    Microphone,
    SystemAudio,
}

impl fmt::Display for AudioDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioDeviceType::Microphone => write!(f, "Microphone (Capture)"),
            AudioDeviceType::SystemAudio => write!(f, "System Audio (Loopback)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioDeviceState {
    Active,
    Disabled,
    NotPresent,
    Unplugged,
}

impl fmt::Display for AudioDeviceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioDeviceState::Active => write!(f, "Active"),
            AudioDeviceState::Disabled => write!(f, "Disabled"),
            AudioDeviceState::NotPresent => write!(f, "Not Present"),
            AudioDeviceState::Unplugged => write!(f, "Unplugged"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub block_align: u16,
    pub avg_bytes_per_sec: u32,
    pub is_float: bool,
}

impl AudioFormat {
    pub fn new(channels: u16, sample_rate: u32, bits_per_sample: u16, is_float: bool) -> Self {
        let block_align = channels * (bits_per_sample / 8);
        let avg_bytes_per_sec = sample_rate * block_align as u32;
        Self {
            channels,
            sample_rate,
            bits_per_sample,
            block_align,
            avg_bytes_per_sec,
            is_float,
        }
    }

    #[inline]
    pub fn bytes_to_frames(&self, byte_count: usize) -> u32 {
        if self.block_align == 0 {
            0
        } else {
            (byte_count / self.block_align as usize) as u32
        }
    }

    #[inline]
    pub fn frames_to_bytes(&self, frame_count: u32) -> usize {
        frame_count as usize * self.block_align as usize
    }

    #[inline]
    pub fn frames_to_100ns(&self, frames: u64) -> i64 {
        if self.sample_rate == 0 {
            0
        } else {
            ((frames as u128 * 10_000_000) / self.sample_rate as u128) as i64
        }
    }

    #[inline]
    pub fn format_tag_name(&self) -> &'static str {
        if self.is_float {
            "IEEE_FLOAT"
        } else {
            "PCM"
        }
    }
}

impl fmt::Display for AudioFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} Hz, {}-ch, {}-bit {} ({} B/s)",
            self.sample_rate,
            self.channels,
            self.bits_per_sample,
            self.format_tag_name(),
            self.avg_bytes_per_sec
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub device_type: AudioDeviceType,
    pub is_default: bool,
    pub state: AudioDeviceState,
    pub mix_format: Option<AudioFormat>,
}

impl fmt::Display for AudioDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] \"{}\" ({}) - {}{}{}",
            if self.is_default { "DEFAULT" } else { " " },
            self.name,
            self.device_type,
            self.state,
            if let Some(fmt) = &self.mix_format {
                format!(" | Format: {}", fmt)
            } else {
                "".to_string()
            },
            format!(" | ID: {}", self.id)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTimestamp {
    /// Device position in sample frames reported by WASAPI
    pub device_position: u64,
    /// QPC timestamp in 100ns units reported by WASAPI (or computed from QPC)
    pub qpc_100ns: i64,
    /// Raw QueryPerformanceCounter value
    pub raw_qpc: i64,
    /// QueryPerformanceFrequency
    pub qpc_frequency: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPacketFlags {
    /// AUDCLNT_BUFFERFLAGS_SILENT (0x2)
    pub is_silent: bool,
    /// AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY (0x1)
    pub is_data_discontinuity: bool,
    /// AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR (0x4)
    pub is_timestamp_error: bool,
}

impl AudioPacketFlags {
    pub fn none() -> Self {
        Self {
            is_silent: false,
            is_data_discontinuity: false,
            is_timestamp_error: false,
        }
    }

    pub fn from_wasapi_flags(flags: u32) -> Self {
        Self {
            is_data_discontinuity: (flags & 0x1) != 0, // AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY
            is_silent: (flags & 0x2) != 0,             // AUDCLNT_BUFFERFLAGS_SILENT
            is_timestamp_error: (flags & 0x4) != 0,    // AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioPacket {
    pub data: Vec<u8>,
    pub format: AudioFormat,
    pub frame_count: u32,
    pub timestamp: AudioTimestamp,
    pub flags: AudioPacketFlags,
    pub device_type: AudioDeviceType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioCaptureConfig {
    pub device_id: Option<String>,
    pub device_type: AudioDeviceType,
    pub buffer_duration_ms: u32,
    pub channel_capacity: usize,
}

impl Default for AudioCaptureConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            device_type: AudioDeviceType::Microphone,
            buffer_duration_ms: 100,
            channel_capacity: 128,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCaptureState {
    Stopped,
    Starting,
    Capturing,
    Paused,
    Stopping,
    Error,
}

#[derive(Error, Debug)]
pub enum AudioCaptureError {
    #[error("COM initialization failed: {0}")]
    Com(String),

    #[error("Device enumeration failed: {0}")]
    DeviceEnumeration(String),

    #[error("Device not found: {0}")]
    DeviceNotFound(String),

    #[error("Device activation failed: {0}")]
    DeviceActivation(String),

    #[error("Audio client initialization failed: {0}")]
    AudioClientInit(String),

    #[error("Capture client error: {0}")]
    CaptureClient(String),

    #[error("Event creation failed: {0}")]
    EventCreation(String),

    #[error("Format not supported: {0}")]
    FormatNotSupported(String),

    #[error("Capture loop error: {0}")]
    CaptureLoop(String),

    #[error("Channel disconnected")]
    ChannelDisconnected,

    #[error("Windows API error: {0}")]
    Windows(#[from] windows::core::Error),
}

pub type AudioResult<T> = Result<T, AudioCaptureError>;

impl From<AudioCaptureError> for screenrec_core::error::AppError {
    fn from(err: AudioCaptureError) -> Self {
        screenrec_core::error::AppError::Audio(err.to_string())
    }
}
