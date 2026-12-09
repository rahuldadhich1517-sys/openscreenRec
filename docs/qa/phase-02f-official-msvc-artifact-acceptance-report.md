# OpenScreenRec Desktop — Phase 2F: Official MSVC Artifact Acceptance Report

**Date:** 2026-12-09  
**Application:** OpenScreenRec `0.2.0`  
**Artifact Source:** `rahuldadhich1517-sys/openscreenRec`, workflow `Release Windows x64` run `#6` (`48258100116`), artifact `openscreenrec-windows-x64-0.2.0` (`16262052515`), commit `6d26e0bc0f0315ce8c8a785291c8b5072edf3469`, conclusion `success`  
**Target Machine:** Windows 10 x64 (`1600x900` primary display, `Intel(R) Quick Sync Video H.264 Encoder MFT` hardware + `H264 Encoder MFT` software, `Integrated Webcam` 640x480)  
**Author:** Senior Windows Desktop QA Engineer  

---

## 1. Executive Summary

The official MSVC x64 portable artifact (`OpenScreenRec-0.2.0-windows-x64-portable.zip`) and installer (`OpenScreenRec-0.2.0-windows-x64-setup.exe`) from `Release Windows x64` run `#6` passed cryptographic integrity, PE x64 static-CRT, and zero-FFmpeg runtime checks. Live execution of the extracted portable MSVC binary from a path containing spaces succeeded for startup, single-instance guard, local HTTP/SSE server, `app_version: "0.2.0"`, screen recording, A/V pause/resume, webcam preview, webcam PiP composition (Tests 1–4), video trimming, recording/screenshot library APIs, and settings persistence across restart.

The `.exe` installer/uninstaller execution on this machine was **BLOCKED** by user-confirmed safety policy because OpenScreenRec `0.2.0` is already installed at `D:\software\OpenScreenRec\` under the same Inno Setup `AppId` (`{9F2CA7D8-7A19-4964-9673-775455A9D847}_is1`) with `UsePreviousAppDir=yes`. One CLI webcam diagnostic sub-test (`--test-webcam-record` Test 5) failed a wall-clock timing assertion (`4.88s` vs `~4.0s` expected due to `~0.89s` encoder initialization latency).

**Overall Acceptance Recommendation:** **ACCEPTABLE WITH CONDITIONS** for the next release-planning stage (official MSVC portable binary is verified; `.exe` installer requires an isolated clean VM/sandbox install/uninstall acceptance pass and unsigned/SmartScreen release-note documentation before public release).

---

## 2. Pre-Test Conflict Check & Safety Baseline

Before running any installer or binary:
- **Existing Registry Entry:** `HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{9F2CA7D8-7A19-4964-9673-775455A9D847}_is1`
  - `DisplayName`: `OpenScreenRec`
  - `DisplayVersion`: `0.2.0`
  - `InstallLocation`: `D:\software\OpenScreenRec\`
  - `UninstallString`: `"D:\software\OpenScreenRec\unins000.exe"`
  - `Inno Setup: Setup Version`: `7.1.1`
- **Existing Install Directory:** `D:\software\OpenScreenRec\` exists (`openscreenrec.exe` `3,350,528` bytes, `unins000.exe` `5,058,278` bytes, `unins000.dat` `6,521` bytes, `LICENSE`, `README.txt`, `ui`).
- **Existing User Data Baseline:**
  - `%APPDATA%\OpenScreenRec`: did not exist (`False`).
  - `%LOCALAPPDATA%\OpenScreenRec`: existed (`edge-profile`, `logs`).
  - `%USERPROFILE%\Videos\OpenScreenRec`: existed (`24` files; `Screenshots\` had `1` file).
- **Conflict Resolution:** Per Phase 2F safety rules, the user was consulted via `ask_question` and chose to skip `.exe` installer/uninstaller execution (`BLOCKED`) to preserve `D:\software\OpenScreenRec\` and its registry entry untouched, while proceeding with Portable ZIP and Core Feature Smoke Tests.

---

## 3. Downloaded Artifact Verification

| Artifact | Size (Bytes) | Expected SHA256 | Actual SHA256 Match | Status |
|---|---|---|---|---|
| `OpenScreenRec-0.2.0-windows-x64-setup.exe` | `3,238,087` | `f678ceb6cf11cad388f004eebb8bc7342579b53ee46d5fd5e902baa652a90a93` | `True` | **PASS** |
| `OpenScreenRec-0.2.0-windows-x64-portable.zip` | `1,375,690` | `8a8177055f790e30a72e44d1d1b591b6ce2cb1c02cbc76499f1237a4c386a25e` | `True` | **PASS** |
| `SHA256SUMS.txt` | `221` | N/A | Verified against both files | **PASS** |

### Binary, PE, Static CRT & Packaging Checks
- **Portable ZIP Contents:** `OpenScreenRec\LICENSE`, `OpenScreenRec\openscreenrec.exe`, `OpenScreenRec\README.txt`, `OpenScreenRec\ui\dist\index.html`, `OpenScreenRec\ui\dist\assets\index-CSvO8JnK.js`, `OpenScreenRec\ui\dist\assets\index-DexiYzGz.css`.
- **FFmpeg/FFprobe Presence:** `0` FFmpeg/FFprobe files in ZIP; `0` FFmpeg/FFprobe PE imports (`ff=[]`). **PASS**
- **PE Header (`openscreenrec.exe`):** `machine=0x8664` (x64), `subsystem=2` (Windows GUI), `imports=19`, `delay=0`, dynamic CRT DLLs `crt=[]` (static CRT `+crt-static` confirmed). **PASS**
- **VersionInfo (`openscreenrec.exe`):** `FileVersion: 0.2.0`, `ProductVersion: 0.2.0`, `ProductName: OpenScreenRec`, `OriginalFilename: openscreenrec.exe`. **PASS**
- **VersionInfo (`OpenScreenRec-0.2.0-windows-x64-setup.exe`):** `FileVersion: 0.2.0.0`, `ProductVersion: 0.2.0`, `ProductName: OpenScreenRec`, `FileDescription: OpenScreenRec Installer`. **PASS**

### Authenticode Status
- `OpenScreenRec-0.2.0-windows-x64-setup.exe`: `Status = NotSigned`, `SignerCertificate = <empty>`.
- `openscreenrec.exe` (portable): `Status = NotSigned`, `SignerCertificate = <empty>`.
- **Note:** Both binaries are unsigned (`NotSigned`). Windows SmartScreen may warn users on first launch unless signed in a future release.

---

## 4. Installer & Uninstaller Acceptance Results

| Check | Status | Notes |
|---|---|---|
| Clean-destination `.exe` installer execution | **BLOCKED** | User-authorized skip to avoid overwriting existing `D:\software\OpenScreenRec\` (`AppId {9F2CA7D8-7A19-4964-9673-775455A9D847}_is1`, `UsePreviousAppDir=yes`). |
| Uninstaller execution & sentinel preservation | **BLOCKED** | Blocked alongside installer test; must be verified on a clean Windows VM/sandbox without an existing install. |

---

## 5. Portable ZIP & Core Feature Smoke Tests

All runtime tests below were executed against the extracted official MSVC binary at a path containing spaces:  
`C:\Users\Dell\AppData\Local\Temp\osr_phase2f_portable test\OpenScreenRec\openscreenrec.exe`

| Area / Feature | Status | Observed Evidence |
|---|---|---|
| Path with spaces & `--version` | **PASS** | Printed `OpenScreenRec 0.2.0` (`cli_mode=true`). |
| GUI startup & clean exit | **PASS** | Started cleanly (`cli_mode=false`), exited cleanly with `0` lingering `openscreenrec` processes. |
| Single-instance guard | **PASS** | 2nd launch exited immediately (`ExitCode=0`), log: `Another OpenScreenRec instance is already running; notifying existing instance and exiting`; active process count remained `1`. |
| Local HTTP/SSE server & auth token | **PASS** | Bound `127.0.0.1:<ephemeral_port>` (`63682`/`63686`), injected 32-char token in `/?modal=settings`; `GET /api/settings`, `/api/recordings`, `/api/screenshots`, `/api/webcams`, `/api/encoders` returned `200`; `GET /api/events` returned `200` (`text/event-stream`). |
| Application version in UI API | **PASS** | `GET /api/settings` returned `"app_version":"0.2.0"`. |
| Screen recording (`--test-record 3`) | **PASS** | `ExitCode=0`; Intel Quick Sync H.264 HW MFT; `1600x900 @ 30 fps`; `105` encoded frames (`30.01 fps`, `3.499s`, `0` queue-rejected frames); MP4 `1,302,778` bytes verified. |
| A/V pause/resume (`--test-av-pause`) | **PASS** | `ExitCode=0`; 4 pause cycles (`4033.262 ms` cumulative paused excluded); `168` video frames (`30.28 fps`), `280` AAC blocks, `5.548s` recorded timeline; MP4 `2,509,381` bytes. |
| Webcam enumeration & live preview | **PASS** | Detected `Integrated Webcam` (`640x480 RGB32`). `POST /api/webcams/preview/start` -> `PreviewStarting` -> `PreviewActive` (`19` frames, `21.50 fps`); `GET /api/webcams/preview` returned `200` (`1,229,438` bytes `image/png`); `POST /api/webcams/preview/stop` -> `Idle`. |
| Webcam PiP recording (`--test-webcam-record`) | **PARTIAL** | Tests 1–4 **PASS** (disabled, circle bottom-right, rect top-left mirrored 360p, 1600x900->1280x720 D3D11 scaling + GPU `PipCompositor` with `133` frames & `209` audio samples). Test 5 (pause/resume with webcam) **FAIL** (`ExitCode=101`, `crates\app\src\main.rs:3567:5`: `Active timeline must exclude paused 2s interval (~4.0s expected, got 4.88s)` due to `~0.89s` encoder init latency). |
| Recording library & video trimming | **PASS** | `GET /api/recordings` listed `recording_1796804579504.mp4`. `POST /api/recordings/trim` (`500ms..2500ms`) queued `osr_trim_91bb3dca598503e1b7064b1c60f02f3c` and produced `osr_2f_trimmed_test.mp4` (`555,676` bytes). |
| Screenshot library API | **PASS** | `GET /api/screenshots` returned `200`; `GET /api/screenshots/image?id=screenshot_1796735877930.png` returned `200` (`5,009,764` bytes `image/png`). |
| Settings persistence across restart | **PASS** | `POST /api/save_config` (`framerate: 60`) wrote `%APPDATA%\OpenScreenRec\config.json`; after process restart, `GET /api/settings` returned `framerate: 60`. |
| Interactive tray mute/unmute & live screenshot capture | **NOT TESTED** | Not exercised interactively via Win32 tray/hotkey UI during this CLI/API acceptance pass. |
| USB microphone / Bluetooth headset | **NOT TESTED** | No USB microphone or Bluetooth audio device validation performed in Phase 2F. |

### Portable Storage Path Behavior
- The portable executable **does not** store config, logs, or recordings inside its own extracted folder. It uses standard Windows per-user directories:
  - Config: `%APPDATA%\OpenScreenRec\config.json`
  - Logs & WebView2 profile: `%LOCALAPPDATA%\OpenScreenRec\`
  - Default recordings/screenshots: `%USERPROFILE%\Videos\OpenScreenRec\`

---

## 6. User Data Preservation & Cleanup Verification

After completing all Phase 2F tests, temporary artifacts (`%TEMP%\osr_phase2f_artifact`, `%TEMP%\osr_phase2f_portable test`, `%TEMP%\osr_2f_*.log`), temporary test recordings created during Phase 2F, and the test `%APPDATA%\OpenScreenRec` folder (which did not exist prior to Phase 2F) were removed:
- `%USERPROFILE%\Videos\OpenScreenRec`: `24` pre-existing files intact.
- `%USERPROFILE%\Videos\OpenScreenRec\Screenshots`: `1` pre-existing file intact.
- `D:\software\OpenScreenRec\openscreenrec.exe`: intact (`True`).
- `HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{9F2CA7D8-7A19-4964-9673-775455A9D847}_is1`: intact (`OpenScreenRec 0.2.0` at `D:\software\OpenScreenRec\`).

---

## 7. Remaining Gaps & Release Acceptance Decision

1. **Installer/Uninstaller Live Execution (BLOCKED locally):** Must be run on a clean Windows 10/11 VM or Windows Sandbox without a pre-existing `OpenScreenRec` installation to confirm clean install, `--version`, recording, and uninstall user-data preservation on real desktop hardware (note: CI workflow `package-validation.yml` already covers silent install/uninstall checks on GitHub-hosted runners).
2. **`--test-webcam-record` Test 5 Timing Tolerance (`crates/app/src/main.rs:3567`):** Diagnostic CLI test assertion expects `~4.0s` active duration without subtracting `~0.89s` encoder initialization time before the first sleep, causing `4.88s` to fail the diagnostic assertion even though the MP4 (`292` frames, `231` audio samples) finalized cleanly.
3. **Authenticode Unsigned Status:** Both `.exe` installer and portable `.exe` are `NotSigned`, which will trigger Windows SmartScreen warnings for end users until code signing is added.

**Recommendation:** The official MSVC artifacts from `Release Windows x64` run `#6` (`6d26e0bc0f0315ce8c8a785291c8b5072edf3469`) are **acceptable to advance to the next release-planning stage** (with the clean-VM `.exe` installer spot-check and SmartScreen unsigned-binary disclosure tracked prior to public release).
