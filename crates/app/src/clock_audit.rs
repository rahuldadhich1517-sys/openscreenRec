#![allow(dead_code)]
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};
use screenrec_audio::{AudioCaptureConfig, AudioCaptureSession, AudioDeviceEnumerator, AudioDeviceType};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

#[derive(Debug, Clone)]
pub struct ClockMeasurementSummary {
    pub device_name: String,
    pub device_type: AudioDeviceType,
    pub nominal_sample_rate: u32,
    pub total_packets: usize,
    pub total_frames: u64,
    pub elapsed_wall_clock_s: f64,
    pub elapsed_wasapi_qpc_s: f64,
    pub elapsed_arrival_qpc_s: f64,
    pub device_position_frames: u64,
    pub measured_rate_hz: f64,
    pub standard_error_hz: f64,
    pub r_squared: f64,
    pub drift_ppm: f64,
    pub uncertainty_ppm_95ci: f64,
    pub discontinuity_count: u64,
    pub total_missing_frames: i64,
    pub silent_packets: u64,
    pub min_window_rate_hz: f64,
    pub max_window_rate_hz: f64,
}

pub fn measure_wasapi_physical_clock(
    device_type: AudioDeviceType,
    duration_secs: u64,
    csv_output: Option<&Path>,
) -> Result<ClockMeasurementSummary, String> {
    let enumerator = AudioDeviceEnumerator::new()
        .map_err(|e| format!("Failed to create audio device enumerator: {}", e))?;

    let default_dev = enumerator.get_default_device(device_type)
        .map_err(|e| format!("Failed to get default device for {:?}: {}", device_type, e))?;

    let device_name = default_dev.name.clone();
    let nominal_rate = default_dev.mix_format
        .as_ref()
        .map(|f| f.sample_rate)
        .unwrap_or(48000);

    println!("===========================================================");
    println!(" WASAPI PHYSICAL CLOCK DRIFT MEASUREMENT ENGINE           ");
    println!(" Device: {} ({:?})", device_name, device_type);
    println!(" Nominal Sample Rate: {} Hz", nominal_rate);
    println!(" Target Duration:     {} seconds", duration_secs);
    println!("===========================================================");

    let config = AudioCaptureConfig {
        device_type,
        device_id: None,
        buffer_duration_ms: 50,
        channel_capacity: 512,
    };

    let mut session = AudioCaptureSession::start(config)
        .map_err(|e| format!("Failed to start AudioCaptureSession: {}", e))?;

    let packet_rx = session.packet_receiver().clone();

    let mut qpf: i64 = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut qpf);
    }
    let qpf_f64 = qpf as f64;

    struct SamplePoint {
        idx: usize,
        arrival_qpc_s: f64,
        wasapi_qpc_s: f64,
        dev_pos: f64,
        frames: u32,
        is_silent: bool,
        is_discontinuity: bool,
    }

    let mut points: Vec<SamplePoint> = Vec::with_capacity((duration_secs as usize) * 120);
    let mut discontinuity_count = 0u64;
    let mut total_missing_frames = 0i64;
    let mut silent_packets = 0u64;

    let start_instant = Instant::now();
    let target_duration = Duration::from_secs(duration_secs);

    let mut base_wasapi_qpc_100ns: Option<i64> = None;
    let mut base_arrival_qpc: Option<i64> = None;
    let mut base_dev_pos: Option<u64> = None;

    let mut prev_dev_pos: Option<u64> = None;
    let mut prev_frames: u32 = 0;

    let mut next_report_secs = 10u64;

    while start_instant.elapsed() < target_duration {
        match packet_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(pkt) => {
                let mut raw_arrival: i64 = 0;
                unsafe {
                    let _ = QueryPerformanceCounter(&mut raw_arrival);
                }

                if pkt.flags.is_silent {
                    silent_packets += 1;
                }

                let wasapi_qpc = pkt.timestamp.qpc_100ns;
                let dev_pos = pkt.timestamp.device_position;

                let b_wasapi = *base_wasapi_qpc_100ns.get_or_insert(wasapi_qpc);
                let b_arrival = *base_arrival_qpc.get_or_insert(raw_arrival);
                let b_dev = *base_dev_pos.get_or_insert(dev_pos);

                // Check continuity in hardware device positions
                if let Some(prev) = prev_dev_pos {
                    let expected = prev + prev_frames as u64;
                    if dev_pos != expected {
                        let diff = dev_pos as i64 - expected as i64;
                        discontinuity_count += 1;
                        total_missing_frames += diff;
                        println!(
                            "  [WARN] Device position gap at pkt #{}: expected {}, got {} (gap: {} frames)",
                            points.len(), expected, dev_pos, diff
                        );
                    }
                }
                prev_dev_pos = Some(dev_pos);
                prev_frames = pkt.frame_count;

                let arrival_s = (raw_arrival - b_arrival) as f64 / qpf_f64;
                let wasapi_s = (wasapi_qpc - b_wasapi) as f64 / 10_000_000.0;
                let rel_dev_pos = (dev_pos - b_dev) as f64;

                points.push(SamplePoint {
                    idx: points.len(),
                    arrival_qpc_s: arrival_s,
                    wasapi_qpc_s: wasapi_s,
                    dev_pos: rel_dev_pos,
                    frames: pkt.frame_count,
                    is_silent: pkt.flags.is_silent,
                    is_discontinuity: pkt.flags.is_data_discontinuity,
                });

                if start_instant.elapsed().as_secs() >= next_report_secs {
                    let elapsed = start_instant.elapsed().as_secs();
                    let current_rate = if wasapi_s > 0.0 { rel_dev_pos / wasapi_s } else { nominal_rate as f64 };
                    let current_ppm = ((current_rate - nominal_rate as f64) / nominal_rate as f64) * 1e6;
                    println!(
                        "  [{:>3}s / {}s] Pkts: {}, Frames: {}, Rate: {:.3} Hz ({:+.1} ppm)",
                        elapsed, duration_secs, points.len(), rel_dev_pos as u64, current_rate, current_ppm
                    );
                    next_report_secs += 30;
                }
            }
            Err(_) => {
                // Timeout waiting for packet (system audio loopback can be idle when no audio is playing)
            }
        }
    }

    let stats = session.stop();
    let wall_clock_s = start_instant.elapsed().as_secs_f64();

    if points.len() < 10 {
        return Err(format!("Insufficient packets captured ({} packets). Audio stream may be inactive.", points.len()));
    }

    // Export CSV if requested
    if let Some(csv_path) = csv_output {
        if let Ok(mut f) = File::create(csv_path) {
            let _ = writeln!(f, "packet_idx,arrival_qpc_s,wasapi_qpc_s,dev_pos,frames,is_silent,is_discontinuity");
            for p in &points {
                let _ = writeln!(
                    f,
                    "{},{:.7},{:.7},{:.1},{},{},{}",
                    p.idx, p.arrival_qpc_s, p.wasapi_qpc_s, p.dev_pos, p.frames, p.is_silent as u8, p.is_discontinuity as u8
                );
            }
            println!("  [CSV Exported] Full packet trace written to {:?}", csv_path);
        }
    }

    // Perform OLS linear regression: y (dev_pos) = R * x (wasapi_qpc_s) + C
    let n = points.len() as f64;
    let sum_x: f64 = points.iter().map(|p| p.wasapi_qpc_s).sum();
    let sum_y: f64 = points.iter().map(|p| p.dev_pos).sum();
    let mean_x = sum_x / n;
    let mean_y = sum_y / n;

    let mut s_xx = 0.0f64;
    let mut s_yy = 0.0f64;
    let mut s_xy = 0.0f64;

    for p in &points {
        let dx = p.wasapi_qpc_s - mean_x;
        let dy = p.dev_pos - mean_y;
        s_xx += dx * dx;
        s_yy += dy * dy;
        s_xy += dx * dy;
    }

    let measured_rate = s_xy / s_xx;
    let ss_res = (s_yy - measured_rate * s_xy).max(0.0);
    let se_slope = if n > 2.0 && s_xx > 0.0 {
        (ss_res / ((n - 2.0) * s_xx)).sqrt()
    } else {
        0.0
    };
    let r_squared = if s_yy > 0.0 { 1.0 - (ss_res / s_yy) } else { 1.0 };

    let drift_ppm = ((measured_rate - nominal_rate as f64) / nominal_rate as f64) * 1e6;
    let uncertainty_ppm_95ci = (1.96 * se_slope / nominal_rate as f64) * 1e6;

    // Sliding window drift stability check (30-second windows)
    let window_size = 3000; // ~30 seconds at 100 packets/sec
    let mut min_win_rate = measured_rate;
    let mut max_win_rate = measured_rate;

    if points.len() > window_size {
        for start_idx in (0..points.len() - window_size).step_by(1000) {
            let win = &points[start_idx..start_idx + window_size];
            let dt = win.last().unwrap().wasapi_qpc_s - win.first().unwrap().wasapi_qpc_s;
            let df = win.last().unwrap().dev_pos - win.first().unwrap().dev_pos;
            if dt > 0.0 {
                let win_rate = df / dt;
                if win_rate < min_win_rate { min_win_rate = win_rate; }
                if win_rate > max_win_rate { max_win_rate = win_rate; }
            }
        }
    }

    let last_p = points.last().unwrap();

    let summary = ClockMeasurementSummary {
        device_name,
        device_type,
        nominal_sample_rate: nominal_rate,
        total_packets: points.len(),
        total_frames: stats.frames_captured,
        elapsed_wall_clock_s: wall_clock_s,
        elapsed_wasapi_qpc_s: last_p.wasapi_qpc_s,
        elapsed_arrival_qpc_s: last_p.arrival_qpc_s,
        device_position_frames: last_p.dev_pos as u64,
        measured_rate_hz: measured_rate,
        standard_error_hz: se_slope,
        r_squared,
        drift_ppm,
        uncertainty_ppm_95ci,
        discontinuity_count,
        total_missing_frames,
        silent_packets,
        min_window_rate_hz: min_win_rate,
        max_window_rate_hz: max_win_rate,
    };

    println!("\n===========================================================");
    println!(" PHYSICAL AUDIO CLOCK MEASUREMENT RESULTS                 ");
    println!("===========================================================");
    println!(" Nominal Sample Rate:         {} Hz", summary.nominal_sample_rate);
    println!(" Total Packets Captured:      {}", summary.total_packets);
    println!(" Total Audio Frames:          {}", summary.total_frames);
    println!(" Device Position Advance:     {} frames", summary.device_position_frames);
    println!(" WASAPI QPC Elapsed Time:     {:.6} s", summary.elapsed_wasapi_qpc_s);
    println!(" Wall-Clock Elapsed Time:     {:.6} s", summary.elapsed_wall_clock_s);
    println!(" --- Linear Regression Fit ---");
    println!(" Measured Clock Rate:         {:.6} Hz (SE: ±{:.6} Hz)", summary.measured_rate_hz, summary.standard_error_hz);
    println!(" Goodness of Fit (R²):        {:.10}", summary.r_squared);
    println!(" Relative Clock Drift:        {:+.3} ppm (±{:.3} ppm 95% CI)", summary.drift_ppm, summary.uncertainty_ppm_95ci);
    println!(" --- Stability & Anomalies ---");
    println!(" Windowed Rate Range:         {:.4} Hz - {:.4} Hz", summary.min_window_rate_hz, summary.max_window_rate_hz);
    println!(" Device Position Discont:     {} events (total: {} frames)", summary.discontinuity_count, summary.total_missing_frames);
    println!(" Silent Packets:              {}", summary.silent_packets);
    println!("===========================================================");

    Ok(summary)
}
