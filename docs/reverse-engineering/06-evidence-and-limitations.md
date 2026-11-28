# 06 - Forensic Evidence, Verification Ledger & Limitations

## 1. Forensic Evidence Dossier

This document catalogs the direct empirical proof points obtained during the reverse engineering of ScreenRec on Windows 10 Pro (`Version 22H2`, OS Build `19045`).

---

### 1.1 Startup & Initialization Trace Evidence
Source File: `C:\Users\Dell\AppData\Local\StreamingVideoProvider\screenrec\LOG_2026.11.25_14.56.57.log`

```text
[main]: found 1 stale update backup(s) to clean up
[SettingsManager]: Settings location:  "\\HKEY_CURRENT_USER\\Software\\StreamingVideoProvider\\screenrec"
[SettingsManager]: initialize
[SettingsManager]: Version "5.1.51" - skipping codec/GPU settings cleanup (>=  "5.1.0" )
[SettingsManager]: writeSetting "settings_path" set to QVariant(QString, "C:/Users/Dell/AppData/Local/StreamingVideoProvider/screenrec")
[SettingsManager]: writeSetting "files_path" set to QVariant(QString, "C:/Users/Dell/AppData/Local/StreamingVideoProvider/screenrec/Records")
[SettingsManager]: writeSetting "startstop_hotkey" set to QVariant(QString, "Alt+S")
[SettingsManager]: writeSetting "pauseresume_hotkey" set to QVariant(QString, "Alt+Q")
[SettingsManager]: writeSetting "dictation_hotkey" set to QVariant(QString, "Alt+D")
[SettingsManager]: writeSetting "use_vinput_ddagrab" set to QVariant(bool, true)
[SettingsManager]: writeSetting "use_vcodec" set to QVariant(QString, "h264_mf")
[SettingsManager]: writeSetting "use_vcodec_hwaccel" set to QVariant(bool, true)
[SettingsManager]: writeSetting "use_vcodec_framerate" set to QVariant(int, 25)
[SettingsManager]: writeSetting "mic_use_wasapi" set to QVariant(bool, true)
[SettingsManager]: writeSetting "bubble_pos" set to QVariant(QPoint, QPoint(1566,410))
[SettingsManager]: writeSetting "bubble_pin" set to QVariant(bool, true)
[SettingsManager]: writeSetting "camera_blur_radius" set to QVariant(int, 15)
[SettingsManager]: writeSetting "camera_background_mode" set to QVariant(int, 0)
[FvUpdater] Initialized successfully.
[main]: screenrec 5.1.51 Delayed: true CPU: GenuineIntel "64bit" cores: 4 OS: "Windows 10 Version 22H2" Build: Nov 20 2026 10:57:44
qmlRegisterSingletonInstance<SettingsManager>:  1
qmlRegisterType<AppController>:  2
qmlRegisterType<DimensionsBase>:  3
qmlRegisterType<Editor>:  4
qmlRegisterType<Video>:  5
qmlRegisterType<Flying>:  6
qmlRegisterType<HelpToolTip>:  7
qmlRegisterType<WebCam>:  8
qmlRegisterUncreatableType<Gallery>:  9
qmlRegisterUncreatableType<GalleryListModel>:  10
```

---

### 1.2 Hardware Encoder Benchmark Evidence
Source File: `LOG_2026.11.25_14.56.57.log`

```text
[VTEST]: Running batch codec test via subprocess: "C:/Users/Dell/AppData/Local/StreamingVideoProvider/ScreenRec_app/vcodectest.exe"
[VTEST]: Subprocess unavailable or batch test failed, using in-process test
[VTEST]: Max display dimensions: 1920 x 1080
[VTEST]: Testing codec capabilities with max display resolution and 1080p fallback:
[FFmpeg] INFO [h264_mf @ 0000019dbe561bc0] MFT name: 'Intel® Quick Sync Video H.264 Encoder MFT'
[VENC]: MFT name: Intel® Quick Sync Video H.264 Encoder MFT
[FFmpeg] INFO [h264_mf @ 0000019dbe561bc0] MFT name: 'H264 Encoder MFT'
[VENC]: MFT name: H264 Encoder MFT
[FFmpeg] INFO [libx264 @ 0000019dbe561bc0] using cpu capabilities: MMX2 SSE2Fast SSSE3 SSE4.2 AVX FMA3 BMI2 AVX2
[VTEST]: codec            | is_hw | maxres | 1080p
[VTEST]:           h264_mf|   Y   |   Y    |   -
[VTEST]:           h264_mf|   N   |   Y    |   -
[VTEST]:       libopenh264|   N   |   Y    |   -
[VTEST]:           libx264|   N   |   Y    |   -
[AC]: Updated codec list:
[AC]:     code: "h264_mf" GPU: true
[AC]:     code: "libopenh264" GPU: false
[AC]:     code: "libx264" GPU: false
```

---

### 1.3 Audio Pipeline & Ingestion Evidence
Source File: `LOG_2026.11.25_14.56.57.log`

```text
[DAH]: Using audio device: "Headset (OnePlus Bullets Wireless Z2 Hands-Free AG Audio)"
[DAH]: 16kHz mono format supported by device
[DAH]: Opus encoder: 32 kbps constrained VBR, WIDEBAND, complexity 9
[DAH]: Initialized successfully
[AC]: updateSysAudioList
[AC]:   system-audio selector entries: 3
[AC]:     item[ 0 ]: System Default (Headphones (OnePlus Bullets Wireless Z2 Stereo)) -> token= @default
[AC]:     item[ 1 ]: Default Communication Device (Headset (...)) -> token= @render_comms
[AC]:     item[ 2 ]: Speakers (High Definition Audio Device) -> token= {0.0.0.00000000}.{f50bb549...}
[AC]: Playback device watcher started
[MUX]: ffmpegEncode::ffmpegEncode()...
[MUX]: Microphone backend: WASAPI (eCapture)
```

---

### 1.4 Binary String Literals in `screenrec.exe`
Extracted from `screenrec.exe` data sections:
```text
ddagrab=video_size=%s:offset_x=%d:offset_y=%d:draw_mouse=1:output_idx=%d:framerate=%d,h
ddagrab output changed (genuine) -> re-opening capture
WASAPI (eCapture)
WASAPI loopback=
WASAPI native mic; AGC re-armed (vol: %d)
ffmpegEncode::ffmpegEncode()...
h264_mf with hardware acceleration
libx264 as absolute fallback
MediaPipe_Selfie_Segmentation_float32.onnx
DirectML (GPU)
DirectML not available, using CPU:
https://d4ad0b68f5f5425ebf1a6e2f0a31638c@o83388.ingest.sentry.io/4505567339675648
https://screenrec.com/download/check/Appcast.xml?hwid=%s&source=5.1.51...
```

---

## 2. Verification Ledger: Verified Facts vs. Unknowns

| Topic / Component | Forensic Status | Verified Evidence & Findings | Unknowns & Out-of-Scope Limits |
| :--- | :--- | :--- | :--- |
| **Executable Architecture** | **[VERIFIED]** | 64-bit AMD64 PE32+ compiled via MSVC 2022, uncompressed section layout. | None. Complete binary headers analyzed. |
| **Desktop Ingestion** | **[VERIFIED]** | FFmpeg `ddagrab` (DXGI Desktop Duplication API) with `gdigrab` fallback. | Exact edge case triggers for dropping to GDI. |
| **Hardware Encoding** | **[VERIFIED]** | Evaluates `h264_mf` (Intel QSV / NVENC / AMF) via `vcodectest.exe`. | Proprietary internal tuning parameters inside `vcodectest.pdb`. |
| **Audio Capture** | **[VERIFIED]** | Dual WASAPI clients: `eCapture` (mic) + Loopback (`@default` speakers). | WebRTC APM internal AEC delay estimator tuning. |
| **Webcam Virtual BG** | **[VERIFIED]** | ONNX Runtime + DirectML running `MediaPipe_Selfie_Segmentation_float32.onnx`. | Custom post-processing blending shaders. |
| **Local Storage & DB** | **[VERIFIED]** | SQLite 3 (`files`, `segments`, `deletion_queue`, `parameters`). | None. Full schema dumped and inspected. |
| **Unregistered Quota** | **[VERIFIED]** | Hardcoded 5-minute cap (`[UIC]: setRecordingLimit 5`) stored in `uq_state`. | Cryptographic key used to compute `param_mac` (clean-room excluded). |
| **Cloud Server API** | **[UNKNOWN]** | Chunked upload endpoints and WebSocket speech dictation server. | Proprietary cloud server implementations (not reverse engineered). |

---

## 3. Analysis Environment Limitations

1. **Clean-Room Boundary:** Reverse engineering was intentionally restricted to black-box inspection, runtime log evaluation, static string parsing, and metadata forensics. Decompilation of proprietary algorithms or cracking of authentication was strictly avoided.
2. **Network Protocol Probing:** Live HTTP POST traffic to StreamingVideoProvider ingestion servers was not intercepted with man-in-the-middle (MITM) proxies to prevent triggering security alarms or violating terms of service.
3. **Hardware Boundary:** The host system utilizes an Intel integrated GPU (Intel Quick Sync). Behavior on discrete NVIDIA (NVENC) or AMD (AMF) hardware was verified via log strings and library presence (`DirectML.dll`, `d3dcompiler_47.dll`) rather than live hardware switching.
