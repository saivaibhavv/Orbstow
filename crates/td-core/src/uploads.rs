//! Write-behind uploads.
//!
//! Files are accepted onto the local disk first, so copying into the drive runs at disk speed and
//! works offline. A queue then sends them to Telegram and keeps trying until it succeeds. The local
//! copy is removed only after every file entry that waits for it points at the uploaded messages.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::captions::PartCaption;
use crate::crypto::DriveKey;
use crate::db::{JobOp, PartResume, UploadJob};
use crate::drive::DriveRuntime;
use crate::drives::{QueueItem, QueueItemStatus};
use crate::error::{TdError, TdResult};
use crate::index::{FilePart, Node, Removed};
use crate::storage::{ChannelProbe, PartSource, UploadRequest, UPLOAD_BLOCK};
use crate::util::{
    base_of, free_disk_space, is_in_trash, is_system_path, is_temp_name, key_of, norm_path, now_ms, parent_of,
};

/// Pause before a new file is sent, so quick rename or delete sequences cost no traffic.
const SETTLE_MS: i64 = 1_500;
/// Applications usually rename or delete their temporary files well within this time.
/// Files above this size wait longer after they were replaced.
const BIG_REPLACED: u64 = 64 * 1024 * 1024;
const TEMP_SETTLE_MS: i64 = 90_000;
const MAX_BACKOFF_MS: i64 = 5 * 60_000;
/// Disk space that always stays free.
const DISK_RESERVE: u64 = 512 * 1024 * 1024;
/// Save resume information every 8 MiB.
const RESUME_EVERY_BLOCKS: u32 = 16;

/// Limits simultaneous uploads across all drives. The limit can change while uploads run.
pub struct UploadLimiter {
    /// 0 chooses by file size.
    max: AtomicUsize,
    active: AtomicUsize,
    paused: AtomicBool,
    freed: Notify,
}

/// Automatic: one huge file fills the line, many small ones spend their time waiting for answers.
const AUTO_UNITS: usize = 8;

/// A place in the queue, and how many units it takes.
pub struct UploadPermit(Arc<UploadLimiter>, usize);

impl UploadLimiter {
    pub fn new(max: usize) -> Arc<Self> {
        Arc::new(Self {
            max: AtomicUsize::new(max),
            active: AtomicUsize::new(0),
            paused: AtomicBool::new(false),
            freed: Notify::new(),
        })
    }

    pub fn set_max(&self, max: usize) {
        self.max.store(max, Ordering::SeqCst);
        self.freed.notify_waiters();
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
        self.freed.notify_waiters();
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub async fn acquire(self: &Arc<Self>) -> UploadPermit {
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            // Register before checking, or a release in between would be missed.
            freed.as_mut().enable();
            let max = match (self.is_paused(), self.max.load(Ordering::SeqCst)) {
                (true, _) => 0,
                (_, 0) => AUTO_UNITS,
                (_, n) => n,
            };
            let got = self
                .active
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |a| (a < max).then_some(a + 1));
            if got.is_ok() {
                return UploadPermit(self.clone(), 1);
            }
            freed.await;
        }
    }
}

impl UploadPermit {
    pub(crate) fn for_bytes(mut self, bytes: u64) -> Self {
        self.weigh(bytes);
        self
    }

    /// Big files take more units. The limit may be passed for a moment, which only delays the next.
    fn weigh(&mut self, bytes: u64) {
        let units = match bytes >> 20 {
            _ if self.0.max.load(Ordering::SeqCst) != 0 => 1,
            0..=7 => 1,
            8..=63 => 2,
            _ => 4,
        };
        self.0.active.fetch_add(units - self.1, Ordering::SeqCst);
        self.1 = units;
    }
}

impl Drop for UploadPermit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(self.1, Ordering::SeqCst);
        self.0.freed.notify_waiters();
    }
}

struct Slot {
    job: UploadJob,
    /// Set while a worker owns the job.
    running: Option<CancellationToken>,
    /// Needs the user; automatic retries would not help.
    blocked: bool,
}

pub(crate) struct UploadQueue {
    /// Ordered by creation time, then id.
    slots: Mutex<BTreeMap<(i64, String), Slot>>,
    wake: Notify,
    limiter: Arc<UploadLimiter>,
    settle_ms: AtomicI64,
    missing_grace_ms: AtomicI64,
}

impl UploadQueue {
    pub fn new(limiter: Arc<UploadLimiter>) -> Self {
        Self {
            slots: Default::default(),
            wake: Notify::new(),
            limiter,
            settle_ms: AtomicI64::new(SETTLE_MS),
            missing_grace_ms: AtomicI64::new(60_000),
        }
    }

    pub fn missing_grace_ms(&self) -> i64 {
        self.missing_grace_ms.load(Ordering::Relaxed)
    }

    fn with<R>(&self, id: &str, f: impl FnOnce(&mut Slot) -> R) -> Option<R> {
        let mut g = self.slots.lock().unwrap();
        g.iter_mut().find(|((_, k), _)| k == id).map(|(_, s)| f(s))
    }

    fn insert(&self, job: UploadJob, blocked: bool) {
        self.slots.lock().unwrap().insert(
            (job.created_ms, job.id.clone()),
            Slot {
                job,
                running: None,
                blocked,
            },
        );
        self.wake.notify_one();
    }

    fn remove(&self, id: &str) -> Option<Slot> {
        let mut g = self.slots.lock().unwrap();
        let k = g.keys().find(|(_, k)| k == id).cloned()?;
        g.remove(&k)
    }

    /// Marks the next due job as running, or tells how long until one is due.
    fn take_due(&self) -> Result<(UploadJob, CancellationToken), Duration> {
        let now = now_ms();
        let mut wait = 60_000i64;
        for s in self.slots.lock().unwrap().values_mut() {
            if s.running.is_some() || s.blocked {
                continue;
            }
            let left = s.job.not_before_ms - now;
            if left <= 0 {
                let token = CancellationToken::new();
                s.running = Some(token.clone());
                return Ok((s.job.clone(), token));
            }
            wait = wait.min(left);
        }
        Err(Duration::from_millis(wait as u64))
    }

    pub fn is_empty(&self) -> bool {
        self.slots.lock().unwrap().is_empty()
    }
}

/// What a finished PUT did.
pub struct Written {
    pub replaced: bool,
    pub etag: String,
}

/// Deletes an unfinished local copy when the client disconnects mid-write.
struct StagingGuard(Option<PathBuf>);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

enum Outcome {
    Done,
    /// No file wants the data any more.
    Obsolete,
}

/// Enough of a SHA-256 to recognise damage; the index has one for every part.
pub(crate) fn short_sum(sha256: &str) -> String {
    sha256[..32].to_string()
}

impl DriveRuntime {
    // ── Accepting files ──────────────────────────────────────────────────────

    /// Stores a complete file. Returns once it is safe on the local disk and visible in the drive.
    pub async fn write_file<S, E>(
        self: &Arc<Self>,
        path: &str,
        mut body: S,
        expected: Option<u64>,
        mtime: Option<i64>,
    ) -> TdResult<Written>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
    {
        let path = norm_path(path);
        if is_system_path(&path) || is_in_trash(&path) || path == "/" {
            return Err(TdError::PermissionDenied("Files cannot be stored here".into()));
        }
        {
            let idx = self.index.read().await;
            if idx.get(&path).is_some_and(|n| n.is_dir()) {
                return Err(TdError::IsDirectory(path));
            }
            if !idx.get(&parent_of(&path)).is_some_and(|n| n.is_dir()) {
                return Err(TdError::ParentMissing(parent_of(&path)));
            }
        }
        let encrypt = self.profile().encryption_enabled;
        if encrypt && self.key().is_none() {
            return Err(TdError::PermissionDenied(
                "Unlock this encrypted drive in the app first".into(),
            ));
        }
        let staging_dir = self.staging_dir();
        if let Some(free) = free_disk_space(&staging_dir) {
            if free < expected.unwrap_or(0).saturating_add(DISK_RESERVE) {
                return Err(TdError::DiskFull);
            }
        }

        let id = uuid::Uuid::new_v4().simple().to_string();
        let staging = format!("{id}.bin");
        let staging_path = staging_dir.join(&staging);
        let mut guard = StagingGuard(Some(staging_path.clone()));
        let part_size = self.profile().part_size_bytes();

        let mut out = tokio::io::BufWriter::with_capacity(1024 * 1024, tokio::fs::File::create(&staging_path).await?);
        let (mut total, mut in_part) = (0u64, 0u64);
        let mut hasher = Sha256::new();
        let mut hashes = Vec::new();
        let mut since_check = 0u64;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| TdError::Storage(format!("The file was not received completely: {e}")))?;
            out.write_all(&chunk).await?;
            let mut rest: &[u8] = &chunk;
            while !rest.is_empty() {
                let take = ((part_size - in_part) as usize).min(rest.len());
                hasher.update(&rest[..take]);
                in_part += take as u64;
                rest = &rest[take..];
                if in_part == part_size {
                    hashes.push(hex::encode(hasher.finalize_reset()));
                    in_part = 0;
                }
            }
            total += chunk.len() as u64;
            since_check += chunk.len() as u64;
            // The size is unknown for streamed writes, so keep watching the disk.
            if since_check > 64 * 1024 * 1024 {
                since_check = 0;
                if free_disk_space(&staging_dir).is_some_and(|f| f < DISK_RESERVE) {
                    return Err(TdError::DiskFull);
                }
            }
        }
        if in_part > 0 {
            hashes.push(hex::encode(hasher.finalize()));
        }
        if expected.is_some_and(|e| e != total) {
            return Err(TdError::Storage("The file was not received completely".into()));
        }
        out.flush().await?;
        out.get_ref().sync_all().await?;
        drop(out);

        let now = now_ms();
        let mut node = Node::file(&path, total, Vec::new(), mtime.unwrap_or(now));
        let replaces = self.index.read().await.get(&path).is_some();
        // A big file that is saved again and again is sent once it has been quiet for a while.
        let quiet = if replaces && total > BIG_REPLACED { 40 } else { 1 };
        // Telegram rejects empty files; an empty file is fully described by its index entry.
        let job = (total > 0).then(|| UploadJob {
            id: id.clone(),
            staging,
            name: base_of(&path),
            total,
            part_size,
            encrypted: encrypt,
            hashes,
            parts: Vec::new(),
            resume: None,
            attempts: 0,
            not_before_ms: now
                + if is_temp_name(&base_of(&path)) {
                    TEMP_SETTLE_MS
                } else {
                    self.uploads.settle_ms.load(Ordering::Relaxed) * quiet
                },
            error: None,
            created_ms: now,
        });
        node.pending = job.as_ref().map(|j| j.id.clone());

        let (removed, etag) = {
            let mut idx = self.index.write().await;
            let asked = node.mtime;
            node.mtime = idx.distinct_mtime(&path, total, asked);
            self.remember_time(&path, asked, node.mtime);
            let etag = node.etag();
            if !is_temp_name(&base_of(&path)) {
                idx.keep_version(&path, &path, Some(total))?;
            }
            let removed = idx.put_file(node)?;
            idx.flush_with(job.as_ref().map_or(JobOp::None, JobOp::Put))?;
            (removed, etag)
        };
        let replaced = !removed.parts.is_empty() || !removed.jobs.is_empty();
        if let Some(job) = job {
            guard.0 = None;
            self.uploads.insert(job, false);
        }
        self.dispose(removed, 10 * 60_000).await?;
        if replaces && total > 0 {
            self.note_replaced(&path, total);
        }
        self.touch();
        Ok(Written { replaced, etag })
    }

    /// Reloads the queue after a restart.
    pub(crate) async fn recover_uploads(self: &Arc<Self>) -> TdResult<()> {
        let legacy = self.db.take_legacy_jobs();
        if !legacy.is_empty() {
            self.import_legacy_jobs(legacy).await?;
        }
        self.db.drop_legacy_tables();
        let mut known = std::collections::HashSet::new();
        for mut job in self.db.jobs()? {
            known.insert(job.staging.clone());
            let wanted = {
                let mut idx = self.index.write().await;
                for p in &job.parts {
                    idx.hold(p);
                }
                !idx.waiting_for(&job.id).is_empty()
            };
            let parts_needed = job.total.div_ceil(job.part_size) as usize;
            let intact = std::fs::metadata(self.staging_dir().join(&job.staging)).is_ok_and(|m| m.len() == job.total);
            let blocked = wanted && !intact && job.parts.len() < parts_needed;
            job.not_before_ms = 0;
            job.error = blocked.then(|| "The local copy is missing, so this file cannot be uploaded".to_string());
            let id = job.id.clone();
            if blocked && self.db.was_rescued() {
                // Yesterday's list still waits for it. The newest backup has the uploaded file.
                let mut idx = self.index.write().await;
                for p in idx.waiting_for(&id) {
                    idx.remove(&p)?;
                }
                idx.flush()?;
                drop(idx);
                self.uploads.insert(job, true);
                self.discard_job(&id).await?;
                continue;
            }
            self.uploads.insert(job, blocked);
            if !wanted {
                self.discard_job(&id).await?;
            }
        }
        // Copies without a job come from writes that never completed.
        for e in std::fs::read_dir(self.staging_dir())?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".bin") && !known.contains(&name) {
                if self.db.was_rescued() {
                    // Accepted after the copy of the database was made. Its name is lost, not its data.
                    let to = self.dir.join("rescued");
                    std::fs::create_dir_all(&to)?;
                    std::fs::rename(e.path(), to.join(&name))?;
                    continue;
                }
                let _ = std::fs::remove_file(e.path());
            }
        }
        Ok(())
    }

    async fn import_legacy_jobs(&self, legacy: Vec<(String, String, u64, u64)>) -> TdResult<()> {
        for (path, staging, total, part_size) in legacy {
            let from = PathBuf::from(&staging);
            if total == 0 || !std::fs::metadata(&from).is_ok_and(|m| m.len() == total) {
                continue;
            }
            let id = uuid::Uuid::new_v4().simple().to_string();
            let name = format!("{id}.bin");
            std::fs::rename(&from, self.staging_dir().join(&name))?;
            let job = UploadJob {
                id: id.clone(),
                staging: name,
                name: base_of(&path),
                total,
                part_size,
                encrypted: false,
                hashes: Vec::new(),
                parts: Vec::new(),
                resume: None,
                attempts: 0,
                not_before_ms: 0,
                error: None,
                created_ms: now_ms(),
            };
            let mut idx = self.index.write().await;
            idx.mkdirp(&parent_of(&path))?;
            let mut node = Node::file(&path, total, Vec::new(), now_ms());
            node.pending = Some(id);
            idx.put_file(node)?;
            idx.flush_with(JobOp::Put(&job))?;
        }
        Ok(())
    }

    /// Path of the local copy while a file is waiting to upload.
    pub(crate) fn staged_copy(&self, job: &str) -> PathBuf {
        self.staging_dir().join(format!("{job}.bin"))
    }

    // ── Sending ──────────────────────────────────────────────────────────────

    pub(crate) async fn run_uploads(self: Arc<Self>) {
        loop {
            // Take the permit first: a job picked while waiting could be obsolete by its turn.
            let mut permit = tokio::select! {
                _ = self.shutdown.cancelled() => return,
                p = self.uploads.limiter.acquire() => p,
            };
            let (job, token) = match self.uploads.take_due() {
                Ok(next) => next,
                Err(wait) => {
                    // Other drives may use the slot while this one has nothing to send.
                    drop(permit);
                    tokio::select! {
                        _ = self.shutdown.cancelled() => return,
                        _ = self.uploads.wake.notified() => {}
                        _ = tokio::time::sleep(wait) => {}
                    }
                    continue;
                }
            };
            permit.weigh(job.total);
            let me = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                me.run_job(job, token).await;
            });
        }
    }

    async fn run_job(self: &Arc<Self>, mut job: UploadJob, token: CancellationToken) {
        let id = job.id.clone();
        let stop = self.shutdown.child_token();
        let result = {
            let cancel = CancellationToken::new();
            let link = cancel.clone();
            let watcher = tokio::spawn(async move {
                tokio::select! {
                    _ = token.cancelled() => {}
                    _ = stop.cancelled() => {}
                }
                link.cancel();
            });
            let r = self.send_job(&mut job, &cancel).await;
            watcher.abort();
            r
        };
        match result {
            Ok(Outcome::Done) => {}
            Ok(Outcome::Obsolete) => {
                let r = self.discard_job(&id).await;
                self.log_failure("Discarding an upload", r);
            }
            Err(TdError::Cancelled) => {
                // Shutdown or cancelled by the user. If the job still exists it resumes later.
                self.uploads.with(&id, |s| s.running = None);
            }
            Err(e) => self.schedule_retry(&id, e),
        }
        self.telemetry.lock().unwrap().stop_upload(&id);
        self.uploads.wake.notify_one();
    }

    fn schedule_retry(&self, id: &str, e: TdError) {
        let saved = self.uploads.with(id, |s| {
            s.running = None;
            let delay = match &e {
                TdError::FloodWait { seconds } => *seconds as i64 * 1000 + 500,
                TdError::Offline(_) => 15_000,
                TdError::AuthRequired(_) => 60_000,
                // A new channel is created right away, but only once in a row.
                TdError::ChannelMissing(_) if s.job.attempts == 0 => {
                    s.job.attempts = 1;
                    0
                }
                _ => {
                    s.job.attempts += 1;
                    (2_000i64 << s.job.attempts.min(8)).min(MAX_BACKOFF_MS)
                }
            };
            let gone = matches!(e, TdError::Io(_)) && !self.staging_dir().join(&s.job.staging).exists();
            // The second time it is not a hiccup but the disk. Sending it again would not help.
            s.blocked |= gone || (matches!(e, TdError::LocalCopyDamaged) && s.job.attempts >= 2);
            s.job.not_before_ms = now_ms() + delay;
            s.job.error = Some(e.user_message());
            (s.job.clone(), s.blocked)
        });
        if let Some((job, blocked)) = saved {
            if job.attempts == 3 || blocked {
                self.emit("warning", format!("“{}” is not uploaded yet: {e}", job.name));
            }
            self.log_failure("Saving upload state", self.db.save_job(&job));
        }
    }

    async fn send_job(self: &Arc<Self>, job: &mut UploadJob, cancel: &CancellationToken) -> TdResult<Outcome> {
        let count = job.total.div_ceil(job.part_size) as u32;
        let staging = self.staging_dir().join(&job.staging);
        let key = if job.encrypted {
            Some(
                self.key()
                    .ok_or_else(|| TdError::AuthRequired("Unlock this encrypted drive".into()))?,
            )
        } else {
            None
        };
        let started_path = self.index.read().await.waiting_for(&job.id).into_iter().next();
        let Some(path) = started_path else {
            return Ok(Outcome::Obsolete);
        };
        let sent: u64 = job.parts.iter().map(|p| p.size).sum();
        self.telemetry.lock().unwrap().start_upload(
            &job.id,
            &path,
            sent,
            job.total,
            (job.parts.len() as u32 + 1).min(count),
            count,
        );

        while (job.parts.len() as u32) < count {
            // Look the file up again for each part: it may have been renamed or deleted meanwhile.
            let node = {
                let idx = self.index.read().await;
                let p = idx.waiting_for(&job.id).into_iter().next();
                p.and_then(|p| idx.get(&p).cloned())
            };
            let Some(node) = node else { return Ok(Outcome::Obsolete) };
            // Its folder may be gone, so a trashed file goes to the home channel.
            let place = match &node.trashed_from {
                Some(_) => "/".to_string(),
                None => node.path.clone(),
            };
            let chat = self.channel_for(&place).await?;
            let n = job.parts.len() as u32;
            match self
                .send_part(job, n, count, &node, &chat, &staging, key.as_deref(), cancel)
                .await
            {
                Ok(true) => {}
                Ok(false) => return Ok(Outcome::Obsolete),
                Err(TdError::UploadExpired) => {
                    job.resume = None;
                    self.store_progress(job, |s| s.resume = None)?;
                }
                Err(TdError::ChannelMissing(why))
                    if self.storage.probe_channels(std::slice::from_ref(&chat)).await?[..]
                        == [ChannelProbe::Missing] =>
                {
                    // Deleted on Telegram. Parts already sent there are gone as well: start over
                    // in a new channel while the local copy still exists.
                    self.forget_channel(&chat).await?;
                    let lost = std::mem::take(&mut job.parts);
                    job.resume = None;
                    let mut idx = self.index.write().await;
                    for p in &lost {
                        idx.release(p);
                    }
                    drop(idx);
                    self.db.add_garbage(&lost, 0)?;
                    self.store_progress(job, |s| {
                        s.parts.clear();
                        s.resume = None;
                    })?;
                    return Err(TdError::ChannelMissing(why));
                }
                Err(e) => return Err(e),
            }
        }
        self.commit(job).await
    }

    fn store_progress(&self, job: &UploadJob, f: impl FnOnce(&mut UploadJob)) -> TdResult<bool> {
        let saved = self.uploads.with(&job.id, |s| {
            f(&mut s.job);
            s.job.clone()
        });
        match saved {
            Some(j) => self.db.save_job(&j).map(|_| true),
            None => Ok(false),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_part(
        &self,
        job: &mut UploadJob,
        n: u32,
        count: u32,
        node: &Node,
        chat: &crate::index::ChatRef,
        staging: &std::path::Path,
        key: Option<&DriveKey>,
        cancel: &CancellationToken,
    ) -> TdResult<bool> {
        let offset = n as u64 * job.part_size;
        let size = (job.total - offset).min(job.part_size);
        let hash = job.hashes.get(n as usize).cloned();

        if let Some(h) = &hash {
            if let Some(mut same) = self.db.find_chunk(h, chat, key.is_some()).filter(|p| p.size == size) {
                same.chat = Some(chat.clone());
                same.sum = Some(short_sum(h));
                if self.index.read().await.is_part_referenced(&same.tag()) {
                    return self.add_part(job, same, None, true).await;
                }
            }
        }

        let upload_id = format!("{}-{}", &job.id[..16], n + 1);
        let cipher = key.map(|k| k.part_cipher(&k.part_salt(&upload_id)));
        let source = PartSource::open(staging, offset, size, cipher)?;
        let resume = job
            .resume
            .clone()
            .filter(|r| r.part == n)
            .unwrap_or_else(|| PartResume {
                part: n,
                file_id: (rand::rng().next_u64() >> 1) as i64,
                blocks: 0,
            });
        job.resume = Some(resume.clone());
        self.store_progress(job, |s| s.resume = Some(resume.clone()))?;

        let caption = PartCaption {
            path: node.path.clone(),
            part: n + 1,
            parts: count,
            size,
            total: job.total,
            mtime: node.mtime,
            encrypted: key.is_some(),
            upload_id: upload_id.clone(),
            sum: hash.as_deref().map(short_sum),
        }
        .encode(key);
        // Encrypted drives must not reveal names, not even in the document title.
        let file_name = match (key, count) {
            (Some(_), _) => format!("{upload_id}.bin"),
            (None, 1) => node.name(),
            (None, _) => format!("{}.part{:03}", node.name(), n + 1),
        };
        let reached = AtomicU32::new(resume.blocks);
        let progress = |done: u64, blocks: u32| {
            reached.store(blocks, Ordering::Relaxed);
            self.telemetry
                .lock()
                .unwrap()
                .upload_progress(&job.id, offset + done.min(size), n + 1);
            if blocks.is_multiple_of(RESUME_EVERY_BLOCKS) {
                let r = self.store_progress(job, |s| {
                    if let Some(r) = s.resume.as_mut().filter(|r| r.part == n) {
                        r.blocks = blocks;
                    }
                });
                self.log_failure("Saving upload progress", r.map(drop));
            }
        };
        let sent = self
            .storage
            .upload_part(UploadRequest {
                chat,
                file_name: &file_name,
                caption: &caption,
                source: &source,
                upload_id: &upload_id,
                file_id: resume.file_id,
                start_block: resume.blocks,
                progress: &progress,
                cancel,
            })
            .await;
        if sent.is_err() {
            // Nothing that Telegram has already received is sent again after a pause or an error.
            let blocks = reached.load(Ordering::Relaxed);
            job.resume = Some(PartResume { blocks, ..resume });
            self.store_progress(job, |s| s.resume = job.resume.clone())?;
        }
        let msg_id = sent?;
        let sum = source.digest().await?;
        let part = FilePart {
            msg_id,
            size,
            chat: Some(chat.clone()),
            owned: true,
            encrypted: key.is_some(),
            copy: None,
            sum: Some(short_sum(&sum)),
        };
        if hash.as_ref().is_some_and(|h| *h != sum) {
            tracing::error!("The local copy changed on disk before it was sent");
            self.db.add_garbage(&[part], 0)?;
            job.resume = None;
            self.store_progress(job, |s| s.resume = None)?;
            return Err(TdError::LocalCopyDamaged);
        }
        self.add_part(job, part, hash.as_deref(), false).await
    }

    /// Records a finished part. Returns false (and cleans up) if the job was cancelled meanwhile.
    async fn add_part(&self, job: &mut UploadJob, part: FilePart, hash: Option<&str>, reused: bool) -> TdResult<bool> {
        let mut idx = self.index.write().await;
        if reused && !idx.is_part_referenced(&part.tag()) {
            // The message we wanted to reuse was released just now. Send the data instead.
            job.hashes.clear();
            return Ok(true);
        }
        let kept = self.store_progress(job, |s| {
            s.parts.push(part.clone());
            s.resume = None;
            s.attempts = 0;
            s.error = None;
        })?;
        if !kept {
            drop(idx);
            if !reused {
                self.db.add_garbage(&[part], 0)?;
            }
            return Ok(false);
        }
        idx.hold(&part);
        drop(idx);
        if let Some(h) = hash {
            self.db.remember_chunk(h, &part)?;
        }
        job.parts.push(part);
        job.resume = None;
        Ok(true)
    }

    async fn commit(&self, job: &UploadJob) -> TdResult<Outcome> {
        let paths = {
            let mut idx = self.index.write().await;
            let paths = idx.waiting_for(&job.id);
            if paths.is_empty() {
                return Ok(Outcome::Obsolete);
            }
            idx.commit_job(&job.id, &job.parts);
            for p in &job.parts {
                idx.release(p);
            }
            idx.flush_with(JobOp::Delete(&job.id))?;
            paths
        };
        self.uploads.remove(&job.id);
        let _ = std::fs::remove_file(self.staging_dir().join(&job.staging));
        self.telemetry.lock().unwrap().finish_upload(&job.id, &paths[0]);
        // Relocation compares every file's chat with its folder's channel and moves the rest.
        for p in &paths {
            self.mark_misplaced(p);
        }
        self.folders_changed();
        self.touch();
        Ok(Outcome::Done)
    }

    /// Forgets a job and removes everything it produced.
    pub(crate) async fn discard_job(&self, id: &str) -> TdResult<()> {
        let Some(slot) = self.uploads.remove(id) else {
            return Ok(());
        };
        if let Some(t) = &slot.running {
            t.cancel();
        }
        {
            let mut idx = self.index.write().await;
            for p in &slot.job.parts {
                idx.release(p);
            }
        }
        self.db.add_garbage(&slot.job.parts, 0)?;
        self.db.delete_job(id)?;
        let _ = std::fs::remove_file(self.staging_dir().join(&slot.job.staging));
        self.telemetry.lock().unwrap().stop_upload(id);
        Ok(())
    }

    // ── Queue control and view ───────────────────────────────────────────────

    /// Cancels an upload and removes the file, which exists nowhere else yet.
    pub async fn cancel_upload(&self, id: &str) -> TdResult<bool> {
        let removed: Vec<Removed> = {
            let mut idx = self.index.write().await;
            let paths = idx.waiting_for(id);
            let r = paths.iter().filter_map(|p| idx.remove(p).ok()).collect();
            idx.flush()?;
            r
        };
        let existed = !removed.is_empty();
        for r in removed {
            self.dispose(r, 0).await?;
        }
        self.discard_job(id).await?;
        self.touch();
        Ok(existed)
    }

    /// Retries now. `None` retries everything that is waiting.
    pub fn retry_uploads(&self, id: Option<&str>) -> bool {
        let mut any = false;
        for ((_, k), s) in self.uploads.slots.lock().unwrap().iter_mut() {
            if id.is_none_or(|i| i == k) && s.running.is_none() {
                s.blocked = false;
                s.job.not_before_ms = 0;
                s.job.attempts = 0;
                any = true;
            }
        }
        self.uploads.wake.notify_one();
        any
    }

    /// Stops running uploads. They continue at the same place once the limiter lets them.
    pub fn interrupt_uploads(&self) {
        for s in self.uploads.slots.lock().unwrap().values() {
            if let Some(t) = &s.running {
                t.cancel();
            }
        }
    }

    pub fn has_pending_uploads(&self) -> bool {
        !self.uploads.is_empty()
    }

    /// (files, bytes) not yet stored on Telegram.
    pub fn pending_uploads(&self) -> (u32, u64) {
        let g = self.uploads.slots.lock().unwrap();
        let left = |s: &Slot| s.job.total - s.job.parts.iter().map(|p| p.size).sum::<u64>().min(s.job.total);
        (g.len() as u32, g.values().map(left).sum())
    }

    /// Files below a folder that are not on Telegram yet.
    pub async fn pending_below(&self, folder: &str) -> (u32, u64) {
        let inside = format!("{}/", key_of(folder));
        let idx = self.index.read().await;
        let g = self.uploads.slots.lock().unwrap();
        let mut out = (0, 0);
        for s in g.values() {
            let files = idx.waiting_for(&s.job.id);
            // Copies of a file share one upload.
            let here = files.iter().filter(|p| key_of(p).starts_with(&inside)).count();
            if here > 0 {
                out.0 += here as u32;
                out.1 += s.job.total - s.job.parts.iter().map(|p| p.size).sum::<u64>().min(s.job.total);
            }
        }
        out
    }

    pub async fn queue_items(&self, limit: usize) -> Vec<QueueItem> {
        let p = self.profile();
        let idx = self.index.read().await;
        let tel = self.telemetry.lock().unwrap();
        let g = self.uploads.slots.lock().unwrap();
        let mut slots: Vec<&Slot> = g.values().collect();
        slots.sort_by_key(|s| (s.running.is_none(), !s.blocked, s.job.error.is_none()));
        slots
            .into_iter()
            .take(limit)
            .map(|s| {
                let j = &s.job;
                let live = tel.upload(&j.id);
                let path = idx
                    .waiting_for(&j.id)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| format!("/{}", j.name));
                let count = j.total.div_ceil(j.part_size) as u32;
                let begun = j.resume.as_ref().map_or(0, |r| r.blocks as u64 * UPLOAD_BLOCK);
                let sent = (j.parts.iter().map(|p| p.size).sum::<u64>() + begun).min(j.total);
                QueueItem {
                    id: j.id.clone(),
                    drive_id: p.id.clone(),
                    drive_letter: p.letter.clone(),
                    file_name: base_of(&path),
                    folder: parent_of(&path),
                    path,
                    status: match (s.running.is_some(), s.blocked, &j.error) {
                        (true, ..) => QueueItemStatus::Uploading,
                        (_, true, _) => QueueItemStatus::Blocked,
                        (_, _, Some(_)) => QueueItemStatus::RetryWait,
                        _ => QueueItemStatus::Queued,
                    },
                    done_bytes: live.map_or(sent, |l| l.done_bytes),
                    total_bytes: j.total,
                    current_part: live.map_or((j.parts.len() as u32 + 1).min(count), |l| l.current_part),
                    total_parts: count,
                    speed_bps: live.map_or(0, |l| l.speed_bps),
                    detail: if s.running.is_some() { None } else { j.error.clone() },
                    retry_at_ms: (j.error.is_some() && s.running.is_none() && !s.blocked).then_some(j.not_before_ms),
                    updated_at_ms: j.created_ms,
                }
            })
            .collect()
    }

    /// Shortens built-in delays so tests do not have to wait for them.
    #[doc(hidden)]
    pub fn set_test_timing(&self) {
        self.uploads.settle_ms.store(0, Ordering::Relaxed);
        self.uploads.missing_grace_ms.store(0, Ordering::Relaxed);
    }

    #[doc(hidden)]
    pub fn is_uploading(&self, path: &str) -> bool {
        let k = key_of(path);
        self.telemetry
            .lock()
            .unwrap()
            .snapshot()
            .active
            .iter()
            .any(|t| key_of(&t.path) == k && t.done_bytes > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn starts(l: &Arc<UploadLimiter>) -> Option<UploadPermit> {
        tokio::time::timeout(Duration::from_millis(30), l.acquire()).await.ok()
    }

    #[tokio::test]
    async fn the_limiter_weighs_big_files_and_can_be_paused() {
        let l = UploadLimiter::new(0);
        let mut running = Vec::new();
        for _ in 0..2 {
            let mut p = starts(&l).await.unwrap();
            p.weigh(500 << 20);
            running.push(p);
        }
        assert!(starts(&l).await.is_none(), "two huge files fill the line");
        running.clear();
        for _ in 0..8 {
            let mut p = starts(&l).await.unwrap();
            p.weigh(1000);
            running.push(p);
        }
        assert!(starts(&l).await.is_none());

        l.set_max(2);
        running.clear();
        let mut one = starts(&l).await.unwrap();
        one.weigh(500 << 20);
        assert!(starts(&l).await.is_some(), "a number set by hand counts files");
        l.set_paused(true);
        assert!(starts(&l).await.is_none());
        l.set_paused(false);
        assert!(starts(&l).await.is_some());
    }
}
