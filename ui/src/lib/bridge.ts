import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppConfig,
  AuthState,
  CleanupReport,
  DialogSummary,
  DriveNode,
  EngineSnapshot,
} from "./types";

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

// ── Browser-only mock backend for safe offline UI preview/testing ──
const now = () => Date.now();

function createMockQrSvg(): string {
  // Clean deterministic decorative QR placeholder for browser preview (Rust backend renders real SVG).
  const size = 21;
  const cells: string[] = [];
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const inFinder =
        (x < 7 && y < 7) || (x >= size - 7 && y < 7) || (x < 7 && y >= size - 7);
      const finderBorder =
        inFinder &&
        ((x === 0 || x === 6 || y === 0 || y === 6 || x === size - 1 || x === size - 7 || y === size - 1 || y === size - 7) ||
          ((x >= 2 && x <= 4 && y >= 2 && y <= 4) ||
            (x >= size - 5 && x <= size - 3 && y >= 2 && y <= 4) ||
            (x >= 2 && x <= 4 && y >= size - 5 && y <= size - 3)));
      const pseudo = ((x * 31 + y * 17 + x * y) % 7) < 3;
      if (finderBorder || (!inFinder && pseudo)) {
        cells.push(`<rect x="${x + 1}" y="${y + 1}" width="1" height="1" rx="0.15" />`);
      }
    }
  }
  return `<svg viewBox="0 0 ${size + 2} ${size + 2}" width="184" height="184" fill="#171717" xmlns="http://www.w3.org/2000/svg"><rect width="${size + 2}" height="${size + 2}" fill="#ffffff" rx="1"/>${cells.join("")}</svg>`;
}

const mockNodes: DriveNode[] = [
  { path: "/Videos", type: "dir", size: 0, parts: [], mtime: now() - 3600_000, ctime: now() - 86400_000 },
  { path: "/Backups", type: "dir", size: 0, parts: [], mtime: now() - 7200_000, ctime: now() - 172800_000 },
  { path: "/Projects", type: "dir", size: 0, parts: [], mtime: now() - 600_000, ctime: now() - 259200_000 },
  { path: "/Photos", type: "dir", size: 0, parts: [], mtime: now() - 120_000_000, ctime: now() - 345600_000 },
  { path: "/Telegram", type: "dir", size: 0, parts: [], mtime: now() - 900_000, ctime: now() - 400000_000 },
  {
    path: "/Videos/product-launch-4k.mkv",
    type: "file",
    size: 4_120_000_000,
    parts: [
      { msg_id: 10, size: 1_992_294_400, chat: { type: "channel", id: "1002", title: "Videos" }, owned: true, encrypted: false },
      { msg_id: 11, size: 1_992_294_400, chat: { type: "channel", id: "1002", title: "Videos" }, owned: true, encrypted: false },
      { msg_id: 12, size: 135_411_200, chat: { type: "channel", id: "1002", title: "Videos" }, owned: true, encrypted: false },
    ],
    mtime: now() - 3600_000,
    ctime: now() - 7200_000,
  },
  {
    path: "/Videos/drone-coastline.mp4",
    type: "file",
    size: 730_000_000,
    parts: [{ msg_id: 20, size: 730_000_000, chat: { type: "channel", id: "1002", title: "Videos" }, owned: true, encrypted: false }],
    mtime: now() - 14400_000,
    ctime: now() - 18000_000,
  },
  {
    path: "/Backups/workstation-2026-12.tar.zst",
    type: "file",
    size: 5_420_000_000,
    parts: [
      { msg_id: 30, size: 1_992_294_400, chat: { type: "channel", id: "1003", title: "Backups" }, owned: true, encrypted: true },
      { msg_id: 31, size: 1_992_294_400, chat: { type: "channel", id: "1003", title: "Backups" }, owned: true, encrypted: true },
      { msg_id: 32, size: 1_435_411_200, chat: { type: "channel", id: "1003", title: "Backups" }, owned: true, encrypted: true },
    ],
    mtime: now() - 5400_000,
    ctime: now() - 8000_000,
  },
  {
    path: "/Backups/notes-vault.7z",
    type: "file",
    size: 780_000_000,
    parts: [{ msg_id: 40, size: 780_000_000, chat: { type: "channel", id: "1003", title: "Backups" }, owned: true, encrypted: true }],
    mtime: now() - 86400_000,
    ctime: now() - 90000_000,
  },
  {
    path: "/Projects/telegram-drive-spec.pdf",
    type: "file",
    size: 14_200_000,
    parts: [{ msg_id: 60, size: 14_200_000, chat: { type: "channel", id: "1004", title: "Projects" }, owned: true, encrypted: false }],
    mtime: now() - 600_000,
    ctime: now() - 1200_000,
  },
  {
    path: "/Projects/rust-workspace-snapshot.tar.gz",
    type: "file",
    size: 1_105_000_000,
    parts: [{ msg_id: 62, size: 1_105_000_000, chat: { type: "channel", id: "1004", title: "Projects" }, owned: true, encrypted: false }],
    mtime: now() - 1800_000,
    ctime: now() - 3600_000,
  },
  {
    path: "/Photos/kyoto-autumn-raws.zip",
    type: "file",
    size: 420_000_000,
    parts: [{ msg_id: 50, size: 420_000_000, chat: { type: "channel", id: "1001", title: "Photos" }, owned: true, encrypted: false }],
    mtime: now() - 172800_000,
    ctime: now() - 180000_000,
  },
  {
    path: "/Telegram/Saved Messages",
    type: "dir",
    size: 0,
    parts: [],
    mtime: now() - 900_000,
    ctime: now() - 900_000,
  },
  {
    path: "/Telegram/Saved Messages/architecture-notes.md",
    type: "file",
    size: 18_432,
    parts: [{ msg_id: 99, size: 18_432, chat: { type: "selfchat", id: "self", title: "Saved Messages" }, owned: false, encrypted: false }],
    mtime: now() - 900_000,
    ctime: now() - 900_000,
  },
];

const mockDialogs: DialogSummary[] = [
  { chat: { type: "selfchat", id: "self", title: "Saved Messages" }, title: "Saved Messages", media_count_hint: 48, last_message_at: now() - 120_000 },
  { chat: { type: "channel", id: "2001", title: "Camera Roll Backup" }, title: "Camera Roll Backup", media_count_hint: 312, last_message_at: now() - 3_600_000 },
  { chat: { type: "channel", id: "2002", title: "Design Assets" }, title: "Design Assets", media_count_hint: 84, last_message_at: now() - 86_400_000 },
  { chat: { type: "chat", id: "3001", title: "Dev Team Drops" }, title: "Dev Team Drops", media_count_hint: 29, last_message_at: now() - 7_200_000 },
];

const mockHistory = Array.from({ length: 32 }, (_, i) => ({
  ts_ms: now() - (32 - i) * 1000,
  upload_bps: Math.round((11 + 6.5 * Math.abs(Math.sin(i * 0.32)) + 2.4 * Math.abs(Math.cos(i * 0.72))) * 1024 * 1024),
  download_bps: Math.round((5.2 + 4.8 * Math.abs(Math.sin(i * 0.25 + 0.9))) * 1024 * 1024),
  latency_ms: Math.round(21 + 10 * Math.abs(Math.sin(i * 0.4))),
}));

const mockState: EngineSnapshot = {
  config: {
    theme: "dark",
    drive_letter: "T",
    drive_label: "TelegramDrive",
    mount_engine: "auto",
    cache_enabled: false,
    cache_size_gb: 10,
    part_size_mib: 1900,
    encryption_enabled: true,
    auto_mount: true,
    start_on_login: false,
    auto_sync_interval_min: 15,
    webdav_port: 0,
    auto_retry_flood_wait: true,
    max_concurrent_uploads: 2,
    api_id: 2489104,
    has_api_hash: true,
    cache_dir: null,
    account_mode: "segregated",
    accounts: [
      {
        id: "acc-personal",
        label: "Personal Telegram",
        phone: "+91 ••••• •••42",
        api_id: 2489104,
        has_api_hash: true,
        connected: true,
        color: "emerald",
        created_at_ms: now() - 86400_000 * 30,
      },
      {
        id: "acc-work",
        label: "Work Telegram",
        phone: "+1 ••• ••• ••89",
        api_id: 3918274,
        has_api_hash: true,
        connected: true,
        color: "sky",
        created_at_ms: now() - 86400_000 * 12,
      },
    ],
  },
  auth: {
    status: "signedin",
    user_name: "Vaibhav",
    phone: "+91 ••••• •••42",
    qr_svg: null,
    password_hint: null,
    error: null,
    backend: "Telegram MTProto (Sandbox)",
    has_api_credentials: true,
  },
  mounter: {
    mounted: true,
    letter: "T",
    mode: "rclone + WinFsp (Sandbox)",
    winfsp_installed: false,
    rclone_available: true,
    sandbox_mode: true,
    warning: "WinFsp is not installed — using fallback mode (50 MB limit per file) until WinFsp is installed.",
  },
  free_letters: "EFGHIJKLMNOPQRSTUVWXYZ".split(""),
  system_used_letters: ["A", "B", "C", "D"],
  webdav_port: 49218,
  stats: {
    files: 8,
    folders: 5,
    bytes: 12_589_218_432,
    multipart_files: 2,
    total_parts: 12,
    active_channels: 4,
    detached_channels: 1,
  },
  media_stats: [
    { id: "photos", label: "Photos", files: 1, bytes: 420_000_000, chunks: 1 },
    { id: "videos", label: "Videos", files: 2, bytes: 4_850_000_000, chunks: 4 },
    { id: "music", label: "Music", files: 0, bytes: 0, chunks: 0 },
    { id: "documents", label: "Documents", files: 2, bytes: 14_218_432, chunks: 2 },
    { id: "archives", label: "Archives", files: 3, bytes: 7_305_000_000, chunks: 5 },
    { id: "programs", label: "Programs", files: 0, bytes: 0, chunks: 0 },
  ],
  channels: [
    { folder: "/Backups", title: "Backups", files: 2, bytes: 6_200_000_000, parts: 4, detached: false },
    { folder: "/Videos", title: "Videos", files: 2, bytes: 4_850_000_000, parts: 4, detached: false },
    { folder: "/Projects", title: "Projects", files: 2, bytes: 1_119_200_000, parts: 2, detached: false },
    { folder: "/Photos", title: "Photos", files: 1, bytes: 420_000_000, parts: 1, detached: false },
    { folder: "/Old Archive", title: "Old Archive", files: 3, bytes: 890_000_000, parts: 3, detached: true },
  ],
  detached_channels: [
    {
      path: "/Old Archive",
      title: "Old Archive",
      chat: { type: "channel", id: "1005", title: "Old Archive" },
      last_msg_id: 120,
      detached: true,
      updated_at: now() - 3600_000,
    },
  ],
  drives: [
    {
      drive: {
        id: "drive-personal",
        letter: "T",
        label: "Personal",
        marker_tag: "#td-personal",
        color: "emerald",
        account_id: "acc-personal",
        mount_engine: "auto",
        cache_enabled: false,
        cache_size_gb: 10,
        part_size_mib: 1900,
        encryption_enabled: true,
        auto_mount: true,
        created_at_ms: now() - 86400_000 * 14,
      },
      mounted: true,
      status: "healthy",
      latency_ms: 19,
      uptime_pct: 99.9,
      files: 8,
      folders: 5,
      bytes: 12_589_218_432,
      parts: 12,
      channels: 4,
      active_uploads: 0,
      conflicts: 0,
      upload_bps: 4_200_000,
      download_bps: 8_100_000,
      sparkline: mockHistory.map((h) => h.latency_ms),
      mode: "rclone + WinFsp",
    },
    {
      drive: {
        id: "drive-studio",
        letter: "U",
        label: "Studio Media",
        marker_tag: "#td-studio",
        color: "sky",
        account_id: "acc-work",
        mount_engine: "auto",
        cache_enabled: true,
        cache_size_gb: 25,
        part_size_mib: 1900,
        encryption_enabled: false,
        auto_mount: true,
        created_at_ms: now() - 86400_000 * 7,
      },
      mounted: true,
      status: "syncing",
      latency_ms: 26,
      uptime_pct: 99.6,
      files: 24,
      folders: 6,
      bytes: 8_420_000_000,
      parts: 19,
      channels: 3,
      active_uploads: 1,
      conflicts: 0,
      upload_bps: 18_400_000,
      download_bps: 5_200_000,
      sparkline: mockHistory.map((h) => h.latency_ms + 7),
      mode: "rclone + WinFsp",
    },
    {
      drive: {
        id: "drive-backups",
        letter: "V",
        label: "Cold Backups",
        marker_tag: "#td-backups",
        color: "amber",
        account_id: null,
        mount_engine: "auto",
        cache_enabled: false,
        cache_size_gb: 10,
        part_size_mib: 1000,
        encryption_enabled: true,
        auto_mount: false,
        created_at_ms: now() - 86400_000 * 3,
      },
      mounted: true,
      status: "degraded",
      latency_ms: 42,
      uptime_pct: 96.8,
      files: 11,
      folders: 3,
      bytes: 19_600_000_000,
      parts: 14,
      channels: 2,
      active_uploads: 0,
      conflicts: 1,
      upload_bps: 0,
      download_bps: 1_800_000,
      sparkline: mockHistory.map((h) => h.latency_ms + 18),
      mode: "rclone + WinFsp",
    },
  ],
  merge_queue: [
    {
      id: "mq-1",
      drive_id: "drive-personal",
      drive_letter: "T",
      file_name: "kyoto-autumn-raws.zip",
      path: "/Photos/kyoto-autumn-raws.zip",
      channel: "Photos",
      status: "merged",
      done_bytes: 420_000_000,
      total_bytes: 420_000_000,
      current_part: 1,
      total_parts: 1,
      speed_bps: 0,
      conflict_reason: null,
      updated_at_ms: now() - 190_000,
    },
    {
      id: "mq-2",
      drive_id: "drive-studio",
      drive_letter: "U",
      file_name: "product-launch-4k.mkv",
      path: "/Videos/product-launch-4k.mkv",
      channel: "Videos",
      status: "uploading",
      done_bytes: 2_840_000_000,
      total_bytes: 4_120_000_000,
      current_part: 2,
      total_parts: 3,
      speed_bps: 18_400_000,
      conflict_reason: null,
      updated_at_ms: now() - 4_000,
    },
    {
      id: "mq-3",
      drive_id: "drive-backups",
      drive_letter: "V",
      file_name: "workstation-2026-12.tar.zst",
      path: "/Backups/workstation-2026-12.tar.zst",
      channel: "Backups",
      status: "conflict",
      done_bytes: 3_680_000_000,
      total_bytes: 5_420_000_000,
      current_part: 2,
      total_parts: 3,
      speed_bps: 0,
      conflict_reason: "Remote file updated on another PC",
      updated_at_ms: now() - 32_000,
    },
    {
      id: "mq-4",
      drive_id: "drive-studio",
      drive_letter: "U",
      file_name: "soundtrack-master.wav",
      path: "/Music/soundtrack-master.wav",
      channel: "Music",
      status: "queued",
      done_bytes: 0,
      total_bytes: 340_000_000,
      current_part: 0,
      total_parts: 1,
      speed_bps: 0,
      conflict_reason: null,
      updated_at_ms: now() - 60_000,
    },
  ],
  telemetry: {
    upload_bps: mockHistory[mockHistory.length - 1].upload_bps,
    download_bps: mockHistory[mockHistory.length - 1].download_bps,
    latency_ms: mockHistory[mockHistory.length - 1].latency_ms,
    history: mockHistory,
    active: [
      {
        id: "tx-1",
        kind: "upload",
        name: "workstation-2026-12.tar.zst",
        path: "/Backups/workstation-2026-12.tar.zst",
        done_bytes: 3_680_000_000,
        total_bytes: 5_420_000_000,
        current_part: 2,
        total_parts: 3,
        speed_bps: 18_400_000,
        started_at_ms: now() - 142_000,
        channel: "Backups",
      },
      {
        id: "tx-2",
        kind: "download",
        name: "product-launch-4k.mkv",
        path: "/Videos/product-launch-4k.mkv",
        done_bytes: 1_240_000_000,
        total_bytes: 4_120_000_000,
        current_part: 1,
        total_parts: 3,
        speed_bps: 11_200_000,
        started_at_ms: now() - 68_000,
        channel: "Videos",
      },
    ],
    failed: [
      {
        id: "fail-1",
        name: "camera-dump-raw.tar",
        path: "/Photos/camera-dump-raw.tar",
        done_bytes: 412_000_000,
        total_bytes: 1_890_000_000,
        error: "FloodWait expired after max retries",
        at_ms: now() - 400_000,
      },
    ],
    completed: [
      {
        id: "done-1",
        kind: "upload",
        name: "kyoto-autumn-raws.zip",
        total_bytes: 420_000_000,
        parts: 1,
        duration_ms: 24_800,
        finished_at_ms: now() - 190_000,
        channel: "Photos",
      },
      {
        id: "done-2",
        kind: "download",
        name: "rust-workspace-snapshot.tar.gz",
        total_bytes: 1_105_000_000,
        parts: 1,
        duration_ms: 52_100,
        finished_at_ms: now() - 820_000,
        channel: "Projects",
      },
    ],
  },
  flood_wait: { active_until_ms: 0, last_wait_seconds: 0, total_events: 0 },
  uptime_seconds: 1842,
  reduced_motion: false,
  data_dir: "C:\\Users\\vaibh\\AppData\\Local\\TelegramDrive",
  last_sync_at_ms: now() - 48_000,
  banner: {
    tone: "warning",
    title: "WinFsp not detected",
    message:
      "Fallback Windows WebDAV mode caps individual files at 50 MB. Install WinFsp for unlimited multi-part file sizes.",
  },
};

function recomputeStats() {
  const files = mockNodes.filter((n) => n.type === "file");
  const folders = mockNodes.filter((n) => n.type === "dir");
  mockState.stats.files = files.length;
  mockState.stats.folders = folders.length;
  mockState.stats.bytes = files.reduce((s, n) => s + n.size, 0);
  mockState.stats.total_parts = files.reduce((s, n) => s + Math.max(1, n.parts.length), 0);
  mockState.stats.multipart_files = files.filter((n) => n.parts.length > 1).length;
  mockState.stats.active_channels = mockState.channels.filter((c) => !c.detached).length;
  mockState.stats.detached_channels = mockState.detached_channels.length;
}

export const api = {
  isTauri: isTauriRuntime,

  async getSnapshot(): Promise<EngineSnapshot> {
    if (isTauriRuntime()) return invoke<EngineSnapshot>("get_snapshot");
    recomputeStats();
    return structuredClone(mockState);
  },

  async subscribeSnapshot(cb: (snap: EngineSnapshot) => void): Promise<() => void> {
    if (isTauriRuntime()) {
      const unlisten: UnlistenFn = await listen<EngineSnapshot>("engine-snapshot", (e) => cb(e.payload));
      return unlisten;
    }
    let tick = 32;
    const timer = window.setInterval(() => {
      tick++;
      if (mockState.mounter.mounted) {
        mockState.uptime_seconds++;
        const up = Math.round((12 + 6.5 * Math.abs(Math.sin(tick * 0.34)) + 2.6 * Math.abs(Math.cos(tick * 0.75))) * 1024 * 1024);
        const down = Math.round((5.4 + 4.9 * Math.abs(Math.sin(tick * 0.27 + 0.9))) * 1024 * 1024);
        const lat = Math.round(20 + 10 * Math.abs(Math.sin(tick * 0.42)));
        mockState.telemetry.upload_bps = up;
        mockState.telemetry.download_bps = down;
        mockState.telemetry.latency_ms = lat;
        mockState.telemetry.history.push({ ts_ms: now(), upload_bps: up, download_bps: down, latency_ms: lat });
        if (mockState.telemetry.history.length > 32) mockState.telemetry.history.shift();
        for (const tx of mockState.telemetry.active) {
          tx.done_bytes = (tx.done_bytes + 42_000_000) % Math.max(1, tx.total_bytes);
          tx.current_part = Math.max(1, Math.min(tx.total_parts, Math.ceil((tx.done_bytes / tx.total_bytes) * tx.total_parts)));
          tx.speed_bps = tx.kind === "upload" ? up : down;
        }
        for (const mq of mockState.merge_queue) {
          if (mq.status === "uploading") {
            mq.done_bytes = (mq.done_bytes + 42_000_000) % Math.max(1, mq.total_bytes);
            mq.current_part = Math.max(1, Math.min(mq.total_parts, Math.ceil((mq.done_bytes / mq.total_bytes) * mq.total_parts)));
            mq.speed_bps = up;
            mq.updated_at_ms = now();
          }
        }
        mockState.drives.forEach((d, i) => {
          d.latency_ms = lat + i * 7;
          d.sparkline.push(d.latency_ms);
          if (d.sparkline.length > 32) d.sparkline.shift();
          d.upload_bps = d.mounted && d.active_uploads > 0 ? Math.round(up / (i + 1)) : 0;
          d.download_bps = d.mounted ? Math.round(down / (i + 2)) : 0;
        });
      } else {
        mockState.telemetry.upload_bps = 0;
        mockState.telemetry.download_bps = 0;
        mockState.telemetry.history.push({ ts_ms: now(), upload_bps: 0, download_bps: 0, latency_ms: mockState.telemetry.latency_ms });
        if (mockState.telemetry.history.length > 32) mockState.telemetry.history.shift();
      }
      cb(structuredClone(mockState));
    }, 1000);
    return () => window.clearInterval(timer);
  },

  async mountDrive(): Promise<string> {
    if (isTauriRuntime()) return invoke<string>("mount_drive");
    mockState.mounter.mounted = true;
    mockState.mounter.letter = mockState.config.drive_letter;
    if (mockState.drives[0]) {
      mockState.drives[0].mounted = true;
      mockState.drives[0].status = mockState.drives[0].conflicts > 0 ? "degraded" : mockState.drives[0].active_uploads > 0 ? "syncing" : "healthy";
    }
    return mockState.config.drive_letter;
  },

  async unmountDrive(): Promise<void> {
    if (isTauriRuntime()) return invoke<void>("unmount_drive");
    mockState.mounter.mounted = false;
    mockState.mounter.letter = null;
    if (mockState.drives[0]) {
      mockState.drives[0].mounted = false;
      mockState.drives[0].status = mockState.drives[0].conflicts > 0 ? "degraded" : "idle";
    }
  },

  async openInExplorer(): Promise<void> {
    if (isTauriRuntime()) return invoke<void>("open_in_explorer");
  },

  async updateConfig(patch: Partial<AppConfig> & { api_hash?: string }): Promise<AppConfig> {
    if (isTauriRuntime()) return invoke<AppConfig>("update_config", { patch });
    const { api_hash, ...rest } = patch;
    Object.assign(mockState.config, rest);
    if (api_hash && api_hash.trim()) mockState.config.has_api_hash = true;
    if (mockState.mounter.mounted && rest.drive_letter) {
      mockState.mounter.letter = rest.drive_letter;
    }
    return structuredClone(mockState.config);
  },

  async listFolder(path: string): Promise<DriveNode[]> {
    if (isTauriRuntime()) return invoke<DriveNode[]>("list_folder", { path });
    const norm = path === "/" ? "/" : path.replace(/\/+$/, "");
    const prefix = norm === "/" ? "/" : `${norm}/`;
    return mockNodes
      .filter((n) => {
        if (!n.path.startsWith(prefix) || n.path === norm) return false;
        const rest = n.path.slice(prefix.length);
        return !rest.includes("/");
      })
      .sort((a, b) => (a.type === b.type ? a.path.localeCompare(b.path) : a.type === "dir" ? -1 : 1));
  },

  async searchFiles(query: string): Promise<DriveNode[]> {
    if (isTauriRuntime()) return invoke<DriveNode[]>("search_files", { query });
    const q = query.trim().toLowerCase();
    if (!q) return [];
    return mockNodes.filter((n) => n.path.toLowerCase().includes(q));
  },

  async createFolder(path: string): Promise<DriveNode> {
    if (isTauriRuntime()) return invoke<DriveNode>("create_folder", { path });
    const clean = path.startsWith("/") ? path : `/${path}`;
    const node: DriveNode = { path: clean, type: "dir", size: 0, parts: [], mtime: now(), ctime: now() };
    mockNodes.push(node);
    const title = clean.split("/")[1];
    if (title && !mockState.channels.some((c) => c.title === title)) {
      mockState.channels.push({ folder: `/${title}`, title, files: 0, bytes: 0, parts: 0, detached: false });
    }
    recomputeStats();
    return node;
  },

  async deletePath(path: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>("delete_path", { path });
    const idx = mockNodes.findIndex((n) => n.path === path);
    if (idx >= 0) mockNodes.splice(idx, 1);
    const ch = mockState.channels.find((c) => c.folder === path);
    if (ch) {
      ch.detached = true;
      mockState.detached_channels.push({
        path: ch.folder,
        title: ch.title,
        chat: { type: "channel", id: String(1000 + Math.floor(Math.random() * 999)), title: ch.title },
        last_msg_id: 0,
        detached: true,
        updated_at: now(),
      });
    }
    recomputeStats();
  },

  async restoreChannel(folder_path: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>("restore_channel", { folderPath: folder_path });
    mockState.detached_channels = mockState.detached_channels.filter((d) => d.path !== folder_path);
    const ch = mockState.channels.find((c) => c.folder === folder_path);
    if (ch) ch.detached = false;
    if (!mockNodes.some((n) => n.path === folder_path)) {
      mockNodes.push({ path: folder_path, type: "dir", size: 0, parts: [], mtime: now(), ctime: now() });
    }
    recomputeStats();
  },

  async listDialogs(): Promise<DialogSummary[]> {
    if (isTauriRuntime()) return invoke<DialogSummary[]>("list_dialogs");
    return structuredClone(mockDialogs);
  },

  async syncDialog(chat_id: string): Promise<number> {
    if (isTauriRuntime()) return invoke<number>("sync_dialog", { chatId: chat_id });
    mockState.last_sync_at_ms = now();
    return 3;
  },

  async cancelTransfer(id: string): Promise<boolean> {
    if (isTauriRuntime()) return invoke<boolean>("cancel_transfer", { id });
    const i = mockState.telemetry.active.findIndex((t) => t.id === id);
    if (i >= 0) {
      mockState.telemetry.active.splice(i, 1);
      return true;
    }
    return false;
  },

  async dismissFailure(id: string): Promise<boolean> {
    if (isTauriRuntime()) return invoke<boolean>("dismiss_failure", { id });
    const i = mockState.telemetry.failed.findIndex((t) => t.id === id);
    if (i >= 0) {
      mockState.telemetry.failed.splice(i, 1);
      return true;
    }
    return false;
  },

  async cleanupCache(): Promise<CleanupReport> {
    if (isTauriRuntime()) return invoke<CleanupReport>("cleanup_cache");
    return { removed_namespaces: 2, freed_bytes: 148_900_000, kept_dirty: 0, skipped_uncertain: 0 };
  },

  async installMountDeps(): Promise<string> {
    if (isTauriRuntime()) return invoke<string>("install_mount_deps");
    return "WinFsp & rclone installer runs inside the Windows desktop app.";
  },

  async startQrLogin(): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("start_qr_login");
    mockState.auth.status = "qrpending";
    mockState.auth.qr_svg = createMockQrSvg();
    return structuredClone(mockState.auth);
  },

  async sendLoginCode(phone: string): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("send_login_code", { phone });
    mockState.auth.status = "codepending";
    mockState.auth.phone = phone;
    return structuredClone(mockState.auth);
  },

  async verifyLoginCode(code: string): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("verify_login_code", { code });
    mockState.auth.status = "signedin";
    mockState.auth.user_name = "Vaibhav";
    return structuredClone(mockState.auth);
  },

  async verify2faPassword(password: string): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("verify_2fa_password", { password });
    mockState.auth.status = "signedin";
    mockState.auth.user_name = "Vaibhav";
    return structuredClone(mockState.auth);
  },

  async saveApiCredentials(api_id: number, api_hash: string): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("save_api_credentials", { apiId: api_id, apiHash: api_hash });
    mockState.config.api_id = api_id;
    mockState.config.has_api_hash = true;
    mockState.auth.has_api_credentials = true;
    return structuredClone(mockState.auth);
  },

  async completeSandboxLogin(user_name: string): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("complete_sandbox_login", { userName: user_name });
    mockState.auth.status = "signedin";
    mockState.auth.user_name = user_name;
    mockState.auth.qr_svg = null;
    return structuredClone(mockState.auth);
  },

  async signOut(): Promise<AuthState> {
    if (isTauriRuntime()) return invoke<AuthState>("sign_out");
    mockState.mounter.mounted = false;
    mockState.mounter.letter = null;
    mockState.auth.status = "signedout";
    mockState.auth.user_name = null;
    return structuredClone(mockState.auth);
  },

  async createDrive(
    label: string,
    letter: string,
    color: "emerald" | "sky" | "amber" | "violet" | "rose",
    account_id: string | null = null
  ) {
    if (isTauriRuntime()) return invoke("create_drive", { label, letter, color, accountId: account_id });
    const id = `drive-${Date.now()}`;
    const cleanLetter = letter.toUpperCase().slice(0, 1);
    const profile = {
      id,
      letter: cleanLetter,
      label,
      marker_tag: `#td-${label.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`,
      color,
      account_id,
      mount_engine: "auto" as const,
      cache_enabled: false,
      cache_size_gb: 10,
      part_size_mib: 1900,
      encryption_enabled: false,
      auto_mount: true,
      created_at_ms: now(),
    };
    mockState.drives.push({
      drive: profile,
      mounted: true,
      status: "healthy",
      latency_ms: 21,
      uptime_pct: 100.0,
      files: 0,
      folders: 0,
      bytes: 0,
      parts: 0,
      channels: 0,
      active_uploads: 0,
      conflicts: 0,
      upload_bps: 0,
      download_bps: 0,
      sparkline: Array.from({ length: 32 }, () => 21),
      mode: "rclone + WinFsp (Sandbox)",
    });
    return profile;
  },

  async addAccount(
    label: string,
    phone: string,
    api_id: number,
    color: "emerald" | "sky" | "amber" | "violet" | "rose"
  ) {
    if (isTauriRuntime()) return invoke("add_account", { label, phone, apiId: api_id, color });
    const acc = {
      id: `acc-${Date.now()}`,
      label,
      phone,
      api_id,
      has_api_hash: api_id > 0,
      connected: true,
      color,
      created_at_ms: now(),
    };
    mockState.config.accounts.push(acc);
    return acc;
  },

  async removeAccount(account_id: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>("remove_account", { accountId: account_id });
    if (mockState.config.accounts.length <= 1) return;
    mockState.config.accounts = mockState.config.accounts.filter((a) => a.id !== account_id);
    for (const d of mockState.drives) {
      if (d.drive.account_id === account_id) d.drive.account_id = null;
    }
  },

  async setAccountMode(mode: "segregated" | "pooled"): Promise<void> {
    if (isTauriRuntime()) return invoke<void>("set_account_mode", { mode });
    mockState.config.account_mode = mode;
  },

  async toggleDriveMount(drive_id: string): Promise<boolean> {
    if (isTauriRuntime()) return invoke<boolean>("toggle_drive_mount", { driveId: drive_id });
    const d = mockState.drives.find((x) => x.drive.id === drive_id);
    if (!d) return false;
    d.mounted = !d.mounted;
    if (d.conflicts > 0) d.status = "degraded";
    else if (d.mounted && d.active_uploads > 0) d.status = "syncing";
    else d.status = d.mounted ? "healthy" : "idle";
    if (drive_id === "drive-personal") {
      mockState.mounter.mounted = d.mounted;
      mockState.mounter.letter = d.mounted ? d.drive.letter : null;
    }
    return d.mounted;
  },

  async resolveQueueItem(id: string, resolution: "keep-both" | "replace" | "retry"): Promise<boolean> {
    if (isTauriRuntime()) return invoke<boolean>("resolve_queue_item", { id, resolution });
    const item = mockState.merge_queue.find((q) => q.id === id);
    if (!item) return false;
    if (resolution === "retry") {
      item.status = "uploading";
      item.conflict_reason = null;
    } else {
      item.status = "merged";
      item.conflict_reason = null;
      item.done_bytes = item.total_bytes;
      item.current_part = item.total_parts;
    }
    item.updated_at_ms = now();
    // Recompute drive health counts immediately
    for (const d of mockState.drives) {
      d.active_uploads = mockState.merge_queue.filter((q) => q.drive_id === d.drive.id && q.status === "uploading").length;
      d.conflicts = mockState.merge_queue.filter((q) => q.drive_id === d.drive.id && q.status === "conflict").length;
      if (d.conflicts > 0) {
        d.status = "degraded";
        d.uptime_pct = 96.8;
      } else if (d.mounted && d.active_uploads > 0) {
        d.status = "syncing";
        d.uptime_pct = 99.6;
      } else {
        d.status = d.mounted ? "healthy" : "idle";
        d.uptime_pct = 99.9;
      }
    }
    return true;
  },
};
