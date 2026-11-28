# Phase 2 — Hardware Encoder Verification & Pipeline Architecture

**Date**: 2026-11-26  
**Component**: OpenScreenRec Video Encoding Engine (`screenrec-encoder` & `screenrec-capture`)  
**Target Hardware**: Intel(R) HD Graphics Family (Driver 20.19.15.4835)  
**Operating System**: Windows 10/11 x64  

---

## 1. Registered Media Foundation Encoders

Direct system query via `MFTEnumEx` with `MFT_CATEGORY_VIDEO_ENCODER` and output subtype `MFVideoFormat_H264` discovered the following encoders registered on this host:

| Priority | Friendly Name | CLSID | Hardware Accelerated | MFT Execution Mode | Status |
|---|---|---|---|---|---|
| **Primary** | **Intel® Quick Sync Video H.264 Encoder MFT** | `4BE8D3C0-0515-4A37-AD55-E4BAE19AF471` | **YES** (`MFT_ENUM_FLAG_HARDWARE`) | **Asynchronous (`MF_TRANSFORM_ASYNC`)** | **ACTIVE** |
| **Secondary (Fallback)** | **H264 Encoder MFT** | `6CA50344-051A-4DED-9779-A43305165E35` | **NO** (Software MFT) | Synchronous | Available |

---

## 2. Hardware Acceleration & DXGI Interoperability Path

OpenScreenRec configures the Media Foundation Sink Writer to prefer hardware transforms and binds it directly to the DirectX Graphics Infrastructure (DXGI) Device Manager.

### Interop Pipeline Architecture

```
[Windows Graphics Capture / WGC]
               │ (DirectXPixelFormat::B8G8R8A8UIntNormalized)
               ▼
   [ID3D11Texture2D (Surface)]
               │
               ▼
[GPU VRAM CopyResource / CopySubresourceRegion]  <── 100% VRAM-to-VRAM (Zero CPU Readback)
               │
               ▼
   [Destination ID3D11Texture2D]
               │
               ▼
   [MFCreateDXGISurfaceBuffer]                   <── Direct DXGI surface buffer wrapping VRAM
               │
               ▼
   [IMFSample (timestamp, duration)]
               │
               ▼
      [IMFSinkWriter]
         ├── Bound to IMFDXGIDeviceManager via MF_SINK_WRITER_D3D_MANAGER
         ├── MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 1
         └── Direct D3D11 Surface feed to Intel Quick Sync Video MFT
```

### Key Verification Metrics
1. **Hardware Acceleration Active**: **YES**. `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS` is explicitly set to `1` in `Mp4VideoEncoder::create()`.
2. **DXGI Interoperability Path Active**: **YES**. An `IMFDXGIDeviceManager` is initialized with `MFCreateDXGIDeviceManager`, reset with the active `ID3D11Device`, and registered with the SinkWriter attributes via `MF_SINK_WRITER_D3D_MANAGER`.
3. **CPU Readback**: **NONE (0% CPU Readback)**.
   - Live frames are never mapped into CPU system memory (`D3D11_MAP_READ` is never invoked during recording).
   - Staging textures are not used in the live capture path.
   - Frames are wrapped in DXGI surface buffers directly on GPU VRAM using `MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, FALSE)`.
4. **GPU Texture Copies**:
   - Primary full-monitor captures use `ID3D11DeviceContext::CopyResource` (executed entirely by the GPU DMA / copy engine).
   - Region/crop captures use `ID3D11DeviceContext::CopySubresourceRegion` directly within VRAM.

---

## 3. Fallback & Concurrency Safeguards

1. **Software Fallback Behavior**:
   If hardware adapter creation fails (e.g. virtualized environment or driver crash), `D3D11Context::new()` falls back gracefully to `D3D_DRIVER_TYPE_WARP` (Windows Advanced Rasterization Platform). The SinkWriter automatically falls back to `H264 Encoder MFT` (`6CA50344-051A-4DED-9779-A43305165E35`) without crashing or dropping container validity.
2. **Direct3D 11 Multithread Protection**:
   `ID3D11Multithread::SetMultithreadProtected(true)` is explicitly queried and enabled on both `ID3D11Device` and `ID3D11DeviceContext` to guarantee thread safety between WGC capture callbacks and Media Foundation encoder background threads.
3. **COM Apartment**:
   Both the main recording thread and `video-encoder-thread` explicitly initialize the COM library in Multi-Threaded Apartment mode (`COINIT_MULTITHREADED`), ensuring Media Foundation async worker threads and MFT state transitions never encounter apartment marshal deadlocks.
