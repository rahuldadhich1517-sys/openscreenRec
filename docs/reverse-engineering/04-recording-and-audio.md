# 04 - Video Ingestion, Encoding & Audio Architecture

## 1. Video Ingestion Pipeline: FFmpeg `ddagrab` (DXGI)

ScreenRec captures screen pixels using the DirectX Graphics Infrastructure (DXGI) **Desktop Duplication API**, mediated through FFmpeg's `ddagrab` filter.

```mermaid
graph LR
    subgraph Windows_D3D11_Desktop
        GPU_VRAM["GPU Desktop Surface (D3D11 Surface)"]
        Cursor["Hardware Mouse Pointer"]
    end

    subgraph FFmpeg_Filtergraph
        DDAGrab["ddagrab Filter<br/>(avfilter-9.dll)"]
        ScaleFormat["swscale Format Conversion<br/>(BGRA to YUV420P)"]
    end

    subgraph Hardware_MFT_Encoder
        H264_MF["h264_mf (Media Foundation)<br/>Intel QSV / NVENC / AMF"]
    end

    GPU_VRAM -->|Zero-Copy VRAM Access| DDAGrab
    Cursor -->|Composited via draw_mouse=1| DDAGrab
    DDAGrab --> ScaleFormat
    ScaleFormat --> H264_MF
```

### 1.1 The `ddagrab` Filter Specification
Extracted directly from binary literals in `screenrec.exe`:
```text
ddagrab=video_size=%s:offset_x=%d:offset_y=%d:draw_mouse=1:output_idx=%d:framerate=%d,h...
```

| Filter Argument | Extracted Parameter | Implementation Detail |
| :--- | :--- | :--- |
| `video_size` | `%s` (e.g. `1280x720` or `1600x900`) | Exact bounding box width and height selected by the user. |
| `offset_x` | `%d` (e.g. `100`) | Horizontal pixel offset from the top-left corner of the target monitor. |
| `offset_y` | `%d` (e.g. `50`) | Vertical pixel offset from the top-left corner of the target monitor. |
| `draw_mouse` | `1` (Always enabled) | Directs DXGI to draw the cursor directly onto the captured frame buffer. |
| `output_idx` | `%d` (e.g. `0` for primary) | Zero-based index of the target `IDXGIOutput` display monitor. |
| `framerate` | `%d` (default `25`) | Capture cadence (retrieved from registry key `use_vcodec_framerate`). |

### 1.2 Multi-Monitor & Resolution Handling
`DimensionsBase` enumerates attached displays using Windows `EnumDisplayMonitors`. When recording a secondary monitor, `output_idx` is dynamically assigned to match the monitor's DXGI index, and the offsets are normalized relative to that specific display's virtual viewport.

### 1.3 Legacy Fallback: GDI Grab (`gdigrab`)
When DXGI Desktop Duplication fails (e.g., in virtualized Windows environments without hardware D3D11 adapters or over RDP sessions), ScreenRec switches to FFmpeg's legacy `gdigrab` module (`avdevice-60.dll`), pulling frames via the Win32 `BitBlt` / `GetDC` API.

---

## 2. Video Encoding & Dynamic Hardware Probing

### 2.1 Hardware Encoder Benchmark (`vcodectest.exe`)
On startup, ScreenRec executes `vcodectest.exe` or runs an equivalent in-process probe to determine the optimal encoder profile:

```text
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

### 2.2 Encoder Priority Order
1. **`h264_mf` (Hardware MFT):** Utilizes Intel Quick Sync, NVIDIA NVENC, or AMD AMF Media Foundation Transforms. Provides near-zero CPU overhead during recording.
2. **`h264_mf` (Software MFT):** Microsoft's built-in software H.264 encoder MFT.
3. **`libopenh264` (Cisco):** Secondary software fallback.
4. **`libx264` (GPL CPU Fallback):** High-efficiency CPU encoder utilizing AVX2/FMA3 vector instructions.

---

## 3. Audio Ingestion & Digital Signal Processing (DSP)

ScreenRec captures two independent stereo/mono audio streams in real time using the Windows Audio Session API (WASAPI):

```mermaid
flowchart TD
    subgraph Microphone_Path ["Microphone Channel (WASAPI eCapture)"]
        MicHW["Microphone Hardware"] -->|WASAPI eCapture| MicClient["wasapiAudioCapture Worker"]
        MicClient --> NativeGain["Native Gain & Volume Scaling (audio_level: 239)"]
        NativeGain --> WebRTC["WebRTC AudioProcessing (AEC & AGC)"]
        WebRTC --> RNNoise["RNNoise Recurrent Neural Network (Noise Suppression)"]
    end

    subgraph System_Audio_Path ["System Sound Channel (WASAPI Loopback)"]
        Speakers["Speaker Output / Applications"] -->|WASAPI Loopback| SysClient["wasapiAudioCapture Loopback"]
        SysClient --> SysBuffer["Raw System PCM Buffer"]
    end

    subgraph Resample_And_Mix ["FFmpeg swresample & Container Muxer"]
        RNNoise --> Mixer["Stereo Channel Mixer"]
        SysBuffer --> Mixer
        Mixer --> Resampler["swresample-4.dll (Resample to 48kHz 16-bit Stereo)"]
        Resampler --> AudioCodec["AAC Encoder / avcodec-60.dll"]
        AudioCodec --> MUX["av_interleaved_write_frame() -> MP4"]
    end
```

### 3.1 WASAPI Capture Mechanics
- **Microphone (`eCapture`):** Opens an `IAudioCaptureClient` on the selected recording endpoint. Supports automatic re-arming if the default format changes:
  `[MUX]: Microphone backend: WASAPI (eCapture)`
  `[MUX]: WASAPI native mic; AGC re-armed (vol: 239)`
- **System Sounds (`WASAPI Loopback`):** Opens an `IAudioClient` in `AUDCLNT_STREAMFLAGS_LOOPBACK` mode on the default rendering endpoint (`@default`). Captures game audio, music, and VoIP calls directly from the Windows audio engine without virtual audio drivers.
- **Silence Injection (`wasapiAudioSilence`):** If a user pauses or no audio is playing from the system, ScreenRec injects silent PCM blocks to keep audio and video timestamps strictly synchronized.

### 3.2 Noise Suppression with RNNoise (`librnnoise-0.dll`)
When `mic_noise_reduction: true` is toggled in settings, microphone frames pass through the Xiph.Org **RNNoise** neural network engine:
- Calls `rnnoise_create()`, `rnnoise_process_frame()`, and `rnnoise_destroy()`.
- Uses a gated recurrent unit (GRU) neural network trained to distinguish human speech frequencies from steady background noise (fans, air conditioners, keyboard clicks).

---

## 4. Webcam Capture & AI Selfie Segmentation

### 4.1 Picture-in-Picture Layout
- Captured via DirectShow / Media Foundation camera drivers (e.g. `Integrated Webcam`).
- Configurable corner docking (`camera_corner_x`, `camera_corner_y`) with relative scaling (`camera_size_percentage: 19.95%`).

### 4.2 Real-Time Background Removal / Blur
- **Model:** `assets/models/MediaPipe_Selfie_Segmentation_float32.onnx` (`447,658` bytes).
- **Execution Provider:** **DirectML** (`DirectML.dll`) for DirectX 12 GPU acceleration, falling back to CPU via **ONNX Runtime** (`onnxruntime.dll`).
- **Processing Loop:**
  1. Camera frame is downscaled to the ONNX model input dimensions (`256x256` or `144x256`).
  2. Model outputs a single-channel floating-point probability mask separating foreground (person) from background.
  3. The mask is applied to Gaussian blur the background pixels (`camera_blur_radius: 15`, `camera_segmentation_threshold: 50`) or replace the background entirely.

---

## 5. Muxing & Asset Output

- **Muxer:** FFmpeg `avformat-60.dll` targeting MP4 container (`%d.%m.%Y_%H.%M.%S_REC.mp4`).
- **Interleaving:** Video and audio packets are written sequentially using `av_interleaved_write_frame()`.
- **Fast-Start Optimization:** On stop, `av_write_trailer()` rearranges the MP4 file structure, writing the `moov` index atom before the `mdat` media data to enable instant streaming playback in web browsers.
- **Companion Previews:**
  - Extracts keyframe 0 to `<name>.mp4.jpg` (standard thumbnail).
  - Encodes a 3-second animated GIF `<name>.mp4.gif` (hover gallery preview).
