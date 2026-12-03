# OpenScreenRec — Architecture & Implementation Documentation

This directory contains the architecture, engineering specifications, audit trails, and benchmark verification reports for the OpenScreenRec clean-room open-source screen recorder on Windows.

---

## Documentation Index

### Phase 9 — Windows Packaging, Installation & Distribution (Steps 9.1–9.4 Implemented; Pending CI & Clean-VM Acceptance)
- **[Phase 9: Final Acceptance & Release Verification Report](./implementation/phase-9-final-acceptance.md)**  
  *Verification status (`PENDING CI & CLEAN-VM ACCEPTANCE`), local Windows 10 22H2 (`19045.6466`) regression (`12` UI tests, `123` Rust tests, hardware CLI suites, isolated space-path ZIP & future-schema preservation), and remaining `.github/workflows/release.yml` MSVC `+crt-static` / Inno Setup 7.1.1 / Windows 11 & 10 VM acceptance gates.*
- **[Phase 9: Windows Packaging, Installation & Distribution Architecture](./implementation/phase-9-windows-packaging.md)**  
  *Implementation & packaging specification for OpenScreenRec `0.2.0`: Step 9.1 (Windows `.ico`, `PerMonitorV2` manifest, `VERSIONINFO`, GUI subsystem + CLI console attachment, tray icon integration, startup error dialogs), Step 9.2 (`Local\OpenScreenRecSingleInstance` session-scoped mutex, bounded shutdown, `%LOCALAPPDATA%\OpenScreenRec\logs` rotating file logger with token/ticket redaction, `%LOCALAPPDATA%\OpenScreenRec\edge-profile`, `schema_version = 1` config migration & future-schema preservation), Step 9.3 (`scripts/package-windows.ps1` staging + no-installer ZIP + `SHA256SUMS.txt` and `installer/openscreenrec.iss` for Inno Setup 7.1.1 x64), and Step 9.4 (`.github/workflows/release.yml` & acceptance tracking).*

### Phase 8 — Basic Video Editor & Non-Destructive Trimming (Complete & Accepted)
- **[Phase 8: Final Hardware Verification, End-to-End Acceptance & Regression Closure](./implementation/phase-8-final-acceptance.md)**  
  *Final Phase 8 closure report (`ACCEPTED` on Windows + Intel(R) HD Graphics Family): live WGC + WASAPI + integrated webcam PiP + 4× pause/resume recording trimmed end-to-end via Microsoft Edge App Mode (`?modal=library`) and `VideoEditorModal`, real Intel Quick Sync encoder MFT confirmation vs software fallback telemetry (`d3d11_aware`, `dxva_d3d9_aware`, `dxva_activation = Unknown`), `0.00 ms` external FFprobe/FFmpeg A/V marker sync offset, AAC-LC startup attenuation & 1024-sample padding documentation, SHA-256 source immutability, concurrency/lock/cancellation safety, and full workspace reconciliation (`110` passing Rust tests + `12` passing UI tests).*
- **[Phase 8: Basic Video Editor & Non-Destructive Trimming Architecture](./implementation/phase-8-video-editor.md)**  
  *Revised design specification (design review only; no code modified): native Edge `<video>` preview using short-lived read-only stream tickets + `GET`/`HEAD` HTTP `206 Partial Content` Range streaming, `[start, end)` `100ns` VFR timestamp model, Stream-Copy vs Native Windows Media Foundation GPU-accelerated frame-accurate re-encoding (`IMFSourceReader` + `Mp4VideoEncoder` with explicit `MF_TRANSCODE_CONTAINERTYPE` & HW/SW MFT selection logging), pre-encode PCM slicing & AAC access-unit/priming distinction, same-volume `.partial.mp4` staging & scanner exclusion, single-export job/source lock concurrency rules, `VideoEditorModal` UI, and 7-step implementation plan.*

### Phase 7 — Webcam Capture & GPU Picture-in-Picture Overlay
- **[Phase 7 Step 6: Final Webcam Reliability, Stress Testing & Hardware Acceptance](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-7-final-webcam-reliability.md)**  
  *Final Phase 7 acceptance report (`VERIFIED`): pause/resume QPC timeline hardening, sleep-overshoot pool contention telemetry and root-cause analysis, 25× preview cycles, 10× consecutive webcam recordings, visual geometry/scaling/audio MP4 verification, 10 Hz live preview performance benchmark, 3× paired 60s + 5-minute hardware benchmarks, and complete Phases 1–7 regression verification.*
- **[Phase 7: Webcam Capture & GPU Picture-in-Picture Overlay Architecture](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-7-webcam-overlay.md)**  
  *Windows Media Foundation camera enumeration & format negotiation, CPU-mediated asynchronous RGB32 frame acquisition with true buffer stride and row pitch handling, dedicated 4-texture D3D11 compositor output pool with `IMFDXGIBuffer::SetUnknown` lifetime binding, serialized immediate context GPU execution, Direct3D 11 HLSL PiP shader pipeline (center-square aspect ratio crop for circular masking, rounded-rectangle SDF, subtle anti-aliased border, horizontal mirroring), common QPC recording timeline synchronization, unified `CameraSessionCoordinator` arbitraging Settings preview vs recording ownership, authenticated loopback webcam/preview REST & SSE APIs, React Webcam Settings tab & live preview, native/React floating toolbar & tray controls, and hardware verification suite (`--test-webcam`, `--test-webcam-record`, `--test-webcam-ui`).*

---

### Phase 6 — Screenshot Capture, Export & Screenshot Library
- **[Phase 6: Screenshot Capture, Export & Screenshot Library Architecture](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-6-screenshot-capture.md)**  
  *Multi-mode screen capture (Primary Display, Multi-Monitor Virtual Desktop, Custom Region), GPU-accelerated single-frame Windows Graphics Capture (WGC) with D3D11 staging readback and GDI desktop fallback, native lossless 32-bit RGBA PNG container encoding (deflate compression, Adler-32 / CRC32 integrity), dedicated `OpenScreenRec/Screenshots/` directory with collision-resistant timestamp naming and atomic writes, Windows Clipboard `CF_DIB` format integration (in-memory and via IShellItemImageFactory), React desktop library segmented tab switcher (`Recordings` vs `Screenshots`), image previews, copy/open/reveal/rename/delete workflows, dedicated Screenshots configuration tab, and verified zero-interference with active video recording sessions.*

---

### Phase 5 — Recording Settings, Quality Profiles & User Preferences
- **[Phase 5: Recording Settings, Quality Profiles & User Preferences Architecture](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-5-recording-settings.md)**  
  *Configurable video framerates (15, 24, 30, 60 FPS), resolution scaling profiles (Original, 1080p, 720p), H.264 quality presets (Low, Balanced, High, Custom), encoder preference selection (Auto, Hardware, Software), mouse cursor capture toggle, Win32 native directory browser integration, global hotkey remapping & collision validation, embedded loopback HTTP/SSE security hardening with Host/Origin/Token verification, atomic configuration persistence to `%APPDATA%\OpenScreenRec\config.json`, and hardware `ffprobe` verification.*

---

### Phase 4 — Recording Library & Local Recording Management
- **[Phase 4: Recording Library & Local Recording Management Architecture](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-4-recording-library.md)**  
  *Local-first discovery engine, MP4 atom metadata extraction, native Windows thumbnail generation, secure file operations (play, reveal, rename, delete), desktop shell floating toolbar integration, and React Edge App Mode Recording Library UI.*

---

### Phase 3 — Audio Subsystem, AAC Encoding, Multiplexing & A/V Synchronization
- **[Phase 3 Step 6: Final Audio Reliability, Stress Testing & Phase Closure](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-final-audio-reliability.md)**  
  *Final multi-duration stress testing (10s, 60s, 300s), AAC lookahead priming reconciliation, decoded A/V synchronization, pause/resume verification, lifecycle audits, and formal Phase 3 closure.*
- **[Phase 3 Step 5: Audio Device Selection, Controls & Dynamic Hot-Plugging](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-audio-device-management.md)**  
  *WASAPI device enumeration, IMMNotificationClient dynamic hot-plug subscriptions, fallback validation, volume/gain controls, silence synthesis during disconnection, Settings window Edge App Mode integration, and UI event bridge resolution.*
- **[Phase 3 Step 4.2: Physical Clock Drift Measurement & Adaptive Compensation](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-audio-clock-drift.md)**  
  *Long-duration linear regression audit of physical WASAPI device clocks vs system QPC oscillator.*
- **[Phase 3 Step 4.1: Synchronization Evidence Audit & Drift Investigation](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-audio-sync-audit.md)**  
  *Detailed container atom inspection, packet distribution analysis, and timestamp audit across long runs.*
- **[Phase 3 Step 4: A/V Synchronization & Timeline Reliability](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-audio-sync-validation.md)**  
  *Common QPC timeline architecture, pause/resume gating, and stop boundary synchronization.*
- **[Phase 3 Step 3: Media Foundation AAC Encoding & MP4 Multiplexing](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-aac-encoding.md)**  
  *Media Foundation AAC-LC audio stream configuration, fixed 1024-frame block accumulation, and multiplexing.*
- **[Phase 3 Step 2: Audio Normalization, Resampling & Mixing](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-audio-mixing.md)**  
  *Stereo 48 kHz float32 channel normalization, SSE2 soft limiting, and bandlimited sinc/linear resampling.*
- **[Phase 3 Step 1: Native WASAPI Audio Capture Architecture](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-3-audio-architecture.md)**  
  *WASAPI shared/exclusive microphone capture, system loopback capture, and thread-safe audio queues.*

---

### Phase 2 — Video Pipeline, Direct3D 11 & Media Foundation H.264
- **[Phase 2 Final Benchmark Verification](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-final-verification.md)**
- **[Phase 2 Corrected Benchmarks](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-corrected-benchmarks.md)**
- **[Phase 2 Hardware Encoding](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-hardware-encoding.md)**
- **[Phase 2 Encoder Activation Proof](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-encoder-activation-proof.md)**
- **[Phase 2 Memory Reconciliation](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-memory-reconciliation.md)**
- **[Phase 2 Reliability Report](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-reliability-report.md)**
- **[Phase 2 Performance Report](file:///C:/Users/Dell/Desktop/New%20folder/docs/implementation/phase-2-performance-report.md)**

---

### Phase 1 — Reverse Engineering & Clean-Room Architecture
- **[Reverse Engineering Analysis](file:///C:/Users/Dell/Desktop/New%20folder/docs/reverse-engineering/)**
