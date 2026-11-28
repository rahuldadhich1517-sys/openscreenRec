import React, { useState } from 'react';
import {
  Video,
  Camera,
  Settings,
  X,
  MoreVertical,
  Mic,
  Volume2,
  Film,
  Webcam,
  AlertTriangle,
} from 'lucide-react';
import { CameraCoordinatorStatus, RecordingState } from '../types';

interface FloatingToolbarProps {
  onRecordClick: () => void;
  onScreenshotClick: () => void;
  onLibraryClick?: () => void;
  onSettingsClick: () => void;
  onWebcamToggle?: () => void;
  onWebcamSettingsClick?: () => void;
  onExitClick: () => void;
  micEnabled?: boolean;
  sysAudioEnabled?: boolean;
  webcamEnabled?: boolean;
  webcamAvailable?: boolean;
  cameraStatus?: CameraCoordinatorStatus | null;
  recordingState?: RecordingState;
}

export const FloatingToolbar: React.FC<FloatingToolbarProps> = ({
  onRecordClick,
  onScreenshotClick,
  onLibraryClick,
  onSettingsClick,
  onWebcamToggle,
  onWebcamSettingsClick,
  onExitClick,
  micEnabled = true,
  sysAudioEnabled = true,
  webcamEnabled = false,
  webcamAvailable = true,
  cameraStatus = null,
  recordingState = 'Idle',
}) => {
  const [isExpanded, setIsExpanded] = useState(false);

  const isRecording = recordingState === 'Recording' || recordingState === 'Paused';
  const camFault =
    cameraStatus?.state === 'DeviceUnavailable' ||
    cameraStatus?.state === 'PermissionDenied' ||
    cameraStatus?.state === 'Failed' ||
    (webcamEnabled && !webcamAvailable);

  const camActiveDuringRecording =
    isRecording && webcamEnabled && cameraStatus?.state === 'RecordingActive';

  const camReady = !isRecording && webcamEnabled && webcamAvailable && !camFault;

  const camDotColor = !webcamEnabled
    ? 'bg-zinc-600'
    : camFault
    ? 'bg-amber-400 animate-pulse'
    : camActiveDuringRecording
    ? 'bg-emerald-400'
    : 'bg-cyan-400';

  const camStatusLabel = !webcamEnabled
    ? 'Cam Off'
    : camFault
    ? 'Cam Issue'
    : isRecording
    ? cameraStatus?.state === 'RecordingActive'
      ? 'Cam Live'
      : 'Cam Off'
    : 'Cam Ready';

  return (
    <div
      className="fixed right-0 top-1/2 -translate-y-1/2 z-50 transition-all duration-200 select-none"
      onMouseEnter={() => setIsExpanded(true)}
      onMouseLeave={() => setIsExpanded(false)}
    >
      {!isExpanded ? (
        // Collapsed Edge Pill (28px wide)
        <div className="w-7 h-44 bg-zinc-900 border-l-2 border-y-2 border-cyan-500 rounded-l-lg flex flex-col items-center justify-center cursor-pointer shadow-lg hover:w-8 transition-all gap-2">
          <MoreVertical className="w-4 h-4 text-cyan-400 opacity-80" />
          <div className="flex flex-col gap-1 items-center">
            <div
              className={`w-1.5 h-1.5 rounded-full ${
                micEnabled ? 'bg-emerald-400' : 'bg-zinc-600'
              }`}
            />
            <div
              className={`w-1.5 h-1.5 rounded-full ${
                sysAudioEnabled ? 'bg-blue-400' : 'bg-zinc-600'
              }`}
            />
            <div
              className={`w-1.5 h-1.5 rounded-full ${camDotColor}`}
              title={camStatusLabel}
            />
          </div>
        </div>
      ) : (
        // Expanded Full Toolbar
        <div className="bg-zinc-900/95 backdrop-blur-md border border-cyan-500/50 rounded-l-xl p-2.5 flex flex-col gap-2 shadow-2xl animate-in slide-in-from-right-3">
          <button
            onClick={onRecordClick}
            title="Record Screen (Alt+S)"
            className="p-2.5 rounded-lg bg-red-500/10 hover:bg-red-500/20 text-red-400 hover:text-red-300 transition-colors flex items-center gap-2 group"
          >
            <Video className="w-5 h-5" />
            <span className="text-xs font-medium pr-1">Record</span>
          </button>

          <button
            onClick={onScreenshotClick}
            title="Capture Screenshot"
            className="p-2.5 rounded-lg bg-blue-500/10 hover:bg-blue-500/20 text-blue-400 hover:text-blue-300 transition-colors flex items-center gap-2 group"
          >
            <Camera className="w-5 h-5" />
            <span className="text-xs font-medium pr-1">Snap</span>
          </button>

          {onLibraryClick && (
            <button
              onClick={onLibraryClick}
              title="Recordings Library"
              className="p-2.5 rounded-lg bg-amber-500/10 hover:bg-amber-500/20 text-amber-400 hover:text-amber-300 transition-colors flex items-center gap-2 group"
            >
              <Film className="w-5 h-5" />
              <span className="text-xs font-medium pr-1">Library</span>
            </button>
          )}

          {/* Webcam Quick Toggle (Idle) / Live Status (Recording) */}
          <div className="flex items-center gap-1">
            <button
              onClick={() => {
                if (!isRecording) {
                  onWebcamToggle?.();
                } else {
                  onWebcamSettingsClick?.();
                }
              }}
              title={
                isRecording
                  ? cameraStatus?.last_error ||
                    `Recording live camera state: ${cameraStatus?.state || camStatusLabel}. Mid-recording changes apply next session.`
                  : camFault
                  ? 'Camera unavailable — click to toggle or open Webcam Settings'
                  : webcamEnabled
                  ? 'Webcam Ready — click to disable overlay before recording'
                  : 'Webcam Off — click to enable overlay before recording'
              }
              className={`flex-1 p-2 rounded-lg transition-colors flex items-center gap-2 border ${
                !webcamEnabled
                  ? 'bg-zinc-900/70 border-zinc-800 text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800'
                  : camFault
                  ? 'bg-amber-500/15 border-amber-500/40 text-amber-300 hover:bg-amber-500/25'
                  : camActiveDuringRecording || camReady
                  ? 'bg-cyan-500/15 border-cyan-500/40 text-cyan-300 hover:bg-cyan-500/25'
                  : 'bg-zinc-800 border-zinc-700 text-zinc-300'
              } ${isRecording ? 'cursor-default opacity-90' : ''}`}
            >
              {camFault ? (
                <AlertTriangle className="w-4 h-4 shrink-0 text-amber-400" />
              ) : (
                <Webcam className="w-4 h-4 shrink-0" />
              )}
              <span className="text-xs font-medium pr-1 truncate">{camStatusLabel}</span>
            </button>
            {onWebcamSettingsClick && (
              <button
                onClick={onWebcamSettingsClick}
                title="Configure Webcam & Preview"
                className="p-2 rounded-lg bg-zinc-800/80 hover:bg-zinc-700 text-zinc-400 hover:text-white transition-colors"
              >
                <Settings className="w-3.5 h-3.5" />
              </button>
            )}
          </div>

          <button
            onClick={onSettingsClick}
            title="Settings & Audio Devices"
            className="p-2.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 text-zinc-300 hover:text-white transition-colors flex items-center gap-2 group"
          >
            <Settings className="w-5 h-5" />
            <span className="text-xs font-medium pr-1">Config</span>
          </button>

          {/* Compact Audio + Camera Status Badges */}
          <div className="flex items-center justify-around px-1 py-1 rounded bg-zinc-950/40 text-[10px] text-zinc-400">
            <div
              className={`flex items-center gap-1 ${
                micEnabled ? 'text-emerald-400' : 'text-zinc-600'
              }`}
              title={micEnabled ? 'Mic Active' : 'Mic Off'}
            >
              <Mic className="w-3 h-3" />
            </div>
            <div
              className={`flex items-center gap-1 ${
                sysAudioEnabled ? 'text-blue-400' : 'text-zinc-600'
              }`}
              title={sysAudioEnabled ? 'System Audio Active' : 'System Audio Off'}
            >
              <Volume2 className="w-3 h-3" />
            </div>
            <div
              className={`flex items-center gap-1 ${
                !webcamEnabled
                  ? 'text-zinc-600'
                  : camFault
                  ? 'text-amber-400'
                  : 'text-cyan-400'
              }`}
              title={camStatusLabel}
            >
              <Webcam className="w-3 h-3" />
            </div>
          </div>

          <hr className="border-zinc-800 my-0.5" />

          <button
            onClick={onExitClick}
            title="Exit Application"
            className="p-2 rounded-lg hover:bg-zinc-800 text-zinc-500 hover:text-red-400 transition-colors flex items-center justify-center"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      )}
    </div>
  );
};
