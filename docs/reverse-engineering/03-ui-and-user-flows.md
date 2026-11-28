# 03 - UI Architecture, Dialogs & User Interaction Flows

## 1. Primary UI Surface: The Floating Edge Bar (`FlyingMenuDialog`)

Unlike conventional recording tools that live solely in the taskbar or notification area, ScreenRec places its primary user interface in an interactive floating sidebar widget (`FlyingMenuDialog.qml`).

```mermaid
stateDiagram-v2
    [*] --> IdleCollapsed: Application Startup
    IdleCollapsed --> ExpandedHover: Mouse Hover over Edge
    ExpandedHover --> IdleCollapsed: Mouse Leave
    ExpandedHover --> RegionSelecting: Click Video or Camera Icon
    ExpandedHover --> GalleryOpen: Click Images (Gallery) Icon
    ExpandedHover --> SettingsOpen: Click Cog (Settings) Icon
    ExpandedHover --> DraggingPosition: Drag Handle
    DraggingPosition --> IdleCollapsed: Snap to Nearest Screen Edge
```

### 1.1 Visual & Spatial Specification
- **Default Position:** Docked flush against the right edge of the primary monitor (`\\\\.\\DISPLAY1`), default coordinates: `(x=1566, y=410)` on a 1600x900 desktop.
- **Collapsed Footprint:** Slim strip of approximately `28 x 153` pixels.
- **Always-on-Top:** Configured with `Qt.WindowStaysOnTopHint | Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus` to prevent stealing input focus from active applications.
- **Snapping Logic:** When dragged by the user, `FlyingViewModel` calculates Euclidean distances to all four monitor edges and snaps the widget to the nearest edge (`bubble_side`, `bubble_ishstuck`, `bubble_isvstuck`).

### 1.2 Action Triggers
The expanded widget exposes four primary interactive buttons:
1. **Record Video Button:** Video camera icon -> Launches region selection mode for video recording.
2. **Take Screenshot Button:** Camera icon -> Launches region selection mode for static image capture.
3. **Gallery Button:** Folder / Image icon -> Opens the local and cloud media catalog window.
4. **Settings Button:** Cog gear icon -> Opens the multi-tab settings modal.

---

## 2. Screen Region Selection Flow (`RegionSelect`)

ScreenRec uses a dedicated semi-transparent overlay to let users pick their recording or screenshot area:

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant Hotkey as Global Hotkey (Alt+S)
    participant AC as AppController [AC]
    participant UIC as UIController [UIC]
    participant RS as RegionSelect Dialog [RS]
    participant MUX as ffmpegEncode [MUX]

    User->>Hotkey: Press Alt+S
    Hotkey->>AC: Hotkey event triggered
    AC->>UIC: showScreenDialog(Common::VIDERECORDING)
    AC->>AC: Disable Alt+S & Pause hotkeys (Enable Esc)
    UIC->>RS: Instantiate fullscreen frameless overlay
    RS->>RS: Set cursor to crosshair (cross_cursor.png)
    RS->>RS: Dim background with 30% translucent black mask
    
    alt User Clicks & Drags Region
        User->>RS: MouseDown at (x1, y1), Drag to (x2, y2)
        RS->>RS: Draw dynamic dashed bounding box & dimension label
        User->>RS: MouseUp at (x2, y2)
        RS->>UIC: Return Rect(x1, y1, width, height)
    else User Single-Clicks Screen
        User->>RS: MouseClick without drag
        RS->>UIC: Return active monitor full bounds (0, 0, 1600, 900)
    else User Cancels
        User->>RS: Press Esc key
        RS->>UIC: Cancel selection
        UIC->>AC: Re-enable Alt+S & Pause hotkeys
        RS->>RS: Close overlay
    end

    UIC->>MUX: Hand off coordinates to capture engine
    UIC->>RS: Close RegionSelect overlay
```

---

## 3. Active In-Recording HUD & Controls

Once region selection is finalized, ScreenRec mounts an interactive Heads-Up Display (HUD) control strip adjacent to the capture frame:

```text
+-------------------------------------------------------------------------+
| [● 00:03:42]  |  [❚❚ Pause]  |  [■ Stop]  |  [🎤 Mic]  |  [📷 Cam]  | [X]  |
+-------------------------------------------------------------------------+
```

### 3.1 Control Elements
- **Recording Timer:** Displays current elapsed duration (`MM:SS`). Pulsing red recording dot.
- **Pause / Resume (`Alt+Q`):** Toggles recording state without finalizing the file. When paused, the video pipeline suspends frame feeding while keeping audio synchronizers aligned.
- **Stop Recording (`Alt+S` or Stop Button):** Halts capture loops, flushes encoders, writes MP4 metadata atoms, and opens the preview dialog.
- **Microphone Toggle:** Instantly mutes/unmutes voice input in real time.
- **Webcam Toggle:** Toggles the picture-in-picture webcam overlay window on/off during active recording.
- **Cancel Button (`X`):** Discards the ongoing recording without saving to disk or database.

---

## 4. Screenshot Capture, Clipboard & Annotation Flow

The screenshot workflow is optimized for near-instant sharing:

```mermaid
flowchart TD
    A["Press Alt+S or Click Camera Icon"] --> B["Select Region via RegionSelect"]
    B --> C["QScreen::grabWindow captures high-DPI desktop pixels"]
    C --> D["Screenshot copied to Windows Clipboard (CF_DIB / PNG)"]
    D --> E["Notification Toast: 'Screenshot copied! Press Ctrl+V'"]
    C --> F["Open Annotation Canvas (EditorDialog)"]
    
    subgraph Annotation_Tools ["EditorDialog Canvas Tools"]
        T1["Pen / Freehand Draw"]
        T2["Arrow Pointer"]
        T3["Rectangle & Ellipse Outline"]
        T4["Text Note (NoteEditorItem.qml)"]
        T5["Blur Filter (Redact Sensitive Data)"]
        T6["Undo (Ctrl+Z) / Redo (Ctrl+Y)"]
    end

    F --> Annotation_Tools
    Annotation_Tools --> G{"User Action"}
    G -->|Click Copy| H["Update Clipboard with Annotated Image"]
    G -->|Click Save| I["Save to Desktop as screenshot.png"]
    G -->|Click Cloud| J["Upload to Cloud & Copy Share Link"]
```

---

## 5. Media Gallery & History Management

The local history gallery provides a visual catalog of all recorded media:

### 5.1 Presentation & Model Architecture
- **QML Component:** `Gallery.qml` backed by C++ `GalleryListModel`.
- **Thumbnail Ingestion:** Loads `<basename>.mp4.jpg` for static cards.
- **Hover Preview:** When the user hovers over a video thumbnail, `Gallery.qml` replaces the static JPEG with `<basename>.mp4.gif` to provide a 3-second animated preview without spinning up a heavy video decoder.
- **Metadata Display:** Card surfaces duration (`file_duration`), file size (`file_size` in MB), timestamp (`file_created`), and upload sync status (`file_uploaded`).

### 5.2 Search, Sorting & Filtering
Extracted strings reveal direct SQLite query filters:
- **Search:** `Search by name` filters against `files.file_name` and `files.file_pseudoname`.
- **Sorting Options:**
  - `SortDate` (Most recent first)
  - `SortName` (Alphabetical order)
  - `SortSize` (Largest files first)
  - `SortDuration` (Longest recordings first)

---

## 6. Error Handling & Edge Case Workflows

### 6.1 Audio Device Disconnection (Hot-Unplugging)
If the user unplugs their USB headset mid-recording:
- The `AppController` device watcher receives Windows `IMMNotificationClient::OnDeviceStateChanged`.
- Log trace: `WASAPI mic -> ffmpeg backend for device change`.
- ScreenRec automatically falls back to the secondary default audio input or injects silence frames (`wasapiAudioSilence`) to prevent audio/video stream desynchronization.

### 6.2 Network Disconnection & Offline Queueing
If the user records while offline:
- The recording completes normally and saves to `Records/%d.%m.%Y_%H.%M.%S_REC.mp4`.
- `UploadQueue` catches network timeouts (`offline, please check your internet connection!`).
- The record in `screenrec.sqlite` retains `file_uploaded = false`.
- When connectivity resumes, `UploadQueue` restarts upload iterations with exponential backoff (`Upload is taking longer than usual. We'll keep retrying...`).
