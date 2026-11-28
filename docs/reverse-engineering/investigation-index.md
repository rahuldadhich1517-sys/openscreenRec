# ScreenRec Windows Reverse Engineering Investigation

## Executive Summary

This investigation represents a lawful, empirical, evidence-based reverse-engineering analysis of the installed Windows desktop application **ScreenRec** (developed by StreamingVideoProvider). The target executable examined is `screenrec.exe` (Version `5.1.51.0`), located at:
`C:\Users\Dell\AppData\Local\StreamingVideoProvider\ScreenRec_app\screenrec.exe`

The primary objective is to analyze the system architecture, media capture mechanisms, audio/video pipelines, settings storage, and external dependencies of ScreenRec to inform the clean-room specification and architectural design of an independent, free, and open-source screen recording alternative.

> [!IMPORTANT]
> **Clean-Room Compliance Notice:**
> - No proprietary source code was extracted or decompiled into source trees.
> - No binaries were modified, patched, or cracked.
> - No authentication, licensing, or DRM mechanisms were bypassed.
> - No copyrighted graphics, fonts, or proprietary cloud tokens are reused.
> - All observations are derived strictly from runtime logs, standard PE header analysis, static string inspection, SQLite database schema auditing, and Windows Registry inspection.

---

## Target Artifact Overview

| Property | Value / Evidence |
| :--- | :--- |
| **Product Name** | ScreenRec |
| **Vendor** | StreamingVideoProvider |
| **Version** | `5.1.51.0` (Build date: Nov 20 2026 10:57:44) |
| **Binary Architecture** | PE32+ (64-bit AMD64 / x86_64) |
| **Binary Subsystem** | Windows GUI |
| **Core UI Framework** | Qt 6.5+ (Qt Quick, QML, QtWebEngineCore Chromium embed) |
| **Media Processing** | FFmpeg 6.0 (`avcodec-60`, `avdevice-60`, `avfilter-9`, `avformat-60`, `avutil-58`) |
| **Video Ingestion** | FFmpeg `ddagrab` (DXGI Desktop Duplication API) with `gdigrab` fallback |
| **Video Encoding** | Hardware MFT `h264_mf` (Intel QSV, NVIDIA NVENC, AMD AMF), fallback to `libopenh264`, `libx264` |
| **Audio Pipeline** | Windows Audio Session API (WASAPI) with WebRTC APM and RNNoise AI noise reduction |
| **Webcam / Virtual BG** | DirectShow/MediaFoundation webcam + ONNX Runtime (`MediaPipe_Selfie_Segmentation_float32.onnx`) with DirectML |
| **Local Storage** | SQLite 3 (`screenrec.sqlite`) + Windows Registry (`HKCU\Software\StreamingVideoProvider\screenrec`) |
| **Telemetry & Crash** | Sentry Native SDK (`sentry.dll`) + Google Crashpad (`crashpad_handler.exe`) |

---

## Investigation Methodology & Tooling

The analysis utilized native Windows capabilities, Python standard library diagnostics, and non-invasive inspection procedures:

1. **Portable Executable (PE) Structural Parsing:**
   - Evaluated DOS and COFF file headers, section tables (`.text`, `.rdata`, `.data`, `.pdata`, `.rsrc`), machine types, and linker characteristics.
   - Parsed PE Import Address Tables (IAT) to identify native Win32 APIs, COM interfaces (DXGI, WASAPI), and exported symbols.
2. **Dynamic Runtime Log Inspection:**
   - Analyzed local execution trace logs generated in `AppData\Local\StreamingVideoProvider\screenrec\LOG_*.log`.
   - Mapped internal component identifiers: `[SettingsManager]`, `[AC]` (AppController), `[UIC]` (UIController), `[MUX]` (ffmpegEncode), `[VTEST]` (vcodectest), `[DAH]` (Dictation Audio Handler), `[SIP]` (ScreenshotImageProvider), `[RS]` (RegionSelect), and `[UP]` (UploadQueue).
3. **Storage & Configuration Forensics:**
   - Audited the local SQLite database (`screenrec.sqlite`) inspecting schemas (`files`, `segments`, `deletion_queue`, `parameters`).
   - Inspected `HKCU\Software\StreamingVideoProvider\screenrec` registry keys to identify persisted runtime flags, device tokens, and hotkey keycodes.
4. **Static Binary String Analysis:**
   - Filtered ASCII and wide string literals in `screenrec.exe` and `vcodectest.exe` for FFmpeg filter declarations, network URLs, API signatures, and viewmodel class names.
5. **Machine Learning Model Inspection:**
   - Examined bundled ONNX neural network weights in `assets/models/MediaPipe_Selfie_Segmentation_float32.onnx` paired with DirectML and ONNX Runtime.

---

## Documentation Structure

The documentation of this reverse-engineering investigation is divided into five dedicated reference documents:

1. [Application Architecture](file:///docs/reverse-engineering/application-architecture.md)
   - Executable structure, UI architecture, C++ ViewModel layer, floating bubble widget, and thread model.
2. [Feature Inventory](file:///docs/reverse-engineering/feature-inventory.md)
   - Exhaustive breakdown of screen recording, screenshots, audio mixing, webcam background blur, dictation, cloud sync, and update mechanisms.
3. [Recording Workflow](file:///docs/reverse-engineering/recording-workflow.md)
   - Step-by-step trace of the screen recording and screenshot capture pipelines, FFmpeg `ddagrab` filters, encoder selection via `vcodectest.exe`, and MP4 muxing.
4. [Dependencies & Libraries](file:///docs/reverse-engineering/dependencies.md)
   - Complete inventory of dynamic libraries, third-party frameworks, licensing obligations (GPL/LGPL/MIT), and alternatives for an independent build.
5. [Evidence & Findings](file:///docs/reverse-engineering/evidence-and-findings.md)
   - Raw empirical evidence, log extracts, registry tables, database schemas, verified facts vs unknowns, and recommendations for an independent open-source replacement.

---

## Confidence Ratings & Unknown Disclosures

Every finding in this report is assigned a confidence rating:
- **High Confidence (Verified Fact):** Directly corroborated by runtime logs, PE import tables, registry keys, and SQLite schema outputs.
- **Medium Confidence (Inferred Finding):** Supported by strong binary string evidence, known library behaviors, and configuration patterns, but without direct execution trace.
- **Low Confidence / Unknown:** Areas where server-side logic, proprietary network protocols, or encrypted tokens prevent definitive conclusions.

| Area | Confidence | Status & Notes |
| :--- | :--- | :--- |
| PE Architecture & Compilers | **High** | Verified 64-bit AMD64, MSVC runtime, Qt 6.5+ shared linkage. |
| UI Framework & QML Models | **High** | Corroborated via `qmlRegisterType` logs and QML file trees. |
| Video Capture Mechanism | **High** | Verified FFmpeg `ddagrab` string: `ddagrab=video_size=%s:offset_x=%d...`. |
| Video Encoders & HW Accel | **High** | Verified via `vcodectest.exe` log output (`h264_mf`, `libopenh264`, `libx264`). |
| Audio Capture (Mic & System) | **High** | Corroborated by `wasapiAudioCapture`, WASAPI loopback, and WebRTC APM logs. |
| Webcam AI Background Blur | **High** | Corroborated by ONNX model file and `PersonSegmentation` class references. |
| Settings & DB Storage | **High** | Corroborated by direct SQLite schema inspection and Registry enum. |
| Cloud Chunking & Streaming | **Medium** | Segment upload schema identified; exact proprietary server protocol unexecuted. |
| Encrypted Parameters (`uq_state`)| **Low / Unknown** | Stored in SQLite `parameters` as encrypted blob + HMAC SHA-256; internal key unknown. |
