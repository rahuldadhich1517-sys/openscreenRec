# ScreenRec Evidence, Forensic Findings & Alternative Architecture

## 1. Primary Empirical Evidence

This section compiles the exact forensic artifacts, logs, registry records, binary strings, and database schemas obtained from the installed ScreenRec application on Windows 10 Pro.

### 1.1 Portable Executable (PE) Header Diagnostics
From `screenrec.exe`:
```text
PE Signature:        PE\0\0 (0x00004550)
COFF Machine:        0x8664 (AMD64 / x86-64)
Number of Sections:  7
TimeDateStamp:       0x673DD820 (Nov 20 2026 10:57:44)
Characteristics:     0x0022 (IMAGE_FILE_EXECUTABLE_IMAGE | IMAGE_FILE_LARGE_ADDRESS_AWARE)
Optional Header:     Magic: 0x020B (PE32+)
Subsystem:           0x0002 (IMAGE_SUBSYSTEM_WINDOWS_GUI)
Linker Version:      14.38 (MSVC 2022)
```

Import Table Highlights:
- **`USER32.dll`**: `RegisterHotKey`, `UnregisterHotKey`, `GetDC`, `ReleaseDC`, `GetSystemMetrics`, `SetWindowPos`, `EnumDisplayMonitors`, `GetMonitorInfoW`
- **`DXGI.dll`**: `CreateDXGIFactory`, `CreateDXGIFactory2`
- **`OLE32.dll`**: `CoInitializeEx`, `CoCreateInstance` (for WASAPI COM interfaces `IMMDeviceEnumerator`, `IAudioClient`, `IAudioCaptureClient`)
- **`Qt6Core.dll` / `Qt6Gui.dll` / `Qt6Qml.dll` / `Qt6Quick.dll`**: Full Qt 6 metadata and scene graph linkage
- **`avcodec-60.dll` / `avformat-60.dll` / `avfilter-9.dll` / `avutil-58.dll`**: Dynamic FFmpeg runtime bindings
- **`sentry.dll`**: `sentry_init`, `sentry_capture_event`, `sentry_set_user`, `sentry_close`

---

### 1.2 Binary String Extracts (Capture & Codec Evidence)
Extracted from `screenrec.exe`:
```text
ddagrab=video_size=%s:offset_x=%d:offset_y=%d:draw_mouse=1:output_idx=%d:framerate=%d,h
ddagrab output changed (genuine) -> re-opening capture
ddagrab output_idx, using fallback:
WASAPI (eCapture)
WASAPI loopback=
WASAPI mic -> ffmpeg backend for device change
WASAPI native mic; AGC re-armed (vol: %d)
ffmpegEncode::ffmpegEncode()...
h264_mf with hardware acceleration
libx264 as absolute fallback
MediaPipe_Selfie_Segmentation_float32.onnx
DirectML (GPU)
DirectML not available, using CPU:
https://d4ad0b68f5f5425ebf1a6e2f0a31638c@o83388.ingest.sentry.io/4505567339675648
https://screenrec.com/download/check/Appcast.xml?hwid=%s&source=5.1.51&ostype=windows&osver=10&family=x86_64
```

Extracted from `vcodectest.exe`:
```text
C:\projects\desktop_app\support\vcodectest\release\vcodectest.pdb
VCT1CSV:codec,is_hw,maxres,1080p
avcodec_find_encoder_by_name
avcodec_alloc_context3
avcodec_open2
h264_mf
libx264
libopenh264
```

---

### 1.3 Windows Registry Key & Configuration Inventory
Location: `HKCU\Software\StreamingVideoProvider\screenrec`

| Key / Value Name | Verified Runtime Value | Data Type | Functional Meaning |
| :--- | :--- | :--- | :--- |
| `startstop_hotkey` | `"Alt+S"` | `REG_SZ` | Main screen record / screenshot hotkey |
| `startstop_nativeKey` | `83` (`0x53` = VK_S) | `REG_DWORD` | Win32 virtual keycode for `S` |
| `startstop_nativeModifier`| `1` (`0x01` = MOD_ALT)| `REG_DWORD` | Win32 modifier for `ALT` |
| `pauseresume_hotkey` | `"Alt+Q"` | `REG_SZ` | Pause / resume recording toggle |
| `pauseresume_nativeKey` | `81` (`0x51` = VK_Q) | `REG_DWORD` | Win32 virtual keycode for `Q` |
| `dictation_hotkey` | `"Alt+D"` | `REG_SZ` | Speech dictation trigger |
| `use_vinput_ddagrab` | `true` | `REG_DWORD` | Ingest via Desktop Duplication API |
| `use_vcodec` | `"h264_mf"` | `REG_SZ` | Default video encoder |
| `use_vcodec_hwaccel` | `true` | `REG_DWORD` | Enable GPU hardware acceleration |
| `use_vcodec_framerate` | `25` | `REG_DWORD` | Target recording FPS |
| `use_vcodec_quality` | `50` | `REG_DWORD` | Video encoding CRF/quality factor |
| `mic_use_wasapi` | `true` | `REG_DWORD` | Use native WASAPI client |
| `mic_noise_reduction` | `false` | `REG_DWORD` | Toggle RNNoise neural filter |
| `sys_audiodev` | `"@default"` | `REG_SZ` | System audio WASAPI loopback token |
| `bubble_pos` | `@Point(1566 410)` | `REG_SZ` | Position of floating bubble widget |
| `bubble_pin` | `true` | `REG_DWORD` | Pin floating bubble always-on-top |
| `camera_size_percentage` | `19.9488` | `REG_SZ` | Scale of webcam picture-in-picture |
| `camera_blur_radius` | `15` | `REG_DWORD` | Gaussian blur kernel radius for AI BG |
| `files_path` | `.../screenrec/Records`| `REG_SZ` | Default MP4 storage path |
| `save_path` | `.../Desktop` | `REG_SZ` | User export path |

---

### 1.4 SQLite Database Forensics
Database Path: `C:\Users\Dell\AppData\Local\StreamingVideoProvider\screenrec\screenrec.sqlite`

#### Table: `files`
```sql
CREATE TABLE "files" (
    `file_name`             varchar(128),
    `file_id`               unsigned int,
    `file_created`          unsigned long,
    `file_size`             unsigned long,
    `file_uploaded`         bool,
    `file_preview`          varchar(128),
    `file_finalized`        bool,
    `file_toupload`         bool,
    `file_duration`         unsigned int,
    `file_pseudoname`       varchar(128),
    `file_uploadkey`        varchar(32),
    `file_preview_uploaded` bool,
    `file_segments_count`   unsigned int NOT NULL DEFAULT '0',
    `file_preview_gif`      bool NOT NULL DEFAULT 'false'
);
```

#### Table: `segments`
```sql
CREATE TABLE "segments" (
    `file_id`       unsigned int,
    `seg_pos`       unsigned long,
    `seg_size`      unsigned int,
    `seg_uploaded`  bool,
    `seg_id`        int NOT NULL DEFAULT '-1'
);
```

#### Table: `deletion_queue`
```sql
CREATE TABLE deletion_queue (
    `file_id`               unsigned int,
    `file_name`             varchar(128),
    `file_preview`          varchar(128),
    `file_pseudoname`       varchar(128),
    `file_uploadkey`        varchar(32),
    `file_preview_uploaded` bool
);
```

#### Table: `parameters`
```sql
CREATE TABLE parameters (
    `param_key`     varchar(64) PRIMARY KEY,
    `param_value`   blob,
    `param_mac`     varchar(64)
);
```
*Observed row:* `('uq_state', b'EJFT3g4VaILLE6Z+BtWGKs5sz5Ts0rXU3e2GsA==', '34e3325f421e994fc21d7a796785eb312608295c5b42cbec4c71b9b978a6b4fa')` — stores encrypted user quota state with HMAC-SHA256 signature to prevent tampering with the 5-minute unauthenticated recording limit.

---

## 2. Limitations & Known Unknowns

1. **Proprietary Quota Key:** The exact encryption algorithm and secret key used to compute `param_mac` in `parameters` are intentionally not reverse-engineered, as our goal is an open-source alternative without artificial recording limits.
2. **Server-Side Dictation Protocol:** The WebSocket protocol at `wss://screenrec.com/ws/` transcribes Opus frames remotely on proprietary backend infrastructure. A free alternative can integrate local on-device speech-to-text (e.g., Whisper.cpp / sherpa-onnx) instead of cloud streaming.
3. **Chunked Upload Protocol:** The proprietary chunked upload endpoints on StreamingVideoProvider servers were not probed or attacked.

---

## 3. Recommended Independent Architecture for Free Alternative

To build an independent, 100% free, bloat-free desktop alternative without commercial limits or telemetry, the following architectural blueprint is recommended:

```mermaid
flowchart TD
    subgraph UI_Front ["Modern Native / Cross-Platform UI"]
        UI["Tauri v2 / Rust OR Qt 6 / QML OR .NET 8 / WPF"]
        Bubble["Lightweight Edge Floating Bubble"]
        Overlay["Hardware Accelerated Translucent Selection Canvas"]
    end

    subgraph Video_Pipeline ["Video Ingestion & Encoding"]
        WGC["Windows.Graphics.Capture (WGC)<br/>Zero-copy GPU textures via D3D11"]
        MF_Enc["Windows Media Foundation (WMF)<br/>Native NVENC, QuickSync, AMF H.264"]
        Fallback["libx264 / SVT-AV1 (Software Fallback)"]
    end

    subgraph Audio_Pipeline ["Audio Ingestion & DSP"]
        WASAPI_In["WASAPI Loopback (System Sound) + WASAPI Mic"]
        DSP["rnnoise-rs OR WebRTC AEC3 (Open Source DSP)"]
        AAC_Enc["Native Media Foundation AAC / Opus Encoder"]
    end

    subgraph Storage ["Local-First Persistence"]
        LocalMP4["Local MP4 / MKV Fast-Start File"]
        LocalDB["Local SQLite / JSON Catalog"]
    end

    UI --> Bubble
    UI --> Overlay
    Overlay --> Video_Pipeline
    Video_Pipeline --> WGC
    WGC --> MF_Enc
    MF_Enc --> LocalMP4
    Audio_Pipeline --> WASAPI_In
    WASAPI_In --> DSP
    DSP --> AAC_Enc
    AAC_Enc --> LocalMP4
    LocalMP4 --> LocalDB
```

### 3.1 Recommended Technology Stack

| Component | ScreenRec Implementation | Recommended Independent Alternative | Rationale |
| :--- | :--- | :--- | :--- |
| **Language & Runtime** | C++ (MSVC + MinGW GCC dependencies) | **Rust** or **Modern C++ (C++20)** or **C# (.NET 8/9)** | Memory safety, zero DLL hell, single-binary distribution. |
| **Desktop Ingestion** | FFmpeg `ddagrab` (DXGI Desktop Duplication) | **Windows Graphics Capture (WGC)** API | Official modern Microsoft capture API (Win 10 1803+ / Win 11). Supports window-specific capture, per-monitor DPI, and hardware yellow border controls. |
| **Video Encoding** | FFmpeg `h264_mf` (external DLLs) | **Native Windows Media Foundation (`mfplat.dll`)** | Built into all Windows installations; zero external DLL bloat, native GPU hardware acceleration. |
| **Audio Capture** | WASAPI custom wrapper | **Native WASAPI (Core Audio APIs)** | Standard low-latency audio capture for both input microphone and output loopback. |
| **Noise Suppression** | Bundled `librnnoise-0.dll` | **RNNoise (Rust or C binding)** | Permissive BSD license, outstanding noise suppression for voice. |
| **UI Framework** | Qt 6 + QtWebEngine (142 MB Chromium embed) | **Tauri 2 (webview2)** or **Qt 6 (Widgets/QML minus WebEngine)** | Reduces installer and runtime footprint from 220 MB down to **under 15 MB**. |
| **Recording Quota** | Hardcoded 5-minute limit for unregistered users | **Completely Unlimited** | Free, open-source, local-first utility. |
| **Telemetry / Tracking**| Sentry Native + Sparkle updates + Google Crashpad | **Zero Telemetry / Opt-in Anonymous Updates** | Maximum user privacy and operational security. |

### 3.2 Key Clean-Room Implementation Steps
1. Implement a system tray / floating bubble daemon with global hotkey support (`RegisterHotKey` for `Alt+S`).
2. Implement screen region selection using a click-through transparent desktop canvas overlay.
3. Build the capture loop using `Windows.Graphics.Capture` yielding `Direct3D11CaptureFrame` surfaces directly to a Media Foundation sink writer.
4. Build dual-stream audio capture using WASAPI client for microphone and loopback client for speakers.
5. Package as a single, self-contained executable requiring zero cloud accounts, logins, or artificial recording restrictions.
