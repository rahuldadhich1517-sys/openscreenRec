# ScreenRec Feature Inventory & Capabilities

## 1. Feature Matrix Overview

ScreenRec bundles desktop recording, static screenshots, audio signal processing, AI computer vision, speech dictation, and cloud synchronization into a single client package:

| Feature Area | Key Functionality | Primary Tech / Backing Engine | Evidence in Codebase / Logs |
| :--- | :--- | :--- | :--- |
| **Region Video Recording** | User-defined rectangular screen capture | FFmpeg `ddagrab` (DXGI) with `gdigrab` fallback | `ddagrab=video_size=%s:offset_x=%d:offset_y=%d...` |
| **Fullscreen Recording** | Full desktop display capture | FFmpeg `ddagrab` + `DimensionsBase` monitor bounds | Log: `[DimB] Size Width: 1600 Height: 900` |
| **Screenshot Capture** | Instant screen region snap to clipboard | Qt `QScreen::grabWindow` + `ScreenshotImageProvider` | `screenshot is copied to your clipboard` |
| **Image Annotation** | Drawing arrows, rectangles, blur, text | Qt Quick `Editor` ViewModel + `NoteEditorItem.qml` | Registry: `annotation_tool: "NoteEditorItem.qml"` |
| **Microphone Capture** | Real-time speech input | WASAPI `eCapture` with native gain control | Log: `[MUX]: Microphone backend: WASAPI (eCapture)` |
| **System Audio Capture**| Speaker / internal computer audio | WASAPI Loopback (`@default`, `@render_comms`) | Log: `[AC]: updateSysAudioList` (`@default` token) |
| **Audio Preprocessing** | Echo cancellation & AI noise reduction | WebRTC APM + RNNoise (`librnnoise-0.dll`) | Log: `AudioProcessingBuilder`, `rnnoise_process_frame` |
| **Webcam Overlay** | Picture-in-picture webcam stream | DirectShow / Media Foundation | Log: `cameraDevice: ... Integrated Webcam` |
| **AI Background Blur** | Real-time selfie segmentation | ONNX Runtime + DirectML (`MediaPipe_Selfie...onnx`) | `PersonSegmentation::BackgroundMode`, `MODE_BLUR` |
| **Speech Dictation** | Voice-to-text transcription | Opus audio streaming (`DAH`) -> Cloud WS | Log: `[DAH]: Opus encoder: 32 kbps constrained VBR` |
| **Floating Bubble UI** | Quick-access edge docked widget | Qt Quick `FlyingMenuDialog` | Log: `FlyingMenuDialog loaded position: (1566, 410)` |
| **Media Gallery** | Local history, preview & sharing | SQLite 3 + Qt Quick `GalleryListModel` | DB: `screenrec.sqlite` (`files` & `segments` tables) |
| **Cloud Auto-Upload** | Chunked background streaming sync | HTTP/REST chunked upload (`UploadQueue`) | Registry: `auto_upload: false`, DB: `segments` table |
| **App Auto-Updates** | Silent / background update checks | Fervor / Sparkle (`[FW]`) + Appcast RSS XML | Log: `https://screenrec.com/download/check/Appcast.xml` |
| **Crash Diagnostics** | Automated exception telemetry | Sentry Native (`sentry.dll`) + Google Crashpad | DSN: `https://d4ad0b68f5f5425ebf1a6e2f0a31638c@...` |

---

## 2. In-Depth Feature Breakdown

### 2.1 Video Screen Recording
- **Trigger:** Global hotkey `Alt+S` or clicking the Video icon on the floating menu.
- **Region Selection:** Translucent overlay (`RegionSelect`) spans across the target display. The cursor morphs to `cross_cursor.png`. Dragging creates an active bounding box; clicking records the entire screen.
- **Recording Controls:** Displays elapsed time, pause/resume button (`Alt+Q`), microphone mute toggle, webcam toggle, and stop button.
- **Unregistered Quota Limitation:** For unauthenticated users, ScreenRec hardcodes a 5-minute recording cap:
  - Log signature: `[UIC]: setRecordingLimit 5`
  - In an independent open-source alternative, this artificial limitation will be entirely absent (unlimited local recording).

### 2.2 Screenshot & Annotation System
- **Trigger:** Camera icon on the floating menu or sub-mode of `Alt+S`.
- **Capture Technique:** Captures desktop pixels using `QScreen::grabWindow(WId, x, y, w, h)`.
- **Instant Clipboard:** Copies the resulting PNG image immediately to the Windows system clipboard (`CF_DIB` / `CF_BITMAP`), accompanied by a system notification tooltip:
  `"Your screenshot is copied to your clipboard. Press CTRL+V to paste it."`
- **Annotation Editor (`EditorDialog`):**
  - Allows drawing arrows, boxes, text notes, highlighting, and blur filters.
  - Backed by `EditorViewModel` with `Ctrl+Z` (Undo), `Ctrl+Y` / `Ctrl+Shift+Z` (Redo).

### 2.3 Audio Ingestion & Dual-Stream Mixing
ScreenRec captures two independent audio sources simultaneously:
1. **Microphone Channel:**
   - Ingested via native WASAPI `eCapture` client.
   - Negotiates native device sample rates (typically 44.1kHz or 48kHz).
   - Audio preprocessing pipeline applies WebRTC Acoustic Echo Cancellation (AEC) and Automatic Gain Control (AGC), combined with RNNoise neural network noise suppression when `mic_noise_reduction` is enabled.
2. **System Audio Channel (Loopback):**
   - Ingested via WASAPI Loopback on the default rendering endpoint (`@default`).
   - Automatically tracks Windows default playback device migrations via a device watcher thread.
3. **Muxing:**
   - Resampled via FFmpeg `swresample` (`swresample-4.dll`) into 48kHz stereo AAC (or Opus) audio streams muxed into the output MP4 container.

### 2.4 Webcam Capture & AI Selfie Segmentation
- **Overlay Window:** Embeds an adjustable circular or rectangular webcam overlay into the corner of the recording area.
- **AI Virtual Background:**
  - Bundles Google MediaPipe's Selfie Segmentation neural network: `MediaPipe_Selfie_Segmentation_float32.onnx` (`447,658` bytes).
  - Evaluated at runtime using Microsoft's DirectML engine (`DirectML.dll`) for hardware-accelerated GPU inference on Intel, AMD, and NVIDIA GPUs, with automatic fallback to CPU.
  - Generates an alpha mask isolating the user's silhouette to apply Gaussian background blur (`camera_blur_radius: 15`) or virtual background replacement (`PersonSegmentation::BackgroundMode`).

### 2.5 Real-Time Dictation (Speech-to-Text)
- **Trigger:** Global hotkey `Alt+D`.
- **Operation:**
  - `DictationAudioHandler` (`DAH`) opens the default microphone in 16kHz mono.
  - Compresses speech using `libopus-0.dll` at `32 kbps constrained VBR`, `WIDEBAND`, complexity `9`.
  - Streams Opus packets over WebSocket (`wss://screenrec.com/ws/`) to transcribe audio into text in real time.

### 2.6 Persistence & History Gallery
- **Local Media Storage:**
  - Saves completed recordings to `AppData\Local\StreamingVideoProvider\screenrec\Records/` or a user-specified `save_path` (e.g. `C:\Users\Dell\Desktop`).
  - Filename pattern: `%d.%m.%Y_%H.%M.%S_REC.mp4`.
  - Automatically generates a companion still image (`.mp4.jpg`) and animated preview (`.mp4.gif`).
- **SQLite Catalog (`screenrec.sqlite`):**
  - Logs file metadata, size, duration, creation timestamp, and finalize status.
  - Tracks chunked cloud upload progress in the `segments` table.
