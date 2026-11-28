import React, { useState, useEffect } from 'react';
import {
  Pause,
  Play,
  Square,
  Mic,
  MicOff,
  Volume2,
  VolumeX,
  AlertTriangle,
  Webcam,
} from 'lucide-react';
import { CameraCoordinatorStatus } from '../types';

interface RecordingBarProps {
  isPaused: boolean;
  onPauseToggle: () => void;
  onStop: () => void;
  onMicToggle?: () => void;
  onSysToggle?: () => void;
  isMicMuted?: boolean;
  isSysMuted?: boolean;
  isDeviceFault?: boolean;
  webcamEnabled?: boolean;
  cameraStatus?: CameraCoordinatorStatus | null;
}

export const RecordingBar: React.FC<RecordingBarProps> = ({
  isPaused,
  onPauseToggle,
  onStop,
  onMicToggle,
  onSysToggle,
  isMicMuted = false,
  isSysMuted = false,
  isDeviceFault = false,
  webcamEnabled = false,
  cameraStatus = null,
}) => {
  const [seconds, setSeconds] = useState(0);
  const [micMuted, setMicMuted] = useState(isMicMuted);
  const [sysMuted, setSysMuted] = useState(isSysMuted);

  useEffect(() => {
    let timer: ReturnType<typeof setInterval>;
    if (!isPaused) {
      timer = setInterval(() => setSeconds((s) => s + 1), 1000);
    }
    return () => clearInterval(timer);
  }, [isPaused]);

  const formatTime = (total: number) => {
    const mins = Math.floor(total / 60);
    const secs = total % 60;
    return `${mins.toString().padStart(2, '0')}:${secs.toString().padStart(2, '0')}`;
  };

  return (
    <div className="fixed bottom-6 left-1/2 -translate-x-1/2 bg-zinc-900/95 backdrop-blur-md border border-zinc-700/80 rounded-2xl px-4 py-2.5 flex items-center gap-3 shadow-2xl z-50 text-white select-none">
      {/* Recording Status & Timer */}
      <div className="flex items-center gap-2.5 pr-2 border-r border-zinc-800">
        <div
          className={`w-3 h-3 rounded-full ${
            isPaused ? 'bg-amber-400' : 'bg-red-500 animate-pulse'
          }`}
        />
        <span className="font-mono text-sm font-semibold tracking-wider">
          {formatTime(seconds)}
        </span>
      </div>

      {/* Control Buttons */}
      <button
        onClick={onPauseToggle}
        className="p-2 rounded-xl bg-zinc-800 hover:bg-zinc-700 text-zinc-200 transition-colors"
        title={isPaused ? 'Resume (Alt+Q)' : 'Pause (Alt+Q)'}
      >
        {isPaused ? <Play className="w-4 h-4 text-emerald-400" /> : <Pause className="w-4 h-4" />}
      </button>

      <button
        onClick={onStop}
        className="p-2 rounded-xl bg-red-500/20 hover:bg-red-500/30 text-red-400 hover:text-red-300 transition-colors"
        title="Stop Recording (Alt+S)"
      >
        <Square className="w-4 h-4 fill-current" />
      </button>

      <div className="w-px h-5 bg-zinc-800" />

      {/* Audio Hardware Controls */}
      <button
        onClick={() => {
          setMicMuted(!micMuted);
          onMicToggle?.();
        }}
        className={`p-2 rounded-xl transition-colors ${
          !micMuted
            ? 'bg-zinc-800 text-emerald-400 hover:bg-zinc-700'
            : 'bg-red-500/20 text-red-400'
        }`}
        title={micMuted ? 'Unmute Microphone' : 'Mute Microphone'}
      >
        {!micMuted ? <Mic className="w-4 h-4" /> : <MicOff className="w-4 h-4" />}
      </button>

      <button
        onClick={() => {
          setSysMuted(!sysMuted);
          onSysToggle?.();
        }}
        className={`p-2 rounded-xl transition-colors ${
          !sysMuted
            ? 'bg-zinc-800 text-blue-400 hover:bg-zinc-700'
            : 'bg-amber-500/20 text-amber-400'
        }`}
        title={sysMuted ? 'Unmute System Audio' : 'Mute System Audio'}
      >
        {!sysMuted ? <Volume2 className="w-4 h-4" /> : <VolumeX className="w-4 h-4" />}
      </button>

      {/* Live Webcam State Badge */}
      {webcamEnabled && (
        <div
          className={`p-1.5 rounded-lg flex items-center gap-1.5 px-2 text-[10px] font-medium ${
            cameraStatus?.state === 'RecordingActive'
              ? 'bg-cyan-500/15 text-cyan-300 border border-cyan-500/30'
              : cameraStatus?.state === 'RecordingStarting'
              ? 'bg-zinc-800 text-zinc-300'
              : 'bg-amber-500/20 text-amber-300 border border-amber-500/40 animate-pulse'
          }`}
          title={
            cameraStatus?.last_error ||
            `Webcam state: ${cameraStatus?.state || 'RecordingActive'}`
          }
        >
          <Webcam className="w-3.5 h-3.5" />
          <span>
            {cameraStatus?.state === 'RecordingActive'
              ? 'Cam Active'
              : cameraStatus?.state === 'RecordingStarting'
              ? 'Cam Init'
              : 'Cam Unavailable'}
          </span>
        </div>
      )}

      {/* Device Failure Indicator */}
      {isDeviceFault && (
        <div
          className="p-1.5 rounded-lg bg-amber-500/20 text-amber-400 flex items-center gap-1.5 px-2 animate-pulse"
          title="Audio device disconnected! Recording preserved with silence."
        >
          <AlertTriangle className="w-3.5 h-3.5" />
          <span className="text-[10px] font-medium">Device Unplugged</span>
        </div>
      )}
    </div>
  );
};
