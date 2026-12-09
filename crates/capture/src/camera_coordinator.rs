use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use screenrec_core::error::{AppError, AppResult};

use crate::screenshot::CapturedImage;
use crate::webcam::{
    enumerate_webcams, WebcamCaptureSession, WebcamDeviceInfo, WebcamFrame, WebcamReaderHandle,
    WebcamState,
};

/// Unified lifecycle states for physical camera ownership across Settings preview
/// and active screen recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraCoordinatorState {
    Idle,
    PreviewStarting,
    PreviewActive,
    PreviewStopping,
    RecordingStarting,
    RecordingActive,
    RecordingStopping,
    DeviceUnavailable,
    PermissionDenied,
    Failed,
}

impl Default for CameraCoordinatorState {
    fn default() -> Self {
        Self::Idle
    }
}

/// Reason metadata explaining why camera status or preview ownership changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraCoordinatorStatus {
    pub state: CameraCoordinatorState,
    pub owner: CameraOwner,
    pub active_device_id: Option<String>,
    pub active_device_name: Option<String>,
    pub width: u32,
    pub height: u32,
    pub actual_fps: f64,
    pub total_frames_captured: u64,
    pub last_error: Option<String>,
    pub status_reason: Option<String>,
    pub reconnect_available: bool,
}

impl Default for CameraCoordinatorStatus {
    fn default() -> Self {
        Self {
            state: CameraCoordinatorState::Idle,
            owner: CameraOwner::None,
            active_device_id: None,
            active_device_name: None,
            width: 0,
            height: 0,
            actual_fps: 0.0,
            total_frames_captured: 0,
            last_error: None,
            status_reason: None,
            reconnect_available: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraOwner {
    None,
    Preview,
    Recording,
}

pub type CameraStatusCallback = Arc<dyn Fn(CameraCoordinatorStatus) + Send + Sync>;

/// Result of acquiring camera ownership for recording.
pub struct RecordingCameraAcquisition {
    pub reader: Option<WebcamReaderHandle>,
    pub device_name: Option<String>,
    pub startup_error: Option<String>,
    pub preempted_preview: bool,
}

/// Abstract camera session handle allowing both live Media Foundation sessions
/// and deterministic mock sessions inside unit tests.
trait ManagedSession: Send {
    fn reader_handle(&self) -> WebcamReaderHandle;
    fn latest_frame(&self) -> Option<Arc<WebcamFrame>>;
    fn dimensions(&self) -> (u32, u32);
    fn stop(&mut self);
}

impl ManagedSession for WebcamCaptureSession {
    fn reader_handle(&self) -> WebcamReaderHandle {
        self.reader_handle()
    }

    fn latest_frame(&self) -> Option<Arc<WebcamFrame>> {
        self.latest_frame()
    }

    fn dimensions(&self) -> (u32, u32) {
        self.dimensions()
    }

    fn stop(&mut self) {
        let _ = WebcamCaptureSession::stop(self);
    }
}

trait CameraBackend: Send + Sync {
    fn enumerate(&self) -> AppResult<Vec<WebcamDeviceInfo>>;
    fn open_session(
        &self,
        device_id: Option<String>,
        target_width: Option<u32>,
        target_height: Option<u32>,
        target_fps: Option<f32>,
    ) -> AppResult<Box<dyn ManagedSession>>;
}

struct MfCameraBackend;

impl CameraBackend for MfCameraBackend {
    fn enumerate(&self) -> AppResult<Vec<WebcamDeviceInfo>> {
        enumerate_webcams()
    }

    fn open_session(
        &self,
        device_id: Option<String>,
        target_width: Option<u32>,
        target_height: Option<u32>,
        target_fps: Option<f32>,
    ) -> AppResult<Box<dyn ManagedSession>> {
        let session = WebcamCaptureSession::start(device_id, target_width, target_height, target_fps)?;
        Ok(Box::new(session))
    }
}

struct ActiveHandle {
    owner: CameraOwner,
    device_id: String,
    device_name: String,
    session: Option<Box<dyn ManagedSession>>,
    reader: WebcamReaderHandle,
}

struct CachedPreviewPng {
    seq: u64,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreviewMetrics {
    pub requests: u64,
    pub cache_hits: u64,
    pub encode_count: u64,
    pub encode_ms_sum: f64,
    pub encode_ms_max: f64,
    pub last_png_bytes: usize,
}

/// Singleton coordinator enforcing exclusive physical camera ownership between
/// Settings preview and active recording, with recording taking absolute priority.
///
/// Lock safety:
/// - `transition_mu` serializes all start/stop ownership transitions.
/// - `inner` holds the live session handle and is NEVER held across `session.stop()` (`JoinHandle::join()`).
/// - `snapshot` (`RwLock`) provides wait-free reads for UI/HTTP status polling without blocking on worker teardown.
pub struct CameraSessionCoordinator {
    backend: Arc<dyn CameraBackend>,
    transition_mu: Mutex<()>,
    inner: Mutex<Option<ActiveHandle>>,
    snapshot: RwLock<CameraCoordinatorStatus>,
    preview_cache: Mutex<Option<CachedPreviewPng>>,
    preview_metrics: Mutex<PreviewMetrics>,
    on_status_changed: Mutex<Option<CameraStatusCallback>>,
}

impl CameraSessionCoordinator {
    pub fn new() -> Arc<Self> {
        Self::with_backend(Arc::new(MfCameraBackend))
    }

    fn with_backend(backend: Arc<dyn CameraBackend>) -> Arc<Self> {
        Arc::new(Self {
            backend,
            transition_mu: Mutex::new(()),
            inner: Mutex::new(None),
            snapshot: RwLock::new(CameraCoordinatorStatus::default()),
            preview_cache: Mutex::new(None),
            preview_metrics: Mutex::new(PreviewMetrics::default()),
            on_status_changed: Mutex::new(None),
        })
    }

    pub fn preview_metrics(&self) -> PreviewMetrics {
        self.preview_metrics.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn set_on_status_changed<F>(&self, cb: F)
    where
        F: Fn(CameraCoordinatorStatus) + Send + Sync + 'static,
    {
        if let Ok(mut g) = self.on_status_changed.lock() {
            *g = Some(Arc::new(cb));
        }
    }

    fn emit_status(&self, status: &CameraCoordinatorStatus) {
        if let Ok(g) = self.on_status_changed.lock() {
            if let Some(ref cb) = *g {
                cb(status.clone());
            }
        }
    }

    fn write_snapshot(&self, status: CameraCoordinatorStatus) {
        if let Ok(mut snap) = self.snapshot.write() {
            *snap = status.clone();
        }
        self.emit_status(&status);
    }

    /// Synchronize snapshot with the active capture worker's live state (e.g. Initializing -> Capturing,
    /// or runtime DeviceUnavailable / PermissionDenied / Failed) without blocking transitions.
    pub fn status(&self) -> CameraCoordinatorStatus {
        let mut snap = self.snapshot.read().map(|g| g.clone()).unwrap_or_default();
        let mut live_update: Option<(CameraOwner, String, String, WebcamState, u64, f64, Option<String>, (u32, u32))> = None;

        if let Ok(guard) = self.inner.try_lock() {
            if let Some(ref active) = *guard {
                let w_state = active.reader.state();
                let w_stats = active.reader.stats();
                let dims = active
                    .session
                    .as_ref()
                    .map(|s| s.dimensions())
                    .or_else(|| active.reader.latest_frame().map(|f| (f.width, f.height)))
                    .unwrap_or((0, 0));
                live_update = Some((
                    active.owner,
                    active.device_id.clone(),
                    active.device_name.clone(),
                    w_state,
                    w_stats.total_frames_captured,
                    w_stats.actual_fps,
                    w_stats.last_error,
                    dims,
                ));
            }
        }

        if let Some((owner, dev_id, dev_name, w_state, frames, fps, err, (w, h))) = live_update {
            let mapped = match (owner, w_state) {
                (CameraOwner::Preview, WebcamState::Initializing) => CameraCoordinatorState::PreviewStarting,
                (CameraOwner::Preview, WebcamState::Capturing) => CameraCoordinatorState::PreviewActive,
                (CameraOwner::Preview, WebcamState::Stopping | WebcamState::Stopped) => {
                    CameraCoordinatorState::PreviewStopping
                }
                (CameraOwner::Recording, WebcamState::Initializing) => CameraCoordinatorState::RecordingStarting,
                (CameraOwner::Recording, WebcamState::Capturing) => CameraCoordinatorState::RecordingActive,
                (CameraOwner::Recording, WebcamState::Stopping | WebcamState::Stopped) => {
                    CameraCoordinatorState::RecordingStopping
                }
                (_, WebcamState::DeviceUnavailable) => CameraCoordinatorState::DeviceUnavailable,
                (_, WebcamState::PermissionDenied) => CameraCoordinatorState::PermissionDenied,
                (_, WebcamState::Failed(_)) => CameraCoordinatorState::Failed,
                _ => snap.state,
            };

            let changed = mapped != snap.state || err != snap.last_error || frames != snap.total_frames_captured;
            snap.state = mapped;
            snap.owner = owner;
            snap.active_device_id = Some(dev_id);
            snap.active_device_name = Some(dev_name);
            snap.total_frames_captured = frames;
            snap.actual_fps = fps;
            if w > 0 && h > 0 {
                snap.width = w;
                snap.height = h;
            }
            if err.is_some() {
                snap.last_error = err;
            }
            snap.reconnect_available = matches!(
                mapped,
                CameraCoordinatorState::DeviceUnavailable | CameraCoordinatorState::Failed
            );

            if changed {
                if let Ok(mut w_snap) = self.snapshot.write() {
                    *w_snap = snap.clone();
                }
            }
        }

        snap
    }

    /// Enumerate available webcams without opening any capture session.
    pub fn enumerate_devices(&self) -> AppResult<Vec<WebcamDeviceInfo>> {
        self.backend.enumerate()
    }

    fn resolve_target_device(
        &self,
        requested_id: Option<&str>,
    ) -> std::result::Result<WebcamDeviceInfo, (CameraCoordinatorState, String)> {
        let devices = self.backend.enumerate().map_err(|e| {
            (
                CameraCoordinatorState::Failed,
                format!("Webcam enumeration failed: {:?}", e),
            )
        })?;

        let chosen = if let Some(req) = requested_id.filter(|s| !s.is_empty()) {
            devices.into_iter().find(|d| d.id == req).ok_or_else(|| {
                (
                    CameraCoordinatorState::DeviceUnavailable,
                    format!("Selected camera '{}' was not found or disconnected", req),
                )
            })?
        } else {
            devices.into_iter().next().ok_or_else(|| {
                (
                    CameraCoordinatorState::DeviceUnavailable,
                    "No webcam device detected on this system".to_string(),
                )
            })?
        };

        if !chosen.is_available {
            return Err((
                CameraCoordinatorState::DeviceUnavailable,
                format!(
                    "Camera '{}' is currently unavailable (in use by another app or blocked)",
                    chosen.name
                ),
            ));
        }

        Ok(chosen)
    }

    /// Stop active session safely without holding `inner` mutex across worker thread join.
    fn stop_active_internal(
        &self,
        target_stopping_state: CameraCoordinatorState,
        reason: Option<&str>,
    ) -> Option<crate::webcam::WebcamStats> {
        let taken = {
            let mut guard = self.inner.lock().unwrap();
            guard.take()
        };

        if let Some(mut active) = taken {
            self.write_snapshot(CameraCoordinatorStatus {
                state: target_stopping_state,
                owner: active.owner,
                active_device_id: Some(active.device_id.clone()),
                active_device_name: Some(active.device_name.clone()),
                status_reason: reason.map(|s| s.to_string()),
                ..Default::default()
            });

            if let Some(ref mut sess) = active.session {
                sess.stop();
            }
            if let Ok(mut cache) = self.preview_cache.lock() {
                *cache = None;
            }
            Some(active.reader.stats())
        } else {
            None
        }
    }

    /// Start (or idempotently reuse) the Settings preview session.
    /// Ownership rules enforced:
    /// - Refuses starting if `webcam_enabled == false`.
    /// - Refuses starting if active recording currently owns the camera.
    /// - Reuses existing preview session if already active/starting for the same device.
    /// - Preempts existing preview cleanly if switching to a different device.
    pub fn start_preview(
        &self,
        webcam_enabled: bool,
        device_id: Option<&str>,
    ) -> AppResult<CameraCoordinatorStatus> {
        let _t_guard = self.transition_mu.lock().unwrap();

        if !webcam_enabled {
            return Err(AppError::Display(
                "Webcam overlay is disabled; enable webcam before starting live preview".to_string(),
            ));
        }

        // Reject if recording owns the camera
        let current_snap = self.status();
        if matches!(
            current_snap.owner,
            CameraOwner::Recording
        ) && matches!(
            current_snap.state,
            CameraCoordinatorState::RecordingStarting | CameraCoordinatorState::RecordingActive
        ) {
            return Err(AppError::Display(
                "Camera is currently reserved by an active screen recording".to_string(),
            ));
        }

        // Resolve device against live Windows Media Foundation enumeration first (non-streaming)
        let dev = match self.resolve_target_device(device_id) {
            Ok(d) => d,
            Err((err_state, msg)) => {
                // Stop stale preview if one existed
                self.stop_active_internal(CameraCoordinatorState::PreviewStopping, Some(&msg));
                let st = CameraCoordinatorStatus {
                    state: err_state,
                    owner: CameraOwner::None,
                    active_device_id: device_id.map(|s| s.to_string()),
                    last_error: Some(msg.clone()),
                    status_reason: Some("preview_start_failed".to_string()),
                    reconnect_available: err_state == CameraCoordinatorState::DeviceUnavailable,
                    ..Default::default()
                };
                self.write_snapshot(st);
                return Err(AppError::Display(msg));
            }
        };

        // Check for existing active/starting preview on the same device (idempotent reuse)
        {
            let guard = self.inner.lock().unwrap();
            if let Some(ref active) = *guard {
                if active.owner == CameraOwner::Preview && active.device_id == dev.id {
                    let st = active.reader.state();
                    if matches!(st, WebcamState::Initializing | WebcamState::Capturing) {
                        drop(guard);
                        return Ok(self.status());
                    }
                }
            }
        }

        // Switching devices or restarting from a previous error: stop any old session first
        self.stop_active_internal(CameraCoordinatorState::PreviewStopping, Some("switching_preview_device"));

        self.write_snapshot(CameraCoordinatorStatus {
            state: CameraCoordinatorState::PreviewStarting,
            owner: CameraOwner::Preview,
            active_device_id: Some(dev.id.clone()),
            active_device_name: Some(dev.name.clone()),
            status_reason: Some("preview_starting".to_string()),
            ..Default::default()
        });

        let session = match self.backend.open_session(Some(dev.id.clone()), None, None, None) {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("Failed to start webcam preview for '{}': {:?}", dev.name, e);
                let err_state = if msg.to_lowercase().contains("permission") || msg.contains("0x80070005") {
                    CameraCoordinatorState::PermissionDenied
                } else {
                    CameraCoordinatorState::Failed
                };
                self.write_snapshot(CameraCoordinatorStatus {
                    state: err_state,
                    owner: CameraOwner::None,
                    active_device_id: Some(dev.id),
                    active_device_name: Some(dev.name),
                    last_error: Some(msg.clone()),
                    status_reason: Some("preview_open_error".to_string()),
                    ..Default::default()
                });
                return Err(AppError::Display(msg));
            }
        };

        let reader = session.reader_handle();

        // Wait briefly (up to 350ms) so fast hardware/permission outcomes settle immediately
        let settle_start = Instant::now();
        while settle_start.elapsed() < Duration::from_millis(350) {
            match reader.state() {
                WebcamState::Capturing
                | WebcamState::DeviceUnavailable
                | WebcamState::PermissionDenied
                | WebcamState::Failed(_) => break,
                _ => std::thread::sleep(Duration::from_millis(15)),
            }
        }

        let settled_state = reader.state();
        match settled_state {
            WebcamState::DeviceUnavailable => {
                let mut sess = session;
                sess.stop();
                let msg = reader
                    .stats()
                    .last_error
                    .unwrap_or_else(|| format!("Camera '{}' is unavailable or in use by another app", dev.name));
                self.write_snapshot(CameraCoordinatorStatus {
                    state: CameraCoordinatorState::DeviceUnavailable,
                    owner: CameraOwner::None,
                    active_device_id: Some(dev.id),
                    active_device_name: Some(dev.name),
                    last_error: Some(msg.clone()),
                    status_reason: Some("camera_unavailable".to_string()),
                    reconnect_available: true,
                    ..Default::default()
                });
                return Err(AppError::Display(msg));
            }
            WebcamState::PermissionDenied => {
                let mut sess = session;
                sess.stop();
                let msg = reader
                    .stats()
                    .last_error
                    .unwrap_or_else(|| "Camera access denied by Windows Privacy settings".to_string());
                self.write_snapshot(CameraCoordinatorStatus {
                    state: CameraCoordinatorState::PermissionDenied,
                    owner: CameraOwner::None,
                    active_device_id: Some(dev.id),
                    active_device_name: Some(dev.name),
                    last_error: Some(msg.clone()),
                    status_reason: Some("permission_denied".to_string()),
                    ..Default::default()
                });
                return Err(AppError::Display(msg));
            }
            WebcamState::Failed(ref err_str) => {
                let mut sess = session;
                sess.stop();
                self.write_snapshot(CameraCoordinatorStatus {
                    state: CameraCoordinatorState::Failed,
                    owner: CameraOwner::None,
                    active_device_id: Some(dev.id),
                    active_device_name: Some(dev.name),
                    last_error: Some(err_str.clone()),
                    status_reason: Some("preview_init_failed".to_string()),
                    ..Default::default()
                });
                return Err(AppError::Display(err_str.clone()));
            }
            _ => {}
        }

        {
            let mut guard = self.inner.lock().unwrap();
            *guard = Some(ActiveHandle {
                owner: CameraOwner::Preview,
                device_id: dev.id.clone(),
                device_name: dev.name.clone(),
                session: Some(session),
                reader,
            });
        }

        let final_status = self.status();
        self.emit_status(&final_status);
        Ok(final_status)
    }

    /// Stop Settings live preview if currently owned by Preview, returning cleanly to `Idle`.
    /// Does NOT interrupt an active recording session!
    pub fn stop_preview(&self, reason: Option<&str>) -> CameraCoordinatorStatus {
        let _t_guard = self.transition_mu.lock().unwrap();

        let is_preview = {
            let guard = self.inner.lock().unwrap();
            guard
                .as_ref()
                .map(|a| a.owner == CameraOwner::Preview)
                .unwrap_or(false)
        };

        if is_preview {
            self.stop_active_internal(
                CameraCoordinatorState::PreviewStopping,
                reason.or(Some("preview_stopped")),
            );
            let idle = CameraCoordinatorStatus {
                state: CameraCoordinatorState::Idle,
                owner: CameraOwner::None,
                status_reason: reason.map(|s| s.to_string()).or(Some("preview_stopped".to_string())),
                ..Default::default()
            };
            self.write_snapshot(idle.clone());
            idle
        } else {
            self.status()
        }
    }

    /// Encode the current preview frame to lossless PNG, reusing cached PNG bytes if sequence unchanged.
    /// Never opens a new camera session and rejects requests when Preview does not own the camera.
    pub fn latest_preview_png(&self) -> AppResult<Vec<u8>> {
        let frame_opt = {
            let guard = self.inner.lock().unwrap();
            match *guard {
                Some(ref active) if active.owner == CameraOwner::Preview => active
                    .session
                    .as_ref()
                    .and_then(|s| s.latest_frame())
                    .or_else(|| active.reader.latest_frame()),
                Some(ref active) if active.owner == CameraOwner::Recording => {
                    return Err(AppError::Display(
                        "Preview unavailable: active recording owns camera".to_string(),
                    ));
                }
                _ => {
                    return Err(AppError::Display(
                        "Live preview is not running".to_string(),
                    ));
                }
            }
        };

        let frame = frame_opt.ok_or_else(|| {
            AppError::Display("Waiting for first webcam preview frame...".to_string())
        })?;

        {
            let cache = self.preview_cache.lock().unwrap();
            if let Some(ref cached) = *cache {
                if cached.seq == frame.sequence_number
                    && cached.width == frame.width
                    && cached.height == frame.height
                {
                    if let Ok(mut m) = self.preview_metrics.lock() {
                        m.requests += 1;
                        m.cache_hits += 1;
                        m.last_png_bytes = cached.bytes.len();
                    }
                    return Ok(cached.bytes.clone());
                }
            }
        }

        let enc_t0 = Instant::now();
        let img = CapturedImage::new(frame.width, frame.height, frame.data.to_vec());
        let png = img.to_png_bytes();
        let enc_ms = enc_t0.elapsed().as_secs_f64() * 1000.0;

        if let Ok(mut m) = self.preview_metrics.lock() {
            m.requests += 1;
            m.encode_count += 1;
            m.encode_ms_sum += enc_ms;
            if enc_ms > m.encode_ms_max {
                m.encode_ms_max = enc_ms;
            }
            m.last_png_bytes = png.len();
        }

        {
            let mut cache = self.preview_cache.lock().unwrap();
            *cache = Some(CachedPreviewPng {
                seq: frame.sequence_number,
                width: frame.width,
                height: frame.height,
                bytes: png.clone(),
            });
        }

        Ok(png)
    }

    /// Acquire exclusive camera ownership for an active screen recording.
    ///
    /// Recording has absolute priority: if Settings live preview is active, it is
    /// preemptively halted and joined BEFORE recording opens the physical device.
    /// Startup camera failures are isolated and returned cleanly in `startup_error` so
    /// screen + audio recording never fails to start.
    pub fn acquire_for_recording(
        &self,
        device_id: Option<&str>,
        target_width: Option<u32>,
        target_height: Option<u32>,
        target_fps: Option<f32>,
    ) -> RecordingCameraAcquisition {
        let _t_guard = self.transition_mu.lock().unwrap();

        let was_preview = {
            let guard = self.inner.lock().unwrap();
            guard
                .as_ref()
                .map(|a| a.owner == CameraOwner::Preview)
                .unwrap_or(false)
        };

        if was_preview {
            println!("[CameraCoordinator] Preempting active Settings preview for recording ownership");
            self.stop_active_internal(
                CameraCoordinatorState::PreviewStopping,
                Some("preview_stopped_recording_started"),
            );
        }

        // Also ensure no orphaned session remains before starting recording's camera worker
        self.stop_active_internal(CameraCoordinatorState::RecordingStopping, None);

        self.write_snapshot(CameraCoordinatorStatus {
            state: CameraCoordinatorState::RecordingStarting,
            owner: CameraOwner::Recording,
            active_device_id: device_id.map(|s| s.to_string()),
            status_reason: Some(if was_preview {
                "preview_stopped_recording_started".to_string()
            } else {
                "recording_starting".to_string()
            }),
            ..Default::default()
        });

        let dev = match self.resolve_target_device(device_id) {
            Ok(d) => d,
            Err((err_state, msg)) => {
                self.write_snapshot(CameraCoordinatorStatus {
                    state: err_state,
                    owner: CameraOwner::None,
                    active_device_id: device_id.map(|s| s.to_string()),
                    last_error: Some(msg.clone()),
                    status_reason: Some("recording_camera_unavailable".to_string()),
                    reconnect_available: err_state == CameraCoordinatorState::DeviceUnavailable,
                    ..Default::default()
                });
                return RecordingCameraAcquisition {
                    reader: None,
                    device_name: None,
                    startup_error: Some(msg),
                    preempted_preview: was_preview,
                };
            }
        };

        let session = match self.backend.open_session(
            Some(dev.id.clone()),
            target_width,
            target_height,
            target_fps,
        ) {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("Failed to start camera '{}': {:?}", dev.name, e);
                self.write_snapshot(CameraCoordinatorStatus {
                    state: CameraCoordinatorState::Failed,
                    owner: CameraOwner::None,
                    active_device_id: Some(dev.id),
                    active_device_name: Some(dev.name.clone()),
                    last_error: Some(msg.clone()),
                    status_reason: Some("recording_camera_start_failed".to_string()),
                    ..Default::default()
                });
                return RecordingCameraAcquisition {
                    reader: None,
                    device_name: Some(dev.name),
                    startup_error: Some(msg),
                    preempted_preview: was_preview,
                };
            }
        };

        let reader = session.reader_handle();
        let reader_clone = reader.clone();

        {
            let mut guard = self.inner.lock().unwrap();
            *guard = Some(ActiveHandle {
                owner: CameraOwner::Recording,
                device_id: dev.id.clone(),
                device_name: dev.name.clone(),
                session: Some(session),
                reader,
            });
        }

        let live_state = reader_clone.state();
        let mapped = match live_state {
            WebcamState::Capturing => CameraCoordinatorState::RecordingActive,
            WebcamState::DeviceUnavailable => CameraCoordinatorState::DeviceUnavailable,
            WebcamState::PermissionDenied => CameraCoordinatorState::PermissionDenied,
            WebcamState::Failed(_) => CameraCoordinatorState::Failed,
            _ => CameraCoordinatorState::RecordingStarting,
        };

        self.write_snapshot(CameraCoordinatorStatus {
            state: mapped,
            owner: CameraOwner::Recording,
            active_device_id: Some(dev.id),
            active_device_name: Some(dev.name.clone()),
            status_reason: Some(if was_preview {
                "preview_stopped_recording_started".to_string()
            } else {
                "recording_started".to_string()
            }),
            ..Default::default()
        });

        RecordingCameraAcquisition {
            reader: Some(reader_clone),
            device_name: Some(dev.name),
            startup_error: None,
            preempted_preview: was_preview,
        }
    }

    /// Release recording camera ownership cleanly and return to `Idle` (never auto-reopening preview).
    pub fn release_recording(&self) -> Option<crate::webcam::WebcamStats> {
        let _t_guard = self.transition_mu.lock().unwrap();

        let is_rec = {
            let guard = self.inner.lock().unwrap();
            guard
                .as_ref()
                .map(|a| a.owner == CameraOwner::Recording)
                .unwrap_or(false)
        };

        if is_rec {
            let final_stats = self.stop_active_internal(
                CameraCoordinatorState::RecordingStopping,
                Some("recording_stopped"),
            );
            self.write_snapshot(CameraCoordinatorStatus {
                state: CameraCoordinatorState::Idle,
                owner: CameraOwner::None,
                status_reason: Some("recording_stopped".to_string()),
                ..Default::default()
            });
            return final_stats;
        }

        // Even if camera failed at startup while status showed error during recording, clean up to Idle
        let snap = self.snapshot.read().map(|g| g.clone()).unwrap_or_default();
        if snap.owner == CameraOwner::Recording || snap.status_reason.as_deref() == Some("recording_camera_unavailable") {
            self.write_snapshot(CameraCoordinatorStatus {
                state: CameraCoordinatorState::Idle,
                owner: CameraOwner::None,
                status_reason: Some("recording_stopped".to_string()),
                ..Default::default()
            });
        }

        None
    }

    /// Return current active stats if a recording session owns the camera (useful right before release).
    pub fn current_recording_stats(&self) -> Option<(crate::webcam::WebcamStats, WebcamState)> {
        let guard = self.inner.lock().ok()?;
        guard
            .as_ref()
            .filter(|a| a.owner == CameraOwner::Recording)
            .map(|a| (a.reader.stats(), a.reader.state()))
    }

    /// Return the latest captured webcam frame from whichever session currently owns the camera.
    pub fn latest_active_frame(&self) -> Option<Arc<WebcamFrame>> {
        let guard = self.inner.lock().ok()?;
        guard.as_ref().and_then(|a| a.reader.latest_frame())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webcam::WebcamFormatInfo;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct MockSession {
        state: Arc<Mutex<WebcamState>>,
        reader: WebcamReaderHandle,
        stop_calls: Arc<AtomicUsize>,
    }

    impl ManagedSession for MockSession {
        fn reader_handle(&self) -> WebcamReaderHandle {
            self.reader.clone()
        }

        fn latest_frame(&self) -> Option<Arc<WebcamFrame>> {
            self.reader.latest_frame()
        }

        fn dimensions(&self) -> (u32, u32) {
            (640, 480)
        }

        fn stop(&mut self) {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            *self.state.lock().unwrap() = WebcamState::Stopped;
        }
    }

    struct MockBackend {
        devices: Mutex<Vec<WebcamDeviceInfo>>,
        open_calls: AtomicUsize,
        stop_calls: Arc<AtomicUsize>,
        initial_worker_state: Mutex<WebcamState>,
        fail_open: AtomicBool,
    }

    impl MockBackend {
        fn new(devices: Vec<WebcamDeviceInfo>) -> Arc<Self> {
            Arc::new(Self {
                devices: Mutex::new(devices),
                open_calls: AtomicUsize::new(0),
                stop_calls: Arc::new(AtomicUsize::new(0)),
                initial_worker_state: Mutex::new(WebcamState::Capturing),
                fail_open: AtomicBool::new(false),
            })
        }
    }

    impl CameraBackend for MockBackend {
        fn enumerate(&self) -> AppResult<Vec<WebcamDeviceInfo>> {
            Ok(self.devices.lock().unwrap().clone())
        }

        fn open_session(
            &self,
            _device_id: Option<String>,
            _target_width: Option<u32>,
            _target_height: Option<u32>,
            _target_fps: Option<f32>,
        ) -> AppResult<Box<dyn ManagedSession>> {
            if self.fail_open.load(Ordering::SeqCst) {
                return Err(AppError::Display("Simulated permission denied (0x80070005)".to_string()));
            }
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            let w_state = self.initial_worker_state.lock().unwrap().clone();
            let frame = Arc::new(WebcamFrame {
                width: 4,
                height: 4,
                row_pitch: 16,
                data: Arc::from(vec![128u8; 64].into_boxed_slice()),
                imf_pts_100ns: 100,
                qpc_receipt_100ns: 200,
                sequence_number: 1,
            });
            let reader = WebcamReaderHandle::new_for_test(w_state.clone(), Some(frame));
            Ok(Box::new(MockSession {
                state: Arc::new(Mutex::new(w_state)),
                reader,
                stop_calls: Arc::clone(&self.stop_calls),
            }))
        }
    }

    fn sample_dev(id: &str, available: bool) -> WebcamDeviceInfo {
        WebcamDeviceInfo {
            id: id.to_string(),
            name: format!("Mock Cam {}", id),
            is_default: true,
            is_available: available,
            formats: vec![WebcamFormatInfo {
                width: 640,
                height: 480,
                fps: 30.0,
                subtype_guid: "YUY2".to_string(),
                subtype_name: "YUY2".to_string(),
            }],
        }
    }

    #[test]
    fn test_coordinator_disabled_refuses_preview_and_duplicate_preview_reuses_session() {
        let backend = MockBackend::new(vec![sample_dev("cam-1", true)]);
        let coord = CameraSessionCoordinator::with_backend(backend.clone());

        assert_eq!(coord.status().state, CameraCoordinatorState::Idle);
        assert!(coord.start_preview(false, Some("cam-1")).is_err());
        assert_eq!(backend.open_calls.load(Ordering::SeqCst), 0);

        let st1 = coord.start_preview(true, Some("cam-1")).unwrap();
        assert_eq!(st1.state, CameraCoordinatorState::PreviewActive);
        assert_eq!(st1.owner, CameraOwner::Preview);
        assert_eq!(backend.open_calls.load(Ordering::SeqCst), 1);

        // Duplicate start on same device must reuse session
        let st2 = coord.start_preview(true, Some("cam-1")).unwrap();
        assert_eq!(st2.state, CameraCoordinatorState::PreviewActive);
        assert_eq!(backend.open_calls.load(Ordering::SeqCst), 1);

        // Preview PNG works without spawning a new session
        let png = coord.latest_preview_png().unwrap();
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

        let st3 = coord.stop_preview(None);
        assert_eq!(st3.state, CameraCoordinatorState::Idle);
        assert_eq!(backend.stop_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_coordinator_preview_to_recording_preemption_and_idle_return() {
        let backend = MockBackend::new(vec![sample_dev("cam-1", true)]);
        let coord = CameraSessionCoordinator::with_backend(backend.clone());

        coord.start_preview(true, Some("cam-1")).unwrap();
        assert_eq!(backend.open_calls.load(Ordering::SeqCst), 1);

        // Recording starts -> preempts preview cleanly, opens recording session, rejects preview
        let acq = coord.acquire_for_recording(Some("cam-1"), None, None, None);
        assert!(acq.preempted_preview);
        assert!(acq.reader.is_some());
        assert_eq!(backend.stop_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.open_calls.load(Ordering::SeqCst), 2);
        assert_eq!(coord.status().state, CameraCoordinatorState::RecordingActive);

        // Preview cannot open while recording holds camera
        assert!(coord.start_preview(true, Some("cam-1")).is_err());
        assert!(coord.latest_preview_png().is_err());

        // Stop recording -> releases session cleanly -> returns to Idle (no auto-reopen)
        coord.release_recording();
        assert_eq!(backend.stop_calls.load(Ordering::SeqCst), 2);
        assert_eq!(coord.status().state, CameraCoordinatorState::Idle);
        assert_eq!(coord.status().owner, CameraOwner::None);
    }

    #[test]
    fn test_coordinator_unavailable_and_permission_denied_states() {
        let backend = MockBackend::new(vec![sample_dev("cam-busy", false)]);
        let coord = CameraSessionCoordinator::with_backend(backend.clone());

        assert!(coord.start_preview(true, Some("cam-busy")).is_err());
        assert_eq!(coord.status().state, CameraCoordinatorState::DeviceUnavailable);

        *backend.devices.lock().unwrap() = vec![sample_dev("cam-1", true)];
        *backend.initial_worker_state.lock().unwrap() = WebcamState::PermissionDenied;
        assert!(coord.start_preview(true, Some("cam-1")).is_err());
        assert_eq!(coord.status().state, CameraCoordinatorState::PermissionDenied);
    }
}
