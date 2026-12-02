pub mod mf;
pub mod sink_writer;
pub mod trimmer;

pub use mf::{MediaFoundationContext, shutdown_mf, enumerate_h264_encoders, enumerate_aac_encoders, MftEncoderInfo};
pub use sink_writer::{
    extract_d3d_awareness, ActiveTransformRecord, AudioBlockAccumulator, AudioEncoderConfig,
    ExportEncoderOptions, Mp4VideoEncoder, VideoEncoderConfig,
};
pub use trimmer::{
    audit_trimmed_mp4_via_mf, classify_transform_telemetry, compute_pcm_buffer_slice,
    compute_video_frame_intersection, inspect_mp4_via_media_foundation, run_trim_pipeline,
    run_trim_pipeline_with_progress, sample_count_to_ticks_100ns,
    ticks_100ns_to_sample_index_ceil, AudioTrimAudit, DecodedMp4Audit, DxvaActivationStatus,
    DxvaConfigMode, HardwareMftStatus, HardwarePreference, SoftwareModeAuditStatus,
    SourceMediaProperties, TransformTelemetry, TrimPipelineConfig, TrimPipelineResult,
    TrimProgressCallback, TrimProgressUpdate, TrimStage, TrimTimelineAudit, TrimmerError,
    VideoFrameSelection,
};
