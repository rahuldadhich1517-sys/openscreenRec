use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use screenrec_core::config::AppConfig;
use screenrec_desktop_shell::SettingsWindow;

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

fn header_value(hdrs: &str, name: &str) -> Option<String> {
    let prefix = format!("{}:", name.to_ascii_lowercase());
    for line in hdrs.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with(&prefix) {
            return line.split_once(':').map(|(_, v)| v.trim().to_string());
        }
    }
    None
}

fn assert_common_stream_security_headers(hdrs: &str) {
    assert!(!hdrs.contains("Access-Control-Allow-Origin: *"), "Wildcard CORS forbidden: {}", hdrs);
    assert_eq!(header_value(hdrs, "cache-control").as_deref(), Some("no-store"));
    assert_eq!(header_value(hdrs, "referrer-policy").as_deref(), Some("no-referrer"));
    assert_eq!(
        header_value(hdrs, "x-content-type-options").as_deref(),
        Some("nosniff")
    );
}

fn make_temp_output_dir(suffix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openscreenrec_stream_api_{}_{}",
        suffix,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_minimal_valid_mp4(extra: &[u8]) -> Vec<u8> {
    // 24-byte 'ftyp' box + 'moov' containing a 32-byte 'mvhd' v0 box + padding >= 64 bytes
    let mut out = Vec::new();
    out.extend_from_slice(&24u32.to_be_bytes());
    out.extend_from_slice(b"ftypmp42");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"mp42isom");

    let mut mvhd_payload = vec![0u8; 24];
    mvhd_payload[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale = 1000
    mvhd_payload[16..20].copy_from_slice(&2000u32.to_be_bytes()); // duration = 2000 (2.0s)

    let mvhd_size = (8 + mvhd_payload.len()) as u32;
    let free_pad = extra.len().max(16);
    let moov_size = 8 + mvhd_size + (8 + free_pad as u32);
    out.extend_from_slice(&moov_size.to_be_bytes());
    out.extend_from_slice(b"moov");
    out.extend_from_slice(&mvhd_size.to_be_bytes());
    out.extend_from_slice(b"mvhd");
    out.extend_from_slice(&mvhd_payload);

    let free_size = (8 + free_pad) as u32;
    out.extend_from_slice(&free_size.to_be_bytes());
    out.extend_from_slice(b"free");
    let mut padded_extra = vec![b'X'; free_pad];
    for (i, &b) in extra.iter().enumerate() {
        padded_extra[i] = b;
    }
    out.extend_from_slice(&padded_extra);
    out
}

#[test]
fn test_stream_ticket_issuance_security_and_revocation_routes() {
    let out_dir = make_temp_output_dir("tickets");
    let rec_a = out_dir.join("clip_a.mp4");
    let rec_b = out_dir.join("clip_b.mp4");
    let staging = out_dir.join("clip_a.job1.partial.mp4");
    fs::write(&rec_a, make_minimal_valid_mp4(b"CLIP_A")).unwrap();
    fs::write(&rec_b, make_minimal_valid_mp4(b"CLIP_B")).unwrap();
    fs::write(&staging, b"PARTIAL_STAGING_MP4").unwrap();

    let settings = SettingsWindow::new();
    let mut cfg = AppConfig::default();
    cfg.output_directory = out_dir.clone();
    settings.update_config_snapshot(&cfg);

    let port = settings.port();
    let token = settings.auth_token().to_string();

    // 1. Unauthenticated / cross-origin / bad-Host ticket issuance must fail closed
    let (h_unauth, _) = raw_http(
        port,
        "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"id\":\"clip_a.mp4\"}",
    );
    assert!(h_unauth.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(!h_unauth.contains("Access-Control-Allow-Origin: *"));

    let (h_evil_origin, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1.attacker.example\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{{\"id\":\"clip_a.mp4\"}}",
            token
        ),
    );
    assert!(h_evil_origin.starts_with("HTTP/1.1 403 Forbidden"));

    let (h_cross_site, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nSec-Fetch-Site: cross-site\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{{\"id\":\"clip_a.mp4\"}}",
            token
        ),
    );
    assert!(h_cross_site.starts_with("HTTP/1.1 403 Forbidden"));

    // 2. Reject path traversal, raw paths, dirty/non-canonical IDs, missing files, and staging partial files
    for bad_id in [
        "../secret.mp4",
        "C:\\Windows\\win.ini",
        "clip_a.job1.partial.mp4",
        "not_an_mp4.txt",
        " clip_a.mp4 ",
        "clip_a*.mp4",
        ".clip_a.mp4",
    ] {
        let body = serde_json::json!({ "id": bad_id }).to_string();
        let (h_bad, _) = raw_http(
            port,
            &format!(
                "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                token, body.len(), body
            ),
        );
        assert!(
            h_bad.starts_with("HTTP/1.1 400 Bad Request"),
            "Expected 400 for {}, got {}",
            bad_id,
            h_bad
        );
    }

    let missing_body = serde_json::json!({ "id": "does_not_exist.mp4" }).to_string();
    let (h_missing, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            token, missing_body.len(), missing_body
        ),
    );
    assert!(h_missing.starts_with("HTTP/1.1 404 Not Found"));

    // 3. Issue valid read-only stream ticket bound to clip_a.mp4
    let req_a = serde_json::json!({ "id": "clip_a.mp4" }).to_string();
    let (h_ok, b_ok) = raw_http(
        port,
        &format!(
            "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            token, req_a.len(), req_a
        ),
    );
    assert!(h_ok.starts_with("HTTP/1.1 200 OK"), "hdr={}", h_ok);
    assert!(!h_ok.contains("Access-Control-Allow-Origin: *"));
    assert_eq!(header_value(&h_ok, "referrer-policy").as_deref(), Some("no-referrer"));
    assert_eq!(header_value(&h_ok, "x-content-type-options").as_deref(), Some("nosniff"));
    let v_ok: serde_json::Value = serde_json::from_slice(&b_ok).unwrap();
    let ticket_a = v_ok["ticket"].as_str().unwrap().to_string();
    assert_eq!(ticket_a.len(), 64);

    // 4. Ticket cannot authorize mutations or bypass auth_token
    let del_body = serde_json::json!({ "id": "clip_a.mp4", "authToken": ticket_a }).to_string();
    let (h_mut, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/delete HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            ticket_a, del_body.len(), del_body
        ),
    );
    assert!(h_mut.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(rec_a.exists());

    let ren_attempt = serde_json::json!({ "id": "clip_a.mp4", "new_name": "hijacked", "authToken": ticket_a }).to_string();
    let (h_ren_mut, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/rename HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            ticket_a, ren_attempt.len(), ren_attempt
        ),
    );
    assert!(h_ren_mut.starts_with("HTTP/1.1 403 Forbidden"));

    let save_attempt = serde_json::json!({ "authToken": ticket_a }).to_string();
    let (h_save_mut, _) = raw_http(
        port,
        &format!(
            "POST /api/save_config HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            ticket_a, save_attempt.len(), save_attempt
        ),
    );
    assert!(h_save_mut.starts_with("HTTP/1.1 403 Forbidden"));

    // Session auth_token cannot substitute for a stream ticket directly on /api/recordings/stream
    let (h_sess_as_ticket, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            token
        ),
    );
    assert!(h_sess_as_ticket.starts_with("HTTP/1.1 403 Forbidden"));
    assert_common_stream_security_headers(&h_sess_as_ticket);

    // 5. Ticket is strictly bound to clip_a.mp4 (rejected on clip_b.mp4 and traversal)
    let (h_mismatch, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_b.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            ticket_a
        ),
    );
    assert!(h_mismatch.starts_with("HTTP/1.1 403 Forbidden"));
    assert_common_stream_security_headers(&h_mismatch);

    // 6. Stream requests enforce Host/Origin/Sec-Fetch-Site (including userinfo/path smuggling & HEAD 0-body)
    for bad_host in ["127.0.0.1.evil.com", "127.0.0.1:80@evil.com", "localhost:abc"] {
        let (h_bad_host, _) = raw_http(
            port,
            &format!(
                "GET /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                ticket_a, bad_host
            ),
        );
        assert!(h_bad_host.starts_with("HTTP/1.1 403 Forbidden"), "host={}", bad_host);
        assert_common_stream_security_headers(&h_bad_host);
    }

    for bad_origin in ["http://127.0.0.1:8080/evil", "null"] {
        let (h_bad_orig, _) = raw_http(
            port,
            &format!(
                "GET /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {}\r\nConnection: close\r\n\r\n",
                ticket_a, bad_origin
            ),
        );
        assert!(h_bad_orig.starts_with("HTTP/1.1 403 Forbidden"), "origin={}", bad_origin);
        assert_common_stream_security_headers(&h_bad_orig);
    }

    let (h_bad_sfs, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n",
            ticket_a
        ),
    );
    assert!(h_bad_sfs.starts_with("HTTP/1.1 403 Forbidden"));
    assert_common_stream_security_headers(&h_bad_sfs);

    let (h_head_sfs, b_head_sfs) = raw_http(
        port,
        &format!(
            "HEAD /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n",
            ticket_a
        ),
    );
    assert!(h_head_sfs.starts_with("HTTP/1.1 403 Forbidden"));
    assert_common_stream_security_headers(&h_head_sfs);
    assert!(b_head_sfs.is_empty(), "HEAD 403 must emit zero body bytes");

    // 7. Timed ticket expiry returns 403 Forbidden
    let short_ticket = settings.issue_timed_stream_ticket("clip_a.mp4", Duration::from_millis(35));
    std::thread::sleep(Duration::from_millis(60));
    let (h_exp, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            short_ticket
        ),
    );
    assert!(h_exp.starts_with("HTTP/1.1 403 Forbidden"));

    // 8. Renaming clip_a invalidates ticket_a cleanly
    let ren_body = serde_json::json!({ "id": "clip_a.mp4", "new_name": "clip_a_renamed" }).to_string();
    let (h_ren, _) = raw_http(
        port,
        &format!(
            "POST /api/recordings/rename HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            token, ren_body.len(), ren_body
        ),
    );
    assert!(h_ren.starts_with("HTTP/1.1 200 OK"));
    let (h_after_ren, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_a.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            ticket_a
        ),
    );
    assert!(h_after_ren.starts_with("HTTP/1.1 403 Forbidden"));

    // 9. Deletion between ticket issue and stream fails closed (404 + invalidates ticket)
    let req_b = serde_json::json!({ "id": "clip_b.mp4" }).to_string();
    let (_, b_tb) = raw_http(
        port,
        &format!(
            "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            token, req_b.len(), req_b
        ),
    );
    let ticket_b = serde_json::from_slice::<serde_json::Value>(&b_tb).unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_string();
    fs::remove_file(&rec_b).unwrap();
    let (h_del_mid, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_b.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            ticket_b
        ),
    );
    assert!(h_del_mid.starts_with("HTTP/1.1 404 Not Found"));
    // Ticket must now be revoked even if a new file is recreated with the same name
    fs::write(&rec_b, b"NEW_RECREATED").unwrap();
    let (h_recreate, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=clip_b.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            ticket_b
        ),
    );
    assert!(h_recreate.starts_with("HTTP/1.1 403 Forbidden"));

    settings.close();
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn test_stream_get_head_range_edges_and_bounded_chunk_streaming() {
    let out_dir = make_temp_output_dir("ranges");

    // 512 KiB (> 8x 64 KiB STREAM_CHUNK_BYTES) to verify bounded multi-chunk streaming + EOF tail seek
    let large_len = 512 * 1024usize;
    let mut large_data = vec![0u8; large_len];
    for (idx, b) in large_data.iter_mut().enumerate() {
        *b = ((idx * 31 + 7) % 251) as u8;
    }
    // Simulated moov marker at EOF
    large_data[large_len - 8..large_len - 4].copy_from_slice(&64u32.to_be_bytes());
    large_data[large_len - 4..].copy_from_slice(b"moov");

    let large_path = out_dir.join("large_sample.mp4");
    let empty_path = out_dir.join("empty_sample.mp4");
    let small_path = out_dir.join("tiny_sample.mp4");
    fs::write(&large_path, &large_data).unwrap();
    fs::write(&empty_path, b"").unwrap();
    fs::write(&small_path, b"1234567").unwrap();

    let settings = SettingsWindow::new();
    let mut cfg = AppConfig::default();
    cfg.output_directory = out_dir.clone();
    settings.update_config_snapshot(&cfg);

    let port = settings.port();
    let token = settings.auth_token().to_string();

    let issue = |id: &str| -> String {
        let body = serde_json::json!({ "id": id }).to_string();
        let (h, b) = raw_http(
            port,
            &format!(
                "POST /api/recordings/stream_ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nX-OpenScreenRec-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                token, body.len(), body
            ),
        );
        assert!(h.starts_with("HTTP/1.1 200 OK"));
        serde_json::from_slice::<serde_json::Value>(&b).unwrap()["ticket"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let t_large = issue("large_sample.mp4");
    let t_empty = issue("empty_sample.mp4");
    let t_small = issue("tiny_sample.mp4");

    // 1. GET full 512 KiB bounded stream
    let (h_full, b_full) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=large_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            t_large
        ),
    );
    assert!(h_full.starts_with("HTTP/1.1 200 OK"));
    assert_common_stream_security_headers(&h_full);
    assert_eq!(header_value(&h_full, "accept-ranges").as_deref(), Some("bytes"));
    assert_eq!(header_value(&h_full, "content-type").as_deref(), Some("video/mp4"));
    assert_eq!(
        header_value(&h_full, "content-length").as_deref(),
        Some(large_len.to_string().as_str())
    );
    assert_eq!(b_full, large_data);

    // 2. HEAD full response has matching headers and 0 body bytes
    let (h_head, b_head) = raw_http(
        port,
        &format!(
            "HEAD /api/recordings/stream?id=large_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            t_large
        ),
    );
    assert!(h_head.starts_with("HTTP/1.1 200 OK"));
    assert_common_stream_security_headers(&h_head);
    assert_eq!(
        header_value(&h_head, "content-length").as_deref(),
        Some(large_len.to_string().as_str())
    );
    assert!(b_head.is_empty(), "HEAD must emit zero body bytes");

    // 3. Valid single middle range spanning multiple chunks (> 64 KiB)
    let s = 50_000usize;
    let e = 200_000usize;
    let expected_len = (e - s) + 1;
    let (h_single, b_single) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=large_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes={}-{}\r\nConnection: close\r\n\r\n",
            t_large, s, e
        ),
    );
    assert!(h_single.starts_with("HTTP/1.1 206 Partial Content"));
    assert_common_stream_security_headers(&h_single);
    assert_eq!(
        header_value(&h_single, "content-length").as_deref(),
        Some(expected_len.to_string().as_str())
    );
    assert_eq!(
        header_value(&h_single, "content-range").as_deref(),
        Some(format!("bytes {}-{}/{}", s, e, large_len).as_str())
    );
    assert_eq!(b_single, large_data[s..=e]);

    // 4. HEAD with Range returns 206 + exact Content-Length/Content-Range and 0 body bytes
    let (h_head_rng, b_head_rng) = raw_http(
        port,
        &format!(
            "HEAD /api/recordings/stream?id=large_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=10-29\r\nConnection: close\r\n\r\n",
            t_large
        ),
    );
    assert!(h_head_rng.starts_with("HTTP/1.1 206 Partial Content"));
    assert_eq!(header_value(&h_head_rng, "content-length").as_deref(), Some("20"));
    assert_eq!(
        header_value(&h_head_rng, "content-range").as_deref(),
        Some(format!("bytes 10-29/{}", large_len).as_str())
    );
    assert!(b_head_rng.is_empty());

    // 5. Open-ended range near EOF
    let tail_start = large_len - 12;
    let (h_open, b_open) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=large_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes={}-\r\nConnection: close\r\n\r\n",
            t_large, tail_start
        ),
    );
    assert!(h_open.starts_with("HTTP/1.1 206 Partial Content"));
    assert_eq!(header_value(&h_open, "content-length").as_deref(), Some("12"));
    assert_eq!(
        header_value(&h_open, "content-range").as_deref(),
        Some(format!("bytes {}-{}/{}", tail_start, large_len - 1, large_len).as_str())
    );
    assert_eq!(b_open, large_data[tail_start..]);
    assert!(b_open.ends_with(b"moov"));

    // 6. Suffix range (simulating Chromium tail seek for moov)
    let (h_suffix, b_suffix) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=large_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=-8\r\nConnection: close\r\n\r\n",
            t_large
        ),
    );
    assert!(h_suffix.starts_with("HTTP/1.1 206 Partial Content"));
    assert_eq!(header_value(&h_suffix, "content-length").as_deref(), Some("8"));
    assert_eq!(
        header_value(&h_suffix, "content-range").as_deref(),
        Some(format!("bytes {}-{}/{}", large_len - 8, large_len - 1, large_len).as_str())
    );
    assert_eq!(b_suffix, large_data[large_len - 8..]);

    // 7. Multi-range fallback policy -> 200 OK full response (small file for crisp check)
    let (h_multi, b_multi) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=tiny_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=0-1, 4-5\r\nConnection: close\r\n\r\n",
            t_small
        ),
    );
    assert!(h_multi.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(header_value(&h_multi, "content-length").as_deref(), Some("7"));
    assert_eq!(b_multi, b"1234567");

    // 8. Small file suffix clamped to whole file
    let (h_small_suf, b_small_suf) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=tiny_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=-100\r\nConnection: close\r\n\r\n",
            t_small
        ),
    );
    assert!(h_small_suf.starts_with("HTTP/1.1 206 Partial Content"));
    assert_eq!(header_value(&h_small_suf, "content-range").as_deref(), Some("bytes 0-6/7"));
    assert_eq!(b_small_suf, b"1234567");

    // 9. Zero-length file: full 200 OK (Content-Length: 0), Range -> 416 bytes */0
    let (h_emp_ok, b_emp_ok) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=empty_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            t_empty
        ),
    );
    assert!(h_emp_ok.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(header_value(&h_emp_ok, "content-length").as_deref(), Some("0"));
    assert!(b_emp_ok.is_empty());

    let (h_emp_rng, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=empty_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=0-0\r\nConnection: close\r\n\r\n",
            t_empty
        ),
    );
    assert!(h_emp_rng.starts_with("HTTP/1.1 416 Range Not Satisfiable"));
    assert_eq!(header_value(&h_emp_rng, "content-range").as_deref(), Some("bytes */0"));

    // 10. Unsatisfiable & malformed & overflow & non-ASCII ranges -> 416
    for bad_range in [
        "bytes=9999999-",
        "bytes=5-2",
        "bytes=-0",
        "bytes=9999999999999999999999999-",
        "bytes=invalid",
        "items=0-3",
        "ééabc=0-3",
    ] {
        let (h_416, _) = raw_http(
            port,
            &format!(
                "GET /api/recordings/stream?id=tiny_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: {}\r\nConnection: close\r\n\r\n",
                t_small, bad_range
            ),
        );
        assert!(
            h_416.starts_with("HTTP/1.1 416 Range Not Satisfiable"),
            "Expected 416 for {}, got {}",
            bad_range,
            h_416
        );
        assert_eq!(header_value(&h_416, "content-range").as_deref(), Some("bytes */7"));
        assert_common_stream_security_headers(&h_416);
    }

    // HEAD with multi-range -> 200 OK, 0 body bytes; HEAD with unsatisfiable range -> 416, 0 body bytes
    let (h_head_multi, b_head_multi) = raw_http(
        port,
        &format!(
            "HEAD /api/recordings/stream?id=tiny_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=0-1, 4-5\r\nConnection: close\r\n\r\n",
            t_small
        ),
    );
    assert!(h_head_multi.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(header_value(&h_head_multi, "content-length").as_deref(), Some("7"));
    assert!(b_head_multi.is_empty());

    let (h_head_416, b_head_416) = raw_http(
        port,
        &format!(
            "HEAD /api/recordings/stream?id=tiny_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=99-\r\nConnection: close\r\n\r\n",
            t_small
        ),
    );
    assert!(h_head_416.starts_with("HTTP/1.1 416 Range Not Satisfiable"));
    assert_eq!(header_value(&h_head_416, "content-range").as_deref(), Some("bytes */7"));
    assert!(b_head_416.is_empty());

    // 11. Replace tiny file in-place and confirm updated Content-Length and bytes reflect replacement
    fs::write(&small_path, b"REPLACED_LONGER_CONTENT").unwrap();
    let (h_rep, b_rep) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=tiny_sample.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            t_small
        ),
    );
    assert!(h_rep.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(header_value(&h_rep, "content-length").as_deref(), Some("23"));
    assert_eq!(b_rep, b"REPLACED_LONGER_CONTENT");

    // 12. Simulate HTML5 <video> seeking on MP4 with ftyp + mdat + moov at EOF
    let mut mp4_eof_moov = Vec::new();
    mp4_eof_moov.extend_from_slice(&24u32.to_be_bytes());
    mp4_eof_moov.extend_from_slice(b"ftypmp42");
    mp4_eof_moov.extend_from_slice(&0u32.to_be_bytes());
    mp4_eof_moov.extend_from_slice(b"mp42isom");
    let mdat_payload = vec![0xAAu8; 128 * 1024];
    mp4_eof_moov.extend_from_slice(&((8 + mdat_payload.len()) as u32).to_be_bytes());
    mp4_eof_moov.extend_from_slice(b"mdat");
    mp4_eof_moov.extend_from_slice(&mdat_payload);
    let moov_start = mp4_eof_moov.len();
    let mut moov_box = Vec::new();
    moov_box.extend_from_slice(&40u32.to_be_bytes());
    moov_box.extend_from_slice(b"moov");
    moov_box.extend_from_slice(&32u32.to_be_bytes());
    moov_box.extend_from_slice(b"mvhd");
    let mut mvhd_payload = vec![0u8; 24];
    mvhd_payload[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd_payload[16..20].copy_from_slice(&3000u32.to_be_bytes());
    moov_box.extend_from_slice(&mvhd_payload);
    mp4_eof_moov.extend_from_slice(&moov_box);

    let eof_path = out_dir.join("eof_moov.mp4");
    fs::write(&eof_path, &mp4_eof_moov).unwrap();
    let t_eof = issue("eof_moov.mp4");

    let (h_moov_seek, b_moov_seek) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=eof_moov.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=-{}\r\nConnection: close\r\n\r\n",
            t_eof, moov_box.len()
        ),
    );
    assert!(h_moov_seek.starts_with("HTTP/1.1 206 Partial Content"));
    assert_eq!(
        header_value(&h_moov_seek, "content-range").as_deref(),
        Some(format!("bytes {}-{}/{}", moov_start, mp4_eof_moov.len() - 1, mp4_eof_moov.len()).as_str())
    );
    assert_eq!(b_moov_seek, moov_box);

    // 13. Closing SettingsWindow revokes all active stream tickets
    settings.close();
    let (h_after_close, _) = raw_http(
        port,
        &format!(
            "GET /api/recordings/stream?id=eof_moov.mp4&ticket={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            t_eof
        ),
    );
    assert!(h_after_close.starts_with("HTTP/1.1 403 Forbidden"));

    let _ = fs::remove_dir_all(&out_dir);
}
