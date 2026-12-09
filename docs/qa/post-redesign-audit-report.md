# OpenScreenRec Post-Redesign Audit Report

**Date:** 2026-12-09  
**Scope:** Complete post-redesign audit of OpenScreenRec (`0.2.0` local workspace) covering the redesigned floating toolbar, live draggable webcam overlay, recording/audio/webcam controls, full-page B&W Settings, Recordings Library (bulk select/delete, scrolling, Crosshair), and Phase 2F pending items.  
**Target Machine:** Windows 10/11 x64 (`D:\Projects\Personal Projects\openscreenRec`)  
**Safety Baseline:** Installed `D:\software\OpenScreenRec\openscreenrec.exe` (`v0.2.0`) verified intact (`True`); no commits, tags, pushes, or releases created.

---

## 1. Executive Summary

The redesigned native Win32 floating toolbar (`crates/desktop-shell/src/lib.rs`, `toolbar_renderer.rs`), draggable desktop webcam overlay (`webcam_overlay.rs`), mid-recording webcam + PiP toggle (`crates/app/src/recording.rs`), full-page black-and-white Settings (`ui/src/components/SettingsPage.tsx`), and Library updates (`ui/src/components/RecordingLibrary.tsx`, `Crosshair.tsx`) are functional in unit/integration tests and compile cleanly for the main binary (`cargo check -p openscreenrec`).

However, **one workspace test regression** blocks `cargo test --workspace`: `crates/capture/tests/pip_compositor_test.rs` fails to compile (`6` `E0063` errors) because `WebcamConfig` gained `show_overlay: bool` without updating the 6 struct literals in that test file. Additionally, several **interactive desktop UI flows** (mouse dragging, live overlay rendering, Edge `--app` clicks) and **Phase 2F installer/timing items** remain untested or open.

---

## 2. Automated Test Results vs. Real Hardware / UI Verification

### 2A. Automated Unit & Integration Tests (Executed)

| Suite / Command | Scope | Result | Notes |
|---|---|---|---|
| `cd ui; npm test` | React/TS UI unit & static render tests | **15/15 PASS** | Covers `VideoEditorModal`, `RecordingLibrary` (Select mode, export lock), `SettingsPage` (B&W light/dark, radiogroups, bitrate estimate, version, audio meters), `FloatingToolbar` (Idle/Recording, recording-only webcam), `sseClient`, `trimEditor`. |
| `cargo test -p screenrec-core` | Config, geometry, library, state, diag | **29/29 PASS** | Verified `WebcamConfig` defaults/roundtrip/backward-compat with `show_overlay`. |
| `cargo test -p screenrec-desktop-shell` | Shell, toolbar, overlay, HTTP/SSE, trim API | **37/37 PASS** (30 unit + 7 integration) | Includes `toolbar_renderer` (4 tests), `webcam_overlay` (2 tests), `stream_api_test` (2), `trim_api_test` (4), `webcam_api_test` (1). |
| `cargo test -p screenrec-audio` | Audio format, mixer, limiter, WAV, WASAPI | **14/14 PASS** | Integration suite (`audio_tests`). |
| `cargo test -p screenrec-encoder` | H.264/AAC encoding, MF lifetime, trimmer | **32/32 PASS** (10 unit + 5 `mf_lifetime_test` + 17 `mf_trimmer_test`) | Real Media Foundation pipeline tests. |
| `cargo test -p screenrec-display` | Monitor enumeration & virtual bounds | **2/2 PASS** | Real display bounds query. |
| `cargo test -p screenrec-hotkey` | Hotkey parsing & conflict validation | **2/2 PASS** | Unit tests. |
| `cargo test -p screenrec-capture --lib` | Camera coordinator & screenshot PNG | **4/4 PASS** | Unit tests. |
| `cargo check -p openscreenrec` | Main binary compilation | **PASS** | `0` errors (`#![windows_subsystem = "windows"]` active). |
| `cargo test --workspace --lib --tests --exclude openscreenrec` | Workspace-wide test compilation | **FAIL** | Blocked by `crates/capture/tests/pip_compositor_test.rs` (6 `E0063` missing `show_overlay` errors). |

### 2B. Real Hardware & CLI Verification (Executed)

| Check | Hardware / Target | Result | Evidence |
|---|---|---|---|
| `cargo test -p screenrec-capture --test webcam_test` | Real `Integrated Webcam` via Media Foundation | **3/3 PASS** | `test_webcam_enumeration_api`, `test_webcam_capture_session_streaming_and_repeated_start_stop`, `test_webcam_snapshot_and_png_save` (`6.29s`). |
| `.\target\debug\openscreenrec.exe --version` | Compiled local binary | **PASS** | Printed `OpenScreenRec 0.2.0` (`cli_mode=true`), `ExitCode=0`. |
| Installed `v0.2.0` preservation check | `D:\software\OpenScreenRec\openscreenrec.exe` | **PASS** | `Test-Path` returned `True`; untouched. |

### 2C. Explicitly Untested Items (Not Executed in This Audit)

| Area | Status | Reason |
|---|---|---|
| Interactive Win32 toolbar mouse drag, collapse/expand (`•••` / `<`), and tooltip hover | **NOT TESTED** | No automated GUI mouse-input harness run in this audit; requires manual desktop interaction. |
| Live desktop `WebcamOverlayWindow` drag & visual inspection during active recording | **NOT TESTED** | Requires manual interactive recording session with camera active. |
| Live Edge `--app` UI interaction (B&W theme toggle, Settings save/Esc confirm, Library scroll, Bulk Select/Delete, Crosshair hover) | **NOT TESTED** | Verified via static React render tests (`npm test`) and `tsc && vite build`, not live Edge DOM automation. |
| Live CLI `--test-record` / `--test-webcam-record` in this audit | **NOT TESTED** | Avoided writing test MP4s to user's `Videos\OpenScreenRec` directory; last run was Phase 2F. |
| Clean-VM `.exe` installer/uninstaller & USB/Bluetooth audio devices | **NOT TESTED / BLOCKED** | Blocked locally to preserve installed `D:\software\OpenScreenRec\`. |

---

## 3. Detailed Audit Findings

### Finding 1 — `pip_compositor_test.rs` Fails to Compile (`show_overlay` Regression)
- **Severity:** **High**
- **Focus Area:** Regression bugs / Webcam PiP tests
- **Evidence:** Running `cargo test --workspace --lib --tests --exclude openscreenrec` failed in `crates/capture/tests/pip_compositor_test.rs` with 6 `error[E0063]: missing field 'show_overlay' in initializer of 'WebcamConfig'` at lines `141`, `191`, `212`, `235`, `311`, and `442`.
- **Reproduction Steps:**
  1. Run `cargo test -p screenrec-capture --test pip_compositor_test` or `cargo test --workspace`.
  2. Observe 6 compilation errors on `WebcamConfig { ... }`.
- **Recommended Action:** Add `show_overlay: true` (or `..WebcamConfig::default()`) to all 6 `WebcamConfig` struct literals in `crates/capture/tests/pip_compositor_test.rs` and re-run `cargo test --workspace`.

---

### Finding 2 — Native Toolbar Position Not Re-Clamped on `Recording` → `Idle` Height Growth
- **Severity:** **Medium**
- **Focus Area:** Floating toolbar dragging and positioning (`crates/desktop-shell/src/lib.rs`)
- **Evidence:** In `crates/desktop-shell/src/lib.rs` (`WM_SYNC_TOOLBAR`, lines `761–779`), `repaint_toolbar(hwnd, state)` renders the new layout height (`Idle` is taller than `Recording` because `Library` and `Settings` buttons reappear) at `s.position` without re-clamping `s.position` against `DisplayManager::virtual_screen_bounds()`.
- **Reproduction Steps:**
  1. Start a recording so the toolbar shrinks to the compact `Recording` pill.
  2. Drag the toolbar to the very bottom edge of the monitor.
  3. Stop the recording (`Idle` state).
  4. The bottom of the `Idle` pill (`Settings` button) can extend below the bottom monitor edge until dragged again.
- **Recommended Action:** In `WM_SYNC_TOOLBAR` (when `!s.is_collapsed`), clamp `s.position` using `clamp_toolbar_position(s.position.x, s.position.y, layout.win_width, layout.win_height, DisplayManager::virtual_screen_bounds())` before `repaint_toolbar`.

---

### Finding 3 — Phase 2F Pending Items Still Open
- **Severity:** **Medium**
- **Focus Area:** Previously reported pending issues from Phase 2F (`docs/qa/phase-02f-official-msvc-artifact-acceptance-report.md`)
- **Evidence:**
  1. **Clean-VM `.exe` Installer/Uninstaller Acceptance (BLOCKED locally):** `OpenScreenRec-0.2.0-windows-x64-setup.exe` cannot be executed locally without overwriting `D:\software\OpenScreenRec\`.
  2. **`--test-webcam-record` Test 5 Timing Tolerance (`crates/app/src/main.rs`):** Phase 2F reported `4.88s` vs `~4.0s` expected due to `~0.89s` encoder initialization latency before the first sleep.
  3. **Authenticode Signing:** `openscreenrec.exe` and `OpenScreenRec-0.2.0-windows-x64-setup.exe` remain `NotSigned`, triggering Windows SmartScreen warnings.
- **Reproduction Steps:** See `docs/qa/phase-02f-official-msvc-artifact-acceptance-report.md` Sections 3, 4, and 7.
- **Recommended Action:** Run installer/uninstaller acceptance in a clean Windows 10/11 VM, adjust Test 5's wall-clock assertion to account for encoder init latency, and configure Authenticode signing (or document SmartScreen in release notes).

---

### Finding 4 — `SettingsPage` Search Only Filters Individual Rows in `Video Recording`
- **Severity:** **Low**
- **Focus Area:** Settings (`ui/src/components/SettingsPage.tsx`)
- **Evidence:** In `ui/src/components/SettingsPage.tsx`, typing in `"Search settings"` (`Ctrl+K`) filters sidebar navigation sections and switches to the first matching section, and passes `hidden={!rowMatches(...)}` on `video` tab `<SectionRow>`s (lines `976–1195`), but `<SectionRow>`s in `webcam`, `audio`, `screenshots`, `encoder`, `storage`, `hotkeys`, and `general` do not pass `hidden={!rowMatches(...)}`.
- **Reproduction Steps:**
  1. Open Settings and type a term matching a specific setting in `Webcam` or `Audio Devices` (e.g., `"gain"`).
  2. Sidebar filters to `Audio Devices`, but all rows in `Audio Devices` remain shown rather than narrowing to the matching row.
- **Recommended Action:** Add `hidden={!rowMatches(...)}` consistently to `<SectionRow>`s in the remaining tabs if per-row filtering is desired across all sections.

---

### Finding 5 — Sequential Bulk Delete & `Crosshair` Size Tag Behavior
- **Severity:** **Low**
- **Focus Area:** Recording library & UI interactions (`ui/src/components/RecordingLibrary.tsx`, `ui/src/components/Crosshair.tsx`)
- **Evidence:**
  1. `handleConfirmBulkDelete` (`RecordingLibrary.tsx`, lines `466–529`) issues sequential `POST /api/recordings/delete` or `/api/screenshots/delete` requests with no per-item progress indicator; large selections wait until all requests finish before updating the list.
  2. `Crosshair.tsx` (`SettingsPage.tsx`, `RecordingLibrary.tsx`) has crossing lines removed, leaving corner-bracket lock boxes, click pulses, and `showCoordinates` (`<width> × <height>` dimension tag under hovered buttons).
- **Reproduction Steps:**
  1. Enter `Select` mode in Library, select multiple items, and click `Delete Selected (N)`.
  2. Hover any button in Settings/Library to observe the corner-bracket lock box and dimension tag.
- **Recommended Action:** Acceptable as-is; optionally set `showCoordinates={false}` if dimension tags under buttons are not desired, and add a progress counter if users delete very large batches.

---

### Finding 6 — `WDA_EXCLUDEFROMCAPTURE` Windows Version Requirement for Desktop Webcam Overlay
- **Severity:** **Info**
- **Focus Area:** Screen recording & webcam PiP (`crates/desktop-shell/src/webcam_overlay.rs`)
- **Evidence:** `create_overlay_window` (`webcam_overlay.rs`, line `264`) calls `SetWindowDisplayAffinity(hwnd, 0x0000_0011)` (`WDA_EXCLUDEFROMCAPTURE`) so the desktop webcam preview is visible to the user without being captured twice into the screen recording (where `PipCompositor` composites the webcam).
- **Reproduction Steps:** Start screen recording with Webcam ON and Show Overlay ON on Windows 10 < build 2004.
- **Recommended Action:** Document Windows 10 version 2004+ / Windows 11 as the minimum OS for capture-excluded live desktop webcam overlay.

---

## 4. Verification Summary by Focus Area

| Focus Area | Static / Code Audit | Automated Tests | Live Desktop / Hardware | Overall Status |
|---|---|---|---|---|
| 1. Floating toolbar dragging & positioning | `SetCapture` + `clamp_toolbar_position` verified; minor re-clamp gap on `Recording`→`Idle` | 4/4 `toolbar_renderer` tests PASS | **NOT TESTED** interactively | **PASS WITH MINOR ISSUE** |
| 2. Webcam ON/OFF & Show Webcam ON/OFF | Recording-only `WebcamCapture` + independent `ShowWebcam` + `WebcamOverlayWindow` verified | 2/2 `webcam_overlay` + 2/2 `FloatingToolbar` tests PASS | 3/3 `webcam_test` hardware PASS; live overlay **NOT TESTED** | **PASS (LIVE UI UNTESTED)** |
| 3. Recording, pause/resume, mic, sys audio, stop | `ShellAction` wiring & `Instant`-based `MM:SS`/`HH:MM` timer verified | `format_elapsed` + `audio_tests` (14/14) PASS | **NOT TESTED** interactively | **PASS (LIVE UI UNTESTED)** |
| 4. Screen recording, PiP, library, trim, settings | `RecordingLibrary` (Select/Bulk Delete/Scroll), `SettingsPage` (B&W Light/Dark), `Crosshair` verified | 15/15 UI + 32/32 encoder + 37/37 shell PASS; `pip_compositor_test` **FAILS TO COMPILE** | Trim/record **NOT TESTED** in this pass | **FAIL (`pip_compositor_test` build error)** |
| 5. Regression bugs, perf & stability | `#![windows_subsystem = "windows"]` fixed console flash; `ActiveRecording::stop/drop` releases camera | `cargo check -p openscreenrec` PASS | `--version` PASS | **PARTIAL (`pip_compositor_test` regression)** |
| 6. Phase 2F pending issues | Reviewed against `phase-02f-official-msvc-artifact-acceptance-report.md` | N/A | Installer **BLOCKED** locally | **OPEN (UNCHANGED)** |
