# ScreenRec Binary Dependencies & Libraries

## 1. Complete Dependency Inventory

The application directory (`ScreenRec_app`) contains 48 distinct dynamic link libraries (DLLs) and executable modules. Below is the functional classification and license mapping:

### 1.1 Multimedia & Media Encoding (FFmpeg Suite)
ScreenRec bundles dynamic shared builds of FFmpeg version 6.0:

| Library Name | Size (Bytes) | Role & Responsibility in ScreenRec | Primary Upstream License |
| :--- | :--- | :--- | :--- |
| `avcodec-60.dll` | 13,942,272 | Audio and video codecs (decoding, encoding, packet handling). | LGPL v2.1+ (or GPL v2+) |
| `avdevice-60.dll` | 140,288 | Hardware ingestion devices (`dshow`, `gdigrab`). | LGPL v2.1+ / GPL v2+ |
| `avfilter-9.dll` | 4,382,720 | Video filter pipeline (including `ddagrab` DXGI desktop grabber). | LGPL v2.1+ / GPL v2+ |
| `avformat-60.dll` | 2,456,576 | Audio/video container demuxing and muxing (MP4, MOV). | LGPL v2.1+ / GPL v2+ |
| `avutil-58.dll` | 988,672 | Core FFmpeg utilities, memory allocation, math helpers. | LGPL v2.1+ |
| `swresample-4.dll` | 125,952 | Audio resampling, channel layout mixing (WASAPI to 48kHz). | LGPL v2.1+ |
| `swscale-7.dll` | 609,280 | Video color space conversion (RGB to YUV420P) and scaling. | LGPL v2.1+ |
| `postproc-57.dll` | 85,504 | Video post-processing filter utilities. | LGPL v2.1+ / GPL v2+ |

### 1.2 Codec & Audio DSP Libraries
| Library Name | Size (Bytes) | Role & Responsibility in ScreenRec | Primary Upstream License |
| :--- | :--- | :--- | :--- |
| `libx264-164.dll` | 1,880,868 | High-efficiency software H.264 video encoder (CPU fallback). | GNU GPL v2+ |
| `libopenh264.dll` | 978,520 | Cisco OpenH264 video codec (dynamically fetched from Cisco binary CDN to avoid MPEG-LA patent fees). | Simplified BSD 2-Clause |
| `libopus-0.dll` | 3,536,896 | IETF Opus audio codec for dictation streaming (16kHz mono). | BSD 3-Clause |
| `librnnoise-0.dll`| 4,034,082 | Recurrent Neural Network (RNN) based speech noise reduction. | BSD 3-Clause (Xiph.Org) |
| `webrtc-audio-processing-2-1.dll` | 694,784 | WebRTC AudioProcessing Module (AEC, AGC, noise suppression). | BSD 3-Clause (Google) |

### 1.3 Machine Learning & Computer Vision
| Library Name | Size (Bytes) | Role & Responsibility in ScreenRec | Primary Upstream License |
| :--- | :--- | :--- | :--- |
| `onnxruntime.dll` | 14,682,160 | Microsoft ONNX Runtime cross-platform inference engine. | MIT License |
| `DirectML.dll` | 18,527,776 | Microsoft DirectML hardware-accelerated DirectX 12 ML engine. | MIT License |
| `MediaPipe_Selfie_Segmentation_float32.onnx` | 447,658 | Google MediaPipe selfie segmentation ONNX neural network model for real-time human silhouette extraction. | Apache 2.0 |

### 1.4 Qt 6 Application Framework (Qt Quick / QML)
ScreenRec relies extensively on Qt 6 shared libraries:

| Library Name | Size (Bytes) | Role & Responsibility |
| :--- | :--- | :--- |
| `Qt6Core.dll` | 5,793,424 | Base event loop, signals/slots, threading, string manipulation. |
| `Qt6Gui.dll` | 8,071,824 | Windowing, 2D graphics, font rasterization, high-DPI scaling. |
| `Qt6Widgets.dll` | 6,026,384 | Traditional Win32 dialogs and system tray icon support. |
| `Qt6Qml.dll` | 4,625,040 | QML JavaScript engine and meta-object type registration. |
| `Qt6Quick.dll` | 5,192,336 | Declarative hardware-accelerated UI scene graph renderer. |
| `Qt6QuickControls2.dll` | 85,136 | Desktop style controls (buttons, sliders, popups, menus). |
| `Qt6Svg.dll` | 364,688 | SVG vector graphics rendering for interface icons. |
| `Qt6Network.dll` | 1,373,328 | HTTP/HTTPS requests, WebSocket connections, network proxy. |
| `Qt6Sql.dll` | 279,696 | Database abstraction layer for local SQLite storage. |
| `Qt6WebEngineCore.dll` | 141,961,616 | Embedded Chromium browser engine for video cloud previews. |
| `Qt6WebEngineQuick.dll`| 517,520 | QML integration for WebEngine viewports. |
| `Qt6WebSockets.dll` | 200,336 | Real-time WebSocket transport (used for speech dictation). |
| `Qt6Multimedia.dll` | 767,632 | Audio and camera hardware device enumeration. |

### 1.5 Telemetry, Crash Reporting & System Runtimes
| Library / Executable | Size (Bytes) | Role & Responsibility |
| :--- | :--- | :--- |
| `sentry.dll` | 511,488 | Sentry Native SDK client for automated crash and error reporting. |
| `crashpad_handler.exe` | 998,720 | Google Crashpad out-of-process minidump crash handler. |
| `crashpad_wer.dll` | 37,376 | Windows Error Reporting (WER) Crashpad integration module. |
| `vcruntime140.dll` / `_1.dll` | ~125,000 | Microsoft Visual C++ 2015-2022 CRT runtimes. |
| `libstdc++-6.dll` | 2,264,558 | GNU GCC Standard C++ Runtime (MinGW build for FFmpeg/x264). |
| `libgcc_s_seh-1.dll` | 117,427 | GCC Structured Exception Handling helper. |
| `libwinpthread-1.dll` | 55,808 | POSIX Threads (pthreads) emulation wrapper for Windows. |

---

## 2. Licensing Analysis & Implications for an Independent Alternative

1. **GPL Licensing in ScreenRec:**
   - ScreenRec links dynamically against `libx264-164.dll` (which is licensed strictly under GNU GPL v2+). Under standard GPL interpretation, distributing a proprietary closed-source application dynamically linked with a GPL-compiled `libx264` triggers copyleft distribution obligations.
   - Cisco's OpenH264 (`libopenh264.dll`) was introduced specifically by Cisco to allow commercial products to avoid MPEG-LA AVC royalties by downloading the pre-compiled binary from Cisco's CDN. ScreenRec fetches this via its Fervor update mechanism.
2. **Opportunities for Architectural Simplification in an Independent Alternative:**
   - **Eliminate Heavy Chromium Embedding:** `Qt6WebEngineCore.dll` accounts for **142 MB** (over 65% of the total installer size!). An independent screen recording tool does not need an entire embedded Chromium engine simply to preview recorded videos; native OS media player widgets or lightweight GPU video sinks (e.g. `QMediaPlayer` or native DirectShow/MediaFoundation) eliminate 140+ MB of bloat.
   - **Leverage Native Windows APIs:** Modern Windows 10/11 platforms provide the **Windows Graphics Capture (WGC)** API (`Windows.Graphics.Capture`) and **Windows Media Foundation (WMF)** hardware encoders natively in the operating system (`mfplat.dll`, `mfreadwrite.dll`). Utilizing native Windows APIs removes external FFmpeg DLL dependencies or allows bundling a minimal LGPL-compliant FFmpeg build.
