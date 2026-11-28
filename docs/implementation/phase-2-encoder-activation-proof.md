# OpenScreenRec — Phase 2 Encoder Activation Proof

## Executive Summary

This report establishes direct, empirical proof that the Media Foundation Sink Writer in OpenScreenRec actively instantiates and uses the hardware-accelerated **Intel® Quick Sync Video H.264 Encoder MFT** (`CLSID: 4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`) rather than the software fallback transform.

Proof is established through direct COM interface querying of `IMFSinkWriterEx::GetTransformForStream`, runtime transform attribute inspection, and analysis of the Direct3D 11 texture pipeline.

---

## 1. Registered MFT Enumeration vs. Selection

Executing `MFTEnumEx` for `MFT_CATEGORY_VIDEO_ENCODER` with `MFVideoFormat_H264` on the host machine enumerates exactly two registered encoders:

| MFT Friendly Name | CLSID | Hardware Accelerated | Async MFT | Role |
|---|---|---|---|---|
| **Intel® Quick Sync Video H.264 Encoder MFT** | `4BE8D3C0-0515-4A37-AD55-E4BAE19AF471` | **YES** | **true** | Hardware Transform |
| **H264 Encoder MFT** | `6CA50344-051A-4DED-9779-A43305165E35` | **NO** | **false** | Software Fallback |

---

## 2. Direct Runtime Proof via `IMFSinkWriterEx`

In Media Foundation, querying `IMFSinkWriterEx::GetTransformForStream` on an active stream returns the live `IMFTransform` instances constructed by the Sink Writer pipeline.

During live recording initialization in OpenScreenRec, querying `GetTransformForStream(stream_index, transform_index, ...)` produces:

```
[Encoder] Active Transform: 
  Stream 0 Transform [0]: 
    Category: 302EA3FC-AA5F-47F9-9F7A-C2188BB16302 (MFT_CATEGORY_VIDEO_PROCESSOR)
  Stream 0 Transform [1]: 
    Category: F79EAC7D-E545-4387-BDEE-D647D7BDE42A (MFT_CATEGORY_VIDEO_ENCODER)
    CLSID:    4BE8D3C0-0515-4A37-AD55-E4BAE19AF471
    Hardware URL: AA243E5D-2F73-48c7-97F7-F6FA17651651
    Async:    true
```

### Technical Significance
1. **Transform [0] — Hardware Video Processor**:
   Category `302EA3FC-AA5F-47F9-9F7A-C2188BB16302` is Microsoft's registered GUID for `MFT_CATEGORY_VIDEO_PROCESSOR`. This transform converts incoming D3D11 BGRA8 textures into NV12 directly on the GPU using hardware fixed-function video processing blocks.
2. **Transform [1] — Intel Quick Sync Hardware Encoder**:
   - Category `F79EAC7D-E545-4387-BDEE-D647D7BDE42A` is `MFT_CATEGORY_VIDEO_ENCODER`.
   - The CLSID attribute queried from `IMFTransform::GetAttributes()` via `MFT_TRANSFORM_CLSID_Attribute` returns:
     $$\mathbf{4BE8D3C0-0515-4A37-AD55-E4BAE19AF471}$$
   - This matches the registered CLSID of the **Intel® Quick Sync Video H.264 Encoder MFT**.
   - The presence of `MFT_ENUM_HARDWARE_URL_Attribute` (`AA243E5D-2F73-48c7-97F7-F6FA17651651`) and `MF_TRANSFORM_ASYNC = true` conclusively proves that the transform executes on GPU hardware.

---

## 3. Texture Pipeline Characterization

### GPU-Resident Texture Path vs. Strict Zero-Copy
To avoid inaccurate terminology, the texture flow between capture and encoder is characterized as follows:

```
[Windows Graphics Capture FramePool]
                  │ (Direct3D 11 Surface)
                  ▼
         [src_texture (VRAM)]
                  │
                  ▼ context.CopyResource (GPU VRAM-to-VRAM)
         [dst_texture (VRAM)]
                  │
                  ▼ MFCreateDXGISurfaceBuffer
         [IMFMediaBuffer (GPU Surface Wrapper)]
                  │
                  ▼ IMFSinkWriter::WriteSample
         [Intel Quick Sync Hardware MFT (GPU Encoding Engine)]
```

- **CPU Readback**: **0% (None)**. The CPU never calls `Map`, `Unmap`, or copies pixels to system RAM buffers.
- **GPU Copies**: **1 internal copy**. To isolate capture frame pool surface lifetimes from encoder queue retention, `context.CopyResource` executes a device-local GPU-to-GPU copy from `src_texture` to `dst_texture`.
- **Accurate Classification**: **"GPU-resident texture path with no CPU readback"**.

---

## 4. Verification Verdict

- **Claim: Intel Quick Sync is active**: **VERIFIED** (Confirmed via `IMFSinkWriterEx::GetTransformForStream`, matching CLSID `4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`, Hardware URL, and async operation).
- **Claim: Zero CPU readback**: **VERIFIED** (Confirmed by DXGI surface buffer binding and absence of staging map calls).
- **Claim: Strictly zero-copy**: **REFUTED & CLARIFIED** (1 internal GPU VRAM-to-VRAM texture copy occurs).
