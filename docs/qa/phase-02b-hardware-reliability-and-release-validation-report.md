# OpenScreenRec Desktop — Phase 2B: Hardware Reliability & Release Validation Report

**Date:** 2026-12-09  
**Phase:** Desktop Phase 2B (Hardware Reliability & Windows Release Validation)  
**Repository:** `rahuldadhich1517-sys/openscreenRec`  
**Application Version:** `0.2.0`  
**Git Branch / Base Commit:** `main` @ `612c2e4` (`Pin Inno Setup 7.1.1 verification`) + uncommitted Phase 2 functional stabilization changes

---

## 1. Executive Summary

Phase 2B validated OpenScreenRec `v0.2.0` on real Windows 10 x64 hardware across screen capture, built-in microphone + system audio loopback, pause/resume A/V synchronization, integrated webcam PiP composition, 60-second & 5-minute endurance recordings, portable ZIP packaging, and automated regression suites.

- **Core Recording & Hardware Engine:** **PASS** on tested local hardware (`1600×900` WGC + Intel Quick Sync H.264 MFT + Realtek WASAPI mic/loopback + Integrated Webcam `640×480` PiP). A 5-minute (`300s`) live A/V recording produced `8,745/8,745` video frames (`29.14 fps` avg, `0` queue-rejected frames, `14,072` AAC blocks, `153.08 MB` MP4) with clean memory teardown (`273.23 MB` peak -> `112.41 MB` final).
- **Official MSVC + Installer Release Build:** **BLOCKED** locally because Visual Studio Build Tools (`link.exe` / Windows SDK) and Inno Setup `7.1.1` (`ISCC.exe`) are not installed on this machine (even though `stable-x86_64-pc-windows-msvc` is installed in `rustup`).
- **Untested Hardware & OS Targets:** USB microphone, Bluetooth headset/Hands-Free AG audio, multi-monitor/mixed-DPI, 10-min/30-min recordings, Windows 11 x64, and the `.exe` installer/uninstaller remain **NOT TESTED**.
- **Release Readiness Decision:** **CONDITIONAL HOLD / BLOCKED ON LOCAL RELEASE TOOLING & HARDWARE MATRIX** — Core engine is reliable on single-monitor Windows 10 x64, but official release sign-off requires running the CI MSVC `+crt-static` + Inno Setup `7.1.1` pipeline, testing the generated `.exe` installer, and validating USB/Bluetooth audio + Windows 11.

---

## 2. Git Branch, Commit, and Working-Tree Status

- **Branch:** `main`
- **HEAD Commit:** `612c2e4` (`Pin Inno Setup 7.1.1 verification`)
- **Uncommitted Changes (Preserved from Phase 2):**
  - `M crates/app/src/main.rs`
  - `M crates/desktop-shell/src/lib.rs`
  - `M crates/desktop-shell/src/settings_window.rs`
  - `M ui/src/App.tsx`
  - `M ui/src/components/SettingsModal.tsx`
  - `M ui/tests/components.test.mjs`
  - `M ui/vite.config.ts`
  - `?? docs/qa/`

---

## 3. Actual Windows Environment and Hardware

| Component | Observed Specification |
| :--- | :--- |
| **OS** | Microsoft Windows 10 Pro (`10.0.19045`, Build `19045`, 64-bit, 22H2) |
| **CPU** | Intel(R) Core(TM) i5-4310U CPU @ 2.00GHz (2 Cores, 4 Logical Processors) |
| **RAM** | 11.91 GB (`Win32_ComputerSystem`) |
| **GPU & Driver** | Intel(R) HD Graphics Family, Driver `20.19.15.4835`, `1024 MB` AdapterRAM |
| **Display** | 1× `\\.\DISPLAY1` (`1600×900` at `0,0`, Primary: `true`, Virtual Desktop `1600×900`) |
| **Audio Input (Active)** | `Microphone (High Definition Audio Device)` (`44100 Hz, 2-ch, 32-bit IEEE_FLOAT`) |
| **Audio Output (Active)** | `Speakers (High Definition Audio Device)` (`48000 Hz, 2-ch, 32-bit IEEE_FLOAT`) |
| **Webcam (Connected)** | `Integrated Webcam` (`USB\VID_0C45&PID_64D2&MI_00`, `1280×720 @ 30 FPS` / `640×480` RGB32) |
| **H.264 MFTs** | 1) `Intel® Quick Sync Video H.264 Encoder MFT` (HW, Async)<br>2) `H264 Encoder MFT` (SW, Sync) |
| **Disk Space** | `C:` `17.55 GB` free (`122.68 GB` used); `D:` `73.09 GB` free (`24.57 GB` used) |
| **Toolchains** | `rustc 1.100.0` (`stable-x86_64-pc-windows-gnu` default; `stable-x86_64-pc-windows-msvc` installed without `link.exe`), `Node v26.13.1`, `npm 11.20.0` |
| **Missing Release Tools** | Visual Studio C++ Build Tools (`link.exe` / Windows SDK), Inno Setup `7.1.1` (`ISCC.exe`) |

---

## 4. Phase 2 Fixes Revalidated

| Bug ID | Verification Method | Status |
| :--- | :--- | :--- |
| **OSR-001** (Mute Toggle) | Source inspection + Rust unit tests (`4/4` in `openscreenrec`) | **PASS** *(live tray mute toggle not interactively clicked)* |
| **OSR-002** (Fake VU Meter) | Source inspection + `ui/tests/components.test.mjs` | **PASS** |
| **OSR-003** (Pause/Resume Sync) | Source inspection + Rust unit test + live `--test-av-pause` | **PASS** |
| **OSR-007** (Filename Collision) | Rust unit test + live `--test-record` / `--test-av-record` (`_ms.mp4`) | **PASS** |
| **OSR-008** (Version Display) | Rust unit test + UI test + live portable `/api/settings` (`app_version=0.2.0`) | **PASS** |

---

## 5. System Audio Results

- **Device Detection:** **PASS** (`Speakers (High Definition Audio Device)`, `48000 Hz, 2-ch, 32-bit IEEE_FLOAT`, `audio-devices.txt`).
- **Live System Audio Loopback Capture (with Mic):** **PASS** (`--test-av-record 5` -> `238` AAC-LC blocks; `--test-av-record 300` -> `14,072` AAC-LC blocks, `48 kHz` stereo `192 kbps`).
- **System Audio Only / Device Switching / Disconnect-Reconnect:** **NOT TESTED** live (automated `audio_tests.rs` `14/14` covers synthetic stream disconnection silence and mixer muting).

---

## 6. Built-In Microphone Results

*(Tested with explicit user permission.)*
- **Device Detection:** **PASS** (`Microphone (High Definition Audio Device)`, `44100 Hz, 2-ch, 32-bit IEEE_FLOAT`).
- **Live Microphone + System Audio Capture (`--test-av-record 5` & `300`):** **PASS** — `AudioValidPCMEndpoint` matched `VideoFinalEndpoint` within `~149 ms` on 300s run (`0` padded frames).
- **Microphone-Only / Live Gain & Mute / Disconnect-Reconnect:** **NOT TESTED** as standalone live hardware runs (covered by `audio_tests.rs` unit/integration tests and `openscreenrec` unit tests).

---

## 7. USB Microphone Results

- **Status:** **NOT TESTED** — No USB microphone is connected or exposed as a Windows AudioEndpoint on this machine.

---

## 8. Bluetooth Audio Results

- **Status:** **NOT TESTED** — PnP lists paired Bluetooth profiles (`realme Buds T200 Lite`, `OnePlus Bullets Wireless Z2`, `Rahul Dadhich A2DP/HF`), but **zero** Bluetooth endpoints are currently active in Windows WASAPI `AudioEndpoint` enumeration (`audio-devices.txt`).

---

## 9. Webcam and PiP Results

*(Tested with explicit user permission.)*
- **Camera Enumeration & Formats (`--test-webcam`):** **PASS** (`Integrated Webcam`, `1280×720 @ 30 FPS`, `webcam-enum.log`).
- **Live Webcam PiP Recording & 60s Benchmark (`--test-webcam-record`):** **PASS** (`webcam-record.log`).
  - **60s @ 60 FPS Baseline vs Webcam PiP:**
    - Main Screen Avg FPS: `59.90 fps` (baseline) -> `58.34 fps` (PiP enabled)
    - Encoded Frames: `3,594` (baseline) -> `3,515` (PiP enabled)
    - Webcam Actual FPS: `29.85 fps` (`1,706` frames captured)
    - PiP Freshness: `3,386` Fresh / `2` Held / `0` Stale
    - **Reliability Note (`OSR-2B-001`):** `66` Pool Exhaustion Drops (`1.8%` of `3,581` frames; `Max Slot Retention = 323.187 ms` in 4-slot `OutputTexturePool` under 60 FPS MF async MFT pressure).
- **Coordinator Preemption & Shapes/Mirroring:** **PASS** (automated `camera_coordinator::tests` `3/3` + `pip_compositor_test.rs` `7/7`).

---

## 10. Short and Long-Duration Recording Results

| Duration | Mode | Resolution / FPS | Encoder | Encoded Frames | Avg FPS | Peak / Final RAM | CPU (User / Kernel) | Output Size | Status |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **3s** (`--test-record 3`) | Video Only | 1600×900 / 30 | Intel QSV HW MFT | 90 / 90 | 30.01 | 259.05 / 259.04 MB | 421 / 218 ms | 0.99 MB | **PASS** |
| **5s** (`--test-av-record 5`) | Video + Mic + Sys | 1600×900 / 30 | Intel QSV HW MFT | 150 / 150 + 238 AAC | ~30.0 | — | — | 2.13 MB | **PASS** |
| **60s** (`--test-record 60`) | Video Only | 1600×900 / 30 | Intel QSV HW MFT | 1743 / 1743 (5 queue rej) | 29.03 | 410.37 / 139.94 MB | 4593 / 2328 ms | 29.10 MB | **PASS** |
| **60s** (`--test-webcam-record`) | Video + Audio + PiP | 1600×900 / 60 | Intel QSV HW MFT | 3515 / 3581 (66 pool drop) | 58.34 | 446.79 MB peak | 31,406 ms tot | — | **PASS** |
| **300s / 5m** (`--test-av-record 300`) | Video + Mic + Sys | 1600×900 / 30 | Intel QSV HW MFT | 8745 / 8745 + 14072 AAC | 29.14 | 273.23 / 112.41 MB | 46,906 / 15,812 ms | 153.08 MB | **PASS** |
| **10m / 30m** | — | — | — | — | — | — | — | — | **NOT TESTED** *(per user scope)* |

---

## 11. Pause/Resume Validation

- **Live A/V Pause/Resume (`--test-av-pause`, `av-pause.log`):** **PASS**
  - Executed 4× Pause/Resume cycles (1.0s active / 1.0s paused each) with Mic + System Audio active.
  - Finalized `2,227,299 bytes` MP4 with QPC pause deltas reconciled cleanly and non-monotonic PTS violations = `0`.
  - Automated `StateMachine` + `DesktopShell` sync tests pass (`4/4` in `openscreenrec`).

---

## 12. Encoder Comparison

- **Hardware MFT (`Intel® Quick Sync Video H.264 Encoder MFT`, `4BE8D3C0-...`):** **PASS** (verified live in all 3s, 5s, 60s, 300s, and webcam recordings).
- **Software MFT (`H264 Encoder MFT`, `6CA50344-...`) & Auto Fallback:** **PASS** (verified via `sink_writer::tests::test_encoder_hardware_and_software_modes` and `mf_trimmer_test::test_trimmer_hardware_unavailable_and_software_fallback`).

---

## 13. CPU / RAM / GPU Observations

- **Idle GUI:** `~19.2 MB` RAM, `<0.1s` CPU.
- **5-Minute A/V Recording:** Peak RAM `273.23 MB` -> Final `112.41 MB` (no unbounded memory growth); total CPU `62.72s` over `300s` (`~5.2%` of 4 logical cores).
- **60s 60 FPS Webcam PiP:** Peak RAM `446.79 MB`, total CPU `31.41s` (`13.1%` of 4 logical cores; system-wide CPU avg `60.66%`).

---

## 14. Storage Failure Handling

- **Source Inspection (`crates/app/src/recording.rs:1006-1017`):** **PARTIAL (`OSR-2B-002`)**
  - `Mp4VideoEncoder::create_with_audio` runs asynchronously on `video-encoder-thread` *after* `ActiveRecording::start` already returned `Ok(session)`. If directory/file creation fails, the error is only surfaced on `stop()` and no cleanup of a partial 0-byte/header MP4 file is performed on `Err` (unlike `ActiveRecording::cancel()`).
- **Disk Exhaustion:** Not triggered on system drive per safety rules (**NOT TESTED**).

---

## 15. Multi-Monitor and DPI Results

- **Connected Displays:** 1× `1600×900` at `(0,0)`.
- **Multi-Monitor & Mixed-DPI:** **NOT TESTED** (hardware unavailable).
- **Source Inspection Risks:** `DisplayManager::monitor_enum_proc` hardcodes `scale_factor: 1.0` (`crates/display/src/lib.rs`), and `RegionSelector` extracts window-relative `lparam` coordinates that can diverge on negative virtual-desktop origins.

---

## 16. Windows Compatibility Results

- **Windows 10 Pro 22H2 x64 (Build `19045`):** **PASS** (primary test host; all WGC, D3D11, WASAPI, MF, and Edge App Mode flows ran cleanly).
- **Windows 11 x64:** **NOT TESTED** (host is Windows 10).

---

## 17. MSVC Build Results

- **Status:** **BLOCKED**
- **Command Run:** `rustup run stable-x86_64-pc-windows-msvc cargo build --release --locked --target x86_64-pc-windows-msvc -p openscreenrec` (`msvc-build-attempt.log`).
- **Exact Blocker:** `error: linker 'link.exe' not found` — `stable-x86_64-pc-windows-msvc` is installed in `rustup`, but **Visual Studio Build Tools (C++ workload + Windows SDK)** and **Inno Setup `7.1.1` (`ISCC.exe`)** are not installed.
- **Setup Needed for Official Build:** Install Visual Studio Build Tools 2022 (`Desktop development with C++` + Windows 10/11 SDK) and Inno Setup `7.1.1`, or run `.github/workflows/release.yml` on GitHub Actions `windows-latest`.

---

## 18. Portable ZIP Results

- **Test-Only Portable ZIP (`OpenScreenRec-0.2.0-windows-x64-TEST-ONLY-portable.zip`):** **PASS** (`portable-packaging.log`)
  - Size: `1,918,735 bytes` | SHA-256: `6bddb7a91532cd1a3b1ec75f09cb061677652cd8ae1150c533dfb9647b9f1cfe`
  - PE Check: `PE_OK x64 GUI imports=24 crt=msvcrt.dll` (zero FFmpeg/FFprobe imports).
  - Extracted to `%TEMP%\osr_phase2b_portable test` (path with space): launched cleanly, bound `127.0.0.1:55073`, single-instance exited second instance, `/api/settings` returned `app_version=0.2.0` + `auth_token`.
  - *Storage Note:* Not self-contained USB-portable; uses `%APPDATA%\OpenScreenRec` and `%LOCALAPPDATA%\OpenScreenRec`.

---

## 19. Installer and Uninstaller Results

- **Status:** **BLOCKED / NOT TESTED** — Inno Setup `7.1.1` (`ISCC.exe`) is not installed locally and official MSVC binary is blocked.

---

## 20. Automated Regression Tests

- `cargo check --workspace --locked`: **PASS** (`0` errors, `0` warnings)
- `cargo test --workspace --locked`: **PASS — 127 passed, 0 failed, 0 ignored**
- `ui`: `npm run build` (`tsc && vite build`): **PASS** (`4.29s`)
- `ui`: `npm test`: **PASS — 13 passed, 0 failed** across 3 suites
- `npm run lint` / `npm run typecheck`: **NOT CONFIGURED** in `ui/package.json`

---

## 21. Bugs and Risks Discovered

| ID | Sev | Feature | Summary & Evidence | Suggested Fix |
| :--- | :--- | :--- | :--- | :--- |
| **OSR-2B-001** | **P2** | Webcam PiP (`pip_compositor.rs`) | `66` Pool Exhaustion Drops (`1.8%`) during 60s @ 60 FPS recording (`Max Slot Retention = 323.187 ms` in 4-slot `OutputTexturePool`, `webcam-record.log`). | Increase `OutputTexturePool` capacity (e.g., `6–8` slots) or use dynamic fallback slot on async MFT spikes. |
| **OSR-2B-002** | **P2** | Storage Failure Cleanup (`recording.rs`) | Failed `Mp4VideoEncoder::create_with_audio` on background thread surfaces only on `stop()` and does not delete partial/0-byte `.mp4` files. | Validate directory writability before spawning threads and unlink partial `.mp4` on encoder init `Err`. |

---

## 22. Hardware Scenarios Not Tested

- USB Microphone capture/hot-plug
- Bluetooth A2DP / Hands-Free AG Audio capture
- Multi-monitor & mixed-DPI recording/region selection
- 10-minute and 30-minute continuous recordings
- Windows 11 x64 compatibility
- Official MSVC `+crt-static` binary & Inno Setup `7.1.1` installer/uninstaller

---

## 23. Release Readiness Decision

**CONDITIONAL HOLD (NOT READY FOR PUBLIC RELEASE SIGN-OFF FROM THIS MACHINE ALONE)**  
Core WGC/D3D11/WASAPI/MF/Webcam recording is proven reliable on Windows 10 Pro x64 up to 5 minutes, and all 140 automated tests (`127` Rust + `13` UI) pass. Final `v0.2.0` release sign-off requires running `.github/workflows/release.yml` (MSVC `+crt-static` + Inno Setup `7.1.1`) and verifying the installer, Windows 11, and USB/Bluetooth audio.

---

## 24. Recommended Next Engineering Tasks

1. Trigger/verify `.github/workflows/release.yml` for official `x86_64-pc-windows-msvc` + Inno Setup `7.1.1` artifacts and test installation/uninstallation on Windows 10 & Windows 11.
2. Address **OSR-2B-001** (expand `OutputTexturePool` beyond 4 slots for 60 FPS webcam PiP) and **OSR-2B-002** (pre-flight output path validation + partial MP4 cleanup on init failure).
3. Test USB microphone and Bluetooth headset endpoints when hardware is available.
4. Proceed to the user-directed UI/UX design phase when approved.
