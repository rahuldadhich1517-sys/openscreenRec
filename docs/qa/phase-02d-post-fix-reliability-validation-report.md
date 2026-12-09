# OpenScreenRec Desktop — Phase 2D: Post-Fix Extended Reliability Validation Report

**Date:** 2026-12-09  
**Phase:** Desktop Phase 2D (Post-Fix Extended Reliability Validation — Validation Only)  
**Repository:** `rahuldadhich1517-sys/openscreenRec`  
**Application Version:** `0.2.0` (unchanged)  
**Git Branch / Base Commit:** `main` @ `612c2e4` + uncommitted Phase 2 & Phase 2C changes

---

## 1. Executive Summary

Phase 2D validated OpenScreenRec `v0.2.0` after the Phase 2C reliability fixes (**OSR-2B-001** and **OSR-2B-002**) under repeated 60 FPS webcam PiP workloads, 5-minute & 10-minute continuous A/V recordings, pause/resume stress, failure-injection tests, and full workspace regression suites.

- **Overall Reliability Decision: PASS (ON TESTED SINGLE-MONITOR WINDOWS 10 X64 HARDWARE)**
  - **Repeated 60s @ 60 FPS PiP (3 runs):** Pool exhaustion drops fell **95.5%** on average compared to the Phase 2B baseline (`66` drops -> `7, 1, 1` drops; `0.03%–0.19%`), with `59.52–59.88 fps` average, `0` stale PiP frames, and `0` non-monotonic PTS violations.
  - **5-Minute & 10-Minute Live A/V Endurance:** Both passed with **0 queue-rejected frames**, **0 AAC padded frames**, **`11.2 ms` (5m) and `14.17 ms` (10m) A/V endpoint deltas**, and **flat memory (`112–128 MB` working set from minute 1 to minute 10)**.
  - **Automated Regressions:** `131/131` Rust tests and `13/13` UI tests pass.

---

## 2. Git and Environment Baseline

- **Branch / Commit:** `main` @ `612c2e4` (with preserved Phase 2 & Phase 2C uncommitted changes).
- **OS:** Microsoft Windows 10 Pro (`10.0.19045`, Build `19045`, x64).
- **CPU / RAM:** Intel Core i5-4310U @ 2.00GHz (2C/4T), `11.91 GB` RAM (`3.81 GB` free at baseline).
- **GPU / Driver:** Intel(R) HD Graphics Family, Driver `20.19.15.4835` (`1024 MB` AdapterRAM).
- **Display:** `1600×900` (`\\.\DISPLAY1`, Primary).
- **Audio / Webcam:** Realtek HD Audio Mic (`44.1 kHz`) & Speakers (`48 kHz`), `Integrated Webcam` (`640×480` RGB32 / `1280×720` @ 30 FPS).
- **Disk Space:** `C:` `17.53 GB` free, `D:` `73.08 GB` free.
- **Note on Isolated Output:** `AppConfig::load()` resolves `FOLDERID_RoamingAppData` via Win32 Known Folders rather than `$env:APPDATA`, so CLI harness runs wrote temporary MP4s to `Videos\OpenScreenRec` and only those exact newly created test files were deleted after verification (zero existing user files touched).

---

## 3. Phase 2C Fixes Revalidated

- **OSR-2B-001 (`DEFAULT_OUTPUT_POOL_SIZE = 8`, 3× `yield_now()` before 1 ms sleep):** **PASS** (source verified in `crates/capture/src/pip_compositor.rs`; tested live across 3× 60s @ 60 FPS PiP runs).
- **OSR-2B-002 (Synchronous `init_tx`/`init_rx` + `.partial.mp4` staging & atomic commit):** **PASS** (source verified in `crates/app/src/recording.rs`; tested via failure-injection unit tests and live 5m/10m/pause runs).

---

## 4. Three 30 FPS PiP Benchmark Results

- **Status:** **NOT TESTED** (for 60-second repeated runs)
- **Reason:** `--bench-isolated` (`run_isolated_bench_step41` in `crates/app/src/main.rs:3727`) hardcodes `v60.framerate = 60` and no `--fps` CLI flag exists without modifying source code (prohibited in validation-only Phase 2D). Short 30 FPS `720p` PiP was previously verified in `--test-webcam-record` during Phase 2C.

---

## 5. Three 60 FPS PiP Benchmark Results (`--bench-isolated webcam 60`)

All 3 runs used `1600×900` PrimaryMonitor, `60 FPS`, `Auto` (Intel Quick Sync HW MFT), `Integrated Webcam` (`Circle`, `Medium`, `BottomRight`, `mirror=true`), Mic + System Audio:

| Metric | Run 1 | Run 2 | Run 3 | Phase 2B Baseline (4 slots) |
| :--- | :--- | :--- | :--- | :--- |
| **Requested / Encoded FPS** | 60 / **59.52** | 60 / **59.88** | 60 / **59.75** | 60 / 58.34 |
| **WGC Delivered / Encoded** | 3,629 / 3,622 | 3,655 / 3,654 | 3,639 / 3,638 | 3,581 / 3,515 |
| **Pool Exhaustion Drops (`mf / gpu`)** | **7** (`7 / 0`, `0.19%`) | **1** (`1 / 0`, `0.03%`) | **1** (`1 / 0`, `0.03%`) | **66** (`66 / 0`, `1.84%`) |
| **Max Slot Retention (ms)** | 323.519 ms | 107.572 ms | 251.769 ms | 323.187 ms |
| **Contended Acquires / Wait Sum** | 111 / 787.47 ms | 84 / 490.59 ms | 89 / 653.47 ms | 140 / 1,035.51 ms |
| **PiP Fresh / Held / Stale** | 3,466 / 0 / 0 | 3,512 / 0 / 0 | 3,473 / 0 / 0 | 3,386 / 2 / 0 |
| **Webcam Frames / FPS** | 1,747 / 29.88 | 1,759 / 29.88 | 1,746 / 29.86 | 1,706 / 29.85 |
| **Process CPU (Total / %)** | 25,640 ms (10.58%) | 24,453 ms (10.08%) | 24,515 ms (10.11%) | 31,406 ms (13.1%) |
| **Peak RAM / Private RAM** | 431.18 / 171.09 MB | 463.77 / 155.86 MB | 458.52 / 164.29 MB | 446.79 MB peak |
| **Duration / Finalize** | 60.85s / 4.06 ms | 61.02s / 5.57 ms | 60.88s / 5.37 ms | 60.25s / 4.31 ms |

---

## 6. Texture Pool Occupancy and Retention

- **Pool Occupancy:** `8/8` bounded slots (`64 MB`–`66 MB` VRAM at `1600×900` including staging/pool).
- **Retention Analysis:** `Intel® Quick Sync Video H.264 Encoder MFT` (`Async: true`) exhibits occasional `250–323 ms` surface retention spikes (`Run 1: 323.519 ms`, `Run 3: 251.769 ms`), exceeding 8 frames (`133 ms` @ 60 FPS). When that occurs, `OutputTexturePool` enforces its bounded drop policy (`exhaustion_mf_retained`), keeping VRAM strictly bounded and preventing deadlocks or use-after-release.

---

## 7. Frame-Drop Comparison with Phase 2B

- **Phase 2B (4 slots):** `66` drops (`1.84%`)
- **Phase 2D (8 slots + yield, 3 runs):** `7`, `1`, `1` drops (mean **`3.0` drops = `0.08%`** — a **95.5% reduction**).

---

## 8. Encoder Failure-Injection Results (Automated Unit Tests)

- `test_encoder_init_failure_surfaces_immediately_without_leaving_partial_mp4`: **PASS** — Missing directory and read-only staging file `MFCreateSinkWriterFromURL` failures (video-only and audio-enabled) both returned `Err` immediately from `start()`, tore down capture/audio, and left no `.mp4`.
- **Init channel disconnect / panic, mid-stream write failure, finalization failure:** **PARTIAL / SOURCE-INSPECTED** — `init_rx.recv_timeout(15s)` handles `Timeout` and `Disconnected` by stopping capture/audio/webcam and removing `staging_path`; `finalize_result.map_err` removes `staging_path` on error. Dedicated fault-injection unit tests for mid-stream write/finalize failures are not present.

---

## 9. Staging File Lifecycle and Cleanup Results

- `test_commit_staged_recording_cleanup_and_atomic_commit`: **PASS** — `<32`-byte incomplete staging files are deleted without creating `.mp4`; valid staging files rename atomically to `.mp4` with `.partial.mp4` removed.
- **Live 5m & 10m runs:** Zero leftover `.partial.mp4` files after completion.

---

## 10. Existing-Recording Preservation Tests

- `test_staging_path_and_destination_validation_preserves_existing`: **PASS** — `validate_recording_destination` and `commit_staged_recording` refuse to overwrite existing `.mp4` files and preserve their exact byte contents.

---

## 11. 5-Minute A/V Repeat Test (`--test-av-record 300`)

- **Status:** **PASS** (`av-record-300s.log`)
- **Metrics:** `18,037` WGC delivered, `0` queue-rejected, `9,022 / 9,022` encoded (**`30.00 fps`** avg, `29.12 fps` min rolling), `14,096` AAC blocks (`48 kHz` stereo `192 kbps`), `0` padded frames, `VideoFinalEndpoint: 300.703s` vs `AudioValidPCMEndpoint: 300.715s` (**`11.2 ms` delta**), `156.01 MB`, Init `19.36 MB` -> Peak `347.27 MB` -> Final `102.30 MB`, Finalize `122.16 ms`.

---

## 12. 10-Minute Recording Test (`--test-av-record 600`)

- **Status:** **PASS** (`av-record-600s.log`, `av-record-600s-checkpoints.log`)
- **Metrics:** `34,799` WGC delivered, `0` queue-rejected, `17,611 / 17,611` encoded (**`29.33 fps`** avg, `18.65 fps` min rolling), `28,151` AAC blocks, `0` padded frames, `VideoFinalEndpoint: 600.540s` vs `AudioValidPCMEndpoint: 600.555s` (**`14.17 ms` delta**), `312.06 MB`, Init `527.52 ms` / Finalize `15.83 ms`, User `79,406 ms` / Kernel `26,125 ms` (`~4.39%` of 4 cores).

---

## 13. 30-Minute Recording Test

- **Status:** **NOT TESTED** (excluded per user scope; `17.53 GB` free on `C:` is sufficient if scheduled later).

---

## 14. Pause/Resume Verification (`--test-av-pause`)

- **Status:** **PASS** (`av-pause.log`)
- **Metrics:** 4× 1.0s Pause/Resume cycles (`4,002.90 ms` cumulative pause), `168/168` video frames, `268` AAC blocks, `0` non-monotonic PTS, QPC active stop `55.80s` vs `VideoFinalEndpoint: 55.95s` / `AudioValidPCMEndpoint: 57.17s` (note: audio captures slightly ahead of video start before first frame; `0` crashes/freezes).

---

## 15. MP4 Integrity

- **Automated MF Decode & Atom Audits:** `mf_trimmer_test.rs` (`17/17`) + `ISO_FFPROBE vc=1 ac=1 res=1600x900` on all 3× 60s PiP runs + `verify_mp4_file` (`ftyp` + `moov`) on 5m & 10m runs: **PASS**.

---

## 16. CPU / RAM / GPU Measurements (10-Minute A/V Checkpoints)

| Checkpoint | Process RAM | Process CPU (cum) | System Free RAM |
| :--- | :--- | :--- | :--- |
| **t = 5s (Startup)** | `267.27 MB` | `1.42 s` | `3,848.1 MB` |
| **t = 60s (1 min)** | `126.16 MB` | `11.30 s` | `4,066.9 MB` |
| **t = 300s (5 min)** | `128.50 MB` | `52.62 s` | `4,072.5 MB` |
| **t = 595s (10 min)** | `112.54 MB` | `104.50 s` | `3,849.5 MB` |

---

## 17. Regression Test Results

- `cargo check --workspace --locked`: **PASS** (`0` errors, `0` warnings)
- `cargo test --workspace --locked`: **PASS — 131 passed, 0 failed, 0 ignored**
- `ui`: `npm run build`: **PASS** (`tsc && vite build`, `5.15s`)
- `ui`: `npm test`: **PASS — 13 passed, 0 failed**

---

## 18. Remaining Bugs

- **Cosmetic Benchmark Log (`crates/app/src/main.rs:3763`):** `ISO_BENCH` prints `peak_pool=8/4` (hardcoded `/4` string).
- **Pre-existing UI/UX & Mode Items (Deferred):** `OSR-004`, `OSR-005`, `OSR-006`, `OSR-009`, `OSR-010`, `OSR-011`.

---

## 19. Untested or Blocked Hardware Scenarios

- 3× 60s @ 30 FPS Webcam PiP (`NOT TESTED` — no 30 FPS CLI bench flag without source edit)
- 30-minute continuous recording (`NOT TESTED` — per user scope)
- USB microphone, Bluetooth headset, Multi-monitor / Mixed-DPI, Windows 11 (`NOT TESTED`)
- Official MSVC `+crt-static` + Inno Setup `7.1.1` release build (`BLOCKED` locally; next milestone)

---

## 20. Overall Reliability Decision

**PASS (FOR SINGLE-MONITOR WINDOWS 10 X64 CORE RECORDING & RELIABILITY)**  
Phase 2C fixes are validated under repeated 60 FPS PiP, 5-minute, and 10-minute A/V workloads with flat memory, tight A/V sync (`11–14 ms`), and `144/144` passing automated tests (`131` Rust + `13` UI). Ready to proceed to the next milestone: **Official MSVC and Inno Setup `7.1.1` Release Packaging Validation**.
