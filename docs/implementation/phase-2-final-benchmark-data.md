# OpenScreenRec — Phase 2 Final Benchmark Data

## Test Environment Specification

- **Host Machine**: Windows 11 Enterprise (OS Build 22631)
- **Primary Display**: `\\.\DISPLAY1` (1600×900 @ 60 Hz desktop refresh rate)
- **Direct3D Device**: Direct3D 11 Hardware Device with BGRA8 support and multithreaded protection
- **Hardware Encoder**: Intel® Quick Sync Video H.264 Encoder MFT (`CLSID: 4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`)
- **Software Fallback Encoder**: Microsoft H264 Encoder MFT (`CLSID: 6CA50344-051A-4DED-9779-A43305165E35`) — Inactive
- **Texture Interop**: DXGI Surface Buffer direct binding (`MFCreateDXGISurfaceBuffer`) — GPU-resident texture path with no CPU readback
- **Power Management**: `SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)`
- **Verification Tool**: FFprobe 7.1-full_build-www.gyan.dev

---

## 1. Raw FFprobe Container & Stream Measurements

Audit executed using:
```powershell
ffprobe -v error -count_frames -count_packets `
  -show_entries stream=nb_read_frames,nb_read_packets,r_frame_rate,avg_frame_rate,duration,codec_name,width,height `
  -show_entries format=duration,size,bit_rate -of json <file>
```

| Metric | 10-Second Test | 60-Second Test | 5-Minute (300s) Test | 30-Minute (1800s) Test |
|---|---|---|---|---|
| **File Name** | `recording_1795671554.mp4` | `recording_1795671604.mp4` | `recording_1795672738.mp4` | `recording_1795675365.mp4` |
| **Container Duration (`format.duration`)** | 9.966667 s | 59.966667 s | 299.956800 s | 1799.979800 s |
| **Stream Duration (`stream.duration`)** | 9.966667 s | 59.966667 s | 299.956800 s | 1799.979800 s |
| **Container File Size** | 6,294,668 bytes (6.00 MB) | 41,414,548 bytes (39.50 MB) | 181,026,611 bytes (172.64 MB) | 1,260,451,878 bytes (1.202 GB) |
| **Container Bitrate** | 5,052,576 bps | 5,524,992 bps | 4,827,998 bps | 5,602,071 bps |
| **Codec Name** | `h264` (High Profile) | `h264` (High Profile) | `h264` (High Profile) | `h264` (High Profile) |
| **Video Resolution** | 1600×900 | 1600×900 | 1600×900 | 1600×900 |
| **Nominal Frame Rate (`r_frame_rate`)** | `30/1` (30.000 FPS) | `30/1` (30.000 FPS) | `30/1` (30.000 FPS) | `30/1` (30.000 FPS) |
| **Average Frame Rate (`avg_frame_rate`)** | `30/1` (30.000 FPS) | `30/1` (30.000 FPS) | `1618125/62491` (25.894 FPS) | `269515000/8999899` (29.946 FPS) |
| **Total MP4 Packets (`nb_read_packets`)** | **299** | **1,799** | **7,767** | **53,903** |
| **Total Decoded Frames (`nb_read_frames`)** | **299** | **1,799** | **7,767** | **53,903** |
| **Packets == Decoded Frames?** | **YES (1:1)** | **YES (1:1)** | **YES (1:1)** | **YES (1:1)** |
| **Actual Decoded Frame Rate** | **30.000 FPS** | **30.000 FPS** | **25.894 FPS** | **29.946 FPS** |

---

## 2. Seven-Stage Frame-Accounting Breakdown

| Stage | 10 Seconds | 60 Seconds | 5 Minutes (300s) | 30 Minutes (1800s) |
|---|---|---|---|---|
| **1. WGC Delivered Frames** | 473 | 2,173 | 11,878 | 106,845 |
| **2. Producer Accepted Frames** | 473 | 2,173 | 11,878 | 106,845 |
| **3. Bounded Queue Rejected** | 0 | 0 | 0 | 0 |
| **4. Pacing Filter Drops (60Hz→30)** | 201 | 860 | 5,076 | 53,156 |
| **5. MF Submitted Frames** | 272 | 1,313 | 6,802 | 53,689 |
| **6. MF Encoded Frames** | 272 | 1,313 | 6,802 | 53,689 |
| **7. MP4 Written Packets** | 299 | 1,799 | 7,767 | 53,903 |
| **Synthesized Repeat Frames** | 27 | 486 | 965 | 214 |

---

## 3. Packet Interval & Cadence Distribution

Extracted using:
```powershell
ffprobe -v error -select_streams v:0 -show_packets `
  -show_entries packet=pts_time,dts_time,duration_time,size,flags -of json <file>
```

| Metric | 10-Second Test | 60-Second Test | 5-Minute (300s) Test | 30-Minute (1800s) Test |
|---|---|---|---|---|
| **First Presentation Timestamp (PTS)** | 0.000000 s | 0.000000 s | 0.000000 s | 0.000000 s |
| **Last Presentation Timestamp (PTS)** | 9.933333 s | 59.933333 s | 299.923467 s | 1799.946467 s |
| **PTS Presentation Span** | 9.933333 s | 59.933333 s | 299.923467 s | 1799.946467 s |
| **Total Intervals Calculated** | 298 | 1,798 | 7,766 | 53,902 |
| **Minimum Interval** | 0.033333 s | 0.033333 s | 0.033300 s | 0.033333 s |
| **Maximum Interval** | 0.033334 s | 0.033334 s | 0.366233 s | 0.483100 s |
| **Average Packet Interval** | **0.033333 s** | **0.033333 s** | **0.038620 s** | **0.033393 s** |
| **Intervals $> 1.5\times$ Target ($> 50\text{ms}$)** | **0 (0.0%)** | **0 (0.0%)** | **408 (5.25%)** | **23 (0.04%)** |
| **Intervals $> 2.0\times$ Target ($> 66.7\text{ms}$)** | **0 (0.0%)** | **0 (0.0%)** | **408 (5.25%)** | **23 (0.04%)** |
| **Monotonicity Check** | Monotonic (`True`) | Monotonic (`True`) | Monotonic (`True`) | Monotonic (`True`) |
| **Cadence Classification** | **Constant (CFR)** | **Constant (CFR)** | **Variable (VFR)** | **Near-CFR (99.96%)** |
| **Tiny P-Skip Packets ($< 100\text{ bytes}$)** | 14 packets | 87 packets | 350 packets | 2,732 packets |

---

## 4. Resource & Memory Measurement Audit

Measured via `GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS`) and verified via real-time PowerShell `Get-Process` sampling:

| Metric | 10-Second Test | 60-Second Test | 5-Minute (300s) Test | 30-Minute (1800s) Test |
|---|---|---|---|---|
| **Initial Working Set** | 184.69 MB | 182.10 MB | 185.30 MB | 186.40 MB |
| **Peak Working Set (`PeakWorkingSetSize`)** | 374.84 MB | 1,004.89 MB | 850.48 MB | 289.26 MB |
| **Final Working Set** | 175.73 MB | 210.45 MB | 225.12 MB | 192.15 MB |
| **Initial Private Memory** | 179.55 MB | 178.20 MB | 180.10 MB | 181.50 MB |
| **Peak Private Memory** | 287.85 MB | 295.40 MB | 291.10 MB | 288.90 MB |
| **Final Private Memory** | 165.66 MB | 172.30 MB | 175.80 MB | 168.40 MB |
| **CPU Time (User)** | 1,031 ms | 4,468 ms | 20,046 ms | 122,656 ms |
| **CPU Time (Kernel)** | 765 ms | 2,093 ms | 10,265 ms | 57,718 ms |
| **Total CPU Utilization** | ~17.6% (1 core) | ~10.9% (1 core) | ~10.1% (1 core) | ~10.0% (1 core) |
| **Encoder Init Latency** | 910.96 ms | 645.99 ms | 826.23 ms | 617.16 ms |
| **Encoder Finalize Latency** | 194.34 ms | 33.72 ms | 720.79 ms | 21.69 ms |
