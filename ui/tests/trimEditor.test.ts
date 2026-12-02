import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import {
  MIN_TRIM_DURATION_MS,
  buildTrimStartRequestBody,
  canCancelExportJob,
  capturePlaybackSnapshot,
  computeRenewalDelayMs,
  describeMediaPlaybackError,
  formatJobStateLabel,
  formatTimestampMs,
  isEditableMp4Recording,
  isSourceLockedByJob,
  mapTrimHttpError,
  mergeMonotonicJobStatus,
  parseTimestampInputToMs,
  validateTrimSelection,
} from '../src/utils/trimEditor.ts';
import type { ExportJobState, ExportJobStatus, RecordingItem } from '../src/types.ts';

function makeRecording(overrides: Partial<RecordingItem> = {}): RecordingItem {
  return {
    id: 'clip_1.mp4',
    filename: 'clip_1.mp4',
    path: 'C:\\Videos\\clip_1.mp4',
    file_size_bytes: 1024 * 1024,
    created_at_secs: 1700000000,
    modified_at_secs: 1700000000,
    duration_secs: 12.45,
    width: 1920,
    height: 1080,
    fps: 60,
    has_audio: true,
    thumbnail_url: '/api/recordings/thumbnail?id=clip_1.mp4',
    ...overrides,
  };
}

function makeJob(overrides: Partial<ExportJobStatus> = {}): ExportJobStatus {
  return {
    job_id: 'osr_trim_0123456789abcdef0123456789abcdef',
    state: 'Encoding',
    is_active: true,
    source_id: 'clip_1.mp4',
    output_filename: 'clip_1_trimmed.mp4',
    progress_pct: 42,
    indeterminate: false,
    updated_at_epoch_ms: 1700000000000,
    ...overrides,
  };
}

describe('trimEditor utility helpers', () => {
  it('identifies editable completed MP4 recordings cleanly', () => {
    assert.equal(isEditableMp4Recording(makeRecording()), true);
    assert.equal(
      isEditableMp4Recording(makeRecording({ filename: 'clip_1.osr_trim_1.partial.mp4' })),
      false
    );
    assert.equal(
      isEditableMp4Recording(makeRecording({ filename: 'shot_1.png' })),
      false
    );
    assert.equal(isEditableMp4Recording(makeRecording({ duration_secs: 0 })), false);
  });

  it('formats and parses integer millisecond timestamps cleanly', () => {
    assert.equal(formatTimestampMs(0), '00:00:00.000');
    assert.equal(formatTimestampMs(12_450), '00:00:12.450');
    assert.equal(formatTimestampMs(3_661_009), '01:01:01.009');

    assert.deepEqual(parseTimestampInputToMs('00:00:12.450'), {
      ok: true,
      ms: 12_450,
      error: null,
    });
    assert.deepEqual(parseTimestampInputToMs('01:02.5'), {
      ok: true,
      ms: 62_500,
      error: null,
    });
    assert.deepEqual(parseTimestampInputToMs('5'), {
      ok: true,
      ms: 5_000,
      error: null,
    });
    assert.equal(parseTimestampInputToMs('-1').ok, false);
    assert.equal(parseTimestampInputToMs('').ok, false);
    assert.equal(parseTimestampInputToMs('00:99.000').ok, false);
  });

  it('validates trim bounds according to backend rules', () => {
    assert.equal(MIN_TRIM_DURATION_MS, 100);
    assert.equal(validateTrimSelection(0, 5_000, 10_000, false).valid, false);
    assert.equal(validateTrimSelection(-1, 5_000, 10_000, true).valid, false);
    assert.equal(validateTrimSelection(5_000, 5_000, 10_000, true).valid, false);
    assert.equal(validateTrimSelection(6_000, 5_000, 10_000, true).valid, false);
    assert.equal(validateTrimSelection(0, 10_001, 10_000, true).valid, false);
    assert.equal(validateTrimSelection(1_000, 1_099, 10_000, true).valid, false);

    const ok = validateTrimSelection(1_000, 1_100, 10_000, true);
    assert.equal(ok.valid, true);
    assert.equal(ok.selectedDurationMs, 100);
  });

  it('builds safe trim start requests without filesystem paths', () => {
    const req = buildTrimStartRequestBody({
      recordingId: 'clip_1.mp4',
      startMs: 250.9,
      endMs: 1450.2,
      outputName: '  my_cut  ',
      hardwarePreference: 'hardware',
    });
    assert.deepEqual(req, {
      id: 'clip_1.mp4',
      start_ms: 250,
      end_ms: 1450,
      output_name: 'my_cut',
      hardware_preference: 'hardware',
    });
    assert.equal('path' in req, false);
    assert.equal('source_path' in req, false);
    assert.equal('output_path' in req, false);
  });

  it('maps HTTP 400/403/404/409/500 statuses safely and enforces monotonic progress', () => {
    assert.match(mapTrimHttpError(400, { error: 'Duration too short' }), /Duration too short/);
    assert.match(mapTrimHttpError(403), /authentication/i);
    assert.match(mapTrimHttpError(404), /not be found/i);
    assert.match(mapTrimHttpError(409, { code: 'RECORDING_IN_PROGRESS' }), /screen recording is active/i);
    assert.match(mapTrimHttpError(409, { code: 'EXPORT_IN_PROGRESS' }), /already running/i);
    assert.match(mapTrimHttpError(409, { code: 'SOURCE_LOCKED_BY_EXPORT' }), /locked by an active export/i);
    assert.match(mapTrimHttpError(500), /internal export server error/i);

    const prev = makeJob({ progress_pct: 60 });
    const regressed = mergeMonotonicJobStatus(prev, makeJob({ progress_pct: 40 }));
    assert.equal(regressed.progress_pct, 60);

    const indet = mergeMonotonicJobStatus(
      prev,
      makeJob({ state: 'Finalizing', progress_pct: null, indeterminate: true })
    );
    assert.equal(indet.progress_pct, 60);
    assert.equal(indet.indeterminate, true);

    const done = mergeMonotonicJobStatus(prev, makeJob({ state: 'Completed', is_active: false }));
    assert.equal(done.progress_pct, 100);
    assert.equal(done.indeterminate, false);
  });

  it('handles cancellation permissions, source lock checks, states, and ticket renewal timing', () => {
    const states: ExportJobState[] = [
      'Idle',
      'Queued',
      'Preparing',
      'Decoding',
      'Encoding',
      'Finalizing',
      'Validating',
      'Committing',
      'Cancelling',
      'Completed',
      'Failed',
      'Cancelled',
    ];
    for (const s of states) {
      assert.ok(formatJobStateLabel(s).length > 0);
    }

    assert.equal(canCancelExportJob(makeJob({ state: 'Encoding' })).allowed, true);
    assert.equal(canCancelExportJob(makeJob({ state: 'Committing' })).allowed, false);
    assert.equal(canCancelExportJob(makeJob({ state: 'Cancelling' })).allowed, false);
    assert.equal(canCancelExportJob(makeJob({ state: 'Completed', is_active: false })).allowed, false);

    assert.equal(isSourceLockedByJob(makeJob({ source_id: 'Clip_1.mp4' }), 'clip_1.mp4'), true);
    assert.equal(
      isSourceLockedByJob(makeJob({ state: 'Completed', is_active: false }), 'clip_1.mp4'),
      false
    );

    assert.equal(computeRenewalDelayMs(120), 90_000);
    assert.deepEqual(capturePlaybackSnapshot(4.25, false, false), {
      currentTimeSec: 4.25,
      wasPlaying: true,
    });
    assert.deepEqual(capturePlaybackSnapshot(4.25, true, false), {
      currentTimeSec: 4.25,
      wasPlaying: false,
    });
    assert.match(describeMediaPlaybackError(4), /Unsupported media format/i);
  });
});
