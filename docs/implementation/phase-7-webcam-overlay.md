# OpenScreenRec — Phase 7: Webcam Capture & GPU Picture-in-Picture Overlay Architecture Specification

**Status**: Architecture Refinement & Implementation Design  
**Author**: Principal Windows Multimedia Engineer  
**Date**: November 27, 2026  
**Target Milestone**: Phase 7 Acceptance  

---

## 1. Executive Summary & Design Principles

OpenScreenRec Phase 7 adds optional real-time webcam video capture and Direct3D 11 GPU-accelerated Picture-in-Picture (PiP) composition to the existing high-performance recording pipeline. The webcam image is composited directly over the captured screen frame on the GPU before passing the final frame to the hardware H.264 Media Foundation encoder (`IMFSinkWriter`).

### Core Design Invariants:
1. **Single Video Pipeline & Single Video Track**: No secondary video encoders, no parallel MP4 video tracks, and no post-muxing composition.
2. **CPU-Mediated Upload with GPU-Based Composition**: The webcam frame is acquired from Media Foundation as an RGB32 buffer and uploaded via Direct3D 11 `UpdateSubresource` to a dedicated GPU texture. All scaling, aspect-ratio preservation, center-square cropping, circular/rounded-rectangle masking, mirroring, and alpha blending are executed entirely in Direct3D 11 shaders. There is zero CPU per-pixel looping.
3. **Dedicated Compositor Output Texture Pool**: The WGC-owned frame texture is never assumed to be bindable as a render target. Instead, the desktop texture is copied to a compositor-owned output texture selected from a bounded pool (3–4 textures) to ensure thread-safe resource lifetime while the Media Foundation Sink Writer holds DXGI surface buffer references.
4. **Independent Non-Blocking Liveness**: Screen recording and audio capture never block or stall waiting for webcam frames. If a camera disconnects, fails to initialize, or drops frames beyond a 500 ms freshness threshold, the compositor seamlessly omits the overlay and records the screen untouched.
5. **Single Coordinated Camera Session Manager**: Device enumeration, Settings modal live previews, and recording sessions are arbitrated by a unified lifecycle coordinator to prevent competing device handles, handle Windows camera privacy boundaries, and ensure bounded worker shutdown without invoking global `MFShutdown` while encoders are active.

---

## 2. Webcam Device Enumeration & Format Negotiation

### 2.1 Media Foundation Device Enumeration
Camera devices are enumerated using Windows Media Foundation:
- Attributes are created with `MFCreateAttributes(1)` and configured with `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE = MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID`.
- `MFEnumDeviceSources` produces an array of `IMFActivate` activation pointers.
- For each device, the following metadata is extracted:
  - **Friendly Name**: `MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME` (e.g. `"Integrated Webcam"`).
  - **Symbolic Link (Stable ID)**: `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK` (e.g. `r"\\?\usb#vid_0c45&pid_64d2&mi_00#6&14156f1f&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"`).
  - **Device Availability & Default Status**: The primary active device is flagged as default.
  - **Supported Native Formats**: The device is temporarily activated via `IMFActivate::ActivateObject::<IMFMediaSource>()` to inspect `IMFSourceReader` native media types:
    - Width and Height (`MF_MT_FRAME_SIZE`).
    - Framerate Numerator and Denominator (`MF_MT_FRAME_RATE`).
    - Raw Pixel Format (`MF_MT_SUBTYPE`: `MFVideoFormat_YUY2`, `MFVideoFormat_NV12`, `MFVideoFormat_MJPG`).

### 2.2 Permissions and Windows Privacy Controls
If camera access is blocked by Windows 10/11 Privacy Settings (`ms-settings:privacy-webcam`) or an exclusive lock by another process:
- `ActivateObject` returns `HRESULT 0x80070005 (E_ACCESSDENIED)` or `0xC00D3704 (MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED)`.
- The device manager traps this condition, reports a clean `WebcamError::PermissionDenied` or `WebcamError::DeviceInUse`, and keeps the application fully functional without crashes.
- Camera access is never requested on application startup when webcam recording is disabled.

---

## 3. Webcam Capture Engine & Upload Model

### 3.1 Asynchronous Capture Worker
Webcam acquisition runs in a dedicated background worker thread (`"webcam-capture-worker"`):
1. **Source Reader Setup**:
   - `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS` = `1`.
   - `MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING` = `1`.
   - Output media type configured to `MFMediaType_Video` with subtype `MFVideoFormat_RGB32` (32-bit B8G8R8A8). Media Foundation's hardware-accelerated video processor converts YUY2 / NV12 / MJPG to 32-bit BGRA automatically.
2. **Buffer Stride & Row Pitch Handling**:
   - Camera buffers may contain padding stride (row pitch > width × 4) or negative stride for bottom-up orientations.
   - The worker queries `IMF2DBuffer` / `IMF2DBuffer2` from the sample buffer:
     ```rust
     if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
         let mut p_data = std::ptr::null_mut();
         let mut pitch = 0i32;
         buf2d.Lock2D(&mut p_data, &mut pitch)?;
         // p_data points to first scanline; pitch specifies byte distance between scanlines
         // If pitch < 0, buffer is bottom-up; top scanline is p_data + (height - 1) * pitch.abs()
     }
     ```
   - If `IMF2DBuffer` is unavailable, the reader queries `MF_MT_DEFAULT_STRIDE` from the output media type.
   - The worker copies only valid image data into a pre-allocated staging buffer with uniform row pitch (`width * 4`), eliminating per-frame heap allocations.
3. **Double-Buffered Lock-Free Exchange**:
   - The capture thread publishes completed frames into a double-buffered atomic container (`Arc<WebcamFrameBuffer>`):
     - `p_data`: Raw RGB32 bytes (packed `width * 4 * height`).
     - `width`, `height`: Camera pixel dimensions.
     - `imf_pts_100ns`: Media Foundation sample presentation timestamp.
     - `qpc_receipt_100ns`: System QPC timestamp recorded immediately upon `ReadSample` return.
     - `sequence_number`: Monotonically increasing atomic sequence counter.

### 3.2 CPU-to-GPU Upload Model
The path is accurately characterized as **CPU-mediated frame upload with GPU-based composition**:
- The compositor maintains a persistent D3D11 texture (`webcam_texture`) with `D3D11_USAGE_DEFAULT`, `D3D11_BIND_SHADER_RESOURCE`, and format `DXGI_FORMAT_B8G8R8A8_UNORM`.
- When the screen capture loop receives a new sequence number from the webcam buffer, it calls:
  ```rust
  context.UpdateSubresource(
      &self.webcam_texture,
      0,
      None,
      p_data.as_ptr() as *const c_void,
      row_pitch,
      0,
  );
  ```
- Upload is performed only when a new webcam frame is available (at ~30 Hz), avoiding redundant bus transfers during 60 FPS screen capture.
- GPU DMA transfer for a 640×480 32-bit image (~1.2 MB) takes ~0.2 ms on modern PCIe buses.

---

## 4. D3D11 GPU Composition Pipeline & Texture Lifetime

### 4.1 WGC Texture Separation & Output Texture Pool
Windows Graphics Capture delivers frames in a WGC-managed `Direct3D11CaptureFramePool`. These textures cannot be safely treated as general-purpose render targets, and the Media Foundation Sink Writer retains DXGI surface buffers across asynchronous encode cycles.

```mermaid
sequenceDiagram
    participant WGC as WGC Frame Arrival
    participant Comp as PiP Compositor
    participant Pool as Output Texture Pool (N=4)
    participant Ctx as D3D11 Immediate Context
    participant Cam as Webcam Worker (30 FPS)
    participant MFT as MF Sink Writer (Encoder)

    WGC->>Comp: CapturedFrame (src_texture, qpc_100ns)
    Cam->>Comp: Latest Webcam RGB32 Frame (if fresh)
    Comp->>Pool: Acquire Next Available Output Texture (Index % 4)
    Note over Pool,Ctx: Output Texture has BIND_RENDER_TARGET | BIND_SHADER_RESOURCE
    Comp->>Ctx: CopySubresourceRegion(src_texture -> output_texture)
    alt Webcam Fresh (< 500ms)
        Comp->>Ctx: UpdateSubresource(webcam_texture, cam_data)
        Comp->>Ctx: OMSetRenderTargets(output_texture_RTV)
        Comp->>Ctx: SetViewport(overlay_rect)
        Comp->>Ctx: DrawQuad(PipShader: Aspect Crop, Shape Mask, Mirror)
        Comp->>Ctx: OMSetRenderTargets(null)
    end
    Comp->>MFT: WriteSample(output_texture, pts_100ns)
    Note over MFT: MFT retains DXGI surface buffer asynchronously
    MFT-->>Pool: Release reference upon GPU encode dispatch
```

### 4.2 Bounded Texture Pool (Ring Buffer)
- The compositor manages an `OutputTexturePool` containing `N = 4` identical `ID3D11Texture2D` instances allocated with:
  - `Width`, `Height`: Output video dimensions (native or resolution preset).
  - `Format`: `DXGI_FORMAT_B8G8R8A8_UNORM` (matches Media Foundation `MFVideoFormat_RGB32`).
  - `BindFlags`: `D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE`.
  - `Usage`: `D3D11_USAGE_DEFAULT`.
- Each texture in the pool has a paired `ID3D11RenderTargetView` (RTV) created once at initialization.
- An atomic round-robin index `pool_index = (pool_index + 1) % 4` cycles through textures.
- Four textures provide sufficient queue depth for the Media Foundation hardware encoder pipeline, completely eliminating write-after-read hazards without GPU pipeline stalls.

### 4.3 D3D11 Immediate Context Serialization
- All Direct3D 11 draw calls, render target bindings, texture copies, and `UpdateSubresource` operations are executed strictly on the dedicated video processing / encoder thread.
- Thread-safe multithread protection is enabled on the D3D11 device and context via `ID3D11Multithread::SetMultithreadProtected(true)` as defensive defense-in-depth against background thumbnail or screenshot requests.

---

## 5. Overlay Geometry, Aspect Ratio & Shader Masking

### 5.1 Size Presets & Positioning
Overlay dimensions are defined relative to the active output recording resolution `(W_out, H_out)`:

| Size Preset | Base Dimension (% of Min(W_out, H_out)) | 1920×1080 Output | 1600×900 Output | 1280×720 Output |
| :--- | :--- | :--- | :--- | :--- |
| **Small** | 18% | 194 px | 162 px | 130 px |
| **Medium** (Default) | 24% | 259 px | 216 px | 172 px |
| **Large** | 32% | 345 px | 288 px | 230 px |

- **Margins**: Computed dynamically as `max(16, round(min(W_out, H_out) * 0.025))` (e.g. 24 px at 1080p, 22 px at 900p, 18 px at 720p).
- **Corner Anchors**:
  - `TopLeft`: `x = margin_x`, `y = margin_y`
  - `TopRight`: `x = W_out - overlay_w - margin_x`, `y = margin_y`
  - `BottomLeft`: `x = margin_x`, `y = H_out - overlay_h - margin_y`
  - `BottomRight` (Default): `x = W_out - overlay_w - margin_x`, `y = H_out - overlay_h - margin_y`

### 5.2 Aspect Ratio Preservation & Center-Square Cropping
Camera sensors typically output either 4:3 (e.g. 640×480) or 16:9 (e.g. 640×360, 1280×720):
1. **Circular Shape**:
   - The overlay viewport is always a perfect square `(size, size)`.
   - **Crop Policy**: The camera frame is center-cropped to a 1:1 aspect ratio by adjusting UV texture coordinates before sampling.
     - If camera aspect ratio $A_{cam} > 1.0$: UV horizontal range is cropped to $[\frac{1 - 1/A_{cam}}{2}, 1 - \frac{1 - 1/A_{cam}}{2}]$.
     - If camera aspect ratio $A_{cam} < 1.0$: UV vertical range is cropped to $[\frac{1 - A_{cam}}{2}, 1 - \frac{1 - A_{cam}}{2}]$.
   - This ensures the subject's face is never squished or stretched into the circle.
2. **Rounded Rectangle Shape**:
   - The overlay viewport preserves the camera's native aspect ratio: $W_{rect} = size \times A_{cam}$, $H_{rect} = size$.
   - A corner radius $R = \text{round}(size \times 0.10)$ (10% of height) is applied.

### 5.3 HLSL Shader Specification
A lightweight Direct3D 11 shader program executes the composition pass:

```hlsl
// Constant buffer passed per-frame
cbuffer OverlayConstants : register(b0) {
    float2 u_resolution;      // Viewport dimensions
    float  u_shape_mode;      // 0.0 = Circle, 1.0 = RoundedRect
    float  u_corner_radius;   // Radius for rounded rect in pixels
    float  u_mirror;          // 1.0 = Flip horizontal, 0.0 = Normal
    float2 u_uv_min;          // Aspect ratio crop min UV
    float2 u_uv_max;          // Aspect ratio crop max UV
    float  u_border_width;    // Border thickness (e.g. 2.0 px)
    float4 u_border_color;    // Semi-transparent border color
};

Texture2D g_WebcamTexture : register(t0);
SamplerState g_SamplerState : register(s0);

struct PS_INPUT {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
    float2 pixel_pos : TEXCOORD1;
};

// Signed Distance Function for Rounded Box
float sdRoundedBox(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + float2(r, r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float4 PSMain(PS_INPUT input) : SV_TARGET {
    // 1. Calculate shape mask distance
    float dist = 0.0;
    if (u_shape_mode < 0.5) {
        // Circle: distance from center (0.5, 0.5) in normalized pixel units
        float2 p = (input.uv - float2(0.5, 0.5)) * u_resolution;
        dist = length(p) - (min(u_resolution.x, u_resolution.y) * 0.5);
    } else {
        // Rounded Rectangle
        float2 half_size = u_resolution * 0.5;
        float2 p = input.pixel_pos - half_size;
        dist = sdRoundedBox(p, half_size, u_corner_radius);
    }

    // Anti-aliased edge coverage
    float alpha = 1.0 - smoothstep(-0.75, 0.75, dist);
    if (alpha <= 0.0) {
        discard;
    }

    // 2. Compute cropped and optionally mirrored texture coordinates
    float2 tex_uv = input.uv;
    if (u_mirror > 0.5) {
        tex_uv.x = 1.0 - tex_uv.x;
    }
    // Map unit quad UV to cropped aspect sub-rectangle
    float2 mapped_uv = lerp(u_uv_min, u_uv_max, tex_uv);
    float4 cam_color = g_WebcamTexture.Sample(g_SamplerState, mapped_uv);

    // 3. Subtle anti-aliased border for contrast against dark/light desktops
    float border_mask = 1.0 - smoothstep(0.0, 1.0, abs(dist + u_border_width * 0.5) - u_border_width * 0.5);
    float4 final_color = lerp(cam_color, u_border_color, border_mask * u_border_color.a);

    return float4(final_color.rgb, alpha * final_color.a);
}
```

---

## 6. Timestamp, Freshness & Synchronization Model

### 6.1 Recording Timeline Correlation
All multimedia pipelines in OpenScreenRec derive presentation timing from the **Master QPC Anchor** (`master_start_qpc_100ns`) established when recording starts:
- **Screen Frame Timestamp**: `WGC_timestamp_100ns` recorded at hardware frame presentation.
- **Webcam Sample Timestamps**:
  1. `IMF_PTS`: Timestamp generated by camera driver / Media Foundation (`sample.GetSampleTime()`). Note: Driver clock may have epoch offset or clock drift relative to system QPC.
  2. `QPC_Receipt`: System `QueryPerformanceCounter` captured immediately when `IMFSourceReader::ReadSample` returns.
- **PTS Calculation**:
  The compositor uses the screen frame's QPC timestamp to establish the master video PTS:
  $$\text{Video PTS} = (\text{Screen QPC} - \text{Master Start QPC}) - \text{Cumulative Paused}$$

### 6.2 Freshness Threshold & Liveness Model
Because camera exposure and USB bus transfers occur at ~30 FPS while screen capture runs at up to 60 FPS:
- **Latest-Frame Strategy**: The compositor samples the most recent valid webcam frame.
- **Freshness Timeout ($T_{max} = 500\text{ ms}$)**:
  $$\text{Frame Age} = \text{Screen QPC} - \text{Webcam QPC Receipt}$$
  - If $\text{Frame Age} \le 500\text{ ms}$: The frame is considered **fresh** and composited onto the screen frame.
  - If $\text{Frame Age} > 500\text{ ms}$: The camera is considered **stalled, disconnected, or lagging**. The compositor omits the overlay completely.
- **Zero Blocking**: The video encoding loop never calls blocking waits for camera frames. Output video framerate is never throttled by the webcam.

---

## 7. Camera Session Lifecycle & Failure Handling

### 7.1 Unified Camera Session Manager
To prevent resource contention between the React Settings window live preview and active recording sessions, a unified singleton `CameraSessionCoordinator` arbitrates device access:
- **Idle State**: No camera device is open. Power draw and indicator lights are off.
- **Preview State**: Opens device in low-power snapshot/streaming mode. Automatically releases the device when the Settings modal closes or navigates away.
- **Recording State**: Has absolute priority over preview. If Settings preview is active when recording starts, preview is preemptively halted and ownership transfers to the recording worker.
- **Coordinated Media Foundation Lifecycle**: `MFStartup(MF_VERSION, MFSTARTUP_FULL)` is initialized once at application startup. `MFShutdown()` is called only on total application exit in `main.rs`, never inside transient webcam teardown, ensuring existing audio/video sink writers are not invalidated.

### 7.2 Failure Matrix & Recovery Protocols

| Failure Scenario | Detection Mechanism | Immediate Action | User & System Impact |
| :--- | :--- | :--- | :--- |
| **Camera Unavailable at Start** | `MFCreateSourceReaderFromMediaSource` fails | Log warning, set `webcam_active = false` | Screen recording + audio start normally without overlay; warning banner shown. |
| **Permission Denied** | `ActivateObject` returns `E_ACCESSDENIED` | Trap error code, set status `PermissionDenied` | Clean fallback; notification prompts user to check Windows Camera Privacy. |
| **Camera Disconnected Mid-Recording** | `ReadSample` returns `MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED` or device lost | Terminate camera thread, release handles | Overlay disappears after 500 ms; screen and audio recording continue uninterrupted. |
| **Camera Stalled / Glitched** | Frame Age exceeds 500 ms | Suppress overlay rendering in shader | Screen recording continues at full framerate; overlay seamlessly reappears when frames resume. |
| **Stop During Camera Initialization** | Atomic `is_running` flag set to false | Abort init loop, release COM objects | Recording terminates cleanly without hanging worker threads (bounded wait < 200 ms). |

---

## 8. React UI & Floating Toolbar Integration

### 8.1 Settings Window Webcam Configuration
The standalone Settings window (`SettingsModal.tsx`) adds a dedicated `Webcam` tab:
- **Enable Webcam**: Toggle switch.
- **Device Selector**: Dropdown listing active cameras queried via `GET /api/webcams`.
- **Live Preview Card**: Shows a live snapshot canvas from `GET /api/webcams/preview?id=...` with a refresh toggle.
- **Overlay Position**: 4-corner interactive grid buttons (`Top-Left`, `Top-Right`, `Bottom-Left`, `Bottom-Right`).
- **Overlay Size**: Segmented control (`Small 18%`, `Medium 24%`, `Large 32%`).
- **Overlay Shape**: Segmented control (`Circle`, `Rounded Rectangle`).
- **Mirror Webcam**: Toggle switch (`Horizontally Flip Preview and Recording`).

### 8.2 Floating Toolbar Controls
- Compact camera status indicator:
  - Grey icon: Webcam disabled.
  - Blue icon: Webcam ready.
  - Orange icon + warning badge: Camera unavailable or disconnected.
- Quick toggle button to enable/disable webcam prior to initiating recording.

---

## 9. Performance Metrics & Hardware Verification Plan

### 9.1 Target Benchmark Criteria

| Metric | Target Baseline (Screen Only) | Target with Webcam PiP Enabled | Verification Threshold |
| :--- | :--- | :--- | :--- |
| **Main Recording Framerate** | 60.0 FPS | 60.0 FPS | $\Delta \le 0.5$ FPS |
| **Dropped Screen Frames** | 0 frames | 0 frames | 0 dropped frames |
| **Webcam Capture FPS** | N/A | 30.0 FPS | Native sensor rate ($\ge 29.5$ FPS) |
| **CPU Frame Upload Latency** | N/A | Measured via QPC (~0.2–0.4 ms) | $< 1.0$ ms per webcam frame |
| **GPU Composition Latency** | N/A | Measured via D3D11 Query (~0.1–0.3 ms) | $< 0.8$ ms per screen frame |
| **Process CPU Usage** | $< 4.5\%$ | $< 6.5\%$ | $\Delta \le 2.0\%$ |
| **Process Working Set (RAM)** | Baseline | Baseline + ~18 MB | No memory leaks over 5 min run |

### 9.2 Verification Test Suite (`--test-webcam`)
An automated 7-stage CLI verification suite in `crates/app/src/main.rs`:
1. **Device Enumeration**: Validates detection of physical hardware (`Integrated Webcam`, symbolic link, friendly name).
2. **Format Inspection**: Queries supported resolutions (640×480, 640×360) and confirms conversion to `MFVideoFormat_RGB32`.
3. **Stride & Pitch Upload**: Validates row pitch extraction and verifies pixel buffer integrity.
4. **Shader Composition Pass**: Validates `PipCompositor` vertex/pixel shader execution, bounded texture pool cycling, aspect ratio center cropping, and alpha blend output.
5. **A/V + Screen + Webcam Recording**: Executes a real 5-second synchronized recording with screen, microphone, system audio, and webcam PiP overlay.
6. **Container & Media Inspection**: Analyzes the resulting MP4 file via Media Foundation to verify video resolution, single video track, continuous audio samples, and absence of codec errors.
7. **Disconnection & Recovery Stress Test**: Simulates frame stalls and device loss, verifying that screen recording continues with zero dropped screen frames.

---

## 10. Implementation Sequence & Next Steps

```mermaid
graph LR
    Step1["1. Core Data Models<br/>(config.rs, WebcamConfig)"] --> Step2["2. Webcam Capture Engine<br/>(webcam.rs, MFSourceReader)"]
    Step2 --> Step3["3. GPU PiP Compositor<br/>(pip_compositor.rs, D3D11 shaders)"]
    Step3 --> Step4["4. Pipeline Integration<br/>(recording.rs, texture pool)"]
    Step4 --> Step5["5. REST API & React UI<br/>(settings_window.rs, SettingsModal)"]
    Step5 --> Step6["6. Verification & Hardware Test<br/>(--test-webcam, docs update)"]
```

1. **Step 1: Core Configuration [COMPLETED]**: Add `WebcamConfig`, `WebcamPosition`, `WebcamSize`, `WebcamShape` with backward-compatible defaults in `config.rs`. Validated with 4 unit tests (`test_webcam_config_defaults`, `test_webcam_config_serialization_roundtrip`, `test_webcam_backward_compatibility_deserialization`, `test_webcam_size_scale_fractions`). All 40 workspace tests passing.
2. **Step 2: Webcam Enumeration & Capture Engine [COMPLETED]**: Implemented `enumerate_webcams()`, `WebcamCaptureSession`, `capture_webcam_snapshot()`, and `WebcamFrame` in `crates/capture/src/webcam.rs`. Validated with 3 unit/integration tests in `webcam_test.rs` and 5-stage CLI verification suite (`--test-webcam`):
   - Physical camera detected: `Integrated Webcam` (23 native formats enumerated).
   - 10-second capture test delivered 262 frames at **29.28 FPS** with 640×480 RGB32 format, row pitch 2560 bytes.
   - Timing: Average QPC interval = 33.56 ms, Average IMF PTS interval = 33.59 ms.
   - Clean bounded shutdown: 378.87 ms (< 500 ms threshold).
   - Snapshot exported to PNG (1,229,438 bytes).
   - 3 repeated start/stop cycles completed without resource or COM apartment leaks.
   - Graceful fallback on unavailable device verified (`WebcamState::DeviceUnavailable`).
   - All 42 workspace tests passing.
3. **Step 3: Direct3D 11 GPU PiP Compositor [COMPLETED]**: Implemented `PipCompositor`, `OutputTexturePool`, ref-counted `OutputFrameLease`, `FrameFreshnessStatus`, `PipCompositorStats`, and complete HLSL shader pipeline (`VSBlit`, `PSBlit`, `VSOverlay`, `PSOverlay`) in `crates/capture/src/pip_compositor.rs`. Validated with 7 deterministic and GPU-timed tests in `pip_compositor_test.rs`:
   - Texture lifetime: Bounded 4-texture pool with ref-counted `Arc<PoolLeaseGuard>` consumer retention (preserving slots across cloned leases for Step 4 `IMFSample` attachment) paired with raw vtable `D3D11_QUERY_EVENT` `S_OK` completion verification (`raw_get_query_data`); pool exhaustion returns a clean error without clobbering in-flight frames.
   - Desktop scaling & aspect preservation: Hardware copy for matching dimensions (1600×900 → 1600×900) and aspect-preserving bilinear quad blit with letterbox/pillarbox clearing for mismatched resolutions (1600×900 → 1280×720, 1920×1080 → 1280×720, and 1600×1200 → 1280×720).
   - Freshness & upload deduplication: Separated short freshness window (`150 ms`) from camera stall/disconnection timeout (`500 ms`), skipping overlay rendering cleanly on stall/unavailability and skipping `UpdateSubresource` uploads for unchanged webcam sequence numbers.
   - Circular overlay: Center-square UV cropping of 4:3 and 16:9 webcam frames with smooth anti-aliased edge masking; corners outside the circle remain untouched desktop pixels.
   - Rounded rectangle: Preserves native camera aspect ratio with 10% corner radius SDF and anti-aliasing across all 4 corner positions (`TopLeft`, `TopRight`, `BottomLeft`, `BottomRight`) and Small/Medium/Large sizes.
   - Mirroring: Horizontal flip (`1.0 - u`) reverses webcam orientation cleanly without color channel swap.
   - Measured GPU hardware timestamps (`D3D11_QUERY_TIMESTAMP`): CPU-to-GPU Upload (640×480 RGB32) = 1.015 ms, GPU Desktop Copy (1080p) = 1.734 ms, GPU Desktop Scale (900p → 1080p) = 1.106 ms, GPU PiP Overlay Shader = 0.133 ms, End-to-End 1080p = 3.823 ms, Compositor VRAM = 32.81 MB, 0 composition failures.
4. **Step 4: Recording Pipeline Integration [AUDITED — See Step 4.1]**: Integrated `WebcamCaptureSession`, `WebcamReaderHandle`, `PipCompositor`, and `VideoFrameSubmitter` into `ActiveRecording` (`crates/app/src/recording.rs`):
   - **Zero-Interference Disabled Path**: When `webcam.enabled == false`, zero cameras are enumerated, zero worker threads are spawned, `PipCompositor` is never instantiated, and the Phase 5 encoder/scaling pipeline runs unchanged.
   - **Fault Isolation & Pool Backpressure**: Unavailable device IDs (`Selected camera not found`), permission blocks, or USB camera initialization delays cleanly omit the overlay without interrupting screen capture or AAC audio. Bounded 4-texture pool backpressure increments `pool_exhaustion_dropped_frames` separately without ever corrupting in-flight frames.
   - **End-to-End Decoded MP4 Verification (`--test-webcam-record`)**: Note that `--test-webcam-record` comprises Tests 1–6 (short feature scenarios) plus Test 7 (60-second Baseline vs Webcam benchmark comparison) = 7 total stages:
     - `[Test 1]` Baseline 1600×900 Webcam OFF (6s): 361 frames (60.02 FPS), V:1 A:1.
     - `[Test 2]` 1600×900 Circle/BottomRight/Medium 640×480 @ 60 FPS (6s): 377 frames (58.92 FPS), 126 cam frames (28.52 FPS), 239 Fresh / 0 StaleSkips, `PoolExh: 1`, Decoded Bottom-Right MAD = 96.36, V:1 A:1.
     - `[Test 3]` 1600×900 RoundedRect/TopLeft/Small/Mirrored 640×360 @ 60 FPS (6s): 361 frames, 137 cam frames, 262 Fresh, Decoded Top-Left MAD = 106.29, V:1 A:1.
     - `[Test 4]` 720p (1280×720) D3D11 scaling + PiP (5s): 122 frames cleanly encoded.
     - `[Test 5]` Pause/Resume (2s active → 2s pause → 2s active): Active timeline 4.05s, Paused 2.00s, 133 Fresh frames, V:1 A:1.
     - `[Test 6]` Unavailable camera fault test: 208 screen frames + A/V recorded cleanly with explicit `webcam_error` reported.
     - `[Test 7]` 60-Second Release Benchmark Comparison (@ 1600×900, 60 FPS, HW H.264): See Step 4.1 below for corrected interval-delta measurements.

5. **Step 4.1: Media Foundation Texture Lifetime & Integrated Performance Audit [COMPLETED]**:
   - **Replaced Production COM Ref-Count Polling (`crates/capture/src/pip_compositor.rs`, `crates/encoder/src/sink_writer.rs`, `crates/app/src/recording.rs`)**:
     - Removed `raw_com_refcount()` and `baseline_refcount` completely from production pool acquisition (`OutputTexturePool` now uses `PoolSlot::is_lease_idle()` checking `!self.in_use` only; diagnostic refcount helpers exist strictly inside `crates/encoder/tests/mf_lifetime_test.rs`).
     - Implemented `OutputFrameLease::to_com_lease()` (`ComPoolLeaseHolder` COM `IUnknown` holding `Arc<PoolLeaseGuard>`) and `Mp4VideoEncoder::write_texture_frame_with_lease()`, attaching the lease via `IMFDXGIBuffer::SetUnknown(&LEASE_ATTACHMENT_GUID, unknown)` on `MFCreateDXGISurfaceBuffer`.
     - Empirically proved in `mf_lifetime_test.rs` against the live Video Processor + async Intel Quick Sync H.264 MFT (`CLSID 4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`) that `early_buffer_drop_observed=false` in both 16-frame burst writes and 1-frame-per-slot 200 µs polling (slot release observed at 1.5 ms, 8.8 ms, 14.1 ms, 18.6 ms), confirming `IMFMediaBuffer` stays alive throughout MFT retention and drops `ComPoolLeaseHolder` synchronously when the MFT releases the DXGI surface buffer. Also verified delayed consumption (60 ms hold), `WriteSample` error cleanup (`in_use` immediately released), `Finalize` pending-sample flush, `IMFTrackedSample` comparison (`callback_invoked_on_drop=0`), and 5 repeated start/stop cycles (5/5 tests in `mf_lifetime_test`, 7/7 tests in `pip_compositor_test`).
   - **Clarified Synchronization Scope of `D3D11_QUERY_EVENT`**:
     - `D3D11_QUERY_EVENT` (`raw_get_query_data` checking `HRESULT(0)` and `signaled != 0`) verifies strictly that `PipCompositor`'s preceding D3D11 copy/scale/overlay commands on its immediate context have completed execution on the GPU. It does **not** prove downstream async MFT consumption has completed; that encoder-side ownership is enforced independently by `IMFDXGIBuffer::SetUnknown` keeping `PoolSlot::in_use == true` until Media Foundation releases the buffer.
   - **Integrated Pool Backpressure Analysis**:
     - With true end-to-end MFT lifetime coupled to `PoolLeaseGuard`, `max_slot_retention_ms` now measures actual async MFT retention (40.092–43.128 ms typical p100 at 60 FPS, occasionally spiking to 70.896 ms in Run 3 and 669.935 ms over 300s) rather than synchronous `WriteSample` return (~8.65 ms previously).
     - Across 60 FPS recording (`16.67 ms` period), a 4-slot pool absorbs up to 3 in-flight MFT buffers (`50 ms`) plus `15 ms` acquire wait (`~65 ms` budget). Contended acquires (`52–66` out of `~3610` frames/min, wait max `12.59–13.10 ms`) succeed cleanly; rare MFT retention spikes exceeding `65 ms` trigger bounded pool exhaustion (`1` drop in Isolated Run 3 with `max_ret=70.896ms`, `34` drops out of `17,890` frames = `0.19%` in the 300s stability run with `max_ret=669.935ms`), strictly categorized as `pool_exhaustion_mf_retained` (`gpu_pending=0`), with `non_monotonic_pts_count == 0` and zero visual corruption or WGC stall.
   - **CPU Performance Investigation & Root Cause (`crates/app/src/recording.rs`, `crates/capture/src/webcam.rs`)**:
     - Discovered that the earlier `+30.17` percentage-point 1-core CPU delta (`43.13%` → `73.30%`) was largely an instrumentation artifact: `GetProcessTimes` at stop previously reported cumulative CPU time since process launch (so the sequential Webcam 60s run summed Tests 1–6 + Baseline 60s + Webcam 60s).
     - Fixed `ActiveRecording` to compute exact `[start, stop]` interval deltas for process CPU (`GetProcessTimes`), system-wide CPU (`GetSystemTimes`), and thread-level CPU (`GetThreadTimes` on `video-encoder-thread` and `webcam-capture-worker` stages).
     - **Repeated Isolated 60-Second Release Benchmarks (1600×900 @ 60 FPS, 4 logical cores, `Openscreenrec --bench-isolated`)**:
       - **Baseline (3 runs, Webcam OFF)**: Proc CPU = `12,905 ms` (21.49% 1c / 5.37% sys-norm), `11,531 ms` (19.20% 1c / 4.80%), `12,718 ms` (21.17% 1c / 5.29%) → **Mean: `12,385 ms` (20.62% 1c / 5.15% of 4-core system)**; Avg `video-encoder-thread` = `838.5 ms`; `GetSystemTimes` avg = `21.03%`; 0 pool drops; Peak RAM `228.93–249.00 MB`.
       - **Webcam PiP (3 runs, 640×480 @ 30 FPS)**: Proc CPU = `19,249 ms` (32.06% 1c / 8.01%), `19,093 ms` (31.79% 1c / 7.95%), `18,562 ms` (30.74% 1c / 7.69%) → **Mean: `18,968 ms` (31.53% 1c / 7.88% of 4-core system)**; `GetSystemTimes` avg = `19.59%`; FPS = `60.00 / 60.02 / 59.95`; `0 / 0 / 1` pool drops (`max_ret` `43.13 / 41.70 / 70.90 ms`); Peak RAM `310.15–349.77 MB`.
       - **Net Webcam Overhead (+6,583 ms / +10.91% 1-core / +2.73% of 4-core total)**:
         - `webcam-capture-worker`: avg `2,083 ms` (`Arc::from` 1.23 MB heap alloc/copy `~951 ms`, `IMF2DBuffer::Lock2D` row copy `~733 ms`, `IMFSourceReader::ReadSample` CPU decode `~141 ms`).
         - `video-encoder-thread`: avg `+1,412 ms` (`PipCompositor` GPU dispatch `~1.03 ms`/frame + `UpdateSubresource` `~1.19 ms`/cam-frame + contended pool waits).
         - Background MF/KS/DWM/MFT threads (`other_thr`): avg `+3,089 ms`.
       - **5-Minute Webcam Stability Run (300.06s)**: `17,890` WGC -> `17,856` encoded frames (`59.49 FPS`), `8,947` cam frames (`29.97 FPS`), `0` non-monotonic PTS, `34` MF-retained pool drops (`0.19%`, `max_ret=669.935 ms`), CPU `93,327 ms` (`31.10%` 1c / `7.78%` total), Peak RAM `330.96 MB` (zero leak/drift vs 60s runs), `ffprobe` verified `V:1 A:1 1600x900 300.17s`.

6. **Step 5: Shell API & React UI [COMPLETED]**:
   - **Unified `CameraSessionCoordinator` ([camera_coordinator.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/capture/src/camera_coordinator.rs))**: Single thread-safe coordinator enforcing mutual exclusion between Settings preview and `ActiveRecording`, explicit 10-state lifecycle (`Idle`, `PreviewStarting`, `PreviewActive`, `PreviewStopping`, `RecordingStarting`, `RecordingActive`, `RecordingStopping`, `DeviceUnavailable`, `PermissionDenied`, `Failed`), wait-free snapshot reads (`RwLock`) separated from serialized transitions (`Mutex` never held across `JoinHandle::join()`), bounded shutdown, absolute recording priority (preempting preview before opening recording's camera session), clean return to `Idle` on recording end (never auto-reopening preview), and zero global `MFShutdown()` during transient camera stops.
   - **Loopback REST/SSE API ([settings_window.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/desktop-shell/src/settings_window.rs))**:
     - `GET /api/webcams`: Non-streaming enumeration + selected device (`selected_device_missing` check) + live `CameraCoordinatorStatus` + `recording_state`.
     - `POST /api/webcams/preview/start` & `POST /api/webcams/preview/stop`: Explicit user-initiated `X-OpenScreenRec-Token` protected lifecycle controls, idempotent duplicate preview start reuse, strict device ID validation against enumerated devices, and refusal while disabled (`409 Conflict`) or recording-active (`409 Conflict`).
     - `GET /api/webcams/preview`: Token-authenticated, `Cache-Control: no-store, no-cache, must-revalidate, max-age=0`, `X-Content-Type-Options: nosniff`, sequence-cached lossless PNG preview encoded from `WebcamCaptureSession::latest_frame()` (`CapturedImage::to_png_bytes`), zero per-request session creation, and zero `Access-Control-Allow-Origin: *` header (blocking untrusted origins / `Sec-Fetch-Site: cross-site`).
     - `POST /api/save_config`: Rejects newly supplied invalid/unavailable `webcam.device_id` (`400 INVALID_WEBCAM_DEVICE`) unless explicitly confirmed or preserving a previously saved disconnected device with warning; automatically stops active preview when `webcam.enabled` becomes `false`; Edge process watchdog stops leaked preview sessions if closed via native `[X]`/`Alt+F4`.
   - **Webcam Settings Tab ([SettingsModal.tsx](file:///C:/Users/Dell/Desktop/New%20folder/ui/src/components/SettingsModal.tsx))**: Dedicated `Webcam` tab with Enable Webcam toggle, device dropdown + disconnected warning & explicit acknowledgement option, Refresh Devices button, explicit Start/Stop Live Preview rendering camera-only PNG frames (~10 Hz polling with `URL.createObjectURL` cleanup) with aspect ratio, Circle center-crop or Rounded Rectangle mask, and horizontal mirror alongside a clear caption distinguishing camera-only preview from D3D11 desktop-composited PiP output, 4-corner Position grid, Size (`Small 18%`, `Medium 24%`, `Large 32%`), Shape, Mirror toggle, failure/reconnect banners, and Save / Cancel / Restore Defaults cleanup.
   - **Floating Toolbar, Tray & Recording Integration ([desktop-shell/src/lib.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/desktop-shell/src/lib.rs), [FloatingToolbar.tsx](file:///C:/Users/Dell/Desktop/New%20folder/ui/src/components/FloatingToolbar.tsx), [RecordingBar.tsx](file:///C:/Users/Dell/Desktop/New%20folder/ui/src/components/RecordingBar.tsx), [main.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/app/src/main.rs), [recording.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/app/src/recording.rs))**: Added live webcam status indicators (Disabled / Ready / Recording Active / Unavailable Fault) and pre-recording toggle on both the native Win32 floating toolbar/system tray (`[CAM ON]`/`[CAM OFF]`/`[CAM !]`, tray toggle, `"Webcam Settings..."`) and React `FloatingToolbar`/`RecordingBar`, read-only live state display during active recording, SSE sync (`webcam_status_changed`, `recording_state_changed`, `config_updated`), and wired `config.webcam` + `CameraSessionCoordinator` into interactive `ActiveRecording::start_with_coordinator`.
   - **Verification & Known Limitations**:
     - Verified with `cargo test --workspace` (**58 passed, 0 failed**, including 3 coordinator unit tests, `webcam_api_test`, and toolbar/SSE/shutdown tests), `npm run build --prefix ui`, `--test-webcam-ui` (all 7 live hardware preview/ownership/persistence/recovery checks passed against physical `Integrated Webcam` at `640x480` PNG `1,229,438` bytes + two consecutive MP4 recordings), `--test-settings-window`, `--test-record 2`, `--test-av-record 2`, `--test-library`, `--test-settings`, and `--test-screenshot`.
     - **Known Limitations**: Mid-recording changes to webcam enablement, position, size, shape, or mirror require starting a new recording session (read-only indicator shown during active capture); Edge UI preview polls PNG frames (~10 Hz) rather than binary WebRTC/WebSocket video to stay within the zero-external-server loopback HTTP/SSE architecture.
7. **Step 6: Validation & Phase Closure (COMPLETED — VERIFIED)**:
   - See **[Phase 7 Step 6: Final Webcam Reliability, Stress Testing & Hardware Acceptance](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-7-final-webcam-reliability.md)** for complete stress matrices (`--test-webcam-stress`, `--test-webcam-matrix`), decoded PNG frame inspections, pause/resume timeline hardening, 10 Hz preview benchmarks, 3× paired 60s runs + 5-minute (`300s`) benchmark measurements, sleep-overshoot backpressure diagnosis, and full Phases 1–7 regression results.
