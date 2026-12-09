export type RecordingState = 'Idle' | 'SelectingRegion' | 'Recording' | 'Paused' | 'Finalizing';

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface HotkeyConfig {
  record_toggle: string;
  pause_resume: string;
  action_trigger: string;
}

export type QualityPreset = 'low' | 'balanced' | 'high' | 'custom';
export type ResolutionPreset = 'original' | 'p1080' | 'p720';
export type EncoderMode = 'auto' | 'hardware' | 'software';

export interface VideoConfig {
  framerate: number;
  quality: number;
  quality_preset: QualityPreset;
  custom_bitrate_kbps: number;
  resolution_preset: ResolutionPreset;
  encoder_mode: EncoderMode;
  capture_cursor: boolean;
  highlight_cursor: boolean;
  hardware_accel: boolean;
}

export interface AudioDeviceInfo {
  id: string;
  name: string;
  device_type: 'Microphone' | 'SystemAudio';
  is_default: boolean;
  state: 'Active' | 'Disabled' | 'NotPresent' | 'Unplugged';
  mix_format?: {
    channels: number;
    sample_rate: number;
    bits_per_sample: number;
  };
}

export interface AudioConfig {
  record_microphone: boolean;
  record_system_audio: boolean;
  noise_reduction: boolean;
  microphone_device_id?: string;
  playback_device_id?: string;
  microphone_gain: number;
  system_audio_gain: number;
  microphone_muted: boolean;
  system_audio_muted: boolean;
}

export interface FloatingToolbarConfig {
  position: { x: number; y: number };
  is_pinned: boolean;
  auto_hide: boolean;
}

export type ScreenshotModeConfig = 'region' | 'primary' | 'desktop';
export type ScreenshotFormat = 'png';

export interface ScreenshotConfig {
  default_mode: ScreenshotModeConfig;
  format: ScreenshotFormat;
  copy_to_clipboard: boolean;
  save_directory?: string;
}

export type WebcamPosition = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';
export type WebcamSize = 'small' | 'medium' | 'large';
export type WebcamShape = 'circle' | 'rounded-rect';

export interface WebcamConfig {
  enabled: boolean;
  show_overlay?: boolean;
  device_id?: string | null;
  position: WebcamPosition;
  size: WebcamSize;
  shape: WebcamShape;
  mirror: boolean;
}

export interface WebcamFormatInfo {
  width: number;
  height: number;
  fps: number;
  subtype_guid: string;
  subtype_name: string;
}

export interface WebcamDeviceInfo {
  id: string;
  name: string;
  is_default: boolean;
  is_available: boolean;
  formats: WebcamFormatInfo[];
}

export type CameraCoordinatorState =
  | 'Idle'
  | 'PreviewStarting'
  | 'PreviewActive'
  | 'PreviewStopping'
  | 'RecordingStarting'
  | 'RecordingActive'
  | 'RecordingStopping'
  | 'DeviceUnavailable'
  | 'PermissionDenied'
  | 'Failed';

export type CameraOwner = 'None' | 'Preview' | 'Recording';

export interface CameraCoordinatorStatus {
  state: CameraCoordinatorState;
  owner: CameraOwner;
  active_device_id?: string | null;
  active_device_name?: string | null;
  width: number;
  height: number;
  actual_fps: number;
  total_frames_captured: number;
  last_error?: string | null;
  status_reason?: string | null;
  reconnect_available: boolean;
}

export interface WebcamsApiResponse {
  devices: WebcamDeviceInfo[];
  selected_device_id?: string | null;
  selected_device_missing: boolean;
  webcam_config: WebcamConfig;
  camera_status: CameraCoordinatorStatus;
  recording_state: RecordingState;
}

export interface AppConfig {
  hotkeys: HotkeyConfig;
  video: VideoConfig;
  audio: AudioConfig;
  floating_toolbar?: FloatingToolbarConfig;
  output_directory: string;
  screenshot?: ScreenshotConfig;
  webcam?: WebcamConfig;
}

export interface EncoderInfo {
  name: string;
  clsid: string;
  is_hardware: boolean;
  is_async: boolean;
}

export interface RecordingItem {
  id: string;
  filename: string;
  path: string;
  file_size_bytes: number;
  created_at_secs: number;
  modified_at_secs: number;
  duration_secs: number;
  width: number;
  height: number;
  fps: number;
  has_audio: boolean;
  thumbnail_url?: string;
}

export interface ScreenshotItem {
  id: string;
  filename: string;
  path: string;
  file_size_bytes: number;
  created_at_secs: number;
  modified_at_secs: number;
  width: number;
  height: number;
  url: string;
}

export type ExportJobState =
  | 'Idle'
  | 'Queued'
  | 'Preparing'
  | 'Decoding'
  | 'Encoding'
  | 'Finalizing'
  | 'Validating'
  | 'Committing'
  | 'Completed'
  | 'Failed'
  | 'Cancelling'
  | 'Cancelled';

export interface ExportJobStatus {
  job_id: string;
  state: ExportJobState;
  is_active: boolean;
  source_id: string;
  output_filename: string;
  progress_pct: number | null;
  indeterminate: boolean;
  active_decoder?: string;
  active_encoder?: string;
  error?: string;
  updated_at_epoch_ms: number;
}

export interface StreamTicketResponse {
  success: boolean;
  ticket?: string;
  stream_url?: string;
  expires_in_secs?: number;
  error?: string;
}

export interface TrimApiResponse {
  success: boolean;
  job_id?: string;
  job?: ExportJobStatus;
  code?: string;
  error?: string;
}
