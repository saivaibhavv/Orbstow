//! [`StorageBackend`] on top of the signed-in accounts.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use bytes::Bytes;
use grammers_tl_types as tl;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::account::{AccountClient, Fail};
use super::transfer::{FileKey, RemoteFile, Source};
use crate::captions::has_upload_id;
use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, ChatType, FilePart};
use crate::storage::{ChannelProbe, DialogSummary, FloodWaitState, RemoteMediaItem, StorageBackend, UploadRequest};

/// Telegram's limit for folder names.
const FOLDER_TITLE_CHARS: usize = 12;
/// Chats per folder without Telegram Premium.
const FOLDER_CHATS: usize = 100;

fn input_peer(chat: &ChatRef) -> TdResult<tl::enums::InputPeer> {
    let id = || {
        chat.id
            .parse::<i64>()
            .map_err(|_| TdError::InvalidInput(format!("Invalid chat id: {}", chat.id)))
    };
    Ok(match chat.chat_type {
        ChatType::SelfChat => tl::enums::InputPeer::PeerSelf,
        ChatType::Channel => tl::types::InputPeerChannel {
            channel_id: id()?,
            access_hash: chat.access_hash.unwrap_or(0),
        }
        .into(),
        ChatType::Chat => tl::types::InputPeerChat { chat_id: id()? }.into(),
        ChatType::User => tl::types::InputPeerUser {
            user_id: id()?,
            access_hash: chat.access_hash.unwrap_or(0),
        }
        .into(),
    })
}

fn input_channel(peer: &tl::enums::InputPeer) -> Option<tl::enums::InputChannel> {
    match peer {
        tl::enums::InputPeer::Channel(c) => Some(
            tl::types::InputChannel {
                channel_id: c.channel_id,
                access_hash: c.access_hash,
            }
            .into(),
        ),
        _ => None,
    }
}

fn peer_key(p: &tl::enums::Peer) -> (u8, i64) {
    match p {
        tl::enums::Peer::User(u) => (0, u.user_id),
        tl::enums::Peer::Chat(c) => (1, c.chat_id),
        tl::enums::Peer::Channel(c) => (2, c.channel_id),
    }
}

pub(super) fn channel_of(chat: &ChatRef) -> TdResult<tl::enums::InputChannel> {
    input_channel(&input_peer(chat)?).ok_or_else(|| TdError::InvalidInput("Not a channel".into()))
}

fn messages_of(m: tl::enums::messages::Messages) -> Vec<tl::enums::Message> {
    use tl::enums::messages::Messages::*;
    match m {
        Messages(m) => m.messages,
        Slice(m) => m.messages,
        ChannelMessages(m) => m.messages,
        NotModified(_) => Vec::new(),
    }
}

struct Media {
    file: RemoteFile,
    name: Option<String>,
    mime: Option<String>,
}

fn media_of(m: &tl::types::Message) -> Option<Media> {
    match m.media.as_ref()? {
        tl::enums::MessageMedia::Document(d) => {
            let tl::enums::Document::Document(d) = d.document.as_ref()? else {
                return None;
            };
            Some(Media {
                name: d.attributes.iter().find_map(|a| match a {
                    tl::enums::DocumentAttribute::Filename(f) => Some(f.file_name.clone()),
                    _ => None,
                }),
                mime: Some(d.mime_type.clone()),
                file: RemoteFile {
                    dc: d.dc_id,
                    size: d.size as u64,
                    location: tl::types::InputDocumentFileLocation {
                        id: d.id,
                        access_hash: d.access_hash,
                        file_reference: d.file_reference.clone(),
                        thumb_size: String::new(),
                    }
                    .into(),
                },
            })
        }
        tl::enums::MessageMedia::Photo(p) => {
            let tl::enums::Photo::Photo(p) = p.photo.as_ref()? else {
                return None;
            };
            let (size, kind) = p
                .sizes
                .iter()
                .filter_map(|s| match s {
                    tl::enums::PhotoSize::Size(s) => Some((s.size, s.r#type.clone())),
                    tl::enums::PhotoSize::Progressive(s) => Some((*s.sizes.iter().max()?, s.r#type.clone())),
                    _ => None,
                })
                .max_by_key(|s| s.0)?;
            Some(Media {
                name: None,
                mime: Some("image/jpeg".into()),
                file: RemoteFile {
                    dc: p.dc_id,
                    size: size as u64,
                    location: tl::types::InputPhotoFileLocation {
                        id: p.id,
                        access_hash: p.access_hash,
                        file_reference: p.file_reference.clone(),
                        thumb_size: kind,
                    }
                    .into(),
                },
            })
        }
        _ => None,
    }
}

fn updates_of(u: tl::enums::Updates) -> (Vec<tl::enums::Update>, Vec<tl::enums::Chat>) {
    match u {
        tl::enums::Updates::Updates(u) => (u.updates, u.chats),
        tl::enums::Updates::Combined(u) => (u.updates, u.chats),
        tl::enums::Updates::UpdateShort(u) => (vec![u.update], Vec::new()),
        _ => Default::default(),
    }
}

/// New message ids by the random ids they were sent with.
fn sent_ids(u: tl::enums::Updates) -> HashMap<i64, i32> {
    updates_of(u)
        .0
        .into_iter()
        .filter_map(|u| match u {
            tl::enums::Update::MessageId(m) => Some((m.random_id, m.id)),
            _ => None,
        })
        .collect()
}

/// The same input always gives the same id, so Telegram itself refuses a second copy.
fn random_id(parts: &[&str]) -> i64 {
    let hash = Sha256::digest(parts.join("\0").as_bytes());
    i64::from_le_bytes(hash[..8].try_into().expect("a hash has 32 bytes"))
}

fn chat_ref(c: &tl::enums::Chat) -> Option<(ChatRef, bool)> {
    match c {
        tl::enums::Chat::Channel(c) if !c.left => Some((
            ChatRef::channel(c.id.to_string(), Some(c.title.clone()), c.access_hash),
            c.creator,
        )),
        tl::enums::Chat::Chat(c) if !c.left && !c.deactivated => Some((
            ChatRef {
                chat_type: ChatType::Chat,
                id: c.id.to_string(),
                access_hash: None,
                title: Some(c.title.clone()),
                account: None,
            },
            c.creator,
        )),
        _ => None,
    }
}

impl AccountClient {
    async fn get_messages(&self, peer: &tl::enums::InputPeer, ids: &[i32]) -> Result<Vec<tl::enums::Message>, Fail> {
        let id = ids
            .iter()
            .map(|id| tl::types::InputMessageId { id: *id }.into())
            .collect();
        let r = match input_channel(peer) {
            Some(channel) => self.call(&tl::functions::channels::GetMessages { channel, id }).await?,
            None => self.call(&tl::functions::messages::GetMessages { id }).await?,
        };
        Ok(messages_of(r))
    }

    pub(super) async fn locate(&self, peer: &tl::enums::InputPeer, msg_id: i32) -> TdResult<Arc<RemoteFile>> {
        let found = self
            .get_messages(peer, &[msg_id])
            .await?
            .into_iter()
            .find_map(|m| match m {
                tl::enums::Message::Message(m) if m.id == msg_id => media_of(&m),
                _ => None,
            });
        found
            .map(|m| Arc::new(m.file))
            .ok_or_else(|| TdError::NotFound("This file was deleted on Telegram".into()))
    }

    pub(super) async fn history(
        &self,
        peer: &tl::enums::InputPeer,
        before: i32,
        min_id: i32,
    ) -> Result<Vec<tl::enums::Message>, Fail> {
        let req = tl::functions::messages::GetHistory {
            peer: peer.clone(),
            offset_id: before,
            offset_date: 0,
            add_offset: 0,
            limit: 100,
            max_id: 0,
            min_id,
            hash: 0,
        };
        Ok(messages_of(self.call(&req).await?))
    }

    async fn send_document(
        &self,
        peer: tl::enums::InputPeer,
        file: tl::enums::InputFile,
        name: &str,
        caption: &str,
        random_id: i64,
    ) -> Result<Option<i32>, Fail> {
        let media = tl::types::InputMediaUploadedDocument {
            nosound_video: false,
            force_file: true,
            spoiler: false,
            file,
            thumb: None,
            mime_type: mime_guess::from_path(name).first_or_octet_stream().to_string(),
            attributes: vec![tl::types::DocumentAttributeFilename { file_name: name.into() }.into()],
            stickers: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        };
        let req = tl::functions::messages::SendMedia {
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer,
            reply_to: None,
            media: media.into(),
            message: caption.into(),
            random_id,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        Ok(sent_ids(self.call(&req).await?).get(&random_id).copied())
    }

    async fn find_upload(&self, peer: &tl::enums::InputPeer, upload_id: &str) -> Result<Option<i32>, Fail> {
        let mut before = 0;
        for _ in 0..3 {
            let page = self.history(peer, before, 0).await?;
            let Some(last) = page.last() else { break };
            before = last.id();
            let hit = page.iter().find_map(|m| match m {
                tl::enums::Message::Message(m) if has_upload_id(&m.message, upload_id) => Some(m.id),
                _ => None,
            });
            if hit.is_some() {
                return Ok(hit);
            }
        }
        Ok(None)
    }

    async fn dialogs(&self) -> Result<Vec<(DialogSummary, bool)>, Fail> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // 0 is the main list, 1 the archive.
        for folder in [0, 1] {
            let (mut offset_date, mut offset_id) = (0, 0);
            let mut offset_peer = tl::enums::InputPeer::Empty;
            loop {
                let req = tl::functions::messages::GetDialogs {
                    exclude_pinned: false,
                    folder_id: Some(folder),
                    offset_date,
                    offset_id,
                    offset_peer: offset_peer.clone(),
                    limit: 100,
                    hash: 0,
                };
                use tl::enums::messages::Dialogs;
                let (dialogs, messages, chats, users, more) = match self.call(&req).await? {
                    Dialogs::Dialogs(d) => (d.dialogs, d.messages, d.chats, d.users, false),
                    Dialogs::Slice(d) => (d.dialogs, d.messages, d.chats, d.users, true),
                    Dialogs::NotModified(_) => break,
                };
                let dates: HashMap<((u8, i64), i32), i32> = messages
                    .iter()
                    .filter_map(|m| match m {
                        tl::enums::Message::Message(m) => Some(((peer_key(&m.peer_id), m.id), m.date)),
                        tl::enums::Message::Service(m) => Some(((peer_key(&m.peer_id), m.id), m.date)),
                        tl::enums::Message::Empty(_) => None,
                    })
                    .collect();
                let count = dialogs.len();
                let mut last = None;
                for d in dialogs {
                    let tl::enums::Dialog::Dialog(d) = d else { continue };
                    let date = dates.get(&(peer_key(&d.peer), d.top_message)).copied().unwrap_or(0);
                    let (chat, peer) = match &d.peer {
                        tl::enums::Peer::User(u) => {
                            let user = users.iter().find_map(|x| match x {
                                tl::enums::User::User(x) if x.id == u.user_id => Some(x),
                                _ => None,
                            });
                            let peer = tl::types::InputPeerUser {
                                user_id: u.user_id,
                                access_hash: user.and_then(|u| u.access_hash).unwrap_or(0),
                            };
                            let me = user.is_some_and(|u| u.is_self);
                            (me.then(|| (ChatRef::saved_messages(None), true)), peer.into())
                        }
                        tl::enums::Peer::Channel(p) => {
                            let c = chats.iter().find(|c| c.id() == p.channel_id).and_then(chat_ref);
                            let peer = tl::types::InputPeerChannel {
                                channel_id: p.channel_id,
                                access_hash: c.as_ref().and_then(|c| c.0.access_hash).unwrap_or(0),
                            };
                            (c, peer.into())
                        }
                        tl::enums::Peer::Chat(p) => {
                            let c = chats.iter().find(|c| c.id() == p.chat_id).and_then(chat_ref);
                            (c, tl::types::InputPeerChat { chat_id: p.chat_id }.into())
                        }
                    };
                    // Pinned chats come first regardless of their date.
                    if date > 0 && !d.pinned {
                        last = Some((date, d.top_message, peer));
                    }
                    if let Some((chat, creator)) = chat {
                        if seen.insert(chat.key()) {
                            let title = chat.title.clone().unwrap_or_default();
                            let last_message_at = date as i64 * 1000;
                            out.push((
                                DialogSummary {
                                    chat,
                                    title,
                                    last_message_at,
                                },
                                creator,
                            ));
                        }
                    }
                }
                match last {
                    Some((date, id, peer)) if more && count > 0 && (date, id) != (offset_date, offset_id) => {
                        (offset_date, offset_id, offset_peer) = (date, id, peer);
                    }
                    _ => break,
                }
            }
        }
        Ok(out)
    }

    /// Channels missing from the result need a separate check.
    async fn probe_batch(&self, chats: &[&ChatRef]) -> TdResult<HashMap<String, i32>> {
        let mut peers = Vec::new();
        for c in chats {
            peers.push(tl::types::InputDialogPeer { peer: input_peer(c)? }.into());
        }
        let tl::enums::messages::PeerDialogs::Dialogs(r) =
            self.call(&tl::functions::messages::GetPeerDialogs { peers }).await?;
        let gone: HashSet<i64> = r
            .chats
            .iter()
            .filter(|c| matches!(c, tl::enums::Chat::ChannelForbidden(_)))
            .map(|c| c.id())
            .collect();
        Ok(r.dialogs
            .into_iter()
            .filter_map(|d| match d {
                tl::enums::Dialog::Dialog(d) => match d.peer {
                    tl::enums::Peer::Channel(c) if !gone.contains(&c.channel_id) => {
                        Some((c.channel_id.to_string(), d.pts?))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect())
    }

    async fn probe_one(&self, chat: &ChatRef) -> TdResult<ChannelProbe> {
        let req = tl::functions::channels::GetFullChannel {
            channel: channel_of(chat)?,
        };
        match self.call(&req).await {
            Ok(tl::enums::messages::ChatFull::Full(f)) => match f.full_chat {
                tl::enums::ChatFull::ChannelFull(c) => Ok(ChannelProbe::Present { pts: c.pts }),
                _ => Ok(ChannelProbe::Missing),
            },
            // Only these two say that the channel itself is gone.
            Err(f) if f.is("CHANNEL_INVALID") || f.is("CHANNEL_PRIVATE") => Ok(ChannelProbe::Missing),
            Err(f) => Err(f.into()),
        }
    }
}

/// All signed-in accounts, shared by every drive.
#[derive(Default)]
pub struct AccountPool {
    accounts: RwLock<BTreeMap<String, Arc<AccountClient>>>,
    next: AtomicUsize,
    /// Channel descriptions by (account, channel). Reading them one by one is slow.
    abouts: Mutex<HashMap<(String, String), String>>,
}

impl AccountPool {
    pub fn insert(&self, id: &str, client: Arc<AccountClient>) {
        self.accounts.write().unwrap().insert(id.into(), client);
    }

    pub fn remove(&self, id: &str) -> Option<Arc<AccountClient>> {
        self.accounts.write().unwrap().remove(id)
    }

    pub fn get(&self, id: &str) -> Option<Arc<AccountClient>> {
        self.accounts.read().unwrap().get(id).cloned()
    }

    pub fn all(&self) -> Vec<(String, Arc<AccountClient>)> {
        let g = self.accounts.read().unwrap();
        g.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}

/// One drive's view of the pool.
pub struct DriveStorage {
    pool: Arc<AccountPool>,
    /// The drive's own account; `None` spreads new channels over all accounts.
    account: Option<String>,
}

impl DriveStorage {
    pub fn new(pool: Arc<AccountPool>, account: Option<String>) -> Self {
        Self { pool, account }
    }

    fn pick(&self, account: Option<&str>) -> TdResult<(String, Arc<AccountClient>)> {
        if let Some(id) = account {
            return self
                .pool
                .get(id)
                .map(|c| (id.to_string(), c))
                .ok_or_else(|| TdError::AuthRequired("Sign in to the Telegram account that stores this file".into()));
        }
        if let Some(id) = &self.account {
            return self.pick(Some(id));
        }
        self.pool
            .all()
            .into_iter()
            .next()
            .ok_or_else(|| TdError::AuthRequired("Sign in with your Telegram account first".into()))
    }

    fn for_chat(&self, chat: &ChatRef) -> TdResult<Arc<AccountClient>> {
        self.pick(chat.account.as_deref()).map(|x| x.1)
    }

    /// The account with the least trouble gets the next channel.
    fn for_new_channel(&self) -> TdResult<(String, Arc<AccountClient>)> {
        let mut all = self.pool.all();
        if self.account.is_some() || all.len() < 2 {
            return self.pick(None);
        }
        let turn = self.pool.next.fetch_add(1, Ordering::Relaxed) % all.len();
        all.rotate_left(turn);
        all.into_iter()
            .min_by_key(|(_, c)| (c.is_signed_out(), c.channel_wait(), c.flood_wait().remaining_seconds()))
            .ok_or_else(|| TdError::AuthRequired("Sign in with your Telegram account first".into()))
    }

    fn file_key(account: &str, chat: &ChatRef, msg_id: i32) -> FileKey {
        (format!("{account}/{}", chat.key()).into(), msg_id)
    }

    fn part_chat(part: &FilePart) -> ChatRef {
        part.chat.clone().unwrap_or_else(|| ChatRef::saved_messages(None))
    }
}

#[async_trait]
impl StorageBackend for DriveStorage {
    fn backend_name(&self) -> &'static str {
        "Telegram"
    }

    async fn upload_part(&self, req: UploadRequest<'_>) -> TdResult<i32> {
        let acc = self.for_chat(req.chat)?;
        let peer = input_peer(req.chat)?;
        let source = Source::Part(req.source);
        let file = acc
            .upload_blocks(
                source,
                req.file_id,
                req.start_block,
                req.file_name,
                req.progress,
                req.cancel,
            )
            .await?;
        if req.cancel.is_cancelled() {
            return Err(TdError::Cancelled);
        }
        let rid = random_id(&[req.upload_id, &req.chat.key()]);
        let sent = acc
            .send_document(peer.clone(), file, req.file_name, req.caption, rid)
            .await;
        match sent {
            Ok(Some(id)) => return Ok(id),
            Ok(None) => {}
            // An earlier attempt arrived although its reply did not.
            Err(f) if f.is("RANDOM_ID_DUPLICATE") => {}
            Err(f) if f.is("FILE_PART*") || f.is("FILE_ID_INVALID") || f.is("MEDIA_EMPTY") => {
                return Err(TdError::UploadExpired)
            }
            Err(f) => return Err(f.into()),
        }
        acc.find_upload(&peer, req.upload_id)
            .await?
            .ok_or(TdError::UploadExpired)
    }

    async fn upload_bytes(&self, chat: &ChatRef, name: &str, data: Bytes, caption: &str) -> TdResult<i32> {
        let acc = self.for_chat(chat)?;
        let file_id: i64 = rand::random();
        let file = acc
            .upload_blocks(
                Source::Memory(data),
                file_id,
                0,
                name,
                &|_, _| {},
                &CancellationToken::new(),
            )
            .await?;
        acc.send_document(input_peer(chat)?, file, name, caption, file_id)
            .await?
            .ok_or_else(|| TdError::Storage("Telegram did not confirm the message".into()))
    }

    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes> {
        let chat = Self::part_chat(part);
        let (id, acc) = self.pick(chat.account.as_deref())?;
        acc.read_range(
            &input_peer(&chat)?,
            &Self::file_key(&id, &chat, part.msg_id),
            start,
            end,
        )
        .await
    }

    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()> {
        let mut by_chat: HashMap<(Option<String>, String), (ChatRef, Vec<i32>)> = HashMap::new();
        for p in parts.iter().filter(|p| p.owned) {
            let chat = Self::part_chat(p);
            by_chat
                .entry((chat.account.clone(), chat.key()))
                .or_insert_with(|| (chat, Vec::new()))
                .1
                .push(p.msg_id);
        }
        for (chat, ids) in by_chat.into_values() {
            let acc = self.for_chat(&chat)?;
            for id in ids.chunks(100).map(<[i32]>::to_vec) {
                let r = match channel_of(&chat) {
                    Ok(channel) => acc.call(&tl::functions::channels::DeleteMessages { channel, id }).await,
                    Err(_) => {
                        acc.call(&tl::functions::messages::DeleteMessages { revoke: true, id })
                            .await
                    }
                };
                match r.map_err(TdError::from) {
                    // Without its channel the message is gone too.
                    Ok(_) | Err(TdError::ChannelMissing(_)) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    async fn create_channel(&self, title: &str, about: &str, account: Option<&str>) -> TdResult<ChatRef> {
        let (id, acc) = match account {
            Some(_) => self.pick(account)?,
            None => self.for_new_channel()?,
        };
        let req = tl::functions::channels::CreateChannel {
            broadcast: true,
            megagroup: false,
            for_import: false,
            forum: false,
            title: title.chars().take(128).collect(),
            about: about.chars().take(255).collect(),
            geo_point: None,
            address: None,
            ttl_period: None,
        };
        let (_, chats) = updates_of(acc.call_once(&req).await?);
        let (mut chat, _) = chats
            .iter()
            .find_map(chat_ref)
            .ok_or_else(|| TdError::Storage("Telegram did not return the new channel".into()))?;
        chat.account = Some(id);
        Ok(chat)
    }

    async fn rename_channel(&self, chat: &ChatRef, title: &str) -> TdResult<()> {
        let req = tl::functions::channels::EditTitle {
            channel: channel_of(chat)?,
            title: title.chars().take(128).collect(),
        };
        match self.for_chat(chat)?.call(&req).await {
            Err(f) if !f.is("CHAT_NOT_MODIFIED") => Err(f.into()),
            _ => Ok(()),
        }
    }

    async fn sync_drive_folder(
        &self,
        account: Option<&str>,
        folder_id: Option<i32>,
        title: &str,
        channels: &[ChatRef],
    ) -> TdResult<Option<i32>> {
        let (_, acc) = self.pick(account)?;
        let title: String = title.trim().chars().take(FOLDER_TITLE_CHARS).collect();
        let tl::enums::messages::DialogFilters::Filters(existing) =
            acc.call(&tl::functions::messages::GetDialogFilters {}).await?;
        let filters: Vec<_> = existing
            .filters
            .into_iter()
            .filter_map(|f| match f {
                tl::enums::DialogFilter::Filter(f) => Some((f.id, f.title, f.include_peers)),
                tl::enums::DialogFilter::Chatlist(f) => Some((f.id, f.title, Vec::new())),
                _ => None,
            })
            .collect();
        let text = |t: &tl::enums::TextWithEntities| {
            let tl::enums::TextWithEntities::Entities(t) = t;
            t.text.clone()
        };
        let ours: HashSet<i64> = channels.iter().filter_map(|c| c.id.parse().ok()).collect();
        let is_ours =
            |p: &tl::enums::InputPeer| matches!(p, tl::enums::InputPeer::Channel(c) if ours.contains(&c.channel_id));
        // Folder ids get reused, so an id alone does not prove that a folder is this drive's. The
        // user's own folders must never be changed.
        let mine = filters.iter().find(|(id, t, peers)| {
            Some(*id) == folder_id && (peers.iter().any(is_ours) || (channels.is_empty() && text(t) == title))
        });
        let mine = mine.or_else(|| filters.iter().find(|(_, _, p)| !p.is_empty() && p.iter().all(is_ours)));

        if channels.is_empty() {
            if let Some((id, ..)) = mine {
                let req = tl::functions::messages::UpdateDialogFilter { id: *id, filter: None };
                acc.call(&req).await?;
            }
            return Ok(None);
        }
        let include_peers = channels
            .iter()
            .take(FOLDER_CHATS)
            .map(input_peer)
            .collect::<TdResult<Vec<_>>>()?;
        if let Some((id, t, peers)) = mine {
            if text(t) == title && *peers == include_peers {
                return Ok(Some(*id));
            }
        }
        let id = match mine {
            Some((id, ..)) => *id,
            None => match (2..=255).find(|i| !filters.iter().any(|f| f.0 == *i)) {
                Some(id) => id,
                None => return Ok(None),
            },
        };
        let filter = tl::types::DialogFilter {
            contacts: false,
            non_contacts: false,
            groups: false,
            broadcasts: false,
            bots: false,
            exclude_muted: false,
            exclude_read: false,
            exclude_archived: false,
            title_noanimate: false,
            id,
            title: tl::types::TextWithEntities {
                text: if title.is_empty() { "Drive".into() } else { title },
                entities: Vec::new(),
            }
            .into(),
            emoticon: Some("📁".into()),
            color: None,
            pinned_peers: Vec::new(),
            include_peers,
            exclude_peers: Vec::new(),
        };
        let req = tl::functions::messages::UpdateDialogFilter {
            id,
            filter: Some(filter.into()),
        };
        match acc.call(&req).await {
            Ok(_) => Ok(Some(id)),
            // Free accounts may have ten folders. The drive works without one.
            Err(Fail::Rpc(e)) if e.code == 400 => {
                tracing::warn!("Telegram folder not created: {}", e.name);
                Ok(None)
            }
            Err(f) => Err(f.into()),
        }
    }

    async fn forward_messages(&self, from: &ChatRef, ids: &[i32], to: &ChatRef) -> TdResult<Vec<Option<i32>>> {
        let rids: Vec<i64> = ids
            .iter()
            .map(|id| {
                random_id(&[
                    "forward",
                    &from.key(),
                    &id.to_string(),
                    &to.key(),
                    &uuid::Uuid::new_v4().to_string(),
                ])
            })
            .collect();
        let req = tl::functions::messages::ForwardMessages {
            silent: true,
            background: false,
            with_my_score: false,
            drop_author: true,
            drop_media_captions: false,
            noforwards: false,
            allow_paid_floodskip: false,
            from_ephemeral: false,
            from_peer: input_peer(from)?,
            id: ids.to_vec(),
            random_id: rids.clone(),
            to_peer: input_peer(to)?,
            top_msg_id: None,
            reply_to: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            video_timestamp: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        let sent = match self.for_chat(from)?.call(&req).await {
            Ok(u) => sent_ids(u),
            // None of the messages exists any more.
            Err(f) if f.is("MESSAGE_ID_INVALID") || f.is("MESSAGE_IDS_EMPTY") => HashMap::new(),
            Err(f) => return Err(f.into()),
        };
        Ok(rids.iter().map(|r| sent.get(r).copied()).collect())
    }

    async fn list_dialogs(&self, account: Option<&str>) -> TdResult<Vec<DialogSummary>> {
        let (id, acc) = self.pick(account)?;
        let mut out: Vec<DialogSummary> = acc.dialogs().await?.into_iter().map(|d| d.0).collect();
        if !out.iter().any(|d| d.chat.chat_type == ChatType::SelfChat) {
            out.insert(
                0,
                DialogSummary {
                    chat: ChatRef::saved_messages(None),
                    title: "Saved Messages".into(),
                    last_message_at: 0,
                },
            );
        }
        out.iter_mut().for_each(|d| d.chat.account = Some(id.clone()));
        Ok(out)
    }

    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>> {
        let acc = self.for_chat(chat)?;
        let peer = input_peer(chat)?;
        let (mut out, mut before) = (Vec::new(), 0);
        loop {
            let page = acc.history(&peer, before, min_msg_id).await?;
            let Some(last) = page.last() else { break };
            before = last.id();
            for m in &page {
                let tl::enums::Message::Message(m) = m else { continue };
                let Some(media) = media_of(m) else { continue };
                let ext = if media.mime.as_deref() == Some("image/jpeg") {
                    ".jpg"
                } else {
                    ""
                };
                let kind = if ext.is_empty() { "file" } else { "photo" };
                out.push(RemoteMediaItem {
                    msg_id: m.id,
                    file_name: media.name.unwrap_or_else(|| format!("{kind}_{}{ext}", m.id)),
                    size: media.file.size,
                    mime: media.mime,
                    date_ms: m.date as i64 * 1000,
                    caption: m.message.clone(),
                });
            }
            if before <= 1 {
                break;
            }
        }
        out.reverse();
        Ok(out)
    }

    async fn probe_channels(&self, chats: &[ChatRef]) -> TdResult<Vec<ChannelProbe>> {
        let mut by_account: BTreeMap<Option<&str>, Vec<&ChatRef>> = BTreeMap::new();
        for c in chats {
            by_account.entry(c.account.as_deref()).or_default().push(c);
        }
        let mut found = HashMap::new();
        for (account, list) in by_account {
            let (_, acc) = self.pick(account)?;
            for batch in list.chunks(100) {
                // One deleted channel makes Telegram refuse the whole batch.
                let known = match acc.probe_batch(batch).await {
                    Ok(k) => k,
                    Err(TdError::ChannelMissing(_)) | Err(TdError::Storage(_)) => HashMap::new(),
                    Err(e) => return Err(e),
                };
                for c in batch {
                    let probe = match known.get(&c.id) {
                        Some(pts) => ChannelProbe::Present { pts: *pts },
                        None => acc.probe_one(c).await?,
                    };
                    found.insert(c.key(), probe);
                }
            }
        }
        Ok(chats.iter().map(|c| found[&c.key()]).collect())
    }

    async fn message_captions(&self, chat: &ChatRef, ids: &[i32]) -> TdResult<HashMap<i32, String>> {
        let found = self.for_chat(chat)?.get_messages(&input_peer(chat)?, ids).await?;
        Ok(found
            .into_iter()
            .filter_map(|m| match m {
                tl::enums::Message::Message(m) => Some((m.id, m.message)),
                _ => None,
            })
            .collect())
    }

    async fn edit_caption(&self, chat: &ChatRef, id: i32, caption: &str) -> TdResult<()> {
        let req = tl::functions::messages::EditMessage {
            no_webpage: true,
            invert_media: false,
            peer: input_peer(chat)?,
            id,
            message: Some(caption.into()),
            media: None,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
            rich_message: None,
        };
        match self.for_chat(chat)?.call(&req).await {
            Ok(_) => Ok(()),
            Err(f) if f.is("MESSAGE_NOT_MODIFIED") => Ok(()),
            Err(f) => Err(f.into()),
        }
    }

    async fn discover_tagged_channels(&self) -> TdResult<Vec<(ChatRef, String)>> {
        let mut out = Vec::new();
        for (id, acc) in self.pool.all() {
            for (d, creator) in acc.dialogs().await? {
                if !creator || !d.chat.is_channel() {
                    continue;
                }
                let key = (id.clone(), d.chat.id.clone());
                let known = self.pool.abouts.lock().unwrap().get(&key).cloned();
                let about = match known {
                    Some(a) => a,
                    None => {
                        let channel = channel_of(&d.chat)?;
                        match acc.call(&tl::functions::channels::GetFullChannel { channel }).await {
                            Ok(tl::enums::messages::ChatFull::Full(f)) => {
                                let about = match f.full_chat {
                                    tl::enums::ChatFull::ChannelFull(c) => c.about,
                                    _ => String::new(),
                                };
                                self.pool.abouts.lock().unwrap().insert(key, about.clone());
                                about
                            }
                            // A problem of Telegram's must not look like a channel that is gone.
                            Err(Fail::Rpc(e)) if e.code < 500 => continue,
                            Err(f) => return Err(f.into()),
                        }
                    }
                };
                if about.contains("#td-") {
                    let mut chat = d.chat;
                    chat.account = Some(id.clone());
                    out.push((chat, about));
                }
            }
        }
        Ok(out)
    }

    async fn ping_ms(&self) -> TdResult<u64> {
        self.pick(None)?.1.ping_ms().await
    }

    async fn server_time_ms(&self) -> TdResult<i64> {
        self.pick(None)?.1.server_time_ms().await
    }

    async fn forget_cached(&self, part: &FilePart) {
        let chat = Self::part_chat(part);
        if let Ok((id, acc)) = self.pick(chat.account.as_deref()) {
            acc.forget_chunks(&Self::file_key(&id, &chat, part.msg_id), part.size)
                .await;
        }
    }

    fn flood_wait(&self) -> FloodWaitState {
        let accounts = match &self.account {
            Some(id) => self.pool.get(id).into_iter().collect(),
            None => self.pool.all().into_iter().map(|a| a.1).collect::<Vec<_>>(),
        };
        accounts
            .iter()
            .map(|a| a.flood_wait())
            .max_by_key(|f| f.active_until_ms)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_reuse_the_random_id_but_other_uploads_do_not() {
        assert_eq!(random_id(&["a-1", "c5"]), random_id(&["a-1", "c5"]));
        assert_ne!(random_id(&["a-1", "c5"]), random_id(&["a-1", "c6"]));
        assert_ne!(random_id(&["a", "bc"]), random_id(&["ab", "c"]));
    }

    #[tokio::test]
    async fn files_of_a_removed_account_ask_for_that_account() {
        let s = DriveStorage::new(Default::default(), None);
        let mut chat = ChatRef::channel("5", None, Some(1));
        chat.account = Some("tg-1".into());
        assert!(matches!(s.scan_media(&chat, 0).await, Err(TdError::AuthRequired(_))));
        assert!(matches!(s.ping_ms().await, Err(TdError::AuthRequired(_))));
    }
}
