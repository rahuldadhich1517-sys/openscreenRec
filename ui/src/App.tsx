import React, { useState, useEffect } from 'react';
import { FloatingToolbar } from './components/FloatingToolbar';
import { RecordingBar } from './components/RecordingBar';
import { SettingsModal, SettingsTab } from './components/SettingsModal';
import { RecordingLibrary } from './components/RecordingLibrary';
import {
  AppConfig,
  AudioDeviceInfo,
  CameraCoordinatorStatus,
  RecordingState,
  WebcamConfig,
  WebcamDeviceInfo,
} from './types';
import { Film, Sliders, X } from 'lucide-react';
import { subscribeAuthenticatedSse } from './utils/sseClient';
import { getSessionAuthToken } from './utils/trimEditor';

const DEFAULT_WEBCAM: WebcamConfig = {
  enabled: false,
  device_id: undefined,
  position: 'bottom-right',
  size: 'medium',
  shape: 'circle',
  mirror: true,
};

const DEFAULT_CONFIG: AppConfig = {
  hotkeys: {
    record_toggle: 'Alt+S',
    pause_resume: 'Alt+Q',
    action_trigger: 'Alt+D',
  },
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
  output_directory: 'C:\\Users\\Dell\\Videos\\OpenScreenRec',
  webcam: DEFAULT_WEBCAM,
};

export const App: React.FC = () => {
  const [state, setState] = useState<RecordingState>('Idle');
  const [isModalOpen, setIsModalOpen] = useState(false);
  const [activeTab, setActiveTab] = useState<'library' | 'settings'>(
    window.location.search.includes('modal=library') ? 'library' : 'settings'
  );
  const [settingsSubTab, setSettingsSubTab] = useState<SettingsTab>(() => {
    const params = new URLSearchParams(window.location.search);
    const t = params.get('tab');
    return t === 'webcam' ? 'webcam' : 'video';
  });
  const [config, setConfig] = useState<AppConfig>(DEFAULT_CONFIG);
  const [mics, setMics] = useState<AudioDeviceInfo[]>([]);
  const [playbacks, setPlaybacks] = useState<AudioDeviceInfo[]>([]);
  const [webcams, setWebcams] = useState<WebcamDeviceInfo[]>([]);
  const [cameraStatus, setCameraStatus] = useState<CameraCoordinatorStatus | null>(null);
  const [appVersion, setAppVersion] = useState<string | undefined>(() =>
    (window as any).__INITIAL_DATA__?.app_version
  );
  const isDeviceFault = false;

  const isDedicatedAppWindow = Boolean(
    (window as any).__INITIAL_DATA__?.is_settings_window ||
    (window as any).__INITIAL_DATA__?.isSettingsWindow ||
    window.location.search.includes('modal=')
  );

  useEffect(() => {
    document.title = activeTab === 'library' ? 'OpenScreenRec Library' : 'OpenScreenRec Settings';

    // 1. Initial data from Rust bridge injection
    const initial = (window as any).__INITIAL_DATA__;
    if (initial) {
      console.log('[Diagnostic:Stage 3/4] Loaded initial data from Rust injection', initial);
      if (initial.config) setConfig(initial.config);
      if (initial.mics) setMics(initial.mics);
      if (initial.playbacks) setPlaybacks(initial.playbacks);
      if (initial.camera_status) setCameraStatus(initial.camera_status);
      if (initial.recording_state) setState(initial.recording_state as RecordingState);
      if (initial.app_version) setAppVersion(initial.app_version);
      if (initial.settings_tab === 'webcam') setSettingsSubTab('webcam');
      if (initial.openSettings || initial.open_settings || isDedicatedAppWindow) {
        setIsModalOpen(true);
      }
    } else if (isDedicatedAppWindow) {
      setIsModalOpen(true);
      fetch('/api/settings')
        .then((res) => res.json())
        .then((data) => {
          if (data?.config) setConfig(data.config);
          if (data?.mics) setMics(data.mics);
          if (data?.playbacks) setPlaybacks(data.playbacks);
          if (data?.camera_status) setCameraStatus(data.camera_status);
          if (data?.recording_state) setState(data.recording_state as RecordingState);
          if (data?.app_version) setAppVersion(data.app_version);
        })
        .catch(() => {});
    }

    fetch('/api/webcams', { cache: 'no-store' })
      .then((res) => res.json())
      .then((data) => {
        if (data?.devices) setWebcams(data.devices);
        if (data?.camera_status) setCameraStatus(data.camera_status);
        if (data?.recording_state) setState(data.recording_state as RecordingState);
      })
      .catch(() => {});

    // 2. Dynamic event listeners from Rust bridge
    const handleOpenSettings = (data: any) => {
      console.log('[Diagnostic] Frontend received open-settings signal', data);
      if (data?.config) setConfig(data.config);
      if (data?.mics) setMics(data.mics);
      if (data?.playbacks) setPlaybacks(data.playbacks);
      if (data?.camera_status) setCameraStatus(data.camera_status);
      if (data?.recording_state) setState(data.recording_state as RecordingState);
      if (data?.settings_tab === 'webcam') {
        setSettingsSubTab('webcam');
      }
      setActiveTab('settings');
      setIsModalOpen(true);
    };

    const handleOpenLibrary = (data: any) => {
      console.log('[Diagnostic] Frontend received open-library signal', data);
      if (data?.config) setConfig(data.config);
      if (data?.mics) setMics(data.mics);
      if (data?.playbacks) setPlaybacks(data.playbacks);
      if (data?.camera_status) setCameraStatus(data.camera_status);
      setActiveTab('library');
      setIsModalOpen(true);
    };

    window.addEventListener('openscreenrec:open-settings', ((e: CustomEvent) => handleOpenSettings(e.detail)) as any);
    window.addEventListener('openscreenrec:open-library', ((e: CustomEvent) => handleOpenLibrary(e.detail)) as any);
    (window as any).__OPENSCREENREC_OPEN_SETTINGS__ = handleOpenSettings;
    (window as any).__OPENSCREENREC_OPEN_LIBRARY__ = handleOpenLibrary;

    // 3. Authenticated SSE event listener for real-time updates from Rust
    const unsubscribeSse = subscribeAuthenticatedSse({
      url: '/api/events',
      authToken: getSessionAuthToken(),
      onMessage: (rawData) => {
        try {
          const msg = JSON.parse(rawData);
          if (msg.type === 'open-settings' || msg.type === 'open_settings') {
            handleOpenSettings(msg.payload);
          } else if (msg.type === 'open-library' || msg.type === 'open_library') {
            handleOpenLibrary(msg.payload);
          } else if (msg.type === 'config_updated' && msg.payload) {
            setConfig(msg.payload);
          } else if (msg.type === 'webcam_status_changed' && msg.payload) {
            setCameraStatus(msg.payload);
          } else if (msg.type === 'recording_state_changed' && msg.payload) {
            if (msg.payload.state) setState(msg.payload.state as RecordingState);
            if (msg.payload.camera_status) setCameraStatus(msg.payload.camera_status);
          }
        } catch {
          // Ignore parse errors on keepalive ping
        }
      },
    });

    return () => {
      window.removeEventListener('openscreenrec:open-settings', handleOpenSettings as any);
      window.removeEventListener('openscreenrec:open-library', handleOpenLibrary as any);
      delete (window as any).__OPENSCREENREC_OPEN_SETTINGS__;
      delete (window as any).__OPENSCREENREC_OPEN_LIBRARY__;
      unsubscribeSse();
    };
  }, [isDedicatedAppWindow, activeTab]);

  const handleCloseWindow = () => {
    console.log('[Diagnostic] Window close requested');
    setIsModalOpen(false);
    const token =
      (window as any).__INITIAL_DATA__?.auth_token ||
      (window as any).__INITIAL_DATA__?.authToken;
    const headers: Record<string, string> = { 'Content-Type': 'application/json' };
    if (token) headers['X-OpenScreenRec-Token'] = token;
    fetch('/api/webcams/preview/stop', {
      method: 'POST',
      headers,
      body: JSON.stringify({ authToken: token }),
      keepalive: true,
    }).catch(() => {});
    fetch('/api/close', { method: 'POST', keepalive: true }).catch(() => {});
    if ((window as any).ipc) {
      (window as any).ipc.postMessage(JSON.stringify({ type: 'close' }));
    }
    if (isDedicatedAppWindow) {
      setTimeout(() => {
        window.close();
      }, 50);
    }
  };

  const handleSaveSettings = (newCfg: AppConfig) => {
    console.log('[Diagnostic] Settings saved by user', newCfg);
    setConfig(newCfg);
    const token =
      (window as any).__INITIAL_DATA__?.auth_token ||
      (window as any).__INITIAL_DATA__?.authToken;
    const headers: Record<string, string> = { 'Content-Type': 'application/json' };
    if (token) {
      headers['X-OpenScreenRec-Token'] = token;
    }
    fetch('/api/save_config', {
      method: 'POST',
      headers,
      body: JSON.stringify({ config: newCfg, confirm_unavailable_webcam: true }),
    }).catch(() => {});
    if ((window as any).ipc) {
      (window as any).ipc.postMessage(JSON.stringify({ type: 'save_config', config: newCfg }));
    }
  };

  const webcamEnabled = Boolean(config.webcam?.enabled);
  const webcamAvailable = (() => {
    if (webcams.length === 0) return false;
    if (config.webcam?.device_id) {
      return webcams.some((d) => d.id === config.webcam?.device_id && d.is_available);
    }
    return webcams.some((d) => d.is_available);
  })();

  return (
    <div className={`min-h-screen ${isDedicatedAppWindow ? 'bg-zinc-950 flex flex-col' : 'bg-transparent overflow-hidden'} text-white font-sans antialiased select-none`}>
      {/* If dedicated app window: Header Tab Switcher Bar */}
      {isDedicatedAppWindow && (
        <div className="flex items-center justify-between px-6 py-2.5 bg-zinc-900 border-b border-zinc-800">
          <div className="flex items-center space-x-1 bg-zinc-950 p-1 rounded-lg border border-zinc-800">
            <button
              onClick={() => setActiveTab('library')}
              className={`flex items-center space-x-2 px-4 py-1.5 rounded-md text-xs font-semibold transition-all ${
                activeTab === 'library'
                  ? 'bg-blue-600 text-white shadow'
                  : 'text-zinc-400 hover:text-zinc-200'
              }`}
            >
              <Film className="w-4 h-4" />
              <span>Recordings Library</span>
            </button>
            <button
              onClick={() => setActiveTab('settings')}
              className={`flex items-center space-x-2 px-4 py-1.5 rounded-md text-xs font-semibold transition-all ${
                activeTab === 'settings'
                  ? 'bg-blue-600 text-white shadow'
                  : 'text-zinc-400 hover:text-zinc-200'
              }`}
            >
              <Sliders className="w-4 h-4" />
              <span>Settings</span>
            </button>
          </div>

          <button
            onClick={handleCloseWindow}
            className="p-1.5 text-zinc-400 hover:text-white rounded-md hover:bg-zinc-800 transition-colors"
            title="Close"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      )}

      {/* Dedicated App Window Content */}
      {isDedicatedAppWindow && (
        <div className="flex-1 overflow-hidden flex flex-col">
          {activeTab === 'library' ? (
            <RecordingLibrary
              outputDirectory={config.output_directory}
              encoderMode={config.video.encoder_mode}
              recordingState={state}
              onClose={handleCloseWindow}
              onOpenSettings={() => setActiveTab('settings')}
            />
          ) : (
            <div className="flex-1 overflow-y-auto flex items-center justify-center p-6">
              <SettingsModal
                isOpen={true}
                onClose={handleCloseWindow}
                config={config}
                onSave={handleSaveSettings}
                mics={mics}
                playbacks={playbacks}
                initialTab={settingsSubTab}
                externalCameraStatus={cameraStatus}
                recordingState={state}
                appVersion={appVersion}
              />
            </div>
          )}
        </div>
      )}

      {/* Floating Toolbar on Desktop Edge (shown when not in dedicated app mode) */}
      {!isDedicatedAppWindow && (
        <FloatingToolbar
          onRecordClick={() => setState(state === 'Idle' ? 'Recording' : 'Idle')}
          onScreenshotClick={() => console.log('Screenshot clicked')}
          onLibraryClick={() => {
            setActiveTab('library');
            setIsModalOpen(true);
          }}
          onSettingsClick={() => {
            setSettingsSubTab('video');
            setActiveTab('settings');
            setIsModalOpen(true);
          }}
          onWebcamSettingsClick={() => {
            setSettingsSubTab('webcam');
            setActiveTab('settings');
            setIsModalOpen(true);
          }}
          onWebcamToggle={() => {
            if (state !== 'Idle') return;
            const cur = config.webcam ?? DEFAULT_WEBCAM;
            handleSaveSettings({
              ...config,
              webcam: { ...cur, enabled: !cur.enabled },
            });
          }}
          onExitClick={() => console.log('Exit requested')}
          micEnabled={config.audio.record_microphone && !config.audio.microphone_muted}
          sysAudioEnabled={config.audio.record_system_audio && !config.audio.system_audio_muted}
          webcamEnabled={webcamEnabled}
          webcamAvailable={webcamAvailable}
          cameraStatus={cameraStatus}
          recordingState={state}
        />
      )}

      {/* In-Recording HUD when active */}
      {!isDedicatedAppWindow && (state === 'Recording' || state === 'Paused') && (
        <RecordingBar
          isPaused={state === 'Paused'}
          onPauseToggle={() => setState(state === 'Paused' ? 'Recording' : 'Paused')}
          onStop={() => setState('Idle')}
          onMicToggle={() =>
            setConfig({
              ...config,
              audio: { ...config.audio, microphone_muted: !config.audio.microphone_muted },
            })
          }
          onSysToggle={() =>
            setConfig({
              ...config,
              audio: { ...config.audio, system_audio_muted: !config.audio.system_audio_muted },
            })
          }
          isMicMuted={config.audio.microphone_muted}
          isSysMuted={config.audio.system_audio_muted}
          isDeviceFault={isDeviceFault}
          webcamEnabled={webcamEnabled}
          cameraStatus={cameraStatus}
        />
      )}

      {/* Overlay Modal for Non-Dedicated Mode */}
      {!isDedicatedAppWindow && isModalOpen && (
        <div className="fixed inset-0 z-50 bg-black/60 backdrop-blur-sm flex items-center justify-center p-6">
          <div className="w-full max-w-4xl max-h-[85vh] bg-zinc-950 border border-zinc-800 rounded-2xl overflow-hidden shadow-2xl flex flex-col">
            <div className="flex items-center justify-between px-6 py-2.5 bg-zinc-900 border-b border-zinc-800">
              <div className="flex items-center space-x-1 bg-zinc-950 p-1 rounded-lg border border-zinc-800">
                <button
                  onClick={() => setActiveTab('library')}
                  className={`flex items-center space-x-2 px-3 py-1 rounded text-xs font-semibold ${
                    activeTab === 'library' ? 'bg-blue-600 text-white' : 'text-zinc-400 hover:text-zinc-200'
                  }`}
                >
                  <Film className="w-3.5 h-3.5" />
                  <span>Library</span>
                </button>
                <button
                  onClick={() => setActiveTab('settings')}
                  className={`flex items-center space-x-2 px-3 py-1 rounded text-xs font-semibold ${
                    activeTab === 'settings' ? 'bg-blue-600 text-white' : 'text-zinc-400 hover:text-zinc-200'
                  }`}
                >
                  <Sliders className="w-3.5 h-3.5" />
                  <span>Settings</span>
                </button>
              </div>

              <button
                onClick={() => setIsModalOpen(false)}
                className="p-1.5 text-zinc-400 hover:text-white rounded-md hover:bg-zinc-800"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="flex-1 overflow-hidden flex flex-col">
              {activeTab === 'library' ? (
                <RecordingLibrary
                  outputDirectory={config.output_directory}
                  encoderMode={config.video.encoder_mode}
                  recordingState={state}
                  onClose={() => setIsModalOpen(false)}
                  onOpenSettings={() => setActiveTab('settings')}
                />
              ) : (
                <div className="flex-1 overflow-y-auto p-4 flex items-center justify-center">
                  <SettingsModal
                    isOpen={true}
                    onClose={() => setIsModalOpen(false)}
                    config={config}
                    onSave={handleSaveSettings}
                    mics={mics}
                    playbacks={playbacks}
                    initialTab={settingsSubTab}
                    externalCameraStatus={cameraStatus}
                    recordingState={state}
                    appVersion={appVersion}
                  />
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};

export default App;
