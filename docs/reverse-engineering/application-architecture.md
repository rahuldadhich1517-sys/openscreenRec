# ScreenRec Application Architecture

## 1. Executable & Runtime Environment

### 1.1 Binary Characteristics
ScreenRec is compiled as a 64-bit Windows GUI PE application targeting modern Windows desktop systems (Windows 10 / 11 64-bit).

| Metric | Detail | Evidence |
| :--- | :--- | :--- |
| **Executable Name** | `screenrec.exe` | Binary on disk (`17,296,640` bytes) |
| **Machine Type** | AMD64 (x86-64 / `0x8664`) | PE COFF Header: `Machine: 0x8664` |
| **PE Subsystem** | Windows GUI (`0x0002`) | Optional Header Subsystem: `IMAGE_SUBSYSTEM_WINDOWS_GUI` |
| **PE Magic** | PE32+ (`0x020B`) | Optional Header Magic: `0x20B` |
| **Sections Count** | 7 sections | `.text`, `.rdata`, `.data`, `.pdata`, `_RDATA`, `.rsrc`, `.reloc` |
| **Compiler / Linker** | Microsoft Visual C++ (MSVC) | Runtime dependencies: `vcruntime140.dll`, `vcruntime140_1.dll`, `vccorlib140.dll` |
| **Secondary Runtime** | MinGW GCC C++ Runtime | Shipped DLLs: `libstdc++-6.dll`, `libgcc_s_seh-1.dll`, `libwinpthread-1.dll` (used by FFmpeg, libx264, rnnoise) |
| **Target Windows NT** | NT 10.0 (`NTDDI: 0xA00000C`) | Log signature: `Secure Channel (NTDDI: 0xA00000C)` |

### 1.2 Auxiliary Executables
- `vcodectest.exe` (`38,280` bytes): Standalone hardware codec diagnostic probe. Executed on startup to benchmark and validate hardware H.264 Media Foundation encoders (`h264_mf`) against CPU software encoders (`libopenh264`, `libx264`).
- `crashpad_handler.exe` (`998,720` bytes): Out-of-process crash reporting daemon from Google Crashpad, integrated with Sentry Native SDK (`sentry.dll`, `crashpad_wer.dll`).
- `QtWebEngineProcess.exe` (`681,352` bytes): Chromium multi-process rendering helper spawned by `Qt6WebEngineCore.dll` for embedded web views and cloud media playback.
- `uninstall.exe` (`212,088` bytes): InnoSetup based uninstaller (`unins000.dat`).

---

## 2. Technology Stack & Frameworks

ScreenRec utilizes a hybrid architecture composed of a C++ core backend, a Qt Quick / QML desktop user interface, and an embedded Chromium rendering engine for web interaction:

```mermaid
flowchart TD
    subgraph UI_Layer ["Presentation Layer (Qt Quick / QML & WebEngine)"]
        FlyingMenu["Floating Edge Bubble<br/>(FlyingMenuDialog.qml)"]
        RegionSelect["Screen Region Selector<br/>(RegionSelect / ScreenDialog)"]
        EditorUI["Screenshot & Annotation UI<br/>(EditorDialog / NoteEditorItem.qml)"]
        GalleryUI["Media Gallery & History<br/>(Gallery / GalleryListModel)"]
        WebEngine["Embedded Web Viewer<br/>(QtWebEngineCore / Video.js)"]
    end

    subgraph ViewModel_Bridge ["C++ / QML Bridge (ViewModels & Singletons)"]
        AppController["AppController<br/>[AC] (Central Orchestrator)"]
        SettingsManager["SettingsManager<br/>(Registry HKCU Sync)"]
        DimensionsBase["DimensionsBase<br/>[DimB] (Multi-DPI Display Geometry)"]
        UIController["UIController<br/>[UIC] (Window & Dialog State)"]
        WebCamVM["WebCam ViewModel<br/>(Webcam preview & overlay)"]
    end

    subgraph Media_Core ["Media Ingestion & Processing Core"]
        DDAGrab["FFmpeg ddagrab<br/>(DXGI Desktop Duplication API)"]
        WASAPIMic["WASAPI eCapture<br/>(Microphone Audio)"]
        WASAPISys["WASAPI Loopback<br/>(System Sounds / Speakers)"]
        AudioDSP["Audio Processing<br/>(RNNoise + WebRTC APM)"]
        AI_Vision["AI Background Blur<br/>(ONNX Runtime + DirectML)"]
        FFmpegMUX["ffmpegEncode Muxer<br/>[MUX] (MP4 Container)"]
    end

    subgraph Storage_Cloud ["Persistence & Network Services"]
        SQLiteStore["Local SQLite DB<br/>(screenrec.sqlite)"]
        LocalRecords["Local MP4 / GIF Store<br/>(Records/ Directory)"]
        UploadQueue["UploadQueue<br/>[UP] (Chunked Cloud Uploader)"]
        FvUpdater["Fervor / Sparkle Updater<br/>[FW] (Appcast XML)"]
        SentrySDK["Sentry / Crashpad<br/>(Crash & Telemetry)"]
    end

    UI_Layer <--> ViewModel_Bridge
    ViewModel_Bridge <--> Media_Core
    ViewModel_Bridge <--> Storage_Cloud
    Media_Core --> LocalRecords
    LocalRecords --> UploadQueue
    UploadQueue --> SQLiteStore
```

---

## 3. UI Architecture & ViewModels

The user interface is entirely decoupled from the media recording engine using Qt 6's meta-object system and QML declarative bindings.

### 3.1 Registered QML Types and Singletons
During application initialization in `screenrec.exe`, the following C++ types are registered with the QML engine:

| Type Name | Registration Signature | Purpose / Responsibility |
| :--- | :--- | :--- |
| `SettingsManager` | `qmlRegisterSingletonInstance<SettingsManager>` | Central configuration singleton. Synchronizes reactive settings between QML UI and Windows Registry (`HKCU\Software\StreamingVideoProvider\screenrec`). |
| `AppController` | `qmlRegisterType<AppController>` | Global application lifecycle coordinator (`[AC]`). Manages system audio device watchers, hotkey restoration, task scheduling, and background thread pools. |
| `DimensionsBase` | `qmlRegisterType<DimensionsBase>` | Display geometry and DPI manager (`[DimB]`). Enumerates connected monitors, reads logical/physical DPI, handles virtual desktop coordinates, and multi-monitor scaling. |
| `UIController` | Internal C++ Coordinator (`[UIC]`) | Controls visibility, modals, notification tooltips, and region select window stacks. |
| `Flying` | `qmlRegisterType<Flying>` | Backing ViewModel for `FlyingMenuDialog.qml`. Governs the floating sidebar bubble docked to the desktop edge. |
| `Editor` | `qmlRegisterType<Editor>` | Image annotation ViewModel for screenshots. Controls arrows, rectangles, blur brushes, note text items, and undo/redo stacks. |
| `Video` | `qmlRegisterType<Video>` | Manages video recording UI state, recording elapsed timer, paused state, and recording control strip. |
| `WebCam` | `qmlRegisterType<WebCam>` | Webcam preview controller. Manages camera selection, framing size, corner placement (e.g. bottom-right), and virtual background parameters. |
| `Gallery` | `qmlRegisterUncreatableType<Gallery>` | Local recorded files browsing view. Manages thumbnail feeds, file dates, sizes, and cloud link generation. |
| `GalleryListModel`| `qmlRegisterUncreatableType<GalleryListModel>` | Qt Model backing the Gallery view for smooth scrolling and asynchronous image loading. |

### 3.2 Floating Edge Bubble (`FlyingMenuDialog`)
Instead of relying solely on a conventional system tray icon, ScreenRec defaults to a persistent on-screen floating bubble (`FlyingMenuDialog`):
- **Default Position:** Docked to the edge of the primary display (`\\\\.\\DISPLAY1`), default coordinates `QPoint(1566, 410)`.
- **Dimensions:** Compact idle footprint (`28 x 153` pixels).
- **Behavior:** Pinned on top (`bubble_pin: true`), auto-docking to the nearest screen edge, expandable on hover to expose three primary actions:
  1. Record Screen Video (Video camera icon)
  2. Capture Screenshot (Camera icon)
  3. Media Gallery & Settings (Images / Cog icon)

### 3.3 Embedded Web Player (QtWebEngine)
ScreenRec bundles `Qt6WebEngineCore.dll` (a 141 MB Chromium binary) accompanied by `assets/js/video.min.js` and `assets/css/video-js.min.css`. When users preview their cloud recordings, ScreenRec mounts an embedded WebEngine view with Video.js rather than spawning an external web browser.

---

## 4. Multi-Threading & Process Model

The application isolates intensive multimedia operations across dedicated worker threads:

```mermaid
sequenceDiagram
    autonumber
    participant Main as Main Thread (Qt Event Loop / QML)
    participant AC as AppController [AC]
    participant VTest as vcodectest.exe (Subprocess)
    participant MUX as ffmpegEncode Worker Thread [MUX]
    participant DAH as Dictation Thread [DAH]
    participant UQ as UploadQueue Thread [UP]

    Main->>AC: Initialize components & read Registry
    AC->>VTest: Spawn vcodectest.exe (Benchmark Encoders)
    VTest-->>AC: Return JSON/CSV supported encoder list
    AC->>Main: Restore global hotkeys (Alt+S, Alt+Q, Alt+D)
    
    Note over Main: User presses Alt+S
    Main->>AC: showScreenDialogs(Common::VIDERECORDING)
    Main->>Main: RegionSelect displays crosshair & captures selection
    Main->>MUX: Start ffmpegEncode(ddagrab filter, WASAPI audio, h264_mf)
    
    loop Capture & Mux Loop
        MUX->>MUX: Ingest DXGI frame via ddagrab
        MUX->>MUX: Ingest WASAPI audio (Mic + System loopback)
        MUX->>MUX: Run WebRTC APM & RNNoise filter
        MUX->>MUX: Hardware encode H.264 & mux into MP4
    end

    Note over Main: User presses Stop Recording
    Main->>MUX: Stop & finalize MP4 container
    MUX->>MUX: Generate .mp4.jpg thumbnail & .mp4.gif preview
    MUX-->>AC: Recording finalized (file registered in screenrec.sqlite)
    AC->>UQ: Enqueue segments to UploadQueue (if cloud sync enabled)
```

1. **Main UI Thread:** Owns the Qt event loop, QML scene graph, user input handling, and floating menu rendering.
2. **Video Capture & Encoding Thread (`ffmpegEncode`):** Encapsulates the FFmpeg pipeline. Consumes frames from the Desktop Duplication API, handles format conversion (YUV420P), and feeds the hardware Media Foundation encoder without stalling the UI.
3. **Audio Capture Threads (`wasapiAudioCapture`):** Two independent threads running WASAPI capture clients:
   - Microphone capture client in `eCapture` mode.
   - System audio capture client in `eRender` (WASAPI Loopback) mode.
4. **Dictation Audio Worker (`DictationAudioHandler`):** Dedicated worker running an Opus encoder (16kHz mono, 32 kbps constrained VBR) connected via WebSocket to `screenrec.com/ws/` for real-time speech-to-text.
5. **Background Cloud Uploader (`UploadQueue`):** Manages asynchronous chunked HTTP uploads of recordings and previews to StreamingVideoProvider cloud servers without blocking local disk saves.
