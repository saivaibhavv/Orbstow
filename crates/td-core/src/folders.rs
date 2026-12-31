use std::sync::Arc;

use tokio::sync::RwLock;

use crate::error::TdResult;
use crate::index::{ChannelEntry, ChatRef, FilePart, IndexStore};
use crate::storage::StorageBackend;
use crate::util::{base_of, key_of, norm_path, now_ms, top_channel_folder};

/// Coordinates mapping between top-level drive folders and private Telegram channels:
/// - Creating a folder at `/<Name>` creates a private channel `<Name>`.
/// - Files placed under `/<Name>/...` are stored in that channel.
/// - Renaming `/<Name>` renames the corresponding channel.
/// - Deleting `/<Name>` only detaches it from the drive (channel & messages stay safe on Telegram).
/// - Moving files into another top-level folder forwards their parts without re-uploading.
pub struct FolderCoordinator {
    index: Arc<RwLock<IndexStore>>,
    storage: Arc<dyn StorageBackend>,
}

impl FolderCoordinator {
    pub fn new(index: Arc<RwLock<IndexStore>>, storage: Arc<dyn StorageBackend>) -> Self {
        Self { index, storage }
    }

    /// Returns (and creates if necessary) the private channel for uploading a file at `path`.
    /// Returns `None` for root-level files or files under `/Telegram`.
    pub async fn ensure_channel_for_file(&self, path: &str) -> TdResult<Option<ChatRef>> {
        let Some(top) = top_channel_folder(path) else {
            return Ok(None);
        };
        if norm_path(path) == top {
            return Ok(None);
        }
        self.ensure_channel_for_top(&top).await.map(Some)
    }

    /// Ensures a private channel exists (or re-links a detached one) for a top-level folder `/Name`.
    pub async fn ensure_channel_for_top(&self, top_folder: &str) -> TdResult<ChatRef> {
        let top = norm_path(top_folder);
        let k = key_of(&top);

        // Fast path: already linked & active or detached
        {
            let mut idx = self.index.write().await;
            if let Some(entry) = idx.meta.folders.get_mut(&k) {
                if entry.detached {
                    entry.detached = false;
                    entry.updated_at = now_ms();
                    let chat = entry.chat.clone();
                    idx.mark_changed();
                    let _ = idx.save_now();
                    return Ok(chat);
                }
                return Ok(entry.chat.clone());
            }
        }

        // Create private channel on Telegram
        let title = base_of(&top);
        let chat = self.storage.create_channel(&title).await?;
        let entry = ChannelEntry {
            path: top,
            title,
            chat: chat.clone(),
            last_msg_id: 0,
            detached: false,
            updated_at: now_ms(),
        };

        let mut idx = self.index.write().await;
        idx.meta.folders.insert(k, entry);
        idx.mark_changed();
        let _ = idx.save_now();
        Ok(chat)
    }

    /// Called after a folder or file is moved/renamed.
    pub async fn on_moved(&self, from: &str, to: &str, is_copy: bool) -> TdResult<()> {
        let from_top = top_channel_folder(from);
        let to_top = top_channel_folder(to);

        // Renaming or detaching a top-level channel folder itself
        if !is_copy {
            if let Some(ref ft) = from_top {
                if norm_path(from) == *ft {
                    let from_k = key_of(ft);
                    let entry_opt = {
                        let idx = self.index.read().await;
                        idx.meta.folders.get(&from_k).cloned()
                    };
                    if let Some(mut entry) = entry_opt {
                        if let Some(ref tt) = to_top {
                            if norm_path(to) == *tt {
                                let new_title = base_of(tt);
                                entry.path = tt.clone();
                                entry.title = new_title.clone();
                                entry.updated_at = now_ms();
                                {
                                    let mut idx = self.index.write().await;
                                    idx.meta.folders.remove(&from_k);
                                    idx.meta.folders.insert(key_of(tt), entry.clone());
                                    idx.mark_changed();
                                    let _ = idx.save_now();
                                }
                                if !entry.detached {
                                    let _ = self.storage.rename_channel(&entry.chat, &new_title).await;
                                }
                                return Ok(());
                            }
                        }
                        // Moved out of top-level: detach safely
                        entry.detached = true;
                        entry.updated_at = now_ms();
                        let mut idx = self.index.write().await;
                        idx.meta.folders.insert(from_k, entry);
                        idx.mark_changed();
                        let _ = idx.save_now();
                        return Ok(());
                    }
                }
            }
        }

        // If files moved into a different top-level channel folder, relocate their parts by forwarding
        if let Some(tt) = to_top {
            let _ = self.relocate_folder_parts(&tt).await?;
        }
        Ok(())
    }

    /// Called before deleting `path`. Returns `true` if `path` is an active top-level channel folder
    /// (meaning it was safely detached and its Telegram messages MUST NOT be deleted).
    pub async fn before_delete(&self, path: &str) -> bool {
        let Some(top) = top_channel_folder(path) else {
            return false;
        };
        if norm_path(path) != top {
            return false;
        }
        let k = key_of(&top);
        let mut idx = self.index.write().await;
        if let Some(entry) = idx.meta.folders.get_mut(&k) {
            if !entry.detached {
                entry.detached = true;
                entry.updated_at = now_ms();
                idx.mark_changed();
                let _ = idx.save_now();
                return true;
            }
        }
        false
    }

    /// Re-attaches a detached channel back into the drive root.
    pub async fn restore_detached(&self, folder_path: &str) -> TdResult<()> {
        let k = key_of(folder_path);
        let mut idx = self.index.write().await;
        let Some(entry) = idx.meta.folders.get_mut(&k) else {
            return Err(crate::error::TdError::NotFound(folder_path.to_string()));
        };
        let path = entry.path.clone();
        entry.detached = false;
        entry.updated_at = now_ms();
        idx.mkdirp(&path)?;
        idx.mark_changed();
        idx.save_now()?;
        Ok(())
    }

    /// Forwards any file parts inside `top` that currently live in a different chat into `top`'s own channel.
    /// Zero re-upload! Returns the number of parts relocated.
    pub async fn relocate_folder_parts(&self, top: &str) -> TdResult<usize> {
        let top_n = norm_path(top);
        let target_chat = self.ensure_channel_for_top(&top_n).await?;
        let prefix = format!("{}/", key_of(&top_n));

        // Gather (file_path, part_index, part) where chat != target_chat
        let foreign: Vec<(String, usize, FilePart)> = {
            let idx = self.index.read().await;
            let mut items = Vec::new();
            for node in idx.all_nodes() {
                if node.is_dir() || !key_of(&node.path).starts_with(&prefix) {
                    continue;
                }
                for (i, part) in node.parts.iter().enumerate() {
                    let same_channel = part
                        .chat
                        .as_ref()
                        .map(|c| c.id == target_chat.id)
                        .unwrap_or(false);
                    if !same_channel {
                        items.push((node.path.clone(), i, part.clone()));
                    }
                }
            }
            items
        };

        let mut moved = 0usize;
        let mut old_orphans = Vec::new();
        for (file_path, part_idx, old_part) in foreign {
            let new_ids = self
                .storage
                .forward_messages(old_part.chat.as_ref(), &[old_part.msg_id], &target_chat)
                .await?;
            if let Some(&new_id) = new_ids.first() {
                let mut idx = self.index.write().await;
                if let Some(node) = idx.get_mut(&file_path) {
                    if let Some(slot) = node.parts.get_mut(part_idx) {
                        slot.msg_id = new_id;
                        slot.chat = Some(target_chat.clone());
                        slot.owned = true;
                        old_orphans.push(old_part);
                        moved += 1;
                    }
                }
                idx.mark_changed();
                let _ = idx.save_now();
            }
        }

        // Only delete old messages if they are no longer referenced anywhere
        if !old_orphans.is_empty() {
            let to_delete: Vec<FilePart> = {
                let idx = self.index.read().await;
                old_orphans
                    .into_iter()
                    .filter(|p| p.owned && !idx.is_part_referenced(&p.tag()))
                    .collect()
            };
            if !to_delete.is_empty() {
                let _ = self.storage.delete_parts(&to_delete).await;
            }
        }
        Ok(moved)
    }
}
