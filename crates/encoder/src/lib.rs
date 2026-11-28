pub mod mf;
pub mod sink_writer;
pub mod trimmer;

pub use mf::{MediaFoundationContext, shutdown_mf, enumerate_h264_encoders, enumerate_aac_encoders, MftEncoderInfo};
pub use sink_writer::{
    extract_d3d_awareness, ActiveTransformRecord, AudioBlockAccumulator, AudioEncoderConfig,
    ExportEncoderOptions, Mp4VideoEncoder, VideoEncoderConfig,
};
pub use trimmer::{
    classify_transform_telemetry, inspect_mp4_via_media_foundation, run_trim_pipeline,
    DxvaActivationStatus, DxvaConfigMode, HardwareMftStatus, HardwarePreference,
    SoftwareModeAuditStatus, SourceMediaProperties, TransformTelemetry, TrimPipelineConfig,
    TrimPipelineResult, TrimmerError,
};
