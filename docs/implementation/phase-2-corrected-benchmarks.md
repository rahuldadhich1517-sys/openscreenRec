# OpenScreenRec — Phase 2 Corrected Benchmarks Report

## Overview

Following the timing audit and frame-accounting corrections in OpenScreenRec, full reliability and performance benchmarks were executed on the primary display (1600×900 @ 30 FPS, H.264 Intel Quick Sync Hardware MFT).

All test recordings were executed with live Windows Graphics Capture, hardware D3D11 GPU texture allocation, zero CPU readback, and verified with independent FFprobe inspection.

---

## 1. Benchmark Execution Summary

| Test Case | Target Duration | Actual Wall-Clock | MP4 Container Duration | MP4 Video Packets | MF Submitted Frames | Pacing Drops (60Hz→30) | Container Size | Peak RAM |
|---|---|---|---|---|---|---|---|---|
| **10 Seconds** | 10.0 s | 10.198 s | 9.97 s | 299 | 272 | 201 | 6.00 MB | 374.8 MB |
| **60 Seconds** | 60.0 s | 60.037 s | 59.97 s | 1,799 | 1,313 | 860 | 39.50 MB | 1,004.8 MB |
| **5 Minutes** | 300.0 s | 300.724 s | 299.97 s | 7,767 | 6,802 | 5,076 | 172.64 MB | 850.4 MB |
| **30 Minutes** | 1800.0 s | 1800.025 s | 1799.98 s | 53,903 | 53,689 | 53,156 | 1.202 GB | 289.2 MB |

---

## 2. Detailed Benchmark Results

### A. 10-Second Test (`recording_1795671554.mp4`)
- **Resolution**: 1600×900
- **Encoder**: Intel® Quick Sync Video H.264 Encoder MFT (`CLSID: 4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`)
- **Frame Accounting**:
  - WGC Delivered Frames: 473
  - Producer Accepted Frames: 473
  - Channel Queue Rejected: 0
  - Pacing Dropped Frames: 201 (60 Hz to 30 FPS decimation)
  - Media Foundation Submitted: 272
  - Media Foundation Encoded: 272
  - Total MP4 Packets (FFprobe): 299
- **Timing & Cadence**:
  - Container Duration: 9.97 s
  - Timeline PTS Duration: 9.981 s
  - Wall-Clock Duration: 10.198 s
  - Average Packet Interval: 0.033333 s (30.000 FPS)
  - Monotonicity: 100% strictly monotonic
- **Performance**:
  - Output Bitrate: 5,045 kbps
  - File Size: 6,294,668 bytes (6.00 MB)
  - Peak RAM Working Set: 374.84 MB
  - CPU Time: User 1,031 ms, Kernel 765 ms
  - Encoder Init / Finalize: 910.96 ms / 194.34 ms

### B. 60-Second Test (`recording_1795671604.mp4`)
- **Resolution**: 1600×900
- **Frame Accounting**:
  - WGC Delivered Frames: 2,173
  - Producer Accepted Frames: 2,173
  - Channel Queue Rejected: 0
  - Pacing Dropped Frames: 860
  - Media Foundation Submitted: 1,313
  - Media Foundation Encoded: 1,313
  - Total MP4 Packets (FFprobe): 1,799
- **Timing & Cadence**:
  - Container Duration: 59.97 s
  - Timeline PTS Duration: 59.951 s
  - Wall-Clock Duration: 60.037 s
  - Average Packet Interval: 0.033333 s (30.000 FPS)
  - Monotonicity: 100% strictly monotonic
- **Performance**:
  - Output Bitrate: 5,526 kbps
  - File Size: 41,414,548 bytes (39.50 MB)
  - Peak RAM Working Set: 1,004.89 MB
  - CPU Time: User 4,468 ms, Kernel 2,093 ms
  - Encoder Init / Finalize: 645.99 ms / 33.72 ms

### C. 5-Minute (300s) Test (`recording_1795672738.mp4`)
- **Resolution**: 1600×900
- **Frame Accounting**:
  - WGC Delivered Frames: 11,878
  - Producer Accepted Frames: 11,878
  - Channel Queue Rejected: 0
  - Pacing Dropped Frames: 5,076
  - Media Foundation Submitted: 6,802
  - Media Foundation Encoded: 6,802
  - Total MP4 Packets (FFprobe): 7,767
- **Timing & Cadence**:
  - Container Duration: 299.97 s
  - Timeline PTS Duration: 299.970 s
  - Wall-Clock Duration: 300.724 s
  - Average Packet Interval: 0.038620 s
  - Monotonicity: 100% strictly monotonic
- **Performance**:
  - Output Bitrate: 4,828 kbps
  - File Size: 181,026,611 bytes (172.64 MB)
  - Peak RAM Working Set: 850.48 MB
  - CPU Time: User 20,046 ms, Kernel 10,265 ms
  - Encoder Init / Finalize: 826.23 ms / 720.79 ms

### D. 30-Minute (1800s) Endurance Test (`recording_1795675365.mp4`)
- **Resolution**: 1600×900
- **Frame Accounting**:
  - WGC Delivered Frames: 106,845
  - Producer Accepted Frames: 106,845
  - Channel Queue Rejected: 0
  - Pacing Dropped Frames: 53,156
  - Media Foundation Submitted: 53,689
  - Media Foundation Encoded: 53,689
  - Total MP4 Packets (FFprobe): 53,903
- **Timing & Cadence**:
  - Container Duration: 1799.98 s (29.9997 minutes)
  - Timeline PTS Duration: 1799.971 s
  - Wall-Clock Duration: 1800.025 s
  - Average Packet Interval: 0.033393 s ($\approx 29.95$ FPS)
  - Monotonicity: 100% strictly monotonic (`True`)
- **Performance**:
  - Output Bitrate: 5,602 kbps
  - File Size: 1,260,451,878 bytes (1.202 GB)
  - Peak RAM Working Set: 289.26 MB
  - CPU Time: User 122,656 ms, Kernel 57,718 ms
  - Encoder Init / Finalize: 617.16 ms / 21.69 ms

---

## 3. Reliability & Lifecycle Verification

The automated lifecycle suite (`--test-lifecycle`) passed all 6 test scenarios:

1. **Basic Start → Stop**: 60 frames finalized, 2.00s duration, container verified.
2. **Start → Pause → Resume → Stop**: Active footage 3.03s (wall clock 4.62s); 1.5s pause duration cleanly excluded from playback timeline.
3. **Repeated Pause/Resume (Stress)**: 3 consecutive pause/resume cycles handled without pipeline stalls or audio/video drift.
4. **Start → Cancel**: Capture halted immediately, partial file deleted from disk, zero COM reference leaks.
5. **Consecutive Recording Sessions**: 3 back-to-back recording sessions completed without D3D11 device exhaustion or COM MTA errors.
6. **Immediate Stop during Acquisition**: Stopped within 150ms of start; finalized gracefully with 5 frames.

---

## 4. Hardware Encoding Validation

- **Selected MFT**: `Intel® Quick Sync Video H.264 Encoder MFT`
- **CLSID**: `4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`
- **Acceleration**: Full GPU hardware encoding enabled (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 1`).
- **Interop Path**: DXGI Surface Buffer interop (`MFCreateDXGISurfaceBuffer`) direct from D3D11 texture in GPU VRAM to encoder input.
- **CPU Readback**: 0% (textures remain resident in GPU VRAM; no `Map`/`Unmap` calls).
- **Power State Preservation**: Native Windows `SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)` active during recording.
