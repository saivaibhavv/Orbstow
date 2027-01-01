//! The application core: accounts, sign-in, drives, mounting and background work.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock as StdRwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, RwLock};
use tokio_util::sync::CancellationToken;

use crate::adding::Adding;
use crate::config::{should_reduce_motion, AppConfig, MountEngineMode, ThemeMode};
use crate::devices::Devices;
use crate::drive::{DriveRuntime, EngineEvent, EventBus};
use crate::drives::{
    label_from_tag, parse_tag, ChannelRole, DiscoveredDrive, DriveChannelLink, DriveHealthSnapshot, DriveProfile,
    DriveStatus, QueueItem, QueueItemStatus, TelegramAccount, COLORS, MAX_PART_MIB, MIN_PART_MIB,
};
use crate::error::{TdError, TdResult};
use crate::folders::label_from_home;
use crate::index::{ChannelStorageStat, ChatRef, IndexStats, Node, SyncChatEntry};
use crate::mount::{cleanup_old_vfs_cache, letter_in_use, normalize_letter, unsaved_files, used_letters};
use crate::mount::{CleanupReport, Mount, MountRequest, MountTools, REMOTE};
use crate::pairing::{Pairing, Pairings};
use crate::pc_folders::{PcFolderView, PcFolders};
use crate::setup::{Credentials, KeepKeys};
use crate::sharing::{Sharing, SharingStatus, SHARED_TAG};
use crate::storage::{DialogSummary, FloodWaitState, MemoryStorage, StorageBackend};
use crate::telegram::{AccountClient, AccountPool, CodeOutcome, DriveStorage, FileSession, QrOutcome, UserInfo};
use crate::telemetry::TelemetrySnapshot;
use crate::uploads::UploadLimiter;
use crate::util::{categorize_file, is_in_trash, now_ms, safe_windows_name, write_atomic_utf8, TRASH_ROOT};
use crate::webdav::WebDavServer;

/// Names the drives that were connected last.
const CONNECTED: &str = "connected";
/// Changes are backed up once the drive was quiet this long…
const BACKUP_QUIET_MS: i64 = 60_000;
/// …or at the latest after this long.
const BACKUP_LATEST_MS: i64 = 10 * 60_000;
const QUEUE_ITEMS: usize = 100;
/// A QR code nobody scans stops refreshing after this long.
const QR_LIFETIME: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoginStep {
    #[default]
    Idle,
    Qr,
    Code,
    Password,
}

/// A sign-in that is under way, for the first or a further account.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginState {
    pub step: LoginStep,
    pub qr_svg: Option<String>,
    pub phone: Option<String>,
    pub password_hint: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaCategoryStat {
    pub id: String,
    pub files: u64,
    pub bytes: u64,
}

/// Everything the window shows, sent once per second while it is visible.
#[derive(Debug, Clone, Serialize)]
pub struct EngineSnapshot {
    pub config: AppConfig,
    /// The user must enter their Telegram app credentials before anything else works.
    pub needs_credentials: bool,
    pub api_id: i32,
    pub signed_in: bool,
    pub login: LoginState,
    pub tools: MountTools,
    pub used_letters: Vec<String>,
    pub drives: Vec<DriveHealthSnapshot>,
    pub active_drive_id: Option<String>,
    /// Changes whenever the files of the active drive change.
    pub index_rev: u64,
    pub stats: IndexStats,
    pub media: Vec<MediaCategoryStat>,
    pub channels: Vec<ChannelStorageStat>,
    pub sync_chats: Vec<SyncChatEntry>,
    pub queue: Vec<QueueItem>,
    /// All uploads are paused by the user.
    pub paused: bool,
    pub adding: Option<Adding>,
    pub sharing: SharingStatus,
    pub pc_folders: Vec<PcFolderView>,
    /// The drives of a new account are being looked for.
    pub finding_drives: bool,
    /// The user's own service has the latest set-up.
    pub setup_saved: bool,
    /// The code that lets another PC in, while it is valid.
    pub pairing: Option<Pairing>,
    /// This PC waits for another one to let it in.
    pub joining: bool,
    pub telemetry: TelemetrySnapshot,
    pub flood_wait_seconds: u64,
    pub reduced_motion: bool,
    pub data_dir: String,
    pub sandbox: bool,
    pub app_version: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NewDrive {
    pub label: String,
    pub letter: String,
    pub color: String,
    /// `None` spreads folders over all accounts.
    pub account_id: Option<String>,
    /// Turns on encryption.
    pub passphrase: Option<String>,
    pub mount_now: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DrivePatch {
    pub label: Option<String>,
    pub letter: Option<String>,
    pub color: Option<String>,
    pub cache_enabled: Option<bool>,
    pub cache_size_gb: Option<u32>,
    pub part_size_mib: Option<u64>,
    pub mount_engine: Option<MountEngineMode>,
    pub auto_mount: Option<bool>,
    pub safety_copies: Option<bool>,
    pub encryption_enabled: Option<bool>,
    /// Needed when encryption is turned on for the first time on this PC.
    pub passphrase: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    pub theme: Option<ThemeMode>,
    pub start_on_login: Option<bool>,
    pub auto_sync_interval_min: Option<u32>,
    pub max_concurrent_uploads: Option<u32>,
    pub check_updates: Option<bool>,
    pub install_updates: Option<bool>,
    pub automatic: Option<bool>,
    /// See [`AppConfig::keep_keys`].
    pub keep_keys: Option<bool>,
}

#[derive(Default)]
struct DerivedStats {
    rev: u64,
    stats: IndexStats,
    media: Vec<MediaCategoryStat>,
    channels: Vec<ChannelStorageStat>,
    links: Vec<DriveChannelLink>,
    /// Files with a second copy, and files that should have one.
    safe: (u64, u64),
}

#[derive(Default)]
struct MountView {
    since_ms: Option<i64>,
    letter: Option<String>,
    mode: Option<String>,
    busy: bool,
    problem: Option<String>,
}

impl MountView {
    fn connected(&self) -> bool {
        self.since_ms.is_some() && !self.busy
    }

    fn connecting(&self) -> bool {
        self.since_ms.is_none() && self.busy
    }
}

struct Drive {
    rt: Arc<DriveRuntime>,
    server: WebDavServer,
    /// Held for the whole of a mount or unmount, so the two can never overlap.
    mount: tokio::sync::Mutex<Option<Mount>>,
    /// Ends a mount that is under way. Windows can hold one up for minutes.
    stop_mounting: Mutex<CancellationToken>,
    /// What `mount` is doing, readable without waiting for it.
    view: Mutex<MountView>,
    derived: Mutex<Arc<DerivedStats>>,
    next_sync_ms: AtomicI64,
    next_backup_ms: AtomicI64,
}

struct PendingLogin {
    dir: PathBuf,
    client: Arc<AccountClient>,
    cancel: CancellationToken,
}

pub struct DriveEngine {
    data_dir: PathBuf,
    config_path: PathBuf,
    config: StdRwLock<AppConfig>,
    credentials: StdRwLock<Credentials>,
    /// Files being copied in from this PC, and how to stop that.
    pub(crate) adding: Arc<Mutex<Option<(Adding, CancellationToken)>>>,
    pub(crate) add_turn: tokio::sync::Mutex<()>,
    pub(crate) sharing: Sharing,
    pub(crate) pc_folders: PcFolders,
    pub(crate) devices: Devices,
    pub(crate) pairings: Pairings,
    /// What Telegram gave for the QR code on screen.
    login_request: Mutex<Option<Vec<u8>>>,
    sandbox: Option<MemoryStorage>,
    pool: Arc<AccountPool>,
    drives: RwLock<BTreeMap<String, Arc<Drive>>>,
    /// Creating, changing and removing drives happens one at a time.
    pub(crate) drive_admin: tokio::sync::Mutex<()>,
    pub(crate) limiter: Arc<UploadLimiter>,
    pub(crate) events: EventBus,
    login: Mutex<LoginState>,
    pending: tokio::sync::Mutex<Option<PendingLogin>>,
    tools: StdRwLock<MountTools>,
    stopping: AtomicBool,
    /// Ids of the drives the user has connected, as in the file `connected`.
    connected: Mutex<BTreeSet<String>>,
    shutdown: CancellationToken,
    /// Checks the connection now instead of at the next interval.
    probe_now: tokio::sync::Notify,
    /// Two processes on one data folder would corrupt each other's queues.
    _lock: std::fs::File,
}

pub fn qr_svg(payload: &str) -> TdResult<String> {
    use qrcode::render::svg::Color;
    let code = qrcode::QrCode::new(payload).map_err(|e| TdError::InvalidInput(e.to_string()))?;
    Ok(code
        .render::<Color<'_>>()
        .min_dimensions(200, 200)
        .dark_color(Color("#171717"))
        .light_color(Color("#FFFFFF"))
        .build())
}

fn valid_label(raw: &str) -> TdResult<String> {
    let label: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if label.is_empty() {
        return Err(TdError::InvalidInput("Give the drive a name".into()));
    }
    // Windows volume labels end at 32 characters.
    if label.chars().count() > 32 {
        return Err(TdError::InvalidInput("Drive names can have up to 32 characters".into()));
    }
    Ok(label)
}

/// Checks the last part of a path the user typed.
fn valid_name(path: &str) -> TdResult<()> {
    let name = path.rsplit('/').next().unwrap_or("");
    if name.trim().is_empty() {
        return Err(TdError::InvalidInput("Enter a name".into()));
    }
    if safe_windows_name(name, "") != name {
        return Err(TdError::InvalidInput(
            "Windows does not allow this name. Avoid \\ / : * ? \" < > | and a dot or space at the end.".into(),
        ));
    }
    Ok(())
}

fn valid_passphrase(p: &str) -> TdResult<&str> {
    if p.chars().count() < 8 {
        return Err(TdError::InvalidInput(
            "Use at least 8 characters for the passphrase".into(),
        ));
    }
    Ok(p)
}

/// The sandbox answers at once. `ORBSTOW_SANDBOX_DELAY` (milliseconds) makes it as slow as a real connection.
fn sandbox_storage() -> MemoryStorage {
    let storage = MemoryStorage::new();
    if let Some(ms) = std::env::var("ORBSTOW_SANDBOX_DELAY").ok().and_then(|v| v.parse().ok()) {
        storage.set_block_delay(Duration::from_millis(ms));
    }
    storage
}

impl DriveEngine {
    /// Opens the data folder. Works offline; no drive is created or mounted here.
    pub async fn open(data_dir: PathBuf, sandbox: bool) -> TdResult<Arc<Self>> {
        Self::open_on(data_dir, sandbox.then(sandbox_storage)).await
    }

    /// Several engines with the same sandbox are several PCs of one user.
    #[doc(hidden)]
    pub async fn open_on(data_dir: PathBuf, storage: Option<MemoryStorage>) -> TdResult<Arc<Self>> {
        let sandbox = storage.is_some();
        std::fs::create_dir_all(data_dir.join("accounts"))?;
        let lock = std::fs::File::create(data_dir.join("engine.lock"))?;
        lock.try_lock()
            .map_err(|_| TdError::Storage("Orbstow is already running with this data folder".into()))?;
        let config_path = data_dir.join("config.json");
        let mut config = AppConfig::load(&config_path)?;
        let credentials = Credentials::load(&data_dir, &mut config)?;
        if sandbox && config.accounts.is_empty() {
            config.accounts.push(TelegramAccount {
                id: "sandbox".into(),
                label: "Sandbox".into(),
                phone: String::new(),
                user_id: 1,
                connected: true,
                color: COLORS[0].into(),
                created_at_ms: now_ms(),
            });
        }
        let connected = match std::fs::read_to_string(data_dir.join(CONNECTED)) {
            Ok(list) => list.lines().map(String::from).collect(),
            // Versions before 1.1 did not note it. A drive that was never connected has no cache.
            Err(_) => {
                let used = |id: &String| data_dir.join("drives").join(id).join("cache").is_dir();
                config.drives.iter().map(|d| d.id.clone()).filter(used).collect()
            }
        };
        let engine = Arc::new(Self {
            limiter: UploadLimiter::new(config.upload_limit()),
            credentials: StdRwLock::new(credentials),
            adding: Default::default(),
            add_turn: Default::default(),
            sharing: Sharing::load(&data_dir)?,
            pc_folders: PcFolders::default(),
            devices: Devices::default(),
            pairings: Default::default(),
            login_request: Default::default(),
            config: StdRwLock::new(config),
            sandbox: storage,
            pool: Default::default(),
            drives: Default::default(),
            drive_admin: Default::default(),
            events: EventBus::default(),
            login: Default::default(),
            pending: Default::default(),
            tools: StdRwLock::new(MountTools::detect()),
            stopping: AtomicBool::new(false),
            connected: Mutex::new(connected),
            shutdown: CancellationToken::new(),
            probe_now: Default::default(),
            config_path,
            data_dir,
            _lock: lock,
        });
        engine.open_accounts();
        engine.import_single_drive_layout();
        for profile in engine.config().drives {
            let id = profile.id.clone();
            if let Err(e) = engine.open_drive(profile).await {
                // One damaged drive must not take the others down.
                engine.events.emit(
                    "error",
                    Some(&id),
                    format!("A drive could not be opened: {}", e.user_message()),
                );
            }
        }
        engine.save_config()?;
        Ok(engine)
    }

    /// Starts background work and mounts the drives the user marked for it.
    pub fn start(self: &Arc<Self>) {
        tokio::spawn(self.clone().run_ticks());
        tokio::spawn(self.clone().run_probes());
        tokio::spawn(self.clone().run_sync());
        tokio::spawn(self.clone().run_mount_watch());
        tokio::spawn(self.clone().run_sharing());
        tokio::spawn(self.clone().run_converting());
        tokio::spawn(self.clone().run_web());
        tokio::spawn(self.clone().run_live());
        tokio::spawn(self.clone().run_local_shares());
        tokio::spawn(self.clone().run_pc_folders());
        tokio::spawn(self.clone().run_devices());
        let me = self.clone();
        tokio::spawn(async move {
            // After an update, a restart or a crash a drive comes back as the user left it.
            for d in &me.config().drives {
                // Asked for each drive anew: the user may have signed out while another one was connecting.
                if !d.auto_mount && !me.connected.lock().unwrap().contains(&d.id) {
                    continue;
                }
                let _ = me.mount(&d.id).await; // failures are shown on the drive's card
            }
        });
    }

    pub fn config(&self) -> AppConfig {
        self.config.read().unwrap().clone()
    }

    fn save_config(&self) -> TdResult<()> {
        self.config.read().unwrap().save(&self.config_path)
    }

    /// Changes the config and writes it. On a write error the change is undone.
    pub(crate) fn change_config<R>(&self, f: impl FnOnce(&mut AppConfig) -> R) -> TdResult<R> {
        let mut g = self.config.write().unwrap();
        let before = g.clone();
        let r = f(&mut g);
        if let Err(e) = g.save(&self.config_path) {
            *g = before;
            return Err(e);
        }
        Ok(r)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    #[doc(hidden)]
    pub fn accounts(&self) -> Arc<AccountPool> {
        self.pool.clone()
    }

    #[doc(hidden)]
    pub fn sandbox_storage(&self) -> Option<MemoryStorage> {
        self.sandbox.clone()
    }

    pub fn update_settings(&self, p: SettingsPatch) -> TdResult<AppConfig> {
        self.change_config(|c| {
            c.theme = p.theme.unwrap_or(c.theme);
            c.start_on_login = p.start_on_login.unwrap_or(c.start_on_login);
            c.check_updates = p.check_updates.unwrap_or(c.check_updates);
            c.install_updates = p.install_updates.unwrap_or(c.install_updates);
            c.automatic = p.automatic.unwrap_or(c.automatic);
            if let Some(on) = p.keep_keys.filter(|on| *on != c.keep_keys.on) {
                c.keep_keys = KeepKeys { on, at: now_ms() };
            }
            c.auto_sync_interval_min = p
                .auto_sync_interval_min
                .unwrap_or(c.auto_sync_interval_min)
                .min(24 * 60);
            c.max_concurrent_uploads = p.max_concurrent_uploads.unwrap_or(c.max_concurrent_uploads).clamp(1, 8);
        })?;
        self.apply_limits();
        Ok(self.config())
    }

    pub(crate) fn apply_limits(&self) {
        self.limiter.set_max(self.config().upload_limit());
    }

    /// Stops or continues all uploads. They always run again after a restart.
    pub async fn pause_uploads(&self, paused: bool) {
        self.limiter.set_paused(paused);
        if paused {
            for d in self.drives.read().await.values() {
                d.rt.interrupt_uploads();
            }
            self.sharing.interrupt();
        } else {
            self.sharing.resume();
            self.pc_folders.wake();
        }
    }

    pub(crate) async fn stopped(&self) {
        self.shutdown.cancelled().await;
    }

    pub(crate) fn is_sandbox(&self) -> bool {
        self.sandbox.is_some()
    }

    pub(crate) fn credentials(&self) -> Credentials {
        self.credentials.read().unwrap().clone()
    }

    pub(crate) fn use_credentials(&self, c: Credentials) -> TdResult<()> {
        c.save(&self.data_dir)?;
        let changed = self.credentials() != c;
        *self.credentials.write().unwrap() = c;
        if changed {
            self.open_accounts();
            self.probe_now.notify_one();
        }
        Ok(())
    }

    fn telegram_app(&self) -> TdResult<(i32, String)> {
        self.credentials()
            .telegram()
            .map(|(id, hash)| (id, hash.to_string()))
            .ok_or_else(|| TdError::InvalidInput("Enter your Telegram app credentials first".into()))
    }

    // ── Accounts ─────────────────────────────────────────────────────────────

    fn session_path(&self, account: &str) -> PathBuf {
        self.data_dir.join("accounts").join(account).join("session.dat")
    }

    fn open_accounts(&self) {
        if self.sandbox.is_some() {
            return;
        }
        let accounts_dir = self.data_dir.join("accounts");
        for e in std::fs::read_dir(&accounts_dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("pending-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        // Without credentials nobody is signed out: the window asks for them.
        let Ok((api_id, api_hash)) = self.telegram_app() else {
            return;
        };
        let cfg = self.config();
        for (i, a) in cfg.accounts.iter().enumerate() {
            let path = self.session_path(&a.id);
            let mut old = vec![accounts_dir.join(format!("{}.session.json", a.id))];
            if i == 0 {
                old.push(self.data_dir.join("telegram.session.json"));
            }
            for o in old {
                match FileSession::migrate_plaintext(&o, &path) {
                    Ok(true) => tracing::info!("Protected an existing Telegram session"),
                    Ok(false) => {}
                    Err(e) => tracing::warn!("An existing session could not be protected: {e}"),
                }
            }
            let opened = if path.exists() {
                AccountClient::open(&path, api_id, &api_hash)
            } else {
                Err(TdError::AuthRequired("not signed in".into()))
            };
            match opened {
                Ok(c) => {
                    self.pool.insert(&a.id, c);
                    self.set_connected(&a.id, true);
                }
                Err(e) => {
                    tracing::warn!("Account needs a new sign-in: {e}");
                    self.set_connected(&a.id, false);
                }
            }
        }
    }

    fn set_connected(&self, id: &str, connected: bool) {
        let changed = self
            .config
            .read()
            .unwrap()
            .accounts
            .iter()
            .any(|a| a.id == id && a.connected != connected);
        if changed {
            let r = self.change_config(|c| {
                c.accounts
                    .iter_mut()
                    .filter(|a| a.id == id)
                    .for_each(|a| a.connected = connected)
            });
            if let Err(e) = r {
                tracing::warn!("Saving the account state failed: {e}");
            }
        }
    }

    pub fn login_state(&self) -> LoginState {
        self.login.lock().unwrap().clone()
    }

    fn set_login(&self, s: LoginState) -> LoginState {
        *self.login.lock().unwrap() = s.clone();
        s
    }

    async fn begin_login(&self) -> TdResult<(Arc<AccountClient>, CancellationToken)> {
        if self.sandbox.is_some() {
            return Err(TdError::InvalidInput("Sandbox mode does not use Telegram".into()));
        }
        self.cancel_login().await;
        let dir = self
            .data_dir
            .join("accounts")
            .join(format!("pending-{}", uuid::Uuid::new_v4().simple()));
        let (api_id, api_hash) = self.telegram_app()?;
        let client = AccountClient::open(&dir.join("session.dat"), api_id, &api_hash)?;
        let cancel = CancellationToken::new();
        *self.pending.lock().await = Some(PendingLogin {
            dir,
            client: client.clone(),
            cancel: cancel.clone(),
        });
        Ok((client, cancel))
    }

    pub async fn cancel_login(&self) {
        if let Some(p) = self.pending.lock().await.take() {
            p.cancel.cancel();
            let _ = std::fs::remove_dir_all(&p.dir);
        }
        self.set_login(LoginState::default());
    }

    /// What another PC of the user can confirm, while a QR code is on screen.
    pub(crate) fn login_request(&self) -> Option<Vec<u8>> {
        if self.is_sandbox() {
            return Some(b"sandbox".to_vec());
        }
        let on_screen = self.login_state().step == LoginStep::Qr;
        self.login_request.lock().unwrap().clone().filter(|_| on_screen)
    }

    /// The account of the drive in use, otherwise the first one.
    pub(crate) fn main_account(&self) -> TdResult<String> {
        let c = self.config();
        let drive = self.active_drive_id();
        let of_drive = c.drives.iter().find(|d| Some(&d.id) == drive.as_ref());
        let id = of_drive.and_then(|d| d.account_id.clone());
        let on = |a: &&TelegramAccount| a.connected;
        let all: Vec<_> = c.accounts.iter().filter(on).collect();
        let hit = all.iter().find(|a| Some(&a.id) == id.as_ref()).or(all.first());
        hit.map(|a| a.id.clone())
            .ok_or_else(|| TdError::AuthRequired("Sign in with your Telegram account first".into()))
    }

    pub(crate) fn client_of(&self, account: &str) -> TdResult<Arc<AccountClient>> {
        self.pool
            .get(account)
            .ok_or_else(|| TdError::AuthRequired("Sign in with your Telegram account first".into()))
    }

    async fn pending_client(&self) -> TdResult<Arc<AccountClient>> {
        self.pending
            .lock()
            .await
            .as_ref()
            .map(|p| p.client.clone())
            .ok_or_else(|| TdError::InvalidInput("Start the sign-in again".into()))
    }

    /// Shows a QR code and keeps it fresh until it is scanned or the login is cancelled.
    pub async fn start_qr_login(self: &Arc<Self>) -> TdResult<LoginState> {
        let (client, cancel) = self.begin_login().await?;
        let first = match self.qr_step(&client).await {
            Ok((state, _)) => state,
            Err(e) => {
                self.cancel_login().await;
                return Err(e);
            }
        };
        let me = self.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + QR_LIFETIME;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(1200)) => {}
                }
                if tokio::time::Instant::now() > deadline {
                    me.cancel_login().await;
                    return;
                }
                match me.qr_step(&client).await {
                    Ok((_, false)) => {}
                    Ok((_, true)) => return,
                    Err(e) => {
                        if !cancel.is_cancelled() {
                            me.login.lock().unwrap().error = Some(e.user_message());
                        }
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                }
            }
        });
        Ok(first)
    }

    /// Returns the new state and whether polling is over.
    async fn qr_step(&self, client: &Arc<AccountClient>) -> TdResult<(LoginState, bool)> {
        Ok(match client.poll_qr().await? {
            QrOutcome::Waiting { url, .. } => {
                let state = LoginState {
                    step: LoginStep::Qr,
                    qr_svg: Some(qr_svg(&url)?),
                    ..Default::default()
                };
                // A cancelled login must not reappear.
                if self
                    .pending
                    .lock()
                    .await
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&p.client, client))
                {
                    *self.login_request.lock().unwrap() = AccountClient::request_in(&url);
                    self.set_login(state.clone());
                }
                (state, false)
            }
            QrOutcome::PasswordRequired { hint } => (
                self.set_login(LoginState {
                    step: LoginStep::Password,
                    password_hint: hint,
                    ..Default::default()
                }),
                true,
            ),
            QrOutcome::SignedIn(user) => (self.finish_login(user).await?, true),
        })
    }

    pub async fn send_login_code(&self, phone: &str) -> TdResult<LoginState> {
        let (client, _) = self.begin_login().await?;
        if let Err(e) = client.send_code(phone).await {
            self.cancel_login().await;
            return Err(e);
        }
        Ok(self.set_login(LoginState {
            step: LoginStep::Code,
            phone: Some(phone.trim().into()),
            ..Default::default()
        }))
    }

    pub async fn verify_login_code(&self, code: &str) -> TdResult<LoginState> {
        match self.pending_client().await?.verify_code(code).await? {
            CodeOutcome::SignedIn(user) => self.finish_login(user).await,
            CodeOutcome::PasswordRequired { hint } => Ok(self.set_login(LoginState {
                step: LoginStep::Password,
                password_hint: hint,
                ..self.login_state()
            })),
        }
    }

    pub async fn verify_password(&self, password: &str) -> TdResult<LoginState> {
        let user = self.pending_client().await?.verify_password(password).await?;
        self.finish_login(user).await
    }

    async fn finish_login(&self, user: UserInfo) -> TdResult<LoginState> {
        let pending = self
            .pending
            .lock()
            .await
            .take()
            .ok_or_else(|| TdError::InvalidInput("Start the sign-in again".into()))?;
        let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
        let cfg = self.config();
        // Signing in again with a known account continues it, with all its drives.
        let known = cfg.accounts.iter().find(|a| {
            a.user_id == user.user_id
                || (a.user_id == 0 && user.phone.as_deref().is_some_and(|p| digits(p) == digits(&a.phone)))
        });
        let id = known.map_or_else(|| format!("tg-{}", user.user_id), |a| a.id.clone());
        if let Some(old) = self.pool.remove(&id) {
            if !old.is_signed_out() {
                old.sign_out().await;
            }
        }
        pending.client.relocate(&self.session_path(&id))?;
        let _ = std::fs::remove_dir_all(&pending.dir);
        self.pool.insert(&id, pending.client);
        self.change_config(|c| {
            let color = COLORS[c.accounts.len() % COLORS.len()].to_string();
            let phone = user.phone.clone().unwrap_or_default();
            match c.accounts.iter_mut().find(|a| a.id == id) {
                Some(a) => (a.label, a.phone, a.user_id, a.connected) = (user.name.clone(), phone, user.user_id, true),
                None => c.accounts.push(TelegramAccount {
                    id,
                    label: user.name.clone(),
                    phone,
                    user_id: user.user_id,
                    connected: true,
                    color,
                    created_at_ms: now_ms(),
                }),
            }
        })?;
        for d in self.drives.read().await.values() {
            d.rt.retry_uploads(None);
            d.next_sync_ms.store(0, Ordering::Relaxed);
        }
        self.events.emit("success", None, format!("Signed in as {}", user.name));
        self.devices.new_sign_in();
        Ok(self.set_login(LoginState::default()))
    }

    /// Drives that need this account.
    fn drives_of(&self, account: &str) -> Vec<DriveProfile> {
        let cfg = self.config();
        let only_account = cfg.accounts.len() == 1;
        cfg.drives
            .into_iter()
            .filter(|d| d.account_id.as_deref() == Some(account) || (d.account_id.is_none() && only_account))
            .collect()
    }

    /// Ends the session. Drives stay configured and continue after the next sign-in.
    pub async fn sign_out(&self, account: &str) -> TdResult<()> {
        for d in self.drives_of(account) {
            self.unmount(&d.id).await?;
        }
        if let Some(c) = self.pool.remove(account) {
            if !c.sign_out().await {
                self.events.emit(
                    "warning",
                    None,
                    "Signed out on this PC. Telegram was not reachable, so also end the session in Telegram under Settings > Devices.",
                );
            }
        }
        self.set_connected(account, false);
        Ok(())
    }

    /// Signs out and forgets the account together with its drives on this PC. Files stay on Telegram.
    pub async fn remove_account(&self, account: &str, force: bool) -> TdResult<()> {
        let drives = self.drives_of(account);
        if !drives.is_empty() && !force {
            let names: Vec<_> = drives.iter().map(|d| d.label.as_str()).collect();
            return Err(TdError::PermissionDenied(format!(
                "These drives use this account: {}",
                names.join(", ")
            )));
        }
        let tags: Vec<String> = drives.iter().map(|d| d.marker_tag.clone()).collect();
        for d in drives {
            self.remove_drive(&d.id, force).await?;
        }
        self.sign_out(account).await?;
        self.change_config(|c| {
            c.accounts.retain(|a| a.id != account);
            // With the account, its drives come back.
            c.left_out.retain(|t| !tags.contains(t));
        })?;
        let _ = std::fs::remove_dir_all(self.data_dir.join("accounts").join(account));
        Ok(())
    }

    // ── Drives ───────────────────────────────────────────────────────────────

    fn drive_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("drives").join(id)
    }

    /// The first builds kept one drive's data directly in the data folder.
    fn import_single_drive_layout(&self) {
        let Some(first) = self.config().drives.into_iter().next() else {
            return;
        };
        let dir = self.drive_dir(&first.id);
        let old = self.data_dir.join("index.json");
        if !old.exists() || dir.join("drive.db").exists() || dir.join("index.json").exists() {
            return;
        }
        let moved = std::fs::create_dir_all(&dir).and_then(|_| {
            for f in ["drive.db", "drive.db-wal", "index.json"] {
                if self.data_dir.join(f).exists() {
                    std::fs::rename(self.data_dir.join(f), dir.join(f))?;
                }
            }
            Ok(())
        });
        if let Err(e) = moved {
            tracing::error!("Moving the old drive data failed: {e}");
        }
    }

    pub(crate) fn storage_for(&self, account: Option<String>) -> Arc<dyn StorageBackend> {
        match &self.sandbox {
            Some(m) => Arc::new(m.clone()),
            None => Arc::new(DriveStorage::new(self.pool.clone(), account)),
        }
    }

    async fn open_drive(&self, profile: DriveProfile) -> TdResult<Arc<Drive>> {
        let id = profile.id.clone();
        let storage = self.storage_for(profile.account_id.clone());
        let dir = self.drive_dir(&id);
        let rt = DriveRuntime::open(profile, dir, storage, self.limiter.clone(), self.events.clone()).await?;
        let server = WebDavServer::start(rt.clone()).await?;
        rt.start();
        let d = Arc::new(Drive {
            rt,
            server,
            mount: Default::default(),
            stop_mounting: Default::default(),
            view: Default::default(),
            derived: Default::default(),
            next_sync_ms: AtomicI64::new(0),
            next_backup_ms: AtomicI64::new(0),
        });
        self.drives.write().await.insert(id, d.clone());
        self.probe_now.notify_one();
        Ok(d)
    }

    async fn drive(&self, id: &str) -> TdResult<Arc<Drive>> {
        self.drives
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| TdError::NotFound("This drive no longer exists".into()))
    }

    /// The drive the caller names, or the one selected in the window.
    pub(crate) async fn runtimes(&self) -> Vec<Arc<DriveRuntime>> {
        self.drives.read().await.values().map(|d| d.rt.clone()).collect()
    }

    pub async fn runtime(&self, id: Option<&str>) -> TdResult<Arc<DriveRuntime>> {
        let id = match id {
            Some(id) => id.to_string(),
            None => self
                .active_drive_id()
                .ok_or_else(|| TdError::NotFound("Create a drive first".into()))?,
        };
        Ok(self.drive(&id).await?.rt.clone())
    }

    fn active_drive_id(&self) -> Option<String> {
        let c = self.config.read().unwrap();
        let selected = c
            .active_drive_id
            .as_ref()
            .filter(|id| c.drives.iter().any(|d| d.id == **id));
        selected.or(c.drives.first().map(|d| &d.id)).cloned()
    }

    pub fn select_drive(&self, id: &str) -> TdResult<()> {
        self.config.read().unwrap().drive(id)?;
        self.change_config(|c| c.active_drive_id = Some(id.into()))
    }

    fn check_letter(&self, letter: &str, own: Option<&str>) -> TdResult<String> {
        let letter = normalize_letter(letter)?;
        let c = self.config();
        if let Some(d) = c
            .drives
            .iter()
            .find(|d| d.letter == letter && Some(d.id.as_str()) != own)
        {
            return Err(TdError::InvalidInput(format!("“{}” already uses {letter}:", d.label)));
        }
        let current = own
            .and_then(|id| c.drives.iter().find(|d| d.id == id))
            .map(|d| d.letter.clone());
        if current.as_deref() != Some(&letter) && letter_in_use(&letter) {
            return Err(TdError::InvalidInput(format!("Windows already uses {letter}:")));
        }
        Ok(letter)
    }

    pub async fn create_drive(&self, n: NewDrive) -> TdResult<DriveProfile> {
        let admin = self.drive_admin.lock().await;
        let profile = self.new_profile(&n)?;
        let d = self.add_drive(profile, n.passphrase.as_deref()).await?;
        drop(admin);
        if n.mount_now {
            let _ = self.mount(&d.id).await; // the drive exists either way; its card shows the reason
        }
        Ok(d)
    }

    fn new_profile(&self, n: &NewDrive) -> TdResult<DriveProfile> {
        if !self.config().accounts.iter().any(|a| a.connected) {
            return Err(TdError::AuthRequired("Sign in to Telegram first".into()));
        }
        if let Some(a) = &n.account_id {
            if !self.config().accounts.iter().any(|x| x.id == *a) {
                return Err(TdError::NotFound("That Telegram account is not signed in here".into()));
            }
        }
        if let Some(p) = &n.passphrase {
            valid_passphrase(p)?;
        }
        let letter = self.check_letter(&n.letter, None)?;
        let mut p = DriveProfile::new(&letter, &valid_label(&n.label)?, &n.color, n.account_id.clone());
        p.encryption_enabled = n.passphrase.is_some();
        Ok(p)
    }

    async fn add_drive(&self, profile: DriveProfile, passphrase: Option<&str>) -> TdResult<DriveProfile> {
        let d = self.open_drive(profile.clone()).await?;
        let finish = async {
            if let Some(p) = passphrase {
                d.rt.enable_encryption(p).await?;
            }
            self.change_config(|c| {
                c.drives.push(profile.clone());
                c.active_drive_id = Some(profile.id.clone());
            })
        };
        if let Err(e) = finish.await {
            self.discard_drive(&profile.id).await;
            return Err(e);
        }
        Ok(profile)
    }

    /// Stops a drive and deletes its local data.
    async fn discard_drive(&self, id: &str) {
        if let Some(d) = self.drives.write().await.remove(id) {
            d.rt.stop();
        }
        // Workers may still hold files open for a moment.
        for _ in 0..20 {
            match std::fs::remove_dir_all(self.drive_dir(id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(Duration::from_millis(150)).await
                }
                _ => return,
            }
        }
        tracing::warn!("Some local files of a removed drive could not be deleted yet");
    }

    pub async fn update_drive(&self, id: &str, patch: DrivePatch) -> TdResult<DriveProfile> {
        let admin = self.drive_admin.lock().await;
        let d = self.drive(id).await?;
        let old = d.rt.profile();
        let mut p = old.clone();
        if let Some(l) = &patch.label {
            p.label = valid_label(l)?;
        }
        if let Some(l) = &patch.letter {
            p.letter = self.check_letter(l, Some(id))?;
        }
        if let Some(c) = patch.color.filter(|c| COLORS.contains(&c.as_str())) {
            p.color = c;
        }
        p.cache_enabled = patch.cache_enabled.unwrap_or(p.cache_enabled);
        p.cache_size_gb = patch.cache_size_gb.unwrap_or(p.cache_size_gb).clamp(1, 2000);
        p.part_size_mib = patch
            .part_size_mib
            .unwrap_or(p.part_size_mib)
            .clamp(MIN_PART_MIB, MAX_PART_MIB);
        p.mount_engine = patch.mount_engine.unwrap_or(p.mount_engine);
        p.auto_mount = patch.auto_mount.unwrap_or(p.auto_mount);
        p.safety_copies = patch.safety_copies.unwrap_or(p.safety_copies);
        if let Some(on) = patch.encryption_enabled {
            if on && d.rt.key().is_none() {
                let phrase = patch
                    .passphrase
                    .as_deref()
                    .ok_or_else(|| TdError::InvalidInput("Enter a passphrase".into()))?;
                d.rt.enable_encryption(valid_passphrase(phrase)?).await?;
            }
            p.encryption_enabled = on;
        }
        if (&p.label, &p.color) != (&old.label, &old.color) {
            self.tell_look(&d.rt, &mut p).await?;
        }
        self.change_config(|c| {
            if let Some(slot) = c.drives.iter_mut().find(|x| x.id == id) {
                *slot = p.clone();
            }
        })?;
        d.rt.set_profile(p.clone());
        if p.label != old.label {
            d.rt.drive_renamed(&p.label);
        }
        // These only take effect when the drive letter is connected again.
        let reconnect = p.letter != old.letter
            || p.label != old.label
            || p.mount_engine != old.mount_engine
            || p.cache_enabled != old.cache_enabled
            || (p.cache_enabled && p.cache_size_gb != old.cache_size_gb);
        drop(admin);
        let in_use = {
            let v = d.view.lock().unwrap();
            v.connected() || v.connecting()
        };
        if reconnect && in_use {
            self.unmount(id).await?;
            match self.mount(id).await {
                Err(TdError::Cancelled) | Ok(_) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(p)
    }

    /// Opens a drive that was encrypted on another PC.
    pub async fn unlock_drive(&self, id: &str, passphrase: &str) -> TdResult<()> {
        let d = self.drive(id).await?;
        d.rt.enable_encryption(passphrase).await?;
        d.rt.retry_uploads(None);
        d.next_sync_ms.store(0, Ordering::Relaxed);
        Ok(())
    }

    /// Removes a drive from this PC. Its files stay on Telegram and can be restored later.
    pub async fn remove_drive(&self, id: &str, force: bool) -> TdResult<()> {
        let _admin = self.drive_admin.lock().await;
        let Ok(d) = self.drive(id).await else {
            // Its data could not be opened, but the user must still be able to remove it.
            self.change_config(|c| {
                let tags: Vec<String> = c
                    .drives
                    .iter()
                    .filter(|x| x.id == id)
                    .map(|x| x.marker_tag.clone())
                    .collect();
                c.left_out.extend(tags);
                c.drives.retain(|x| x.id != id);
                c.pc_folders.retain(|f| f.drive_id != id);
            })?;
            return Ok(());
        };
        self.unmount(id).await?;
        let cache = self.drive_dir(id).join("cache");
        let in_cache = tokio::task::spawn_blocking(move || unsaved_files(&cache)).await;
        let files = d.rt.pending_uploads().0 as usize + in_cache.unwrap_or(0);
        if files > 0 && !force {
            return Err(TdError::PermissionDenied(format!(
                "{files} file(s) are not on Telegram yet and would be lost"
            )));
        }
        // Without a backup the drive can still be rebuilt from its messages, so do not insist.
        let last = tokio::time::timeout(Duration::from_secs(30), async {
            d.rt.collect_garbage().await?;
            d.rt.sync_index().await?;
            d.rt.remove_tg_folders().await;
            Ok::<_, TdError>(())
        });
        if !matches!(last.await, Ok(Ok(()))) {
            tracing::warn!(drive = id, "No final backup before removing the drive");
        }
        let tag = d.rt.profile().marker_tag;
        self.change_config(|c| {
            c.drives.retain(|x| x.id != id);
            c.left_out.push(tag);
            c.pc_folders.retain(|f| f.drive_id != id);
            if c.active_drive_id.as_deref() == Some(id) {
                c.active_drive_id = c.drives.first().map(|d| d.id.clone());
            }
        })?;
        drop(d);
        self.discard_drive(id).await;
        Ok(())
    }

    /// Finds drives on Telegram that are not set up on this PC.
    pub async fn discover_drives(&self) -> TdResult<Vec<DiscoveredDrive>> {
        let known: HashSet<String> = self.config().drives.into_iter().map(|d| d.marker_tag).collect();
        let mut found: BTreeMap<String, DiscoveredDrive> = BTreeMap::new();
        for (chat, about) in self.storage_for(None).discover_tagged_channels().await? {
            let Some((tag, role)) = parse_tag(&about).filter(|(t, _)| t != SHARED_TAG) else {
                continue;
            };
            if known.contains(&tag) {
                continue;
            }
            let e = found.entry(tag.clone()).or_insert_with(|| DiscoveredDrive {
                suggested_label: label_from_tag(&tag),
                suggested_letter: None,
                suggested_color: None,
                account_id: chat.account.clone(),
                tag,
                channels: Vec::new(),
                home: None,
                safety: None,
            });
            if e.account_id != chat.account {
                e.account_id = None; // spread over several accounts
            }
            match role {
                ChannelRole::Home => {
                    if let Some(label) = chat.title.as_deref().and_then(label_from_home) {
                        e.suggested_label = label.to_string();
                    }
                    e.home = Some(chat);
                }
                ChannelRole::Safety => e.safety = Some(chat),
                ChannelRole::Folder => e.channels.push(chat),
            }
        }
        for k in self.config().known_drives {
            if let Some(d) = found.get_mut(&k.tag) {
                d.suggested_label = k.label;
                d.suggested_letter = Some(k.letter);
                d.suggested_color = Some(k.color);
            }
        }
        Ok(found.into_values().collect())
    }

    /// Versions of a file that were replaced, newest first.
    pub async fn list_versions(&self, drive: Option<&str>, path: &str) -> TdResult<Vec<Node>> {
        Ok(self.runtime(drive).await?.index.read().await.versions(path))
    }

    /// Sets up a drive found by [`Self::discover_drives`] with all its files.
    pub async fn restore_drive(&self, tag: &str, n: NewDrive) -> TdResult<DriveProfile> {
        let admin = self.drive_admin.lock().await;
        let found = self.discover_drives().await?.into_iter().find(|d| d.tag == tag);
        let found = found.ok_or_else(|| TdError::NotFound("This drive is no longer on Telegram".into()))?;
        let profile = self.restore_found(found, &n, false).await?;
        drop(admin);
        if n.mount_now {
            let _ = self.mount(&profile.id).await;
        }
        Ok(profile)
    }

    /// `as_elsewhere` keeps name and colour from the user's other PCs, whatever `n` says.
    pub(crate) async fn restore_found(
        &self,
        found: DiscoveredDrive,
        n: &NewDrive,
        as_elsewhere: bool,
    ) -> TdResult<DriveProfile> {
        let mut profile = self.new_profile(&NewDrive {
            account_id: found.account_id.clone(),
            passphrase: None,
            ..n.clone()
        })?;
        profile.marker_tag = found.tag.clone();
        let d = self.open_drive(profile.clone()).await?;
        if let Some(key) = self.kept_key(&found.tag) {
            d.rt.offer_key(key);
        }
        let r = async {
            d.rt.restore_from_telegram(
                &found.channels,
                found.home.as_ref(),
                found.safety.as_ref(),
                n.passphrase.as_deref(),
            )
            .await?;
            if as_elsewhere {
                self.needs_all_accounts(&d.rt).await?;
            }
            profile.encryption_enabled = d.rt.key().is_some();
            self.settle_look(&d.rt, &mut profile, as_elsewhere).await?;
            d.rt.set_profile(profile.clone());
            self.change_config(|c| {
                c.left_out.retain(|t| *t != profile.marker_tag);
                c.drives.push(profile.clone());
                c.active_drive_id = Some(profile.id.clone());
            })
        }
        .await;
        drop(d);
        if let Err(e) = r {
            self.discard_drive(&profile.id).await;
            return Err(e);
        }
        Ok(profile)
    }

    // ── Mounting ─────────────────────────────────────────────────────────────

    /// Looks again only while a helper program is missing. True when all are there.
    pub(crate) fn refresh_tools_if_missing(&self) -> bool {
        let ready = |t: &MountTools| t.rclone_available && t.winfsp_installed;
        ready(&self.tools.read().unwrap()) || ready(&self.refresh_tools())
    }

    /// A drive spread over several accounts is only whole where all of them are signed in.
    async fn needs_all_accounts(&self, rt: &DriveRuntime) -> TdResult<()> {
        let here: HashSet<String> = self.config().accounts.into_iter().map(|a| a.id).collect();
        let idx = rt.index.read().await;
        let m = idx.meta();
        let folders = m.folders.values().filter(|e| !e.detached).map(|e| &e.chat);
        let mut accounts = folders.chain(&m.home).filter_map(|c| c.account.as_ref());
        match accounts.any(|a| !here.contains(a)) {
            true => Err(TdError::AuthRequired(
                "Sign in with your other Telegram account first".into(),
            )),
            false => Ok(()),
        }
    }

    pub fn refresh_tools(&self) -> MountTools {
        let t = MountTools::detect();
        *self.tools.write().unwrap() = t.clone();
        t
    }

    /// Connects the drive letter. Returns `Cancelled` when `unmount` is called meanwhile.
    pub async fn mount(&self, id: &str) -> TdResult<String> {
        let d = self.drive(id).await?;
        let mut slot = d.mount.lock().await;
        if let Some(m) = slot.as_ref() {
            return Ok(m.letter.clone());
        }
        if self.stopping.load(Ordering::Relaxed) {
            return Err(TdError::Cancelled);
        }
        let mut tools = self.tools.read().unwrap().clone();
        if !tools.ready() {
            tools = self.refresh_tools();
        }
        let stop = self.shutdown.child_token();
        *d.stop_mounting.lock().unwrap() = stop.clone();
        *d.view.lock().unwrap() = MountView {
            busy: true,
            ..Default::default()
        };
        let p = d.rt.profile();
        let start = Mount::start(
            MountRequest {
                letter: &p.letter,
                label: &p.label,
                mode: p.mount_engine,
                url: d.server.url(),
                token: d.server.token.clone(),
                url_with_token: d.server.url_with_token(),
                cache_dir: self.drive_dir(id).join("cache"),
                cache_gb: p.cache_enabled.then_some(p.cache_size_gb),
            },
            &tools,
        );
        let started = tokio::select! {
            r = start => r,
            _ = stop.cancelled() => Err(TdError::Cancelled),
        };
        let mut view = d.view.lock().unwrap();
        match started {
            Ok(m) => {
                let letter = m.letter.clone();
                *view = MountView {
                    since_ms: Some(m.since_ms),
                    letter: Some(letter.clone()),
                    mode: Some(m.mode().into()),
                    ..Default::default()
                };
                *slot = Some(m);
                self.note_connected(id, true);
                Ok(letter)
            }
            Err(e) => {
                *view = MountView {
                    problem: (!matches!(e, TdError::Cancelled)).then(|| e.user_message()),
                    ..Default::default()
                };
                Err(e)
            }
        }
    }

    /// Disconnects the drive letter, or gives up connecting it.
    pub async fn unmount(&self, id: &str) -> TdResult<()> {
        let d = self.drive(id).await?;
        let mut slot = loop {
            // Asked again each time, because another mount may have been waiting for its turn.
            d.stop_mounting.lock().unwrap().cancel();
            if let Ok(slot) = tokio::time::timeout(Duration::from_millis(200), d.mount.lock()).await {
                break slot;
            }
        };
        self.note_connected(id, false);
        let Some(m) = slot.take() else {
            *d.view.lock().unwrap() = MountView::default();
            return Ok(());
        };
        d.view.lock().unwrap().busy = true;
        let r = m.stop().await;
        *d.view.lock().unwrap() = MountView::default();
        // Back up soon rather than after the usual quiet time.
        d.next_backup_ms.store(0, Ordering::Relaxed);
        r
    }

    fn note_connected(&self, id: &str, on: bool) {
        let mut all = self.connected.lock().unwrap();
        let changed = if on { all.insert(id.into()) } else { all.remove(id) };
        if changed {
            let list = all.iter().cloned().collect::<Vec<_>>().join("\n");
            if let Err(e) = write_atomic_utf8(&self.data_dir.join(CONNECTED), &list) {
                tracing::warn!("The connected drives were not noted: {e}");
            }
        }
    }

    /// Whether the drive is mounted, without waiting for a mount that is under way.
    pub async fn is_mounted(&self, id: &str) -> bool {
        self.drives
            .read()
            .await
            .get(id)
            .is_some_and(|d| d.view.lock().unwrap().since_ms.is_some())
    }

    /// Letter of a mounted drive.
    pub async fn mounted_letter(&self, id: &str) -> Option<String> {
        let d = self.drive(id).await.ok()?;
        let view = d.view.lock().unwrap();
        view.connected().then(|| view.letter.clone()).flatten()
    }

    /// Makes Explorer show changes made in the window or on another PC.
    pub(crate) async fn refresh_explorer(&self, id: &str) {
        let Ok(d) = self.drive(id).await else { return };
        // A drive that is just being connected has nothing old to show.
        if !d.view.lock().unwrap().connected() {
            return;
        }
        let slot = d.mount.lock().await;
        if let Some(m) = slot.as_ref() {
            m.refresh().await;
        }
    }

    /// Removes files that rclone no longer needs from cache folders of earlier mounts.
    pub async fn cleanup_cache(&self) -> CleanupReport {
        let mut dirs = vec![(self.data_dir.join("cache"), false)];
        for (id, d) in self.drives.read().await.iter() {
            let in_use = {
                let v = d.view.lock().unwrap();
                v.busy || v.since_ms.is_some()
            };
            dirs.push((self.drive_dir(id).join("cache"), in_use));
        }
        tokio::task::spawn_blocking(move || {
            let mut total = CleanupReport::default();
            for (dir, mounted) in dirs {
                let r = cleanup_old_vfs_cache(&dir, mounted.then_some(REMOTE));
                total.removed_namespaces += r.removed_namespaces;
                total.freed_bytes += r.freed_bytes;
                total.kept_dirty += r.kept_dirty;
                total.skipped_uncertain += r.skipped_uncertain;
            }
            total
        })
        .await
        .unwrap_or_default()
    }

    // ── Files, chats and queue, as used by the window ────────────────────────

    pub async fn list_folder(&self, drive: Option<&str>, path: &str) -> TdResult<Vec<Node>> {
        crate::drive::list(&*self.runtime(drive).await?, path).await
    }

    pub async fn list_trash(&self, drive: Option<&str>) -> TdResult<Vec<Node>> {
        Ok(self.runtime(drive).await?.index.read().await.list(TRASH_ROOT))
    }

    /// The newest files of one kind, see [`MediaCategoryStat::id`].
    pub async fn list_category(&self, drive: Option<&str>, category: &str) -> TdResult<Vec<Node>> {
        let rt = self.runtime(drive).await?;
        let idx = rt.index.read().await;
        let mut found: Vec<&Node> = idx
            .iter()
            .filter(|n| !n.is_dir() && !is_in_trash(&n.path) && categorize_file(&n.path, None) == category)
            .collect();
        found.sort_by_key(|n| std::cmp::Reverse(n.mtime));
        Ok(found.into_iter().take(500).cloned().collect())
    }

    pub async fn search(&self, drive: Option<&str>, query: &str) -> TdResult<Vec<Node>> {
        Ok(self.runtime(drive).await?.index.read().await.search(query, 200))
    }

    pub async fn create_folder(&self, drive: Option<&str>, path: &str) -> TdResult<Node> {
        valid_name(path)?;
        let rt = self.runtime(drive).await?;
        let n = rt.create_folder(path).await?;
        self.refresh_explorer(&rt.id).await;
        Ok(n)
    }

    pub async fn rename_path(&self, drive: Option<&str>, from: &str, to: &str) -> TdResult<()> {
        valid_name(to)?;
        let rt = self.runtime(drive).await?;
        rt.move_or_copy(from, to, false, false).await?;
        self.refresh_explorer(&rt.id).await;
        Ok(())
    }

    /// Moves to the Trash, or deletes for good what is already there.
    pub async fn delete_path(&self, drive: Option<&str>, path: &str) -> TdResult<()> {
        let rt = self.runtime(drive).await?;
        rt.delete(path).await?;
        self.refresh_explorer(&rt.id).await;
        Ok(())
    }

    pub async fn restore_path(&self, drive: Option<&str>, path: &str) -> TdResult<String> {
        let rt = self.runtime(drive).await?;
        let to = rt.restore_from_trash(path).await?;
        self.refresh_explorer(&rt.id).await;
        Ok(to)
    }

    pub async fn empty_trash(&self, drive: Option<&str>) -> TdResult<u64> {
        self.runtime(drive).await?.empty_trash().await
    }

    pub async fn restore_channel(&self, drive: Option<&str>, folder: &str) -> TdResult<()> {
        let rt = self.runtime(drive).await?;
        rt.restore_folder(folder).await?;
        self.refresh_explorer(&rt.id).await;
        Ok(())
    }

    /// Chats whose files can be shown in the drive. The drives' own channels are left out.
    pub async fn list_dialogs(&self, drive: Option<&str>) -> TdResult<Vec<DialogSummary>> {
        let rt = self.runtime(drive).await?;
        let mut own = HashSet::new();
        for d in self.drives.read().await.values() {
            let idx = d.rt.index.read().await;
            own.extend(idx.meta().folders.values().map(|e| e.chat.key()));
            own.extend(idx.meta().home.iter().chain(&idx.meta().safety).map(|h| h.key()));
        }
        let mut chats = rt.storage.list_dialogs(rt.profile().account_id.as_deref()).await?;
        chats.retain(|c| !own.contains(&c.chat.key()));
        Ok(chats)
    }

    pub async fn import_chat(&self, drive: Option<&str>, chat: &ChatRef, title: &str) -> TdResult<u64> {
        let rt = self.runtime(drive).await?;
        let n = rt.import_chat(chat, title).await?;
        self.refresh_explorer(&rt.id).await;
        Ok(n)
    }

    pub async fn set_chat_sync(&self, drive: Option<&str>, key: &str, enabled: bool) -> TdResult<bool> {
        self.runtime(drive).await?.set_chat_sync(key, enabled).await
    }

    pub async fn cancel_upload(&self, drive: &str, id: &str) -> TdResult<bool> {
        let done = self.runtime(Some(drive)).await?.cancel_upload(id).await?;
        self.refresh_explorer(drive).await;
        Ok(done)
    }

    pub async fn retry_uploads(&self, drive: Option<&str>, id: Option<&str>) -> bool {
        let mut any = false;
        for (k, d) in self.drives.read().await.iter() {
            if drive.is_none_or(|x| x == k) {
                any |= d.rt.retry_uploads(id);
            }
        }
        any
    }

    pub async fn resolve_conflict(&self, drive: &str, id: &str, choice: &str) -> TdResult<bool> {
        let r = self.runtime(Some(drive)).await?.resolve_conflict(id, choice).await?;
        self.refresh_explorer(drive).await;
        Ok(r)
    }

    /// Checks Telegram for changes and backs the drive up now.
    pub async fn sync_now(&self, drive: Option<&str>) -> TdResult<()> {
        let id = self.runtime(drive).await?.id.clone();
        let d = self.drive(&id).await?;
        self.sync_drive(&d, true).await
    }

    // ── Background work ──────────────────────────────────────────────────────

    async fn run_ticks(self: Arc<Self>) {
        let mut every = tokio::time::interval(Duration::from_secs(1));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                _ = every.tick() => {}
            }
            for d in self.drives.read().await.values() {
                d.rt.telemetry.lock().unwrap().tick();
            }
        }
    }

    /// Measures each account once and reports the result to its drives.
    async fn run_probes(self: Arc<Self>) {
        let mut greeted = HashSet::new();
        loop {
            let accounts = self.pool.all();
            let mut results: HashMap<String, Option<u64>> = HashMap::new();
            for (id, client) in &accounts {
                if !greeted.contains(id) {
                    match client.me().await {
                        Ok(Some(user)) => {
                            greeted.insert(id.clone());
                            let r = self.change_config(|c| {
                                if let Some(a) = c.accounts.iter_mut().find(|a| a.id == *id) {
                                    a.user_id = user.user_id;
                                    a.label = user.name;
                                    a.phone = user.phone.unwrap_or_default();
                                }
                            });
                            if let Err(e) = r {
                                tracing::warn!("Saving account details failed: {e}");
                            }
                        }
                        Ok(None) => self.session_ended(id),
                        Err(_) => {}
                    }
                }
                let ms = client.ping_ms().await.ok();
                if client.is_signed_out() && self.pool.get(id).is_some() {
                    self.session_ended(id);
                }
                results.insert(id.clone(), ms);
            }
            for d in self.drives.read().await.values() {
                let ms = match (&self.sandbox, d.rt.profile().account_id) {
                    (Some(_), _) => d.rt.storage.ping_ms().await.ok(),
                    (_, Some(a)) => results.get(&a).copied().flatten(),
                    (_, None) => results.values().flatten().min().copied(),
                };
                let was_online = d.rt.telemetry.lock().unwrap().online();
                if was_online.is_none() && ms.is_none() && accounts.is_empty() {
                    continue; // before the first sign-in nothing was asked, so nothing failed
                }
                d.rt.telemetry.lock().unwrap().record_probe(ms);
                if was_online != Some(true) && ms.is_some() {
                    d.rt.retry_uploads(None); // the network is back
                }
            }
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                _ = self.probe_now.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
            }
        }
    }

    fn session_ended(&self, account: &str) {
        self.pool.remove(account);
        self.set_connected(account, false);
        self.events.emit(
            "error",
            None,
            "Telegram ended the session of an account. Sign in again to continue; your files are safe.",
        );
    }

    async fn run_sync(self: Arc<Self>) {
        loop {
            // Wake early when Telegram reports a change in one of the drives' channels.
            let clients = self.pool.all();
            let changed = async {
                let waits = clients.iter().map(|(_, c)| Box::pin(c.updates.notify.notified()));
                if clients.is_empty() {
                    std::future::pending::<()>().await;
                }
                futures_util::future::select_all(waits).await;
                tokio::time::sleep(Duration::from_secs(5)).await; // changes come in bursts
            };
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                _ = changed => {}
            }
            let touched: HashSet<String> = clients
                .iter()
                .flat_map(|(_, c)| c.updates.take_changed())
                .map(|id| id.to_string())
                .collect();
            let drives: Vec<Arc<Drive>> = self.drives.read().await.values().cloned().collect();
            for d in drives {
                if !touched.is_empty() {
                    let idx = d.rt.index.read().await;
                    let m = idx.meta();
                    let mine = m.folders.values().map(|e| &e.chat).chain(&m.home);
                    let mine = mine.chain(m.sync_chats.values().filter(|s| s.enabled).map(|s| &s.chat));
                    if mine.into_iter().any(|c| touched.contains(&c.id)) {
                        // Our own uploads are reported as changes too, so do not check after each one.
                        let wait = if d.rt.has_pending_uploads() { 60_000 } else { 0 };
                        d.next_sync_ms.fetch_min(now_ms() + wait, Ordering::Relaxed);
                    }
                }
                let full = now_ms() >= d.next_sync_ms.load(Ordering::Relaxed);
                if let Err(e) = self.sync_drive(&d, full).await {
                    // Try again in a minute instead of at every round.
                    let retry = now_ms() + 60_000;
                    d.next_sync_ms.fetch_max(retry, Ordering::Relaxed);
                    d.next_backup_ms.store(retry, Ordering::Relaxed);
                    d.rt.log_failure("Synchronising", Err(e));
                }
            }
        }
    }

    /// `full` also looks for changes made elsewhere; otherwise only due backups are written.
    async fn sync_drive(&self, d: &Arc<Drive>, full: bool) -> TdResult<()> {
        if d.rt.is_locked().await {
            return Ok(());
        }
        let rev_before = d.rt.index.read().await.rev();
        if full {
            let minutes = match self.config.read().unwrap() {
                // Telegram reports changes at once. Look more often only when there is somebody to miss.
                c if c.automatic && d.rt.other_pc_active() => 5,
                c if c.automatic => 15,
                c => c.auto_sync_interval_min as i64,
            };
            let next = if minutes == 0 {
                i64::MAX
            } else {
                now_ms() + minutes * 60_000
            };
            d.next_sync_ms.store(next, Ordering::Relaxed);
            // Merge first: a file another PC deleted must not look like a loss.
            d.rt.sync_index().await?;
            if d.rt.reconcile().await? {
                d.next_sync_ms
                    .fetch_min(now_ms() + d.rt.uploads.missing_grace_ms(), Ordering::Relaxed);
            }
            d.rt.check_safety_copies().await?;
            d.rt.import_new_messages().await?;
        }
        let now = now_ms();
        let quiet = now - d.rt.last_change_ms.load(Ordering::Relaxed) > BACKUP_QUIET_MS;
        let overdue = now - d.rt.last_backup_ms().unwrap_or(0) > BACKUP_LATEST_MS;
        let allowed = now >= d.next_backup_ms.load(Ordering::Relaxed);
        // Long uploads must not hold up the backup of everything that is already done.
        let ready = if d.rt.has_pending_uploads() {
            overdue
        } else {
            quiet || overdue
        };
        if allowed && ready && d.rt.needs_backup().await {
            d.rt.sync_index().await?;
        }
        if d.rt.index.read().await.rev() != rev_before {
            self.refresh_explorer(&d.rt.id).await;
        }
        Ok(())
    }

    /// Notices when a mount ends on its own and brings it back.
    async fn run_mount_watch(self: Arc<Self>) {
        let mut failures: HashMap<String, (u32, i64)> = HashMap::new();
        loop {
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            }
            let drives: Vec<Arc<Drive>> = self.drives.read().await.values().cloned().collect();
            for d in drives {
                let id = d.rt.id.clone();
                let died = {
                    // Busy means a mount or unmount is under way.
                    let Ok(mut slot) = d.mount.try_lock() else { continue };
                    let died = slot.as_mut().is_some_and(|m| !m.is_alive());
                    if died {
                        *slot = None;
                    }
                    died
                };
                if died {
                    *d.view.lock().unwrap() = MountView {
                        problem: Some("The drive disconnected. Reconnecting…".into()),
                        ..Default::default()
                    };
                    failures.entry(id.clone()).or_insert((0, 0));
                }
                let Some((tries, next)) = failures.get(&id).copied() else {
                    continue;
                };
                if d.view.lock().unwrap().since_ms.is_some() {
                    failures.remove(&id);
                } else if now_ms() >= next {
                    match self.mount(&id).await {
                        Ok(_) => {
                            failures.remove(&id);
                            d.rt.emit("info", "The drive was reconnected");
                        }
                        // The user does not want it any more.
                        Err(TdError::Cancelled) => {
                            failures.remove(&id);
                        }
                        Err(_) if tries >= 4 => {
                            failures.remove(&id);
                            d.rt.emit("error", "The drive disconnected and could not be reconnected");
                        }
                        Err(_) => {
                            failures.insert(id, (tries + 1, now_ms() + (5_000 << tries)));
                        }
                    }
                }
            }
        }
    }

    /// Disconnects all drives in an orderly way. Unfinished uploads continue at the next start.
    pub async fn shutdown(&self) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shutdown.cancel();
        self.cancel_login().await;
        let drives: Vec<Arc<Drive>> = self.drives.read().await.values().cloned().collect();
        let all = drives.iter().map(|d| async {
            if let Some(m) = d.mount.lock().await.take() {
                if let Err(e) = m.stop().await {
                    tracing::warn!("Disconnecting a drive failed: {e}");
                }
            }
            if !d.rt.has_pending_uploads() && d.rt.needs_backup().await && !d.rt.is_locked().await {
                let _ = tokio::time::timeout(Duration::from_secs(15), d.rt.sync_index()).await;
            }
            d.rt.stop();
        });
        futures_util::future::join_all(all).await;
    }

    // ── Snapshot ─────────────────────────────────────────────────────────────

    async fn derived(&self, d: &Drive) -> Arc<DerivedStats> {
        let safe = d.rt.protected_files().await;
        let idx = d.rt.index.read().await;
        let last = d.derived.lock().unwrap().clone();
        if last.rev == idx.rev() && last.rev != 0 {
            return last;
        }
        let mut media: BTreeMap<&'static str, (u64, u64)> = BTreeMap::new();
        for n in idx.iter().filter(|n| !n.is_dir() && !is_in_trash(&n.path)) {
            let e = media.entry(categorize_file(&n.path, None)).or_default();
            e.0 += 1;
            e.1 += n.size;
        }
        let m = idx.meta();
        let links = m
            .folders
            .values()
            .filter(|e| !e.detached)
            .map(|e| (e.title.clone(), &e.chat))
            .chain(m.home.iter().map(|h| ("Drive root".to_string(), h)))
            .map(|(title, chat)| DriveChannelLink {
                title,
                channel_id: chat.id.clone(),
                url: chat.web_url(),
            })
            .collect();
        let fresh = Arc::new(DerivedStats {
            rev: idx.rev(),
            stats: idx.stats(),
            media: media
                .into_iter()
                .map(|(id, (files, bytes))| MediaCategoryStat {
                    id: id.into(),
                    files,
                    bytes,
                })
                .collect(),
            channels: idx.channel_stats(),
            links,
            safe,
        });
        *d.derived.lock().unwrap() = fresh.clone();
        fresh
    }

    async fn health(&self, d: &Drive, cfg: &AppConfig) -> (DriveHealthSnapshot, Vec<QueueItem>, TelemetrySnapshot) {
        let drive = d.rt.profile();
        let derived = self.derived(d).await;
        let s = &derived.stats;
        let mut queue = d.rt.queue_items(QUEUE_ITEMS).await;
        let conflicts = d.rt.conflict_items();
        let conflict_count = conflicts.len() as u32;
        let locked = d.rt.is_locked().await;
        let (pending_uploads, pending_bytes) = d.rt.pending_uploads();
        let active_uploads = queue.iter().filter(|q| q.status == QueueItemStatus::Uploading).count() as u32;
        let blocked = queue.iter().any(|q| q.status == QueueItemStatus::Blocked);
        queue.extend(conflicts);
        let signed_in = match &drive.account_id {
            Some(a) => cfg.accounts.iter().any(|x| x.id == *a && x.connected),
            None => cfg.accounts.iter().any(|x| x.connected),
        };
        let (tel, online, reliability_pct, probes) = {
            let t = d.rt.telemetry.lock().unwrap();
            (t.snapshot(), t.online(), t.reliability_pct(), t.probes())
        };
        let view = d.view.lock().unwrap();
        let problem = if !signed_in {
            Some("Sign in to this drive's Telegram account again".to_string())
        } else if locked {
            Some("Enter the passphrase to use this encrypted drive".into())
        } else if let Some(p) = &view.problem {
            Some(p.clone())
        } else if blocked {
            Some("An upload needs your attention".into())
        } else {
            None
        };
        let status = if !signed_in || online == Some(false) {
            DriveStatus::Offline
        } else if problem.is_some() || d.rt.storage.flood_wait().remaining_seconds() > 0 {
            DriveStatus::Degraded
        } else if active_uploads > 0 {
            DriveStatus::Syncing
        } else if view.since_ms.is_some() {
            DriveStatus::Healthy
        } else {
            DriveStatus::Idle
        };
        let health = DriveHealthSnapshot {
            mounted: view.since_ms.is_some(),
            mounting: view.busy,
            mounted_since_ms: view.since_ms,
            status,
            latency_ms: tel.latency_ms,
            reliability_pct,
            files: s.files,
            folders: s.folders,
            bytes: s.bytes,
            parts: s.total_parts,
            channels: s.active_channels,
            trash_files: s.trash_files,
            trash_bytes: s.trash_bytes,
            active_uploads,
            pending_uploads,
            pending_bytes,
            conflicts: conflict_count,
            upload_bps: tel.upload_bps,
            download_bps: tel.download_bps,
            probes,
            mode: view.mode.clone(),
            telegram_url: derived.links.first().map(|l| l.url.clone()),
            channel_links: derived.links.clone(),
            last_backup_ms: d.rt.last_backup_ms(),
            safe_files: derived.safe.0,
            stored_files: derived.safe.1,
            locked,
            problem,
            drive,
        };
        (health, queue, tel)
    }

    pub async fn snapshot(&self) -> EngineSnapshot {
        let config = self.config();
        let signed_in = config.accounts.iter().any(|a| a.connected);
        let mut snap = EngineSnapshot {
            needs_credentials: !self.is_sandbox() && self.credentials().telegram().is_none(),
            api_id: self.credentials().api_id,
            paused: self.limiter.is_paused(),
            adding: self.adding(),
            sharing: self.sharing_status(),
            pc_folders: Vec::new(),
            pairing: self.pairing(),
            joining: self.is_joining(),
            signed_in,
            login: self.login_state(),
            tools: self.tools.read().unwrap().clone(),
            finding_drives: self.is_finding_drives(),
            setup_saved: self.sharing.owner_told.lock().unwrap().1 == i64::MAX,
            used_letters: used_letters(),
            drives: Vec::new(),
            active_drive_id: self.active_drive_id(),
            index_rev: 0,
            stats: Default::default(),
            media: Vec::new(),
            channels: Vec::new(),
            sync_chats: Vec::new(),
            queue: Vec::new(),
            telemetry: Default::default(),
            flood_wait_seconds: 0,
            reduced_motion: should_reduce_motion(),
            data_dir: self.data_dir.display().to_string(),
            sandbox: self.sandbox.is_some(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            config,
        };
        // Drives are shown only to someone who is signed in.
        if !signed_in {
            return snap;
        }
        snap.pc_folders = self.pc_folder_views().await;
        let drives = self.drives.read().await.clone();
        let mut flood = FloodWaitState::default();
        for p in &snap.config.drives.clone() {
            let Some(d) = drives.get(&p.id) else { continue };
            let (health, queue, tel) = self.health(d, &snap.config).await;
            let f = d.rt.storage.flood_wait();
            if f.active_until_ms > flood.active_until_ms {
                flood = f;
            }
            snap.telemetry.merge(tel);
            snap.queue.extend(queue);
            if snap.active_drive_id.as_deref() == Some(&p.id) {
                let derived = self.derived(d).await;
                snap.index_rev = derived.rev;
                snap.stats = derived.stats.clone();
                snap.media = derived.media.clone();
                snap.channels = derived.channels.clone();
                snap.sync_chats = d.rt.index.read().await.meta().sync_chats.values().cloned().collect();
            }
            snap.drives.push(health);
        }
        snap.queue.truncate(QUEUE_ITEMS);
        snap.flood_wait_seconds = flood.remaining_seconds();
        snap
    }

    /// Files that would be lost if this PC's data were deleted now.
    pub async fn pending_uploads(&self) -> (u32, u64) {
        let drives = self.drives.read().await;
        drives
            .values()
            .map(|d| d.rt.pending_uploads())
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Where Windows sees `path` of a mounted drive.
    pub async fn explorer_path(&self, drive: &str, path: &str) -> TdResult<String> {
        let letter = self
            .mounted_letter(drive)
            .await
            .ok_or_else(|| TdError::Mount("Connect the drive first".into()))?;
        if path.trim_matches('/').is_empty() {
            return Ok(format!("{letter}:\\"));
        }
        let rt = self.runtime(Some(drive)).await?;
        let idx = rt.index.read().await;
        let node = idx.get(path).ok_or_else(|| TdError::NotFound(path.into()))?;
        Ok(format!("{letter}:{}", node.path.replace('/', "\\")))
    }

    /// The drive and the path on it that belong to a path in Windows.
    pub fn locate(&self, windows_path: &str) -> TdResult<(String, String)> {
        let config = self.config();
        let on_drive = split_windows_path(windows_path).and_then(|(letter, path)| {
            let drive = config.drives.iter().find(|d| d.letter.eq_ignore_ascii_case(&letter));
            drive.map(|d| (d, path))
        });
        let Some((drive, path)) = on_drive else {
            // Somewhere else on this PC.
            let p = windows_path.trim().trim_matches('"');
            let p = p
                .strip_prefix(r"\\?\UNC\")
                .map(|r| format!(r"\\{r}"))
                .unwrap_or_else(|| p.strip_prefix(r"\\?\").unwrap_or(p).into());
            return Ok((String::new(), p));
        };
        if path == "/" {
            return Err(TdError::InvalidInput("Choose a file or a folder on the drive".into()));
        }
        Ok((drive.id.clone(), path))
    }
}

/// `P:\Trip\Film.mkv` becomes `P` and `/Trip/Film.mkv`.
fn split_windows_path(p: &str) -> Option<(String, String)> {
    let p = p.trim().trim_matches('"');
    let p = p.strip_prefix(r"\\?\").unwrap_or(p);
    let (letter, rest) = p.split_once(':')?;
    if letter.len() != 1 || !letter.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let parts: Vec<&str> = rest.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    Some((letter.to_ascii_uppercase(), format!("/{}", parts.join("/"))))
}

#[cfg(test)]
mod tests {
    use super::split_windows_path;

    #[test]
    fn reads_paths_as_explorer_gives_them() {
        let split = |p| split_windows_path(p).map(|(l, p)| format!("{l} {p}"));
        assert_eq!(split(r"p:\Trip\Film 1.mkv").as_deref(), Some("P /Trip/Film 1.mkv"));
        assert_eq!(split(r"\\?\P:\Trip\").as_deref(), Some("P /Trip"));
        assert_eq!(split("P:\\\"").as_deref(), Some("P /")); // `"%1"` with a path that ends with `\`
        assert_eq!(split(r"\\server\share\x"), None);
        assert_eq!(split("Film.mkv"), None);
    }
}
