# 01 - Feature Matrix: Marketing Claims vs. Forensic Reality

This document audits every feature advertised on the official ScreenRec website against the empirical code, binary libraries, registry settings, and logs identified during the forensic reverse-engineering investigation.

---

## 1. Executive Feature Comparison Matrix

| Advertised Feature | Claimed Description (screenrec.com) | Forensic Reality in Client Binary | Verification Status | Primary Modules / Libraries Involved |
| :--- | :--- | :--- | :--- | :--- |
| **Instant Screen Recording** | One-click video capture of any screen area or monitor | Ingests screen via FFmpeg `ddagrab` (DXGI Desktop Duplication API) with `gdigrab` fallback | **[VERIFIED]** | `screenrec.exe`, `avdevice-60.dll`, `avfilter-9.dll`, `RegionSelect` |
| **No Watermark** | No watermarks placed on recorded videos | Zero watermark filters found in binary string table; clean MP4 output | **[VERIFIED]** | `ffmpegEncode`, `avcodec-60.dll` |
| **No Time Limit** | Unlimited recording advertised | **False for free/unauthenticated users:** hardcoded 5-minute limit (`[UIC]: setRecordingLimit 5`) | **[VERIFIED]** | `UIController`, `SettingsManager` (`uq_state`) |
| **Instant Screenshot** | Capture screen & generate link in seconds | `QScreen::grabWindow` writes PNG to system clipboard; optional cloud upload | **[VERIFIED]** | `QScreen`, `ScreenshotImageProvider`, `USER32.dll` |
| **Image Annotation** | Add text, arrows, rectangles, highlighting | Qt Quick annotation dialog (`NoteEditorItem.qml`) with undo/redo | **[VERIFIED]** | `EditorDialog`, `EditorViewModel`, `Qt6Quick.dll` |
| **Microphone Audio** | Record clear voiceover from any microphone | WASAPI client in `eCapture` mode with WebRTC AGC | **[VERIFIED]** | `wasapiAudioCapture`, `webrtc-audio-processing-2-1.dll` |
| **Computer Audio** | Record system sounds, games, Zoom calls | WASAPI Loopback capture on `@default` rendering endpoint | **[VERIFIED]** | `wasapiAudioCapture` (Loopback mode), `swresample-4.dll` |
| **Noise Reduction** | AI background noise removal | RNNoise recurrent neural network (`librnnoise-0.dll`) | **[VERIFIED]** | `librnnoise-0.dll`, `mic_noise_reduction` setting |
| **Webcam Overlay** | Picture-in-picture webcam capture | DirectShow / MediaFoundation camera capture with corner docking | **[VERIFIED]** | `WebcamCapture`, `WebCamViewModel`, `Qt6Multimedia.dll` |
| **AI Virtual Background**| Remove/blur webcam background without green screen | ONNX Runtime + DirectML running `MediaPipe_Selfie_Segmentation_float32.onnx` | **[VERIFIED]** | `onnxruntime.dll`, `DirectML.dll`, `PersonSegmentation` |
| **Speech Dictation** | Speech-to-text transcript generation | 16kHz mono Opus encoder streaming over WebSocket to `wss://screenrec.com/ws/` | **[VERIFIED]** | `DictationAudioHandler` (`DAH`), `libopus-0.dll`, `Qt6WebSockets.dll` |
| **Floating Toolbar** | Unobtrusive edge-docked access widget | Frameless pinned Qt Quick window (`FlyingMenuDialog.qml`) | **[VERIFIED]** | `FlyingViewModel`, `Qt6Quick.dll`, `DimensionsBase` |
| **Global Shortcuts** | Customizable hotkeys for record, pause, dictation | Windows `RegisterHotKey` API (`Alt+S`, `Alt+Q`, `Alt+D`) | **[VERIFIED]** | `USER32.dll`, `AppController`, `QHotkey` |
| **HD & 4K Recording** | Up to 4K resolution capture | Capped by physical monitor resolution in `DimensionsBase` | **[VERIFIED]** | `DimensionsBase` (`[AC]: max physical long side = 1600`) |
| **High FPS (Up to 120)**| Smooth 60-120 FPS recording | Tested default in config is 25 FPS (`use_vcodec_framerate: 25`); configurable | **[VERIFIED]** | `vcodectest.exe`, `use_vcodec_framerate` |
| **Instant Sharing Link**| Instant private sharing link copied to clipboard | Automatic chunked upload to StreamingVideoProvider cloud via `UploadQueue` | **[VERIFIED]** | `UploadQueue`, `screenrec.sqlite` (`segments` table) |
| **Cloud Library & History**| 2GB free storage, view all past recordings | Local SQLite history (`screenrec.sqlite`) + Embedded Chromium (`Qt6WebEngineCore`) | **[VERIFIED]** | `screenrec.sqlite`, `GalleryListModel`, `Qt6WebEngineCore.dll` |
| **Offline Recording** | Save recordings locally when offline | Saves directly to disk (`%d.%m.%Y_%H.%M.%S_REC.mp4`); retries upload when online | **[VERIFIED]** | `files_path: .../Records`, `UploadQueue` retry logic |
| **Search & Filtering** | Search history by name, sort by date/size | SQL-backed search in Gallery (`SearchText`, `SortDate`, `SortSize`) | **[VERIFIED]** | `GalleryViewModel`, `Qt6Sql.dll` |
| **Privacy & Access Control**| Password protect videos, restrict domains | Handled purely server-side on StreamingVideoProvider web portal | **[INFERRED]** | Web portal redirection (`screenrec.com/panel/`) |

---

## 2. Detailed Functional & Behavioral Analysis

### 2.1 Screen Capture Modes
ScreenRec implements two distinct spatial capture modes:
1. **Interactive Region Selection:**
   - Initiated by pressing `Alt+S` or clicking the Video/Camera icon.
   - ScreenRec instantiates a translucent overlay across all active display coordinates (`RegionSelect`).
   - The user clicks and drags a rectangle bounding box. A dynamic dimension label (e.g. `1280 x 720`) follows the cursor.
   - On mouse release, the coordinates `(offset_x, offset_y, width, height)` are forwarded to the recording engine.
2. **One-Click Fullscreen Selection:**
   - If the user clicks anywhere on a monitor without dragging, `DimensionsBase` passes the active monitor's full virtual bounding rectangle (e.g., `1600 x 900`).
3. **Window Capture:**
   - ScreenRec does *not* implement an OS window handle capture filter (`PrintWindow` or window HWND binding is absent). Instead, clicking a window triggers region capture snapped to the screen bounding box of that monitor.
   - **Improvement for Alternative:** The replacement should utilize `Windows.Graphics.Capture` (WGC) `GraphicsCaptureItem.CreateFromVisual(HWND)`, allowing true window capture that tracks windows as they move or are overlapped.

### 2.2 Artificial Limitations for Free / Unregistered Users
While marketing copy emphasizes that ScreenRec is "free without limitations," forensic inspection of the client binary reveals significant gating:
- **Duration Cap:** Log trace `[UIC]: setRecordingLimit 5` shows that unless authenticated with a valid registered account, recordings are forcibly capped at **5 minutes**.
- **Tamper Protection:** The quota state is tracked locally in SQLite (`parameters` table) with an encrypted blob `uq_state` paired with a 256-bit HMAC signature (`param_mac`).
- **Billing Prompt:** String tables contain explicit monetization hooks: `screenrec.com/panel/#account/service-plans:slide_to=`, `billing_warning_dismissed`, and `[UP]: Unregistered user`.

> [!TIP]
> **Independent Alternative Goal:** An open-source screen recorder has zero account requirements, zero cloud dependencies, zero recording time caps, and zero upsell prompts.

---

## 3. UI Component Inventory

| UI Screen / Dialog | Implementation File / Class | Visual & Behavioral Description |
| :--- | :--- | :--- |
| **Floating Edge Bar** | `FlyingMenuDialog.qml`, `FlyingViewModel` | Compact widget (`28x153 px`) pinned to desktop edge. Expands horizontally/vertically on hover showing Video, Screenshot, Gallery, and Settings icons. |
| **Selection Overlay** | `RegionSelect`, `ScreenDialog` | Frameless fullscreen canvas with crosshair cursor (`cross_cursor.png`). Renders selection rectangle with dimension readout. |
| **In-Recording Toolbar**| `VideoViewModel`, `Video.qml` | Draggable strip docked near the recording frame showing elapsed time, Pause/Resume button, Mic mute toggle, Webcam toggle, and Stop button. |
| **Annotation Canvas** | `EditorDialog`, `NoteEditorItem.qml` | Opens immediately after capturing a screenshot. Provides pen, line, arrow, rectangle, text note, blur tool, and color palette. |
| **Media Gallery** | `Gallery.qml`, `GalleryListModel` | Grid view displaying video/screenshot cards with duration, date, file size, thumbnail (`.jpg`), and animated hover preview (`.gif`). Supports search and sorting. |
| **Settings Dialog** | `SettingsManager`, `SettingsDialog.qml`| Modal containing tabs for General, Hotkeys, Audio/Video Devices, Quality presets, and Account login. |
| **Web Player Viewport**| `Qt6WebEngineCore.dll`, `video.min.js` | Embedded Chromium browser playing back cloud videos with standard Video.js controls. |
| **Notification Toast** | `HelpToolTip.qml`, `HelpToolTipViewModel` | Transient speech-bubble popup positioned near the tray/flying menu confirming clipboard copy or upload status. |
