import React, { useState, useEffect, useMemo, useRef } from 'react';
import {
  Play,
  Folder,
  Edit2,
  Scissors,
  Trash2,
  RefreshCw,
  Search,
  Grid,
  List as ListIcon,
  Video,
  Volume2,
  VolumeX,
  AlertTriangle,
  X,
  Camera,
  Copy,
  Check,
  CheckCircle2,
  ExternalLink,
  Moon,
  Sun,
} from 'lucide-react';
import {
  EncoderMode,
  ExportJobStatus,
  RecordingItem,
  RecordingState,
  ScreenshotItem,
} from '../types';
import { VideoEditorModal } from './VideoEditorModal';
import Crosshair from './Crosshair';
import { subscribeAuthenticatedSse } from '../utils/sseClient';
import {
  getSessionAuthToken,
  isEditableMp4Recording,
  isSourceLockedByJob,
  mapTrimHttpError,
} from '../utils/trimEditor';

interface RecordingLibraryProps {
  outputDirectory: string;
  encoderMode?: EncoderMode;
  recordingState?: RecordingState;
  initialTab?: 'recordings' | 'screenshots';
  initialRecordings?: RecordingItem[];
  initialScreenshots?: ScreenshotItem[];
  initialExportJob?: ExportJobStatus | null;
  onClose?: () => void;
  onOpenSettings?: () => void;
  theme?: 'light' | 'dark';
  onToggleTheme?: () => void;
}

type SortOption = 'newest' | 'oldest' | 'duration-desc' | 'duration-asc' | 'size-desc' | 'size-asc' | 'name-asc';

export const RecordingLibrary: React.FC<RecordingLibraryProps> = ({
  outputDirectory,
  encoderMode = 'auto',
  recordingState = 'Idle',
  initialTab = 'recordings',
  initialRecordings = [],
  initialScreenshots = [],
  initialExportJob = null,
  onOpenSettings,
  theme: propTheme,
  onToggleTheme,
}) => {
  const [localTheme, setLocalTheme] = useState<'light' | 'dark'>(propTheme ?? 'light');
  useEffect(() => {
    if (propTheme) setLocalTheme(propTheme);
  }, [propTheme]);
  const isDark = (propTheme ?? localTheme) === 'dark';
  const handleThemeToggle = () => {
    if (onToggleTheme) onToggleTheme();
    else setLocalTheme((p) => (p === 'light' ? 'dark' : 'light'));
  };
  const [libraryTab, setLibraryTab] = useState<'recordings' | 'screenshots'>(initialTab);
  const [recordings, setRecordings] = useState<RecordingItem[]>(initialRecordings);
  const [screenshots, setScreenshots] = useState<ScreenshotItem[]>(initialScreenshots);
  const [isLoading, setIsLoading] = useState<boolean>(
    initialRecordings.length === 0 && initialScreenshots.length === 0
  );
  const [error, setError] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [sortBy, setSortBy] = useState<SortOption>('newest');
  const [viewMode, setViewMode] = useState<'grid' | 'list'>('grid');

  // Copy notification state
  const [copiedId, setCopiedId] = useState<string | null>(null);

  // Recording Modal states
  const [deleteTarget, setDeleteTarget] = useState<RecordingItem | null>(null);
  const [isDeleting, setIsDeleting] = useState<boolean>(false);
  const [renameTarget, setRenameTarget] = useState<RecordingItem | null>(null);
  const [renameValue, setRenameValue] = useState<string>('');
  const [renameError, setRenameError] = useState<string | null>(null);
  const [isRenaming, setIsRenaming] = useState<boolean>(false);

  // Screenshot Modal states
  const [deleteScreenshotTarget, setDeleteScreenshotTarget] = useState<ScreenshotItem | null>(null);
  const [renameScreenshotTarget, setRenameScreenshotTarget] = useState<ScreenshotItem | null>(null);
  const [renameScreenshotValue, setRenameScreenshotValue] = useState<string>('');
  const [renameScreenshotError, setRenameScreenshotError] = useState<string | null>(null);

  // Bulk selection & delete states
  const [isSelectMode, setIsSelectMode] = useState<boolean>(false);
  const [selectedRecordingIds, setSelectedRecordingIds] = useState<Set<string>>(new Set());
  const [selectedScreenshotIds, setSelectedScreenshotIds] = useState<Set<string>>(new Set());
  const [bulkDeleteConfirmOpen, setBulkDeleteConfirmOpen] = useState<boolean>(false);
  const [isBulkDeleting, setIsBulkDeleting] = useState<boolean>(false);

  // Video Editor & Export lock/notification states
  const [editTarget, setEditTarget] = useState<RecordingItem | null>(null);
  const [activeExportJob, setActiveExportJob] = useState<ExportJobStatus | null>(initialExportJob);
  const [exportToast, setExportToast] = useState<{ jobId: string; outputFilename: string } | null>(null);
  const [libraryActionError, setLibraryActionError] = useState<string | null>(null);

  const fetchRecordings = async () => {
    setIsLoading(true);
    setError(null);
    try {
      const res = await fetch('/api/recordings');
      if (!res.ok) {
        throw new Error(`Failed to load recordings (HTTP ${res.status})`);
      }
      const data: RecordingItem[] = await res.json();
      setRecordings(data);
    } catch (err: any) {
      console.error('[Library] Failed to fetch recordings:', err);
      setError(err.message || 'Failed to load recordings');
    } finally {
      setIsLoading(false);
    }
  };

  const fetchScreenshots = async () => {
    try {
      const res = await fetch('/api/screenshots');
      if (res.ok) {
        const data: ScreenshotItem[] = await res.json();
        setScreenshots(data);
      }
    } catch (err) {
      console.error('[Library] Failed to fetch screenshots:', err);
    }
  };

  const refreshAll = () => {
    fetchRecordings();
    fetchScreenshots();
  };

  const fetchTrimStatus = async () => {
    try {
      const authToken = getSessionAuthToken();
      const headers: Record<string, string> = {};
      if (authToken) headers['X-OpenScreenRec-Token'] = authToken;
      const res = await fetch('/api/recordings/trim/status', {
        method: 'GET',
        headers,
        cache: 'no-store',
      });
      if (!res.ok) return;
      const data = await res.json().catch(() => null);
      if (data?.success && data?.job) {
        setActiveExportJob(data.job.state === 'Idle' ? null : (data.job as ExportJobStatus));
      }
    } catch {
      // Ignore transient status poll errors
    }
  };

  useEffect(() => {
    refreshAll();
    void fetchTrimStatus();

    const unsubscribe = subscribeAuthenticatedSse({
      url: '/api/events',
      authToken: getSessionAuthToken(),
      onReconnect: () => {
        void fetchTrimStatus();
      },
      onMessage: (rawData) => {
        try {
          const msg = JSON.parse(rawData);
          if (msg.type === 'library_updated') {
            refreshAll();
          } else if (msg.type === 'trim_progress' && msg.payload) {
            const incoming = msg.payload as ExportJobStatus;
            setActiveExportJob(incoming.state === 'Idle' ? null : incoming);
            if (incoming.state === 'Completed' && incoming.output_filename) {
              setExportToast({
                jobId: incoming.job_id,
                outputFilename: incoming.output_filename,
              });
            }
          }
        } catch {
          // Ignore heartbeat pings
        }
      },
    });

    return () => {
      unsubscribe();
    };
  }, []);

  // -------------------------------------------------------------
  // Video Recording Handlers
  // -------------------------------------------------------------
  const handlePlay = async (item: RecordingItem) => {
    try {
      await fetch('/api/recordings/play', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: item.id }),
      });
    } catch (err) {
      console.error('[Library] Failed to play recording:', err);
    }
  };

  const handleReveal = async (item: RecordingItem) => {
    try {
      await fetch('/api/recordings/reveal', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: item.id }),
      });
    } catch (err) {
      console.error('[Library] Failed to reveal recording:', err);
    }
  };

  const handleOpenOutputFolder = async () => {
    if (recordings.length > 0) {
      await handleReveal(recordings[0]);
    } else {
      try {
        await fetch('/api/recordings/reveal', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ id: '' }),
        });
      } catch (e) {
        console.error(e);
      }
    }
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    setIsDeleting(true);
    setLibraryActionError(null);
    try {
      const authToken = getSessionAuthToken();

      const res = await fetch('/api/recordings/delete', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          ...(authToken ? { 'X-OpenScreenRec-Token': authToken } : {}),
        },
        body: JSON.stringify({ id: deleteTarget.id, authToken }),
      });

      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        if (res.status === 409) {
          void fetchTrimStatus();
        }
        throw new Error(mapTrimHttpError(res.status, body));
      }

      setRecordings((prev) => prev.filter((r) => r.id !== deleteTarget.id));
      setDeleteTarget(null);
    } catch (err: any) {
      console.error('[Library] Delete failed:', err);
      setLibraryActionError(err.message || 'Delete failed');
      setDeleteTarget(null);
    } finally {
      setIsDeleting(false);
    }
  };

  const handleConfirmRename = async () => {
    if (!renameTarget) return;
    setIsRenaming(true);
    setRenameError(null);
    setLibraryActionError(null);
    try {
      const authToken = getSessionAuthToken();

      const res = await fetch('/api/recordings/rename', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          ...(authToken ? { 'X-OpenScreenRec-Token': authToken } : {}),
        },
        body: JSON.stringify({
          id: renameTarget.id,
          new_name: renameValue,
          authToken,
        }),
      });

      const body = await res.json().catch(() => ({}));
      if (!res.ok) {
        if (res.status === 409) {
          void fetchTrimStatus();
        }
        throw new Error(mapTrimHttpError(res.status, body));
      }

      if (body.item) {
        setRecordings((prev) =>
          prev.map((r) => (r.id === renameTarget.id ? body.item : r))
        );
      }
      setRenameTarget(null);
    } catch (err: any) {
      setRenameError(err.message || 'Rename failed');
    } finally {
      setIsRenaming(false);
    }
  };

  // -------------------------------------------------------------
  // Screenshot Handlers
  // -------------------------------------------------------------
  const handleOpenScreenshot = async (item: ScreenshotItem) => {
    try {
      await fetch('/api/screenshots/open', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: item.id }),
      });
    } catch (err) {
      console.error('[Library] Failed to open screenshot:', err);
    }
  };

  const handleRevealScreenshot = async (item: ScreenshotItem) => {
    try {
      await fetch('/api/screenshots/reveal', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: item.id }),
      });
    } catch (err) {
      console.error('[Library] Failed to reveal screenshot:', err);
    }
  };

  const handleCopyScreenshot = async (item: ScreenshotItem) => {
    try {
      const res = await fetch('/api/screenshots/copy', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: item.id }),
      });
      if (res.ok) {
        setCopiedId(item.id);
        setTimeout(() => setCopiedId(null), 2000);
      }
    } catch (err) {
      console.error('[Library] Failed to copy screenshot:', err);
    }
  };

  const handleConfirmDeleteScreenshot = async () => {
    if (!deleteScreenshotTarget) return;
    setIsDeleting(true);
    try {
      const initialData = typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__ : null;
      const authToken = initialData?.auth_token;

      const res = await fetch('/api/screenshots/delete', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          ...(authToken ? { 'X-OpenScreenRec-Token': authToken } : {}),
        },
        body: JSON.stringify({ id: deleteScreenshotTarget.id, authToken }),
      });

      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        throw new Error(body.error || `HTTP ${res.status}`);
      }

      setScreenshots((prev) => prev.filter((s) => s.id !== deleteScreenshotTarget.id));
      setDeleteScreenshotTarget(null);
    } catch (err: any) {
      console.error('[Library] Delete screenshot failed:', err);
      alert(`Delete failed: ${err.message}`);
    } finally {
      setIsDeleting(false);
    }
  };

  const handleConfirmRenameScreenshot = async () => {
    if (!renameScreenshotTarget) return;
    setIsRenaming(true);
    setRenameScreenshotError(null);
    try {
      const initialData = typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__ : null;
      const authToken = initialData?.auth_token;

      const res = await fetch('/api/screenshots/rename', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          ...(authToken ? { 'X-OpenScreenRec-Token': authToken } : {}),
        },
        body: JSON.stringify({
          id: renameScreenshotTarget.id,
          new_name: renameScreenshotValue,
          authToken,
        }),
      });

      const body = await res.json().catch(() => ({}));
      if (!res.ok) {
        throw new Error(body.error || `HTTP ${res.status}`);
      }

      if (body.item) {
        setScreenshots((prev) =>
          prev.map((s) => (s.id === renameScreenshotTarget.id ? body.item : s))
        );
      }
      setRenameScreenshotTarget(null);
    } catch (err: any) {
      setRenameScreenshotError(err.message || 'Rename failed');
    } finally {
      setIsRenaming(false);
    }
  };

  const toggleRecordingSelection = (id: string) => {
    setSelectedRecordingIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleScreenshotSelection = (id: string) => {
    setSelectedScreenshotIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleConfirmBulkDelete = async () => {
    const isRecTab = libraryTab === 'recordings';
    const ids = Array.from(isRecTab ? selectedRecordingIds : selectedScreenshotIds);
    if (ids.length === 0) return;

    setIsBulkDeleting(true);
    setLibraryActionError(null);
    const authToken = getSessionAuthToken();
    const endpoint = isRecTab ? '/api/recordings/delete' : '/api/screenshots/delete';
    const deletedIds = new Set<string>();
    const failures: string[] = [];

    for (const id of ids) {
      try {
        const res = await fetch(endpoint, {
          method: 'POST',
          headers: {
            'Content-Type': 'application/json',
            ...(authToken ? { 'X-OpenScreenRec-Token': authToken } : {}),
          },
          body: JSON.stringify({ id, authToken }),
        });
        if (!res.ok) {
          const body = await res.json().catch(() => ({}));
          if (res.status === 409) {
            void fetchTrimStatus();
          }
          failures.push(`${id}: ${mapTrimHttpError(res.status, body)}`);
        } else {
          deletedIds.add(id);
        }
      } catch (err: any) {
        failures.push(`${id}: ${err?.message || 'Delete failed'}`);
      }
    }

    if (deletedIds.size > 0) {
      if (isRecTab) {
        setRecordings((prev) => prev.filter((r) => !deletedIds.has(r.id)));
        setSelectedRecordingIds((prev) => {
          const next = new Set(prev);
          deletedIds.forEach((id) => next.delete(id));
          return next;
        });
      } else {
        setScreenshots((prev) => prev.filter((s) => !deletedIds.has(s.id)));
        setSelectedScreenshotIds((prev) => {
          const next = new Set(prev);
          deletedIds.forEach((id) => next.delete(id));
          return next;
        });
      }
    }

    if (failures.length > 0) {
      setLibraryActionError(`Failed to delete ${failures.length} item(s): ${failures[0]}`);
    }

    setBulkDeleteConfirmOpen(false);
    setIsBulkDeleting(false);
  };

  // Helper formatters
  const formatDuration = (secs: number) => {
    const m = Math.floor(secs / 60);
    const s = Math.floor(secs % 60);
    return `${m}:${s.toString().padStart(2, '0')}`;
  };

  const formatFileSize = (bytes: number) => {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  };

  const formatDate = (timestampSecs: number) => {
    if (!timestampSecs) return 'Unknown';
    const d = new Date(timestampSecs * 1000);
    return d.toLocaleDateString(undefined, {
      month: 'short',
      day: 'numeric',
      year: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  };

  // Filtered & Sorted Recordings
  const filteredRecordings = useMemo(() => {
    let result = [...recordings];
    if (searchQuery.trim()) {
      const q = searchQuery.toLowerCase().trim();
      result = result.filter((item) => item.filename.toLowerCase().includes(q));
    }
    result.sort((a, b) => {
      switch (sortBy) {
        case 'newest':
          return b.created_at_secs - a.created_at_secs;
        case 'oldest':
          return a.created_at_secs - b.created_at_secs;
        case 'duration-desc':
          return b.duration_secs - a.duration_secs;
        case 'duration-asc':
          return a.duration_secs - b.duration_secs;
        case 'size-desc':
          return b.file_size_bytes - a.file_size_bytes;
        case 'size-asc':
          return a.file_size_bytes - b.file_size_bytes;
        case 'name-asc':
          return a.filename.localeCompare(b.filename);
        default:
          return 0;
      }
    });
    return result;
  }, [recordings, searchQuery, sortBy]);

  // Filtered & Sorted Screenshots
  const filteredScreenshots = useMemo(() => {
    let result = [...screenshots];
    if (searchQuery.trim()) {
      const q = searchQuery.toLowerCase().trim();
      result = result.filter((item) => item.filename.toLowerCase().includes(q));
    }
    result.sort((a, b) => {
      switch (sortBy) {
        case 'newest':
          return b.modified_at_secs - a.modified_at_secs;
        case 'oldest':
          return a.modified_at_secs - b.modified_at_secs;
        case 'size-desc':
          return b.file_size_bytes - a.file_size_bytes;
        case 'size-asc':
          return a.file_size_bytes - b.file_size_bytes;
        case 'name-asc':
          return a.filename.localeCompare(b.filename);
        default:
          return 0;
      }
    });
    return result;
  }, [screenshots, searchQuery, sortBy]);

  const libraryContainerRef = useRef<HTMLDivElement | null>(null);

  return (
    <div
      ref={libraryContainerRef}
      style={{
        ['--bg-page' as any]: isDark ? '#0a0a0a' : '#ffffff',
        ['--bg-surface' as any]: isDark ? '#141414' : '#f7f7f8',
        ['--bg-card' as any]: isDark ? '#171717' : '#ffffff',
        ['--bg-input' as any]: isDark ? '#0a0a0a' : '#ffffff',
        ['--border-subtle' as any]: isDark ? '#262626' : '#e5e5e5',
        ['--text-primary' as any]: isDark ? '#fafafa' : '#0a0a0a',
        ['--text-secondary' as any]: isDark ? '#a3a3a3' : '#525252',
        ['--sel-bg' as any]: isDark ? '#fafafa' : '#0a0a0a',
        ['--sel-fg' as any]: isDark ? '#0a0a0a' : '#ffffff',
      }}
      className="relative flex flex-col h-full min-h-0 w-full bg-[var(--bg-page)] text-[var(--text-primary)] select-none"
    >
      <Crosshair
        containerRef={libraryContainerRef}
        color={isDark ? '#ffffff' : '#0a0a0a'}
        targetEffect="lock"
        thickness={1}
        opacity={0.45}
        smoothing={0.25}
        showCoordinates
      />
      {/* Top Application Bar */}
      <div className="flex items-center justify-between px-6 py-4 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)]">
        <div className="flex items-center space-x-3">
          {!onToggleTheme && (
            <button
              type="button"
              onClick={handleThemeToggle}
              aria-label={isDark ? 'Switch to light theme' : 'Switch to dark theme'}
              title={isDark ? 'Switch to light theme' : 'Switch to dark theme'}
              className="w-9 h-9 rounded-lg bg-[var(--bg-card)] border border-[var(--border-subtle)] flex items-center justify-center text-[var(--text-primary)] hover:opacity-80 transition-opacity"
            >
              {isDark ? <Sun className="w-4 h-4" /> : <Moon className="w-4 h-4" />}
            </button>
          )}
          <div className="w-9 h-9 rounded-lg bg-[var(--sel-bg)] text-[var(--sel-fg)] flex items-center justify-center">
            {libraryTab === 'recordings' ? <Video className="w-5 h-5" /> : <Camera className="w-5 h-5" />}
          </div>
          <div>
            <div className="flex items-center gap-3">
              <h1 className="text-lg font-semibold tracking-tight text-[var(--text-primary)] flex items-center gap-2">
                Media Library
              </h1>

              {/* Segmented Switcher */}
              <div className="flex bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-lg p-0.5 text-xs">
                <button
                  onClick={() => setLibraryTab('recordings')}
                  className={`px-3 py-1 rounded-md font-medium transition-all flex items-center gap-1.5 ${
                    libraryTab === 'recordings'
                      ? 'bg-[var(--sel-bg)] text-[var(--sel-fg)] shadow-sm'
                      : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  <Video className="w-3.5 h-3.5" />
                  <span>Recordings</span>
                  <span className="ml-1 px-1.5 py-0.2 rounded-full text-[10px] opacity-80 font-mono">
                    {recordings.length}
                  </span>
                </button>
                <button
                  onClick={() => setLibraryTab('screenshots')}
                  className={`px-3 py-1 rounded-md font-medium transition-all flex items-center gap-1.5 ${
                    libraryTab === 'screenshots'
                      ? 'bg-[var(--sel-bg)] text-[var(--sel-fg)] shadow-sm'
                      : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  <Camera className="w-3.5 h-3.5" />
                  <span>Screenshots</span>
                  <span className="ml-1 px-1.5 py-0.2 rounded-full text-[10px] opacity-80 font-mono">
                    {screenshots.length}
                  </span>
                </button>
              </div>
            </div>
            <p className="text-xs text-[var(--text-secondary)] truncate max-w-md mt-0.5">
              {libraryTab === 'recordings'
                ? outputDirectory || 'Videos\\OpenScreenRec'
                : `${outputDirectory || 'Videos\\OpenScreenRec'}\\Screenshots`}
            </p>
          </div>
        </div>

        <div className="flex items-center space-x-2">
          <button
            onClick={refreshAll}
            disabled={isLoading}
            className="flex items-center space-x-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)] disabled:opacity-50"
            title="Scan and refresh directory"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${isLoading ? 'animate-spin' : ''}`} />
            <span>Refresh</span>
          </button>

          <button
            onClick={handleOpenOutputFolder}
            className="flex items-center space-x-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
            title="Open destination folder in Windows Explorer"
          >
            <Folder className="w-3.5 h-3.5 text-amber-400" />
            <span>Open Folder</span>
          </button>

          {onOpenSettings && (
            <button
              onClick={onOpenSettings}
              className="flex items-center space-x-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
            >
              <span>Settings</span>
            </button>
          )}
        </div>
      </div>

      {/* Filter and Control Toolbar */}
      <div className="flex items-center justify-between px-6 py-3 border-b border-[var(--border-subtle)]/80 bg-[var(--bg-card)]/30 gap-4">
        {/* Search Input */}
        <div className="relative flex-1 max-w-sm">
          <Search className="absolute left-3 top-2.5 w-4 h-4 text-[var(--text-secondary)]" />
          <input
            type="text"
            placeholder={libraryTab === 'recordings' ? 'Search recordings by name...' : 'Search screenshots by name...'}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            className="w-full bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-md pl-9 pr-8 py-1.5 text-xs text-[var(--text-primary)] placeholder-zinc-500 focus:outline-none focus:border-blue-500 transition-colors"
          />
          {searchQuery && (
            <button
              onClick={() => setSearchQuery('')}
              className="absolute right-2.5 top-2.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>

        {/* Bulk Selection, Sort and View Mode */}
        <div className="flex items-center space-x-3 flex-wrap gap-y-2">
          {(() => {
            const isRecTab = libraryTab === 'recordings';
            const selectableIds = isRecTab
              ? filteredRecordings
                  .filter((r) => !isSourceLockedByJob(activeExportJob, r.id))
                  .map((r) => r.id)
              : filteredScreenshots.map((s) => s.id);
            const activeSet = isRecTab ? selectedRecordingIds : selectedScreenshotIds;
            const selectedCount = activeSet.size;
            const allSelected =
              selectableIds.length > 0 && selectableIds.every((id) => activeSet.has(id));

            return (
              <div className="flex items-center space-x-2">
                <button
                  type="button"
                  aria-pressed={isSelectMode}
                  onClick={() => {
                    const next = !isSelectMode;
                    setIsSelectMode(next);
                    if (!next) {
                      setSelectedRecordingIds(new Set());
                      setSelectedScreenshotIds(new Set());
                    }
                  }}
                  className={`px-2.5 py-1 rounded text-xs font-medium border transition-colors ${
                    isSelectMode
                      ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                      : 'bg-[var(--bg-card)] border-[var(--border-subtle)] text-[var(--text-primary)] hover:opacity-80'
                  }`}
                >
                  {isSelectMode ? 'Cancel Select' : 'Select'}
                </button>
                {isSelectMode && selectableIds.length > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      if (isRecTab) {
                        setSelectedRecordingIds(allSelected ? new Set() : new Set(selectableIds));
                      } else {
                        setSelectedScreenshotIds(allSelected ? new Set() : new Set(selectableIds));
                      }
                    }}
                    className="px-2.5 py-1 rounded text-xs font-medium bg-[var(--bg-card)] border border-[var(--border-subtle)] text-[var(--text-primary)] hover:opacity-80 transition-opacity"
                  >
                    {allSelected ? 'Deselect All' : 'Select All'}
                  </button>
                )}
                {isSelectMode && selectedCount > 0 && (
                  <>
                    <button
                      type="button"
                      onClick={() => setBulkDeleteConfirmOpen(true)}
                      className="px-2.5 py-1 rounded text-xs font-medium bg-red-600 hover:bg-red-500 text-white flex items-center gap-1.5 transition-colors"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                      <span>Delete Selected ({selectedCount})</span>
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        isRecTab
                          ? setSelectedRecordingIds(new Set())
                          : setSelectedScreenshotIds(new Set())
                      }
                      className="px-2 py-1 rounded text-xs text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                    >
                      Clear
                    </button>
                  </>
                )}
              </div>
            );
          })()}

          <div className="flex items-center space-x-2 text-xs">
            <span className="text-[var(--text-secondary)]">Sort by:</span>
            <select
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as SortOption)}
              className="bg-[var(--bg-card)] border border-[var(--border-subtle)] text-[var(--text-primary)] rounded px-2.5 py-1 text-xs focus:outline-none focus:border-blue-500"
            >
              <option value="newest">Newest First</option>
              <option value="oldest">Oldest First</option>
              {libraryTab === 'recordings' && (
                <>
                  <option value="duration-desc">Duration (Longest)</option>
                  <option value="duration-asc">Duration (Shortest)</option>
                </>
              )}
              <option value="size-desc">File Size (Largest)</option>
              <option value="size-asc">File Size (Smallest)</option>
              <option value="name-asc">Filename (A-Z)</option>
            </select>
          </div>

          <div className="flex items-center bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded p-0.5">
            <button
              onClick={() => setViewMode('grid')}
              className={`p-1 rounded ${viewMode === 'grid' ? 'bg-[var(--sel-bg)] text-[var(--sel-fg)]' : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'}`}
              title="Grid view"
            >
              <Grid className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => setViewMode('list')}
              className={`p-1 rounded ${viewMode === 'list' ? 'bg-[var(--sel-bg)] text-[var(--sel-fg)]' : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'}`}
              title="List view"
            >
              <ListIcon className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      </div>

      {/* Main Content Area */}
      <div className="flex-1 min-h-0 overflow-y-auto p-6">
        {exportToast && (
          <div className="flex items-center justify-between gap-2 px-4 py-2.5 bg-emerald-500/10 border border-emerald-500/30 rounded-lg text-emerald-300 text-xs mb-4">
            <div className="flex items-center gap-2 min-w-0">
              <CheckCircle2 className="w-4 h-4 shrink-0 text-emerald-400" />
              <span className="truncate">
                Trimmed export ready: <span className="font-mono text-[var(--text-primary)]">{exportToast.outputFilename}</span>
              </span>
            </div>
            <button
              type="button"
              onClick={() => setExportToast(null)}
              aria-label="Dismiss export notification"
              className="text-emerald-300 hover:text-[var(--text-primary)] p-0.5 rounded"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        )}

        {libraryActionError && (
          <div className="flex items-center justify-between gap-2 px-4 py-2.5 bg-amber-500/10 border border-amber-500/30 rounded-lg text-amber-300 text-xs mb-4">
            <div className="flex items-center gap-2 min-w-0">
              <AlertTriangle className="w-4 h-4 shrink-0 text-amber-400" />
              <span>{libraryActionError}</span>
            </div>
            <button
              type="button"
              onClick={() => setLibraryActionError(null)}
              aria-label="Dismiss library action error"
              className="text-amber-300 hover:text-[var(--text-primary)] p-0.5 rounded"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        )}

        {error && (
          <div className="flex items-center gap-2 px-4 py-3 bg-red-500/10 border border-red-500/20 rounded-lg text-red-400 text-xs mb-4">
            <AlertTriangle className="w-4 h-4" />
            <span>{error}</span>
          </div>
        )}

        {/* ------------------------------------------------------------- */}
        {/* RECORDINGS VIEW */}
        {/* ------------------------------------------------------------- */}
        {libraryTab === 'recordings' && (
          <>
            {filteredRecordings.length === 0 && !isLoading ? (
              <div className="flex flex-col items-center justify-center h-64 text-center space-y-3">
                <div className="w-12 h-12 rounded-full bg-[var(--bg-card)] border border-[var(--border-subtle)] flex items-center justify-center text-[var(--text-secondary)]">
                  <Video className="w-6 h-6" />
                </div>
                <div>
                  <h3 className="text-sm font-medium text-[var(--text-primary)]">No recordings found</h3>
                  <p className="text-xs text-[var(--text-secondary)] mt-1 max-w-sm">
                    {searchQuery
                      ? 'No video files match your current search query.'
                      : 'Recordings created with OpenScreenRec will appear here automatically.'}
                  </p>
                </div>
              </div>
            ) : viewMode === 'grid' ? (
              <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 lg:grid-cols-4 gap-4">
                {filteredRecordings.map((rec) => (
                  <div
                    key={rec.id}
                    className="group bg-[var(--bg-card)] border border-[var(--border-subtle)]/80 hover:border-[var(--border-subtle)] rounded-xl overflow-hidden flex flex-col transition-all hover:shadow-xl hover:shadow-black/50"
                  >
                    {/* Thumbnail Box */}
                    <div
                      onClick={() => handlePlay(rec)}
                      className="relative aspect-video bg-[var(--bg-page)] cursor-pointer overflow-hidden border-b border-[var(--border-subtle)]/80"
                    >
                      {rec.thumbnail_url ? (
                        <img
                          src={rec.thumbnail_url}
                          alt={rec.filename}
                          className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
                          loading="lazy"
                        />
                      ) : (
                        <div className="w-full h-full flex items-center justify-center bg-[var(--bg-card)] text-zinc-600">
                          <Video className="w-8 h-8" />
                        </div>
                      )}

                      {/* Play overlay hover indicator */}
                      <div className="absolute inset-0 bg-black/40 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center">
                        <div className="w-10 h-10 rounded-full bg-[var(--sel-bg)] text-[var(--sel-fg)] flex items-center justify-center shadow-lg transform transition-transform group-hover:scale-110">
                          <Play className="w-5 h-5 ml-0.5 fill-white" />
                        </div>
                      </div>

                      {/* Video duration badge */}
                      <div className="absolute bottom-2 right-2 bg-black/80 backdrop-blur-sm px-1.5 py-0.5 rounded text-[10px] font-mono text-[var(--text-primary)]">
                        {formatDuration(rec.duration_secs)}
                      </div>

                      {/* Audio status badge */}
                      <div className="absolute top-2 left-2 bg-black/70 backdrop-blur-sm p-1 rounded text-[var(--text-primary)]">
                        {rec.has_audio ? (
                          <Volume2 className="w-3 h-3 text-emerald-400" />
                        ) : (
                          <VolumeX className="w-3 h-3 text-[var(--text-secondary)]" />
                        )}
                      </div>

                      {isSelectMode && (
                        <div
                          className="absolute top-2 right-2 z-10"
                          onClick={(e) => e.stopPropagation()}
                        >
                          <input
                            type="checkbox"
                            aria-label={`Select ${rec.filename}`}
                            disabled={isSourceLockedByJob(activeExportJob, rec.id)}
                            checked={selectedRecordingIds.has(rec.id)}
                            onChange={() => toggleRecordingSelection(rec.id)}
                            title={
                              isSourceLockedByJob(activeExportJob, rec.id)
                                ? 'Locked while exporting'
                                : `Select ${rec.filename}`
                            }
                            className="w-4 h-4 rounded accent-[var(--sel-bg)] cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
                          />
                        </div>
                      )}
                    </div>

                    {/* Metadata & Actions */}
                    <div className="p-3.5 flex flex-col flex-1 justify-between space-y-3">
                      <div>
                        <h4
                          onClick={() => handlePlay(rec)}
                          className="text-xs font-medium text-[var(--text-primary)] truncate cursor-pointer hover:opacity-75 transition-colors"
                          title={rec.filename}
                        >
                          {rec.filename}
                        </h4>
                        <div className="flex items-center gap-2 mt-1.5 text-[11px] text-[var(--text-secondary)]">
                          <span>{rec.width}x{rec.height}</span>
                          <span>•</span>
                          <span>{formatFileSize(rec.file_size_bytes)}</span>
                          <span>•</span>
                          <span>{formatDate(rec.created_at_secs)}</span>
                        </div>
                      </div>

                      <div className="flex items-center justify-between pt-2 border-t border-[var(--border-subtle)]/60">
                        <div className="flex items-center space-x-1">
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              handlePlay(rec);
                            }}
                            className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                            title="Play recording"
                          >
                            <Play className="w-3.5 h-3.5 fill-current" />
                          </button>
                          {isEditableMp4Recording(rec) && (
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                setEditTarget(rec);
                              }}
                              aria-label={`Trim ${rec.filename}`}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Trim / Edit video"
                            >
                              <Scissors className="w-3.5 h-3.5" />
                            </button>
                          )}
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              handleReveal(rec);
                            }}
                            className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                            title="Reveal in File Explorer"
                          >
                            <Folder className="w-3.5 h-3.5" />
                          </button>
                          <button
                            disabled={isSourceLockedByJob(activeExportJob, rec.id)}
                            onClick={(e) => {
                              e.stopPropagation();
                              setRenameTarget(rec);
                              setRenameValue(rec.filename.replace(/\.mp4$/i, ''));
                              setRenameError(null);
                            }}
                            className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
                            title={
                              isSourceLockedByJob(activeExportJob, rec.id)
                                ? 'Locked while exporting'
                                : 'Rename'
                            }
                          >
                            <Edit2 className="w-3.5 h-3.5" />
                          </button>
                        </div>

                        <button
                          disabled={isSourceLockedByJob(activeExportJob, rec.id)}
                          onClick={(e) => {
                            e.stopPropagation();
                            setDeleteTarget(rec);
                          }}
                          className="p-1.5 text-[var(--text-secondary)] hover:text-red-400 rounded hover:bg-[var(--bg-surface)] transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
                          title={
                            isSourceLockedByJob(activeExportJob, rec.id)
                              ? 'Locked while exporting'
                              : 'Delete recording'
                          }
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            ) : (
              /* List View */
              <div className="border border-[var(--border-subtle)] rounded-xl overflow-hidden bg-[var(--bg-card)]/60">
                <table className="w-full text-left border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-[var(--border-subtle)] text-[var(--text-secondary)] bg-[var(--bg-card)]/80">
                      <th className="py-2.5 px-4 font-medium">Recording</th>
                      <th className="py-2.5 px-4 font-medium">Resolution</th>
                      <th className="py-2.5 px-4 font-medium">Duration</th>
                      <th className="py-2.5 px-4 font-medium">File Size</th>
                      <th className="py-2.5 px-4 font-medium">Created Date</th>
                      <th className="py-2.5 px-4 font-medium text-right">Actions</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[var(--border-subtle)]">
                    {filteredRecordings.map((rec) => (
                      <tr key={rec.id} className="hover:bg-[var(--bg-surface)] transition-colors group">
                        <td className="py-2.5 px-4">
                          <div className="flex items-center space-x-3">
                            {isSelectMode && (
                              <input
                                type="checkbox"
                                aria-label={`Select ${rec.filename}`}
                                disabled={isSourceLockedByJob(activeExportJob, rec.id)}
                                checked={selectedRecordingIds.has(rec.id)}
                                onChange={() => toggleRecordingSelection(rec.id)}
                                title={
                                  isSourceLockedByJob(activeExportJob, rec.id)
                                    ? 'Locked while exporting'
                                    : `Select ${rec.filename}`
                                }
                                className="w-4 h-4 rounded accent-[var(--sel-bg)] cursor-pointer shrink-0 disabled:opacity-40 disabled:cursor-not-allowed"
                              />
                            )}
                            <div
                              onClick={() => handlePlay(rec)}
                              className="w-12 h-7 rounded bg-[var(--bg-page)] overflow-hidden cursor-pointer relative shrink-0"
                            >
                              {rec.thumbnail_url && (
                                <img src={rec.thumbnail_url} alt="" className="w-full h-full object-cover" />
                              )}
                            </div>
                            <span
                              onClick={() => handlePlay(rec)}
                              className="font-medium text-[var(--text-primary)] hover:opacity-75 cursor-pointer truncate max-w-xs"
                            >
                              {rec.filename}
                            </span>
                          </div>
                        </td>
                        <td className="py-2.5 px-4 text-[var(--text-secondary)] font-mono text-[11px]">
                          {rec.width}x{rec.height}
                        </td>
                        <td className="py-2.5 px-4 text-[var(--text-primary)] font-mono text-[11px]">
                          {formatDuration(rec.duration_secs)}
                        </td>
                        <td className="py-2.5 px-4 text-[var(--text-secondary)]">{formatFileSize(rec.file_size_bytes)}</td>
                        <td className="py-2.5 px-4 text-[var(--text-secondary)]">{formatDate(rec.created_at_secs)}</td>
                        <td className="py-2.5 px-4 text-right">
                          <div className="flex items-center justify-end space-x-1">
                            <button
                              onClick={(e) => {
                                e.stopPropagation();
                                handlePlay(rec);
                              }}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Play"
                            >
                              <Play className="w-3.5 h-3.5 fill-current" />
                            </button>
                            {isEditableMp4Recording(rec) && (
                              <button
                                type="button"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  setEditTarget(rec);
                                }}
                                aria-label={`Trim ${rec.filename}`}
                                className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                                title="Trim / Edit video"
                              >
                                <Scissors className="w-3.5 h-3.5" />
                              </button>
                            )}
                            <button
                              onClick={(e) => {
                                e.stopPropagation();
                                handleReveal(rec);
                              }}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Reveal"
                            >
                              <Folder className="w-3.5 h-3.5" />
                            </button>
                            <button
                              disabled={isSourceLockedByJob(activeExportJob, rec.id)}
                              onClick={(e) => {
                                e.stopPropagation();
                                setRenameTarget(rec);
                                setRenameValue(rec.filename.replace(/\.mp4$/i, ''));
                                setRenameError(null);
                              }}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
                              title={
                                isSourceLockedByJob(activeExportJob, rec.id)
                                  ? 'Locked while exporting'
                                  : 'Rename'
                              }
                            >
                              <Edit2 className="w-3.5 h-3.5" />
                            </button>
                            <button
                              disabled={isSourceLockedByJob(activeExportJob, rec.id)}
                              onClick={(e) => {
                                e.stopPropagation();
                                setDeleteTarget(rec);
                              }}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-red-400 rounded hover:bg-[var(--bg-surface)] transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
                              title={
                                isSourceLockedByJob(activeExportJob, rec.id)
                                  ? 'Locked while exporting'
                                  : 'Delete'
                              }
                            >
                              <Trash2 className="w-3.5 h-3.5" />
                            </button>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        )}

        {/* ------------------------------------------------------------- */}
        {/* SCREENSHOTS VIEW */}
        {/* ------------------------------------------------------------- */}
        {libraryTab === 'screenshots' && (
          <>
            {filteredScreenshots.length === 0 ? (
              <div className="flex flex-col items-center justify-center h-64 text-center space-y-3">
                <div className="w-12 h-12 rounded-full bg-[var(--bg-card)] border border-[var(--border-subtle)] flex items-center justify-center text-[var(--text-secondary)]">
                  <Camera className="w-6 h-6 text-cyan-400" />
                </div>
                <div>
                  <h3 className="text-sm font-medium text-[var(--text-primary)]">No screenshots found</h3>
                  <p className="text-xs text-[var(--text-secondary)] mt-1 max-w-sm">
                    {searchQuery
                      ? 'No screenshot files match your current search query.'
                      : 'Capture a screenshot with Alt+D or click the [SNAP] button in the toolbar.'}
                  </p>
                </div>
              </div>
            ) : viewMode === 'grid' ? (
              <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 lg:grid-cols-4 gap-4">
                {filteredScreenshots.map((item) => (
                  <div
                    key={item.id}
                    className="group bg-[var(--bg-card)] border border-[var(--border-subtle)]/80 hover:border-[var(--border-subtle)] rounded-xl overflow-hidden flex flex-col transition-all hover:shadow-xl hover:shadow-black/50"
                  >
                    {/* Thumbnail Box */}
                    <div
                      onClick={() => handleOpenScreenshot(item)}
                      className="relative aspect-video bg-[var(--bg-page)] cursor-pointer overflow-hidden border-b border-[var(--border-subtle)]/80 flex items-center justify-center"
                    >
                      <img
                        src={item.url}
                        alt={item.filename}
                        className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
                        loading="lazy"
                      />

                      {isSelectMode && (
                        <div
                          className="absolute top-2 right-2 z-20"
                          onClick={(e) => e.stopPropagation()}
                        >
                          <input
                            type="checkbox"
                            aria-label={`Select ${item.filename}`}
                            checked={selectedScreenshotIds.has(item.id)}
                            onChange={() => toggleScreenshotSelection(item.id)}
                            title={`Select ${item.filename}`}
                            className="w-4 h-4 rounded accent-[var(--sel-bg)] cursor-pointer"
                          />
                        </div>
                      )}

                      {/* Overlay action bar on hover */}
                      <div className="absolute inset-0 bg-black/40 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center gap-2">
                        <button
                          onClick={(e) => {
                            e.stopPropagation();
                            handleCopyScreenshot(item);
                          }}
                          className="p-2 rounded-full bg-cyan-600 hover:bg-cyan-500 text-white shadow-lg transition-transform hover:scale-110"
                          title="Copy image to clipboard"
                        >
                          {copiedId === item.id ? <Check className="w-4 h-4" /> : <Copy className="w-4 h-4" />}
                        </button>
                        <button
                          onClick={(e) => {
                            e.stopPropagation();
                            handleOpenScreenshot(item);
                          }}
                          className="p-2 rounded-full bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-white shadow-lg transition-transform hover:scale-110"
                          title="Open image"
                        >
                          <ExternalLink className="w-4 h-4" />
                        </button>
                      </div>

                      {/* Copied Badge */}
                      {copiedId === item.id && (
                        <div className="absolute top-2 right-2 bg-emerald-600 text-white px-2 py-0.5 rounded text-[10px] font-medium flex items-center gap-1 shadow">
                          <Check className="w-3 h-3" />
                          <span>Copied!</span>
                        </div>
                      )}

                      {/* Dimension badge */}
                      <div className="absolute bottom-2 right-2 bg-black/80 backdrop-blur-sm px-1.5 py-0.5 rounded text-[10px] font-mono text-[var(--text-primary)]">
                        {item.width}x{item.height}
                      </div>
                    </div>

                    {/* Metadata & Actions */}
                    <div className="p-3.5 flex flex-col flex-1 justify-between space-y-3">
                      <div>
                        <h4
                          onClick={() => handleOpenScreenshot(item)}
                          className="text-xs font-medium text-[var(--text-primary)] truncate cursor-pointer hover:opacity-75 transition-colors"
                          title={item.filename}
                        >
                          {item.filename}
                        </h4>
                        <div className="flex items-center gap-2 mt-1.5 text-[11px] text-[var(--text-secondary)]">
                          <span>{formatFileSize(item.file_size_bytes)}</span>
                          <span>•</span>
                          <span>{formatDate(item.modified_at_secs)}</span>
                        </div>
                      </div>

                      <div className="flex items-center justify-between pt-2 border-t border-[var(--border-subtle)]/60">
                        <div className="flex items-center space-x-1">
                          <button
                            onClick={() => handleCopyScreenshot(item)}
                            className="p-1.5 text-[var(--text-secondary)] hover:opacity-75 rounded hover:bg-[var(--bg-surface)] transition-colors"
                            title="Copy to clipboard"
                          >
                            {copiedId === item.id ? (
                              <Check className="w-3.5 h-3.5 text-emerald-400" />
                            ) : (
                              <Copy className="w-3.5 h-3.5" />
                            )}
                          </button>
                          <button
                            onClick={() => handleOpenScreenshot(item)}
                            className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                            title="Open in default viewer"
                          >
                            <ExternalLink className="w-3.5 h-3.5" />
                          </button>
                          <button
                            onClick={() => handleRevealScreenshot(item)}
                            className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                            title="Reveal in File Explorer"
                          >
                            <Folder className="w-3.5 h-3.5" />
                          </button>
                          <button
                            onClick={() => {
                              setRenameScreenshotTarget(item);
                              setRenameScreenshotValue(item.filename.replace(/\.png$/i, ''));
                              setRenameScreenshotError(null);
                            }}
                            className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                            title="Rename"
                          >
                            <Edit2 className="w-3.5 h-3.5" />
                          </button>
                        </div>

                        <button
                          onClick={() => setDeleteScreenshotTarget(item)}
                          className="p-1.5 text-[var(--text-secondary)] hover:text-red-400 rounded hover:bg-[var(--bg-surface)] transition-colors"
                          title="Delete screenshot"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            ) : (
              /* List View for Screenshots */
              <div className="border border-[var(--border-subtle)] rounded-xl overflow-hidden bg-[var(--bg-card)]/60">
                <table className="w-full text-left border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-[var(--border-subtle)] text-[var(--text-secondary)] bg-[var(--bg-card)]/80">
                      <th className="py-2.5 px-4 font-medium">Screenshot</th>
                      <th className="py-2.5 px-4 font-medium">Resolution</th>
                      <th className="py-2.5 px-4 font-medium">File Size</th>
                      <th className="py-2.5 px-4 font-medium">Modified Date</th>
                      <th className="py-2.5 px-4 font-medium text-right">Actions</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[var(--border-subtle)]">
                    {filteredScreenshots.map((item) => (
                      <tr key={item.id} className="hover:bg-[var(--bg-surface)] transition-colors group">
                        <td className="py-2.5 px-4">
                          <div className="flex items-center space-x-3">
                            {isSelectMode && (
                              <input
                                type="checkbox"
                                aria-label={`Select ${item.filename}`}
                                checked={selectedScreenshotIds.has(item.id)}
                                onChange={() => toggleScreenshotSelection(item.id)}
                                title={`Select ${item.filename}`}
                                className="w-4 h-4 rounded accent-[var(--sel-bg)] cursor-pointer shrink-0"
                              />
                            )}
                            <div
                              onClick={() => handleOpenScreenshot(item)}
                              className="w-12 h-7 rounded bg-[var(--bg-page)] overflow-hidden cursor-pointer relative shrink-0 border border-[var(--border-subtle)]"
                            >
                              <img src={item.url} alt="" className="w-full h-full object-cover" />
                            </div>
                            <span
                              onClick={() => handleOpenScreenshot(item)}
                              className="font-medium text-[var(--text-primary)] hover:opacity-75 cursor-pointer truncate max-w-xs"
                            >
                              {item.filename}
                            </span>
                          </div>
                        </td>
                        <td className="py-2.5 px-4 text-[var(--text-secondary)] font-mono text-[11px]">
                          {item.width}x{item.height}
                        </td>
                        <td className="py-2.5 px-4 text-[var(--text-secondary)]">{formatFileSize(item.file_size_bytes)}</td>
                        <td className="py-2.5 px-4 text-[var(--text-secondary)]">{formatDate(item.modified_at_secs)}</td>
                        <td className="py-2.5 px-4 text-right">
                          <div className="flex items-center justify-end space-x-1">
                            <button
                              onClick={() => handleCopyScreenshot(item)}
                              className="p-1.5 text-[var(--text-secondary)] hover:opacity-75 rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Copy to clipboard"
                            >
                              {copiedId === item.id ? (
                                <Check className="w-3.5 h-3.5 text-emerald-400" />
                              ) : (
                                <Copy className="w-3.5 h-3.5" />
                              )}
                            </button>
                            <button
                              onClick={() => handleOpenScreenshot(item)}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Open"
                            >
                              <ExternalLink className="w-3.5 h-3.5" />
                            </button>
                            <button
                              onClick={() => handleRevealScreenshot(item)}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Reveal"
                            >
                              <Folder className="w-3.5 h-3.5" />
                            </button>
                            <button
                              onClick={() => {
                                setRenameScreenshotTarget(item);
                                setRenameScreenshotValue(item.filename.replace(/\.png$/i, ''));
                                setRenameScreenshotError(null);
                              }}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Rename"
                            >
                              <Edit2 className="w-3.5 h-3.5" />
                            </button>
                            <button
                              onClick={() => setDeleteScreenshotTarget(item)}
                              className="p-1.5 text-[var(--text-secondary)] hover:text-red-400 rounded hover:bg-[var(--bg-surface)] transition-colors"
                              title="Delete"
                            >
                              <Trash2 className="w-3.5 h-3.5" />
                            </button>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        )}
      </div>

      {/* Delete Recording Confirmation Modal */}
      {deleteTarget && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center space-x-3 text-red-400">
              <div className="w-9 h-9 rounded-full bg-red-500/10 border border-red-500/20 flex items-center justify-center">
                <Trash2 className="w-5 h-5" />
              </div>
              <h3 className="text-sm font-semibold text-[var(--text-primary)]">Delete Recording?</h3>
            </div>

            <p className="text-xs text-[var(--text-primary)]">
              Are you sure you want to delete <span className="font-semibold text-[var(--text-primary)]">"{deleteTarget.filename}"</span>? This will permanently remove the file from your computer.
            </p>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                onClick={() => setDeleteTarget(null)}
                disabled={isDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
              >
                Cancel
              </button>
              <button
                onClick={handleConfirmDelete}
                disabled={isDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-red-600 hover:bg-red-500 text-white transition-colors flex items-center space-x-1.5"
              >
                {isDeleting && <RefreshCw className="w-3 h-3 animate-spin" />}
                <span>Delete File</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Delete Screenshot Confirmation Modal */}
      {deleteScreenshotTarget && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center space-x-3 text-red-400">
              <div className="w-9 h-9 rounded-full bg-red-500/10 border border-red-500/20 flex items-center justify-center">
                <Trash2 className="w-5 h-5" />
              </div>
              <h3 className="text-sm font-semibold text-[var(--text-primary)]">Delete Screenshot?</h3>
            </div>

            <p className="text-xs text-[var(--text-primary)]">
              Are you sure you want to delete <span className="font-semibold text-[var(--text-primary)]">"{deleteScreenshotTarget.filename}"</span>? This will permanently remove the image from your computer.
            </p>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                onClick={() => setDeleteScreenshotTarget(null)}
                disabled={isDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
              >
                Cancel
              </button>
              <button
                onClick={handleConfirmDeleteScreenshot}
                disabled={isDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-red-600 hover:bg-red-500 text-white transition-colors flex items-center space-x-1.5"
              >
                {isDeleting && <RefreshCw className="w-3 h-3 animate-spin" />}
                <span>Delete Screenshot</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Bulk Delete Confirmation Modal */}
      {bulkDeleteConfirmOpen && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center space-x-3 text-red-500">
              <div className="w-9 h-9 rounded-full bg-red-500/10 border border-red-500/20 flex items-center justify-center">
                <Trash2 className="w-5 h-5" />
              </div>
              <h3 className="text-sm font-semibold text-[var(--text-primary)]">
                Delete {libraryTab === 'recordings' ? selectedRecordingIds.size : selectedScreenshotIds.size}{' '}
                {libraryTab === 'recordings' ? 'Recordings' : 'Screenshots'}?
              </h3>
            </div>

            <p className="text-xs text-[var(--text-secondary)]">
              This will permanently delete all selected{' '}
              {libraryTab === 'recordings' ? 'recordings' : 'screenshots'} from your computer.
            </p>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                type="button"
                onClick={() => setBulkDeleteConfirmOpen(false)}
                disabled={isBulkDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
              >
                Cancel
              </button>
              <button
                type="button"
                onClick={handleConfirmBulkDelete}
                disabled={isBulkDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-red-600 hover:bg-red-500 text-white transition-colors flex items-center space-x-1.5"
              >
                {isBulkDeleting && <RefreshCw className="w-3 h-3 animate-spin" />}
                <span>
                  Delete Selected (
                  {libraryTab === 'recordings' ? selectedRecordingIds.size : selectedScreenshotIds.size})
                </span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Rename Recording Modal */}
      {renameTarget && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
                <Edit2 className="w-4 h-4 text-blue-400" />
                Rename Recording
              </h3>
              <button
                onClick={() => setRenameTarget(null)}
                className="text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-1.5">
              <label className="text-xs text-[var(--text-secondary)]">New Filename</label>
              <div className="flex items-center bg-[var(--bg-page)] border border-[var(--border-subtle)] rounded-md overflow-hidden focus-within:border-blue-500">
                <input
                  type="text"
                  value={renameValue}
                  onChange={(e) => setRenameValue(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') handleConfirmRename();
                    if (e.key === 'Escape') setRenameTarget(null);
                  }}
                  autoFocus
                  className="w-full bg-transparent px-3 py-1.5 text-xs text-[var(--text-primary)] focus:outline-none"
                  placeholder="Enter new name"
                />
                <span className="text-xs text-[var(--text-secondary)] px-3 bg-[var(--bg-card)] select-none border-l border-[var(--border-subtle)] py-1.5">
                  .mp4
                </span>
              </div>
              {renameError && (
                <p className="text-[11px] text-red-400 flex items-center gap-1 mt-1">
                  <AlertTriangle className="w-3 h-3" />
                  {renameError}
                </p>
              )}
            </div>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                onClick={() => setRenameTarget(null)}
                disabled={isRenaming}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
              >
                Cancel
              </button>
              <button
                onClick={handleConfirmRename}
                disabled={isRenaming || !renameValue.trim()}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-[var(--sel-bg)] hover:opacity-90 text-[var(--sel-fg)] transition-colors flex items-center space-x-1.5 disabled:opacity-50"
              >
                {isRenaming && <RefreshCw className="w-3 h-3 animate-spin" />}
                <span>Save</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Rename Screenshot Modal */}
      {renameScreenshotTarget && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-[var(--bg-card)] border border-[var(--border-subtle)] rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
                <Edit2 className="w-4 h-4 text-cyan-400" />
                Rename Screenshot
              </h3>
              <button
                onClick={() => setRenameScreenshotTarget(null)}
                className="text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-1.5">
              <label className="text-xs text-[var(--text-secondary)]">New Filename</label>
              <div className="flex items-center bg-[var(--bg-page)] border border-[var(--border-subtle)] rounded-md overflow-hidden focus-within:border-cyan-500">
                <input
                  type="text"
                  value={renameScreenshotValue}
                  onChange={(e) => setRenameScreenshotValue(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') handleConfirmRenameScreenshot();
                    if (e.key === 'Escape') setRenameScreenshotTarget(null);
                  }}
                  autoFocus
                  className="w-full bg-transparent px-3 py-1.5 text-xs text-[var(--text-primary)] focus:outline-none"
                  placeholder="Enter new name"
                />
                <span className="text-xs text-[var(--text-secondary)] px-3 bg-[var(--bg-card)] select-none border-l border-[var(--border-subtle)] py-1.5">
                  .png
                </span>
              </div>
              {renameScreenshotError && (
                <p className="text-[11px] text-red-400 flex items-center gap-1 mt-1">
                  <AlertTriangle className="w-3 h-3" />
                  {renameScreenshotError}
                </p>
              )}
            </div>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                onClick={() => setRenameScreenshotTarget(null)}
                disabled={isRenaming}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-[var(--bg-surface)] hover:bg-[var(--border-subtle)] text-[var(--text-primary)] transition-colors border border-[var(--border-subtle)]"
              >
                Cancel
              </button>
              <button
                onClick={handleConfirmRenameScreenshot}
                disabled={isRenaming || !renameScreenshotValue.trim()}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-cyan-600 hover:bg-cyan-500 text-white transition-colors flex items-center space-x-1.5 disabled:opacity-50"
              >
                {isRenaming && <RefreshCw className="w-3 h-3 animate-spin" />}
                <span>Save</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {editTarget && (
        <VideoEditorModal
          recording={editTarget}
          hardwarePreference={encoderMode}
          recordingState={recordingState}
          onClose={() => setEditTarget(null)}
          onJobStatusChange={(updatedJob) => {
            setActiveExportJob(updatedJob && updatedJob.state !== 'Idle' ? updatedJob : null);
          }}
          onExportCompleted={(completedJob) => {
            if (completedJob.output_filename) {
              setExportToast({
                jobId: completedJob.job_id,
                outputFilename: completedJob.output_filename,
              });
            }
            refreshAll();
          }}
        />
      )}
    </div>
  );
};
export default RecordingLibrary;
