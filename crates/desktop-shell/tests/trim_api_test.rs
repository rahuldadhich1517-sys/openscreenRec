use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use screenrec_core::config::AppConfig;
use screenrec_desktop_shell::{AdmissionConflict, SettingsWindow};
use screenrec_encoder::{
    audit_trimmed_mp4_via_mf, AudioEncoderConfig, Mp4VideoEncoder, TrimProgressUpdate, TrimStage,
    TrimmerError, VideoEncoderConfig,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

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

fn post_json(port: u16, path: &str, token: Option<&str>, payload: &serde_json::Value) -> (String, serde_json::Value) {
    let body = payload.to_string();
    let token_hdr = token
        .map(|t| format!("X-OpenScreenRec-Token: {}\r\n", t))
        .unwrap_or_default();
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        path,
        token_hdr,
        body.len(),
        body
    );
    let (hdr, raw_body) = raw_http(port, &req);
    let val = serde_json::from_slice(&raw_body).unwrap_or(serde_json::Value::Null);
    (hdr, val)
}

fn get_req_with_token(port: u16, path: &str, token: Option<&str>) -> (String, serde_json::Value) {
    let token_hdr = token
        .map(|t| format!("X-OpenScreenRec-Token: {}\r\n", t))
        .unwrap_or_default();
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1\r\n{}Connection: close\r\n\r\n",
        path, token_hdr
    );
    let (hdr, raw_body) = raw_http(port, &req);
    let val = serde_json::from_slice(&raw_body).unwrap_or(serde_json::Value::Null);
    (hdr, val)
}

fn header_value(hdrs: &str, name: &str) -> Option<String> {
    let prefix = format!("{}:", name.to_ascii_lowercase());
    for line in hdrs.lines() {
        if line.to_ascii_lowercase().starts_with(&prefix) {
            return line.split_once(':').map(|(_, v)| v.trim().to_string());
        }
    }
    None
}

fn assert_strict_loopback_json_headers(hdrs: &str) {
    assert!(
        !hdrs.contains("Access-Control-Allow-Origin: *"),
        "Wildcard CORS forbidden: {}",
        hdrs
    );
    assert_eq!(
        header_value(hdrs, "referrer-policy").as_deref(),
        Some("no-referrer")
    );
    assert_eq!(
        header_value(hdrs, "x-content-type-options").as_deref(),
        Some("nosniff")
    );
    let cache_ctrl = header_value(hdrs, "cache-control").unwrap_or_default();
    assert!(
        cache_ctrl.contains("no-store"),
        "Expected Cache-Control: no-store, got {}",
        cache_ctrl
    );
}

fn make_temp_output_dir(suffix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openscreenrec_trim_api_{}_{}",
        suffix,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn create_test_d3d11_texture(width: u32, height: u32) -> (ID3D11Device, ID3D11Texture2D) {
    unsafe {
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .unwrap();
        let device = device.unwrap();
        let context = context.unwrap();

        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
        let tex = tex.unwrap();

        let mut rtv = None;
        device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).unwrap();
        let rtv = rtv.unwrap();
        context.ClearRenderTargetView(&rtv, &[0.12, 0.45, 0.80, 1.0]);
        context.Flush();
        (device, tex)
    }
}

fn create_real_av_mp4(path: &Path, num_frames: usize) {
    let (device, tex) = create_test_d3d11_texture(320, 240);
    let mut enc = Mp4VideoEncoder::create_with_audio(
        path,
        VideoEncoderConfig {
            width: 320,
            height: 240,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 1_000_000,
            hardware_transforms: false,
        },
        Some(AudioEncoderConfig::default()),
        Some(&device),
    )
    .unwrap();

    for i in 0..num_frames {
        enc.write_texture_frame(&tex, (i as i64) * 333_333, i == 0)
            .unwrap();
    }
    let audio_frames = ((num_frames as f64 / 30.0) * 48_000.0).round() as usize;
    let mut pcm = Vec::with_capacity(audio_frames * 2);
    for i in 0..audio_frames {
        let phase = (i as f64 / 48_000.0) * 440.0 * std::f64::consts::TAU;
        let sample = (phase.sin() * 12_000.0) as i16;
        pcm.push(sample);
        pcm.push(sample);
    }
    enc.write_audio_i16_samples(&pcm).unwrap();
    enc.finalize().unwrap();
}

#[test]
fn test_trim_api_auth_validation_conflicts_and_security_headers() {
    let dir = make_temp_output_dir("validation");
    let src_path = dir.join("clip_a.mp4");
    create_real_av_mp4(&src_path, 45); // ~1.50s H.264 + AAC

    let settings = SettingsWindow::new();
    let mut cfg = AppConfig::default();
    cfg.output_directory = dir.clone();
    settings.update_config_snapshot(&cfg);

    let port = settings.port();
    let token = settings.auth_token().to_string();

    // 1. Missing/invalid session tokens rejected
    let (h_unauth, _) = post_json(
        port,
        "/api/recordings/trim",
        None,
        &serde_json::json!({ "id": "clip_a.mp4", "start_ms": 0, "end_ms": 500 }),
    );
    assert!(h_unauth.starts_with("HTTP/1.1 403 Forbidden"));
    assert_strict_loopback_json_headers(&h_unauth);

    let (h_bad_tok, _) = post_json(
        port,
        "/api/recordings/trim",
        Some("wrong-token"),
        &serde_json::json!({ "id": "clip_a.mp4", "start_ms": 0, "end_ms": 500 }),
    );
    assert!(h_bad_tok.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_cancel_unauth, _) = post_json(port, "/api/recordings/trim/cancel", None, &serde_json::json!({}));
    assert!(h_cancel_unauth.starts_with("HTTP/1.1 403 Forbidden"));

    // 2. Host, Origin, and Sec-Fetch-Site checks
    let (h_bad_host, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/trim/status HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(h_bad_host.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_bad_origin, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/trim HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://evil.example\r\nX-OpenScreenRec-Token: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            token
        ),
    );
    assert!(h_bad_origin.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_cross_site, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/trim/cancel HTTP/1.1\r\nHost: 127.0.0.1\r\nSec-Fetch-Site: cross-site\r\nX-OpenScreenRec-Token: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            token
        ),
    );
    assert!(h_cross_site.starts_with("HTTP/1.1 403 Forbidden"));

    // 3. Reject traversal, client-supplied raw paths, and missing files
    let (h_trav, _) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "../clip_a.mp4", "start_ms": 0, "end_ms": 500 }),
    );
    assert!(h_trav.starts_with("HTTP/1.1 400 Bad Request"));
    assert_strict_loopback_json_headers(&h_trav);

    let (h_raw_path, _) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({
            "id": "clip_a.mp4",
            "start_ms": 0,
            "end_ms": 500,
            "output_path": "C:\\temp\\escape.mp4"
        }),
    );
    assert!(h_raw_path.starts_with("HTTP/1.1 400 Bad Request"));

    let (h_missing, _) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "missing.mp4", "start_ms": 0, "end_ms": 500 }),
    );
    assert!(h_missing.starts_with("HTTP/1.1 404 Not Found"));

    // 4. Reject invalid trim bounds (<100ms, end <= start, negative, > duration)
    let (h_short, v_short) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_a.mp4", "start_ms": 100, "end_ms": 150 }),
    );
    assert!(h_short.starts_with("HTTP/1.1 400 Bad Request"));
    assert_eq!(v_short["code"], "DURATION_TOO_SHORT");

    let (h_rev, _) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_a.mp4", "start_ms": 500, "end_ms": 500 }),
    );
    assert!(h_rev.starts_with("HTTP/1.1 400 Bad Request"));

    let (h_neg, _) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_a.mp4", "start_100ns": -1, "end_100ns": 2_000_000 }),
    );
    assert!(h_neg.starts_with("HTTP/1.1 400 Bad Request"));

    let (h_beyond, v_beyond) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_a.mp4", "start_ms": 0, "end_ms": 5000 }),
    );
    assert!(h_beyond.starts_with("HTTP/1.1 400 Bad Request"));
    assert_eq!(v_beyond["code"], "EXCEEDS_SOURCE_DURATION");

    // 5. Status auth policy + unknown job status -> 403 without token, 404 with valid token
    let (h_status_unauth, _) = get_req_with_token(port, "/api/recordings/trim/status", None);
    assert!(h_status_unauth.starts_with("HTTP/1.1 403 Forbidden"));
    assert_strict_loopback_json_headers(&h_status_unauth);

    let (h_status_bad_tok, _) = get_req_with_token(port, "/api/recordings/trim/status", Some("bad"));
    assert!(h_status_bad_tok.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_unk, _) = get_req_with_token(
        port,
        "/api/recordings/trim/status?job_id=nonexistent_job",
        Some(&token),
    );
    assert!(h_unk.starts_with("HTTP/1.1 404 Not Found"));
    assert_strict_loopback_json_headers(&h_unk);

    // /api/events reconnect enforces Host / Origin / Sec-Fetch-Site
    let (h_sse_bad_origin, _) = raw_http(
        port,
        &format!(
            "GET /api/events?token={} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://evil.example\r\nConnection: close\r\n\r\n",
            token
        ),
    );
    assert!(h_sse_bad_origin.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_sse_cross_site, _) = raw_http(
        port,
        &format!(
            "GET /api/events?token={} HTTP/1.1\r\nHost: 127.0.0.1\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n",
            token
        ),
    );
    assert!(h_sse_cross_site.starts_with("HTTP/1.1 403 Forbidden"));

    // 6. Active recording blocks export (409 RECORDING_IN_PROGRESS) while read-only streaming remains allowed
    settings.set_recording_state("Recording");
    let (h_rec_conf, v_rec_conf) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_a.mp4", "start_ms": 0, "end_ms": 800 }),
    );
    assert!(h_rec_conf.starts_with("HTTP/1.1 409 Conflict"));
    assert_eq!(v_rec_conf["code"], "RECORDING_IN_PROGRESS");

    let (h_tkt, v_tkt) = post_json(
        port,
        "/api/recordings/stream_ticket",
        Some(&token),
        &serde_json::json!({ "id": "clip_a.mp4" }),
    );
    assert!(h_tkt.starts_with("HTTP/1.1 200 OK"));
    let stream_url = v_tkt["stream_url"].as_str().unwrap();
    let (h_stream, _) = raw_http(
        port,
        &format!(
            "HEAD {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            stream_url
        ),
    );
    assert!(h_stream.starts_with("HTTP/1.1 200 OK"));
    settings.set_recording_state("Idle");

    settings.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_trim_api_real_mf_export_completion_collision_sse_and_reconnect_hydration() {
    let dir = make_temp_output_dir("real_export");
    let src_path = dir.join("clip_real.mp4");
    create_real_av_mp4(&src_path, 45); // ~1.50s
    let src_bytes = fs::read(&src_path).unwrap();

    // Existing collision target must NEVER be overwritten; export must produce `clip_real_trimmed (1).mp4`
    let existing_trimmed = dir.join("clip_real_trimmed.mp4");
    fs::write(&existing_trimmed, b"DO_NOT_OVERWRITE_EXISTING_RECORDING").unwrap();

    // Pre-existing stale OpenScreenRec staging file + foreign .partial.mp4
    let stale_app_partial = dir.join("old.osr_trim_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.partial.mp4");
    let foreign_partial = dir.join("external.partial.mp4");
    fs::write(&stale_app_partial, b"STALE").unwrap();
    fs::write(&foreign_partial, b"FOREIGN").unwrap();

    let settings = SettingsWindow::new();
    let mut cfg = AppConfig::default();
    cfg.output_directory = dir.clone();
    settings.update_config_snapshot(&cfg);
    assert_eq!(settings.cleanup_stale_partial_exports(), 1);
    assert!(!stale_app_partial.exists());
    assert!(foreign_partial.exists());

    let port = settings.port();
    let token = settings.auth_token().to_string();

    // Connect authenticated SSE subscriber AND unauthenticated SSE subscriber before starting trim
    let mut sse_stream = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    sse_stream
        .write_all(
            format!(
                "GET /api/events?token={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n",
                token
            )
            .as_bytes(),
        )
        .unwrap();
    let mut sse_reader = BufReader::new(sse_stream);
    let mut sse_hdrs = String::new();
    let mut hdr_line = String::new();
    while sse_reader.read_line(&mut hdr_line).is_ok() {
        if hdr_line.trim().is_empty() {
            break;
        }
        sse_hdrs.push_str(&hdr_line);
        hdr_line.clear();
    }
    assert_strict_loopback_json_headers(&sse_hdrs);

    let mut unauth_sse = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    unauth_sse
        .set_read_timeout(Some(Duration::from_millis(600)))
        .unwrap();
    unauth_sse
        .write_all(b"GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n")
        .unwrap();
    let mut unauth_reader = BufReader::new(unauth_sse);
    hdr_line.clear();
    while unauth_reader.read_line(&mut hdr_line).is_ok() {
        if hdr_line.trim().is_empty() {
            break;
        }
        hdr_line.clear();
    }
    thread::sleep(Duration::from_millis(50));

    // Also keep an existing Phase 5/7 subscriber verification (config_updated still delivered!)
    settings.update_config_snapshot(&cfg);

    let (h_start, v_start) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({
            "id": "clip_real.mp4",
            "start_ms": 200,
            "end_ms": 1100
        }),
    );
    assert!(h_start.starts_with("HTTP/1.1 202 Accepted"), "hdr={}, val={}", h_start, v_start);
    assert_strict_loopback_json_headers(&h_start);
    let job_id = v_start["job_id"].as_str().unwrap().to_string();
    assert_eq!(v_start["job"]["output_filename"], "clip_real_trimmed (1).mp4");
    // Ensure response leaks neither raw path nor tokens
    let start_str = v_start.to_string();
    assert!(!start_str.contains(&token));
    assert!(!start_str.contains("staging_path"));

    // Read SSE stream until both `Completed` trim_progress AND `library_updated` are received,
    // verifying existing `config_updated` was also preserved!
    let mut saw_config_updated = false;
    let mut saw_completed = false;
    let mut saw_library_updated = false;
    let mut progress_values: Vec<u8> = Vec::new();
    let sse_deadline = Instant::now() + Duration::from_secs(15);
    let mut line = String::new();
    while Instant::now() < sse_deadline && !(saw_completed && saw_library_updated) {
        line.clear();
        if sse_reader.read_line(&mut line).is_err() {
            break;
        }
        if let Some(json_str) = line.strip_prefix("data: ") {
            if let Ok(evt) = serde_json::from_str::<serde_json::Value>(json_str.trim()) {
                match evt["type"].as_str() {
                    Some("config_updated") => saw_config_updated = true,
                    Some("library_updated") => saw_library_updated = true,
                    Some("trim_progress") => {
                        if let Some(p) = evt["payload"]["progress_pct"].as_u64() {
                            progress_values.push(p as u8);
                        }
                        if evt["payload"]["state"] == "Completed" {
                            saw_completed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(saw_config_updated, "Existing SSE event types must keep working");
    assert!(saw_completed, "Expected SSE Completed event");
    assert!(saw_library_updated, "Expected SSE library_updated after export commit");
    assert!(
        progress_values.windows(2).all(|w| w[0] <= w[1]),
        "SSE progress values must be monotonic: {:?}",
        progress_values
    );

    // Unauthenticated SSE subscriber must receive existing events (`config_updated`/`library_updated`)
    // but NEVER receive `trim_progress` events!
    let mut unauth_saw_trim = false;
    let mut unauth_line = String::new();
    for _ in 0..8 {
        unauth_line.clear();
        match unauth_reader.read_line(&mut unauth_line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if unauth_line.contains("trim_progress") {
                    unauth_saw_trim = true;
                }
            }
        }
    }
    assert!(!unauth_saw_trim, "Unauthenticated SSE subscriber must NOT receive trim_progress events");

    // Status hydration after SSE disconnect/reconnect (requires session token; job_id alone is insufficient)
    let (h_status_job_only, _) = get_req_with_token(
        port,
        &format!("/api/recordings/trim/status?job_id={}", job_id),
        None,
    );
    assert!(h_status_job_only.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_cancel_job_only, _) = post_json(
        port,
        "/api/recordings/trim/cancel",
        None,
        &serde_json::json!({ "job_id": job_id }),
    );
    assert!(h_cancel_job_only.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_status, v_status) = get_req_with_token(
        port,
        &format!("/api/recordings/trim/status?job_id={}", job_id),
        Some(&token),
    );
    assert!(h_status.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(v_status["job"]["state"], "Completed");
    assert_eq!(v_status["job"]["progress_pct"], 100);

    // Unauthenticated SSE reconnect must NOT hydrate trim_progress
    let mut unauth_reconn = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    unauth_reconn
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    unauth_reconn
        .write_all(b"GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n")
        .unwrap();
    let mut unauth_reconn_reader = BufReader::new(unauth_reconn);
    let mut rl = String::new();
    while unauth_reconn_reader.read_line(&mut rl).is_ok() {
        if rl.trim().is_empty() {
            break;
        }
        rl.clear();
    }
    rl.clear();
    assert!(
        unauth_reconn_reader.read_line(&mut rl).is_err() || !rl.contains("trim_progress"),
        "Unauthenticated SSE reconnect must not hydrate trim_progress: {}",
        rl
    );

    // Authenticated SSE reconnect MUST immediately hydrate latest job state
    let mut reconn = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    reconn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    reconn
        .write_all(
            format!(
                "GET /api/events?token={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n",
                token
            )
            .as_bytes(),
        )
        .unwrap();
    let mut reconn_reader = BufReader::new(reconn);
    rl.clear();
    while reconn_reader.read_line(&mut rl).is_ok() {
        if rl.trim().is_empty() {
            break;
        }
        rl.clear();
    }
    let mut hydrated = false;
    for _ in 0..5 {
        rl.clear();
        if reconn_reader.read_line(&mut rl).is_ok() && rl.contains("Completed") && rl.contains(&job_id) {
            hydrated = true;
            break;
        }
    }
    assert!(hydrated, "Authenticated reconnecting SSE client must immediately hydrate latest job state");

    // Verify published file via MF reopen audit, source immutability, and protected existing file
    let out_file = dir.join("clip_real_trimmed (1).mp4");
    assert!(out_file.is_file());
    let mf_audit = audit_trimmed_mp4_via_mf(&out_file).unwrap();
    assert!(mf_audit.video_frame_count >= 25 && mf_audit.video_monotonic);
    assert!(mf_audit.audio_decoded_pcm_frames > 0);
    assert_eq!(
        fs::read(&existing_trimmed).unwrap(),
        b"DO_NOT_OVERWRITE_EXISTING_RECORDING"
    );
    assert_eq!(fs::read(&src_path).unwrap(), src_bytes);

    // No `.partial.mp4` staging file remains from our export
    let staging_name_prefix = format!("clip_real_trimmed (1).{}.partial.mp4", job_id);
    assert!(!dir.join(&staging_name_prefix).exists());
    assert!(foreign_partial.exists());

    // Source lock is now released cleanly -> source can be renamed
    let (h_ren, _) = post_json(
        port,
        "/api/recordings/rename",
        Some(&token),
        &serde_json::json!({ "id": "clip_real.mp4", "new_name": "clip_real_renamed" }),
    );
    assert!(h_ren.starts_with("HTTP/1.1 200 OK"), "Unlocked source must allow rename: {}", h_ren);

    settings.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_trim_api_locks_concurrent_conflict_and_cancellation_routes() {
    let dir = make_temp_output_dir("locks_cancel");
    let src_main = dir.join("clip_main.mp4");
    let src_other = dir.join("clip_other.mp4");
    create_real_av_mp4(&src_main, 30); // ~1.0s
    create_real_av_mp4(&src_other, 30);

    // Stale app file present prior to run
    let stale_other = dir.join("old.osr_trim_cccccccccccccccccccccccccccccccc.partial.mp4");
    fs::write(&stale_other, b"STALE").unwrap();

    let settings = SettingsWindow::new();
    let mut cfg = AppConfig::default();
    cfg.output_directory = dir.clone();
    settings.update_config_snapshot(&cfg);

    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let entered_hook = Arc::clone(&entered);

    settings
        .export_coordinator()
        .set_pipeline_runner_hook(Some(Arc::new(move |p_cfg, cancel_flag, cb| {
            cb(TrimProgressUpdate {
                stage: TrimStage::Encoding,
                progress_pct: Some(30),
                indeterminate: false,
                active_decoder: Some("TestDecoder".to_string()),
                active_encoder: Some("TestEncoder".to_string()),
            });
            // Create active staging artifact inside controlled worker window
            fs::write(&p_cfg.staging_path, b"IN_FLIGHT_STAGING").unwrap();
            {
                let (mu, cv) = &*entered_hook;
                let mut ready = mu.lock().unwrap();
                *ready = true;
                cv.notify_all();
            }
            while !cancel_flag.map(|f| f.load(Ordering::Acquire)).unwrap_or(false) {
                thread::sleep(Duration::from_millis(20));
            }
            // Simulate MF handle drop + StagingCleanupGuard cleanup before returning Cancelled
            let _ = fs::remove_file(&p_cfg.staging_path);
            Err(TrimmerError::Cancelled)
        })));

    let port = settings.port();
    let token = settings.auth_token().to_string();

    let (h_start, v_start) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_main.mp4", "start_ms": 0, "end_ms": 800 }),
    );
    assert!(h_start.starts_with("HTTP/1.1 202 Accepted"));
    let job_id = v_start["job_id"].as_str().unwrap().to_string();

    // Wait deterministically until worker is actively inside Encoding with active staging file
    {
        let (mu, cv) = &*entered;
        let mut guard = mu.lock().unwrap();
        while !*guard {
            guard = cv.wait(guard).unwrap();
        }
    }

    // 1. Concurrent export returns 409 EXPORT_IN_PROGRESS
    let (h_second, v_second) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "clip_other.mp4", "start_ms": 0, "end_ms": 800 }),
    );
    assert!(h_second.starts_with("HTTP/1.1 409 Conflict"));
    assert_eq!(v_second["code"], "EXPORT_IN_PROGRESS");

    // 2. Recording start while export owns admission returns Conflict
    assert!(matches!(
        settings.try_begin_recording(),
        Err(AdmissionConflict::ExportInProgress { .. })
    ));

    // 3. Locked source rename/delete return 409 SOURCE_LOCKED_BY_EXPORT (case-insensitive on Windows)
    let (h_ren_lock, v_ren_lock) = post_json(
        port,
        "/api/recordings/rename",
        Some(&token),
        &serde_json::json!({ "id": "CLIP_MAIN.MP4", "new_name": "renamed_blocked" }),
    );
    assert!(h_ren_lock.starts_with("HTTP/1.1 409 Conflict"));
    assert_eq!(v_ren_lock["code"], "SOURCE_LOCKED_BY_EXPORT");

    let (h_del_lock, v_del_lock) = post_json(
        port,
        "/api/recordings/delete",
        Some(&token),
        &serde_json::json!({ "id": "clip_main.mp4" }),
    );
    assert!(h_del_lock.starts_with("HTTP/1.1 409 Conflict"));
    assert_eq!(v_del_lock["code"], "SOURCE_LOCKED_BY_EXPORT");
    assert!(src_main.exists());

    // 4. Read-only stream ticket + GET remain allowed while source is locked
    let (h_tkt, v_tkt) = post_json(
        port,
        "/api/recordings/stream_ticket",
        Some(&token),
        &serde_json::json!({ "id": "clip_main.mp4" }),
    );
    assert!(h_tkt.starts_with("HTTP/1.1 200 OK"));
    let (h_stream, _) = raw_http(
        port,
        &format!(
            "HEAD {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            v_tkt["stream_url"].as_str().unwrap()
        ),
    );
    assert!(h_stream.starts_with("HTTP/1.1 200 OK"));

    // 5. Unrelated unlocked recording can still be renamed & deleted while main export runs
    let (h_ren_other, _) = post_json(
        port,
        "/api/recordings/rename",
        Some(&token),
        &serde_json::json!({ "id": "clip_other.mp4", "new_name": "clip_other_ok" }),
    );
    assert!(h_ren_other.starts_with("HTTP/1.1 200 OK"));
    let (h_del_other, _) = post_json(
        port,
        "/api/recordings/delete",
        Some(&token),
        &serde_json::json!({ "id": "clip_other_ok.mp4" }),
    );
    assert!(h_del_other.starts_with("HTTP/1.1 200 OK"));
    assert!(!dir.join("clip_other_ok.mp4").exists());

    // 6. Stale cleanup while export active cleans stale_other and preserves active job's .partial.mp4
    let active_staging = dir.join(format!("clip_main_trimmed.{}.partial.mp4", job_id));
    assert!(active_staging.exists());
    assert_eq!(settings.cleanup_stale_partial_exports(), 1);
    assert!(!stale_other.exists());
    assert!(active_staging.exists());

    // 7. Cancel blocks until worker confirms Cancelled, deletes staging, releases reservation & locks
    let (h_cancel, v_cancel) = post_json(
        port,
        "/api/recordings/trim/cancel",
        Some(&token),
        &serde_json::json!({ "job_id": job_id }),
    );
    assert!(h_cancel.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(v_cancel["job"]["state"], "Cancelled");
    assert!(!active_staging.exists());
    assert!(!dir.join("clip_main_trimmed.mp4").exists());

    // Re-cancelling terminal job returns 409 Conflict
    let (h_recancel, _) = post_json(
        port,
        "/api/recordings/trim/cancel",
        Some(&token),
        &serde_json::json!({ "job_id": job_id }),
    );
    assert!(h_recancel.starts_with("HTTP/1.1 409 Conflict"));

    // Recording admission & source rename unlocked again
    settings.try_begin_recording().unwrap().release();
    let (h_ren_after, _) = post_json(
        port,
        "/api/recordings/rename",
        Some(&token),
        &serde_json::json!({ "id": "clip_main.mp4", "new_name": "clip_main_unlocked" }),
    );
    assert!(h_ren_after.starts_with("HTTP/1.1 200 OK"));

    settings.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_trim_api_real_mf_pipeline_cancellation() {
    let dir = make_temp_output_dir("real_mf_cancel");
    let src = dir.join("long_clip.mp4");
    create_real_av_mp4(&src, 150); // 5.0s real H.264 + AAC MP4
    let src_bytes = fs::read(&src).unwrap();

    let settings = SettingsWindow::new();
    let mut cfg = AppConfig::default();
    cfg.output_directory = dir.clone();
    settings.update_config_snapshot(&cfg);

    let port = settings.port();
    let token = settings.auth_token().to_string();

    let (h_start, v_start) = post_json(
        port,
        "/api/recordings/trim",
        Some(&token),
        &serde_json::json!({ "id": "long_clip.mp4", "start_ms": 0, "end_ms": 4800 }),
    );
    assert!(h_start.starts_with("HTTP/1.1 202 Accepted"));
    let job_id = v_start["job_id"].as_str().unwrap().to_string();

    let (h_cancel, v_cancel) = post_json(
        port,
        "/api/recordings/trim/cancel",
        Some(&token),
        &serde_json::json!({ "job_id": job_id }),
    );
    assert!(h_cancel.starts_with("HTTP/1.1 200 OK") || h_cancel.starts_with("HTTP/1.1 409 Conflict"));
    let final_state = v_cancel["job"]["state"].as_str().unwrap_or("");
    assert!(
        final_state == "Cancelled" || final_state == "Completed",
        "Terminal state after cancel must be honest: {}",
        v_cancel
    );
    if final_state == "Cancelled" {
        assert!(!dir.join("long_clip_trimmed.mp4").exists());
    }
    assert!(!dir
        .join(format!("long_clip_trimmed.{}.partial.mp4", job_id))
        .exists());
    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    assert!(!settings.export_coordinator().is_source_locked("long_clip.mp4"));

    settings.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
