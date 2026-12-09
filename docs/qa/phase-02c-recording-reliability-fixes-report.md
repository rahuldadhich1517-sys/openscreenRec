# OpenScreenRec Desktop — Phase 2C: Recording Reliability & Encoder Failure Recovery Report

**Date:** 2026-12-09  
**Phase:** Desktop Phase 2C (Recording Reliability & Encoder Failure Recovery)  
**Repository:** `rahuldadhich1517-sys/openscreenRec`  
**Version:** `0.2.0` (unchanged)  
**Git Branch / Base Commit:** `main` @ `612c2e4` + Phase 2 & Phase 2C uncommitted changes

---

## 1. Executive Summary

Phase 2C resolved both reliability bugs discovered in Phase 2B (**OSR-2B-001** and **OSR-2B-002**) without altering any UI/UX design or application version:

1. **OSR-2B-001 (`OutputTexturePool` Exhaustion during 60 FPS Webcam PiP):** Eliminated all `66` (`1.8%`) pool exhaustion frame drops in the 60-second 60 FPS Intel Quick Sync Hardware MFT + Webcam PiP benchmark (`3,644/3,644` frames encoded at `60.02 fps`, `0` drops, `-21.4%` process CPU, `-36.69 MB` peak RAM).
2. **OSR-2B-002 (Background `Mp4VideoEncoder::create_with_audio` Failure & Partial MP4s):** Added a synchronous `init_tx`/`init_rx` initialization handshake in `ActiveRecording::start_with_coordinator` and a `.partial.mp4` staging + atomic commit lifecycle. Encoder init failures now surface immediately at `start()`, tear down capture/audio/webcam cleanly, and never leave incomplete `.mp4` files in the user's library.

---

## 2. Git Branch and Commit

- **Branch:** `main`
- **HEAD Commit:** `612c2e4` (`Pin Inno Setup 7.1.1 verification`)
- **Modified Files (Uncommitted):** Includes Phase 2 fixes + Phase 2C changes in `crates/capture/src/pip_compositor.rs`, `crates/capture/tests/pip_compositor_test.rs`, `crates/app/src/recording.rs`, and `crates/app/src/main.rs`.

---

## 3. OSR-2B-001 Root Cause

Inspection of `crates/capture/src/pip_compositor.rs` and Phase 2B telemetry (`docs/qa/phase-02b-evidence/webcam-record.log`) established three compounding causes:
1. **Undersized Bounded Pool (`4` slots):** `PipCompositor::new` allocated only 4 `OutputTexturePool` slots (`~23 MB` VRAM at `1600×900`). At 60 FPS (`16.67 ms`/frame), `Intel® Quick Sync Video H.264 Encoder MFT` (`Async: true`) retains multiple DXGI surface leases via `IMFDXGIBuffer::SetUnknown` simultaneously for async lookahead/encoding (`100%` of the 66 Phase 2B drops were `exhaustion_mf_retained`; `0` were `exhaustion_gpu_pending`).
2. **Windows Sleep Granularity Overshoot:** On contention, `OutputTexturePool::acquire(..., Duration::from_millis(15))` immediately called `std::thread::sleep(Duration::from_millis(1))`. Under Windows' default ~15.6 ms timer tick, a single `sleep(1ms)` frequently overshot `max_wait` (`18.72 ms` observed), causing premature timeout drops even when the MFT released a slot within milliseconds.
3. **Safety Guarantee:** `OutputFrameLease` + `ComPoolLeaseHolder` + `D3D11_QUERY_EVENT` lifetime tracking was already sound and prevented any GPU/encoder race or use-after-release.

---

## 4. OSR-2B-001 Implementation

In `crates/capture/src/pip_compositor.rs`:
- Defined `pub const DEFAULT_OUTPUT_POOL_SIZE: usize = 8;` (bounded pool sized for 60 FPS async HW MFT surface retention; `+4` slots = `+23.04 MB` VRAM at `1600×900`, still strictly bounded) and updated `PipCompositor::new` to use it.
- Updated `OutputTexturePool::acquire` to perform up to 3 `std::thread::yield_now()` calls before falling back to `std::thread::sleep(Duration::from_millis(1))`, avoiding 15.6 ms sleep overshoots on sub-millisecond MFT releases while preserving exact `exhaustion_mf_retained` / `exhaustion_gpu_pending` drop accounting.
- Added `test_output_texture_pool_slow_consumer_recovery_and_bounded_drops` in `crates/capture/tests/pip_compositor_test.rs`.

---

## 5. Texture Pool Before / After Measurements (60s @ 60 FPS Webcam PiP)

| Metric | Before (Phase 2B, 4 slots) | After (Phase 2C, 8 slots + yield) |
| :--- | :--- | :--- |
| **Bounded Pool Size** | `4` slots | `8` slots (`DEFAULT_OUTPUT_POOL_SIZE`) |
| **Peak Pool Occupancy** | `4 / 4` | `8 / 8` *(log line prints `8/4` denominator)* |
| **Pool Contended Acquires** | `140` | `70` (`-50.0%`) |
| **Pool Wait Total (ms)** | `1,035.51 ms` | `498.66 ms` (`-51.8%`) |
| **Max Slot Retention (ms)** | `323.187 ms` | `115.491 ms` (`-64.3%`) |
| **Pool Exhaustion Drops (MF / GPU)** | `66` (`66 / 0`) | **`0` (`0 / 0`)** |

---

## 6. Frame-Drop Before / After Comparison (60s @ 60 FPS Webcam PiP)

| Metric | Before (Phase 2B) | After (Phase 2C) |
| :--- | :--- | :--- |
| **WGC Delivered Frames** | `3,581` | `3,644` |
| **Encoded Video Frames** | `3,515` (`98.16%`) | **`3,644` (`100.00%`)** |
| **Main Screen Avg FPS** | `58.34 fps` | **`60.02 fps`** |
| **Webcam Actual FPS** | `29.85 fps` (`1,706` frames) | `29.88 fps` (`1,761` frames) |
| **PiP Fresh / Held / Stale** | `3,386 / 2 / 0` | **`3,510 / 0 / 0`** |

---

## 7. OSR-2B-002 Root Cause

In `crates/app/src/recording.rs`:
1. `ActiveRecording::start_with_coordinator` spawned `video-encoder-thread` and returned `Ok(Self)` *before* `Mp4VideoEncoder::create_with_audio` ran.
2. Any encoder creation failure was only sent to `completion_tx`, remaining invisible until `stop()` was called.
3. `Mp4VideoEncoder::create_with_audio` wrote directly to the final `.mp4` path, leaving 0-byte or unfinalized `.mp4` files in `Videos\OpenScreenRec` on init/write/finalize errors.

---

## 8. Encoder Initialization Error Propagation

- Added `validate_recording_destination(&output_path_buf)` in `ActiveRecording::start_with_coordinator` to fail immediately on missing parent directories or existing destination files before starting WGC/WASAPI/Webcam.
- Added a bounded `(init_tx, init_rx)` channel: `video-encoder-thread` sends `Ok(())` or `Err(AppError::Encoder(...))` immediately after `Mp4VideoEncoder::create_with_audio(...)`.
- `ActiveRecording::start_with_coordinator` waits on `init_rx.recv_timeout(Duration::from_secs(15))`; on `Err`, it stops `capture`, `audio_subsystem`, and `webcam_session` / `camera_coordinator`, joins `encoder_handle`, deletes the staging file, restores `SetThreadExecutionState`, and returns `Err` synchronously.
- `handle_capture_request` in `crates/app/src/main.rs` logs the error via `screenrec_core::log_error("Recording", ...)` and resets `StateMachine`, `DesktopShell`, and `SettingsWindow` to `Idle`.

---

## 9. Temporary Output Lifecycle

- `make_recording_staging_path(final_path)` derives `<stem>.partial.mp4` in the same directory (already excluded from `RecordingLibrary` by `screenrec_core::library::is_partial_staging_filename`).
- `Mp4VideoEncoder::create_with_audio` writes exclusively to `staging_path`.
- On `stop()`, after `encoder.finalize()` consumes `encoder` (closing the COM file handle), `commit_staged_recording(&staging_path, &final_path)` verifies `!final_path.exists()` and `size >= 32` bytes, then atomically renames `staging_path` -> `final_path`.
- On any init error, write error, finalize error, rename error, or `cancel()`, `staging_path` is removed and `final_path` is never created or overwritten.

---

## 10. Failure-Injection Test Results

Added in `crates/app/src/recording.rs` (`cargo test -p openscreenrec --locked`):
- `test_staging_path_and_destination_validation_preserves_existing`: **PASS** — Verifies missing parent directory fails, `.partial.mp4` matches library exclusion, and existing `.mp4` is preserved.
- `test_commit_staged_recording_cleanup_and_atomic_commit`: **PASS** — Verifies `<32`-byte staging files are deleted without creating `.mp4`, valid staging commits cleanly, and commit refuses to overwrite an existing `.mp4`.
- `test_encoder_init_failure_surfaces_immediately_without_leaving_partial_mp4`: **PASS** — Injects missing-directory and read-only staging-file `MFCreateSinkWriterFromURL` failures (video-only and audio-enabled), verifying `start()` fails immediately and leaves no `.mp4`.

---

## 11. Files Changed

- [crates/capture/src/pip_compositor.rs](file:///d:/Projects/Personal%20Projects/openscreenRec/crates/capture/src/pip_compositor.rs)
- [crates/capture/tests/pip_compositor_test.rs](file:///d:/Projects/Personal%20Projects/openscreenRec/crates/capture/tests/pip_compositor_test.rs)
- [crates/app/src/recording.rs](file:///d:/Projects/Personal%20Projects/openscreenRec/crates/app/src/recording.rs)
- [crates/app/src/main.rs](file:///d:/Projects/Personal%20Projects/openscreenRec/crates/app/src/main.rs)
- [docs/qa/phase-02c-recording-reliability-fixes-report.md](file:///d:/Projects/Personal%20Projects/openscreenRec/docs/qa/phase-02c-recording-reliability-fixes-report.md)

---

## 12. Full Automated Regression Results

| Suite | Result | Details |
| :--- | :--- | :--- |
| `cargo check --workspace --locked` | **PASS** | 0 errors, 0 warnings |
| `cargo test --workspace --locked` | **PASS** | **131 passed, 0 failed, 0 ignored** (`openscreenrec`: 7, `pip_compositor_test`: 8, plus all existing suites) |
| `ui`: `npm run build` | **PASS** | `tsc && vite build` |
| `ui`: `npm test` | **PASS** | **13 passed, 0 failed** |

---

## 13. Live Recording Results (Post-Fix)

All live tests were executed on Windows 10 Pro x64 (`1600×900`, Intel Quick Sync HW MFT, Integrated Webcam, Realtek Audio) and temporary MP4s were cleaned up afterwards (`docs/qa/phase-02c-evidence/`):

- **3-second screen recording (`--test-record 3`):** **PASS** (`104/104` frames, `30.01 fps`, `1.23 MB`, `0` drops).
- **Pause/Resume A/V (`--test-av-pause`):** **PASS** (4× Pause/Resume cycles, `2.56 MB`, QPC deltas reconciled).
- **60-second screen recording (`--test-record 60`):** **PASS** (`30.99 MB`).
- **30 FPS & 60 FPS Webcam PiP (`--test-webcam-record`):** **PASS** (`3,644/3,644` frames @ `60.02 fps`, `0` pool exhaustion drops, `44.60 ms` finalize).

---

## 14. Resource Usage (60s @ 60 FPS Webcam PiP)

- **Process CPU:** `24,686 ms` (`10.2%` of 4 logical cores) vs `31,406 ms` (`13.1%`) in Phase 2B.
- **System-Wide CPU Avg:** `40.45%` vs `60.66%` in Phase 2B.
- **Peak Working Set RAM:** `410.10 MB` vs `446.79 MB` in Phase 2B.
- **Finalization Duration:** `44.60 ms`.

---

## 15. Remaining Risks

- **Cosmetic Log Denominator:** `crates/app/src/main.rs` prints `Peak Pool Occupancy: 8/4` (hardcoded `/4` string) in `--test-webcam-record` summary.
- **Extreme Encoder Stall:** If an encoder stalls for >133 ms (all 8 slots retained + 15 ms `max_wait`), `OutputTexturePool` still drops frames cleanly and increments `pool_exhaustion_dropped_frames` rather than allocating unbounded VRAM.

---

## 16. Tests Not Performed

- **5-minute A/V recording post-Phase 2C:** **NOT TESTED** post-Phase 2C (was run and passed in Phase 2B immediately prior).
- **USB Microphone, Bluetooth Audio, Multi-Monitor, Windows 11, Official MSVC + Inno Setup `7.1.1` Release Build:** **NOT TESTED / BLOCKED** (same hardware/tooling constraints as Phase 2B).

---

## 17. Release-Readiness Impact

- **Improved:** Both Phase 2B P2 reliability bugs (**OSR-2B-001** and **OSR-2B-002**) are resolved and verified by unit, failure-injection, and live 60 FPS PiP hardware tests.
- **Remaining Gate:** Official `v0.2.0` release sign-off still requires running `.github/workflows/release.yml` (MSVC `+crt-static` + Inno Setup `7.1.1`) and validating the `.exe` installer, Windows 11, and USB/Bluetooth audio.
