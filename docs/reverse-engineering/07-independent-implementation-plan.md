# 07 - Independent Implementation Blueprint & Engineering Roadmap

## 1. Executive Implementation Strategy

The objective is to architect and engineer an **independent, 100% free, open-source desktop screen recorder** for Windows that delivers all user-facing capabilities of ScreenRec while systematically eliminating its architectural flaws, bloated dependencies, and commercial restrictions:

```text
+-------------------------------------------------------------------------------------------------+
|                                 SCREENREC VS. INDEPENDENT ALTERNATIVE                           |
+------------------------------------+------------------------------------------------------------+
| ScreenRec (Proprietary)            | Recommended Clean-Room Alternative                         |
+------------------------------------+------------------------------------------------------------+
| 220+ MB Installer Footprint        | < 15 MB Standalone Executable (Zero Chromium Bloat)        |
| 142 MB Chromium (QtWebEngine)      | Native OS / Lightweight Webview2 Preview                   |
| 5-Minute Unregistered Quota Cap    | 100% Unlimited Local Recording                             |
| Mandatory Account / Upsell Prompts | Zero Accounts, Zero Logins, Zero Subscriptions             |
| Complex LGPL/GPL DLL Dependency    | Native Windows APIs (WGC + Media Foundation)               |
| Proprietary Cloud Lock-In          | Local-First Storage (MP4/MKV/WebM) + Optional Webhooks/S3  |
| Third-Party Telemetry (Sentry/SVP) | Privacy-First: Zero Tracking, Telemetry, or Phone-Home     |
+------------------------------------+------------------------------------------------------------+
```

---

## 2. Proposed Architecture & Recommended Technology Stacks

Two viable architectural paths exist for the replacement application, both strictly adhering to clean-room development:

```mermaid
flowchart TD
    subgraph Option_A ["Option A: Rust + Tauri v2 / Windows Graphics Capture (Recommended)"]
        RustCore["Rust Core Engine (Safe Concurrency & Zero-Cost Abstractions)"]
        WGC_Rust["windows-rs -> Windows.Graphics.Capture (Direct3D 11)"]
        WMF_Rust["Media Foundation Hardware Encoders (H.264 / AV1)"]
        WASAPI_Rust["cpal / wasapi crate (Loopback + Mic Mixing)"]
        RNNoise_Rust["rnnoise-rs (Neural Noise Suppression)"]
        TauriUI["Tauri v2 / React / Tailwind (Ultra-Lightweight <15 MB)"]
    end

    subgraph Option_B ["Option B: Modern C++20 + Qt 6 (Minus WebEngine)"]
        CppCore["Modern C++20 Core"]
        QtQuick["Qt 6 Quick / QML (Declarative UI Canvas)"]
        FFmpeg_LGPL["Minimal FFmpeg 6.x Shared (LGPL Only)"]
        WASAPI_Cpp["Native Core Audio WASAPI Client"]
    end
```

### 2.1 Recommended Choice: Option A (Rust + Tauri v2 / Windows-RS)
- **Extreme Efficiency:** Compiles to a single lightweight executable under 15 MB, using ~40 MB RAM at idle (compared to ScreenRec's 250+ MB).
- **Direct GPU Capture:** Consumes native `Windows.Graphics.Capture` (WGC) API via `windows-rs`, providing hardware zero-copy D3D11 textures directly to the Media Foundation H.264/AV1 hardware sink writer.
- **Memory Safety:** Eliminates C++ buffer overflows, dangling pointers, and concurrency race conditions in multi-threaded audio/video muxing loops.

---

## 3. Subsystem Architectural Breakdown

```mermaid
graph TD
    subgraph Input_Layer ["1. Ingestion Layer"]
        WGC["Windows.Graphics.Capture (WGC)<br/>Region, Fullscreen, or Window HWND"]
        WASAPI_Mic["WASAPI Audio Input (Microphone)"]
        WASAPI_Loop["WASAPI Audio Loopback (System Sounds)"]
        Webcam_DShow["MediaFoundation VideoCapture (Webcam)"]
    end

    subgraph Processing_Layer ["2. Processing & DSP Layer"]
        D3D11_Crop["Direct3D 11 Pixel Shader (Crop / Region Scaling)"]
        DSP_Mixer["Audio Channel Mixer & Resampler (48kHz Stereo)"]
        Noise_Filter["RNNoise Neural Noise Cancellation"]
        AI_Selfie["ONNX Runtime (DirectML MediaPipe Selfie Segmentation)"]
    end

    subgraph Encoding_Layer ["3. Encoding & Output Layer"]
        WMF_Sink["Windows Media Foundation SinkWriter"]
        HW_H264["Hardware H.264 / AV1 Encoder (NVENC, QSV, AMF)"]
        AAC_Audio["Hardware AAC Audio Encoder"]
        MP4_Writer["Fast-Start MP4 / MKV Container Serializer"]
    end

    Input_Layer --> Processing_Layer
    Processing_Layer --> Encoding_Layer
```

### 3.1 Screen Capture Engine (`Windows.Graphics.Capture`)
- **API:** Windows Runtime `Windows.Graphics.Capture.GraphicsCaptureItem`.
- **Advantages over ScreenRec's `ddagrab`:**
  - True window-specific capture (tracks target window across desktop occlusions).
  - Clean per-monitor DPI coordinate virtualization.
  - Native cursor capture toggle (`IsCursorCaptureEnabled = true`).
  - Optional removal of the Windows capture yellow border (`IsBorderRequired = false` on Windows 10 2004+ and Windows 11).

### 3.2 Audio Mixing Engine
- Ingests microphone stream (`AUDCLNT_SHAREMODE_SHARED`).
- Ingests system sound stream (`AUDCLNT_STREAMFLAGS_LOOPBACK`).
- Synchronizes audio clock drift using high-resolution monotonic timestamps (`QueryPerformanceCounter`).
- Evaluates voice activity and runs speech frames through **RNNoise** for clean voiceover audio.

---

## 4. Phased Implementation Roadmap

```mermaid
gantt
    title Independent Screen Recorder Implementation Roadmap
    dateFormat  YYYY-MM-DD
    section Phase 1: Core Foundation
    Global Hotkeys & System Tray     :2026-12-01, 7d
    Translucent Region Selector      :2026-12-08, 7d
    section Phase 2: Video Pipeline
    WGC D3D11 Capture Loop          :2026-12-15, 10d
    WMF Hardware H.264 Encoder       :2026-12-25, 10d
    section Phase 3: Audio Ingestion
    WASAPI Mic & Loopback Engine     :2027-01-05, 10d
    RNNoise Speech Filter            :2027-01-15, 7d
    section Phase 4: Screenshots & Tools
    Instant Screenshot & Clipboard   :2027-01-22, 7d
    Vector Annotation Canvas         :2027-01-29, 10d
    section Phase 5: UI & Persistence
    Floating Edge Bubble Widget      :2027-02-08, 10d
    Local SQLite Gallery & Search    :2027-02-18, 10d
    section Phase 6: Webcam & Extras
    Webcam Overlay & AI Blur         :2027-02-28, 14d
    section Phase 7: Hardening
    Multi-DPI & Stress Testing       :2027-03-14, 14d
```

### Phase 1: Core Foundation & Desktop Shell
- Implement lightweight background system tray daemon and floating edge toolbar.
- Register global shortcuts (`Alt+S`, `Alt+Q`) using Win32 `RegisterHotKey`.
- Implement frameless, transparent desktop region selector supporting click-to-fullscreen and click-and-drag bounding box.

### Phase 2: Video Capture & Hardware Encoding
- Wire `Windows.Graphics.Capture` to extract GPU texture frames into a Direct3D 11 swap chain.
- Implement Windows Media Foundation `SinkWriter` configuring H.264 hardware encoding with dynamic fallback to software.
- Output fast-start MP4 containers with interleaved timestamps.

### Phase 3: Audio Ingestion & DSP
- Implement dual WASAPI clients (Microphone `eCapture` + System audio Loopback).
- Integrate resampler converting mismatching sample rates (44.1kHz vs 48kHz) to standard 48kHz stereo.
- Integrate open-source RNNoise library to provide optional one-click background noise suppression.

### Phase 4: Screenshot Capture & Annotation Canvas
- Capture immediate screen region to clipboard via `QScreen` / Win32 `BitBlt` / WGC.
- Implement drawing canvas with vector shapes: arrows, rectangles, freehand pen, text labels, and Gaussian blur redaction.

### Phase 5: UI Refinement & Local Gallery
- Build sleek floating toolbar with smooth edge snapping and auto-collapse.
- Create local SQLite media catalog with instantaneous search by name, date, size, and duration.
- Implement thumbnail generation (`.jpg`) and lightweight animated GIF preview generation (`.gif`).

### Phase 6: Webcam Picture-in-Picture & AI Virtual Background
- Add webcam capture stream composited into video frame corners.
- Integrate ONNX Runtime with DirectML running Google MediaPipe Selfie Segmentation for real-time background blur.

### Phase 7: Optimization, Hardening & Verification
- Perform multi-monitor stress testing on mixed-DPI setups (e.g. 4K 150% scaling + 1080p 100% scaling).
- Measure CPU and GPU utilization during prolonged 60 FPS recording sessions.
- Verify zero audio/video synchronization drift on recordings exceeding 2 hours.

---

## 5. Verification & Testing Strategy

| Verification Dimension | Test Procedure | Acceptance Threshold |
| :--- | :--- | :--- |
| **Capture Latency** | High-speed millisecond timer display capture | Display-to-encode latency < 16ms (1 frame at 60 FPS). |
| **A/V Sync Drift** | 2-hour continuous test recording with audio clapper | Desynchronization drift < 20 milliseconds over 2 hours. |
| **Resource Footprint** | System performance profiler during active 1080p 60 FPS recording | Idle RAM < 50 MB; Recording CPU < 5% (with GPU HW accel). |
| **Multi-DPI Scaling** | Drag selection across 100% and 150% DPI monitors | Exact pixel bounding box alignment; zero coordinate jumping. |
| **Audio Device Switch**| Unplug USB headset during active recording session | Graceful switch to system default; zero crash or stream abort. |
| **Executable Size** | Release build binary packaging | Total installer package < 15 MB. |
