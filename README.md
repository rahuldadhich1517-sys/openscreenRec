# OpenScreenRec

A lightweight, native Windows screen recorder built with Rust, Direct3D 11, Media Foundation, and a local React/TypeScript interface. OpenScreenRec captures full-screen, region, and monitor video with hardware-accelerated H.264/AAC encoding, system audio + microphone mixing, Picture-in-Picture (PiP) webcam compositing, screenshots, and lossless MP4 trimming—all stored 100% locally on your machine.

<p align="center">
  <img src="docs/images/openscreenrec-preview.png" alt="OpenScreenRec Floating Toolbar" />
</p>

---

## Main Features & Capabilities

- **Redesigned Draggable Floating Toolbar**: Native Win32 layered pill toolbar (`OpenScreenRec_FloatingToolbar`) with drag handle, live `MM:SS` / `HH:MM` recording timer, pause/resume, stop, screenshot, library, independent Webcam ON/OFF and Show Webcam Overlay ON/OFF toggles, microphone mute/unmute, system audio mute/unmute, and settings access.
- **Hardware-Accelerated Capture & Encoding**: Windows Graphics Capture (WGC) with Direct3D 11 GPU frame processing and Media Foundation H.264/AAC hardware encoding (NVENC, QuickSync, AMF, or software fallback).
- **Audio Capture & Drift-Compensated Mixing**: Simultaneous WASAPI system loopback audio and microphone capture with 48 kHz stereo resampling, drift compensation, and AAC encoding.
- **Webcam Picture-in-Picture (PiP) & Desktop Overlay**: Real-time GPU-composited webcam PiP into recordings plus an independent, draggable, capture-excluded (`WDA_EXCLUDEFROMCAPTURE`) desktop preview overlay so you can see yourself without appearing twice in the final video.
- **Screenshots**: Instant full-screen, active-display, or interactive region screenshot capture saved as PNG.
- **Recording Library & Built-in Video Trimmer**: Searchable library for recordings and screenshots with bulk multi-select deletion, light/dark theme toggle, and non-destructive/lossless MP4 trimming.
- **Full-Page Settings**: Sidebar-navigated settings page with Ctrl+K search, live bitrate-to-MB/min estimator, framerate/resolution/quality presets, webcam geometry controls, audio device selection, hardware encoder preferences, and storage management.

---

## Feature Descriptions

### Floating Toolbar
- **Drag & Position**: Grab the top handle (`...`) to drag the toolbar anywhere on your desktop; position is persisted across sessions.
- **Idle State**: Record (`Alt+S` / `Ctrl+Shift+R`), Screenshot, Open Library, Webcam ON/OFF (active during recording), Show Webcam Overlay ON/OFF, Microphone toggle, System Audio toggle, and Settings.
- **Recording State**: Live elapsed timer (`MM:SS` under 1 hour, `HH:MM` at/above 1 hour), Pause/Resume, Stop, Screenshot, Webcam ON/OFF, Show Webcam Overlay ON/OFF, Microphone toggle, and System Audio toggle.

### Screen Recording & Region Selection
- Capture primary/selected monitor or draw a custom region with the native Win32 region selector (`screenrec-region-selector`).
- Supports **15, 24, 30, and 60 FPS** capture pacing and **Original (1:1)**, **1080p FHD**, or **720p HD** hardware-scaled output profiles.
- Quality presets: **Low (~2.5 Mbps)**, **Balanced (~6.0 Mbps)**, **High (~12.0 Mbps)**, and **Custom (manual kbps)**.

### Audio & Webcam Capabilities
- **Audio**: Independent microphone and system loopback toggles, device selection, and drift-compensated mixing into 48 kHz AAC audio tracks.
- **Webcam**: GPU-composited PiP supporting **Circle** and **Rounded Rectangle** shapes, **Small / Medium / Large** sizes, **4 corner positions**, horizontal **Mirror**, and an independent desktop preview overlay (`show_overlay`) that can be dragged around the screen during recording without being captured into the output frame.

### Library, Trimmer & Settings
- **Library**: Switch between Recordings and Screenshots, filter by search query, toggle **Select** mode for bulk deletion, and toggle between **Light** and **Dark** black-and-white themes.
- **Video Trimmer**: Frame/time-range trim editor (`VideoEditorModal`) producing clean MP4 exports alongside originals.
- **Settings**: Full-page layout organized into **CAPTURE** (Video Recording, Webcam, Audio Devices, Screenshots) and **SYSTEM** (Hardware & Encoder, Storage), with dirty-state confirmation and one-click **Restore defaults**.

---

## Supported Windows Versions & System Requirements

- **Operating System**: Windows 10 (version 22H2 / build 19045 or later) or Windows 11 (**x64 only**).
- **Graphics**: Direct3D 11 compatible GPU (hardware H.264 MFT encoder recommended; Media Foundation software fallback supported).
- **Web UI Runtime**: Microsoft Edge / WebView2 (uses an isolated `--user-data-dir` profile for the Library & Settings window).
- **Disk Space**: ~30 MB for the application; sufficient free space in your configured output folder for MP4 recordings (`~45 MB/min` at Balanced 6.0 Mbps).

---

## Download & Installation

### Download the Latest Stable Release
1. Visit the [GitHub Releases page](https://github.com/rahuldadhich1517-sys/openscreenRec/releases).
2. Download either:
   - **Windows x64 Installer**: `OpenScreenRec-<version>-windows-x64-setup.exe` (recommended)
   - **Portable ZIP**: `OpenScreenRec-<version>-windows-x64-portable.zip`
   - **Checksums**: `SHA256SUMS.txt`

### Verify Checksums (Optional, Recommended)
```powershell
Get-FileHash .\OpenScreenRec-<version>-windows-x64-setup.exe -Algorithm SHA256
```
Compare the output against `SHA256SUMS.txt` from the same release.

### Install
- **Installer**: Run `OpenScreenRec-<version>-windows-x64-setup.exe` (per-user install to `%LOCALAPPDATA%\Programs\OpenScreenRec`, no administrator privileges required).
- **Portable**: Extract `OpenScreenRec-<version>-windows-x64-portable.zip` to any folder and run `openscreenrec.exe`.

> **Note**: Official releases are currently unsigned. Windows SmartScreen may display an "Unknown publisher" prompt on first launch; click **More info** -> **Run anyway** after verifying the SHA-256 checksum.

---

## Usage Instructions

1. **Launch OpenScreenRec**: The floating toolbar appears on your desktop and a tray icon is added to the Windows notification area.
2. **Configure Audio**: Toggle the Microphone and System Audio icons on the toolbar before or during recording.
3. **Start Recording**: Click the red Record button (or press `Alt+S` / `Ctrl+Shift+R`) to start capturing.
4. **Control Live Recording**:
   - Click **Pause / Resume** to pause capture without ending the file.
   - Click **Webcam ON/OFF** during recording to enable or disable webcam capture.
   - Click **Show Webcam Overlay** to show or hide the draggable local preview window while recording.
   - Click **Stop** to finalize and save the MP4.
5. **Manage Captures**: Click the **Library** (folder) icon to browse recordings/screenshots, trim videos, or bulk-delete items.
6. **Customize**: Click the **Settings** (sliders) icon to adjust framerate, resolution, bitrate, webcam shape/size, audio devices, encoder options, and storage location.

---

## Technology Stack & Architecture Overview

OpenScreenRec is structured as a 9-crate Rust workspace paired with a React 19 + TypeScript + Vite frontend served locally over loopback HTTP + Server-Sent Events (SSE) with per-session token authentication:

- **Capture (`crates/capture`)**: Windows Graphics Capture (WGC), Media Foundation webcam source, and D3D11 GPU PiP compositor (`PipCompositor`) with bounded output texture pool.
- **Audio (`crates/audio`)**: WASAPI loopback + microphone capture, resampling, clock-drift compensation, and dual-stream mixing.
- **Encoder (`crates/encoder`)**: Media Foundation Sink Writer H.264/AAC encoding with hardware MFT discovery and software fallback.
- **Desktop Shell (`crates/desktop-shell`)**: Native Win32 layered floating toolbar (`toolbar_renderer.rs`), system tray, tooltips, capture-excluded draggable webcam overlay (`webcam_overlay.rs`), single-instance mutex, and local authenticated UI/API server (`settings_window.rs`).
- **Core (`crates/core`)**: Configuration persistence (`config.json`), recording library scanning, thumbnail generation, MP4 trimming, and structured diagnostics.
- **Frontend (`ui/`)**: React 19, TypeScript 5.7, Vite 6, Lucide icons, and real-time SSE state synchronization.

---

## Project Structure

```text
openscreenRec/
├── crates/
│   ├── app/              # Binary entry point, recording orchestrator, CLI/QA runners
│   ├── audio/            # WASAPI capture, resampler, drift-compensated mixer
│   ├── capture/          # WGC screen capture, webcam coordinator, D3D11 PiP compositor
│   ├── core/             # Config, library scanner, MP4 trimmer, diagnostics
│   ├── desktop-shell/    # Win32 floating toolbar, webcam overlay, tray, local HTTP/SSE server
│   ├── display/          # Monitor enumeration & DPI helpers
│   ├── encoder/          # Media Foundation H.264/AAC hardware/software encoder
│   ├── hotkey/           # Global Windows hotkey registration
│   └── region-selector/  # Interactive Win32 screen region selection overlay
├── ui/                   # React 19 + TypeScript + Vite frontend (Library, Settings, Trimmer)
├── scripts/              # Windows x64 MSVC packaging script (package-windows.ps1)
├── installer/            # Inno Setup 7.1.1 x64 installer definition
├── docs/                 # Implementation notes, QA reports, and evidence
└── .github/workflows/    # CI, package validation, and release automation
```

---

## Development Environment Setup

### Prerequisites
- Windows 10/11 x64
- [Rust toolchain](https://rustup.rs/) (`stable-x86_64-pc-windows-msvc` recommended for production packaging; `stable-x86_64-pc-windows-gnu` also builds locally)
- [Node.js 22+](https://nodejs.org/) and `npm`
- Optional: `ffmpeg` / `ffprobe` on `PATH` for integration/media-validation tests
- Optional (for installer builds): Inno Setup `7.1.1.0`

### Isolated Dev Launch (Preserves Installed App & User Settings)
To test local builds without touching an installed copy or `%APPDATA%\OpenScreenRec`:
```powershell
$devRoot = Join-Path $PWD "target\dev-profile"
$env:APPDATA = Join-Path $devRoot "AppData\Roaming"
$env:LOCALAPPDATA = Join-Path $devRoot "AppData\Local"
.\target\debug\openscreenrec.exe
```

---

## Build & Testing Commands

### Frontend (UI)
```powershell
Push-Location ui
npm ci
npm run build
npm test
npx tsc --noEmit
Pop-Location
```

### Rust Workspace
```powershell
cargo check --workspace --all-targets
cargo test --workspace --locked
cargo build --bin openscreenrec
```

### Production Release Packaging (Windows x64 MSVC)
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\package-windows.ps1 -Version 0.3.0
```
`package-windows.ps1` verifies version parity across all 9 `crates/*/Cargo.toml` manifests, `ui/package.json`, and `installer/openscreenrec.iss`, builds with static CRT (`+crt-static`), verifies PE x64 GUI subsystem and zero FFmpeg DLL imports, and produces the Portable ZIP, Inno Setup installer (if Inno Setup 7.1.1 is installed), and `SHA256SUMS.txt` under `dist/`.

---

## Troubleshooting & Known Limitations

- **SmartScreen Warning on Launch**: Official binaries are unsigned; verify the `SHA256SUMS.txt` hash and choose **More info -> Run anyway** if prompted.
- **Webcam Toggle Availability**: Clicking **Webcam ON/OFF** on the floating toolbar toggles webcam capture only while a recording is active (by design).
- **Hardware Encoder Fallback**: On systems without a supported hardware H.264 MFT or with certain driver configurations, OpenScreenRec automatically falls back to software H.264 encoding.
- **Unattended Hardware Tests**: Live webcam hardware capture and physical monitor hot-plug behavior depend on attached hardware and an interactive Windows desktop session.

---

## Privacy & Local Data Storage

OpenScreenRec runs **100% locally** with zero telemetry, cloud uploads, or analytics:
- **Recordings & Screenshots**: Saved to your configured output folder (default: `%USERPROFILE%\Videos\OpenScreenRec` and `%USERPROFILE%\Videos\OpenScreenRec\Screenshots`).
- **Configuration**: Stored in `%APPDATA%\OpenScreenRec\config.json`.
- **Logs & Browser Profile**: Stored in `%LOCALAPPDATA%\OpenScreenRec\logs\` and `%LOCALAPPDATA%\OpenScreenRec\edge-profile\`.
- **Local Web UI Server**: Bound strictly to `127.0.0.1` with a per-launch CSPRNG session token.

---

## Contributing

Contributions are welcome! Please:
1. Fork the repository and create a feature branch from `main`.
2. Keep changes focused and preserve existing recording/audio stability.
3. Run `npm test`, `npm run build`, and `cargo test --workspace --locked` before opening a pull request.
4. Include reproduction steps and test results in your PR description.

---

## Security Vulnerability Reporting

If you discover a security vulnerability (such as local server auth bypass, path traversal, or privilege issues), please **do not** open a public issue with exploit details. Instead, report it privately via [GitHub Security Advisories](https://github.com/rahuldadhich1517-sys/openscreenRec/security/advisories/new) or contact the repository maintainer directly.

---

## License & Acknowledgements

Licensed under the **MIT License** — see [LICENSE](LICENSE) for details.

Built with Rust, [`windows-rs`](https://github.com/microsoft/windows-rs), Direct3D 11, Windows Graphics Capture, WASAPI, Media Foundation, React, Vite, and Lucide Icons.
