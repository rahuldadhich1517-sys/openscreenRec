# OpenScreenRec — Phase 8 Final Hardware Acceptance & Regression Closure Report

**Phase:** Phase 8 — Basic Video Editor & Non-Destructive Trimming  
**Step:** Step 7 — Final Hardware Verification, End-to-End Acceptance & Regression Closure  
**Status:** **ACCEPTED (Windows v1 Scope — Integrated Intel GPU Verified; Discrete Vendors Unverified)**  
**Verification Date:** December 2, 2026  

---

## 1. Phase 8 Architecture Overview

Phase 8 delivers a non-destructive single-segment video trimming and preview editor built natively on Windows Media Foundation, Direct3D 11, an embedded loopback HTTP/SSE server, and React + Microsoft Edge:

- **Ticketed Media Preview (`crates/desktop-shell/src/stream.rs`)**: `StreamTicketRegistry` issues CSPRNG-backed 64-hex-character playback tickets scoped to a single `recording_id` with bounded reuse during an active playback session, bounded capacity eviction, TTL expiration, and immediate invalidation on source rename/delete. `GET`/`HEAD /api/recordings/stream` serves bytes from confined MP4 paths using HTTP `200 OK`, `206 Partial Content` (single-range, open-ended `bytes=N-`, suffix `bytes=-M`), and `416 Range Not Satisfiable`.
- **Confinement, Planning & Staging (`crates/core/src/library.rs`)**: `TrimRange` validates half-open `[start_100ns, end_100ns)` intervals in exact integer 100ns ticks (minimum `100 ms`), rejects overflows or out-of-range bounds without floating-point rounding or silent clamping, plans collision-free `<stem>_trimmed.mp4` / `<stem>_trimmed (N).mp4` outputs (`plan_trimmed_output_path`), and isolates in-progress writes to same-volume `.osr_trim_<job_id>.partial.mp4` staging files excluded by `scan_recordings()`.
- **Native Media Foundation Transcoding Engine (`crates/encoder/src/trimmer.rs`, `crates/encoder/src/sink_writer.rs`)**: `run_trim_pipeline_with_progress()` opens sources via `IMFSourceReader`, establishes a unified presentation timeline origin across audio and video streams, discards preroll frames, preserves VFR cadence, slices PCM on integer sample boundaries into `AudioBlockAccumulator` (handling discontinuities and < 1024-sample short tails), re-encodes via `Mp4VideoEncoder`, and reopens every exported MP4 to EOF (`audit_trimmed_mp4_via_mf`) before publication.
- **Export Coordination & Locks (`crates/desktop-shell/src/export_coordinator.rs`, `crates/desktop-shell/src/settings_window.rs`)**: `ExportJobCoordinator` enforces the single-active-export policy (`409` on concurrent trim or active recording via `RecordingAdmissionGuard`), locks the source `recording_id` against rename/delete (`409`), commits atomically without overwriting existing files, cleans up stale `.partial.mp4` staging files on startup, handles bounded cooperative cancellation, and broadcasts throttled `trim_progress` and `library_updated` events over SSE `/api/events`.
- **UI Integration (`ui/src/components/VideoEditorModal.tsx`, `ui/src/components/RecordingLibrary.tsx`, `ui/src/utils/`, `ui/src/App.tsx`)**: Recording Library exposes a `Scissors` action on eligible completed MP4s, disables locked source controls during active export, opens `VideoEditorModal` with proactive ticket renewal, draggable/keyboard-accessible timeline handles, `HH:MM:SS.mmm` editing, selection preview, authenticated `fetch()` SSE progress (`X-OpenScreenRec-Token`), reconnect status hydration, and completion toast notifications.

---

## 2. Completed Implementation Steps (Steps 1–7)

| Step | Scope | Status |
| :--- | :--- | :--- |
| **Step 1** | Video metadata, `StreamTicketRegistry`, `POST /api/recordings/stream_ticket`, `GET`/`HEAD /api/recordings/stream` HTTP Range engine | Complete |
| **Step 2** | Core `100ns` trim interval validation, collision-free `_trimmed` planner, `.partial.mp4` staging & scanner exclusion | Complete |
| **Step 3** | Native Media Foundation trimmer pipeline, explicit `d3d11_aware` (`MF_SA_D3D11_AWARE`) vs `dxva_d3d9_aware` (`MF_SA_D3D_AWARE`) telemetry, `DxvaConfigMode` / `DxvaActivationStatus` clarity | Complete |
| **Step 4** | Shared source timeline origin, VFR/B-frame/preroll correctness, PCM sample slicing, AAC short-segment reliability & EOF decode audit | Complete |
| **Step 5** | `ExportJobCoordinator`, `RecordingAdmissionGuard` lifetime audit, trim/cancel/status APIs, SSE progress, bounded cancel & non-overwriting atomic commit | Complete |
| **Step 6** | `RecordingLibrary` integration, `VideoEditorModal` UI, authenticated `fetch()` SSE across UI (`RecordingLibrary`, `VideoEditorModal`, `App.tsx`) | Complete |
| **Step 7** | Live Windows hardware verification, Microsoft Edge App Mode E2E, external `ffprobe`/`ffmpeg` audit, workspace test reconciliation, Phase 1–7 regression closure | Complete |

---

## 3. Complete End-to-End Hardware Workflow Verification

Tested end-to-end on Windows with **no unit-test mocks**:

### Recording Hardware Observed on Test Machine
- **Display**: `\\.\DISPLAY1` (`1600x900`, primary display, WGC BGRA8 capture)
- **GPU**: `Intel(R) HD Graphics Family` (`Intel Corporation`, Driver `20.19.15.4835`, `1073741824` bytes dedicated/reported VRAM)
- **Microphone**: `"Microphone (High Definition Audio Device)"` (`44100 Hz`, 2-ch, `32-bit IEEE_FLOAT`)
- **System Audio Loopback**: `"Speakers (High Definition Audio Device)"` (`48000 Hz`, 2-ch, `32-bit IEEE_FLOAT`)
- **Integrated Webcam**: `'Integrated Webcam'` (USB `vid_0c45&pid_64d2`, verified up to `1280x720 @ 30 FPS [NV12/MJPG]` and `640x480 RGB32 @ 30 FPS`)

### Live Recording-to-Editor End-to-End Run
1. Captured live A/V screen recording with Microphone + System Audio Loopback + 4× pause/resume cycles (`recording_av_pause_1796200417.mp4`):
   - Active QPC Duration: `5.017167s` (`4002.902 ms` paused across 4 pauses cleanly excluded)
   - Encoded `293` monotonic video frames (`50,115,666` `100ns` ticks), `237` AAC blocks (`242,688` decoded PCM frames), `has_elst_box = false` via `audit_trimmed_mp4_via_mf`.
2. Captured integrated webcam + GPU PiP + Microphone + Loopback recording (`--bench-isolated webcam 5`):
   - `304` WGC frames (`0` pacing/pool drops), `59.04 fps`, `92` webcam frames (`27.75 fps`), `243` AAC blocks (`248,832` valid PCM frames), `0` non-monotonic PTS, `fin = 2.50 ms`, `ISO_FFPROBE vc=1 ac=1 res=1600x900 dur=5.15s`.
3. Launched `SettingsWindow` serving compiled `ui/dist` and drove Microsoft Edge (`--headless=new --app=http://127.0.0.1:<port>/?modal=library`) via CDP:
   - Verified Media Library Grid & List views and clicked `Scissors` (`Trim recording_av_pause_1796200417.mp4`).
   - Verified `<video>` metadata load via single-use ticket URL (`1600x900`, `duration = 5.056s`), sought to `0.2s`, `2.2s`, and `4.756s` (near EOF), exercised `Preview Selection`, trimmed `[00:00:00.850, 00:00:03.650)`, observed SSE `trim_progress` to `Export completed`, verified toast & `library_updated` displaying `recording_av_pause_1796200417_trimmed.mp4`, opened & played the exported MP4 in Edge (`duration = 2.817016s`, `currentTime = 0.192255s`).

---

## 4. Actual Windows Hardware & Transform Telemetry

Measured from `run_trim_pipeline_with_progress()` (`TransformTelemetry`) on Intel(R) HD Graphics Family:

| Configuration | Source (`1600x900` Live A/V) | Source (`640x360` 16s A/V) | Explicit Software Mode |
| :--- | :--- | :--- | :--- |
| `hardware_preference` | `Auto` | `Auto` | `Software` |
| `hardware_d3d11_initialized` | `true` | `true` | `false` |
| `source_reader_has_d3d_manager` | `true` | `true` | `false` |
| `dxva_config` | `EnabledRequested` | `EnabledRequested` | `UnavailableNoD3dManager` |
| `dxva_activation` | `Unknown` | `Unknown` | `Unavailable` |
| Decoder Transform `[0]` | `d3d11_aware=true`, `dxva_d3d9_aware=true`, `hw_mft=false` | `d3d11_aware=true`, `dxva_d3d9_aware=true`, `hw_mft=false` | `d3d11_aware=true`, `dxva_d3d9_aware=true`, `hw_mft=false` |
| `decoder_hardware_mft` | `NotConfirmed` | `NotConfirmed` | `NotConfirmed` |
| Encoder Transform `[0]` | CLSID `4BE8D3C0-0515-4A37-AD55-E4BAE19AF471`, `hardware_url=AA243E5D-2F73-48c7-97F7-F6FA17651651`, `d3d11_aware=true`, `is_async=true` | Same Intel QSV H.264 MFT (`hw_mft_confirmed=true`) | No hardware URL exposed (`hw_mft_confirmed=false`) |
| `encoder_hardware_mft` | `Confirmed` | `Confirmed` | `NotConfirmed` |
| `software_mode_audit` | `NotApplicable` | `NotApplicable` | `NoHardwareMftObserved` |
| `negotiated_video_subtype` | `NV12` | `NV12` | `NV12` |
| Sample Memory Backing | `216` DXGI / `0` CPU | `436` DXGI / `0` CPU | `0` DXGI / `216`–`436` CPU |

Telemetry honesty notes preserved throughout:
- Decoder DXVA hardware execution is reported as `DxvaActivationStatus::Unknown` when `DxvaConfigMode::EnabledRequested` is active because Media Foundation inbox decoders expose `MF_SA_D3D11_AWARE` / `MF_SA_D3D_AWARE` and emit `IMFDXGIBuffer` samples without a runtime hardware-decode proof attribute.
- `Encoder` hardware execution is confirmed via `MFT_ENUM_HARDWARE_URL_Attribute` (`AA243E5D-2F73-48c7-97F7-F6FA17651651` — Intel Quick Sync H.264 encoder MFT).
- `SoftwareModeAuditStatus::NoHardwareMftObserved` records the absence of observed `MFT_ENUM_HARDWARE_URL_Attribute` and D3D manager attachment, distinct from an unprovable claim of zero GPU involvement.

---

## 5. Browser & Edge App Mode Integration Results

- **Step 6 CDP E2E Suite** (`ui/dist` against `SettingsWindow`):
  - Verified `RecordingLibrary` card rendering (`Scissors` on MP4s only, excluded on `.partial.mp4` and Screenshots tab), `<video>` streaming & playback, `< 100 ms` validation disabling `Export Copy`, completed export appearing without raw filesystem paths in modal DOM, close-while-exporting lock on library, modal reopen status recovery (`GET /api/recordings/trim/status`), `Cancel Export` transitioning cleanly to `Export cancelled`, `0` URL token leaks, `0` console errors.
- **Step 7 Live Hardware Edge App Mode Run** (`--app=http://127.0.0.1:<port>/?modal=library`):
  - Exercised Grid/List switching, keyboard-focusable controls (`15` enabled controls in dialog), seeking at `0.2s`, `2.2s`, and `dur - 0.3s`, live non-keyframe trim `[0.850s, 3.650s)`, HTTP `HEAD -> 200`, `Range -> 206` (`12` range transfers), `Range` past EOF `-> 416`, exported MP4 playback (`duration = 2.817016s`), `0` console errors, `0` URL token leaks.

---

## 6. Video Boundary & Fixture Matrix Results

External verification via development-only `ffprobe` and `ffmpeg -v error -i <file> -f null -` (plus Media Foundation EOF decode in `audit_trimmed_mp4_via_mf`):

| Source Fixture / Export | Trim / Scenario | Video Frames | Dimensions / Rate | `first_v_pts` .. `last_v_pts` | Monotonic / `ffmpeg` Errors |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Live H.264+AAC+4×Pause (`Auto`) | `[0.850s, 3.650s)` | `169` | `1600x900` (`59.99 fps`, VFR preserved) | `0.000000` .. `2.799911` | Monotonic / `0` errors |
| Live H.264+AAC+4×Pause (`Software`) | `[0.850s, 3.650s)` | `169` | `1600x900` (`60.36 fps`, VFR preserved) | `0.000000` .. `2.799911` | Monotonic / `0` errors |
| Live WGC Video-Only (`Auto`) | `[0.500s, 2.500s)` | `120` | `1600x900` (`60/1`) | `0.000000` .. `1.983333` | Monotonic / `0` errors |
| Deterministic A/V Flash+Tone (`Auto`) | `[0.650s, 3.850s)` | `97` | `1600x900` (`30.16 fps`) | `0.000000` .. `3.183333` | Monotonic / `0` errors |
| Long 16s H.264+AAC (`Auto`) | `[1.500s, 14.500s)` | `390` | `640x360` (`30/1`) | `0.000000` .. `12.966667` | Monotonic / `0` errors |
| Long 16s H.264+AAC (`Software`) | `[1.500s, 14.500s)` | `390` | `640x360` (`30/1`) | `0.000000` .. `12.966667` | Monotonic / `0` errors |

Additional verified fixtures in `crates/encoder/tests/mf_trimmer_test.rs`:
- **Mid-GOP Non-Keyframe Trim**: `test_step4_non_keyframe_cut_and_preroll_mid_gop` (preroll discarded cleanly, preroll hold frame verified when needed).
- **B-frame / `ctts` Source**: `test_step4_bframes_ctts_non_keyframe_cut`.
- **Non-Zero Initial PTS & A/V Offset**: `test_step4_nonzero_initial_pts_and_av_offsets` (shared `source_timeline_origin_100ns`, leading silence inserted instead of independent stream zeroing).
- **VFR Cadence & VFR RGB32 Policy**: `test_step4_vfr_cadence_preservation`, `test_step4_vfr_rgb32_fallback_rejected_and_cfr_rgb32_preserved`.
- **Non-Trivial `elst` Rejection**: `test_step4_nontrivial_elst_rejected_cleanly` (cleanly rejected with staging cleanup).

---

## 7. AAC Priming, Padding & A/V Synchronization Results

- **Deterministic A/V Content-Marker Sync Measurement (`det_sync_trimmed_auto.mp4`, trimmed `[0.650s, 3.850s)`)**:
  - Injected Event 1 (`1.000s` -> expected rebased `0.350s`): White flash decoded at **`0.350000s`** (`YAVG=254.0`); `ffprobe`/`ffmpeg` s16le 48kHz PCM RMS scan detected 1kHz tone burst at **`350.0 ms .. 400.0 ms`** (`start_sample=16800`, `0.00 ms` A/V delta).
  - Injected Event 2 (`3.000s` -> expected rebased `2.350s`): White flash decoded at **`2.350000s`** (`YAVG=255.0`); 1kHz tone burst detected at **`2350.0 ms .. 2400.0 ms`** (`start_sample=112800`, `0.00 ms` A/V delta).
- **Step 4 Internal Content-Marker Sync Test (`test_step4_av_content_marker_synchronization`)**:
  - Video flash marker at `2,500,000` `100ns` (`250.000 ms`), audio onset at `2,500,208` `100ns` (`250.0208 ms`) -> **`208` `100ns` ticks (`0.0208 ms`) sync error**.
- **24,000-Frame AAC Priming & Padding Audit (`test_step4_pcm_slicing_boundaries_and_aac_audit`)**:
  - Selected PCM: `24,000` frames -> `24` AAC-LC packets -> MF & FFmpeg both decoded `24,576` PCM frames (`trailing_pad = 576`, `has_elst_box = false`), with Windows AAC-LC encoder startup MDCT attenuation observed through sample `first_loud = 461` (`~9.6 ms`) and `last_loud = 23,997`.
- **Short Audio Reliability (`test_step4_short_audio_below_one_aac_packet`)**:
  - Sub-1024-sample selections (e.g., `639` valid frames padded to `1024`, and `>= 100 ms` video trims with < `1024` audio overlap) reliably produce `>= 1` decodable AAC access unit (`dec_audio_frames = 1024` or `2048`) via Media Foundation flush rather than silently losing audio.
- **Discontinuity Handling (`test_step4_audio_discontinuity_preserves_av_sync`)**: Verified gap silence bridging preserves downstream A/V sync.

---

## 8. Export Concurrency & Cancellation Results

Verified by `crates/desktop-shell` unit & integration tests (`trim_api_test.rs`, `export_coordinator::tests`) and live Edge CDP scenarios:
- `POST /api/recordings/trim` while recording is active returns `409 Conflict` (`RECORDING_IN_PROGRESS`).
- Starting a second trim while an export is active returns `409 Conflict` (`EXPORT_IN_PROGRESS`).
- `SettingsWindow::try_begin_recording()` while an export owns admission returns `Err(AdmissionConflict)`; `RecordingAdmissionGuard` spans the full real recording lifetime across pause/resume and releases cleanly on stop or failed startup.
- `POST /api/recordings/rename` and `POST /api/recordings/delete` return `409 Conflict` on the locked `source_id`, while unrelated MP4s remain mutable and ticketed read-only streaming continues cleanly.
- Cooperative cancellation verified via `cancel_export` across decoding/encoding/validation transitions (`Cancelled` with `.partial.mp4` removed), `Committing` lock refusal (preventing mid-commit cancellation), 5-second stalled-worker timeout returning `Cancelling` (never false `Cancelled`, late worker barred from committing), worker panic unwind cleanup releasing locks and staging files, and startup `cleanup_stale_partial_exports()` sweeping only stale application-owned staging files while leaving active staging intact.
- Closing `VideoEditorModal` leaves the background job active; reopening recovers live/terminal state via `GET /api/recordings/trim/status` and `/api/events`.

---

## 9. Filesystem Safety & Source Immutability Verification

- Original source SHA-256 hashes verified unchanged before and after all UI Edge exports and probe trims (`src_sha256_preserved = true`).
- Collision handling verified on real files (`coll.mp4` + existing `coll_trimmed.mp4` -> `coll_trimmed (1).mp4`), plus `test_destination_reservation_and_non_overwriting_commit` and `test_commit_post_reservation_release_external_race_preserves_destination`.
- Verified `scan_recordings()` excludes `*.partial.mp4` files (`fake_export_01.partial.mp4` excluded; `test_scan_recordings_excludes_partial_staging_files_case_insensitively`).
- Verified failed, rejected (`elst`, validation error), and cancelled runs leave zero `.partial.mp4` staging files or partial final outputs on disk.

---

## 10. Security Verification

- All mutating/privileged routes (`stream_ticket`, `trim`, `trim/cancel`, `trim/status`, `rename`, `delete`, `/api/events` SSE) enforce `X-OpenScreenRec-Token`, loopback `Host`, `Origin` validation, `Sec-Fetch-Site != cross-site`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`, and no `Access-Control-Allow-Origin: *`.
- `App.tsx`, `RecordingLibrary.tsx`, and `VideoEditorModal.tsx` subscribe to `/api/events` exclusively via `subscribeAuthenticatedSse` (`fetch()` + `X-OpenScreenRec-Token` header), with `0` `auth_token` query-parameter occurrences across all CDP captured requests.
- `StreamTicketRegistry` redacts tickets in `Debug` output, binds tickets 1:1 to `recording_id`, enforces TTL expiration & bounded LRU/FIFO eviction (`MAX_ACTIVE_TICKETS`), fails closed on CSPRNG error (`500`), and allows bounded reuse strictly for `<video>` Range streaming rather than single-request disposal (documented and verified in `stream.rs` and `stream_api_test.rs`).
- Confined path validation (`validate_confined_mp4_source`) blocks traversal (`..`, slashes, colons, symlinks/junctions) and raw local paths never appear in `VideoEditorModal` DOM text (`[role="dialog"]`).

---

## 11. UI Production Build & Test Results

- `npm run build --prefix ui` (`tsc && vite build`): **PASSED** (`0` errors, `1597` modules transformed, `dist/assets/index-DmynUp1y.js` `366.81 kB`).
- `npm test --prefix ui` (`node --experimental-strip-types --test tests/*.test.ts tests/*.test.mjs`): **12 passed, 0 failed** across 3 suites (`RecordingLibrary & VideoEditorModal component rendering`: 3, `authenticated SSE client & incremental parser`: 3, `trimEditor utility helpers`: 6).

---

## 12. Workspace Test Reconciliation (`110` Tests Total) & Phase 1–7 Regressions

Reconciliation of the earlier discrepancy (`110` in Step 5 vs. `105` stated in Step 6 summary):  
`cargo test --workspace -- --list` confirms **no tests were removed, skipped, or filtered**. The Step 6 `cargo test --workspace` run itself executed all **110** passing tests, while the Step 6 summary omitted the `5` integration tests in `crates/encoder/tests/mf_lifetime_test.rs` when summing the prose total (`110 - 5 = 105`).

### Reconciled Per-Crate Counts (`cargo test --workspace` & `-- --list`)

| Package | Test Target Breakdown | Reconciled Count | Result |
| :--- | :--- | :--- | :--- |
| `openscreenrec` | bin unit (`0`) | **0** | N/A |
| `screenrec-audio` | lib (`0`) + `tests/audio_tests.rs` (`14`) | **14** | 14 passed |
| `screenrec-capture` | lib (`4`) + `tests/pip_compositor_test.rs` (`7`) + `tests/webcam_test.rs` (`3`) | **14** | 14 passed |
| `screenrec-core` | lib (`22`) | **22** | 22 passed |
| `screenrec-desktop-shell` | lib (`17`) + `tests/stream_api_test.rs` (`2`) + `tests/trim_api_test.rs` (`4`) + `tests/webcam_api_test.rs` (`1`) | **24** | 24 passed |
| `screenrec-display` | lib (`2`) | **2** | 2 passed |
| `screenrec-encoder` | lib (`10`) + `tests/mf_lifetime_test.rs` (`5`) + `tests/mf_trimmer_test.rs` (`17`) | **32** | 32 passed |
| `screenrec-hotkey` | lib (`2`) | **2** | 2 passed |
| `screenrec-region-selector` | lib (`0`) | **0** | N/A |
| **Total Workspace Tests** | **9 doc-test binaries (0 tests)** | **110** | **110 passed, 0 failed, 0 ignored** |

Individual required package runs:
- `cargo test -p screenrec-core`: **22 passed, 0 failed**
- `cargo test -p screenrec-encoder`: **32 passed, 0 failed** (`10` unit + `5` `mf_lifetime_test` + `17` `mf_trimmer_test`)
- `cargo test -p screenrec-desktop-shell`: **24 passed, 0 failed** (`17` unit + `2` `stream_api_test` + `4` `trim_api_test` + `1` `webcam_api_test`)

Phase 1–7 Hardware CLI Regression Suites (all exited `0`):
- `--test-audio-devices`, `--test-webcam` (10s live camera streaming `29.18 fps`, snapshot, 3× cycles), `--test-lifecycle` (Cases 1–4 + 3× consecutive runs), `--test-library`, `--test-settings` (15fps, 60fps, 720p, Low/High bitrate, Software MFT, no-cursor + security checks), `--test-screenshot` (WGC/PNG + Clipboard `CF_DIB` + concurrent video recording), `--test-av-pause` (4× pause/resume pauses excluded cleanly, `291` frames, `237` AAC blocks), `--test-webcam-ui` (7/7 camera coordinator preemption & idle return checks), `--test-deterministic-sync`, `--bench-isolated webcam 5`.

---

## 13. Performance & Resource Measurements

Measured via `step7_probe` (`GetProcessTimes` & `GetProcessMemoryInfo` on Windows):

| Scenario | Wall Time | Finalize Time | CPU (User / Kernel) | Peak RAM | Output Size | Frames / Rate / Audio |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `live_av_pause` (`1600x900` 60fps VFR, `2.8s`, `Auto`/QSV) | `2438.74 ms` | `63.84 ms` | `2141 / 203 ms` (`2344 ms`) | `210.58 MB` | `1,442,203 B` | `169` frames, `59.99 fps`, `132` AAC (`135,168` PCM) |
| `live_av_pause` (`1600x900` 60fps VFR, `2.8s`, `Software`) | `2448.45 ms` | `188.00 ms` | `6953 / 329 ms` (`7282 ms`) | `375.59 MB` | `704,983 B` | `169` frames, `60.36 fps`, `132` AAC (`135,168` PCM) |
| `live_video_only` (`1600x900` 60fps, `2.0s`, `Auto`/QSV) | `1419.28 ms` | `44.66 ms` | `1484 / 203 ms` (`1687 ms`) | `375.59 MB` | `736,927 B` | `120` frames, `60.00 fps`, video-only |
| `det_sync` (`1600x900` 30fps, `3.2s`, `Auto`/QSV) | `1376.23 ms` | `54.23 ms` | `1313 / 218 ms` (`1531 ms`) | `375.59 MB` | `1,213,697 B` | `97` frames, `30.16 fps`, `150` AAC (`0.00 ms` marker offset) |
| `long_16s` (`640x360` 30fps, `13.0s` cut, `Auto`/QSV) | `1149.14 ms` | `38.41 ms` | `1922 / 329 ms` (`2251 ms`) | `375.59 MB` | `1,281,238 B` | `390` frames, `30.00 fps`, `610` AAC (`624,640` PCM) |
| `long_16s` (`640x360` 30fps, `13.0s` cut, `Software`) | `1082.58 ms` | `286.19 ms` | `2765 / 171 ms` (`2936 ms`) | `375.59 MB` | `296,377 B` | `390` frames, `30.00 fps`, `610` AAC (`624,640` PCM) |

*(Process GPU memory counters were not sampled directly; D3D11 DXGI surface backing counts (`dxgi_samples` vs `cpu_samples`) were recorded per frame.)*

---

## 14. Known Limitations

1. **Re-Encode Only (v1)**: Every export re-encodes selected video/audio frames for sample/frame accuracy rather than stream-copying GOP chunks.
2. **AAC Container Quantization & Startup MDCT Attenuation**: Windows AAC-LC output frames are quantized to 1024-sample access units (`~21.33 ms` at 48 kHz), with `~461` samples of startup MDCT attenuation when signal energy starts immediately at `t = 0` and trailing access-unit zero-padding (`elst` boxes are not emitted).
3. **Non-Trivial `elst` Edit Lists Unsupported**: Third-party MP4 sources with non-trivial `elst` (`media_time > 0` / shifted edit entries) are explicitly rejected to avoid silent A/V desync under `IMFSourceReader`.
4. **Decoder DXVA Runtime Confirmation**: `dxva_activation` remains `DxvaActivationStatus::Unknown` on inbox Microsoft decoders because Media Foundation does not expose a positive runtime hardware-decode attribute alongside `IMFDXGIBuffer` output.
5. **Single Active Export Job**: Concurrent multi-job queueing is deferred; attempting a second export or starting recording during export returns `409 Conflict` / `AdmissionConflict`.

---

## 15. Unverified Hardware & Environment Scenarios

The following configurations were **not present on the test machine** and remain unverified:
- Discrete NVIDIA GPUs (NVENC / NVDEC) and discrete/integrated AMD GPUs (AMF / VCN).
- Multi-GPU hybrid laptop MUX / cross-adapter display topologies.
- Physical external USB capture cards or multi-monitor DPI scaling combinations across heterogeneous refresh rates (`120 Hz` / `144 Hz`+) during editor runs.
- Non-Windows browsers (only Microsoft Edge on Windows is supported/tested for the desktop App Mode shell).
- Direct physical interactive long-duration (> 2 min) manual mouse-drag user session waiting through a live 120s browser ticket TTL clock (ticket renewal math & shortened-TTL ticket expiry were verified via automated unit/API tests instead).

---

## 16. Final v1 Editor Acceptance Decision

**ACCEPTED FOR PHASE 8 v1 CLOSURE.**  
All 7 implementation steps of Phase 8 pass cleanly on Windows 10/11 (Intel(R) HD Graphics Family), reconciling to **110 passing Rust workspace tests (`0` failed)**, **12 passing UI tests (`0` failed)**, passing headless Microsoft Edge App Mode E2E runs against real Media Foundation MP4 capture/trim exports verified by both `audit_trimmed_mp4_via_mf` and `ffprobe`/`ffmpeg`, and passing Phase 1–7 hardware regression suites.
