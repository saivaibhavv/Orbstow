//! The contract between the drive engine and the place that stores the bytes.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::crypto::{self, PartCipher, FRAME_LEN, HEADER_LEN};
use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, FilePart};
use crate::util::now_ms;

/// Block size of Telegram's upload API.
pub const UPLOAD_BLOCK: u64 = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogSummary {
    pub chat: ChatRef,
    pub title: String,
    pub last_message_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteMediaItem {
    pub msg_id: i32,
    pub file_name: String,
    pub size: u64,
    pub mime: Option<String>,
    pub date_ms: i64,
    #[serde(default)]
    pub caption: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FloodWaitState {
    pub active_until_ms: i64,
    pub last_wait_seconds: u64,
    pub total_events: u64,
}

impl FloodWaitState {
    pub fn remaining_seconds(&self) -> u64 {
        let ms = (self.active_until_ms - now_ms()).max(0) as u64;
        ms.div_ceil(1000)
    }

    pub fn record(&mut self, seconds: u64) {
        self.active_until_ms = self.active_until_ms.max(now_ms() + seconds as i64 * 1000);
        self.last_wait_seconds = seconds;
        self.total_events += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelProbe {
    /// Deleted, or this account lost access.
    Missing,
    /// `pts` changes whenever a message is added, edited or deleted.
    Present { pts: i32 },
}

/// A slice of a local file, optionally encrypted on the fly, readable at any wire offset.
#[derive(Clone)]
pub struct PartSource {
    file: Arc<File>,
    offset: u64,
    plain_len: u64,
    cipher: Option<Arc<PartCipher>>,
    /// Checksum of the bytes as they were read for sending, and how far it got.
    sum: Arc<Mutex<(Sha256, u64)>>,
}

impl PartSource {
    pub fn open(path: &Path, offset: u64, len: u64, cipher: Option<PartCipher>) -> TdResult<Self> {
        let file = File::open(path)?;
        if file.metadata()?.len() < offset + len {
            return Err(TdError::Storage("The local copy of this file is incomplete".into()));
        }
        Ok(Self {
            file: Arc::new(file),
            offset,
            plain_len: len,
            cipher: cipher.map(Arc::new),
            sum: Default::default(),
        })
    }

    pub fn wire_len(&self) -> u64 {
        match self.cipher {
            Some(_) => crypto::wire_len(self.plain_len),
            None => self.plain_len,
        }
    }

    fn read_plain(&self, offset: u64, len: usize) -> TdResult<Vec<u8>> {
        let buf = self.read_file(offset, len)?;
        let mut sum = self.sum.lock().unwrap();
        // A resumed upload starts in the middle; what was sent earlier is read once more from disk.
        self.sum_until(&mut sum, offset)?;
        let end = offset + len as u64;
        if end > sum.1 {
            let new = (sum.1 - offset) as usize;
            sum.0.update(&buf[new..]);
            sum.1 = end;
        }
        Ok(buf)
    }

    fn sum_until(&self, sum: &mut (Sha256, u64), end: u64) -> TdResult<()> {
        while sum.1 < end {
            let n = (end - sum.1).min(4 << 20);
            sum.0.update(&self.read_file(sum.1, n as usize)?);
            sum.1 += n;
        }
        Ok(())
    }

    /// SHA-256 of the whole part as it was read for sending.
    pub async fn digest(&self) -> TdResult<String> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut sum = me.sum.lock().unwrap();
            me.sum_until(&mut sum, me.plain_len)?;
            Ok(hex::encode(sum.0.clone().finalize()))
        })
        .await
        .map_err(|e| TdError::Storage(e.to_string()))?
    }

    fn read_file(&self, offset: u64, len: usize) -> TdResult<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut done = 0;
        while done < len {
            let at = self.offset + offset + done as u64;
            #[cfg(windows)]
            let n = std::os::windows::fs::FileExt::seek_read(&*self.file, &mut buf[done..], at)?;
            #[cfg(unix)]
            let n = std::os::unix::fs::FileExt::read_at(&*self.file, &mut buf[done..], at)?;
            if n == 0 {
                return Err(TdError::Storage("The local copy of this file is incomplete".into()));
            }
            done += n;
        }
        Ok(buf)
    }

    fn read_wire(&self, offset: u64, len: usize) -> TdResult<Vec<u8>> {
        let Some(cipher) = &self.cipher else {
            return self.read_plain(offset, len);
        };
        let end = offset + len as u64;
        let mut out = Vec::with_capacity(len);
        if offset < HEADER_LEN {
            let h = cipher.header();
            out.extend_from_slice(&h[offset as usize..end.min(HEADER_LEN) as usize]);
        }
        let sealed = FRAME_LEN + 16;
        let frames = self.plain_len.div_ceil(FRAME_LEN);
        let mut pos = offset.max(HEADER_LEN);
        while pos < end {
            let frame = (pos - HEADER_LEN) / sealed;
            let start = HEADER_LEN + frame * sealed;
            let plain_at = frame * FRAME_LEN;
            let n = (self.plain_len - plain_at).min(FRAME_LEN);
            let body = cipher.seal_frame(frame, frame + 1 == frames, &self.read_plain(plain_at, n as usize)?)?;
            let s = (pos - start) as usize;
            let e = ((end - start) as usize).min(body.len());
            out.extend_from_slice(&body[s..e]);
            pos = start + e as u64;
        }
        Ok(out)
    }

    pub async fn read(&self, offset: u64, len: usize) -> TdResult<Bytes> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.read_wire(offset, len).map(Bytes::from))
            .await
            .map_err(|e| TdError::Storage(format!("Local read failed: {e}")))?
    }
}

/// Called with (bytes confirmed, leading blocks confirmed).
pub type ProgressFn<'a> = dyn Fn(u64, u32) + Send + Sync + 'a;

pub struct UploadRequest<'a> {
    pub chat: &'a ChatRef,
    pub file_name: &'a str,
    pub caption: &'a str,
    pub source: &'a PartSource,
    /// Stable across retries, so a message is never posted twice.
    pub upload_id: &'a str,
    /// Telegram's id for the uploaded blocks. Reusing it continues an interrupted upload.
    pub file_id: i64,
    pub start_block: u32,
    pub progress: &'a ProgressFn<'a>,
    pub cancel: &'a CancellationToken,
}

#[async_trait]
pub trait StorageBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;

    /// Stores one part and returns its message id.
    async fn upload_part(&self, req: UploadRequest<'_>) -> TdResult<i32>;

    /// Stores a small in-memory document.
    async fn upload_bytes(&self, chat: &ChatRef, name: &str, data: Bytes, caption: &str) -> TdResult<i32>;

    /// Reads stored bytes `[start, end)`; short only at the end of the message's file.
    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes>;

    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()>;

    /// Creates a private channel. `account` picks the owner; `None` lets the backend choose.
    async fn create_channel(&self, title: &str, about: &str, account: Option<&str>) -> TdResult<ChatRef>;

    async fn rename_channel(&self, chat: &ChatRef, title: &str) -> TdResult<()>;

    /// Creates or updates the Telegram folder that groups a drive's channels for one account.
    async fn sync_drive_folder(
        &self,
        account: Option<&str>,
        folder_id: Option<i32>,
        title: &str,
        channels: &[ChatRef],
    ) -> TdResult<Option<i32>>;

    /// Copies messages between chats on the server. Returns new ids in the same order, `None` for
    /// messages that no longer exist.
    async fn forward_messages(&self, from: &ChatRef, ids: &[i32], to: &ChatRef) -> TdResult<Vec<Option<i32>>>;

    async fn list_dialogs(&self, account: Option<&str>) -> TdResult<Vec<DialogSummary>>;

    /// Files in a chat newer than `min_msg_id`, oldest first.
    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>>;

    /// Checks many channels in few requests. Results are in the order of `chats`.
    async fn probe_channels(&self, chats: &[ChatRef]) -> TdResult<Vec<ChannelProbe>>;

    /// Captions of those `ids` that still exist.
    async fn message_captions(&self, chat: &ChatRef, ids: &[i32]) -> TdResult<HashMap<i32, String>>;

    async fn edit_caption(&self, chat: &ChatRef, id: i32, caption: &str) -> TdResult<()>;

    /// Channels created by Orbstow on any signed-in account, with their descriptions.
    async fn discover_tagged_channels(&self) -> TdResult<Vec<(ChatRef, String)>>;

    async fn ping_ms(&self) -> TdResult<u64>;

    /// The time on Telegram's servers. The clock of a PC can be wrong by years.
    async fn server_time_ms(&self) -> TdResult<i64>;

    /// Drops anything remembered of a part that turned out to be damaged.
    async fn forget_cached(&self, _part: &FilePart) {}

    fn flood_wait(&self) -> FloodWaitState;
}

// ── In-memory backend ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct StoredMsg {
    data: Bytes,
    file_name: String,
    caption: String,
    date_ms: i64,
}

#[derive(Debug, Clone)]
struct MemChannel {
    title: String,
    about: String,
    pts: i32,
    account: Option<String>,
}

#[derive(Default)]
struct MemoryInner {
    /// (chat key, message id)
    messages: HashMap<(String, i32), StoredMsg>,
    channels: HashMap<String, MemChannel>,
    drive_folders: HashMap<i32, (String, Vec<String>)>,
    dialogs: Vec<DialogSummary>,
    flood_wait: FloodWaitState,
    /// Uploaded blocks that have not become a message yet.
    blocks: HashMap<i64, Vec<Option<Bytes>>>,
    sent: HashMap<String, i32>,
    upload_errors: VecDeque<TdError>,
    blocks_received: u64,
    offline: bool,
    no_more_channels: bool,
}

/// Offline backend with fault injection, used by tests and the sandbox mode.
#[derive(Clone, Default)]
pub struct MemoryStorage {
    inner: Arc<Mutex<MemoryInner>>,
    next_msg: Arc<AtomicI32>,
    next_chan: Arc<AtomicI64>,
    block_delay_ms: Arc<AtomicI64>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }

    fn msg_id(&self) -> i32 {
        self.next_msg.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn part_count(&self) -> usize {
        self.inner.lock().unwrap().messages.len()
    }

    pub fn channels(&self) -> Vec<(String, String)> {
        let g = self.inner.lock().unwrap();
        let mut out: Vec<_> = g.channels.iter().map(|(k, c)| (k.clone(), c.title.clone())).collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    pub fn drive_folders(&self) -> Vec<(i32, String, Vec<String>)> {
        let g = self.inner.lock().unwrap();
        let mut out: Vec<_> = g
            .drive_folders
            .iter()
            .map(|(id, (t, c))| (*id, t.clone(), c.clone()))
            .collect();
        out.sort_by_key(|x| x.0);
        out
    }

    pub fn captions(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .messages
            .values()
            .map(|m| m.caption.clone())
            .collect()
    }

    pub fn stored_bytes(&self) -> Vec<Bytes> {
        self.inner
            .lock()
            .unwrap()
            .messages
            .values()
            .map(|m| m.data.clone())
            .collect()
    }

    pub fn blocks_received(&self) -> u64 {
        self.inner.lock().unwrap().blocks_received
    }

    pub fn add_dialog(&self, chat: ChatRef, title: &str, files: &[(&str, &[u8])]) {
        for (name, data) in files {
            let id = self.msg_id();
            self.inner.lock().unwrap().messages.insert(
                (chat.key(), id),
                StoredMsg {
                    data: Bytes::copy_from_slice(data),
                    file_name: name.to_string(),
                    caption: String::new(),
                    date_ms: now_ms(),
                },
            );
        }
        let mut g = self.inner.lock().unwrap();
        if !g.dialogs.iter().any(|d| d.chat.key() == chat.key()) {
            g.dialogs.push(DialogSummary {
                chat,
                title: title.into(),
                last_message_at: now_ms(),
            });
        }
    }

    // Fault injection ---------------------------------------------------------

    /// The next uploads fail with these errors, in order.
    pub fn fail_uploads(&self, errors: impl IntoIterator<Item = TdError>) {
        self.inner.lock().unwrap().upload_errors.extend(errors);
    }

    pub fn set_offline(&self, offline: bool) {
        self.inner.lock().unwrap().offline = offline;
    }

    pub fn set_block_delay(&self, d: Duration) {
        self.block_delay_ms.store(d.as_millis() as i64, Ordering::Relaxed);
    }

    /// The user deletes a channel in Telegram.
    pub fn delete_channel_remotely(&self, id: &str) {
        let mut g = self.inner.lock().unwrap();
        g.channels.remove(id);
        let k = format!("c{id}");
        g.messages.retain(|(c, _), _| *c != k);
    }

    /// The user deletes one message in Telegram.
    pub fn delete_message_remotely(&self, part: &FilePart) {
        let chat = part.chat.as_ref().expect("stored part has a chat");
        let mut g = self.inner.lock().unwrap();
        g.messages.remove(&(chat.key(), part.msg_id));
        if let Some(c) = g.channels.get_mut(&chat.id) {
            c.pts += 1;
        }
    }

    /// One byte of a stored message flips.
    pub fn damage(&self, part: &FilePart) {
        let chat = part.chat.as_ref().expect("stored part has a chat");
        let mut g = self.inner.lock().unwrap();
        let m = g.messages.get_mut(&(chat.key(), part.msg_id)).expect("stored");
        let mut data = m.data.to_vec();
        data[0] ^= 1;
        m.data = data.into();
    }

    /// Telegram allows no more channels for a while.
    pub fn limit_channels(&self, on: bool) {
        self.inner.lock().unwrap().no_more_channels = on;
    }

    fn check(&self, chat: &ChatRef) -> TdResult<()> {
        let g = self.inner.lock().unwrap();
        if g.offline {
            return Err(TdError::Offline("no connection".into()));
        }
        if chat.is_channel()
            && !g.channels.contains_key(&chat.id)
            && !g.dialogs.iter().any(|d| d.chat.key() == chat.key())
        {
            return Err(TdError::ChannelMissing(chat.id.clone()));
        }
        Ok(())
    }

    fn post(&self, chat: &ChatRef, name: &str, data: Bytes, caption: &str) -> i32 {
        let id = self.msg_id();
        let mut g = self.inner.lock().unwrap();
        g.messages.insert(
            (chat.key(), id),
            StoredMsg {
                data,
                file_name: name.into(),
                caption: caption.into(),
                date_ms: now_ms(),
            },
        );
        if let Some(c) = g.channels.get_mut(&chat.id) {
            c.pts += 1;
        }
        id
    }
}

#[async_trait]
impl StorageBackend for MemoryStorage {
    fn backend_name(&self) -> &'static str {
        "Sandbox"
    }

    async fn upload_part(&self, req: UploadRequest<'_>) -> TdResult<i32> {
        let total = req.source.wire_len();
        let blocks = total.div_ceil(UPLOAD_BLOCK) as u32;
        for b in req.start_block..blocks {
            if req.cancel.is_cancelled() {
                return Err(TdError::Cancelled);
            }
            self.check(req.chat)?;
            let at = b as u64 * UPLOAD_BLOCK;
            let len = (total - at).min(UPLOAD_BLOCK);
            let data = req.source.read(at, len as usize).await?;
            let delay = self.block_delay_ms.load(Ordering::Relaxed);
            if delay > 0 {
                tokio::select! {
                    _ = req.cancel.cancelled() => return Err(TdError::Cancelled),
                    _ = tokio::time::sleep(Duration::from_millis(delay as u64)) => {}
                }
            }
            {
                let mut g = self.inner.lock().unwrap();
                if let Some(e) = g.upload_errors.pop_front() {
                    return Err(e);
                }
                g.blocks_received += 1;
                let slot = g
                    .blocks
                    .entry(req.file_id)
                    .or_insert_with(|| vec![None; blocks as usize]);
                slot[b as usize] = Some(data);
            }
            (req.progress)(at + len, b + 1);
        }
        self.check(req.chat)?;
        let sent_key = format!("{}/{}", req.chat.key(), req.upload_id);
        let data = {
            let mut g = self.inner.lock().unwrap();
            if let Some(id) = g.sent.get(&sent_key) {
                return Ok(*id);
            }
            let stored = g.blocks.remove(&req.file_id).unwrap_or_default();
            if stored.len() != blocks as usize || stored.iter().any(|b| b.is_none()) {
                return Err(TdError::UploadExpired);
            }
            stored.into_iter().flatten().fold(Vec::new(), |mut acc, b| {
                acc.extend_from_slice(&b);
                acc
            })
        };
        let id = self.post(req.chat, req.file_name, data.into(), req.caption);
        self.inner.lock().unwrap().sent.insert(sent_key, id);
        Ok(id)
    }

    async fn upload_bytes(&self, chat: &ChatRef, name: &str, data: Bytes, caption: &str) -> TdResult<i32> {
        self.check(chat)?;
        Ok(self.post(chat, name, data, caption))
    }

    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes> {
        let delay = self.block_delay_ms.load(Ordering::Relaxed);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay as u64)).await;
        }
        let g = self.inner.lock().unwrap();
        if g.offline {
            return Err(TdError::Offline("no connection".into()));
        }
        let chat = part.chat.clone().unwrap_or_else(|| ChatRef::saved_messages(None));
        let msg = g
            .messages
            .get(&(chat.key(), part.msg_id))
            .ok_or_else(|| TdError::NotFound(format!("Telegram message {}", part.msg_id)))?;
        let len = msg.data.len() as u64;
        let (s, e) = (start.min(len), end.min(len));
        Ok(msg.data.slice(s as usize..e.max(s) as usize))
    }

    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()> {
        let mut g = self.inner.lock().unwrap();
        if g.offline {
            return Err(TdError::Offline("no connection".into()));
        }
        for p in parts.iter().filter(|p| p.owned) {
            let chat = p.chat.clone().unwrap_or_else(|| ChatRef::saved_messages(None));
            g.messages.remove(&(chat.key(), p.msg_id));
            if let Some(c) = g.channels.get_mut(&chat.id) {
                c.pts += 1;
            }
        }
        Ok(())
    }

    async fn create_channel(&self, title: &str, about: &str, account: Option<&str>) -> TdResult<ChatRef> {
        // Yield as a network call would, so races between callers show up in tests.
        tokio::time::sleep(Duration::from_millis(2)).await;
        let id = (1000 + self.next_chan.fetch_add(1, Ordering::Relaxed)).to_string();
        let mut g = self.inner.lock().unwrap();
        if g.offline {
            return Err(TdError::Offline("no connection".into()));
        }
        if g.no_more_channels {
            return Err(TdError::ChannelLimit);
        }
        g.channels.insert(
            id.clone(),
            MemChannel {
                title: title.into(),
                about: about.into(),
                pts: 1,
                account: account.map(Into::into),
            },
        );
        let mut chat = ChatRef::channel(id, Some(title.into()), Some(1));
        chat.account = account.map(Into::into);
        Ok(chat)
    }

    async fn rename_channel(&self, chat: &ChatRef, title: &str) -> TdResult<()> {
        self.check(chat)?;
        if let Some(c) = self.inner.lock().unwrap().channels.get_mut(&chat.id) {
            c.title = title.into();
        }
        Ok(())
    }

    async fn sync_drive_folder(
        &self,
        _account: Option<&str>,
        folder_id: Option<i32>,
        title: &str,
        channels: &[ChatRef],
    ) -> TdResult<Option<i32>> {
        let mut g = self.inner.lock().unwrap();
        if channels.is_empty() {
            if let Some(id) = folder_id {
                g.drive_folders.remove(&id);
            }
            return Ok(None);
        }
        let id = folder_id
            .filter(|id| g.drive_folders.contains_key(id))
            .unwrap_or_else(|| (2..).find(|i| !g.drive_folders.contains_key(i)).unwrap());
        g.drive_folders
            .insert(id, (title.into(), channels.iter().map(|c| c.id.clone()).collect()));
        Ok(Some(id))
    }

    async fn forward_messages(&self, from: &ChatRef, ids: &[i32], to: &ChatRef) -> TdResult<Vec<Option<i32>>> {
        self.check(from)?;
        self.check(to)?;
        let mut out = Vec::new();
        for id in ids {
            let msg = self.inner.lock().unwrap().messages.get(&(from.key(), *id)).cloned();
            out.push(msg.map(|m| self.post(to, &m.file_name, m.data, &m.caption)));
        }
        Ok(out)
    }

    async fn list_dialogs(&self, _account: Option<&str>) -> TdResult<Vec<DialogSummary>> {
        Ok(self.inner.lock().unwrap().dialogs.clone())
    }

    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>> {
        self.check(chat)?;
        let k = chat.key();
        let g = self.inner.lock().unwrap();
        let mut out: Vec<RemoteMediaItem> = g
            .messages
            .iter()
            .filter(|((c, id), _)| *c == k && *id > min_msg_id)
            .map(|((_, id), m)| RemoteMediaItem {
                msg_id: *id,
                file_name: m.file_name.clone(),
                size: m.data.len() as u64,
                mime: mime_guess::from_path(&m.file_name).first().map(|m| m.to_string()),
                date_ms: m.date_ms,
                caption: m.caption.clone(),
            })
            .collect();
        out.sort_by_key(|m| m.msg_id);
        Ok(out)
    }

    async fn probe_channels(&self, chats: &[ChatRef]) -> TdResult<Vec<ChannelProbe>> {
        let g = self.inner.lock().unwrap();
        if g.offline {
            return Err(TdError::Offline("no connection".into()));
        }
        Ok(chats
            .iter()
            .map(|chat| match g.channels.get(&chat.id) {
                Some(c) => ChannelProbe::Present { pts: c.pts },
                None => ChannelProbe::Missing,
            })
            .collect())
    }

    async fn message_captions(&self, chat: &ChatRef, ids: &[i32]) -> TdResult<HashMap<i32, String>> {
        self.check(chat)?;
        let g = self.inner.lock().unwrap();
        let found = |id: &i32| Some((*id, g.messages.get(&(chat.key(), *id))?.caption.clone()));
        Ok(ids.iter().filter_map(found).collect())
    }

    async fn edit_caption(&self, chat: &ChatRef, id: i32, caption: &str) -> TdResult<()> {
        self.check(chat)?;
        let mut g = self.inner.lock().unwrap();
        let msg = g.messages.get_mut(&(chat.key(), id));
        msg.ok_or_else(|| TdError::NotFound(format!("Telegram message {id}")))?
            .caption = caption.into();
        Ok(())
    }

    async fn discover_tagged_channels(&self) -> TdResult<Vec<(ChatRef, String)>> {
        let g = self.inner.lock().unwrap();
        Ok(g.channels
            .iter()
            .filter(|(_, c)| c.about.contains("#td-"))
            .map(|(id, c)| {
                let mut chat = ChatRef::channel(id.clone(), Some(c.title.clone()), Some(1));
                chat.account = c.account.clone();
                (chat, c.about.clone())
            })
            .collect())
    }

    async fn ping_ms(&self) -> TdResult<u64> {
        if self.inner.lock().unwrap().offline {
            return Err(TdError::Offline("no connection".into()));
        }
        Ok(self.block_delay_ms.load(Ordering::Relaxed).max(1) as u64)
    }

    async fn server_time_ms(&self) -> TdResult<i64> {
        self.ping_ms().await?;
        Ok(crate::util::local_ms())
    }

    fn flood_wait(&self) -> FloodWaitState {
        self.inner.lock().unwrap().flood_wait.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{parse_header, DriveKey};

    #[tokio::test]
    async fn encrypted_source_yields_identical_bytes_at_any_offset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let plain: Vec<u8> = (0..(2 * FRAME_LEN + 5000)).map(|i| (i % 241) as u8).collect();
        std::fs::write(&path, &plain).unwrap();
        let key = DriveKey::from_bytes(&[9; 32]).unwrap();
        let skip = 1000u64;
        let len = plain.len() as u64 - skip;
        let src = PartSource::open(&path, skip, len, Some(key.part_cipher(&key.part_salt("x")))).unwrap();

        let mut wire = Vec::new();
        while (wire.len() as u64) < src.wire_len() {
            let n = (src.wire_len() - wire.len() as u64).min(UPLOAD_BLOCK);
            wire.extend(src.read(wire.len() as u64, n as usize).await.unwrap());
        }
        assert!(parse_header(&wire).is_ok());
        assert_eq!(key.open_blob(&wire).unwrap(), &plain[skip as usize..]);
        assert!(PartSource::open(&path, 0, plain.len() as u64 + 1, None).is_err());
    }
}
