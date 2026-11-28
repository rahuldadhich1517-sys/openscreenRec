# OpenScreenRec — Phase 6: Screenshot Capture, Export & Screenshot Library Architecture

**Status**: Planning & Implementation Specification  
**Date**: November 2026  
**Audience**: Windows Systems Engineers, Graphics Developers, React/TypeScript Engineers  

---

## 1. Executive Summary & Objectives

OpenScreenRec provides native screen capture, high-performance H.264 video encoding, low-latency WASAPI audio capture, MP4 multiplexing, and a local Recording Library. 

The objective of **Phase 6: Screenshot Capture, Export & Screenshot Library** is to add an integrated, local-first screenshot workflow that operates seamlessly alongside video recording without duplicating capture infrastructure or causing frame drops during active recordings.

### Core Goals:
1. **Multi-Mode Capture**:
   - **Full Display**: Native resolution of any enumerated physical display monitor.
   - **Entire Desktop**: Virtual desktop surface across all attached displays, handling negative coordinate spaces (e.g. secondary monitors positioned above or to the left of the primary monitor).
   - **Interactive Region**: Reuses the lightweight, zero-flicker native Win32 `RegionSelector` overlay with live coordinate hints and drag selection.
2. **Deterministic, Lossless PNG Export**:
   - Native pixel-for-pixel fidelity (1:1 scaling) with uncompressed or deflate-compressed PNG output.
   - Strict container compliance: `IHDR`, `IDAT`, `IEND` chunk structure, proper sRGB color profile, and alpha channel preservation.
3. **Dedicated Storage & Atomic Writes**:
   - Default save location: `Screenshots/` subdirectory within the user's configured recording output directory.
   - Collision-free naming: `screenshot_YYYYMMDD_HHMMSS.png` with millisecond disambiguation.
   - Atomic disk writes via `.tmp` file and rename to prevent corrupted files on crash or power loss.
4. **Seamless System Clipboard Integration**:
   - Native Windows Clipboard integration via standard device-independent bitmap (`CF_DIB`/`CF_DIBV5`).
   - Resilient retry loop with backoff for clipboard contention (handles locks from office apps or clipboard managers).
   - Safe global memory allocation (`GlobalAlloc(GMEM_MOVEABLE, ...)`) without memory leaks.
5. **Non-Interference Guarantee with Active Video Recording**:
   - Taking a screenshot while an active video/audio recording session is running must **not** drop video frames, disrupt WASAPI audio, stall the D3D11 frame pool, or abort the recording session.
6. **Unified Library Experience**:
   - Extend the React desktop Library with a segmented control (`Recordings` vs `Screenshots`).
   - Support viewing, opening in default photo viewer, revealing in File Explorer, renaming with extension preservation, copying image bytes to clipboard, and deleting with confirmation.
7. **Security & Sandboxing**:
   - Path confinement on all screenshot endpoints (`/api/screenshots/*`).
   - Host and Origin header enforcement and session token verification on state mutations.

---

## 2. Capture Engine Architecture & Strategy

### 2.1 Non-Interference Rationale (GDI Screen Blit vs WGC)

In OpenScreenRec, video recording uses Windows Graphics Capture (WinRT WGC) with Direct3D 11 staging textures and an asynchronous frame pool. Attempting to hijack or reconfigure the active WGC session to take a single-shot screenshot would reset the swap chain, stall the frame pool, and inject discontinuities into the video encoder PTS timeline.

Therefore, the screenshot engine utilizes a dedicated GDI capture pipeline with `CAPTUREBLT` from the desktop window DC (`GetDC(0)`):
- Direct read from Desktop Window Manager (DWM) composition surface at native physical screen resolution.
- Works concurrently with active DirectX/WGC recording without contention.
- Instantaneous capture (< 15 ms latency) without requiring a multi-frame settling period.
- Flawless handling of arbitrary virtual screen rectangles including negative origins (`x < 0` or `y < 0`).

```
+-------------------------------------------------------------------+
|                        Desktop Window Manager                     |
|                   (DWM Compositor Surface: GetDC(0))              |
+-------------------------------------------------------------------+
           |                                             |
           v (Streaming Video)                           v (Single-Shot Snap)
+-----------------------+                    +-----------------------+
| WindowsGraphicsCapture|                    | GDI Memory DC         |
| Direct3D 11 Context   |                    | BitBlt with CAPTUREBLT|
| Media Foundation H.264|                    | 32-bit BGRA Pixel Map |
+-----------------------+                    +-----------------------+
           |                                             |
           v                                             v
  [ MP4 Video Stream ]                         +-------------------+
                                               | Lossless PNG Enc  |
                                               +-------------------+
                                                  |             |
                                                  v             v
                                           [ Disk File ]  [ Clipboard ]
```

### 2.2 Coordinate Mapping & Multi-Monitor Geometry

The Windows virtual screen coordinate space spans all active monitors:
- The primary monitor always originates at `(0, 0)`.
- Secondary monitors to the left have negative `x` coordinates (e.g. `x = -1920`).
- Secondary monitors above have negative `y` coordinates (e.g. `y = -1080`).

#### Virtual Desktop Rectangle:
```rust
let virtual_bounds = DisplayManager::virtual_screen_bounds();
// virtual_bounds: Rect { x: -1920, y: 0, width: 3840, height: 1080 }
```

When blitting into a memory device context:
1. Allocate memory DC: `CreateCompatibleDC(hdc_screen)`.
2. Allocate DIB Section or Compatible Bitmap matching the target rectangle's width and height (`width`, `height`).
3. Select bitmap into memory DC: `SelectObject(hdc_mem, hbmp)`.
4. Call `BitBlt`:
   ```rust
   BitBlt(
       hdc_mem, 0, 0, width, height,
       hdc_screen, target_rect.x, target_rect.y,
       SRCCOPY | CAPTUREBLT
   );
   ```
5. Extract raw 32-bit BGRA bytes using `GetDIBits` with a negative height in `BITMAPINFOHEADER` to force top-down row ordering.

---

## 3. Lossless PNG Encoding & Export

The screenshot engine encodes captured 32-bit BGRA/RGBA buffers directly to standard PNG format:
1. **PNG Signature**: `\x89PNG\r\n\x1a\n`.
2. **IHDR Chunk**: Width, height, bit depth (8), color type (6 = RGBA, or 2 = RGB), compression method (0), filter method (0), interlace method (0).
3. **Scanline Filtering & Deflate IDAT**:
   - Per-row filter byte (Filter 0: None, or Filter 1: Sub).
   - Deflate compression streams raw scanlines into standard zlib/RFC 1950 payload.
4. **IEND Chunk**: Termination mark with calculated CRC32.

This yields 100% lossless images without artifacting or chroma subsampling, compatible with all standard Windows image viewers, web browsers, and image editing software.

---

## 4. System Clipboard Integration

To allow immediate pasting (`Ctrl+V`) into applications like Slack, Microsoft Teams, Discord, Paint, Word, and Photoshop, the image is written to the Win32 Clipboard using the `CF_DIB` format:

```rust
// Structure of CF_DIB memory block:
// [ BITMAPINFOHEADER (40 bytes) ]
// [ Bottom-up uncompressed BGR/BGRA pixel array (stride = width * 4) ]
```

### Robust Clipboard Protocol:
1. Allocate global movable memory: `GlobalAlloc(GMEM_MOVEABLE, total_size)`.
2. Lock memory handle: `GlobalLock(h_mem)`.
3. Copy `BITMAPINFOHEADER` followed by bottom-up pixel rows.
4. Unlock memory: `GlobalUnlock(h_mem)`.
5. Open clipboard with retry:
   ```rust
   let mut retries = 10;
   while retries > 0 && OpenClipboard(HWND(0)).is_err() {
       std::thread::sleep(Duration::from_millis(15));
       retries -= 1;
   }
   ```
6. Clear and set: `EmptyClipboard()`, `SetClipboardData(CF_DIB, h_mem)`.
7. Close clipboard: `CloseClipboard()`.

---

## 5. Storage Hierarchy & Path Sandboxing

### Directory Layout:
```
%USERPROFILE%\Videos\OpenScreenRec\
├── recording_20261127_120000.mp4
├── recording_20261127_120500.mp4
└── Screenshots\
    ├── screenshot_20261127_120230.png
    └── screenshot_20261127_120715.png
```

### Security & Path Sandboxing:
All file operations on screenshots (`copy`, `reveal`, `rename`, `delete`) must pass through `validate_confined_path(screenshots_dir, id)`:
- Reject relative traversal components (`..`, `./`, `../`).
- Reject absolute paths outside the designated screenshot root.
- Validate file extensions (must be `.png` or `.jpg`).
- All state-mutating requests (`POST /api/screenshots/rename`, `POST /api/screenshots/delete`, etc.) must provide a valid session authentication token matching `state.auth_token`.

---

## 6. Library UI & Settings Integration

### Segmented Tab Navigation:
```
+-----------------------------------------------------------+
|  [ Recordings (5) ]       [ Screenshots (12) ]            |
+-----------------------------------------------------------+
| [Search...]     [Sort: Newest v]     [Grid v] [List]     |
|                                                           |
| +-------------------+  +-------------------+              |
| | [PNG Preview]     |  | [PNG Preview]     |              |
| | 1920x1080 - 1.2MB |  | 640x480 - 240KB   |              |
| | screenshot_01.png |  | screenshot_02.png |              |
| | [Copy] [Open] [Del]  [Copy] [Open] [Del] |              |
| +-------------------+  +-------------------+              |
+-----------------------------------------------------------+
```

### Screenshot Settings in `SettingsModal.tsx`:
- Default Screenshot Mode: Region, Primary Display, Entire Desktop.
- Default Image Format: PNG.
- Screenshots Folder: Automatically nested in `output_directory/Screenshots` or custom.
- Auto-Copy to Clipboard: Toggle switch (default `true`).
- Global Shortcut: `Alt+D` (reconfigurable in Hotkeys tab).

---

## 7. Verification & Acceptance Criteria

1. **Unit & Workspace Tests**: `cargo test --workspace` passes all tests.
2. **Automated Screenshot Suite (`--test-screenshot`)**:
   - Captures Full Display at native resolution and verifies valid PNG header (`\x89PNG`).
   - Captures Entire Desktop across virtual coordinates and verifies non-zero pixel data.
   - Captures Region and verifies exact width/height match.
   - Verifies clipboard copy succeeds.
   - Verifies concurrent screenshot during active video recording without frame drops.
3. **Frontend Build**: `npm run build --prefix ui` completes cleanly with zero errors.
4. **Physical Host Hardware Validation**: Inspect real PNG files in Windows Photos viewer.
