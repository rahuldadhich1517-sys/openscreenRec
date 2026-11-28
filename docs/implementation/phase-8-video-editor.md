# Phase 8: Basic Video Editor & Non-Destructive Trimming — Architecture & Design Specification

**Status**: Revised Architecture Specification (Design Review Only — No Production Code Modified)  
**Target Crates**: `screenrec-core`, `screenrec-encoder`, `screenrec-desktop-shell`, `openscreenrec` (`crates/app`), `ui`  
**Core Goal**: Enable users to preview recorded MP4s directly in OpenScreenRec, select trim boundaries (`Start` / `End`) via timeline handles or exact timestamp inputs, and non-destructively export a new synchronized MP4 using native Windows Media Foundation APIs with zero changes to original recordings or completed Phase 1–7 behavior.

---

## 1. Codebase & Media Container Audit Findings

Inspection of the current repository and live recorded MP4 outputs established the baseline constraints driving this design:

1. **Recording Library & MP4 Parser ([library.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/core/src/library.rs))**:
   - `scan_recordings()` scans `config.output_directory` for `.mp4` files (`>= 64 bytes`) with valid `ftyp` and `moov` atoms, extracting `duration_secs`, `width`, `height`, `fps`, and `has_audio` in `< 1 ms`.
   - `validate_confined_path()` and `sanitize_filename()` enforce strict confinement to `config.output_directory` (blocking `/`, `\`, `..`, `:`, and prefix escapes).
2. **Existing Media Foundation Infrastructure ([sink_writer.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/encoder/src/sink_writer.rs), [mf.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/encoder/src/mf.rs), [Cargo.toml](file:///C:/Users/Dell/Desktop/New%20folder/Cargo.toml))**:
   - Workspace already depends on `windows = "0.58"` (`Win32_Media_MediaFoundation`, `Win32_Graphics_Direct3D11`, `Win32_Graphics_Dxgi`, `Win32_Media_Audio`, `Win32_System_Com`).
   - `Mp4VideoEncoder` already encapsulates `MediaFoundationContext`, `IMFDXGIDeviceManager` creation/binding, `MFCreateSinkWriterFromURL`, `MFCreateDXGISurfaceBuffer`, H.264 + AAC-LC `IMFMediaType` construction, `AudioBlockAccumulator` (`1024`-frame `48 kHz` stereo blocks), `get_active_transforms()` / `get_active_transform_info()` (`IMFSinkWriterEx::GetTransformForStream`), and `finalize()`.
3. **FFmpeg / FFprobe Availability Audit**:
   - `ffmpeg.exe` and `ffprobe.exe` are **not** bundled with OpenScreenRec; they are installed only on developer workstations (e.g., WinGet `Gyan.FFmpeg`) and called strictly inside CLI test harnesses in [main.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/app/src/main.rs). Runtime features must never assume `ffmpeg` or `ffprobe` exists on `PATH`.
4. **Actual Produced MP4 Atom & GOP Structure (`ffprobe` + Box Audit)**:
   - Sampled OpenScreenRec recordings (`recording_av_pause_*.mp4`, `recording_av_*.mp4`, `recording_concurrent_screenshot_test_*.mp4`, `recording_test_software_mft_*.mp4`) show:
     - Top-level box order from `IMFSinkWriter`: `ftyp` -> `uuid` -> `mdat` -> **`moov` at EOF**, containing `mvhd`, `tkhd`, `mdhd`, `stts`, `ctts`, `stss`, `stco`, with `has elst: False`.
     - Video stream: `H.264 Constrained Baseline` (`avc1`, `yuv420p`, `time_base = 1/60000` or `1/30000`), observed keyframe IDR interval **`2.133s`** (`128 frames` @ 60 FPS), and naturally variable presentation frame timing (`avg_frame_rate = 645000/10849`).
     - Audio stream (when enabled): `AAC-LC` (`mp4a.40.2`, `48000 Hz` stereo, `initial_padding: 0` container header, `1024` samples per access unit = `21.333 ms`).
5. **UI & Loopback Host ([settings_window.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/desktop-shell/src/settings_window.rs), [RecordingLibrary.tsx](file:///C:/Users/Dell/Desktop/New%20folder/ui/src/components/RecordingLibrary.tsx))**:
   - Library/Settings run inside Microsoft Edge App Mode (`msedge.exe --app=http://127.0.0.1:<port>/?modal=library`) served by an embedded loopback HTTP/SSE server.

---

## 2. Playback Architecture (Preview Engine)

### Chosen Approach: Native Edge HTML5 `<video>` + Ticketed Loopback HTTP Range Streaming

Because the Recording Library runs inside Chromium-based Microsoft Edge App Mode, native HTML5 `<video>` decodes `H.264` + `AAC-LC` MP4s directly using OS decoders with smooth scrubbing, audio output, and zero extra playback dependencies.

### Short-Lived Stream Ticket Authentication

Do **not** place the long-lived application `auth_token` into `<video src="...">` URLs (avoiding long-lived credential exposure in URL query strings, DevTools history, or HTML attributes). Instead:

1. **Ticket Issuance (`POST /api/recordings/stream_ticket`)**:
   - Requires valid `Host` (`127.0.0.1` / `localhost`), valid `Origin` (if present), `Sec-Fetch-Site != cross-site`, and valid session `X-OpenScreenRec-Token` header.
   - Validates `id` strictly via `validate_confined_path(&output_dir, &id)` (must exist and be a valid non-staging `.mp4`; never accepts filesystem paths).
   - Generates a random high-entropy **read-only stream ticket** stored in an in-memory `StreamTicketRegistry` bound strictly to:
     - `recording_id: String` (exact canonical filename)
     - `expires_at: Instant` (short TTL, e.g., `120 seconds`, refreshed safely up to a bounded window only on valid authenticated reissue)
   - Returns `{ "ticket": "...", "stream_url": "/api/recordings/stream?id=...&ticket=...", "expires_in_secs": 120 }`.
2. **Ticket Enforcement & Invalidation**:
   - Permits repeated `GET` and `HEAD` HTTP Range requests against `/api/recordings/stream` **only** for the bound `recording_id` while unexpired.
   - A ticket **never** authorizes any mutation (`/api/recordings/trim`, `rename`, `delete`), any other recording ID, or any arbitrary filesystem path.
   - Explicitly invalidated upon expiration, recording deletion/rename (`id` match), or `SettingsWindow::close()`.
   - Server diagnostic logs must **never** print session `auth_token` or `ticket` values (redact query parameters in HTTP logging).
3. **HTTP Stream Semantics (`GET` & `HEAD /api/recordings/stream`)**:
   - Validate `Host`, `Origin`, `Sec-Fetch-Site != cross-site`, ticket validity + matching `recording_id`, and `validate_confined_path(&output_dir, &id)`.
   - Omit `Access-Control-Allow-Origin: *` completely (strict same-origin loopback).
   - Security & caching response headers on every stream response:
     - `Cache-Control: no-store`
     - `Referrer-Policy: no-referrer`
     - `X-Content-Type-Options: nosniff`
     - `Accept-Ranges: bytes`
     - `Content-Type: video/mp4`
   - Full and partial responses for both `GET` and `HEAD` (identical headers for `HEAD` with 0 body bytes):
     - No `Range` header -> `200 OK` with `Content-Length: <total>`.
     - Single byte range `Range: bytes=<start>-<end>` -> `206 Partial Content` with `Content-Range: bytes <start>-<end>/<total>` and exact `Content-Length`.
     - Open-ended range `Range: bytes=<start>-` -> `206 Partial Content` (`<start>` to `total - 1`).
     - Suffix range `Range: bytes=-<suffix_len>` -> `206 Partial Content` (last `min(suffix_len, total)` bytes).
     - Invalid / out-of-bounds range -> `416 Range Not Satisfiable` with `Content-Range: bytes */<total>`.
   - Stream body in bounded `256 KB` buffered reads via `File::seek` so multi-GB MP4s with EOF `moov` seek cleanly without buffering entire files in RAM.
   - Preview playback remains permitted even while another screen recording is actively running (`recording_state != Idle`), except if attempting to open an unfinalized/in-progress file (blocked cleanly).

---

## 3. Timeline & Trim-Selection Model

### Internal 100-Nanosecond Representation & `[start, end)` Interval

- **Canonical Precision**:
  - Backend trimming logic operates strictly on **100-nanosecond Media Foundation ticks (`i64`, `10_000_000 ticks/sec`)** (or rational exact source units where appropriate) — **never** floating-point milliseconds/seconds as the source of truth.
  - UI/HTTP requests pass integer milliseconds (`start_ms: u64`, `end_ms: u64`) converted deterministically via exact integer multiplication (`start_100ns = (start_ms as i128 * 10_000) as i64`) alongside the source's true Media Foundation stream duration.
- **Half-Open Trim Interval `[start, end)`**:
  - Validated bounds: `0 <= start_100ns < end_100ns <= source_duration_100ns`.
  - Minimum trim selection guard: `end_100ns - start_100ns >= 1_000_000` (`>= 100 ms`), rejecting zero-length or degenerate sub-100ms exports with `400 Bad Request`.
- **Resolving UI Selection to Actual Video Frame Boundaries**:
  - Desktop recordings have variable inter-frame presentation intervals (`dt` in `100ns` ticks), so an arbitrary UI millisecond `start_ms` rarely lands on an exact video PTS.
  - Effective trim interval resolution:
    1. Convert `requested_start_100ns` and `requested_end_100ns`.
    2. Seek `IMFSourceReader` prior to `requested_start_100ns` (`SetCurrentPosition`) so Media Foundation starts decoding from the preceding IDR sync keyframe and decodes forward in presentation order (`PTS`).
    3. Discard all decoded frames whose coverage ends strictly at or before `requested_start_100ns` (`frame_pts + frame_dur <= requested_start_100ns`, or if sample duration is unknown, keep the latest decoded frame with `pts <= requested_start_100ns` as the hold frame when the next frame starts after `requested_start_100ns`).
    4. Let **`effective_start_100ns`**:
       - Equal `requested_start_100ns` when no pre-roll span-hold is needed and the first accepted frame begins at `requested_start_100ns` (or clamp kept frame's rebased output start to `0` while preserving delta offsets `(pts - requested_start_100ns).max(0)` and extending/clipping that initial frame's duration so its original `frame_end - requested_start_100ns` remains exact).
       - Define `effective_end_100ns = min(requested_end_100ns, source_video_end_100ns)`, clipping the last kept frame (`frame_pts < effective_end_100ns`) so its output duration does not exceed `effective_end_100ns - frame_pts`, ensuring `trimmed_video_duration == effective_end_100ns - effective_start_100ns`.
    5. Align audio slicing to the **exact same effective `[effective_start_100ns, effective_end_100ns)` interval**.
- **Video Timeline Rules**:
  - **Presentation Order Only**: Consume `IMFSourceReader` decoded samples using Media Foundation presentation timestamps (`IMFSample::GetSampleTime`); **never manually rewrite H.264 `DTS` or `ctts` tables**.
  - **Preserve Variable Frame Rate (VFR)**: Rebase each included frame's presentation timestamp (`out_pts = (src_pts - requested_start_100ns).max(0)`) and preserve real per-frame presentation durations (`src_dur`, clamped at start/end boundaries, with `out_pts > prev_out_pts` strict monotonicity guard). Do **not** silently drop or duplicate frames to force constant FPS.
  - **No-Audio Inputs**: When source stream inspection finds no audio stream (e.g., Phase 5/7 audio-disabled MP4), initialize `IMFSinkWriter` video-only (`audio_config: None`) and skip audio extraction/encoding cleanly.
- **UI Timeline Controls**:
  - Track displaying inactive prefix/suffix regions, draggable Start and End handles, live playhead needle, numeric `HH:MM:SS.mmm` / `MM:SS.mmm` inputs, `Set Start / End to Playhead`, `Preview Selection` loop toggle, and +/- 1 frame nudge buttons.

---

## 4. Export Strategy & Media Foundation Pipeline Architecture

### Comparison Summary: Stream-Copy vs Frame-Accurate Media Foundation Re-Encoding

| Dimension | A. Pure Stream-Copy Remux | B. Native Media Foundation Re-Encode (`IMFSourceReader` -> `IMFSinkWriter`) |
|---|---|---|
| **Cut Precision** | Keyframe-bound only (`2.133s` measured GOP intervals on OpenScreenRec recordings -> up to >2s error or broken P-frames) | Frame-accurate video intervals (`[start, end)` VFR preserved) + exact pre-encode PCM sample selection |
| **B-Frames / `ctts` / `start_time != 0`** | Hazard: subtracting trim offset from DTS/PTS causes negative DTS or broken B-frame prediction chains | Safe: decoder resolves DPB reordering & edit lists; encoder generates fresh valid GOPs & monotonic timestamps from `0` |
| **Audio Sync & Priming** | Coarse `21.333 ms` AAC packet snapping; uncompensated priming offset across cut | Exact pre-encode PCM slicing aligned to effective trim bounds; decoded verification of audible duration/sync |
| **Speed & Hardware Accel** | Faster (I/O only), no GPU decode/encode | Hardware-accelerated decode + encode via `IMFDXGIDeviceManager` when HW MFTs are selected, with SW fallback |
| **Dependencies & Licensing** | 0 runtime deps | 0 runtime deps (uses already-linked Windows Media Foundation); no FFmpeg GPL/LGPL bundling |

**Decision**: Implement **Native Media Foundation GPU-Accelerated Frame-Accurate Re-Encoding (`IMFSourceReader` + D3D11/DXGI + `IMFSinkWriter`)** in `crates/encoder/src/trimmer.rs`, reusing [sink_writer.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/encoder/src/sink_writer.rs) and [mf.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/encoder/src/mf.rs) infrastructure rather than building a second independent encoder configuration system.

### Explicit Media Foundation Configuration

1. **Dedicated Export D3D11 Device & DXGI Manager**:
   - Create an export-local hardware D3D11 device (`BGRA_SUPPORT` + multithread protection) and `IMFDXGIDeviceManager` (`ResetDevice`), isolated from `ActiveRecording`'s live capture device.
2. **Source Reader Configuration (`IMFSourceReader` via `MFCreateSourceReaderFromURL`)**:
   - Attributes configured explicitly:
     - `MF_SOURCE_READER_D3D_MANAGER`: set to the export `IMFDXGIDeviceManager` when hardware decode/video processing is enabled (`hardware_accel == true`).
     - `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`: `1` (or `0` when hardware fallback/software mode is active).
     - `MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING`: `1` (enables color conversion / DXGI surface interoperability when needed).
   - Output video media type: negotiate `MFVideoFormat_NV12` (preferred native H.264 decoder surface format for direct GPU pass-through) or `MFVideoFormat_RGB32`/`ARGB32` fallback compatible with the Video Processor / Sink Writer input.
   - Output audio media type (if source has audio stream): `MFAudioFormat_PCM`, `16-bit`, `48000 Hz`, `2` channels.
3. **Sink Writer Configuration (Reusing `Mp4VideoEncoder` / `sink_writer.rs`)**:
   - Extend/parameterize [sink_writer.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/encoder/src/sink_writer.rs) so export creation shares OpenScreenRec's existing `Mp4VideoEncoder` H.264/AAC type builders, `AudioBlockAccumulator`, `MFCreateDXGISurfaceBuffer`, `get_active_transforms()`, and `finalize()` while configuring explicit export attributes:
     - `MF_TRANSCODE_CONTAINERTYPE`: explicitly set to `MFTranscodeContainerType_MPEG4` (mandatory so staging filenames and explicit MP4 authoring do not rely solely on URL extension heuristics).
     - `MF_SINK_WRITER_D3D_MANAGER`: bound to the shared export `IMFDXGIDeviceManager`.
     - `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`: `1` in Auto/Hardware mode, `0` when software fallback is forced/selected.
     - `MF_SINK_WRITER_DISABLE_THROTTLING`: set to `1` strictly as a **rate-throttling control** so offline writes are not artificially paced to 1× real-time clock (never treated as enabling GPU acceleration).
   - Add an offline variable-duration frame write path on `Mp4VideoEncoder` (preserving source sample duration `duration_100ns` instead of forcing fixed `self.frame_duration_100ns`).
4. **Hardware / Software Fallback & Selection Logging**:
   - Attempt hardware D3D11 + `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 1` first; if decoder or encoder initialization/negotiation fails on a host GPU driver, fall back cleanly to software MFT (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 0`, matching Phase 5 `EncoderMode::Software` policy).
   - Query and log instantiated transforms at runtime using `IMFSinkWriterEx::GetTransformForStream` (existing `get_active_transforms()`) and `IMFSourceReaderEx::GetTransformForStream` (recording `CLSID`, `MFT_ENUM_HARDWARE_URL_Attribute`, category, async flag) so **hardware acceleration is only reported when active transform metadata confirms hardware MFT selection**.

---

## 5. AAC Trim Precision & Audible Boundary Handling

Offline AAC trimming has four distinct precision stages that must not be conflated:

1. **Exact Pre-Encode PCM Sample Selection**:
   - `IMFSourceReader` decodes source audio to linear `16-bit` `48_000 Hz` stereo PCM.
   - Each decoded PCM buffer spanning `[a_pts, a_pts + n_frames * 10_000_000 / 48_000)` is sliced cleanly to exact sample indices overlapping `[effective_start_100ns, effective_end_100ns)` (`~20.83 µs` per PCM sample).
   - Missing gaps or unaligned audio/video start within `[effective_start_100ns, first_audio_pts)` are handled deterministically (explicit leading silence synthesis only if source audio starts measurably after `effective_start_100ns`, preserving relative A/V offset).
2. **AAC Access-Unit Packetization (`AudioBlockAccumulator`)**:
   - Reuse `AudioBlockAccumulator` from [sink_writer.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/encoder/src/sink_writer.rs) ONLY for offline chunking of continuous clipped `48 kHz` PCM into `1024`-frame (`21.333 ms`) AAC payloads with monotonically increasing `PTS` anchored at `0`.
   - Live WASAPI capture, resampler clock-drift estimation, and system QPC reconciliation are **not** used in offline export; only bounded block packetization (`push_f32_samples` / direct `i16` block emission, `trim_to_max_frames`, and `finalize`) is reused cleanly.
3. **AAC Encoder Priming & Trailing Zero-Padding**:
   - The final partial `1024`-frame block at `trim_end` is trimmed via `trim_to_max_frames(max_audio_frames)` anchored to `(effective_end_100ns - effective_start_100ns)` and padded with silence (`0i16`) to `1024` samples so the Windows AAC-LC MFT receives valid fixed-size frames.
   - Because Windows `IMFSinkWriter` MP4 muxing does not automatically author full custom `elst`/`iTunSMPB` gapless encoder-delay trim metadata across all MFT versions (verified `has elst: False` and `initial_padding: 0` in live recordings), **PCM cut precision (`20.83 µs`) does not automatically guarantee zero priming offset or sub-`21.3 ms` container trimming**.
4. **Required Verification Gate**:
   - Decoded output tests must decode the exported MP4 end-to-end (with both `IMFSourceReader` and `ffmpeg`/`ffprobe` dev oracle), verify start/end audible audio duration parity against video duration (`|audio_dur - video_dur|`), measure actual Windows AAC MFT priming/padding behavior on exported clips, and verify spoken/tone A/V synchronization in the trimmed output rather than assuming exact sample-level AAC container accuracy.

---

## 6. Non-Destructive File Handling & Staging Strategy

All exports must keep original recordings completely immutable and invisible to the Recording Library until fully validated:

1. **Read-Only Source & Unique Destination Naming**:
   - Open source read-only (`IMFSourceReader`); never write or mutate source file bytes or timestamps.
   - Generate default `<stem>_trimmed.mp4` (or sanitize user-provided `output_name`, force `.mp4`), resolve via `validate_confined_path(&output_dir, ...)`, and guarantee non-overwrite by appending ` (1)`, ` (2)`, ... if destination exists or matches source filename.
2. **Same-Volume `.partial.mp4` Staging Strategy**:
   - Stage the export in `<output_directory>/<output_stem>.<job_id>.partial.mp4` (same volume/directory as destination, retaining `.mp4` final extension rather than `.mp4.tmp` so Media Foundation URL handling matches standard `.mp4` expectations alongside explicit `MF_TRANSCODE_CONTAINERTYPE = MFTranscodeContainerType_MPEG4`).
3. **Library Scanner Exclusion ([library.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/core/src/library.rs))**:
   - Update `scan_recordings()` to ignore any filename ending with `.partial.mp4` (case-insensitive) so neither active nor orphaned staging files ever appear in `GET /api/recordings` or the Recording Library UI.
4. **Finalization, Flush, Validation & Atomic Publication**:
   - Call `encoder.finalize()` (flushing `AudioBlockAccumulator` and `IMFSinkWriter::Finalize()`).
   - Drop `Mp4VideoEncoder` and `IMFSourceReader` completely so all Windows file handles to `.partial.mp4` are closed before validation and rename.
   - Validate staged `.partial.mp4` by opening it with `File::sync_all()` / flush check, verifying `parse_mp4_metadata()`, **and reopening via Media Foundation `IMFSourceReader`** to confirm decodable video/audio samples exist matching expected trimmed bounds.
   - Execute atomic same-volume `std::fs::rename(&partial_path, &final_path)` (destination existence re-checked before rename; never overwrite).
5. **Failure, Cancellation & Shutdown Cleanup**:
   - On export error, user cancel (`AtomicBool`), or drop panic unwind (`TempStagingGuard`), release MF handles and immediately remove `.partial.mp4`.
   - On application startup (`scan_recordings` cleanup pass or app init) and `SettingsWindow` shutdown, sweep stale `.partial.mp4` staging artifacts created by crashed/terminated exports in `output_directory` (when no export job is active).

---

## 7. Job Coordinator, Concurrency & Lock Semantics

Implement `ExportJobCoordinator` (owned by `settings_window.rs` / shared with `crates/app`):

- **Single Active Export Job (v1)**:
  - Only one export runs at a time. Starting a second export while `state == Running` returns `409 Conflict` (`EXPORT_IN_PROGRESS`).
  - Unique `job_id` assigned per export; status model `{ state: "Idle" | "Running" | "Completed" | "Canceled" | "Failed", job_id, source_id, output_filename, progress_pct, active_decoder, active_encoder, error }`.
- **Active Recording Conflict Policy**:
  - `POST /api/recordings/trim` returns `409 Conflict` (`RECORDING_IN_PROGRESS`) whenever `recording_state != "Idle"`, preventing GPU/encoder resource contention with live recording.
  - Conversely, `ActiveRecording` startup checks/cancels or refuses starting recording if an export lock isn't cleared (or UI disables toolbar/record only minimally; specifically if `ExportJobCoordinator::is_running()`, user sees export in progress / can cancel, preserving Phase 1–7 recording priority).
  - Preview streaming (`GET /api/recordings/stream`) remains allowed during active recording for already-completed MP4s.
- **Source Read Lock & Library Mutation Guard**:
  - While an export job is `Running`, `source_id` (canonical filename) is held under `locked_source_id`.
  - `POST /api/recordings/rename` and `POST /api/recordings/delete` (and `rename_recording` / `delete_recording` guards in server handlers) return `409 Conflict` (`SOURCE_LOCKED_BY_EXPORT`) if the target `id` matches `locked_source_id`.
- **Progress, Cancellation & SSE Reconnect Hydration**:
  - Export worker emits throttled SSE `trim_progress` events (`>= 100 ms` or `>= 2%` step) plus terminal `Completed` / `Canceled` / `Failed` + `library_updated` on completion.
  - Cancellation via `POST /api/recordings/trim/cancel` flips the job's `AtomicBool`, halts the decode/encode loop on the next frame check (`< ~1 frame`), releases MF handles, deletes `.partial.mp4`, releases `locked_source_id`, and transitions cleanly to `Canceled`.
  - `GET /api/recordings/trim/status` + SSE `/api/events` reconnect handler return the latest `ExportJobStatus` (including terminal `Completed` / `Canceled` / `Failed` summary for the most recent `job_id`) so reloading or reconnecting Edge clients recover accurate job state seamlessly.

---

## 8. UI Integration & Security Summary

- **Library Extension ([RecordingLibrary.tsx](file:///C:/Users/Dell/Desktop/New%20folder/ui/src/components/RecordingLibrary.tsx))**:
  - Preserve existing Recording Library header, search, sort, Grid/List layout, and Screenshot tab untouched.
  - Add a **Trim (`Scissors` icon)** button per MP4 recording card/row opening `VideoEditorModal`.
- **Focused `VideoEditorModal` (`ui/src/components/VideoEditorModal.tsx`)**:
  - Requests a short-lived stream ticket via `POST /api/recordings/stream_ticket` on open; binds `<video src={streamUrl}>`.
  - Play/pause, mute toggle, current/total timestamp readout (`00:00.000`), draggable Start & End trim handles, exact `Start`/`End` timestamp inputs, `Set Start`/`Set End` to playhead, `Preview Selection` loop toggle, `Selected Duration` badge, custom output stem field (default `<stem>_trimmed`), `Export Copy`, live determinate progress bar, `Cancel Export`, and completion/error toast with `Reveal in Explorer`.
- **Security Controls**:
  - All mutations (`stream_ticket`, `trim`, `trim/cancel`) require `X-OpenScreenRec-Token`, loopback `Host`, valid `Origin` (if present), and `Sec-Fetch-Site != cross-site`.
  - Never accept arbitrary local paths (`C:\...`) in any request — resolve strictly via `id` + `validate_confined_path()`.

---

## 9. Testing & Output Validation Strategy

Export validation goes well beyond `parse_mp4_metadata()`:

1. **Streaming & HTTP Security Tests ([crates/desktop-shell/tests/](file:///C:/Users/Dell/Desktop/New%20folder/crates/desktop-shell/tests/))**:
   - `GET` and `HEAD /api/recordings/stream`: full `200`, single byte range `206`, open-ended `206` (`bytes=N-`), suffix `206` (`bytes=-M`), unsatisfiable `416`, accurate `Content-Length`, `Content-Range`, `Accept-Ranges: bytes`, `Content-Type: video/mp4`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`, absence of `Access-Control-Allow-Origin: *`.
   - Security tests: `403` on missing/expired/wrong-ID ticket, invalid `Host`, evil `Origin`, `Sec-Fetch-Site: cross-site`; confirmation no token/ticket appears in diagnostic logs.
   - Concurrency/Lock tests: `409` when trimming during active recording; `409` on `rename`/`delete` targeting locked `source_id`; SSE reconnect returning active/terminal job status.
2. **Media Foundation Trimmer Integration Tests (`crates/encoder/tests/mf_trim_test.rs`)**:
   - **Reopen & Full Decode Validation**: Reopen every exported `.mp4` with Media Foundation `IMFSourceReader`, decode **every** video frame and audio packet to EOF, asserting monotonic presentation timestamps, positive non-zero duration matching `[effective_start, effective_end)` within `±1` frame, valid audio stream presence parity, and **source SHA-256 hash immutability**.
   - **Edge Cases Covered**:
     - Non-keyframe mid-GOP trim starts (e.g., `0.45s -> 2.65s` across a `2.133s` IDR GOP).
     - H.264 B-frame (`has_b_frames > 0` / `ctts`) test inputs and non-zero initial timestamps (`start_time > 0`).
     - Webcam PiP composited MP4s, audio-disabled MP4s, pause/resume MP4s (`recording_av_pause`), and VFR desktop MP4s.
     - Optional dev/test `ffprobe`/`ffmpeg -v error -i <out> -f null -` verification + AAC boundary / A/V sync measurement (with no runtime FFmpeg dependency).
   - **Staging & Cleanup Proof**: Assert `.partial.mp4` staging files are excluded by `scan_recordings()` and cleanly deleted on error, cancellation, or drop.
3. **End-to-End Hardware Acceptance (`--test-editor`)**:
   - Full live screen + webcam + audio capture -> ticketed stream Range check -> trimmed export -> MF full decode + SHA-256 original unchanged + `ffprobe` sync/boundary audit -> cancel mid-export cleanup check.

---

## 10. Seven-Step Implementation Sequence

Each step below must compile cleanly, pass its scoped unit/integration tests, and preserve Phases 1–7:

1. **Step 1 — Video Metadata, Ticketed HTTP Stream & Range Engine**: Implement `StreamTicketRegistry`, `POST /api/recordings/stream_ticket`, and `GET`/`HEAD /api/recordings/stream` (`200`/`206`/`416`, `no-store`, no-referrer, no wildcard CORS) in `screenrec-desktop-shell`, with full HTTP Range & security tests.
2. **Step 2 — Core Trim Validation, Non-Overwriting Path Planner & Scanner Exclusion**: Add `100ns` trim interval validation, collision-free `_trimmed` filename planning, `.partial.mp4` staging naming, and `scan_recordings()` exclusion of `*.partial.mp4` in [library.rs](file:///C:/Users/Dell/Desktop/New%20folder/crates/core/src/library.rs).
3. **Step 3 — Native Media Foundation Trimmer Pipeline**: Build `crates/encoder/src/trimmer.rs` using `IMFSourceReader` (`MF_SOURCE_READER_D3D_MANAGER`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`) and extended `Mp4VideoEncoder` (`MF_SINK_WRITER_D3D_MANAGER`, `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`, `MF_TRANSCODE_CONTAINERTYPE = MFTranscodeContainerType_MPEG4`, throttling override, HW/SW fallback + active MFT transform logging).
4. **Step 4 — Video/Audio Timestamp Correctness & AAC Boundary Audit**: Implement `[start, end)` `100ns` VFR frame filtering/rebasing, pre-roll hold, exact PCM sample slicing into `AudioBlockAccumulator`, and `mf_trim_test.rs` decoding B-frames, VFR, webcam PiP, audio-less, and pause/resume MP4s end-to-end.
5. **Step 5 — Export Job Coordinator, Locks & API Integration**: Implement `ExportJobCoordinator`, `POST /api/recordings/trim`, `POST /api/recordings/trim/cancel`, `GET /api/recordings/trim/status`, SSE `trim_progress` + `library_updated`, active-recording `409` guard, source lock (`rename`/`delete` `409`), and stale `.partial.mp4` cleanup.
6. **Step 6 — Recording Library & `VideoEditorModal` UI**: Add `Scissors` Edit action in `RecordingLibrary.tsx` and build `VideoEditorModal.tsx` (stream-ticketed `<video>`, draggable handles, timestamp inputs, `Set to Current`, `Preview Selection`, SSE progress bar, cancel, notifications) and verify `npm run build --prefix ui`.
7. **Step 7 — Hardware Stress Verification, Regression Suites & Phase 8 Closure**: Run `--test-editor` hardware suite (decoded MF + `ffprobe`/`ffmpeg` A/V sync & AAC boundary validation, original SHA-256 immutability proof, cancellation cleanup), `cargo test --workspace`, and Phases 1–7 regressions, then write final Phase 8 acceptance report.

---

## 11. Known Limitations & Unresolved Hardware Measurements

1. **AAC MFT Priming / `elst` Behavior Under Offline Trim**: Actual Windows AAC-LC MFT priming delay and padding behavior at trimmed cut boundaries (`±21.3 ms` access-unit edge effects) will be measured empirically on real decoded MP4 outputs in Step 4/7 before claiming exact sub-block audible bounds.
2. **Hardware Decoder (`IMFSourceReader`) Surface Interop**: Exact `MF_SOURCE_READER_D3D_MANAGER` + `NV12` zero-copy pass-through vs `Video Processor MFT` color conversion on Intel Quick Sync / vendor drivers will be confirmed via `IMFSourceReaderEx::GetTransformForStream` telemetry in Step 3/4.
3. **Scope Boundaries**: Single contiguous `[start, end)` trim per export only; no multi-segment cuts, multi-track audio, transitions, filters, cloud services, or AI features.
4. **Re-Encode Tradeoff & Active Recording Exclusion**: Single-generation H.264/AAC re-encoding is used for frame-accurate arbitrary cuts; exports cannot start while an active recording is running (`409`).
