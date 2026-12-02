import type {
  EncoderMode,
  ExportJobState,
  ExportJobStatus,
  RecordingItem,
  TrimApiResponse,
} from '../types';

export const MIN_TRIM_DURATION_MS = 100;

export interface TrimValidationResult {
  valid: boolean;
  error: string | null;
  selectedDurationMs: number;
}

export interface TimestampParseResult {
  ok: boolean;
  ms: number;
  error: string | null;
}

export interface VideoPlaybackSnapshot {
  currentTimeSec: number;
  wasPlaying: boolean;
}

export function getSessionAuthToken(): string | undefined {
  if (typeof window === 'undefined') return undefined;
  const initial = (window as any).__INITIAL_DATA__;
  const token = initial?.auth_token || initial?.authToken;
  return typeof token === 'string' && token.length > 0 ? token : undefined;
}

export function isEditableMp4Recording(item: RecordingItem): boolean {
  const lower = item.filename.toLowerCase();
  if (!lower.endsWith('.mp4') || lower.endsWith('.partial.mp4')) {
    return false;
  }
  return item.duration_secs > 0;
}

export function formatTimestampMs(totalMs: number): string {
  const clamped = Number.isFinite(totalMs) ? Math.max(0, Math.round(totalMs)) : 0;
  const ms = clamped % 1000;
  const totalSeconds = Math.floor(clamped / 1000);
  const seconds = totalSeconds % 60;
  const totalMinutes = Math.floor(totalSeconds / 60);
  const minutes = totalMinutes % 60;
  const hours = Math.floor(totalMinutes / 60);
  return `${String(hours).padStart(2, '0')}:${String(minutes).padStart(2, '0')}:${String(
    seconds
  ).padStart(2, '0')}.${String(ms).padStart(3, '0')}`;
}

/**
 * Parse `HH:MM:SS.mmm`, `MM:SS.mmm`, or seconds (`12.450`) into integer milliseconds.
 * Never invents sub-millisecond precision.
 */
export function parseTimestampInputToMs(rawInput: string): TimestampParseResult {
  const trimmed = rawInput.trim();
  if (!trimmed) {
    return { ok: false, ms: 0, error: 'Timestamp cannot be empty' };
  }
  if (trimmed.startsWith('-')) {
    return { ok: false, ms: 0, error: 'Timestamp cannot be negative' };
  }

  const parts = trimmed.split(':');
  if (parts.length > 3) {
    return { ok: false, ms: 0, error: 'Use HH:MM:SS.mmm or MM:SS.mmm format' };
  }

  const secPart = parts[parts.length - 1];
  const secMatch = /^(\d+)(?:\.(\d+))?$/.exec(secPart);
  if (!secMatch) {
    return { ok: false, ms: 0, error: 'Invalid timestamp format' };
  }

  const wholeSecs = Number.parseInt(secMatch[1], 10);
  const fracRaw = secMatch[2] ?? '';
  const fracPadded = (fracRaw + '000').slice(0, 3);
  const fracMs = Number.parseInt(fracPadded, 10);

  let mins = 0;
  let hours = 0;
  if (parts.length === 2) {
    if (!/^\d+$/.test(parts[0])) {
      return { ok: false, ms: 0, error: 'Invalid minutes field' };
    }
    mins = Number.parseInt(parts[0], 10);
  } else if (parts.length === 3) {
    if (!/^\d+$/.test(parts[0]) || !/^\d+$/.test(parts[1])) {
      return { ok: false, ms: 0, error: 'Invalid hours or minutes field' };
    }
    hours = Number.parseInt(parts[0], 10);
    mins = Number.parseInt(parts[1], 10);
  }

  if ((parts.length >= 2 && wholeSecs >= 60) || (parts.length === 3 && mins >= 60)) {
    return { ok: false, ms: 0, error: 'Minutes and seconds must be below 60' };
  }

  const totalMs = (((hours * 60 + mins) * 60 + wholeSecs) * 1000) + fracMs;
  if (!Number.isSafeInteger(totalMs) || totalMs < 0) {
    return { ok: false, ms: 0, error: 'Timestamp out of valid range' };
  }

  return { ok: true, ms: totalMs, error: null };
}

export function validateTrimSelection(
  startMs: number,
  endMs: number,
  durationMs: number,
  metadataLoaded: boolean
): TrimValidationResult {
  if (!metadataLoaded || !Number.isFinite(durationMs) || durationMs <= 0) {
    return {
      valid: false,
      error: 'Waiting for video metadata before validating trim range',
      selectedDurationMs: 0,
    };
  }
  if (!Number.isInteger(startMs) || !Number.isInteger(endMs)) {
    return {
      valid: false,
      error: 'Trim bounds must be whole milliseconds',
      selectedDurationMs: 0,
    };
  }
  if (startMs < 0) {
    return {
      valid: false,
      error: 'Start time cannot be negative',
      selectedDurationMs: Math.max(0, endMs - startMs),
    };
  }
  if (endMs <= startMs) {
    return {
      valid: false,
      error: 'End time must be after start time',
      selectedDurationMs: 0,
    };
  }
  if (endMs > durationMs) {
    return {
      valid: false,
      error: `End time cannot exceed recording duration (${formatTimestampMs(durationMs)})`,
      selectedDurationMs: endMs - startMs,
    };
  }
  const selectedDurationMs = endMs - startMs;
  if (selectedDurationMs < MIN_TRIM_DURATION_MS) {
    return {
      valid: false,
      error: `Selected duration (${selectedDurationMs} ms) must be at least ${MIN_TRIM_DURATION_MS} ms`,
      selectedDurationMs,
    };
  }

  return {
    valid: true,
    error: null,
    selectedDurationMs,
  };
}

/**
 * Compute proactive stream ticket renewal delay (~75% of TTL, bounded safely).
 */
export function computeRenewalDelayMs(expiresInSecs?: number): number {
  const ttlSecs = typeof expiresInSecs === 'number' && expiresInSecs > 0 ? expiresInSecs : 120;
  const delayMs = Math.floor(ttlSecs * 0.75 * 1000);
  return Math.max(5_000, Math.min(90_000, delayMs));
}

export function capturePlaybackSnapshot(
  currentTimeSec: number,
  paused: boolean,
  ended: boolean
): VideoPlaybackSnapshot {
  return {
    currentTimeSec: Number.isFinite(currentTimeSec) && currentTimeSec >= 0 ? currentTimeSec : 0,
    wasPlaying: !paused && !ended,
  };
}

export function mergeMonotonicJobStatus(
  previous: ExportJobStatus | null,
  incoming: ExportJobStatus
): ExportJobStatus {
  if (!previous || previous.job_id !== incoming.job_id) {
    return incoming;
  }
  if (incoming.state === 'Completed') {
    return { ...incoming, progress_pct: 100, indeterminate: false };
  }
  const prevPct = previous.progress_pct;
  const nextPct = incoming.progress_pct;
  let mergedPct = nextPct;
  if (prevPct !== null) {
    if (nextPct === null || nextPct < prevPct) {
      mergedPct = prevPct;
    }
  }
  return {
    ...incoming,
    progress_pct: mergedPct,
  };
}

export function formatJobStateLabel(state: ExportJobState): string {
  switch (state) {
    case 'Idle':
      return 'Idle';
    case 'Queued':
      return 'Queued';
    case 'Preparing':
      return 'Preparing source';
    case 'Decoding':
      return 'Decoding frames';
    case 'Encoding':
      return 'Encoding MP4';
    case 'Finalizing':
      return 'Finalizing MP4';
    case 'Validating':
      return 'Validating output';
    case 'Committing':
      return 'Publishing file';
    case 'Cancelling':
      return 'Cancelling...';
    case 'Completed':
      return 'Export completed';
    case 'Failed':
      return 'Export failed';
    case 'Cancelled':
      return 'Export cancelled';
  }
}

export function canCancelExportJob(job: ExportJobStatus | null): {
  allowed: boolean;
  reason: string | null;
} {
  if (!job || !job.is_active) {
    return { allowed: false, reason: null };
  }
  if (job.state === 'Committing') {
    return {
      allowed: false,
      reason: 'Publishing final file — cancellation unavailable during final commit',
    };
  }
  if (job.state === 'Cancelling') {
    return { allowed: false, reason: 'Waiting for background worker to finish cancelling' };
  }
  return { allowed: true, reason: null };
}

export function isSourceLockedByJob(job: ExportJobStatus | null, recordingId: string): boolean {
  if (!job || !job.is_active || !job.source_id) return false;
  return job.source_id.toLowerCase() === recordingId.toLowerCase();
}

export function buildTrimStartRequestBody(params: {
  recordingId: string;
  startMs: number;
  endMs: number;
  outputName?: string;
  hardwarePreference?: EncoderMode;
}): {
  id: string;
  start_ms: number;
  end_ms: number;
  output_name?: string;
  hardware_preference: EncoderMode;
} {
  const cleanName = params.outputName?.trim();
  return {
    id: params.recordingId,
    start_ms: Math.max(0, Math.trunc(params.startMs)),
    end_ms: Math.max(0, Math.trunc(params.endMs)),
    ...(cleanName ? { output_name: cleanName } : {}),
    hardware_preference: params.hardwarePreference ?? 'auto',
  };
}

export function mapTrimHttpError(status: number, body?: Partial<TrimApiResponse> | null): string {
  const code = body?.code;
  if (status === 403) {
    return 'Session authentication failed or access was denied. Reopen the Media Library and try again.';
  }
  if (status === 404) {
    return 'The source recording could not be found in the output folder.';
  }
  if (status === 409) {
    if (code === 'RECORDING_IN_PROGRESS') {
      return 'Cannot start an export while a screen recording is active.';
    }
    if (code === 'EXPORT_IN_PROGRESS') {
      return 'Another export job is already running. Wait for it to finish or cancel it first.';
    }
    if (code === 'SOURCE_LOCKED_BY_EXPORT') {
      return 'This recording is currently locked by an active export job.';
    }
    if (code === 'DESTINATION_EXISTS' || code === 'DESTINATION_CONFLICT') {
      return 'A file with that output name already exists or was reserved concurrently.';
    }
    return body?.error || 'Export conflicted with an active operation.';
  }
  if (status === 400) {
    return body?.error || 'Invalid trim bounds or unsupported export parameters.';
  }
  if (status >= 500) {
    return 'An internal export server error occurred while processing your request.';
  }
  return body?.error || `Export request failed (HTTP ${status}).`;
}

export function describeMediaPlaybackError(code?: number | null): string {
  switch (code) {
    case 1:
      return 'Video playback loading was aborted.';
    case 2:
      return 'Network error while streaming video preview. Retrying stream ticket...';
    case 3:
      return 'Unable to decode this MP4 video stream in the preview player.';
    case 4:
      return 'Unsupported media format or expired stream ticket.';
    default:
      return 'Video preview could not be loaded.';
  }
}
