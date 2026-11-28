use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use screenrec_core::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use windows::core::*;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};

#[inline]
unsafe fn current_thread_cpu_100ns() -> (u64, u64) {
    let mut c = FILETIME::default();
    let mut e = FILETIME::default();
    let mut k = FILETIME::default();
    let mut u = FILETIME::default();
    if GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u).is_ok() {
        let k_raw = ((k.dwHighDateTime as u64) << 32) | (k.dwLowDateTime as u64);
        let u_raw = ((u.dwHighDateTime as u64) << 32) | (u.dwLowDateTime as u64);
        (u_raw, k_raw)
    } else {
        (0, 0)
    }
}

#[inline]
pub fn query_qpc_100ns() -> i64 {
    let mut raw_qpc = 0i64;
    let mut qpc_freq = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut raw_qpc);
        let _ = QueryPerformanceFrequency(&mut qpc_freq);
    }
    if qpc_freq > 0 {
        ((raw_qpc as u128 * 10_000_000u128) / qpc_freq as u128) as i64
    } else {
        0
    }
}

/// Metadata describing a supported video format on a camera
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WebcamFormatInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub subtype_guid: String,
    pub subtype_name: String,
}

/// Information describing an enumerated physical camera device
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WebcamDeviceInfo {
    pub id: String,           // Symbolic link
    pub name: String,         // Friendly name
    pub is_default: bool,
    pub is_available: bool,
    pub formats: Vec<WebcamFormatInfo>,
}

/// Lifecycle state of the webcam capture session
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebcamState {
    Idle,
    Enumerating,
    Initializing,
    Capturing,
    DeviceUnavailable,
    PermissionDenied,
    Stopping,
    Stopped,
    Failed(String),
}

/// Single captured webcam frame in 32-bit BGRA format
#[derive(Debug, Clone)]
pub struct WebcamFrame {
    pub width: u32,
    pub height: u32,
    pub row_pitch: u32,
    /// 32-bit BGRA (RGB32) pixel buffer in top-down row order
    pub data: Arc<[u8]>,
    pub imf_pts_100ns: i64,
    pub qpc_receipt_100ns: i64,
    pub sequence_number: u64,
}

/// Performance and capture statistics for the webcam worker
#[derive(Debug, Clone, Default)]
pub struct WebcamStats {
    pub total_frames_captured: u64,
    pub frames_overwritten: u64,
    pub actual_fps: f64,
    pub average_interval_ms: f64,
    pub max_interval_ms: f64,
    pub thread_cpu_user_ms: f64,
    pub thread_cpu_kernel_ms: f64,
    pub read_sample_wall_ms_sum: f64,
    pub read_sample_cpu_ms_sum: f64,
    pub copy_2d_ms_sum: f64,
    pub arc_alloc_ms_sum: f64,
    pub last_error: Option<String>,
}

fn guid_to_subtype_name(guid: &GUID) -> String {
    let s = format!("{:?}", guid);
    let s_upper = s.to_uppercase();
    if s_upper.contains("32595559") {
        "YUY2".to_string()
    } else if s_upper.contains("3231564E") {
        "NV12".to_string()
    } else if s_upper.contains("47504A4D") {
        "MJPG".to_string()
    } else if s_upper.contains("00000016") {
        "RGB32".to_string()
    } else if s_upper.contains("00000015") {
        "RGB24".to_string()
    } else {
        s
    }
}

/// Enumerate all active video capture devices and their supported formats.
pub fn enumerate_webcams() -> AppResult<Vec<WebcamDeviceInfo>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)
            .map_err(|e| AppError::Display(format!("MFCreateAttributes failed: {:?}", e)))?;
        let attributes = attributes.ok_or_else(|| AppError::Display("Failed to create MF attributes".to_string()))?;

        attributes
            .SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
            .map_err(|e| AppError::Display(format!("SetGUID for video capture source type failed: {:?}", e)))?;

        let mut sources: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count: u32 = 0;
        let hr = MFEnumDeviceSources(&attributes, &mut sources, &mut count);
        if hr.is_err() || sources.is_null() || count == 0 {
            return Ok(Vec::new());
        }

        let mut devices = Vec::new();
        let slice = std::slice::from_raw_parts(sources, count as usize);

        for (idx, act_opt) in slice.iter().enumerate() {
            if let Some(act) = act_opt {
                let mut name_buf = [0u16; 256];
                let mut name_len = 0u32;
                let _ = act.GetString(
                    &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                    &mut name_buf,
                    Some(&mut name_len),
                );
                let friendly_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);

                let mut link_buf = [0u16; 512];
                let mut link_len = 0u32;
                let _ = act.GetString(
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                    &mut link_buf,
                    Some(&mut link_len),
                );
                let symbolic_link = String::from_utf16_lossy(&link_buf[..link_len as usize]);

                let mut formats = Vec::new();
                let mut is_available = true;

                // Test activation and inspect supported formats
                let source_res: Result<IMFMediaSource> = act.ActivateObject();
                match source_res {
                    Ok(source) => {
                        let mut reader_attr = None;
                        if MFCreateAttributes(&mut reader_attr, 2).is_ok() {
                            if let Some(attr) = reader_attr {
                                let _ = attr.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                                let _ = attr.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1);
                                if let Ok(reader) = MFCreateSourceReaderFromMediaSource(&source, Some(&attr)) {
                                    let mut type_idx = 0u32;
                                    while let Ok(native_type) = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, type_idx) {
                                        let frame_size = native_type.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                                        let width = (frame_size >> 32) as u32;
                                        let height = (frame_size & 0xFFFFFFFF) as u32;

                                        let frame_rate = native_type.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
                                        let num = (frame_rate >> 32) as u32;
                                        let den = (frame_rate & 0xFFFFFFFF) as u32;
                                        let fps = if den > 0 { num as f32 / den as f32 } else { 0.0 };

                                        let subtype_guid = native_type.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
                                        let subtype_name = guid_to_subtype_name(&subtype_guid);

                                        if width > 0 && height > 0 && fps > 0.0 {
                                            let fmt = WebcamFormatInfo {
                                                width,
                                                height,
                                                fps: (fps * 10.0).round() / 10.0,
                                                subtype_guid: format!("{:?}", subtype_guid),
                                                subtype_name,
                                            };
                                            if !formats.iter().any(|f: &WebcamFormatInfo| f.width == fmt.width && f.height == fmt.height && (f.fps - fmt.fps).abs() < 0.1 && f.subtype_name == fmt.subtype_name) {
                                                formats.push(fmt);
                                            }
                                        }
                                        type_idx += 1;
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        is_available = false;
                        let err_code = e.code().0 as u32;
                        if err_code == 0x80070005 {
                            eprintln!("[Webcam] Permission denied querying device '{}'", friendly_name);
                        } else {
                            eprintln!("[Webcam] Device '{}' unavailable: {:?}", friendly_name, e);
                        }
                    }
                }

                // Sort formats descending by resolution then FPS
                formats.sort_by(|a, b| {
                    (b.width * b.height).cmp(&(a.width * a.height))
                        .then_with(|| b.fps.partial_cmp(&a.fps).unwrap_or(std::cmp::Ordering::Equal))
                });

                devices.push(WebcamDeviceInfo {
                    id: symbolic_link,
                    name: friendly_name,
                    is_default: idx == 0,
                    is_available,
                    formats,
                });
            }
        }

        CoTaskMemFree(Some(sources as *const _));
        Ok(devices)
    }
}

struct SharedWebcamState {
    latest_frame: Option<Arc<WebcamFrame>>,
    state: WebcamState,
    stats: WebcamStats,
    active_width: u32,
    active_height: u32,
}

/// Non-blocking read-only handle for consuming the latest captured webcam frame
/// from an active `WebcamCaptureSession` without owning or blocking session teardown.
#[derive(Clone)]
pub struct WebcamReaderHandle {
    shared: Arc<RwLock<SharedWebcamState>>,
}

impl WebcamReaderHandle {
    #[cfg(test)]
    pub(crate) fn new_for_test(state: WebcamState, latest_frame: Option<Arc<WebcamFrame>>) -> Self {
        let (w, h) = latest_frame.as_ref().map(|f| (f.width, f.height)).unwrap_or((0, 0));
        Self {
            shared: Arc::new(RwLock::new(SharedWebcamState {
                latest_frame,
                state,
                stats: WebcamStats::default(),
                active_width: w,
                active_height: h,
            })),
        }
    }

    pub fn latest_frame(&self) -> Option<Arc<WebcamFrame>> {
        let guard = self.shared.read().ok()?;
        guard.latest_frame.clone()
    }

    pub fn state(&self) -> WebcamState {
        let guard = self.shared.read().unwrap();
        guard.state.clone()
    }

    pub fn stats(&self) -> WebcamStats {
        let guard = self.shared.read().unwrap();
        guard.stats.clone()
    }
}

/// Asynchronous webcam capture session managing background frame acquisition
pub struct WebcamCaptureSession {
    shared: Arc<RwLock<SharedWebcamState>>,
    is_running: Arc<AtomicBool>,
    worker_handle: Option<JoinHandle<()>>,
}

impl WebcamCaptureSession {
    pub fn reader_handle(&self) -> WebcamReaderHandle {
        WebcamReaderHandle {
            shared: Arc::clone(&self.shared),
        }
    }
    /// Start capturing from the specified camera device (or default if None)
    pub fn start(
        device_id: Option<String>,
        target_width: Option<u32>,
        target_height: Option<u32>,
        target_fps: Option<f32>,
    ) -> AppResult<Self> {
        let is_running = Arc::new(AtomicBool::new(true));
        let running_clone = is_running.clone();

        let shared = Arc::new(RwLock::new(SharedWebcamState {
            latest_frame: None,
            state: WebcamState::Initializing,
            stats: WebcamStats::default(),
            active_width: 0,
            active_height: 0,
        }));
        let shared_clone = shared.clone();

        let worker_handle = thread::Builder::new()
            .name("webcam-capture-worker".to_string())
            .spawn(move || {
                run_webcam_worker(shared_clone, running_clone, device_id, target_width, target_height, target_fps);
            })
            .map_err(|e| AppError::Display(format!("Failed to spawn webcam worker thread: {:?}", e)))?;

        Ok(Self {
            shared,
            is_running,
            worker_handle: Some(worker_handle),
        })
    }

    /// Retrieve the latest captured frame if available (non-blocking)
    pub fn latest_frame(&self) -> Option<Arc<WebcamFrame>> {
        let guard = self.shared.read().ok()?;
        guard.latest_frame.clone()
    }

    /// Get current state of the capture session
    pub fn state(&self) -> WebcamState {
        let guard = self.shared.read().unwrap();
        guard.state.clone()
    }

    /// Get performance statistics
    pub fn stats(&self) -> WebcamStats {
        let guard = self.shared.read().unwrap();
        guard.stats.clone()
    }

    /// Active resolution
    pub fn dimensions(&self) -> (u32, u32) {
        let guard = self.shared.read().unwrap();
        (guard.active_width, guard.active_height)
    }

    /// Stop capture session and wait for worker thread shutdown (bounded wait)
    pub fn stop(&mut self) -> WebcamStats {
        self.is_running.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = self.shared.write() {
            guard.state = WebcamState::Stopping;
        }

        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }

        let mut guard = self.shared.write().unwrap();
        guard.state = WebcamState::Stopped;
        guard.stats.clone()
    }
}

impl Drop for WebcamCaptureSession {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Helper function to find matching device activation object
fn find_camera_activate(device_id: Option<&str>) -> AppResult<Option<IMFActivate>> {
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)
            .map_err(|e| AppError::Display(format!("MFCreateAttributes failed: {:?}", e)))?;
        let attributes = attributes.unwrap();

        attributes
            .SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
            .map_err(|e| AppError::Display(format!("SetGUID failed: {:?}", e)))?;

        let mut sources: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count: u32 = 0;
        let hr = MFEnumDeviceSources(&attributes, &mut sources, &mut count);
        if hr.is_err() || sources.is_null() || count == 0 {
            return Ok(None);
        }

        let slice = std::slice::from_raw_parts(sources, count as usize);
        let mut chosen = None;

        for act_opt in slice {
            if let Some(act) = act_opt {
                if let Some(req_id) = device_id {
                    let mut link_buf = [0u16; 512];
                    let mut link_len = 0u32;
                    let _ = act.GetString(
                        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                        &mut link_buf,
                        Some(&mut link_len),
                    );
                    let link = String::from_utf16_lossy(&link_buf[..link_len as usize]);
                    if link == req_id {
                        chosen = Some(act.clone());
                        break;
                    }
                } else {
                    // Default to first
                    chosen = Some(act.clone());
                    break;
                }
            }
        }

        CoTaskMemFree(Some(sources as *const _));
        Ok(chosen)
    }
}

/// Main capture worker thread execution loop
fn run_webcam_worker(
    shared: Arc<RwLock<SharedWebcamState>>,
    is_running: Arc<AtomicBool>,
    device_id: Option<String>,
    target_width: Option<u32>,
    target_height: Option<u32>,
    _target_fps: Option<f32>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let activate = match find_camera_activate(device_id.as_deref()) {
            Ok(Some(act)) => act,
            Ok(None) => {
                if let Ok(mut g) = shared.write() {
                    g.state = WebcamState::DeviceUnavailable;
                    g.stats.last_error = Some("Selected camera device was not found".to_string());
                }
                let _ = CoUninitialize();
                return;
            }
            Err(e) => {
                if let Ok(mut g) = shared.write() {
                    g.state = WebcamState::Failed(format!("Error locating camera: {:?}", e));
                    g.stats.last_error = Some(format!("{:?}", e));
                }
                let _ = CoUninitialize();
                return;
            }
        };

        // Activate MediaSource
        let source: IMFMediaSource = match activate.ActivateObject() {
            Ok(src) => src,
            Err(e) => {
                let err_code = e.code().0 as u32;
                if let Ok(mut g) = shared.write() {
                    if err_code == 0x80070005 {
                        g.state = WebcamState::PermissionDenied;
                        g.stats.last_error = Some("Camera permission denied by Windows privacy settings".to_string());
                    } else if err_code == 0xC00D3704 || err_code == 0xC00D3EA3 {
                        g.state = WebcamState::DeviceUnavailable;
                        g.stats.last_error = Some("Camera is currently in exclusive use by another application".to_string());
                    } else {
                        g.state = WebcamState::Failed(format!("Failed to activate camera object: {:?}", e));
                        g.stats.last_error = Some(format!("{:?}", e));
                    }
                }
                let _ = CoUninitialize();
                return;
            }
        };

        // Create Source Reader with video processing enabled
        let mut reader_attr = None;
        let _ = MFCreateAttributes(&mut reader_attr, 2);
        let reader = if let Some(attr) = reader_attr {
            let _ = attr.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
            let _ = attr.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1);
            match MFCreateSourceReaderFromMediaSource(&source, Some(&attr)) {
                Ok(r) => r,
                Err(e) => {
                    if let Ok(mut g) = shared.write() {
                        g.state = WebcamState::Failed(format!("MFCreateSourceReader failed: {:?}", e));
                        g.stats.last_error = Some(format!("{:?}", e));
                    }
                    let _ = CoUninitialize();
                    return;
                }
            }
        } else {
            if let Ok(mut g) = shared.write() {
                g.state = WebcamState::Failed("Failed to create reader attributes".to_string());
            }
            let _ = CoUninitialize();
            return;
        };

        // Pick best matching native format if requested
        let stream_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut selected_frame_size: Option<u64> = None;
        if let (Some(req_w), Some(req_h)) = (target_width, target_height) {
            let mut type_idx = 0u32;
            let mut best_idx = None;
            let mut best_diff = u64::MAX;

            while let Ok(native_type) = reader.GetNativeMediaType(stream_idx, type_idx) {
                let frame_size = native_type.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                let w = (frame_size >> 32) as u32;
                let h = (frame_size & 0xFFFFFFFF) as u32;
                let diff = (w as i64 - req_w as i64).abs() as u64 + (h as i64 - req_h as i64).abs() as u64;
                if diff < best_diff {
                    best_diff = diff;
                    best_idx = Some(type_idx);
                    selected_frame_size = Some(frame_size);
                }
                type_idx += 1;
            }

            if let Some(idx) = best_idx {
                if let Ok(chosen_type) = reader.GetNativeMediaType(stream_idx, idx) {
                    let _ = reader.SetCurrentMediaType(stream_idx, None, &chosen_type);
                }
            }
        }

        // Configure reader output media type to RGB32 (32-bit B8G8R8A8 uncompressed)
        let out_type: IMFMediaType = match MFCreateMediaType() {
            Ok(mt) => mt,
            Err(e) => {
                if let Ok(mut g) = shared.write() {
                    g.state = WebcamState::Failed(format!("MFCreateMediaType failed: {:?}", e));
                }
                let _ = CoUninitialize();
                return;
            }
        };

        let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
        if let Some(fs) = selected_frame_size {
            let _ = out_type.SetUINT64(&MF_MT_FRAME_SIZE, fs);
        }
        if let Err(e) = reader.SetCurrentMediaType(stream_idx, None, &out_type) {
            if let Ok(mut g) = shared.write() {
                g.state = WebcamState::Failed(format!("Failed to set RGB32 output type: {:?}", e));
                g.stats.last_error = Some(format!("{:?}", e));
            }
            let _ = CoUninitialize();
            return;
        }

        // Query active dimensions
        let current_type = match reader.GetCurrentMediaType(stream_idx) {
            Ok(ct) => ct,
            Err(e) => {
                if let Ok(mut g) = shared.write() {
                    g.state = WebcamState::Failed(format!("GetCurrentMediaType failed: {:?}", e));
                }
                let _ = CoUninitialize();
                return;
            }
        };

        let frame_size = current_type.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
        let cam_w = (frame_size >> 32) as u32;
        let cam_h = (frame_size & 0xFFFFFFFF) as u32;

        if cam_w == 0 || cam_h == 0 {
            if let Ok(mut g) = shared.write() {
                g.state = WebcamState::Failed("Invalid camera dimensions (0x0)".to_string());
            }
            let _ = CoUninitialize();
            return;
        }

        let default_stride = current_type.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(cam_w * 4) as i32;

        // Preallocate staging buffer for normalized top-down RGB32 rows (cam_w * 4 bytes per row)
        let row_bytes = (cam_w * 4) as usize;
        let total_bytes = row_bytes * (cam_h as usize);
        let mut staging_buffer: Vec<u8> = vec![0u8; total_bytes];

        if let Ok(mut g) = shared.write() {
            g.active_width = cam_w;
            g.active_height = cam_h;
            g.state = WebcamState::Capturing;
        }

        println!("[Webcam] Capture worker active: {}x{} RGB32 (stride: {})", cam_w, cam_h, default_stride);

        let mut seq = 0u64;
        let mut last_receipt_qpc = 0i64;
        let mut total_interval_ms = 0.0;
        let mut frame_count = 0u64;
        let mut max_interval_ms = 0.0;
        let start_time = Instant::now();
        let (base_cpu_u, base_cpu_k) = current_thread_cpu_100ns();
        let mut read_sample_wall_ms_sum = 0.0f64;
        let mut read_sample_cpu_ms_sum = 0.0f64;
        let mut copy_2d_ms_sum = 0.0f64;
        let mut arc_alloc_ms_sum = 0.0f64;

        // Main frame acquisition loop
        while is_running.load(Ordering::Relaxed) {
            let mut actual_stream_index = 0u32;
            let mut stream_flags = 0u32;
            let mut imf_timestamp = 0i64;
            let mut sample: Option<IMFSample> = None;

            let (rs_u0, rs_k0) = current_thread_cpu_100ns();
            let rs_wall0 = Instant::now();
            let hr = reader.ReadSample(
                stream_idx,
                0,
                Some(&mut actual_stream_index),
                Some(&mut stream_flags),
                Some(&mut imf_timestamp),
                Some(&mut sample),
            );
            read_sample_wall_ms_sum += rs_wall0.elapsed().as_secs_f64() * 1000.0;
            let (rs_u1, rs_k1) = current_thread_cpu_100ns();
            read_sample_cpu_ms_sum +=
                (rs_u1.saturating_sub(rs_u0) + rs_k1.saturating_sub(rs_k0)) as f64 / 10_000.0;

            let qpc_receipt = query_qpc_100ns();

            if hr.is_err() {
                let err = hr.unwrap_err();
                let code = err.code().0 as u32;
                if code == 0xC00D3704 || code == 0xC00D3EA3 {
                    eprintln!("[Webcam] Device preempted / disconnected during capture");
                    if let Ok(mut g) = shared.write() {
                        g.state = WebcamState::DeviceUnavailable;
                        g.stats.last_error = Some("Device disconnected or preempted during active capture".to_string());
                    }
                    break;
                } else {
                    eprintln!("[Webcam] ReadSample error: {:?}", err);
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }

            if let Some(sample) = sample {
                let buffer = match sample.ConvertToContiguousBuffer() {
                    Ok(b) => b,
                    Err(_) => continue,
                };

                let mut copied = false;
                let copy_wall0 = Instant::now();

                // 1. Try IMF2DBuffer for accurate row pitch and orientation
                if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
                    let mut p_data: *mut u8 = std::ptr::null_mut();
                    let mut pitch: i32 = 0;
                    if buf2d.Lock2D(&mut p_data, &mut pitch).is_ok() && !p_data.is_null() {
                        let is_bottom_up = pitch < 0;
                        let abs_pitch = pitch.abs() as usize;

                        for y in 0..cam_h as usize {
                            let src_row = if is_bottom_up {
                                (cam_h as usize - 1 - y) * abs_pitch
                            } else {
                                y * abs_pitch
                            };
                            let dst_row = y * row_bytes;
                            std::ptr::copy_nonoverlapping(
                                p_data.add(src_row),
                                staging_buffer.as_mut_ptr().add(dst_row),
                                row_bytes,
                            );
                        }
                        let _ = buf2d.Unlock2D();
                        copied = true;
                    }
                }

                // 2. Fallback to 1D Lock if IMF2DBuffer is unavailable
                if !copied {
                    let mut p_data: *mut u8 = std::ptr::null_mut();
                    let mut max_len = 0u32;
                    let mut cur_len = 0u32;
                    if buffer.Lock(&mut p_data, Some(&mut max_len), Some(&mut cur_len)).is_ok() && !p_data.is_null() {
                        let is_bottom_up = default_stride < 0;
                        let abs_pitch = default_stride.abs() as usize;

                        for y in 0..cam_h as usize {
                            let src_row = if is_bottom_up {
                                (cam_h as usize - 1 - y) * abs_pitch
                            } else {
                                y * abs_pitch
                            };
                            let dst_row = y * row_bytes;
                            if src_row + row_bytes <= cur_len as usize {
                                std::ptr::copy_nonoverlapping(
                                    p_data.add(src_row),
                                    staging_buffer.as_mut_ptr().add(dst_row),
                                    row_bytes,
                                );
                            }
                        }
                        let _ = buffer.Unlock();
                        copied = true;
                    }
                }

                if copied {
                    copy_2d_ms_sum += copy_wall0.elapsed().as_secs_f64() * 1000.0;
                    seq += 1;
                    frame_count += 1;

                    // Calculate frame interval metrics
                    if last_receipt_qpc > 0 {
                        let interval_ms = (qpc_receipt - last_receipt_qpc) as f64 / 10_000.0;
                        total_interval_ms += interval_ms;
                        if interval_ms > max_interval_ms {
                            max_interval_ms = interval_ms;
                        }
                    }
                    last_receipt_qpc = qpc_receipt;

                    let arc_wall0 = Instant::now();
                    let pixel_arc: Arc<[u8]> = Arc::from(staging_buffer.as_slice());
                    arc_alloc_ms_sum += arc_wall0.elapsed().as_secs_f64() * 1000.0;

                    let frame = WebcamFrame {
                        width: cam_w,
                        height: cam_h,
                        row_pitch: row_bytes as u32,
                        data: pixel_arc,
                        imf_pts_100ns: imf_timestamp,
                        qpc_receipt_100ns: qpc_receipt,
                        sequence_number: seq,
                    };

                    let (cur_u, cur_k) = current_thread_cpu_100ns();

                    // Publish frame safely into shared container
                    if let Ok(mut g) = shared.write() {
                        if g.latest_frame.is_some() {
                            g.stats.frames_overwritten += 1;
                        }
                        g.latest_frame = Some(Arc::new(frame));
                        g.stats.total_frames_captured = frame_count;
                        let elapsed_sec = start_time.elapsed().as_secs_f64();
                        if elapsed_sec > 0.0 {
                            g.stats.actual_fps = frame_count as f64 / elapsed_sec;
                        }
                        if frame_count > 1 {
                            g.stats.average_interval_ms = total_interval_ms / (frame_count - 1) as f64;
                            g.stats.max_interval_ms = max_interval_ms;
                        }
                        g.stats.thread_cpu_user_ms = cur_u.saturating_sub(base_cpu_u) as f64 / 10_000.0;
                        g.stats.thread_cpu_kernel_ms = cur_k.saturating_sub(base_cpu_k) as f64 / 10_000.0;
                        g.stats.read_sample_wall_ms_sum = read_sample_wall_ms_sum;
                        g.stats.read_sample_cpu_ms_sum = read_sample_cpu_ms_sum;
                        g.stats.copy_2d_ms_sum = copy_2d_ms_sum;
                        g.stats.arc_alloc_ms_sum = arc_alloc_ms_sum;
                    }
                }
            }
        }

        // Clean shutdown
        let (end_u, end_k) = current_thread_cpu_100ns();
        if let Ok(mut g) = shared.write() {
            g.stats.thread_cpu_user_ms = end_u.saturating_sub(base_cpu_u) as f64 / 10_000.0;
            g.stats.thread_cpu_kernel_ms = end_k.saturating_sub(base_cpu_k) as f64 / 10_000.0;
            g.stats.read_sample_wall_ms_sum = read_sample_wall_ms_sum;
            g.stats.read_sample_cpu_ms_sum = read_sample_cpu_ms_sum;
            g.stats.copy_2d_ms_sum = copy_2d_ms_sum;
            g.stats.arc_alloc_ms_sum = arc_alloc_ms_sum;
            if g.state != WebcamState::DeviceUnavailable {
                g.state = WebcamState::Stopped;
            }
        }
        let _ = CoUninitialize();
    }
}

/// Capture a single fresh webcam frame as a snapshot (for live preview validation)
pub fn capture_webcam_snapshot(device_id: Option<&str>) -> AppResult<WebcamFrame> {
    let mut session = WebcamCaptureSession::start(device_id.map(|s| s.to_string()), None, None, None)?;
    let start = Instant::now();

    // Wait up to 2.5s for the first frame to arrive
    while start.elapsed() < Duration::from_millis(2500) {
        if let Some(frame) = session.latest_frame() {
            session.stop();
            return Ok((*frame).clone());
        }
        if session.state() == WebcamState::PermissionDenied {
            session.stop();
            return Err(AppError::Display("Camera permission denied by Windows privacy settings".to_string()));
        }
        if session.state() == WebcamState::DeviceUnavailable {
            session.stop();
            return Err(AppError::Display("Camera device is unavailable or in exclusive use".to_string()));
        }
        thread::sleep(Duration::from_millis(25));
    }

    session.stop();
    Err(AppError::Display("Timed out waiting for initial webcam snapshot frame".to_string()))
}
