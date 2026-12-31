//! Real Telegram MTProto client and storage backend powered by `grammers-client 0.12`.
//! Uses a pure-Rust atomic JSON `FileSession` (zero SQLite / C++ / libclang dependencies).

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use bytes::Bytes;
use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::message::InputMessage;
use grammers_client::Client;
use grammers_client::SignInError;
use grammers_mtsender::{InvocationError, SenderPool};
use grammers_session::types::{
    ChannelState, DcOption, PeerAuth, PeerId, PeerInfo, PeerRef, UpdateState, UpdatesState,
};
use grammers_session::{BoxFuture, Session, SessionData};
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, ChatType, FilePart};
use crate::storage::{
    DialogSummary, FloodWaitState, RemoteMediaItem, StorageBackend, UploadPartResult,
};
use crate::util::{now_ms, write_atomic_utf8};

// ─────────────────────────────────────────────────────────────────────────────
// Pure-Rust persistent atomic JSON Session
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSession {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peer_infos: Vec<PeerInfo>,
    updates_state: UpdatesState,
}

#[derive(Debug, Clone)]
pub struct FileSessionError(pub String);

impl std::fmt::Display for FileSessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for FileSessionError {}

pub struct FileSession {
    path: PathBuf,
    data: StdMutex<SessionData>,
}

impl FileSession {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let data = Self::load_from(&path).unwrap_or_default();
        Self {
            path,
            data: StdMutex::new(data),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load_from(path: &Path) -> Option<SessionData> {
        let raw = std::fs::read_to_string(path).ok()?;
        let p: PersistedSession = serde_json::from_str(&raw).ok()?;
        let mut dc_options = HashMap::new();
        for dc in p.dc_options {
            dc_options.insert(dc.id, dc);
        }
        let mut peer_infos = HashMap::new();
        for info in p.peer_infos {
            peer_infos.insert(info.id(), info);
        }
        Some(SessionData {
            home_dc: p.home_dc,
            dc_options,
            peer_infos,
            updates_state: p.updates_state,
        })
    }

    fn persist_snapshot(&self) {
        let snapshot = {
            let Ok(g) = self.data.lock() else { return };
            PersistedSession {
                home_dc: g.home_dc,
                dc_options: g.dc_options.values().cloned().collect(),
                peer_infos: g.peer_infos.values().cloned().collect(),
                updates_state: g.updates_state.clone(),
            }
        };
        if let Ok(json) = serde_json::to_string(&snapshot) {
            let _ = write_atomic_utf8(&self.path, &json);
        }
    }

    pub fn delete_file(&self) {
        let _ = std::fs::remove_file(&self.path);
    }

    pub fn clear_memory(&self) {
        if let Ok(mut g) = self.data.lock() {
            *g = SessionData::default();
        }
        self.delete_file();
    }
}

impl Session for FileSession {
    type Error = FileSessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        let g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
        Ok(g.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            {
                let mut g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
                g.home_dc = dc_id;
            }
            self.persist_snapshot();
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        let g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
        Ok(g.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let opt = dc_option.clone();
        Box::pin(async move {
            {
                let mut g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
                g.dc_options.insert(opt.id, opt);
            }
            self.persist_snapshot();
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move {
            let g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
            Ok(g.peer_infos.get(&peer).cloned())
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            {
                let mut g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
                g.peer_infos
                    .entry(peer.id())
                    .or_insert_with(|| peer.clone())
                    .extend_info(&peer);
            }
            self.persist_snapshot();
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        Box::pin(async move {
            let g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
            Ok(g.updates_state.clone())
        })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            {
                let mut g = self.data.lock().map_err(|_| FileSessionError("poisoned".into()))?;
                match update {
                    UpdateState::All(all) => g.updates_state = all,
                    UpdateState::Primary { pts, date, seq } => {
                        g.updates_state.pts = pts;
                        g.updates_state.date = date;
                        g.updates_state.seq = seq;
                    }
                    UpdateState::Secondary { qts } => g.updates_state.qts = qts,
                    UpdateState::Channel { id, pts } => {
                        g.updates_state.channels.retain(|c| c.id != id);
                        g.updates_state.channels.push(ChannelState { id, pts });
                    }
                }
            }
            self.persist_snapshot();
            Ok(())
        })
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Error mapping + FloodWait recording
// ─────────────────────────────────────────────────────────────────────────────

fn map_inv_err(err: InvocationError, fw: &StdMutex<FloodWaitState>) -> TdError {
    match err {
        InvocationError::Rpc(rpc) => {
            if rpc.code == 420 || rpc.name == "FLOOD_WAIT" {
                let secs = rpc.value.unwrap_or(15) as u64;
                if let Ok(mut g) = fw.lock() {
                    g.active_until_ms = now_ms() + (secs as i64) * 1000;
                    g.last_wait_seconds = secs;
                    g.total_events += 1;
                }
                return TdError::FloodWait { seconds: secs };
            }
            if rpc.code == 401 {
                return TdError::AuthRequired(format!("Telegram session expired ({})", rpc.name));
            }
            TdError::Storage(format!("Telegram error ({}): {}", rpc.code, rpc.name))
        }
        other => TdError::Storage(format!("Telegram connection error: {other}")),
    }
}

fn chat_ref_to_peer_ref(chat: Option<&ChatRef>) -> TdResult<PeerRef> {
    let Some(c) = chat else {
        return Ok(PeerRef {
            id: PeerId::self_user(),
            auth: PeerAuth::default(),
        });
    };
    match c.chat_type {
        ChatType::SelfChat => Ok(PeerRef {
            id: PeerId::self_user(),
            auth: PeerAuth::default(),
        }),
        ChatType::Channel => {
            let id: i64 = c
                .id
                .parse()
                .map_err(|_| TdError::InvalidInput("Invalid channel ID".into()))?;
            let hash = c
                .access_hash
                .ok_or_else(|| TdError::InvalidInput("Missing channel access_hash".into()))?;
            Ok(PeerRef {
                id: PeerId::channel(id)
                    .ok_or_else(|| TdError::InvalidInput("Invalid channel ID range".into()))?,
                auth: PeerAuth::from_hash(hash),
            })
        }
        ChatType::Chat => {
            let id: i64 = c
                .id
                .parse()
                .map_err(|_| TdError::InvalidInput("Invalid chat ID".into()))?;
            Ok(PeerRef {
                id: PeerId::chat(id)
                    .ok_or_else(|| TdError::InvalidInput("Invalid chat ID range".into()))?,
                auth: PeerAuth::default(),
            })
        }
        ChatType::User => {
            let id: i64 = c
                .id
                .parse()
                .map_err(|_| TdError::InvalidInput("Invalid user ID".into()))?;
            let hash = c.access_hash.unwrap_or(0);
            Ok(PeerRef {
                id: PeerId::user(id)
                    .ok_or_else(|| TdError::InvalidInput("Invalid user ID range".into()))?,
                auth: PeerAuth::from_hash(hash),
            })
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Live Auth & Connection Manager
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct TelegramUserInfo {
    pub name: String,
    pub phone: Option<String>,
    pub user_id: i64,
}

#[derive(Debug, Clone)]
pub enum QrPollOutcome {
    Pending { url: String, expires_unix: i32 },
    SignedIn(TelegramUserInfo),
}

struct ActiveConnection {
    client: Client,
    session: Arc<FileSession>,
    api_id: i32,
    api_hash: String,
    runner_task: tokio::task::JoinHandle<()>,
}

impl Drop for ActiveConnection {
    fn drop(&mut self) {
        self.client.disconnect();
        self.runner_task.abort();
    }
}

#[derive(Default)]
struct PendingAuth {
    login_token: Option<LoginToken>,
    password_token: Option<PasswordToken>,
}

/// Real live MTProto manager supporting persistent session restore, QR login, and Phone/OTP/2FA login.
pub struct TelegramManager {
    session_path: PathBuf,
    conn: AsyncMutex<Option<ActiveConnection>>,
    pending: AsyncMutex<PendingAuth>,
    pub flood_wait: Arc<StdMutex<FloodWaitState>>,
}

impl TelegramManager {
    pub fn new(session_path: PathBuf) -> Self {
        Self {
            session_path,
            conn: AsyncMutex::new(None),
            pending: AsyncMutex::new(PendingAuth::default()),
            flood_wait: Arc::new(StdMutex::new(FloodWaitState::default())),
        }
    }

    pub fn session_exists(&self) -> bool {
        self.session_path.exists()
    }

    /// Connects (or reuses existing connection) for the given Telegram API credentials.
    pub async fn ensure_connected(&self, api_id: i32, api_hash: &str) -> TdResult<Client> {
        if api_id <= 0 {
            return Err(TdError::AuthRequired(
                "Enter your Telegram api_id (from my.telegram.org) first.".into(),
            ));
        }
        let hash = api_hash.trim();
        if hash.len() < 16 {
            return Err(TdError::AuthRequired(
                "Enter your valid 32-character Telegram api_hash (from my.telegram.org) first.".into(),
            ));
        }

        let mut guard = self.conn.lock().await;
        if let Some(ref existing) = *guard {
            if existing.api_id == api_id && existing.api_hash == hash {
                return Ok(existing.client.clone());
            }
        }
        // Drop old connection if credentials changed
        *guard = None;

        let session = Arc::new(FileSession::open(&self.session_path));
        let pool = SenderPool::new(Arc::clone(&session), api_id);
        let client = Client::new(pool.handle);
        let runner = pool.runner;
        let runner_task = tokio::spawn(async move {
            runner.run().await;
        });

        *guard = Some(ActiveConnection {
            client: client.clone(),
            session,
            api_id,
            api_hash: hash.to_string(),
            runner_task,
        });
        Ok(client)
    }

    pub async fn active_client(&self) -> Option<Client> {
        self.conn.lock().await.as_ref().map(|c| c.client.clone())
    }

    /// Checks whether the persisted session is already authorized with Telegram.
    pub async fn check_authorized(&self, api_id: i32, api_hash: &str) -> TdResult<Option<TelegramUserInfo>> {
        let client = self.ensure_connected(api_id, api_hash).await?;
        let ok = client
            .is_authorized()
            .await
            .map_err(|e| map_inv_err(e, &self.flood_wait))?;
        if !ok {
            return Ok(None);
        }
        let me = client
            .get_me()
            .await
            .map_err(|e| map_inv_err(e, &self.flood_wait))?;
        Ok(Some(user_to_info(&me)))
    }

    /// Starts real Phone + OTP login by requesting a verification code from Telegram.
    pub async fn send_login_code(&self, api_id: i32, api_hash: &str, phone: &str) -> TdResult<()> {
        let cleaned = phone.trim();
        let digits: String = cleaned.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() < 7 || digits.len() > 15 {
            return Err(TdError::InvalidInput(
                "Enter a valid phone number with country code (e.g. +91 98765 43210).".into(),
            ));
        }
        let formatted = if cleaned.starts_with('+') {
            cleaned.to_string()
        } else {
            format!("+{digits}")
        };

        let client = self.ensure_connected(api_id, api_hash).await?;
        let token = client
            .request_login_code(&formatted, api_hash.trim())
            .await
            .map_err(|e| map_inv_err(e, &self.flood_wait))?;

        let mut p = self.pending.lock().await;
        p.login_token = Some(token);
        p.password_token = None;
        Ok(())
    }

    /// Verifies the OTP code. Returns `Ok(Ok(user))` on login, or `Ok(Err(hint))` when 2FA password is required.
    pub async fn verify_login_code(&self, code: &str) -> TdResult<Result<TelegramUserInfo, Option<String>>> {
        let trimmed = code.trim();
        if trimmed.len() < 4 || !trimmed.chars().all(|c| c.is_ascii_digit()) {
            return Err(TdError::InvalidInput("Enter the numeric verification code from Telegram.".into()));
        }
        let client = self
            .active_client()
            .await
            .ok_or_else(|| TdError::AuthRequired("Request a verification code first.".into()))?;
        let token = {
            let mut p = self.pending.lock().await;
            p.login_token
                .take()
                .ok_or_else(|| TdError::AuthRequired("No pending code request. Send a new code first.".into()))?
        };

        match client.sign_in(&token, trimmed).await {
            Ok(user) => Ok(Ok(user_to_info(&user))),
            Err(SignInError::PasswordRequired(pw_tok)) => {
                let hint = pw_tok.hint().map(|s| s.to_string());
                self.pending.lock().await.password_token = Some(pw_tok);
                Ok(Err(hint))
            }
            Err(SignInError::InvalidCode) => {
                // Keep token so user can re-type the code cleanly without requesting again!
                self.pending.lock().await.login_token = Some(token);
                Err(TdError::InvalidInput("Invalid or expired verification code. Please check and try again.".into()))
            }
            Err(SignInError::SignUpRequired) => Err(TdError::AuthRequired(
                "This phone number is not registered on Telegram yet. Sign up in the official Telegram app first.".into(),
            )),
            Err(SignInError::InvalidPassword(pw_tok)) => {
                self.pending.lock().await.password_token = Some(pw_tok);
                Err(TdError::InvalidInput("Incorrect two-step verification password.".into()))
            }
            Err(SignInError::Other(e)) => {
                self.pending.lock().await.login_token = Some(token);
                Err(map_inv_err(e, &self.flood_wait))
            }
        }
    }

    /// Completes 2FA cloud password verification.
    pub async fn verify_2fa_password(&self, password: &str) -> TdResult<TelegramUserInfo> {
        let client = self
            .active_client()
            .await
            .ok_or_else(|| TdError::AuthRequired("Connection lost. Please sign in again.".into()))?;
        let pw_token = {
            let mut p = self.pending.lock().await;
            p.password_token
                .take()
                .ok_or_else(|| TdError::AuthRequired("No pending 2FA check. Start login again.".into()))?
        };

        match client.check_password(pw_token, password.as_bytes()).await {
            Ok(user) => Ok(user_to_info(&user)),
            Err(SignInError::InvalidPassword(retry_tok)) => {
                self.pending.lock().await.password_token = Some(retry_tok);
                Err(TdError::InvalidInput("Incorrect 2FA password. Please try again.".into()))
            }
            Err(SignInError::Other(e)) => Err(map_inv_err(e, &self.flood_wait)),
            Err(other) => Err(TdError::AuthRequired(other.to_string())),
        }
    }

    /// Exports or polls a real Telegram QR login token (`auth.exportLoginToken`).
    pub async fn poll_qr_login(&self, api_id: i32, api_hash: &str) -> TdResult<QrPollOutcome> {
        let client = self.ensure_connected(api_id, api_hash).await?;
        let req = tl::functions::auth::ExportLoginToken {
            api_id,
            api_hash: api_hash.trim().to_string(),
            except_ids: Vec::new(),
        };

        let resp = client
            .invoke(&req)
            .await
            .map_err(|e| map_inv_err(e, &self.flood_wait))?;

        match resp {
            tl::enums::auth::LoginToken::Token(tok) => {
                let encoded = URL_SAFE_NO_PAD.encode(&tok.token);
                Ok(QrPollOutcome::Pending {
                    url: format!("tg://login?token={encoded}"),
                    expires_unix: tok.expires,
                })
            }
            tl::enums::auth::LoginToken::MigrateTo(mig) => {
                // Switch home DC and import token there!
                let session = self
                    .conn
                    .lock()
                    .await
                    .as_ref()
                    .map(|c| Arc::clone(&c.session));
                if let Some(sess) = session {
                    let _ = sess.set_home_dc_id(mig.dc_id).await;
                }
                let imported = client
                    .invoke_in_dc(
                        mig.dc_id,
                        &tl::functions::auth::ImportLoginToken { token: mig.token },
                    )
                    .await
                    .map_err(|e| map_inv_err(e, &self.flood_wait))?;
                match imported {
                    tl::enums::auth::LoginToken::Success(s) => {
                        if let tl::enums::auth::Authorization::Authorization(auth) = s.authorization {
                            let me = client
                                .get_me()
                                .await
                                .map_err(|e| map_inv_err(e, &self.flood_wait))?;
                            let _ = auth;
                            return Ok(QrPollOutcome::SignedIn(user_to_info(&me)));
                        }
                        Err(TdError::AuthRequired("Telegram requested sign-up in the official app.".into()))
                    }
                    tl::enums::auth::LoginToken::Token(tok) => {
                        let encoded = URL_SAFE_NO_PAD.encode(&tok.token);
                        Ok(QrPollOutcome::Pending {
                            url: format!("tg://login?token={encoded}"),
                            expires_unix: tok.expires,
                        })
                    }
                    tl::enums::auth::LoginToken::MigrateTo(_) => {
                        Err(TdError::Storage("Unexpected repeated DC migration during QR login.".into()))
                    }
                }
            }
            tl::enums::auth::LoginToken::Success(s) => {
                if let tl::enums::auth::Authorization::Authorization(_auth) = s.authorization {
                    let me = client
                        .get_me()
                        .await
                        .map_err(|e| map_inv_err(e, &self.flood_wait))?;
                    return Ok(QrPollOutcome::SignedIn(user_to_info(&me)));
                }
                Err(TdError::AuthRequired("Telegram requested sign-up in the official app.".into()))
            }
        }
    }

    pub async fn sign_out(&self) -> TdResult<()> {
        let mut guard = self.conn.lock().await;
        if let Some(conn) = guard.take() {
            let _ = conn.client.sign_out().await;
            conn.session.clear_memory();
        } else if self.session_path.exists() {
            let _ = std::fs::remove_file(&self.session_path);
        }
        let mut p = self.pending.lock().await;
        p.login_token = None;
        p.password_token = None;
        Ok(())
    }
}

fn user_to_info(u: &grammers_client::peer::User) -> TelegramUserInfo {
    let first = u.first_name().unwrap_or("");
    let last = u.last_name().unwrap_or("");
    let full = format!("{first} {last}").trim().to_string();
    TelegramUserInfo {
        name: if full.is_empty() {
            u.username().map(|s| format!("@{s}")).unwrap_or_else(|| "Telegram User".into())
        } else {
            full
        },
        phone: u.phone().map(|p| format!("+{p}")),
        user_id: u.id().bare_id_unchecked(),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Real StorageBackend over Telegram MTProto
// ─────────────────────────────────────────────────────────────────────────────

pub struct TelegramStorage {
    manager: Arc<TelegramManager>,
}

impl TelegramStorage {
    pub fn new(manager: Arc<TelegramManager>) -> Self {
        Self { manager }
    }

    async fn client(&self) -> TdResult<Client> {
        self.manager
            .active_client()
            .await
            .ok_or_else(|| TdError::AuthRequired("Sign in with your Telegram account first.".into()))
    }
}

#[async_trait]
impl StorageBackend for TelegramStorage {
    fn backend_name(&self) -> &'static str {
        "Telegram MTProto"
    }

    async fn upload_part(
        &self,
        chat: Option<&ChatRef>,
        file_name: &str,
        data: Bytes,
    ) -> TdResult<UploadPartResult> {
        let client = self.client().await?;
        let peer = chat_ref_to_peer_ref(chat)?;
        let size = data.len();
        let mut cursor = Cursor::new(data.to_vec());
        let uploaded = client
            .upload_stream(&mut cursor, size, file_name.to_string())
            .await
            .map_err(|e| TdError::Storage(format!("Upload failed: {e}")))?;

        let msg = client
            .send_message(peer, InputMessage::new().document(uploaded))
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;

        Ok(UploadPartResult {
            msg_id: msg.id(),
            size: size as u64,
            chat: chat.cloned(),
        })
    }

    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes> {
        let client = self.client().await?;
        let peer = chat_ref_to_peer_ref(part.chat.as_ref())?;
        let msgs = client
            .get_messages_by_id(peer, &[part.msg_id])
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;
        let msg = msgs
            .into_iter()
            .flatten()
            .next()
            .ok_or_else(|| TdError::NotFound(format!("Telegram message #{} missing", part.msg_id)))?;
        let media = msg
            .media()
            .ok_or_else(|| TdError::NotFound(format!("Message #{} has no media", part.msg_id)))?;

        let mut iter = client.iter_download(&media);
        let mut buf = Vec::new();
        while let Some(chunk) = iter
            .next()
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?
        {
            buf.extend_from_slice(&chunk);
            if end != u64::MAX && (buf.len() as u64) >= end {
                break;
            }
        }
        let s = (start as usize).min(buf.len());
        let e = if end == u64::MAX {
            buf.len()
        } else {
            (end as usize).min(buf.len())
        };
        Ok(Bytes::copy_from_slice(&buf[s..e]))
    }

    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()> {
        let client = self.client().await?;
        let mut by_chat: HashMap<String, (PeerRef, Vec<i32>)> = HashMap::new();
        for p in parts {
            if !p.owned {
                continue;
            }
            let key = p
                .chat
                .as_ref()
                .map(|c| c.key())
                .unwrap_or_else(|| "self".into());
            let peer = chat_ref_to_peer_ref(p.chat.as_ref())?;
            by_chat
                .entry(key)
                .or_insert_with(|| (peer, Vec::new()))
                .1
                .push(p.msg_id);
        }
        for (_, (peer, ids)) in by_chat {
            client
                .delete_messages(peer, &ids)
                .await
                .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;
        }
        Ok(())
    }

    async fn create_channel(&self, title: &str) -> TdResult<ChatRef> {
        let client = self.client().await?;
        let res = client
            .invoke(&tl::functions::channels::CreateChannel {
                broadcast: true,
                megagroup: false,
                for_import: false,
                forum: false,
                title: title.to_string(),
                about: "TelegramDrive private folder storage".to_string(),
                geo_point: None,
                address: None,
                ttl_period: None,
            })
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;

        let chats = match res {
            tl::enums::Updates::Updates(u) => u.chats,
            tl::enums::Updates::Combined(u) => u.chats,
            _ => Vec::new(),
        };
        for chat in chats {
            if let tl::enums::Chat::Channel(ch) = chat {
                return Ok(ChatRef::channel(
                    ch.id.to_string(),
                    Some(ch.title),
                    ch.access_hash,
                ));
            }
        }
        Err(TdError::Storage("Telegram did not return the created channel.".into()))
    }

    async fn rename_channel(&self, chat: &ChatRef, new_title: &str) -> TdResult<()> {
        let client = self.client().await?;
        let peer = chat_ref_to_peer_ref(Some(chat))?;
        client
            .invoke(&tl::functions::channels::EditTitle {
                channel: peer.into(),
                title: new_title.to_string(),
            })
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;
        Ok(())
    }

    async fn forward_messages(
        &self,
        from: Option<&ChatRef>,
        msg_ids: &[i32],
        to: &ChatRef,
    ) -> TdResult<Vec<i32>> {
        let client = self.client().await?;
        let src = chat_ref_to_peer_ref(from)?;
        let dst = chat_ref_to_peer_ref(Some(to))?;
        let forwarded = client
            .forward_messages(dst, msg_ids, src)
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;
        Ok(forwarded.into_iter().filter_map(|m| m.map(|x| x.id())).collect())
    }

    async fn list_dialogs(&self) -> TdResult<Vec<DialogSummary>> {
        let client = self.client().await?;
        let mut iter = client.iter_dialogs();
        let mut out = Vec::new();
        while let Some(d) = iter
            .next()
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?
        {
            let peer = d.peer();
            let chat_ref = match peer {
                grammers_client::peer::Peer::User(u) => {
                    if u.is_self() {
                        ChatRef {
                            chat_type: ChatType::SelfChat,
                            id: "self".into(),
                            access_hash: None,
                            title: Some("Saved Messages".into()),
                        }
                    } else {
                        continue;
                    }
                }
                grammers_client::peer::Peer::Channel(ch) => ChatRef::channel(
                    ch.id().bare_id_unchecked().to_string(),
                    Some(ch.title().to_string()),
                    ch.raw.access_hash,
                ),
                grammers_client::peer::Peer::Group(g) => ChatRef {
                    chat_type: ChatType::Chat,
                    id: g.id().bare_id_unchecked().to_string(),
                    access_hash: None,
                    title: g.title().map(|s| s.to_string()),
                },
                _ => continue,
            };
            out.push(DialogSummary {
                title: chat_ref.title.clone().unwrap_or_else(|| "Chat".into()),
                chat: chat_ref,
                media_count_hint: 0,
                last_message_at: now_ms(),
            });
            if out.len() >= 100 {
                break;
            }
        }
        Ok(out)
    }

    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>> {
        let client = self.client().await?;
        let peer = chat_ref_to_peer_ref(Some(chat))?;
        let mut iter = client.iter_messages(peer);
        let mut out = Vec::new();
        while let Some(msg) = iter
            .next()
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?
        {
            if min_msg_id > 0 && msg.id() <= min_msg_id {
                break;
            }
            let Some(media) = msg.media() else { continue };
            match media {
                grammers_client::media::Media::Document(doc) => {
                    out.push(RemoteMediaItem {
                        msg_id: msg.id(),
                        file_name: doc
                            .name()
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("file_{}", msg.id())),
                        size: doc.size().unwrap_or(0) as u64,
                        mime: doc.mime_type().map(|s| s.to_string()),
                        date_ms: msg.date().as_millisecond(),
                    });
                }
                grammers_client::media::Media::Photo(_) => {
                    out.push(RemoteMediaItem {
                        msg_id: msg.id(),
                        file_name: format!("photo_{}.jpg", msg.id()),
                        size: 0,
                        mime: Some("image/jpeg".into()),
                        date_ms: msg.date().as_millisecond(),
                    });
                }
                _ => {}
            }
            if out.len() >= 500 {
                break;
            }
        }
        Ok(out)
    }

    async fn ping_ms(&self) -> TdResult<u64> {
        let client = self.client().await?;
        let t0 = Instant::now();
        client
            .invoke(&tl::functions::Ping { ping_id: 1 })
            .await
            .map_err(|e| map_inv_err(e, &self.manager.flood_wait))?;
        Ok(t0.elapsed().as_millis() as u64)
    }

    fn flood_wait(&self) -> FloodWaitState {
        self.manager.flood_wait.lock().unwrap().clone()
    }
}
