//! Keeps top-level folders and private Telegram channels in step.
//!
//! * Each top-level folder has its own channel; files in the drive root use the drive's home channel.
//! * All channels of a drive are grouped in one Telegram folder per account.
//! * Nothing here blocks Explorer: folder changes are recorded locally and applied in background.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

use tokio::sync::Notify;

use crate::db::DriveDb;
use crate::drive::DriveRuntime;
use crate::error::{TdError, TdResult};
use crate::index::{ChannelEntry, ChatRef, FilePart, IndexStore};
use crate::storage::ChannelProbe;
use crate::util::{base_of, key_of, norm_path, now_ms, parent_of, top_channel_folder};

/// Telegram limits an account to 500 channels. Further folders share the home channel.
const MAX_CHANNELS: usize = 150;

pub(crate) struct FolderState {
    /// Prevents two callers from creating the same channel twice.
    create: tokio::sync::Mutex<()>,
    /// Telegram refused another channel. Asking every few seconds would make that worse.
    limited_until_ms: AtomicI64,
    pub changed: Notify,
    /// Folders that may hold files stored in another folder's channel.
    misplaced: Mutex<BTreeSet<String>>,
    /// Telegram folder id per account.
    tg_folders: Mutex<BTreeMap<String, i32>>,
    /// Held while the Telegram folders are changed. True once they were removed for good.
    tg_folders_gone: tokio::sync::Mutex<bool>,
    /// What the Telegram folders were last set to.
    applied: Mutex<Option<(String, Vec<String>)>>,
    home_title: Mutex<Option<String>>,
}

impl FolderState {
    pub fn load(db: &DriveDb, legacy_id: Option<i32>) -> Self {
        let tg_folders = db
            .get_json("tg_folders")
            .unwrap_or_else(|| legacy_id.map(|id| (String::new(), id)).into_iter().collect());
        Self {
            create: Default::default(),
            limited_until_ms: AtomicI64::new(0),
            changed: Notify::new(),
            misplaced: Default::default(),
            tg_folders: Mutex::new(tg_folders),
            tg_folders_gone: Default::default(),
            applied: Default::default(),
            home_title: Default::default(),
        }
    }
}

const HOME_SUFFIX: &str = " (drive files)";

fn home_title(label: &str) -> String {
    format!("{label}{HOME_SUFFIX}")
}

fn chat_key(p: &FilePart) -> Option<String> {
    p.chat.as_ref().map(ChatRef::key)
}

/// The drive's name, read from the title of its home channel.
pub fn label_from_home(title: &str) -> Option<&str> {
    title.strip_suffix(HOME_SUFFIX).filter(|l| !l.trim().is_empty())
}

fn lost_message(lost: usize, saved: usize) -> String {
    match (lost, saved) {
        (0, _) => "It held no files.".into(),
        (l, s) if s == l => "Nothing is lost: you can restore it from the Trash.".into(),
        (l, 0) => format!("{l} file(s) were removed from the drive."),
        (l, s) => format!("{s} file(s) are in the Trash, {} had no safety copy.", l - s),
    }
}

pub(crate) fn is_top_level(path: &str) -> bool {
    let n = norm_path(path);
    n != "/" && parent_of(&n) == "/"
}

impl DriveRuntime {
    pub(crate) fn folders_changed(&self) {
        self.folder_state.changed.notify_one();
    }

    pub(crate) fn mark_misplaced(&self, path: &str) {
        let key = top_channel_folder(path)
            .map(|t| key_of(&t))
            .unwrap_or_else(|| "/".into());
        self.folder_state.misplaced.lock().unwrap().insert(key);
    }

    /// Called while the index is locked for the same change. Returns whether a channel was detached.
    pub(crate) fn detach_folder(idx: &mut IndexStore, path: &str) -> bool {
        let k = key_of(path);
        if !idx.meta().folders.get(&k).is_some_and(|e| !e.detached) {
            return false;
        }
        idx.update_meta(|m| {
            if let Some(e) = m.folders.get_mut(&k) {
                e.detached = true;
                e.updated_at = now_ms();
            }
        });
        true
    }

    /// Carries a channel over when its top-level folder is renamed or moved.
    pub(crate) fn rename_folder_entry(idx: &mut IndexStore, from: &str, to: &str) {
        let k = key_of(from);
        if !idx.meta().folders.contains_key(&k) || !is_top_level(from) {
            return;
        }
        let target_is_folder = is_top_level(to) && idx.get(to).is_some_and(|n| n.is_dir());
        idx.update_meta(|m| {
            let mut e = m.folders.remove(&k).expect("checked above");
            e.updated_at = now_ms();
            if target_is_folder {
                e.path = norm_path(to);
                e.title = base_of(to);
                let new_key = key_of(to);
                if let Some(old) = m.folders.remove(&new_key) {
                    // Keep the previous owner of this name reachable as a detached channel.
                    let spare = format!("{new_key}#{}", old.chat.id);
                    m.folders.insert(spare, ChannelEntry { detached: true, ..old });
                }
                m.folders.insert(new_key, e);
            } else {
                e.detached = true;
                m.folders.insert(k, e);
            }
        });
    }

    fn account_for_new_channel(&self) -> Option<String> {
        self.profile().account_id
    }

    /// The channel that stores a file at `path`, created on first use.
    pub async fn channel_for(&self, path: &str) -> TdResult<ChatRef> {
        match top_channel_folder(path) {
            Some(top) if !is_top_level(path) => match self.ensure_channel(&top).await {
                // Files go to the home channel meanwhile and move once Telegram allows it.
                Err(TdError::ChannelLimit | TdError::FloodWait { seconds: 61.. }) => self.ensure_home().await,
                r => r,
            },
            _ => self.ensure_home().await,
        }
    }

    pub async fn ensure_home(&self) -> TdResult<ChatRef> {
        if let Some(c) = self.index.read().await.meta().home.clone() {
            return Ok(c);
        }
        let _guard = self.folder_state.create.lock().await;
        if let Some(c) = self.index.read().await.meta().home.clone() {
            return Ok(c);
        }
        let p = self.profile();
        let chat = self
            .storage
            .create_channel(
                &home_title(&p.label),
                &format!(
                    "Root files and index backups of an Orbstow drive. Please do not delete. {}",
                    p.home_tag()
                ),
                self.account_for_new_channel().as_deref(),
            )
            .await?;
        let mut idx = self.index.write().await;
        idx.update_meta(|m| m.home = Some(chat.clone()));
        idx.flush()?;
        drop(idx);
        self.folders_changed();
        Ok(chat)
    }

    pub async fn ensure_channel(&self, top: &str) -> TdResult<ChatRef> {
        let top = norm_path(top);
        let k = key_of(&top);
        if let Some(e) = self.index.read().await.meta().folders.get(&k).filter(|e| !e.detached) {
            return Ok(e.chat.clone());
        }
        let _guard = self.folder_state.create.lock().await;
        {
            let mut idx = self.index.write().await;
            if let Some(e) = idx.meta().folders.get(&k).cloned() {
                if e.detached {
                    idx.update_meta(|m| {
                        if let Some(e) = m.folders.get_mut(&k) {
                            e.detached = false;
                            e.updated_at = now_ms();
                        }
                    });
                    idx.flush()?;
                }
                return Ok(e.chat);
            }
            if idx.meta().folders.values().filter(|e| !e.detached).count() >= MAX_CHANNELS {
                drop(idx);
                drop(_guard);
                return self.ensure_home().await;
            }
        }
        if now_ms() < self.folder_state.limited_until_ms.load(Ordering::Relaxed) {
            return Err(TdError::ChannelLimit);
        }
        let title = self
            .index
            .read()
            .await
            .get(&top)
            .map(|n| n.name())
            .unwrap_or_else(|| base_of(&top));
        let p = self.profile();
        let made = self
            .storage
            .create_channel(
                &title,
                &format!("Files of a folder in an Orbstow drive. {}", p.marker_tag),
                self.account_for_new_channel().as_deref(),
            )
            .await;
        let pause = match &made {
            Err(TdError::ChannelLimit) => 3_600_000,
            Err(TdError::FloodWait { seconds: s @ 61.. }) => *s as i64 * 1000,
            _ => 0,
        };
        if pause > 0 {
            self.folder_state
                .limited_until_ms
                .store(now_ms() + pause, Ordering::Relaxed);
        }
        let chat = made?;
        let mut idx = self.index.write().await;
        // The folder may have been renamed while the channel was being created.
        let path = idx.get(&top).map(|n| n.path.clone()).unwrap_or(top);
        idx.update_meta(|m| {
            m.folders.insert(
                k,
                ChannelEntry {
                    title: title.clone(),
                    path,
                    chat: chat.clone(),
                    last_msg_id: 0,
                    detached: false,
                    updated_at: now_ms(),
                },
            )
        });
        idx.flush()?;
        drop(idx);
        self.folders_changed();
        Ok(chat)
    }

    /// Stops using a channel that no longer exists, so the next upload creates a new one.
    pub(crate) async fn forget_channel(&self, chat: &ChatRef) -> TdResult<()> {
        let mut idx = self.index.write().await;
        idx.update_meta(|m| {
            m.folders.retain(|_, e| e.chat.key() != chat.key());
            for own in [&mut m.home, &mut m.safety] {
                if own.as_ref().is_some_and(|h| h.key() == chat.key()) {
                    *own = None;
                }
            }
        });
        idx.flush()?;
        drop(idx);
        self.folders_changed();
        Ok(())
    }

    /// Brings a removed folder back, including files of it that are in the Trash.
    pub async fn restore_folder(&self, folder: &str) -> TdResult<()> {
        let key = folder.to_lowercase();
        let entry = {
            let idx = self.index.read().await;
            let f = &idx.meta().folders;
            f.get(&key)
                .or_else(|| f.get(&key_of(folder)))
                .cloned()
                .ok_or_else(|| TdError::NotFound(folder.into()))?
        };
        {
            let mut idx = self.index.write().await;
            let prefix = format!("{}/", key_of(&entry.path));
            let trashed: Vec<String> = idx
                .list(crate::util::TRASH_ROOT)
                .into_iter()
                .filter(|n| {
                    n.trashed_from
                        .as_deref()
                        .is_some_and(|f| key_of(f) == key_of(&entry.path) || key_of(f).starts_with(&prefix))
                })
                .map(|n| n.path)
                .collect();
            for t in trashed {
                idx.untrash(&t)?;
            }
            idx.mkdirp(&entry.path)?;
            idx.flush()?;
        }
        self.ensure_channel(&entry.path).await?;
        self.touch();
        self.folders_changed();
        Ok(())
    }

    /// Applies local folder changes to Telegram: missing channels, new names, grouping, relocation.
    pub(crate) async fn sync_folders(&self) -> TdResult<()> {
        let (tops, renames) = {
            let idx = self.index.read().await;
            let tops: Vec<String> = idx
                .list("/")
                .into_iter()
                .filter(|n| n.is_dir() && top_channel_folder(&n.path).is_some())
                .filter(|n| !crate::util::is_in_trash(&n.path))
                .filter(|n| !idx.meta().folders.get(&key_of(&n.path)).is_some_and(|e| !e.detached))
                .map(|n| n.path)
                .collect();
            let renames: Vec<(String, ChatRef, String)> = idx
                .meta()
                .folders
                .iter()
                .filter(|(_, e)| !e.detached && e.chat.title.as_deref() != Some(e.title.as_str()))
                .map(|(k, e)| (k.clone(), e.chat.clone(), e.title.clone()))
                .collect();
            (tops, renames)
        };
        for top in tops.iter().take(MAX_CHANNELS) {
            self.ensure_channel(top).await?;
        }
        for (k, chat, title) in renames {
            match self.storage.rename_channel(&chat, &title).await {
                Ok(()) => {}
                Err(TdError::ChannelMissing(_)) => continue, // handled by `reconcile`
                Err(e) => return Err(e),
            }
            let mut idx = self.index.write().await;
            idx.update_meta(|m| {
                if let Some(e) = m.folders.get_mut(&k).filter(|e| e.chat.key() == chat.key()) {
                    e.chat.title = Some(title);
                }
            });
            idx.flush()?;
        }
        self.retitle_home().await?;
        self.sync_tg_folders().await?;
        self.relocate().await
    }

    pub(crate) fn drive_renamed(&self, label: &str) {
        *self.folder_state.home_title.lock().unwrap() = Some(home_title(label));
        self.folders_changed();
    }

    async fn retitle_home(&self) -> TdResult<()> {
        let title = self.folder_state.home_title.lock().unwrap().clone();
        let home = self.index.read().await.meta().home.clone();
        if let (Some(t), Some(h)) = (title, home) {
            self.storage.rename_channel(&h, &t).await?;
        }
        *self.folder_state.home_title.lock().unwrap() = None;
        Ok(())
    }

    async fn sync_tg_folders(&self) -> TdResult<()> {
        let gone = self.folder_state.tg_folders_gone.lock().await;
        if *gone {
            return Ok(());
        }
        let title = self.profile().label;
        let mut chats: Vec<ChatRef> = {
            let idx = self.index.read().await;
            let m = idx.meta();
            let active = m.folders.values().filter(|e| !e.detached).map(|e| e.chat.clone());
            active.chain(m.home.clone()).chain(m.safety.clone()).collect()
        };
        chats.sort_by_key(|c| c.key());
        chats.dedup_by_key(|c| c.key());
        let wanted = (title.clone(), chats.iter().map(|c| c.key()).collect::<Vec<_>>());
        if self.folder_state.applied.lock().unwrap().as_ref() == Some(&wanted) {
            return Ok(());
        }
        let mut by_account: BTreeMap<String, Vec<ChatRef>> = BTreeMap::new();
        for c in chats {
            by_account
                .entry(c.account.clone().unwrap_or_default())
                .or_default()
                .push(c);
        }
        let mut ids = self.folder_state.tg_folders.lock().unwrap().clone();
        for acc in ids.keys().cloned().collect::<Vec<_>>() {
            by_account.entry(acc).or_default();
        }
        for (acc, chats) in by_account {
            let account = (!acc.is_empty()).then_some(acc.as_str());
            let id = self
                .storage
                .sync_drive_folder(account, ids.get(&acc).copied(), &title, &chats)
                .await?;
            match id {
                Some(id) => ids.insert(acc, id),
                None => ids.remove(&acc),
            };
        }
        self.db.set_json("tg_folders", &ids)?;
        *self.folder_state.tg_folders.lock().unwrap() = ids;
        *self.folder_state.applied.lock().unwrap() = Some(wanted);
        Ok(())
    }

    /// Removes the drive's Telegram folders (not the channels) when the drive is removed here.
    pub async fn remove_tg_folders(&self) {
        // The background check may be creating the folder right now, and must not do so afterwards.
        let mut gone = self.folder_state.tg_folders_gone.lock().await;
        *gone = true;
        let ids = self.folder_state.tg_folders.lock().unwrap().clone();
        let title = self.profile().label;
        for (acc, id) in ids {
            let account = (!acc.is_empty()).then_some(acc.as_str());
            let r = self.storage.sync_drive_folder(account, Some(id), &title, &[]).await;
            self.log_failure("Removing the Telegram folder", r.map(drop));
        }
    }

    /// Moves messages of files that changed folder into the right channel, without re-uploading.
    async fn relocate(&self) -> TdResult<()> {
        let tops: Vec<String> = self.folder_state.misplaced.lock().unwrap().iter().cloned().collect();
        for marked in tops {
            // A file in the drive root is marked under its own name but lives in the home channel.
            let (top, has_files) = {
                let idx = self.index.read().await;
                match idx.get(&marked) {
                    Some(n) if n.is_dir() && marked != "/" => (marked.clone(), true),
                    Some(_) => ("/".to_string(), idx.list("/").iter().any(|n| !n.is_dir())),
                    None => ("/".to_string(), false),
                }
            };
            if !has_files {
                self.folder_state.misplaced.lock().unwrap().remove(&marked);
                continue;
            }
            let target = if top == "/" {
                self.ensure_home().await?
            } else {
                self.ensure_channel(&top).await?
            };
            let mut stuck = HashSet::new();
            loop {
                // Different accounts cannot forward to each other. Those files stay where they are,
                // which works because every part records its own chat.
                let (paths, parts) = {
                    let idx = self.index.read().await;
                    let nodes = if top == "/" { idx.list("/") } else { idx.subtree(&top) };
                    let (mut paths, mut parts) = (Vec::new(), Vec::<FilePart>::new());
                    for n in nodes.iter().filter(|n| !n.is_dir()) {
                        for p in &n.parts {
                            let elsewhere = p.chat.as_ref().is_some_and(|c| {
                                c.is_channel() && c.key() != target.key() && c.account == target.account
                            });
                            let same_source = parts.first().is_none_or(|f| chat_key(f) == chat_key(p));
                            if p.owned && elsewhere && same_source && !stuck.contains(&p.tag()) {
                                paths.push(n.path.clone());
                                if !parts.iter().any(|x| x.msg_id == p.msg_id) {
                                    parts.push(p.clone());
                                }
                            }
                        }
                        if parts.len() >= 50 {
                            break;
                        }
                    }
                    (paths, parts)
                };
                if parts.is_empty() {
                    break;
                }
                if self.shutdown.is_cancelled() {
                    return Ok(());
                }
                let from = parts[0].chat.clone().expect("filtered above");
                let ids: Vec<i32> = parts.iter().map(|p| p.msg_id).collect();
                let ids = match self.storage.forward_messages(&from, &ids, &target).await {
                    Ok(ids) => ids,
                    Err(e @ (TdError::Offline(_) | TdError::FloodWait { .. } | TdError::AuthRequired(_))) => {
                        return Err(e)
                    }
                    // The file still works from its current channel, so do not insist.
                    Err(e) => {
                        tracing::warn!(drive = %self.id, "Could not move a file between channels: {e}");
                        break;
                    }
                };
                let mut moved: HashMap<String, FilePart> = HashMap::new();
                for (p, id) in parts.iter().zip(ids) {
                    match id {
                        Some(msg_id) => {
                            let chat = Some(target.clone());
                            moved.insert(
                                p.tag(),
                                FilePart {
                                    msg_id,
                                    chat,
                                    ..p.clone()
                                },
                            );
                        }
                        None => drop(stuck.insert(p.tag())),
                    }
                }
                let mut used = HashSet::new();
                let mut idx = self.index.write().await;
                for path in &paths {
                    idx.update(path, |n| {
                        for p in n.parts.iter_mut() {
                            let tag = p.tag();
                            if let Some(new) = moved.get(&tag) {
                                *p = new.clone();
                                used.insert(tag);
                            }
                        }
                    });
                }
                idx.flush()?;
                drop(idx);
                let unused = moved.iter().map(|(tag, new)| match used.contains(tag) {
                    true => parts.iter().find(|p| p.tag() == *tag).expect("copied from it"),
                    false => new,
                });
                // The safety copy now belongs to the new message.
                let unused: Vec<FilePart> = unused
                    .map(|p| FilePart {
                        copy: None,
                        ..p.clone()
                    })
                    .collect();
                self.db.add_garbage(&unused, 0)?;
                self.touch();
            }
            self.folder_state.misplaced.lock().unwrap().remove(&marked);
        }
        Ok(())
    }

    /// Mirrors deletions the user made in Telegram itself. Returns whether a channel looked
    /// deleted and needs a second check before anything is dropped.
    pub async fn reconcile(&self) -> TdResult<bool> {
        let chats: Vec<ChatRef> = {
            let idx = self.index.read().await;
            let mut seen = HashSet::new();
            idx.iter()
                .flat_map(|n| n.parts.iter().filter_map(|p| p.chat.clone()))
                .chain(idx.meta().folders.values().map(|e| e.chat.clone()))
                .chain(idx.meta().home.clone())
                .chain(idx.meta().safety.clone())
                .filter(|c| c.is_channel() && seen.insert(c.key()))
                .collect()
        };
        let probes = self.storage.probe_channels(&chats).await?;
        let mut check_again = false;
        for (chat, probe) in chats.into_iter().zip(probes) {
            let strikes = format!("missing:{}", chat.key());
            let seen_pts = format!("pts:{}", chat.key());
            match probe {
                ChannelProbe::Missing => {
                    // Wait for a second, later check before dropping any file.
                    let first: i64 = self.db.get(&strikes).and_then(|s| s.parse().ok()).unwrap_or(0);
                    if first == 0 {
                        self.db.set(&strikes, &now_ms().to_string())?;
                        check_again = true;
                    } else if now_ms() - first >= self.uploads.missing_grace_ms() {
                        self.channel_deleted(&chat).await?;
                        self.db.set(&strikes, "0")?;
                    } else {
                        check_again = true;
                    }
                }
                ChannelProbe::Present { pts } => {
                    self.db.set(&strikes, "0")?;
                    if self.db.get(&seen_pts) != Some(pts.to_string()) {
                        self.drop_missing_messages(&chat).await?;
                        self.db.set(&seen_pts, &pts.to_string())?;
                    }
                }
            }
        }
        Ok(check_again)
    }

    async fn channel_deleted(&self, chat: &ChatRef) -> TdResult<()> {
        let lost: Vec<String> = {
            let idx = self.index.read().await;
            idx.iter()
                .filter(|n| {
                    n.parts
                        .iter()
                        .any(|p| p.chat.as_ref().is_some_and(|c| c.key() == chat.key()))
                })
                .map(|n| n.path.clone())
                .collect()
        };
        let folder = {
            let idx = self.index.read().await;
            let found = idx
                .meta()
                .folders
                .values()
                .find(|e| e.chat.key() == chat.key())
                .cloned();
            found
        };
        let folder_path = folder.as_ref().map(|e| e.path.as_str());
        let is_lost = |p: &FilePart| chat_key(p) == Some(chat.key());
        let saved = self.remove_lost(&lost, folder_path, is_lost).await?;
        self.forget_channel(chat).await?;
        if let Some(e) = &folder {
            let mut idx = self.index.write().await;
            let empty = idx.subtree(&e.path).iter().all(|n| n.is_dir());
            if empty && idx.get(&e.path).is_some() {
                idx.remove(&e.path)?;
                idx.flush()?;
            }
        }
        let what = folder.map_or("A Telegram channel".into(), |e| format!("“{}”", e.title));
        if !lost.is_empty() || what.starts_with('“') {
            let result = lost_message(lost.len(), saved);
            self.emit("warning", format!("{what} was deleted on Telegram. {result}"));
        }
        Ok(())
    }

    async fn drop_missing_messages(&self, chat: &ChatRef) -> TdResult<()> {
        let users: Vec<(String, Vec<i32>)> = {
            let idx = self.index.read().await;
            idx.iter()
                .filter_map(|n| {
                    let ids: Vec<i32> = n
                        .parts
                        .iter()
                        .filter(|p| p.chat.as_ref().is_some_and(|c| c.key() == chat.key()))
                        .map(|p| p.msg_id)
                        .collect();
                    (!ids.is_empty()).then(|| (n.path.clone(), ids))
                })
                .collect()
        };
        let mut ids: Vec<i32> = users.iter().flat_map(|(_, i)| i.iter().copied()).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut alive = HashSet::new();
        for batch in ids.chunks(100) {
            alive.extend(self.storage.message_captions(chat, batch).await?.into_keys());
        }
        let mut lost = Vec::new();
        {
            let idx = self.index.read().await;
            for (path, ids) in users {
                // The file may have changed while we were asking Telegram.
                let still_used = idx.get(&path).is_some_and(|n| {
                    n.parts.iter().any(|p| {
                        !alive.contains(&p.msg_id)
                            && ids.contains(&p.msg_id)
                            && p.chat.as_ref().is_some_and(|c| c.key() == chat.key())
                    })
                });
                if still_used {
                    lost.push(path);
                }
            }
        }
        if !lost.is_empty() {
            let is_lost = |p: &FilePart| chat_key(p) == Some(chat.key()) && !alive.contains(&p.msg_id);
            let saved = self.remove_lost(&lost, None, is_lost).await?;
            let what = match &lost[..] {
                [one] => format!("“{}” was", base_of(one)),
                many => format!("{} files were", many.len()),
            };
            let result = lost_message(lost.len(), saved);
            self.emit("warning", format!("{what} deleted on Telegram. {result}"));
        }
        Ok(())
    }

    /// Files deleted on Telegram go to the Trash when there is a safety copy, which then takes the
    /// place of the lost message. Without one they are removed and their names recorded.
    /// Returns how many files were saved.
    async fn remove_lost(
        &self,
        paths: &[String],
        folder: Option<&str>,
        is_lost: impl Fn(&FilePart) -> bool,
    ) -> TdResult<usize> {
        if paths.is_empty() {
            return Ok(0);
        }
        let (mut removed, mut gone, mut saved) = (Vec::new(), Vec::new(), Vec::new());
        {
            let mut idx = self.index.write().await;
            for path in paths {
                let Some(node) = idx.get(path).cloned() else { continue };
                let parts: Option<Vec<FilePart>> = node
                    .parts
                    .iter()
                    .map(|p| match is_lost(p) {
                        true => idx.meta().copy_of(p).filter(|c| !is_lost(c)),
                        false => Some(p.clone()),
                    })
                    .collect();
                match parts {
                    Some(parts) => {
                        idx.update(path, |n| n.parts = parts);
                        saved.push(node.path);
                    }
                    None => {
                        removed.push(idx.remove(path)?);
                        gone.push(node.path);
                    }
                }
            }
            // A whole folder stays together in the Trash.
            let folder = folder.filter(|f| saved.iter().any(|p| key_of(p).starts_with(&format!("{}/", key_of(f)))));
            if let Some(f) = folder {
                idx.trash(f)?;
            }
            for p in saved.iter().filter(|p| !crate::util::is_in_trash(p)) {
                if idx.get(p).is_some() {
                    idx.trash(p)?;
                }
            }
            idx.flush()?;
        }
        let paths = gone;
        for r in removed {
            self.dispose(r, 0).await?;
        }
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("deleted-on-telegram.txt"))?;
        for p in &paths {
            writeln!(log, "{}\t{p}", crate::util::http_date(now_ms()))?;
        }
        self.touch();
        Ok(saved.len())
    }

    /// Address of the drive on Telegram Web: its first folder channel, else its home channel.
    pub async fn web_links(&self) -> Vec<(String, ChatRef)> {
        let idx = self.index.read().await;
        let m = idx.meta();
        m.folders
            .values()
            .filter(|e| !e.detached)
            .map(|e| (e.title.clone(), e.chat.clone()))
            .chain(m.home.clone().map(|h| ("Drive root".to_string(), h)))
            .collect()
    }
}
