use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use screenrec_capture::CameraCoordinatorState;
use screenrec_core::config::AppConfig;
use screenrec_desktop_shell::{DesktopShell, SettingsWindow};

fn raw_http(port: u16, req: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        (
            String::from_utf8_lossy(&buf[..pos]).to_string(),
            buf[pos + 4..].to_vec(),
        )
    } else {
        (String::from_utf8_lossy(&buf).to_string(), Vec::new())
    }
}

#[test]
fn test_webcam_endpoints_security_validation_and_toolbar_lifecycle() {
    let settings = SettingsWindow::new();
    let port = settings.port();
    let token = settings.auth_token().to_string();

    // 1. Enumeration returns structured JSON without opening any camera stream
    let (hdr, body) = raw_http(
        port,
        "GET /api/webcams HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(hdr.starts_with("HTTP/1.1 200 OK"));
    assert!(!hdr.contains("Access-Control-Allow-Origin: *"));
    let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(val["devices"].is_array());
    assert_eq!(val["camera_status"]["state"], "Idle");

    // 2. Preview routes reject unauthenticated / untrusted origin / cross-site requests
    let (h_no_tok, _) = raw_http(
        port,
        "GET /api/webcams/preview HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(h_no_tok.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_bad_host, _) = raw_http(
        port,
        "GET /api/webcams HTTP/1.1\r\nHost: attacker.example\r\nConnection: close\r\n\r\n",
    );
    assert!(h_bad_host.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_bad_origin, _) = raw_http(
        port,
        &format!(
            "POST /api/webcams/preview/stop HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://evil.local\r\nX-OpenScreenRec-Token: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            token
        ),
    );
    assert!(h_bad_origin.starts_with("HTTP/1.1 403 Forbidden"));

    // 3. Starting preview while disabled in default config must be rejected cleanly
    let (h_disabled, _) = raw_http(
        port,
        &format!(
            "POST /api/webcams/preview/start HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            token
        ),
    );
    assert!(h_disabled.starts_with("HTTP/1.1 409 Conflict"));

    // 4. Stopping idle preview returns cleanly to Idle
    let (h_stop, b_stop) = raw_http(
        port,
        &format!(
            "POST /api/webcams/preview/stop HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            token
        ),
    );
    assert!(h_stop.starts_with("HTTP/1.1 200 OK"));
    let stop_val: serde_json::Value = serde_json::from_slice(&b_stop).unwrap();
    assert_eq!(stop_val["status"]["state"], "Idle");

    // 5. Reject saving unknown device ID when webcam enabled without confirmation
    let mut cfg = AppConfig::default();
    cfg.webcam.enabled = true;
    cfg.webcam.device_id = Some("nonexistent_device_123".to_string());
    let save_body = serde_json::json!({ "config": cfg }).to_string();
    let (h_invalid_save, _) = raw_http(
        port,
        &format!(
            "POST /api/save_config HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            token, save_body.len(), save_body
        ),
    );
    assert!(h_invalid_save.starts_with("HTTP/1.1 400 Bad Request"));

    // 6. Toolbar state synchronization & SSE config_updated + shutdown cleanup
    let shell = DesktopShell::new().unwrap();
    shell.update_status(false, false, false, false);
    shell.update_webcam_status(false, false, false);
    shell.update_webcam_status(true, true, false);
    shell.update_webcam_status(true, false, true);

    // Connect SSE subscriber, update config snapshot -> must receive config_updated event
    let mut sse_stream = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    sse_stream
        .write_all(b"GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n")
        .unwrap();
    let mut sse_reader = BufReader::new(sse_stream);
    let mut hdr_line = String::new();
    while sse_reader.read_line(&mut hdr_line).is_ok() {
        if hdr_line.trim().is_empty() {
            break;
        }
        hdr_line.clear();
    }

    let mut synced_cfg = AppConfig::default();
    synced_cfg.webcam.enabled = true;
    settings.update_config_snapshot(&synced_cfg);

    let mut event_line = String::new();
    let mut received_sync = false;
    for _ in 0..8 {
        event_line.clear();
        if sse_reader.read_line(&mut event_line).is_ok() && event_line.contains("config_updated") {
            received_sync = true;
            break;
        }
    }
    assert!(received_sync, "Toolbar config toggle must broadcast config_updated over SSE");

    // Closing SettingsWindow simulates shutdown cleanup and ensures coordinator stays Idle
    settings.close();
    assert_eq!(
        settings.camera_coordinator().status().state,
        CameraCoordinatorState::Idle
    );
    shell.stop();
}
