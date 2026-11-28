# 02 - Application Architecture & Internal Topology

## 1. System-Level Architecture Overview

ScreenRec is architectured as a multi-tier native Windows application combining low-level C++ multimedia capture workers with a hardware-accelerated declarative Qt Quick (QML) presentation layer, backed by an embedded Chromium runtime for cloud media playback:

```mermaid
graph TD
    subgraph OS_Subsystem ["Windows 10 / Win32 Operating System Subsystem"]
        D3D["Direct3D 11 / DXGI Desktop Duplication"]
        WASAPI_Core["Windows Audio Session API (WASAPI)"]
        Win32_Input["Win32 Input / RegisterHotKey (User32.dll)"]
        MF_HW["Media Foundation Hardware Encoders (Intel QSV / NVENC / AMF)"]
        DShow_Cam["DirectShow / MediaFoundation Camera Devices"]
        WinReg["Windows Registry (HKCU\\Software\\...)"]
    end

    subgraph Native_Engines ["Low-Level Media & AI Engines"]
        FFmpeg["FFmpeg 6.0 Core (avcodec, avformat, avfilter, avdevice)"]
        APM["WebRTC AudioProcessing + RNNoise Neural Network"]
        ONNX_DML["ONNX Runtime + DirectML (MediaPipe Selfie Segmentation)"]
        Opus_Dct["libopus-0.dll (Speech Dictation Compressor)"]
    end

    subgraph Cpp_Core ["C++ Core Controllers & ViewModels (screenrec.exe)"]
        AC["AppController [AC] (Global Lifecycle & Device Watchers)"]
        SM["SettingsManager (Registry State Synchronization)"]
        DimB["DimensionsBase [DimB] (Multi-DPI Geometry & Screen Scaling)"]
        UIC["UIController [UIC] (Modal Windows & Workflow Stacks)"]
        MUX["ffmpegEncode [MUX] (Capture Loop, Transcoding & Muxer)"]
        DAH["DictationAudioHandler [DAH] (Opus Streaming Worker)"]
        UP["UploadQueue [UP] (Background Chunked Uploader)"]
        FW["FvUpdater [FW] (Sparkle / Appcast XML Feed Client)"]
        Sentry["Sentry Native SDK (Crashpad Minidump Exporter)"]
    end

    subgraph UI_Presentation ["Presentation Layer (Qt 6 Quick / QML & Chromium)"]
        FlyingUI["FlyingMenuDialog (Edge Pinned Bubble Widget)"]
        RSUI["RegionSelect (Translucent Screen Cropper)"]
        VideoHUD["Video Recording Control Strip (HUD)"]
        EditorUI["EditorDialog (Screenshot Annotator & Canvas)"]
        GalleryUI["Gallery (Local History & Thumbnail Browser)"]
        WebEngine["Qt6WebEngineCore (Embedded Video.js Chromium Player)"]
    end

    OS_Subsystem <--> Native_Engines
    Native_Engines <--> Cpp_Core
    Cpp_Core <--> UI_Presentation
```

---

## 2. Binary Structure & Packaging

### 2.1 Executable Anatomy
- **Target PE:** `screenrec.exe`
- **Size:** `17,296,640` bytes (~16.5 MB)
- **Machine Type:** `0x8664` (AMD64 / 64-bit x86)
- **Subsystem:** `IMAGE_SUBSYSTEM_WINDOWS_GUI` (`2`)
- **Compilation Toolchain:** Microsoft Visual Studio 2022 (MSVC Linker `14.38`)
- **PDB Trace:** `C:\projects\desktop_app\support\vcodectest\release\vcodectest.pdb` indicates a private internal project layout: `desktop_app/`.

### 2.2 PE Section Layout
Inspection of section headers reveals a standard uncompressed, un-packed layout (UPX or commercial protectors are not present):

| Section | Virtual Address | Virtual Size | Raw Size | Characteristics | Purpose |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `.text` | `0x00001000` | `0x00B236E8` | `0x00B23800` | `0x60000020` (Code, Execute, Read) | Compiled C++ machine instructions |
| `.rdata`| `0x00B25000` | `0x004128A0` | `0x00412A00` | `0x40000040` (Initialized Data, Read) | Read-only constants, string tables, IAT |
| `.data` | `0x00F38000` | `0x000E0820` | `0x0005C800` | `0xC0000040` (Initialized Data, Read/Write) | Global and static mutable variables |
| `.pdata`| `0x01019000` | `0x00085458` | `0x00085600` | `0x40000040` (Initialized Data, Read) | x86-64 Structured Exception Handling (SEH) |
| `_RDATA`| `0x0109F000` | `0x00000188` | `0x00000200` | `0x40000040` (Initialized Data, Read) | Read-only runtime descriptors |
| `.rsrc` | `0x010A0000` | `0x00018040` | `0x00018200` | `0x40000040` (Initialized Data, Read) | Icons, version info manifest, embedded cursors |
| `.reloc`| `0x010B9000` | `0x00009694` | `0x00009800` | `0x42000040` (Discardable, Read) | Relocation fixups for ASLR |

---

## 3. C++ Core Architecture & Component Responsibilities

### 3.1 `AppController` (`[AC]`)
The central orchestrator of ScreenRec.
- **Device Enumeration & Hot-Plugging:** Monitors audio endpoints via Windows Core Audio `IMMNotificationClient`. Continuously tracks device arrival/removal:
  `[AC]: Microphone device watcher started`
  `[AC]: Playback device watcher started`
- **Global Shortcut Management:** Registers and deregisters system-wide hotkeys with Windows User32 (`RegisterHotKey`) for `Alt+S`, `Alt+Q`, and `Alt+D`.
- **Display Scaling Adapter:** Connects Qt screen metrics to `DimensionsBase`.

### 3.2 `SettingsManager`
Singleton class registered with QML via `qmlRegisterSingletonInstance<SettingsManager>`.
- Automatically reflects changes in the QML interface directly to Windows Registry key `\HKEY_CURRENT_USER\Software\StreamingVideoProvider\screenrec`.
- Translates registry types (DWORD, REG_SZ) into Qt `QVariant` primitives (`QPoint`, `bool`, `QString`, `int`, `double`).

### 3.3 `DimensionsBase` (`[DimB]`)
Calculates virtual screen geometries across multi-monitor setups:
- Extracts monitor name (`\\\\.\\DISPLAY1`), physical dimensions, orientation, and device pixel ratio (DPR).
- Normalizes coordinates between logical QML pixels and physical hardware display pixels to avoid coordinate misalignment on high-DPI displays.

### 3.4 `ffmpegEncode` (`[MUX]`)
Worker thread executing the video capture, scaling, audio mixing, and muxing loop:
- Assembles FFmpeg filtergraph: `ddagrab=video_size=...:draw_mouse=1...`.
- Allocates hardware encoding context (`h264_mf`) or falls back to software (`libopenh264`, `libx264`).
- Interleaves compressed video and audio packets into an MP4 container.

### 3.5 `DictationAudioHandler` (`[DAH]`)
Speech-to-text pipeline worker:
- Captures 16kHz mono audio from the selected microphone.
- Compresses audio using `libopus-0.dll` (Opus constrained VBR, 32 kbps, complexity 9).
- Streams packets over WebSocket (`wss://screenrec.com/ws/`) to the remote transcription server.

### 3.6 `UploadQueue` (`[UP]`)
Asynchronous cloud synchronization engine:
- Reads finalized records from `screenrec.sqlite`.
- Chunks large video files into segments (recorded in the `segments` table).
- Performs background HTTP POST uploads with exponential backoff retry on network disconnection.

---

## 4. Multi-Threaded Process Model

The application operates across 6 primary thread boundaries:

```mermaid
sequenceDiagram
    autonumber
    participant UI as Thread 1: UI / QML Event Loop
    participant AC as Thread 2: Device Watcher Worker
    participant MUX as Thread 3: ffmpegEncode Video Worker
    participant Audio as Thread 4: WASAPI Audio Worker
    participant DAH as Thread 5: Dictation Streaming Worker
    participant UP as Thread 6: UploadQueue Worker

    UI->>AC: Application Boot (Read Settings)
    AC->>AC: Poll Core Audio & Pnp devices
    UI->>MUX: User clicks Record (Bounding Box Rect)
    MUX->>Audio: Spawn WASAPI mic & loopback client
    
    loop Real-Time Recording Loop
        MUX->>MUX: Ingest D3D11 frame via ddagrab filter
        Audio->>Audio: Pull WASAPI mic & system packets
        Audio->>Audio: Run RNNoise noise suppression
        Audio->>MUX: Deliver synchronized PCM buffer
        MUX->>MUX: Hardware encode H.264 & AAC
        MUX->>MUX: Write interleaved packet to MP4
    end

    UI->>MUX: User clicks Stop
    MUX->>MUX: Flush encoders, finalize MP4, extract thumbnail & GIF
    MUX->>UI: Notify recording complete
    UI->>UP: Enqueue file for upload (if auto_upload true)
    UP->>UP: Chunk upload in background
```
