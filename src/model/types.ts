export type ShortcutAction = "capture" | "pin" | "restore";

export type LibraryFilter = "all" | "pinned" | "saved";

export type ItemSource =
  | "capture"
  | "clipboard_image"
  | "clipboard_text"
  | "clipboard_color";

export type CustomTranslateKind = "none" | "open_ai_compatible" | "deepl";
export type TranslatePriority = "auto" | "prefer_mymemory" | "prefer_custom";

export interface TranslateProviderStatus {
  id: string;
  cooldown_secs: number;
}

export interface ShortcutStatus {
  requested: string;
  active: string;
  valid: boolean;
  conflict: boolean;
  error: string | null;
  conflict_source: string | null;
  conflict_reason: string | null;
  suggested_shortcut: string | null;
  resolved_from: string | null;
}

export interface ShortcutSet {
  capture: ShortcutStatus;
  pin: ShortcutStatus;
  restore: ShortcutStatus;
}

export interface WindowSizeSnapshot {
  width: number;
  height: number;
  is_default: boolean;
}

export interface RetentionSnapshot {
  days: number | null;
  max_mb: number;
}

export interface PermissionState {
  screen_capture: boolean;
  accessibility: boolean;
}

export interface TranslateConfig {
  free_chain_enabled: boolean;
  custom_kind: CustomTranslateKind;
  custom_endpoint: string;
  custom_model?: string;
  libre_endpoint: string;
  target_lang: string;
  priority: TranslatePriority;
  has_custom_key: boolean;
}

export type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "up_to_date"; current: string; checked_at: number }
  | {
      status: "available";
      version: string;
      current: string;
      notes: string;
      pub_date: string | null;
      asset_name: string;
      total: number | null;
      sha256: string;
      release_url: string;
    }
  | {
      status: "downloading";
      version: string;
      downloaded: number;
      total: number | null;
      speed_bps: number;
    }
  | {
      status: "paused";
      version: string;
      downloaded: number;
      total: number | null;
      asset_name: string;
    }
  | {
      status: "ready";
      version: string;
      size: number;
      notes: string;
      pub_date: string | null;
      asset_name: string;
      release_url: string;
    }
  | { status: "installing"; version: string }
  | { status: "restart_required"; version: string }
  | {
      status: "error";
      stage: "check" | "download" | "install";
      message: string;
      version: string | null;
      downloaded: number | null;
      total: number | null;
      asset_name: string | null;
    };

export interface CaptureTools {
  remember_capture_tools: boolean;
  default_redact_style: number;
  default_redact_brush: boolean;
  default_redact_strength: number;
  default_annotation_size: number;
  default_annotation_color: number;
}

export type MediaKind = "image" | "text" | "color" | "mp4" | "gif";
export interface PoolRetentionPolicy {
  days: number | null;
  max_items: number | null;
  max_bytes: number;
}
export interface RetentionPolicy {
  images: PoolRetentionPolicy;
  recordings: PoolRetentionPolicy;
}
export type RecordingQuality = "compact" | "standard" | "high";
export type RecordingPostAction = "open_library" | "copy_and_open" | "copy_file" | "library_only";
export interface RecordingPrefs {
  format: "mp4" | "gif";
  fps: number;
  quality: RecordingQuality;
  show_cursor: boolean;
  post_action: RecordingPostAction;
}
export interface AppSnapshot extends CaptureTools {
  recording: RecordingPrefs;
  recording_state: "idle" | "starting" | "recording" | "paused" | "finalizing" | "discarding";
  supports_60fps: boolean;
  retention_policy: RetentionPolicy;
  translate_chain: TranslateProviderStatus[];
  tray: boolean;
  auto: boolean;
  login: boolean;
  header: "standard" | "compact";
  autostart_supported: boolean;
  platform: string;
  current_version: string;
  window_size: WindowSizeSnapshot;
  shortcuts: ShortcutSet;
  retention: RetentionSnapshot;
  control_snap: boolean;
  capture_frame_color: string;
  translate: TranslateConfig;
  update: UpdateState;
  permissions?: PermissionState;
}

export interface TransformState {
  rotation: number;
  flip_x: boolean;
  flip_y: boolean;
}

export interface LibraryEntryView {
  media_kind: MediaKind;
  duration_ms: number | null;
  fps: number | null;
  has_audio: boolean;
  id: string;
  created_at: number;
  closed_at: number | null;
  expires_at: number | null;
  is_saved: boolean;
  source: ItemSource;
  source_app: string | null;
  file_size: number;
  width: number;
  height: number;
  ocr_text: string | null;
  translated_text: string | null;
  translate_provider: string | null;
  translate_target_lang: string | null;
  transform: TransformState;
  last_x: number | null;
  last_y: number | null;
  last_scale: number | null;
  thumb_path: string | null;
  payload: string | null;
  qr_payloads: string[];
  opacity: number;
  is_pinned: boolean;
  click_through: boolean;
}

export interface StorageStats {
  image_bytes: number;
  image_count: number;
  recording_bytes: number;
  recording_count: number;
  saved_bytes: number;
}
export interface SourceAppCount {
  name: string;
  count: number;
}
export interface LibrarySnapshot extends StorageStats {
  library_dir: string;
  retention_policy: RetentionPolicy;
  source_apps: SourceAppCount[];
  entries: LibraryEntryView[];
  total_bytes: number;
  total_count: number;
  pinned_count: number;
  saved_count: number;
  click_through_count: number;
  retention_days: number | null;
  max_bytes: number;
}
