use crate::export_coordinator::{
    AdmissionConflict, CancelExportError, ExportJobCoordinator, ExportJobState,
    RecordingAdmissionGuard, StartExportError, StartExportRequest,
};
use screenrec_capture::{
    CameraCoordinatorState, CameraCoordinatorStatus, CameraSessionCoordinator,
};
use screenrec_core::config::AppConfig;
use screenrec_encoder::HardwarePreference;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

fn default_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsPayload {
    #[serde(default = "default_app_version")]
    pub app_version: String,
    pub is_settings_window: bool,
    pub open_settings: bool,
    pub config: AppConfig,
    pub mics: Vec<serde_json::Value>,
    pub playbacks: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_tab: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_status: Option<CameraCoordinatorStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_state: Option<String>,
}

impl Default for SettingsPayload {
    fn default() -> Self {
        Self {
            app_version: default_app_version(),
            is_settings_window: true,
            open_settings: true,
            config: AppConfig::default(),
            mics: Vec::new(),
            playbacks: Vec::new(),
            auth_token: None,
            settings_tab: None,
            camera_status: None,
            recording_state: None,
        }
    }
}

pub type ConfigChangedCallback = Arc<dyn Fn(AppConfig) + Send + Sync>;

const MAX_SSE_CLIENTS: usize = 32;
const SSE_CLIENT_QUEUE_CAPACITY: usize = 64;

struct SseSubscriber {
    tx: crossbeam_channel::Sender<String>,
    allow_trim_events: bool,
}

struct ServerState {
    payload: RwLock<SettingsPayload>,
    sse_clients: Mutex<Vec<SseSubscriber>>,
    auth_token: String,
    on_config_changed: Mutex<Option<ConfigChangedCallback>>,
    camera_coordinator: Arc<CameraSessionCoordinator>,
    export_coordinator: Arc<ExportJobCoordinator>,
    stream_tickets: crate::stream::StreamTicketRegistry,
}

#[derive(Clone)]
pub struct SettingsWindow {
    port: u16,
    state: Arc<ServerState>,
    child_process: Arc<Mutex<Option<Child>>>,
    is_open: Arc<AtomicBool>,
}

impl SettingsWindow {
    pub fn new() -> Self {
        Self::new_with_coordinator(CameraSessionCoordinator::new())
    }

    pub fn new_with_coordinator(camera_coordinator: Arc<CameraSessionCoordinator>) -> Self {
        Self::new_with_coordinator_and_rng(camera_coordinator, crate::stream::system_csprng_bytes)
    }

    fn new_with_coordinator_and_rng(
        camera_coordinator: Arc<CameraSessionCoordinator>,
        ticket_rng: crate::stream::RandomBytesFn,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .expect("Failed to bind ephemeral TCP port for Settings server");
        let port = listener.local_addr().unwrap().port();

        let auth_token = generate_session_token();

        let export_coordinator = ExportJobCoordinator::with_rng(ticket_rng);

        let state = Arc::new(ServerState {
            payload: RwLock::new(SettingsPayload {
                auth_token: Some(auth_token.clone()),
                ..SettingsPayload::default()
            }),
            sse_clients: Mutex::new(Vec::new()),
            auth_token,
            on_config_changed: Mutex::new(None),
            camera_coordinator: Arc::clone(&camera_coordinator),
            export_coordinator: Arc::clone(&export_coordinator),
            stream_tickets: crate::stream::StreamTicketRegistry::with_limits_and_rng(
                Duration::from_secs(crate::stream::DEFAULT_STREAM_TICKET_TTL_SECS),
                crate::stream::DEFAULT_MAX_TICKET_USES,
                ticket_rng,
            ),
        });

        // Push camera coordinator transitions to connected SSE UI clients
        let state_for_cam = Arc::clone(&state);
        camera_coordinator.set_on_status_changed(move |cam_status| {
            broadcast_sse_event(&state_for_cam, "webcam_status_changed", serde_json::json!(cam_status));
        });

        // Push trim export progress & library updates to connected SSE UI clients
        let state_for_export = Arc::clone(&state);
        export_coordinator.set_event_sink(move |event_type, payload| {
            if event_type == "library_updated" {
                broadcast_sse_raw(&state_for_export, format!(
                    "data: {}\n\n",
                    serde_json::json!({ "type": "library_updated" })
                ));
            } else {
                broadcast_sse_event(&state_for_export, event_type, payload);
            }
        });

        let child_process = Arc::new(Mutex::new(None));
        let is_open = Arc::new(AtomicBool::new(false));

        let state_clone = Arc::clone(&state);
        let is_open_clone = Arc::clone(&is_open);
        let child_clone = Arc::clone(&child_process);

        // Spawn HTTP server thread
        thread::spawn(move || {
            run_http_server(listener, state_clone, is_open_clone, child_clone);
        });

        // Watchdog thread: if user closes the Edge Settings window natively ([X] / Alt+F4),
        // stop any active Settings camera preview automatically so hardware ownership isn't leaked.
        let watch_state = Arc::clone(&state);
        let watch_open = Arc::clone(&is_open);
        let watch_child = Arc::clone(&child_process);
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(400));
                if !watch_open.load(Ordering::Relaxed) {
                    continue;
                }
                let mut exited = false;
                if let Ok(mut guard) = watch_child.lock() {
                    if let Some(ref mut child) = *guard {
                        if let Ok(Some(_status)) = child.try_wait() {
                            *guard = None;
                            exited = true;
                        }
                    }
                }
                if exited {
                    watch_open.store(false, Ordering::Relaxed);
                    watch_state
                        .camera_coordinator
                        .stop_preview(Some("settings_window_exited"));
                }
            }
        });

        Self {
            port,
            state,
            child_process,
            is_open,
        }
    }

    pub fn camera_coordinator(&self) -> Arc<CameraSessionCoordinator> {
        Arc::clone(&self.state.camera_coordinator)
    }

    pub fn export_coordinator(&self) -> Arc<ExportJobCoordinator> {
        Arc::clone(&self.state.export_coordinator)
    }

    pub fn try_begin_recording(&self) -> Result<RecordingAdmissionGuard, AdmissionConflict> {
        let guard = self.state.export_coordinator.try_begin_recording()?;
        let cam_status = self.state.camera_coordinator.status();
        broadcast_sse_event(
            &self.state,
            "recording_state_changed",
            serde_json::json!({
                "state": "SelectingRegion",
                "camera_status": cam_status
            }),
        );
        Ok(guard)
    }

    pub fn cleanup_stale_partial_exports(&self) -> usize {
        let output_dir = { self.state.payload.read().unwrap().config.output_directory.clone() };
        self.state
            .export_coordinator
            .cleanup_stale_staging_in_dir(&output_dir)
    }

    pub fn set_recording_state(&self, rec_state: &str) {
        self.state.export_coordinator.set_recording_state(rec_state);
        let cam_status = self.state.camera_coordinator.status();
        broadcast_sse_event(
            &self.state,
            "recording_state_changed",
            serde_json::json!({
                "state": rec_state,
                "camera_status": cam_status
            }),
        );
    }

    pub fn update_config_snapshot(&self, cfg: &AppConfig) {
        if let Ok(mut w) = self.state.payload.write() {
            w.config = cfg.clone();
        }
        if !cfg.webcam.enabled {
            self.state
                .camera_coordinator
                .stop_preview(Some("webcam_disabled"));
        }
        broadcast_sse_event(&self.state, "config_updated", serde_json::json!(cfg));
    }

    pub fn set_on_config_changed<F>(&self, callback: F)
    where
        F: Fn(AppConfig) + Send + Sync + 'static,
    {
        let mut guard = self.state.on_config_changed.lock().unwrap();
        *guard = Some(Arc::new(callback));
    }

    pub fn open_or_focus(&self, payload: SettingsPayload) {
        self.open_or_focus_internal(payload, "settings");
    }

    pub fn open_or_focus_webcam(&self, mut payload: SettingsPayload) {
        payload.settings_tab = Some("webcam".to_string());
        self.open_or_focus_internal(payload, "settings");
    }

    pub fn open_or_focus_library(&self, payload: SettingsPayload) {
        self.open_or_focus_internal(payload, "library");
    }

    fn open_or_focus_internal(&self, mut payload: SettingsPayload, mode: &str) {
        println!(
            "[Diagnostic:Stage 3] Rust SettingsWindow::open_or_focus_internal(mode={}) -> payload: mics={}, playbacks={}",
            mode,
            payload.mics.len(),
            payload.playbacks.len()
        );

        // Ensure current auth_token and live coordinator/recording state are attached
        payload.auth_token = Some(self.state.auth_token.clone());
        payload.camera_status = Some(self.state.camera_coordinator.status());
        payload.recording_state = Some(self.state.export_coordinator.recording_state());

        // 1. Update internal payload cache
        {
            let mut w = self.state.payload.write().unwrap();
            *w = payload.clone();
        }

        // 2. Broadcast via SSE to any active frontend connections
        let event_type = if mode == "library" { "open_library" } else { "open_settings" };
        broadcast_sse_event(&self.state, event_type, serde_json::json!(payload));

        // 3. Check if child process is already running and alive
        let mut proc_guard = self.child_process.lock().unwrap();
        let mut is_alive = false;
        if let Some(ref mut child) = *proc_guard {
            match child.try_wait() {
                Ok(None) => {
                    is_alive = true;
                }
                _ => {
                    is_alive = false;
                }
            }
        }

        if is_alive {
            println!("[Diagnostic:Stage 3] App window already running. Bringing to foreground...");
            focus_settings_window();
            self.is_open.store(true, Ordering::Relaxed);
            return;
        }

        let dist_dir = find_ui_dist_dir();
        if !dist_dir.join("index.html").exists() {
            screenrec_core::log_error(
                "SettingsWindow",
                "UI assets missing (ui/dist/index.html not found)",
            );
            show_ui_error_dialog(
                "OpenScreenRec — Missing UI Assets",
                "OpenScreenRec could not find its user interface files (ui/dist/index.html).\n\nPlease reinstall OpenScreenRec or rebuild the UI bundle.",
            );
            return;
        }

        // 4. Launch new dedicated window with spacious size for Library/Settings
        let tab_param = payload
            .settings_tab
            .as_deref()
            .filter(|_| mode == "settings")
            .map(|t| format!("&tab={}", t))
            .unwrap_or_default();
        let url = format!("http://127.0.0.1:{}/?modal={}{}", self.port, mode, tab_param);
        let edge_path = find_edge_binary();
        let profile_dir = edge_profile_dir();
        let profile_ready = match std::fs::create_dir_all(&profile_dir) {
            Ok(()) => true,
            Err(e) => {
                screenrec_core::log_warn(
                    "SettingsWindow",
                    &format!("Could not create Edge profile directory: {}", e),
                );
                false
            }
        };

        let spawned = if let (Some(path), true) = (edge_path, profile_ready) {
            let launch_args = build_edge_launch_args(&url, &profile_dir);
            screenrec_core::log_info(
                "SettingsWindow",
                &format!("Spawning Microsoft Edge App Mode (mode={})", mode),
            );
            Command::new(path).args(&launch_args).spawn()
        } else {
            screenrec_core::log_warn(
                "SettingsWindow",
                "Microsoft Edge unavailable or profile dir unwritable; falling back to default browser",
            );
            Command::new("rundll32")
                .arg("url.dll,FileProtocolHandler")
                .arg(&url)
                .spawn()
        };

        match spawned {
            Ok(child) => {
                *proc_guard = Some(child);
                self.is_open.store(true, Ordering::Relaxed);
                screenrec_core::log_info(
                    "SettingsWindow",
                    &format!("App window spawned on local port {}", self.port),
                );
            }
            Err(e) => {
                screenrec_core::log_error(
                    "SettingsWindow",
                    &format!("Failed to launch Edge or default browser: {}", e),
                );
                show_ui_error_dialog(
                    "OpenScreenRec — Browser Unavailable",
                    &format!(
                        "OpenScreenRec could not open Microsoft Edge or your default web browser.\n\nPlease install Microsoft Edge or set a default browser in Windows Settings, or open:\n{}",
                        url
                    ),
                );
            }
        }
    }

    pub fn notify_library_updated(&self) {
        let msg = format!(
            "data: {}\n\n",
            serde_json::json!({
                "type": "library_updated"
            })
        );
        broadcast_sse_raw(&self.state, msg);
    }

    pub fn close(&self) {
        println!("[Diagnostic:Stage 3] Rust SettingsWindow::close requested");
        self.is_open.store(false, Ordering::Relaxed);
        self.state.stream_tickets.clear_all();
        self.state
            .camera_coordinator
            .stop_preview(Some("settings_window_closed"));
        let mut proc_guard = self.child_process.lock().unwrap();
        if let Some(mut child) = proc_guard.take() {
            let _ = child.kill();
        }
    }

    /// Shutdown hook for full application exit: cooperatively cancels any active export worker
    /// and waits within a bounded timeout for Media Foundation handles to close before sweeping stale staging files.
    /// Returns `true` if export workers completed cleanly (safe to sweep), `false` if stalled (staging preserved).
    pub fn shutdown(&self) -> bool {
        self.close();
        let clean = self
            .state
            .export_coordinator
            .shutdown_and_wait(Duration::from_secs(5));
        if clean {
            let _ = self.cleanup_stale_partial_exports();
        } else {
            screenrec_core::log_warn(
                "SettingsWindow",
                "Export worker did not finish within shutdown timeout; preserving staging files for next-startup recovery",
            );
        }
        clean
    }

    /// Issue a read-only stream ticket with a custom TTL (used for route-level expiry testing).
    pub fn issue_timed_stream_ticket(&self, recording_id: &str, ttl: Duration) -> String {
        self.state
            .stream_tickets
            .issue_with_ttl(recording_id, ttl)
            .expect("OS CSPRNG should succeed when issuing timed test ticket")
            .ticket
    }

    pub fn is_visible(&self) -> bool {
        self.is_open.load(Ordering::Relaxed)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn auth_token(&self) -> &str {
        &self.state.auth_token
    }
}

fn generate_session_token() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let pid = std::process::id() as u128;
    let mut qpc = 0i64;
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut qpc);
    }
    let mixed = now ^ (pid << 64) ^ ((qpc as u128) << 32) ^ 0x517cc1b727220a95_u128;
    format!("{:032x}", mixed)
}

pub fn edge_profile_dir() -> PathBuf {
    edge_profile_dir_from_env(
        std::env::var("LOCALAPPDATA").ok().as_deref(),
        std::env::var("USERPROFILE").ok().as_deref(),
    )
}

pub fn edge_profile_dir_from_env(local_app_data: Option<&str>, user_profile: Option<&str>) -> PathBuf {
    if let Some(local) = local_app_data.filter(|s| !s.is_empty()) {
        PathBuf::from(local).join("OpenScreenRec").join("edge-profile")
    } else if let Some(home) = user_profile.filter(|s| !s.is_empty()) {
        PathBuf::from(home).join(".openscreenrec").join("edge-profile")
    } else {
        PathBuf::from("edge-profile")
    }
}

pub fn build_edge_launch_args(url: &str, profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--app={}", url),
        "--window-size=920,800".to_string(),
        format!("--user-data-dir={}", profile_dir.display()),
    ]
}

fn find_edge_binary() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];

    for c in &candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("msedge.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }

    None
}

fn focus_settings_window() {
    let candidates = [
        "OpenScreenRec\0",
        "OpenScreenRec Settings\0",
        "OpenScreenRec Library\0",
    ];
    for title in &candidates {
        let wide: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
            if hwnd != 0 {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
                return;
            }
        }
    }
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

fn is_loopback_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    if lower == "127.0.0.1" || lower == "localhost" || lower == "[::1]" {
        return true;
    }
    if let Some(port) = lower.strip_prefix("127.0.0.1:") {
        return is_valid_port(port);
    }
    if let Some(port) = lower.strip_prefix("localhost:") {
        return is_valid_port(port);
    }
    if let Some(port) = lower.strip_prefix("[::1]:") {
        return is_valid_port(port);
    }
    false
}

fn is_loopback_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("http://") {
        is_loopback_host(rest)
    } else if let Some(rest) = lower.strip_prefix("https://") {
        is_loopback_host(rest)
    } else {
        false
    }
}

fn url_encode_query(input: &str) -> String {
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

enum StreamTargetError {
    BadRequest(&'static str),
    NotFound(&'static str),
}

fn resolve_recording_stream_target(output_dir: &Path, id: &str) -> Result<PathBuf, StreamTargetError> {
    if id.is_empty() || id != id.trim() {
        return Err(StreamTargetError::BadRequest("Missing or invalid recording id"));
    }
    if screenrec_core::library::sanitize_filename(id) != id {
        return Err(StreamTargetError::BadRequest("Invalid recording id characters"));
    }
    let lower = id.to_ascii_lowercase();
    if !lower.ends_with(".mp4") || lower.ends_with(".partial.mp4") {
        return Err(StreamTargetError::BadRequest("Invalid recording target"));
    }
    let path = screenrec_core::library::validate_confined_path(output_dir, id)
        .map_err(|_| StreamTargetError::BadRequest("Path traversal or invalid recording id"))?;
    if !path.exists() || !path.is_file() {
        return Err(StreamTargetError::NotFound("Recording not found"));
    }
    let canon_dir = output_dir
        .canonicalize()
        .map_err(|_| StreamTargetError::NotFound("Recording directory not found"))?;
    let canon_target = path
        .canonicalize()
        .map_err(|_| StreamTargetError::NotFound("Recording not found"))?;
    if !canon_target.starts_with(&canon_dir) || !canon_target.is_file() {
        return Err(StreamTargetError::BadRequest("Path traversal outside output directory"));
    }
    Ok(canon_target)
}

fn parse_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            if k == key {
                return Some(url_decode(v));
            }
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let mut result = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                result.push(b);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            result.push(b' ');
        } else {
            result.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&result).to_string()
}

fn show_ui_error_dialog(title: &str, message: &str) {
    #[cfg(not(test))]
    unsafe {
        if windows_sys::Win32::System::Console::GetConsoleWindow() != 0 {
            return;
        }
        let title_w: Vec<u16> = format!("{}\0", title).encode_utf16().collect();
        let body_w: Vec<u16> = format!("{}\0", message).encode_utf16().collect();
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            0,
            body_w.as_ptr(),
            title_w.as_ptr(),
            windows_sys::Win32::UI::WindowsAndMessaging::MB_OK
                | windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
    #[cfg(test)]
    let _ = (title, message);
}

fn find_ui_dist_dir() -> PathBuf {
    let candidates = [
        PathBuf::from("ui/dist"),
        PathBuf::from("../ui/dist"),
        PathBuf::from("../../ui/dist"),
    ];

    for c in &candidates {
        if c.exists() && c.join("index.html").exists() {
            return c.clone();
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let p1 = parent.join("ui/dist");
            if p1.join("index.html").exists() {
                return p1;
            }
            if let Some(gp) = parent.parent() {
                let p2 = gp.join("ui/dist");
                if p2.join("index.html").exists() {
                    return p2;
                }
            }
        }
    }

    PathBuf::from("ui/dist")
}

pub fn pick_folder_native() -> Option<PathBuf> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let dialog: windows::Win32::UI::Shell::IFileOpenDialog =
            windows::Win32::System::Com::CoCreateInstance(
                &windows::Win32::UI::Shell::FileOpenDialog,
                None,
                windows::Win32::System::Com::CLSCTX_ALL,
            ).ok()?;

        let options = dialog.GetOptions().unwrap_or(windows::Win32::UI::Shell::FILEOPENDIALOGOPTIONS(0));
        let _ = dialog.SetOptions(
            options
                | windows::Win32::UI::Shell::FOS_PICKFOLDERS
                | windows::Win32::UI::Shell::FOS_FORCEFILESYSTEM,
        );
        let _ = dialog.SetTitle(windows::core::w!("Select Recordings Directory"));

        if dialog.Show(windows::Win32::Foundation::HWND(std::ptr::null_mut())).is_ok() {
            let item = dialog.GetResult().ok()?;
            let psz_string = item.GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH).ok()?;
            let path_str = psz_string.to_string().ok()?;
            windows::Win32::System::Com::CoTaskMemFree(Some(psz_string.as_ptr() as *const _));
            Some(PathBuf::from(path_str))
        } else {
            None
        }
    }
}

fn validate_directory_write_access(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create directory: {}", e))?;
    }
    if !dir.is_dir() {
        return Err("Selected path is not a directory".to_string());
    }
    let test_file = dir.join(".openscreenrec_test_write");
    std::fs::write(&test_file, b"test").map_err(|e| format!("Directory is not writeable: {}", e))?;
    let _ = std::fs::remove_file(&test_file);
    Ok(())
}

fn broadcast_sse_raw_filtered(state: &ServerState, msg: String, trim_only: bool) {
    let mut clients = state.sse_clients.lock().unwrap();
    clients.retain(|sub| {
        if trim_only && !sub.allow_trim_events {
            return true;
        }
        match sub.tx.try_send(msg.clone()) {
            Ok(()) | Err(crossbeam_channel::TrySendError::Full(_)) => true,
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => false,
        }
    });
}

fn broadcast_sse_raw(state: &ServerState, msg: String) {
    broadcast_sse_raw_filtered(state, msg, false);
}

fn broadcast_sse_event(state: &ServerState, event_type: &str, payload: serde_json::Value) {
    let msg = format!(
        "data: {}\n\n",
        serde_json::json!({
            "type": event_type,
            "payload": payload
        })
    );
    broadcast_sse_raw_filtered(state, msg, event_type == "trim_progress");
}

fn write_stream_ticket_response(
    stream: &mut TcpStream,
    registry: &crate::stream::StreamTicketRegistry,
    recording_id: &str,
) {
    match registry.issue(recording_id) {
        Ok(issued) => {
            let stream_url = format!(
                "/api/recordings/stream?id={}&ticket={}",
                url_encode_query(recording_id),
                issued.ticket
            );
            send_json_response(
                stream,
                "200 OK",
                serde_json::json!({
                    "success": true,
                    "ticket": issued.ticket,
                    "stream_url": stream_url,
                    "expires_in_secs": issued.expires_in_secs,
                }),
                false,
            );
        }
        Err(err) => {
            eprintln!("[SettingsServer] Stream ticket generation failed: {}", err);
            send_json_response(
                stream,
                "500 Internal Server Error",
                serde_json::json!({
                    "success": false,
                    "error": "Failed to generate stream ticket",
                }),
                false,
            );
        }
    }
}

fn send_json_response(
    stream: &mut TcpStream,
    status_line: &str,
    value: serde_json::Value,
    allow_cors_wildcard: bool,
) {
    let json_bytes = serde_json::to_vec(&value).unwrap_or_default();
    let cors_hdr = if allow_cors_wildcard {
        "Access-Control-Allow-Origin: *\r\n".to_string()
    } else {
        "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n".to_string()
    };
    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{}Cache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nConnection: close\r\n\r\n",
        status_line,
        json_bytes.len(),
        cors_hdr
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(&json_bytes);
}

fn run_http_server(
    listener: TcpListener,
    state: Arc<ServerState>,
    is_open: Arc<AtomicBool>,
    child_process: Arc<Mutex<Option<Child>>>,
) {
    let dist_dir = find_ui_dist_dir();

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state_clone = Arc::clone(&state);
                let dist_clone = dist_dir.clone();
                let is_open_clone = Arc::clone(&is_open);
                let child_clone = Arc::clone(&child_process);

                thread::spawn(move || {
                    handle_connection(stream, state_clone, dist_clone, is_open_clone, child_clone);
                });
            }
            Err(_) => break,
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: Arc<ServerState>,
    dist_dir: PathBuf,
    is_open: Arc<AtomicBool>,
    child_process: Arc<Mutex<Option<Child>>>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() || line.is_empty() {
        return;
    }

    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let uri = parts[1];

    let mut headers = Vec::new();
    let mut content_length = 0usize;
    let mut host_header = None;
    let mut origin_header = None;
    let mut token_header = None;
    let mut sec_fetch_site = None;
    let mut range_header = None;
    let mut duplicate_security_header = false;

    loop {
        let mut header_line = String::new();
        if reader.read_line(&mut header_line).is_err() || header_line.trim().is_empty() {
            break;
        }
        let lower = header_line.to_lowercase();
        if lower.starts_with("content-length:") {
            if let Some(val) = lower.split(':').nth(1) {
                content_length = val.trim().parse().unwrap_or(0);
            }
        } else if lower.starts_with("host:") {
            if host_header.is_some() {
                duplicate_security_header = true;
            } else if let Some((_, val)) = header_line.split_once(':') {
                host_header = Some(val.trim().to_string());
            }
        } else if lower.starts_with("origin:") {
            if origin_header.is_some() {
                duplicate_security_header = true;
            } else if let Some((_, val)) = header_line.split_once(':') {
                origin_header = Some(val.trim().to_string());
            }
        } else if lower.starts_with("x-openscreenrec-token:") {
            if let Some((_, val)) = header_line.split_once(':') {
                token_header = Some(val.trim().to_string());
            }
        } else if lower.starts_with("sec-fetch-site:") {
            if sec_fetch_site.is_some() {
                duplicate_security_header = true;
            } else if let Some((_, val)) = header_line.split_once(':') {
                sec_fetch_site = Some(val.trim().to_string());
            }
        } else if lower.starts_with("range:") {
            if let Some((_, val)) = header_line.split_once(':') {
                range_header = Some(val.trim().to_string());
            }
        }
        headers.push(header_line);
    }

    let send_403 = |stream: &mut TcpStream, msg: &str| {
        let body_str = if method == "HEAD" { "" } else { msg };
        let response = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{}",
            msg.len(),
            body_str
        );
        let _ = stream.write_all(response.as_bytes());
    };

    if duplicate_security_header {
        send_403(&mut stream, "Forbidden Header");
        return;
    }

    // 1. Security Check: Validate Host header (allow strict loopback authorities only)
    if let Some(ref host) = host_header {
        if !is_loopback_host(host) {
            send_403(&mut stream, "Forbidden Host");
            return;
        }
    }

    // 2. Security Check: Validate Origin header (if present, must match strict loopback origin)
    if let Some(ref origin) = origin_header {
        if !is_loopback_origin(origin) {
            send_403(&mut stream, "Forbidden Origin");
            return;
        }
    }

    // 3. Security Check: Reject explicit cross-site fetches on API routes
    if uri.starts_with("/api/") {
        if let Some(ref sfs) = sec_fetch_site {
            if sfs.eq_ignore_ascii_case("cross-site") {
                send_403(&mut stream, "Cross-Site Forbidden");
                return;
            }
        }
    }

    const MAX_REQUEST_BODY_BYTES: usize = 16 * 1024 * 1024;
    if content_length > MAX_REQUEST_BODY_BYTES {
        let response = "HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
        return;
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        let _ = reader.read_exact(&mut body);
    }

    let (clean_path, query_str) = match uri.split_once('?') {
        Some((p, q)) => (p, q),
        None => (uri, ""),
    };

    // Helper to verify session token for state mutations
    let is_token_valid = || -> bool {
        if let Some(ref t) = token_header {
            if t == &state.auth_token {
                return true;
            }
        }
        if let Some(param_token) = parse_query_param(query_str, "token") {
            if param_token == state.auth_token {
                return true;
            }
        }
        // Also check if JSON body has authToken
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&body) {
            if let Some(token_field) = val.get("authToken").and_then(|t| t.as_str()) {
                if token_field == state.auth_token {
                    return true;
                }
            }
        }
        false
    };

    if clean_path == "/" || clean_path == "/index.html" {
        // Read index.html and inject __INITIAL_DATA__
        let index_path = dist_dir.join("index.html");
        if let Ok(mut html) = std::fs::read_to_string(&index_path) {
            let mut payload = { state.payload.read().unwrap().clone() };
            payload.auth_token = Some(state.auth_token.clone());
            payload.camera_status = Some(state.camera_coordinator.status());
            payload.recording_state = Some(state.export_coordinator.recording_state());
            let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
            let script_tag = format!(
                r#"<script>window.__INITIAL_DATA__ = {};</script>"#,
                payload_json
            );

            if let Some(pos) = html.find("</head>") {
                html.insert_str(pos, &script_tag);
            } else {
                html = format!("{}{}", script_tag, html);
            }

            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = stream.write_all(response.as_bytes());
        } else {
            let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes());
        }
    } else if clean_path.starts_with("/assets/") {
        let rel_path = clean_path.trim_start_matches('/');
        let file_path = dist_dir.join(rel_path);
        if let Ok(data) = std::fs::read(&file_path) {
            let mime = if clean_path.ends_with(".js") {
                "application/javascript; charset=utf-8"
            } else if clean_path.ends_with(".css") {
                "text/css; charset=utf-8"
            } else if clean_path.ends_with(".svg") {
                "image/svg+xml"
            } else if clean_path.ends_with(".png") {
                "image/png"
            } else {
                "application/octet-stream"
            };

            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: public, max-age=3600\r\nConnection: close\r\n\r\n",
                mime,
                data.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(&data);
        } else {
            let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes());
        }
    } else if clean_path == "/api/settings" && method == "GET" {
        let mut payload = { state.payload.read().unwrap().clone() };
        payload.auth_token = Some(state.auth_token.clone());
        payload.camera_status = Some(state.camera_coordinator.status());
        payload.recording_state = Some(state.export_coordinator.recording_state());
        let json_bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            json_bytes.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&json_bytes);
    } else if clean_path == "/api/webcams" && method == "GET" {
        // Non-streaming enumeration + selected device + live coordinator state
        let devices = state.camera_coordinator.enumerate_devices().unwrap_or_default();
        let camera_status = state.camera_coordinator.status();
        let recording_state = state.export_coordinator.recording_state();
        let webcam_cfg = { state.payload.read().unwrap().config.webcam.clone() };
        let selected_device_missing = webcam_cfg
            .device_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| !devices.iter().any(|d| d.id == id && d.is_available))
            .unwrap_or(false);

        send_json_response(
            &mut stream,
            "200 OK",
            serde_json::json!({
                "devices": devices,
                "selected_device_id": webcam_cfg.device_id,
                "selected_device_missing": selected_device_missing,
                "webcam_config": webcam_cfg,
                "camera_status": camera_status,
                "preview_metrics": state.camera_coordinator.preview_metrics(),
                "recording_state": recording_state,
            }),
            false,
        );
    } else if clean_path == "/api/webcams/preview/start" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize, Default)]
        struct PreviewStartReq {
            device_id: Option<String>,
            webcam_enabled: Option<bool>,
        }

        let req = serde_json::from_slice::<PreviewStartReq>(&body).unwrap_or_default();
        let saved_cfg = { state.payload.read().unwrap().config.webcam.clone() };
        let effective_enabled = req.webcam_enabled.unwrap_or(saved_cfg.enabled);
        let target_id = req.device_id.or(saved_cfg.device_id);
        let target_ref = target_id.as_deref().filter(|s| !s.is_empty());

        if !effective_enabled {
            send_json_response(
                &mut stream,
                "409 Conflict",
                serde_json::json!({
                    "success": false,
                    "error": "Webcam is currently disabled",
                    "status": state.camera_coordinator.status(),
                }),
                false,
            );
            return;
        }

        // Validate explicit device_id against actual enumerated cameras before starting session
        if let Some(req_id) = target_ref {
            let devices = state.camera_coordinator.enumerate_devices().unwrap_or_default();
            if !devices.iter().any(|d| d.id == req_id) {
                send_json_response(
                    &mut stream,
                    "400 Bad Request",
                    serde_json::json!({
                        "success": false,
                        "error": format!("Selected camera device '{}' was not found", req_id),
                        "status": state.camera_coordinator.status(),
                    }),
                    false,
                );
                return;
            }
        }

        match state.camera_coordinator.start_preview(effective_enabled, target_ref) {
            Ok(status) => {
                send_json_response(
                    &mut stream,
                    "200 OK",
                    serde_json::json!({
                        "success": true,
                        "status": status,
                    }),
                    false,
                );
            }
            Err(err) => {
                let status = state.camera_coordinator.status();
                let code = match status.state {
                    CameraCoordinatorState::PermissionDenied => "403 Forbidden",
                    CameraCoordinatorState::RecordingStarting
                    | CameraCoordinatorState::RecordingActive => "409 Conflict",
                    CameraCoordinatorState::DeviceUnavailable => "503 Service Unavailable",
                    _ => "400 Bad Request",
                };
                send_json_response(
                    &mut stream,
                    code,
                    serde_json::json!({
                        "success": false,
                        "error": err.to_string(),
                        "status": status,
                    }),
                    false,
                );
            }
        }
    } else if clean_path == "/api/webcams/preview/stop" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        let status = state
            .camera_coordinator
            .stop_preview(Some("user_stopped_preview"));
        send_json_response(
            &mut stream,
            "200 OK",
            serde_json::json!({
                "success": true,
                "status": status,
            }),
            false,
        );
    } else if clean_path == "/api/webcams/preview" && method == "GET" {
        // Strict session authorization + no-store + no wildcard CORS to prevent leaking camera frames
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        // Optional selected device verification if query provides device_id
        if let Some(req_id) = parse_query_param(query_str, "device_id").filter(|s| !s.is_empty()) {
            let cam_status = state.camera_coordinator.status();
            if cam_status.active_device_id.as_deref() != Some(req_id.as_str()) {
                send_json_response(
                    &mut stream,
                    "409 Conflict",
                    serde_json::json!({
                        "success": false,
                        "error": "Active preview device does not match requested device_id",
                        "status": cam_status,
                    }),
                    false,
                );
                return;
            }
        }

        match state.camera_coordinator.latest_preview_png() {
            Ok(png_bytes) => {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nExpires: 0\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                    png_bytes.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&png_bytes);
            }
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("Waiting for first webcam preview frame") {
                    let response = "HTTP/1.1 204 No Content\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(response.as_bytes());
                } else {
                    send_json_response(
                        &mut stream,
                        "409 Conflict",
                        serde_json::json!({
                            "success": false,
                            "error": msg,
                            "status": state.camera_coordinator.status(),
                        }),
                        false,
                    );
                }
            }
        }
    } else if clean_path == "/api/encoders" && method == "GET" {
        let encoders = screenrec_encoder::enumerate_h264_encoders().unwrap_or_default();
        let json_bytes = serde_json::to_vec(&serde_json::json!({ "encoders": encoders })).unwrap_or_default();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            json_bytes.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&json_bytes);
    } else if clean_path == "/api/events" && method == "GET" {
        // SSE stream with bounded subscriber queue and session-authenticated trim hydration.
        // Register the subscriber channel BEFORE flushing response headers so no immediate
        // client action following header receipt can race ahead of registration.
        let allow_trim_events = is_token_valid();
        let (tx, rx) = crossbeam_channel::bounded(SSE_CLIENT_QUEUE_CAPACITY);
        if allow_trim_events {
            let latest_trim = state.export_coordinator.current_or_latest_status();
            if latest_trim.state != ExportJobState::Idle {
                let init_msg = format!(
                    "data: {}\n\n",
                    serde_json::json!({
                        "type": "trim_progress",
                        "payload": latest_trim,
                    })
                );
                let _ = tx.try_send(init_msg);
            }
        }
        {
            let mut clients = state.sse_clients.lock().unwrap();
            clients.retain(|sub| !sub.tx.is_full());
            while clients.len() >= MAX_SSE_CLIENTS {
                clients.remove(0);
            }
            clients.push(SseSubscriber {
                tx,
                allow_trim_events,
            });
        }

        let initial_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store, no-cache\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: keep-alive\r\n\r\n";
        if stream.write_all(initial_header.as_bytes()).is_err() {
            return;
        }

        loop {
            match rx.recv_timeout(Duration::from_secs(15)) {
                Ok(msg) => {
                    if stream.write_all(msg.as_bytes()).is_err() {
                        break;
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    if stream.write_all(b": ping\n\n").is_err() {
                        break;
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
        }
    } else if clean_path == "/api/close" && method == "POST" {
        println!("[Diagnostic] Backend received /api/close from Settings UI");
        is_open.store(false, Ordering::Relaxed);
        state.stream_tickets.clear_all();
        state
            .camera_coordinator
            .stop_preview(Some("settings_window_closed"));
        let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
        let _ = state.export_coordinator.cleanup_stale_staging_in_dir(&output_dir);
        let mut proc_guard = child_process.lock().unwrap();
        if let Some(mut child) = proc_guard.take() {
            let _ = child.kill();
        }
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\nOK";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/select_folder" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        let picked = pick_folder_native();
        let json = if let Some(path) = picked {
            match validate_directory_write_access(&path) {
                Ok(()) => serde_json::json!({
                    "success": true,
                    "path": path.to_string_lossy().to_string(),
                }),
                Err(err) => serde_json::json!({
                    "success": false,
                    "error": err,
                }),
            }
        } else {
            serde_json::json!({
                "success": false,
                "cancelled": true,
            })
        };

        let json_bytes = serde_json::to_vec(&json).unwrap_or_default();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            json_bytes.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&json_bytes);
    } else if clean_path == "/api/save_config" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum SaveReq {
            Wrapped {
                config: AppConfig,
                #[serde(default)]
                confirm_unavailable_webcam: bool,
            },
            Direct(AppConfig),
        }

        match serde_json::from_slice::<SaveReq>(&body) {
            Ok(req) => {
                let (new_config, confirm_unavailable) = match req {
                    SaveReq::Wrapped {
                        config,
                        confirm_unavailable_webcam,
                    } => (config, confirm_unavailable_webcam),
                    SaveReq::Direct(cfg) => (cfg, false),
                };

                let prev_webcam_id = {
                    state
                        .payload
                        .read()
                        .unwrap()
                        .config
                        .webcam
                        .device_id
                        .clone()
                };

                let mut warnings: Vec<String> = Vec::new();
                if let Some(ref cam_id) = new_config.webcam.device_id {
                    if !cam_id.is_empty() {
                        let devices = state.camera_coordinator.enumerate_devices().unwrap_or_default();
                        let matched = devices.iter().find(|d| d.id == *cam_id);
                        let is_valid_available = matched.map(|d| d.is_available).unwrap_or(false);
                        if !is_valid_available {
                            let is_unchanged_pref = prev_webcam_id.as_deref() == Some(cam_id.as_str());
                            if new_config.webcam.enabled && !is_unchanged_pref && !confirm_unavailable {
                                send_json_response(
                                    &mut stream,
                                    "400 Bad Request",
                                    serde_json::json!({
                                        "success": false,
                                        "code": "INVALID_WEBCAM_DEVICE",
                                        "error": format!(
                                            "Selected webcam '{}' is unavailable or not connected. Acknowledge warning or choose an available device.",
                                            cam_id
                                        ),
                                    }),
                                    true,
                                );
                                return;
                            }
                            warnings.push(format!(
                                "Saved webcam '{}' is currently unavailable or disconnected; preference preserved.",
                                matched.map(|d| d.name.as_str()).unwrap_or(cam_id.as_str())
                            ));
                        }
                    }
                }

                println!("[SettingsServer] Persisting updated configuration...");
                if let Err(e) = new_config.save() {
                    eprintln!("[SettingsServer] Warning: failed to save config to disk: {:?}", e);
                }

                if !new_config.webcam.enabled {
                    state
                        .camera_coordinator
                        .stop_preview(Some("webcam_disabled"));
                }

                // Update payload cache
                {
                    let mut w = state.payload.write().unwrap();
                    w.config = new_config.clone();
                }

                // Notify callback
                {
                    let guard = state.on_config_changed.lock().unwrap();
                    if let Some(ref cb) = *guard {
                        cb(new_config.clone());
                    }
                }

                // Broadcast SSE event
                broadcast_sse_event(&state, "config_updated", serde_json::json!(new_config));

                let resp_json = serde_json::json!({
                    "success": true,
                    "config": new_config,
                    "warnings": warnings,
                });
                let resp_bytes = serde_json::to_vec(&resp_json).unwrap_or_default();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
                    resp_bytes.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&resp_bytes);
            }
            Err(e) => {
                eprintln!("[SettingsServer] Invalid JSON in save_config: {:?}", e);
                let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
            }
        }
    } else if clean_path == "/api/reset_config" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        let default_config = AppConfig::default();
        let _ = default_config.save();
        state
            .camera_coordinator
            .stop_preview(Some("config_reset"));

        {
            let mut w = state.payload.write().unwrap();
            w.config = default_config.clone();
        }

        {
            let guard = state.on_config_changed.lock().unwrap();
            if let Some(ref cb) = *guard {
                cb(default_config.clone());
            }
        }

        broadcast_sse_event(&state, "config_updated", serde_json::json!(default_config));

        let resp_json = serde_json::json!({ "success": true, "config": default_config });
        let resp_bytes = serde_json::to_vec(&resp_json).unwrap_or_default();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            resp_bytes.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&resp_bytes);
    } else if clean_path == "/api/recordings" && method == "GET" {
        let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
        let items = screenrec_core::scan_recordings(&output_dir).unwrap_or_default();
        let json_bytes = serde_json::to_vec(&items).unwrap_or_default();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            json_bytes.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&json_bytes);
    } else if clean_path == "/api/recordings/thumbnail" && method == "GET" {
        let id = parse_query_param(query_str, "id").unwrap_or_default();
        let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
        if let Ok(path) = screenrec_core::library::validate_confined_path(&output_dir, &id) {
            if path.exists() {
                let meta = screenrec_core::parse_mp4_metadata(&path).ok();
                if let Ok((data, mime)) = crate::thumbnail::get_or_generate_thumbnail(&path, meta.as_ref()) {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: public, max-age=86400\r\nConnection: close\r\n\r\n",
                        mime,
                        data.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.write_all(&data);
                    return;
                }
            }
        }
        let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/recordings/stream_ticket" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize)]
        struct TicketReq {
            id: String,
        }
        let Ok(req) = serde_json::from_slice::<TicketReq>(&body) else {
            send_json_response(
                &mut stream,
                "400 Bad Request",
                serde_json::json!({ "success": false, "error": "Invalid JSON payload" }),
                false,
            );
            return;
        };

        let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
        match resolve_recording_stream_target(&output_dir, &req.id) {
            Ok(_) => write_stream_ticket_response(&mut stream, &state.stream_tickets, &req.id),
            Err(StreamTargetError::BadRequest(msg)) => {
                send_json_response(
                    &mut stream,
                    "400 Bad Request",
                    serde_json::json!({ "success": false, "error": msg }),
                    false,
                );
            }
            Err(StreamTargetError::NotFound(msg)) => {
                send_json_response(
                    &mut stream,
                    "404 Not Found",
                    serde_json::json!({ "success": false, "error": msg }),
                    false,
                );
            }
        }
    } else if clean_path == "/api/recordings/stream" && (method == "GET" || method == "HEAD") {
        let is_head = method == "HEAD";
        let id = parse_query_param(query_str, "id").unwrap_or_default();
        let ticket = parse_query_param(query_str, "ticket").unwrap_or_default();

        if state.stream_tickets.authorize(&ticket, &id).is_err() {
            let body_bytes = if is_head { "" } else { "Unauthorized Stream Ticket" };
            let response = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 26\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{}",
                body_bytes
            );
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
        let path = match resolve_recording_stream_target(&output_dir, &id) {
            Ok(p) => p,
            Err(StreamTargetError::BadRequest(_)) => {
                state.stream_tickets.invalidate_for_recording(&id);
                let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
                return;
            }
            Err(StreamTargetError::NotFound(_)) => {
                state.stream_tickets.invalidate_for_recording(&id);
                let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
                return;
            }
        };

        let Ok(mut file) = std::fs::File::open(&path) else {
            state.stream_tickets.invalidate_for_recording(&id);
            let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes());
            return;
        };
        let Ok(meta) = file.metadata() else {
            let response = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes());
            return;
        };

        let _ = crate::stream::write_mp4_stream_response(
            &mut stream,
            &mut file,
            meta.len(),
            range_header.as_deref(),
            is_head,
        );
    } else if clean_path == "/api/recordings/play" && method == "POST" {
        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
            if let Ok(path) = screenrec_core::library::validate_confined_path(&output_dir, &req.id) {
                if path.exists() {
                    let abs_path = path.canonicalize().unwrap_or(path);
                    let _ = Command::new("rundll32")
                        .arg("url.dll,FileProtocolHandler")
                        .arg(&abs_path)
                        .spawn();
                    let json = serde_json::json!({ "success": true });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/recordings/reveal" && method == "POST" {
        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
            if let Ok(path) = screenrec_core::library::validate_confined_path(&output_dir, &req.id) {
                if path.exists() {
                    let abs_path = path.canonicalize().unwrap_or(path);
                    let select_arg = format!("/select,\"{}\"", abs_path.display());
                    let _ = Command::new("explorer.exe")
                        .arg(select_arg)
                        .spawn();
                    let json = serde_json::json!({ "success": true });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/recordings/trim" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        let Ok(raw_val) = serde_json::from_slice::<serde_json::Value>(&body) else {
            send_json_response(
                &mut stream,
                "400 Bad Request",
                serde_json::json!({ "success": false, "code": "INVALID_JSON", "error": "Invalid JSON payload" }),
                false,
            );
            return;
        };

        // Explicitly reject any client-supplied filesystem paths or directory overrides.
        if let Some(obj) = raw_val.as_object() {
            for forbidden_key in [
                "path",
                "source_path",
                "output_path",
                "staging_path",
                "output_dir",
                "output_directory",
            ] {
                if obj.contains_key(forbidden_key) {
                    send_json_response(
                        &mut stream,
                        "400 Bad Request",
                        serde_json::json!({
                            "success": false,
                            "code": "FORBIDDEN_PATH_FIELD",
                            "error": "Client-supplied filesystem paths are not permitted"
                        }),
                        false,
                    );
                    return;
                }
            }
        }

        #[derive(Deserialize)]
        struct TrimStartPayload {
            id: String,
            start_ms: Option<u64>,
            end_ms: Option<u64>,
            start_100ns: Option<i64>,
            end_100ns: Option<i64>,
            output_name: Option<String>,
            hardware_preference: Option<String>,
        }

        let Ok(req) = serde_json::from_value::<TrimStartPayload>(raw_val) else {
            send_json_response(
                &mut stream,
                "400 Bad Request",
                serde_json::json!({ "success": false, "code": "INVALID_REQUEST", "error": "Missing or invalid trim request fields" }),
                false,
            );
            return;
        };

        let hw_pref = match req.hardware_preference.as_deref() {
            None => HardwarePreference::Auto,
            Some("auto") | Some("Auto") => HardwarePreference::Auto,
            Some("hardware") | Some("Hardware") => HardwarePreference::Hardware,
            Some("software") | Some("Software") => HardwarePreference::Software,
            Some(_) => {
                send_json_response(
                    &mut stream,
                    "400 Bad Request",
                    serde_json::json!({
                        "success": false,
                        "code": "INVALID_HARDWARE_PREFERENCE",
                        "error": "Invalid hardware_preference value"
                    }),
                    false,
                );
                return;
            }
        };

        let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
        let start_req = StartExportRequest {
            output_dir,
            source_id: req.id,
            start_ms: req.start_ms,
            end_ms: req.end_ms,
            start_100ns: req.start_100ns,
            end_100ns: req.end_100ns,
            output_name: req.output_name,
            hardware_preference: hw_pref,
        };

        match state.export_coordinator.start_export(start_req) {
            Ok(job) => {
                let job_id = job.job_id.clone();
                send_json_response(
                    &mut stream,
                    "202 Accepted",
                    serde_json::json!({
                        "success": true,
                        "job_id": job_id,
                        "job": job,
                    }),
                    false,
                );
            }
            Err(StartExportError::BadRequest { code, message }) => {
                send_json_response(
                    &mut stream,
                    "400 Bad Request",
                    serde_json::json!({ "success": false, "code": code, "error": message }),
                    false,
                );
            }
            Err(StartExportError::NotFound { code, message }) => {
                send_json_response(
                    &mut stream,
                    "404 Not Found",
                    serde_json::json!({ "success": false, "code": code, "error": message }),
                    false,
                );
            }
            Err(StartExportError::Conflict { code, message }) => {
                send_json_response(
                    &mut stream,
                    "409 Conflict",
                    serde_json::json!({ "success": false, "code": code, "error": message }),
                    false,
                );
            }
            Err(StartExportError::Internal { code, message }) => {
                send_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    serde_json::json!({ "success": false, "code": code, "error": message }),
                    false,
                );
            }
        }
    } else if clean_path == "/api/recordings/trim/cancel" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize, Default)]
        struct CancelPayload {
            job_id: Option<String>,
        }
        let req = if body.is_empty() {
            CancelPayload::default()
        } else if let Ok(parsed) = serde_json::from_slice::<CancelPayload>(&body) {
            parsed
        } else {
            send_json_response(
                &mut stream,
                "400 Bad Request",
                serde_json::json!({ "success": false, "code": "INVALID_JSON", "error": "Invalid JSON payload" }),
                false,
            );
            return;
        };

        match state
            .export_coordinator
            .cancel_export(req.job_id.as_deref())
        {
            Ok(job) => {
                let status_line = if job.is_active {
                    "202 Accepted"
                } else {
                    "200 OK"
                };
                send_json_response(
                    &mut stream,
                    status_line,
                    serde_json::json!({
                        "success": true,
                        "job_id": job.job_id.clone(),
                        "job": job,
                    }),
                    false,
                );
            }
            Err(CancelExportError::NotFound(msg)) => {
                send_json_response(
                    &mut stream,
                    "404 Not Found",
                    serde_json::json!({ "success": false, "code": "JOB_NOT_FOUND", "error": msg }),
                    false,
                );
            }
            Err(CancelExportError::NotActive(job)) => {
                send_json_response(
                    &mut stream,
                    "409 Conflict",
                    serde_json::json!({
                        "success": false,
                        "code": "JOB_NOT_ACTIVE",
                        "error": "Export job is already in a terminal state",
                        "job": job,
                    }),
                    false,
                );
            }
        }
    } else if clean_path == "/api/recordings/trim/status" && method == "GET" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        if let Some(job_id) = parse_query_param(query_str, "job_id").filter(|s| !s.is_empty()) {
            match state.export_coordinator.status_for_job(&job_id) {
                Some(job) => {
                    send_json_response(
                        &mut stream,
                        "200 OK",
                        serde_json::json!({ "success": true, "job": job }),
                        false,
                    );
                }
                None => {
                    send_json_response(
                        &mut stream,
                        "404 Not Found",
                        serde_json::json!({
                            "success": false,
                            "code": "JOB_NOT_FOUND",
                            "error": "Export job not found"
                        }),
                        false,
                    );
                }
            }
        } else {
            let job = state.export_coordinator.current_or_latest_status();
            send_json_response(
                &mut stream,
                "200 OK",
                serde_json::json!({ "success": true, "job": job }),
                false,
            );
        }
    } else if clean_path == "/api/recordings/rename" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize)]
        struct RenamePayload {
            id: String,
            new_name: String,
        }
        if let Ok(req) = serde_json::from_slice::<RenamePayload>(&body) {
            let _mutation_guard = match state.export_coordinator.begin_source_mutation(&req.id) {
                Ok(g) => g,
                Err(msg) => {
                    send_json_response(
                        &mut stream,
                        "409 Conflict",
                        serde_json::json!({
                            "success": false,
                            "code": "SOURCE_LOCKED_BY_EXPORT",
                            "error": msg
                        }),
                        false,
                    );
                    return;
                }
            };
            let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
            match screenrec_core::rename_recording(&output_dir, &req.id, &req.new_name) {
                Ok(item) => {
                    crate::thumbnail::invalidate_thumbnail(&req.id);
                    state.stream_tickets.invalidate_for_recording(&req.id);
                    broadcast_sse_raw(&state, format!("data: {}\n\n", serde_json::json!({ "type": "library_updated" })));

                    let json = serde_json::json!({ "success": true, "item": item });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                Err(e) => {
                    let json = serde_json::json!({ "success": false, "error": e.to_string() });
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/recordings/delete" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let _mutation_guard = match state.export_coordinator.begin_source_mutation(&req.id) {
                Ok(g) => g,
                Err(msg) => {
                    send_json_response(
                        &mut stream,
                        "409 Conflict",
                        serde_json::json!({
                            "success": false,
                            "code": "SOURCE_LOCKED_BY_EXPORT",
                            "error": msg
                        }),
                        false,
                    );
                    return;
                }
            };
            let output_dir = { state.payload.read().unwrap().config.output_directory.clone() };
            match screenrec_core::delete_recording(&output_dir, &req.id) {
                Ok(()) => {
                    crate::thumbnail::invalidate_thumbnail(&req.id);
                    state.stream_tickets.invalidate_for_recording(&req.id);
                    broadcast_sse_raw(&state, format!("data: {}\n\n", serde_json::json!({ "type": "library_updated" })));

                    let json = serde_json::json!({ "success": true });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                Err(e) => {
                    let json = serde_json::json!({ "success": false, "error": e.to_string() });
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/screenshots" && method == "GET" {
        let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
        let items = screenrec_core::scan_screenshots(&screenshots_dir).unwrap_or_default();
        let json_bytes = serde_json::to_vec(&items).unwrap_or_default();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            json_bytes.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(&json_bytes);
    } else if clean_path == "/api/screenshots/image" && method == "GET" {
        let id = parse_query_param(query_str, "id").unwrap_or_default();
        let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
        if let Ok(path) = screenrec_core::library::validate_confined_path(&screenshots_dir, &id) {
            if path.exists() {
                if let Ok(data) = std::fs::read(&path) {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: public, max-age=86400\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.write_all(&data);
                    return;
                }
            }
        }
        let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/screenshots/open" && method == "POST" {
        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
            if let Ok(path) = screenrec_core::library::validate_confined_path(&screenshots_dir, &req.id) {
                if path.exists() {
                    let abs_path = path.canonicalize().unwrap_or(path);
                    let _ = Command::new("rundll32")
                        .arg("url.dll,FileProtocolHandler")
                        .arg(&abs_path)
                        .spawn();
                    let json = serde_json::json!({ "success": true });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/screenshots/reveal" && method == "POST" {
        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
            if let Ok(path) = screenrec_core::library::validate_confined_path(&screenshots_dir, &req.id) {
                if path.exists() {
                    let abs_path = path.canonicalize().unwrap_or(path);
                    let select_arg = format!("/select,\"{}\"", abs_path.display());
                    let _ = Command::new("explorer.exe")
                        .arg(select_arg)
                        .spawn();
                    let json = serde_json::json!({ "success": true });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/screenshots/copy" && method == "POST" {
        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
            if let Ok(path) = screenrec_core::library::validate_confined_path(&screenshots_dir, &req.id) {
                if path.exists() {
                    match crate::thumbnail::copy_image_file_to_clipboard(&path) {
                        Ok(()) => {
                            let json = serde_json::json!({ "success": true });
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                                json.to_string().len(),
                                json
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        Err(e) => {
                            let json = serde_json::json!({ "success": false, "error": e.to_string() });
                            let resp = format!(
                                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                                json.to_string().len(),
                                json
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                    }
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/screenshots/rename" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize)]
        struct RenamePayload {
            id: String,
            new_name: String,
        }
        if let Ok(req) = serde_json::from_slice::<RenamePayload>(&body) {
            let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
            match screenrec_core::rename_screenshot(&screenshots_dir, &req.id, &req.new_name) {
                Ok(item) => {
                    broadcast_sse_raw(&state, format!("data: {}\n\n", serde_json::json!({ "type": "library_updated" })));

                    let json = serde_json::json!({ "success": true, "item": item });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                Err(e) => {
                    let json = serde_json::json!({ "success": false, "error": e.to_string() });
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else if clean_path == "/api/screenshots/delete" && method == "POST" {
        if !is_token_valid() {
            let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 19\r\nConnection: close\r\n\r\nUnauthorized Token";
            let _ = stream.write_all(response.as_bytes());
            return;
        }

        #[derive(Deserialize)]
        struct IdPayload {
            id: String,
        }
        if let Ok(req) = serde_json::from_slice::<IdPayload>(&body) {
            let screenshots_dir = { state.payload.read().unwrap().config.screenshots_directory() };
            match screenrec_core::delete_screenshot(&screenshots_dir, &req.id) {
                Ok(()) => {
                    broadcast_sse_raw(&state, format!("data: {}\n\n", serde_json::json!({ "type": "library_updated" })));

                    let json = serde_json::json!({ "success": true });
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                Err(e) => {
                    let json = serde_json::json!({ "success": false, "error": e.to_string() });
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                        json.to_string().len(),
                        json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        }
        let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    } else {
        let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stream_ticket_endpoint_returns_500_on_csprng_failure() {
        fn failing_rng(_buf: &mut [u8]) -> Result<(), i32> {
            Err(-1073741823)
        }

        let temp_dir = std::env::temp_dir().join(format!(
            "openscreenrec_csprng_fail_route_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let clip_path = temp_dir.join("clip_a.mp4");
        std::fs::write(&clip_path, b"DUMMY_MP4_BYTES").unwrap();

        let settings = SettingsWindow::new_with_coordinator_and_rng(
            CameraSessionCoordinator::new(),
            failing_rng,
        );
        let mut cfg = AppConfig::default();
        cfg.output_directory = temp_dir.clone();
        settings.update_config_snapshot(&cfg);

        let body = serde_json::json!({ "id": "clip_a.mp4" }).to_string();
        let req = format!(
            "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            settings.auth_token(),
            body.len(),
            body
        );

        let mut client = TcpStream::connect(format!("127.0.0.1:{}", settings.port())).unwrap();
        client.write_all(req.as_bytes()).unwrap();
        let mut raw = Vec::new();
        client.read_to_end(&mut raw).unwrap();

        let text = String::from_utf8_lossy(&raw);
        assert!(text.starts_with("HTTP/1.1 500 Internal Server Error"), "resp={}", text);
        assert!(!text.contains("Access-Control-Allow-Origin: *"));
        assert!(text.contains("Referrer-Policy: no-referrer"));
        assert!(text.contains("X-Content-Type-Options: nosniff"));
        assert!(text.contains("Failed to generate stream ticket"));
        assert_eq!(settings.state.stream_tickets.active_count(), 0);

        settings.close();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_edge_profile_dir_prefers_localappdata_and_builds_args() {
        let p = edge_profile_dir_from_env(
            Some(r"C:\Users\Alice\AppData\Local"),
            Some(r"C:\Users\Alice"),
        );
        assert_eq!(
            p,
            PathBuf::from(r"C:\Users\Alice\AppData\Local\OpenScreenRec\edge-profile")
        );

        let fallback = edge_profile_dir_from_env(None, Some(r"C:\Users\Alice"));
        assert_eq!(
            fallback,
            PathBuf::from(r"C:\Users\Alice\.openscreenrec\edge-profile")
        );

        let args = build_edge_launch_args("http://127.0.0.1:4321/?modal=settings", &p);
        assert_eq!(
            args,
            vec![
                "--app=http://127.0.0.1:4321/?modal=settings",
                "--window-size=920,800",
                r"--user-data-dir=C:\Users\Alice\AppData\Local\OpenScreenRec\edge-profile",
            ]
        );
    }

    #[test]
    fn test_edge_profile_dir_created_and_preserved_across_shutdown() {
        let base = std::env::temp_dir().join(format!("osr_edge_prof_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let profile = edge_profile_dir_from_env(Some(base.to_str().unwrap()), None);
        std::fs::create_dir_all(&profile).unwrap();
        let marker = profile.join("Preferences");
        std::fs::write(&marker, b"{}").unwrap();

        let settings = SettingsWindow::new_with_coordinator(CameraSessionCoordinator::new());
        assert!(settings.shutdown());
        assert!(profile.is_dir());
        assert!(marker.is_file());

        let _ = std::fs::remove_dir_all(&base);
    }
}
