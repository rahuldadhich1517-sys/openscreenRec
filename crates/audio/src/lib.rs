pub mod capture;
pub mod device;
pub mod device_manager;
pub mod format_conv;
pub mod limiter;
pub mod mixer;
pub mod notification;
pub mod pipeline;
pub mod resampler;
pub mod types;
pub mod wav;

pub use capture::{AudioCaptureSession, AudioCaptureStats};
pub use device::{
    disambiguate_device_names, ensure_com_initialized, parse_waveformatex, AudioDeviceEnumerator,
    KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, KSDATAFORMAT_SUBTYPE_PCM, PKEY_DEVICE_FRIENDLY_NAME,
    WAVE_FORMAT_EXTENSIBLE, WAVE_FORMAT_IEEE_FLOAT, WAVE_FORMAT_PCM,
};
pub use device_manager::{AudioDeviceEvent, AudioDeviceManager, DeviceValidationResult};
pub use format_conv::{decode_samples, normalize_channels_to_stereo};
pub use limiter::SoftLimiter;
pub use mixer::{AudioMixer, MixedAudioChunk, MixerControls, MixerStats};
pub use notification::{AudioNotificationSubscription, DeviceNotification};
pub use pipeline::{
    AudioStreamPipeline, NormalizedAudioChunk, StreamPipelineStats, TARGET_CHANNELS,
    TARGET_SAMPLE_RATE,
};
pub use resampler::{
    create_resampler, AudioResampler, PassthroughResampler, StreamingCubicResampler,
    StreamingSincResampler,
};
pub use types::*;
pub use wav::WavWriter;
