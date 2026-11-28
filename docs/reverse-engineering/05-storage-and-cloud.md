# 05 - Storage, Persistence & Cloud Synchronization

## 1. Local Storage Architecture

ScreenRec persists application state, device preferences, user configuration, recording logs, and media files across three local storage tiers on Windows 10:

```mermaid
flowchart TD
    subgraph Windows_Registry ["Tier 1: Windows Registry"]
        RegKey["HKCU\\Software\\StreamingVideoProvider\\screenrec"]
        RegKey --> RegSettings["Device Tokens, Hotkeys, Bubble Coordinates, Flags"]
    end

    subgraph SQLite_Database ["Tier 2: Embedded Relational Database"]
        DBFile["AppData\\Local\\StreamingVideoProvider\\screenrec\\screenrec.sqlite"]
        DBFile --> T_Files["Table: files (Media Catalog)"]
        DBFile --> T_Segs["Table: segments (Chunked Upload Progress)"]
        DBFile --> T_Del["Table: deletion_queue (Pending Cloud Deletions)"]
        DBFile --> T_Params["Table: parameters (Encrypted Quota & Salts)"]
    end

    subgraph File_System ["Tier 3: Local Media & Diagnostic Logs"]
        FS_Recs["screenrec\\Records\\ (MP4, JPG, GIF Assets)"]
        FS_Logs["screenrec\\LOG_*.log (Execution Traces)"]
    end

    Windows_Registry <--> AppCore["ScreenRec Core Engine"]
    SQLite_Database <--> AppCore
    File_System <--> AppCore
```

---

## 2. SQLite Database Forensics (`screenrec.sqlite`)

The database is located at:
`C:\Users\Dell\AppData\Local\StreamingVideoProvider\screenrec\screenrec.sqlite`

### 2.1 Table: `files` (Local Media Catalog)
Maintains the metadata ledger for every completed screenshot and recording:

```sql
CREATE TABLE "files" (
    `file_name`             varchar(128),      -- e.g. '13.08.2026_11.48.54_REC.mp4'
    `file_id`               unsigned int,      -- Unique internal ID (e.g. 1618097341)
    `file_created`          unsigned long,     -- Unix epoch creation timestamp
    `file_size`             unsigned long,     -- File size in bytes (e.g. 8071397)
    `file_uploaded`         bool,              -- Cloud sync status ('true' / 'false')
    `file_preview`          varchar(128),      -- JPEG thumbnail filename
    `file_finalized`        bool,              -- MP4 write status ('true')
    `file_toupload`         bool,              -- Enqueued for cloud sync
    `file_duration`         unsigned int,      -- Recording duration in seconds (e.g. 247)
    `file_pseudoname`       varchar(128),      -- User display title
    `file_uploadkey`        varchar(32),       -- Upload auth token or '__BLOCKED'
    `file_preview_uploaded` bool,              -- Preview image cloud status
    `file_segments_count`   unsigned int NOT NULL DEFAULT '0', -- Slices count (e.g. 55)
    `file_preview_gif`      bool NOT NULL DEFAULT 'false'      -- Animated GIF exists
);
```

### 2.2 Table: `segments` (Chunked Streaming Uploads)
Tracks progressive chunked upload state. Large video files are sliced into binary blocks:

```sql
CREATE TABLE "segments" (
    `file_id`      unsigned int,   -- Foreign key linking to files.file_id
    `seg_pos`      unsigned long,  -- Byte offset in file (e.g. 0, 28, 1272...)
    `seg_size`     unsigned int,   -- Byte size of slice (e.g. 156228)
    `seg_uploaded` bool,           -- Upload confirmation ('true' / 'false')
    `seg_id`       int NOT NULL DEFAULT '-1' -- Monotonically increasing segment index
);
```

### 2.3 Table: `deletion_queue`
Maintains a local tombstone queue for recordings deleted locally by the user while offline:

```sql
CREATE TABLE deletion_queue (
    `file_id`               unsigned int,
    `file_name`             varchar(128),
    `file_preview`          varchar(128),
    `file_pseudoname`       varchar(128),
    `file_uploadkey`        varchar(32),
    `file_preview_uploaded` bool
);
```

### 2.4 Table: `parameters`
Stores encrypted state tokens and machine-bound authentication seeds:

```sql
CREATE TABLE parameters (
    `param_key`    varchar(64) PRIMARY KEY,
    `param_value`  blob,
    `param_mac`    varchar(64)
);
```
- **Observed Entry:**
  - `param_key`: `uq_state` (User Quota State)
  - `param_value`: `b'EJFT3g4VaILLE6Z+BtWGKs5sz5Ts0rXU3e2GsA=='` (Base64 encrypted payload)
  - `param_mac`: `34e3325f421e994fc21d7a796785eb312608295c5b42cbec4c71b9b978a6b4fa` (HMAC-SHA256 signature validating the encrypted payload against local machine HWID).

---

## 3. Windows Registry Schema (`SettingsManager`)

Location: `HKCU\Software\StreamingVideoProvider\screenrec`

| Value Name | Verified Runtime Value | Data Type | Functional Meaning |
| :--- | :--- | :--- | :--- |
| `startstop_hotkey` | `"Alt+S"` | `REG_SZ` | Main recording trigger key |
| `startstop_nativeKey` | `83` (`0x53` = VK_S) | `REG_DWORD` | Win32 keycode for `S` |
| `startstop_nativeModifier`| `1` (`0x01` = MOD_ALT)| `REG_DWORD` | Win32 modifier for `ALT` |
| `pauseresume_hotkey` | `"Alt+Q"` | `REG_SZ` | Pause/Resume hotkey |
| `dictation_hotkey` | `"Alt+D"` | `REG_SZ` | Dictation trigger hotkey |
| `use_vinput_ddagrab` | `true` | `REG_DWORD` | Enable DXGI Desktop Duplication |
| `use_vcodec` | `"h264_mf"` | `REG_SZ` | Selected video encoder |
| `use_vcodec_hwaccel` | `true` | `REG_DWORD` | Hardware acceleration enabled |
| `use_vcodec_framerate` | `25` | `REG_DWORD` | Target recording framerate |
| `use_vcodec_quality` | `50` | `REG_DWORD` | Encoding CRF quality level |
| `audiodev` | `"Headset (...)"` | `REG_SZ` | Active microphone device name |
| `sys_audiodev` | `"@default"` | `REG_SZ` | Active system audio loopback token |
| `mic_use_wasapi` | `true` | `REG_DWORD` | Ingest mic via WASAPI |
| `mic_noise_reduction` | `false` | `REG_DWORD` | Ingest via RNNoise RNN filter |
| `bubble_pos` | `@Point(1566 410)` | `REG_SZ` | Pinned floating toolbar desktop position |
| `bubble_pin` | `true` | `REG_DWORD` | Always-on-top pinned status |
| `auto_upload` | `false` | `REG_DWORD` | Automatic cloud synchronization flag |
| `files_path` | `.../screenrec/Records`| `REG_SZ` | Default local recordings folder |
| `save_path` | `C:/Users/Dell/Desktop`| `REG_SZ` | User export target folder |

---

## 4. Offline Recording & Upload Queue Architecture

When a user records a video, local persistence is completely decoupled from cloud connectivity:

```mermaid
sequenceDiagram
    autonumber
    participant MUX as ffmpegEncode
    participant DB as SQLite (screenrec.sqlite)
    participant Disk as Local Storage (Records/)
    participant UP as UploadQueue Worker
    participant Cloud as StreamingVideoProvider CDN

    MUX->>Disk: Write %d.%m.%Y_%H.%M.%S_REC.mp4
    MUX->>DB: INSERT INTO files (file_uploaded='false', file_finalized='true')
    MUX->>DB: INSERT INTO segments (seg_pos, seg_size, seg_uploaded='false')
    
    Note over UP: UploadQueue detects pending rows
    alt User is Online & Cloud Sync Enabled
        loop For each segment in segments table
            UP->>Cloud: HTTP POST /upload/chunk (file_id, seg_id, binary payload)
            Cloud-->>UP: 200 OK (Chunk verified)
            UP->>DB: UPDATE segments SET seg_uploaded='true' WHERE seg_id=...
        end
        UP->>Cloud: HTTP POST /upload/finalize (file_id)
        Cloud-->>UP: 200 OK (Returns sharing URL: https://screenrec.com/share/...)
        UP->>DB: UPDATE files SET file_uploaded='true' WHERE file_id=...
        UP->>User: Display sharing link & copy to clipboard
    else User is Offline / Network Error
        UP->>Cloud: HTTP POST (Network Timeout)
        UP->>UP: Log "Upload is taking longer than usual. We'll keep retrying..."
        UP->>UP: Apply exponential backoff (retry after 30s, 60s, 120s)
        Note over Disk: Recording remains 100% intact & playable locally
    end
```

### 4.1 Sharing Links & Cloud Redirection
When a recording finishes uploading, the client receives a unique permalink:
- **Format:** `https://screenrec.com/share/<unique_hash>`
- **Security & Privacy:** If privacy controls (password protection, domain restrictions) are configured, the web landing page gates playback; the desktop client itself does not enforce playback authorization.
