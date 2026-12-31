//! Index backups in the drive's home channel. The same snapshots keep several PCs in sync and
//! let a drive be restored on a new one.
//!
//! Each snapshot names the snapshot it was based on, which gives the merge a correct common
//! ancestor even when two PCs saved at the same moment.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};

use crate::captions::PartCaption;
use crate::crypto::CryptoMetadata;
use crate::drive::DriveRuntime;
use crate::drives::{QueueItem, QueueItemStatus};
use crate::error::{TdError, TdResult};
use crate::index::{merge_indices, ChannelEntry, ChatRef, Conflict, FilePart, IndexData, IndexMeta, Node, Removed};
use crate::storage::RemoteMediaItem;
use crate::util::{base_of, join_path, key_of, now_ms, parent_of, safe_windows_name, TRASH_ROOT};

const PREFIX: &str = "td|index|v2|";
/// Older snapshots are kept as merge ancestors and as a safety net.
const KEEP_SNAPSHOTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
struct SnapshotInfo {
    msg_id: i32,
    size: u64,
    base: i32,
    device: String,
    crypto: Option<CryptoMetadata>,
}

impl SnapshotInfo {
    fn caption(device: &str, base: i32, rev: u64, crypto: Option<&CryptoMetadata>) -> TdResult<String> {
        let mut c = format!("{PREFIX}dev={device}|base={base}|rev={rev}|ts={}", now_ms());
        if let Some(m) = crypto {
            // Salt and iteration count are not secret; a new PC needs them to accept the passphrase.
            c.push_str(&format!("|key={}", URL_SAFE_NO_PAD.encode(serde_json::to_vec(m)?)));
        }
        Ok(c)
    }

    fn parse(item: &RemoteMediaItem) -> Option<Self> {
        let rest = item.caption.strip_prefix(PREFIX)?;
        let fields: BTreeMap<&str, &str> = rest.split('|').filter_map(|f| f.split_once('=')).collect();
        Some(Self {
            msg_id: item.msg_id,
            size: item.size,
            base: fields.get("base")?.parse().ok()?,
            device: fields.get("dev")?.to_string(),
            crypto: fields
                .get("key")
                .and_then(|k| URL_SAFE_NO_PAD.decode(k).ok())
                .and_then(|j| serde_json::from_slice(&j).ok()),
        })
    }
}

fn pack(d: &IndexData) -> TdResult<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&serde_json::to_vec(d)?)?;
    Ok(gz.finish()?)
}

fn unpack(raw: &[u8]) -> TdResult<IndexData> {
    let mut out = Vec::new();
    GzDecoder::new(raw).read_to_end(&mut out)?;
    Ok(serde_json::from_slice(&out)?)
}

fn empty_index() -> IndexData {
    IndexData {
        app: "telegram-drive".into(),
        version: 2,
        rev: 0,
        saved_at: 0,
        nodes: Vec::new(),
        meta: IndexMeta::default(),
        discarded: Vec::new(),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    pub uploaded: bool,
    pub merged: bool,
    pub conflicts: usize,
}

impl DriveRuntime {
    fn device_id(&self) -> String {
        if let Some(d) = self.db.get("device_id") {
            return d;
        }
        let d = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        self.log_failure("Saving the device id", self.db.set("device_id", &d));
        d
    }

    fn base_file(&self) -> std::path::PathBuf {
        self.dir.join("base.json.gz")
    }

    fn base_msg(&self) -> i32 {
        self.db.get("base_msg").and_then(|s| s.parse().ok()).unwrap_or(0)
    }

    fn save_base(&self, msg_id: i32, rev: u64, data: &IndexData) -> TdResult<()> {
        crate::util::write_atomic_bytes(&self.base_file(), &pack(data)?)?;
        self.db.set("base_msg", &msg_id.to_string())?;
        self.db.set("backed_up_rev", &rev.to_string())
    }

    pub fn last_backup_ms(&self) -> Option<i64> {
        self.db.get("backup_ms").and_then(|s| s.parse().ok())
    }

    pub async fn needs_backup(&self) -> bool {
        let done: Option<u64> = self.db.get("backed_up_rev").and_then(|s| s.parse().ok());
        let idx = self.index.read().await;
        let empty = idx.iter().next().is_none() && idx.meta().home.is_none();
        !empty && done != Some(idx.rev())
    }

    async fn download_snapshot(&self, home: &ChatRef, s: &SnapshotInfo) -> TdResult<IndexData> {
        let part = FilePart {
            msg_id: s.msg_id,
            size: s.size,
            chat: Some(home.clone()),
            owned: true,
            encrypted: false,
        };
        let raw = self.storage.read_part_range(&part, 0, s.size).await?;
        if s.crypto.is_none() {
            return unpack(&raw);
        }
        let key = self
            .key()
            .ok_or_else(|| TdError::AuthRequired("Enter the passphrase of this encrypted drive".into()))?;
        unpack(&key.open_blob(&raw)?)
    }

    /// Merges changes from other PCs and saves a snapshot if anything here changed.
    pub async fn sync_index(&self) -> TdResult<SyncOutcome> {
        let _one_at_a_time = self.sync_lock.lock().await;
        let mut outcome = SyncOutcome::default();
        let dirty = self.needs_backup().await;
        // Read first: a `match` on the guard itself would hold the lock while creating the channel.
        let home = self.index.read().await.meta().home.clone();
        let home = match home {
            Some(h) => h,
            None if dirty => self.ensure_home().await?,
            None => return Ok(outcome),
        };
        let device = self.device_id();
        let mut snapshots: Vec<SnapshotInfo> = self
            .storage
            .scan_media(&home, self.oldest_snapshot())
            .await?
            .iter()
            .filter_map(SnapshotInfo::parse)
            .collect();
        snapshots.sort_by_key(|s| s.msg_id);

        let base_msg = self.base_msg();
        let newest = snapshots
            .last()
            .filter(|s| s.msg_id > base_msg && s.device != device)
            .cloned();
        let mut parent = base_msg;
        if let Some(remote) = newest {
            let theirs = self.download_snapshot(&home, &remote).await?;
            let ancestor = if remote.base == base_msg && base_msg != 0 {
                std::fs::read(self.base_file()).ok().and_then(|r| unpack(&r).ok())
            } else {
                // The other PC did not see our last snapshot; go back to the one it started from.
                match snapshots.iter().find(|s| s.msg_id == remote.base) {
                    Some(s) => Some(self.download_snapshot(&home, s).await?),
                    None => None,
                }
            };
            // Without a common ancestor nothing counts as deleted: both sides are kept.
            let ancestor = ancestor.unwrap_or_else(empty_index);
            outcome.conflicts = self.merge_remote(&ancestor, &theirs).await?;
            outcome.merged = true;
            parent = remote.msg_id;
            let rev = if self.export_matches(&theirs).await {
                self.index.read().await.rev()
            } else {
                0
            };
            self.save_base(remote.msg_id, rev, &theirs)?;
            self.folders_changed();
        }

        // A snapshot must describe a consistent state, so wait until running uploads are done.
        if self.needs_backup().await && !self.has_pending_uploads() {
            let crypto = self.index.read().await.meta().crypto.clone();
            let (mut data, rev) = {
                let idx = self.index.read().await;
                (idx.export(None), idx.rev())
            };
            data.discarded = self.db.all_garbage()?;
            let mut raw = pack(&data)?;
            let sealed = crypto.filter(|_| self.key().is_some());
            if let Some(key) = self.key().filter(|_| sealed.is_some()) {
                raw = key.seal_blob(&raw)?;
            }
            let caption = SnapshotInfo::caption(&device, parent, rev, sealed.as_ref())?;
            let msg = self
                .storage
                .upload_bytes(&home, "drive-index.bin", raw.into(), &caption)
                .await?;
            self.save_base(msg, rev, &data)?;
            self.db.set("backup_ms", &now_ms().to_string())?;
            outcome.uploaded = true;
            self.prune_snapshots(&home, &snapshots).await?;
        }
        Ok(outcome)
    }

    /// Lower bound for listing snapshots, so an old drive's home channel is not scanned in full.
    fn oldest_snapshot(&self) -> i32 {
        let kept: i32 = self.db.get("oldest_snapshot").and_then(|s| s.parse().ok()).unwrap_or(0);
        (kept - 1).max(0)
    }

    async fn prune_snapshots(&self, home: &ChatRef, seen: &[SnapshotInfo]) -> TdResult<()> {
        let extra = (seen.len() + 1).saturating_sub(KEEP_SNAPSHOTS);
        let old: Vec<FilePart> = seen[..extra]
            .iter()
            .map(|s| FilePart {
                msg_id: s.msg_id,
                size: s.size,
                chat: Some(home.clone()),
                owned: true,
                encrypted: false,
            })
            .collect();
        if !old.is_empty() {
            self.storage.delete_parts(&old).await?;
        }
        if let Some(first) = seen.get(extra) {
            self.db.set("oldest_snapshot", &first.msg_id.to_string())?;
        }
        Ok(())
    }

    async fn export_matches(&self, theirs: &IndexData) -> bool {
        let ours = self.index.read().await.export(None);
        ours.nodes.len() == theirs.nodes.len()
            && ours.meta.folders.len() == theirs.meta.folders.len()
            && ours.nodes.iter().zip(&theirs.nodes).all(|(a, b)| {
                a.path == b.path && a.size == b.size && a.mtime == b.mtime && a.parts.len() == b.parts.len()
            })
    }

    /// Applies another PC's changes in one step. Files still uploading here are never dropped.
    async fn merge_remote(&self, base: &IndexData, theirs: &IndexData) -> TdResult<usize> {
        let mut idx = self.index.write().await;
        let ours = idx.export(Some(base));
        let (mut merged, mut conflicts) = merge_indices(base, &ours, theirs);
        merged.meta.folders.retain(|_, e| !e.path.is_empty());
        let pending: Vec<Node> = idx.iter().filter(|n| n.pending.is_some()).cloned().collect();
        idx.replace_all(merged);
        let base_nodes: BTreeMap<String, &Node> = base.nodes.iter().map(|n| (key_of(&n.path), n)).collect();
        for p in pending {
            idx.mkdirp(&parent_of(&p.path))?;
            if let Some(other) = idx.get(&p.path).cloned() {
                let changed_there = base_nodes
                    .get(&key_of(&p.path))
                    .is_none_or(|b| b.mtime != other.mtime || b.size != other.size);
                if changed_there && !other.is_dir() {
                    let copy = idx.free_path(&conflict_name(&p.path));
                    idx.move_node(&other.path, &copy, false)?;
                    conflicts.push(Conflict {
                        id: uuid::Uuid::new_v4().to_string(),
                        path: p.path.clone(),
                        copy,
                        at_ms: now_ms(),
                    });
                }
            }
            idx.put_file(p)?;
        }
        idx.flush()?;
        // The PC that deleted a file also deletes its messages; `reconcile` is our safety net.
        drop(idx);
        let n = conflicts.len();
        if n > 0 {
            let mut all: Vec<Conflict> = self.conflicts();
            all.extend(conflicts);
            self.db.set_json("conflicts", &all)?;
            self.emit(
                "warning",
                format!("{n} file(s) were changed on two PCs. Both versions were kept."),
            );
        }
        Ok(n)
    }

    // ── Conflicts ────────────────────────────────────────────────────────────

    pub fn conflicts(&self) -> Vec<Conflict> {
        self.db.get_json("conflicts").unwrap_or_default()
    }

    pub fn conflict_items(&self) -> Vec<QueueItem> {
        let p = self.profile();
        self.conflicts()
            .into_iter()
            .map(|c| QueueItem {
                id: c.id,
                drive_id: p.id.clone(),
                drive_letter: p.letter.clone(),
                file_name: base_of(&c.path),
                folder: parent_of(&c.path),
                path: c.path,
                status: QueueItemStatus::Conflict,
                done_bytes: 0,
                total_bytes: 0,
                current_part: 0,
                total_parts: 0,
                speed_bps: 0,
                detail: Some(c.copy),
                retry_at_ms: None,
                updated_at_ms: c.at_ms,
            })
            .collect()
    }

    /// `keep-both`, `keep-newer` (drop the copy) or `keep-older` (the copy replaces the file).
    /// Whatever loses goes to the Trash.
    pub async fn resolve_conflict(&self, id: &str, choice: &str) -> TdResult<bool> {
        let mut all = self.conflicts();
        let Some(i) = all.iter().position(|c| c.id == id) else {
            return Ok(false);
        };
        let c = all[i].clone();
        let has = |idx: &crate::index::IndexStore, p: &str| idx.get(p).is_some();
        match choice {
            "keep-both" => {}
            "keep-newer" => {
                if has(&*self.index.read().await, &c.copy) {
                    self.delete(&c.copy).await?;
                }
            }
            "keep-older" => {
                let (copy, file) = {
                    let idx = self.index.read().await;
                    (has(&idx, &c.copy), has(&idx, &c.path))
                };
                if copy {
                    if file {
                        self.delete(&c.path).await?;
                    }
                    self.move_or_copy(&c.copy, &c.path, false, false).await?;
                }
            }
            other => return Err(TdError::InvalidInput(format!("Unknown choice: {other}"))),
        }
        all.remove(i);
        self.db.set_json("conflicts", &all)?;
        Ok(true)
    }

    // ── Restoring ────────────────────────────────────────────────────────────

    /// Fills a newly added drive from Telegram: newest snapshot first, message captions otherwise.
    /// Fails with [`TdError::AuthRequired`] when the drive is encrypted and the passphrase is
    /// missing.
    pub async fn restore_from_telegram(
        &self,
        channels: &[ChatRef],
        home: Option<&ChatRef>,
        passphrase: Option<&str>,
    ) -> TdResult<u64> {
        let mut data = None;
        if let Some(home) = home {
            let mut found: Vec<SnapshotInfo> = self
                .storage
                .scan_media(home, 0)
                .await?
                .iter()
                .filter_map(SnapshotInfo::parse)
                .collect();
            found.sort_by_key(|s| s.msg_id);
            if let Some(newest) = found.last() {
                if let Some(meta) = &newest.crypto {
                    let phrase = passphrase
                        .ok_or_else(|| TdError::AuthRequired("Enter the passphrase of this encrypted drive".into()))?;
                    self.index.write().await.update_meta(|m| m.crypto = Some(meta.clone()));
                    self.enable_encryption(phrase).await?;
                }
                let d = self.download_snapshot(home, newest).await?;
                self.save_base(newest.msg_id, 0, &d)?;
                data = Some(d);
            }
        }
        let from_snapshot = data.is_some();
        let mut data = data.unwrap_or_else(empty_index);
        // Use the chats as this account sees them.
        let fresh = |c: &mut ChatRef| {
            if let Some(f) = channels.iter().chain(home).find(|f| f.key() == c.key()) {
                c.access_hash = f.access_hash;
                c.account = f.account.clone();
            }
        };
        for n in &mut data.nodes {
            n.parts.iter_mut().filter_map(|p| p.chat.as_mut()).for_each(fresh);
        }
        data.meta.folders.values_mut().for_each(|e| fresh(&mut e.chat));
        data.meta.home = home.cloned().or(data.meta.home);

        let known: HashSet<String> = data.meta.folders.values().map(|e| e.chat.key()).collect();
        for c in channels.iter().filter(|c| !known.contains(&c.key())) {
            let title = c.title.clone().unwrap_or_else(|| format!("Folder {}", c.id));
            let mut path = format!("/{}", safe_windows_name(&title, "Folder"));
            let mut n = 2;
            while data.meta.folders.contains_key(&key_of(&path)) {
                path = format!("/{} ({n})", safe_windows_name(&title, "Folder"));
                n += 1;
            }
            data.nodes.push(Node::dir(&path));
            data.meta.folders.insert(
                key_of(&path),
                ChannelEntry {
                    path,
                    title,
                    chat: c.clone(),
                    last_msg_id: 0,
                    detached: false,
                    updated_at: now_ms(),
                },
            );
        }
        self.db.add_garbage(&data.discarded, 0)?;
        let discarded = data.discarded.iter().map(FilePart::tag).collect();
        {
            let mut idx = self.index.write().await;
            idx.replace_all(data);
            idx.flush()?;
        }
        // Pick up files added after the snapshot, or everything when there was none.
        let scan: Vec<ChatRef> = channels.iter().chain(home).cloned().collect();
        let added = self.recover_from_captions(&scan, !from_snapshot, &discarded).await?;
        self.touch();
        self.folders_changed();
        let files = self.index.read().await.stats().files;
        tracing::info!(drive = %self.id, files, added, from_snapshot, "restored");
        Ok(files)
    }

    /// Adds files whose messages exist on Telegram but which the index does not know.
    async fn recover_from_captions(
        &self,
        chats: &[ChatRef],
        place_in_folder: bool,
        discarded: &HashSet<String>,
    ) -> TdResult<usize> {
        let mut added = 0;
        for chat in chats {
            let items = self.storage.scan_media(chat, 0).await?;
            let key = self.key();
            let mut uploads: BTreeMap<String, Vec<(PartCaption, FilePart)>> = BTreeMap::new();
            for m in &items {
                let Some(c) = PartCaption::parse(&m.caption, key.as_deref()) else {
                    continue;
                };
                let part = FilePart {
                    msg_id: m.msg_id,
                    size: c.size,
                    chat: Some(chat.clone()),
                    owned: true,
                    encrypted: c.encrypted,
                };
                let group = match c.upload_id.rsplit_once('-') {
                    Some((job, _)) => job.to_string(),
                    None => format!("{}|{}", c.path, c.total),
                };
                uploads.entry(group).or_default().push((c, part));
            }
            let mut idx = self.index.write().await;
            // Oldest first, so the newest version of a file ends up at its path.
            let mut groups: Vec<_> = uploads.into_values().collect();
            groups.sort_by_key(|g| g.iter().map(|(_, p)| p.msg_id).max());
            for mut g in groups {
                g.sort_by_key(|(c, p)| (c.part, p.msg_id));
                g.dedup_by_key(|(c, _)| c.part);
                let c = g[0].0.clone();
                let complete = g.len() as u32 == c.parts && g.iter().map(|(c, _)| c.size).sum::<u64>() == c.total;
                let taken = |t: String| discarded.contains(&t) || idx.is_part_referenced(&t);
                if !complete || g.iter().any(|(_, p)| taken(p.tag())) {
                    continue;
                }
                // Unknown messages beside a valid snapshot are usually old versions awaiting
                // cleanup, so they never replace a file the snapshot lists.
                let folder = idx
                    .meta()
                    .folders
                    .values()
                    .find(|e| e.chat.key() == chat.key())
                    .map(|e| e.path.clone());
                let inner = match (&folder, crate::util::top_channel_folder(&c.path)) {
                    (Some(f), Some(top)) if top != c.path => format!("{f}{}", &c.path[top.len()..]),
                    _ => c.path.clone(),
                };
                if idx.get(&inner).is_some() && !place_in_folder {
                    continue;
                }
                let path = if crate::util::is_in_trash(&inner) {
                    join_path(TRASH_ROOT, &base_of(&inner))
                } else {
                    inner
                };
                if idx.get(&path).is_some_and(|n| n.is_dir()) || idx.mkdirp(&parent_of(&path)).is_err() {
                    continue;
                }
                let mtime = if c.mtime > 0 { c.mtime } else { now_ms() };
                let parts = g.into_iter().map(|(_, p)| p).collect();
                let removed: Removed = idx.put_file(Node::file(&path, c.total, parts, mtime))?;
                drop(removed); // superseded versions stay on Telegram until the user cleans up
                added += 1;
            }
            idx.flush()?;
        }
        Ok(added)
    }
}

fn conflict_name(path: &str) -> String {
    let base = base_of(path);
    let (stem, ext) = match base.rfind('.') {
        Some(i) if i > 0 => (&base[..i], &base[i..]),
        _ => (base.as_str(), ""),
    };
    join_path(&parent_of(path), &format!("{stem} (conflict copy){ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_captions_round_trip() {
        let (_, crypto) = crate::crypto::DriveKey::create("correct horse").unwrap();
        let caption = SnapshotInfo::caption("dev1", 42, 7, Some(&crypto)).unwrap();
        assert!(caption.len() < 1024);
        let item = RemoteMediaItem {
            msg_id: 50,
            file_name: "drive-index.bin".into(),
            size: 9,
            mime: None,
            date_ms: 0,
            caption,
        };
        let s = SnapshotInfo::parse(&item).unwrap();
        assert_eq!((s.base, s.device.as_str(), s.crypto), (42, "dev1", Some(crypto)));
    }
}
