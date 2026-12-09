#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use crossbeam_channel::{bounded, select, Receiver, Sender};
use screenrec_capture::{
    enumerate_webcams, CameraSessionCoordinator, CaptureEngine, CaptureMessage, CaptureTarget,
    D3D11Context, PipCompositor, WebcamCaptureSession, WebcamReaderHandle, WebcamState,
};
use screenrec_core::config::{EncoderMode, VideoConfig, WebcamConfig};
use screenrec_core::error::{AppError, AppResult};
use screenrec_core::geometry::Rect;
use screenrec_encoder::{AudioEncoderConfig, Mp4VideoEncoder, VideoEncoderConfig};
use screenrec_audio::{
    AudioCaptureConfig, AudioCaptureSession, AudioCaptureStats, AudioDeviceType,
    AudioMixer, AudioStreamPipeline, MixedAudioChunk, MixerStats, NormalizedAudioChunk,
};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessTimes, GetSystemTimes, GetThreadTimes,
};

#[inline]
unsafe fn filetime_to_100ns(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

#[inline]
unsafe fn current_process_times_100ns() -> (u64, u64) {
    let mut c = FILETIME::default();
    let mut e = FILETIME::default();
    let mut k = FILETIME::default();
    let mut u = FILETIME::default();
    if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).is_ok() {
        (filetime_to_100ns(u), filetime_to_100ns(k))
    } else {
        (0, 0)
    }
}

#[inline]
unsafe fn current_thread_times_100ns() -> (u64, u64) {
    let mut c = FILETIME::default();
    let mut e = FILETIME::default();
    let mut k = FILETIME::default();
    let mut u = FILETIME::default();
    if GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u).is_ok() {
        (filetime_to_100ns(u), filetime_to_100ns(k))
    } else {
        (0, 0)
    }
}

#[inline]
unsafe fn current_system_times_100ns() -> (u64, u64, u64) {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
        (
            filetime_to_100ns(idle),
            filetime_to_100ns(kernel),
            filetime_to_100ns(user),
        )
    } else {
        (0, 0, 0)
    }
}

extern "system" {
    fn SetThreadExecutionState(esflags: u32) -> u32;
}
const ES_CONTINUOUS: u32 = 0x80000000;
const ES_SYSTEM_REQUIRED: u32 = 0x00000001;
const ES_DISPLAY_REQUIRED: u32 = 0x00000002;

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

#[derive(Debug, Clone)]
pub struct AudioRecordingConfig {
    pub record_microphone: bool,
    pub record_system_audio: bool,
    pub mic_device_id: Option<String>,
    pub sys_device_id: Option<String>,
    pub mic_volume: f32,
    pub sys_volume: f32,
    pub mic_muted: bool,
    pub sys_muted: bool,
}

impl Default for AudioRecordingConfig {
    fn default() -> Self {
        Self {
            record_microphone: true,
            record_system_audio: true,
            mic_device_id: None,
            sys_device_id: None,
            mic_volume: 1.0,
            sys_volume: 1.0,
            mic_muted: false,
            sys_muted: false,
        }
    }
}

impl From<&screenrec_core::config::AudioConfig> for AudioRecordingConfig {
    fn from(cfg: &screenrec_core::config::AudioConfig) -> Self {
        Self {
            record_microphone: cfg.record_microphone,
            record_system_audio: cfg.record_system_audio,
            mic_device_id: cfg.microphone_device_id.clone(),
            sys_device_id: cfg.playback_device_id.clone(),
            mic_volume: cfg.microphone_gain,
            sys_volume: cfg.system_audio_gain,
            mic_muted: cfg.microphone_muted,
            sys_muted: cfg.system_audio_muted,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WebcamCaptureOptions {
    pub preferred_width: Option<u32>,
    pub preferred_height: Option<u32>,
    pub preferred_fps: Option<f32>,
}

pub(crate) fn make_recording_staging_path(final_path: &Path) -> PathBuf {
    let stem = final_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("recording");
    let parent = final_path.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{}.partial.mp4", stem))
}

pub(crate) fn validate_recording_destination(final_path: &Path) -> AppResult<()> {
    if let Some(parent) = final_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(AppError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Output directory does not exist: {:?}", parent),
            )));
        }
    }
    if final_path.exists() {
        return Err(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("Refusing to overwrite existing recording: {:?}", final_path),
        )));
    }
    Ok(())
}

pub(crate) fn commit_staged_recording(staging_path: &Path, final_path: &Path) -> AppResult<u64> {
    if final_path.exists() {
        let _ = std::fs::remove_file(staging_path);
        return Err(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("Refusing to overwrite existing recording: {:?}", final_path),
        )));
    }
    let meta = std::fs::metadata(staging_path).map_err(|e| {
        let _ = std::fs::remove_file(staging_path);
        AppError::Io(e)
    })?;
    let size = meta.len();
    if size < 32 {
        let _ = std::fs::remove_file(staging_path);
        return Err(AppError::Encoder(format!(
            "Staged MP4 is incomplete ({} bytes): {:?}",
            size, staging_path
        )));
    }
    if let Err(e) = std::fs::rename(staging_path, final_path) {
        let _ = std::fs::remove_file(staging_path);
        return Err(AppError::Io(e));
    }
    Ok(size)
}

#[derive(Debug, Clone)]
pub struct PauseRecord {
    pub pause_start_qpc_100ns: i64,
    pub resume_qpc_100ns: i64,
    pub duration_100ns: i64,
}

#[derive(Debug, Clone)]
pub struct RecordingStats {
    pub wgc_delivered_frames: u64,
    pub producer_accepted_frames: u64,
    pub queue_rejected_frames: u64,
    pub pacing_dropped_frames: u64,
    pub mf_submitted_frames: u64,
    pub total_frames: u64,
    pub dropped_frames: u64,
    pub duration_secs: f64,
    pub timeline_duration_secs: f64,
    pub wall_clock_secs: f64,
    pub average_fps: f64,
    pub min_fps: f64,
    pub output_bitrate_bps: u64,
    pub file_size_bytes: u64,
    pub encoder_init_ms: f64,
    pub encoder_finalize_ms: f64,
    pub initial_ram_bytes: u64,
    pub peak_ram_bytes: u64,
    pub final_ram_bytes: u64,
    pub private_bytes: u64,
    pub cpu_user_ms: u64,
    pub cpu_kernel_ms: u64,
    pub output_path: PathBuf,
    pub audio_sample_count: u64,

    // Phase 3 Step 5.4 Common QPC Boundary Tracking
    pub recording_start_qpc_100ns: i64,
    pub stop_qpc_100ns: i64,
    pub cumulative_paused_100ns: i64,
    pub active_stop_qpc_100ns: i64,
    pub qpc_frequency: i64,
    pub max_audio_frames: u64,
    pub video_final_presentation_100ns: i64,
    pub audio_valid_pcm_endpoint_100ns: i64,
    pub audio_valid_pcm_frames: u64,
    pub audio_aac_padded_frames: u64,
    pub pause_records: Vec<PauseRecord>,

    // Phase 7 Step 4 Webcam & GPU PiP Telemetry
    pub webcam_enabled: bool,
    pub webcam_device_name: Option<String>,
    pub webcam_captured_frames: u64,
    pub webcam_actual_fps: f64,
    pub webcam_uploads: u64,
    pub webcam_upload_skips: u64,
    pub pip_fresh_frames: u64,
    pub pip_held_recent_frames: u64,
    pub pip_stale_skips: u64,
    pub pip_unavailable_skips: u64,
    pub pool_exhaustion_dropped_frames: u64,
    pub peak_pool_occupancy: usize,
    pub max_slot_retention_ms: f64,
    pub avg_cpu_upload_ms: f64,
    pub avg_compositor_dispatch_ms: f64,
    pub max_compositor_dispatch_ms: f64,
    pub avg_encoder_write_ms: f64,
    pub webcam_error: Option<String>,

    // Phase 7 Step 4.1 Per-Stage CPU & Backpressure Telemetry
    pub logical_cores: usize,
    pub system_cpu_pct: f64,
    pub video_thread_cpu_ms: f64,
    pub webcam_thread_cpu_ms: f64,
    pub webcam_read_sample_cpu_ms: f64,
    pub webcam_read_sample_wall_ms: f64,
    pub webcam_copy_2d_ms: f64,
    pub webcam_arc_alloc_ms: f64,
    pub pool_total_acquires: u64,
    pub pool_contended_acquires: u64,
    pub pool_wait_ms_sum: f64,
    pub max_pool_wait_ms: f64,
    pub pool_exhaustion_mf_retained: u64,
    pub pool_exhaustion_gpu_pending: u64,
    pub pool_total_retries: u64,
    pub pool_max_attempts: u32,
    pub pool_max_single_sleep_ms: f64,
    pub pool_timed_out_max_wait_ms: f64,
    pub non_monotonic_pts_count: u64,
}

fn calculate_bitrate(width: u32, height: u32, fps: u32) -> u32 {
    let pixels = (width * height) as u64;
    let bps = (pixels * (fps as u64) * 13) / 100;
    (bps.clamp(1_500_000, 20_000_000)) as u32
}

pub struct ActiveAudioSubsystem {
    mic_session: Option<AudioCaptureSession>,
    sys_session: Option<AudioCaptureSession>,
    mic_fwd: Option<JoinHandle<()>>,
    sys_fwd: Option<JoinHandle<()>>,
    mic_norm_tx: Sender<NormalizedAudioChunk>,
    sys_norm_tx: Sender<NormalizedAudioChunk>,
    mixer: Option<AudioMixer>,
    master_start_qpc_100ns: i64,
    pause_flag: Arc<AtomicBool>,
    total_paused_100ns: Arc<AtomicI64>,
}

impl ActiveAudioSubsystem {
    pub fn set_mic_muted(&self, muted: bool) {
        if let Some(ref m) = self.mixer {
            m.controls().set_mic_muted(muted);
        }
    }

    pub fn set_sys_muted(&self, muted: bool) {
        if let Some(ref m) = self.mixer {
            m.controls().set_sys_muted(muted);
        }
    }

    pub fn set_mic_volume(&self, vol: f32) {
        if let Some(ref m) = self.mixer {
            m.controls().set_mic_gain(vol);
        }
    }

    pub fn set_sys_volume(&self, vol: f32) {
        if let Some(ref m) = self.mixer {
            m.controls().set_sys_gain(vol);
        }
    }

    pub fn is_mic_device_lost(&self) -> bool {
        self.mic_session.as_ref().map(|s| s.is_device_lost()).unwrap_or(false)
    }

    pub fn is_sys_device_lost(&self) -> bool {
        self.sys_session.as_ref().map(|s| s.is_device_lost()).unwrap_or(false)
    }

    pub fn is_any_device_lost(&self) -> bool {
        self.is_mic_device_lost() || self.is_sys_device_lost()
    }

    pub fn try_recover_microphone(&mut self, device_id: Option<String>) -> Result<bool, String> {
        if !self.is_mic_device_lost() && self.mic_session.is_some() {
            return Ok(false);
        }

        // Clean up faulted session
        if let Some(mut old) = self.mic_session.take() {
            let _ = old.stop();
        }
        if let Some(h) = self.mic_fwd.take() {
            let _ = h.join();
        }

        // Try start new session
        let session = AudioCaptureSession::start(AudioCaptureConfig {
            device_id,
            device_type: AudioDeviceType::Microphone,
            buffer_duration_ms: 50,
            channel_capacity: 64,
        }).map_err(|e| format!("Failed to create new WASAPI capture client: {}", e))?;

        let raw_rx = session.packet_receiver().clone();
        let fmt = session.format().clone();
        let mut pipeline = AudioStreamPipeline::new_with_pause(
            AudioDeviceType::Microphone,
            fmt,
            self.master_start_qpc_100ns,
            false,
            Some(self.pause_flag.clone()),
            Some(self.total_paused_100ns.clone()),
        );

        let tx = self.mic_norm_tx.clone();
        let fwd = thread::Builder::new()
            .name("mic-recovery-forwarder".to_string())
            .spawn(move || {
                while let Ok(pkt) = raw_rx.recv() {
                    if let Some(chunk) = pipeline.process_packet(&pkt) {
                        if tx.send(chunk).is_err() {
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn recovery forwarder thread: {}", e))?;

        self.mic_session = Some(session);
        self.mic_fwd = Some(fwd);
        println!("[AudioRecovery] Successfully recovered microphone capture on live session");
        Ok(true)
    }

    pub fn try_recover_system_audio(&mut self, device_id: Option<String>) -> Result<bool, String> {
        if !self.is_sys_device_lost() && self.sys_session.is_some() {
            return Ok(false);
        }

        // Clean up faulted session
        if let Some(mut old) = self.sys_session.take() {
            let _ = old.stop();
        }
        if let Some(h) = self.sys_fwd.take() {
            let _ = h.join();
        }

        // Try start new session
        let session = AudioCaptureSession::start(AudioCaptureConfig {
            device_id,
            device_type: AudioDeviceType::SystemAudio,
            buffer_duration_ms: 50,
            channel_capacity: 64,
        }).map_err(|e| format!("Failed to create new WASAPI loopback client: {}", e))?;

        let raw_rx = session.packet_receiver().clone();
        let fmt = session.format().clone();
        let mut pipeline = AudioStreamPipeline::new_with_pause(
            AudioDeviceType::SystemAudio,
            fmt,
            self.master_start_qpc_100ns,
            false,
            Some(self.pause_flag.clone()),
            Some(self.total_paused_100ns.clone()),
        );

        let tx = self.sys_norm_tx.clone();
        let fwd = thread::Builder::new()
            .name("sys-recovery-forwarder".to_string())
            .spawn(move || {
                while let Ok(pkt) = raw_rx.recv() {
                    if let Some(chunk) = pipeline.process_packet(&pkt) {
                        if tx.send(chunk).is_err() {
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn recovery forwarder thread: {}", e))?;

        self.sys_session = Some(session);
        self.sys_fwd = Some(fwd);
        println!("[AudioRecovery] Successfully recovered system audio loopback on live session");
        Ok(true)
    }

    pub fn stop(&mut self) -> (Option<AudioCaptureStats>, Option<AudioCaptureStats>, Option<MixerStats>) {
        let mic_stats = self.mic_session.as_mut().map(|s| s.stop());
        let sys_stats = self.sys_session.as_mut().map(|s| s.stop());

        if let Some(h) = self.mic_fwd.take() {
            let _ = h.join();
        }
        if let Some(h) = self.sys_fwd.take() {
            let _ = h.join();
        }

        let mixer_stats = self.mixer.as_mut().map(|m| m.stop());

        (mic_stats, sys_stats, mixer_stats)
    }
}

struct VideoFrameSubmitter<'a> {
    pause_clone: &'a AtomicBool,
    pause_start_clone: &'a AtomicI64,
    total_paused_clone: &'a AtomicI64,
    pause_records: &'a Arc<std::sync::Mutex<Vec<PauseRecord>>>,
    min_frame_interval_100ns: i64,
    in_width: u32,
    in_height: u32,
    d3d11: &'a Arc<D3D11Context>,
    webcam_config: &'a WebcamConfig,
    webcam_enabled_live: &'a AtomicBool,
    show_webcam: &'a AtomicBool,
    live_webcam_reader: &'a Arc<std::sync::Mutex<Option<WebcamReaderHandle>>>,
    pip_compositor: &'a mut Option<PipCompositor>,
    first_ts: &'a mut Option<i64>,
    last_written_pts: &'a mut Option<i64>,
    last_accepted_ts: &'a mut Option<i64>,
    pacing_dropped_frames: &'a mut u64,
    pool_exhaustion_dropped_frames: &'a mut u64,
    mf_submitted_frames: &'a mut u64,
    upload_ms_sum: &'a mut f64,
    upload_ms_count: &'a mut u64,
    compositor_dispatch_ms_sum: &'a mut f64,
    max_compositor_dispatch_ms: &'a mut f64,
    compositor_dispatch_count: &'a mut u64,
    encoder_write_ms_sum: &'a mut f64,
    non_monotonic_pts_count: &'a mut u64,
}

impl<'a> VideoFrameSubmitter<'a> {
    fn is_in_paused_interval(&self, ts_100ns: i64) -> bool {
        if self.pause_clone.load(Ordering::Acquire) {
            let p_start = self.pause_start_clone.load(Ordering::Acquire);
            if p_start > 0 && ts_100ns >= p_start {
                return true;
            }
        }
        if let Ok(recs) = self.pause_records.lock() {
            return recs
                .iter()
                .any(|r| ts_100ns >= r.pause_start_qpc_100ns && ts_100ns < r.resume_qpc_100ns);
        }
        false
    }

    fn submit(
        &mut self,
        encoder: &mut Mp4VideoEncoder,
        frame: screenrec_capture::CapturedFrame,
    ) -> Result<bool, AppError> {
        if self.is_in_paused_interval(frame.timestamp_100ns) {
            return Ok(false);
        }

        let raw_ts = frame.timestamp_100ns;
        if let Some(prev) = *self.last_accepted_ts {
            if raw_ts - prev < self.min_frame_interval_100ns {
                *self.pacing_dropped_frames += 1;
                return Ok(false);
            }
        }
        *self.last_accepted_ts = Some(raw_ts);

        let first = *self.first_ts.get_or_insert(raw_ts);
        let paused_100ns = self.total_paused_clone.load(Ordering::Relaxed);
        let mut pts = (raw_ts - first).saturating_sub(paused_100ns);

        if let Some(last) = *self.last_written_pts {
            if pts <= last && encoder.frame_duration_100ns > 0 {
                pts = last + encoder.frame_duration_100ns;
            }
            if pts <= last {
                *self.non_monotonic_pts_count += 1;
            }
        }
        let is_discontinuity = match *self.last_written_pts {
            Some(last) => (pts - last) > (encoder.frame_duration_100ns * 3),
            None => false,
        };

        let cam_enabled = self.webcam_enabled_live.load(Ordering::Acquire);
        let overlay_visible = self.show_webcam.load(Ordering::Acquire);

        if cam_enabled && self.pip_compositor.is_none() {
            if let Ok(comp) = PipCompositor::new(self.d3d11.clone(), self.in_width, self.in_height) {
                println!(
                    "[Webcam] GPU PipCompositor lazily activated mid-recording: {}x{}",
                    self.in_width, self.in_height
                );
                *self.pip_compositor = Some(comp);
            }
        }

        let reader_opt = if cam_enabled && overlay_visible {
            self.live_webcam_reader.lock().ok().and_then(|g| g.clone())
        } else {
            None
        };
        let cam_frame = reader_opt
            .as_ref()
            .and_then(|r| r.latest_frame())
            .filter(|cf| !self.is_in_paused_interval(cf.qpc_receipt_100ns));

        if let Some(ref mut compositor) = self.pip_compositor {
            let prev_uploads = compositor.stats().webcam_uploads;
            let mut effective_wc = self.webcam_config.clone();
            effective_wc.enabled = cam_enabled && overlay_visible;

            let comp_start = Instant::now();
            match compositor.composite_frame_with_qpc(
                &frame.texture,
                self.in_width,
                self.in_height,
                cam_frame.as_deref(),
                &effective_wc,
                Some(raw_ts),
                false,
            ) {
                Ok(lease) => {
                    let comp_ms = comp_start.elapsed().as_secs_f64() * 1000.0;
                    *self.compositor_dispatch_ms_sum += comp_ms;
                    if comp_ms > *self.max_compositor_dispatch_ms {
                        *self.max_compositor_dispatch_ms = comp_ms;
                    }
                    *self.compositor_dispatch_count += 1;

                    if compositor.stats().webcam_uploads > prev_uploads {
                        *self.upload_ms_sum += compositor.stats().last_upload_ms;
                        *self.upload_ms_count += 1;
                    }

                    let wr_start = Instant::now();
                    let mf_lease = lease.to_com_lease();
                    encoder.write_texture_frame_with_lease(
                        &lease,
                        pts,
                        is_discontinuity,
                        Some(&mf_lease),
                    )?;
                    *self.encoder_write_ms_sum += wr_start.elapsed().as_secs_f64() * 1000.0;
                    drop(mf_lease);
                    drop(lease);
                }
                Err(_) => {
                    *self.pool_exhaustion_dropped_frames += 1;
                    return Ok(false);
                }
            }
        } else {
            let wr_start = Instant::now();
            encoder.write_texture_frame(&frame.texture, pts, is_discontinuity)?;
            *self.encoder_write_ms_sum += wr_start.elapsed().as_secs_f64() * 1000.0;
        }

        *self.last_written_pts = Some(pts);
        *self.mf_submitted_frames += 1;
        Ok(true)
    }
}

pub struct ActiveRecording {
    capture: CaptureEngine,
    encoder_handle: Option<JoinHandle<()>>,
    encoder_tx: Sender<CaptureMessage>,
    completion_rx: Receiver<AppResult<RecordingStats>>,
    stop_flag: Arc<AtomicBool>,
    pause_flag: Arc<AtomicBool>,
    pause_start_qpc: Arc<AtomicI64>,
    total_paused_100ns: Arc<AtomicI64>,
    active_stop_qpc_100ns: Arc<AtomicI64>,
    master_start_qpc_100ns: i64,
    pause_records: Arc<std::sync::Mutex<Vec<PauseRecord>>>,
    output_path: PathBuf,
    staging_path: PathBuf,
    audio_subsystem: Option<ActiveAudioSubsystem>,
    webcam_session: Option<WebcamCaptureSession>,
    webcam_coordinator: Option<Arc<CameraSessionCoordinator>>,
    webcam_enabled: bool,
    webcam_enabled_live: Arc<AtomicBool>,
    show_webcam: Arc<AtomicBool>,
    live_webcam_reader: Arc<std::sync::Mutex<Option<WebcamReaderHandle>>>,
    webcam_device_name: Option<String>,
    webcam_startup_error: Option<String>,
}

impl ActiveRecording {
    /// Start recording video-only (backward compatible)
    pub fn start<P: AsRef<Path>>(
        output_path: P,
        target: CaptureTarget,
        crop: Option<Rect>,
        fps: u32,
    ) -> AppResult<Self> {
        Self::start_with_audio(output_path, target, crop, fps, None)
    }

    /// Start recording with optional audio capture (Microphone + System Audio)
    pub fn start_with_audio<P: AsRef<Path>>(
        output_path: P,
        target: CaptureTarget,
        crop: Option<Rect>,
        fps: u32,
        audio_config: Option<AudioRecordingConfig>,
    ) -> AppResult<Self> {
        let mut v_cfg = VideoConfig::default();
        v_cfg.framerate = fps;
        Self::start_with_video_and_audio(output_path, target, crop, &v_cfg, audio_config)
    }

    /// Start recording with full VideoConfig and optional AudioRecordingConfig (webcam disabled)
    pub fn start_with_video_and_audio<P: AsRef<Path>>(
        output_path: P,
        target: CaptureTarget,
        crop: Option<Rect>,
        v_cfg: &VideoConfig,
        audio_config: Option<AudioRecordingConfig>,
    ) -> AppResult<Self> {
        Self::start_with_full_config(
            output_path,
            target,
            crop,
            v_cfg,
            audio_config,
            WebcamConfig::default(),
        )
    }

    /// Start recording with VideoConfig, AudioRecordingConfig, and WebcamConfig
    pub fn start_with_full_config<P: AsRef<Path>>(
        output_path: P,
        target: CaptureTarget,
        crop: Option<Rect>,
        v_cfg: &VideoConfig,
        audio_config: Option<AudioRecordingConfig>,
        webcam_config: WebcamConfig,
    ) -> AppResult<Self> {
        Self::start_with_webcam_options(
            output_path,
            target,
            crop,
            v_cfg,
            audio_config,
            webcam_config,
            WebcamCaptureOptions::default(),
        )
    }

    /// Start recording with full configuration and optional webcam format preference
    pub fn start_with_webcam_options<P: AsRef<Path>>(
        output_path: P,
        target: CaptureTarget,
        crop: Option<Rect>,
        v_cfg: &VideoConfig,
        audio_config: Option<AudioRecordingConfig>,
        webcam_config: WebcamConfig,
        webcam_opts: WebcamCaptureOptions,
    ) -> AppResult<Self> {
        Self::start_with_coordinator(
            output_path,
            target,
            crop,
            v_cfg,
            audio_config,
            webcam_config,
            webcam_opts,
            None,
        )
    }

    /// Start recording using the unified `CameraSessionCoordinator` so active Settings previews are
    /// cleanly preempted and camera ownership returns to `Idle` on recording teardown.
    pub fn start_with_coordinator<P: AsRef<Path>>(
        output_path: P,
        target: CaptureTarget,
        crop: Option<Rect>,
        v_cfg: &VideoConfig,
        audio_config: Option<AudioRecordingConfig>,
        webcam_config: WebcamConfig,
        webcam_opts: WebcamCaptureOptions,
        camera_coordinator: Option<Arc<CameraSessionCoordinator>>,
    ) -> AppResult<Self> {
        let output_path_buf = output_path.as_ref().to_path_buf();
        validate_recording_destination(&output_path_buf)?;
        let staging_path_buf = make_recording_staging_path(&output_path_buf);
        let d3d11 = Arc::new(D3D11Context::new()?);

        // Prevent display and system sleep during active screen recording
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }

        // Bounded frame channel: backpressure limit of 60 frames
        let (frame_tx, frame_rx) = bounded::<CaptureMessage>(60);
        let (completion_tx, completion_rx) = bounded::<AppResult<RecordingStats>>(1);
        let (init_tx, init_rx) = bounded::<AppResult<()>>(1);

        // Unified Pause / Resume tracking
        let pause_flag = Arc::new(AtomicBool::new(false));
        let pause_start_qpc = Arc::new(AtomicI64::new(0));
        let total_paused_100ns = Arc::new(AtomicI64::new(0));

        let pause_clone = pause_flag.clone();
        let total_paused_clone = total_paused_100ns.clone();

        // Start capture session
        let capture = CaptureEngine::start_with_cursor(
            d3d11.clone(),
            target,
            crop,
            frame_tx.clone(),
            v_cfg.capture_cursor,
        )?;

        let in_width = capture.width;
        let in_height = capture.height;
        let (out_width, out_height) = v_cfg.target_dimensions(in_width, in_height);
        let fps = v_cfg.framerate;
        let bitrate = v_cfg.effective_bitrate(out_width, out_height);
        let hw_transforms = match v_cfg.encoder_mode {
            EncoderMode::Software => false,
            _ => true,
        };

        println!(
            "[Pipeline] Starting recording: {}x{} (Source: {}x{}) @ {} FPS, Bitrate: {} kbps, HW: {} -> {:?}",
            out_width, out_height, in_width, in_height, fps, bitrate / 1000, hw_transforms, output_path_buf
        );

        // Master Recording Start QPC Anchor (immutable session baseline)
        let master_start_qpc_100ns = query_qpc_100ns();

        // Initialize Audio Subsystem if requested
        let mut mic_session_opt = None;
        let mut sys_session_opt = None;
        let mut mic_fwd_opt = None;
        let mut sys_fwd_opt = None;
        let mut mixer_opt = None;
        let mut audio_rx_channel: Option<Receiver<MixedAudioChunk>> = None;
        let mut audio_encoder_config = None;

        let (mic_norm_tx, mic_norm_rx) = bounded::<NormalizedAudioChunk>(64);
        let (sys_norm_tx, sys_norm_rx) = bounded::<NormalizedAudioChunk>(64);

        if let Some(ref a_cfg) = audio_config {
            if a_cfg.record_microphone || a_cfg.record_system_audio {
                let mut has_audio_source = false;

                if a_cfg.record_microphone {
                    match AudioCaptureSession::start(AudioCaptureConfig {
                        device_id: a_cfg.mic_device_id.clone(),
                        device_type: AudioDeviceType::Microphone,
                        buffer_duration_ms: 50,
                        channel_capacity: 64,
                    }) {
                        Ok(session) => {
                            has_audio_source = true;
                            let raw_rx = session.packet_receiver().clone();
                            let fmt = session.format().clone();
                            let mut pipeline = AudioStreamPipeline::new_with_pause(
                                AudioDeviceType::Microphone,
                                fmt,
                                master_start_qpc_100ns,
                                false,
                                Some(pause_flag.clone()),
                                Some(total_paused_100ns.clone()),
                            );
                            let tx = mic_norm_tx.clone();
                            let fwd = thread::Builder::new()
                                .name("mic-pipeline-forwarder".to_string())
                                .spawn(move || {
                                    while let Ok(pkt) = raw_rx.recv() {
                                        if let Some(chunk) = pipeline.process_packet(&pkt) {
                                            if tx.send(chunk).is_err() {
                                                break;
                                            }
                                        }
                                    }
                                })
                                .ok();
                            mic_session_opt = Some(session);
                            mic_fwd_opt = fwd;
                            println!("[Audio] Microphone capture active");
                        }
                        Err(e) => {
                            eprintln!("[Audio] Warning: Failed to start microphone capture: {:?}", e);
                        }
                    }
                }

                if a_cfg.record_system_audio {
                    match AudioCaptureSession::start(AudioCaptureConfig {
                        device_id: a_cfg.sys_device_id.clone(),
                        device_type: AudioDeviceType::SystemAudio,
                        buffer_duration_ms: 50,
                        channel_capacity: 64,
                    }) {
                        Ok(session) => {
                            has_audio_source = true;
                            let raw_rx = session.packet_receiver().clone();
                            let fmt = session.format().clone();
                            let mut pipeline = AudioStreamPipeline::new_with_pause(
                                AudioDeviceType::SystemAudio,
                                fmt,
                                master_start_qpc_100ns,
                                false,
                                Some(pause_flag.clone()),
                                Some(total_paused_100ns.clone()),
                            );
                            let tx = sys_norm_tx.clone();
                            let fwd = thread::Builder::new()
                                .name("sys-pipeline-forwarder".to_string())
                                .spawn(move || {
                                    while let Ok(pkt) = raw_rx.recv() {
                                        if let Some(chunk) = pipeline.process_packet(&pkt) {
                                            if tx.send(chunk).is_err() {
                                                break;
                                            }
                                        }
                                    }
                                })
                                .ok();
                            sys_session_opt = Some(session);
                            sys_fwd_opt = fwd;
                            println!("[Audio] System audio loopback capture active");
                        }
                        Err(e) => {
                            eprintln!("[Audio] Warning: Failed to start system audio capture: {:?}", e);
                        }
                    }
                }

                if has_audio_source {
                    let mixer = AudioMixer::start_with_pause(
                        mic_norm_rx,
                        sys_norm_rx,
                        master_start_qpc_100ns,
                        64,
                        Some(pause_flag.clone()),
                        Some(total_paused_100ns.clone()),
                    );
                    mixer.controls().set_mic_gain(a_cfg.mic_volume);
                    mixer.controls().set_sys_gain(a_cfg.sys_volume);
                    mixer.controls().set_mic_muted(a_cfg.mic_muted);
                    mixer.controls().set_sys_muted(a_cfg.sys_muted);

                    audio_rx_channel = Some(mixer.output_receiver().clone());
                    mixer_opt = Some(mixer);
                    audio_encoder_config = Some(AudioEncoderConfig::default());
                    println!("[Audio] Real-time mixer running: 48 kHz stereo AAC (192 kbps)");
                }
            }
        }

        let audio_subsystem = if mixer_opt.is_some() {
            Some(ActiveAudioSubsystem {
                mic_session: mic_session_opt,
                sys_session: sys_session_opt,
                mic_fwd: mic_fwd_opt,
                sys_fwd: sys_fwd_opt,
                mic_norm_tx,
                sys_norm_tx,
                mixer: mixer_opt,
                master_start_qpc_100ns,
                pause_flag: pause_flag.clone(),
                total_paused_100ns: total_paused_100ns.clone(),
            })
        } else {
            None
        };

        let capture_metrics = capture.metrics.clone();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let _stop_clone = stop_flag.clone();
        let pause_start_clone = pause_start_qpc.clone();
        let pause_records = Arc::new(std::sync::Mutex::new(Vec::new()));
        let pause_records_clone = pause_records.clone();
        let active_stop_qpc_100ns = Arc::new(AtomicI64::new(0));
        let active_stop_clone = active_stop_qpc_100ns.clone();
        let out_path_clone = output_path_buf.clone();
        let staging_path_clone = staging_path_buf.clone();

        let initial_ram_bytes = unsafe {
            let process = GetCurrentProcess();
            let mut mem_counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            mem_counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            if GetProcessMemoryInfo(process, &mut mem_counters as *mut _ as *mut _, mem_counters.cb).is_ok() {
                mem_counters.WorkingSetSize as u64
            } else {
                0
            }
        };
        let (start_proc_user_100ns, start_proc_kernel_100ns) = unsafe { current_process_times_100ns() };
        let (start_sys_idle_100ns, start_sys_kernel_100ns, start_sys_user_100ns) =
            unsafe { current_system_times_100ns() };
        let logical_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);

        // Initialize Webcam Capture Subsystem ONLY when explicitly enabled
        let mut webcam_session_opt: Option<WebcamCaptureSession> = None;
        let mut webcam_reader_opt: Option<WebcamReaderHandle> = None;
        let mut webcam_device_name: Option<String> = None;
        let mut webcam_startup_error: Option<String> = None;

        if webcam_config.enabled {
            if let Some(ref coord) = camera_coordinator {
                let acq = coord.acquire_for_recording(
                    webcam_config.device_id.as_deref(),
                    webcam_opts.preferred_width,
                    webcam_opts.preferred_height,
                    webcam_opts.preferred_fps,
                );
                webcam_reader_opt = acq.reader;
                webcam_device_name = acq.device_name;
                webcam_startup_error = acq.startup_error;
            } else {
                match enumerate_webcams() {
                    Ok(devices) => {
                        let chosen = if let Some(ref req_id) = webcam_config.device_id {
                            devices.iter().find(|d| &d.id == req_id)
                        } else {
                            devices.first()
                        };

                        match chosen {
                            Some(dev) if dev.is_available => {
                                webcam_device_name = Some(dev.name.clone());
                                match WebcamCaptureSession::start(
                                    Some(dev.id.clone()),
                                    webcam_opts.preferred_width,
                                    webcam_opts.preferred_height,
                                    webcam_opts.preferred_fps,
                                ) {
                                    Ok(session) => {
                                        webcam_reader_opt = Some(session.reader_handle());
                                        webcam_session_opt = Some(session);
                                        println!("[Webcam] Asynchronous capture started on '{}'", dev.name);
                                    }
                                    Err(e) => {
                                        let msg = format!("Failed to start camera '{}': {:?}", dev.name, e);
                                        eprintln!("[Webcam] Warning: {}. Recording continues without overlay.", msg);
                                        webcam_startup_error = Some(msg);
                                    }
                                }
                            }
                            Some(dev) => {
                                let msg = format!("Camera '{}' is unavailable (in use or permission denied)", dev.name);
                                eprintln!("[Webcam] Warning: {}. Recording continues without overlay.", msg);
                                webcam_startup_error = Some(msg);
                            }
                            None => {
                                let msg = match &webcam_config.device_id {
                                    Some(id) => format!("Selected camera '{}' was not found", id),
                                    None => "No active webcam devices detected".to_string(),
                                };
                                eprintln!("[Webcam] Warning: {}. Recording continues without overlay.", msg);
                                webcam_startup_error = Some(msg);
                            }
                        }
                    }
                    Err(e) => {
                        let msg = format!("Camera enumeration error: {:?}", e);
                        eprintln!("[Webcam] Warning: {}. Recording continues without overlay.", msg);
                        webcam_startup_error = Some(msg);
                    }
                }
            }
        }

        let webcam_enabled_flag = webcam_config.enabled;
        let webcam_enabled_live = Arc::new(AtomicBool::new(webcam_config.enabled));
        let webcam_enabled_live_clone = Arc::clone(&webcam_enabled_live);
        let show_webcam = Arc::new(AtomicBool::new(webcam_config.show_overlay));
        let show_webcam_clone = Arc::clone(&show_webcam);
        let live_webcam_reader = Arc::new(std::sync::Mutex::new(webcam_reader_opt.clone()));
        let live_webcam_reader_clone = Arc::clone(&live_webcam_reader);
        let webcam_config_clone = webcam_config.clone();
        let webcam_device_name_clone = webcam_device_name.clone();
        let webcam_startup_error_clone = webcam_startup_error.clone();
        let webcam_reader_clone = webcam_reader_opt.clone();

        let encoder_handle = thread::Builder::new()
            .name("video-encoder-thread".to_string())
            .spawn(move || {
                let session_start = Instant::now();
                let (vt_start_user_100ns, vt_start_kernel_100ns) =
                    unsafe { current_thread_times_100ns() };

                // Ensure COM MTA initialized for encoder worker thread
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(
                        None,
                        windows::Win32::System::Com::COINIT_MULTITHREADED,
                    );
                }

                // Instantiate PipCompositor on encoder thread ONLY when webcam is enabled and started cleanly
                let mut pip_compositor = if webcam_config_clone.enabled && webcam_reader_clone.is_some() {
                    match PipCompositor::new(d3d11.clone(), out_width, out_height) {
                        Ok(comp) => {
                            println!(
                                "[Webcam] GPU PipCompositor active: {}x{} -> {}x{} ({:?}, {:?}, {:?}, mirror={})",
                                in_width, in_height, out_width, out_height,
                                webcam_config_clone.position, webcam_config_clone.size, webcam_config_clone.shape, webcam_config_clone.mirror
                            );
                            Some(comp)
                        }
                        Err(e) => {
                            eprintln!("[Webcam] Warning: PipCompositor init failed: {:?}. Falling back to screen-only path.", e);
                            None
                        }
                    }
                } else {
                    None
                };

                // When PipCompositor is active, desktop scaling runs in D3D11 before PiP overlay composition,
                // so the encoder receives frames already sized at (out_width, out_height).
                let needs_mf_scaling = pip_compositor.is_none() && (out_width != in_width || out_height != in_height);
                let video_config = VideoEncoderConfig {
                    width: out_width,
                    height: out_height,
                    in_width: if needs_mf_scaling { Some(in_width) } else { None },
                    in_height: if needs_mf_scaling { Some(in_height) } else { None },
                    fps,
                    bitrate,
                    hardware_transforms: hw_transforms,
                };

                let init_start = Instant::now();
                let mut encoder = match Mp4VideoEncoder::create_with_audio(
                    &staging_path_clone,
                    video_config,
                    audio_encoder_config,
                    Some(&d3d11.device),
                ) {
                    Ok(enc) => {
                        let _ = init_tx.send(Ok(()));
                        enc
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&staging_path_clone);
                        let err_msg = format!("Encoder initialization failed: {}", e);
                        let _ = init_tx.send(Err(AppError::Encoder(err_msg.clone())));
                        let _ = completion_tx.send(Err(AppError::Encoder(err_msg)));
                        return;
                    }
                };
                let encoder_init_ms = init_start.elapsed().as_secs_f64() * 1000.0;

                if let Some(info) = encoder.get_active_transform_info() {
                    println!("[Encoder] Active Transforms: {}", info);
                    screenrec_core::log_diagnostic("Active MFT instantiated.", &info);
                }

                let mut first_ts: Option<i64> = None;
                let mut last_written_pts: Option<i64> = None;
                let mut last_accepted_ts: Option<i64> = None;
                let mut pacing_dropped_frames = 0u64;
                let mut pool_exhaustion_dropped_frames = 0u64;
                let mut mf_submitted_frames = 0u64;
                let mut is_cancelled = false;

                let mut upload_ms_sum = 0.0f64;
                let mut upload_ms_count = 0u64;
                let mut compositor_dispatch_ms_sum = 0.0f64;
                let mut max_compositor_dispatch_ms = 0.0f64;
                let mut compositor_dispatch_count = 0u64;
                let mut encoder_write_ms_sum = 0.0f64;
                let mut non_monotonic_pts_count = 0u64;

                // Rolling FPS tracking
                let mut current_sec_frames = 0u64;
                let mut last_sec_time = Instant::now();
                let mut min_fps = f64::MAX;

                let min_frame_interval_100ns = if fps > 0 {
                    (10_000_000i64 / (fps as i64)) - 25_000
                } else {
                    0
                };

                let dummy_audio_rx = crossbeam_channel::never::<MixedAudioChunk>();
                let audio_rx_ref = match &audio_rx_channel {
                    Some(rx) => rx,
                    None => &dummy_audio_rx,
                };

                let mut submitter = VideoFrameSubmitter {
                    pause_clone: &pause_clone,
                    pause_start_clone: &pause_start_clone,
                    total_paused_clone: &total_paused_clone,
                    pause_records: &pause_records_clone,
                    min_frame_interval_100ns,
                    in_width,
                    in_height,
                    d3d11: &d3d11,
                    webcam_config: &webcam_config_clone,
                    webcam_enabled_live: &webcam_enabled_live_clone,
                    show_webcam: &show_webcam_clone,
                    live_webcam_reader: &live_webcam_reader_clone,
                    pip_compositor: &mut pip_compositor,
                    first_ts: &mut first_ts,
                    last_written_pts: &mut last_written_pts,
                    last_accepted_ts: &mut last_accepted_ts,
                    pacing_dropped_frames: &mut pacing_dropped_frames,
                    pool_exhaustion_dropped_frames: &mut pool_exhaustion_dropped_frames,
                    mf_submitted_frames: &mut mf_submitted_frames,
                    upload_ms_sum: &mut upload_ms_sum,
                    upload_ms_count: &mut upload_ms_count,
                    compositor_dispatch_ms_sum: &mut compositor_dispatch_ms_sum,
                    max_compositor_dispatch_ms: &mut max_compositor_dispatch_ms,
                    compositor_dispatch_count: &mut compositor_dispatch_count,
                    encoder_write_ms_sum: &mut encoder_write_ms_sum,
                    non_monotonic_pts_count: &mut non_monotonic_pts_count,
                };

                loop {
                    select! {
                        recv(frame_rx) -> msg => {
                            match msg {
                                Ok(CaptureMessage::Frame(frame)) => {
                                    match submitter.submit(&mut encoder, frame) {
                                        Ok(true) => {
                                            current_sec_frames += 1;
                                            if last_sec_time.elapsed() >= Duration::from_secs(1) {
                                                let fps_val = current_sec_frames as f64 / last_sec_time.elapsed().as_secs_f64();
                                                if fps_val < min_fps {
                                                    min_fps = fps_val;
                                                }
                                                current_sec_frames = 0;
                                                last_sec_time = Instant::now();
                                            }
                                        }
                                        Ok(false) => {}
                                        Err(e) => {
                                            eprintln!("[Encoder] Error writing frame: {:?}", e);
                                            break;
                                        }
                                    }
                                }
                                Ok(CaptureMessage::Stop) => {
                                    break;
                                }
                                Ok(CaptureMessage::Cancel) => {
                                    is_cancelled = true;
                                    break;
                                }
                                Err(_) => {
                                    break;
                                }
                            }
                        }
                        recv(audio_rx_ref) -> chunk_msg => {
                            match chunk_msg {
                                Ok(chunk) => {
                                    let is_p = pause_clone.load(Ordering::Relaxed);
                                    let p_start = pause_start_clone.load(Ordering::Relaxed);
                                    let drop_chunk = is_p && p_start > 0 && chunk.timestamp_100ns >= p_start;
                                    if !drop_chunk {
                                        let _ = encoder.write_audio_samples(&chunk.samples);
                                    }
                                }
                                Err(_) => {
                                    // Audio channel disconnected
                                }
                            }
                        }
                    }
                }

                // Drain any remaining video frames in channel
                while let Ok(msg) = frame_rx.try_recv() {
                    match msg {
                        CaptureMessage::Frame(frame) => {
                            let _ = submitter.submit(&mut encoder, frame);
                        }
                        CaptureMessage::Cancel => {
                            is_cancelled = true;
                            break;
                        }
                        CaptureMessage::Stop => break,
                    }
                }
                drop(submitter);

                // True common active recording stop boundary (QPC timeline derived)
                let active_stop = active_stop_clone.load(Ordering::SeqCst);
                let max_audio_frames = if active_stop > 0 {
                    ((active_stop as u128 * screenrec_audio::TARGET_SAMPLE_RATE as u128) / 10_000_000) as u64
                } else {
                    u64::MAX
                };

                // Drain any remaining audio chunks in channel, capped strictly to common active recording stop boundary
                if let Some(ref rx) = audio_rx_channel {
                    while let Ok(chunk) = rx.try_recv() {
                        let is_p = pause_clone.load(Ordering::Relaxed);
                        let p_start = pause_start_clone.load(Ordering::Relaxed);
                        let drop_chunk = is_p && p_start > 0 && chunk.timestamp_100ns >= p_start;
                        if !drop_chunk {
                            let current_frames = encoder.get_total_audio_frames();
                            if current_frames < max_audio_frames {
                                let remaining_frames = (max_audio_frames - current_frames) as usize;
                                let chunk_frames = chunk.samples.len() / screenrec_audio::TARGET_CHANNELS;
                                if chunk_frames <= remaining_frames {
                                    let _ = encoder.write_audio_samples(&chunk.samples);
                                } else {
                                    let sample_limit = remaining_frames * screenrec_audio::TARGET_CHANNELS;
                                    let _ = encoder.write_audio_samples(&chunk.samples[..sample_limit]);
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                }

                // Trim any buffered audio exceeding max_audio_frames so padding doesn't generate extra blocks
                if max_audio_frames < u64::MAX {
                    encoder.trim_audio_to_max_frames(max_audio_frames);
                }

                if is_cancelled {
                    drop(encoder);
                    let _ = std::fs::remove_file(&staging_path_clone);
                    let _ = completion_tx.send(Err(AppError::Encoder("Recording cancelled".to_string())));
                    return;
                }

                let finalize_start = Instant::now();
                let frame_duration_100ns = encoder.frame_duration_100ns;
                let audio_sample_count = encoder.audio_sample_count();
                let audio_valid_pcm_frames = encoder.audio_valid_pcm_frames();
                let audio_aac_padded_frames = encoder.audio_padded_frames();
                let finalize_result = encoder.finalize();
                let encoder_finalize_ms = finalize_start.elapsed().as_secs_f64() * 1000.0;
                let wall_clock_secs = session_start.elapsed().as_secs_f64();

                let wgc_delivered_frames = capture_metrics.wgc_delivered_frames.load(Ordering::Relaxed);
                let producer_accepted_frames = capture_metrics.producer_accepted_frames.load(Ordering::Relaxed);
                let queue_rejected_frames = capture_metrics.queue_rejected_frames.load(Ordering::Relaxed);

                let stats_result = finalize_result
                    .and_then(|total_frames| {
                        let file_size_bytes = commit_staged_recording(&staging_path_clone, &out_path_clone)?;
                        Ok((total_frames, file_size_bytes))
                    })
                    .map_err(|e| {
                        let _ = std::fs::remove_file(&staging_path_clone);
                        e
                    })
                    .and_then(|(total_frames, file_size_bytes)| {

                    let duration_secs = if fps > 0 {
                        total_frames as f64 / fps as f64
                    } else {
                        0.0
                    };

                    let last_pts = last_written_pts.unwrap_or(0);
                    let timeline_duration_secs = if total_frames > 0 {
                        (last_pts + frame_duration_100ns) as f64 / 10_000_000.0
                    } else {
                        0.0
                    };

                    let average_fps = if timeline_duration_secs > 0.0 {
                        mf_submitted_frames as f64 / timeline_duration_secs
                    } else if duration_secs > 0.0 {
                        total_frames as f64 / duration_secs
                    } else {
                        0.0
                    };

                    let effective_min_fps = if min_fps == f64::MAX {
                        average_fps
                    } else {
                        min_fps
                    };

                    let output_bitrate_bps = if timeline_duration_secs > 0.0 {
                        ((file_size_bytes as f64 * 8.0) / timeline_duration_secs) as u64
                    } else if duration_secs > 0.0 {
                        ((file_size_bytes as f64 * 8.0) / duration_secs) as u64
                    } else {
                        0
                    };

                    let dropped_frames = queue_rejected_frames + pacing_dropped_frames;

                    let mut peak_ram_bytes = 0u64;
                    let mut final_ram_bytes = 0u64;
                    let mut private_bytes = 0u64;

                    let (cpu_user_ms, cpu_kernel_ms) = unsafe {
                        let process = GetCurrentProcess();
                        let mut mem_counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
                        mem_counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
                        if GetProcessMemoryInfo(process, &mut mem_counters as *mut _ as *mut _, mem_counters.cb).is_ok() {
                            peak_ram_bytes = mem_counters.PeakWorkingSetSize as u64;
                            final_ram_bytes = mem_counters.WorkingSetSize as u64;
                            private_bytes = mem_counters.PrivateUsage as u64;
                        }

                        let (end_u, end_k) = current_process_times_100ns();
                        (
                            end_u.saturating_sub(start_proc_user_100ns) / 10_000,
                            end_k.saturating_sub(start_proc_kernel_100ns) / 10_000,
                        )
                    };

                    let (end_sys_idle, end_sys_kernel, end_sys_user) =
                        unsafe { current_system_times_100ns() };
                    let d_idle = end_sys_idle.saturating_sub(start_sys_idle_100ns);
                    let d_kernel = end_sys_kernel.saturating_sub(start_sys_kernel_100ns);
                    let d_user = end_sys_user.saturating_sub(start_sys_user_100ns);
                    let total_sys = d_kernel.saturating_add(d_user);
                    let active_sys = total_sys.saturating_sub(d_idle);
                    let system_cpu_pct = if total_sys > 0 {
                        (active_sys as f64 / total_sys as f64) * 100.0
                    } else {
                        0.0
                    };

                    let (vt_end_user, vt_end_kernel) = unsafe { current_thread_times_100ns() };
                    let video_thread_cpu_ms = (vt_end_user.saturating_sub(vt_start_user_100ns)
                        + vt_end_kernel.saturating_sub(vt_start_kernel_100ns))
                        as f64
                        / 10_000.0;

                    let mut qpc_freq = 0i64;
                    unsafe {
                        let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut qpc_freq);
                    }
                    let active_stop_100ns = active_stop_clone.load(Ordering::SeqCst);
                    let cum_paused = total_paused_clone.load(Ordering::Relaxed);
                    let stop_qpc_100ns = master_start_qpc_100ns + active_stop_100ns + cum_paused;
                    let pause_records_list = pause_records_clone.lock().map(|r| r.clone()).unwrap_or_default();
                    let video_final_presentation_100ns = if total_frames > 0 {
                        last_pts + frame_duration_100ns
                    } else {
                        0
                    };
                    let audio_valid_pcm_endpoint_100ns = if audio_valid_pcm_frames > 0 {
                        ((audio_valid_pcm_frames as u128 * 10_000_000) / screenrec_audio::TARGET_SAMPLE_RATE as u128) as i64
                    } else {
                        0
                    };

                    screenrec_core::log_diagnostic(
                        "Recording timeline endpoints reconciled.",
                        &format!(
                            "StartQPC: {}, StopQPC: {}, Paused: {} ({} pauses), ActiveStop: {}, MaxAudioFrames: {}, VideoFinalEndpoint: {}, AudioValidPCMEndpoint: {}, ValidPCMFrames: {}, PaddedFrames: {}, QPF: {}",
                            master_start_qpc_100ns,
                            stop_qpc_100ns,
                            cum_paused,
                            pause_records_list.len(),
                            active_stop_100ns,
                            max_audio_frames,
                            video_final_presentation_100ns,
                            audio_valid_pcm_endpoint_100ns,
                            audio_valid_pcm_frames,
                            audio_aac_padded_frames,
                            qpc_freq,
                        ),
                    );

                    let comp_snap = pip_compositor.as_ref().map(|c| c.stats().clone()).unwrap_or_default();
                    let webcam_uploads = comp_snap.webcam_uploads;
                    let webcam_upload_skips = comp_snap.webcam_upload_skips_unchanged;
                    let pip_fresh_frames = comp_snap.fresh_overlay_frames;
                    let pip_held_recent_frames = comp_snap.held_recent_overlay_frames;
                    let pip_stale_skips = comp_snap.stale_timeout_skips;
                    let pip_unavailable_skips = comp_snap.unavailable_camera_skips;
                    let peak_pool_occupancy = comp_snap.peak_pool_occupancy;
                    let max_slot_retention_ms = comp_snap.max_slot_retention_ms;
                    let pool_total_acquires = comp_snap.pool_total_acquires;
                    let pool_contended_acquires = comp_snap.pool_contended_acquires;
                    let pool_wait_ms_sum = comp_snap.pool_wait_ms_sum;
                    let max_pool_wait_ms = comp_snap.max_pool_wait_ms;
                    let pool_exhaustion_mf_retained = comp_snap.pool_exhaustion_mf_retained;
                    let pool_exhaustion_gpu_pending = comp_snap.pool_exhaustion_gpu_pending;
                    let pool_total_retries = comp_snap.pool_total_retries;
                    let pool_max_attempts = comp_snap.pool_max_attempts;
                    let pool_max_single_sleep_ms = comp_snap.pool_max_single_sleep_ms;
                    let pool_timed_out_max_wait_ms = comp_snap.pool_timed_out_max_wait_ms;

                    let avg_cpu_upload_ms = if upload_ms_count > 0 {
                        upload_ms_sum / upload_ms_count as f64
                    } else {
                        0.0
                    };
                    let avg_compositor_dispatch_ms = if compositor_dispatch_count > 0 {
                        compositor_dispatch_ms_sum / compositor_dispatch_count as f64
                    } else {
                        0.0
                    };
                    let avg_encoder_write_ms = if mf_submitted_frames > 0 {
                        encoder_write_ms_sum / mf_submitted_frames as f64
                    } else {
                        0.0
                    };

                    let cam_reader_snapshot = webcam_reader_clone.as_ref().map(|r| (r.stats(), r.state()));
                    let (webcam_captured_frames, webcam_actual_fps, runtime_webcam_err) = match cam_reader_snapshot {
                        Some((ws, wstate)) => {
                            let err = ws.last_error.or_else(|| match wstate {
                                WebcamState::PermissionDenied => Some("Camera permission denied".to_string()),
                                WebcamState::DeviceUnavailable => Some("Camera device unavailable or disconnected".to_string()),
                                WebcamState::Failed(m) => Some(m),
                                _ => None,
                            });
                            (ws.total_frames_captured, ws.actual_fps, err)
                        }
                        None => (0, 0.0, None),
                    };
                    let final_webcam_error = webcam_startup_error_clone.or(runtime_webcam_err);

                    // Release compositor GPU pool & shaders explicitly after finalization
                    drop(pip_compositor);

                    Ok(RecordingStats {
                        wgc_delivered_frames,
                        producer_accepted_frames,
                        queue_rejected_frames,
                        pacing_dropped_frames,
                        mf_submitted_frames,
                        total_frames,
                        dropped_frames: dropped_frames + pool_exhaustion_dropped_frames,
                        duration_secs,
                        timeline_duration_secs,
                        wall_clock_secs,
                        average_fps,
                        min_fps: effective_min_fps,
                        output_bitrate_bps,
                        file_size_bytes,
                        encoder_init_ms,
                        encoder_finalize_ms,
                        initial_ram_bytes,
                        peak_ram_bytes,
                        final_ram_bytes,
                        private_bytes,
                        cpu_user_ms,
                        cpu_kernel_ms,
                        output_path: out_path_clone,
                        audio_sample_count,
                        recording_start_qpc_100ns: master_start_qpc_100ns,
                        stop_qpc_100ns,
                        cumulative_paused_100ns: cum_paused,
                        active_stop_qpc_100ns: active_stop_100ns,
                        qpc_frequency: qpc_freq,
                        max_audio_frames,
                        video_final_presentation_100ns,
                        audio_valid_pcm_endpoint_100ns,
                        audio_valid_pcm_frames,
                        audio_aac_padded_frames,
                        pause_records: pause_records_list,
                        webcam_enabled: webcam_enabled_flag,
                        webcam_device_name: webcam_device_name_clone,
                        webcam_captured_frames,
                        webcam_actual_fps,
                        webcam_uploads,
                        webcam_upload_skips,
                        pip_fresh_frames,
                        pip_held_recent_frames,
                        pip_stale_skips,
                        pip_unavailable_skips,
                        pool_exhaustion_dropped_frames,
                        peak_pool_occupancy,
                        max_slot_retention_ms,
                        avg_cpu_upload_ms,
                        avg_compositor_dispatch_ms,
                        max_compositor_dispatch_ms,
                        avg_encoder_write_ms,
                        webcam_error: final_webcam_error,
                        logical_cores,
                        system_cpu_pct,
                        video_thread_cpu_ms,
                        webcam_thread_cpu_ms: 0.0,
                        webcam_read_sample_cpu_ms: 0.0,
                        webcam_read_sample_wall_ms: 0.0,
                        webcam_copy_2d_ms: 0.0,
                        webcam_arc_alloc_ms: 0.0,
                        pool_total_acquires,
                        pool_contended_acquires,
                        pool_wait_ms_sum,
                        max_pool_wait_ms,
                        pool_exhaustion_mf_retained,
                        pool_exhaustion_gpu_pending,
                        pool_total_retries,
                        pool_max_attempts,
                        pool_max_single_sleep_ms,
                        pool_timed_out_max_wait_ms,
                        non_monotonic_pts_count,
                    })
                });

                let _ = completion_tx.send(stats_result);
            })
            .map_err(|e| AppError::Encoder(format!("Failed to spawn encoder thread: {:?}", e)))?;

        // Wait synchronously for encoder initialization so failures surface immediately at start()
        let init_outcome = match init_rx.recv_timeout(Duration::from_secs(15)) {
            Ok(res) => res,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                Err(AppError::Encoder("Encoder initialization timed out after 15s".to_string()))
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err(AppError::Encoder("Encoder thread disconnected during initialization".to_string()))
            }
        };

        if let Err(init_err) = init_outcome {
            capture.stop();
            if let Some(mut audio) = audio_subsystem {
                let _ = audio.stop();
            }
            if let Some(mut cam) = webcam_session_opt {
                let _ = cam.stop();
            }
            if let Some(coord) = camera_coordinator {
                let _ = coord.release_recording();
            }
            let _ = encoder_handle.join();
            let _ = std::fs::remove_file(&staging_path_buf);
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
            return Err(init_err);
        }

        Ok(Self {
            capture,
            encoder_handle: Some(encoder_handle),
            encoder_tx: frame_tx,
            completion_rx,
            stop_flag,
            pause_flag,
            pause_start_qpc,
            total_paused_100ns,
            active_stop_qpc_100ns,
            master_start_qpc_100ns,
            pause_records,
            output_path: output_path_buf,
            staging_path: staging_path_buf,
            audio_subsystem,
            webcam_session: webcam_session_opt,
            webcam_coordinator: camera_coordinator,
            webcam_enabled: webcam_config.enabled,
            webcam_enabled_live,
            show_webcam,
            live_webcam_reader,
            webcam_device_name,
            webcam_startup_error,
        })
    }

    pub fn pause(&self) {
        if !self.pause_flag.swap(true, Ordering::SeqCst) {
            let now = query_qpc_100ns();
            self.pause_start_qpc.store(now, Ordering::SeqCst);
            screenrec_core::log_diagnostic("Recording paused.", &format!("QPC: {}", now));
        }
    }

    pub fn resume(&self) {
        if self.pause_flag.load(Ordering::SeqCst) {
            let now = query_qpc_100ns();
            let start = self.pause_start_qpc.swap(0, Ordering::SeqCst);
            if start > 0 && now > start {
                let delta = now - start;
                self.total_paused_100ns.fetch_add(delta, Ordering::SeqCst);
                if let Ok(mut records) = self.pause_records.lock() {
                    records.push(PauseRecord {
                        pause_start_qpc_100ns: start,
                        resume_qpc_100ns: now,
                        duration_100ns: delta,
                    });
                }
                screenrec_core::log_diagnostic(
                    "Recording resumed.",
                    &format!("Pause delta: {:.2} ms, cumulative: {:.2} ms", delta as f64 / 10_000.0, self.total_paused_100ns.load(Ordering::Relaxed) as f64 / 10_000.0),
                );
            }
            self.pause_flag.store(false, Ordering::SeqCst);
        }
    }

    pub fn cancel(mut self) -> AppResult<()> {
        screenrec_core::log_diagnostic(
            "Recording cancel requested.",
            "Halting capture session and discarding partial recording",
        );

        let stop_qpc = query_qpc_100ns();
        if self.pause_flag.load(Ordering::SeqCst) {
            let start = self.pause_start_qpc.swap(0, Ordering::SeqCst);
            if start > 0 && stop_qpc > start {
                let delta = stop_qpc - start;
                self.total_paused_100ns.fetch_add(delta, Ordering::SeqCst);
                if let Ok(mut records) = self.pause_records.lock() {
                    records.push(PauseRecord {
                        pause_start_qpc_100ns: start,
                        resume_qpc_100ns: stop_qpc,
                        duration_100ns: delta,
                    });
                }
            }
        }
        let total_paused = self.total_paused_100ns.load(Ordering::SeqCst);
        let active_stop = (stop_qpc - self.master_start_qpc_100ns).saturating_sub(total_paused);
        self.active_stop_qpc_100ns.store(active_stop, Ordering::SeqCst);

        self.stop_flag.store(true, Ordering::SeqCst);

        // 1. Stop capture engine
        self.capture.stop();

        // 2. Stop audio subsystem
        if let Some(mut audio) = self.audio_subsystem.take() {
            let _ = audio.stop();
        }

        // 2b. Stop webcam capture session if active (bounded shutdown, does NOT call MFShutdown)
        if let Some(mut cam) = self.webcam_session.take() {
            let _ = cam.stop();
        }
        if let Some(coord) = self.webcam_coordinator.take() {
            let _ = coord.release_recording();
        }

        // 3. Dispatch cancel message to encoder
        let _ = self.encoder_tx.send_timeout(CaptureMessage::Cancel, Duration::from_millis(500));

        // 4. Drain completion receiver with 5s timeout
        let _ = self.completion_rx.recv_timeout(Duration::from_secs(5));

        // 5. Safely join encoder thread
        if let Some(handle) = self.encoder_handle.take() {
            let _ = handle.join();
        }

        // 6. Clean up partial staging file if it exists (never touch final output_path)
        if self.staging_path.exists() {
            let _ = std::fs::remove_file(&self.staging_path);
        }

        // Restore normal power management
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }

        screenrec_core::log_diagnostic(
            "Recording cancelled.",
            &format!("Partial output discarded: {:?}", self.output_path),
        );

        Ok(())
    }

    pub fn set_mic_muted(&self, muted: bool) {
        if let Some(ref a) = self.audio_subsystem {
            a.set_mic_muted(muted);
        }
    }

    pub fn set_sys_muted(&self, muted: bool) {
        if let Some(ref a) = self.audio_subsystem {
            a.set_sys_muted(muted);
        }
    }

    pub fn set_mic_volume(&self, vol: f32) {
        if let Some(ref a) = self.audio_subsystem {
            a.set_mic_volume(vol);
        }
    }

    pub fn set_sys_volume(&self, vol: f32) {
        if let Some(ref a) = self.audio_subsystem {
            a.set_sys_volume(vol);
        }
    }

    pub fn set_show_webcam(&self, show: bool) {
        self.show_webcam.store(show, Ordering::Release);
    }

    pub fn set_webcam_enabled(&self, enabled: bool, config: &WebcamConfig) -> bool {
        if enabled {
            let already_has_reader = self
                .live_webcam_reader
                .lock()
                .map(|g| g.is_some())
                .unwrap_or(false);
            if already_has_reader {
                self.webcam_enabled_live.store(true, Ordering::Release);
                self.show_webcam.store(true, Ordering::Release);
                return true;
            }
            if let Some(ref coord) = self.webcam_coordinator {
                let acq = coord.acquire_for_recording(
                    config.device_id.as_deref(),
                    None,
                    None,
                    None,
                );
                if let Some(reader) = acq.reader {
                    if let Ok(mut g) = self.live_webcam_reader.lock() {
                        *g = Some(reader);
                    }
                    self.webcam_enabled_live.store(true, Ordering::Release);
                    self.show_webcam.store(true, Ordering::Release);
                    return true;
                } else if let Some(err) = acq.startup_error {
                    eprintln!("[Webcam] Failed to enable webcam mid-recording: {}", err);
                }
            }
            false
        } else {
            self.webcam_enabled_live.store(false, Ordering::Release);
            if let Ok(mut g) = self.live_webcam_reader.lock() {
                *g = None;
            }
            if let Some(ref coord) = self.webcam_coordinator {
                coord.release_recording();
            }
            false
        }
    }

    pub fn is_audio_device_lost(&self) -> bool {
        self.audio_subsystem.as_ref().map(|a| a.is_any_device_lost()).unwrap_or(false)
    }

    pub fn try_recover_audio(&mut self, device_type: AudioDeviceType, device_id: Option<String>) -> Result<bool, String> {
        if let Some(ref mut audio) = self.audio_subsystem {
            match device_type {
                AudioDeviceType::Microphone => audio.try_recover_microphone(device_id),
                AudioDeviceType::SystemAudio => audio.try_recover_system_audio(device_id),
            }
        } else {
            Err("No audio subsystem active on this recording session".to_string())
        }
    }

    pub fn stop(mut self) -> AppResult<RecordingStats> {
        screenrec_core::log_diagnostic(
            "Recording stop requested.",
            "Stopping capture session and dispatching stop signal to encoder",
        );

        let stop_qpc = query_qpc_100ns();
        if self.pause_flag.load(Ordering::SeqCst) {
            let start = self.pause_start_qpc.swap(0, Ordering::SeqCst);
            if start > 0 && stop_qpc > start {
                let delta = stop_qpc - start;
                self.total_paused_100ns.fetch_add(delta, Ordering::SeqCst);
                if let Ok(mut records) = self.pause_records.lock() {
                    records.push(PauseRecord {
                        pause_start_qpc_100ns: start,
                        resume_qpc_100ns: stop_qpc,
                        duration_100ns: delta,
                    });
                }
            }
        }
        let total_paused = self.total_paused_100ns.load(Ordering::SeqCst);
        let active_stop = (stop_qpc - self.master_start_qpc_100ns).saturating_sub(total_paused);
        self.active_stop_qpc_100ns.store(active_stop, Ordering::SeqCst);

        self.stop_flag.store(true, Ordering::SeqCst);

        // 1. Stop capture engine
        self.capture.stop();

        // 2. Stop audio subsystem (flushes all captured audio into mixer output channel)
        if let Some(mut audio) = self.audio_subsystem.take() {
            let _ = audio.stop();
        }

        // 3. Send explicit stop signal to encoder with bounded timeout
        let _ = self.encoder_tx.send_timeout(CaptureMessage::Stop, Duration::from_millis(500));

        // 4. Await encoder completion with explicit timeout (240 seconds for large files)
        let stats_result = match self.completion_rx.recv_timeout(Duration::from_secs(240)) {
            Ok(res) => res,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                Err(AppError::Encoder("Encoder finalization timed out (exceeded 240s timeout)".to_string()))
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err(AppError::Encoder("Encoder thread disconnected unexpectedly".to_string()))
            }
        };

        // 5. Safely join encoder thread
        if let Some(handle) = self.encoder_handle.take() {
            let _ = handle.join();
        }

        // 6. Stop webcam capture worker cleanly and merge final camera metrics
        let mut final_stats = stats_result;
        let final_cam_stats = if let Some(mut cam) = self.webcam_session.take() {
            Some(cam.stop())
        } else if let Some(coord) = self.webcam_coordinator.take() {
            coord.release_recording()
        } else {
            None
        };
        if let Some(w_stats) = final_cam_stats {
            if let Ok(ref mut st) = final_stats {
                st.webcam_captured_frames = w_stats.total_frames_captured;
                st.webcam_actual_fps = w_stats.actual_fps;
                st.webcam_thread_cpu_ms = w_stats.thread_cpu_user_ms + w_stats.thread_cpu_kernel_ms;
                st.webcam_read_sample_cpu_ms = w_stats.read_sample_cpu_ms_sum;
                st.webcam_read_sample_wall_ms = w_stats.read_sample_wall_ms_sum;
                st.webcam_copy_2d_ms = w_stats.copy_2d_ms_sum;
                st.webcam_arc_alloc_ms = w_stats.arc_alloc_ms_sum;
                if st.webcam_error.is_none() {
                    st.webcam_error = w_stats.last_error;
                }
            }
        }

        // Restore normal power management
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }

        final_stats
    }

    pub fn output_path(&self) -> &Path {
        &self.output_path
    }
}

impl Drop for ActiveRecording {
    fn drop(&mut self) {
        if let Some(coord) = self.webcam_coordinator.take() {
            let _ = coord.release_recording();
        }
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_staging_path_and_destination_validation_preserves_existing() {
        let tmp = std::env::temp_dir().join(format!("osr_rec_stage_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let existing = tmp.join("existing_recording.mp4");
        std::fs::write(&existing, b"existing_valid_mp4_content_preserved").unwrap();

        let staging = make_recording_staging_path(&existing);
        assert_eq!(staging.file_name().unwrap().to_str().unwrap(), "existing_recording.partial.mp4");
        assert!(screenrec_core::library::is_partial_staging_filename(
            staging.file_name().unwrap().to_str().unwrap()
        ));

        // Destination validation must refuse to overwrite existing MP4
        let dup_err = validate_recording_destination(&existing);
        assert!(dup_err.is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), b"existing_valid_mp4_content_preserved");

        // Missing parent directory must fail immediately
        let missing_dir_out = tmp.join("does_not_exist").join("rec.mp4");
        assert!(validate_recording_destination(&missing_dir_out).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_commit_staged_recording_cleanup_and_atomic_commit() {
        let tmp = std::env::temp_dir().join(format!("osr_rec_commit_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Incomplete (<32 bytes) staging file must be cleaned up and never appear at final path
        let final_bad = tmp.join("bad_rec.mp4");
        let stage_bad = make_recording_staging_path(&final_bad);
        std::fs::write(&stage_bad, b"tiny").unwrap();
        assert!(commit_staged_recording(&stage_bad, &final_bad).is_err());
        assert!(!stage_bad.exists(), "Incomplete staging file should be removed");
        assert!(!final_bad.exists(), "Incomplete recording must not appear at final path");

        // 2. Valid staging file commits cleanly and removes .partial.mp4
        let final_ok = tmp.join("good_rec.mp4");
        let stage_ok = make_recording_staging_path(&final_ok);
        let payload = vec![0xABu8; 128];
        std::fs::write(&stage_ok, &payload).unwrap();
        let size = commit_staged_recording(&stage_ok, &final_ok).unwrap();
        assert_eq!(size, 128);
        assert!(!stage_ok.exists());
        assert!(final_ok.exists());

        // 3. Attempting to commit over an existing file fails safely and cleans staging
        let stage_dup = tmp.join("dup.partial.mp4");
        std::fs::write(&stage_dup, &payload).unwrap();
        assert!(commit_staged_recording(&stage_dup, &final_ok).is_err());
        assert!(!stage_dup.exists());
        assert_eq!(std::fs::read(&final_ok).unwrap(), payload);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_encoder_init_failure_surfaces_immediately_without_leaving_partial_mp4() {
        let tmp = std::env::temp_dir().join(format!("osr_rec_init_fail_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Missing directory fails immediately at start()
        let missing_out = tmp.join("nonexistent_dir").join("fail.mp4");
        let res_missing = ActiveRecording::start(&missing_out, CaptureTarget::PrimaryMonitor, None, 30);
        assert!(res_missing.is_err());
        assert!(!missing_out.exists());

        // 2. Force Mp4VideoEncoder::create_with_audio to fail inside video-encoder-thread
        //    by pre-creating a read-only file at the staging path (passes destination pre-check,
        //    fails MFCreateSinkWriterFromURL with ACCESS_DENIED on background thread).
        let invalid_out = tmp.join("encoder_init_fail.mp4");
        let staging_ro = make_recording_staging_path(&invalid_out);
        std::fs::write(&staging_ro, b"locked").unwrap();
        let mut perms = std::fs::metadata(&staging_ro).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&staging_ro, perms).unwrap();

        let vcfg = VideoConfig::default();
        let res_bad_video = ActiveRecording::start_with_video_and_audio(
            &invalid_out,
            CaptureTarget::PrimaryMonitor,
            None,
            &vcfg,
            None,
        );
        // Restore writable so cleanup succeeds
        if staging_ro.exists() {
            let mut p = std::fs::metadata(&staging_ro).unwrap().permissions();
            p.set_readonly(false);
            let _ = std::fs::set_permissions(&staging_ro, p);
        }
        assert!(res_bad_video.is_err(), "Encoder init failure must surface immediately at start()");
        assert!(!invalid_out.exists(), "Failed start must not create final .mp4");

        // 3. Same encoder init failure with audio enabled also fails immediately
        let invalid_audio_out = tmp.join("encoder_init_fail_av.mp4");
        let staging_av_ro = make_recording_staging_path(&invalid_audio_out);
        std::fs::write(&staging_av_ro, b"locked").unwrap();
        let mut perms_av = std::fs::metadata(&staging_av_ro).unwrap().permissions();
        perms_av.set_readonly(true);
        std::fs::set_permissions(&staging_av_ro, perms_av).unwrap();

        let audio_cfg = AudioRecordingConfig {
            record_microphone: false,
            record_system_audio: true,
            ..AudioRecordingConfig::default()
        };
        let res_bad_av = ActiveRecording::start_with_video_and_audio(
            &invalid_audio_out,
            CaptureTarget::PrimaryMonitor,
            None,
            &vcfg,
            Some(audio_cfg),
        );
        if staging_av_ro.exists() {
            let mut p = std::fs::metadata(&staging_av_ro).unwrap().permissions();
            p.set_readonly(false);
            let _ = std::fs::set_permissions(&staging_av_ro, p);
        }
        assert!(res_bad_av.is_err(), "Audio-enabled encoder init failure must surface immediately");
        assert!(!invalid_audio_out.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
