import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Loader2,
  Pause,
  Play,
  RotateCcw,
  Scissors,
  Square,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import type {
  EncoderMode,
  ExportJobStatus,
  RecordingItem,
  RecordingState,
  StreamTicketResponse,
  TrimApiResponse,
} from '../types';
import { subscribeAuthenticatedSse } from '../utils/sseClient';
import {
  buildTrimStartRequestBody,
  canCancelExportJob,
  capturePlaybackSnapshot,
  computeRenewalDelayMs,
  describeMediaPlaybackError,
  formatJobStateLabel,
  formatTimestampMs,
  getSessionAuthToken,
  mapTrimHttpError,
  mergeMonotonicJobStatus,
  parseTimestampInputToMs,
  validateTrimSelection,
  type VideoPlaybackSnapshot,
} from '../utils/trimEditor';

export interface VideoEditorModalProps {
  recording: RecordingItem;
  hardwarePreference?: EncoderMode;
  recordingState?: RecordingState;
  onClose: () => void;
  onJobStatusChange?: (job: ExportJobStatus | null) => void;
  onExportCompleted?: (job: ExportJobStatus) => void;
}

export const VideoEditorModal: React.FC<VideoEditorModalProps> = ({
  recording,
  hardwarePreference = 'auto',
  recordingState = 'Idle',
  onClose,
  onJobStatusChange,
  onExportCompleted,
}) => {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const ticketReqSeqRef = useRef<number>(0);
  const renewalTimerRef = useRef<number | null>(null);
  const pendingRestoreRef = useRef<VideoPlaybackSnapshot | null>(null);
  const mediaErrorRetryRef = useRef<number>(0);
  const completedReportedRef = useRef<string | null>(null);
  const onCloseRef = useRef(onClose);
  const onJobStatusChangeRef = useRef(onJobStatusChange);
  const onExportCompletedRef = useRef(onExportCompleted);
  const initialDurationSecsRef = useRef(recording.duration_secs);
  onCloseRef.current = onClose;
  onJobStatusChangeRef.current = onJobStatusChange;
  onExportCompletedRef.current = onExportCompleted;
  initialDurationSecsRef.current = recording.duration_secs;

  // Playback & stream ticket state
  const [streamUrl, setStreamUrl] = useState<string | null>(null);
  const [ticketLoading, setTicketLoading] = useState<boolean>(true);
  const [ticketError, setTicketError] = useState<string | null>(null);
  const [isBuffering, setIsBuffering] = useState<boolean>(false);
  const [playbackError, setPlaybackError] = useState<string | null>(null);
  const [metadataLoaded, setMetadataLoaded] = useState<boolean>(false);
  const [durationMs, setDurationMs] = useState<number>(
    Math.max(0, Math.round((recording.duration_secs || 0) * 1000))
  );
  const [currentTimeMs, setCurrentTimeMs] = useState<number>(0);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [isMuted, setIsMuted] = useState<boolean>(false);
  const [volume, setVolume] = useState<number>(1);
  const [previewSelectionActive, setPreviewSelectionActive] = useState<boolean>(false);

  // Trim selection state (canonical integer milliseconds)
  const [startMs, setStartMs] = useState<number>(0);
  const [endMs, setEndMs] = useState<number>(
    Math.max(0, Math.round((recording.duration_secs || 0) * 1000))
  );
  const [startInput, setStartInput] = useState<string>(formatTimestampMs(0));
  const [endInput, setEndInput] = useState<string>(
    formatTimestampMs(Math.max(0, Math.round((recording.duration_secs || 0) * 1000)))
  );
  const [startInputError, setStartInputError] = useState<string | null>(null);
  const [endInputError, setEndInputError] = useState<string | null>(null);

  // Output filename & export coordinator state
  const defaultOutputStem = useMemo(
    () => `${recording.filename.replace(/\.mp4$/i, '')}_trimmed`,
    [recording.filename]
  );
  const [outputName, setOutputName] = useState<string>('');
  const [job, setJob] = useState<ExportJobStatus | null>(null);
  const [isSubmittingExport, setIsSubmittingExport] = useState<boolean>(false);
  const [isCancelling, setIsCancelling] = useState<boolean>(false);
  const [exportError, setExportError] = useState<string | null>(null);

  const clearRenewalTimer = useCallback(() => {
    if (renewalTimerRef.current !== null) {
      window.clearTimeout(renewalTimerRef.current);
      renewalTimerRef.current = null;
    }
  }, []);

  const updateJob = useCallback(
    (incoming: ExportJobStatus | null, allowCompletionToast = true) => {
      if (!incoming) {
        setJob(null);
        onJobStatusChangeRef.current?.(null);
        return;
      }
      setJob((prev) => {
        const merged = mergeMonotonicJobStatus(prev, incoming);
        onJobStatusChangeRef.current?.(merged);
        if (
          allowCompletionToast &&
          merged.state === 'Completed' &&
          merged.job_id &&
          completedReportedRef.current !== merged.job_id
        ) {
          completedReportedRef.current = merged.job_id;
          onExportCompletedRef.current?.(merged);
        }
        return merged;
      });
    },
    []
  );

  const requestStreamTicket = useCallback(
    async (mode: 'initial' | 'renewal' | 'retry') => {
      const seq = ++ticketReqSeqRef.current;
      clearRenewalTimer();

      if (mode === 'initial') {
        setTicketLoading(true);
        setTicketError(null);
        setPlaybackError(null);
        setMetadataLoaded(false);
        mediaErrorRetryRef.current = 0;
      } else if (videoRef.current) {
        pendingRestoreRef.current = capturePlaybackSnapshot(
          videoRef.current.currentTime,
          videoRef.current.paused,
          videoRef.current.ended
        );
      }

      try {
        const token = getSessionAuthToken();
        const headers: Record<string, string> = { 'Content-Type': 'application/json' };
        if (token) headers['X-OpenScreenRec-Token'] = token;

        const res = await fetch('/api/recordings/stream_ticket', {
          method: 'POST',
          headers,
          cache: 'no-store',
          body: JSON.stringify({ id: recording.id }),
        });

        const data: StreamTicketResponse = await res.json().catch(() => ({ success: false }));
        if (seq !== ticketReqSeqRef.current) {
          return;
        }
        if (!res.ok || !data.success || !data.stream_url) {
          throw new Error(data.error || `Unable to obtain stream ticket (HTTP ${res.status})`);
        }

        setTicketError(null);
        setPlaybackError(null);
        setStreamUrl(data.stream_url);

        const delayMs = computeRenewalDelayMs(data.expires_in_secs);
        renewalTimerRef.current = window.setTimeout(() => {
          void requestStreamTicket('renewal');
        }, delayMs);
      } catch (err: any) {
        if (seq !== ticketReqSeqRef.current) {
          return;
        }
        setTicketError(err?.message || 'Failed to authorize video stream preview.');
      } finally {
        if (seq === ticketReqSeqRef.current) {
          setTicketLoading(false);
        }
      }
    },
    [clearRenewalTimer, recording.id]
  );

  const fetchCurrentJobStatus = useCallback(
    async (specificJobId?: string, allowCompletionToast = false) => {
      try {
        const token = getSessionAuthToken();
        const headers: Record<string, string> = {};
        if (token) headers['X-OpenScreenRec-Token'] = token;
        const query = specificJobId
          ? `?job_id=${encodeURIComponent(specificJobId)}`
          : '';
        const res = await fetch(`/api/recordings/trim/status${query}`, {
          method: 'GET',
          headers,
          cache: 'no-store',
        });
        if (!res.ok) return;
        const data: TrimApiResponse = await res.json().catch(() => ({ success: false }));
        if (data.success && data.job && data.job.state !== 'Idle') {
          if (data.job.is_active || data.job.source_id === recording.id) {
            updateJob(data.job, allowCompletionToast || Boolean(specificJobId));
          }
        }
      } catch {
        // Reconnect status recovery will retry cleanly on next SSE reconnect or poll
      }
    },
    [recording.id, updateJob]
  );

  // Issue ticket and recover retained/active backend job state when recording opens
  useEffect(() => {
    setStartMs(0);
    const initialDur = Math.max(0, Math.round((initialDurationSecsRef.current || 0) * 1000));
    setDurationMs(initialDur);
    setEndMs(initialDur);
    setStartInput(formatTimestampMs(0));
    setEndInput(formatTimestampMs(initialDur));
    setStartInputError(null);
    setEndInputError(null);
    setOutputName('');
    setExportError(null);
    setCurrentTimeMs(0);
    setIsPlaying(false);
    setPreviewSelectionActive(false);

    void requestStreamTicket('initial');
    void fetchCurrentJobStatus();

    return () => {
      ticketReqSeqRef.current += 1;
      clearRenewalTimer();
    };
  }, [clearRenewalTimer, fetchCurrentJobStatus, recording.id, requestStreamTicket]);

  // Authenticated fetch-based SSE subscription for trim_progress & library_updated
  const activeJobIdRef = useRef<string | null>(null);
  activeJobIdRef.current = job?.job_id ?? null;

  useEffect(() => {
    const token = getSessionAuthToken();
    const unsubscribe = subscribeAuthenticatedSse({
      url: '/api/events',
      authToken: token,
      onReconnect: () => {
        void fetchCurrentJobStatus(activeJobIdRef.current ?? undefined);
      },
      onMessage: (rawData) => {
        try {
          const evt = JSON.parse(rawData);
          if (evt?.type === 'trim_progress' && evt.payload) {
            const incoming = evt.payload as ExportJobStatus;
            if (incoming.state === 'Idle') return;
            if (
              incoming.is_active ||
              incoming.source_id === recording.id ||
              incoming.job_id === activeJobIdRef.current
            ) {
              updateJob(incoming);
            }
          }
        } catch {
          // Ignore malformed or heartbeat comments
        }
      },
    });

    return () => {
      unsubscribe();
    };
  }, [fetchCurrentJobStatus, recording.id, updateJob]);

  // Safe Escape close only when focus is not inside an editable input
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) {
        target.blur();
        return;
      }
      e.stopPropagation();
      onCloseRef.current();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, []);

  const handleLoadedMetadata = () => {
    const video = videoRef.current;
    if (!video) return;
    setIsBuffering(false);
    setPlaybackError(null);

    const rawDurationSec = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : 0;
    const loadedDurMs = Math.max(0, Math.round(rawDurationSec * 1000));
    if (loadedDurMs > 0) {
      setDurationMs(loadedDurMs);
    }

    const restore = pendingRestoreRef.current;
    if (restore) {
      pendingRestoreRef.current = null;
      const clampedSec =
        rawDurationSec > 0 ? Math.min(rawDurationSec, Math.max(0, restore.currentTimeSec)) : 0;
      video.currentTime = clampedSec;
      setCurrentTimeMs(Math.round(clampedSec * 1000));
      if (restore.wasPlaying) {
        video.play().catch(() => {});
      }
    } else if (!metadataLoaded && loadedDurMs > 0) {
      setStartMs(0);
      setEndMs(loadedDurMs);
      setStartInput(formatTimestampMs(0));
      setEndInput(formatTimestampMs(loadedDurMs));
      setStartInputError(null);
      setEndInputError(null);
    }

    setMetadataLoaded(loadedDurMs > 0);
  };

  const handleVideoTimeUpdate = () => {
    const video = videoRef.current;
    if (!video) return;
    const curMs = Math.max(0, Math.round(video.currentTime * 1000));
    setCurrentTimeMs(curMs);
    if (previewSelectionActive && curMs >= endMs) {
      video.pause();
      video.currentTime = endMs / 1000;
      setPreviewSelectionActive(false);
      setIsPlaying(false);
    }
  };

  const handleVideoError = () => {
    const video = videoRef.current;
    const code = video?.error?.code ?? null;
    setIsBuffering(false);
    setIsPlaying(false);

    if ((code === 2 || code === 4) && mediaErrorRetryRef.current < 1) {
      mediaErrorRetryRef.current += 1;
      setPlaybackError(describeMediaPlaybackError(code));
      void requestStreamTicket('retry');
      return;
    }
    setPlaybackError(describeMediaPlaybackError(code));
  };

  const handlePlayPause = () => {
    const video = videoRef.current;
    if (!video || !streamUrl) return;
    if (video.paused || video.ended) {
      setPreviewSelectionActive(false);
      video.play().catch(() => {});
    } else {
      setPreviewSelectionActive(false);
      video.pause();
    }
  };

  const handlePreviewSelection = () => {
    const video = videoRef.current;
    if (!video || !streamUrl || !trimValidation.valid) return;
    video.currentTime = startMs / 1000;
    setCurrentTimeMs(startMs);
    setPreviewSelectionActive(true);
    video.play().catch(() => {});
  };

  const handleSeekMs = (targetMs: number) => {
    const clamped = Math.max(0, Math.min(durationMs, Math.round(targetMs)));
    setCurrentTimeMs(clamped);
    if (clamped < startMs || clamped >= endMs) {
      setPreviewSelectionActive(false);
    }
    if (videoRef.current) {
      videoRef.current.currentTime = clamped / 1000;
    }
  };

  const handleToggleMute = () => {
    const nextMuted = !isMuted;
    setIsMuted(nextMuted);
    if (videoRef.current) {
      videoRef.current.muted = nextMuted;
    }
  };

  const handleVolumeChange = (nextVol: number) => {
    const clamped = Math.max(0, Math.min(1, nextVol));
    setVolume(clamped);
    if (videoRef.current) {
      videoRef.current.volume = clamped;
      if (clamped > 0 && isMuted) {
        videoRef.current.muted = false;
        setIsMuted(false);
      }
    }
  };

  const applyStartMs = (nextStartMs: number) => {
    const rounded = Math.round(nextStartMs);
    setStartMs(rounded);
    setStartInput(formatTimestampMs(rounded));
    setStartInputError(null);
  };

  const applyEndMs = (nextEndMs: number) => {
    const rounded = Math.round(nextEndMs);
    setEndMs(rounded);
    setEndInput(formatTimestampMs(rounded));
    setEndInputError(null);
  };

  const handleStartInputChange = (raw: string) => {
    setStartInput(raw);
    const parsed = parseTimestampInputToMs(raw);
    if (!parsed.ok) {
      setStartInputError(parsed.error);
      return;
    }
    setStartInputError(null);
    setStartMs(parsed.ms);
  };

  const handleEndInputChange = (raw: string) => {
    setEndInput(raw);
    const parsed = parseTimestampInputToMs(raw);
    if (!parsed.ok) {
      setEndInputError(parsed.error);
      return;
    }
    setEndInputError(null);
    setEndMs(parsed.ms);
  };

  const trimValidation = useMemo(
    () => validateTrimSelection(startMs, endMs, durationMs, metadataLoaded),
    [startMs, endMs, durationMs, metadataLoaded]
  );

  const hasParseError = Boolean(startInputError || endInputError);
  const activeOtherJob = Boolean(job && job.is_active && job.source_id !== recording.id);
  const isThisJobActive = Boolean(job && job.is_active && job.source_id === recording.id);
  const recordingBlocked = recordingState !== 'Idle';
  const exportDisabled =
    isSubmittingExport ||
    Boolean(job?.is_active) ||
    recordingBlocked ||
    hasParseError ||
    !trimValidation.valid;

  const handleStartExport = async () => {
    if (exportDisabled) return;
    setIsSubmittingExport(true);
    setExportError(null);

    try {
      const token = getSessionAuthToken();
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
      if (token) headers['X-OpenScreenRec-Token'] = token;

      const payload = buildTrimStartRequestBody({
        recordingId: recording.id,
        startMs,
        endMs,
        outputName,
        hardwarePreference,
      });

      const res = await fetch('/api/recordings/trim', {
        method: 'POST',
        headers,
        cache: 'no-store',
        body: JSON.stringify(payload),
      });

      const data: TrimApiResponse = await res.json().catch(() => ({ success: false }));
      if (!res.ok || !data.success || !data.job) {
        setExportError(mapTrimHttpError(res.status, data));
        return;
      }

      completedReportedRef.current = null;
      updateJob(data.job);
      void fetchCurrentJobStatus(data.job.job_id, true);
    } catch {
      setExportError('Network error while starting export request.');
    } finally {
      setIsSubmittingExport(false);
    }
  };

  const cancelPolicy = canCancelExportJob(job);

  const handleCancelExport = async () => {
    if (!job || !cancelPolicy.allowed || isCancelling) return;
    setIsCancelling(true);
    setExportError(null);

    try {
      const token = getSessionAuthToken();
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
      if (token) headers['X-OpenScreenRec-Token'] = token;

      const res = await fetch('/api/recordings/trim/cancel', {
        method: 'POST',
        headers,
        cache: 'no-store',
        body: JSON.stringify({ job_id: job.job_id }),
      });

      const data: TrimApiResponse = await res.json().catch(() => ({ success: false }));
      if (data.job) {
        updateJob(data.job);
      } else if (!res.ok) {
        setExportError(mapTrimHttpError(res.status, data));
      }
    } catch {
      setExportError('Failed to send export cancellation request.');
    } finally {
      setIsCancelling(false);
    }
  };

  const timelineMax = Math.max(durationMs, 1);
  const clampedStartPct = Math.max(0, Math.min(100, (startMs / timelineMax) * 100));
  const clampedEndPct = Math.max(clampedStartPct, Math.min(100, (endMs / timelineMax) * 100));
  const playheadPct = Math.max(0, Math.min(100, (currentTimeMs / timelineMax) * 100));

  return (
    <div
      className="fixed inset-0 z-50 bg-black/80 backdrop-blur-sm flex items-center justify-center p-3 sm:p-6"
      role="dialog"
      aria-modal="true"
      aria-labelledby="video-editor-modal-title"
    >
      <div className="bg-zinc-950 border border-zinc-800 rounded-xl w-full max-w-4xl max-h-[94vh] flex flex-col shadow-2xl overflow-hidden text-zinc-100">
        {/* Header */}
        <div className="flex items-center justify-between px-5 py-3.5 bg-zinc-900 border-b border-zinc-800 shrink-0">
          <div className="flex items-center gap-3 min-w-0">
            <div className="w-8 h-8 rounded-lg bg-zinc-800 border border-zinc-700 flex items-center justify-center text-zinc-200 shrink-0">
              <Scissors className="w-4 h-4" />
            </div>
            <div className="min-w-0">
              <h2
                id="video-editor-modal-title"
                className="text-sm font-semibold text-white truncate"
                title={recording.filename}
              >
                {recording.filename}
              </h2>
              <p className="text-[11px] text-zinc-400">
                {recording.width}x{recording.height} • {Math.round(recording.fps)} FPS • Non-destructive MP4 trim
              </p>
            </div>
          </div>

          <button
            type="button"
            onClick={onClose}
            aria-label="Close video editor"
            className="p-1.5 rounded-md text-zinc-400 hover:text-white hover:bg-zinc-800 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400"
            title={isThisJobActive ? 'Close editor (export continues in background)' : 'Close editor'}
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 overflow-y-auto p-4 sm:p-5 space-y-4">
          {/* Active recording conflict warning */}
          {recordingBlocked && (
            <div className="flex items-center gap-2 px-3.5 py-2.5 bg-amber-500/10 border border-amber-500/30 rounded-lg text-xs text-amber-300">
              <AlertTriangle className="w-4 h-4 shrink-0" />
              <span>Screen recording is active ({recordingState}). Preview works normally, and export will unlock when recording finishes.</span>
            </div>
          )}

          {/* Other active export notice */}
          {activeOtherJob && job && (
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5 bg-zinc-900 border border-zinc-700 rounded-lg text-xs text-zinc-300">
              <span>
                Another export (<strong className="text-white">{job.source_id}</strong>) is currently {formatJobStateLabel(job.state).toLowerCase()}.
              </span>
              {cancelPolicy.allowed && (
                <button
                  type="button"
                  onClick={handleCancelExport}
                  disabled={isCancelling}
                  className="px-2.5 py-1 rounded bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-zinc-200 text-[11px] font-medium shrink-0"
                >
                  {isCancelling ? 'Cancelling...' : 'Cancel Active Job'}
                </button>
              )}
            </div>
          )}

          {/* Video Preview Viewport */}
          <div className="relative bg-black border border-zinc-800 rounded-lg overflow-hidden aspect-video max-h-[38vh] flex items-center justify-center">
            {streamUrl && (
              <video
                ref={videoRef}
                src={streamUrl}
                className="w-full h-full object-contain"
                preload="metadata"
                muted={isMuted}
                onLoadedMetadata={handleLoadedMetadata}
                onTimeUpdate={handleVideoTimeUpdate}
                onPlay={() => setIsPlaying(true)}
                onPause={() => setIsPlaying(false)}
                onEnded={() => {
                  setIsPlaying(false);
                  setPreviewSelectionActive(false);
                }}
                onWaiting={() => setIsBuffering(true)}
                onCanPlay={() => setIsBuffering(false)}
                onPlaying={() => setIsBuffering(false)}
                onError={handleVideoError}
              />
            )}

            {(ticketLoading || isBuffering) && !ticketError && !playbackError && (
              <div className="absolute inset-0 bg-black/50 flex items-center justify-center gap-2 text-xs text-zinc-200 pointer-events-none">
                <Loader2 className="w-4 h-4 animate-spin" />
                <span>{ticketLoading ? 'Authorizing stream preview...' : 'Buffering video...'}</span>
              </div>
            )}

            {(ticketError || playbackError) && (
              <div className="absolute inset-0 bg-black/80 flex flex-col items-center justify-center p-4 text-center gap-2">
                <AlertTriangle className="w-5 h-5 text-red-400" />
                <p className="text-xs text-red-300 max-w-md">{ticketError || playbackError}</p>
                <button
                  type="button"
                  onClick={() => void requestStreamTicket('retry')}
                  className="px-3 py-1 rounded bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-xs text-zinc-200 flex items-center gap-1.5"
                >
                  <RotateCcw className="w-3.5 h-3.5" />
                  <span>Retry Preview</span>
                </button>
              </div>
            )}
          </div>

          {/* Playback & Volume Controls */}
          <div className="flex flex-wrap items-center justify-between gap-3 bg-zinc-900 border border-zinc-800 rounded-lg px-3.5 py-2.5">
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={handlePlayPause}
                disabled={!streamUrl || Boolean(ticketError)}
                aria-label={isPlaying ? 'Pause preview' : 'Play preview'}
                className="px-3 py-1.5 rounded-md bg-zinc-100 hover:bg-white text-zinc-950 text-xs font-semibold flex items-center gap-1.5 disabled:opacity-40 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400"
              >
                {isPlaying ? <Pause className="w-3.5 h-3.5" /> : <Play className="w-3.5 h-3.5 fill-current" />}
                <span>{isPlaying ? 'Pause' : 'Play'}</span>
              </button>

              <button
                type="button"
                onClick={handlePreviewSelection}
                disabled={!streamUrl || !trimValidation.valid}
                aria-label="Preview selected segment"
                className={`px-3 py-1.5 rounded-md border text-xs font-medium flex items-center gap-1.5 disabled:opacity-40 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400 ${
                  previewSelectionActive
                    ? 'bg-zinc-200 text-zinc-950 border-white'
                    : 'bg-zinc-800 hover:bg-zinc-700 text-zinc-200 border-zinc-700'
                }`}
              >
                <Play className="w-3 h-3" />
                <span>{previewSelectionActive ? 'Looping Selection' : 'Preview Selection'}</span>
              </button>
            </div>

            <div className="flex items-center gap-4">
              <div className="text-xs font-mono text-zinc-200" aria-label="Playback time">
                <span>{formatTimestampMs(currentTimeMs)}</span>
                <span className="text-zinc-500 mx-1">/</span>
                <span className="text-zinc-400">{formatTimestampMs(durationMs)}</span>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={handleToggleMute}
                  aria-label={isMuted ? 'Unmute preview audio' : 'Mute preview audio'}
                  className="p-1.5 rounded text-zinc-300 hover:text-white hover:bg-zinc-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400"
                >
                  {isMuted || volume === 0 ? <VolumeX className="w-4 h-4" /> : <Volume2 className="w-4 h-4" />}
                </button>
                <input
                  type="range"
                  aria-label="Preview volume"
                  min={0}
                  max={1}
                  step={0.05}
                  value={isMuted ? 0 : volume}
                  onChange={(e) => handleVolumeChange(Number.parseFloat(e.target.value))}
                  className="w-20 accent-zinc-200 cursor-pointer"
                />
              </div>
            </div>
          </div>

          {/* Single-Track Timeline & Trim Handles */}
          <div className="bg-zinc-900 border border-zinc-800 rounded-lg p-3.5 space-y-3">
            <div className="flex items-center justify-between text-[11px] text-zinc-400">
              <span>Timeline Selection</span>
              <span className="font-mono text-zinc-200">
                Selected:{' '}
                {trimValidation.selectedDurationMs > 0
                  ? `${formatTimestampMs(trimValidation.selectedDurationMs)} (${trimValidation.selectedDurationMs} ms)`
                  : '00:00:00.000'}
              </span>
            </div>

            {/* Seek bar (independent from trim handles so user can inspect full video) */}
            <div className="space-y-1.5">
              <input
                type="range"
                aria-label="Seek playback position"
                min={0}
                max={timelineMax}
                step={10}
                value={Math.min(currentTimeMs, timelineMax)}
                disabled={!metadataLoaded}
                onChange={(e) => handleSeekMs(Number.parseInt(e.target.value, 10))}
                className="w-full accent-zinc-300 cursor-pointer disabled:opacity-40"
              />

              {/* Visual Track + Accessible Start/End Range Sliders */}
              <div className="relative h-10 bg-zinc-950 border border-zinc-800 rounded-md overflow-hidden flex items-center">
                {/* Excluded prefix */}
                <div
                  className="absolute inset-y-0 left-0 bg-black/70 pointer-events-none"
                  style={{ width: `${clampedStartPct}%` }}
                />
                {/* Selected range highlight */}
                <div
                  className="absolute inset-y-0 bg-zinc-300/15 border-x-2 border-zinc-200 pointer-events-none"
                  style={{
                    left: `${clampedStartPct}%`,
                    width: `${Math.max(0, clampedEndPct - clampedStartPct)}%`,
                  }}
                />
                {/* Excluded suffix */}
                <div
                  className="absolute inset-y-0 right-0 bg-black/70 pointer-events-none"
                  style={{ width: `${Math.max(0, 100 - clampedEndPct)}%` }}
                />
                {/* Playhead indicator */}
                <div
                  className="absolute inset-y-0 w-0.5 bg-white pointer-events-none z-10"
                  style={{ left: `${playheadPct}%` }}
                />
              </div>

              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1">
                <div>
                  <div className="flex items-center justify-between text-[11px] text-zinc-400 mb-1">
                    <span>Start Handle</span>
                    <button
                      type="button"
                      disabled={!metadataLoaded}
                      onClick={() => applyStartMs(currentTimeMs)}
                      className="text-zinc-300 hover:text-white underline disabled:opacity-40"
                    >
                      Set to Playhead
                    </button>
                  </div>
                  <input
                    type="range"
                    aria-label="Trim start handle"
                    min={0}
                    max={timelineMax}
                    step={10}
                    value={Math.max(0, Math.min(startMs, timelineMax))}
                    disabled={!metadataLoaded}
                    onChange={(e) => applyStartMs(Number.parseInt(e.target.value, 10))}
                    className="w-full accent-zinc-100 cursor-pointer disabled:opacity-40"
                  />
                </div>

                <div>
                  <div className="flex items-center justify-between text-[11px] text-zinc-400 mb-1">
                    <span>End Handle</span>
                    <button
                      type="button"
                      disabled={!metadataLoaded}
                      onClick={() => applyEndMs(currentTimeMs)}
                      className="text-zinc-300 hover:text-white underline disabled:opacity-40"
                    >
                      Set to Playhead
                    </button>
                  </div>
                  <input
                    type="range"
                    aria-label="Trim end handle"
                    min={0}
                    max={timelineMax}
                    step={10}
                    value={Math.max(0, Math.min(endMs, timelineMax))}
                    disabled={!metadataLoaded}
                    onChange={(e) => applyEndMs(Number.parseInt(e.target.value, 10))}
                    className="w-full accent-zinc-100 cursor-pointer disabled:opacity-40"
                  />
                </div>
              </div>
            </div>

            {/* Numeric Start/End Inputs + Output Filename Stem */}
            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 pt-1">
              <div>
                <label
                  htmlFor="trim-start-input"
                  className="block text-[11px] font-medium text-zinc-400 mb-1"
                >
                  Start Time (HH:MM:SS.mmm)
                </label>
                <input
                  id="trim-start-input"
                  type="text"
                  value={startInput}
                  onChange={(e) => handleStartInputChange(e.target.value)}
                  className="w-full bg-zinc-950 border border-zinc-800 focus:border-zinc-400 rounded px-2.5 py-1.5 text-xs font-mono text-white focus:outline-none"
                />
                {startInputError && (
                  <p className="text-[11px] text-red-400 mt-1">{startInputError}</p>
                )}
              </div>

              <div>
                <label
                  htmlFor="trim-end-input"
                  className="block text-[11px] font-medium text-zinc-400 mb-1"
                >
                  End Time (HH:MM:SS.mmm)
                </label>
                <input
                  id="trim-end-input"
                  type="text"
                  value={endInput}
                  onChange={(e) => handleEndInputChange(e.target.value)}
                  className="w-full bg-zinc-950 border border-zinc-800 focus:border-zinc-400 rounded px-2.5 py-1.5 text-xs font-mono text-white focus:outline-none"
                />
                {endInputError && (
                  <p className="text-[11px] text-red-400 mt-1">{endInputError}</p>
                )}
              </div>

              <div>
                <label
                  htmlFor="trim-output-stem"
                  className="block text-[11px] font-medium text-zinc-400 mb-1"
                >
                  Output Name (optional)
                </label>
                <input
                  id="trim-output-stem"
                  type="text"
                  value={outputName}
                  onChange={(e) => setOutputName(e.target.value)}
                  placeholder={defaultOutputStem}
                  className="w-full bg-zinc-950 border border-zinc-800 focus:border-zinc-400 rounded px-2.5 py-1.5 text-xs text-white placeholder-zinc-600 focus:outline-none"
                />
              </div>
            </div>

            {/* Trim Validation Message */}
            {!hasParseError && !trimValidation.valid && trimValidation.error && (
              <p className="text-[11px] text-amber-400 flex items-center gap-1.5">
                <AlertTriangle className="w-3.5 h-3.5 shrink-0" />
                <span>{trimValidation.error}</span>
              </p>
            )}
          </div>

          {/* Export Progress & Terminal Feedback */}
          {job && job.state !== 'Idle' && (
            <div className="bg-zinc-900 border border-zinc-800 rounded-lg p-3.5 space-y-2.5">
              <div className="flex items-center justify-between gap-2 text-xs">
                <div className="flex items-center gap-2 min-w-0">
                  {job.is_active ? (
                    <Loader2 className="w-4 h-4 animate-spin text-zinc-200 shrink-0" />
                  ) : job.state === 'Completed' ? (
                    <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
                  ) : (
                    <AlertTriangle className="w-4 h-4 text-red-400 shrink-0" />
                  )}
                  <span className="font-medium text-white truncate">
                    {formatJobStateLabel(job.state)}
                  </span>
                  {job.output_filename && (
                    <span className="text-zinc-400 truncate font-mono text-[11px]">
                      ({job.output_filename})
                    </span>
                  )}
                </div>

                <span className="text-xs font-mono text-zinc-300 shrink-0">
                  {job.progress_pct !== null ? `${job.progress_pct}%` : 'Working...'}
                </span>
              </div>

              {/* Monotonic or Indeterminate Progress Bar */}
              <div
                className="w-full h-2 bg-zinc-950 border border-zinc-800 rounded-full overflow-hidden"
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={job.progress_pct ?? undefined}
                aria-label="Export progress"
              >
                {job.indeterminate && job.progress_pct === null ? (
                  <div className="h-full w-1/3 bg-zinc-300 animate-pulse rounded-full" />
                ) : (
                  <div
                    className={`h-full transition-all duration-200 ${
                      job.state === 'Completed'
                        ? 'bg-emerald-500'
                        : job.state === 'Failed' || job.state === 'Cancelled'
                        ? 'bg-red-500'
                        : job.indeterminate
                        ? 'bg-zinc-200 animate-pulse'
                        : 'bg-zinc-200'
                    }`}
                    style={{ width: `${job.progress_pct ?? 0}%` }}
                  />
                )}
              </div>

              {cancelPolicy.reason && (
                <p className="text-[11px] text-zinc-400">{cancelPolicy.reason}</p>
              )}

              {job.state === 'Failed' && job.error && (
                <p className="text-xs text-red-400">{job.error}</p>
              )}

              {job.state === 'Completed' && (
                <p className="text-xs text-emerald-400">
                  Saved trimmed copy as <span className="font-mono">{job.output_filename}</span>. Original recording unchanged.
                </p>
              )}
            </div>
          )}

          {exportError && (
            <div className="flex items-center gap-2 px-3.5 py-2.5 bg-red-500/10 border border-red-500/30 rounded-lg text-xs text-red-400">
              <AlertTriangle className="w-4 h-4 shrink-0" />
              <span>{exportError}</span>
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between px-5 py-3.5 bg-zinc-900 border-t border-zinc-800 shrink-0">
          <span className="text-[11px] text-zinc-500">
            Encoder mode: <span className="text-zinc-300 uppercase">{hardwarePreference}</span>
          </span>

          <div className="flex items-center gap-2.5">
            {job?.is_active && (
              <button
                type="button"
                onClick={handleCancelExport}
                disabled={!cancelPolicy.allowed || isCancelling}
                className="px-3.5 py-1.5 rounded-md bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-xs font-medium text-zinc-200 flex items-center gap-1.5 disabled:opacity-40 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400"
              >
                <Square className="w-3.5 h-3.5" />
                <span>{isCancelling ? 'Cancelling...' : 'Cancel Export'}</span>
              </button>
            )}

            <button
              type="button"
              onClick={onClose}
              className="px-3.5 py-1.5 rounded-md bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-xs font-medium text-zinc-300 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400"
            >
              Close
            </button>

            <button
              type="button"
              onClick={handleStartExport}
              disabled={exportDisabled}
              className="px-4 py-1.5 rounded-md bg-zinc-100 hover:bg-white text-zinc-950 text-xs font-semibold flex items-center gap-1.5 disabled:opacity-40 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400"
            >
              {isSubmittingExport ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Scissors className="w-3.5 h-3.5" />
              )}
              <span>{isSubmittingExport ? 'Starting...' : 'Export Copy'}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};

export default VideoEditorModal;
