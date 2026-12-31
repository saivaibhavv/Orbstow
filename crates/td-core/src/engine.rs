use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{broadcast, RwLock};

use crate::config::{should_reduce_motion, AppConfig};
use crate::crypto::ChunkCipher;
use crate::drives::{DriveHealthSnapshot, DriveProfile, MergeQueueItem, QueueItemStatus, TelegramAccount};
use crate::error::{TdError, TdResult};
use crate::folders::FolderCoordinator;
use crate::index::{
    ChannelEntry, ChannelStorageStat, FilePart, IndexStats, IndexStore, Node, SyncChatEntry,
};
use crate::mount::{cleanup_old_vfs_cache, CleanupReport, Mounter, MounterStatus};
use crate::storage::{DialogSummary, FloodWaitState, MemoryStorage, StorageBackend};
use crate::telemetry::{ActiveTransfer, TelemetrySnapshot, TelemetryStore};
use crate::util::{categorize_file, key_of, now_ms, safe_windows_name, TELEGRAM_ROOT_FOLDER};
use crate::webdav::{DriveServerState, RunningWebDav};

#[derive(Debug, Error)]
#[error("{0}")]
pub struct EngineCommandError(pub String);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthStatus {
    SignedOut,
    Connecting,
    QrPending,
    CodePending,
    PasswordPending,
    SignedIn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthState {
    pub status: AuthStatus,
    pub user_name: Option<String>,
    pub phone: Option<String>,
    pub qr_svg: Option<String>,
    pub password_hint: Option<String>,
    pub error: Option<String>,
    pub backend: String,
    pub has_api_credentials: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCategoryStat {
    pub id: String,
    pub label: String,
    pub files: u64,
    pub bytes: u64,
    pub chunks: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub config: AppConfig,
    pub auth: AuthState,
    pub mounter: MounterStatus,
    pub free_letters: Vec<String>,
    pub system_used_letters: Vec<String>,
    pub webdav_port: u16,
    pub stats: IndexStats,
    pub media_stats: Vec<MediaCategoryStat>,
    pub channels: Vec<ChannelStorageStat>,
    pub detached_channels: Vec<ChannelEntry>,
    pub drives: Vec<DriveHealthSnapshot>,
    pub merge_queue: Vec<MergeQueueItem>,
    pub telemetry: TelemetrySnapshot,
    pub flood_wait: FloodWaitState,
    pub uptime_seconds: u64,
    pub reduced_motion: bool,
    pub data_dir: String,
    pub last_sync_at_ms: i64,
    pub banner: Option<BannerNotice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BannerNotice {
    pub tone: String, // "info" | "success" | "warning" | "danger"
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineEvent {
    pub kind: String,
    pub message: String,
    pub ts_ms: i64,
}

pub struct DriveEngine {
    pub data_dir: PathBuf,
    config_path: PathBuf,
    pub config: Arc<RwLock<AppConfig>>,
    pub index: Arc<RwLock<IndexStore>>,
    pub storage: Arc<dyn StorageBackend>,
    memory_handle: Option<MemoryStorage>,
    #[cfg(feature = "telegram")]
    telegram_mgr: Option<Arc<crate::telegram::TelegramManager>>,
    pub folders: Arc<FolderCoordinator>,
    pub telemetry: Arc<Mutex<TelemetryStore>>,
    mounter: Arc<Mutex<Mounter>>,
    webdav: Arc<RwLock<Option<RunningWebDav>>>,
    webdav_token: String,
    pub auth: Arc<RwLock<AuthState>>,
    pub cipher: Arc<RwLock<Option<ChunkCipher>>>,
    started_at_ms: i64,
    mounted_at_ms: Arc<Mutex<Option<i64>>>,
    last_sync_at_ms: Arc<Mutex<i64>>,
    mounted_drives: Arc<Mutex<std::collections::HashSet<String>>>,
    merge_queue: Arc<Mutex<Vec<MergeQueueItem>>>,
    sandbox_mode: bool,
    events: broadcast::Sender<EngineEvent>,
}

impl DriveEngine {
    /// Creates and initializes a `DriveEngine` using an isolated data directory.
    /// When `sandbox_mode` is true, uses `MemoryStorage` pre-seeded with realistic demo data
    /// and simulates virtual mounting without touching real Telegram, network, or Windows drives.
    pub async fn new(data_dir: PathBuf, sandbox_mode: bool) -> TdResult<Self> {
        std::fs::create_dir_all(&data_dir)?;
        let config_path = data_dir.join("config.json");
        let index_path = data_dir.join("index.json");
        let mut cfg = AppConfig::load(&config_path);
        let had_existing = idx_exists_check(&index_path);
        if sandbox_mode && cfg.drives.len() <= 1 {
            let mut work = TelegramAccount::new_default();
            work.id = "acc-work".into();
            work.label = "Work Telegram".into();
            work.phone = "+1 ••• ••• ••89".into();
            work.color = "sky".into();
            cfg.accounts = vec![TelegramAccount::new_default(), work];

            let mut studio = DriveProfile::new_custom(
                "drive-studio".into(),
                "U".into(),
                "Studio Media".into(),
                "sky".into(),
                Some("acc-work".into()),
            );
            studio.encryption_enabled = false;
            studio.auto_mount = true;
            let mut backups = DriveProfile::new_custom(
                "drive-backups".into(),
                "V".into(),
                "Cold Backups".into(),
                "amber".into(),
                None, // Pooled across both accounts
            );
            backups.encryption_enabled = true;
            backups.part_size_mib = 1000;
            cfg.drives = vec![DriveProfile::default_primary(), studio, backups];
            let _ = cfg.save(&config_path);
        }

        let mut idx = IndexStore::new(index_path);
        let loaded = idx.load();
        let _ = had_existing;

        #[cfg(feature = "telegram")]
        let (storage, memory_handle, telegram_mgr): (
            Arc<dyn StorageBackend>,
            Option<MemoryStorage>,
            Option<Arc<crate::telegram::TelegramManager>>,
        ) = if sandbox_mode {
            let mem = MemoryStorage::new();
            mem.seed_sandbox_dialogs();
            if !loaded {
                seed_sandbox_index(&mut idx, &mem);
                let _ = idx.save_now();
            }
            (Arc::new(mem.clone()), Some(mem), None)
        } else {
            let mgr = Arc::new(crate::telegram::TelegramManager::new(
                data_dir.join("telegram.session.json"),
            ));
            let real_storage = Arc::new(crate::telegram::TelegramStorage::new(Arc::clone(&mgr)));
            (real_storage, None, Some(mgr))
        };

        #[cfg(not(feature = "telegram"))]
        let (storage, memory_handle): (Arc<dyn StorageBackend>, Option<MemoryStorage>) = {
            let mem = MemoryStorage::new();
            if sandbox_mode {
                mem.seed_sandbox_dialogs();
                if !loaded {
                    seed_sandbox_index(&mut idx, &mem);
                    let _ = idx.save_now();
                }
            }
            (Arc::new(mem.clone()), Some(mem))
        };

        let index_arc = Arc::new(RwLock::new(idx));
        let folders = Arc::new(FolderCoordinator::new(index_arc.clone(), storage.clone()));
        let telemetry = Arc::new(Mutex::new(TelemetryStore::new()));
        if sandbox_mode {
            seed_sandbox_telemetry(&telemetry);
        }

        let mut token_bytes = [0u8; 24];
        rand::rng().fill_bytes(&mut token_bytes);
        let webdav_token = URL_SAFE_NO_PAD.encode(token_bytes);

        let cache_dir = cfg
            .cache_dir
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("cache"));
        let mounter = Mounter::new(cache_dir, sandbox_mode);
        let auth_state = AuthState {
            status: if sandbox_mode {
                AuthStatus::SignedIn
            } else {
                AuthStatus::SignedOut
            },
            user_name: if sandbox_mode {
                Some("Vaibhav (Sandbox)".to_string())
            } else {
                None
            },
            phone: if sandbox_mode {
                Some("+91 ••••• •••42".to_string())
            } else {
                None
            },
            qr_svg: None,
            password_hint: None,
            error: None,
            backend: storage.backend_name().to_string(),
            has_api_credentials: sandbox_mode
                || (cfg.api_id > 0
                    && cfg
                        .api_hash_secret
                        .as_deref()
                        .map(|s| s.len() >= 16)
                        .unwrap_or(false)),
        };

        let mut initial_mounted = std::collections::HashSet::new();
        if sandbox_mode {
            initial_mounted.insert("drive-personal".into());
            initial_mounted.insert("drive-studio".into());
        }
        let initial_queue = if sandbox_mode {
            seed_sandbox_queue()
        } else {
            Vec::new()
        };

        let (events, _) = broadcast::channel(64);
        let engine = Self {
            data_dir,
            config_path,
            config: Arc::new(RwLock::new(cfg)),
            index: index_arc,
            storage,
            memory_handle,
            #[cfg(feature = "telegram")]
            telegram_mgr,
            folders,
            telemetry,
            mounter: Arc::new(Mutex::new(mounter)),
            webdav: Arc::new(RwLock::new(None)),
            webdav_token,
            auth: Arc::new(RwLock::new(auth_state)),
            cipher: Arc::new(RwLock::new(None)),
            started_at_ms: now_ms(),
            mounted_at_ms: Arc::new(Mutex::new(None)),
            last_sync_at_ms: Arc::new(Mutex::new(if sandbox_mode { now_ms() - 48_000 } else { 0 })),
            mounted_drives: Arc::new(Mutex::new(initial_mounted)),
            merge_queue: Arc::new(Mutex::new(initial_queue)),
            sandbox_mode,
            events,
        };

        engine.start_webdav().await?;

        // Attempt non-blocking session restore on launch in production mode
        #[cfg(feature = "telegram")]
        if !sandbox_mode {
            if let Some(ref mgr) = engine.telegram_mgr {
                let (api_id, api_hash) = {
                    let c = engine.config.read().await;
                    (c.api_id, c.api_hash_secret.clone().unwrap_or_default())
                };
                if api_id > 0 && api_hash.len() >= 16 && mgr.session_exists() {
                    let mgr_c = Arc::clone(mgr);
                    let auth_c = Arc::clone(&engine.auth);
                    tokio::spawn(async move {
                        match mgr_c.check_authorized(api_id, &api_hash).await {
                            Ok(Some(user)) => {
                                let mut a = auth_c.write().await;
                                a.status = AuthStatus::SignedIn;
                                a.user_name = Some(user.name.clone());
                                a.phone = user.phone.clone();
                                a.error = None;
                            }
                            Ok(None) => {
                                let mut a = auth_c.write().await;
                                a.status = AuthStatus::SignedOut;
                            }
                            Err(e) => {
                                let mut a = auth_c.write().await;
                                a.status = AuthStatus::Error;
                                a.error = Some(e.to_string());
                            }
                        }
                    });
                }
            }
        }

        Ok(engine)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    fn emit(&self, kind: &str, message: impl Into<String>) {
        let _ = self.events.send(EngineEvent {
            kind: kind.to_string(),
            message: message.into(),
            ts_ms: now_ms(),
        });
    }

    pub async fn start_webdav(&self) -> TdResult<u16> {
        let mut guard = self.webdav.write().await;
        if let Some(ref srv) = *guard {
            return Ok(srv.port);
        }
        let cfg = self.config.read().await.clone();
        let state = Arc::new(DriveServerState {
            index: self.index.clone(),
            storage: self.storage.clone(),
            folders: self.folders.clone(),
            telemetry: self.telemetry.clone(),
            token: Some(self.webdav_token.clone()),
            drive_label: cfg.drive_label.clone(),
            part_size: Arc::new(RwLock::new(cfg.part_size_bytes())),
            cipher: self.cipher.clone(),
            cancel_tokens: Mutex::new(Default::default()),
            cancelled_paths: Mutex::new(Default::default()),
        });
        let srv = match RunningWebDav::start(cfg.webdav_port, state.clone()).await {
            Ok(s) => s,
            Err(_) if cfg.webdav_port != 0 => RunningWebDav::start(0, state).await?,
            Err(e) => return Err(e),
        };
        let port = srv.port;
        *guard = Some(srv);
        self.emit("webdav", format!("Local WebDAV server ready on 127.0.0.1:{port}"));
        Ok(port)
    }

    pub async fn webdav_port(&self) -> u16 {
        self.webdav.read().await.as_ref().map(|s| s.port).unwrap_or(0)
    }

    pub fn webdav_token(&self) -> &str {
        &self.webdav_token
    }

    pub async fn snapshot(&self) -> EngineSnapshot {
        let cfg = self.config.read().await.redacted();
        let auth = self.auth.read().await.clone();
        let mounter_status = self.mounter.lock().unwrap().status();
        let port = self.webdav_port().await;
        let (stats, media_stats, channels, detached_channels) = {
            let idx = self.index.read().await;
            let detached = idx
                .meta
                .folders
                .values()
                .filter(|e| e.detached)
                .cloned()
                .collect::<Vec<_>>();
            // Compute real media category counts/sizes from indexed files (zero hardcoded mock values)
            let mut buckets: std::collections::BTreeMap<&'static str, (u64, u64, u64)> =
                std::collections::BTreeMap::new();
            for cat in ["Photos", "Videos", "Music", "Documents", "Archives", "Programs", "Other"] {
                buckets.insert(cat, (0, 0, 0));
            }
            for node in idx.all_nodes() {
                if node.is_dir() {
                    continue;
                }
                let cat = categorize_file(&node.path, None);
                let entry = buckets.entry(cat).or_insert((0, 0, 0));
                entry.0 += 1;
                entry.1 += node.size;
                entry.2 += node.parts.len().max(1) as u64;
            }
            let mstats: Vec<MediaCategoryStat> = ["Photos", "Videos", "Music", "Documents", "Archives", "Programs"]
                .iter()
                .map(|&name| {
                    let (files, bytes, chunks) = buckets.get(name).copied().unwrap_or((0, 0, 0));
                    MediaCategoryStat {
                        id: name.to_lowercase(),
                        label: name.to_string(),
                        files,
                        bytes,
                        chunks,
                    }
                })
                .collect();
            (idx.stats(), mstats, idx.channel_stats(), detached)
        };
        let tel = self.telemetry.lock().unwrap().snapshot();
        let flood_wait = self.storage.flood_wait();
        let uptime_seconds = {
            let base = self.mounted_at_ms.lock().unwrap().unwrap_or(self.started_at_ms);
            ((now_ms() - base).max(0) / 1000) as u64
        };
        let last_sync = *self.last_sync_at_ms.lock().unwrap();

        let banner = if flood_wait.remaining_seconds() > 0 {
            Some(BannerNotice {
                tone: "warning".into(),
                title: "Telegram rate limit active".into(),
                message: format!(
                    "Slowing requests automatically for {}s (FloodWait protection).",
                    flood_wait.remaining_seconds()
                ),
            })
        } else if let Some(ref w) = mounter_status.warning {
            Some(BannerNotice {
                tone: "warning".into(),
                title: "WinFsp not detected".into(),
                message: w.clone(),
            })
        } else if matches!(auth.status, AuthStatus::Error) {
            Some(BannerNotice {
                tone: "danger".into(),
                title: "Connection error".into(),
                message: auth
                    .error
                    .clone()
                    .unwrap_or_else(|| "Unable to reach Telegram.".into()),
            })
        } else {
            None
        };

        let is_signed_in = matches!(auth.status, AuthStatus::SignedIn);
        let queue = if is_signed_in {
            self.merge_queue.lock().unwrap().clone()
        } else {
            Vec::new()
        };
        let mounted_set = self.mounted_drives.lock().unwrap().clone();
        // Never expose drives before the user is actually connected to Telegram
        let drives: Vec<DriveHealthSnapshot> = if !is_signed_in {
            Vec::new()
        } else {
            cfg.drives
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let is_mounted = mounted_set.contains(&d.id) || (i == 0 && mounter_status.mounted);
                let active_uploads = queue
                    .iter()
                    .filter(|q| q.drive_id == d.id && q.status == QueueItemStatus::Uploading)
                    .count() as u32;
                let conflicts = queue
                    .iter()
                    .filter(|q| q.drive_id == d.id && q.status == QueueItemStatus::Conflict)
                    .count() as u32;
                let status = if conflicts > 0 {
                    "degraded"
                } else if active_uploads > 0 && is_mounted {
                    "syncing"
                } else if is_mounted {
                    "healthy"
                } else {
                    "idle"
                };
                DriveHealthSnapshot {
                    drive: d.clone(),
                    mounted: is_mounted,
                    status: status.to_string(),
                    latency_ms: if self.sandbox_mode {
                        tel.latency_ms.saturating_add((i as u64) * 7)
                    } else {
                        tel.latency_ms
                    },
                    uptime_pct: if self.sandbox_mode {
                        if conflicts > 0 { 96.8 } else if i == 1 { 99.6 } else { 99.9 }
                    } else if conflicts > 0 {
                        95.0
                    } else if is_mounted {
                        100.0
                    } else {
                        0.0
                    },
                    files: if i == 0 {
                        stats.files
                    } else if self.sandbox_mode {
                        if i == 1 { 24 } else { 11 }
                    } else {
                        0
                    },
                    folders: if i == 0 {
                        stats.folders
                    } else if self.sandbox_mode {
                        if i == 1 { 6 } else { 3 }
                    } else {
                        0
                    },
                    bytes: if i == 0 {
                        stats.bytes
                    } else if self.sandbox_mode {
                        if i == 1 { 8_420_000_000 } else { 19_600_000_000 }
                    } else {
                        0
                    },
                    parts: if i == 0 {
                        stats.total_parts
                    } else if self.sandbox_mode {
                        if i == 1 { 19 } else { 14 }
                    } else {
                        0
                    },
                    channels: if i == 0 {
                        stats.active_channels
                    } else if self.sandbox_mode {
                        if i == 1 { 3 } else { 2 }
                    } else {
                        0
                    },
                    active_uploads,
                    conflicts,
                    upload_bps: if is_mounted && active_uploads > 0 { tel.upload_bps } else { 0 },
                    download_bps: if is_mounted { tel.download_bps } else { 0 },
                    sparkline: tel.history.iter().map(|h| h.latency_ms).collect(),
                    mode: mounter_status.mode.clone().unwrap_or_else(|| "Ready".into()),
                }
            })
            .collect()
        };

        EngineSnapshot {
            config: cfg,
            auth,
            mounter: mounter_status,
            free_letters: Mounter::free_drive_letters(),
            system_used_letters: Mounter::system_used_letters(),
            webdav_port: port,
            stats,
            media_stats,
            channels,
            detached_channels,
            drives,
            merge_queue: queue,
            telemetry: tel,
            flood_wait,
            uptime_seconds,
            reduced_motion: should_reduce_motion(),
            data_dir: self.data_dir.display().to_string(),
            last_sync_at_ms: last_sync,
            banner,
        }
    }

    pub async fn mount_drive(&self) -> TdResult<String> {
        let port = self.start_webdav().await?;
        let cfg = self.config.read().await.clone();
        let letter = {
            let mut m = self.mounter.lock().unwrap();
            m.mount(
                &cfg.drive_letter,
                port,
                &self.webdav_token,
                &cfg.drive_label,
                cfg.cache_enabled,
                cfg.cache_size_gb,
                cfg.mount_engine,
            )?
        };
        *self.mounted_at_ms.lock().unwrap() = Some(now_ms());
        self.emit("mount", format!("Mounted TelegramDrive at {letter}:\\"));
        Ok(letter)
    }

    pub async fn unmount_drive(&self) -> TdResult<()> {
        let prev = {
            let mut m = self.mounter.lock().unwrap();
            let l = m.mounted_letter.clone();
            m.unmount()?;
            l
        };
        *self.mounted_at_ms.lock().unwrap() = None;
        if let Some(l) = prev {
            self.emit("unmount", format!("Unmounted {l}:\\"));
        }
        Ok(())
    }

    pub async fn update_config(&self, patch: serde_json::Value) -> TdResult<AppConfig> {
        let mut cfg = self.config.write().await;
        if let Some(v) = patch.get("theme") {
            cfg.theme = serde_json::from_value(v.clone()).unwrap_or(cfg.theme);
        }
        if let Some(v) = patch.get("drive_letter").and_then(|x| x.as_str()) {
            let cleaned: String = v
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .take(1)
                .collect::<String>()
                .to_ascii_uppercase();
            if !cleaned.is_empty() {
                cfg.drive_letter = cleaned;
            }
        }
        if let Some(v) = patch.get("drive_label").and_then(|x| x.as_str()) {
            if !v.trim().is_empty() {
                cfg.drive_label = v.trim().to_string();
            }
        }
        if let Some(v) = patch.get("mount_engine") {
            cfg.mount_engine = serde_json::from_value(v.clone()).unwrap_or(cfg.mount_engine);
        }
        if let Some(v) = patch.get("cache_enabled").and_then(|x| x.as_bool()) {
            cfg.cache_enabled = v;
        }
        if let Some(v) = patch.get("cache_size_gb").and_then(|x| x.as_u64()) {
            cfg.cache_size_gb = (v as u32).clamp(1, 200);
        }
        if let Some(v) = patch.get("part_size_mib").and_then(|x| x.as_u64()) {
            cfg.part_size_mib = v.clamp(64, 1950);
        }
        if let Some(v) = patch.get("encryption_enabled").and_then(|x| x.as_bool()) {
            cfg.encryption_enabled = v;
        }
        if let Some(v) = patch.get("auto_mount").and_then(|x| x.as_bool()) {
            cfg.auto_mount = v;
        }
        if let Some(v) = patch.get("start_on_login").and_then(|x| x.as_bool()) {
            cfg.start_on_login = v;
        }
        if let Some(v) = patch.get("auto_sync_interval_min").and_then(|x| x.as_u64()) {
            cfg.auto_sync_interval_min = (v as u32).clamp(1, 1440);
        }
        if let Some(v) = patch.get("webdav_port").and_then(|x| x.as_u64()) {
            cfg.webdav_port = v.min(65535) as u16;
        }
        if let Some(v) = patch.get("auto_retry_flood_wait").and_then(|x| x.as_bool()) {
            cfg.auto_retry_flood_wait = v;
        }
        if let Some(v) = patch.get("max_concurrent_uploads").and_then(|x| x.as_u64()) {
            cfg.max_concurrent_uploads = (v as u32).clamp(1, 8);
        }
        if let Some(v) = patch.get("api_id").and_then(|x| x.as_i64()) {
            cfg.api_id = v as i32;
        }
        if let Some(v) = patch.get("api_hash").and_then(|x| x.as_str()) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                cfg.api_hash_secret = Some(trimmed.to_string());
            }
        }
        cfg.save(&self.config_path)?;

        // Update live WebDAV part size immediately
        if let Some(ref srv) = *self.webdav.read().await {
            *srv.state.part_size.write().await = cfg.part_size_bytes();
        }
        Ok(cfg.redacted())
    }

    pub async fn list_folder(&self, path: &str) -> Vec<Node> {
        self.index.read().await.list(path)
    }

    pub async fn search_files(&self, query: &str) -> Vec<Node> {
        self.index.read().await.search(query)
    }

    pub async fn create_folder(&self, path: &str) -> TdResult<Node> {
        let node = {
            let mut idx = self.index.write().await;
            let n = idx.mkdir(path)?;
            idx.save_now()?;
            n
        };
        if let Some(top) = crate::util::top_channel_folder(&node.path) {
            if node.path == top {
                self.folders.ensure_channel_for_top(&top).await?;
                self.emit("folder", format!("Created private channel for {}", node.path));
            }
        }
        Ok(node)
    }

    pub async fn delete_path(&self, path: &str) -> TdResult<()> {
        let detached = self.folders.before_delete(path).await;
        let removed = {
            let mut idx = self.index.write().await;
            let r = idx.remove(path)?;
            idx.save_now()?;
            r
        };
        if !detached && !removed.is_empty() {
            let _ = self.storage.delete_parts(&removed).await;
        }
        Ok(())
    }

    pub async fn restore_channel(&self, folder_path: &str) -> TdResult<()> {
        self.folders.restore_detached(folder_path).await?;
        self.emit("channel", format!("Restored folder {folder_path}"));
        Ok(())
    }

    pub async fn list_dialogs(&self) -> TdResult<Vec<DialogSummary>> {
        self.storage.list_dialogs().await
    }

    pub async fn sync_dialog(&self, chat_id: &str) -> TdResult<u64> {
        let dialogs = self.storage.list_dialogs().await?;
        let dialog = dialogs
            .into_iter()
            .find(|d| d.chat.id == chat_id)
            .ok_or_else(|| TdError::NotFound(format!("Dialog {chat_id}")))?;
        let media = self.storage.scan_media(&dialog.chat, 0).await?;

        let mut imported = 0u64;
        let mut idx = self.index.write().await;
        let known = idx.known_part_tags();
        let safe_chat = safe_windows_name(&dialog.title, "Chat");

        for item in media {
            let tag = format!("{}:{}", dialog.chat.key(), item.msg_id);
            if known.contains(&tag) {
                continue;
            }
            let cat = categorize_file(&item.file_name, item.mime.as_deref());
            let dir = format!("{TELEGRAM_ROOT_FOLDER}/{safe_chat}/{cat}");
            let _ = idx.mkdirp(&dir);
            let target = idx.free_path(&format!(
                "{dir}/{}",
                safe_windows_name(&item.file_name, &format!("file_{}", item.msg_id))
            ));
            let part = FilePart {
                msg_id: item.msg_id,
                size: item.size,
                chat: Some(dialog.chat.clone()),
                owned: false, // Never delete user's original Telegram messages
                encrypted: false,
            };
            let _ = idx.put_file(&target, item.size, vec![part], Some(item.date_ms));
            imported += 1;
        }
        let ck = dialog.chat.key();
        idx.meta.sync_chats.insert(
            ck,
            SyncChatEntry {
                chat: dialog.chat.clone(),
                title: dialog.title,
                enabled: true,
                last_msg_id: 0,
                synced_at: now_ms(),
                imported_count: imported,
                updated_at: now_ms(),
            },
        );
        idx.mark_changed();
        let _ = idx.save_now();
        *self.last_sync_at_ms.lock().unwrap() = now_ms();
        self.emit("sync", format!("Imported {imported} file(s)"));
        Ok(imported)
    }

    pub async fn cancel_transfer(&self, id: &str) -> bool {
        if let Some(ref srv) = *self.webdav.read().await {
            return srv.state.cancel_transfer(id);
        }
        false
    }

    pub fn dismiss_failure(&self, id: &str) -> bool {
        self.telemetry.lock().unwrap().dismiss_failure(id)
    }

    pub fn cleanup_cache(&self) -> CleanupReport {
        let dir = self.data_dir.join("cache");
        cleanup_old_vfs_cache(&dir, None)
    }

    pub fn generate_qr_svg(&self, payload: &str) -> TdResult<String> {
        let code = qrcode::QrCode::new(payload.as_bytes())
            .map_err(|e| TdError::InvalidInput(e.to_string()))?;
        let svg = code
            .render::<qrcode::render::svg::Color<'_>>()
            .min_dimensions(200, 200)
            .dark_color(qrcode::render::svg::Color("#171717"))
            .light_color(qrcode::render::svg::Color("#FFFFFF"))
            .build();
        Ok(svg)
    }

    async fn record_signed_in_account(&self, name: &str, phone: Option<&str>) {
        let mut c = self.config.write().await;
        let user_phone = phone.unwrap_or("").to_string();
        let api_id = c.api_id;
        let has_hash = c
            .api_hash_secret
            .as_deref()
            .map(|s| s.len() >= 16)
            .unwrap_or(false);
        let acc_id = if let Some(existing) = c
            .accounts
            .iter_mut()
            .find(|a| !user_phone.is_empty() && a.phone == user_phone)
        {
            existing.label = name.to_string();
            existing.connected = true;
            existing.api_id = api_id;
            existing.has_api_hash = has_hash;
            existing.id.clone()
        } else {
            let id = format!("acc-{}", uuid::Uuid::new_v4().simple());
            c.accounts.push(TelegramAccount {
                id: id.clone(),
                label: name.to_string(),
                phone: user_phone,
                api_id,
                has_api_hash: has_hash,
                connected: true,
                color: "emerald".to_string(),
                created_at_ms: now_ms(),
            });
            id
        };
        if c.drives.is_empty() {
            let mut d = DriveProfile::default_primary();
            d.letter = c.drive_letter.clone();
            d.label = name.to_string();
            d.account_id = Some(acc_id);
            c.drives.push(d);
        }
        let _ = c.save(&self.config_path);
    }

    /// Starts or polls QR login. In production mode, calls Telegram MTProto `auth.exportLoginToken`.
    pub async fn start_qr_login(&self) -> TdResult<AuthState> {
        #[cfg(feature = "telegram")]
        if !self.sandbox_mode {
            let Some(ref mgr) = self.telegram_mgr else {
                return Err(TdError::AuthRequired("Telegram backend unavailable.".into()));
            };
            let (api_id, api_hash) = {
                let c = self.config.read().await;
                (c.api_id, c.api_hash_secret.clone().unwrap_or_default())
            };
            if api_id <= 0 || api_hash.len() < 16 {
                let msg = "Enter your Telegram api_id and api_hash (from my.telegram.org) before signing in.".to_string();
                let mut a = self.auth.write().await;
                a.status = AuthStatus::Error;
                a.error = Some(msg.clone());
                a.has_api_credentials = false;
                return Err(TdError::AuthRequired(msg));
            }
            match mgr.poll_qr_login(api_id, &api_hash).await {
                Ok(crate::telegram::QrPollOutcome::Pending { url, .. }) => {
                    let svg = self.generate_qr_svg(&url)?;
                    let mut a = self.auth.write().await;
                    a.status = AuthStatus::QrPending;
                    a.qr_svg = Some(svg);
                    a.error = None;
                    a.has_api_credentials = true;
                    return Ok(a.clone());
                }
                Ok(crate::telegram::QrPollOutcome::SignedIn(user)) => {
                    self.record_signed_in_account(&user.name, user.phone.as_deref())
                        .await;
                    let mut a = self.auth.write().await;
                    a.status = AuthStatus::SignedIn;
                    a.user_name = Some(user.name);
                    a.phone = user.phone;
                    a.qr_svg = None;
                    a.password_hint = None;
                    a.error = None;
                    a.has_api_credentials = true;
                    return Ok(a.clone());
                }
                Err(e) => {
                    let mut a = self.auth.write().await;
                    a.status = AuthStatus::Error;
                    a.error = Some(e.to_string());
                    return Err(e);
                }
            }
        }

        let svg = self.generate_qr_svg("tg://login?token=telegramdrive-sandbox")?;
        let mut a = self.auth.write().await;
        a.status = AuthStatus::QrPending;
        a.qr_svg = Some(svg);
        a.error = None;
        Ok(a.clone())
    }

    /// Requests a real Telegram OTP login code for `phone`.
    pub async fn send_login_code(&self, phone: &str) -> TdResult<AuthState> {
        #[cfg(feature = "telegram")]
        if !self.sandbox_mode {
            let Some(ref mgr) = self.telegram_mgr else {
                return Err(TdError::AuthRequired("Telegram backend unavailable.".into()));
            };
            let (api_id, api_hash) = {
                let c = self.config.read().await;
                (c.api_id, c.api_hash_secret.clone().unwrap_or_default())
            };
            mgr.send_login_code(api_id, &api_hash, phone).await?;
            let mut a = self.auth.write().await;
            a.status = AuthStatus::CodePending;
            a.phone = Some(phone.trim().to_string());
            a.error = None;
            return Ok(a.clone());
        }

        let mut a = self.auth.write().await;
        a.status = AuthStatus::CodePending;
        a.phone = Some(phone.trim().to_string());
        a.error = None;
        Ok(a.clone())
    }

    /// Submits the OTP verification code to Telegram. Returns `AuthStatus::PasswordPending` if 2FA is enabled.
    pub async fn verify_login_code(&self, code: &str) -> TdResult<AuthState> {
        #[cfg(feature = "telegram")]
        if !self.sandbox_mode {
            let Some(ref mgr) = self.telegram_mgr else {
                return Err(TdError::AuthRequired("Telegram backend unavailable.".into()));
            };
            match mgr.verify_login_code(code).await? {
                Ok(user) => {
                    self.record_signed_in_account(&user.name, user.phone.as_deref())
                        .await;
                    let mut a = self.auth.write().await;
                    a.status = AuthStatus::SignedIn;
                    a.user_name = Some(user.name);
                    a.phone = user.phone;
                    a.qr_svg = None;
                    a.password_hint = None;
                    a.error = None;
                    return Ok(a.clone());
                }
                Err(hint) => {
                    let mut a = self.auth.write().await;
                    a.status = AuthStatus::PasswordPending;
                    a.password_hint = hint;
                    a.error = None;
                    return Ok(a.clone());
                }
            }
        }

        self.complete_sandbox_login("Vaibhav").await
    }

    /// Submits the 2FA cloud password to complete Telegram sign-in.
    pub async fn verify_2fa_password(&self, password: &str) -> TdResult<AuthState> {
        #[cfg(feature = "telegram")]
        if !self.sandbox_mode {
            let Some(ref mgr) = self.telegram_mgr else {
                return Err(TdError::AuthRequired("Telegram backend unavailable.".into()));
            };
            let user = mgr.verify_2fa_password(password).await?;
            self.record_signed_in_account(&user.name, user.phone.as_deref())
                .await;
            let mut a = self.auth.write().await;
            a.status = AuthStatus::SignedIn;
            a.user_name = Some(user.name);
            a.phone = user.phone;
            a.qr_svg = None;
            a.password_hint = None;
            a.error = None;
            return Ok(a.clone());
        }

        self.complete_sandbox_login("Vaibhav").await
    }

    pub async fn save_api_credentials(&self, api_id: i32, api_hash: &str) -> TdResult<AuthState> {
        if api_id <= 0 {
            return Err(TdError::InvalidInput("api_id must be a positive number from my.telegram.org.".into()));
        }
        let hash = api_hash.trim();
        if hash.len() < 16 {
            return Err(TdError::InvalidInput("api_hash looks too short. Paste the full hash from my.telegram.org.".into()));
        }
        {
            let mut c = self.config.write().await;
            c.api_id = api_id;
            c.api_hash_secret = Some(hash.to_string());
            c.has_api_hash = true;
            c.save(&self.config_path)?;
        }
        let mut a = self.auth.write().await;
        a.has_api_credentials = true;
        a.error = None;
        if matches!(a.status, AuthStatus::Error) {
            a.status = AuthStatus::SignedOut;
        }
        Ok(a.clone())
    }

    pub async fn complete_sandbox_login(&self, user_name: &str) -> TdResult<AuthState> {
        let mut a = self.auth.write().await;
        a.status = AuthStatus::SignedIn;
        a.user_name = Some(user_name.to_string());
        a.qr_svg = None;
        a.password_hint = None;
        a.error = None;
        Ok(a.clone())
    }

    pub async fn sign_out(&self) -> TdResult<AuthState> {
        let _ = self.unmount_drive().await;
        #[cfg(feature = "telegram")]
        if !self.sandbox_mode {
            if let Some(ref mgr) = self.telegram_mgr {
                let _ = mgr.sign_out().await;
            }
        }
        let mut a = self.auth.write().await;
        a.status = AuthStatus::SignedOut;
        a.user_name = None;
        a.phone = None;
        a.qr_svg = None;
        a.password_hint = None;
        a.error = None;
        Ok(a.clone())
    }

    /// Advances telemetry ring buffer (called by background task every second).
    pub async fn tick_telemetry(&self) {
        if self.sandbox_mode {
            let mounted = self.mounter.lock().unwrap().mounted_letter.is_some();
            let mut tel = self.telemetry.lock().unwrap();
            let t = (now_ms() / 1000) as f64;
            if mounted {
                let up = ((14.0 + 6.5 * (t * 0.35).sin() + 3.0 * (t * 0.9).cos()).max(1.2) * 1024.0 * 1024.0) as u64;
                let down = ((8.5 + 4.2 * (t * 0.25 + 1.0).sin() + 2.0 * (t * 0.7).cos()).max(0.6) * 1024.0 * 1024.0) as u64;
                let lat = (24.0 + 9.0 * (t * 0.5).sin().abs()) as u64;
                tel.push_sample(up, down, lat);
                // Slowly animate active sandbox transfer progress
                let updates: Vec<_> = tel
                    .snapshot()
                    .active
                    .into_iter()
                    .map(|a| {
                        let next = (a.done_bytes + 4_500_000) % a.total_bytes.max(1);
                        let part = ((next as f64 / a.total_bytes.max(1) as f64) * a.total_parts as f64).ceil() as u32;
                        (a.id, next, part.clamp(1, a.total_parts.max(1)), up)
                    })
                    .collect();
                for (id, done, part, spd) in updates {
                    tel.update_transfer(&id, done, part, spd);
                }
            } else {
                tel.tick();
            }
        } else {
            let lat = self.storage.ping_ms().await.unwrap_or(0);
            let mut tel = self.telemetry.lock().unwrap();
            tel.set_latency(lat);
            tel.tick();
        }
    }

    pub fn set_sandbox_flood_wait(&self, seconds: u64) {
        if let Some(ref mem) = self.memory_handle {
            mem.set_flood_wait(seconds);
        }
    }

    pub async fn create_drive(
        &self,
        label: String,
        letter: String,
        color: String,
        account_id: Option<String>,
    ) -> TdResult<DriveProfile> {
        let clean = letter
            .chars()
            .find(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_uppercase().to_string())
            .ok_or_else(|| TdError::InvalidInput("Drive letter must be A-Z".into()))?;
        let sys_used = Mounter::system_used_letters();
        if sys_used.contains(&clean) {
            return Err(TdError::AlreadyExists(format!(
                "Drive {clean}: is already used by Windows"
            )));
        }
        let mut cfg = self.config.write().await;
        if cfg.drives.iter().any(|d| d.letter.eq_ignore_ascii_case(&clean)) {
            return Err(TdError::AlreadyExists(format!(
                "Drive {clean}: is already assigned in TelegramDrive"
            )));
        }
        let id = format!("drive-{}", uuid::Uuid::new_v4().simple());
        let profile = DriveProfile::new_custom(id, clean, label, color, account_id);
        cfg.drives.push(profile.clone());
        cfg.save(&self.config_path)?;
        self.emit("drive", format!("Created drive {} ({}:\\)", profile.label, profile.letter));
        Ok(profile)
    }

    pub async fn add_account(
        &self,
        label: String,
        phone: String,
        api_id: i32,
        color: String,
    ) -> TdResult<TelegramAccount> {
        let acc = TelegramAccount {
            id: format!("acc-{}", uuid::Uuid::new_v4().simple()),
            label: label.trim().to_string(),
            phone: phone.trim().to_string(),
            api_id,
            has_api_hash: api_id > 0,
            connected: true,
            color,
            created_at_ms: now_ms(),
        };
        let mut cfg = self.config.write().await;
        cfg.accounts.push(acc.clone());
        cfg.save(&self.config_path)?;
        self.emit("account", format!("Added Telegram account {}", acc.label));
        Ok(acc)
    }

    pub async fn remove_account(&self, account_id: &str) -> TdResult<()> {
        let mut cfg = self.config.write().await;
        if cfg.accounts.len() <= 1 {
            return Err(TdError::InvalidInput("At least one Telegram account is required".into()));
        }
        cfg.accounts.retain(|a| a.id != account_id);
        for d in &mut cfg.drives {
            if d.account_id.as_deref() == Some(account_id) {
                d.account_id = None;
            }
        }
        cfg.save(&self.config_path)?;
        Ok(())
    }

    pub async fn set_account_mode(&self, mode: String) -> TdResult<()> {
        let normalized = if mode == "pooled" { "pooled" } else { "segregated" };
        let mut cfg = self.config.write().await;
        cfg.account_mode = normalized.to_string();
        cfg.save(&self.config_path)?;
        Ok(())
    }

    pub async fn toggle_drive_mount(&self, drive_id: &str) -> TdResult<bool> {
        let mut set = self.mounted_drives.lock().unwrap();
        let now_mounted = if set.contains(drive_id) {
            set.remove(drive_id);
            false
        } else {
            set.insert(drive_id.to_string());
            true
        };
        Ok(now_mounted)
    }

    pub fn resolve_queue_item(&self, id: &str, resolution: &str) -> bool {
        let mut q = self.merge_queue.lock().unwrap();
        if let Some(item) = q.iter_mut().find(|x| x.id == id) {
            match resolution {
                "keep-both" | "replace" => {
                    item.status = QueueItemStatus::Merged;
                    item.conflict_reason = None;
                    item.done_bytes = item.total_bytes;
                    item.current_part = item.total_parts;
                }
                "retry" => {
                    item.status = QueueItemStatus::Uploading;
                    item.conflict_reason = None;
                }
                _ => return false,
            }
            item.updated_at_ms = now_ms();
            return true;
        }
        false
    }

    pub fn is_sandbox(&self) -> bool {
        self.sandbox_mode
    }
}

fn idx_exists_check(p: &std::path::Path) -> bool {
    p.exists()
}

fn seed_sandbox_queue() -> Vec<MergeQueueItem> {
    let now = now_ms();
    vec![
        MergeQueueItem {
            id: "mq-1".into(),
            drive_id: "drive-personal".into(),
            drive_letter: "T".into(),
            file_name: "kyoto-autumn-raws.zip".into(),
            path: "/Photos/kyoto-autumn-raws.zip".into(),
            channel: "Photos".into(),
            status: QueueItemStatus::Merged,
            done_bytes: 420_000_000,
            total_bytes: 420_000_000,
            current_part: 1,
            total_parts: 1,
            speed_bps: 0,
            conflict_reason: None,
            updated_at_ms: now - 190_000,
        },
        MergeQueueItem {
            id: "mq-2".into(),
            drive_id: "drive-studio".into(),
            drive_letter: "U".into(),
            file_name: "product-launch-4k.mkv".into(),
            path: "/Videos/product-launch-4k.mkv".into(),
            channel: "Videos".into(),
            status: QueueItemStatus::Uploading,
            done_bytes: 2_840_000_000,
            total_bytes: 4_120_000_000,
            current_part: 2,
            total_parts: 3,
            speed_bps: 18_400_000,
            conflict_reason: None,
            updated_at_ms: now - 4_000,
        },
        MergeQueueItem {
            id: "mq-3".into(),
            drive_id: "drive-backups".into(),
            drive_letter: "V".into(),
            file_name: "workstation-2026-12.tar.zst".into(),
            path: "/Backups/workstation-2026-12.tar.zst".into(),
            channel: "Backups".into(),
            status: QueueItemStatus::Conflict,
            done_bytes: 3_680_000_000,
            total_bytes: 5_420_000_000,
            current_part: 2,
            total_parts: 3,
            speed_bps: 0,
            conflict_reason: Some("Remote file updated on another PC".into()),
            updated_at_ms: now - 32_000,
        },
        MergeQueueItem {
            id: "mq-4".into(),
            drive_id: "drive-studio".into(),
            drive_letter: "U".into(),
            file_name: "soundtrack-master.wav".into(),
            path: "/Music/soundtrack-master.wav".into(),
            channel: "Music".into(),
            status: QueueItemStatus::Queued,
            done_bytes: 0,
            total_bytes: 340_000_000,
            current_part: 0,
            total_parts: 1,
            speed_bps: 0,
            conflict_reason: None,
            updated_at_ms: now - 60_000,
        },
    ]
}

fn seed_sandbox_index(idx: &mut IndexStore, mem: &MemoryStorage) {
    use crate::index::ChatRef;
    let now = now_ms();
    let folders = [
        ("Photos", "1001", 420_000_000u64, false),
        ("Videos", "1002", 4_850_000_000u64, false),
        ("Backups", "1003", 6_200_000_000u64, false),
        ("Projects", "1004", 1_120_000_000u64, false),
        ("Old Archive", "1005", 890_000_000u64, true),
    ];

    for (title, id, _sz, detached) in folders {
        mem.seed_channel(id, title);
        let path = format!("/{title}");
        let chat = ChatRef::channel(id, Some(title.to_string()), Some(550_000));
        idx.meta.folders.insert(
            key_of(&path),
            ChannelEntry {
                path: path.clone(),
                title: title.to_string(),
                chat: chat.clone(),
                last_msg_id: 120,
                detached,
                updated_at: now - 300_000,
            },
        );
        if !detached {
            let _ = idx.mkdirp(&path);
        }
    }

    // Seed representative files including multi-part compiled archives & videos
    let ch_photos = ChatRef::channel("1001", Some("Photos".into()), Some(550_000));
    let ch_videos = ChatRef::channel("1002", Some("Videos".into()), Some(550_000));
    let ch_backups = ChatRef::channel("1003", Some("Backups".into()), Some(550_000));
    let ch_projects = ChatRef::channel("1004", Some("Projects".into()), Some(550_000));

    let mk_parts = |chat: &ChatRef, sizes: &[u64], start_id: i32, enc: bool| -> Vec<FilePart> {
        sizes
            .iter()
            .enumerate()
            .map(|(i, &sz)| FilePart {
                msg_id: start_id + i as i32,
                size: sz,
                chat: Some(chat.clone()),
                owned: true,
                encrypted: enc,
            })
            .collect()
    };

    let _ = idx.put_file(
        "/Videos/product-launch-4k.mkv",
        4_120_000_000,
        mk_parts(&ch_videos, &[1_992_294_400, 1_992_294_400, 135_411_200], 10, false),
        Some(now - 3600_000),
    );
    let _ = idx.put_file(
        "/Videos/drone-coastline.mp4",
        730_000_000,
        mk_parts(&ch_videos, &[730_000_000], 20, false),
        Some(now - 7200_000),
    );
    let _ = idx.put_file(
        "/Backups/workstation-2026-12.tar.zst",
        5_420_000_000,
        mk_parts(&ch_backups, &[1_992_294_400, 1_992_294_400, 1_435_411_200], 30, true),
        Some(now - 14400_000),
    );
    let _ = idx.put_file(
        "/Backups/notes-vault.7z",
        780_000_000,
        mk_parts(&ch_backups, &[780_000_000], 40, true),
        Some(now - 86400_000),
    );
    let _ = idx.put_file(
        "/Photos/kyoto-autumn-raws.zip",
        420_000_000,
        mk_parts(&ch_photos, &[420_000_000], 50, false),
        Some(now - 172800_000),
    );
    let _ = idx.put_file(
        "/Projects/telegram-drive-spec.pdf",
        14_200_000,
        mk_parts(&ch_projects, &[14_200_000], 60, false),
        Some(now - 600_000),
    );
    let _ = idx.put_file(
        "/Projects/design-system-tokens.json",
        128_000,
        mk_parts(&ch_projects, &[128_000], 61, false),
        Some(now - 300_000),
    );
    let _ = idx.put_file(
        "/Projects/rust-workspace-snapshot.tar.gz",
        1_105_000_000,
        mk_parts(&ch_projects, &[1_105_000_000], 62, false),
        Some(now - 1800_000),
    );
    let _ = idx.mkdirp("/Telegram/Saved Messages/Documents");
    let _ = idx.put_file(
        "/Telegram/Saved Messages/Documents/welcome.md",
        4_096,
        vec![FilePart {
            msg_id: 99,
            size: 4_096,
            chat: None,
            owned: false,
            encrypted: false,
        }],
        Some(now - 900_000),
    );
}

fn seed_sandbox_telemetry(tel: &Arc<Mutex<TelemetryStore>>) {
    let mut g = tel.lock().unwrap();
    let now = now_ms();
    for i in (0..32).rev() {
        let t = (32 - i) as f64;
        let up = ((11.0 + 7.5 * (t * 0.35).sin().abs() + 2.5 * (t * 0.8).cos().abs()) * 1024.0 * 1024.0) as u64;
        let down = ((5.0 + 5.2 * (t * 0.28 + 0.9).sin().abs()) * 1024.0 * 1024.0) as u64;
        let lat = (21.0 + 11.0 * (t * 0.4).sin().abs()) as u64;
        g.push_sample(up, down, lat);
    }
    g.start_transfer(ActiveTransfer {
        id: "tx-demo-1".into(),
        kind: crate::telemetry::TransferKind::Upload,
        name: "workstation-2026-12.tar.zst".into(),
        path: "/Backups/workstation-2026-12.tar.zst".into(),
        done_bytes: 3_680_000_000,
        total_bytes: 5_420_000_000,
        current_part: 2,
        total_parts: 3,
        speed_bps: 18_400_000,
        started_at_ms: now - 142_000,
        channel: Some("Backups".into()),
    });
    g.start_transfer(ActiveTransfer {
        id: "tx-demo-2".into(),
        kind: crate::telemetry::TransferKind::Download,
        name: "product-launch-4k.mkv".into(),
        path: "/Videos/product-launch-4k.mkv".into(),
        done_bytes: 1_240_000_000,
        total_bytes: 4_120_000_000,
        current_part: 1,
        total_parts: 3,
        speed_bps: 11_200_000,
        started_at_ms: now - 68_000,
        channel: Some("Videos".into()),
    });
    g.start_transfer(ActiveTransfer {
        id: "tx-done-tmp".into(),
        kind: crate::telemetry::TransferKind::Upload,
        name: "kyoto-autumn-raws.zip".into(),
        path: "/Photos/kyoto-autumn-raws.zip".into(),
        done_bytes: 420_000_000,
        total_bytes: 420_000_000,
        current_part: 1,
        total_parts: 1,
        speed_bps: 16_900_000,
        started_at_ms: now - 215_000,
        channel: Some("Photos".into()),
    });
    g.finish_transfer("tx-done-tmp", 1);
    g.start_transfer(ActiveTransfer {
        id: "tx-fail-tmp".into(),
        kind: crate::telemetry::TransferKind::Upload,
        name: "camera-dump-raw.tar".into(),
        path: "/Photos/camera-dump-raw.tar".into(),
        done_bytes: 412_000_000,
        total_bytes: 1_890_000_000,
        current_part: 1,
        total_parts: 1,
        speed_bps: 0,
        started_at_ms: now - 400_000,
        channel: Some("Photos".into()),
    });
    g.fail_transfer("tx-fail-tmp", "FloodWait expired after max retries".into());
}
