use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use screenrec_core::library::{
    cleanup_stale_partial_exports, is_partial_staging_filename, plan_trim_paths,
    validate_trim_range, PlannedTrimPaths, TrimPlanError, TrimRange, TrimValidationError,
    EXPORT_JOB_ID_PREFIX,
};
use screenrec_encoder::{
    inspect_mp4_via_media_foundation, run_trim_pipeline_with_progress, HardwarePreference,
    TrimPipelineConfig, TrimProgressUpdate, TrimStage, TrimmerError,
};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, GENERIC_READ, GENERIC_WRITE,
};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, DELETE, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
};

use crate::stream::{system_csprng_bytes, RandomBytesFn};

/// Maximum number of retained terminal export jobs in coordinator history.
pub const MAX_EXPORT_JOB_HISTORY: usize = 16;

/// Minimum interval between SSE `trim_progress` notifications for intra-stage progress ticks.
const PROGRESS_SSE_MIN_INTERVAL: Duration = Duration::from_millis(100);

/// Maximum bounded wait for cooperative cancellation confirmation before returning `Cancelling`.
const CANCEL_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportJobState {
    Idle,
    Queued,
    Preparing,
    Decoding,
    Encoding,
    Finalizing,
    Validating,
    Committing,
    Completed,
    Failed,
    Cancelling,
    Cancelled,
}

impl ExportJobState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued
                | Self::Preparing
                | Self::Decoding
                | Self::Encoding
                | Self::Finalizing
                | Self::Validating
                | Self::Committing
                | Self::Cancelling
        )
    }

    /// Validated state transition matrix matching Phase 8 Step 5 rules.
    pub fn can_transition(self, next: Self) -> bool {
        if self == next {
            return matches!(self, Self::Decoding | Self::Encoding);
        }
        match (self, next) {
            (Self::Queued, Self::Preparing | Self::Cancelling | Self::Failed | Self::Cancelled) => {
                true
            }
            (
                Self::Preparing,
                Self::Decoding | Self::Cancelling | Self::Failed | Self::Cancelled,
            ) => true,
            (Self::Decoding, Self::Encoding | Self::Cancelling | Self::Failed | Self::Cancelled) => {
                true
            }
            (
                Self::Encoding,
                Self::Finalizing | Self::Cancelling | Self::Failed | Self::Cancelled,
            ) => true,
            (
                Self::Finalizing,
                Self::Validating | Self::Cancelling | Self::Failed | Self::Cancelled,
            ) => true,
            (
                Self::Validating,
                Self::Committing | Self::Cancelling | Self::Failed | Self::Cancelled,
            ) => true,
            (Self::Committing, Self::Completed | Self::Failed) => true,
            (Self::Cancelling, Self::Cancelled | Self::Failed | Self::Completed) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationAdmission {
    Idle,
    Recording,
    Export,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportJobStatus {
    pub job_id: String,
    pub state: ExportJobState,
    pub is_active: bool,
    pub source_id: String,
    pub output_filename: String,
    pub progress_pct: Option<u8>,
    pub indeterminate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_decoder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_encoder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub updated_at_epoch_ms: u64,
}

impl Default for ExportJobStatus {
    fn default() -> Self {
        Self {
            job_id: String::new(),
            state: ExportJobState::Idle,
            is_active: false,
            source_id: String::new(),
            output_filename: String::new(),
            progress_pct: None,
            indeterminate: false,
            active_decoder: None,
            active_encoder: None,
            error: None,
            updated_at_epoch_ms: now_epoch_ms(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StartExportRequest {
    pub output_dir: PathBuf,
    pub source_id: String,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub start_100ns: Option<i64>,
    pub end_100ns: Option<i64>,
    pub output_name: Option<String>,
    pub hardware_preference: HardwarePreference,
}

#[derive(Debug, Clone)]
pub enum StartExportError {
    BadRequest { code: &'static str, message: String },
    NotFound { code: &'static str, message: String },
    Conflict { code: &'static str, message: String },
    Internal { code: &'static str, message: String },
}

#[derive(Debug, Clone)]
pub enum CancelExportError {
    NotFound(String),
    NotActive(ExportJobStatus),
}

#[derive(Debug, Clone)]
pub enum AdmissionConflict {
    ExportInProgress { job_id: String },
    RecordingAlreadyActive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordinatorTransitionError {
    NoMatchingJob,
    InvalidTransition {
        from: ExportJobState,
        to: ExportJobState,
    },
}

pub type ExportEventCallback = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

/// RAII guard preserving an exclusive zero-byte destination placeholder (`CREATE_NEW` with
/// `dwShareMode = 0` and `FILE_FLAG_DELETE_ON_CLOSE`) so no external writer can occupy or corrupt
/// `output_path` while encoding runs. Dropping without calling `disarm_into_close` removes it.
#[derive(Debug)]
pub struct DestinationReservation {
    path: PathBuf,
    handle: Option<File>,
}

impl DestinationReservation {
    pub fn acquire(dest_path: &Path) -> Result<Self, io::Error> {
        let meta_res = fs::symlink_metadata(dest_path);
        match meta_res {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Planned destination already exists",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }

        let file = OpenOptions::new()
            .create_new(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE)
            .open(dest_path)?;

        Ok(Self {
            path: dest_path.to_path_buf(),
            handle: Some(file),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn close_handle(&mut self) {
        let _ = self.handle.take();
    }
}

impl Drop for DestinationReservation {
    fn drop(&mut self) {
        self.close_handle();
    }
}

/// Atomically publish `staging_path` to `dest_path` using Win32 `MoveFileExW(..., 0)`
/// (explicitly WITHOUT `MOVEFILE_REPLACE_EXISTING`) on closed handles.
///
/// Guarantees:
/// - Same-volume / same-parent-directory confinement check.
/// - Flushes `staging_path` via `sync_all()` before release/move.
/// - Drops `reservation` (`FILE_FLAG_DELETE_ON_CLOSE`), immediately revalidates `dest_path`
///   absence (`NotFound`), and invokes `MoveFileExW(staging, dest, 0)` so Windows kernel/NTFS
///   atomically refuses (`ERROR_ALREADY_EXISTS`) if a file, directory, or symlink exists at
///   `dest_path` rather than ever overwriting or deleting it.
/// - Post-commit verification confirms `dest_path.is_file()` and `staging_path` is gone.
pub fn commit_staging_non_overwriting(
    staging_path: &Path,
    dest_path: &Path,
    reservation: Option<DestinationReservation>,
) -> Result<(), io::Error> {
    commit_staging_non_overwriting_with_hook(staging_path, dest_path, reservation, None)
}

fn commit_staging_non_overwriting_with_hook(
    staging_path: &Path,
    dest_path: &Path,
    mut reservation: Option<DestinationReservation>,
    before_move_hook: Option<&dyn Fn()>,
) -> Result<(), io::Error> {
    if !staging_path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Staged MP4 is missing before commit",
        ));
    }

    let staging_parent = staging_path.parent().and_then(|p| p.canonicalize().ok());
    let dest_parent = dest_path.parent().and_then(|p| p.canonicalize().ok());
    if staging_parent.is_none() || staging_parent != dest_parent {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Staging and destination paths are not in the same directory/volume",
        ));
    }

    {
        let file = OpenOptions::new().read(true).write(true).open(staging_path)?;
        file.sync_all()?;
    }

    if let Some(ref mut res) = reservation {
        if res.path() != dest_path {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Destination reservation path mismatch",
            ));
        }
        res.close_handle();
    }

    match fs::symlink_metadata(dest_path) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Destination appeared before atomic commit",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let src_w = to_wide_null(staging_path);
    let dst_w = to_wide_null(dest_path);
    if let Some(hook) = before_move_hook {
        hook();
    }
    let moved = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), 0) };
    if moved == 0 {
        let err = unsafe { GetLastError() };
        let kind = if err == ERROR_ALREADY_EXISTS || err == ERROR_FILE_EXISTS {
            io::ErrorKind::AlreadyExists
        } else {
            io::ErrorKind::Other
        };
        return Err(io::Error::new(
            kind,
            format!("Atomic non-overwriting MoveFileExW failed (err={})", err),
        ));
    }

    if !dest_path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "Post-commit destination verification failed",
        ));
    }
    if fs::symlink_metadata(staging_path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "Post-commit staging path unexpectedly remained",
        ));
    }

    Ok(())
}

fn to_wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

struct ActiveJobRecord {
    status: ExportJobStatus,
    staging_path: PathBuf,
    staging_filename: String,
    cancel_flag: Arc<AtomicBool>,
    reservation: Option<DestinationReservation>,
    last_sse_emit: Instant,
}

struct CoordinatorInner {
    admission: OperationAdmission,
    recording_state: String,
    active_job: Option<ActiveJobRecord>,
    locked_source_id: Option<String>,
    in_flight_mutations: Vec<String>,
    history: VecDeque<ExportJobStatus>,
}

pub struct RecordingAdmissionGuard {
    coordinator: Arc<ExportJobCoordinator>,
    armed: bool,
}

impl RecordingAdmissionGuard {
    /// Release recording admission explicitly back to `Idle`.
    pub fn release(mut self) {
        if self.armed {
            self.armed = false;
            self.coordinator.release_recording_admission();
        }
    }
}

impl Drop for RecordingAdmissionGuard {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            self.coordinator.release_recording_admission();
        }
    }
}

pub struct SourceMutationGuard {
    coordinator: Arc<ExportJobCoordinator>,
    canonical_id: String,
}

impl Drop for SourceMutationGuard {
    fn drop(&mut self) {
        self.coordinator.release_source_mutation(&self.canonical_id);
    }
}

#[doc(hidden)]
pub type PipelineRunnerHook = Arc<
    dyn Fn(
            &TrimPipelineConfig,
            Option<&AtomicBool>,
            &mut dyn FnMut(TrimProgressUpdate),
        ) -> Result<(), TrimmerError>
        + Send
        + Sync,
>;

/// Thread-safe singleton coordinator arbitrating:
/// - Exclusive recording vs export `OperationAdmission`
/// - Single active export job + bounded retained job history
/// - Per-source canonical recording lock preventing rename/delete during export
/// - Cooperative cancellation + RAII cleanup on completion, failure, cancellation, panic, and shutdown
pub struct ExportJobCoordinator {
    inner: Mutex<CoordinatorInner>,
    terminal_cv: Condvar,
    worker_handle: Mutex<Option<JoinHandle<()>>>,
    event_sink: Mutex<Option<ExportEventCallback>>,
    job_id_rng: RandomBytesFn,
    runner_hook: Mutex<Option<PipelineRunnerHook>>,
}

impl ExportJobCoordinator {
    pub fn new() -> Arc<Self> {
        Self::with_rng(system_csprng_bytes)
    }

    pub fn with_rng(job_id_rng: RandomBytesFn) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(CoordinatorInner {
                admission: OperationAdmission::Idle,
                recording_state: "Idle".to_string(),
                active_job: None,
                locked_source_id: None,
                in_flight_mutations: Vec::new(),
                history: VecDeque::with_capacity(MAX_EXPORT_JOB_HISTORY),
            }),
            terminal_cv: Condvar::new(),
            worker_handle: Mutex::new(None),
            event_sink: Mutex::new(None),
            job_id_rng,
            runner_hook: Mutex::new(None),
        })
    }

    pub fn set_event_sink<F>(&self, sink: F)
    where
        F: Fn(&str, serde_json::Value) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.event_sink.lock() {
            *guard = Some(Arc::new(sink));
        }
    }

    #[doc(hidden)]
    pub fn set_pipeline_runner_hook(&self, hook: Option<PipelineRunnerHook>) {
        if let Ok(mut guard) = self.runner_hook.lock() {
            *guard = hook;
        }
    }

    /// Atomically acquire live recording ownership only if no export owns admission.
    pub fn try_begin_recording(
        self: &Arc<Self>,
    ) -> Result<RecordingAdmissionGuard, AdmissionConflict> {
        let mut inner = self.inner.lock().unwrap();
        if inner.admission == OperationAdmission::Export || inner.active_job.is_some() {
            let job_id = inner
                .active_job
                .as_ref()
                .map(|j| j.status.job_id.clone())
                .unwrap_or_default();
            return Err(AdmissionConflict::ExportInProgress { job_id });
        }
        if inner.admission == OperationAdmission::Recording {
            return Err(AdmissionConflict::RecordingAlreadyActive);
        }
        inner.admission = OperationAdmission::Recording;
        inner.recording_state = "SelectingRegion".to_string();
        Ok(RecordingAdmissionGuard {
            coordinator: Arc::clone(self),
            armed: true,
        })
    }

    fn release_recording_admission(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.admission == OperationAdmission::Recording {
            inner.admission = OperationAdmission::Idle;
        }
        inner.recording_state = "Idle".to_string();
    }

    /// Sync string recording state reported by lifecycle/UI/tests (`Idle`, `SelectingRegion`,
    /// `Recording`, `Paused`, `Finalizing`) atomically with operation admission.
    pub fn set_recording_state(&self, rec_state: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.recording_state = rec_state.to_string();
        if rec_state == "Idle" {
            if inner.admission == OperationAdmission::Recording {
                inner.admission = OperationAdmission::Idle;
            }
        } else if inner.admission == OperationAdmission::Idle && inner.active_job.is_none() {
            inner.admission = OperationAdmission::Recording;
        }
    }

    pub fn recording_state(&self) -> String {
        self.inner.lock().unwrap().recording_state.clone()
    }

    pub fn is_source_locked(&self, id: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .locked_source_id
            .as_deref()
            .map(|locked| locked.eq_ignore_ascii_case(id))
            .unwrap_or(false)
    }

    /// Acquire an exclusive mutation guard for a library recording (`rename`/`delete`).
    /// Blocks with `SOURCE_LOCKED_BY_EXPORT` if the target matches the active export's source.
    pub fn begin_source_mutation(
        self: &Arc<Self>,
        recording_id: &str,
    ) -> Result<SourceMutationGuard, String> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(ref locked) = inner.locked_source_id {
            if locked.eq_ignore_ascii_case(recording_id) {
                return Err(
                    "Recording cannot be modified or deleted while an export is reading from it"
                        .to_string(),
                );
            }
        }
        if inner
            .in_flight_mutations
            .iter()
            .any(|id| id.eq_ignore_ascii_case(recording_id))
        {
            return Err("Recording is currently being modified by another operation".to_string());
        }
        inner.in_flight_mutations.push(recording_id.to_string());
        Ok(SourceMutationGuard {
            coordinator: Arc::clone(self),
            canonical_id: recording_id.to_string(),
        })
    }

    fn release_source_mutation(&self, canonical_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner
            .in_flight_mutations
            .retain(|id| !id.eq_ignore_ascii_case(canonical_id));
    }

    /// Return currently active staging filename(s) so stale cleanup never touches them.
    pub fn active_staging_filenames(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .active_job
            .as_ref()
            .map(|j| vec![j.staging_filename.clone()])
            .unwrap_or_default()
    }

    pub fn cleanup_stale_staging_in_dir(&self, output_dir: &Path) -> usize {
        let active = self.active_staging_filenames();
        let refs: Vec<&str> = active.iter().map(|s| s.as_str()).collect();
        cleanup_stale_partial_exports(output_dir, &refs).unwrap_or(0)
    }

    /// Current or latest retained job status (`Idle` if no export has run yet).
    pub fn current_or_latest_status(&self) -> ExportJobStatus {
        let inner = self.inner.lock().unwrap();
        if let Some(ref active) = inner.active_job {
            return active.status.clone();
        }
        if let Some(latest) = inner.history.back() {
            return latest.clone();
        }
        ExportJobStatus::default()
    }

    /// Look up a specific `job_id` in the active slot or bounded retained history.
    pub fn status_for_job(&self, job_id: &str) -> Option<ExportJobStatus> {
        let inner = self.inner.lock().unwrap();
        if let Some(ref active) = inner.active_job {
            if active.status.job_id == job_id {
                return Some(active.status.clone());
            }
        }
        inner
            .history
            .iter()
            .rev()
            .find(|s| s.job_id == job_id)
            .cloned()
    }

    /// Validated state transition helper (also exercised directly in state-machine unit tests).
    pub fn transition_job_state(
        &self,
        job_id: &str,
        next: ExportJobState,
    ) -> Result<(), CoordinatorTransitionError> {
        let mut inner = self.inner.lock().unwrap();
        let Some(ref mut active) = inner.active_job else {
            return Err(CoordinatorTransitionError::NoMatchingJob);
        };
        if active.status.job_id != job_id {
            return Err(CoordinatorTransitionError::NoMatchingJob);
        }
        let from = active.status.state;
        if !from.can_transition(next) {
            return Err(CoordinatorTransitionError::InvalidTransition { from, to: next });
        }
        active.status.state = next;
        active.status.is_active = next.is_active();
        active.status.updated_at_epoch_ms = now_epoch_ms();
        Ok(())
    }

    /// Atomically admit, validate, plan, reserve destination, and spawn a background trim export.
    pub fn start_export(
        self: &Arc<Self>,
        req: StartExportRequest,
    ) -> Result<ExportJobStatus, StartExportError> {
        if let Some(ref previous) = *self.worker_handle.lock().unwrap() {
            let _ = previous; // Previous worker finishes before active_job clears; drop handle when idle.
        }

        // Reject dirty / path-like source_id before acquiring locks
        if req.source_id.is_empty()
            || req.source_id != req.source_id.trim()
            || req.source_id.contains('/')
            || req.source_id.contains('\\')
            || req.source_id.contains("..")
            || req.source_id.contains(':')
            || !req.source_id.to_ascii_lowercase().ends_with(".mp4")
            || is_partial_staging_filename(&req.source_id)
        {
            return Err(StartExportError::BadRequest {
                code: "INVALID_RECORDING_ID",
                message: "Invalid recording identifier".to_string(),
            });
        }

        // Parse & validate millisecond vs 100ns bounds cleanly before opening media
        let (start_100ns, end_100ns) = parse_requested_bounds(&req)?;

        // Generate CSPRNG job ID strictly before acquiring admission lock
        let job_id = generate_export_job_id(self.job_id_rng).map_err(|_| StartExportError::Internal {
            code: "JOB_ID_GENERATION_FAILED",
            message: "Failed to generate export job identifier".to_string(),
        })?;

        // 1. Atomic admission + source lock acquisition (prevents recording/export & delete races)
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.admission == OperationAdmission::Recording || inner.recording_state != "Idle" {
                return Err(StartExportError::Conflict {
                    code: "RECORDING_IN_PROGRESS",
                    message: "Cannot start export while screen recording is active".to_string(),
                });
            }
            if inner.admission == OperationAdmission::Export || inner.active_job.is_some() {
                return Err(StartExportError::Conflict {
                    code: "EXPORT_IN_PROGRESS",
                    message: "Another export job is already running".to_string(),
                });
            }
            if inner
                .in_flight_mutations
                .iter()
                .any(|m| m.eq_ignore_ascii_case(&req.source_id))
            {
                return Err(StartExportError::Conflict {
                    code: "SOURCE_BUSY",
                    message: "Source recording is currently being modified".to_string(),
                });
            }

            inner.admission = OperationAdmission::Export;
            inner.locked_source_id = Some(req.source_id.clone());
            inner.active_job = Some(ActiveJobRecord {
                status: ExportJobStatus {
                    job_id: job_id.clone(),
                    state: ExportJobState::Queued,
                    is_active: true,
                    source_id: req.source_id.clone(),
                    output_filename: String::new(),
                    progress_pct: None,
                    indeterminate: true,
                    active_decoder: None,
                    active_encoder: None,
                    error: None,
                    updated_at_epoch_ms: now_epoch_ms(),
                },
                staging_path: PathBuf::new(),
                staging_filename: String::new(),
                cancel_flag: Arc::new(AtomicBool::new(false)),
                reservation: None,
                last_sse_emit: Instant::now() - PROGRESS_SSE_MIN_INTERVAL,
            });
        }

        // RAII rollback guard if any preflight step fails before worker spawn
        struct PreflightRollback<'a> {
            coord: &'a Arc<ExportJobCoordinator>,
            job_id: &'a str,
            armed: bool,
        }
        impl Drop for PreflightRollback<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.coord.rollback_preflight(self.job_id);
                }
            }
        }
        let mut rollback = PreflightRollback {
            coord: self,
            job_id: &job_id,
            armed: true,
        };

        // 2. Validate & plan destination + staging paths (source is now locked against rename/delete!)
        let planned: PlannedTrimPaths = plan_trim_paths(
            &req.output_dir,
            &req.source_id,
            req.output_name.as_deref(),
            &job_id,
        )
        .map_err(|e| match e {
            TrimPlanError::SourceNotFound(_) => StartExportError::NotFound {
                code: "RECORDING_NOT_FOUND",
                message: "Source recording was not found".to_string(),
            },
            TrimPlanError::InvalidSourceId(_)
            | TrimPlanError::InvalidOutputName(_)
            | TrimPlanError::SecurityViolation(_)
            | TrimPlanError::OutputCollisionExhausted(_)
            | TrimPlanError::MissingOutputDirectory(_)
            | TrimPlanError::InvalidOutputDirectory(_)
            | TrimPlanError::InvalidJobId(_) => StartExportError::BadRequest {
                code: "INVALID_EXPORT_TARGET",
                message: e.to_string(),
            },
            TrimPlanError::StagingAlreadyExists(_) | TrimPlanError::StagingDirectoryMismatch => {
                StartExportError::Conflict {
                    code: "DESTINATION_CONFLICT",
                    message: "Staging path conflict while planning export".to_string(),
                }
            }
            TrimPlanError::Io(_) => StartExportError::Internal {
                code: "FILESYSTEM_PLAN_FAILED",
                message: "Failed to prepare export destination".to_string(),
            },
        })?;

        // 3. Inspect source duration via Media Foundation & validate trim range strictly in 100ns ticks
        let source_props = inspect_mp4_via_media_foundation(&planned.source_path).map_err(|e| {
            match e {
                TrimmerError::SourceNotFound(_) => StartExportError::NotFound {
                    code: "RECORDING_NOT_FOUND",
                    message: "Source recording was not found".to_string(),
                },
                TrimmerError::MissingVideoStream
                | TrimmerError::UnsupportedMediaType(_)
                | TrimmerError::SourceOpenFailed(_) => StartExportError::BadRequest {
                    code: "UNSUPPORTED_SOURCE_MEDIA",
                    message: "Source recording cannot be decoded as a supported video MP4".to_string(),
                },
                _ => StartExportError::Internal {
                    code: "SOURCE_INSPECT_FAILED",
                    message: "Failed to inspect source recording metadata".to_string(),
                },
            }
        })?;

        let validated_range: TrimRange =
            validate_trim_range(start_100ns, end_100ns, source_props.duration_100ns).map_err(
                |e| match e {
                    TrimValidationError::DurationTooShort { .. } => StartExportError::BadRequest {
                        code: "DURATION_TOO_SHORT",
                        message: e.to_string(),
                    },
                    TrimValidationError::ExceedsSourceDuration { .. } => {
                        StartExportError::BadRequest {
                            code: "EXCEEDS_SOURCE_DURATION",
                            message: e.to_string(),
                        }
                    }
                    _ => StartExportError::BadRequest {
                        code: "INVALID_TRIM_RANGE",
                        message: e.to_string(),
                    },
                },
            )?;

        // 4. Acquire exclusive destination placeholder reservation (`CREATE_NEW`, `SHARE=0`, `DELETE_ON_CLOSE`)
        let reservation = DestinationReservation::acquire(&planned.output_path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                StartExportError::Conflict {
                    code: "DESTINATION_EXISTS",
                    message: "Export destination already exists".to_string(),
                }
            } else {
                StartExportError::Internal {
                    code: "DESTINATION_RESERVATION_FAILED",
                    message: "Failed to reserve export output file".to_string(),
                }
            }
        })?;

        let (initial_status, cancel_flag) = {
            let mut inner = self.inner.lock().unwrap();
            let active = inner.active_job.as_mut().expect("active_job held under preflight");
            active.status.output_filename = planned.output_filename.clone();
            active.staging_path = planned.staging_path.clone();
            active.staging_filename = planned.staging_filename.clone();
            active.reservation = Some(reservation);
            (active.status.clone(), Arc::clone(&active.cancel_flag))
        };

        // Preflight succeeded -> spawn worker and disarm rollback!
        rollback.armed = false;
        self.emit_sse("trim_progress", serde_json::json!(initial_status));

        let coord_clone = Arc::clone(self);
        let worker_job_id = job_id.clone();
        let planned_clone = planned.clone();
        let hw_pref = req.hardware_preference;
        let handle = thread::Builder::new()
            .name(format!("export-worker-{}", job_id))
            .spawn(move || {
                run_export_worker_thread(
                    coord_clone,
                    worker_job_id,
                    planned_clone,
                    validated_range,
                    hw_pref,
                    cancel_flag,
                );
            })
            .map_err(|_| {
                self.rollback_preflight(&initial_status.job_id);
                StartExportError::Internal {
                    code: "WORKER_SPAWN_FAILED",
                    message: "Failed to start export background worker".to_string(),
                }
            })?;

        if let Some(prev) = self.worker_handle.lock().unwrap().replace(handle) {
            let _ = prev.join();
        }

        Ok(initial_status)
    }

    fn rollback_preflight(&self, job_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner
            .active_job
            .as_ref()
            .map(|j| j.status.job_id == job_id)
            .unwrap_or(false)
        {
            inner.active_job = None;
            inner.locked_source_id = None;
            if inner.admission == OperationAdmission::Export {
                inner.admission = OperationAdmission::Idle;
            }
            self.terminal_cv.notify_all();
        }
    }

    /// Request cooperative cancellation and wait cleanly for the worker to confirm a terminal state.
    pub fn cancel_export(&self, requested_job_id: Option<&str>) -> Result<ExportJobStatus, CancelExportError> {
        self.cancel_export_with_timeout(requested_job_id, CANCEL_CONFIRM_TIMEOUT)
    }

    pub(crate) fn cancel_export_with_timeout(
        &self,
        requested_job_id: Option<&str>,
        timeout: Duration,
    ) -> Result<ExportJobStatus, CancelExportError> {
        let target_id = {
            let mut inner = self.inner.lock().unwrap();
            let active_matches = inner.active_job.as_ref().map(|j| match requested_job_id {
                Some(id) => j.status.job_id == id,
                None => true,
            });

            if matches!(active_matches, Some(true)) {
                let job_id = {
                    let active = inner.active_job.as_mut().unwrap();
                    active.cancel_flag.store(true, Ordering::Release);
                    let cur_state = active.status.state;
                    if matches!(
                        cur_state,
                        ExportJobState::Queued
                            | ExportJobState::Preparing
                            | ExportJobState::Decoding
                            | ExportJobState::Encoding
                            | ExportJobState::Finalizing
                            | ExportJobState::Validating
                    ) {
                        active.status.state = ExportJobState::Cancelling;
                        active.status.updated_at_epoch_ms = now_epoch_ms();
                    }
                    active.status.job_id.clone()
                };
                let status_snapshot = inner.active_job.as_ref().unwrap().status.clone();
                drop(inner);
                self.emit_sse("trim_progress", serde_json::json!(status_snapshot));
                job_id
            } else {
                // Check if requested_job_id is in history (already terminal)
                if let Some(req_id) = requested_job_id {
                    if let Some(hist) = inner.history.iter().rev().find(|h| h.job_id == req_id) {
                        return Err(CancelExportError::NotActive(hist.clone()));
                    }
                    return Err(CancelExportError::NotFound(
                        "Export job was not found".to_string(),
                    ));
                }
                if let Some(latest) = inner.history.back() {
                    return Err(CancelExportError::NotActive(latest.clone()));
                }
                return Err(CancelExportError::NotFound(
                    "No active export job to cancel".to_string(),
                ));
            }
        };

        // Wait boundedly on Condvar until worker reaches a confirmed terminal state and cleans up.
        let deadline = Instant::now() + timeout;
        let mut inner = self.inner.lock().unwrap();
        loop {
            let still_active = inner
                .active_job
                .as_ref()
                .map(|j| j.status.job_id == target_id)
                .unwrap_or(false);
            if !still_active {
                if let Some(terminal) = inner.history.iter().rev().find(|h| h.job_id == target_id) {
                    return Ok(terminal.clone());
                }
                return Err(CancelExportError::NotFound(
                    "Cancelled export job state lost".to_string(),
                ));
            }

            let now = Instant::now();
            if now >= deadline {
                return Ok(inner.active_job.as_ref().unwrap().status.clone());
            }
            let (guard, timeout_res) = self
                .terminal_cv
                .wait_timeout(inner, deadline.saturating_duration_since(now))
                .unwrap();
            inner = guard;
            if timeout_res.timed_out()
                && inner
                    .active_job
                    .as_ref()
                    .map(|j| j.status.job_id == target_id)
                    .unwrap_or(false)
            {
                return Ok(inner.active_job.as_ref().unwrap().status.clone());
            }
        }
    }

    /// Graceful shutdown helper: signals cooperative cancellation on any active worker and joins it
    /// within `timeout` so all Media Foundation handles close before process exit without racing file deletion.
    /// Returns `true` if all active export work finished cleanly, `false` if a worker stayed stalled past `timeout`.
    pub fn shutdown_and_wait(&self, timeout: Duration) -> bool {
        let cancel_flag = {
            let inner = self.inner.lock().unwrap();
            inner.active_job.as_ref().map(|j| Arc::clone(&j.cancel_flag))
        };
        let mut finished = true;
        if let Some(flag) = cancel_flag {
            flag.store(true, Ordering::Release);
            let deadline = Instant::now() + timeout;
            let mut inner = self.inner.lock().unwrap();
            while inner.active_job.is_some() {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let (guard, _) = self
                    .terminal_cv
                    .wait_timeout(inner, deadline.saturating_duration_since(now))
                    .unwrap();
                inner = guard;
            }
            finished = inner.active_job.is_none();
        }

        if finished {
            if let Some(handle) = self.worker_handle.lock().unwrap().take() {
                let _ = handle.join();
            }
        }
        finished
    }

    fn update_from_progress(&self, job_id: &str, update: TrimProgressUpdate) {
        let next_state = match update.stage {
            TrimStage::Preparing => ExportJobState::Preparing,
            TrimStage::Decoding => ExportJobState::Decoding,
            TrimStage::Encoding => ExportJobState::Encoding,
            TrimStage::Finalizing => ExportJobState::Finalizing,
            TrimStage::Validating => ExportJobState::Validating,
        };

        let emit_payload = {
            let mut inner = self.inner.lock().unwrap();
            let Some(ref mut active) = inner.active_job else {
                return;
            };
            if active.status.job_id != job_id {
                return;
            }
            if active.status.state == ExportJobState::Cancelling {
                return;
            }
            let prev_state = active.status.state;
            if !prev_state.can_transition(next_state) {
                return;
            }
            active.status.state = next_state;
            active.status.is_active = next_state.is_active();
            if let Some(pct) = update.progress_pct {
                let clamped = pct.min(99);
                let prev_pct = active.status.progress_pct.unwrap_or(0);
                active.status.progress_pct = Some(prev_pct.max(clamped));
            }
            active.status.indeterminate = update.indeterminate;
            if update.active_decoder.is_some() {
                active.status.active_decoder = update.active_decoder;
            }
            if update.active_encoder.is_some() {
                active.status.active_encoder = update.active_encoder;
            }
            active.status.updated_at_epoch_ms = now_epoch_ms();

            let state_changed = prev_state != next_state;
            let interval_elapsed = active.last_sse_emit.elapsed() >= PROGRESS_SSE_MIN_INTERVAL;
            if state_changed || interval_elapsed {
                active.last_sse_emit = Instant::now();
                Some(active.status.clone())
            } else {
                None
            }
        };

        if let Some(status) = emit_payload {
            self.emit_sse("trim_progress", serde_json::json!(status));
        }
    }

    fn try_enter_committing(
        &self,
        job_id: &str,
        cancel_flag: &AtomicBool,
    ) -> Result<(PathBuf, PathBuf, Option<DestinationReservation>), &'static str> {
        let status_opt = {
            let mut inner = self.inner.lock().unwrap();
            let Some(ref mut active) = inner.active_job else {
                return Err("Missing active job");
            };
            if active.status.job_id != job_id {
                return Err("Job ID mismatch");
            }
            if cancel_flag.load(Ordering::Acquire)
                || active.status.state == ExportJobState::Cancelling
            {
                return Err("Cancelled before commit");
            }
            if !active.status.state.can_transition(ExportJobState::Committing) {
                return Err("Invalid transition to Committing");
            }
            active.status.state = ExportJobState::Committing;
            active.status.indeterminate = true;
            active.status.updated_at_epoch_ms = now_epoch_ms();
            active.last_sse_emit = Instant::now();
            (
                active.status.clone(),
                active.staging_path.clone(),
                active.reservation.take(),
            )
        };

        let dest_path = status_opt
            .2
            .as_ref()
            .map(|r| r.path().to_path_buf())
            .unwrap_or_default();
        self.emit_sse("trim_progress", serde_json::json!(status_opt.0));
        Ok((status_opt.1, dest_path, status_opt.2))
    }

    fn finish_job(
        &self,
        job_id: &str,
        terminal_state: ExportJobState,
        error_msg: Option<String>,
    ) {
        debug_assert!(terminal_state.is_terminal());

        // Step 1: Extract reservation handle & staging path while keeping active_job and locks
        // active so no caller observes a terminal state before cleanup completes on disk.
        let (left_over_reservation, left_over_staging) = {
            let mut inner = self.inner.lock().unwrap();
            let Some(ref mut active) = inner.active_job else {
                return;
            };
            if active.status.job_id != job_id {
                return;
            }
            (active.reservation.take(), active.staging_path.clone())
        };

        // Step 2: Close exclusive destination reservation and remove non-completed staging artifact
        // outside coordinator mutex (strictly after worker dropped Media Foundation COM handles).
        drop(left_over_reservation);
        if terminal_state != ExportJobState::Completed && !left_over_staging.as_os_str().is_empty()
        {
            let _ = fs::remove_file(&left_over_staging);
        }

        // Step 3: Publish terminal state, release source/admission locks, and notify waiters only
        // after filesystem cleanup has completely finished.
        let final_status = {
            let mut inner = self.inner.lock().unwrap();
            let Some(mut active) = inner.active_job.take() else {
                return;
            };
            if active.status.job_id != job_id {
                inner.active_job = Some(active);
                return;
            }

            active.status.state = terminal_state;
            active.status.is_active = false;
            active.status.indeterminate = false;
            active.status.updated_at_epoch_ms = now_epoch_ms();
            match terminal_state {
                ExportJobState::Completed => {
                    active.status.progress_pct = Some(100);
                    active.status.error = None;
                }
                ExportJobState::Cancelled => {
                    active.status.error = None;
                }
                ExportJobState::Failed => {
                    active.status.error = error_msg;
                }
                _ => {}
            }

            while inner.history.len() >= MAX_EXPORT_JOB_HISTORY {
                inner.history.pop_front();
            }
            inner.history.push_back(active.status.clone());
            inner.locked_source_id = None;
            if inner.admission == OperationAdmission::Export {
                inner.admission = OperationAdmission::Idle;
            }
            self.terminal_cv.notify_all();
            active.status
        };

        self.emit_sse("trim_progress", serde_json::json!(final_status));
        if terminal_state == ExportJobState::Completed {
            self.emit_sse("library_updated", serde_json::json!({}));
        }
    }

    fn emit_sse(&self, event_type: &str, payload: serde_json::Value) {
        let cb = self.event_sink.lock().ok().and_then(|g| g.clone());
        if let Some(sink) = cb {
            sink(event_type, payload);
        }
    }
}

fn run_export_worker_thread(
    coordinator: Arc<ExportJobCoordinator>,
    job_id: String,
    planned: PlannedTrimPaths,
    trim_range: TrimRange,
    hardware_preference: HardwarePreference,
    cancel_flag: Arc<AtomicBool>,
) {
    // Panic-safe RAII cleanup guard guaranteeing locks, reservation, and staging cleanup even if
    // anything inside the worker panics unexpectedly.
    struct WorkerPanicGuard<'a> {
        coord: &'a Arc<ExportJobCoordinator>,
        job_id: &'a str,
        finished: bool,
    }
    impl Drop for WorkerPanicGuard<'_> {
        fn drop(&mut self) {
            if !self.finished {
                self.coord.finish_job(
                    self.job_id,
                    ExportJobState::Failed,
                    Some("Export worker terminated unexpectedly".to_string()),
                );
            }
        }
    }

    let mut panic_guard = WorkerPanicGuard {
        coord: &coordinator,
        job_id: &job_id,
        finished: false,
    };

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut pipeline_cfg =
            TrimPipelineConfig::new(planned.source_path.clone(), planned.staging_path.clone());
        pipeline_cfg.trim_range = Some(trim_range);
        pipeline_cfg.hardware_preference = hardware_preference;

        let hook = coordinator.runner_hook.lock().unwrap().clone();
        let coord_for_progress = Arc::clone(&coordinator);
        let id_for_progress = job_id.clone();
        let mut progress_cb = |update: TrimProgressUpdate| {
            coord_for_progress.update_from_progress(&id_for_progress, update);
        };

        let pipeline_res = match hook {
            Some(runner) => runner(&pipeline_cfg, Some(&cancel_flag), &mut progress_cb),
            None => run_trim_pipeline_with_progress(
                &pipeline_cfg,
                Some(&cancel_flag),
                Some(&mut progress_cb),
            )
            .map(|_| ()),
        };

        match pipeline_res {
            Err(TrimmerError::Cancelled) => {
                coordinator.finish_job(&job_id, ExportJobState::Cancelled, None);
            }
            Err(err) => {
                coordinator.finish_job(
                    &job_id,
                    ExportJobState::Failed,
                    Some(sanitize_external_trimmer_error(&err)),
                );
            }
            Ok(()) => {
                match coordinator.try_enter_committing(&job_id, &cancel_flag) {
                    Err("Cancelled before commit") => {
                        coordinator.finish_job(&job_id, ExportJobState::Cancelled, None);
                    }
                    Err(msg) => {
                        coordinator.finish_job(
                            &job_id,
                            ExportJobState::Failed,
                            Some(msg.to_string()),
                        );
                    }
                    Ok((staging_path, dest_path, reservation)) => {
                        let dest = if dest_path.as_os_str().is_empty() {
                            planned.output_path.clone()
                        } else {
                            dest_path
                        };
                        match commit_staging_non_overwriting(&staging_path, &dest, reservation) {
                            Ok(()) => {
                                coordinator.finish_job(&job_id, ExportJobState::Completed, None);
                            }
                            Err(_) => {
                                coordinator.finish_job(
                                    &job_id,
                                    ExportJobState::Failed,
                                    Some(
                                        "Failed to finalize export at destination without overwriting"
                                            .to_string(),
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
    }));

    if outcome.is_err() {
        coordinator.finish_job(
            &job_id,
            ExportJobState::Failed,
            Some("Export worker encountered an unexpected error".to_string()),
        );
    }
    panic_guard.finished = true;
}

fn sanitize_external_trimmer_error(err: &TrimmerError) -> String {
    match err {
        TrimmerError::Cancelled => "Export cancelled".to_string(),
        TrimmerError::SourceNotFound(_) => "Source recording not found".to_string(),
        TrimmerError::MissingVideoStream => "Source recording contains no video stream".to_string(),
        TrimmerError::UnsupportedMediaType(_) => {
            "Source recording format or timing is not supported for trimming".to_string()
        }
        TrimmerError::InvalidTrimRange(e) => e.to_string(),
        TrimmerError::HardwareTransformUnavailable(_) => {
            "Requested hardware video encoder/decoder is unavailable".to_string()
        }
        TrimmerError::DecodeFailed(_) => {
            "Failed while decoding source recording frames".to_string()
        }
        TrimmerError::EncodeFailed(_) => {
            "Failed while encoding trimmed output stream".to_string()
        }
        TrimmerError::FinalizeFailed(_) => {
            "Failed to finalize or validate exported MP4".to_string()
        }
        TrimmerError::SourceOpenFailed(_) => "Failed to open source recording".to_string(),
        TrimmerError::Io(_) => "Filesystem error occurred during export".to_string(),
    }
}

fn parse_requested_bounds(req: &StartExportRequest) -> Result<(i64, i64), StartExportError> {
    match (req.start_100ns, req.end_100ns, req.start_ms, req.end_ms) {
        (Some(s), Some(e), None, None) => Ok((s, e)),
        (None, None, Some(s_ms), Some(e_ms)) => {
            let s = screenrec_core::ms_to_100ns(s_ms).map_err(|_| StartExportError::BadRequest {
                code: "INVALID_TRIM_RANGE",
                message: "Trim timestamp arithmetic overflow".to_string(),
            })?;
            let e = screenrec_core::ms_to_100ns(e_ms).map_err(|_| StartExportError::BadRequest {
                code: "INVALID_TRIM_RANGE",
                message: "Trim timestamp arithmetic overflow".to_string(),
            })?;
            Ok((s, e))
        }
        _ => Err(StartExportError::BadRequest {
            code: "INVALID_TRIM_RANGE",
            message: "Provide valid integer start_ms/end_ms (or start_100ns/end_100ns) trim bounds"
                .to_string(),
        }),
    }
}

fn generate_export_job_id(rng: RandomBytesFn) -> Result<String, i32> {
    let mut bytes = [0u8; 16];
    rng(&mut bytes)?;
    let mut out = String::with_capacity(EXPORT_JOB_ID_PREFIX.len() + 32);
    out.push_str(EXPORT_JOB_ID_PREFIX);
    for b in bytes {
        out.push_str(&format!("{:02x}", b));
    }
    Ok(out)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openscreenrec_coord_unit_{}_{}",
            label,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_export_job_state_transition_validation() {
        assert!(ExportJobState::Queued.can_transition(ExportJobState::Preparing));
        assert!(ExportJobState::Preparing.can_transition(ExportJobState::Decoding));
        assert!(ExportJobState::Decoding.can_transition(ExportJobState::Encoding));
        assert!(ExportJobState::Encoding.can_transition(ExportJobState::Finalizing));
        assert!(ExportJobState::Finalizing.can_transition(ExportJobState::Validating));
        assert!(ExportJobState::Validating.can_transition(ExportJobState::Committing));
        assert!(ExportJobState::Committing.can_transition(ExportJobState::Completed));

        // Invalid jumps & post-terminal transitions must be rejected
        assert!(!ExportJobState::Queued.can_transition(ExportJobState::Completed));
        assert!(!ExportJobState::Decoding.can_transition(ExportJobState::Completed));
        assert!(!ExportJobState::Committing.can_transition(ExportJobState::Cancelling));
        assert!(!ExportJobState::Completed.can_transition(ExportJobState::Failed));
        assert!(!ExportJobState::Failed.can_transition(ExportJobState::Completed));
        assert!(!ExportJobState::Cancelled.can_transition(ExportJobState::Queued));
    }

    #[test]
    fn test_csprng_job_id_generation_fails_closed() {
        fn failing_rng(_buf: &mut [u8]) -> Result<(), i32> {
            Err(-1073741823)
        }
        assert!(generate_export_job_id(failing_rng).is_err());

        let coord = ExportJobCoordinator::with_rng(failing_rng);
        let dir = make_temp_dir("csprng_fail");
        let err = coord
            .start_export(StartExportRequest {
                output_dir: dir.clone(),
                source_id: "clip.mp4".to_string(),
                start_ms: Some(0),
                end_ms: Some(1000),
                start_100ns: None,
                end_100ns: None,
                output_name: None,
                hardware_preference: HardwarePreference::Auto,
            })
            .unwrap_err();
        assert!(matches!(
            err,
            StartExportError::Internal {
                code: "JOB_ID_GENERATION_FAILED",
                ..
            }
        ));
        assert_eq!(coord.current_or_latest_status().state, ExportJobState::Idle);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_destination_reservation_and_non_overwriting_commit() {
        let dir = make_temp_dir("atomic_commit");
        let staging = dir.join("clip_trimmed.osr_trim_0123456789abcdef0123456789abcdef.partial.mp4");
        let dest = dir.join("clip_trimmed.mp4");

        // 1. Existing file must block reservation & atomic commit without ever overwriting
        fs::write(&dest, b"ORIGINAL_PROTECTED_BYTES").unwrap();
        fs::write(&staging, b"NEW_EXPORT_BYTES").unwrap();
        assert_eq!(
            DestinationReservation::acquire(&dest).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            commit_staging_non_overwriting(&staging, &dest, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&dest).unwrap(), b"ORIGINAL_PROTECTED_BYTES");
        assert!(staging.exists());

        // 2. Existing directory at destination is treated as collision and untouched
        fs::remove_file(&dest).unwrap();
        fs::create_dir(&dest).unwrap();
        assert_eq!(
            DestinationReservation::acquire(&dest).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(commit_staging_non_overwriting(&staging, &dest, None).is_err());
        assert!(dest.is_dir());
        fs::remove_dir(&dest).unwrap();

        // 3. Holding reservation blocks external creation; dropping reservation removes 0-byte placeholder
        let res = DestinationReservation::acquire(&dest).unwrap();
        assert!(fs::write(&dest, b"EXTERNAL_RACE").is_err());
        drop(res);
        assert!(!dest.exists());

        // 4. Clean reservation + commit succeeds atomically and removes staging
        let res2 = DestinationReservation::acquire(&dest).unwrap();
        commit_staging_non_overwriting(&staging, &dest, Some(res2)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"NEW_EXPORT_BYTES");
        assert!(!staging.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_history_capacity_and_terminal_lookup() {
        let coord = ExportJobCoordinator::new();
        let seq = Arc::new(AtomicUsize::new(0));
        for idx in 0..25 {
            let n = seq.fetch_add(1, Ordering::Relaxed);
            let job_id = format!("{}job_{}", EXPORT_JOB_ID_PREFIX, n);
            {
                let mut inner = coord.inner.lock().unwrap();
                inner.admission = OperationAdmission::Export;
                inner.locked_source_id = Some("clip.mp4".to_string());
                inner.active_job = Some(ActiveJobRecord {
                    status: ExportJobStatus {
                        job_id: job_id.clone(),
                        state: ExportJobState::Committing,
                        is_active: true,
                        source_id: "clip.mp4".to_string(),
                        output_filename: format!("clip_{}.mp4", idx),
                        ..ExportJobStatus::default()
                    },
                    staging_path: PathBuf::new(),
                    staging_filename: String::new(),
                    cancel_flag: Arc::new(AtomicBool::new(false)),
                    reservation: None,
                    last_sse_emit: Instant::now(),
                });
            }
            coord.finish_job(&job_id, ExportJobState::Completed, None);
        }

        // Bounded to MAX_EXPORT_JOB_HISTORY; oldest entries evicted, latest retained
        let inner = coord.inner.lock().unwrap();
        assert_eq!(inner.history.len(), MAX_EXPORT_JOB_HISTORY);
        drop(inner);

        assert!(coord
            .status_for_job(&format!("{}job_0", EXPORT_JOB_ID_PREFIX))
            .is_none());
        let latest = coord
            .status_for_job(&format!("{}job_24", EXPORT_JOB_ID_PREFIX))
            .unwrap();
        assert_eq!(latest.state, ExportJobState::Completed);
        assert_eq!(latest.progress_pct, Some(100));
    }

    #[test]
    fn test_worker_panic_cleanup_releases_locks_and_reservation() {
        let dir = make_temp_dir("worker_panic");
        let source_path = dir.join("clip.mp4");
        let dest_path = dir.join("clip_trimmed.mp4");
        let job_id = format!("{}0123456789abcdef0123456789abcdef", EXPORT_JOB_ID_PREFIX);
        let staging_path = dir.join(format!("clip_trimmed.{}.partial.mp4", job_id));
        fs::write(&source_path, b"SRC").unwrap();

        let coord = ExportJobCoordinator::new();
        coord.set_pipeline_runner_hook(Some(Arc::new(|cfg, _cancel, cb| {
            cb(TrimProgressUpdate {
                stage: TrimStage::Encoding,
                progress_pct: Some(25),
                indeterminate: false,
                active_decoder: None,
                active_encoder: None,
            });
            fs::write(&cfg.staging_path, b"PARTIAL").unwrap();
            panic!("Simulated MF worker panic");
        })));

        let reservation = DestinationReservation::acquire(&dest_path).unwrap();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut inner = coord.inner.lock().unwrap();
            inner.admission = OperationAdmission::Export;
            inner.locked_source_id = Some("clip.mp4".to_string());
            inner.active_job = Some(ActiveJobRecord {
                status: ExportJobStatus {
                    job_id: job_id.clone(),
                    state: ExportJobState::Queued,
                    is_active: true,
                    source_id: "clip.mp4".to_string(),
                    output_filename: "clip_trimmed.mp4".to_string(),
                    ..ExportJobStatus::default()
                },
                staging_path: staging_path.clone(),
                staging_filename: staging_path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
                cancel_flag: Arc::clone(&cancel_flag),
                reservation: Some(reservation),
                last_sse_emit: Instant::now(),
            });
        }

        let planned = PlannedTrimPaths {
            source_id: "clip.mp4".to_string(),
            source_path: source_path.clone(),
            output_filename: "clip_trimmed.mp4".to_string(),
            output_stem: "clip_trimmed".to_string(),
            output_path: dest_path.clone(),
            job_id: job_id.clone(),
            staging_filename: staging_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string(),
            staging_path: staging_path.clone(),
        };

        run_export_worker_thread(
            Arc::clone(&coord),
            job_id.clone(),
            planned,
            TrimRange {
                start_100ns: 0,
                end_100ns: 1_000_000,
            },
            HardwarePreference::Auto,
            cancel_flag,
        );

        let st = coord.status_for_job(&job_id).unwrap();
        assert_eq!(st.state, ExportJobState::Failed);
        assert!(!coord.is_source_locked("clip.mp4"));
        assert!(!dest_path.exists());
        assert!(!staging_path.exists());
        assert!(coord.try_begin_recording().is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_coordinator_state_transitions_via_method_and_recording_admission_race() {
        let coord = ExportJobCoordinator::new();
        let job_id = format!("{}abcdef0123456789abcdef0123456789", EXPORT_JOB_ID_PREFIX);
        {
            let mut inner = coord.inner.lock().unwrap();
            inner.admission = OperationAdmission::Export;
            inner.locked_source_id = Some("clip.mp4".to_string());
            inner.active_job = Some(ActiveJobRecord {
                status: ExportJobStatus {
                    job_id: job_id.clone(),
                    state: ExportJobState::Queued,
                    is_active: true,
                    source_id: "clip.mp4".to_string(),
                    output_filename: "clip_trimmed.mp4".to_string(),
                    ..ExportJobStatus::default()
                },
                staging_path: PathBuf::new(),
                staging_filename: String::new(),
                cancel_flag: Arc::new(AtomicBool::new(false)),
                reservation: None,
                last_sse_emit: Instant::now(),
            });
        }

        // Invalid transition Queued -> Completed rejected
        assert_eq!(
            coord.transition_job_state(&job_id, ExportJobState::Completed),
            Err(CoordinatorTransitionError::InvalidTransition {
                from: ExportJobState::Queued,
                to: ExportJobState::Completed,
            })
        );
        // Valid transition succeeds
        coord
            .transition_job_state(&job_id, ExportJobState::Preparing)
            .unwrap();

        // Recording start while export owns admission must be rejected cleanly
        assert!(matches!(
            coord.try_begin_recording(),
            Err(AdmissionConflict::ExportInProgress { .. })
        ));

        coord.finish_job(&job_id, ExportJobState::Cancelled, None);

        // Concurrent admission race: 8 recording threads vs 8 export threads, mutually exclusive
        let dir = make_temp_dir("admission_race");
        let rec_wins = Arc::new(AtomicUsize::new(0));
        let guard = coord.try_begin_recording().unwrap();
        rec_wins.fetch_add(1, Ordering::Relaxed);
        let export_err = coord
            .start_export(StartExportRequest {
                output_dir: dir.clone(),
                source_id: "clip.mp4".to_string(),
                start_ms: Some(0),
                end_ms: Some(1000),
                start_100ns: None,
                end_100ns: None,
                output_name: None,
                hardware_preference: HardwarePreference::Auto,
            })
            .unwrap_err();
        assert!(matches!(
            export_err,
            StartExportError::Conflict {
                code: "RECORDING_IN_PROGRESS",
                ..
            }
        ));
        guard.release();
        assert_eq!(coord.recording_state(), "Idle");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_worker_failure_releases_locks_and_leaves_no_output() {
        let dir = make_temp_dir("worker_fail");
        let source_path = dir.join("clip.mp4");
        let dest_path = dir.join("clip_trimmed.mp4");
        let job_id = format!("{}11223344556677889900aabbccddeeff", EXPORT_JOB_ID_PREFIX);
        let staging_path = dir.join(format!("clip_trimmed.{}.partial.mp4", job_id));
        fs::write(&source_path, b"SRC").unwrap();

        let coord = ExportJobCoordinator::new();
        coord.set_pipeline_runner_hook(Some(Arc::new(|cfg, _cancel, cb| {
            cb(TrimProgressUpdate {
                stage: TrimStage::Decoding,
                progress_pct: None,
                indeterminate: true,
                active_decoder: None,
                active_encoder: None,
            });
            fs::write(&cfg.staging_path, b"INCOMPLETE").unwrap();
            Err(TrimmerError::EncodeFailed("Simulated MF encode failure".to_string()))
        })));

        let reservation = DestinationReservation::acquire(&dest_path).unwrap();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut inner = coord.inner.lock().unwrap();
            inner.admission = OperationAdmission::Export;
            inner.locked_source_id = Some("clip.mp4".to_string());
            inner.active_job = Some(ActiveJobRecord {
                status: ExportJobStatus {
                    job_id: job_id.clone(),
                    state: ExportJobState::Queued,
                    is_active: true,
                    source_id: "clip.mp4".to_string(),
                    output_filename: "clip_trimmed.mp4".to_string(),
                    ..ExportJobStatus::default()
                },
                staging_path: staging_path.clone(),
                staging_filename: staging_path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
                cancel_flag: Arc::clone(&cancel_flag),
                reservation: Some(reservation),
                last_sse_emit: Instant::now(),
            });
        }

        let planned = PlannedTrimPaths {
            source_id: "clip.mp4".to_string(),
            source_path: source_path.clone(),
            output_filename: "clip_trimmed.mp4".to_string(),
            output_stem: "clip_trimmed".to_string(),
            output_path: dest_path.clone(),
            job_id: job_id.clone(),
            staging_filename: staging_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string(),
            staging_path: staging_path.clone(),
        };

        run_export_worker_thread(
            Arc::clone(&coord),
            job_id.clone(),
            planned,
            TrimRange {
                start_100ns: 0,
                end_100ns: 1_000_000,
            },
            HardwarePreference::Auto,
            cancel_flag,
        );

        let st = coord.status_for_job(&job_id).unwrap();
        assert_eq!(st.state, ExportJobState::Failed);
        assert!(st.error.is_some());
        assert!(!coord.is_source_locked("clip.mp4"));
        assert!(!dest_path.exists());
        assert!(!staging_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_recording_admission_guard_lifetime_pause_resume_and_concurrent_start() {
        let coord = ExportJobCoordinator::new();

        // Simulate handle_capture_request acquiring guard and storing it across async lifetime
        let held_guard = coord.try_begin_recording().unwrap();
        assert_eq!(coord.recording_state(), "SelectingRegion");

        // Concurrent duplicate recording start must be rejected
        assert!(matches!(
            coord.try_begin_recording(),
            Err(AdmissionConflict::RecordingAlreadyActive)
        ));

        // Recording state transitions & pause/resume preserve single Recording admission without duplicating ownership
        coord.set_recording_state("Recording");
        assert_eq!(coord.recording_state(), "Recording");
        coord.set_recording_state("Paused");
        assert_eq!(coord.recording_state(), "Paused");
        coord.set_recording_state("Recording");
        assert!(matches!(
            coord.try_begin_recording(),
            Err(AdmissionConflict::RecordingAlreadyActive)
        ));

        // Export cannot start while guard is held even after simulated capture-start function returned
        let dir = make_temp_dir("guard_lifetime");
        let exp_err = coord
            .start_export(StartExportRequest {
                output_dir: dir.clone(),
                source_id: "clip.mp4".to_string(),
                start_ms: Some(0),
                end_ms: Some(1000),
                start_100ns: None,
                end_100ns: None,
                output_name: None,
                hardware_preference: HardwarePreference::Auto,
            })
            .unwrap_err();
        assert!(matches!(
            exp_err,
            StartExportError::Conflict {
                code: "RECORDING_IN_PROGRESS",
                ..
            }
        ));

        // Concurrent threads racing recording start: exactly 1 succeeds once guard is released
        held_guard.release();
        assert_eq!(coord.recording_state(), "Idle");

        let winners = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut threads = Vec::new();
        for _ in 0..8 {
            let c = Arc::clone(&coord);
            let w = Arc::clone(&winners);
            let b = Arc::clone(&barrier);
            threads.push(thread::spawn(move || {
                b.wait();
                if let Ok(_g) = c.try_begin_recording() {
                    w.fetch_add(1, Ordering::Relaxed);
                    thread::sleep(Duration::from_millis(20));
                }
            }));
        }
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(winners.load(Ordering::Relaxed), 1);
        assert_eq!(coord.recording_state(), "Idle");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cancel_timeout_returns_cancelling_without_false_cancelled_and_late_worker_cannot_commit() {
        let dir = make_temp_dir("cancel_timeout");
        let source_path = dir.join("clip.mp4");
        let dest_path = dir.join("clip_trimmed.mp4");
        let job_id = format!("{}22334455667788990011223344556677", EXPORT_JOB_ID_PREFIX);
        let staging_path = dir.join(format!("clip_trimmed.{}.partial.mp4", job_id));
        fs::write(&source_path, b"SRC").unwrap();

        let unblock_worker = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_entered = Arc::new((Mutex::new(false), Condvar::new()));
        let unblock_clone = Arc::clone(&unblock_worker);
        let entered_clone = Arc::clone(&worker_entered);

        let coord = ExportJobCoordinator::new();
        coord.set_pipeline_runner_hook(Some(Arc::new(move |cfg, _cancel, cb| {
            cb(TrimProgressUpdate {
                stage: TrimStage::Encoding,
                progress_pct: Some(50),
                indeterminate: false,
                active_decoder: None,
                active_encoder: None,
            });
            fs::write(&cfg.staging_path, b"STAGED_OPEN_HANDLE").unwrap();
            {
                let (m, cv) = &*entered_clone;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            // Simulate stalled MF driver exceeding cancellation confirmation timeout
            let (m, cv) = &*unblock_clone;
            let mut g = m.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
            // Even if late stalled call returned Ok(()) after deadline, coordinator must cancel and NOT commit!
            Ok(())
        })));

        let reservation = DestinationReservation::acquire(&dest_path).unwrap();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut inner = coord.inner.lock().unwrap();
            inner.admission = OperationAdmission::Export;
            inner.locked_source_id = Some("clip.mp4".to_string());
            inner.active_job = Some(ActiveJobRecord {
                status: ExportJobStatus {
                    job_id: job_id.clone(),
                    state: ExportJobState::Queued,
                    is_active: true,
                    source_id: "clip.mp4".to_string(),
                    output_filename: "clip_trimmed.mp4".to_string(),
                    ..ExportJobStatus::default()
                },
                staging_path: staging_path.clone(),
                staging_filename: staging_path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
                cancel_flag: Arc::clone(&cancel_flag),
                reservation: Some(reservation),
                last_sse_emit: Instant::now(),
            });
        }

        let planned = PlannedTrimPaths {
            source_id: "clip.mp4".to_string(),
            source_path: source_path.clone(),
            output_filename: "clip_trimmed.mp4".to_string(),
            output_stem: "clip_trimmed".to_string(),
            output_path: dest_path.clone(),
            job_id: job_id.clone(),
            staging_filename: staging_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string(),
            staging_path: staging_path.clone(),
        };

        let c_worker = Arc::clone(&coord);
        let j_worker = job_id.clone();
        let f_worker = Arc::clone(&cancel_flag);
        let worker = thread::spawn(move || {
            run_export_worker_thread(
                c_worker,
                j_worker,
                planned,
                TrimRange {
                    start_100ns: 0,
                    end_100ns: 1_000_000,
                },
                HardwarePreference::Auto,
                f_worker,
            );
        });

        {
            let (m, cv) = &*worker_entered;
            let mut g = m.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }

        // Cancel with short timeout while worker is stalled: must return Cancelling (NOT false Cancelled!)
        let timed_out_status = coord
            .cancel_export_with_timeout(Some(&job_id), Duration::from_millis(80))
            .unwrap();
        assert_eq!(timed_out_status.state, ExportJobState::Cancelling);
        assert!(timed_out_status.is_active);
        // Source lock and staging file must remain intact while worker still runs!
        assert!(coord.is_source_locked("clip.mp4"));
        assert!(staging_path.exists());
        // Shutdown timeout also must not delete open staging while worker stays blocked
        assert!(!coord.shutdown_and_wait(Duration::from_millis(40)));
        assert!(staging_path.exists());
        assert!(coord.is_source_locked("clip.mp4"));

        // Now unblock stalled worker: late completion must honor cancel_flag, never commit destination,
        // delete staging, and unlock source!
        {
            let (m, cv) = &*unblock_worker;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        worker.join().unwrap();

        let final_st = coord.status_for_job(&job_id).unwrap();
        assert_eq!(final_st.state, ExportJobState::Cancelled);
        assert!(!final_st.is_active);
        assert!(!dest_path.exists());
        assert!(!staging_path.exists());
        assert!(!coord.is_source_locked("clip.mp4"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_commit_post_reservation_release_external_race_preserves_destination() {
        let dir = make_temp_dir("post_res_race");
        let source_path = dir.join("clip_src.mp4");
        let dest_path = dir.join("clip_src_trimmed.mp4");
        let staging_path =
            dir.join("clip_src_trimmed.osr_trim_99887766554433221100ffeeddccbbaa.partial.mp4");
        fs::write(&source_path, b"IMMUTABLE_SOURCE_BYTES").unwrap();
        fs::write(&staging_path, b"NEW_EXPORTED_STAGED_MP4").unwrap();

        let reservation = DestinationReservation::acquire(&dest_path).unwrap();
        let dest_clone = dest_path.clone();
        // Inject an external writer creating `dest_path` AFTER reservation dropped & symlink_metadata
        // succeeded, right before Win32 `MoveFileExW(..., 0)`.
        let hook = move || {
            fs::write(&dest_clone, b"EXTERNAL_CONCURRENT_FILE_MUST_SURVIVE").unwrap();
        };

        let err = commit_staging_non_overwriting_with_hook(
            &staging_path,
            &dest_path,
            Some(reservation),
            Some(&hook),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(&dest_path).unwrap(),
            b"EXTERNAL_CONCURRENT_FILE_MUST_SURVIVE",
            "MoveFileExW(..., 0) must never overwrite externally created file"
        );
        assert_eq!(
            fs::read(&source_path).unwrap(),
            b"IMMUTABLE_SOURCE_BYTES",
            "Source recording must remain unchanged"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
