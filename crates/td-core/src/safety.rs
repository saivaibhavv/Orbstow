//! Protection against losing files: a second copy of every message in a channel of its own, older
//! versions of files that were saved again, and captions that stay true after a rename.
//!
//! None of this sends a file twice. Telegram copies messages on its side, and a version simply
//! keeps using the messages it already has.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::captions::PartCaption;
use crate::db::DriveDb;
use crate::drive::DriveRuntime;
use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, FilePart};
use crate::util::{is_in_trash, key_of, now_ms, top_channel_folder};

const DAY_MS: i64 = 86_400_000;
const KEEP_VERSIONS: usize = 10;
const KEEP_VERSIONS_MS: i64 = 30 * DAY_MS;
/// While several PCs use a drive, one that is offline may still need a message deleted here.
const SHARED_GARBAGE_MS: i64 = 7 * DAY_MS;
/// Another PC counts as in use this long after its last snapshot.
const OTHER_PC_MS: i64 = 30 * DAY_MS;
/// Messages per request and requests per round.
const MANY_REPLACED: u32 = 200;
const REPLACED_WINDOW_MS: i64 = 10 * 60_000;
const BIG: u64 = 256 * 1024 * 1024;
const BATCH: usize = 50;
const ROUNDS: usize = 10;
const MAX_RENAMED: usize = 5_000;

pub(crate) struct SafetyState {
    /// Index revision for which every file has its copy.
    done_rev: AtomicU64,
    /// Messages Telegram would not copy. Tried again after a restart.
    refused: Mutex<HashSet<String>>,
    /// Files whose caption may still show an old name.
    renamed: Mutex<BTreeSet<String>>,
    next_expiry_ms: AtomicI64,
    next_check_ms: AtomicI64,
    create: tokio::sync::Mutex<()>,
    /// Messages that returned wrong data. Their safety copy is used instead.
    damaged: Mutex<HashSet<String>>,
    replaced: Mutex<Replaced>,
    /// Times that were changed by `distinct_mtime`: what was asked for and what was given.
    times: Mutex<HashMap<String, (i64, i64)>>,
}

/// Files that were overwritten lately.
#[derive(Default)]
struct Replaced {
    since_ms: i64,
    count: u32,
    /// Big files: how often since the window began.
    big: HashMap<String, u32>,
}

impl SafetyState {
    pub fn load(db: &DriveDb) -> Self {
        Self {
            done_rev: AtomicU64::new(0),
            refused: Default::default(),
            renamed: Mutex::new(db.get_json("renamed").unwrap_or_default()),
            next_expiry_ms: AtomicI64::new(0),
            next_check_ms: AtomicI64::new(0),
            create: Default::default(),
            damaged: Default::default(),
            replaced: Default::default(),
            times: Default::default(),
        }
    }
}

impl DriveRuntime {
    /// One round of upkeep. Stops early when Telegram asks for a pause.
    pub(crate) async fn protect(&self) -> TdResult<()> {
        self.expire_old_versions().await?;
        self.make_safety_copies().await?;
        self.update_captions().await
    }

    // ── Safety copies ────────────────────────────────────────────────────────

    async fn ensure_safety(&self) -> TdResult<ChatRef> {
        let _guard = self.safety.create.lock().await;
        if let Some(c) = self.index.read().await.meta().safety.clone() {
            return Ok(c);
        }
        let p = self.profile();
        let about = format!(
            "Second copy of every file of an Orbstow drive, used when something is lost. Please do not delete. {}",
            p.safety_tag()
        );
        let title = format!("{} (safety copy)", p.label);
        let chat = self
            .storage
            .create_channel(&title, &about, p.account_id.as_deref())
            .await?;
        let mut idx = self.index.write().await;
        idx.update_meta(|m| m.safety = Some(chat.clone()));
        idx.flush()?;
        drop(idx);
        self.folders_changed();
        Ok(chat)
    }

    /// Copies messages that exist only once, on Telegram's side. Returns how many files' parts got one.
    pub async fn make_safety_copies(&self) -> TdResult<usize> {
        if !self.profile().safety_copies {
            return Ok(0);
        }
        let rev = self.index.read().await.rev();
        if self.safety.done_rev.load(Ordering::Relaxed) == rev {
            return Ok(0);
        }
        let mut done = 0;
        for _ in 0..ROUNDS {
            let (from, parts, more) = {
                let idx = self.index.read().await;
                let m = idx.meta();
                let refused = self.safety.refused.lock().unwrap();
                let mut single: BTreeMap<String, (ChatRef, BTreeMap<i32, FilePart>)> = BTreeMap::new();
                for p in idx.iter().flat_map(|n| &n.parts) {
                    let Some(chat) = p.chat.as_ref().filter(|c| c.is_channel()) else {
                        continue;
                    };
                    let stored_there = m.safety.as_ref().is_some_and(|s| s.key() == chat.key());
                    // Accounts cannot copy each other's messages.
                    let other_account = m.safety.as_ref().is_some_and(|s| s.account != chat.account);
                    if !p.owned || stored_there || other_account || m.copy_of(p).is_some() {
                        continue;
                    }
                    if !refused.contains(&p.tag()) {
                        let of_chat = single
                            .entry(chat.key())
                            .or_insert_with(|| (chat.clone(), BTreeMap::new()));
                        of_chat.1.insert(p.msg_id, p.clone());
                    }
                }
                let more = single.len() > 1 || single.values().any(|(_, p)| p.len() > BATCH);
                match single.into_values().next() {
                    Some((chat, p)) => (chat, p.into_values().take(BATCH).collect::<Vec<_>>(), more),
                    None => {
                        self.safety.done_rev.store(idx.rev(), Ordering::Relaxed);
                        return Ok(done);
                    }
                }
            };
            let to = self.ensure_safety().await?;
            if to.account != from.account {
                continue; // just created for another account; the next round skips these
            }
            let ids: Vec<i32> = parts.iter().map(|p| p.msg_id).collect();
            let copies = match self.storage.forward_messages(&from, &ids, &to).await {
                Ok(c) => c,
                Err(TdError::ChannelMissing(_)) => {
                    // Either side may be gone. `reconcile` finds out which and repairs it.
                    return Ok(done);
                }
                Err(e) => return Err(e),
            };
            let mut made: HashMap<String, String> = HashMap::new();
            for (p, id) in parts.iter().zip(copies) {
                match id {
                    Some(id) => drop(made.insert(p.tag(), format!("{}:{id}", to.key()))),
                    None => drop(self.safety.refused.lock().unwrap().insert(p.tag())),
                }
            }
            done += made.len();
            self.set_copies(&made).await?;
            if !more {
                break;
            }
        }
        Ok(done)
    }

    /// Records safety copies: message tag to the tag of its copy.
    async fn set_copies(&self, made: &HashMap<String, String>) -> TdResult<()> {
        let mut idx = self.index.write().await;
        let mut used = HashSet::new();
        let paths: Vec<String> = idx
            .iter()
            .filter(|n| n.parts.iter().any(|p| made.contains_key(&p.tag())))
            .map(|n| n.path.clone())
            .collect();
        for path in paths {
            idx.update(&path, |n| {
                for p in &mut n.parts {
                    let tag = p.tag();
                    if let Some(c) = made.get(&tag) {
                        p.copy = Some(c.clone());
                        used.insert(tag);
                    }
                }
            });
        }
        // A file deleted while Telegram was copying leaves its copy behind.
        let m = idx.meta();
        let orphans: Vec<FilePart> = made
            .iter()
            .filter(|(t, _)| !used.contains(*t))
            .filter_map(|(_, c)| {
                let (_, id) = c.rsplit_once(':')?;
                Some(FilePart {
                    msg_id: id.parse().ok()?,
                    size: 0,
                    chat: m.safety.clone(),
                    owned: true,
                    encrypted: false,
                    copy: None,
                    sum: None,
                })
            })
            .collect();
        idx.flush()?;
        drop(idx);
        self.db.add_garbage(&orphans, 0)?;
        self.touch();
        Ok(())
    }

    /// Makes new copies for those the user deleted in the safety channel. Once a day is enough.
    pub(crate) async fn check_safety_copies(&self) -> TdResult<()> {
        if now_ms() < self.safety.next_check_ms.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(chat) = self.index.read().await.meta().safety.clone() else {
            return Ok(());
        };
        let prefix = format!("{}:", chat.key());
        let mut ids: Vec<i32> = {
            let idx = self.index.read().await;
            let copies = idx.iter().flat_map(|n| &n.parts).filter_map(|p| p.copy.as_ref());
            copies.filter_map(|c| c.strip_prefix(&prefix)?.parse().ok()).collect()
        };
        ids.sort_unstable();
        ids.dedup();
        let mut lost = HashSet::new();
        for batch in ids.chunks(100) {
            let found = self.storage.message_captions(&chat, batch).await?;
            lost.extend(
                batch
                    .iter()
                    .filter(|i| !found.contains_key(i))
                    .map(|i| format!("{prefix}{i}")),
            );
        }
        if !lost.is_empty() {
            let mut idx = self.index.write().await;
            let is_lost = |p: &FilePart| p.copy.as_ref().is_some_and(|c| lost.contains(c));
            let hit = idx.iter().filter(|n| n.parts.iter().any(is_lost));
            let paths: Vec<String> = hit.map(|n| n.path.clone()).collect();
            for p in paths {
                idx.update(&p, |n| {
                    n.parts.iter_mut().filter(|p| is_lost(p)).for_each(|p| p.copy = None)
                });
            }
            idx.flush()?;
        }
        self.safety.next_check_ms.store(now_ms() + DAY_MS, Ordering::Relaxed);
        Ok(())
    }

    /// Files and their stored parts that have a second copy, and files that should have one.
    pub async fn protected_files(&self) -> (u64, u64) {
        let idx = self.index.read().await;
        let m = idx.meta();
        let (mut safe, mut all) = (0, 0);
        for n in idx
            .iter()
            .filter(|n| !n.parts.is_empty() && n.parts.iter().all(|p| p.owned))
        {
            all += 1;
            let has_copy = |p: &FilePart| {
                m.copy_of(p).is_some()
                    || (m.safety.is_some() && p.chat.as_ref().map(ChatRef::key) == m.safety.as_ref().map(ChatRef::key))
            };
            safe += n.parts.iter().all(has_copy) as u64;
        }
        (safe, all)
    }

    // ── Damaged data, clocks and unusual changes ─────────────────────────────

    /// Programs set the time once more after writing. They get the same answer as before.
    pub(crate) fn remember_time(&self, path: &str, asked: i64, given: i64) {
        let mut times = self.safety.times.lock().unwrap();
        match asked == given {
            true => times.remove(&key_of(path)),
            false => times.insert(key_of(path), (asked / 1000, given)),
        };
    }

    pub(crate) fn remembered_time(&self, path: &str, asked: i64) -> Option<i64> {
        let times = self.safety.times.lock().unwrap();
        times.get(&key_of(path)).filter(|t| t.0 == asked / 1000).map(|t| t.1)
    }

    pub(crate) fn is_damaged(&self, part: &FilePart) -> bool {
        self.safety.damaged.lock().unwrap().contains(&part.tag())
    }

    pub(crate) fn mark_damaged(&self, part: &FilePart) {
        if self.safety.damaged.lock().unwrap().insert(part.tag()) {
            tracing::error!("Telegram returned wrong data for message {}", part.tag());
        }
    }

    /// Must succeed before anything is deleted because of its age.
    pub(crate) async fn check_clock(&self) -> TdResult<()> {
        let error = crate::util::follow_clock(self.storage.server_time_ms().await?);
        if error != 0 {
            tracing::warn!("The clock of this PC is wrong by {} s", error / 1000);
        }
        Ok(())
    }

    /// Tells about two things worth knowing early: programs that overwrite everything, as ransomware
    /// does, and big files that are sent again with every small change.
    pub(crate) fn note_replaced(&self, path: &str, size: u64) {
        let (mut many, mut big) = (false, false);
        {
            let mut r = self.safety.replaced.lock().unwrap();
            if now_ms() - r.since_ms > REPLACED_WINDOW_MS {
                r.since_ms = now_ms();
                r.count = 0;
                r.big.retain(|_, n| *n >= 3); // told once is enough
            }
            r.count += 1;
            many = many || r.count == MANY_REPLACED;
            if size >= BIG {
                let n = r.big.entry(key_of(path)).or_default();
                *n += 1;
                big = big || *n == 3;
            }
        }
        if many {
            self.emit(
                "warning",
                format!(
                    "{MANY_REPLACED} files were overwritten within a few minutes. If that was not you, disconnect this \
                     drive and check your PC. The older versions are kept for 30 days."
                ),
            );
        }
        if big {
            self.emit(
                "info",
                format!(
                    "“{}” changes often and is sent completely each time. Keep databases and virtual disks on this PC.",
                    crate::util::base_of(path)
                ),
            );
        }
    }

    /// Once a day, so a damaged database costs nothing but a moment.
    pub(crate) async fn copy_database(&self) -> TdResult<()> {
        let db = self.dir.join("drive.db");
        let age = std::fs::metadata(db.with_extension("bak"))
            .and_then(|m| m.modified())
            .map(|t| t.elapsed().unwrap_or_default());
        if age.is_ok_and(|a| a < Duration::from_secs(86_400)) {
            return Ok(());
        }
        tokio::task::spawn_blocking(move || DriveDb::copy_file(&db))
            .await
            .map_err(|e| TdError::Storage(e.to_string()))?
    }

    // ── Older versions ───────────────────────────────────────────────────────

    async fn expire_old_versions(&self) -> TdResult<()> {
        if now_ms() < self.safety.next_expiry_ms.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.check_clock().await?;
        let now = now_ms();
        let removed = {
            let mut idx = self.index.write().await;
            let r = idx.expire_versions(now - KEEP_VERSIONS_MS, KEEP_VERSIONS)?;
            idx.flush()?;
            r
        };
        self.safety.next_expiry_ms.store(now + 3_600_000, Ordering::Relaxed);
        if !removed.parts.is_empty() {
            self.dispose(removed, 0).await?;
            self.touch();
        }
        Ok(())
    }

    // ── Several PCs ──────────────────────────────────────────────────────────

    pub(crate) fn saw_other_pc(&self, at_ms: i64) -> TdResult<()> {
        let known: i64 = self.db.get("other_pc_ms").and_then(|s| s.parse().ok()).unwrap_or(0);
        if at_ms > known {
            self.db.set("other_pc_ms", &at_ms.to_string())?;
        }
        Ok(())
    }

    pub fn other_pc_active(&self) -> bool {
        let seen: i64 = self.db.get("other_pc_ms").and_then(|s| s.parse().ok()).unwrap_or(0);
        now_ms() - seen < OTHER_PC_MS
    }

    /// How much longer than usual deleted data stays on Telegram.
    pub(crate) fn garbage_grace_ms(&self) -> i64 {
        if self.other_pc_active() {
            SHARED_GARBAGE_MS
        } else {
            0
        }
    }

    // ── Captions ─────────────────────────────────────────────────────────────

    /// Remembers files below `path` whose captions show an old name. Only text is sent for them.
    pub(crate) async fn caption_outdated(&self, path: &str) {
        let files: Vec<String> = {
            let idx = self.index.read().await;
            let nodes = idx.subtree(path).into_iter();
            nodes.filter(|n| !n.parts.is_empty()).map(|n| key_of(&n.path)).collect()
        };
        let mut g = self.safety.renamed.lock().unwrap();
        let room = MAX_RENAMED.saturating_sub(g.len());
        g.extend(files.into_iter().take(room));
        self.log_failure("Saving renamed files", self.db.set_json("renamed", &*g));
    }

    /// Writes new names into the captions, so a drive rebuilt from Telegram alone shows them.
    pub async fn update_captions(&self) -> TdResult<()> {
        let paths: Vec<String> = self.safety.renamed.lock().unwrap().iter().take(40).cloned().collect();
        if paths.is_empty() {
            return Ok(());
        }
        let mut by_chat: BTreeMap<String, (ChatRef, Vec<(i32, String)>)> = BTreeMap::new();
        {
            let idx = self.index.read().await;
            for n in paths
                .iter()
                .filter_map(|p| idx.get(p))
                .filter(|n| !is_in_trash(&n.path))
            {
                for p in n.parts.iter().filter(|p| p.owned) {
                    if let Some(chat) = p.chat.as_ref().filter(|c| c.is_channel()) {
                        let e = by_chat.entry(chat.key()).or_insert_with(|| (chat.clone(), Vec::new()));
                        e.1.push((p.msg_id, n.path.clone()));
                    }
                }
            }
        }
        let key = self.key();
        for (chat, files) in by_chat.into_values() {
            for batch in files.chunks(100) {
                let ids: Vec<i32> = batch.iter().map(|f| f.0).collect();
                let now = match self.storage.message_captions(&chat, &ids).await {
                    Err(TdError::ChannelMissing(_)) => break,
                    r => r?,
                };
                for (id, path) in batch {
                    let Some(mut c) = now.get(id).and_then(|t| PartCaption::parse(t, key.as_deref())) else {
                        continue;
                    };
                    // The channel itself says which top-level folder a file belongs to.
                    let inner = |p: &str| match top_channel_folder(p) {
                        Some(top) if top != p => p[top.len()..].to_string(),
                        _ => p.to_string(),
                    };
                    if inner(&c.path) == inner(path) {
                        continue;
                    }
                    c.path = path.clone();
                    let text = c.encode(key.as_deref().filter(|_| c.encrypted));
                    match self.storage.edit_caption(&chat, *id, &text).await {
                        Ok(()) => tokio::time::sleep(Duration::from_millis(300)).await,
                        Err(e @ (TdError::Offline(_) | TdError::FloodWait { .. } | TdError::AuthRequired(_))) => {
                            return Err(e)
                        }
                        // Telegram may refuse to edit very old messages. The index still has the name.
                        Err(e) => tracing::info!(drive = %self.id, "A caption was not changed: {e}"),
                    }
                }
            }
        }
        let mut g = self.safety.renamed.lock().unwrap();
        g.retain(|p| !paths.contains(p));
        self.db.set_json("renamed", &*g)
    }
}
