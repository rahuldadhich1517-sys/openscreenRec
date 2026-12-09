# OpenScreenRec Desktop — Phase 1: Complete Application Audit & Feature Testing Report

**Date:** 2026-12-09  
**Phase:** Desktop Phase 1 (Audit & Functional Testing Only — No UI/UX Redesign or Code Changes)  
**Target Repository:** `rahuldadhich1517-sys/openscreenRec`  
**Application Version:** `0.2.0`  
**Git Branch / Commit:** `main` @ `612c2e4` (`Pin Inno Setup 7.1.1 verification`)

---

## 1. Executive Summary

OpenScreenRec `v0.2.0` is a local-first Windows desktop screen recorder built with a 9-crate Rust workspace (`crates/*`) using Win32, Direct3D 11, Windows Graphics Capture (WGC), WASAPI, and Windows Media Foundation (H.264/AAC), paired with a React 19 + TypeScript + Vite frontend (`ui/`) served over an authenticated loopback HTTP/SSE server (`127.0.0.1:<ephemeral_port>`) in Microsoft Edge App Mode (with default-browser fallback).

**Overall Application Health: PARTIAL / FUNCTIONAL CORE WITH UX & INTEGRATION GAPS**

- **Strongest areas:** The core capture/encoding/audio/trimming engine is mature and well-tested at the unit/integration level (`123` Rust workspace tests + `12` UI tests passing). Live headless 3-second 1600×900 @ 30 FPS WGC recording with Intel Quick Sync Hardware MFT (`CLSID 4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`) achieved `30.01 fps` average (`0` dropped/rejected frames, `228.47 MB` peak RAM, `1.01 MB` MP4).
- **Primary gaps discovered:**
  1. **No installed v0.2.0 release or Inno Setup 7.1.1 locally**, and local Rust toolchain is `x86_64-pc-windows-gnu` (MSVC target missing), so official `+crt-static` MSVC release binary & `.exe` installer could not be built/verified locally.
  2. **Functional bugs in desktop shell & UI wiring:** Toolbar/tray mic and system-audio mute actions always pass `true` (cannot unmute); Pause/Resume state is not reflected in the Win32 floating toolbar; Settings > Audio "Signal Activity Meter" is simulated with `Math.random()`; Settings > General displays stale version `0.1.0`; GUI recording always forces interactive region selection with `CaptureTarget::PrimaryMonitor` (no mode selector in GUI).
  3. **Significant UI/UX & responsiveness issues:** Duplicate header controls in Library; horizontal tab-bar overflow and vertical label clipping in Settings at `1200×800` and `720×600`; fixed `~905px` min-width overflow in Library at `720×600`; left-aligned `<video>` preview and empty timeline track in Video Editor; disconnected React `FloatingToolbar.tsx` / `RecordingBar.tsx` stubs in `App.tsx`.
  4. **Untested hardware scenarios:** Live microphone/webcam GUI recording (permission-gated), USB microphone, Bluetooth headset/mic, multi-monitor setups, Windows 11, and Inno Setup installer.

---

## 2. Repository Architecture

### 2.1 Workspace & Crate Responsibilities

| Crate / Directory | Package Name | Responsibilities |
| :--- | :--- | :--- |
| `crates/app` | `openscreenrec` | Binary entry point (`main.rs`), GUI event loop (`select!` over hotkeys, shell actions, config updates), `ActiveRecording` pipeline orchestration (`recording.rs`), CLI `--test-*` / `--bench` / `--inspect-encoder` modes, `clock_audit.rs`. |
| `crates/core` | `screenrec-core` | `AppError`/`AppResult`, geometry (`Point`, `Size`, `Rect`, `DisplayBounds`), `StateMachine` (`Idle`, `SelectingRegion`, `Recording`, `Paused`, `Finalizing`), `AppConfig` atomic persistence + `schema_version = 1` migration (`config.rs`), rotating redacted logger (`diag.rs`), MP4/PNG library scanning & trim path/range validation (`library.rs`). |
| `crates/display` | `screenrec-display` | Win32 `EnumDisplayMonitors`, `virtual_screen_bounds`, `monitor_for_point`. |
| `crates/hotkey` | `screenrec-hotkey` | Dedicated Win32 `RegisterHotKey` thread (`Alt+S`, `Alt+Q`, `Alt+D`), binding parser & conflict validation. |
| `crates/region-selector` | `screenrec-region-selector` | Fullscreen semi-transparent Win32 layered overlay (`OpenScreenRec_RegionOverlay`) for drag-region or click-monitor selection (`Esc` cancels). |
| `crates/desktop-shell` | `screenrec-desktop-shell` | Native Win32 GDI floating edge toolbar + system tray icon (`lib.rs`), single-instance mutex (`Local\OpenScreenRecSingleInstance`), embedded HTTP/SSE server & Edge App Mode launcher (`settings_window.rs`), stream tickets & HTTP Range streaming (`stream.rs`), `ExportJobCoordinator` & `RecordingAdmissionGuard` (`export_coordinator.rs`), Windows thumbnails & clipboard (`thumbnail.rs`). |
| `crates/capture` | `screenrec-capture` | `D3D11Context`, `CaptureTarget`, `CaptureEngine` (WGC `Direct3D11CaptureFramePool` -> VRAM textures), `screenshot.rs` (WGC single-frame + GDI fallback + PNG + `CF_DIB` clipboard), `webcam.rs` (MF `IMFSourceReader`), `CameraSessionCoordinator` (Preview vs Recording mutual exclusion), `PipCompositor` (4-texture pool + HLSL PiP shader). |
| `crates/audio` | `screenrec-audio` | WASAPI shared-mode mic & loopback capture (`capture.rs`), `IMMNotificationClient` hot-plug (`notification.rs`, `device_manager.rs`), sample decoding & stereo downmix (`format_conv.rs`), sinc/cubic resamplers to 48 kHz (`resampler.rs`), QPC timeline alignment (`pipeline.rs`), `AudioMixer` + `SoftLimiter` (`mixer.rs`, `limiter.rs`), `WavWriter` (`wav.rs`). |
| `crates/encoder` | `screenrec-encoder` | Media Foundation init & MFT enumeration (`mf.rs`), `Mp4VideoEncoder` / `IMFSinkWriter` with DXGI surface lease & 1024-sample AAC accumulator (`sink_writer.rs`), offline MP4 trimmer & MF decode auditor (`trimmer.rs`). |
| `ui/` | `openscreenrec-ui` | React 19 + TypeScript + Vite 6 + Tailwind + Lucide icons (`App.tsx`, `SettingsModal.tsx`, `RecordingLibrary.tsx`, `VideoEditorModal.tsx`, `FloatingToolbar.tsx`, `RecordingBar.tsx`, `sseClient.ts`, `trimEditor.ts`). |

### 2.2 Nine Core Architectural Pipelines

1. **Frontend-to-Backend Communication:** `SettingsWindow` binds `127.0.0.1:0` (ephemeral port), generates a 32-char CSPRNG `auth_token`, injects `window.__INITIAL_DATA__` into `ui/dist/index.html`, and opens Microsoft Edge (`--app=http://127.0.0.1:<port>/?modal=... --user-data-dir=%LOCALAPPDATA%\OpenScreenRec\edge-profile`). Mutating `POST` routes require `X-OpenScreenRec-Token` + `Host`/`Origin` checks; real-time state updates (`config_updated`, `webcam_status_changed`, `recording_state_changed`, trim progress, `library_updated`) flow via authenticated `fetch()` SSE (`/api/events`).
2. **Rust Application Responsibilities:** Owns single-instance enforcement, global hotkeys, Win32 tray/edge toolbar, recording admission lock (blocking concurrent recording & trim export), hardware capture/encoding, local filesystem I/O, and serving the React UI.
3. **Screen Capture Pipeline:** `D3D11Context` (hardware D3D11 + `ID3D11Multithread`) -> `CaptureTarget::create_capture_item` -> `CaptureEngine` (`Direct3D11CaptureFramePool::CreateFreeThreaded`, 2 buffers, BGRA8) -> `FrameArrived` GPU crop/copy into a fresh VRAM `ID3D11Texture2D` -> bounded `crossbeam_channel` -> encoder thread.
4. **Audio Capture Pipeline:** WASAPI event-driven shared-mode `IAudioClient` (mic + loopback) -> `AudioStreamPipeline` (decode PCM/float -> stereo normalize -> Blackman-Harris sinc/cubic resample to 48 kHz -> QPC/pause-compensated timeline alignment with gap silence) -> `AudioMixer` (10 ms / 480-frame blocks + `SoftLimiter`) -> `AudioBlockAccumulator` (1024-sample AAC frames).
5. **Video Encoding & Output:** `Mp4VideoEncoder` configures `IMFSinkWriter` (`MF_SINK_WRITER_D3D_MANAGER`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`, `MF_SINK_WRITER_DISABLE_THROTTLING`), wraps D3D11 textures via `MFCreateDXGISurfaceBuffer` + `IMFDXGIBuffer::SetUnknown` lease, writes H.264 + AAC-LC to MP4 (`moov` written at EOF on `Finalize()`).
6. **Webcam Composition Pipeline:** `CameraSessionCoordinator` arbitrates exclusive ownership (`Preview` vs `Recording`). During recording, `WebcamCaptureSession` publishes `Arc<WebcamFrame>` (`RGB32`) into lock-free/RwLock shared state; `PipCompositor` evaluates QPC freshness (`<=150ms` Fresh, `<=500ms` HeldRecent, `>500ms` StaleTimedOut), blits/scales desktop, and runs `VSOverlay`/`PSOverlay` HLSL shader (circle/rounded-rect SDF, mirror, border) into a 4-slot `OutputTexturePool`.
7. **Recording & Screenshot Storage:** Recordings save to `%USERPROFILE%\Videos\OpenScreenRec\recording_<unix_secs>.mp4` (or custom `output_directory`). Screenshots save to `<output_directory>\Screenshots\screenshot_<unix_millis>.png`. `library.rs` scans MP4 (`ftyp`/`moov`/`mvhd`/`tkhd`/`hdlr`/`stsz`) and PNG (`IHDR`) headers with path-confinement checks.
8. **Video Trimming Workflow:** UI requests a short-lived stream ticket (`POST /api/recordings/stream_ticket`) for `<video>` Range (`206 Partial Content`) playback. Submitting trim (`POST /api/recordings/trim`) queues `ExportJobCoordinator`, which runs `run_trim_pipeline_with_progress` (`IMFSourceReader` -> `VideoTrimTracker` + `AudioSlicerState` -> `Mp4VideoEncoder::create_for_export` -> `.partial.mp4` same-volume staging -> MF post-export decode audit -> atomic rename).
9. **Settings Persistence:** `AppConfig` persists via temp-file write + rename to `%APPDATA%\OpenScreenRec\config.json` with `schema_version = 1`, automatic v0 migration, unknown future-schema preservation, and `.corrupt.<ts>` backup on parse failure.

---

## 3. Environment & Hardware Details

| Property | Observed Value |
| :--- | :--- |
| **OS** | Microsoft Windows 10 Pro (`10.0.19045 N/A Build 19045`, x64, 22H2) |
| **CPU** | Intel(R) Core(TM) i5-4310U CPU @ 2.00GHz (2 Cores, 4 Logical Processors) |
| **RAM** | 12,193 MB (~11.91 GB) |
| **GPU** | Intel(R) HD Graphics Family (1,024 MB AdapterRAM) |
| **Display** | 1× `\\.\DISPLAY1` (`1600×900` at `0,0`, Primary: `true`, Virtual Desktop `1600×900`) |
| **Audio Endpoints (Active)** | Mic: `Microphone (High Definition Audio Device)` (`44100 Hz, 2-ch, 32-bit IEEE_FLOAT`)<br>Playback: `Speakers (High Definition Audio Device)` (`48000 Hz, 2-ch, 32-bit IEEE_FLOAT`) |
| **Camera (Connected)** | `Integrated Webcam` (`USB\VID_0C45&PID_64D2&MI_00`, `1280×720 @ 30 FPS`) |
| **H.264 MFTs** | 1) `Intel® Quick Sync Video H.264 Encoder MFT` (HW, Async)<br>2) `H264 Encoder MFT` (SW, Sync) |
| **Toolchains** | `rustc 1.100.0` (`x86_64-pc-windows-gnu`), `cargo 1.100.0`, `Node v26.13.1`, `npm 11.20.0` |
| **Missing Tools** | `ffmpeg` / `ffprobe` (not on PATH), `Inno Setup 7.1.1` (`ISCC.exe` not installed), `x86_64-pc-windows-msvc` Rust target (not installed) |

---

## 4. Application Version & Git Commit

- **Crate & UI Version:** `0.2.0` across all 9 `crates/*/Cargo.toml`, `ui/package.json`, and `installer/openscreenrec.iss`.
- **Git Branch:** `main` (clean working tree)
- **Git Commit:** `612c2e4` (`Pin Inno Setup 7.1.1 verification`)
- **Installed v0.2.0 Binary:** **Not installed** (`%LOCALAPPDATA%\Programs\OpenScreenRec` and `Program Files\OpenScreenRec` do not exist). All runtime checks used locally compiled `target\debug\openscreenrec.exe` and `target\release\openscreenrec.exe` (`OpenScreenRec 0.2.0`) plus a test-only portable ZIP build.

---

## 5. Features Discovered

1. **Win32 Desktop Shell:** Right-edge collapsible floating toolbar (`28×224` collapsed -> `112×224` expanded on hover: Record/Stop, Screenshot, Library, Webcam Toggle, Settings) + Windows system tray icon & context menu (Record, Pause/Resume, Screenshot, Mic Mute, System Audio Mute, Webcam Toggle, Library, Settings, Webcam Settings, Exit).
2. **Global Hotkeys:** `Alt+S` (Record/Stop), `Alt+Q` (Pause/Resume), `Alt+D` (Screenshot), customizable in Settings.
3. **Interactive Region Selector:** Fullscreen semi-transparent overlay for drag-to-select region or click-to-select monitor.
4. **Screen Recording Engine:** WGC + D3D11 + Media Foundation H.264/AAC MP4 recording with pause/resume, cursor capture toggle, resolution presets (`Original`, `1080p`, `720p`), quality presets (`Low`, `Balanced`, `High`, `Custom`), and encoder mode (`Auto`, `Hardware`, `Software`).
5. **Audio Subsystem:** Dual WASAPI capture (microphone + system loopback), device selection, hot-plug monitoring, per-source gain & mute.
6. **Webcam & PiP:** MF webcam enumeration, Settings live preview, exclusive `CameraSessionCoordinator`, GPU HLSL PiP overlay (corner, size, circle/rounded-rect, mirror).
7. **Recording & Screenshot Library:** Segmented `Recordings` / `Screenshots` tabs, search, sort, grid/list view, thumbnails, play/open, reveal in Explorer, copy screenshot to clipboard, rename, delete.
8. **Video Trimmer (`VideoEditorModal`):** Range-streamed `<video>` preview, start/end sliders & `HH:MM:SS.mmm` inputs, `Set to Playhead`, non-destructive `.partial.mp4` export with progress SSE and cancel.
9. **Settings Modal:** 8 tabs (`General`, `Video`, `Webcam`, `Audio`, `Encoder`, `Storage`, `Hotkeys`, `Screenshots`) + `Restore Defaults`.

---

## 6. Feature-by-Feature Test Results

| Feature Area | Test Method | Status | Summary of Findings |
| :--- | :--- | :--- | :--- |
| **A. Main App & Shell** | Live release GUI + HTTP + Single-Instance + Tray/Toolbar inspection | **PARTIAL** | Launches cleanly (`~19.2 MB` RAM), single-instance mutex works, HTTP/SSE (`200 OK`) works. However, Win32 toolbar lacks Pause/Resume button, timer, and drag-reposition; `App.tsx` non-dedicated `FloatingToolbar`/`RecordingBar` are disconnected stubs. |
| **B. Screen Recording** | Dev CLI `--test-record 3` + source inspection | **PASS** (CLI) / **PARTIAL** (GUI) | `--test-record 3` produced valid `1600×900` 30.01 FPS MP4 (`1.01 MB`, `91/91` frames, HW Quick Sync MFT). GUI recording always forces `RegionSelector` + `CaptureTarget::PrimaryMonitor` (no GUI mode selector). Long-duration (>5 min) not tested in this run. |
| **C. Recording Toolbar** | Source inspection (`desktop-shell/src/lib.rs`, `main.rs`) | **PARTIAL** | Hover expand/collapse works by design, but has no Pause/Resume control, no recording timer, no drag-reposition, no paused visual state, and Mic/Sys mute actions only mute (`true`) and never unmute. |
| **D. Audio Recording** | `--test-audio-devices` + `audio_tests.rs` (14/14) + UI inspection | **PARTIAL** | Realtek mic & speaker endpoints enumerate cleanly; unit/integration audio tests pass. Live mic recording not run (permission-gated). USB mic & Bluetooth mic **NOT TESTED** (hardware unavailable). Settings VU meters are fake (`Math.random()`). |
| **E. Webcam & PiP** | `webcam_test.rs` (3/3) + `pip_compositor_test.rs` (7/7) + `/api/webcams` | **PASS** (Automated) / **NOT TESTED** (Live GUI) | `Integrated Webcam` (`1280×720 @ 30 FPS`) detected via `/api/webcams`; automated webcam & PiP compositor tests pass. Live GUI preview/recording with webcam not triggered (permission-gated). |
| **F. Recording Library** | Live UI (`browser` subagent) + `library.rs` tests | **PASS** (Core) / **PARTIAL** (UI) | Discovered 20 MP4s + 1 PNG with working thumbnails, search, sort, and grid/list toggle. Duplicate `Settings` / `X` header controls; list view column wrapping; fixed `~905px` min-width horizontal overflow at `720×600`. |
| **G. Video Trimmer** | Live UI preview + `mf_trimmer_test.rs` (17/17) + `trim_api_test.rs` (4/4) | **PASS** (Engine & Preview) / **PARTIAL** (UI) | `<video>` Range streaming & playback work (`00:00:03.033`). Automated MF trim & A/V sync tests pass. UI has left-aligned video with black void, empty timeline track, below-the-fold inputs at `1200×800`, and 10ms slider rounding (`3030` vs `3033`). |
| **H. Screenshot Capture & Library** | Live UI (`browser`) + `screenshot::tests` | **PARTIAL** | Existing screenshot (`1589×788`, `4.8 MB`) renders in library with all action buttons. Live hotkey/toolbar screenshot capture not interactively triggered; `capture_screenshot` Region mode only uses WGC on `PrimaryMonitor`. |
| **I. Application Settings** | Live UI (`browser`) + `config::tests` + `settings_window.rs` | **PARTIAL** | All 8 tabs render and `config.json` persistence/migration tests pass. Tab bar overflows at `1200×800` and clips vertically at `720×600`; General tab shows wrong version (`0.1.0`); Audio VU meters are simulated (`Math.random()`). |

---

## 7. Automated Test Results

### 7.1 Rust Workspace (`cargo check --workspace --locked` & `cargo test --workspace --locked`)
- `cargo check --workspace --locked`: **PASS** (16.58s, 0 errors, 0 warnings)
- `cargo test --workspace --locked`: **PASS — 123 passed, 0 failed, 0 ignored**
  - `screenrec-audio` (`tests/audio_tests.rs`): 14 passed
  - `screenrec-capture` (unit): 4 passed
  - `screenrec-capture` (`tests/pip_compositor_test.rs`): 7 passed
  - `screenrec-capture` (`tests/webcam_test.rs`): 3 passed
  - `screenrec-core` (unit): 29 passed
  - `screenrec-desktop-shell` (unit): 23 passed
  - `screenrec-desktop-shell` (`tests/stream_api_test.rs`): 2 passed
  - `screenrec-desktop-shell` (`tests/trim_api_test.rs`): 4 passed
  - `screenrec-desktop-shell` (`tests/webcam_api_test.rs`): 1 passed
  - `screenrec-display` (unit): 2 passed
  - `screenrec-encoder` (unit): 10 passed
  - `screenrec-encoder` (`tests/mf_lifetime_test.rs`): 5 passed
  - `screenrec-encoder` (`tests/mf_trimmer_test.rs`): 17 passed
  - `screenrec-hotkey` (unit): 2 passed

### 7.2 Frontend (`ui/`)
- `npm run build` (`tsc && vite build`): **PASS** (7.47s; `dist/assets/index-DmynUp1y.js` 366.81 kB)
- `npm test`: **PASS — 12 passed, 0 failed** across 3 suites (`RecordingLibrary & VideoEditorModal`, `sseClient`, `trimEditor`)
- `npm run lint` / `npm run typecheck`: **NOT CONFIGURED** (no separate scripts in `ui/package.json`; `tsc` runs inside `npm run build`).

---

## 8. Performance Measurements

All measurements were recorded directly on Windows 10 Pro (Build 19045, i5-4310U, 12 GB RAM, Intel HD Graphics Family):

| Scenario | Measurement Method | Observed Metrics |
| :--- | :--- | :--- |
| **App Idle (Release GUI)** | `Get-Process` after 2s startup | RAM Working Set: **19.17 MB**; CPU time: **0.094s** |
| **App Idle (Portable ZIP)** | `Get-Process` from extracted path with space | RAM Working Set: **21.83 MB** |
| **Active 3s Screen Recording** (`1600×900 @ 30 FPS`, HW Quick Sync MFT) | `--test-record 3` internal Win32 `GetProcessMemoryInfo` & `GetProcessTimes` | Init RAM: **17.89 MB** -> Peak RAM: **228.47 MB** -> Final RAM: **228.46 MB**; CPU: **421 ms** user / **203 ms** kernel; Encoder Init: **440.30 ms**, Finalize: **4.60 ms**; Frame cadence: **30.01 FPS** (`91/91` encoded, `0` queue-rejected); Output: **1.01 MB** (`2795.66 kbps`). |
| **PiP Compositor GPU Benchmark** | `pip_compositor_test.rs` (`cargo test`) | **7/7 tests passed in 1.72s** |
| **UI Build & Test** | `npm run build` + `npm test` | Build: **7.47s**; 12 UI tests: **13.12s** |

*Note: RAM remains at `228.46 MB` immediately after `--test-record 3` stop before process exit. Long-duration (>5 min) stability, active webcam+audio GUI recording, and live library scan timings were not benchmarked in this session.*

---

## 9. Installer & Portable Build Verification

- **Official MSVC + Installer Build:** **BLOCKED / NOT TESTED** locally — `scripts\package-windows.ps1` failed on `cargo build --release --locked --target x86_64-pc-windows-msvc` because the `x86_64-pc-windows-msvc` Rust target is not installed (local toolchain is `gnu`), and Inno Setup `7.1.1` (`ISCC.exe`) is not installed.
- **Test-Only Portable ZIP (`-AllowNonMsvcTestArtifact -SkipInstaller`):** **PASS**
  - Verified version consistency (`0.2.0` across 9 crates, `ui/package.json`, `installer/openscreenrec.iss`).
  - PE verification passed: `PE_OK x64 GUI imports=24 crt=msvcrt.dll` (no forbidden FFmpeg/FFprobe imports).
  - Extracted `OpenScreenRec-0.2.0-windows-x64-TEST-ONLY-portable.zip` to `%TEMP%\osr_portable_qa test` (path with space), launched `openscreenrec.exe`, confirmed HTTP server & auth token injection (`21.83 MB` RAM), and cleaned up temp artifacts.
- **Windows 11 Compatibility:** **NOT TESTED** (host is Windows 10 Pro Build 19045).

---

## 10. Bugs Categorized by Severity

| ID | Sev | Feature / Screen | Summary | Evidence & Root Cause | Suggested Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **OSR-001** | **P1** | Tray / Shell Mute (`crates/app/src/main.rs`) | Mic & System Audio mute actions can only mute, never unmute | `main.rs:1128-1139` hardcodes `rec.set_mic_muted(true)` and `rec.set_sys_muted(true)` without toggling or updating `config` / `desktop_shell`. | Track mute state in `config`/`ActiveRecording`, toggle `!muted`, and call `desktop_shell.update_status(...)`. |
| **OSR-002** | **P2** | Settings > Audio (`SettingsModal.tsx`) | "Signal Activity Meter" displays fake `Math.random()` values | `SettingsModal.tsx:352-369` runs a 120ms `setInterval` generating random percentages instead of real WASAPI peak levels. | Stream real WASAPI peak levels via SSE or remove the fake meter until real metering is wired. |
| **OSR-003** | **P2** | Recording Toolbar (`desktop-shell/src/lib.rs`, `main.rs`) | Floating toolbar has no Pause/Resume state, timer, or pause button | `ShellState` has `is_recording: bool` only; `handle_pause_resume_request` never updates `desktop_shell`. | Add `is_paused`, elapsed timer, and Pause/Resume button in Phase 2 toolbar redesign. |
| **OSR-004** | **P2** | Settings Modal (`SettingsModal.tsx`) | Tab bar overflows at `1200×800` and clips tab labels vertically at `720×600` | Fixed horizontal 8-tab strip with scrollbar overlaps label text (`step_16_shot_1_settings_720x600.png`). | Replace with responsive sidebar navigation or wrapping tabs in Phase 2. |
| **OSR-005** | **P2** | Recording Library (`RecordingLibrary.tsx`) | Fixed `~905px` min-width causes horizontal overflow at `720×600` | `Close window` button pushed offscreen at `x=849` (`step_18_shot_1_library_720x600.png`). | Make library header/toolbar responsive with `min-w-0` and wrapping controls. |
| **OSR-006** | **P2** | GUI Recording Flow (`crates/app/src/main.rs`) | GUI recording always forces `RegionSelector` + `CaptureTarget::PrimaryMonitor` | `handle_capture_request` (`main.rs:1471-1489`) has no Full Display / Virtual Desktop / Window mode option. | Add capture mode selector to UI/toolbar in Phase 2. |
| **OSR-007** | **P2** | Filename Generation (`crates/app/src/main.rs`) | Output MP4 filename uses Unix seconds (`as_secs()`), risking same-second collision | `generate_output_filename` (`main.rs:41-48`) uses `as_secs()`, unlike `generate_screenshot_filename` (`as_millis()`). | Use `as_millis()` or collision-safe suffixing. |
| **OSR-008** | **P3** | Settings > General (`SettingsModal.tsx`) | Hardcoded stale version `0.1.0 (Phase 5 - Quality Profiles & Settings)` | `SettingsModal.tsx:1712` was never updated to `0.2.0`. | Inject app version from `package.json` / backend `/api/settings`. |
| **OSR-009** | **P3** | Library & Settings Header (`App.tsx`, `RecordingLibrary.tsx`) | Duplicate `Settings` and `X` close buttons in Library; missing `aria-label` on Settings `X` | `App.tsx:243-278` and `RecordingLibrary.tsx` both render `Settings` and `X` (`step_2_shot_1_library.png`). | Consolidate window chrome in Phase 2 shell redesign. |
| **OSR-010** | **P3** | Video Editor (`VideoEditorModal.tsx`) | Left-aligned `<video>` preview with black void, empty timeline, below-fold inputs, 10ms slider step | `step_8_shot_1_video_editor.png`; `endMs` slider caps at `3030` vs `3033` ms duration. | Center video preview, add timeline ticks/thumbnails, fit inputs above fold, align slider step to 1ms. |
| **OSR-011** | **P3** | Frontend Dead Code (`App.tsx`) | Non-dedicated `FloatingToolbar.tsx` and `RecordingBar.tsx` are disconnected stubs | `App.tsx:310-370` logs to `console.log` and only mutates local React state without backend APIs. | Remove or repurpose in Phase 2. |

---

## 11. Incomplete or Partially Supported Features

- **GUI Capture Mode Selection:** Backend supports `PrimaryMonitor`, `Monitor(HMONITOR)`, `Window(HWND)`, and `EntireDesktop` (for screenshots), but GUI recording only exposes interactive region selection on `PrimaryMonitor`.
- **Real-Time Audio Level Metering:** UI shows a "Signal Activity Meter", but backend does not stream WASAPI peak levels; UI fakes it.
- **Multi-Monitor DPI Scaling:** `DisplayManager::monitor_enum_proc` hardcodes `scale_factor: 1.0`, and `RegionSelector` uses window-relative coordinates on negative virtual-desktop offsets.
- **Hotkey Key Coverage:** `HotkeyBinding::parse` only supports `A-Z` and `0-9` (no `F1-F12` or `Space`).
- **True Portable Mode:** Portable ZIP still writes config/logs/Edge profile to `%APPDATA%` / `%LOCALAPPDATA%`.

---

## 12. Hardware & Environment Scenarios Not Tested

- **USB Microphone** (not connected; previously flagged as an outstanding area — **NOT TESTED**).
- **Bluetooth Headset / Hands-Free AG Audio** (paired profiles present in PnP, no active AudioEndpoint — **NOT TESTED**).
- **Live GUI Microphone & Webcam Capture** (not triggered due to user/OS permission rule).
- **Multi-Monitor & Mixed-DPI Displays** (single `1600×900` monitor only).
- **Windows 11 x64** (host is Windows 10 Pro Build 19045).
- **Inno Setup `7.1.1` Installer & Uninstaller** (`ISCC.exe` not installed).
- **Long-Duration (30+ min) Recording Stability & Disk Exhaustion**.

---

## 13. UI/UX Observations for Phase 2 Redesign

1. **Fragmented Dual-UI Architecture:** The user interacts with a tiny Win32 GDI edge pill (`28×224`) for recording/screenshots and a separate Microsoft Edge App Mode window for Library/Settings. In Phase 2, unify the mental model and eliminate duplicate `App.tsx` vs `RecordingLibrary.tsx` headers.
2. **Settings Navigation:** 8 horizontal tabs do not scale; switch to a vertical left-rail navigation in Settings so labels never clip at `720×600` or `1200×800`.
3. **Inconsistent Control Patterns:** Standardize toggles (currently mixing pill buttons, native checkboxes, and dual `Active` + checkbox pairs in Audio).
4. **Video Editor Ergonomics:** Center the `<video>` player, fit trim controls without scrolling at `1200×800`, and render visual frame markers/duration bar on the timeline.
5. **Library Density & Responsiveness:** Fix grid column consistency (`4` vs `3` cols), prevent table cell wrapping in List view, and remove the `~905px` min-width constraint.

---

## 14. Screenshots & Evidence

All screenshots were captured directly from the live running `v0.2.0` application (`http://127.0.0.1:50814`) and archived under `docs/qa/evidence/`:

- [Recording Library (1200×800)](./evidence/step_2_shot_1_library.png)
- [Recording Library Responsive Overflow (720×600)](./evidence/step_18_shot_1_library_720x600.png)
- [Video Editor Modal (1200×800)](./evidence/step_8_shot_1_video_editor.png)
- [Video Editor Modal Scrolled (1200×800)](./evidence/step_10_shot_1_video_editor_scrolled.png)
- [Settings — Video Tab (1200×800)](./evidence/step_14_shot_1_settings_video.png)
- [Settings — Webcam Tab (1200×800)](./evidence/step_14_shot_2_settings_webcam.png)
- [Settings — Audio Tab (1200×800)](./evidence/step_14_shot_3_settings_audio.png)
- [Settings Tab Clipping (720×600)](./evidence/step_16_shot_1_settings_720x600.png)

---

## 15. Technical Debt & Architectural Risks

- **Monolithic Files:** `crates/app/src/main.rs` (4,771 lines), `crates/encoder/src/trimmer.rs` (2,934 lines), `crates/desktop-shell/src/settings_window.rs` (2,361 lines), `crates/desktop-shell/src/export_coordinator.rs` (2,046 lines), and `ui/src/components/SettingsModal.tsx` (1,791 lines) mix routing, business logic, and CLI test harnesses.
- **Per-Frame VRAM Allocation (`crates/capture/src/session.rs`):** `CaptureEngine` allocates a new `ID3D11Texture2D` on every captured frame instead of pooling.
- **Duplicated MP4 Box Parsing:** `trimmer.rs` duplicates `moov` parsing from `core/src/library.rs` without tail-scan fallback.
- **Dual `MFStartup`/`CoInitializeEx`:** `webcam.rs` initializes MF/COM independently of `encoder/src/mf.rs`.
- **Runtime HLSL Compilation:** `PipCompositor::new` compiles HLSL via `D3DCompile` at runtime (requires `d3dcompiler_47.dll`).

---

## 16. Recommended Priorities for Phase 2

1. **Fix P1/P2 Correctness Bugs First:** Fix `ToggleMicMute`/`ToggleSysMute` (`OSR-001`), remove or wire real WASAPI audio metering (`OSR-002`), and fix `generate_output_filename` (`OSR-007`).
2. **Redesign Layout & Navigation Shell:** Replace the 8-tab horizontal Settings bar with a left-rail layout, eliminate duplicate Library headers, and fix `720×600` responsive breakpoints (`OSR-004`, `OSR-005`, `OSR-009`).
3. **Upgrade Recording Toolbar & Mode Selection:** Add Pause/Resume, timer, and capture mode selection (Display / Region / Window) (`OSR-003`, `OSR-006`).
4. **Polish Video Editor & Versioning:** Center video preview, fit controls above the fold, and inject `v0.2.0` dynamically (`OSR-008`, `OSR-010`).
5. **Hardware & CI Verification:** Run live USB mic, Bluetooth audio, webcam PiP GUI recording, and MSVC + Inno Setup `7.1.1` release builds on Windows 11 & Windows 10.
