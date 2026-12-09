use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use thiserror::Error;

/// Media Foundation presentation time unit: 10,000,000 ticks per second (100-nanosecond ticks).
pub const TICKS_PER_SECOND_100NS: i64 = 10_000_000;

/// Media Foundation 100-nanosecond ticks per millisecond.
pub const TICKS_PER_MS_100NS: i64 = 10_000;

/// Minimum supported trimmed export duration: 100 ms in 100-nanosecond ticks.
pub const MIN_TRIM_DURATION_100NS: i64 = 1_000_000;

const MAX_COLLISION_INDEX: u32 = 10_000;
const MAX_JOB_ID_LEN: usize = 64;

/// Canonical prefix for OpenScreenRec export job IDs used in `<stem>.<job_id>.partial.mp4`.
pub const EXPORT_JOB_ID_PREFIX: &str = "osr_trim_";

/// Half-open `[start_100ns, end_100ns)` trim interval expressed in Media Foundation
/// 100-nanosecond ticks (`i64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrimRange {
    pub start_100ns: i64,
    pub end_100ns: i64,
}

impl TrimRange {
    /// Duration of the half-open `[start_100ns, end_100ns)` interval in 100ns ticks.
    pub fn duration_100ns(&self) -> i64 {
        self.end_100ns - self.start_100ns
    }
}

#[derive(Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimValidationError {
    #[error("Source duration must be positive (got {source_duration_100ns} 100ns ticks)")]
    InvalidSourceDuration { source_duration_100ns: i64 },

    #[error("Trim start timestamp must not be negative (got {start_100ns} 100ns ticks)")]
    NegativeStart { start_100ns: i64 },

    #[error("Trim end ({end_100ns}) must be strictly greater than start ({start_100ns})")]
    EndNotAfterStart { start_100ns: i64, end_100ns: i64 },

    #[error("Trim end ({end_100ns}) exceeds source duration ({source_duration_100ns})")]
    ExceedsSourceDuration {
        end_100ns: i64,
        source_duration_100ns: i64,
    },

    #[error(
        "Trim duration ({duration_100ns} 100ns ticks) is shorter than minimum {min_duration_100ns} ticks (100 ms)"
    )]
    DurationTooShort {
        duration_100ns: i64,
        min_duration_100ns: i64,
    },

    #[error("Trim timestamp arithmetic overflow")]
    TimestampOverflow,
}

/// Deterministically convert integer milliseconds to 100-nanosecond ticks using checked arithmetic.
pub fn ms_to_100ns(ms: u64) -> Result<i64, TrimValidationError> {
    let ms_i64 = i64::try_from(ms).map_err(|_| TrimValidationError::TimestampOverflow)?;
    ms_i64
        .checked_mul(TICKS_PER_MS_100NS)
        .ok_or(TrimValidationError::TimestampOverflow)
}

/// Validate a half-open `[start_100ns, end_100ns)` trim interval against `source_duration_100ns`.
///
/// Callers must pass the source duration at `100ns` precision (or explicitly note when derived
/// from coarser metadata); this function performs exact integer checks with no floating-point
/// math and never silently clamps or modifies the requested range.
pub fn validate_trim_range(
    start_100ns: i64,
    end_100ns: i64,
    source_duration_100ns: i64,
) -> Result<TrimRange, TrimValidationError> {
    if source_duration_100ns <= 0 {
        return Err(TrimValidationError::InvalidSourceDuration {
            source_duration_100ns,
        });
    }
    if start_100ns < 0 {
        return Err(TrimValidationError::NegativeStart { start_100ns });
    }
    if end_100ns <= start_100ns {
        return Err(TrimValidationError::EndNotAfterStart {
            start_100ns,
            end_100ns,
        });
    }
    if end_100ns > source_duration_100ns {
        return Err(TrimValidationError::ExceedsSourceDuration {
            end_100ns,
            source_duration_100ns,
        });
    }

    let duration_100ns = end_100ns
        .checked_sub(start_100ns)
        .ok_or(TrimValidationError::TimestampOverflow)?;
    if duration_100ns < MIN_TRIM_DURATION_100NS {
        return Err(TrimValidationError::DurationTooShort {
            duration_100ns,
            min_duration_100ns: MIN_TRIM_DURATION_100NS,
        });
    }

    Ok(TrimRange {
        start_100ns,
        end_100ns,
    })
}

/// Convert integer millisecond bounds via `ms_to_100ns` and validate against `source_duration_100ns`.
pub fn validate_trim_range_ms(
    start_ms: u64,
    end_ms: u64,
    source_duration_100ns: i64,
) -> Result<TrimRange, TrimValidationError> {
    let start_100ns = ms_to_100ns(start_ms)?;
    let end_100ns = ms_to_100ns(end_ms)?;
    validate_trim_range(start_100ns, end_100ns, source_duration_100ns)
}

#[derive(Error, Debug)]
pub enum TrimPlanError {
    #[error("Output directory does not exist: {0}")]
    MissingOutputDirectory(PathBuf),

    #[error("Output path is not a directory: {0}")]
    InvalidOutputDirectory(PathBuf),

    #[error("Invalid source recording id: {0}")]
    InvalidSourceId(String),

    #[error("Source recording not found: {0}")]
    SourceNotFound(String),

    #[error("Invalid output filename: {0}")]
    InvalidOutputName(String),

    #[error("Invalid export job id: {0}")]
    InvalidJobId(String),

    #[error("Path security violation: {0}")]
    SecurityViolation(String),

    #[error("No available non-overwriting output filename found for stem '{0}'")]
    OutputCollisionExhausted(String),

    #[error("Staging file path already exists: {0}")]
    StagingAlreadyExists(PathBuf),

    #[error("Staging path is not on the same volume/directory as destination")]
    StagingDirectoryMismatch,

    #[error("Filesystem error: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedTrimOutput {
    pub source_id: String,
    pub source_path: PathBuf,
    pub output_filename: String,
    pub output_stem: String,
    pub output_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedTrimPaths {
    pub source_id: String,
    pub source_path: PathBuf,
    pub output_filename: String,
    pub output_stem: String,
    pub output_path: PathBuf,
    pub job_id: String,
    pub staging_filename: String,
    pub staging_path: PathBuf,
}

/// Returns `true` if `filename` matches the `<stem>.<job_id>.partial.mp4` staging pattern
/// (case-insensitive for Windows filesystem semantics).
pub fn is_partial_staging_filename(filename: &str) -> bool {
    filename.to_ascii_lowercase().ends_with(".partial.mp4")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordingItem {
    pub id: String,
    pub filename: String,
    pub path: String,
    pub file_size_bytes: u64,
    pub created_at_secs: u64,
    pub modified_at_secs: u64,
    pub duration_secs: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mp4Metadata {
    pub duration_secs: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
}

/// Parse metadata from an MP4 file in under 1ms without external codecs or heavy dependencies.
pub fn parse_mp4_metadata(path: &Path) -> AppResult<Mp4Metadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();

    if file_len < 64 {
        return Err(AppError::Library(format!("File too small: {} bytes", file_len)));
    }

    // 1. Verify 'ftyp' atom in first 64 bytes
    let mut header = [0u8; 64];
    file.seek(SeekFrom::Start(0))?;
    let read_count = file.read(&mut header)?;
    if read_count < 16 || &header[4..8] != b"ftyp" {
        return Err(AppError::Library("Not a valid MP4 file (missing ftyp header)".to_string()));
    }

    // 2. Locate 'moov' atom
    let moov_data = locate_moov_atom(&mut file, file_len)?;
    
    // 3. Extract metadata from moov data buffer
    let mut meta = Mp4Metadata::default();
    parse_moov_payload(&moov_data, &mut meta);

    Ok(meta)
}

fn locate_moov_atom(file: &mut File, file_len: u64) -> AppResult<Vec<u8>> {
    // Strategy A: Box walker starting from byte 0
    file.seek(SeekFrom::Start(0))?;
    let mut current_offset = 0u64;

    while current_offset + 8 <= file_len {
        let mut box_hdr = [0u8; 8];
        if file.read_exact(&mut box_hdr).is_err() {
            break;
        }

        let size32 = u32::from_be_bytes([box_hdr[0], box_hdr[1], box_hdr[2], box_hdr[3]]) as u64;
        let box_type = &box_hdr[4..8];

        let (header_len, box_total_size) = if size32 == 1 {
            let mut large_buf = [0u8; 8];
            if file.read_exact(&mut large_buf).is_err() {
                break;
            }
            (16u64, u64::from_be_bytes(large_buf))
        } else if size32 == 0 {
            // Box extends to EOF
            (8u64, file_len - current_offset)
        } else {
            (8u64, size32)
        };

        if box_type == b"moov" {
            let payload_size = (box_total_size.saturating_sub(header_len) as usize).min(16 * 1024 * 1024);
            let mut payload = vec![0u8; payload_size];
            file.read_exact(&mut payload)?;
            return Ok(payload);
        }

        if box_total_size <= header_len {
            break;
        }

        let next_offset = current_offset.saturating_add(box_total_size);
        if next_offset > file_len {
            break;
        }

        current_offset = next_offset;
        file.seek(SeekFrom::Start(current_offset))?;
    }

    // Strategy B: Tail scan (moov atom placed after mdat atom by Media Foundation)
    let tail_len = (file_len as usize).min(4 * 1024 * 1024);
    let mut tail_buf = vec![0u8; tail_len];
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    file.read_exact(&mut tail_buf)?;

    if let Some(pos) = tail_buf.windows(4).position(|w| w == b"moov") {
        if pos >= 4 {
            let box_start = pos - 4;
            let size = u32::from_be_bytes([
                tail_buf[box_start],
                tail_buf[box_start + 1],
                tail_buf[box_start + 2],
                tail_buf[box_start + 3],
            ]) as usize;

            let data_start = pos + 4;
            let data_len = if size > 8 {
                (size - 8).min(tail_buf.len() - data_start)
            } else {
                tail_buf.len() - data_start
            };

            return Ok(tail_buf[data_start..data_start + data_len].to_vec());
        }
    }

    Err(AppError::Library("Missing moov atom (unfinalized or corrupt file)".to_string()))
}

fn parse_moov_payload(data: &[u8], meta: &mut Mp4Metadata) {
    let mut offset = 0;
    while offset + 8 <= data.len() {
        let size = u32::from_be_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]]) as usize;
        let box_type = &data[offset + 4..offset + 8];

        let actual_size = if size == 1 && offset + 16 <= data.len() {
            let large = u64::from_be_bytes([
                data[offset + 8], data[offset + 9], data[offset + 10], data[offset + 11],
                data[offset + 12], data[offset + 13], data[offset + 14], data[offset + 15],
            ]) as usize;
            large
        } else if size == 0 {
            data.len() - offset
        } else {
            size
        };

        if actual_size < 8 || offset + actual_size > data.len() {
            break;
        }

        let box_content = &data[offset + 8..offset + actual_size];

        if box_type == b"mvhd" && box_content.len() >= 24 {
            let version = box_content[0];
            let (timescale, duration) = if version == 0 {
                let ts = u32::from_be_bytes([box_content[12], box_content[13], box_content[14], box_content[15]]);
                let dur = u32::from_be_bytes([box_content[16], box_content[17], box_content[18], box_content[19]]);
                (ts as f64, dur as f64)
            } else if box_content.len() >= 32 {
                let ts = u32::from_be_bytes([box_content[20], box_content[21], box_content[22], box_content[23]]);
                let dur = u64::from_be_bytes([
                    box_content[24], box_content[25], box_content[26], box_content[27],
                    box_content[28], box_content[29], box_content[30], box_content[31],
                ]);
                (ts as f64, dur as f64)
            } else {
                (0.0, 0.0)
            };

            if timescale > 0.0 {
                meta.duration_secs = duration / timescale;
            }
        } else if box_type == b"trak" {
            parse_trak_payload(box_content, meta);
        }

        offset += actual_size;
    }
}

fn parse_trak_payload(data: &[u8], meta: &mut Mp4Metadata) {
    let mut is_video = false;
    let mut is_audio = false;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut sample_count = 0u64;

    // Scan for sub-boxes inside trak: tkhd, mdia
    let mut offset = 0;
    while offset + 8 <= data.len() {
        let size = u32::from_be_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]]) as usize;
        let box_type = &data[offset + 4..offset + 8];

        if size < 8 || offset + size > data.len() {
            break;
        }

        let content = &data[offset + 8..offset + size];

        if box_type == b"tkhd" && content.len() >= 80 {
            let version = content[0];
            let (w_fixed, h_fixed) = if version == 0 && content.len() >= 84 {
                let w = u32::from_be_bytes([content[76], content[77], content[78], content[79]]);
                let h = u32::from_be_bytes([content[80], content[81], content[82], content[83]]);
                (w, h)
            } else if version == 1 && content.len() >= 96 {
                let w = u32::from_be_bytes([content[88], content[89], content[90], content[91]]);
                let h = u32::from_be_bytes([content[92], content[93], content[94], content[95]]);
                (w, h)
            } else {
                (0, 0)
            };
            width = w_fixed >> 16;
            height = h_fixed >> 16;
        } else if box_type == b"mdia" {
            // Find hdlr and stsz inside mdia
            if let Some(pos) = content.windows(4).position(|w| w == b"hdlr") {
                if pos + 20 <= content.len() {
                    let hdlr_type = &content[pos + 12..pos + 16];
                    if hdlr_type == b"vide" {
                        is_video = true;
                    } else if hdlr_type == b"soun" {
                        is_audio = true;
                    }
                }
            }

            // Look for sample count in stsz
            if let Some(pos) = content.windows(4).position(|w| w == b"stsz") {
                if pos + 16 <= content.len() {
                    let count = u32::from_be_bytes([
                        content[pos + 12],
                        content[pos + 13],
                        content[pos + 14],
                        content[pos + 15],
                    ]);
                    sample_count = count as u64;
                }
            }
        }

        offset += size;
    }

    if is_audio {
        meta.has_audio = true;
    }

    if is_video {
        if width > 0 {
            meta.width = width;
        }
        if height > 0 {
            meta.height = height;
        }
        if sample_count > 0 && meta.duration_secs > 0.05 {
            let calculated_fps = sample_count as f64 / meta.duration_secs;
            // Round to sensible standard fps (e.g. 29.97, 30.0, 59.94, 60.0)
            meta.fps = (calculated_fps * 100.0).round() / 100.0;
        } else if meta.fps == 0.0 {
            meta.fps = 30.0;
        }
    }
}

/// Checks if an MP4 file exists and has valid header and container structure.
pub fn is_valid_mp4(path: &Path) -> bool {
    parse_mp4_metadata(path).is_ok()
}

/// Discovers and parses all valid recorded MP4 files in the output directory.
pub fn scan_recordings(output_dir: &Path) -> AppResult<Vec<RecordingItem>> {
    if !output_dir.exists() {
        return Ok(Vec::new());
    }

    let mut items = Vec::new();
    let entries = fs::read_dir(output_dir)?;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        // Must end with .mp4
        if let Some(ext) = path.extension() {
            if ext.to_string_lossy().to_lowercase() != "mp4" {
                continue;
            }
        } else {
            continue;
        }

        let filename = entry.file_name().to_string_lossy().to_string();
        if is_partial_staging_filename(&filename) {
            continue;
        }

        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };

        let file_size_bytes = metadata.len();
        // Ignore empty or trivially small unfinalized files
        if file_size_bytes < 64 {
            continue;
        }

        // Parse MP4 container metadata
        let mp4_meta = match parse_mp4_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue, // Skip unfinalized or corrupted files
        };

        let canonical_path = path.canonicalize().unwrap_or_else(|_| path.clone());
        let path_str = canonical_path.to_string_lossy().to_string();

        let created_at_secs = metadata
            .created()
            .unwrap_or_else(|_| metadata.modified().unwrap_or(UNIX_EPOCH))
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let modified_at_secs = metadata
            .modified()
            .unwrap_or(UNIX_EPOCH)
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let thumbnail_url = Some(format!("/api/recordings/thumbnail?id={}", url_encode(&filename)));

        items.push(RecordingItem {
            id: filename.clone(),
            filename,
            path: path_str,
            file_size_bytes,
            created_at_secs,
            modified_at_secs,
            duration_secs: mp4_meta.duration_secs,
            width: mp4_meta.width,
            height: mp4_meta.height,
            fps: mp4_meta.fps,
            has_audio: mp4_meta.has_audio,
            thumbnail_url,
        });
    }

    // Default sort: newest first
    items.sort_by(|a, b| b.created_at_secs.cmp(&a.created_at_secs));

    Ok(items)
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Sanitizes a user-provided filename by removing Windows-forbidden characters.
pub fn sanitize_filename(name: &str) -> String {
    let forbidden = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let clean: String = name
        .chars()
        .filter(|c| !forbidden.contains(c) && !c.is_control())
        .collect();

    let trimmed = clean.trim().trim_matches('.');
    if trimmed.is_empty() {
        "recording".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Validates that the requested filename is strictly confined within `output_dir`.
pub fn validate_confined_path(output_dir: &Path, filename: &str) -> AppResult<PathBuf> {
    if filename.contains('/') || filename.contains('\\') || filename.contains("..") || filename.contains(':') {
        return Err(AppError::SecurityViolation("Invalid filename characters or traversal attempt".to_string()));
    }

    let clean_name = sanitize_filename(filename);
    if clean_name.is_empty() {
        return Err(AppError::SecurityViolation("Filename cannot be empty".to_string()));
    }

    let target_path = output_dir.join(&clean_name);
    let canonical_dir = output_dir.canonicalize().unwrap_or_else(|_| output_dir.to_path_buf());

    // Check directory traversal
    if let Ok(canon_target) = target_path.canonicalize() {
        if !canon_target.starts_with(&canonical_dir) {
            return Err(AppError::SecurityViolation("Path traversal outside output directory".to_string()));
        }
    }

    Ok(target_path)
}

/// Renames a recording securely, ensuring `.mp4` extension and avoiding collisions.
pub fn rename_recording(output_dir: &Path, id: &str, new_name: &str) -> AppResult<RecordingItem> {
    let source_path = validate_confined_path(output_dir, id)?;
    if !source_path.exists() {
        return Err(AppError::Library(format!("Recording '{}' does not exist", id)));
    }

    let mut clean_new_name = sanitize_filename(new_name);
    if !clean_new_name.to_lowercase().ends_with(".mp4") {
        clean_new_name.push_str(".mp4");
    }

    if clean_new_name == id {
        // No-op rename, return current item
        let meta = parse_mp4_metadata(&source_path)?;
        let fs_meta = source_path.metadata()?;
        return Ok(RecordingItem {
            id: id.to_string(),
            filename: id.to_string(),
            path: source_path.to_string_lossy().to_string(),
            file_size_bytes: fs_meta.len(),
            created_at_secs: fs_meta.created().unwrap_or(UNIX_EPOCH).duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
            modified_at_secs: fs_meta.modified().unwrap_or(UNIX_EPOCH).duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
            duration_secs: meta.duration_secs,
            width: meta.width,
            height: meta.height,
            fps: meta.fps,
            has_audio: meta.has_audio,
            thumbnail_url: Some(format!("/api/recordings/thumbnail?id={}", url_encode(id))),
        });
    }

    let dest_path = output_dir.join(&clean_new_name);
    if dest_path.exists() {
        return Err(AppError::Library(format!("Destination file '{}' already exists", clean_new_name)));
    }

    fs::rename(&source_path, &dest_path)?;

    // Parse updated metadata
    let meta = parse_mp4_metadata(&dest_path)?;
    let fs_meta = dest_path.metadata()?;

    let created_at_secs = fs_meta
        .created()
        .unwrap_or(UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let modified_at_secs = fs_meta
        .modified()
        .unwrap_or(UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    Ok(RecordingItem {
        id: clean_new_name.clone(),
        filename: clean_new_name.clone(),
        path: dest_path.canonicalize().unwrap_or(dest_path).to_string_lossy().to_string(),
        file_size_bytes: fs_meta.len(),
        created_at_secs,
        modified_at_secs,
        duration_secs: meta.duration_secs,
        width: meta.width,
        height: meta.height,
        fps: meta.fps,
        has_audio: meta.has_audio,
        thumbnail_url: Some(format!("/api/recordings/thumbnail?id={}", url_encode(&clean_new_name))),
    })
}

/// Deletes a recording and returns confirmation.
pub fn delete_recording(output_dir: &Path, id: &str) -> AppResult<()> {
    let target_path = validate_confined_path(output_dir, id)?;
    if !target_path.exists() {
        return Err(AppError::Library(format!("Recording '{}' does not exist", id)));
    }

    fs::remove_file(&target_path)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScreenshotItem {
    pub id: String,
    pub filename: String,
    pub path: String,
    pub file_size_bytes: u64,
    pub created_at_secs: u64,
    pub modified_at_secs: u64,
    pub width: u32,
    pub height: u32,
    pub url: String,
}

/// Parse PNG width and height directly from the 24-byte IHDR header in < 0.1ms.
pub fn parse_png_dimensions(path: &Path) -> AppResult<(u32, u32)> {
    let mut file = File::open(path)?;
    let mut buf = [0u8; 24];
    file.read_exact(&mut buf)?;
    if &buf[0..8] != &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Err(AppError::Library("Not a valid PNG file (invalid signature)".to_string()));
    }
    if &buf[12..16] != b"IHDR" {
        return Err(AppError::Library("Missing IHDR chunk in PNG header".to_string()));
    }
    let width = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let height = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
    Ok((width, height))
}

/// Scan a directory for all valid PNG screenshot files.
pub fn scan_screenshots(dir: &Path) -> AppResult<Vec<ScreenshotItem>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut items = Vec::new();
    let entries = fs::read_dir(dir)?;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if ext == "png" {
                if let Ok(metadata) = entry.metadata() {
                    let file_size_bytes = metadata.len();
                    if file_size_bytes < 32 {
                        continue;
                    }

                    let (width, height) = parse_png_dimensions(&path).unwrap_or((0, 0));

                    let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                    let id = filename.clone();
                    let path_str = path.to_string_lossy().to_string();

                    let created_at_secs = metadata
                        .created()
                        .unwrap_or(metadata.modified().unwrap_or(UNIX_EPOCH))
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);

                    let modified_at_secs = metadata
                        .modified()
                        .unwrap_or(metadata.created().unwrap_or(UNIX_EPOCH))
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);

                    let url = format!("/api/screenshots/image?id={}", url_encode(&id));

                    items.push(ScreenshotItem {
                        id,
                        filename,
                        path: path_str,
                        file_size_bytes,
                        created_at_secs,
                        modified_at_secs,
                        width,
                        height,
                        url,
                    });
                }
            }
        }
    }

    // Sort newest first
    items.sort_by(|a, b| b.modified_at_secs.cmp(&a.modified_at_secs));
    Ok(items)
}

/// Renames a screenshot file safely, maintaining the `.png` extension and returning updated item.
pub fn rename_screenshot(base_dir: &Path, id: &str, new_name: &str) -> AppResult<ScreenshotItem> {
    let source_path = validate_confined_path(base_dir, id)?;
    if !source_path.exists() {
        return Err(AppError::Library(format!("Screenshot '{}' does not exist", id)));
    }

    let mut clean_new_name = sanitize_filename(new_name);
    if !clean_new_name.to_lowercase().ends_with(".png") {
        clean_new_name.push_str(".png");
    }

    let target_path = validate_confined_path(base_dir, &clean_new_name)?;
    if target_path.exists() && target_path != source_path {
        return Err(AppError::Library(format!("A screenshot named '{}' already exists", clean_new_name)));
    }

    fs::rename(&source_path, &target_path)?;

    let metadata = fs::metadata(&target_path)?;
    let (width, height) = parse_png_dimensions(&target_path).unwrap_or((0, 0));

    let created_at_secs = metadata
        .created()
        .unwrap_or(metadata.modified().unwrap_or(UNIX_EPOCH))
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let modified_at_secs = metadata
        .modified()
        .unwrap_or(metadata.created().unwrap_or(UNIX_EPOCH))
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    Ok(ScreenshotItem {
        id: clean_new_name.clone(),
        filename: clean_new_name.clone(),
        path: target_path.to_string_lossy().to_string(),
        file_size_bytes: metadata.len(),
        created_at_secs,
        modified_at_secs,
        width,
        height,
        url: format!("/api/screenshots/image?id={}", url_encode(&clean_new_name)),
    })
}

/// Deletes a screenshot file with path traversal protection.
pub fn delete_screenshot(base_dir: &Path, id: &str) -> AppResult<()> {
    let target_path = validate_confined_path(base_dir, id)?;
    if !target_path.exists() {
        return Err(AppError::Library(format!("Screenshot '{}' does not exist", id)));
    }

    fs::remove_file(&target_path)?;
    Ok(())
}

fn validate_existing_directory(dir: &Path) -> Result<PathBuf, TrimPlanError> {
    let meta = match fs::metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(TrimPlanError::MissingOutputDirectory(dir.to_path_buf()));
        }
        Err(e) => return Err(TrimPlanError::Io(e)),
    };
    if !meta.is_dir() {
        return Err(TrimPlanError::InvalidOutputDirectory(dir.to_path_buf()));
    }
    Ok(dir.canonicalize()?)
}

fn collect_existing_names_lower(dir: &Path) -> Result<Vec<String>, TrimPlanError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        names.push(entry.file_name().to_string_lossy().to_ascii_lowercase());
    }
    Ok(names)
}

fn path_occupied(
    candidate_path: &Path,
    candidate_name: &str,
    existing_lower: &[String],
) -> Result<bool, TrimPlanError> {
    let lower = candidate_name.to_ascii_lowercase();
    if existing_lower.iter().any(|existing| existing == &lower) {
        return Ok(true);
    }
    match fs::symlink_metadata(candidate_path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(TrimPlanError::Io(e)),
    }
}

fn validate_confined_mp4_source(
    output_dir: &Path,
    canon_dir: &Path,
    source_id: &str,
) -> Result<PathBuf, TrimPlanError> {
    if source_id.is_empty() || source_id != source_id.trim() {
        return Err(TrimPlanError::InvalidSourceId(source_id.to_string()));
    }
    if source_id.contains('/')
        || source_id.contains('\\')
        || source_id.contains("..")
        || source_id.contains(':')
    {
        return Err(TrimPlanError::SecurityViolation(
            "Invalid path characters in source recording id".to_string(),
        ));
    }
    if sanitize_filename(source_id) != source_id {
        return Err(TrimPlanError::InvalidSourceId(source_id.to_string()));
    }
    let lower = source_id.to_ascii_lowercase();
    if !lower.ends_with(".mp4") || is_partial_staging_filename(source_id) {
        return Err(TrimPlanError::InvalidSourceId(source_id.to_string()));
    }

    let target_path = validate_confined_path(output_dir, source_id)
        .map_err(|e| TrimPlanError::SecurityViolation(e.to_string()))?;

    let meta = match fs::metadata(&target_path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(TrimPlanError::SourceNotFound(source_id.to_string()));
        }
        Err(e) => return Err(TrimPlanError::Io(e)),
    };
    if !meta.is_file() {
        return Err(TrimPlanError::InvalidSourceId(source_id.to_string()));
    }

    let canon_target = target_path.canonicalize()?;
    if !canon_target.starts_with(canon_dir) {
        return Err(TrimPlanError::SecurityViolation(
            "Source recording escapes output directory".to_string(),
        ));
    }

    Ok(canon_target)
}

fn derive_output_stem(source_id: &str, custom_output_name: Option<&str>) -> Result<String, TrimPlanError> {
    let source_stem = &source_id[..source_id.len() - 4];
    let Some(raw) = custom_output_name else {
        return Ok(format!("{}_trimmed", source_stem));
    };

    if raw.contains('/') || raw.contains('\\') || raw.contains("..") || raw.contains(':') {
        return Err(TrimPlanError::SecurityViolation(
            "Invalid path characters in custom output name".to_string(),
        ));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(TrimPlanError::InvalidOutputName(
            "Custom output name cannot be empty".to_string(),
        ));
    }

    let sanitized = sanitize_filename(trimmed);
    let stem_raw = if sanitized.to_ascii_lowercase().ends_with(".mp4") {
        &sanitized[..sanitized.len() - 4]
    } else {
        sanitized.as_str()
    };
    let stem = stem_raw.trim().trim_matches('.');
    if stem.is_empty() || stem.to_ascii_lowercase().ends_with(".partial") {
        return Err(TrimPlanError::InvalidOutputName(raw.to_string()));
    }

    Ok(stem.to_string())
}

/// Validate that `job_id` is a safe single filename component (`[A-Za-z0-9_-]+`, bounded length).
pub fn validate_export_job_id(job_id: &str) -> Result<(), TrimPlanError> {
    if job_id.is_empty() || job_id.len() > MAX_JOB_ID_LEN {
        return Err(TrimPlanError::InvalidJobId(job_id.to_string()));
    }
    if !job_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(TrimPlanError::InvalidJobId(job_id.to_string()));
    }
    Ok(())
}

/// Plan a non-overwriting `.mp4` output path inside `output_dir` derived from a validated
/// `source_id`.
///
/// Naming policy (per Phase 8 specification):
/// - Default stem: `<source_stem>_trimmed`, probing `<stem>.mp4`, `<stem> (1).mp4`, `<stem> (2).mp4`, ...
/// - Treats files, directories, symlinks, and case-insensitive matches on Windows as occupied.
/// - Note: This pre-flight planner does not acquire an exclusive filesystem lock; Step 5's
///   `ExportJobCoordinator` and atomic same-volume `rename` perform final destination checks.
pub fn plan_trimmed_output_path(
    output_dir: &Path,
    source_id: &str,
    custom_output_name: Option<&str>,
) -> Result<PlannedTrimOutput, TrimPlanError> {
    let canon_dir = validate_existing_directory(output_dir)?;
    let source_path = validate_confined_mp4_source(output_dir, &canon_dir, source_id)?;
    let base_stem = derive_output_stem(source_id, custom_output_name)?;
    let existing_lower = collect_existing_names_lower(&canon_dir)?;

    for idx in 0..=MAX_COLLISION_INDEX {
        let candidate_stem = if idx == 0 {
            base_stem.clone()
        } else {
            format!("{} ({})", base_stem, idx)
        };
        let candidate_name = format!("{}.mp4", candidate_stem);

        if is_partial_staging_filename(&candidate_name) {
            return Err(TrimPlanError::InvalidOutputName(candidate_name));
        }
        if candidate_name.eq_ignore_ascii_case(source_id) {
            continue;
        }

        let candidate_path = validate_confined_path(output_dir, &candidate_name)
            .map_err(|e| TrimPlanError::SecurityViolation(e.to_string()))?;

        if !path_occupied(&candidate_path, &candidate_name, &existing_lower)? {
            return Ok(PlannedTrimOutput {
                source_id: source_id.to_string(),
                source_path,
                output_filename: candidate_name,
                output_stem: candidate_stem,
                output_path: candidate_path,
            });
        }
    }

    Err(TrimPlanError::OutputCollisionExhausted(base_stem))
}

/// Plan a same-volume staging `.partial.mp4` path in the same parent directory as `output_path`,
/// following `<output_stem>.<job_id>.partial.mp4`.
pub fn plan_staging_path(output_path: &Path, job_id: &str) -> Result<PathBuf, TrimPlanError> {
    validate_export_job_id(job_id)?;

    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| TrimPlanError::InvalidOutputName("Missing output parent directory".to_string()))?;
    let canon_parent = validate_existing_directory(parent)?;

    let output_name = output_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| TrimPlanError::InvalidOutputName("Missing output filename".to_string()))?;

    let lower = output_name.to_ascii_lowercase();
    if !lower.ends_with(".mp4") || is_partial_staging_filename(output_name) {
        return Err(TrimPlanError::InvalidOutputName(output_name.to_string()));
    }

    let output_stem = &output_name[..output_name.len() - 4];
    if output_stem.is_empty() {
        return Err(TrimPlanError::InvalidOutputName(output_name.to_string()));
    }

    let staging_filename = format!("{}.{}.partial.mp4", output_stem, job_id);
    let staging_path = validate_confined_path(parent, &staging_filename)
        .map_err(|e| TrimPlanError::SecurityViolation(e.to_string()))?;

    if staging_path.parent() != Some(parent) {
        return Err(TrimPlanError::StagingDirectoryMismatch);
    }

    let existing_lower = collect_existing_names_lower(&canon_parent)?;
    if path_occupied(&staging_path, &staging_filename, &existing_lower)? {
        return Err(TrimPlanError::StagingAlreadyExists(staging_path));
    }

    Ok(staging_path)
}

/// Plan both the non-overwriting final `.mp4` path and its same-volume `.partial.mp4` staging path.
pub fn plan_trim_paths(
    output_dir: &Path,
    source_id: &str,
    custom_output_name: Option<&str>,
    job_id: &str,
) -> Result<PlannedTrimPaths, TrimPlanError> {
    let output = plan_trimmed_output_path(output_dir, source_id, custom_output_name)?;
    let staging_path = plan_staging_path(&output.output_path, job_id)?;
    let staging_filename = staging_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| TrimPlanError::InvalidOutputName("Invalid staging filename".to_string()))?
        .to_string();

    Ok(PlannedTrimPaths {
        source_id: output.source_id,
        source_path: output.source_path,
        output_filename: output.output_filename,
        output_stem: output.output_stem,
        output_path: output.output_path,
        job_id: job_id.to_string(),
        staging_filename,
        staging_path,
    })
}

/// Returns `true` only when `filename` strictly matches OpenScreenRec's staging convention
/// `<non_empty_stem>.osr_trim_<32_hex>.partial.mp4` (case-insensitive `.partial.mp4`).
pub fn is_app_export_staging_filename(filename: &str) -> bool {
    if filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.contains(':')
    {
        return false;
    }

    let lower = filename.to_ascii_lowercase();
    if !lower.ends_with(".partial.mp4") {
        return false;
    }

    let before_partial = &filename[..filename.len() - ".partial.mp4".len()];
    let Some((stem, job_id)) = before_partial.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || stem.ends_with('.') {
        return false;
    }
    let Some(hex_part) = job_id.strip_prefix(EXPORT_JOB_ID_PREFIX) else {
        return false;
    };
    hex_part.len() == 32
        && hex_part
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        && validate_export_job_id(job_id).is_ok()
}

/// Safely remove stale OpenScreenRec export `.partial.mp4` staging files in `output_dir`.
///
/// - Only inspects regular files directly inside `output_dir`.
/// - Never follows or deletes symlinks/junctions or files escaping `output_dir`.
/// - Never deletes files matching `is_app_export_staging_filename` unless they match the
///   OpenScreenRec job staging convention, and preserves any filename listed in
///   `active_staging_filenames` (case-insensitive on Windows).
/// - Idempotent and resilient to per-file deletion errors.
pub fn cleanup_stale_partial_exports(
    output_dir: &Path,
    active_staging_filenames: &[&str],
) -> AppResult<usize> {
    let Ok(dir_meta) = fs::symlink_metadata(output_dir) else {
        return Ok(0);
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Ok(0);
    }

    let Ok(canon_dir) = output_dir.canonicalize() else {
        return Ok(0);
    };
    let Ok(entries) = fs::read_dir(&canon_dir) else {
        return Ok(0);
    };

    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if !is_app_export_staging_filename(name) {
            continue;
        }
        if active_staging_filenames
            .iter()
            .any(|active| active.eq_ignore_ascii_case(name))
        {
            continue;
        }

        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            continue;
        }
        let Ok(canon_entry) = entry_path.canonicalize() else {
            continue;
        };
        if canon_entry.parent() != Some(canon_dir.as_path()) {
            continue;
        }

        if fs::remove_file(&canon_entry).is_ok() {
            removed += 1;
        }
    }

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(sanitize_filename("valid_name.mp4"), "valid_name.mp4");
        assert_eq!(sanitize_filename("bad:name/test?.mp4"), "badnametest.mp4");
        assert_eq!(sanitize_filename("..."), "recording");
        assert_eq!(sanitize_filename("  spaces and special * < >  "), "spaces and special");
    }

    #[test]
    fn test_path_traversal_prevention() {
        let temp_dir = std::env::temp_dir().join("openscreenrec_test_lib");
        let _ = fs::create_dir_all(&temp_dir);

        assert!(validate_confined_path(&temp_dir, "../windows/system32/cmd.exe").is_err());
        assert!(validate_confined_path(&temp_dir, "..\\something.mp4").is_err());
        assert!(validate_confined_path(&temp_dir, "normal_file.mp4").is_ok());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    fn make_test_mp4_bytes(duration_ms: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&24u32.to_be_bytes());
        out.extend_from_slice(b"ftypmp42");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"mp42isom");

        let mut mvhd_payload = vec![0u8; 24];
        mvhd_payload[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd_payload[16..20].copy_from_slice(&duration_ms.to_be_bytes());

        let mvhd_size = (8 + mvhd_payload.len()) as u32;
        let free_size = 24u32;
        let moov_size = 8 + mvhd_size + free_size;
        out.extend_from_slice(&moov_size.to_be_bytes());
        out.extend_from_slice(b"moov");
        out.extend_from_slice(&mvhd_size.to_be_bytes());
        out.extend_from_slice(b"mvhd");
        out.extend_from_slice(&mvhd_payload);
        out.extend_from_slice(&free_size.to_be_bytes());
        out.extend_from_slice(b"free");
        out.extend_from_slice(&[b'P'; 16]);
        out
    }

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openscreenrec_step2_{}_{}",
            label,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_trim_range_validation_rules_and_overflow_bounds() {
        // Valid range
        let valid = validate_trim_range(2_500_000, 15_000_000, 30_000_000).unwrap();
        assert_eq!(valid.start_100ns, 2_500_000);
        assert_eq!(valid.end_100ns, 15_000_000);
        assert_eq!(valid.duration_100ns(), 12_500_000);

        // Exactly 100 ms (1_000_000 ticks) accepted
        let exact_min = validate_trim_range(0, MIN_TRIM_DURATION_100NS, 10_000_000).unwrap();
        assert_eq!(exact_min.duration_100ns(), MIN_TRIM_DURATION_100NS);

        // Less than 100 ms rejected
        assert_eq!(
            validate_trim_range(5_000_000, 5_999_999, 10_000_000),
            Err(TrimValidationError::DurationTooShort {
                duration_100ns: 999_999,
                min_duration_100ns: MIN_TRIM_DURATION_100NS,
            })
        );

        // Negative start rejected (never clamped)
        assert_eq!(
            validate_trim_range(-1, 5_000_000, 10_000_000),
            Err(TrimValidationError::NegativeStart { start_100ns: -1 })
        );

        // Zero-length range rejected
        assert_eq!(
            validate_trim_range(5_000_000, 5_000_000, 10_000_000),
            Err(TrimValidationError::EndNotAfterStart {
                start_100ns: 5_000_000,
                end_100ns: 5_000_000,
            })
        );

        // End before start rejected
        assert_eq!(
            validate_trim_range(6_000_000, 4_000_000, 10_000_000),
            Err(TrimValidationError::EndNotAfterStart {
                start_100ns: 6_000_000,
                end_100ns: 4_000_000,
            })
        );

        // Beyond source duration rejected (never clamped)
        assert_eq!(
            validate_trim_range(0, 10_000_001, 10_000_000),
            Err(TrimValidationError::ExceedsSourceDuration {
                end_100ns: 10_000_001,
                source_duration_100ns: 10_000_000,
            })
        );

        // Invalid source duration
        assert_eq!(
            validate_trim_range(0, 1_000_000, 0),
            Err(TrimValidationError::InvalidSourceDuration {
                source_duration_100ns: 0,
            })
        );

        // Very large valid timestamps near i64::MAX
        let large_ok = validate_trim_range(10_000_000, i64::MAX, i64::MAX).unwrap();
        assert_eq!(large_ok.duration_100ns(), i64::MAX - 10_000_000);

        // Checked arithmetic and overflow boundaries in ms -> 100ns conversion
        let max_valid_ms = (i64::MAX / TICKS_PER_MS_100NS) as u64;
        assert_eq!(ms_to_100ns(max_valid_ms), Ok((max_valid_ms as i64) * TICKS_PER_MS_100NS));
        assert_eq!(
            ms_to_100ns(max_valid_ms + 1),
            Err(TrimValidationError::TimestampOverflow)
        );
        assert_eq!(
            ms_to_100ns(u64::MAX),
            Err(TrimValidationError::TimestampOverflow)
        );
        assert_eq!(
            validate_trim_range_ms(0, max_valid_ms + 1, i64::MAX),
            Err(TrimValidationError::TimestampOverflow)
        );
        let ms_ok = validate_trim_range_ms(100, 200, 5_000_000).unwrap();
        assert_eq!(ms_ok.start_100ns, 1_000_000);
        assert_eq!(ms_ok.end_100ns, 2_000_000);
    }

    #[test]
    fn test_output_path_planner_collisions_and_validation() {
        let dir = make_temp_dir("out_planner");
        let source_bytes = make_test_mp4_bytes(3000);
        let source_path = dir.join("clip_alpha.mp4");
        fs::write(&source_path, &source_bytes).unwrap();

        // 1. First available default name
        let p0 = plan_trimmed_output_path(&dir, "clip_alpha.mp4", None).unwrap();
        assert_eq!(p0.output_filename, "clip_alpha_trimmed.mp4");
        assert_eq!(p0.output_stem, "clip_alpha_trimmed");
        assert_eq!(p0.output_path, dir.join("clip_alpha_trimmed.mp4"));

        // 2. Existing filename collision -> (1)
        fs::write(&p0.output_path, b"existing_1").unwrap();
        let p1 = plan_trimmed_output_path(&dir, "clip_alpha.mp4", None).unwrap();
        assert_eq!(p1.output_filename, "clip_alpha_trimmed (1).mp4");

        // 3. Multiple consecutive collisions + directory occupying a candidate slot
        fs::write(&p1.output_path, b"existing_2").unwrap();
        fs::create_dir(dir.join("clip_alpha_trimmed (2).mp4")).unwrap();
        let p3 = plan_trimmed_output_path(&dir, "clip_alpha.mp4", None).unwrap();
        assert_eq!(p3.output_filename, "clip_alpha_trimmed (3).mp4");

        // 4. Case-insensitive collision handling on Windows
        let dir_case = make_temp_dir("out_case");
        fs::write(dir_case.join("MyClip.mp4"), &source_bytes).unwrap();
        fs::write(dir_case.join("MYCLIP_TRIMMED.MP4"), b"upper_case").unwrap();
        let p_case = plan_trimmed_output_path(&dir_case, "MyClip.mp4", None).unwrap();
        assert_eq!(p_case.output_filename, "MyClip_trimmed (1).mp4");

        // 5. Custom name matching source_id never overwrites source
        let p_same = plan_trimmed_output_path(&dir_case, "MyClip.mp4", Some("MyClip.mp4")).unwrap();
        assert_eq!(p_same.output_filename, "MyClip (1).mp4");

        // 6. Invalid source IDs / traversal / partial rejected
        assert!(matches!(
            plan_trimmed_output_path(&dir, "../escape.mp4", None),
            Err(TrimPlanError::SecurityViolation(_))
        ));
        assert!(matches!(
            plan_trimmed_output_path(&dir, "C:\\bad.mp4", None),
            Err(TrimPlanError::SecurityViolation(_))
        ));
        assert!(matches!(
            plan_trimmed_output_path(&dir, "clip*.mp4", None),
            Err(TrimPlanError::InvalidSourceId(_))
        ));
        assert!(matches!(
            plan_trimmed_output_path(&dir, "clip_alpha.job1.partial.mp4", None),
            Err(TrimPlanError::InvalidSourceId(_))
        ));
        assert!(matches!(
            plan_trimmed_output_path(&dir, "missing.mp4", None),
            Err(TrimPlanError::SourceNotFound(_))
        ));

        // 7. Missing output directory and non-directory filesystem errors
        let missing_dir = dir.join("does_not_exist");
        assert!(matches!(
            plan_trimmed_output_path(&missing_dir, "clip_alpha.mp4", None),
            Err(TrimPlanError::MissingOutputDirectory(_))
        ));
        let file_as_dir = dir.join("not_a_dir.txt");
        fs::write(&file_as_dir, b"file").unwrap();
        assert!(matches!(
            plan_trimmed_output_path(&file_as_dir, "clip_alpha.mp4", None),
            Err(TrimPlanError::InvalidOutputDirectory(_))
        ));

        // Source file remains unmodified
        assert_eq!(fs::read(&source_path).unwrap(), source_bytes);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir_case);
    }

    #[test]
    fn test_staging_path_planner_and_collisions() {
        let dir = make_temp_dir("staging_planner");
        let source_path = dir.join("demo.mp4");
        fs::write(&source_path, make_test_mp4_bytes(2000)).unwrap();

        let planned = plan_trim_paths(&dir, "demo.mp4", None, "job_2026-01").unwrap();
        assert_eq!(planned.output_filename, "demo_trimmed.mp4");
        assert_eq!(planned.staging_filename, "demo_trimmed.job_2026-01.partial.mp4");
        assert_eq!(planned.staging_path.parent(), planned.output_path.parent());
        assert_eq!(
            planned.staging_path.extension().and_then(|s| s.to_str()),
            Some("mp4")
        );

        // Existing staging collision fails without overwriting existing file
        fs::write(&planned.staging_path, b"KEEP_EXISTING_STAGING").unwrap();
        assert!(matches!(
            plan_staging_path(&planned.output_path, "job_2026-01"),
            Err(TrimPlanError::StagingAlreadyExists(_))
        ));
        assert_eq!(
            fs::read(&planned.staging_path).unwrap(),
            b"KEEP_EXISTING_STAGING"
        );

        // Invalid job IDs rejected
        for bad_job in [
            "",
            "job.1",
            "job/1",
            "job\\1",
            "../job",
            "job 1",
            "job:1",
            &"a".repeat(65),
        ] {
            assert!(
                matches!(
                    plan_staging_path(&planned.output_path, bad_job),
                    Err(TrimPlanError::InvalidJobId(_))
                ),
                "Expected InvalidJobId for {:?}",
                bad_job
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_scan_recordings_excludes_partial_staging_files_case_insensitively() {
        let dir = make_temp_dir("scan_partial");
        let valid_mp4 = make_test_mp4_bytes(4500);

        fs::write(dir.join("normal_clip.mp4"), &valid_mp4).unwrap();
        fs::write(dir.join("clip_partial.mp4"), &valid_mp4).unwrap();
        // Valid-looking MP4 containers using staging pattern must still be excluded
        fs::write(dir.join("normal_clip_trimmed.job1.partial.mp4"), &valid_mp4).unwrap();
        fs::write(dir.join("UPPER.JOB2.PARTIAL.MP4"), &valid_mp4).unwrap();
        fs::write(dir.join("mixed.job3.Partial.Mp4"), &valid_mp4).unwrap();

        let items = scan_recordings(&dir).unwrap();
        assert_eq!(items.len(), 2);

        let names: Vec<&str> = items.iter().map(|i| i.filename.as_str()).collect();
        assert!(names.contains(&"normal_clip.mp4"));
        assert!(names.contains(&"clip_partial.mp4"));
        assert!(!names.iter().any(|n| n.to_ascii_lowercase().ends_with(".partial.mp4")));

        let normal = items.iter().find(|i| i.filename == "normal_clip.mp4").unwrap();
        assert!((normal.duration_secs - 4.5).abs() < 0.01);
        assert_eq!(normal.file_size_bytes, valid_mp4.len() as u64);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_app_export_staging_filename_convention() {
        let valid = "clip_trimmed.osr_trim_0123456789abcdef0123456789abcdef.partial.mp4";
        assert!(is_app_export_staging_filename(valid));
        assert!(is_app_export_staging_filename(
            "clip (1).osr_trim_fedcba9876543210fedcba9876543210.PARTIAL.MP4"
        ));

        // Unrelated or malformed .partial.mp4 filenames must NOT match app cleanup convention
        for invalid in [
            "random.partial.mp4",
            "clip.job1.partial.mp4",
            ".osr_trim_0123456789abcdef0123456789abcdef.partial.mp4",
            "clip..osr_trim_0123456789abcdef0123456789abcdef.partial.mp4",
            "clip.osr_trim_SHORT.partial.mp4",
            "clip.osr_trim_0123456789abcdef0123456789abcdeg.partial.mp4",
            "sub/clip.osr_trim_0123456789abcdef0123456789abcdef.partial.mp4",
            "clip_trimmed.mp4",
        ] {
            assert!(
                !is_app_export_staging_filename(invalid),
                "Should reject non-convention name {:?}",
                invalid
            );
        }
    }

    #[test]
    fn test_cleanup_stale_partial_exports_confinement_active_and_idempotence() {
        let dir = make_temp_dir("cleanup_stale");
        let outside_dir = make_temp_dir("cleanup_outside");
        let outside_target = outside_dir.join("outside.osr_trim_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.partial.mp4");
        fs::write(&outside_target, b"OUTSIDE").unwrap();

        let active_name = "active_trimmed.osr_trim_11111111111111111111111111111111.partial.mp4";
        let stale_name = "stale_trimmed.osr_trim_22222222222222222222222222222222.partial.mp4";
        let foreign_partial = "user_other_tool.partial.mp4";
        let real_mp4 = "recording_1.mp4";
        let tricky_dir = dir.join("dir_named.osr_trim_33333333333333333333333333333333.partial.mp4");

        fs::write(dir.join(active_name), b"ACTIVE_STAGING").unwrap();
        fs::write(dir.join(stale_name), b"STALE_STAGING").unwrap();
        fs::write(dir.join(foreign_partial), b"FOREIGN_PARTIAL").unwrap();
        fs::write(dir.join(real_mp4), make_test_mp4_bytes(1000)).unwrap();
        fs::create_dir_all(&tricky_dir).unwrap();

        let upper_active = active_name.to_ascii_uppercase();
        let first_removed = cleanup_stale_partial_exports(&dir, &[&upper_active]).unwrap();
        assert_eq!(first_removed, 1);

        assert!(!dir.join(stale_name).exists(), "Stale app staging file must be deleted");
        assert!(dir.join(active_name).exists(), "Active staging file must be preserved");
        assert!(dir.join(foreign_partial).exists(), "Non-app .partial.mp4 must not be deleted");
        assert!(dir.join(real_mp4).exists(), "Real recording must not be deleted");
        assert!(tricky_dir.is_dir(), "Directories must not be deleted");
        assert!(outside_target.exists(), "Files outside output_dir must remain untouched");

        // Second pass must be idempotent
        let second_removed = cleanup_stale_partial_exports(&dir, &[&upper_active]).unwrap();
        assert_eq!(second_removed, 0);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn test_scan_real_recordings() {
        let Some(user_profile) = std::env::var_os("USERPROFILE") else {
            return;
        };
        let real_dir = PathBuf::from(user_profile).join("Videos").join("OpenScreenRec");
        if real_dir.exists() {
            let items = scan_recordings(&real_dir).expect("Should scan recordings");
            println!("Found {} valid MP4 recordings in {:?}", items.len(), real_dir);
            assert!(!items.is_empty(), "Expected to discover real recordings");
            for item in items.iter().take(5) {
                println!("  - {}: {:.2}s, {}x{}, fps={:.1}, audio={}, size={}",
                    item.filename, item.duration_secs, item.width, item.height, item.fps, item.has_audio, item.file_size_bytes
                );
                assert!(item.duration_secs > 0.0);
            }
        }
    }
}
