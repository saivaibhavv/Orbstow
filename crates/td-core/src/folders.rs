//! Keeps top-level folders and private Telegram channels in step.
//!
//! * Each top-level folder has its own channel; files in the drive root use the drive's home channel.
//! * All channels of a drive are grouped in one Telegram folder per account.
//! * Nothing here blocks Explorer: folder changes are recorded locally and applied in background.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Mutex;

use tokio::sync::Notify;

use crate::db::DriveDb;
use crate::drive::DriveRuntime;
use crate::error::{TdError, TdResult};
use crate::index::{ChannelEntry, ChatRef, IndexStore};
use crate::storage::ChannelProbe;
use crate::util::{base_of, key_of, norm_path, now_ms, parent_of, top_channel_folder};

/// Telegram limits an account to 500 channels. Further folders share the home channel.
const MAX_CHANNELS: usize = 150;

pub(crate) struct FolderState {
    /// Prevents two callers from creating the same channel twice.
    create: tokio::sync::Mutex<()>,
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

/// The drive's name, read from the title of its home channel.
pub fn label_from_home(title: &str) -> Option<&str> {
    title.strip_suffix(HOME_SUFFIX).filter(|l| !l.trim().is_empty())
}

fn is_top_level(path: &str) -> bool {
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
            Some(top) if !is_top_level(path) => self.ensure_channel(&top).await,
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
        let title = self
            .index
            .read()
            .await
            .get(&top)
            .map(|n| n.name())
            .unwrap_or_else(|| base_of(&top));
        let p = self.profile();
        let chat = self
            .storage
            .create_channel(
                &title,
                &format!("Files of a folder in an Orbstow drive. {}", p.marker_tag),
                self.account_for_new_channel().as_deref(),
            )
            .await?;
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
            if m.home.as_ref().is_some_and(|h| h.key() == chat.key()) {
                m.home = None;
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
            active.chain(m.home.clone()).collect()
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
            loop {
                // Different accounts cannot forward to each other. Those files stay where they are,
                // which works because every part records its own chat.
                let next = {
                    let idx = self.index.read().await;
                    let nodes = if top == "/" { idx.list("/") } else { idx.subtree(&top) };
                    nodes.into_iter().filter(|n| !n.is_dir()).find_map(|n| {
                        n.parts
                            .iter()
                            .find(|p| {
                                p.owned
                                    && p.chat.as_ref().is_some_and(|c| {
                                        c.is_channel() && c.key() != target.key() && c.account == target.account
                                    })
                            })
                            .map(|p| (n.path.clone(), p.clone()))
                    })
                };
                let Some((path, part)) = next else { break };
                if self.shutdown.is_cancelled() {
                    return Ok(());
                }
                let from = part.chat.clone().expect("filtered above");
                let ids = match self.storage.forward_messages(&from, &[part.msg_id], &target).await {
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
                let Some(&msg_id) = ids.first() else { break };
                let mut moved = part.clone();
                moved.msg_id = msg_id;
                moved.chat = Some(target.clone());
                let mut idx = self.index.write().await;
                let mut used = false;
                idx.update(&path, |n| {
                    for p in n.parts.iter_mut().filter(|p| p.tag() == part.tag()) {
                        *p = moved.clone();
                        used = true;
                    }
                });
                idx.flush()?;
                drop(idx);
                self.db.add_garbage(&[if used { part } else { moved }], 0)?;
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
        self.forget_channel(chat).await?;
        self.remove_lost(&lost).await?;
        if let Some(e) = folder {
            let mut idx = self.index.write().await;
            let empty = idx.subtree(&e.path).iter().all(|n| n.is_dir());
            if empty && idx.get(&e.path).is_some() {
                idx.remove(&e.path)?;
                idx.flush()?;
            }
            drop(idx);
            self.emit(
                "warning",
                format!(
                    "“{}” was deleted on Telegram. {} file(s) were removed from the drive.",
                    e.title,
                    lost.len()
                ),
            );
        } else if !lost.is_empty() {
            self.emit(
                "warning",
                format!(
                    "A Telegram channel was deleted. {} file(s) were removed from the drive.",
                    lost.len()
                ),
            );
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
            alive.extend(self.storage.existing_messages(chat, batch).await?);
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
            self.remove_lost(&lost).await?;
            let what = match &lost[..] {
                [one] => format!("“{}” was", base_of(one)),
                many => format!("{} files were", many.len()),
            };
            self.emit(
                "warning",
                format!("{what} deleted on Telegram and removed from the drive."),
            );
        }
        Ok(())
    }

    /// Removes files whose data no longer exists, and records their names.
    async fn remove_lost(&self, paths: &[String]) -> TdResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let removed: Vec<_> = {
            let mut idx = self.index.write().await;
            let r = paths.iter().filter_map(|p| idx.remove(p).ok()).collect();
            idx.flush()?;
            r
        };
        for r in removed {
            self.dispose(r, 0).await?;
        }
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("deleted-on-telegram.txt"))?;
        for p in paths {
            writeln!(log, "{}\t{p}", crate::util::http_date(now_ms()))?;
        }
        self.touch();
        Ok(())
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
