import React, { useState, useEffect, useMemo } from 'react';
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
} from 'lucide-react';
import {
  EncoderMode,
  ExportJobStatus,
  RecordingItem,
  RecordingState,
  ScreenshotItem,
} from '../types';
import { VideoEditorModal } from './VideoEditorModal';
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
  onClose,
  onOpenSettings,
}) => {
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

  return (
    <div className="flex flex-col h-full w-full bg-zinc-950 text-zinc-100 select-none">
      {/* Top Application Bar */}
      <div className="flex items-center justify-between px-6 py-4 border-b border-zinc-800 bg-zinc-900/60 backdrop-blur">
        <div className="flex items-center space-x-3">
          <div className="w-9 h-9 rounded-lg bg-blue-600/20 border border-blue-500/30 flex items-center justify-center text-blue-400">
            {libraryTab === 'recordings' ? <Video className="w-5 h-5" /> : <Camera className="w-5 h-5 text-cyan-400" />}
          </div>
          <div>
            <div className="flex items-center gap-3">
              <h1 className="text-lg font-semibold tracking-tight text-white flex items-center gap-2">
                Media Library
              </h1>

              {/* Segmented Switcher */}
              <div className="flex bg-zinc-900 border border-zinc-800 rounded-lg p-0.5 text-xs">
                <button
                  onClick={() => setLibraryTab('recordings')}
                  className={`px-3 py-1 rounded-md font-medium transition-all flex items-center gap-1.5 ${
                    libraryTab === 'recordings'
                      ? 'bg-blue-600 text-white shadow-sm'
                      : 'text-zinc-400 hover:text-zinc-200'
                  }`}
                >
                  <Video className="w-3.5 h-3.5" />
                  <span>Recordings</span>
                  <span className="ml-1 px-1.5 py-0.2 rounded-full text-[10px] bg-black/30 font-mono">
                    {recordings.length}
                  </span>
                </button>
                <button
                  onClick={() => setLibraryTab('screenshots')}
                  className={`px-3 py-1 rounded-md font-medium transition-all flex items-center gap-1.5 ${
                    libraryTab === 'screenshots'
                      ? 'bg-cyan-600 text-white shadow-sm'
                      : 'text-zinc-400 hover:text-zinc-200'
                  }`}
                >
                  <Camera className="w-3.5 h-3.5" />
                  <span>Screenshots</span>
                  <span className="ml-1 px-1.5 py-0.2 rounded-full text-[10px] bg-black/30 font-mono">
                    {screenshots.length}
                  </span>
                </button>
              </div>
            </div>
            <p className="text-xs text-zinc-400 truncate max-w-md mt-0.5">
              {libraryTab === 'recordings'
                ? outputDirectory || 'C:\\Users\\Dell\\Videos\\OpenScreenRec'
                : `${outputDirectory || 'C:\\Users\\Dell\\Videos\\OpenScreenRec'}\\Screenshots`}
            </p>
          </div>
        </div>

        <div className="flex items-center space-x-2">
          <button
            onClick={refreshAll}
            disabled={isLoading}
            className="flex items-center space-x-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-200 transition-colors border border-zinc-700 disabled:opacity-50"
            title="Scan and refresh directory"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${isLoading ? 'animate-spin' : ''}`} />
            <span>Refresh</span>
          </button>

          <button
            onClick={handleOpenOutputFolder}
            className="flex items-center space-x-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-200 transition-colors border border-zinc-700"
            title="Open destination folder in Windows Explorer"
          >
            <Folder className="w-3.5 h-3.5 text-amber-400" />
            <span>Open Folder</span>
          </button>

          {onOpenSettings && (
            <button
              onClick={onOpenSettings}
              className="flex items-center space-x-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-200 transition-colors border border-zinc-700"
            >
              <span>Settings</span>
            </button>
          )}

          {onClose && (
            <button
              onClick={onClose}
              className="p-1.5 text-zinc-400 hover:text-white rounded-md hover:bg-zinc-800 transition-colors ml-2"
              title="Close window"
            >
              <X className="w-5 h-5" />
            </button>
          )}
        </div>
      </div>

      {/* Filter and Control Toolbar */}
      <div className="flex items-center justify-between px-6 py-3 border-b border-zinc-800/80 bg-zinc-900/30 gap-4">
        {/* Search Input */}
        <div className="relative flex-1 max-w-sm">
          <Search className="absolute left-3 top-2.5 w-4 h-4 text-zinc-400" />
          <input
            type="text"
            placeholder={libraryTab === 'recordings' ? 'Search recordings by name...' : 'Search screenshots by name...'}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            className="w-full bg-zinc-900 border border-zinc-800 rounded-md pl-9 pr-8 py-1.5 text-xs text-white placeholder-zinc-500 focus:outline-none focus:border-blue-500 transition-colors"
          />
          {searchQuery && (
            <button
              onClick={() => setSearchQuery('')}
              className="absolute right-2.5 top-2.5 text-zinc-500 hover:text-white"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>

        {/* Sort and View Mode */}
        <div className="flex items-center space-x-3">
          <div className="flex items-center space-x-2 text-xs">
            <span className="text-zinc-400">Sort by:</span>
            <select
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as SortOption)}
              className="bg-zinc-900 border border-zinc-800 text-zinc-200 rounded px-2.5 py-1 text-xs focus:outline-none focus:border-blue-500"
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

          <div className="flex items-center bg-zinc-900 border border-zinc-800 rounded p-0.5">
            <button
              onClick={() => setViewMode('grid')}
              className={`p-1 rounded ${viewMode === 'grid' ? 'bg-zinc-800 text-white' : 'text-zinc-400 hover:text-zinc-200'}`}
              title="Grid view"
            >
              <Grid className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => setViewMode('list')}
              className={`p-1 rounded ${viewMode === 'list' ? 'bg-zinc-800 text-white' : 'text-zinc-400 hover:text-zinc-200'}`}
              title="List view"
            >
              <ListIcon className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      </div>

      {/* Main Content Area */}
      <div className="flex-1 overflow-y-auto p-6">
        {exportToast && (
          <div className="flex items-center justify-between gap-2 px-4 py-2.5 bg-emerald-500/10 border border-emerald-500/30 rounded-lg text-emerald-300 text-xs mb-4">
            <div className="flex items-center gap-2 min-w-0">
              <CheckCircle2 className="w-4 h-4 shrink-0 text-emerald-400" />
              <span className="truncate">
                Trimmed export ready: <span className="font-mono text-white">{exportToast.outputFilename}</span>
              </span>
            </div>
            <button
              type="button"
              onClick={() => setExportToast(null)}
              aria-label="Dismiss export notification"
              className="text-emerald-300 hover:text-white p-0.5 rounded"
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
              className="text-amber-300 hover:text-white p-0.5 rounded"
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
                <div className="w-12 h-12 rounded-full bg-zinc-900 border border-zinc-800 flex items-center justify-center text-zinc-500">
                  <Video className="w-6 h-6" />
                </div>
                <div>
                  <h3 className="text-sm font-medium text-zinc-300">No recordings found</h3>
                  <p className="text-xs text-zinc-500 mt-1 max-w-sm">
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
                    className="group bg-zinc-900 border border-zinc-800/80 hover:border-zinc-700 rounded-xl overflow-hidden flex flex-col transition-all hover:shadow-xl hover:shadow-black/50"
                  >
                    {/* Thumbnail Box */}
                    <div
                      onClick={() => handlePlay(rec)}
                      className="relative aspect-video bg-zinc-950 cursor-pointer overflow-hidden border-b border-zinc-800/80"
                    >
                      {rec.thumbnail_url ? (
                        <img
                          src={rec.thumbnail_url}
                          alt={rec.filename}
                          className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
                          loading="lazy"
                        />
                      ) : (
                        <div className="w-full h-full flex items-center justify-center bg-zinc-900 text-zinc-600">
                          <Video className="w-8 h-8" />
                        </div>
                      )}

                      {/* Play overlay hover indicator */}
                      <div className="absolute inset-0 bg-black/40 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center">
                        <div className="w-10 h-10 rounded-full bg-blue-600 text-white flex items-center justify-center shadow-lg transform transition-transform group-hover:scale-110">
                          <Play className="w-5 h-5 ml-0.5 fill-white" />
                        </div>
                      </div>

                      {/* Video duration badge */}
                      <div className="absolute bottom-2 right-2 bg-black/80 backdrop-blur-sm px-1.5 py-0.5 rounded text-[10px] font-mono text-zinc-200">
                        {formatDuration(rec.duration_secs)}
                      </div>

                      {/* Audio status badge */}
                      <div className="absolute top-2 left-2 bg-black/70 backdrop-blur-sm p-1 rounded text-zinc-300">
                        {rec.has_audio ? (
                          <Volume2 className="w-3 h-3 text-emerald-400" />
                        ) : (
                          <VolumeX className="w-3 h-3 text-zinc-500" />
                        )}
                      </div>
                    </div>

                    {/* Metadata & Actions */}
                    <div className="p-3.5 flex flex-col flex-1 justify-between space-y-3">
                      <div>
                        <h4
                          onClick={() => handlePlay(rec)}
                          className="text-xs font-medium text-white truncate cursor-pointer hover:text-blue-400 transition-colors"
                          title={rec.filename}
                        >
                          {rec.filename}
                        </h4>
                        <div className="flex items-center gap-2 mt-1.5 text-[11px] text-zinc-400">
                          <span>{rec.width}x{rec.height}</span>
                          <span>•</span>
                          <span>{formatFileSize(rec.file_size_bytes)}</span>
                          <span>•</span>
                          <span>{formatDate(rec.created_at_secs)}</span>
                        </div>
                      </div>

                      <div className="flex items-center justify-between pt-2 border-t border-zinc-800/60">
                        <div className="flex items-center space-x-1">
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              handlePlay(rec);
                            }}
                            className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                            className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                            className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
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
                          className="p-1.5 text-zinc-500 hover:text-red-400 rounded hover:bg-zinc-800 transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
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
              <div className="border border-zinc-800 rounded-xl overflow-hidden bg-zinc-900/60">
                <table className="w-full text-left border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-zinc-800 text-zinc-400 bg-zinc-900/80">
                      <th className="py-2.5 px-4 font-medium">Recording</th>
                      <th className="py-2.5 px-4 font-medium">Resolution</th>
                      <th className="py-2.5 px-4 font-medium">Duration</th>
                      <th className="py-2.5 px-4 font-medium">File Size</th>
                      <th className="py-2.5 px-4 font-medium">Created Date</th>
                      <th className="py-2.5 px-4 font-medium text-right">Actions</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-zinc-800/60">
                    {filteredRecordings.map((rec) => (
                      <tr key={rec.id} className="hover:bg-zinc-850/50 transition-colors group">
                        <td className="py-2.5 px-4">
                          <div className="flex items-center space-x-3">
                            <div
                              onClick={() => handlePlay(rec)}
                              className="w-12 h-7 rounded bg-zinc-950 overflow-hidden cursor-pointer relative shrink-0"
                            >
                              {rec.thumbnail_url && (
                                <img src={rec.thumbnail_url} alt="" className="w-full h-full object-cover" />
                              )}
                            </div>
                            <span
                              onClick={() => handlePlay(rec)}
                              className="font-medium text-white hover:text-blue-400 cursor-pointer truncate max-w-xs"
                            >
                              {rec.filename}
                            </span>
                          </div>
                        </td>
                        <td className="py-2.5 px-4 text-zinc-400 font-mono text-[11px]">
                          {rec.width}x{rec.height}
                        </td>
                        <td className="py-2.5 px-4 text-zinc-300 font-mono text-[11px]">
                          {formatDuration(rec.duration_secs)}
                        </td>
                        <td className="py-2.5 px-4 text-zinc-400">{formatFileSize(rec.file_size_bytes)}</td>
                        <td className="py-2.5 px-4 text-zinc-400">{formatDate(rec.created_at_secs)}</td>
                        <td className="py-2.5 px-4 text-right">
                          <div className="flex items-center justify-end space-x-1">
                            <button
                              onClick={(e) => {
                                e.stopPropagation();
                                handlePlay(rec);
                              }}
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                                className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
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
                              className="p-1.5 text-zinc-500 hover:text-red-400 rounded hover:bg-zinc-800 transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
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
                <div className="w-12 h-12 rounded-full bg-zinc-900 border border-zinc-800 flex items-center justify-center text-zinc-500">
                  <Camera className="w-6 h-6 text-cyan-400" />
                </div>
                <div>
                  <h3 className="text-sm font-medium text-zinc-300">No screenshots found</h3>
                  <p className="text-xs text-zinc-500 mt-1 max-w-sm">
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
                    className="group bg-zinc-900 border border-zinc-800/80 hover:border-zinc-700 rounded-xl overflow-hidden flex flex-col transition-all hover:shadow-xl hover:shadow-black/50"
                  >
                    {/* Thumbnail Box */}
                    <div
                      onClick={() => handleOpenScreenshot(item)}
                      className="relative aspect-video bg-zinc-950 cursor-pointer overflow-hidden border-b border-zinc-800/80 flex items-center justify-center"
                    >
                      <img
                        src={item.url}
                        alt={item.filename}
                        className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
                        loading="lazy"
                      />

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
                          className="p-2 rounded-full bg-zinc-800 hover:bg-zinc-700 text-white shadow-lg transition-transform hover:scale-110"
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
                      <div className="absolute bottom-2 right-2 bg-black/80 backdrop-blur-sm px-1.5 py-0.5 rounded text-[10px] font-mono text-zinc-200">
                        {item.width}x{item.height}
                      </div>
                    </div>

                    {/* Metadata & Actions */}
                    <div className="p-3.5 flex flex-col flex-1 justify-between space-y-3">
                      <div>
                        <h4
                          onClick={() => handleOpenScreenshot(item)}
                          className="text-xs font-medium text-white truncate cursor-pointer hover:text-cyan-400 transition-colors"
                          title={item.filename}
                        >
                          {item.filename}
                        </h4>
                        <div className="flex items-center gap-2 mt-1.5 text-[11px] text-zinc-400">
                          <span>{formatFileSize(item.file_size_bytes)}</span>
                          <span>•</span>
                          <span>{formatDate(item.modified_at_secs)}</span>
                        </div>
                      </div>

                      <div className="flex items-center justify-between pt-2 border-t border-zinc-800/60">
                        <div className="flex items-center space-x-1">
                          <button
                            onClick={() => handleCopyScreenshot(item)}
                            className="p-1.5 text-zinc-400 hover:text-cyan-400 rounded hover:bg-zinc-800 transition-colors"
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
                            className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
                            title="Open in default viewer"
                          >
                            <ExternalLink className="w-3.5 h-3.5" />
                          </button>
                          <button
                            onClick={() => handleRevealScreenshot(item)}
                            className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                            className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
                            title="Rename"
                          >
                            <Edit2 className="w-3.5 h-3.5" />
                          </button>
                        </div>

                        <button
                          onClick={() => setDeleteScreenshotTarget(item)}
                          className="p-1.5 text-zinc-500 hover:text-red-400 rounded hover:bg-zinc-800 transition-colors"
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
              <div className="border border-zinc-800 rounded-xl overflow-hidden bg-zinc-900/60">
                <table className="w-full text-left border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-zinc-800 text-zinc-400 bg-zinc-900/80">
                      <th className="py-2.5 px-4 font-medium">Screenshot</th>
                      <th className="py-2.5 px-4 font-medium">Resolution</th>
                      <th className="py-2.5 px-4 font-medium">File Size</th>
                      <th className="py-2.5 px-4 font-medium">Modified Date</th>
                      <th className="py-2.5 px-4 font-medium text-right">Actions</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-zinc-800/60">
                    {filteredScreenshots.map((item) => (
                      <tr key={item.id} className="hover:bg-zinc-850/50 transition-colors group">
                        <td className="py-2.5 px-4">
                          <div className="flex items-center space-x-3">
                            <div
                              onClick={() => handleOpenScreenshot(item)}
                              className="w-12 h-7 rounded bg-zinc-950 overflow-hidden cursor-pointer relative shrink-0 border border-zinc-800"
                            >
                              <img src={item.url} alt="" className="w-full h-full object-cover" />
                            </div>
                            <span
                              onClick={() => handleOpenScreenshot(item)}
                              className="font-medium text-white hover:text-cyan-400 cursor-pointer truncate max-w-xs"
                            >
                              {item.filename}
                            </span>
                          </div>
                        </td>
                        <td className="py-2.5 px-4 text-zinc-400 font-mono text-[11px]">
                          {item.width}x{item.height}
                        </td>
                        <td className="py-2.5 px-4 text-zinc-400">{formatFileSize(item.file_size_bytes)}</td>
                        <td className="py-2.5 px-4 text-zinc-400">{formatDate(item.modified_at_secs)}</td>
                        <td className="py-2.5 px-4 text-right">
                          <div className="flex items-center justify-end space-x-1">
                            <button
                              onClick={() => handleCopyScreenshot(item)}
                              className="p-1.5 text-zinc-400 hover:text-cyan-400 rounded hover:bg-zinc-800 transition-colors"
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
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
                              title="Open"
                            >
                              <ExternalLink className="w-3.5 h-3.5" />
                            </button>
                            <button
                              onClick={() => handleRevealScreenshot(item)}
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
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
                              className="p-1.5 text-zinc-400 hover:text-white rounded hover:bg-zinc-800 transition-colors"
                              title="Rename"
                            >
                              <Edit2 className="w-3.5 h-3.5" />
                            </button>
                            <button
                              onClick={() => setDeleteScreenshotTarget(item)}
                              className="p-1.5 text-zinc-500 hover:text-red-400 rounded hover:bg-zinc-800 transition-colors"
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
          <div className="bg-zinc-900 border border-zinc-800 rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center space-x-3 text-red-400">
              <div className="w-9 h-9 rounded-full bg-red-500/10 border border-red-500/20 flex items-center justify-center">
                <Trash2 className="w-5 h-5" />
              </div>
              <h3 className="text-sm font-semibold text-white">Delete Recording?</h3>
            </div>

            <p className="text-xs text-zinc-300">
              Are you sure you want to delete <span className="font-semibold text-white">"{deleteTarget.filename}"</span>? This will permanently remove the file from your computer.
            </p>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                onClick={() => setDeleteTarget(null)}
                disabled={isDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-300 transition-colors border border-zinc-700"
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
          <div className="bg-zinc-900 border border-zinc-800 rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center space-x-3 text-red-400">
              <div className="w-9 h-9 rounded-full bg-red-500/10 border border-red-500/20 flex items-center justify-center">
                <Trash2 className="w-5 h-5" />
              </div>
              <h3 className="text-sm font-semibold text-white">Delete Screenshot?</h3>
            </div>

            <p className="text-xs text-zinc-300">
              Are you sure you want to delete <span className="font-semibold text-white">"{deleteScreenshotTarget.filename}"</span>? This will permanently remove the image from your computer.
            </p>

            <div className="flex items-center justify-end space-x-2 pt-2">
              <button
                onClick={() => setDeleteScreenshotTarget(null)}
                disabled={isDeleting}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-300 transition-colors border border-zinc-700"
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

      {/* Rename Recording Modal */}
      {renameTarget && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-zinc-900 border border-zinc-800 rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold text-white flex items-center gap-2">
                <Edit2 className="w-4 h-4 text-blue-400" />
                Rename Recording
              </h3>
              <button
                onClick={() => setRenameTarget(null)}
                className="text-zinc-500 hover:text-white"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-1.5">
              <label className="text-xs text-zinc-400">New Filename</label>
              <div className="flex items-center bg-zinc-950 border border-zinc-800 rounded-md overflow-hidden focus-within:border-blue-500">
                <input
                  type="text"
                  value={renameValue}
                  onChange={(e) => setRenameValue(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') handleConfirmRename();
                    if (e.key === 'Escape') setRenameTarget(null);
                  }}
                  autoFocus
                  className="w-full bg-transparent px-3 py-1.5 text-xs text-white focus:outline-none"
                  placeholder="Enter new name"
                />
                <span className="text-xs text-zinc-500 px-3 bg-zinc-900 select-none border-l border-zinc-800 py-1.5">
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
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-300 transition-colors border border-zinc-700"
              >
                Cancel
              </button>
              <button
                onClick={handleConfirmRename}
                disabled={isRenaming || !renameValue.trim()}
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-blue-600 hover:bg-blue-500 text-white transition-colors flex items-center space-x-1.5 disabled:opacity-50"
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
          <div className="bg-zinc-900 border border-zinc-800 rounded-xl max-w-sm w-full p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold text-white flex items-center gap-2">
                <Edit2 className="w-4 h-4 text-cyan-400" />
                Rename Screenshot
              </h3>
              <button
                onClick={() => setRenameScreenshotTarget(null)}
                className="text-zinc-500 hover:text-white"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-1.5">
              <label className="text-xs text-zinc-400">New Filename</label>
              <div className="flex items-center bg-zinc-950 border border-zinc-800 rounded-md overflow-hidden focus-within:border-cyan-500">
                <input
                  type="text"
                  value={renameScreenshotValue}
                  onChange={(e) => setRenameScreenshotValue(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') handleConfirmRenameScreenshot();
                    if (e.key === 'Escape') setRenameScreenshotTarget(null);
                  }}
                  autoFocus
                  className="w-full bg-transparent px-3 py-1.5 text-xs text-white focus:outline-none"
                  placeholder="Enter new name"
                />
                <span className="text-xs text-zinc-500 px-3 bg-zinc-900 select-none border-l border-zinc-800 py-1.5">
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
                className="px-3.5 py-1.5 text-xs font-medium rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-300 transition-colors border border-zinc-700"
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
