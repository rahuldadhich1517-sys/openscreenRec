import React, { useState, useEffect } from 'react';
import {
  X,
  Volume2,
  Video,
  Keyboard,
  Mic,
  MicOff,
  AlertTriangle,
  HardDrive,
  Cpu,
  Settings as SettingsIcon,
  RotateCcw,
  Check,
  Folder,
  MousePointer,
  Camera,
  Webcam,
  RefreshCw,
  FlipHorizontal,
  Play,
  Square,
} from 'lucide-react';
import {
  AppConfig,
  AudioDeviceInfo,
  CameraCoordinatorStatus,
  EncoderInfo,
  QualityPreset,
  ResolutionPreset,
  EncoderMode,
  ScreenshotModeConfig,
  RecordingState,
  WebcamConfig,
  WebcamDeviceInfo,
  WebcamPosition,
  WebcamShape,
  WebcamSize,
} from '../types';

export type SettingsTab = 'general' | 'video' | 'webcam' | 'audio' | 'encoder' | 'storage' | 'hotkeys' | 'screenshots';

const DEFAULT_WEBCAM: WebcamConfig = {
  enabled: false,
  device_id: undefined,
  position: 'bottom-right',
  size: 'medium',
  shape: 'circle',
  mirror: true,
};

interface SettingsModalProps {
  isOpen: boolean;
  onClose: () => void;
  config: AppConfig;
  onSave: (config: AppConfig) => void;
  mics?: AudioDeviceInfo[];
  playbacks?: AudioDeviceInfo[];
  initialTab?: SettingsTab;
  externalCameraStatus?: CameraCoordinatorStatus | null;
  recordingState?: RecordingState;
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

export const SettingsModal: React.FC<SettingsModalProps> = ({
  isOpen,
  onClose,
  config: initialConfig,
  onSave,
  mics: propsMics,
  playbacks: propsPlaybacks,
  initialTab = 'video',
  externalCameraStatus = null,
  recordingState: propRecordingState = 'Idle',
}) => {
  const [config, setConfig] = useState<AppConfig>({
    ...initialConfig,
    webcam: initialConfig.webcam ?? DEFAULT_WEBCAM,
  });
  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab);
  const [encoders, setEncoders] = useState<EncoderInfo[]>([]);
  const [storageStatus, setStorageStatus] = useState<{ writable: boolean; message?: string }>({ writable: true });
  const [isBrowsingFolder, setIsBrowsingFolder] = useState(false);
  const [hotkeyConflict, setHotkeyConflict] = useState<string | null>(null);

  // Webcam state
  const [webcams, setWebcams] = useState<WebcamDeviceInfo[]>([]);
  const [webcamListLoading, setWebcamListLoading] = useState(false);
  const [selectedWebcamMissing, setSelectedWebcamMissing] = useState(false);
  const [cameraStatus, setCameraStatus] = useState<CameraCoordinatorStatus | null>(externalCameraStatus);
  const [recordingState, setRecordingState] = useState<RecordingState>(propRecordingState);
  const [webcamFeedback, setWebcamFeedback] = useState<string | null>(null);
  const [allowSaveUnavailableCam, setAllowSaveUnavailableCam] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const previewObjectUrlRef = React.useRef<string | null>(null);

  const initialData = (typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__ : null);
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
    setConfig({
      ...initialConfig,
      webcam: initialConfig.webcam ?? DEFAULT_WEBCAM,
    });
  }, [initialConfig]);

  useEffect(() => {
    setActiveTab(initialTab);
  }, [initialTab]);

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

  const getAuthToken = (): string | undefined => {
    const d = (typeof window !== 'undefined' ? (window as any).__INITIAL_DATA__ : null);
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
      .catch(() => {});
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

  // Stop any live preview safely when Settings closes or unmounts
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

  // Poll preview PNG frames strictly while PreviewStarting/PreviewActive on Webcam tab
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
        const q = token ? `?token=${encodeURIComponent(token)}&t=${Date.now()}` : `?t=${Date.now()}`;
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

  // Fetch detected encoders on mount
  useEffect(() => {
    fetch('/api/encoders')
      .then((res) => res.json())
      .then((data) => {
        if (data && Array.isArray(data.encoders)) {
          setEncoders(data.encoders);
        }
      })
      .catch(() => {});
  }, []);

  // Validate hotkey conflicts whenever hotkey config changes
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

  // Simulated live activity levels for the audio VU meters
  const [micActivity, setMicActivity] = useState<number>(0.2);
  const [sysActivity, setSysActivity] = useState<number>(0.35);

  useEffect(() => {
    if (!isOpen) return;
    const interval = setInterval(() => {
      if (config.audio.record_microphone && !config.audio.microphone_muted) {
        setMicActivity(0.1 + Math.random() * 0.5 * config.audio.microphone_gain);
      } else {
        setMicActivity(0);
      }
      if (config.audio.record_system_audio && !config.audio.system_audio_muted) {
        setSysActivity(0.15 + Math.random() * 0.55 * config.audio.system_audio_gain);
      } else {
        setSysActivity(0);
      }
    }, 120);
    return () => clearInterval(interval);
  }, [isOpen, config.audio]);

  if (!isOpen) return null;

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
          setConfig(data.config);
          onSave(data.config);
        }
      } catch (e) {
        // Fallback default
        const def: AppConfig = {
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
        };
        setConfig(def);
        onSave(def);
      }
    }
  };

  const isSavedMicMissing = Boolean(
    config.audio.microphone_device_id &&
      !mics.some((m) => m.id === config.audio.microphone_device_id)
  );

  const isSavedPlaybackMissing = Boolean(
    config.audio.playback_device_id &&
      !playbacks.some((p) => p.id === config.audio.playback_device_id)
  );

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 backdrop-blur-sm p-4">
      <div className="bg-zinc-900 border border-zinc-800 rounded-2xl w-full max-w-3xl overflow-hidden shadow-2xl flex flex-col max-h-[90vh]">
        {/* Modal Header */}
        <div className="flex items-center justify-between px-6 py-4 border-b border-zinc-800 bg-zinc-950/40">
          <div className="flex items-center gap-3">
            <div className="p-2 bg-cyan-500/10 text-cyan-400 rounded-xl">
              <SettingsIcon className="w-5 h-5" />
            </div>
            <div>
              <h2 className="font-semibold text-white tracking-wide text-base">OpenScreenRec Settings</h2>
              <span className="text-xs text-zinc-400">Configure recording profiles, video encoding & devices</span>
            </div>
          </div>
          <button
            onClick={onClose}
            className="text-zinc-400 hover:text-white p-2 rounded-lg hover:bg-zinc-800/80 transition-colors"
          >
            <X className="w-5 h-5" />
          </button>
        </div>

        {/* Tab Navigation */}
        <div className="flex px-6 pt-2 border-b border-zinc-800 gap-2 bg-zinc-950/20 overflow-x-auto">
          <button
            onClick={() => setActiveTab('video')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'video'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <Video className="w-4 h-4" />
            Video Recording
          </button>
          <button
            onClick={() => setActiveTab('webcam')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'webcam'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <Webcam className="w-4 h-4" />
            Webcam
          </button>
          <button
            onClick={() => setActiveTab('audio')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'audio'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <Volume2 className="w-4 h-4" />
            Audio Devices
          </button>
          <button
            onClick={() => setActiveTab('encoder')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'encoder'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <Cpu className="w-4 h-4" />
            Hardware & Encoder
          </button>
          <button
            onClick={() => setActiveTab('screenshots')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'screenshots'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <Camera className="w-4 h-4" />
            Screenshots
          </button>
          <button
            onClick={() => setActiveTab('storage')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'storage'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <HardDrive className="w-4 h-4" />
            Storage & Output
          </button>
          <button
            onClick={() => setActiveTab('hotkeys')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'hotkeys'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <Keyboard className="w-4 h-4" />
            Shortcuts
          </button>
          <button
            onClick={() => setActiveTab('general')}
            className={`px-3 py-2.5 text-xs font-medium border-b-2 transition-colors flex items-center gap-2 whitespace-nowrap ${
              activeTab === 'general'
                ? 'border-cyan-400 text-cyan-400 bg-cyan-500/5'
                : 'border-transparent text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <SettingsIcon className="w-4 h-4" />
            General
          </button>
        </div>

        {/* Tab Content */}
        <div className="p-6 space-y-6 overflow-y-auto text-sm text-zinc-300 flex-1">
          {/* VIDEO TAB */}
          {activeTab === 'video' && (
            <div className="space-y-6">
              {/* Framerate Selection */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                <div>
                  <span className="font-semibold text-white block text-sm">Recording Framerate</span>
                  <span className="text-xs text-zinc-500">
                    Controls Media Foundation capture pacing and presentation timestamps
                  </span>
                </div>
                <div className="grid grid-cols-4 gap-3">
                  {[15, 24, 30, 60].map((fps) => (
                    <button
                      key={fps}
                      type="button"
                      onClick={() => setConfig({ ...config, video: { ...config.video, framerate: fps } })}
                      className={`py-2.5 px-3 rounded-lg border text-center font-medium transition-all ${
                        config.video.framerate === fps
                          ? 'border-cyan-500 bg-cyan-500/10 text-cyan-400 shadow-sm shadow-cyan-950'
                          : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
                      }`}
                    >
                      <div className="text-base font-bold">{fps} FPS</div>
                      <div className="text-[10px] text-zinc-500">
                        {fps === 15 ? 'Low bandwidth' : fps === 24 ? 'Cinematic' : fps === 30 ? 'Standard' : 'Ultra Smooth'}
                      </div>
                    </button>
                  ))}
                </div>
              </div>

              {/* Resolution Profile */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                <div>
                  <span className="font-semibold text-white block text-sm">Resolution Profile</span>
                  <span className="text-xs text-zinc-500">
                    Downscales capture frames via hardware video processor while preserving aspect ratio
                  </span>
                </div>
                <div className="grid grid-cols-3 gap-3">
                  {[
                    { id: 'original', name: 'Original (1:1)', desc: 'Native monitor resolution' },
                    { id: 'p1080', name: '1080p FHD', desc: 'Max 1920×1080 scaled' },
                    { id: 'p720', name: '720p HD', desc: 'Max 1280×720 scaled' },
                  ].map((res) => (
                    <button
                      key={res.id}
                      type="button"
                      onClick={() =>
                        setConfig({
                          ...config,
                          video: { ...config.video, resolution_preset: res.id as ResolutionPreset },
                        })
                      }
                      className={`p-3 rounded-lg border text-left transition-all ${
                        config.video.resolution_preset === res.id
                          ? 'border-cyan-500 bg-cyan-500/10 text-cyan-400'
                          : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
                      }`}
                    >
                      <div className="font-semibold text-white text-xs">{res.name}</div>
                      <div className="text-[11px] text-zinc-500 mt-0.5">{res.desc}</div>
                    </button>
                  ))}
                </div>
              </div>

              {/* Quality & Bitrate Presets */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                <div className="flex items-center justify-between">
                  <div>
                    <span className="font-semibold text-white block text-sm">Quality & Target Bitrate</span>
                    <span className="text-xs text-zinc-500">
                      Controls H.264 encoder average bitrate (MF_MT_AVG_BITRATE)
                    </span>
                  </div>
                </div>
                <div className="grid grid-cols-4 gap-3">
                  {[
                    { id: 'low', name: 'Low', rate: '~2.5 Mbps' },
                    { id: 'balanced', name: 'Balanced', rate: '~6.0 Mbps' },
                    { id: 'high', name: 'High', rate: '~12.0 Mbps' },
                    { id: 'custom', name: 'Custom', rate: 'Manual kbps' },
                  ].map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() =>
                        setConfig({
                          ...config,
                          video: { ...config.video, quality_preset: p.id as QualityPreset },
                        })
                      }
                      className={`py-2 px-3 rounded-lg border text-center transition-all ${
                        config.video.quality_preset === p.id
                          ? 'border-cyan-500 bg-cyan-500/10 text-cyan-400'
                          : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
                      }`}
                    >
                      <div className="font-semibold text-white text-xs">{p.name}</div>
                      <div className="text-[10px] text-zinc-500">{p.rate}</div>
                    </button>
                  ))}
                </div>

                {config.video.quality_preset === 'custom' && (
                  <div className="pt-2 flex items-center gap-3">
                    <label className="text-xs text-zinc-400">Custom Target Bitrate:</label>
                    <input
                      type="number"
                      min="500"
                      max="50000"
                      step="500"
                      value={config.video.custom_bitrate_kbps || 6000}
                      onChange={(e) =>
                        setConfig({
                          ...config,
                          video: {
                            ...config.video,
                            custom_bitrate_kbps: parseInt(e.target.value) || 6000,
                          },
                        })
                      }
                      className="w-32 bg-zinc-900 border border-zinc-700 rounded px-2.5 py-1 text-xs text-white"
                    />
                    <span className="text-xs text-zinc-500">kbps (0.5 – 50 Mbps)</span>
                  </div>
                )}
              </div>

              {/* Cursor Capture Toggle */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 flex items-center justify-between">
                <div className="flex items-center gap-3">
                  <div className="p-2 bg-zinc-800 text-zinc-400 rounded-lg">
                    <MousePointer className="w-4 h-4" />
                  </div>
                  <div>
                    <span className="font-semibold text-white block text-sm">Capture Mouse Cursor</span>
                    <span className="text-xs text-zinc-500">
                      Include mouse pointer in recorded screen video
                    </span>
                  </div>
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
                  className="rounded w-4 h-4 bg-zinc-800 border-zinc-700 text-cyan-500 focus:ring-0"
                />
              </div>
            </div>
          )}

          {/* WEBCAM TAB */}
          {activeTab === 'webcam' && (() => {
            const webcamCfg = config.webcam ?? DEFAULT_WEBCAM;
            const updateWebcam = (patch: Partial<WebcamConfig>) => {
              const nextCam = { ...webcamCfg, ...patch };
              setConfig({ ...config, webcam: nextCam });
            };
            const isPreviewRunning =
              cameraStatus?.state === 'PreviewStarting' || cameraStatus?.state === 'PreviewActive';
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
              webcamCfg.device_id &&
                (!chosenDevice || !chosenDevice.is_available)
            );
            const activeAspect =
              cameraStatus && cameraStatus.width > 0 && cameraStatus.height > 0
                ? `${cameraStatus.width} / ${cameraStatus.height}`
                : '4 / 3';

            return (
              <div className="space-y-5">
                {/* Enable Webcam Master Toggle */}
                <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 flex items-center justify-between">
                  <div className="flex items-center gap-3">
                    <div
                      className={`p-2 rounded-lg ${
                        webcamCfg.enabled
                          ? 'bg-cyan-500/15 text-cyan-400'
                          : 'bg-zinc-800 text-zinc-500'
                      }`}
                    >
                      <Webcam className="w-4 h-4" />
                    </div>
                    <div>
                      <span className="font-semibold text-white block text-sm">
                        Enable Webcam PiP Overlay
                      </span>
                      <span className="text-xs text-zinc-500">
                        Composite webcam feed onto recorded video on GPU (optional; disabled by default)
                      </span>
                    </div>
                  </div>
                  <div className="flex items-center gap-3">
                    <span
                      className={`px-2 py-0.5 rounded text-[11px] font-medium border ${
                        cameraStatus?.state === 'RecordingActive' || cameraStatus?.state === 'PreviewActive'
                          ? 'bg-emerald-500/10 text-emerald-400 border-emerald-500/30'
                          : cameraStatus?.state === 'DeviceUnavailable' ||
                            cameraStatus?.state === 'PermissionDenied' ||
                            cameraStatus?.state === 'Failed'
                          ? 'bg-amber-500/10 text-amber-400 border-amber-500/30'
                          : 'bg-zinc-800 text-zinc-400 border-zinc-700'
                      }`}
                    >
                      {cameraStatus?.state || 'Idle'}
                    </span>
                    <button
                      type="button"
                      disabled={isRecordingOwnsCam}
                      onClick={() => {
                        const nextEnabled = !webcamCfg.enabled;
                        updateWebcam({ enabled: nextEnabled });
                        if (!nextEnabled) {
                          stopLivePreview(false);
                        }
                      }}
                      className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ${
                        webcamCfg.enabled ? 'bg-cyan-500' : 'bg-zinc-700'
                      } ${isRecordingOwnsCam ? 'opacity-50 cursor-not-allowed' : ''}`}
                    >
                      <span
                        className={`pointer-events-none inline-block h-4 w-4 transform rounded-full bg-white shadow transition duration-200 ${
                          webcamCfg.enabled ? 'translate-x-4' : 'translate-x-0'
                        }`}
                      />
                    </button>
                  </div>
                </div>

                {isRecordingOwnsCam && (
                  <div className="flex items-center gap-2 px-3 py-2 bg-cyan-500/10 border border-cyan-500/30 rounded-lg text-cyan-300 text-xs">
                    <AlertTriangle className="w-4 h-4 shrink-0" />
                    <span>
                      Recording is active ({cameraStatus?.state || recordingState}). Settings preview is locked and position/size/shape changes apply to the next recording session.
                    </span>
                  </div>
                )}

                {webcams.length === 0 && !webcamListLoading && (
                  <div className="flex items-center gap-2 px-3 py-2 bg-amber-500/10 border border-amber-500/30 rounded-lg text-amber-400 text-xs">
                    <AlertTriangle className="w-4 h-4 shrink-0" />
                    <span>No webcam found. Connect a camera and click Refresh Devices.</span>
                  </div>
                )}

                {(selectedWebcamMissing || chosenUnavailable) && (
                  <div className="space-y-2 px-3 py-2.5 bg-amber-500/10 border border-amber-500/30 rounded-lg text-amber-300 text-xs">
                    <div className="flex items-center gap-2">
                      <AlertTriangle className="w-4 h-4 shrink-0" />
                      <span>
                        Selected camera is currently disconnected or unavailable in another application.
                      </span>
                    </div>
                    {webcamCfg.enabled && (
                      <label className="flex items-center gap-2 text-[11px] text-amber-200 pl-6 cursor-pointer">
                        <input
                          type="checkbox"
                          checked={allowSaveUnavailableCam}
                          onChange={(e) => setAllowSaveUnavailableCam(e.target.checked)}
                          className="rounded bg-zinc-900 border-amber-500/50 text-amber-400"
                        />
                        <span>Keep this unavailable camera preference anyway (recording will omit overlay until reconnected)</span>
                      </label>
                    )}
                  </div>
                )}

                {webcamFeedback && (
                  <div className="flex items-center justify-between gap-2 px-3 py-2 bg-rose-500/10 border border-rose-500/30 rounded-lg text-rose-300 text-xs">
                    <div className="flex items-center gap-2">
                      <AlertTriangle className="w-4 h-4 shrink-0" />
                      <span>{webcamFeedback}</span>
                    </div>
                    {cameraStatus?.reconnect_available && !isRecordingOwnsCam && (
                      <button
                        type="button"
                        onClick={() => startLivePreview()}
                        className="px-2 py-0.5 rounded bg-rose-500/20 hover:bg-rose-500/30 text-rose-200 font-medium"
                      >
                        Retry Reconnect
                      </button>
                    )}
                  </div>
                )}

                {/* Device Selector + Live Preview Card */}
                <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                  <div className="flex items-end gap-2">
                    <div className="flex-1">
                      <label className="text-xs font-medium text-zinc-300 block mb-1.5">
                        Camera Device
                      </label>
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
                        className="w-full bg-zinc-900 border border-zinc-700 rounded-lg px-3 py-1.5 text-xs text-white"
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
                    </div>
                    <button
                      type="button"
                      onClick={refreshWebcams}
                      disabled={webcamListLoading}
                      className="px-3 py-1.5 bg-zinc-800 hover:bg-zinc-700 text-zinc-200 rounded-lg text-xs font-medium flex items-center gap-1.5 border border-zinc-700"
                    >
                      <RefreshCw className={`w-3.5 h-3.5 ${webcamListLoading ? 'animate-spin' : ''}`} />
                      Refresh
                    </button>
                  </div>

                  {/* Camera-Only Live Preview Viewport */}
                  <div className="bg-zinc-900/90 border border-zinc-800 rounded-xl p-4 flex flex-col items-center gap-3">
                    <div className="w-full flex items-center justify-between text-xs">
                      <div>
                        <span className="font-semibold text-white">Camera-Only Live Preview</span>
                        <span className="block text-[11px] text-zinc-500">
                          {cameraStatus && cameraStatus.width > 0
                            ? `${cameraStatus.active_device_name || 'Camera'} • ${cameraStatus.width}x${cameraStatus.height} • ${cameraStatus.actual_fps.toFixed(1)} FPS`
                            : 'Starts only when you click Start Live Preview'}
                        </span>
                      </div>
                      {!isPreviewRunning ? (
                        <button
                          type="button"
                          disabled={!webcamCfg.enabled || isRecordingOwnsCam}
                          onClick={() => startLivePreview()}
                          className={`px-3 py-1.5 rounded-lg text-xs font-semibold flex items-center gap-1.5 transition-colors ${
                            !webcamCfg.enabled || isRecordingOwnsCam
                              ? 'bg-zinc-800 text-zinc-500 cursor-not-allowed'
                              : 'bg-cyan-500 hover:bg-cyan-400 text-zinc-950'
                          }`}
                        >
                          <Play className="w-3.5 h-3.5" />
                          Start Live Preview
                        </button>
                      ) : (
                        <button
                          type="button"
                          onClick={() => stopLivePreview(false)}
                          className="px-3 py-1.5 rounded-lg text-xs font-semibold bg-rose-500/20 hover:bg-rose-500/30 text-rose-300 border border-rose-500/40 flex items-center gap-1.5 transition-colors"
                        >
                          <Square className="w-3.5 h-3.5" />
                          Stop Preview
                        </button>
                      )}
                    </div>

                    <div className="w-full flex items-center justify-center py-2 bg-zinc-950/70 rounded-lg border border-zinc-800/80 min-h-[190px]">
                      {isPreviewRunning && previewUrl ? (
                        <div
                          className={`overflow-hidden border-2 border-white/80 shadow-xl bg-black ${
                            webcamCfg.shape === 'circle'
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
                            className={`w-full h-full object-cover ${
                              webcamCfg.mirror ? '-scale-x-100' : ''
                            }`}
                          />
                        </div>
                      ) : (
                        <div className="text-center px-4 py-6 text-xs text-zinc-500 space-y-1">
                          <Webcam className="w-8 h-8 mx-auto text-zinc-700" />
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
                    <span className="text-[11px] text-zinc-500 text-center">
                      Preview displays raw camera aspect ratio, shape mask ({webcamCfg.shape === 'circle' ? 'Circle crop' : 'Rounded Rectangle'}), and mirror orientation only. Desktop screen + scaled corner PiP are composited on D3D11 GPU during recording.
                    </span>
                  </div>
                </div>

                {/* Overlay Geometry & Mirror Controls */}
                <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                  {/* Corner Position */}
                  <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                    <span className="font-semibold text-white block text-xs">
                      Corner Position (Next Recording)
                    </span>
                    <div className="grid grid-cols-2 gap-2">
                      {(
                        [
                          { id: 'top-left', label: 'Top Left' },
                          { id: 'top-right', label: 'Top Right' },
                          { id: 'bottom-left', label: 'Bottom Left' },
                          { id: 'bottom-right', label: 'Bottom Right' },
                        ] as { id: WebcamPosition; label: string }[]
                      ).map((pos) => (
                        <button
                          key={pos.id}
                          type="button"
                          onClick={() => updateWebcam({ position: pos.id })}
                          className={`py-2 px-3 rounded-lg border text-xs font-medium transition-all ${
                            webcamCfg.position === pos.id
                              ? 'border-cyan-500 bg-cyan-500/10 text-cyan-300'
                              : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
                          }`}
                        >
                          {pos.label}
                        </button>
                      ))}
                    </div>
                  </div>

                  {/* Size, Shape & Mirroring */}
                  <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                    <div>
                      <span className="font-semibold text-white block text-xs mb-1.5">
                        Overlay Size
                      </span>
                      <div className="grid grid-cols-3 gap-2">
                        {(
                          [
                            { id: 'small', label: 'Small (18%)' },
                            { id: 'medium', label: 'Medium (24%)' },
                            { id: 'large', label: 'Large (32%)' },
                          ] as { id: WebcamSize; label: string }[]
                        ).map((sz) => (
                          <button
                            key={sz.id}
                            type="button"
                            onClick={() => updateWebcam({ size: sz.id })}
                            className={`py-1.5 px-2 rounded-lg border text-[11px] font-medium transition-all ${
                              webcamCfg.size === sz.id
                                ? 'border-cyan-500 bg-cyan-500/10 text-cyan-300'
                                : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700'
                            }`}
                          >
                            {sz.label}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div>
                      <span className="font-semibold text-white block text-xs mb-1.5">
                        Overlay Shape
                      </span>
                      <div className="grid grid-cols-2 gap-2">
                        {(
                          [
                            { id: 'circle', label: 'Circle' },
                            { id: 'rounded-rect', label: 'Rounded Rect' },
                          ] as { id: WebcamShape; label: string }[]
                        ).map((sh) => (
                          <button
                            key={sh.id}
                            type="button"
                            onClick={() => updateWebcam({ shape: sh.id })}
                            className={`py-1.5 px-2 rounded-lg border text-[11px] font-medium transition-all ${
                              webcamCfg.shape === sh.id
                                ? 'border-cyan-500 bg-cyan-500/10 text-cyan-300'
                                : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700'
                            }`}
                          >
                            {sh.label}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div className="flex items-center justify-between pt-1">
                      <div className="flex items-center gap-2 text-xs text-zinc-200">
                        <FlipHorizontal className="w-3.5 h-3.5 text-cyan-400" />
                        <span>Mirror Webcam Horizontally</span>
                      </div>
                      <input
                        type="checkbox"
                        checked={webcamCfg.mirror}
                        onChange={(e) => updateWebcam({ mirror: e.target.checked })}
                        className="rounded w-4 h-4 bg-zinc-800 border-zinc-700 text-cyan-500 focus:ring-0"
                      />
                    </div>
                  </div>
                </div>
              </div>
            );
          })()}

          {/* AUDIO TAB */}
          {activeTab === 'audio' && (
            <div className="space-y-6">
              {/* MICROPHONE SECTION */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-2.5">
                    <div
                      className={`p-2 rounded-lg ${
                        config.audio.record_microphone && !config.audio.microphone_muted
                          ? 'bg-emerald-500/10 text-emerald-400'
                          : 'bg-zinc-800 text-zinc-500'
                      }`}
                    >
                      {config.audio.microphone_muted ? <MicOff className="w-4 h-4" /> : <Mic className="w-4 h-4" />}
                    </div>
                    <div>
                      <span className="font-semibold text-white block text-sm">Microphone Voice</span>
                      <span className="text-xs text-zinc-500">Record voice from microphone endpoint</span>
                    </div>
                  </div>
                  <div className="flex items-center gap-3">
                    <button
                      onClick={() =>
                        setConfig({
                          ...config,
                          audio: { ...config.audio, microphone_muted: !config.audio.microphone_muted },
                        })
                      }
                      className={`px-2.5 py-1 text-xs rounded-lg border transition-colors ${
                        config.audio.microphone_muted
                          ? 'border-amber-500/40 bg-amber-500/10 text-amber-400'
                          : 'border-zinc-700 bg-zinc-800 text-zinc-300 hover:bg-zinc-700'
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
                      className="rounded w-4 h-4 bg-zinc-800 border-zinc-700 text-cyan-500 focus:ring-0"
                    />
                  </div>
                </div>

                {isSavedMicMissing && (
                  <div className="flex items-center gap-2 px-3 py-2 bg-amber-500/10 border border-amber-500/30 rounded-lg text-amber-400 text-xs">
                    <AlertTriangle className="w-4 h-4 shrink-0" />
                    <span>Previously selected microphone is disconnected. Using default device.</span>
                  </div>
                )}

                {config.audio.record_microphone && (
                  <div className="space-y-3 pt-2">
                    <div>
                      <label className="text-xs text-zinc-400 block mb-1">Input Endpoint Device</label>
                      <select
                        value={config.audio.microphone_device_id || ''}
                        onChange={(e) =>
                          setConfig({
                            ...config,
                            audio: {
                              ...config.audio,
                              microphone_device_id: e.target.value === '' ? undefined : e.target.value,
                            },
                          })
                        }
                        className="w-full bg-zinc-900 border border-zinc-700 rounded-lg px-3 py-1.5 text-xs text-white"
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
                      <div className="flex justify-between text-xs text-zinc-400 mb-1">
                        <span>Input Volume Gain</span>
                        <span className="font-mono">{Math.round(config.audio.microphone_gain * 100)}%</span>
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
                            audio: { ...config.audio, microphone_gain: parseFloat(e.target.value) },
                          })
                        }
                        className="w-full h-1.5 bg-zinc-800 rounded-lg appearance-none cursor-pointer accent-cyan-500"
                      />
                    </div>

                    <div>
                      <div className="flex justify-between text-[11px] text-zinc-500 mb-1">
                        <span>Signal Activity Meter</span>
                        <span className="font-mono">
                          {config.audio.microphone_muted ? 'MUTED' : `${Math.round(micActivity * 100)}%`}
                        </span>
                      </div>
                      <div className="h-1.5 bg-zinc-950 rounded-full overflow-hidden border border-zinc-800">
                        <div
                          className="h-full bg-emerald-500 transition-all duration-100"
                          style={{ width: `${Math.min(100, micActivity * 100)}%` }}
                        />
                      </div>
                    </div>
                  </div>
                )}
              </div>

              {/* SYSTEM AUDIO LOOPBACK */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-2.5">
                    <div
                      className={`p-2 rounded-lg ${
                        config.audio.record_system_audio && !config.audio.system_audio_muted
                          ? 'bg-blue-500/10 text-blue-400'
                          : 'bg-zinc-800 text-zinc-500'
                      }`}
                    >
                      <Volume2 className="w-4 h-4" />
                    </div>
                    <div>
                      <span className="font-semibold text-white block text-sm">System Audio Loopback</span>
                      <span className="text-xs text-zinc-500">Record speaker and application output</span>
                    </div>
                  </div>
                  <div className="flex items-center gap-3">
                    <button
                      onClick={() =>
                        setConfig({
                          ...config,
                          audio: { ...config.audio, system_audio_muted: !config.audio.system_audio_muted },
                        })
                      }
                      className={`px-2.5 py-1 text-xs rounded-lg border transition-colors ${
                        config.audio.system_audio_muted
                          ? 'border-amber-500/40 bg-amber-500/10 text-amber-400'
                          : 'border-zinc-700 bg-zinc-800 text-zinc-300 hover:bg-zinc-700'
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
                      className="rounded w-4 h-4 bg-zinc-800 border-zinc-700 text-cyan-500 focus:ring-0"
                    />
                  </div>
                </div>

                {isSavedPlaybackMissing && (
                  <div className="flex items-center gap-2 px-3 py-2 bg-amber-500/10 border border-amber-500/30 rounded-lg text-amber-400 text-xs">
                    <AlertTriangle className="w-4 h-4 shrink-0" />
                    <span>Previously selected playback device is disconnected. Using default output.</span>
                  </div>
                )}

                {config.audio.record_system_audio && (
                  <div className="space-y-3 pt-2">
                    <div>
                      <label className="text-xs text-zinc-400 block mb-1">Playback Device Source</label>
                      <select
                        value={config.audio.playback_device_id || ''}
                        onChange={(e) =>
                          setConfig({
                            ...config,
                            audio: {
                              ...config.audio,
                              playback_device_id: e.target.value === '' ? undefined : e.target.value,
                            },
                          })
                        }
                        className="w-full bg-zinc-900 border border-zinc-700 rounded-lg px-3 py-1.5 text-xs text-white"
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
                      <div className="flex justify-between text-xs text-zinc-400 mb-1">
                        <span>Loopback Volume Gain</span>
                        <span className="font-mono">{Math.round(config.audio.system_audio_gain * 100)}%</span>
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
                            audio: { ...config.audio, system_audio_gain: parseFloat(e.target.value) },
                          })
                        }
                        className="w-full h-1.5 bg-zinc-800 rounded-lg appearance-none cursor-pointer accent-cyan-500"
                      />
                    </div>

                    <div>
                      <div className="flex justify-between text-[11px] text-zinc-500 mb-1">
                        <span>Signal Activity Meter</span>
                        <span className="font-mono">
                          {config.audio.system_audio_muted ? 'MUTED' : `${Math.round(sysActivity * 100)}%`}
                        </span>
                      </div>
                      <div className="h-1.5 bg-zinc-950 rounded-full overflow-hidden border border-zinc-800">
                        <div
                          className="h-full bg-blue-500 transition-all duration-100"
                          style={{ width: `${Math.min(100, sysActivity * 100)}%` }}
                        />
                      </div>
                    </div>
                  </div>
                )}
              </div>
            </div>
          )}

          {/* HARDWARE & ENCODER TAB */}
          {activeTab === 'encoder' && (
            <div className="space-y-6">
              {/* Encoder Acceleration Mode */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                <div>
                  <span className="font-semibold text-white block text-sm">Hardware Acceleration Mode</span>
                  <span className="text-xs text-zinc-500">
                    Controls Media Foundation hardware transform activation (MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS)
                  </span>
                </div>
                <div className="grid grid-cols-3 gap-3">
                  {[
                    { id: 'auto', name: 'Automatic (Recommended)', desc: 'Hardware transforms with graceful software fallback' },
                    { id: 'hardware', name: 'Hardware Only', desc: 'Enforces GPU MFT acceleration (NVENC, QSV, AMF)' },
                    { id: 'software', name: 'Software Only', desc: 'Forces Microsoft Software H.264 Encoder MFT' },
                  ].map((mode) => (
                    <button
                      key={mode.id}
                      type="button"
                      onClick={() =>
                        setConfig({
                          ...config,
                          video: { ...config.video, encoder_mode: mode.id as EncoderMode },
                        })
                      }
                      className={`p-3 rounded-lg border text-left transition-all ${
                        config.video.encoder_mode === mode.id
                          ? 'border-cyan-500 bg-cyan-500/10 text-cyan-400'
                          : 'border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
                      }`}
                    >
                      <div className="font-semibold text-white text-xs">{mode.name}</div>
                      <div className="text-[11px] text-zinc-500 mt-1">{mode.desc}</div>
                    </button>
                  ))}
                </div>
              </div>

              {/* Enumerated Encoders */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                <span className="font-semibold text-white block text-sm">Detected Media Foundation Transforms (MFT)</span>
                {encoders.length > 0 ? (
                  <div className="space-y-2">
                    {encoders.map((enc, i) => (
                      <div
                        key={i}
                        className="flex items-center justify-between p-2.5 rounded-lg bg-zinc-900/70 border border-zinc-800 text-xs"
                      >
                        <div className="flex items-center gap-2">
                          <Cpu className="w-4 h-4 text-cyan-400" />
                          <div>
                            <span className="font-medium text-white">{enc.name}</span>
                            <span className="font-mono text-[10px] text-zinc-500 block">{enc.clsid}</span>
                          </div>
                        </div>
                        <div className="flex items-center gap-2">
                          <span
                            className={`px-2 py-0.5 rounded text-[10px] font-semibold ${
                              enc.is_hardware ? 'bg-emerald-500/10 text-emerald-400 border border-emerald-500/30' : 'bg-zinc-800 text-zinc-400'
                            }`}
                          >
                            {enc.is_hardware ? 'Hardware GPU' : 'Software CPU'}
                          </span>
                        </div>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="text-xs text-zinc-500 italic">Enumerating platform transforms...</div>
                )}
              </div>
            </div>
          )}

          {/* SCREENSHOTS TAB */}
          {activeTab === 'screenshots' && (
            <div className="space-y-6">
              {/* Default Screenshot Mode */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                <div>
                  <span className="font-semibold text-white block text-sm">Default Screenshot Mode</span>
                  <span className="text-xs text-zinc-500">
                    Capture geometry used when triggering the screenshot button or hotkey
                  </span>
                </div>

                <div className="grid grid-cols-3 gap-3">
                  {[
                    {
                      id: 'region' as ScreenshotModeConfig,
                      label: 'Interactive Region',
                      desc: 'Drag to select screen area',
                    },
                    {
                      id: 'primary' as ScreenshotModeConfig,
                      label: 'Primary Display',
                      desc: 'Full native screen resolution',
                    },
                    {
                      id: 'desktop' as ScreenshotModeConfig,
                      label: 'Entire Desktop',
                      desc: 'All connected monitors',
                    },
                  ].map((mode) => {
                    const isSelected = (config.screenshot?.default_mode || 'region') === mode.id;
                    return (
                      <button
                        key={mode.id}
                        type="button"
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
                        className={`p-3 rounded-lg border text-left transition-all ${
                          isSelected
                            ? 'bg-cyan-500/10 border-cyan-500/40 text-white'
                            : 'bg-zinc-900 border-zinc-800 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
                        }`}
                      >
                        <div className="flex items-center justify-between mb-1">
                          <span className="font-medium text-xs">{mode.label}</span>
                          {isSelected && <Check className="w-3.5 h-3.5 text-cyan-400" />}
                        </div>
                        <span className="text-[11px] text-zinc-500 block">{mode.desc}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Format & Clipboard Preferences */}
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                <div>
                  <span className="font-semibold text-white block text-sm">Image Export & Clipboard</span>
                  <span className="text-xs text-zinc-500">
                    Quality and instant sharing settings for captures
                  </span>
                </div>

                <div className="space-y-3">
                  <div className="flex items-center justify-between p-3 rounded-lg bg-zinc-900/60 border border-zinc-800">
                    <div>
                      <span className="font-medium text-white text-xs block">Export Image Format</span>
                      <span className="text-[11px] text-zinc-500">Lossless 32-bit RGBA PNG container (RFC 2083)</span>
                    </div>
                    <span className="px-2.5 py-1 text-xs font-mono font-medium rounded bg-zinc-800 text-cyan-400 border border-zinc-700">
                      PNG (Lossless)
                    </span>
                  </div>

                  <div className="flex items-center justify-between p-3 rounded-lg bg-zinc-900/60 border border-zinc-800">
                    <div>
                      <span className="font-medium text-white text-xs block">Auto-Copy to Windows Clipboard</span>
                      <span className="text-[11px] text-zinc-500">Immediately allows Ctrl+V pasting into Slack, Teams, Discord, Paint</span>
                    </div>
                    <button
                      type="button"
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
                      className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-none ${
                        (config.screenshot?.copy_to_clipboard ?? true) ? 'bg-cyan-500' : 'bg-zinc-700'
                      }`}
                    >
                      <span
                        className={`pointer-events-none inline-block h-4 w-4 transform rounded-full bg-white shadow ring-0 transition duration-200 ease-in-out ${
                          (config.screenshot?.copy_to_clipboard ?? true) ? 'translate-x-4' : 'translate-x-0'
                        }`}
                      />
                    </button>
                  </div>

                  <div className="p-3 rounded-lg bg-zinc-900/60 border border-zinc-800 flex items-center justify-between">
                    <div>
                      <span className="font-medium text-white text-xs block">Dedicated Screenshots Directory</span>
                      <span className="text-[11px] text-zinc-500 font-mono truncate block max-w-sm">
                        {config.output_directory}\Screenshots
                      </span>
                    </div>
                    <span className="text-xs text-zinc-400 bg-zinc-800/80 px-2 py-0.5 rounded border border-zinc-700">
                      Auto-Nested
                    </span>
                  </div>
                </div>
              </div>
            </div>
          )}

          {/* STORAGE TAB */}
          {activeTab === 'storage' && (
            <div className="space-y-6">
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                <div>
                  <span className="font-semibold text-white block text-sm">Recordings Directory</span>
                  <span className="text-xs text-zinc-500">
                    Location where finished MP4 video files are written and cataloged
                  </span>
                </div>

                <div className="flex items-center gap-2">
                  <div className="flex-1 bg-zinc-900 border border-zinc-800 rounded-lg px-3 py-2 text-xs font-mono text-zinc-200 truncate">
                    {config.output_directory}
                  </div>
                  <button
                    type="button"
                    onClick={handleBrowseFolder}
                    disabled={isBrowsingFolder}
                    className="px-3 py-2 bg-zinc-800 hover:bg-zinc-700 text-white rounded-lg text-xs font-medium flex items-center gap-1.5 transition-colors shrink-0"
                  >
                    <Folder className="w-4 h-4 text-amber-400" />
                    {isBrowsingFolder ? 'Selecting...' : 'Browse...'}
                  </button>
                </div>

                {storageStatus.writable ? (
                  <div className="flex items-center gap-1.5 text-xs text-emerald-400">
                    <Check className="w-4 h-4" />
                    <span>Directory is verified writeable and accessible</span>
                  </div>
                ) : (
                  <div className="flex items-center gap-1.5 text-xs text-rose-400">
                    <AlertTriangle className="w-4 h-4" />
                    <span>{storageStatus.message || 'Directory write access error'}</span>
                  </div>
                )}

                <div className="text-[11px] text-zinc-500 bg-zinc-900/40 p-3 rounded-lg border border-zinc-800/50">
                  Note: Active recordings will continue writing to their starting directory. Changing the output directory will take effect on the next recording session.
                </div>
              </div>
            </div>
          )}

          {/* HOTKEYS TAB */}
          {activeTab === 'hotkeys' && (
            <div className="space-y-6">
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-4">
                <div>
                  <span className="font-semibold text-white block text-sm">Global Keyboard Shortcuts</span>
                  <span className="text-xs text-zinc-500">
                    System-wide hotkeys registered with Windows RegisterHotKey API
                  </span>
                </div>

                {hotkeyConflict && (
                  <div className="flex items-center gap-2 px-3 py-2 bg-rose-500/10 border border-rose-500/30 rounded-lg text-rose-400 text-xs">
                    <AlertTriangle className="w-4 h-4 shrink-0" />
                    <span>{hotkeyConflict}</span>
                  </div>
                )}

                <div className="space-y-3">
                  <div className="flex items-center justify-between">
                    <div>
                      <span className="font-medium text-white text-xs block">Start / Stop Recording</span>
                      <span className="text-[11px] text-zinc-500">Toggle screen recording capture</span>
                    </div>
                    <input
                      type="text"
                      value={config.hotkeys.record_toggle}
                      onChange={(e) =>
                        setConfig({
                          ...config,
                          hotkeys: { ...config.hotkeys, record_toggle: e.target.value },
                        })
                      }
                      className="w-36 bg-zinc-900 border border-zinc-700 rounded px-2.5 py-1 text-xs text-center font-mono text-white uppercase"
                    />
                  </div>

                  <div className="flex items-center justify-between">
                    <div>
                      <span className="font-medium text-white text-xs block">Pause / Resume Recording</span>
                      <span className="text-[11px] text-zinc-500">Temporarily suspend frame and audio writing</span>
                    </div>
                    <input
                      type="text"
                      value={config.hotkeys.pause_resume}
                      onChange={(e) =>
                        setConfig({
                          ...config,
                          hotkeys: { ...config.hotkeys, pause_resume: e.target.value },
                        })
                      }
                      className="w-36 bg-zinc-900 border border-zinc-700 rounded px-2.5 py-1 text-xs text-center font-mono text-white uppercase"
                    />
                  </div>

                  <div className="flex items-center justify-between">
                    <div>
                      <span className="font-medium text-white text-xs block">Screenshot Capture Shortcut</span>
                      <span className="text-[11px] text-zinc-500">Global hotkey to capture and export screenshot</span>
                    </div>
                    <input
                      type="text"
                      value={config.hotkeys.action_trigger}
                      onChange={(e) =>
                        setConfig({
                          ...config,
                          hotkeys: { ...config.hotkeys, action_trigger: e.target.value },
                        })
                      }
                      className="w-36 bg-zinc-900 border border-zinc-700 rounded px-2.5 py-1 text-xs text-center font-mono text-white uppercase"
                    />
                  </div>
                </div>

                <div className="pt-2 flex justify-end">
                  <button
                    type="button"
                    onClick={() =>
                      setConfig({
                        ...config,
                        hotkeys: { record_toggle: 'Alt+S', pause_resume: 'Alt+Q', action_trigger: 'Alt+D' },
                      })
                    }
                    className="text-xs text-zinc-400 hover:text-white flex items-center gap-1 transition-colors"
                  >
                    <RotateCcw className="w-3 h-3" />
                    Reset Shortcuts to Default
                  </button>
                </div>
              </div>
            </div>
          )}

          {/* GENERAL TAB */}
          {activeTab === 'general' && (
            <div className="space-y-6">
              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 space-y-3">
                <span className="font-semibold text-white block text-sm">About OpenScreenRec</span>
                <div className="space-y-1 text-xs text-zinc-400">
                  <p><span className="text-zinc-200 font-medium">Version:</span> 0.1.0 (Phase 5 - Quality Profiles & Settings)</p>
                  <p><span className="text-zinc-200 font-medium">Capture Engine:</span> Windows Graphics Capture (WGC) + Direct3D 11</p>
                  <p><span className="text-zinc-200 font-medium">Media Pipeline:</span> Media Foundation H.264 Video + AAC-LC Audio</p>
                  <p><span className="text-zinc-200 font-medium">Audio Architecture:</span> WASAPI Event-Driven Low-Latency Capture</p>
                  <p><span className="text-zinc-200 font-medium">Security:</span> Loopback-confined with Origin & Token Verification</p>
                </div>
              </div>

              <div className="p-4 rounded-xl bg-zinc-950/60 border border-zinc-800/80 flex items-center justify-between">
                <div>
                  <span className="font-semibold text-white block text-sm">Restore Factory Settings</span>
                  <span className="text-xs text-zinc-500">
                    Reset video, audio, shortcuts, and encoder configuration to original defaults
                  </span>
                </div>
                <button
                  type="button"
                  onClick={handleRestoreDefaults}
                  className="px-3 py-1.5 bg-rose-500/10 hover:bg-rose-500/20 text-rose-400 border border-rose-500/30 rounded-lg text-xs font-medium flex items-center gap-1.5 transition-colors"
                >
                  <RotateCcw className="w-3.5 h-3.5" />
                  Reset Defaults
                </button>
              </div>
            </div>
          )}
        </div>

        {/* Modal Footer */}
        <div className="flex items-center justify-between px-6 py-4 border-t border-zinc-800 bg-zinc-950/40">
          <button
            type="button"
            onClick={handleRestoreDefaults}
            className="text-xs text-zinc-500 hover:text-zinc-300 flex items-center gap-1 transition-colors"
          >
            <RotateCcw className="w-3.5 h-3.5" />
            Restore Defaults
          </button>
          <div className="flex items-center gap-3">
            <button
              onClick={() => {
                stopLivePreview(true);
                onClose();
              }}
              className="px-4 py-2 text-xs font-medium text-zinc-400 hover:text-white transition-colors"
            >
              Cancel
            </button>
            <button
              onClick={() => {
                if (hotkeyConflict) {
                  alert(hotkeyConflict);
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
                onClose();
              }}
              className="px-5 py-2 text-xs font-semibold bg-cyan-500 hover:bg-cyan-400 text-zinc-950 rounded-xl transition-all shadow-md shadow-cyan-950 flex items-center gap-1.5"
            >
              <Check className="w-4 h-4" />
              Save Settings
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
