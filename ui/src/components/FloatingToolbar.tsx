import React, { useEffect, useRef, useState } from 'react';
import {
  ChevronLeft,
  ChevronRight,
  Eye,
  EyeOff,
  Folder,
  Mic,
  MicOff,
  Pause,
  Play,
  Scan,
  SlidersHorizontal,
  Video,
  VideoOff,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { CameraCoordinatorStatus, RecordingState } from '../types';

export interface FloatingToolbarProps {
  onRecordClick: () => void;
  onPauseToggle?: () => void;
  onScreenshotClick: () => void;
  onLibraryClick?: () => void;
  onSettingsClick: () => void;
  onWebcamToggle?: () => void;
  onShowWebcamToggle?: () => void;
  onWebcamSettingsClick?: () => void;
  onMicToggle?: () => void;
  onSysToggle?: () => void;
  onExitClick?: () => void;
  micEnabled?: boolean;
  sysAudioEnabled?: boolean;
  webcamEnabled?: boolean;
  showWebcam?: boolean;
  webcamAvailable?: boolean;
  cameraStatus?: CameraCoordinatorStatus | null;
  recordingState?: RecordingState;
}

interface TooltipBubbleProps {
  label: string;
  hotkey?: string;
  alignRight?: boolean;
}

const TooltipBubble: React.FC<TooltipBubbleProps> = ({ label, hotkey, alignRight }) => (
  <div
    className={`pointer-events-none absolute top-1/2 -translate-y-1/2 z-50 flex items-center gap-2 whitespace-nowrap rounded-lg bg-[#F4F5F7] px-2.5 py-1.5 text-xs font-medium text-zinc-900 shadow-lg border border-zinc-200 ${
      alignRight ? 'left-full ml-2.5' : 'right-full mr-2.5'
    }`}
  >
    <span>{label}</span>
    {hotkey && (
      <span className="rounded bg-zinc-200/90 px-1.5 py-0.5 text-[11px] font-medium text-zinc-700">
        {hotkey}
      </span>
    )}
  </div>
);

export const FloatingToolbar: React.FC<FloatingToolbarProps> = ({
  onRecordClick,
  onPauseToggle,
  onScreenshotClick,
  onLibraryClick,
  onSettingsClick,
  onWebcamToggle,
  onShowWebcamToggle,
  onMicToggle,
  onSysToggle,
  micEnabled = true,
  sysAudioEnabled = true,
  webcamEnabled = false,
  showWebcam = true,
  webcamAvailable = true,
  cameraStatus = null,
  recordingState = 'Idle',
}) => {
  const [isCollapsed, setIsCollapsed] = useState(false);
  const [seconds, setSeconds] = useState(0);
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);
  const [dockedLeft, setDockedLeft] = useState(false);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{
    active: boolean;
    moved: boolean;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
  }>({ active: false, moved: false, startX: 0, startY: 0, origX: 0, origY: 0 });

  const isRecording =
    recordingState === 'Recording' ||
    recordingState === 'Paused' ||
    recordingState === 'Finalizing';
  const isPaused = recordingState === 'Paused';

  useEffect(() => {
    if (!isRecording) {
      setSeconds(0);
      return;
    }
    if (isPaused) return;
    const timer = setInterval(() => setSeconds((s) => s + 1), 1000);
    return () => clearInterval(timer);
  }, [isRecording, isPaused]);

  const formatTime = (total: number) => {
    if (total >= 3600) {
      const hours = Math.floor(total / 3600);
      const mins = Math.floor((total % 3600) / 60);
      return `${hours.toString().padStart(2, '0')}:${mins.toString().padStart(2, '0')}`;
    }
    const mins = Math.floor(total / 60);
    const secs = total % 60;
    return `${mins.toString().padStart(2, '0')}:${secs.toString().padStart(2, '0')}`;
  };

  const camFault =
    cameraStatus?.state === 'DeviceUnavailable' ||
    cameraStatus?.state === 'PermissionDenied' ||
    cameraStatus?.state === 'Failed' ||
    (webcamEnabled && !webcamAvailable);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const rect = containerRef.current?.getBoundingClientRect();
    const curX = pos?.x ?? rect?.left ?? 0;
    const curY = pos?.y ?? rect?.top ?? 0;
    dragRef.current = {
      active: true,
      moved: false,
      startX: e.clientX,
      startY: e.clientY,
      origX: curX,
      origY: curY,
    };
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragRef.current.active) return;
    const dx = e.clientX - dragRef.current.startX;
    const dy = e.clientY - dragRef.current.startY;
    if (!dragRef.current.moved && Math.abs(dx) <= 4 && Math.abs(dy) <= 4) {
      return;
    }
    dragRef.current.moved = true;
    setHoveredId(null);

    const rect = containerRef.current?.getBoundingClientRect();
    const w = rect?.width ?? 56;
    const h = rect?.height ?? 320;
    const maxX = Math.max(0, window.innerWidth - w);
    const maxY = Math.max(0, window.innerHeight - h);
    const nextX = Math.min(maxX, Math.max(0, dragRef.current.origX + dx));
    const nextY = Math.min(maxY, Math.max(0, dragRef.current.origY + dy));
    setPos({ x: nextX, y: nextY });
    setDockedLeft(nextX + w / 2 < window.innerWidth / 2);
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragRef.current.active) return;
    dragRef.current.active = false;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // Ignore if pointer capture already released
    }
  };

  const handleGripClick = () => {
    if (dragRef.current.moved) return;
    const rect = containerRef.current?.getBoundingClientRect();
    if (rect) {
      setDockedLeft(rect.left + rect.width / 2 < window.innerWidth / 2);
    }
    setHoveredId(null);
    setIsCollapsed(true);
  };

  const positionStyle: React.CSSProperties = isCollapsed
    ? {
        position: 'fixed',
        top: pos ? `${pos.y}px` : '50%',
        transform: pos ? undefined : 'translateY(-50%)',
        ...(dockedLeft ? { left: 0 } : { right: 0 }),
      }
    : pos
    ? { position: 'fixed', left: `${pos.x}px`, top: `${pos.y}px` }
    : { position: 'fixed', right: '14px', top: '50%', transform: 'translateY(-50%)' };

  if (isCollapsed) {
    return (
      <div
        ref={containerRef}
        style={positionStyle}
        className="z-50 select-none"
      >
        <button
          type="button"
          onClick={() => setIsCollapsed(false)}
          aria-label="Expand Toolbar"
          title="Expand Toolbar"
          className={`w-6 h-[68px] bg-[#1A1D24] border border-[#2A2E39] flex flex-col items-center justify-center gap-1.5 text-zinc-400 hover:text-white shadow-xl transition-colors ${
            dockedLeft ? 'rounded-r-xl border-l-0' : 'rounded-l-xl border-r-0'
          }`}
        >
          {isRecording && (
            <span
              className={`w-1.5 h-1.5 rounded-full ${
                isPaused ? 'bg-amber-400' : 'bg-[#E5484D]'
              }`}
            />
          )}
          {dockedLeft ? (
            <ChevronRight className="w-4 h-4" />
          ) : (
            <ChevronLeft className="w-4 h-4" />
          )}
        </button>
      </div>
    );
  }

  return (
    <div
      ref={containerRef}
      style={positionStyle}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onMouseLeave={() => setHoveredId(null)}
      data-testid="floating-toolbar"
      className="z-50 w-[56px] rounded-[28px] bg-[#1A1D24]/95 backdrop-blur-md border border-[#2A2E39] py-2.5 px-2 flex flex-col items-center gap-1.5 shadow-2xl select-none cursor-grab active:cursor-grabbing"
    >
      {/* Top Drag / Collapse Grip (•••) */}
      <button
        type="button"
        onClick={handleGripClick}
        onMouseEnter={() => setHoveredId('grip')}
        aria-label="Drag to move or click to collapse"
        className="relative w-10 h-4 flex items-center justify-center gap-1 text-zinc-500 hover:text-zinc-300 transition-colors"
      >
        <span className="w-[3px] h-[3px] rounded-full bg-current" />
        <span className="w-[3px] h-[3px] rounded-full bg-current" />
        <span className="w-[3px] h-[3px] rounded-full bg-current" />
        {hoveredId === 'grip' && (
          <TooltipBubble label="Drag to move · Click to tuck" alignRight={dockedLeft} />
        )}
      </button>

      {/* Primary Action: Record (Idle) OR Timer + Pause + Stop (Recording) */}
      {!isRecording ? (
        <button
          type="button"
          onClick={onRecordClick}
          onMouseEnter={() => setHoveredId('record')}
          aria-label="Record"
          className="relative w-10 h-10 rounded-full bg-[#E5484D] hover:bg-[#EF5358] flex items-center justify-center transition-colors shadow-md"
        >
          <span className="w-[18px] h-[18px] rounded-full border-[1.75px] border-white flex items-center justify-center">
            <span className="w-[7px] h-[7px] rounded-full bg-white" />
          </span>
          {hoveredId === 'record' && (
            <TooltipBubble label="Record" hotkey="Alt+S" alignRight={dockedLeft} />
          )}
        </button>
      ) : (
        <>
          <div className="flex flex-col items-center py-0.5">
            <span
              className={`w-2 h-2 rounded-full mb-1 ${
                isPaused ? 'bg-amber-400' : 'bg-[#E5484D] animate-pulse'
              }`}
            />
            <span
              className={`font-mono text-[11px] font-semibold tracking-tight tabular-nums ${
                isPaused ? 'text-amber-400' : 'text-[#F87171]'
              }`}
            >
              {formatTime(seconds)}
            </span>
          </div>

          <button
            type="button"
            onClick={onPauseToggle}
            onMouseEnter={() => setHoveredId('pause')}
            aria-label={isPaused ? 'Resume' : 'Pause'}
            className="relative w-10 h-10 rounded-xl hover:bg-[#252932] flex items-center justify-center text-zinc-200 transition-colors"
          >
            {isPaused ? (
              <Play className="w-[18px] h-[18px] text-emerald-400 fill-current" />
            ) : (
              <Pause className="w-[18px] h-[18px] fill-current" />
            )}
            {hoveredId === 'pause' && (
              <TooltipBubble
                label={isPaused ? 'Resume' : 'Pause'}
                hotkey="Alt+Q"
                alignRight={dockedLeft}
              />
            )}
          </button>

          <button
            type="button"
            onClick={onRecordClick}
            onMouseEnter={() => setHoveredId('stop')}
            aria-label="Stop"
            className="relative w-10 h-10 rounded-xl bg-[#E5484D] hover:bg-[#EF5358] flex items-center justify-center transition-colors shadow-md"
          >
            <span className="w-3 h-3 rounded-[2px] bg-white" />
            {hoveredId === 'stop' && (
              <TooltipBubble label="Stop" hotkey="Alt+S" alignRight={dockedLeft} />
            )}
          </button>
        </>
      )}

      <div className="w-6 h-px bg-[#2A2E39] my-0.5" />

      {/* Screenshot */}
      <button
        type="button"
        onClick={onScreenshotClick}
        onMouseEnter={() => setHoveredId('screenshot')}
        aria-label="Screenshot"
        className="relative w-10 h-10 rounded-xl hover:bg-[#252932] flex items-center justify-center text-zinc-200 hover:text-white transition-colors"
      >
        <Scan className="w-[18px] h-[18px]" />
        {hoveredId === 'screenshot' && (
          <TooltipBubble label="Screenshot" alignRight={dockedLeft} />
        )}
      </button>

      {/* Library (Idle only) */}
      {!isRecording && onLibraryClick && (
        <button
          type="button"
          onClick={onLibraryClick}
          onMouseEnter={() => setHoveredId('library')}
          aria-label="Library"
          className="relative w-10 h-10 rounded-xl hover:bg-[#252932] flex items-center justify-center text-zinc-200 hover:text-white transition-colors"
        >
          <Folder className="w-[18px] h-[18px]" />
          {hoveredId === 'library' && (
            <TooltipBubble label="Library" alignRight={dockedLeft} />
          )}
        </button>
      )}

      {/* Webcam ON/OFF (Recording-only capture + PiP toggle) */}
      <button
        type="button"
        disabled={!isRecording}
        onClick={() => {
          if (isRecording) {
            onWebcamToggle?.();
          }
        }}
        onMouseEnter={() => setHoveredId('webcam')}
        aria-label={webcamEnabled ? 'Webcam On' : 'Webcam Off'}
        aria-pressed={webcamEnabled}
        className={`relative w-10 h-10 rounded-xl flex items-center justify-center transition-colors ${
          !isRecording
            ? 'text-zinc-600 cursor-not-allowed opacity-60'
            : camFault
            ? 'bg-amber-500/15 text-amber-400 hover:bg-amber-500/25'
            : webcamEnabled
            ? 'bg-blue-500/15 text-blue-400 hover:bg-blue-500/25'
            : 'text-zinc-500 hover:bg-[#252932] hover:text-zinc-300'
        }`}
      >
        {isRecording && webcamEnabled ? (
          <Video className="w-[18px] h-[18px]" />
        ) : (
          <VideoOff className="w-[18px] h-[18px]" />
        )}
        {hoveredId === 'webcam' && (
          <TooltipBubble
            label={
              !isRecording
                ? 'Webcam (Recording only)'
                : camFault
                ? 'Webcam Issue'
                : webcamEnabled
                ? 'Webcam On'
                : 'Webcam Off'
            }
            alignRight={dockedLeft}
          />
        )}
      </button>

      {/* Show Webcam ON/OFF (Overlay visibility without disabling capture) */}
      <button
        type="button"
        onClick={onShowWebcamToggle}
        onMouseEnter={() => setHoveredId('showWebcam')}
        aria-label={showWebcam ? 'Show Webcam On' : 'Show Webcam Off'}
        aria-pressed={showWebcam}
        className={`relative w-10 h-10 rounded-xl flex items-center justify-center transition-colors ${
          !webcamEnabled
            ? 'text-zinc-600 hover:bg-[#252932] hover:text-zinc-400'
            : showWebcam
            ? 'bg-sky-500/15 text-sky-400 hover:bg-sky-500/25'
            : 'text-zinc-400 hover:bg-[#252932] hover:text-zinc-200'
        }`}
      >
        {showWebcam ? (
          <Eye className="w-[18px] h-[18px]" />
        ) : (
          <EyeOff className="w-[18px] h-[18px]" />
        )}
        {hoveredId === 'showWebcam' && (
          <TooltipBubble
            label={showWebcam ? 'Hide Overlay' : 'Show Overlay'}
            alignRight={dockedLeft}
          />
        )}
      </button>

      {/* Microphone ON/OFF */}
      <button
        type="button"
        onClick={onMicToggle}
        onMouseEnter={() => setHoveredId('mic')}
        aria-label={micEnabled ? 'Mute Mic' : 'Unmute Mic'}
        aria-pressed={!micEnabled}
        className={`relative w-10 h-10 rounded-xl flex items-center justify-center transition-colors ${
          micEnabled
            ? 'text-zinc-200 hover:bg-[#252932] hover:text-white'
            : 'bg-red-500/15 text-red-400 hover:bg-red-500/25'
        }`}
      >
        {micEnabled ? (
          <Mic className="w-[18px] h-[18px]" />
        ) : (
          <MicOff className="w-[18px] h-[18px]" />
        )}
        {hoveredId === 'mic' && (
          <TooltipBubble
            label={micEnabled ? 'Mute Mic' : 'Unmute Mic'}
            alignRight={dockedLeft}
          />
        )}
      </button>

      {/* System Audio ON/OFF */}
      <button
        type="button"
        onClick={onSysToggle}
        onMouseEnter={() => setHoveredId('sys')}
        aria-label={sysAudioEnabled ? 'Mute Audio' : 'Unmute Audio'}
        aria-pressed={!sysAudioEnabled}
        className={`relative w-10 h-10 rounded-xl flex items-center justify-center transition-colors ${
          sysAudioEnabled
            ? 'text-zinc-200 hover:bg-[#252932] hover:text-white'
            : 'bg-amber-500/15 text-amber-400 hover:bg-amber-500/25'
        }`}
      >
        {sysAudioEnabled ? (
          <Volume2 className="w-[18px] h-[18px]" />
        ) : (
          <VolumeX className="w-[18px] h-[18px]" />
        )}
        {hoveredId === 'sys' && (
          <TooltipBubble
            label={sysAudioEnabled ? 'Mute Audio' : 'Unmute Audio'}
            alignRight={dockedLeft}
          />
        )}
      </button>

      {/* Settings (Idle only) */}
      {!isRecording && (
        <>
          <div className="w-6 h-px bg-[#2A2E39] my-0.5" />
          <button
            type="button"
            onClick={onSettingsClick}
            onMouseEnter={() => setHoveredId('settings')}
            aria-label="Settings"
            className="relative w-10 h-10 rounded-xl hover:bg-[#252932] flex items-center justify-center text-zinc-200 hover:text-white transition-colors"
          >
            <SlidersHorizontal className="w-[18px] h-[18px]" />
            {hoveredId === 'settings' && (
              <TooltipBubble label="Settings" alignRight={dockedLeft} />
            )}
          </button>
        </>
      )}
    </div>
  );
};
