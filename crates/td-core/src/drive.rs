//! One drive: its index, upload queue, channels and background upkeep.
//!
//! WebDAV and the app window both go through the methods here, so a file deleted in Explorer and
//! one deleted in the app behave the same.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock as StdRwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, RwLock};
use tokio_util::sync::CancellationToken;

use crate::crypto::{CryptoMetadata, DriveKey};
use crate::db::DriveDb;
use crate::drives::DriveProfile;
use crate::error::{TdError, TdResult};
use crate::folders::FolderState;
use crate::index::{IndexStore, Node, NodeKind, Removed};
use crate::safety::SafetyState;
use crate::storage::StorageBackend;
use crate::telemetry::TelemetryStore;
use crate::uploads::{UploadLimiter, UploadQueue};
use crate::util::{
    base_of, is_in_trash, is_system_path, is_temp_name, key_of, norm_path, now_ms, top_channel_folder, TRASH_ROOT,
};

/// Replaced or deleted data stays on Telegram this long, in case an application writes, checks and
/// rolls back.
const GARBAGE_DELAY_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineEvent {
    /// `info`, `success`, `warning` or `error`.
    pub level: String,
    pub message: String,
    pub drive_id: Option<String>,
    pub ts_ms: i64,
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<EngineEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self {
            tx: broadcast::channel(128).0,
        }
    }
}

impl EventBus {
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.tx.subscribe()
    }

    pub fn emit(&self, level: &str, drive_id: Option<&str>, message: impl Into<String>) {
        let message = message.into();
        tracing::info!(level, drive = drive_id, "{message}");
        // No listener is fine: events are for the open window only.
        let _ = self.tx.send(EngineEvent {
            level: level.into(),
            message,
            drive_id: drive_id.map(Into::into),
            ts_ms: now_ms(),
        });
    }
}

pub struct DriveRuntime {
    pub id: String,
    pub dir: PathBuf,
    profile: StdRwLock<DriveProfile>,
    pub index: RwLock<IndexStore>,
    pub db: DriveDb,
    pub storage: Arc<dyn StorageBackend>,
    pub telemetry: Mutex<TelemetryStore>,
    pub events: EventBus,
    key: StdRwLock<Option<Arc<DriveKey>>>,
    spare_key: Mutex<Option<DriveKey>>,
    /// The index was compared with Telegram since the start.
    pub(crate) synced: AtomicBool,
    pub(crate) uploads: UploadQueue,
    pub(crate) folder_state: FolderState,
    pub(crate) safety: SafetyState,
    pub(crate) sync_lock: tokio::sync::Mutex<()>,
    pub(crate) last_change_ms: AtomicI64,
    pub(crate) shutdown: CancellationToken,
}

impl DriveRuntime {
    pub async fn open(
        profile: DriveProfile,
        dir: PathBuf,
        storage: Arc<dyn StorageBackend>,
        limiter: Arc<UploadLimiter>,
        events: EventBus,
    ) -> TdResult<Arc<Self>> {
        std::fs::create_dir_all(dir.join("staging"))?;
        let db = DriveDb::open(&dir.join("drive.db"))?;
        if db.was_rescued() {
            events.emit(
                "warning",
                Some(&profile.id),
                format!(
                    "The list of files of “{}” was damaged on this PC. It was repaired from a copy and your backup on Telegram.",
                    profile.label
                ),
            );
        }
        let mut index = IndexStore::open(db.clone(), Some(&dir.join("index.json")))?;
        if let Some(account) = &profile.account_id {
            index.assign_account(account);
            index.flush()?;
        }
        let key = match crate::secrets::read_secret(&dir.join("key.dat")) {
            Ok(Some(raw)) => Some(Arc::new(DriveKey::from_bytes(&raw)?)),
            Ok(None) => None,
            Err(e) => {
                events.emit(
                    "warning",
                    Some(&profile.id),
                    format!("Encryption key could not be opened: {e}"),
                );
                None
            }
        };
        let rt = Arc::new(Self {
            id: profile.id.clone(),
            folder_state: FolderState::load(&db, profile.tg_folder_id),
            safety: SafetyState::load(&db),
            telemetry: Mutex::new(TelemetryStore::new(&profile.id)),
            profile: StdRwLock::new(profile),
            index: RwLock::new(index),
            db,
            storage,
            events,
            key: StdRwLock::new(key),
            spare_key: Mutex::default(),
            synced: Default::default(),
            uploads: UploadQueue::new(limiter),
            sync_lock: Default::default(),
            last_change_ms: AtomicI64::new(0),
            shutdown: CancellationToken::new(),
            dir,
        });
        rt.recover_uploads().await?;
        Ok(rt)
    }

    /// Starts the upload workers and periodic upkeep.
    pub fn start(self: &Arc<Self>) {
        tokio::spawn(self.clone().run_uploads());
        tokio::spawn(self.clone().run_upkeep());
    }

    pub fn stop(&self) {
        self.shutdown.cancel();
    }

    pub fn profile(&self) -> DriveProfile {
        self.profile.read().unwrap().clone()
    }

    pub fn set_profile(&self, p: DriveProfile) {
        *self.profile.write().unwrap() = p;
    }

    pub fn emit(&self, level: &str, message: impl Into<String>) {
        self.events.emit(level, Some(&self.id), message);
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.dir.join("staging")
    }

    pub(crate) fn touch(&self) {
        self.last_change_ms.store(now_ms(), Ordering::Relaxed);
    }

    // ── Encryption key ───────────────────────────────────────────────────────

    pub fn key(&self) -> Option<Arc<DriveKey>> {
        self.key.read().unwrap().clone()
    }

    /// A key that the user's other PC has left. It is used if the drive turns out to be encrypted.
    pub(crate) fn offer_key(&self, key: DriveKey) {
        *self.spare_key.lock().unwrap() = Some(key);
    }

    pub(crate) fn take_spare_key(&self, meta: &CryptoMetadata) -> Option<DriveKey> {
        self.spare_key.lock().unwrap().take().filter(|k| k.matches(meta))
    }

    pub(crate) fn store_key(&self, key: DriveKey) -> TdResult<()> {
        crate::secrets::write_secret(&self.dir.join("key.dat"), &key.to_bytes())?;
        *self.key.write().unwrap() = Some(Arc::new(key));
        Ok(())
    }

    /// Turns encryption on for new uploads. Existing files stay as they are and stay readable.
    pub async fn enable_encryption(&self, passphrase: &str) -> TdResult<()> {
        let existing = self.index.read().await.meta().crypto.clone();
        let phrase = passphrase.to_string();
        // Key derivation is deliberately slow; keep it off the async threads.
        let (key, meta) = tokio::task::spawn_blocking(move || match existing {
            Some(m) => DriveKey::unlock(&phrase, &m).map(|k| (k, m)),
            None => DriveKey::create(&phrase),
        })
        .await
        .map_err(|e| TdError::Crypto(e.to_string()))??;
        self.store_key(key)?;
        let mut idx = self.index.write().await;
        idx.update_meta(|m| m.crypto = Some(meta));
        idx.flush()?;
        drop(idx);
        self.touch();
        Ok(())
    }

    pub async fn is_locked(&self) -> bool {
        self.key().is_none() && self.index.read().await.meta().crypto.is_some()
    }

    // ── File operations ──────────────────────────────────────────────────────

    /// Refuses folders Windows creates on its own, and direct changes inside the Trash.
    pub(crate) fn check_writable(path: &str) -> TdResult<()> {
        if is_system_path(path) {
            return Err(TdError::PermissionDenied(
                "Windows system folders are not stored".into(),
            ));
        }
        if is_in_trash(path) {
            return Err(TdError::PermissionDenied("Use the app to manage the Trash".into()));
        }
        Ok(())
    }

    /// Whether the last part of the path is stored with other upper and lower case letters.
    pub(crate) async fn has_other_case(&self, path: &str) -> bool {
        let idx = self.index.read().await;
        idx.get(path).is_some_and(|n| n.name() != base_of(path))
    }

    pub async fn create_folder(&self, path: &str) -> TdResult<Node> {
        Self::check_writable(path)?;
        let node = {
            let mut idx = self.index.write().await;
            let n = idx.mkdir(path)?;
            idx.flush()?;
            n
        };
        self.touch();
        self.folders_changed();
        Ok(node)
    }

    /// Moves to the Trash. Short-lived application files and empty folders are removed outright.
    pub async fn delete(&self, path: &str) -> TdResult<()> {
        if is_in_trash(path) {
            return self.delete_forever(path).await;
        }
        self.delete_if(path, |_| true).await.map(drop)
    }

    /// Only if `check` still agrees when nobody else can change the drive. False when it does not.
    pub(crate) async fn delete_if(&self, path: &str, check: impl FnOnce(&IndexStore) -> bool + Send) -> TdResult<bool> {
        self.delete_at(path, now_ms(), check).await
    }

    /// The same, with the time that the Trash shows.
    pub(crate) async fn delete_at(
        &self,
        path: &str,
        at: i64,
        check: impl FnOnce(&IndexStore) -> bool + Send,
    ) -> TdResult<bool> {
        let mut idx = self.index.write().await;
        if !check(&idx) {
            return Ok(false);
        }
        let node = idx
            .get(path)
            .cloned()
            .ok_or_else(|| TdError::NotFound(norm_path(path)))?;
        if node.path == "/" {
            return Err(TdError::PermissionDenied("The drive root cannot be deleted".into()));
        }
        let disposable = if node.is_dir() {
            !idx.has_children(path)
        } else {
            node.size == 0 || is_temp_name(&node.name())
        };
        let removed = if disposable {
            if let Some(original) = &node.origin {
                // Office moves the old file aside under a temporary name and then deletes it.
                idx.keep_version(path, original, None)?;
            }
            idx.remove(path)?
        } else {
            let place = idx.trash(path)?;
            idx.update(&place, |n| n.trashed_at = Some(at));
            Removed::default()
        };
        let was_channel = Self::detach_folder(&mut idx, &node.path);
        idx.flush()?;
        drop(idx);
        self.dispose(removed, GARBAGE_DELAY_MS).await?;
        if was_channel {
            self.folders_changed();
        }
        self.touch();
        Ok(true)
    }

    pub async fn delete_forever(&self, path: &str) -> TdResult<()> {
        if !is_in_trash(path) || key_of(path) == key_of(TRASH_ROOT) {
            return Err(TdError::InvalidInput(
                "Only items in the Trash can be deleted permanently".into(),
            ));
        }
        let removed = {
            let mut idx = self.index.write().await;
            let r = idx.remove(path)?;
            idx.flush()?;
            r
        };
        self.dispose(removed, 0).await?;
        self.touch();
        Ok(())
    }

    pub async fn empty_trash(&self) -> TdResult<u64> {
        let (count, removed) = {
            let mut idx = self.index.write().await;
            if idx.get(TRASH_ROOT).is_none() {
                return Ok(0);
            }
            let count = idx.stats().trash_files;
            let r = idx.remove(TRASH_ROOT)?;
            idx.flush()?;
            (count, r)
        };
        self.dispose(removed, 0).await?;
        self.touch();
        Ok(count)
    }

    pub async fn restore_from_trash(&self, path: &str) -> TdResult<String> {
        let restored = {
            let mut idx = self.index.write().await;
            let p = idx.untrash(path)?;
            idx.flush()?;
            p
        };
        self.touch();
        self.mark_misplaced(&restored);
        self.folders_changed();
        Ok(restored)
    }

    /// Moves or copies. Returns whether something at the destination was replaced.
    pub async fn move_or_copy(&self, from: &str, to: &str, overwrite: bool, copy: bool) -> TdResult<bool> {
        let done = self.move_or_copy_if(from, to, overwrite, copy, |_| true).await?;
        Ok(done.unwrap_or(false))
    }

    /// Like [`Self::delete_if`]. `None` when nothing was done.
    pub(crate) async fn move_or_copy_if(
        &self,
        from: &str,
        to: &str,
        overwrite: bool,
        copy: bool,
        check: impl FnOnce(&mut IndexStore) -> bool + Send,
    ) -> TdResult<Option<bool>> {
        Self::check_writable(from)?;
        Self::check_writable(to)?;
        let (replaced, removed) = {
            let mut idx = self.index.write().await;
            if !check(&mut idx) {
                return Ok(None);
            }
            let same = key_of(from) == key_of(to);
            let replaced = !same && idx.get(to).is_some();
            let (src, size, mtime) = idx
                .get(from)
                .map(|n| (n.path.clone(), n.size, n.mtime))
                .ok_or_else(|| TdError::NotFound(norm_path(from)))?;
            let other_mtime = (replaced && overwrite).then(|| idx.distinct_mtime(to, size, mtime));
            if replaced && overwrite {
                // What was there is kept: files as an older version, folders in the Trash.
                if idx.has_children(to) && !key_of(from).starts_with(&format!("{}/", key_of(to))) {
                    idx.trash(to)?;
                } else if !is_temp_name(&base_of(to)) {
                    idx.keep_version(to, to, Some(size))?;
                }
            }
            let removed = if copy {
                idx.copy_node(from, to, overwrite)?
            } else {
                idx.move_node(from, to, overwrite)?
            };
            if let Some(t) = other_mtime.filter(|t| *t != mtime) {
                idx.update(to, |n| n.mtime = t);
            }
            if !copy {
                Self::rename_folder_entry(&mut idx, &src, &norm_path(to));
                let aside = (!is_temp_name(&base_of(&src)) && is_temp_name(&base_of(to))).then_some(src);
                if idx.get(to).is_some_and(|n| !n.is_dir() && n.origin != aside) {
                    idx.update(to, |n| n.origin = aside);
                }
            }
            idx.flush()?;
            (replaced, removed)
        };
        self.dispose(removed, GARBAGE_DELAY_MS).await?;
        if top_channel_folder(from) != top_channel_folder(to) {
            self.mark_misplaced(to);
        }
        if !copy {
            self.caption_outdated(to).await;
        }
        self.folders_changed();
        self.touch();
        Ok(Some(replaced))
    }

    pub async fn set_mtime(&self, path: &str, mtime: i64) -> TdResult<()> {
        let mut idx = self.index.write().await;
        let mtime = self.remembered_time(path, mtime).unwrap_or(mtime);
        if !idx.update(path, |n| n.mtime = mtime) {
            return Err(TdError::NotFound(norm_path(path)));
        }
        idx.flush()?;
        drop(idx);
        self.touch();
        Ok(())
    }

    /// Schedules messages for deletion and drops uploads that no file needs any more.
    pub(crate) async fn dispose(&self, removed: Removed, delay_ms: i64) -> TdResult<()> {
        if !removed.parts.is_empty() {
            self.db.add_garbage(&removed.parts, delay_ms)?;
        }
        for job in removed.jobs {
            if self.index.read().await.waiting_for(&job).is_empty() {
                self.discard_job(&job).await?;
            }
        }
        Ok(())
    }

    /// No message waits for its deletion.
    #[doc(hidden)]
    pub fn nothing_to_delete(&self) -> TdResult<bool> {
        Ok(self.db.due_garbage(0, 1)?.is_empty())
    }

    /// Deletes messages that no file uses. Anything still referenced is simply forgotten here.
    pub async fn collect_garbage(&self) -> TdResult<usize> {
        if self.db.due_garbage(self.garbage_grace_ms(), 1)?.is_empty() {
            return Ok(0);
        }
        self.check_clock().await?;
        let due = self.db.due_garbage(self.garbage_grace_ms(), 100)?;
        if due.is_empty() {
            return Ok(0);
        }
        let unused: Vec<_> = {
            // The write lock keeps an upload from reusing a message we are about to delete.
            let idx = self.index.write().await;
            let copies = due.iter().filter_map(|p| idx.meta().copy_of(p));
            let unused: Vec<_> = due
                .iter()
                .cloned()
                .chain(copies)
                .filter(|p| !idx.is_part_referenced(&p.tag()))
                .collect();
            self.db.forget_chunks(&unused)?;
            unused
        };
        match self.storage.delete_parts(&unused).await {
            // The channel is gone, so its messages are too.
            Ok(()) | Err(TdError::ChannelMissing(_)) => {}
            Err(e) => return Err(e),
        }
        self.db.clear_garbage(&due)?;
        Ok(unused.len())
    }

    // ── Upkeep ───────────────────────────────────────────────────────────────

    async fn run_upkeep(self: Arc<Self>) {
        let mut next_garbage = now_ms() + 30_000;
        loop {
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                _ = self.folder_state.changed.notified() => {
                    // Explorer creates "New folder" and renames it a moment later. Waiting avoids
                    // creating a channel only to rename it.
                    tokio::select! {
                        _ = self.shutdown.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(20)) => {}
            }
            self.log_failure("Channel upkeep", self.sync_folders().await);
            if !self.has_pending_uploads() || now_ms() >= next_garbage {
                self.log_failure("Protecting files", self.protect().await);
            }
            self.log_failure("Copying the database", self.copy_database().await);
            if now_ms() >= next_garbage {
                next_garbage = now_ms() + 60_000;
                loop {
                    match self.collect_garbage().await {
                        Ok(n) if n > 0 => {}
                        r => {
                            self.log_failure("Cleanup", r.map(drop));
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Background work is retried on the next round, so failures are logged, not shown.
    pub(crate) fn log_failure(&self, what: &str, r: TdResult<()>) {
        match r {
            Ok(()) | Err(TdError::Offline(_)) | Err(TdError::AuthRequired(_)) => {}
            Err(e) => tracing::warn!(drive = %self.id, "{what}: {e}"),
        }
    }
}

/// A folder listing for the app window.
pub async fn list(rt: &DriveRuntime, path: &str) -> TdResult<Vec<Node>> {
    let idx = rt.index.read().await;
    match idx.get(path) {
        Some(n) if n.kind == NodeKind::Dir => {}
        Some(_) => return Err(TdError::NotDirectory(norm_path(path))),
        None => return Err(TdError::NotFound(norm_path(path))),
    }
    let mut out = idx.list(path);
    if key_of(path) == "/" {
        out.retain(|n| !is_in_trash(&n.path));
    }
    Ok(out)
}
