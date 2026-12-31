use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicI32, AtomicI64, Ordering},
    Arc, Mutex,
};

use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, ChatType, FilePart};
use crate::util::now_ms;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadPartResult {
    pub msg_id: i32,
    pub size: u64,
    pub chat: Option<ChatRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogSummary {
    pub chat: ChatRef,
    pub title: String,
    pub media_count_hint: u64,
    pub last_message_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteMediaItem {
    pub msg_id: i32,
    pub file_name: String,
    pub size: u64,
    pub mime: Option<String>,
    pub date_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FloodWaitState {
    pub active_until_ms: i64,
    pub last_wait_seconds: u64,
    pub total_events: u64,
}

impl FloodWaitState {
    pub fn remaining_seconds(&self) -> u64 {
        let diff = self.active_until_ms - now_ms();
        if diff <= 0 {
            0
        } else {
            ((diff as f64) / 1000.0).ceil() as u64
        }
    }
}

#[async_trait]
pub trait StorageBackend: Send + Sync {
    /// Human-readable backend name ("Telegram MTProto" or "Memory Sandbox").
    fn backend_name(&self) -> &'static str;

    /// Uploads a single file part (already split to <= part_size).
    async fn upload_part(
        &self,
        chat: Option<&ChatRef>,
        file_name: &str,
        data: Bytes,
    ) -> TdResult<UploadPartResult>;

    /// Reads `[start, end)` bytes (inclusive start, exclusive end) from a single stored part.
    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes>;

    /// Deletes uploaded messages from their respective chats.
    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()>;

    /// Creates a new private Telegram channel for a top-level drive folder.
    async fn create_channel(&self, title: &str) -> TdResult<ChatRef>;

    /// Renames an existing private channel to match a renamed top-level folder.
    async fn rename_channel(&self, chat: &ChatRef, new_title: &str) -> TdResult<()>;

    /// Forwards messages from `from` chat to `to` chat without re-uploading bytes. Returns new message IDs.
    async fn forward_messages(
        &self,
        from: Option<&ChatRef>,
        msg_ids: &[i32],
        to: &ChatRef,
    ) -> TdResult<Vec<i32>>;

    /// Lists available Telegram dialogs (Saved Messages, groups, channels) for Sync import.
    async fn list_dialogs(&self) -> TdResult<Vec<DialogSummary>>;

    /// Lists media items in a dialog newer than `min_msg_id`.
    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>>;

    /// Measures round-trip ping latency in milliseconds.
    async fn ping_ms(&self) -> TdResult<u64>;

    /// Returns current FloodWait state if rate-limited.
    fn flood_wait(&self) -> FloodWaitState {
        FloodWaitState::default()
    }
}

#[derive(Debug, Clone)]
struct StoredMsg {
    data: Bytes,
    file_name: String,
    mime: Option<String>,
    date_ms: i64,
}

#[derive(Debug, Default)]
struct MemoryInner {
    /// Key: `chat_key:msg_id` (or `tdc:msg_id`)
    messages: HashMap<String, StoredMsg>,
    /// Key: `channel_id` -> `title`
    channels: HashMap<String, String>,
    /// Simulated external dialogs for Sync tab testing/demo
    dialogs: Vec<DialogSummary>,
    flood_wait: FloodWaitState,
}

/// Complete offline in-memory `StorageBackend` for unit/integration tests and isolated UI sandbox mode.
#[derive(Clone)]
pub struct MemoryStorage {
    inner: Arc<Mutex<MemoryInner>>,
    next_msg_id: Arc<AtomicI32>,
    next_chan_id: Arc<AtomicI64>,
}

impl Default for MemoryStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(MemoryInner::default())),
            next_msg_id: Arc::new(AtomicI32::new(1)),
            next_chan_id: Arc::new(AtomicI64::new(1000)),
        }
    }

    fn key(chat: Option<&ChatRef>, msg_id: i32) -> String {
        match chat {
            Some(c) => format!("{}:{}", c.key(), msg_id),
            None => format!("tdc:{msg_id}"),
        }
    }

    /// Seeds realistic sample dialogs & media for sandbox preview mode.
    pub fn seed_sandbox_dialogs(&self) {
        let mut g = self.inner.lock().unwrap();
        let now = now_ms();
        g.dialogs = vec![
            DialogSummary {
                chat: ChatRef {
                    chat_type: ChatType::SelfChat,
                    id: "self".into(),
                    access_hash: None,
                    title: Some("Saved Messages".into()),
                },
                title: "Saved Messages".into(),
                media_count_hint: 48,
                last_message_at: now - 120_000,
            },
            DialogSummary {
                chat: ChatRef::channel("2001", Some("Camera Roll Backup".into()), Some(991002)),
                title: "Camera Roll Backup".into(),
                media_count_hint: 312,
                last_message_at: now - 3_600_000,
            },
            DialogSummary {
                chat: ChatRef::channel("2002", Some("Design Assets".into()), Some(991003)),
                title: "Design Assets".into(),
                media_count_hint: 84,
                last_message_at: now - 86_400_000,
            },
            DialogSummary {
                chat: ChatRef {
                    chat_type: ChatType::Chat,
                    id: "3001".into(),
                    access_hash: None,
                    title: Some("Dev Team Drops".into()),
                },
                title: "Dev Team Drops".into(),
                media_count_hint: 29,
                last_message_at: now - 7_200_000,
            },
        ];

        // Add a couple of virtual media files inside Saved Messages
        let saved_ref = g.dialogs[0].chat.clone();
        for (name, content, mime) in [
            ("architecture-notes.md", b"# TelegramDrive Notes\nSynced from Saved Messages.\n".as_slice(), "text/markdown"),
            ("cover-preview.png", b"\x89PNG\r\n\x1a\nFAKEPNG", "image/png"),
            ("release-checklist.pdf", b"%PDF-1.7 fake checklist", "application/pdf"),
        ] {
            let id = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
            g.messages.insert(
                Self::key(Some(&saved_ref), id),
                StoredMsg {
                    data: Bytes::from_static(content),
                    file_name: name.to_string(),
                    mime: Some(mime.to_string()),
                    date_ms: now - (id as i64) * 60_000,
                },
            );
        }
    }

    /// Returns total number of stored message parts in memory.
    pub fn part_count(&self) -> usize {
        self.inner.lock().unwrap().messages.len()
    }

    /// Returns channel title by channel ID if created in memory.
    pub fn channel_title(&self, id: &str) -> Option<String> {
        self.inner.lock().unwrap().channels.get(id).cloned()
    }

    /// Lists all created channels as `(id, title)`.
    pub fn channels(&self) -> Vec<(String, String)> {
        let g = self.inner.lock().unwrap();
        let mut out: Vec<_> = g.channels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    /// Seeds a pre-existing channel record (used for sandbox demo).
    pub fn seed_channel(&self, id: &str, title: &str) {
        self.inner
            .lock()
            .unwrap()
            .channels
            .insert(id.to_string(), title.to_string());
    }

    /// Triggers a simulated FloodWait notice for testing UI alert banners.
    pub fn set_flood_wait(&self, seconds: u64) {
        let mut g = self.inner.lock().unwrap();
        g.flood_wait.active_until_ms = now_ms() + (seconds as i64) * 1000;
        g.flood_wait.last_wait_seconds = seconds;
        g.flood_wait.total_events += 1;
    }
}

#[async_trait]
impl StorageBackend for MemoryStorage {
    fn backend_name(&self) -> &'static str {
        "Memory Sandbox"
    }

    async fn upload_part(
        &self,
        chat: Option<&ChatRef>,
        file_name: &str,
        data: Bytes,
    ) -> TdResult<UploadPartResult> {
        let msg_id = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
        let size = data.len() as u64;
        let mime = mime_guess::from_path(file_name)
            .first()
            .map(|m| m.to_string());
        let key = Self::key(chat, msg_id);
        let mut g = self.inner.lock().unwrap();
        g.messages.insert(
            key,
            StoredMsg {
                data,
                file_name: file_name.to_string(),
                mime,
                date_ms: now_ms(),
            },
        );
        Ok(UploadPartResult {
            msg_id,
            size,
            chat: chat.cloned(),
        })
    }

    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes> {
        let key = Self::key(part.chat.as_ref(), part.msg_id);
        let g = self.inner.lock().unwrap();
        let msg = g
            .messages
            .get(&key)
            .ok_or_else(|| TdError::NotFound(format!("Message part {key}")))?;
        let len = msg.data.len() as u64;
        let s = start.min(len) as usize;
        let e = end.min(len) as usize;
        if e < s {
            return Ok(Bytes::new());
        }
        Ok(msg.data.slice(s..e))
    }

    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()> {
        let mut g = self.inner.lock().unwrap();
        for p in parts {
            if !p.owned {
                continue; // Never delete imported user messages
            }
            let key = Self::key(p.chat.as_ref(), p.msg_id);
            g.messages.remove(&key);
        }
        Ok(())
    }

    async fn create_channel(&self, title: &str) -> TdResult<ChatRef> {
        let id = self.next_chan_id.fetch_add(1, Ordering::Relaxed).to_string();
        let mut g = self.inner.lock().unwrap();
        g.channels.insert(id.clone(), title.to_string());
        Ok(ChatRef::channel(id, Some(title.to_string()), Some(123456)))
    }

    async fn rename_channel(&self, chat: &ChatRef, new_title: &str) -> TdResult<()> {
        let mut g = self.inner.lock().unwrap();
        g.channels.insert(chat.id.clone(), new_title.to_string());
        Ok(())
    }

    async fn forward_messages(
        &self,
        from: Option<&ChatRef>,
        msg_ids: &[i32],
        to: &ChatRef,
    ) -> TdResult<Vec<i32>> {
        let mut g = self.inner.lock().unwrap();
        let mut new_ids = Vec::with_capacity(msg_ids.len());
        for &mid in msg_ids {
            let src_key = Self::key(from, mid);
            let cloned = g
                .messages
                .get(&src_key)
                .cloned()
                .ok_or_else(|| TdError::NotFound(format!("Forward source {src_key}")))?;
            let new_id = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
            let dst_key = Self::key(Some(to), new_id);
            g.messages.insert(dst_key, cloned);
            new_ids.push(new_id);
        }
        Ok(new_ids)
    }

    async fn list_dialogs(&self) -> TdResult<Vec<DialogSummary>> {
        Ok(self.inner.lock().unwrap().dialogs.clone())
    }

    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>> {
        let prefix = format!("{}:", chat.key());
        let g = self.inner.lock().unwrap();
        let mut out = Vec::new();
        for (k, msg) in &g.messages {
            if let Some(id_str) = k.strip_prefix(&prefix) {
                if let Ok(mid) = id_str.parse::<i32>() {
                    if mid > min_msg_id {
                        out.push(RemoteMediaItem {
                            msg_id: mid,
                            file_name: msg.file_name.clone(),
                            size: msg.data.len() as u64,
                            mime: msg.mime.clone(),
                            date_ms: msg.date_ms,
                        });
                    }
                }
            }
        }
        out.sort_by_key(|x| x.msg_id);
        Ok(out)
    }

    async fn ping_ms(&self) -> TdResult<u64> {
        Ok(18)
    }

    fn flood_wait(&self) -> FloodWaitState {
        self.inner.lock().unwrap().flood_wait.clone()
    }
}
