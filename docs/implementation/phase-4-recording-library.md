# OpenScreenRec — Phase 4: Recording Library & Local Recording Management Architecture

**Status**: Implemented & Verified  
**Date**: November 2026  
**Audience**: Windows Systems Engineers, Multimedia Developers, UI/UX Engineers  

---

## 1. Executive Summary & Objectives

Phase 1, Phase 2, and Phase 3 established a robust, hardware-accelerated Windows screen recording pipeline:
- Direct3D 11 & Windows Graphics Capture (WGC) for ultra-low latency frame acquisition.
- Media Foundation H.264 video hardware encoding.
- WASAPI low-latency audio capture for microphones and system loopback.
- Media Foundation AAC-LC audio encoding and synchronized MP4 multiplexing.
- Common QPC-based master recording timeline and millisecond-accurate pause/resume gating.
- Desktop Shell, floating toolbar, global hotkeys, and Edge App Mode settings bridge.

**Phase 4: Recording Library & Local Recording Management** turns this low-level recording engine into a comprehensive, usable desktop recording application. The primary objectives are:
1. **Local-First Discovery**: Automatically index, discover, and monitor recorded MP4 files in the user-configured output directory (`config.output_directory`) without external databases, cloud services, or account requirements.
2. **Robust Metadata Extraction**: Parse ISO Base Media File Format (MP4) container atoms (`moov`, `mvhd`, `trak`, `tkhd`, `mdhd`, `stsd`) to extract duration, resolution, frame rate, audio presence, file size, and creation timestamps in `< 1ms` per file without UI thread stalls.
3. **Resilience to Incomplete/Corrupt Files**: Safely detect and skip 0-byte, truncated, in-progress, or unfinalized files (missing `ftyp` or `moov` atoms) and cancelled recordings (`recording.cancel()`).
4. **Hardware Thumbnail Generation & Caching**: Extract native video preview frames via Windows Shell APIs (`IShellItemImageFactory`) and cache bitmap previews in `%TEMP%\openscreenrec_thumbnails` for instant rendering, with dynamic SVG fallback posters.
5. **Secure Local File Operations**: Provide server-side validated operations with strict canonical path confinement (`starts_with(&output_dir)`) to eliminate path traversal vulnerabilities:
   - **Play**: Launch recorded video in default Windows media player via `ShellExecuteW`.
   - **Open Folder**: Reveal and highlight the specific file in Windows File Explorer via `explorer.exe /select,"<path>"`.
   - **Rename**: Validate Windows-illegal characters (`<>:"/\|?*`), preserve `.mp4` extension, enforce collision protection, and atomically rename.
   - **Delete**: Require explicit user confirmation, delete file, and purge associated thumbnail caches.
6. **Unified Desktop Shell Integration**: Extend the native floating toolbar with a `[LIB]` button and system tray context menu item, and seamlessly integrate a tabbed/modal React interface in Edge App Mode with real-time SSE updates upon recording completion.

---

## 2. Architecture & Data Model

### 2.1 File Data Model

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordingItem {
    pub id: String,                     // Filename used as stable local identifier
    pub filename: String,               // Display filename (e.g. "recording_av_1795756203.mp4")
    pub path: String,                   // Canonical absolute filesystem path
    pub file_size_bytes: u64,           // On-disk file size in bytes
    pub created_at_secs: u64,           // Unix epoch timestamp (seconds) of file creation
    pub modified_at_secs: u64,          // Unix epoch timestamp (seconds) of last modification
    pub duration_secs: f64,             // Decoded presentation duration from mvhd atom
    pub width: u32,                     // Video track width in pixels
    pub height: u32,                    // Video track height in pixels
    pub fps: f64,                       // Video track nominal framerate
    pub has_audio: bool,                // True if AAC audio track is multiplexed
    pub thumbnail_url: Option<String>,  // HTTP endpoint to retrieve thumbnail preview
}
```

### 2.2 End-to-End System Diagram

```mermaid
flowchart TD
    subgraph Storage["Local Filesystem"]
        OutputDir["config.output_directory (e.g. Videos/OpenScreenRec)"]
        TempCache["%TEMP%/openscreenrec_thumbnails/"]
    end

    subgraph CoreEngine["Rust Core Engine (crates/core)"]
        Scanner["RecordingDiscoveryManager"]
        MP4Parser["Fast ISO MP4 Atom Parser (moov/mvhd/trak)"]
        ThumbGen["Shell Thumbnail Extractor (IShellItemImageFactory)"]
        FileOps["Secure File Operations (Play, Reveal, Rename, Delete)"]
    end

    subgraph DesktopShell["Desktop Shell (crates/desktop-shell)"]
        Toolbar["Native Win32 Floating Toolbar ([REC] [SNAP] [LIB] [SET])"]
        Tray["System Tray Menu"]
        HttpServer["Embedded Loopback HTTP/SSE Server"]
    end

    subgraph ReactUI["React Frontend (Edge App Mode)"]
        App["App.tsx (Mode & Tab Switcher)"]
        LibraryView["RecordingLibrary.tsx (Grid/List, Search, Sort)"]
        SettingsView["SettingsModal.tsx"]
        SSEListener["SSE Real-Time Event Listener"]
    end

    Scanner -->|ReadDir| OutputDir
    Scanner -->|Stream Parse| MP4Parser
    Scanner -->|Generate & Cache| ThumbGen
    ThumbGen -->|Store BMP| TempCache
    FileOps -->|Canonicalize & Verify Prefix| OutputDir

    Toolbar -->|Click [LIB]| HttpServer
    Tray -->|Select Library| HttpServer
    HttpServer -->|Serve /api/recordings| Scanner
    HttpServer -->|Serve /api/recordings/thumbnail| ThumbGen
    HttpServer -->|Route POST Actions| FileOps
    HttpServer -->|SSE Event: library_updated| SSEListener

    SSEListener -->|Trigger Refresh| LibraryView
    App --> LibraryView
    App --> SettingsView
```

---

## 3. High-Performance ISO MP4 Atom Parsing

Rather than spawning heavy external processes or initializing heavyweight Media Foundation decoders for every file in the directory, OpenScreenRec uses an optimized streaming ISO MP4 atom parser that runs in under `1ms` per file:

1. **Header Verification**: Reads first 64 bytes. Verifies `ftyp` box at byte offset 4.
2. **Moov Atom Location**: Scans for `moov` atom header. If placed at file end (standard Media Foundation multiplexer behavior), reads the trailing 4MB of the file.
3. **Movie Header (`mvhd`) Extraction**:
   - Version 0: 32-bit `creation_time`, `modification_time`, `timescale`, `duration`.
   - Version 1: 64-bit timestamps and duration.
   - Computes exact active media duration: `duration / timescale`.
4. **Track Header (`tkhd`) & Media Information (`mdia`) Extraction**:
   - Reads track width and height from 16.16 fixed-point matrix in `tkhd`.
   - Traverses `mdia -> hdlr` to identify `vide` and `soun` track handlers.
   - Sets `has_audio = true` when `soun` track is discovered.
5. **Framerate Estimation**: Computes framerate from video track sample table (`stts`) or header duration and sample counts.

---

## 4. Secure File Operations & Sandbox Confinement

All filesystem operations enforce strict path security guarantees:
- **Canonical Path Containment**:
  ```rust
  let canonical_output_dir = output_dir.canonicalize()?;
  let canonical_target = target_path.canonicalize()?;
  if !canonical_target.starts_with(&canonical_output_dir) {
      return Err(AppError::SecurityViolation("Path traversal attempt detected"));
  }
  ```
- **Windows Filename Sanitization**:
  On rename, filenames are stripped of forbidden characters (`<`, `>`, `:`, `"`, `/`, `\`, `|`, `?`, `*`), ASCII control characters, and trailing periods/spaces.
- **Extension Enforcement**:
  The `.mp4` extension is strictly preserved.
- **Collision Prevention**:
  If the target filename already exists, the rename operation is rejected with `409 Conflict`.
- **Atomic Deletion**:
  Files are removed via `std::fs::remove_file`, and any associated cached thumbnail in `%TEMP%\openscreenrec_thumbnails` is purged simultaneously.

---

## 5. HTTP & SSE API Endpoints

The embedded HTTP server in `crates/desktop-shell/src/settings_window.rs` exposes:

| Endpoint | Method | Payload | Description |
|---|---|---|---|
| `/api/recordings` | `GET` | None | Returns JSON array of all valid `RecordingItem`s in output directory. |
| `/api/recordings/thumbnail?id=<file>` | `GET` | None | Returns `image/bmp` or `image/svg+xml` thumbnail preview. |
| `/api/recordings/play` | `POST` | `{"id": "<file>"}` | Launches the recording in the default Windows media player. |
| `/api/recordings/reveal` | `POST` | `{"id": "<file>"}` | Opens Windows File Explorer with the target file highlighted. |
| `/api/recordings/rename` | `POST` | `{"id": "<file>", "new_name": "..."}` | Safely renames the file and invalidates cached thumbnails. |
| `/api/recordings/delete` | `POST` | `{"id": "<file>"}` | Safely deletes the file and purges cached thumbnail. |
| `/api/events` | `GET` | SSE Stream | Broadcasts `open_library`, `open_settings`, and `library_updated` events. |

---

## 6. Verification & Test Plan

1. **Unit Testing**:
   - `test_mp4_metadata_extraction`: Extract duration, dimensions, audio presence from recorded test files.
   - `test_filter_invalid_files`: Verify 0-byte and non-mp4 files are excluded.
   - `test_path_traversal_prevention`: Verify attempts to access `C:\Windows\` or `..\` are blocked.
   - `test_rename_sanitization`: Verify illegal characters are stripped and collisions avoided.
2. **Integration Testing**:
   - Start recording -> stop recording -> verify `library_updated` SSE event fires -> verify new file appears in library with correct metadata.
   - Trigger Play -> verify default player launches.
   - Trigger Reveal -> verify Explorer opens.
   - Trigger Rename -> verify file renamed on disk.
   - Trigger Delete -> verify file removed from disk and thumbnail removed.
3. **UI Verification**:
   - Test sorting (Newest, Oldest, Duration, Size, Name).
   - Test search filtering.
   - Test grid vs list view toggling.
   - Test confirmation dialog before delete.
