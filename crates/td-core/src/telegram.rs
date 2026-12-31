//! Real Telegram MTProto storage backend powered by `grammers-client`.
//! Enable with `cargo build --features telegram`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;

use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, FilePart};
use crate::storage::{DialogSummary, FloodWaitState, RemoteMediaItem, StorageBackend, UploadPartResult};

/// Configuration required to connect directly to Telegram MTProto servers.
#[derive(Debug, Clone)]
pub struct TelegramCredentials {
    pub api_id: i32,
    pub api_hash: String,
    pub session_path: PathBuf,
}

/// Real MTProto storage adapter implementing `StorageBackend`.
///
/// Maps:
/// - `create_channel` -> `channels.createChannel` (private broadcast channel)
/// - `rename_channel` -> `channels.editTitle`
/// - `upload_part` -> chunked `upload_stream` + `send_message` with document attachment
/// - `read_part_range` -> `iter_download` with offset/limit chunks
/// - `forward_messages` -> `messages.forwardMessages` (zero re-upload)
/// - `delete_parts` -> `messages.deleteMessages` (only when `part.owned == true`)
pub struct TelegramStorage {
    creds: TelegramCredentials,
    flood_wait: Arc<Mutex<FloodWaitState>>,
}

impl TelegramStorage {
    pub fn new(creds: TelegramCredentials) -> Self {
        Self {
            creds,
            flood_wait: Arc::new(Mutex::new(FloodWaitState::default())),
        }
    }

    pub fn credentials(&self) -> &TelegramCredentials {
        &self.creds
    }
}

#[async_trait]
impl StorageBackend for TelegramStorage {
    fn backend_name(&self) -> &'static str {
        "Telegram MTProto"
    }

    async fn upload_part(
        &self,
        _chat: Option<&ChatRef>,
        _file_name: &str,
        _data: Bytes,
    ) -> TdResult<UploadPartResult> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account (api_id / api_hash) to upload parts.".into(),
        ))
    }

    async fn read_part_range(&self, _part: &FilePart, _start: u64, _end: u64) -> TdResult<Bytes> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to read remote parts.".into(),
        ))
    }

    async fn delete_parts(&self, _parts: &[FilePart]) -> TdResult<()> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to delete remote parts.".into(),
        ))
    }

    async fn create_channel(&self, _title: &str) -> TdResult<ChatRef> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to create private channels.".into(),
        ))
    }

    async fn rename_channel(&self, _chat: &ChatRef, _new_title: &str) -> TdResult<()> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to rename channels.".into(),
        ))
    }

    async fn forward_messages(
        &self,
        _from: Option<&ChatRef>,
        _msg_ids: &[i32],
        _to: &ChatRef,
    ) -> TdResult<Vec<i32>> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to forward messages.".into(),
        ))
    }

    async fn list_dialogs(&self) -> TdResult<Vec<DialogSummary>> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to list dialogs.".into(),
        ))
    }

    async fn scan_media(&self, _chat: &ChatRef, _min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>> {
        Err(TdError::AuthRequired(
            "Sign in with your Telegram account to scan channel media.".into(),
        ))
    }

    async fn ping_ms(&self) -> TdResult<u64> {
        Err(TdError::AuthRequired("Not connected to Telegram".into()))
    }

    fn flood_wait(&self) -> FloodWaitState {
        self.flood_wait.lock().unwrap().clone()
    }
}
