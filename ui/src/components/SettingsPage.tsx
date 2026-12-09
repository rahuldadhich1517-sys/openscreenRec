import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  Camera,
  Check,
  Cpu,
  FlipHorizontal,
  Folder,
  HardDrive,
  Keyboard,
  Mic,
  MicOff,
  Moon,
  MousePointer,
  Play,
  RefreshCw,
  RotateCcw,
  Search,
  Settings as SettingsIcon,
  SlidersHorizontal,
  Square,
  Sun,
  Video,
  Volume2,
  Webcam,
} from 'lucide-react';
import {
  AppConfig,
  AudioDeviceInfo,
  CameraCoordinatorStatus,
  EncoderInfo,
  EncoderMode,
  QualityPreset,
  RecordingState,
  ResolutionPreset,
  ScreenshotModeConfig,
  WebcamConfig,
  WebcamDeviceInfo,
  WebcamPosition,
  WebcamShape,
  WebcamSize,
} from '../types';
import Crosshair from './Crosshair';

export type SettingsTab =
  | 'video'
  | 'webcam'
  | 'audio'
  | 'screenshots'
  | 'encoder'
  | 'storage'
  | 'hotkeys'
  | 'general';

const LAST_TAB_STORAGE_KEY = 'openscreenrec:settings:last_tab';

const DEFAULT_WEBCAM: WebcamConfig = {
  enabled: false,
  show_overlay: true,
  device_id: undefined,
  position: 'bottom-right',
  size: 'medium',
  shape: 'circle',
  mirror: true,
};

declare const __APP_VERSION__: string | undefined;

export interface SettingsPageProps {
  isOpen?: boolean;
  onClose: () => void;
  config: AppConfig;
  onSave: (config: AppConfig) => void;
  mics?: AudioDeviceInfo[];
  playbacks?: AudioDeviceInfo[];
  initialTab?: SettingsTab;
  externalCameraStatus?: CameraCoordinatorStatus | null;
  recordingState?: RecordingState;
  appVersion?: string;
  theme?: 'light' | 'dark';
  onToggleTheme?: () => void;
}

const DEFAULT_MICS: AudioDeviceInfo[] = [
  {
    id: '{0.0.1.00000000}.{default-mic-guid}',
    name: 'Microphone Array (Realtek High Definition Audio)',
    device_type: 'Microphone',
    is_default: true,
    state: 'Active',
    mix_format: { channels: 2, sample_rate: 44100, bits_per_sample: 16 },
  },
];

const DEFAULT_PLAYBACKS: AudioDeviceInfo[] = [
  {
    id: '{0.0.0.00000000}.{default-speaker-guid}',
    name: 'Speakers (Realtek High Definition Audio)',
    device_type: 'SystemAudio',
    is_default: true,
    state: 'Active',
    mix_format: { channels: 2, sample_rate: 48000, bits_per_sample: 32 },
  },
];

interface NavSectionMeta {
  id: SettingsTab;
  group: 'CAPTURE' | 'SYSTEM';
  label: string;
  subtitle: string;
  icon: React.FC<{ className?: string; strokeWidth?: number }>;
  keywords: string[];
}

const NAV_SECTIONS: NavSectionMeta[] = [
  {
    id: 'video',
    group: 'CAPTURE',
    label: 'Video Recording',
    subtitle: 'Configure framerate, resolution scaling, target bitrate, and cursor capture.',
    icon: Video,
    keywords: ['framerate', 'fps', 'resolution', '1080p', '720p', 'bitrate', 'quality', 'kbps', 'cursor', 'h264'],
  },
  {
    id: 'webcam',
    group: 'CAPTURE',
    label: 'Webcam',
    subtitle: 'Configure camera device, live preview, corner position, size, shape, and mirror.',
    icon: Webcam,
    keywords: ['camera', 'pip', 'overlay', 'preview', 'circle', 'rounded', 'mirror', 'position', 'size'],
  },
  {
    id: 'audio',
    group: 'CAPTURE',
    label: 'Audio Devices',
    subtitle: 'Configure microphone input, system audio loopback, mute state, and gain.',
    icon: Volume2,
    keywords: ['microphone', 'mic', 'speaker', 'loopback', 'gain', 'volume', 'mute', 'wasapi'],
  },
  {
    id: 'screenshots',
    group: 'CAPTURE',
    label: 'Screenshots',
    subtitle: 'Configure default capture mode, PNG format, and clipboard export.',
    icon: Camera,
    keywords: ['screenshot', 'region', 'primary', 'desktop', 'png', 'clipboard'],
  },
  {
    id: 'encoder',
    group: 'SYSTEM',
    label: 'Hardware & Encoder',
    subtitle: 'Configure Media Foundation hardware acceleration and inspect detected encoders.',
    icon: Cpu,
    keywords: ['hardware', 'gpu', 'software', 'nvenc', 'qsv', 'amf', 'mft', 'encoder'],
  },
  {
    id: 'storage',
    group: 'SYSTEM',
    label: 'Storage',
    subtitle: 'Configure the output folder where finished MP4 recordings are saved.',
    icon: HardDrive,
    keywords: ['directory', 'folder', 'output', 'path', 'storage', 'browse'],
  },
  {
    id: 'hotkeys',
    group: 'SYSTEM',
    label: 'Shortcuts',
    subtitle: 'Configure global keyboard shortcuts registered with Windows.',
    icon: Keyboard,
    keywords: ['hotkey', 'shortcut', 'alt+s', 'alt+q', 'alt+d', 'key'],
  },
  {
    id: 'general',
    group: 'SYSTEM',
    label: 'General',
    subtitle: 'Inspect application version, pipeline architecture, and factory reset.',
    icon: SettingsIcon,
    keywords: ['about', 'version', 'reset', 'defaults', 'wgc', 'wasapi'],
  },
];

function readSavedTab(fallback: SettingsTab): SettingsTab {
  if (typeof window === 'undefined') return fallback;
  try {
    const raw = window.localStorage?.getItem(LAST_TAB_STORAGE_KEY);
    if (raw && NAV_SECTIONS.some((s) => s.id === raw)) {
      return raw as SettingsTab;
    }
  } catch {
    // Ignore storage errors
  }
  return fallback;
}

function normalizeConfig(cfg: AppConfig): AppConfig {
  return {
    ...cfg,
    webcam: { ...DEFAULT_WEBCAM, ...(cfg.webcam ?? {}) },
    screenshot: cfg.screenshot ?? {
      default_mode: 'region',
      format: 'png',
      copy_to_clipboard: true,
    },
  };
}

function countChangedFields(a: AppConfig, b: AppConfig): number {
  let count = 0;
  const checkGroup = (x: Record<string, any> | undefined, y: Record<string, any> | undefined) => {
    const keys = new Set([...Object.keys(x ?? {}), ...Object.keys(y ?? {})]);
    for (const k of keys) {
      if ((x?.[k] ?? null) !== (y?.[k] ?? null)) {
        count += 1;
      }
    }
  };
  checkGroup(a.video as any, b.video as any);
  checkGroup(a.audio as any, b.audio as any);
  checkGroup(a.hotkeys as any, b.hotkeys as any);
  checkGroup(a.webcam as any, b.webcam as any);
  checkGroup(a.screenshot as any, b.screenshot as any);
  if (a.output_directory !== b.output_directory) count += 1;
  return count;
}

function handleRadioGroupKeyDown<T>(
  e: React.KeyboardEvent,
  options: readonly T[],
  current: T,
  onSelect: (val: T) => void
) {
  const idx = options.indexOf(current);
  if (idx === -1) return;
  let nextIdx = -1;
  if (e.key === 'ArrowRight' || e.key === 'ArrowDown') {
    nextIdx = (idx + 1) % options.length;
  } else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') {
    nextIdx = (idx - 1 + options.length) % options.length;
  }
  if (nextIdx >= 0) {
    e.preventDefault();
    onSelect(options[nextIdx]);
    const container = e.currentTarget as HTMLElement;
    const buttons = container.querySelectorAll<HTMLElement>('[role="radio"]');
    buttons[nextIdx]?.focus();
  }
}

const ThemeContext = React.createContext<boolean>(false);

interface SectionRowProps {
  title: string;
  description: string;
  children: React.ReactNode;
  hidden?: boolean;
}

const SectionRow: React.FC<SectionRowProps> = ({ title, description, children, hidden }) => {
  const isDark = React.useContext(ThemeContext);
  if (hidden) return null;
  return (
    <div
      className={`flex gap-12 py-7 border-b max-[900px]:flex-col max-[900px]:gap-4 ${
        isDark ? 'border-[#262626]' : 'border-neutral-200'
      }`}
    >
      <div className="w-[280px] shrink-0 max-[900px]:w-full">
        <h3
          className={`text-[15px] font-semibold leading-snug ${
            isDark ? 'text-neutral-100' : 'text-neutral-950'
          }`}
        >
          {title}
        </h3>
        <p
          className={`text-[13px] mt-1.5 leading-relaxed ${
            isDark ? 'text-neutral-400' : 'text-neutral-600'
          }`}
        >
          {description}
        </p>
      </div>
      <div className="flex-1 min-w-0">{children}</div>
    </div>
  );
};

export const SettingsPage: React.FC<SettingsPageProps> = ({
  isOpen = true,
  onClose,
  config: initialConfig,
  onSave,
  mics: propsMics,
  playbacks: propsPlaybacks,
  initialTab,
  externalCameraStatus = null,
  recordingState: propRecordingState = 'Idle',
  appVersion,
  theme: propTheme,
  onToggleTheme,
}) => {
  const [localTheme, setLocalTheme] = useState<'light' | 'dark'>(propTheme ?? 'light');
  useEffect(() => {
    if (propTheme) setLocalTheme(propTheme);
  }, [propTheme]);
  const activeTheme = propTheme ?? localTheme;
  const isDark = activeTheme === 'dark';
  const handleThemeToggle = () => {
    if (onToggleTheme) onToggleTheme();
    else setLocalTheme((p) => (p === 'light' ? 'dark' : 'light'));
  };
  const resolvedAppVersion =
    appVersion ??
    (typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__?.app_version : undefined) ??
    (typeof __APP_VERSION__ !== 'undefined' ? __APP_VERSION__ : 'unknown');

  const [savedSnapshot, setSavedSnapshot] = useState<AppConfig>(() => normalizeConfig(initialConfig));
  const [config, setConfig] = useState<AppConfig>(() => normalizeConfig(initialConfig));
  const [activeTab, setActiveTab] = useState<SettingsTab>(() =>
    initialTab ?? readSavedTab('video')
  );
  const [searchQuery, setSearchQuery] = useState('');
  const [encoders, setEncoders] = useState<EncoderInfo[]>([]);
  const [storageStatus, setStorageStatus] = useState<{ writable: boolean; message?: string }>({
    writable: true,
  });
  const [isBrowsingFolder, setIsBrowsingFolder] = useState(false);
  const [hotkeyConflict, setHotkeyConflict] = useState<string | null>(null);
  const [showUnsavedConfirm, setShowUnsavedConfirm] = useState(false);
  const [savedToastVisible, setSavedToastVisible] = useState(false);

  // Webcam state
  const [webcams, setWebcams] = useState<WebcamDeviceInfo[]>([]);
  const [webcamListLoading, setWebcamListLoading] = useState(false);
  const [selectedWebcamMissing, setSelectedWebcamMissing] = useState(false);
  const [cameraStatus, setCameraStatus] = useState<CameraCoordinatorStatus | null>(
    externalCameraStatus
  );
  const [recordingState, setRecordingState] = useState<RecordingState>(propRecordingState);
  const [webcamFeedback, setWebcamFeedback] = useState<string | null>(null);
  const [allowSaveUnavailableCam, setAllowSaveUnavailableCam] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const previewObjectUrlRef = useRef<string | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const pageContainerRef = useRef<HTMLDivElement | null>(null);

  const initialData = typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__ : null;
  const mics: AudioDeviceInfo[] =
    propsMics && propsMics.length > 0
      ? propsMics
      : initialData?.mics?.length > 0
        ? (initialData.mics as AudioDeviceInfo[])
        : DEFAULT_MICS;

  const playbacks: AudioDeviceInfo[] =
    propsPlaybacks && propsPlaybacks.length > 0
      ? propsPlaybacks
      : initialData?.playbacks?.length > 0
        ? (initialData.playbacks as AudioDeviceInfo[])
        : DEFAULT_PLAYBACKS;

  useEffect(() => {
    const normalized = normalizeConfig(initialConfig);
    setSavedSnapshot(normalized);
    setConfig(normalized);
  }, [initialConfig]);

  useEffect(() => {
    if (initialTab) {
      setActiveTab(initialTab);
    }
  }, [initialTab]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    try {
      window.localStorage?.setItem(LAST_TAB_STORAGE_KEY, activeTab);
    } catch {
      // Ignore storage errors
    }
  }, [activeTab]);

  useEffect(() => {
    if (externalCameraStatus) {
      setCameraStatus(externalCameraStatus);
      if (
        externalCameraStatus.owner === 'Recording' ||
        externalCameraStatus.status_reason === 'preview_stopped_recording_started'
      ) {
        if (previewObjectUrlRef.current) {
          URL.revokeObjectURL(previewObjectUrlRef.current);
          previewObjectUrlRef.current = null;
        }
        setPreviewUrl(null);
        setWebcamFeedback('Preview stopped because recording started.');
      }
    }
  }, [externalCameraStatus]);

  useEffect(() => {
    setRecordingState(propRecordingState);
  }, [propRecordingState]);

  const dirtyCount = useMemo(() => countChangedFields(savedSnapshot, config), [savedSnapshot, config]);
  const isDirty = dirtyCount > 0;

  const getAuthToken = (): string | undefined => {
    const d = typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__ : null;
    return d?.auth_token || d?.authToken;
  };

  const buildAuthHeaders = (jsonBody = false): Record<string, string> => {
    const headers: Record<string, string> = {};
    if (jsonBody) headers['Content-Type'] = 'application/json';
    const token = getAuthToken();
    if (token) headers['X-OpenScreenRec-Token'] = token;
    return headers;
  };

  const clearPreviewObjectUrl = () => {
    if (previewObjectUrlRef.current) {
      URL.revokeObjectURL(previewObjectUrlRef.current);
      previewObjectUrlRef.current = null;
    }
    setPreviewUrl(null);
  };

  const stopLivePreview = (keepalive = false) => {
    clearPreviewObjectUrl();
    const token = getAuthToken();
    const headers = buildAuthHeaders(true);
    fetch('/api/webcams/preview/stop', {
      method: 'POST',
      headers,
      body: JSON.stringify({ authToken: token }),
      keepalive,
    })
      .then((res) => res.json())
      .then((data) => {
        if (data?.status) setCameraStatus(data.status);
      })
      .catch(() => { });
  };

  const refreshWebcams = async () => {
    setWebcamListLoading(true);
    try {
      const res = await fetch('/api/webcams', { cache: 'no-store' });
      const data = await res.json();
      if (data && Array.isArray(data.devices)) {
        setWebcams(data.devices);
        setSelectedWebcamMissing(Boolean(data.selected_device_missing));
      }
      if (data?.camera_status) setCameraStatus(data.camera_status);
      if (data?.recording_state) setRecordingState(data.recording_state);
    } catch {
      setWebcamFeedback('Unable to enumerate cameras.');
    } finally {
      setWebcamListLoading(false);
    }
  };

  useEffect(() => {
    if (isOpen && activeTab === 'webcam') {
      refreshWebcams();
    }
  }, [isOpen, activeTab]);

  useEffect(() => {
    if (!isOpen) {
      stopLivePreview(true);
      return;
    }
    const handleBeforeUnload = () => {
      stopLivePreview(true);
    };
    window.addEventListener('beforeunload', handleBeforeUnload);
    return () => {
      window.removeEventListener('beforeunload', handleBeforeUnload);
    };
  }, [isOpen]);

  // Global Ctrl+K and Esc keyboard shortcuts
  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchInputRef.current?.focus();
      } else if (e.key === 'Escape') {
        if (showUnsavedConfirm) {
          e.preventDefault();
          setShowUnsavedConfirm(false);
          return;
        }
        e.preventDefault();
        if (isDirty) {
          setShowUnsavedConfirm(true);
        } else {
          stopLivePreview(true);
          onClose();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [isOpen, isDirty, showUnsavedConfirm]);

  const startLivePreview = async (overrideDeviceId?: string | null) => {
    const camCfg = config.webcam ?? DEFAULT_WEBCAM;
    const chosenId = overrideDeviceId !== undefined ? overrideDeviceId : camCfg.device_id;
    setWebcamFeedback(null);

    try {
      const res = await fetch('/api/webcams/preview/start', {
        method: 'POST',
        headers: buildAuthHeaders(true),
        body: JSON.stringify({
          device_id: chosenId || null,
          webcam_enabled: camCfg.enabled,
          authToken: getAuthToken(),
        }),
      });
      const data = await res.json();
      if (data?.status) setCameraStatus(data.status);
      if (!res.ok || !data?.success) {
        setWebcamFeedback(data?.error || 'Failed to start webcam preview.');
      }
    } catch (err: any) {
      setWebcamFeedback(err?.message || 'Failed to start webcam preview.');
    }
  };

  useEffect(() => {
    const isPreviewRunning =
      cameraStatus?.state === 'PreviewStarting' || cameraStatus?.state === 'PreviewActive';
    if (!isOpen || activeTab !== 'webcam' || !isPreviewRunning) {
      if (!isPreviewRunning) {
        clearPreviewObjectUrl();
      }
      return;
    }

    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;

    const pollFrame = async () => {
      if (cancelled) return;
      try {
        const token = getAuthToken();
        const q = token
          ? `?token=${encodeURIComponent(token)}&t=${Date.now()}`
          : `?t=${Date.now()}`;
        const res = await fetch(`/api/webcams/preview${q}`, {
          headers: buildAuthHeaders(false),
          cache: 'no-store',
        });
        if (cancelled) return;

        if (res.status === 200) {
          const blob = await res.blob();
          if (cancelled) return;
          const nextUrl = URL.createObjectURL(blob);
          if (previewObjectUrlRef.current) {
            URL.revokeObjectURL(previewObjectUrlRef.current);
          }
          previewObjectUrlRef.current = nextUrl;
          setPreviewUrl(nextUrl);
        } else if (res.status === 409) {
          const errData = await res.json().catch(() => null);
          if (errData?.status) setCameraStatus(errData.status);
          if (errData?.error) setWebcamFeedback(errData.error);
          clearPreviewObjectUrl();
          return;
        }
      } catch {
        // Retry cleanly on transient frame gap
      }
      if (!cancelled) {
        timer = setTimeout(pollFrame, 100);
      }
    };

    pollFrame();
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
    };
  }, [isOpen, activeTab, cameraStatus?.state]);

  useEffect(() => {
    fetch('/api/encoders')
      .then((res) => res.json())
      .then((data) => {
        if (data && Array.isArray(data.encoders)) {
          setEncoders(data.encoders);
        }
      })
      .catch(() => { });
  }, []);

  useEffect(() => {
    const s1 = config.hotkeys.record_toggle.trim().toLowerCase();
    const s2 = config.hotkeys.pause_resume.trim().toLowerCase();
    const s3 = config.hotkeys.action_trigger.trim().toLowerCase();

    if (s1 === s2) {
      setHotkeyConflict('Record Toggle and Pause/Resume cannot share the same shortcut key.');
    } else if (s1 === s3) {
      setHotkeyConflict('Record Toggle and Action Trigger cannot share the same shortcut key.');
    } else if (s2 === s3) {
      setHotkeyConflict('Pause/Resume and Action Trigger cannot share the same shortcut key.');
    } else {
      setHotkeyConflict(null);
    }
  }, [config.hotkeys]);

  const micMeterLabel = config.audio.microphone_muted
    ? 'MUTED'
    : config.audio.record_microphone
      ? 'Live metering unavailable'
      : 'INACTIVE';
  const sysMeterLabel = config.audio.system_audio_muted
    ? 'MUTED'
    : config.audio.record_system_audio
      ? 'Live metering unavailable'
      : 'INACTIVE';

  if (!isOpen) return null;

  const q = searchQuery.trim().toLowerCase();
  const filteredNavSections = q
    ? NAV_SECTIONS.filter(
      (s) =>
        s.label.toLowerCase().includes(q) ||
        s.subtitle.toLowerCase().includes(q) ||
        s.keywords.some((k) => k.includes(q))
    )
    : NAV_SECTIONS;

  const rowMatches = (title: string, desc: string, extra = '') => {
    if (!q) return true;
    const hay = `${title} ${desc} ${extra}`.toLowerCase();
    return hay.includes(q) || (currentSectionMeta?.label.toLowerCase().includes(q) ?? false);
  };

  const currentSectionMeta = NAV_SECTIONS.find((s) => s.id === activeTab) ?? NAV_SECTIONS[0];

  const handleBrowseFolder = async () => {
    setIsBrowsingFolder(true);
    try {
      const token = getAuthToken();
      const headers: Record<string, string> = {};
      if (token) headers['X-OpenScreenRec-Token'] = token;

      const res = await fetch('/api/select_folder', {
        method: 'POST',
        headers,
      });
      const data = await res.json();
      if (data.success && data.path) {
        setConfig((prev) => ({ ...prev, output_directory: data.path }));
        setStorageStatus({ writable: true });
      } else if (data.error) {
        setStorageStatus({ writable: false, message: data.error });
      }
    } catch (e: any) {
      setStorageStatus({ writable: false, message: e.message || 'Failed to select folder' });
    } finally {
      setIsBrowsingFolder(false);
    }
  };

  const handleRestoreDefaults = async () => {
    if (confirm('Are you sure you want to restore all settings to their default values?')) {
      stopLivePreview(false);
      setAllowSaveUnavailableCam(false);
      setWebcamFeedback(null);
      const token = getAuthToken();
      const headers: Record<string, string> = {};
      if (token) headers['X-OpenScreenRec-Token'] = token;

      try {
        const res = await fetch('/api/reset_config', { method: 'POST', headers });
        const data = await res.json();
        if (data.success && data.config) {
          const normalized = normalizeConfig(data.config);
          setConfig(normalized);
          setSavedSnapshot(normalized);
          onSave(normalized);
          return;
        }
      } catch {
        // Fallback default
      }
      const def: AppConfig = normalizeConfig({
        hotkeys: { record_toggle: 'Alt+S', pause_resume: 'Alt+Q', action_trigger: 'Alt+D' },
        video: {
          framerate: 30,
          quality: 75,
          quality_preset: 'balanced',
          custom_bitrate_kbps: 6000,
          resolution_preset: 'original',
          encoder_mode: 'auto',
          capture_cursor: true,
          highlight_cursor: false,
          hardware_accel: true,
        },
        audio: {
          record_microphone: true,
          record_system_audio: true,
          noise_reduction: false,
          microphone_device_id: undefined,
          playback_device_id: undefined,
          microphone_gain: 1.0,
          system_audio_gain: 1.0,
          microphone_muted: false,
          system_audio_muted: false,
        },
        output_directory: config.output_directory,
        webcam: DEFAULT_WEBCAM,
      });
      setConfig(def);
      setSavedSnapshot(def);
      onSave(def);
    }
  };

  const handleSaveClick = () => {
    if (!isDirty) return;
    if (hotkeyConflict) {
      setActiveTab('hotkeys');
      return;
    }
    const webcamCfg = config.webcam ?? DEFAULT_WEBCAM;
    if (webcamCfg.enabled && webcamCfg.device_id) {
      const dev = webcams.find((d) => d.id === webcamCfg.device_id);
      if ((!dev || !dev.is_available) && !allowSaveUnavailableCam) {
        setActiveTab('webcam');
        setWebcamFeedback(
          'Cannot save unavailable or disconnected camera without explicit confirmation checkbox.'
        );
        return;
      }
    }
    stopLivePreview(true);
    onSave(config);
    setSavedSnapshot(normalizeConfig(config));
    setSavedToastVisible(true);
    setTimeout(() => setSavedToastVisible(false), 2600);
  };

  const isSavedMicMissing = Boolean(
    config.audio.microphone_device_id &&
    !mics.some((m) => m.id === config.audio.microphone_device_id)
  );

  const isSavedPlaybackMissing = Boolean(
    config.audio.playback_device_id &&
    !playbacks.some((p) => p.id === config.audio.playback_device_id)
  );

  // Bitrate & estimated size calculation
  const effectiveBitrateMbps =
    config.video.quality_preset === 'low'
      ? 2.5
      : config.video.quality_preset === 'balanced'
        ? 6.0
        : config.video.quality_preset === 'high'
          ? 12.0
          : Math.max(0.5, (config.video.custom_bitrate_kbps || 6000) / 1000);
  const estimatedMbPerMin = Math.round(effectiveBitrateMbps * 7.5 * 10) / 10;

  return (
    <ThemeContext.Provider value={isDark}>
    <div
      ref={pageContainerRef}
      data-testid="settings-page"
      style={{
        ['--bg-page' as any]: isDark ? '#0a0a0a' : '#ffffff',
        ['--bg-surface' as any]: isDark ? '#141414' : '#f7f7f8',
        ['--bg-input' as any]: isDark ? '#0a0a0a' : '#ffffff',
        ['--border-subtle' as any]: isDark ? '#262626' : '#e5e5e5',
        ['--border-hover' as any]: isDark ? '#525252' : '#a3a3a3',
        ['--text-primary' as any]: isDark ? '#fafafa' : '#0a0a0a',
        ['--text-secondary' as any]: isDark ? '#a3a3a3' : '#525252',
        ['--text-muted' as any]: isDark ? '#737373' : '#737373',
        ['--sel-bg' as any]: isDark ? '#fafafa' : '#0a0a0a',
        ['--sel-fg' as any]: isDark ? '#0a0a0a' : '#ffffff',
        ['--sel-sub' as any]: isDark ? '#525252' : '#d4d4d4',
      }}
      className={`relative flex flex-1 min-h-0 h-full w-full overflow-hidden font-['Inter',system-ui,sans-serif] ${
        isDark ? 'bg-[#0a0a0a] text-neutral-100' : 'bg-white text-neutral-950'
      }`}
    >
      <Crosshair
        containerRef={pageContainerRef}
        color={isDark ? '#ffffff' : '#0a0a0a'}
        targetEffect="lock"
        thickness={1}
        opacity={0.45}
        smoothing={0.25}
        showCoordinates
      />
      {/* SIDEBAR */}
      <aside
        className={`w-[264px] max-[1000px]:w-[72px] shrink-0 h-full border-r py-5 px-[14px] max-[1000px]:px-2.5 flex flex-col gap-5 overflow-y-auto ${
          isDark ? 'bg-[#111111] border-[#262626]' : 'bg-neutral-50 border-neutral-200'
        }`}
      >
        {/* Title block with theme toggle beside Settings */}
        <div className="flex items-center justify-between gap-2 px-1 shrink-0 max-[1000px]:flex-col max-[1000px]:justify-center">
          <div className="flex items-center gap-3 min-w-0 max-[1000px]:justify-center">
            <div
              className={`w-10 h-10 rounded-[10px] flex items-center justify-center shrink-0 border ${
                isDark
                  ? 'bg-white text-neutral-950 border-white'
                  : 'bg-neutral-950 text-white border-neutral-950'
              }`}
            >
              <SlidersHorizontal className="w-5 h-5" strokeWidth={1.75} />
            </div>
            <div className="min-w-0 max-[1000px]:hidden">
              <h1
                className={`text-[18px] font-semibold leading-tight ${
                  isDark ? 'text-neutral-100' : 'text-neutral-950'
                }`}
              >
                Settings
              </h1>
              <p className="text-[12px] text-neutral-500 leading-tight mt-0.5">OpenScreenRec</p>
            </div>
          </div>

          <button
            type="button"
            onClick={handleThemeToggle}
            aria-label={isDark ? 'Switch to light theme' : 'Switch to dark theme'}
            title={isDark ? 'Switch to light theme' : 'Switch to dark theme'}
            className={`h-9 w-9 rounded-[10px] border flex items-center justify-center shrink-0 transition-colors ${
              isDark
                ? 'bg-[#171717] border-[#262626] text-neutral-100 hover:bg-[#222222]'
                : 'bg-white border-neutral-200 text-neutral-900 hover:bg-neutral-100'
            }`}
          >
            {isDark ? (
              <Sun className="w-4 h-4" strokeWidth={1.75} />
            ) : (
              <Moon className="w-4 h-4" strokeWidth={1.75} />
            )}
          </button>
        </div>

        {/* Search input */}
        <div className="relative shrink-0 max-[1000px]:hidden">
          <Search
            className="w-4 h-4 text-neutral-500 absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none"
            strokeWidth={1.75}
          />
          <input
            ref={searchInputRef}
            type="text"
            value={searchQuery}
            onChange={(e) => {
              const val = e.target.value;
              setSearchQuery(val);
              if (val.trim()) {
                const lower = val.trim().toLowerCase();
                const firstMatch = NAV_SECTIONS.find(
                  (s) =>
                    s.label.toLowerCase().includes(lower) ||
                    s.subtitle.toLowerCase().includes(lower) ||
                    s.keywords.some((k) => k.includes(lower))
                );
                if (firstMatch && firstMatch.id !== activeTab) {
                  setActiveTab(firstMatch.id);
                }
              }
            }}
            placeholder="Search settings"
            aria-label="Search settings"
            className={`w-full h-[38px] pl-9 pr-14 rounded-[10px] border text-[13px] placeholder:text-neutral-500 transition-colors ${
              isDark
                ? 'bg-[#0a0a0a] border-[#262626] text-neutral-100 hover:border-neutral-600'
                : 'bg-white border-neutral-200 text-neutral-950 hover:border-neutral-400'
            }`}
          />
          <span
            className={`pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2 px-1.5 py-0.5 rounded border text-[11px] font-medium ${
              isDark
                ? 'bg-[#171717] border-[#262626] text-neutral-400'
                : 'bg-neutral-100 border-neutral-200 text-neutral-600'
            }`}
          >
            Ctrl K
          </span>
        </div>

        {/* Navigation Groups */}
        <nav aria-label="Settings sections" className="flex-1 flex flex-col gap-5 min-h-0">
          {(['CAPTURE', 'SYSTEM'] as const).map((groupName) => {
            const items = filteredNavSections.filter((s) => s.group === groupName);
            if (items.length === 0) return null;
            return (
              <div key={groupName} className="flex flex-col gap-1">
                <div className="px-2.5 pb-1 text-[11px] font-semibold uppercase tracking-[0.08em] text-neutral-500 max-[1000px]:hidden">
                  {groupName}
                </div>
                {items.map((item) => {
                  const Icon = item.icon;
                  const active = activeTab === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      aria-current={active ? 'page' : undefined}
                      title={item.label}
                      onClick={() => setActiveTab(item.id)}
                      className={`relative h-10 px-3 rounded-[10px] flex items-center gap-3 text-[14px] font-medium transition-colors max-[1000px]:justify-center max-[1000px]:px-0 ${
                        active
                          ? isDark
                            ? 'bg-white text-neutral-950'
                            : 'bg-neutral-950 text-white'
                          : isDark
                          ? 'text-neutral-400 hover:bg-[#1c1c1c] hover:text-neutral-100'
                          : 'text-neutral-600 hover:bg-neutral-200/70 hover:text-neutral-950'
                      }`}
                    >
                      <Icon
                        className={`w-[18px] h-[18px] shrink-0 ${
                          active
                            ? isDark
                              ? 'text-neutral-950'
                              : 'text-white'
                            : 'text-neutral-500'
                        }`}
                        strokeWidth={1.75}
                      />
                      <span className="truncate max-[1000px]:hidden">{item.label}</span>
                    </button>
                  );
                })}
              </div>
            );
          })}
        </nav>
      </aside>

      {/* MAIN COLUMN */}
      <div
        className={`flex-1 flex flex-col min-w-0 h-full ${
          isDark ? 'bg-[#0a0a0a]' : 'bg-white'
        }`}
      >
        {/* Fixed Page Header */}
        <header
          className={`px-12 pt-8 pb-6 max-[900px]:px-6 border-b shrink-0 ${
            isDark ? 'border-[#262626]' : 'border-neutral-200'
          }`}
        >
          <h2
            className={`text-[26px] font-semibold tracking-tight leading-tight ${
              isDark ? 'text-neutral-100' : 'text-neutral-950'
            }`}
          >
            {currentSectionMeta.label}
          </h2>
          <p className={`text-[13px] mt-1 ${isDark ? 'text-neutral-400' : 'text-neutral-600'}`}>
            {currentSectionMeta.subtitle}
          </p>
        </header>

        {/* Scrollable Content */}
        <main className="flex-1 overflow-y-auto px-12 max-[900px]:px-6">
          {/* VIDEO RECORDING */}
          {activeTab === 'video' && (
            <div>
              <SectionRow
                title="Recording Framerate"
                description="Controls Media Foundation capture pacing and presentation timestamps"
                hidden={!rowMatches('Recording Framerate', 'Controls Media Foundation capture pacing and presentation timestamps', '15 24 30 60 fps')}
              >
                <div
                  role="radiogroup"
                  aria-label="Recording Framerate"
                  onKeyDown={(e) =>
                    handleRadioGroupKeyDown(e, [15, 24, 30, 60] as const, config.video.framerate, (fps) =>
                      setConfig({ ...config, video: { ...config.video, framerate: fps } })
                    )
                  }
                  className="grid grid-cols-4 max-[900px]:grid-cols-2 gap-3"
                >
                  {[
                    { fps: 15, sub: 'Low bandwidth' },
                    { fps: 24, sub: 'Cinematic' },
                    { fps: 30, sub: 'Standard' },
                    { fps: 60, sub: 'Ultra Smooth' },
                  ].map((item) => {
                    const selected = config.video.framerate === item.fps;
                    return (
                      <button
                        key={item.fps}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        onClick={() =>
                          setConfig({ ...config, video: { ...config.video, framerate: item.fps } })
                        }
                        className={`h-16 px-3 rounded-[12px] border flex flex-col items-center justify-center text-center transition-colors ${selected
                            ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                            : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-primary)] hover:border-[var(--border-hover)] active:bg-[#151a22]'
                          }`}
                      >
                        <span className="text-[14px] font-semibold leading-tight">
                          {item.fps} FPS
                        </span>
                        <span
                          className={`text-[11px] mt-0.5 leading-tight ${selected ? 'text-[var(--sel-sub)]' : 'text-[var(--text-secondary)]'
                            }`}
                        >
                          {item.sub}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </SectionRow>

              <SectionRow
                title="Resolution Profile"
                description="Downscales capture frames via hardware video processor while preserving aspect ratio"
                hidden={!rowMatches('Resolution Profile', 'Downscales capture frames via hardware video processor while preserving aspect ratio', 'original 1080p 720p fhd hd')}
              >
                <div
                  role="radiogroup"
                  aria-label="Resolution Profile"
                  onKeyDown={(e) =>
                    handleRadioGroupKeyDown(
                      e,
                      ['original', 'p1080', 'p720'] as const,
                      config.video.resolution_preset,
                      (res) =>
                        setConfig({
                          ...config,
                          video: { ...config.video, resolution_preset: res },
                        })
                    )
                  }
                  className="grid grid-cols-3 max-[900px]:grid-cols-2 gap-3"
                >
                  {[
                    { id: 'original' as ResolutionPreset, name: 'Original (1:1)', desc: 'Native monitor resolution' },
                    { id: 'p1080' as ResolutionPreset, name: '1080p FHD', desc: 'Max 1920x1080 scaled' },
                    { id: 'p720' as ResolutionPreset, name: '720p HD', desc: 'Max 1280x720 scaled' },
                  ].map((res) => {
                    const selected = config.video.resolution_preset === res.id;
                    return (
                      <button
                        key={res.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        onClick={() =>
                          setConfig({
                            ...config,
                            video: { ...config.video, resolution_preset: res.id },
                          })
                        }
                        className={`p-3.5 rounded-[12px] border text-left transition-colors ${selected
                            ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                            : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-primary)] hover:border-[var(--border-hover)] active:bg-[#151a22]'
                          }`}
                      >
                        <div className="text-[13px] font-semibold leading-tight">{res.name}</div>
                        <div
                          className={`text-[11px] mt-1 leading-tight ${selected ? 'text-[var(--sel-sub)]' : 'text-[var(--text-secondary)]'
                            }`}
                        >
                          {res.desc}
                        </div>
                      </button>
                    );
                  })}
                </div>
              </SectionRow>

              <SectionRow
                title="Quality & Target Bitrate"
                description="Controls H.264 encoder average bitrate (MF_MT_AVG_BITRATE)"
                hidden={!rowMatches('Quality & Target Bitrate', 'Controls H.264 encoder average bitrate (MF_MT_AVG_BITRATE)', 'low balanced high custom mbps')}
              >
                <div className="space-y-3">
                  <div
                    role="radiogroup"
                    aria-label="Quality & Target Bitrate"
                    onKeyDown={(e) =>
                      handleRadioGroupKeyDown(
                        e,
                        ['low', 'balanced', 'high', 'custom'] as const,
                        config.video.quality_preset,
                        (preset) =>
                          setConfig({
                            ...config,
                            video: { ...config.video, quality_preset: preset },
                          })
                      )
                    }
                    className="grid grid-cols-4 max-[900px]:grid-cols-2 gap-3"
                  >
                    {[
                      { id: 'low' as QualityPreset, name: 'Low', rate: '~2.5 Mbps' },
                      { id: 'balanced' as QualityPreset, name: 'Balanced', rate: '~6.0 Mbps' },
                      { id: 'high' as QualityPreset, name: 'High', rate: '~12.0 Mbps' },
                      { id: 'custom' as QualityPreset, name: 'Custom', rate: 'Manual kbps' },
                    ].map((p) => {
                      const selected = config.video.quality_preset === p.id;
                      return (
                        <button
                          key={p.id}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          onClick={() =>
                            setConfig({
                              ...config,
                              video: { ...config.video, quality_preset: p.id },
                            })
                          }
                          className={`h-16 px-3 rounded-[12px] border flex flex-col items-center justify-center text-center transition-colors ${selected
                              ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                              : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-primary)] hover:border-[var(--border-hover)] active:bg-[#151a22]'
                            }`}
                        >
                          <span className="text-[13px] font-semibold leading-tight">{p.name}</span>
                          <span
                            className={`text-[11px] mt-0.5 leading-tight ${selected ? 'text-[var(--sel-sub)]' : 'text-[var(--text-secondary)]'
                              }`}
                          >
                            {p.rate}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                  <p className="text-[12px] text-[var(--text-secondary)]">
                    Estimated size ≈ {estimatedMbPerMin} MB per minute
                  </p>
                </div>
              </SectionRow>

              <SectionRow
                title="Custom Bitrate"
                description="Manual target bitrate in kbps when Quality is set to Custom (500 – 50,000 kbps)"
                hidden={!rowMatches('Custom Bitrate', 'Manual target bitrate in kbps', 'slider kbps')}
              >
                <div
                  className={`flex items-center gap-4 transition-opacity ${config.video.quality_preset === 'custom' ? 'opacity-100' : 'opacity-45'
                    }`}
                >
                  <input
                    type="range"
                    min={500}
                    max={50000}
                    step={500}
                    disabled={config.video.quality_preset !== 'custom'}
                    value={config.video.custom_bitrate_kbps || 6000}
                    onChange={(e) =>
                      setConfig({
                        ...config,
                        video: {
                          ...config.video,
                          custom_bitrate_kbps: parseInt(e.target.value, 10) || 6000,
                        },
                      })
                    }
                    aria-label="Custom bitrate slider"
                    className="flex-1 h-1.5 bg-[var(--border-subtle)] rounded-lg appearance-none cursor-pointer accent-[var(--sel-bg)] disabled:cursor-not-allowed"
                  />
                  <div className="flex items-center bg-[var(--bg-surface)] border border-[var(--border-subtle)] rounded-[10px] px-3 h-9">
                    <input
                      type="number"
                      min={500}
                      max={50000}
                      step={500}
                      disabled={config.video.quality_preset !== 'custom'}
                      value={config.video.custom_bitrate_kbps || 6000}
                      onChange={(e) =>
                        setConfig({
                          ...config,
                          video: {
                            ...config.video,
                            custom_bitrate_kbps: parseInt(e.target.value, 10) || 6000,
                          },
                        })
                      }
                      aria-label="Custom bitrate kbps"
                      className="w-20 bg-transparent text-[13px] font-mono text-[var(--text-primary)] focus:outline-none disabled:cursor-not-allowed"
                    />
                    <span className="text-[12px] text-[var(--text-muted)] ml-1.5">kbps</span>
                  </div>
                </div>
              </SectionRow>

              <SectionRow
                title="Capture Mouse Cursor"
                description="Include mouse pointer in recorded screen video"
                hidden={!rowMatches('Capture Mouse Cursor', 'Include mouse pointer in recorded screen video')}
              >
                <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                  <div className="flex items-center gap-3">
                    <MousePointer className="w-4 h-4 text-[var(--text-secondary)]" strokeWidth={1.75} />
                    <span className="text-[13px] text-[var(--text-primary)]">Show pointer in recording</span>
                  </div>
                  <input
                    type="checkbox"
                    checked={config.video.capture_cursor}
                    onChange={(e) =>
                      setConfig({
                        ...config,
                        video: { ...config.video, capture_cursor: e.target.checked },
                      })
                    }
                    aria-label="Capture Mouse Cursor"
                    className="w-4 h-4 rounded bg-[var(--bg-input)] border-[var(--border-subtle)] accent-[var(--sel-bg)]"
                  />
                </div>
              </SectionRow>
            </div>
          )}

          {/* WEBCAM */}
          {activeTab === 'webcam' &&
            (() => {
              const webcamCfg = config.webcam ?? DEFAULT_WEBCAM;
              const updateWebcam = (patch: Partial<WebcamConfig>) => {
                setConfig({ ...config, webcam: { ...webcamCfg, ...patch } });
              };
              const isPreviewRunning =
                cameraStatus?.state === 'PreviewStarting' ||
                cameraStatus?.state === 'PreviewActive';
              const isRecordingOwnsCam =
                cameraStatus?.owner === 'Recording' ||
                cameraStatus?.state === 'RecordingStarting' ||
                cameraStatus?.state === 'RecordingActive' ||
                recordingState === 'Recording' ||
                recordingState === 'Paused';
              const chosenDevice = webcamCfg.device_id
                ? webcams.find((d) => d.id === webcamCfg.device_id)
                : webcams[0];
              const chosenUnavailable = Boolean(
                webcamCfg.device_id && (!chosenDevice || !chosenDevice.is_available)
              );
              const activeAspect =
                cameraStatus && cameraStatus.width > 0 && cameraStatus.height > 0
                  ? `${cameraStatus.width} / ${cameraStatus.height}`
                  : '4 / 3';

              return (
                <div>
                  <SectionRow
                    title="Enable Webcam PiP Overlay"
                    description="Composite webcam feed onto recorded video on GPU (optional; disabled by default)"
                  >
                    <div className="space-y-3">
                      <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                        <span className="px-2.5 py-1 rounded-[10px] text-[11px] font-medium border bg-[var(--bg-input)] border-[var(--border-subtle)] text-[var(--text-secondary)]">
                          {cameraStatus?.state || 'Idle'}
                        </span>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={webcamCfg.enabled}
                          disabled={isRecordingOwnsCam}
                          onClick={() => {
                            const nextEnabled = !webcamCfg.enabled;
                            updateWebcam({ enabled: nextEnabled });
                            if (!nextEnabled) {
                              stopLivePreview(false);
                            }
                          }}
                          className={`relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors ${webcamCfg.enabled ? 'bg-[var(--sel-bg)]' : 'bg-neutral-400'
                            } ${isRecordingOwnsCam ? 'opacity-45 cursor-not-allowed' : ''}`}
                        >
                          <span
                            className={`pointer-events-none inline-block h-5 w-5 transform rounded-full shadow transition ${webcamCfg.enabled ? 'translate-x-5 bg-[var(--sel-fg)]' : 'translate-x-0 bg-white'
                              }`}
                          />
                        </button>
                      </div>

                      {isRecordingOwnsCam && (
                        <div className="flex items-center gap-2 px-3 py-2 bg-[var(--bg-surface)] border border-[var(--border-subtle)] rounded-[10px] text-[var(--text-secondary)] text-[12px]">
                          <AlertTriangle className="w-4 h-4 shrink-0" />
                          <span>
                            Recording is active ({cameraStatus?.state || recordingState}). Settings preview is locked and position/size/shape changes apply to the next recording session.
                          </span>
                        </div>
                      )}

                      {webcams.length === 0 && !webcamListLoading && (
                        <div className="flex items-center gap-2 px-3 py-2 bg-[#f5b73b]/10 border border-[#f5b73b]/30 rounded-[10px] text-[#f5b73b] text-[12px]">
                          <AlertTriangle className="w-4 h-4 shrink-0" />
                          <span>No webcam found. Connect a camera and click Refresh.</span>
                        </div>
                      )}

                      {(selectedWebcamMissing || chosenUnavailable) && (
                        <div className="space-y-2 px-3 py-2.5 bg-[#f5b73b]/10 border border-[#f5b73b]/30 rounded-[10px] text-[#f5b73b] text-[12px]">
                          <div className="flex items-center gap-2">
                            <AlertTriangle className="w-4 h-4 shrink-0" />
                            <span>
                              Selected camera is currently disconnected or unavailable in another application.
                            </span>
                          </div>
                          {webcamCfg.enabled && (
                            <label className="flex items-center gap-2 text-[11px] pl-6 cursor-pointer">
                              <input
                                type="checkbox"
                                checked={allowSaveUnavailableCam}
                                onChange={(e) => setAllowSaveUnavailableCam(e.target.checked)}
                                className="rounded bg-[var(--bg-input)] border-[#f5b73b]/50 accent-[#f5b73b]"
                              />
                              <span>
                                Keep this unavailable camera preference anyway (recording will omit overlay until reconnected)
                              </span>
                            </label>
                          )}
                        </div>
                      )}

                      {webcamFeedback && (
                        <div className="flex items-center justify-between gap-2 px-3 py-2 bg-rose-500/10 border border-rose-500/30 rounded-[10px] text-rose-300 text-[12px]">
                          <div className="flex items-center gap-2">
                            <AlertTriangle className="w-4 h-4 shrink-0" />
                            <span>{webcamFeedback}</span>
                          </div>
                          {cameraStatus?.reconnect_available && !isRecordingOwnsCam && (
                            <button
                              type="button"
                              onClick={() => startLivePreview()}
                              className="px-2.5 py-1 rounded-[10px] bg-rose-500/20 hover:bg-rose-500/30 text-rose-200 font-medium"
                            >
                              Retry Reconnect
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                  </SectionRow>

                  <SectionRow
                    title="Camera Device & Live Preview"
                    description="Select camera sensor and preview framing, shape mask, and mirror orientation"
                  >
                    <div className="space-y-4">
                      <div className="flex items-center gap-2">
                        <select
                          value={webcamCfg.device_id || ''}
                          disabled={isRecordingOwnsCam}
                          onChange={(e) => {
                            const nextId = e.target.value === '' ? undefined : e.target.value;
                            setAllowSaveUnavailableCam(false);
                            updateWebcam({ device_id: nextId });
                            if (isPreviewRunning) {
                              startLivePreview(nextId ?? null);
                            }
                          }}
                          aria-label="Camera Device"
                          className="flex-1 h-9 bg-[var(--bg-surface)] border border-[var(--border-subtle)] rounded-[10px] px-3 text-[13px] text-[var(--text-primary)]"
                        >
                          <option value="">Default System Camera (Auto)</option>
                          {webcams.map((cam) => {
                            const bestFmt = cam.formats[0];
                            const capText = bestFmt
                              ? ` (${bestFmt.width}x${bestFmt.height} @ ${Math.round(bestFmt.fps)} FPS)`
                              : '';
                            return (
                              <option key={cam.id} value={cam.id}>
                                {cam.name}
                                {capText}
                                {!cam.is_available ? ' — Unavailable / In Use' : ''}
                              </option>
                            );
                          })}
                          {webcamCfg.device_id &&
                            !webcams.some((c) => c.id === webcamCfg.device_id) && (
                              <option value={webcamCfg.device_id}>
                                Saved Camera ({webcamCfg.device_id.slice(0, 32)}... — Disconnected)
                              </option>
                            )}
                        </select>
                        <button
                          type="button"
                          onClick={refreshWebcams}
                          disabled={webcamListLoading}
                          className="h-9 px-3 rounded-[10px] bg-[var(--bg-surface)] border border-[var(--border-subtle)] hover:border-[var(--border-hover)] text-[13px] text-[var(--text-primary)] flex items-center gap-1.5"
                        >
                          <RefreshCw
                            className={`w-3.5 h-3.5 ${webcamListLoading ? 'animate-spin' : ''}`}
                          />
                          Refresh
                        </button>
                      </div>

                      <div className="p-4 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)] space-y-3">
                        <div className="flex items-center justify-between gap-2">
                          <div>
                            <div className="text-[13px] font-semibold text-[var(--text-primary)]">
                              Camera-Only Live Preview
                            </div>
                            <div className="text-[11px] text-[var(--text-secondary)]">
                              {cameraStatus && cameraStatus.width > 0
                                ? `${cameraStatus.active_device_name || 'Camera'} • ${cameraStatus.width}x${cameraStatus.height} • ${cameraStatus.actual_fps.toFixed(1)} FPS`
                                : 'Starts only when you click Start Live Preview'}
                            </div>
                          </div>
                          {!isPreviewRunning ? (
                            <button
                              type="button"
                              disabled={!webcamCfg.enabled || isRecordingOwnsCam}
                              onClick={() => startLivePreview()}
                              className="h-9 px-3 rounded-[10px] text-[12px] font-semibold bg-[var(--sel-bg)] text-[var(--sel-fg)] hover:opacity-90 disabled:opacity-45 disabled:cursor-not-allowed flex items-center gap-1.5"
                            >
                              <Play className="w-3.5 h-3.5" />
                              Start Live Preview
                            </button>
                          ) : (
                            <button
                              type="button"
                              onClick={() => stopLivePreview(false)}
                              className="h-9 px-3 rounded-[10px] text-[12px] font-semibold bg-rose-500/20 hover:bg-rose-500/30 text-rose-300 border border-rose-500/40 flex items-center gap-1.5"
                            >
                              <Square className="w-3.5 h-3.5" />
                              Stop Preview
                            </button>
                          )}
                        </div>

                        <div className="w-full flex items-center justify-center py-3 bg-[var(--bg-input)] rounded-[10px] border border-[var(--border-subtle)] min-h-[180px]">
                          {isPreviewRunning && previewUrl ? (
                            <div
                              className={`overflow-hidden border-2 border-white/80 shadow-xl bg-black ${webcamCfg.shape === 'circle'
                                  ? 'rounded-full w-40 h-40 aspect-square'
                                  : 'rounded-2xl max-h-44'
                                }`}
                              style={
                                webcamCfg.shape === 'rounded-rect'
                                  ? { aspectRatio: activeAspect }
                                  : undefined
                              }
                            >
                              <img
                                src={previewUrl}
                                alt="Webcam Live Preview"
                                className={`w-full h-full object-cover ${webcamCfg.mirror ? '-scale-x-100' : ''
                                  }`}
                              />
                            </div>
                          ) : (
                            <div className="text-center px-4 py-6 text-[12px] text-[var(--text-secondary)] space-y-1.5">
                              <Webcam className="w-8 h-8 mx-auto text-[var(--text-muted)]" />
                              <p>
                                {isRecordingOwnsCam
                                  ? 'Camera preview stopped: active recording owns camera.'
                                  : isPreviewRunning
                                    ? 'Starting camera sensor and acquiring first frame...'
                                    : webcamCfg.enabled
                                      ? 'Camera idle. Click "Start Live Preview" to inspect framing, shape, and mirror.'
                                      : 'Enable Webcam above to unlock live preview.'}
                              </p>
                            </div>
                          )}
                        </div>
                      </div>
                    </div>
                  </SectionRow>

                  <SectionRow
                    title="Corner Position"
                    description="Initial overlay corner for the next recording session"
                  >
                    <div
                      role="radiogroup"
                      aria-label="Corner Position"
                      onKeyDown={(e) =>
                        handleRadioGroupKeyDown(
                          e,
                          ['top-left', 'top-right', 'bottom-left', 'bottom-right'] as const,
                          webcamCfg.position,
                          (pos) => updateWebcam({ position: pos })
                        )
                      }
                      className="grid grid-cols-2 gap-3"
                    >
                      {(
                        [
                          { id: 'top-left', label: 'Top Left' },
                          { id: 'top-right', label: 'Top Right' },
                          { id: 'bottom-left', label: 'Bottom Left' },
                          { id: 'bottom-right', label: 'Bottom Right' },
                        ] as { id: WebcamPosition; label: string }[]
                      ).map((pos) => {
                        const selected = webcamCfg.position === pos.id;
                        return (
                          <button
                            key={pos.id}
                            type="button"
                            role="radio"
                            aria-checked={selected}
                            onClick={() => updateWebcam({ position: pos.id })}
                            className={`h-11 px-3 rounded-[12px] border text-[13px] font-medium transition-colors ${selected
                                ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                                : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-secondary)] hover:border-[var(--border-hover)] hover:text-[var(--text-primary)]'
                              }`}
                          >
                            {pos.label}
                          </button>
                        );
                      })}
                    </div>
                  </SectionRow>

                  <SectionRow
                    title="Overlay Size & Shape"
                    description="PiP dimensions, mask geometry, and horizontal mirroring"
                  >
                    <div className="space-y-4">
                      <div
                        role="radiogroup"
                        aria-label="Overlay Size"
                        onKeyDown={(e) =>
                          handleRadioGroupKeyDown(
                            e,
                            ['small', 'medium', 'large'] as const,
                            webcamCfg.size,
                            (sz) => updateWebcam({ size: sz })
                          )
                        }
                        className="grid grid-cols-3 gap-3"
                      >
                        {(
                          [
                            { id: 'small', label: 'Small (18%)' },
                            { id: 'medium', label: 'Medium (24%)' },
                            { id: 'large', label: 'Large (32%)' },
                          ] as { id: WebcamSize; label: string }[]
                        ).map((sz) => {
                          const selected = webcamCfg.size === sz.id;
                          return (
                            <button
                              key={sz.id}
                              type="button"
                              role="radio"
                              aria-checked={selected}
                              onClick={() => updateWebcam({ size: sz.id })}
                              className={`h-11 px-3 rounded-[12px] border text-[12px] font-medium transition-colors ${selected
                                  ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                                  : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-secondary)] hover:border-[var(--border-hover)] hover:text-[var(--text-primary)]'
                                }`}
                            >
                              {sz.label}
                            </button>
                          );
                        })}
                      </div>

                      <div
                        role="radiogroup"
                        aria-label="Overlay Shape"
                        onKeyDown={(e) =>
                          handleRadioGroupKeyDown(
                            e,
                            ['circle', 'rounded-rect'] as const,
                            webcamCfg.shape,
                            (sh) => updateWebcam({ shape: sh })
                          )
                        }
                        className="grid grid-cols-2 gap-3"
                      >
                        {(
                          [
                            { id: 'circle', label: 'Circle' },
                            { id: 'rounded-rect', label: 'Rounded Rect' },
                          ] as { id: WebcamShape; label: string }[]
                        ).map((sh) => {
                          const selected = webcamCfg.shape === sh.id;
                          return (
                            <button
                              key={sh.id}
                              type="button"
                              role="radio"
                              aria-checked={selected}
                              onClick={() => updateWebcam({ shape: sh.id })}
                              className={`h-11 px-3 rounded-[12px] border text-[12px] font-medium transition-colors ${selected
                                  ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                                  : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-secondary)] hover:border-[var(--border-hover)] hover:text-[var(--text-primary)]'
                                }`}
                            >
                              {sh.label}
                            </button>
                          );
                        })}
                      </div>

                      <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                        <div className="flex items-center gap-2.5 text-[13px] text-[var(--text-primary)]">
                          <FlipHorizontal className="w-4 h-4 text-[var(--text-primary)]" />
                          <span>Mirror Webcam Horizontally</span>
                        </div>
                        <input
                          type="checkbox"
                          checked={webcamCfg.mirror}
                          onChange={(e) => updateWebcam({ mirror: e.target.checked })}
                          aria-label="Mirror Webcam Horizontally"
                          className="w-4 h-4 rounded bg-[var(--bg-input)] border-[var(--border-subtle)] accent-[var(--sel-bg)]"
                        />
                      </div>
                    </div>
                  </SectionRow>
                </div>
              );
            })()}

          {/* AUDIO DEVICES */}
          {activeTab === 'audio' && (
            <div>
              <SectionRow
                title="Microphone Voice"
                description="Record voice from microphone endpoint"
              >
                <div className="space-y-4">
                  <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                    <div className="flex items-center gap-2.5">
                      {config.audio.microphone_muted ? (
                        <MicOff className="w-4 h-4 text-[var(--text-secondary)]" />
                      ) : (
                        <Mic className="w-4 h-4 text-[var(--text-primary)]" />
                      )}
                      <span className="text-[13px] text-[var(--text-primary)]">Enable microphone capture</span>
                    </div>
                    <div className="flex items-center gap-3">
                      <button
                        type="button"
                        onClick={() =>
                          setConfig({
                            ...config,
                            audio: {
                              ...config.audio,
                              microphone_muted: !config.audio.microphone_muted,
                            },
                          })
                        }
                        className={`px-2.5 py-1 text-[12px] rounded-[10px] border transition-colors ${config.audio.microphone_muted
                            ? 'border-[#f5b73b]/40 bg-[#f5b73b]/10 text-[#f5b73b]'
                            : 'border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-primary)] hover:border-[var(--border-hover)]'
                          }`}
                      >
                        {config.audio.microphone_muted ? 'Muted' : 'Active'}
                      </button>
                      <input
                        type="checkbox"
                        checked={config.audio.record_microphone}
                        onChange={(e) =>
                          setConfig({
                            ...config,
                            audio: { ...config.audio, record_microphone: e.target.checked },
                          })
                        }
                        aria-label="Enable microphone capture"
                        className="w-4 h-4 rounded bg-[var(--bg-input)] border-[var(--border-subtle)] accent-[var(--sel-bg)]"
                      />
                    </div>
                  </div>

                  {isSavedMicMissing && (
                    <div className="flex items-center gap-2 px-3 py-2 bg-[#f5b73b]/10 border border-[#f5b73b]/30 rounded-[10px] text-[#f5b73b] text-[12px]">
                      <AlertTriangle className="w-4 h-4 shrink-0" />
                      <span>
                        Previously selected microphone is disconnected. Using default device.
                      </span>
                    </div>
                  )}

                  {config.audio.record_microphone && (
                    <div className="space-y-3 p-4 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                      <div>
                        <label className="text-[12px] text-[var(--text-secondary)] block mb-1.5">
                          Input Endpoint Device
                        </label>
                        <select
                          value={config.audio.microphone_device_id || ''}
                          onChange={(e) =>
                            setConfig({
                              ...config,
                              audio: {
                                ...config.audio,
                                microphone_device_id:
                                  e.target.value === '' ? undefined : e.target.value,
                              },
                            })
                          }
                          className="w-full h-9 bg-[var(--bg-input)] border border-[var(--border-subtle)] rounded-[10px] px-3 text-[13px] text-[var(--text-primary)]"
                        >
                          <option value="">Default System Microphone</option>
                          {mics.map((m) => (
                            <option key={m.id} value={m.id}>
                              {m.name} {m.is_default ? '(System Default)' : ''}
                            </option>
                          ))}
                        </select>
                      </div>

                      <div>
                        <div className="flex justify-between text-[12px] text-[var(--text-secondary)] mb-1.5">
                          <span>Input Volume Gain</span>
                          <span className="font-mono">
                            {Math.round(config.audio.microphone_gain * 100)}%
                          </span>
                        </div>
                        <input
                          type="range"
                          min="0"
                          max="2"
                          step="0.05"
                          value={config.audio.microphone_gain}
                          onChange={(e) =>
                            setConfig({
                              ...config,
                              audio: {
                                ...config.audio,
                                microphone_gain: parseFloat(e.target.value),
                              },
                            })
                          }
                          className="w-full h-1.5 bg-[var(--border-subtle)] rounded-lg appearance-none cursor-pointer accent-[var(--sel-bg)]"
                        />
                      </div>

                      <div>
                        <div className="flex justify-between text-[11px] text-[var(--text-muted)] mb-1">
                          <span>Signal Activity Meter</span>
                          <span className="font-mono">{micMeterLabel}</span>
                        </div>
                        <div className="h-1.5 bg-[var(--bg-input)] rounded-full overflow-hidden border border-[var(--border-subtle)]">
                          <div className="h-full bg-[var(--border-subtle)]" style={{ width: '0%' }} />
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              </SectionRow>

              <SectionRow
                title="System Audio Loopback"
                description="Record speaker and application output"
              >
                <div className="space-y-4">
                  <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                    <div className="flex items-center gap-2.5">
                      <Volume2 className="w-4 h-4 text-[var(--text-primary)]" />
                      <span className="text-[13px] text-[var(--text-primary)]">Enable system audio capture</span>
                    </div>
                    <div className="flex items-center gap-3">
                      <button
                        type="button"
                        onClick={() =>
                          setConfig({
                            ...config,
                            audio: {
                              ...config.audio,
                              system_audio_muted: !config.audio.system_audio_muted,
                            },
                          })
                        }
                        className={`px-2.5 py-1 text-[12px] rounded-[10px] border transition-colors ${config.audio.system_audio_muted
                            ? 'border-[#f5b73b]/40 bg-[#f5b73b]/10 text-[#f5b73b]'
                            : 'border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-primary)] hover:border-[var(--border-hover)]'
                          }`}
                      >
                        {config.audio.system_audio_muted ? 'Muted' : 'Active'}
                      </button>
                      <input
                        type="checkbox"
                        checked={config.audio.record_system_audio}
                        onChange={(e) =>
                          setConfig({
                            ...config,
                            audio: { ...config.audio, record_system_audio: e.target.checked },
                          })
                        }
                        aria-label="Enable system audio capture"
                        className="w-4 h-4 rounded bg-[var(--bg-input)] border-[var(--border-subtle)] accent-[var(--sel-bg)]"
                      />
                    </div>
                  </div>

                  {isSavedPlaybackMissing && (
                    <div className="flex items-center gap-2 px-3 py-2 bg-[#f5b73b]/10 border border-[#f5b73b]/30 rounded-[10px] text-[#f5b73b] text-[12px]">
                      <AlertTriangle className="w-4 h-4 shrink-0" />
                      <span>
                        Previously selected playback device is disconnected. Using default output.
                      </span>
                    </div>
                  )}

                  {config.audio.record_system_audio && (
                    <div className="space-y-3 p-4 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                      <div>
                        <label className="text-[12px] text-[var(--text-secondary)] block mb-1.5">
                          Playback Device Source
                        </label>
                        <select
                          value={config.audio.playback_device_id || ''}
                          onChange={(e) =>
                            setConfig({
                              ...config,
                              audio: {
                                ...config.audio,
                                playback_device_id:
                                  e.target.value === '' ? undefined : e.target.value,
                              },
                            })
                          }
                          className="w-full h-9 bg-[var(--bg-input)] border border-[var(--border-subtle)] rounded-[10px] px-3 text-[13px] text-[var(--text-primary)]"
                        >
                          <option value="">Default System Speakers</option>
                          {playbacks.map((p) => (
                            <option key={p.id} value={p.id}>
                              {p.name} {p.is_default ? '(System Default)' : ''}
                            </option>
                          ))}
                        </select>
                      </div>

                      <div>
                        <div className="flex justify-between text-[12px] text-[var(--text-secondary)] mb-1.5">
                          <span>Loopback Volume Gain</span>
                          <span className="font-mono">
                            {Math.round(config.audio.system_audio_gain * 100)}%
                          </span>
                        </div>
                        <input
                          type="range"
                          min="0"
                          max="2"
                          step="0.05"
                          value={config.audio.system_audio_gain}
                          onChange={(e) =>
                            setConfig({
                              ...config,
                              audio: {
                                ...config.audio,
                                system_audio_gain: parseFloat(e.target.value),
                              },
                            })
                          }
                          className="w-full h-1.5 bg-[var(--border-subtle)] rounded-lg appearance-none cursor-pointer accent-[var(--sel-bg)]"
                        />
                      </div>

                      <div>
                        <div className="flex justify-between text-[11px] text-[var(--text-muted)] mb-1">
                          <span>Signal Activity Meter</span>
                          <span className="font-mono">{sysMeterLabel}</span>
                        </div>
                        <div className="h-1.5 bg-[var(--bg-input)] rounded-full overflow-hidden border border-[var(--border-subtle)]">
                          <div className="h-full bg-[var(--sel-bg)]/40" style={{ width: '0%' }} />
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              </SectionRow>
            </div>
          )}

          {/* SCREENSHOTS */}
          {activeTab === 'screenshots' && (
            <div>
              <SectionRow
                title="Default Screenshot Mode"
                description="Capture geometry used when triggering the screenshot button or hotkey"
              >
                <div
                  role="radiogroup"
                  aria-label="Default Screenshot Mode"
                  onKeyDown={(e) =>
                    handleRadioGroupKeyDown(
                      e,
                      ['region', 'primary', 'desktop'] as const,
                      config.screenshot?.default_mode || 'region',
                      (mode) =>
                        setConfig({
                          ...config,
                          screenshot: {
                            default_mode: mode,
                            format: config.screenshot?.format || 'png',
                            copy_to_clipboard: config.screenshot?.copy_to_clipboard ?? true,
                            save_directory: config.screenshot?.save_directory,
                          },
                        })
                    )
                  }
                  className="grid grid-cols-3 max-[900px]:grid-cols-2 gap-3"
                >
                  {[
                    { id: 'region' as ScreenshotModeConfig, label: 'Interactive Region', desc: 'Drag to select screen area' },
                    { id: 'primary' as ScreenshotModeConfig, label: 'Primary Display', desc: 'Full native screen resolution' },
                    { id: 'desktop' as ScreenshotModeConfig, label: 'Entire Desktop', desc: 'All connected monitors' },
                  ].map((mode) => {
                    const selected = (config.screenshot?.default_mode || 'region') === mode.id;
                    return (
                      <button
                        key={mode.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        onClick={() =>
                          setConfig({
                            ...config,
                            screenshot: {
                              default_mode: mode.id,
                              format: config.screenshot?.format || 'png',
                              copy_to_clipboard: config.screenshot?.copy_to_clipboard ?? true,
                              save_directory: config.screenshot?.save_directory,
                            },
                          })
                        }
                        className={`p-3.5 rounded-[12px] border text-left transition-colors ${selected
                            ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                            : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-primary)] hover:border-[var(--border-hover)]'
                          }`}
                      >
                        <div className="text-[13px] font-semibold">{mode.label}</div>
                        <div
                          className={`text-[11px] mt-1 ${selected ? 'text-[var(--sel-sub)]' : 'text-[var(--text-secondary)]'
                            }`}
                        >
                          {mode.desc}
                        </div>
                      </button>
                    );
                  })}
                </div>
              </SectionRow>

              <SectionRow
                title="Image Export & Clipboard"
                description="Quality and instant sharing settings for captures"
              >
                <div className="space-y-3">
                  <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                    <div>
                      <div className="text-[13px] font-medium text-[var(--text-primary)]">
                        Export Image Format
                      </div>
                      <div className="text-[11px] text-[var(--text-secondary)]">
                        Lossless 32-bit RGBA PNG container (RFC 2083)
                      </div>
                    </div>
                    <span className="px-2.5 py-1 text-[12px] font-mono rounded-[10px] bg-[var(--bg-input)] text-[var(--text-primary)] border border-[var(--border-subtle)]">
                      PNG (Lossless)
                    </span>
                  </div>

                  <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                    <div>
                      <div className="text-[13px] font-medium text-[var(--text-primary)]">
                        Auto-Copy to Windows Clipboard
                      </div>
                      <div className="text-[11px] text-[var(--text-secondary)]">
                        Immediately allows Ctrl+V pasting into Slack, Teams, Discord, Paint
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={config.screenshot?.copy_to_clipboard ?? true}
                      onClick={() =>
                        setConfig({
                          ...config,
                          screenshot: {
                            default_mode: config.screenshot?.default_mode || 'region',
                            format: config.screenshot?.format || 'png',
                            copy_to_clipboard: !(config.screenshot?.copy_to_clipboard ?? true),
                            save_directory: config.screenshot?.save_directory,
                          },
                        })
                      }
                      className={`relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors ${(config.screenshot?.copy_to_clipboard ?? true)
                          ? 'bg-[var(--sel-bg)]'
                          : 'bg-neutral-400'
                        }`}
                    >
                      <span
                        className={`pointer-events-none inline-block h-5 w-5 transform rounded-full shadow transition ${(config.screenshot?.copy_to_clipboard ?? true)
                            ? 'translate-x-5 bg-[var(--sel-fg)]'
                            : 'translate-x-0 bg-white'
                          }`}
                      />
                    </button>
                  </div>

                  <div className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                    <div className="min-w-0">
                      <div className="text-[13px] font-medium text-[var(--text-primary)]">
                        Dedicated Screenshots Directory
                      </div>
                      <div className="text-[11px] text-[var(--text-secondary)] font-mono truncate">
                        {config.output_directory}\Screenshots
                      </div>
                    </div>
                    <span className="text-[11px] text-[var(--text-secondary)] bg-[var(--bg-input)] px-2.5 py-1 rounded-[10px] border border-[var(--border-subtle)] shrink-0">
                      Auto-Nested
                    </span>
                  </div>
                </div>
              </SectionRow>
            </div>
          )}

          {/* HARDWARE & ENCODER */}
          {activeTab === 'encoder' && (
            <div>
              <SectionRow
                title="Hardware Acceleration Mode"
                description="Controls Media Foundation hardware transform activation (MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS)"
              >
                <div
                  role="radiogroup"
                  aria-label="Hardware Acceleration Mode"
                  onKeyDown={(e) =>
                    handleRadioGroupKeyDown(
                      e,
                      ['auto', 'hardware', 'software'] as const,
                      config.video.encoder_mode,
                      (mode) =>
                        setConfig({
                          ...config,
                          video: { ...config.video, encoder_mode: mode },
                        })
                    )
                  }
                  className="grid grid-cols-3 max-[900px]:grid-cols-2 gap-3"
                >
                  {[
                    { id: 'auto' as EncoderMode, name: 'Automatic (Recommended)', desc: 'Hardware transforms with graceful software fallback' },
                    { id: 'hardware' as EncoderMode, name: 'Hardware Only', desc: 'Enforces GPU MFT acceleration (NVENC, QSV, AMF)' },
                    { id: 'software' as EncoderMode, name: 'Software Only', desc: 'Forces Microsoft Software H.264 Encoder MFT' },
                  ].map((mode) => {
                    const selected = config.video.encoder_mode === mode.id;
                    return (
                      <button
                        key={mode.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        onClick={() =>
                          setConfig({
                            ...config,
                            video: { ...config.video, encoder_mode: mode.id },
                          })
                        }
                        className={`p-3.5 rounded-[12px] border text-left transition-colors ${selected
                            ? 'bg-[var(--sel-bg)] border-[var(--sel-bg)] text-[var(--sel-fg)]'
                            : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-primary)] hover:border-[var(--border-hover)]'
                          }`}
                      >
                        <div className="text-[13px] font-semibold">{mode.name}</div>
                        <div
                          className={`text-[11px] mt-1 ${selected ? 'text-[var(--sel-sub)]' : 'text-[var(--text-secondary)]'
                            }`}
                        >
                          {mode.desc}
                        </div>
                      </button>
                    );
                  })}
                </div>
              </SectionRow>

              <SectionRow
                title="Detected Media Foundation Transforms (MFT)"
                description="Available H.264 encoders enumerated on this Windows machine"
              >
                {encoders.length > 0 ? (
                  <div className="space-y-2.5">
                    {encoders.map((enc, i) => (
                      <div
                        key={i}
                        className="flex items-center justify-between p-3 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[12px]"
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          <Cpu className="w-4 h-4 text-[var(--text-primary)] shrink-0" />
                          <div className="min-w-0">
                            <div className="font-medium text-[var(--text-primary)] truncate">{enc.name}</div>
                            <div className="font-mono text-[11px] text-[var(--text-muted)] truncate">
                              {enc.clsid}
                            </div>
                          </div>
                        </div>
                        <span
                          className={`px-2.5 py-1 rounded-[10px] text-[11px] font-semibold shrink-0 ${enc.is_hardware
                              ? 'bg-[#3ddc97]/10 text-[var(--text-primary)] border border-[#3ddc97]/30'
                              : 'bg-[var(--bg-input)] text-[var(--text-secondary)] border border-[var(--border-subtle)]'
                            }`}
                        >
                          {enc.is_hardware ? 'Hardware GPU' : 'Software CPU'}
                        </span>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="text-[12px] text-[var(--text-muted)] italic">
                    Enumerating platform transforms...
                  </div>
                )}
              </SectionRow>
            </div>
          )}

          {/* STORAGE */}
          {activeTab === 'storage' && (
            <div>
              <SectionRow
                title="Recordings Directory"
                description="Location where finished MP4 video files are written and cataloged"
              >
                <div className="space-y-3">
                  <div className="flex items-center gap-2.5">
                    <div className="flex-1 h-9 flex items-center bg-[var(--bg-surface)] border border-[var(--border-subtle)] rounded-[10px] px-3 text-[12px] font-mono text-[var(--text-primary)] truncate">
                      {config.output_directory}
                    </div>
                    <button
                      type="button"
                      onClick={handleBrowseFolder}
                      disabled={isBrowsingFolder}
                      className="h-9 px-3.5 rounded-[10px] bg-[var(--bg-surface)] border border-[var(--border-subtle)] hover:border-[var(--border-hover)] text-[var(--text-primary)] text-[13px] font-medium flex items-center gap-2 shrink-0"
                    >
                      <Folder className="w-4 h-4 text-[#f5b73b]" />
                      {isBrowsingFolder ? 'Selecting...' : 'Browse...'}
                    </button>
                  </div>

                  {storageStatus.writable ? (
                    <div className="flex items-center gap-1.5 text-[12px] text-[var(--text-primary)]">
                      <Check className="w-4 h-4" />
                      <span>Directory is verified writeable and accessible</span>
                    </div>
                  ) : (
                    <div className="flex items-center gap-1.5 text-[12px] text-rose-400">
                      <AlertTriangle className="w-4 h-4" />
                      <span>{storageStatus.message || 'Directory write access error'}</span>
                    </div>
                  )}

                  <p className="text-[12px] text-[var(--text-muted)]">
                    Note: Active recordings will continue writing to their starting directory. Changing the output directory will take effect on the next recording session.
                  </p>
                </div>
              </SectionRow>
            </div>
          )}

          {/* SHORTCUTS */}
          {activeTab === 'hotkeys' && (
            <div>
              <SectionRow
                title="Global Keyboard Shortcuts"
                description="System-wide hotkeys registered with Windows RegisterHotKey API"
              >
                <div className="space-y-3">
                  {hotkeyConflict && (
                    <div className="flex items-center gap-2 px-3 py-2 bg-rose-500/10 border border-rose-500/30 rounded-[10px] text-rose-400 text-[12px]">
                      <AlertTriangle className="w-4 h-4 shrink-0" />
                      <span>{hotkeyConflict}</span>
                    </div>
                  )}

                  {[
                    {
                      label: 'Start / Stop Recording',
                      desc: 'Toggle screen recording capture',
                      val: config.hotkeys.record_toggle,
                      key: 'record_toggle' as const,
                    },
                    {
                      label: 'Pause / Resume Recording',
                      desc: 'Temporarily suspend frame and audio writing',
                      val: config.hotkeys.pause_resume,
                      key: 'pause_resume' as const,
                    },
                    {
                      label: 'Screenshot Capture Shortcut',
                      desc: 'Global hotkey to capture and export screenshot',
                      val: config.hotkeys.action_trigger,
                      key: 'action_trigger' as const,
                    },
                  ].map((item) => (
                    <div
                      key={item.key}
                      className="flex items-center justify-between p-3.5 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                    >
                      <div>
                        <div className="text-[13px] font-medium text-[var(--text-primary)]">{item.label}</div>
                        <div className="text-[11px] text-[var(--text-secondary)]">{item.desc}</div>
                      </div>
                      <input
                        type="text"
                        value={item.val}
                        onChange={(e) =>
                          setConfig({
                            ...config,
                            hotkeys: { ...config.hotkeys, [item.key]: e.target.value },
                          })
                        }
                        className="w-36 h-9 bg-[var(--bg-input)] border border-[var(--border-subtle)] rounded-[10px] px-2.5 text-[12px] text-center font-mono text-[var(--text-primary)] uppercase"
                      />
                    </div>
                  ))}

                  <div className="flex justify-end pt-1">
                    <button
                      type="button"
                      onClick={() =>
                        setConfig({
                          ...config,
                          hotkeys: {
                            record_toggle: 'Alt+S',
                            pause_resume: 'Alt+Q',
                            action_trigger: 'Alt+D',
                          },
                        })
                      }
                      className="text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5"
                    >
                      <RotateCcw className="w-3.5 h-3.5" />
                      Reset Shortcuts to Default
                    </button>
                  </div>
                </div>
              </SectionRow>
            </div>
          )}

          {/* GENERAL */}
          {activeTab === 'general' && (
            <div>
              <SectionRow
                title="About OpenScreenRec"
                description="Version and media capture architecture details"
              >
                <div className="p-4 rounded-[12px] bg-[var(--bg-surface)] border border-[var(--border-subtle)] space-y-1.5 text-[12px] text-[var(--text-secondary)]">
                  <p>
                    <span className="text-[var(--text-primary)] font-medium">Version:</span> {resolvedAppVersion}
                  </p>
                  <p>
                    <span className="text-[var(--text-primary)] font-medium">Capture Engine:</span> Windows Graphics Capture (WGC) + Direct3D 11
                  </p>
                  <p>
                    <span className="text-[var(--text-primary)] font-medium">Media Pipeline:</span> Media Foundation H.264 Video + AAC-LC Audio
                  </p>
                  <p>
                    <span className="text-[var(--text-primary)] font-medium">Audio Architecture:</span> WASAPI Event-Driven Low-Latency Capture
                  </p>
                  <p>
                    <span className="text-[var(--text-primary)] font-medium">Security:</span> Loopback-confined with Origin & Token Verification
                  </p>
                </div>
              </SectionRow>

              <SectionRow
                title="Restore Factory Settings"
                description="Reset video, audio, shortcuts, and encoder configuration to original defaults"
              >
                <button
                  type="button"
                  onClick={handleRestoreDefaults}
                  className="h-9 px-3.5 rounded-[10px] bg-rose-500/10 hover:bg-rose-500/20 text-rose-400 border border-rose-500/30 text-[13px] font-medium flex items-center gap-1.5"
                >
                  <RotateCcw className="w-4 h-4" />
                  Reset Defaults
                </button>
              </SectionRow>
            </div>
          )}
        </main>

        {/* Fixed Footer */}
        <footer
          className={`h-[68px] shrink-0 border-t px-12 max-[900px]:px-6 flex items-center justify-between gap-4 ${
            isDark ? 'bg-[#111111] border-[#262626]' : 'bg-neutral-50 border-neutral-200'
          }`}
        >
          <button
            type="button"
            onClick={handleRestoreDefaults}
            className={`h-9 px-3 rounded-[10px] text-[13px] font-medium flex items-center gap-2 transition-colors ${
              isDark
                ? 'text-neutral-400 hover:text-white hover:bg-[#1c1c1c]'
                : 'text-neutral-600 hover:text-neutral-950 hover:bg-neutral-200/70'
            }`}
          >
            <RotateCcw className="w-4 h-4" strokeWidth={1.75} />
            <span>Restore defaults</span>
          </button>

          <div className="flex items-center gap-3">
            {savedToastVisible && (
              <span
                role="status"
                className={`flex items-center gap-1.5 text-[12px] font-medium mr-1 ${
                  isDark ? 'text-neutral-100' : 'text-neutral-950'
                }`}
              >
                <Check className="w-3.5 h-3.5" />
                Settings saved
              </span>
            )}

            {isDirty && (
              <span
                className={`flex items-center gap-2 text-[12px] font-medium mr-1 ${
                  isDark ? 'text-neutral-200' : 'text-neutral-900'
                }`}
              >
                <span className="w-2 h-2 rounded-full bg-amber-500" />
                {dirtyCount} unsaved {dirtyCount === 1 ? 'change' : 'changes'}
              </span>
            )}

            <button
              type="button"
              onClick={() => {
                setConfig(savedSnapshot);
                stopLivePreview(true);
                onClose();
              }}
              className={`h-9 px-4 rounded-[10px] border bg-transparent text-[13px] font-medium transition-colors ${
                isDark
                  ? 'border-[#262626] hover:border-neutral-500 hover:bg-[#1c1c1c] text-neutral-100'
                  : 'border-neutral-300 hover:border-neutral-400 hover:bg-neutral-100 text-neutral-950'
              }`}
            >
              Cancel
            </button>

            <button
              type="button"
              disabled={!isDirty}
              onClick={handleSaveClick}
              className={`h-9 px-4 rounded-[10px] text-[13px] font-semibold flex items-center gap-1.5 transition-colors disabled:opacity-45 disabled:cursor-not-allowed ${
                isDark
                  ? 'bg-white hover:bg-neutral-200 text-neutral-950'
                  : 'bg-neutral-950 hover:bg-neutral-800 text-white'
              }`}
            >
              <Check className="w-4 h-4" strokeWidth={2} />
              <span>Save settings</span>
            </button>
          </div>
        </footer>
      </div>

      {/* Unsaved Changes Confirm */}
      {showUnsavedConfirm && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label="Unsaved changes"
          className="fixed inset-0 z-50 bg-black/60 flex items-center justify-center p-4"
        >
          <div
            className={`w-full max-w-sm rounded-[12px] border p-5 shadow-2xl space-y-4 ${
              isDark ? 'bg-[#111111] border-[#262626]' : 'bg-white border-neutral-200'
            }`}
          >
            <div>
              <h3
                className={`text-[15px] font-semibold ${
                  isDark ? 'text-neutral-100' : 'text-neutral-950'
                }`}
              >
                Unsaved changes
              </h3>
              <p className={`text-[13px] mt-1 ${isDark ? 'text-neutral-400' : 'text-neutral-600'}`}>
                You have {dirtyCount} unsaved {dirtyCount === 1 ? 'change' : 'changes'}. Discard them and return to the recorder?
              </p>
            </div>
            <div className="flex items-center justify-end gap-2.5">
              <button
                type="button"
                onClick={() => setShowUnsavedConfirm(false)}
                className={`h-9 px-3.5 rounded-[10px] border text-[13px] font-medium ${
                  isDark
                    ? 'border-[#262626] text-neutral-100 hover:bg-[#1c1c1c]'
                    : 'border-neutral-300 text-neutral-950 hover:bg-neutral-100'
                }`}
              >
                Keep editing
              </button>
              <button
                type="button"
                onClick={() => {
                  setConfig(savedSnapshot);
                  setShowUnsavedConfirm(false);
                  stopLivePreview(true);
                  onClose();
                }}
                className={`h-9 px-3.5 rounded-[10px] text-[13px] font-semibold ${
                  isDark
                    ? 'bg-white hover:bg-neutral-200 text-neutral-950'
                    : 'bg-neutral-950 hover:bg-neutral-800 text-white'
                }`}
              >
                Discard
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
    </ThemeContext.Provider>
  );
};

export default SettingsPage;
