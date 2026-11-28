# ScreenRec Recording Workflow & Capture Pipeline

## 1. End-to-End Recording Lifecycle

The screen recording architecture in ScreenRec is structured as a sequential pipeline managed by `AppController` (`[AC]`) and executed by the internal worker `ffmpegEncode` (`[MUX]`):

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant Hotkey as Global Hotkey Hook (Alt+S)
    participant UIC as UIController & RegionSelect
    participant DimB as DimensionsBase
    participant VTest as Codec Benchmark (vcodectest.exe)
    participant MUX as ffmpegEncode (Worker Thread)
    participant WASAPI as WASAPI Audio Ingestion
    participant DDAGrab as DXGI / ddagrab Filter
    participant Disk as Local Storage (Records/ & SQLite)

    User->>Hotkey: Press Alt+S (or click Video icon)
    Hotkey->>UIC: showScreenDialogs(Common::VIDERECORDING)
    UIC->>DimB: Query active monitor resolution & DPI
    UIC->>UIC: Display translucent RegionSelect overlay
    User->>UIC: Drag rectangle (e.g. 1280x720 at x=100, y=100)
    UIC->>MUX: Initialize recording session with selected geometry
    
    par Ingest Video
        MUX->>DDAGrab: Open ddagrab filter (output_idx=0, size=1280x720, offset=100,100)
        DDAGrab-->>MUX: Continuous DXGI D3D11 surface frames (YUV420P)
    and Ingest Audio
        MUX->>WASAPI: Open WASAPI Mic (eCapture) & System (Loopback)
        WASAPI-->>MUX: Raw PCM audio streams (16-bit 48kHz)
        MUX->>MUX: Process PCM via WebRTC APM & RNNoise
    end

    loop Frame Encoding Loop
        MUX->>MUX: Feed video frames to h264_mf encoder (Media Foundation MFT)
        MUX->>MUX: Feed audio frames to AAC/Opus encoder
        MUX->>MUX: Interleave packets into MP4 container via av_interleaved_write_frame()
    end

    User->>UIC: Click Stop Button (or press Alt+S)
    UIC->>MUX: Request clean recording finalization
    MUX->>MUX: Flush remaining encoder buffers & write MP4 moov atom
    MUX->>Disk: Write %d.%m.%Y_%H.%M.%S_REC.mp4
    MUX->>Disk: Extract keyframe to .mp4.jpg thumbnail
    MUX->>Disk: Render animated .mp4.gif preview
    MUX->>Disk: Insert record into screenrec.sqlite (files & segments)
    MUX-->>UIC: Notify recording completed
    UIC->>User: Display preview / copy sharing link
```

---

## 2. Video Capture Ingestion: Desktop Duplication API (`ddagrab`)

ScreenRec relies primarily on the Windows DirectX Graphics Infrastructure (DXGI) **Desktop Duplication API**, accessed via FFmpeg's `ddagrab` input filter.

### 2.1 The `ddagrab` Filter Pipeline
Extracted directly from the `screenrec.exe` binary:
```text
ddagrab=video_size=%s:offset_x=%d:offset_y=%d:draw_mouse=1:output_idx=%d:framerate=%d,h...
```

| Parameter | Meaning & Application |
| :--- | :--- |
| `video_size=%s` | Cropping dimensions of the recorded region (e.g., `1280x720` or fullscreen `1600x900`). |
| `offset_x=%d` | Left screen coordinate offset from the monitor origin. |
| `offset_y=%d` | Top screen coordinate offset from the monitor origin. |
| `draw_mouse=1` | Instructs DXGI to composite the hardware/software cursor icon into the captured video frame. |
| `output_idx=%d`| Monitor display adapter index (e.g., `0` for primary monitor `\\\\.\\DISPLAY1`). |
| `framerate=%d` | Target frame rate (default: `25` or `30` FPS, configured via `use_vcodec_framerate`). |

### 2.2 Fallback: GDI Grab (`gdigrab`)
If DXGI Desktop Duplication is unavailable (e.g., on older Windows versions, remote desktop RDP sessions, or multi-GPU switching issues), the binary includes fallback paths to FFmpeg's legacy `gdigrab` device (`avdevice-60.dll`).

---

## 3. Video Encoding & Hardware Benchmark (`vcodectest.exe`)

To guarantee seamless encoding without dropping frames, ScreenRec probes all installed hardware and software encoders at application launch.

### 3.1 Benchmark Execution
`screenrec.exe` executes `vcodectest.exe` as a child process:
```text
C:/Users/Dell/AppData/Local/StreamingVideoProvider/ScreenRec_app/vcodectest.exe
```
If the child process is unavailable or fails, it falls back to an in-process probe.

### 3.2 Encoder Priority Order
The probe iterates through available H.264 encoders in priority order:
1. **`h264_mf` (Hardware Accelerated Media Foundation MFT):**
   - NVIDIA NVENC MFT (`nvenc`)
   - Intel Quick Sync Video MFT (`Intel® Quick Sync Video H.264 Encoder MFT`)
   - AMD AMF MFT
2. **`h264_mf` (Software Media Foundation MFT):**
   - Microsoft H264 Encoder MFT (`H264 Encoder MFT`)
3. **`libopenh264` (Cisco OpenH264 v2.6.0):**
   - Cisco's open-source H.264 library, dynamically downloaded via Appcast to avoid H.264 patent royalties.
4. **`libx264` (Software CPU fallback):**
   - High-quality CPU encoder using SIMD optimizations (AVX2, FMA3, SSSE3).

```text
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

## 4. Audio Ingestion & Digital Signal Processing (DSP)

ScreenRec captures and mixes two distinct audio channels using the Windows Audio Session API (WASAPI):

```mermaid
graph LR
    subgraph Audio_Sources
        Mic[Microphone Hardware] -->|WASAPI eCapture| MicStream[Raw Mic PCM]
        Sys[Applications / Sound Card] -->|WASAPI Loopback| SysStream[Raw System PCM]
    end

    subgraph Audio_Processing
        MicStream --> WebRTC[WebRTC APM<br/>AEC & AGC]
        WebRTC --> RNNoise[RNNoise Neural Network<br/>librnnoise-0.dll]
        RNNoise --> Resample[swresample-4.dll<br/>Resample to 48kHz Stereo]
        SysStream --> Resample
    end

    subgraph Muxer
        Resample --> Mixer[Audio Channel Mixer]
        Mixer --> AACEnc[AAC / Opus Encoder]
        AACEnc --> MP4Mux[MP4 Container MUX]
    end
```

1. **Microphone Channel (WASAPI `eCapture`):**
   - Bound to the configured recording microphone (e.g. `Headset (OnePlus Bullets Wireless Z2 Hands-Free AG Audio)`).
   - Handled via `wasapiAudioCapture` worker class.
   - Evaluated by `WebRTC AudioProcessing` (`webrtc-audio-processing-2-1.dll`) for Automatic Gain Control (AGC) and Acoustic Echo Cancellation (AEC) so system audio leaking through speakers is cancelled.
   - Evaluated by RNNoise (`librnnoise-0.dll`) deep learning RNN model for background noise suppression.
2. **System Audio Channel (WASAPI Loopback):**
   - Bound to `@default` (Windows default rendering device) or specific device GUID token.
   - Captures exact digital audio output before physical speaker conversion without requiring virtual audio cables.

---

## 5. Finalization & Asset Output

When recording halts:
1. **Container Closing:** The MP4 container is finalized using `av_write_trailer()`, moving the `moov` atom to the file header for fast web streaming playback.
2. **Thumbnail Generation:** A video frame is captured and encoded as a JPEG still image (`<basename>_REC.mp4.jpg`).
3. **Animated Preview:** An animated GIF (`<basename>_REC.mp4.gif`) is extracted for hover previews in the local gallery.
4. **Database Registration:** The recording record is inserted into SQLite:
   ```sql
   INSERT INTO files (file_name, file_id, file_created, file_size, file_uploaded, 
                      file_preview, file_finalized, file_duration, file_pseudoname, 
                      file_preview_gif) 
   VALUES ('25.11.2026_14.56.57_REC.mp4', 1618097341, 1786601934, 8071397, 'false',
           '25.11.2026_14.56.57_REC.mp4.jpg', 'true', 247, '25.11.2026_14.56.57_REC', 'true');
   ```
5. **Segment Upload Preparation:** If `auto_upload: true`, the file is sliced into binary segments in the `segments` table for asynchronous chunked HTTP transmission.
