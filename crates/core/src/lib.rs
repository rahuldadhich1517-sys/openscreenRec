pub mod config;
pub mod diag;
pub mod error;
pub mod geometry;
pub mod library;
pub mod state;

pub use config::{
    calculate_effective_bitrate, AppConfig, AudioConfig, ConfigLoadReport, EncoderMode,
    FloatingToolbarConfig, HotkeyConfig, QualityPreset, ResolutionPreset, ScreenshotConfig,
    ScreenshotFormat, ScreenshotModeConfig, VideoConfig, WebcamConfig, WebcamPosition,
    WebcamShape, WebcamSize, CURRENT_CONFIG_SCHEMA_VERSION,
};
pub use diag::{
    console_echo_enabled, default_log_dir, elapsed_seconds, init_diagnostic_timer,
    init_file_logging, init_file_logging_in, log_diagnostic, log_error, log_info, log_warn,
    redact_sensitive, set_console_echo, FileLogger, LogLevel, LOG_MAX_ARCHIVES,
    LOG_MAX_FILE_BYTES,
};
pub use error::{AppError, AppResult};
pub use geometry::{DisplayBounds, Point, Rect, Size};
pub use library::{
    cleanup_stale_partial_exports, delete_recording, delete_screenshot,
    is_app_export_staging_filename, is_partial_staging_filename, is_valid_mp4, ms_to_100ns,
    parse_mp4_metadata, parse_png_dimensions, plan_staging_path, plan_trim_paths,
    plan_trimmed_output_path, rename_recording, rename_screenshot, scan_recordings,
    scan_screenshots, validate_export_job_id, validate_trim_range, validate_trim_range_ms,
    Mp4Metadata, PlannedTrimOutput, PlannedTrimPaths, RecordingItem, ScreenshotItem, TrimPlanError,
    TrimRange, TrimValidationError, EXPORT_JOB_ID_PREFIX, MIN_TRIM_DURATION_100NS,
    TICKS_PER_MS_100NS, TICKS_PER_SECOND_100NS,
};
pub use state::{RecordingAction, RecordingState, StateMachine};
