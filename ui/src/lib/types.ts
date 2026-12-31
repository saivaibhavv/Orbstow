// Shapes sent by the Rust side (crates/td-core and src-tauri/src/commands.rs).

export type ThemeMode = "dark" | "light" | "system";
export type MountEngine = "auto" | "rclone-winfsp" | "native-webdav";
export type DriveStatus = "healthy" | "syncing" | "degraded" | "offline" | "idle";
export type QueueStatus = "uploading" | "queued" | "retrywait" | "blocked" | "conflict" | "done";

export interface Account {
  id: string;
  label: string;
  phone: string;
  user_id: number;
  connected: boolean;
  color: string;
}

export interface DriveProfile {
  id: string;
  letter: string;
  label: string;
  marker_tag: string;
  color: string;
  account_id?: string;
  mount_engine: MountEngine;
  cache_enabled: boolean;
  cache_size_gb: number;
  part_size_mib: number;
  encryption_enabled: boolean;
  auto_mount: boolean;
  created_at_ms: number;
}

export interface AppConfig {
  theme: ThemeMode;
  start_on_login: boolean;
  check_updates: boolean;
  auto_sync_interval_min: number;
  max_concurrent_uploads: number;
  drives: DriveProfile[];
  accounts: Account[];
}

export interface ChannelLink {
  title: string;
  channel_id: string;
  url: string;
}

export interface DriveHealth {
  drive: DriveProfile;
  mounted: boolean;
  mounting: boolean;
  mounted_since_ms: number | null;
  status: DriveStatus;
  latency_ms: number | null;
  reliability_pct: number | null;
  files: number;
  folders: number;
  bytes: number;
  parts: number;
  channels: number;
  trash_files: number;
  trash_bytes: number;
  active_uploads: number;
  pending_uploads: number;
  pending_bytes: number;
  conflicts: number;
  upload_bps: number;
  download_bps: number;
  probes: (number | null)[];
  mode: string | null;
  telegram_url: string | null;
  channel_links: ChannelLink[];
  last_backup_ms: number | null;
  locked: boolean;
  problem: string | null;
}

export interface QueueItem {
  id: string;
  drive_id: string;
  drive_letter: string;
  file_name: string;
  path: string;
  folder: string;
  status: QueueStatus;
  done_bytes: number;
  total_bytes: number;
  current_part: number;
  total_parts: number;
  speed_bps: number;
  detail: string | null;
  retry_at_ms: number | null;
}

export interface SpeedPoint {
  ts_ms: number;
  upload_bps: number;
  download_bps: number;
  latency_ms: number;
}

export interface Transfer {
  id: string;
  drive_id: string;
  kind: "upload" | "download";
  name: string;
  path: string;
  done_bytes: number;
  total_bytes: number;
  speed_bps: number;
}

export interface CompletedTransfer {
  id: string;
  drive_id: string;
  kind: "upload" | "download";
  name: string;
  path: string;
  total_bytes: number;
  parts: number;
  duration_ms: number;
  finished_at_ms: number;
}

export interface Telemetry {
  upload_bps: number;
  download_bps: number;
  latency_ms: number | null;
  history: SpeedPoint[];
  active: Transfer[];
  completed: CompletedTransfer[];
}

export interface IndexStats {
  files: number;
  folders: number;
  bytes: number;
  total_parts: number;
  active_channels: number;
  trash_files: number;
  trash_bytes: number;
}

export interface MediaStat {
  id: string;
  files: number;
  bytes: number;
}

export interface ChannelStat {
  folder: string;
  title: string;
  files: number;
  bytes: number;
  parts: number;
  detached: boolean;
  url: string;
}

export interface ChatRef {
  type: "selfchat" | "channel" | "chat" | "user";
  id: string;
  access_hash?: number;
  title?: string;
  account?: string;
}

export interface SyncChat {
  chat: ChatRef;
  title: string;
  enabled: boolean;
  synced_at: number;
  imported_count: number;
}

export interface MountTools {
  winfsp_installed: boolean;
  rclone_available: boolean;
}

export interface LoginState {
  step: "idle" | "qr" | "code" | "password";
  qr_svg: string | null;
  phone: string | null;
  password_hint: string | null;
  error: string | null;
}

export interface Snapshot {
  config: AppConfig;
  signed_in: boolean;
  login: LoginState;
  tools: MountTools;
  used_letters: string[];
  drives: DriveHealth[];
  active_drive_id: string | null;
  index_rev: number;
  stats: IndexStats;
  media: MediaStat[];
  channels: ChannelStat[];
  sync_chats: SyncChat[];
  queue: QueueItem[];
  telemetry: Telemetry;
  flood_wait_seconds: number;
  reduced_motion: boolean;
  data_dir: string;
  sandbox: boolean;
  app_version: string;
}

export interface FileNode {
  path: string;
  type: "dir" | "file";
  size: number;
  mtime: number;
  parts?: unknown[];
  pending?: string;
  trashed_from?: string;
}

export interface Dialog {
  chat: ChatRef;
  title: string;
  last_message_at: number;
}

export interface DiscoveredDrive {
  tag: string;
  suggested_label: string;
  channels: ChatRef[];
  account_id: string | null;
}

export interface CleanupReport {
  removed_namespaces: number;
  freed_bytes: number;
  kept_dirty: number;
}

export interface EngineEvent {
  level: "info" | "success" | "warning" | "error";
  message: string;
  drive_id: string | null;
}

export interface NewDrive {
  label: string;
  letter: string;
  color: string;
  account_id?: string;
  passphrase?: string;
  mount_now: boolean;
}

export type DrivePatch = Partial<
  Pick<
    DriveProfile,
    | "label"
    | "letter"
    | "color"
    | "cache_enabled"
    | "cache_size_gb"
    | "part_size_mib"
    | "mount_engine"
    | "auto_mount"
    | "encryption_enabled"
  >
> & { passphrase?: string };

export type SettingsPatch = Partial<
  Pick<AppConfig, "theme" | "start_on_login" | "check_updates" | "auto_sync_interval_min" | "max_concurrent_uploads">
>;

export interface UpdateInfo {
  version: string;
  /** False for the portable version, which the user replaces by hand. */
  can_install: boolean;
  url: string;
}
