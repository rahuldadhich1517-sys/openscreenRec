# OpenScreenRec — Phase 3 Step 1: Native WASAPI Audio Subsystem Architecture

**Date**: 2026-11-26  
**Status**: COMPLETE & VERIFIED ON HOST HARDWARE  
**Component**: `crates/audio` (`screenrec-audio`)

---

## 1. Executive Summary

Phase 3 Step 1 establishes OpenScreenRec's native Windows WASAPI audio subsystem. Implemented inside a modular crate (`crates/audio`), the subsystem provides low-latency, event-driven audio acquisition for both microphone input and desktop/system audio loopback using pure Rust Windows APIs (`windows = "0.58"`).

All audio capture operates without third-party audio runtimes, external DLLs, or telemetry. Existing Phase 2 video capture, hardware encoder MFT integration, and MP4 muxing pipelines remain completely intact with zero regressions verified.

---

## 2. Architecture & Design Principles

```
                          +------------------------------------------+
                          |        IMMDeviceEnumerator (MTA)         |
                          +------------------------------------------+
                                     /                    \
                                    /                      \
            eCapture (Input)       /                        \      eRender (Output)
                                  v                          v
             +-----------------------+              +-----------------------+
             |   Microphone Device   |              | System Audio Endpoint |
             | (Realtek / Intel HDA) |              |   (Speakers / HP)     |
             +-----------------------+              +-----------------------+
                         |                                      |
                         | IAudioClient                         | IAudioClient
                         v                                      v
       [AUDCLNT_STREAMFLAGS_EVENTCALLBACK]    [AUDCLNT_STREAMFLAGS_LOOPBACK | EVENTCALLBACK]
                         |                                      |
                         v                                      v
             +-----------------------+              +-----------------------+
             |    Capture Worker     |              |   Loopback Worker     |
             |   (Dedicated Thread)  |              |  (Dedicated Thread)   |
             +-----------------------+              +-----------------------+
                         \                                      /
                          \        AudioPacket (Bounded Queue) /
                           \                                  /
                            v                                v
                  +----------------------------------------------------+
                  |               AudioCaptureSession                  |
                  |     - Device position & QPC High-Res Timestamps    |
                  |     - Silence flag & Discontinuity handling        |
                  |     - Zero-allocation buffer pass-through          |
                  +----------------------------------------------------+
                                           |
                                           v
                  [Phase 3 Step 2: Normalization, Mixing & AAC Encoder]
```

### Key Architectural Decisions:
1. **Preserve Native Formats**: The capture layer does *not* force software resampling at capture time. Devices deliver their native mix formats (e.g., 44.1 kHz on mic, 48 kHz on speakers). Normalization and resampling belong to Step 2.
2. **Event-Driven WASAPI Shared Mode**: Uses `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` with a dedicated Win32 event (`CreateEventW`). Worker threads sleep on `WaitForSingleObject` with zero busy-waiting.
3. **Quiescent Loopback Protection**: Windows shuts down loopback events when desktop audio is completely silent. The worker uses a 50ms wait timeout, preventing deadlocks or thread hangs during idle desktop periods.
4. **QPC & Device Position Timestamping**: Every audio packet captures both WASAPI's internal `pu64deviceposition` and `pu64qpcposition` (in 100ns units), cross-anchored with `QueryPerformanceCounter` and `QueryPerformanceFrequency` for synchronization with Windows Graphics Capture video frames.
5. **Thread Model & COM Isolation**: Capture workers initialize their own MTA COM apartment via `CoInitializeEx(None, COINIT_MULTITHREADED)` and uninitialize on shutdown.

---

## 3. Subsystem Modules & Implementation

### 3.1 Device Enumeration (`crates/audio/src/device.rs`)
- **APIs**: `IMMDeviceEnumerator`, `IMMDeviceCollection`, `IMMDevice`, `IPropertyStore`.
- **Enumeration**:
  - `enumerate_devices(AudioDeviceType::Microphone)`: Queries `eCapture` endpoints with `DEVICE_STATE_ACTIVE`.
  - `enumerate_devices(AudioDeviceType::SystemAudio)`: Queries `eRender` endpoints with `DEVICE_STATE_ACTIVE`.
- **Friendly Name Extraction**: Reads `PKEY_DEVICE_FRIENDLY_NAME` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, PID 14) from the device's property store (`STGM_READ`).
- **Format Inspection**: Activates `IAudioClient` and queries `GetMixFormat()` to inspect the device's native `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` structure.

### 3.2 Capture Engine (`crates/audio/src/capture.rs`)
- **Microphone Capture**:
  - `Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, duration_hns, 0, mix_format, None)`.
- **System Audio Loopback**:
  - `Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, duration_hns, 0, mix_format, None)`.
- **Buffer Reading**:
  - `IAudioCaptureClient::GetNextPacketSize` drains all pending packets on each event signal.
  - `IAudioCaptureClient::GetBuffer` extracts sample pointer, frame count, buffer flags, device position, and QPC position.
  - Silent packets (`AUDCLNT_BUFFERFLAGS_SILENT`) are detected and zero-filled.
  - Samples are released immediately via `IAudioCaptureClient::ReleaseBuffer`.
- **Bounded Bounded Queue**: Dispatches `AudioPacket` through `crossbeam_channel::bounded`. Full queue drops non-critically to prevent unbounded RAM growth.

### 3.3 Dynamic Device Notifications (`crates/audio/src/notification.rs`)
- Implements `IMMNotificationClient` COM interface using Rust's `#[windows::core::interface]` and `#[windows::core::implement]`.
- Listens for:
  - `OnDeviceStateChanged` (Active, Disabled, Unplugged, NotPresent).
  - `OnDeviceAdded` / `OnDeviceRemoved`.
  - `OnDefaultDeviceChanged` (Default mic or default playback changed by user).
  - `OnPropertyValueChanged`.
- Pushes events over a non-blocking `crossbeam_channel::Receiver<DeviceNotification>` for reactive UI updates.

### 3.4 Core Types (`crates/audio/src/types.rs`)
- `AudioDeviceType`: `Microphone`, `SystemAudio`.
- `AudioDeviceState`: `Active`, `Disabled`, `NotPresent`, `Unplugged`.
- `AudioFormat`: `channels`, `sample_rate`, `bits_per_sample`, `block_align`, `avg_bytes_per_sec`, `is_float`.
- `AudioTimestamp`: `device_position`, `qpc_100ns`, `raw_qpc`, `qpc_frequency`.
- `AudioPacketFlags`: `is_silent`, `is_data_discontinuity`, `is_timestamp_error`.
- `AudioPacket`: Raw sample buffer, format metadata, frame count, timestamp, flags, stream type.
- `AudioCaptureStats`: Packet count, frame count, byte count, silent packet count, discontinuities, duration.

---

## 4. Hardware Validation Results

Validation was conducted on the host system (`Intel hardware, Realtek / High Definition Audio`):

### 4.1 Device Enumeration (`--test-audio-devices`)
```text
[1] Microphones & Capture Endpoints:
    [1] [DEFAULT] "Microphone (High Definition Audio Device)" (Microphone (Capture)) - Active 
        Format: 44100 Hz, 2-ch, 32-bit IEEE_FLOAT (352800 B/s) 
        ID: {0.0.1.00000000}.{25e435c8-06f2-4ee5-a94f-2b7883352a1e}

[2] Playback & System Audio Loopback Endpoints:
    [1] [DEFAULT] "Speakers (High Definition Audio Device)" (System Audio (Loopback)) - Active 
        Format: 48000 Hz, 2-ch, 32-bit IEEE_FLOAT (384000 B/s) 
        ID: {0.0.0.00000000}.{f50bb549-6546-4c4c-aeda-44b664e1db7e}
```

### 4.2 Microphone Capture Verification (`--test-audio-capture 5`)
- **Format**: 44,100 Hz, 2 channels, 32-bit IEEE Float.
- **Duration**: 5.026s wall-clock.
- **Captured Packets**: 489 packets.
- **Captured Frames**: 219,072 frames (219,072 / 44,100 = 4.9676s audio duration).
- **Captured Bytes**: 1,752,576 bytes.
- **Cadence**: Exactly ~10.158 ms per packet (448 frames/packet).
- **Discontinuities**: 1 (stream initialization), 0 during steady capture.
- **Packet Loss**: 0 dropped packets.

### 4.3 System Audio Loopback Verification (`--test-audio-capture 5` with live sound)
- **Format**: 48,000 Hz, 2 channels, 32-bit IEEE Float.
- **Duration**: 5.135s wall-clock.
- **Captured Packets**: 45 packets.
- **Captured Frames**: 21,600 frames (480 frames/packet = 10.0 ms per packet).
- **Captured Bytes**: 172,800 bytes.
- **Silent Packets**: 36 (quiescent desktop audio correctly handled with `AUDCLNT_BUFFERFLAGS_SILENT`).
- **Sound Payloads**: 9 packets containing live waveform data from `chimes.wav`.
- **Hanging / Deadlock**: None; 50ms wait timeout cleanly exits when idle.

### 4.4 Automated Test Suite (`cargo test -p screenrec-audio`)
```text
running 5 tests
test test_audio_format_calculations ... ok
test test_audio_packet_flags ... ok
test test_device_enumeration ... ok
test test_default_device_query ... ok
test test_audio_capture_lifecycle ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.37s
```

### 4.5 Video Pipeline Regression Test (`--test-record 3`)
```text
===========================================================
 TEST RECORDING VERIFICATION SUCCESSFUL                   
 Output File: "C:\Users\Dell\Videos\OpenScreenRec\recording_1795682732.mp4"
 --- Frame Accounting Breakdown ---
  1. WGC Delivered Frames:     180
  2. Producer Accepted Frames:  180
  3. Queue Rejected Frames:    0
  4. Pacing Dropped Frames:    90 (60Hz -> 30FPS filter)
  5. MF Submitted Frames:      90
  6. MF Encoded Frames:        90
 --- Duration & Cadence ---
  Timeline PTS Duration:       3.000s
  Frame-Derived Duration:      3.000s
  Average FPS:                 30.00 fps
  Peak RAM Working Set:        234.92 MB
  Encoder Init / Finalize:     431.64 ms / 3.54 ms
===========================================================
```
*Zero regressions across all existing capture and video encoding pipelines.*

---

## 5. Next Steps: Phase 3 Step 2

With native WASAPI capture and device discovery verified, Step 2 will implement:
1. **Audio Format Normalization**:
   - Convert heterogeneous inputs (e.g. 44.1 kHz mic and 48 kHz speaker) into standard 48,000 Hz 32-bit float stereo.
   - High-quality linear / sinc resampling with minimal phase distortion.
2. **Audio Mixing**:
   - Time-aligned sample mixing of microphone and loopback streams.
   - Independent volume sliders and mute toggles for mic and desktop audio.
   - Soft clipping / limiter to prevent 0 dBFS clipping when summing signals.
3. **A/V Presentation Clock Synchronization**:
   - Aligning QPC presentation timestamps between Windows Graphics Capture video frames and WASAPI audio packets.
