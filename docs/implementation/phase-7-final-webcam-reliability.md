# Phase 7 Step 6: Final Webcam Reliability, Stress Testing & Hardware Acceptance

**Date**: 2026-11-27  
**Component**: OpenScreenRec Phase 7 (Webcam Capture, GPU Picture-in-Picture Compositor, Camera Coordinator & Settings/Toolbar UI)  
**Test Hardware & Toolchain**: Windows (4 logical CPU cores), `Integrated Webcam` (`640x480` & `640x360` @ `30 FPS`, converted to `RGB32`), Intel Quick Sync H.264 Hardware MFT (`CLSID 4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`, `Async: true`), 48 kHz Stereo AAC-LC (192 kbps), `1600x900` Primary Monitor, `ffprobe` / `ffmpeg`.

---

## 1. Final Acceptance Verdict

**Verdict: `VERIFIED`**

Phase 7 (Steps 1–6) meets all reliability, synchronization, GPU resource ownership, API security, UI lifecycle, and regression acceptance criteria across automated unit/integration tests (`58 passed, 0 failed`), production frontend builds (`tsc && vite build`), 11 Phases 1–7 CLI verification suites, decoded MP4 packet/frame visual inspection, 25× preview stress cycles, 10× consecutive webcam recordings, multi-cycle pause/resume matrices, 10 Hz live preview performance benchmarking, 3× paired 60-second isolated runs, and a sustained 5-minute (`300s`) 60 FPS hardware benchmark.

> **Scope Transparency Note**: Live hardware validation used the host system's built-in `Integrated Webcam`. Physical USB external camera unplug/replug during active streaming was not physically performed; disconnection/unavailability, exclusive device contention, and post-contention recovery were verified deterministically through invalid device IDs, controlled exclusive `WebcamCaptureSession` contention, and subsequent clean re-acquisition.

---

## 2. Targeted Step 6 Audit & Hardening Applied

During the Step 6 full-pipeline audit prior to stress testing, three targeted hardenings and instrumentation additions were implemented (with zero architectural redesign and preserving the 4-slot `OutputTexturePool` bound):

1. **Pause / Resume Timeline Ordering & Paused Webcam Frame Exclusion ([recording.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/app/src/recording.rs))**:
   - Fixed `ActiveRecording::resume()` so `total_paused_100ns` and `pause_records` (`pause_start_qpc_100ns..resume_qpc_100ns`) are committed *before* clearing `pause_flag.store(false, Ordering::SeqCst)`. This prevents the encoder thread from computing shifted QPC timestamps using stale pause totals immediately at resume wakeup.
   - Added `VideoFrameSubmitter::is_in_paused_interval(ts_100ns)` to filter both WGC frames queued right around pause boundaries and any `WebcamFrame` whose `qpc_receipt_100ns` falls inside an active or completed pause window.
2. **Pool Contention, Retry & Sleep-Overshoot Telemetry ([pip_compositor.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/capture/src/pip_compositor.rs), [recording.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/app/src/recording.rs), [main.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/app/src/main.rs))**:
   - Added `pool_total_retries`, `pool_max_attempts`, `pool_max_single_sleep_ms`, `pool_timed_out_max_wait_ms`, `max_compositor_dispatch_ms`, and `private_bytes` (`PROCESS_MEMORY_COUNTERS_EX::PrivateUsage`) telemetry across `OutputTexturePool`, `PipCompositorStats`, `RecordingStats`, and `--bench-isolated`.
3. **Preview Caching & Latency Telemetry ([camera_coordinator.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/capture/src/camera_coordinator.rs), [settings_window.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/desktop-shell/src/settings_window.rs))**:
   - Added `PreviewMetrics` (`requests`, `cache_hits`, `encode_count`, `encode_ms_sum`, `encode_ms_max`, `last_png_bytes`) exposed via `CameraSessionCoordinator::preview_metrics()` and serialized in `GET /api/webcams`.

---

## 3. Backpressure & Pool-Wait Investigation (Root Cause Confirmed)

In earlier 5-minute stress telemetry, `max_pool_wait_ms` (`~48–59 ms`) exceeded `OutputTexturePool`'s `15 ms` timeout threshold despite immediate `1 ms` retries. Step 6 instrumentation confirmed the exact mechanism empirically:

- **Mechanism in `OutputTexturePool::acquire`**: The wait loop evaluates `start.elapsed() >= max_wait` (`15 ms`) **before** sleeping via `std::thread::sleep(Duration::from_millis(1))`. Under Windows scheduler timer coalescing and transient QSV/desktop load, a `1 ms` sleep can wake up significantly later (`max_single_sleep_ms = 20.420 ms` in the 300s run). When a slot becomes free during that sleep overshoot, the subsequent availability check succeeds immediately, recording total wall wait up to `wait_max = 59.51 ms` without discarding a freshly released surface. When all 4 slots remain retained by Media Foundation at wake (`mf_retained`), timeout drop triggers (`to_max = 24.026 ms`).
- **Measured Impact (300s 1600×900 @ 60 FPS)**: Across `17,589` WGC frames, `130` acquires experienced contention (`wait_sum = 968.38 ms`, `0.32%` of recording time) and `114` frames (`0.65%`) dropped solely due to `mf_retained` (`max_slot_retention_ms = 356.042 ms`, `0` GPU-pending drops), delivering `17,475` monotonic frames (`58.19 FPS`) with zero texture corruption.
- **Decision**: Retain the bounded `4`-texture pool (`OutputTexturePool`) and `15 ms` pre-sleep bound without enlarging the pool or removing backpressure, as post-sleep surface acceptance maximizes visual continuity while strictly protecting live MFT-bound DXGI surfaces.

---

## 4. Lifecycle, Stress & Fault Isolation Verification (`--test-webcam-stress`)

All checks in `.\target\release\openscreenrec.exe --test-webcam-stress` passed against physical `Integrated Webcam` (`640x480` RGB32):

| Test Scenario | Outcome | Key Measured Evidence |
|---|---|---|
| Startup Disabled / Idle Guard | PASS | `state=Idle`, `owner=None`, preview PNG refused (`Err`) |
| Settings Open Without Preview | PASS | `SettingsWindow::new_with_coordinator` leaves coordinator `Idle` |
| Explicit Preview Start & Duplicate Reuse | PASS | `PreviewStarting` -> `PreviewActive`; duplicate start reuses session |
| Manual Stop & `/api/close` Cleanup | PASS | Both manual `stop_preview` and `/api/close` transition cleanly to `Idle` |
| Preview-to-Recording Preemption | PASS | Active preview preempted to `Owner::Recording`; stop returns to `Idle` (no auto-reopen); valid MP4 verified |
| Cancel During Camera Init (~40ms) | PASS | Cancels cleanly, partial MP4 deleted, coordinator `Idle` |
| Invalid Camera Device Startup Isolation | PASS | `nonexistent_step6_camera_id` isolated; desktop+audio MP4 verified via `ffprobe`/`ffmpeg`; `Idle` |
| **25× Repeated Preview Start/Stop Cycles** | PASS | Total `39.56s`, `max_cycle=1872.4ms`, `png_frames=20` (on all 20 non-fast-cancel cycles), RSS `246.43 -> 56.03 MB`, Private `222.86 -> 31.17 MB` |
| **10× Consecutive 3s Webcam Recordings** | PASS | Runs `1–10` all passed (`83–95` video frames, `41–54` cam frames, `0` non-monotonic PTS, deep `ffprobe` + `ffmpeg` decode verified), final RSS `304.14 MB`, Private `279.96 MB` mid-burst |
| **Camera-in-Use Contention & Recovery** | PASS | Direct exclusive `WebcamCaptureSession` active while recording ran (`Device preempted / disconnected` logged); `92` desktop frames + audio succeeded; after releasing lock, recovery run recorded `92` screen frames, `47` cam frames, `42` fresh PiP frames |

---

## 5. Visual Geometry Matrix, Pause/Resume & 10 Hz Preview Perf (`--test-webcam-matrix`)

### 5.1 Decoded MP4 Geometry, Scaling & Visual Frame Inspection

Four 5-second hardware recordings were analyzed with `ffprobe -show_packets` (monotonic PTS check across all video & audio packets), full-file `ffmpeg -v error -i <mp4> -f null -` decode (`0` errors), and decoded PNG inspection (`t = 4.2s`):

| Case | Position / Shape / Size | Mirror / Scale / Audio | Verified MP4 & Packet Output | Visual Inspection Findings |
|---|---|---|---|---|
| Case 1 | `TopLeft` / `Circle` / `Small` (18%) | `mirror=true` / `1600x900` / Audio ON | `1600x900`, `v_pkts=152`, `a_pkts=239`, `cam=106`, `fresh=101`, `0` decode errors | Crisp circular `TopLeft` overlay, clean white anti-aliased border, horizontal mirror verified |
| Case 2 | `TopRight` / `RoundedRect` / `Medium` (24%) | `mirror=false` / `1280x720` (`P720`) / Audio OFF | `1280x720`, `v_pkts=154`, `a_pkts=0`, `cam=99`, `fresh=96`, `0` decode errors | Desktop accurately downscaled to 720p; `TopRight` un-mirrored `RoundedRect` with clean border |
| Case 3 | `BottomLeft` / `Circle` / `Large` (32%) | `mirror=false` / `1600x900` / Audio ON | `1600x900`, `v_pkts=152`, `a_pkts=238`, `cam=113`, `fresh=109`, `0` decode errors | Properly centered large circle crop in `BottomLeft`, zero stretching or taskbar clipping |
| Case 4 | `BottomRight` / `RoundedRect` / `Medium` (24%) | `mirror=true` / `1600x900` / Audio ON | `1600x900`, `v_pkts=152`, `a_pkts=238`, `cam=111`, `fresh=106`, `0` decode errors | Crisp mirrored `BottomRight` `RoundedRect` overlay positioned neatly above taskbar |

### 5.2 Pause / Resume & Mid-Recording Edge Cases

| Scenario | Wall / Active Timeline | Packets & Checks |
|---|---|---|
| **P1: 1 Pause/Resume (1.5s pause)** | `5.58s` wall / `4.05s` timeline | `v_pkts=121`, `a_pkts=193`, `cam=125`, `non_mono=0`; `t=1.5s` frame (`5_pause1_pre.png`) shows clean screen-only before first camera warmup frame arrives (no black placeholder box); `t=3.0s` frame (`6_pause1_post.png`) renders live PiP after resume |
| **P2: 4 Pause/Resume Cycles** | `5.65s` wall / `4.11s` timeline | `v_pkts=121`, `a_pkts=194`, `non_mono=0`, `0` decode errors |
| **P3: 10 Pause/Resume Cycles** | `8.08s` wall / `5.56s` timeline | `v_pkts=167`, `a_pkts=263`, `cam=205`, `non_mono=0`, `0` decode errors |
| **P4: Stop Immediately After Resume** | Immediate stop (`150ms`) | `encoded=67`, `non_mono=0`, `0` decode errors |
| **P5: Stop While Paused** | Stop in paused state | `encoded=63`, `non_mono=0`, `0` decode errors, `Idle` |
| **P6: Stop During Webcam Init** | Stop at `120ms` | Returned cleanly without hang, coordinator `Idle` |
| **P7: Cancel During Recording** | Cancel at `1500ms` | Partial MP4 file deleted, coordinator `Idle` |

### 5.3 Live Preview 10 Hz Performance & 10× SSE Cleanup Benchmark

- **10 Hz Polling (100 requests over 10s)**: `100/100` HTTP `200 OK` responses, avg HTTP roundtrip `27.49 ms`, max HTTP roundtrip `56.81 ms`, average PNG payload `1,229,438 bytes` (`640x480` lossless PNG), `PreviewMetrics = { requests: 101, cache_hits: 0, encode_count: 101, encode_ms_sum: 2157.32 ms (~21.36 ms/frame), encode_ms_max: 43.44 ms }`.
- **Memory & SSE Teardown**: Process working set dropped `276.72 MB -> 41.99 MB` and private usage dropped `253.23 MB -> 17.54 MB` after `/api/close`; `10×` repeated `GET /api/events` + `POST /api/close` cycles completed cleanly with `state=Idle`.

---

## 6. Isolated Performance Benchmarks (`--bench-isolated`, Release Binary)

All runs captured `1600x900 @ 60 FPS`, Intel Quick Sync H.264 HW MFT + 48 kHz AAC, on 4 logical CPU cores:

| Run | Mode / Duration | Encoded / Avg FPS | Cam FPS / Fresh | Pool Drops (MF/GPU) | Contended / Wait Max | Avg Comp / Avg Up | Proc CPU (1c / Total) | Peak RAM / Priv RAM | Finalize |
|---|---|---|---|---|---|---|---|---|---|
| Baseline 1/3 | 60s (`60.06s`) | `3563` / `59.37` | — | `0` | `0` / `0.00ms` | — | `12609ms` (`21.00%` / `5.25%`) | `352.20` / `122.36 MB` | `4.39ms` |
| Baseline 2/3 | 60s (`60.03s`) | `3602` / `60.02` | — | `0` | `0` / `0.00ms` | — | `10921ms` (`18.19%` / `4.55%`) | `262.97` / `103.39 MB` | `6.14ms` |
| Baseline 3/3 | 60s (`60.08s`) | `3556` / `59.25` | — | `0` | `0` / `0.00ms` | — | `11280ms` (`18.78%` / `4.69%`) | `234.38` / `135.71 MB` | `5.23ms` |
| **Baseline 3-Run Mean** | **60s** | **`59.55 fps`** | — | **`0`** | — | — | **`11603ms` (`4.83%` tot)** | **`283.18` / `120.49 MB`** | **`5.25ms`** |
| Webcam 1/3 | 60s (`60.02s`) | `3610` / `59.90` | `29.89` / `3460` | `1 (1/0)` | `101` / `14.16ms` | `1.172` / `1.275ms` | `20077ms` (`33.45%` / `8.36%`) | `427.78` / `144.19 MB` | `4.89ms` |
| Webcam 2/3 | 60s (`60.10s`) | `3624` / `60.02` | `29.89` / `3499` | `0` | `83` / `17.50ms` | `1.075` / `1.241ms` | `19374ms` (`32.24%` / `8.06%`) | `411.86` / `136.21 MB` | `3.11ms` |
| Webcam 3/3 | 60s (`60.03s`) | `3626` / `60.02` | `29.89` / `3483` | `0` | `89` / `17.53ms` | `1.114` / `1.237ms` | `20187ms` (`33.63%` / `8.41%`) | `425.92` / `143.81 MB` | `6.79ms` |
| **Webcam 3-Run Mean** | **60s** | **`59.98 fps`** | **`29.89 fps`** | **`0.33`** | **`91` / `16.40ms`** | **`1.120` / `1.251ms`** | **`19879ms` (`8.28%` tot)** | **`421.85` / `141.40 MB`** | **`4.93ms`** |
| **Webcam 5-Min** | **300s (`300.18s`)** | **`17475` / `58.19`** | **`29.96` / `17468`** | **`114 (114/0)`** | **`130` / `59.51ms`** | **`1.197` / `1.358ms`** | **`93437ms` (`31.13%` / `7.78%`)** | **`395.37` / `178.30 MB`** | **`141.62ms`** |

- **Overhead Summary (60s Means)**: Webcam composition added `+3.45%` normalized CPU (`+8276 ms` CPU across 60s) and `+20.91 MB` private memory commit (`+138.67 MB` peak working set including D3D11/MF buffers), while sustaining full `59.98 fps` output with `0` non-monotonic PTS errors across all runs.
- **5-Minute Stability**: `dur=300.30s` matches `wall=300.18s`, `non_mono=0`, `cam_fps=29.96 fps` (`8,954` frames), `stale=0`, `max_sleep=20.420ms`, `max_ret=356.042ms`, `priv_ram=178.30 MB` (no runaway leak).

---

## 7. Automated Test, UI Build & Phases 1–7 Regression Summary

Executed cleanly after final edits:

- `cargo test --workspace`: **58 passed, 0 failed** (`screenrec-audio` 14, `screenrec-capture` 4 unit + 7 `pip_compositor_test` + 3 `webcam_test`, `screenrec-core` 16, `screenrec-desktop-shell` 1 `webcam_api_test`, `screenrec-display` 2, `screenrec-encoder` 4 unit + 5 `mf_lifetime_test`, `screenrec-hotkey` 2).
- `npm run build --prefix ui`: **PASSED** (`tsc && vite build`, 1594 modules bundled cleanly in `5.27s`).
- **Phases 1–7 Release CLI Suites (11/11 PASSED)**:
  - `--test-record 3` (Phase 2 screen recording: 178 frames, `60.02 fps`)
  - `--test-av-record 3` (Phase 3 A/V mux: 181 video, 142 AAC)
  - `--test-av-pause` (Phase 3 pause/resume: 293 finalized frames)
  - `--test-lifecycle` (Phase 2/3 start/pause/resume/cancel/stop matrix)
  - `--test-library` (Phase 4 56-file scan, thumbnails, traversal protection, SSE)
  - `--test-settings` (Phase 5 config presets, security, 15/60 FPS, 720p VPP, SW/HW MFT)
  - `--test-settings-window` (Phase 5 Edge UI injection & WASAPI settings payload)
  - `--test-screenshot` (Phase 6 display/virtual/region PNG capture, clipboard, library APIs)
  - `--test-webcam` (Phase 7 Step 2 enumeration, `640x480`/`640x360`, invalid device isolation)
  - `--test-webcam-ui` (Phase 7 Step 5 7-part HTTP security, preview, preemption & recovery)
  - `--test-webcam-record` (Phase 7 Step 4 compositor corner/shape/scaling/isolation suite)
  - Plus `--test-webcam-stress` and `--test-webcam-matrix` (Phase 7 Step 6 suites documented above)
