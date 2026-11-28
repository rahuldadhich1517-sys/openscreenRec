use crate::device::*;
use crate::types::*;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::*;

pub const AUDCLNT_STREAMFLAGS_EVENTCALLBACK_VAL: u32 = 0x00040000;
pub const AUDCLNT_STREAMFLAGS_LOOPBACK_VAL: u32 = 0x00020000;

#[derive(Debug, Clone, Default)]
pub struct AudioCaptureStats {
    pub packets_captured: u64,
    pub frames_captured: u64,
    pub bytes_captured: u64,
    pub silent_packets: u64,
    pub discontinuities: u64,
    pub timestamp_errors: u64,
    pub duration_ms: u64,
}

pub struct AudioCaptureSession {
    config: AudioCaptureConfig,
    device: AudioDevice,
    format: AudioFormat,
    packet_rx: Receiver<AudioPacket>,
    stop_signal: Arc<AtomicBool>,
    device_lost: Arc<AtomicBool>,
    worker_handle: Option<thread::JoinHandle<AudioCaptureStats>>,
}

impl AudioCaptureSession {
    /// Start an audio capture session for microphone or system audio loopback.
    pub fn start(config: AudioCaptureConfig) -> AudioResult<Self> {
        let enumerator = AudioDeviceEnumerator::new()?;

        // Resolve device
        let device_info = if let Some(ref id) = config.device_id {
            enumerator
                .enumerate_devices(config.device_type)?
                .into_iter()
                .find(|d| &d.id == id)
                .ok_or_else(|| {
                    AudioCaptureError::DeviceNotFound(format!(
                        "Device '{}' not found in active list",
                        id
                    ))
                })?
        } else {
            enumerator.get_default_device(config.device_type)?
        };

        let format = device_info.mix_format.clone().ok_or_else(|| {
            AudioCaptureError::FormatNotSupported(format!(
                "No supported mix format for device '{}'",
                device_info.name
            ))
        })?;

        let (packet_tx, packet_rx) = bounded(config.channel_capacity.max(32));
        let stop_signal = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_signal);

        let device_lost = Arc::new(AtomicBool::new(false));
        let device_lost_clone = Arc::clone(&device_lost);

        let device_id_str = device_info.id.clone();
        let device_type = config.device_type;
        let buffer_duration_ms = config.buffer_duration_ms;
        let thread_format = format.clone();

        let worker_handle = thread::Builder::new()
            .name(format!(
                "screenrec-audio-{}",
                match device_type {
                    AudioDeviceType::Microphone => "mic",
                    AudioDeviceType::SystemAudio => "sys",
                }
            ))
            .spawn(move || {
                run_capture_worker(
                    device_id_str,
                    device_type,
                    buffer_duration_ms,
                    thread_format,
                    packet_tx,
                    stop_clone,
                    device_lost_clone,
                )
            })
            .map_err(|e| {
                AudioCaptureError::CaptureLoop(format!("Failed to spawn worker thread: {}", e))
            })?;

        Ok(Self {
            config,
            device: device_info,
            format,
            packet_rx,
            stop_signal,
            device_lost,
            worker_handle: Some(worker_handle),
        })
    }

    pub fn config(&self) -> &AudioCaptureConfig {
        &self.config
    }

    pub fn device(&self) -> &AudioDevice {
        &self.device
    }

    pub fn format(&self) -> &AudioFormat {
        &self.format
    }

    pub fn packet_receiver(&self) -> &Receiver<AudioPacket> {
        &self.packet_rx
    }

    pub fn is_running(&self) -> bool {
        !self.stop_signal.load(Ordering::SeqCst)
    }

    /// Check if the physical audio device was disconnected or invalidated.
    pub fn is_device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) -> AudioCaptureStats {
        self.stop_signal.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker_handle.take() {
            handle.join().unwrap_or_default()
        } else {
            AudioCaptureStats::default()
        }
    }
}

impl Drop for AudioCaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_capture_worker(
    device_id: String,
    device_type: AudioDeviceType,
    buffer_duration_ms: u32,
    audio_format: AudioFormat,
    packet_tx: Sender<AudioPacket>,
    stop_signal: Arc<AtomicBool>,
    device_lost: Arc<AtomicBool>,
) -> AudioCaptureStats {
    let mut stats = AudioCaptureStats::default();
    let start_time = Instant::now();

    // Ensure COM on worker thread
    let _ = ensure_com_initialized();

    unsafe {
        let enumerator: windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
        let enumerator = match enumerator {
            Ok(e) => e,
            Err(err) => {
                eprintln!("[AudioCapture] CoCreateInstance failed on worker: {}", err);
                device_lost.store(true, Ordering::Relaxed);
                CoUninitialize();
                return stats;
            }
        };

        let hstring_id = HSTRING::from(device_id.as_str());
        let device = match enumerator.GetDevice(&hstring_id) {
            Ok(d) => d,
            Err(err) => {
                eprintln!(
                    "[AudioCapture] GetDevice('{}') failed on worker: {}",
                    device_id, err
                );
                device_lost.store(true, Ordering::Relaxed);
                CoUninitialize();
                return stats;
            }
        };

        let client: windows::core::Result<IAudioClient> = device.Activate(CLSCTX_ALL, None);
        let client = match client {
            Ok(c) => c,
            Err(err) => {
                eprintln!("[AudioCapture] Device activate failed on worker: {}", err);
                device_lost.store(true, Ordering::Relaxed);
                CoUninitialize();
                return stats;
            }
        };

        let pwfx = match client.GetMixFormat() {
            Ok(f) => f,
            Err(err) => {
                eprintln!("[AudioCapture] GetMixFormat failed: {}", err);
                device_lost.store(true, Ordering::Relaxed);
                CoUninitialize();
                return stats;
            }
        };

        let h_event = match CreateEventW(None, false, false, None) {
            Ok(h) => h,
            Err(err) => {
                eprintln!("[AudioCapture] CreateEventW failed: {}", err);
                device_lost.store(true, Ordering::Relaxed);
                CoTaskMemFree(Some(pwfx as *const _));
                CoUninitialize();
                return stats;
            }
        };

        let stream_flags = match device_type {
            AudioDeviceType::Microphone => AUDCLNT_STREAMFLAGS_EVENTCALLBACK_VAL,
            AudioDeviceType::SystemAudio => {
                AUDCLNT_STREAMFLAGS_LOOPBACK_VAL | AUDCLNT_STREAMFLAGS_EVENTCALLBACK_VAL
            }
        };

        let hns_buffer_duration = (buffer_duration_ms as i64) * 10_000; // 100ns units

        if let Err(err) = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            stream_flags,
            hns_buffer_duration,
            0,
            pwfx,
            None,
        ) {
            eprintln!("[AudioCapture] client.Initialize failed: {}", err);
            device_lost.store(true, Ordering::Relaxed);
            let _ = CloseHandle(h_event);
            CoTaskMemFree(Some(pwfx as *const _));
            CoUninitialize();
            return stats;
        }

        if let Err(err) = client.SetEventHandle(h_event) {
            eprintln!("[AudioCapture] SetEventHandle failed: {}", err);
            device_lost.store(true, Ordering::Relaxed);
            let _ = CloseHandle(h_event);
            CoTaskMemFree(Some(pwfx as *const _));
            CoUninitialize();
            return stats;
        }

        let capture_client: windows::core::Result<IAudioCaptureClient> = client.GetService();
        let capture_client = match capture_client {
            Ok(cc) => cc,
            Err(err) => {
                eprintln!(
                    "[AudioCapture] GetService(IAudioCaptureClient) failed: {}",
                    err
                );
                device_lost.store(true, Ordering::Relaxed);
                let _ = CloseHandle(h_event);
                CoTaskMemFree(Some(pwfx as *const _));
                CoUninitialize();
                return stats;
            }
        };

        if let Err(err) = client.Start() {
            eprintln!("[AudioCapture] client.Start failed: {}", err);
            device_lost.store(true, Ordering::Relaxed);
            let _ = CloseHandle(h_event);
            CoTaskMemFree(Some(pwfx as *const _));
            CoUninitialize();
            return stats;
        }

        let mut qpf: i64 = 0;
        let _ = QueryPerformanceFrequency(&mut qpf);

        // Capture loop
        while !stop_signal.load(Ordering::Relaxed) {
            // Wait up to 50ms for event or timeout (loopback can be silent when no audio plays)
            let wait_res = WaitForSingleObject(h_event, 50);

            if stop_signal.load(Ordering::Relaxed) {
                break;
            }

            if wait_res == WAIT_OBJECT_0 || wait_res == WAIT_TIMEOUT {
                // Drain available packets
                loop {
                    let packet_size = match capture_client.GetNextPacketSize() {
                        Ok(sz) => sz,
                        Err(e) => {
                            // Device disconnected or invalidated (e.g. AUDCLNT_E_DEVICE_INVALIDATED 0x88890004)
                            eprintln!("[AudioCapture] Device '{}' failure / invalidated: {}", device_id, e);
                            device_lost.store(true, Ordering::Relaxed);
                            break;
                        }
                    };

                    if packet_size == 0 {
                        break;
                    }

                    let mut p_data: *mut u8 = core::ptr::null_mut();
                    let mut frames_read: u32 = 0;
                    let mut flags: u32 = 0;
                    let mut dev_pos: u64 = 0;
                    let mut qpc_pos: u64 = 0;

                    let hr = capture_client.GetBuffer(
                        &mut p_data,
                        &mut frames_read,
                        &mut flags,
                        Some(&mut dev_pos),
                        Some(&mut qpc_pos),
                    );

                    if hr.is_err() {
                        eprintln!("[AudioCapture] GetBuffer failed on device '{}': {:?}", device_id, hr);
                        device_lost.store(true, Ordering::Relaxed);
                        break;
                    }

                    if frames_read == 0 {
                        break;
                    }

                    let mut raw_qpc: i64 = 0;
                    let _ = QueryPerformanceCounter(&mut raw_qpc);

                    let packet_flags = AudioPacketFlags::from_wasapi_flags(flags);
                    if packet_flags.is_silent {
                        stats.silent_packets += 1;
                    }
                    if packet_flags.is_data_discontinuity {
                        stats.discontinuities += 1;
                    }
                    if packet_flags.is_timestamp_error {
                        stats.timestamp_errors += 1;
                    }

                    let byte_count = audio_format.frames_to_bytes(frames_read);
                    let mut data = vec![0u8; byte_count];

                    if !packet_flags.is_silent && !p_data.is_null() {
                        let src_slice = slice::from_raw_parts(p_data, byte_count);
                        data.copy_from_slice(src_slice);
                    }

                    let _ = capture_client.ReleaseBuffer(frames_read);

                    stats.packets_captured += 1;
                    stats.frames_captured += frames_read as u64;
                    stats.bytes_captured += byte_count as u64;

                    let timestamp = AudioTimestamp {
                        device_position: dev_pos,
                        qpc_100ns: qpc_pos as i64,
                        raw_qpc,
                        qpc_frequency: qpf,
                    };

                    let packet = AudioPacket {
                        data,
                        format: audio_format.clone(),
                        frame_count: frames_read,
                        timestamp,
                        flags: packet_flags,
                        device_type,
                    };

                    // Send to queue, drop packet if queue is full to avoid latency drift
                    if let Err(_) = packet_tx.try_send(packet) {
                        // Queue full or disconnected
                    }
                }
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(h_event);
        CoTaskMemFree(Some(pwfx as *const _));
        CoUninitialize();
    }

    stats.duration_ms = start_time.elapsed().as_millis() as u64;
    stats
}
