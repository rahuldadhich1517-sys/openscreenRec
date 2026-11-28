# Phase 2 — Reliability & Lifecycle Validation Report

**Date**: 2026-11-26  
**Component**: OpenScreenRec Recording Pipeline (`screenrec-capture`, `screenrec-encoder`, `screenrec-app`)  
**Engine**: Windows Graphics Capture (WGC) + Direct3D 11 + Media Foundation Sink Writer  
**Verification Tool**: Automated Lifecycle Validation Suite (`--test-lifecycle`) + `ffprobe`  

---

## 1. Executive Summary

Phase 2 reliability testing validated the full lifecycle of the OpenScreenRec recording pipeline under normal, edge, stress, and cancellation scenarios. 

All lifecycle test cases passed with 100% success rate, zero deadlocks, zero COM apartment faults, zero thread leaks, and 100% container integrity confirmed by `ffprobe`.

---

## 2. Test Cases & Results Matrix

| Test Case | Scenario / Workflow | Target Duration | Captured Frames | Result | Notes / Validation |
|---|---|---|---|---|---|
| **Case 1** | **Start → Stop (Basic Lifecycle)** | ~2.0s | 59 frames | **PASS** | Valid MP4 container, `moov` atom written, 679 KB. |
| **Case 2** | **Start → Pause → Resume → Stop** | 1.5s active + 1.5s paused + 1.5s active (4.5s wall-clock) | 89 frames | **PASS** | MP4 playback duration = 2.97s. **Paused 1.5s duration was cleanly excluded** from playback. Timestamps remained strictly monotonic. |
| **Case 3** | **Start → Repeated Pause/Resume (Stress)** | 3 consecutive pause/resume cycles (4.8s wall-clock) | 95 frames | **PASS** | Playback duration = 3.17s. All 3 pause gaps cleanly excised without audio/video drift or PTS stutter. |
| **Case 4** | **Start → Cancel (Discard Partial)** | 1.5s active before cancellation | 0 frames saved | **PASS** | `cancel()` invoked: capture stopped immediately, encoder thread exited without finalizing, **partial file automatically purged from disk**. Zero orphan files. |
| **Case 5** | **Consecutive Recording Sessions** | 3 back-to-back start/stop recording sessions | Session 1: 36 frames<br>Session 2: 35 frames<br>Session 3: 36 frames | **PASS** | Re-entrancy validated. COM apartment and Direct3D 11 device contexts cleanly re-initialized across sessions with zero resource leaks or device removal errors. |
| **Case 6** | **Stop during Active Frame Acquisition** | Stop called immediately after 150ms of acquisition | 5 frames | **PASS** | Pipeline handled ultra-fast teardown gracefully. Encoder flushed 5 frames, finalized container, and produced valid playable MP4. |

---

## 3. Timestamp Monotonicity & Pause/Resume Correctness

In screen recording, pauses must not create dead frozen video intervals during playback, and resumed footage must maintain strictly increasing Presentation Timestamps (PTS) to prevent player stutter or container corruption.

### Monotonic PTS Formula
OpenScreenRec implements high-precision pause time accounting and monotonic PTS enforcement in `crates/app/src/recording.rs`:

```rust
// 1. Accumulate total paused duration in 100-nanosecond units
if is_paused {
    if pause_start.is_none() { pause_start = Some(Instant::now()); }
    continue; // Drop frames captured while paused
} else if let Some(ps) = pause_start.take() {
    total_paused_100ns += (ps.elapsed().as_nanos() / 100) as i64;
}

// 2. Adjust presentation timestamp by excising paused intervals
let raw_ts = frame.timestamp_100ns;
let first = *first_ts.get_or_insert(raw_ts);
let mut pts = (raw_ts - first) - total_paused_100ns;

// 3. Strict non-decreasing invariant for container compatibility
if pts <= last_written_pts && first_ts.is_some() && encoder.frame_duration_100ns > 0 {
    pts = last_written_pts + encoder.frame_duration_100ns;
}
last_written_pts = pts;
```

### Empirical Verification
- **Case 2 Verification**: Wall-clock elapsed time was **4.50s**, while MP4 playback duration was **2.97s** (active capture: 1.5s + 1.5s). The 1.5s paused interval was entirely removed from playback.
- **`ffprobe` Stream Verification**: Confirmed no presentation timestamp regressions (`pts_time` strictly increasing, packet duration uniformly 33.3ms).

---

## 4. Cancellation & Clean Teardown Protocol

The `ActiveRecording::cancel()` method was verified to ensure complete resource cleanup:

1. `stop_flag.store(true, Ordering::SeqCst)` signals the capture engine and encoder thread.
2. `capture.stop()` unregisters the `FrameArrived` event handler via `RemoveFrameArrived`, closes the capture session, and closes the frame pool.
3. `encoder_tx.send_timeout(CaptureMessage::Cancel, 500ms)` instructs `video-encoder-thread` to immediately abort.
4. The encoder thread drops `Mp4VideoEncoder` **without calling `Finalize()`**, leaving incomplete media unfinalized.
5. `ActiveRecording::cancel()` deletes the incomplete file from disk, ensuring no partial or corrupted files clutter the user's video folder.

---

## 5. Thread Synchronization & Deadlock Prevention

All operations are guarded against indefinite blocking:
- **Frame Receive**: Uses `recv_timeout(100ms)` rather than unbounded `recv()`.
- **Shutdown Signal**: Explicit `CaptureMessage::Stop` command wakes up the receive loop immediately.
- **Thread Join**: Main thread awaits completion via a dedicated bounded channel with a 15-second timeout, completely eliminating indefinite thread joins.
- **Safety Watchdog**: An automated watchdog thread (`duration + 60s`) monitors the process to guarantee prompt termination under any OS-level driver fault.
