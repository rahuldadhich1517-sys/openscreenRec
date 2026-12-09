use crate::error::{AppError, AppResult};
use crate::geometry::Point;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Current canonical configuration schema version.
pub const CURRENT_CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLoadReport {
    CreatedDefault,
    Current,
    Migrated { from_version: u32, to_version: u32 },
    FutureVersionPreserved { found_version: u32 },
    RecoveredFromCorrupt { backup_path: Option<PathBuf>, error: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub record_toggle: String,   // e.g. "Alt+S"
    pub pause_resume: String,    // e.g. "Alt+Q"
    pub action_trigger: String,  // e.g. "Alt+D"
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            record_toggle: "Alt+S".to_string(),
            pause_resume: "Alt+Q".to_string(),
            action_trigger: "Alt+D".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityPreset {
    Low,
    Balanced,
    High,
    Custom,
}

impl Default for QualityPreset {
    fn default() -> Self {
        Self::Balanced
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolutionPreset {
    Original,
    P1080,
    P720,
}

impl Default for ResolutionPreset {
    fn default() -> Self {
        Self::Original
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderMode {
    Auto,
    Hardware,
    Software,
}

impl Default for EncoderMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VideoConfig {
    #[serde(default = "default_framerate")]
    pub framerate: u32,          // e.g. 15, 24, 30, 60
    #[serde(default = "default_quality")]
    pub quality: u32,            // 0 - 100 (retained for backward compatibility)
    #[serde(default = "default_quality_preset")]
    pub quality_preset: QualityPreset,
    #[serde(default = "default_custom_bitrate_kbps")]
    pub custom_bitrate_kbps: u32,
    #[serde(default = "default_resolution_preset")]
    pub resolution_preset: ResolutionPreset,
    #[serde(default = "default_encoder_mode")]
    pub encoder_mode: EncoderMode,
    #[serde(default = "default_true")]
    pub capture_cursor: bool,
    #[serde(default)]
    pub highlight_cursor: bool,
    #[serde(default = "default_true")]
    pub hardware_accel: bool,
}

fn default_framerate() -> u32 { 30 }
fn default_quality() -> u32 { 75 }
fn default_quality_preset() -> QualityPreset { QualityPreset::Balanced }
fn default_custom_bitrate_kbps() -> u32 { 6000 }
fn default_resolution_preset() -> ResolutionPreset { ResolutionPreset::Original }
fn default_encoder_mode() -> EncoderMode { EncoderMode::Auto }
fn default_true() -> bool { true }

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            framerate: 30,
            quality: 75,
            quality_preset: QualityPreset::Balanced,
            custom_bitrate_kbps: 6000,
            resolution_preset: ResolutionPreset::Original,
            encoder_mode: EncoderMode::Auto,
            capture_cursor: true,
            highlight_cursor: false,
            hardware_accel: true,
        }
    }
}

impl VideoConfig {
    /// Compute target output dimensions for a given source frame size.
    /// Preserves aspect ratio and ensures dimensions are even numbers (H.264 required).
    pub fn target_dimensions(&self, in_w: u32, in_h: u32) -> (u32, u32) {
        if in_w == 0 || in_h == 0 {
            return (in_w, in_h);
        }
        let (max_w, max_h) = match self.resolution_preset {
            ResolutionPreset::Original => return (in_w & !1, in_h & !1),
            ResolutionPreset::P1080 => (1920, 1080),
            ResolutionPreset::P720 => (1280, 720),
        };

        // If source already fits within max bounds, don't upscale
        if in_w <= max_w && in_h <= max_h {
            return (in_w & !1, in_h & !1);
        }

        let scale_w = max_w as f64 / in_w as f64;
        let scale_h = max_h as f64 / in_h as f64;
        let scale = scale_w.min(scale_h);

        let out_w = ((in_w as f64 * scale).round() as u32).max(2) & !1;
        let out_h = ((in_h as f64 * scale).round() as u32).max(2) & !1;
        (out_w, out_h)
    }

    /// Calculate effective bitrate in bps for given dimensions and framerate.
    pub fn effective_bitrate(&self, width: u32, height: u32) -> u32 {
        calculate_effective_bitrate(
            width,
            height,
            self.framerate,
            self.quality_preset,
            self.custom_bitrate_kbps,
        )
    }
}

pub fn calculate_effective_bitrate(
    width: u32,
    height: u32,
    fps: u32,
    preset: QualityPreset,
    custom_bitrate_kbps: u32,
) -> u32 {
    if preset == QualityPreset::Custom && custom_bitrate_kbps > 0 {
        return (custom_bitrate_kbps * 1000).clamp(500_000, 50_000_000);
    }

    let base_bitrate: u64 = match preset {
        QualityPreset::Low => 2_500_000,
        QualityPreset::Balanced => 6_000_000,
        QualityPreset::High => 12_000_000,
        QualityPreset::Custom => 6_000_000,
    };

    let w = width.max(16) as f64;
    let h = height.max(16) as f64;
    let pixel_count = w * h;
    let area_factor = pixel_count / 2_073_600.0; // Normalized to 1920x1080

    let f = fps.max(1) as f64;
    let fps_factor = (f / 30.0).sqrt();

    let computed = (base_bitrate as f64 * area_factor * fps_factor) as u64;
    computed.clamp(500_000, 40_000_000) as u32
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioConfig {
    pub record_microphone: bool,
    pub record_system_audio: bool,
    pub noise_reduction: bool,
    pub microphone_device_id: Option<String>,
    pub playback_device_id: Option<String>,
    #[serde(default = "default_gain")]
    pub microphone_gain: f32,
    #[serde(default = "default_gain")]
    pub system_audio_gain: f32,
    #[serde(default)]
    pub microphone_muted: bool,
    #[serde(default)]
    pub system_audio_muted: bool,
}

fn default_gain() -> f32 {
    1.0
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            record_microphone: true,
            record_system_audio: true,
            noise_reduction: false,
            microphone_device_id: None,
            playback_device_id: None,
            microphone_gain: 1.0,
            system_audio_gain: 1.0,
            microphone_muted: false,
            system_audio_muted: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FloatingToolbarConfig {
    pub position: Point,
    pub is_pinned: bool,
    pub auto_hide: bool,
}

impl Default for FloatingToolbarConfig {
    fn default() -> Self {
        Self {
            position: Point::new(1566, 400),
            is_pinned: true,
            auto_hide: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotModeConfig {
    Region,
    Primary,
    Desktop,
}

impl Default for ScreenshotModeConfig {
    fn default() -> Self {
        Self::Region
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotFormat {
    Png,
}

impl Default for ScreenshotFormat {
    fn default() -> Self {
        Self::Png
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenshotConfig {
    #[serde(default)]
    pub default_mode: ScreenshotModeConfig,
    #[serde(default)]
    pub format: ScreenshotFormat,
    #[serde(default = "default_true")]
    pub copy_to_clipboard: bool,
    #[serde(default)]
    pub save_directory: Option<PathBuf>,
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self {
            default_mode: ScreenshotModeConfig::Region,
            format: ScreenshotFormat::Png,
            copy_to_clipboard: true,
            save_directory: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WebcamPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Default for WebcamPosition {
    fn default() -> Self {
        Self::BottomRight
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebcamSize {
    Small,
    Medium,
    Large,
}

impl Default for WebcamSize {
    fn default() -> Self {
        Self::Medium
    }
}

impl WebcamSize {
    /// Return the scale fraction relative to the minimum dimension of the output video.
    pub fn scale_fraction(&self) -> f32 {
        match self {
            Self::Small => 0.18,
            Self::Medium => 0.24,
            Self::Large => 0.32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WebcamShape {
    Circle,
    RoundedRect,
}

impl Default for WebcamShape {
    fn default() -> Self {
        Self::Circle
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WebcamConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub show_overlay: bool,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub position: WebcamPosition,
    #[serde(default)]
    pub size: WebcamSize,
    #[serde(default)]
    pub shape: WebcamShape,
    #[serde(default = "default_true")]
    pub mirror: bool,
}

impl Default for WebcamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            show_overlay: true,
            device_id: None,
            position: WebcamPosition::BottomRight,
            size: WebcamSize::Medium,
            shape: WebcamShape::Circle,
            mirror: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppConfig {
    #[serde(default)]
    pub schema_version: u32,
    pub hotkeys: HotkeyConfig,
    pub video: VideoConfig,
    pub audio: AudioConfig,
    pub floating_toolbar: FloatingToolbarConfig,
    pub output_directory: PathBuf,
    #[serde(default)]
    pub screenshot: ScreenshotConfig,
    #[serde(default)]
    pub webcam: WebcamConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        let output_directory = dirs_output_folder();
        Self {
            schema_version: CURRENT_CONFIG_SCHEMA_VERSION,
            hotkeys: HotkeyConfig::default(),
            video: VideoConfig::default(),
            audio: AudioConfig::default(),
            floating_toolbar: FloatingToolbarConfig::default(),
            output_directory,
            screenshot: ScreenshotConfig::default(),
            webcam: WebcamConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn screenshots_directory(&self) -> PathBuf {
        if let Some(ref dir) = self.screenshot.save_directory {
            dir.clone()
        } else {
            self.output_directory.join("Screenshots")
        }
    }

    pub fn config_file_path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("OpenScreenRec").join("config.json")
        } else if let Ok(home) = std::env::var("USERPROFILE") {
            PathBuf::from(home).join(".openscreenrec").join("config.json")
        } else {
            PathBuf::from("config.json")
        }
    }

    pub fn load() -> Self {
        let path = Self::config_file_path();
        Self::load_from_path_with_report(&path).0
    }

    pub fn load_with_report() -> (Self, ConfigLoadReport) {
        let path = Self::config_file_path();
        Self::load_from_path_with_report(&path)
    }

    pub fn load_from_path_with_report(path: &Path) -> (Self, ConfigLoadReport) {
        if !path.exists() {
            return (Self::default(), ConfigLoadReport::CreatedDefault);
        }

        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                let backup = backup_corrupt_config(path);
                return (
                    Self::default(),
                    ConfigLoadReport::RecoveredFromCorrupt {
                        backup_path: backup,
                        error: e.to_string(),
                    },
                );
            }
        };

        let raw_value: serde_json::Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(e) => {
                let backup = backup_corrupt_config(path);
                return (
                    Self::default(),
                    ConfigLoadReport::RecoveredFromCorrupt {
                        backup_path: backup,
                        error: e.to_string(),
                    },
                );
            }
        };

        let found_version = raw_value
            .get("schema_version")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        if found_version > CURRENT_CONFIG_SCHEMA_VERSION {
            // Never overwrite or destroy an unknown future schema file.
            return (
                Self::default(),
                ConfigLoadReport::FutureVersionPreserved { found_version },
            );
        }

        let mut cfg: Self = match serde_json::from_value(raw_value) {
            Ok(c) => c,
            Err(e) => {
                let backup = backup_corrupt_config(path);
                return (
                    Self::default(),
                    ConfigLoadReport::RecoveredFromCorrupt {
                        backup_path: backup,
                        error: e.to_string(),
                    },
                );
            }
        };

        if found_version < CURRENT_CONFIG_SCHEMA_VERSION {
            migrate_config(&mut cfg, found_version);
            let _ = cfg.save_to_path(path);
            return (
                cfg,
                ConfigLoadReport::Migrated {
                    from_version: found_version,
                    to_version: CURRENT_CONFIG_SCHEMA_VERSION,
                },
            );
        }

        (cfg, ConfigLoadReport::Current)
    }

    pub fn load_from_path(path: &Path) -> AppResult<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        let mut cfg = Self::from_json(&content)?;
        if cfg.schema_version > CURRENT_CONFIG_SCHEMA_VERSION {
            return Err(AppError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Unsupported future configuration schema version {}",
                    cfg.schema_version
                ),
            )));
        }
        if cfg.schema_version < CURRENT_CONFIG_SCHEMA_VERSION {
            let from = cfg.schema_version;
            migrate_config(&mut cfg, from);
        }
        Ok(cfg)
    }

    pub fn save(&self) -> AppResult<()> {
        let path = Self::config_file_path();
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> AppResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = self.to_json()?;
        // Atomic write via temporary file
        let temp_path = path.with_extension(format!("tmp.{}", std::process::id()));
        std::fs::write(&temp_path, json.as_bytes())?;
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        std::fs::rename(&temp_path, path)?;
        Ok(())
    }

    pub fn to_json(&self) -> AppResult<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(json: &str) -> AppResult<Self> {
        Ok(serde_json::from_str(json)?)
    }
}

fn migrate_config(cfg: &mut AppConfig, from_version: u32) {
    let mut ver = from_version;
    if ver == 0 {
        // v0 (unversioned Phase 1-8) -> v1: attach canonical schema_version while preserving all user fields.
        ver = 1;
    }
    cfg.schema_version = ver.max(CURRENT_CONFIG_SCHEMA_VERSION);
}

fn backup_corrupt_config(path: &Path) -> Option<PathBuf> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let backup_name = format!(
        "{}.corrupt.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("config.json"),
        ts
    );
    let backup_path = path.with_file_name(backup_name);
    if std::fs::copy(path, &backup_path).is_ok() {
        Some(backup_path)
    } else {
        None
    }
}

fn dirs_output_folder() -> PathBuf {
    if let Ok(home) = std::env::var("USERPROFILE") {
        PathBuf::from(home).join("Videos").join("OpenScreenRec")
    } else {
        PathBuf::from("./Recordings")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_serialization_roundtrip() {
        let config = AppConfig::default();
        let json = config.to_json().unwrap();
        let deserialized = AppConfig::from_json(&json).unwrap();
        assert_eq!(deserialized.hotkeys.record_toggle, "Alt+S");
        assert_eq!(deserialized.video.framerate, 30);
        assert_eq!(deserialized.video.quality_preset, QualityPreset::Balanced);
        assert_eq!(deserialized.video.resolution_preset, ResolutionPreset::Original);
        assert_eq!(deserialized.video.encoder_mode, EncoderMode::Auto);
        assert!(deserialized.video.capture_cursor);
    }

    #[test]
    fn test_backward_compatibility_deserialization() {
        // Legacy JSON without Phase 5 fields
        let legacy_json = r#"{
            "hotkeys": {
                "record_toggle": "Ctrl+Shift+R",
                "pause_resume": "Alt+P",
                "action_trigger": "Alt+A"
            },
            "video": {
                "framerate": 60,
                "quality": 80,
                "capture_cursor": false,
                "highlight_cursor": false,
                "hardware_accel": true
            },
            "audio": {
                "record_microphone": true,
                "record_system_audio": false,
                "noise_reduction": false,
                "microphone_device_id": null,
                "playback_device_id": null
            },
            "floating_toolbar": {
                "position": {"x": 100, "y": 200},
                "is_pinned": false,
                "auto_hide": false
            },
            "output_directory": "C:\\Recordings"
        }"#;

        let parsed = AppConfig::from_json(legacy_json).unwrap();
        assert_eq!(parsed.hotkeys.record_toggle, "Ctrl+Shift+R");
        assert_eq!(parsed.video.framerate, 60);
        assert!(!parsed.video.capture_cursor);
        // Phase 5 defaults applied seamlessly
        assert_eq!(parsed.video.quality_preset, QualityPreset::Balanced);
        assert_eq!(parsed.video.resolution_preset, ResolutionPreset::Original);
        assert_eq!(parsed.video.encoder_mode, EncoderMode::Auto);
        assert_eq!(parsed.video.custom_bitrate_kbps, 6000);
    }

    #[test]
    fn test_resolution_target_dimensions() {
        let mut cfg = VideoConfig::default();

        // 1. Original: retains native (ensures even)
        cfg.resolution_preset = ResolutionPreset::Original;
        assert_eq!(cfg.target_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(cfg.target_dimensions(1921, 1079), (1920, 1078));

        // 2. 720p preset: scales down 1920x1080 -> 1280x720
        cfg.resolution_preset = ResolutionPreset::P720;
        assert_eq!(cfg.target_dimensions(1920, 1080), (1280, 720));
        assert_eq!(cfg.target_dimensions(1600, 900), (1280, 720));

        // 3. 720p preset: source smaller than 720p remains unscaled
        assert_eq!(cfg.target_dimensions(800, 600), (800, 600));

        // 4. 1080p preset: scales down 3840x2160 -> 1920x1080
        cfg.resolution_preset = ResolutionPreset::P1080;
        assert_eq!(cfg.target_dimensions(3840, 2160), (1920, 1080));
        assert_eq!(cfg.target_dimensions(1920, 1080), (1920, 1080));
    }

    #[test]
    fn test_effective_bitrate_calculation() {
        // Balanced 1080p @ 30 FPS = ~6.0 Mbps
        let br_balanced = calculate_effective_bitrate(1920, 1080, 30, QualityPreset::Balanced, 0);
        assert_eq!(br_balanced, 6_000_000);

        // Low 1080p @ 30 FPS = ~2.5 Mbps
        let br_low = calculate_effective_bitrate(1920, 1080, 30, QualityPreset::Low, 0);
        assert_eq!(br_low, 2_500_000);

        // High 1080p @ 30 FPS = ~12.0 Mbps
        let br_high = calculate_effective_bitrate(1920, 1080, 30, QualityPreset::High, 0);
        assert_eq!(br_high, 12_000_000);

        // Balanced 720p @ 30 FPS: 1280*720 = 921600 pixels. Ratio ~0.4444. ~2.66 Mbps
        let br_720p = calculate_effective_bitrate(1280, 720, 30, QualityPreset::Balanced, 0);
        assert!(br_720p > 2_500_000 && br_720p < 2_800_000);

        // Custom bitrate
        let br_custom = calculate_effective_bitrate(1920, 1080, 60, QualityPreset::Custom, 4500);
        assert_eq!(br_custom, 4_500_000);
    }

    #[test]
    fn test_atomic_config_persistence() {
        let temp_dir = std::env::temp_dir().join(format!("test_config_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let path = temp_dir.join("test_config.json");

        let mut config = AppConfig::default();
        config.video.framerate = 60;
        config.video.quality_preset = QualityPreset::High;
        config.video.resolution_preset = ResolutionPreset::P720;
        config.hotkeys.record_toggle = "Ctrl+Shift+F9".to_string();

        config.save_to_path(&path).unwrap();
        assert!(path.exists());

        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.video.framerate, 60);
        assert_eq!(loaded.video.quality_preset, QualityPreset::High);
        assert_eq!(loaded.video.resolution_preset, ResolutionPreset::P720);
        assert_eq!(loaded.hotkeys.record_toggle, "Ctrl+Shift+F9");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_webcam_config_defaults() {
        let default_cam = WebcamConfig::default();
        // Mandatory requirement: webcam recording disabled by default
        assert!(!default_cam.enabled);
        assert_eq!(default_cam.device_id, None);
        assert_eq!(default_cam.position, WebcamPosition::BottomRight);
        assert_eq!(default_cam.size, WebcamSize::Medium);
        assert_eq!(default_cam.shape, WebcamShape::Circle);
        assert!(default_cam.mirror);

        let app_cfg = AppConfig::default();
        assert!(!app_cfg.webcam.enabled);
        assert_eq!(app_cfg.webcam.position, WebcamPosition::BottomRight);
        assert_eq!(app_cfg.webcam.size, WebcamSize::Medium);
        assert_eq!(app_cfg.webcam.shape, WebcamShape::Circle);
    }

    #[test]
    fn test_webcam_config_serialization_roundtrip() {
        let mut config = AppConfig::default();
        config.webcam.enabled = true;
        config.webcam.device_id = Some("test-camera-guid-123".to_string());
        config.webcam.position = WebcamPosition::TopLeft;
        config.webcam.size = WebcamSize::Large;
        config.webcam.shape = WebcamShape::RoundedRect;
        config.webcam.mirror = false;

        let json = config.to_json().unwrap();
        assert!(json.contains("\"webcam\""));
        assert!(json.contains("\"top-left\""));
        assert!(json.contains("\"large\""));
        assert!(json.contains("\"rounded-rect\""));

        let deserialized = AppConfig::from_json(&json).unwrap();
        assert_eq!(deserialized.webcam, config.webcam);
        assert!(deserialized.webcam.enabled);
        assert_eq!(deserialized.webcam.device_id, Some("test-camera-guid-123".to_string()));
        assert_eq!(deserialized.webcam.position, WebcamPosition::TopLeft);
        assert_eq!(deserialized.webcam.size, WebcamSize::Large);
        assert_eq!(deserialized.webcam.shape, WebcamShape::RoundedRect);
        assert!(!deserialized.webcam.mirror);
    }

    #[test]
    fn test_webcam_backward_compatibility_deserialization() {
        // Legacy JSON without "webcam" field (from Phase 5 or Phase 6)
        let legacy_json = r#"{
            "hotkeys": {
                "record_toggle": "Alt+S",
                "pause_resume": "Alt+Q",
                "action_trigger": "Alt+D"
            },
            "video": {
                "framerate": 30,
                "quality": 75,
                "quality_preset": "balanced",
                "custom_bitrate_kbps": 6000,
                "resolution_preset": "original",
                "encoder_mode": "auto",
                "capture_cursor": true,
                "highlight_cursor": false,
                "hardware_accel": true
            },
            "audio": {
                "record_microphone": true,
                "record_system_audio": true,
                "noise_reduction": false,
                "microphone_device_id": null,
                "playback_device_id": null,
                "microphone_gain": 1.0,
                "system_audio_gain": 1.0,
                "microphone_muted": false,
                "system_audio_muted": false
            },
            "floating_toolbar": {
                "position": { "x": 100, "y": 200 },
                "is_pinned": true,
                "auto_hide": true
            },
            "output_directory": "C:\\Users\\Dell\\Videos\\OpenScreenRec",
            "screenshot": {
                "default_mode": "region",
                "format": "png",
                "copy_to_clipboard": true,
                "save_directory": null
            }
        }"#;

        let parsed = AppConfig::from_json(legacy_json).unwrap();
        // Mandatory requirement: Must safely deserialize and default to disabled
        assert!(!parsed.webcam.enabled);
        assert_eq!(parsed.webcam.position, WebcamPosition::BottomRight);
        assert_eq!(parsed.webcam.size, WebcamSize::Medium);
        assert_eq!(parsed.webcam.shape, WebcamShape::Circle);
        assert!(parsed.webcam.mirror);
        assert_eq!(parsed.webcam.device_id, None);
    }

    #[test]
    fn test_webcam_size_scale_fractions() {
        assert_eq!(WebcamSize::Small.scale_fraction(), 0.18);
        assert_eq!(WebcamSize::Medium.scale_fraction(), 0.24);
        assert_eq!(WebcamSize::Large.scale_fraction(), 0.32);
    }

    #[test]
    fn test_legacy_unversioned_config_migrates_and_preserves_settings() {
        let temp_dir = std::env::temp_dir().join(format!("osr_cfg_mig_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let path = temp_dir.join("config.json");

        let legacy_json = r#"{
            "hotkeys": {
                "record_toggle": "Ctrl+Alt+R",
                "pause_resume": "Ctrl+Alt+P",
                "action_trigger": "Ctrl+Alt+D"
            },
            "video": {
                "framerate": 60,
                "quality": 90,
                "quality_preset": "high",
                "custom_bitrate_kbps": 12000,
                "resolution_preset": "p1080",
                "encoder_mode": "hardware",
                "capture_cursor": false,
                "highlight_cursor": true,
                "hardware_accel": true
            },
            "audio": {
                "record_microphone": false,
                "record_system_audio": true,
                "noise_reduction": true,
                "microphone_device_id": "mic-123",
                "playback_device_id": "spk-456",
                "microphone_gain": 1.25,
                "system_audio_gain": 0.75,
                "microphone_muted": true,
                "system_audio_muted": false
            },
            "floating_toolbar": {
                "position": {"x": 320, "y": 440},
                "is_pinned": false,
                "auto_hide": false
            },
            "output_directory": "D:\\CustomCaptures",
            "screenshot": {
                "default_mode": "primary",
                "format": "png",
                "copy_to_clipboard": false,
                "save_directory": "D:\\CustomScreenshots"
            },
            "webcam": {
                "enabled": true,
                "device_id": "cam-01",
                "position": "top-left",
                "size": "large",
                "shape": "rounded-rect",
                "mirror": false
            }
        }"#;
        std::fs::write(&path, legacy_json).unwrap();

        let (migrated, report) = AppConfig::load_from_path_with_report(&path);
        assert_eq!(
            report,
            ConfigLoadReport::Migrated {
                from_version: 0,
                to_version: CURRENT_CONFIG_SCHEMA_VERSION,
            }
        );
        assert_eq!(migrated.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        assert_eq!(migrated.output_directory, PathBuf::from(r"D:\CustomCaptures"));
        assert_eq!(migrated.hotkeys.record_toggle, "Ctrl+Alt+R");
        assert_eq!(migrated.video.framerate, 60);
        assert_eq!(migrated.audio.microphone_device_id.as_deref(), Some("mic-123"));
        assert_eq!(migrated.screenshot.save_directory, Some(PathBuf::from(r"D:\CustomScreenshots")));
        assert!(migrated.webcam.enabled);
        assert_eq!(migrated.webcam.position, WebcamPosition::TopLeft);

        // Reopening migrated config reports Current
        let (reopened, report2) = AppConfig::load_from_path_with_report(&path);
        assert_eq!(report2, ConfigLoadReport::Current);
        assert_eq!(reopened, migrated);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_future_schema_version_is_preserved_without_overwrite() {
        let temp_dir = std::env::temp_dir().join(format!("osr_cfg_fut_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let path = temp_dir.join("config.json");

        let future_json = r#"{"schema_version": 99, "future_key": "keep-me"}"#;
        std::fs::write(&path, future_json).unwrap();

        let (cfg, report) = AppConfig::load_from_path_with_report(&path);
        assert_eq!(
            report,
            ConfigLoadReport::FutureVersionPreserved { found_version: 99 }
        );
        assert_eq!(cfg.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        // Original future file on disk must remain untouched
        assert_eq!(std::fs::read_to_string(&path).unwrap(), future_json);
        assert!(AppConfig::load_from_path(&path).is_err());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_corrupt_config_recovery_preserves_backup() {
        let temp_dir = std::env::temp_dir().join(format!("osr_cfg_corrupt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let path = temp_dir.join("config.json");

        let corrupt = "{ not valid json !!!";
        std::fs::write(&path, corrupt).unwrap();

        let (cfg, report) = AppConfig::load_from_path_with_report(&path);
        assert_eq!(cfg.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        match report {
            ConfigLoadReport::RecoveredFromCorrupt { backup_path, .. } => {
                let bp = backup_path.expect("corrupt backup path must be created");
                assert!(bp.is_file());
                assert_eq!(std::fs::read_to_string(&bp).unwrap(), corrupt);
            }
            other => panic!("Expected RecoveredFromCorrupt, got {:?}", other),
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
