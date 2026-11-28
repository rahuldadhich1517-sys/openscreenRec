use screenrec_capture::{
    capture_webcam_snapshot, enumerate_webcams, CapturedImage, WebcamCaptureSession, WebcamState,
};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static TEST_CAMERA_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn test_webcam_enumeration_api() {
    let _lock = TEST_CAMERA_LOCK.lock().unwrap();
    let devices = enumerate_webcams().expect("enumerate_webcams must not fail");
    println!("Found {} webcam device(s)", devices.len());

    for (idx, dev) in devices.iter().enumerate() {
        println!(
            "Device #{}: name='{}', default={}, available={}, formats={}",
            idx,
            dev.name,
            dev.is_default,
            dev.is_available,
            dev.formats.len()
        );
        assert!(!dev.name.is_empty(), "Device friendly name must not be empty");
        assert!(!dev.id.is_empty(), "Device symbolic link must not be empty");

        for fmt in dev.formats.iter().take(5) {
            println!(
                "   -> {}x{} @ {:.1} fps [{}]",
                fmt.width, fmt.height, fmt.fps, fmt.subtype_name
            );
        }
    }
}

#[test]
fn test_webcam_snapshot_and_png_save() {
    let _lock = TEST_CAMERA_LOCK.lock().unwrap();
    let devices = enumerate_webcams().unwrap();
    if devices.is_empty() {
        println!("No cameras present on system, skipping snapshot test");
        return;
    }

    let dev = &devices[0];
    if !dev.is_available {
        println!("Camera '{}' is marked unavailable, skipping snapshot test", dev.name);
        return;
    }

    println!("Testing snapshot capture on '{}'...", dev.name);
    let snapshot = capture_webcam_snapshot(Some(&dev.id));
    match snapshot {
        Ok(frame) => {
            println!(
                "Snapshot successfully captured: {}x{} RGB32 (pitch: {} bytes, PTS: {}, QPC: {})",
                frame.width, frame.height, frame.row_pitch, frame.imf_pts_100ns, frame.qpc_receipt_100ns
            );
            assert!(frame.width > 0);
            assert!(frame.height > 0);
            assert_eq!(frame.data.len(), (frame.width * frame.height * 4) as usize);

            // Save sample snapshot as temporary PNG
            let temp_png = std::env::temp_dir().join("test_webcam_snapshot.png");
            let img = CapturedImage::new(frame.width, frame.height, frame.data.to_vec());
            let save_res = img.save_png(&temp_png);
            assert!(save_res.is_ok(), "Failed to save snapshot PNG");
            assert!(temp_png.exists());
            let file_size = std::fs::metadata(&temp_png).unwrap().len();
            println!("Saved sample webcam PNG to {:?} ({} bytes)", temp_png, file_size);
            assert!(file_size > 1000);
            let _ = std::fs::remove_file(&temp_png);
        }
        Err(e) => {
            println!("Warning: Snapshot capture returned error (possibly camera in use or permission denied): {:?}", e);
        }
    }
}

#[test]
fn test_webcam_capture_session_streaming_and_repeated_start_stop() {
    let _lock = TEST_CAMERA_LOCK.lock().unwrap();
    let devices = enumerate_webcams().unwrap();
    if devices.is_empty() {
        println!("No cameras present, skipping streaming test");
        return;
    }

    let dev = &devices[0];
    if !dev.is_available {
        println!("Camera '{}' is unavailable, skipping streaming test", dev.name);
        return;
    }

    println!("Starting WebcamCaptureSession on '{}'...", dev.name);
    let mut session = match WebcamCaptureSession::start(Some(dev.id.clone()), Some(640), Some(480), Some(30.0)) {
        Ok(s) => s,
        Err(e) => {
            println!("WebcamCaptureSession start returned {:?} (may be permission gated)", e);
            return;
        }
    };

    // Monitor frames for 2 seconds
    let start = Instant::now();
    let mut frame_seen = 0u64;
    let mut last_seq = 0u64;

    while start.elapsed() < Duration::from_millis(2000) {
        if let Some(frame) = session.latest_frame() {
            if frame.sequence_number != last_seq {
                last_seq = frame.sequence_number;
                frame_seen += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let stats = session.stop();
    println!(
        "Session stopped. Observed: {} frames. Stats: captured={}, overwritten={}, fps={:.1}, avg_interval={:.1}ms, max_interval={:.1}ms",
        frame_seen, stats.total_frames_captured, stats.frames_overwritten, stats.actual_fps, stats.average_interval_ms, stats.max_interval_ms
    );
    assert_eq!(session.state(), WebcamState::Stopped);

    // Test repeated start/stop cycle (lifecycle stability test)
    println!("Testing second start/stop cycle on same camera...");
    let mut session2 = WebcamCaptureSession::start(Some(dev.id.clone()), None, None, None).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let stats2 = session2.stop();
    println!("Second session stopped cleanly. Frames captured: {}", stats2.total_frames_captured);
    assert_eq!(session2.state(), WebcamState::Stopped);
}
