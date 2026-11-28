# 00 - Reverse Engineering Scope, Objectives & Methodology

## 1. Project Background & Objective

This document defines the scope, legal boundaries, and reverse-engineering methodology used to analyze the **ScreenRec** desktop application on Windows 10 Pro. The ultimate objective of this project is to produce an exhaustive technical blueprint and architectural specification for engineering an **independent, free, open-source screen recorder** with equivalent or superior functionality.

### 1.1 Reference Product
- **Product Name:** ScreenRec
- **Vendor:** StreamingVideoProvider (SVP)
- **Official Portal:** [https://screenrec.com/screen-recorder/](https://screenrec.com/screen-recorder/)
- **Marketing Claims:** 
  - Free lightweight screen recorder for Windows, Linux, and macOS.
  - One-click screen capture, instant shareable link, screenshot annotation.
  - No watermarks, high framerate (up to 120 FPS claimed), 4K resolution support.
  - Webcam background removal/blur, system audio + microphone recording.
  - Real-time speech dictation, 2GB free cloud storage.

### 1.2 Local Target Artifact
- **Target Path:** `C:\Users\Dell\AppData\Local\StreamingVideoProvider\ScreenRec_app\screenrec.exe`
- **Application Version:** `5.1.51.0` (Product Build: `51`, Build Timestamp: `Nov 20 2026 10:57:44`)
- **Analysis Environment:** Windows 10 Pro 64-bit (Version 22H2, Build 19045), Intel x86-64 CPU, DirectX 11 / D3D11 graphics, WASAPI audio hardware.

---

## 2. Clean-Room Reverse Engineering & Legal Boundaries

To ensure complete legal compliance and protect the intellectual property integrity of the forthcoming open-source alternative, strict clean-room engineering rules have been enforced throughout this investigation:

1. **No Proprietary Decompilation or Source Extraction:**
   - No disassembly or decompilation was performed to reconstruct proprietary C++ source trees.
   - Analysis relied solely on observable runtime behavior, standard Portable Executable (PE) headers, import/export tables, local diagnostic logs, Windows Registry keys, SQLite database schemas, and unencrypted string tables.
2. **No Binary Patching or Tampering:**
   - The target executable and its accompanying DLLs were never modified, patched, or injected with code.
   - Digital signatures and file integrity remained untouched.
3. **No Circumvention of Access Controls or Authentication:**
   - No attempt was made to crack, bypass, or forge account credentials, license checks, or cryptographic tokens (such as the HMAC `param_mac` in `parameters`).
   - The cloud upload API was not probed, fuzzed, or subjected to unauthorized traffic.
4. **No Asset Piracy:**
   - Proprietary UI graphics, brand logos, custom vector icons, and cloud tokens will not be reused in the replacement project. The replacement application will feature 100% original branding, UI layout, and iconography.

---

## 3. Investigation Methodology & Capabilities

The investigation was structured around systematic forensic inspection layers using native Windows tools, Python standard library scripts, and the Reverse-Engineer-Anything (REA) methodology:

```mermaid
flowchart TD
    A["Target Binary & Directory<br/>(ScreenRec_app)"] --> B["PE & Static Inspection"]
    A --> C["Forensic Runtime Log Analysis"]
    A --> D["Storage & Registry Analysis"]
    A --> E["Machine Learning & Media Probing"]

    B --> B1["PE Header & Machine Architecture"]
    B --> B2["Import Address Table (IAT) Resolution"]
    B --> B3["Section Headers & String Filtering"]

    C --> C1["Lifecycle Events ([main], [AC], [UIC])"]
    C --> C2["Media Pipeline Logs ([MUX], [DAH], [VTEST])"]
    C --> C3["Network & Updater Logs ([FW], [UP])"]

    D --> D1["SQLite Schema (screenrec.sqlite)"]
    D --> D2["Registry Analysis (HKCU\\Software\\...)"]
    D --> D3["Local Media Records (Records/ dir)"]

    E --> E1["ONNX Model Weights & DirectML"]
    E --> E2["FFmpeg Filter Declarations (ddagrab)"]
    E --> E3["Audio Device Backends (WASAPI)"]

    B1 & B2 & B3 & C1 & C2 & C3 & D1 & D2 & D3 & E1 & E2 & E3 --> F["Comprehensive Technical Blueprint<br/>(docs/reverse-engineering/)"]
```

### 3.1 Verification Taxonomy
Every architectural claim and finding across these documents is labelled with an empirical confidence level:
- **[VERIFIED]:** Verified through direct forensic observation (e.g. log output, SQLite row, IAT symbol, or exact string match).
- **[INFERRED]:** Logically deduced from industry standard behavior of identified third-party libraries (e.g., Qt Quick scene graph, FFmpeg `av_interleaved_write_frame`).
- **[UNKNOWN / EXCLUDED]:** Server-side behavior, proprietary cloud algorithms, or encrypted token contents outside clean-room scope.

---

## 4. Documentation Index

The deliverables of this investigation are structured into eight standalone technical specifications:

1. [00-scope.md](file:///docs/reverse-engineering/00-scope.md): Scope, boundaries, and methodology.
2. [01-feature-matrix.md](file:///docs/reverse-engineering/01-feature-matrix.md): Exhaustive feature audit comparing marketing claims vs implementation.
3. [02-application-architecture.md](file:///docs/reverse-engineering/02-application-architecture.md): Executable anatomy, Qt 6 ViewModel hierarchy, and thread model.
4. [03-ui-and-user-flows.md](file:///docs/reverse-engineering/03-ui-and-user-flows.md): Interaction flows, floating toolbar, region selector, and editor.
5. [04-recording-and-audio.md](file:///docs/reverse-engineering/04-recording-and-audio.md): DXGI `ddagrab` pipeline, hardware encoding, and WASAPI audio mixing.
6. [05-storage-and-cloud.md](file:///docs/reverse-engineering/05-storage-and-cloud.md): SQLite schema, registry parameters, chunked uploader, and local media.
7. [06-evidence-and-limitations.md](file:///docs/reverse-engineering/06-evidence-and-limitations.md): Forensic proof points, log snippets, binary evidence, and known unknowns.
8. [07-independent-implementation-plan.md](file:///docs/reverse-engineering/07-independent-implementation-plan.md): Complete technical blueprint and phased plan for building the replacement.
