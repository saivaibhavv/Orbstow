export type ThemeMode = "dark" | "light" | "system";
export type MountEngineMode = "auto" | "rclone-winfsp" | "native-webdav";

export interface TelegramAccount {
  id: string;
  label: string;
  phone: string;
  api_id: number;
  has_api_hash: boolean;
  connected: boolean;
  color: "emerald" | "sky" | "amber" | "violet" | "rose";
  created_at_ms: number;
}

export interface AppConfig {
  theme: ThemeMode;
  drive_letter: string;
  drive_label: string;
  mount_engine: MountEngineMode;
  cache_enabled: boolean;
  cache_size_gb: number;
  part_size_mib: number;
  encryption_enabled: boolean;
  auto_mount: boolean;
  start_on_login: boolean;
  auto_sync_interval_min: number;
  webdav_port: number;
  auto_retry_flood_wait: boolean;
  max_concurrent_uploads: number;
  api_id: number;
  has_api_hash: boolean;
  cache_dir?: string | null;
  accounts: TelegramAccount[];
  account_mode: "segregated" | "pooled";
}

export type AuthStatus =
  | "signedout"
  | "connecting"
  | "qrpending"
  | "codepending"
  | "passwordpending"
  | "signedin"
  | "error";

export interface AuthState {
  status: AuthStatus;
  user_name?: string | null;
  phone?: string | null;
  qr_svg?: string | null;
  password_hint?: string | null;
  error?: string | null;
  backend: string;
  has_api_credentials: boolean;
}

export interface MounterStatus {
  mounted: boolean;
  letter?: string | null;
  mode?: string | null;
  winfsp_installed: boolean;
  rclone_available: boolean;
  sandbox_mode: boolean;
  warning?: string | null;
}

export interface IndexStats {
  files: number;
  folders: number;
  bytes: number;
  multipart_files: number;
  total_parts: number;
  active_channels: number;
  detached_channels: number;
}

export interface ChannelStorageStat {
  folder: string;
  title: string;
  files: number;
  bytes: number;
  parts: number;
  detached: boolean;
}

export interface ChatRef {
  type: "selfchat" | "channel" | "chat" | "user";
  id: string;
  access_hash?: number | null;
  title?: string | null;
}

export interface ChannelEntry {
  path: string;
  title: string;
  chat: ChatRef;
  last_msg_id: number;
  detached: boolean;
  updated_at: number;
}

export interface FilePart {
  msg_id: number;
  size: number;
  chat?: ChatRef | null;
  owned: boolean;
  encrypted: boolean;
}

export interface DriveNode {
  path: string;
  type: "dir" | "file";
  size: number;
  parts: FilePart[];
  mtime: number;
  ctime: number;
}

export interface SpeedPoint {
  ts_ms: number;
  upload_bps: number;
  download_bps: number;
  latency_ms: number;
}

export interface ActiveTransfer {
  id: string;
  kind: "upload" | "download" | "forward";
  name: string;
  path: string;
  done_bytes: number;
  total_bytes: number;
  current_part: number;
  total_parts: number;
  speed_bps: number;
  started_at_ms: number;
  channel?: string | null;
}

export interface FailedTransfer {
  id: string;
  name: string;
  path: string;
  done_bytes: number;
  total_bytes: number;
  error: string;
  at_ms: number;
}

export interface CompletedTransfer {
  id: string;
  kind: "upload" | "download" | "forward";
  name: string;
  total_bytes: number;
  parts: number;
  duration_ms: number;
  finished_at_ms: number;
  channel?: string | null;
}

export interface TelemetrySnapshot {
  upload_bps: number;
  download_bps: number;
  latency_ms: number;
  history: SpeedPoint[];
  active: ActiveTransfer[];
  failed: FailedTransfer[];
  completed: CompletedTransfer[];
}

export interface FloodWaitState {
  active_until_ms: number;
  last_wait_seconds: number;
  total_events: number;
}

export interface BannerNotice {
  tone: "info" | "success" | "warning" | "danger";
  title: string;
  message: string;
}

export interface DriveProfile {
  id: string;
  letter: string;
  label: string;
  marker_tag: string;
  color: "emerald" | "sky" | "amber" | "violet" | "rose";
  account_id?: string | null;
  mount_engine: MountEngineMode;
  cache_enabled: boolean;
  cache_size_gb: number;
  part_size_mib: number;
  encryption_enabled: boolean;
  auto_mount: boolean;
  created_at_ms: number;
}

export type QueueItemStatus =
  | "uploading"
  | "verifying"
  | "conflict"
  | "queued"
  | "retrywait"
  | "merged";

export interface MergeQueueItem {
  id: string;
  drive_id: string;
  drive_letter: string;
  file_name: string;
  path: string;
  channel: string;
  status: QueueItemStatus;
  done_bytes: number;
  total_bytes: number;
  current_part: number;
  total_parts: number;
  speed_bps: number;
  conflict_reason?: string | null;
  updated_at_ms: number;
}

export interface DriveHealthSnapshot {
  drive: DriveProfile;
  mounted: boolean;
  status: "healthy" | "syncing" | "degraded" | "idle" | "error";
  latency_ms: number;
  uptime_pct: number;
  files: number;
  folders: number;
  bytes: number;
  parts: number;
  channels: number;
  active_uploads: number;
  conflicts: number;
  upload_bps: number;
  download_bps: number;
  sparkline: number[];
  mode: string;
}

export interface MediaCategoryStat {
  id: string;
  label: string;
  files: number;
  bytes: number;
  chunks: number;
}

export interface EngineSnapshot {
  config: AppConfig;
  auth: AuthState;
  mounter: MounterStatus;
  free_letters: string[];
  system_used_letters: string[];
  webdav_port: number;
  stats: IndexStats;
  media_stats: MediaCategoryStat[];
  channels: ChannelStorageStat[];
  detached_channels: ChannelEntry[];
  drives: DriveHealthSnapshot[];
  merge_queue: MergeQueueItem[];
  telemetry: TelemetrySnapshot;
  flood_wait: FloodWaitState;
  uptime_seconds: number;
  reduced_motion: boolean;
  data_dir: string;
  last_sync_at_ms: number;
  banner?: BannerNotice | null;
}

export interface DialogSummary {
  chat: ChatRef;
  title: string;
  media_count_hint: number;
  last_message_at: number;
}

export interface CleanupReport {
  removed_namespaces: number;
  freed_bytes: number;
  kept_dirty: number;
  skipped_uncertain: number;
}
