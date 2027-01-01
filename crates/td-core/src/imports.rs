//! Shows files from existing Telegram chats in the drive, under `/Telegram/<chat>/<type>`.
//! Nothing is copied: the entries point at the original messages, which are never deleted.

use crate::drive::DriveRuntime;
use crate::error::TdResult;
use crate::index::{ChatRef, FilePart, Node, SyncChatEntry};
use crate::util::{categorize_file, now_ms, safe_windows_name, TELEGRAM_ROOT_FOLDER};

impl DriveRuntime {
    /// Adds files posted since the last import. Returns how many were added.
    pub async fn import_chat(&self, chat: &ChatRef, title: &str) -> TdResult<u64> {
        let key = chat.key();
        let since = self
            .index
            .read()
            .await
            .meta()
            .sync_chats
            .get(&key)
            .map_or(0, |e| e.last_msg_id);
        let items = self.storage.scan_media(chat, since).await?;
        let folder = format!("{TELEGRAM_ROOT_FOLDER}/{}", safe_windows_name(title, "Chat"));
        let mut added = 0;
        let mut last = since;
        let mut idx = self.index.write().await;
        for item in items {
            last = last.max(item.msg_id);
            let part = FilePart {
                msg_id: item.msg_id,
                size: item.size,
                chat: Some(chat.clone()),
                owned: false,
                encrypted: false,
                copy: None,
                sum: None,
            };
            if item.size == 0 || idx.is_part_referenced(&part.tag()) {
                continue;
            }
            let dir = format!("{folder}/{}", categorize_file(&item.file_name, item.mime.as_deref()));
            idx.mkdirp(&dir)?;
            let name = safe_windows_name(&item.file_name, &format!("file_{}", item.msg_id));
            let path = idx.free_path(&format!("{dir}/{name}"));
            idx.put_file(Node::file(&path, item.size, vec![part], item.date_ms))?;
            added += 1;
        }
        idx.update_meta(|m| {
            let e = m.sync_chats.entry(key).or_insert_with(|| SyncChatEntry {
                chat: chat.clone(),
                title: title.into(),
                enabled: true,
                last_msg_id: 0,
                synced_at: 0,
                imported_count: 0,
                updated_at: 0,
            });
            e.last_msg_id = last;
            e.imported_count += added;
            e.synced_at = now_ms();
            if added > 0 || e.updated_at == 0 {
                e.updated_at = now_ms();
            }
        });
        idx.flush()?;
        drop(idx);
        if added > 0 {
            self.touch();
        }
        Ok(added)
    }

    /// Turns automatic import of new files on or off. Files already shown stay.
    pub async fn set_chat_sync(&self, key: &str, enabled: bool) -> TdResult<bool> {
        let mut idx = self.index.write().await;
        let found = idx.update_meta(|m| {
            m.sync_chats.get_mut(key).map(|e| {
                e.enabled = enabled;
                e.updated_at = now_ms();
            })
        });
        idx.flush()?;
        Ok(found.is_some())
    }

    pub(crate) async fn import_new_messages(&self) -> TdResult<u64> {
        let chats: Vec<(ChatRef, String)> = {
            let idx = self.index.read().await;
            let on = idx.meta().sync_chats.values().filter(|e| e.enabled);
            on.map(|e| (e.chat.clone(), e.title.clone())).collect()
        };
        let mut added = 0;
        for (chat, title) in chats {
            added += self.import_chat(&chat, &title).await?;
        }
        Ok(added)
    }
}
