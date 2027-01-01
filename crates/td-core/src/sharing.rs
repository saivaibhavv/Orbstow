//! Public links to files and folders.
//!
//! The user's own service on Cloudflare shows a link (`share/`). It reads a copy of the file in a
//! private channel with the user's own bot, so neither the drive nor the sign-in leaves this PC.
//! Telegram makes the copy on its side; only encrypted files have to be sent, as readable copies.
//!
//! The service keeps the list of links, so every PC of the user sees the same one. This module
//! compares it with the drives: a changed file is copied again, a renamed one keeps its link, and
//! a deleted one is no longer shown.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use crate::drive::DriveRuntime;
use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, FilePart, IndexStore, Node};
use crate::pairing::WORKER;
use crate::secrets::{read_secret, write_secret};
use crate::storage::{PartSource, StorageBackend, UploadRequest};
use crate::transcode::{needs_copy, to_mp4};
use crate::util::{
    base_of, format_bytes, free_disk_space, is_in_trash, is_system_file, is_temp_name, join_path, key_of, now_ms,
};
use local::{LocalShares, Pc};
use rest::{Refusal, Rest};

mod address;
mod live;
mod local;
mod names;
mod rest;
mod web;

pub use names::NameState;
pub use web::WebSignIn;

const FILE: &str = "sharing.dat";
/// Folder for files on their way.
const TEMP: &str = "sharing";
/// In the description of the channel that holds the copies.
pub const SHARED_TAG: &str = "#td-shared";
const CHANNEL_TITLE: &str = "Orbstow shared files";
const CHANNEL_ABOUT: &str = "Copies of files you share with a link. The sharing service reads them here.";
/// Caption of the message that tells the user's other PCs where the service is.
const NOTE: &str = "#td-service";
/// Version of the service's interface, see `share/src/worker.ts`.
const SERVICE_VERSION: u32 = 1;
const MAX_FILES: usize = 2_000;
const PLAIN_PART: u64 = 1900 * 1024 * 1024;
const FORWARD_BATCH: usize = 50;
const LIST_FRESH_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
/// A PC that is on saves its list of files long before this has passed.
const CATCH_UP_MS: i64 = 60 * 60_000;
const LOOK_AGAIN_MS: i64 = 2 * 60_000;
/// Several changes in a row are exchanged together.
const CALM_MS: i64 = 4_000;
const BACKUP_GAP_MS: i64 = 20_000;
const MARKS: usize = 8;
const AWAY_MS: i64 = 60_000;

/// Where the service is. Whoever has the key can change the links.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Access {
    pub url: String,
    pub key: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Service {
    access: Access,
    /// The channels with the copies, one for each Telegram account.
    #[serde(default)]
    channels: Vec<ChatRef>,
    /// The user's API token and the installed version, for updates of the service. Only on the PC
    /// that set it up.
    #[serde(default)]
    cloudflare: Option<(String, String)>,
    /// The user entered the address and key of a service installed by hand.
    #[serde(default)]
    by_hand: bool,
    /// The name people see in the address, see `sharing/names.rs`. All PCs get it from the service.
    #[serde(default)]
    name: Option<String>,
    /// A name that was asked for, until the service knows it as well.
    #[serde(default)]
    wanted_name: Option<String>,
    /// The name at that time. If the service has another one since then, a PC of the user was faster.
    #[serde(default)]
    instead_of: Option<String>,
}

impl Service {
    /// Nothing is shared before the user has connected Cloudflare or a service of their own.
    fn is_connected(&self) -> bool {
        self.cloudflare.is_some() || self.by_hand
    }
}

// ── What the service understands, see `share/src/types.ts` ───────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Copied {
    c: String,
    m: i32,
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Playable {
    size: u64,
    parts: Vec<Copied>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Item {
    path: String,
    size: u64,
    mtime: i64,
    parts: Vec<Copied>,
    /// Content of the file that was copied, see [`content_of`].
    from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    playable: Option<Playable>,
}

impl Item {
    fn is_ready(&self) -> bool {
        self.size == 0 || !self.parts.is_empty()
    }

    fn copies(&self) -> impl Iterator<Item = &Copied> {
        self.parts.iter().chain(self.playable.iter().flat_map(|p| &p.parts))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    File,
    Folder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkState {
    token: String,
    kind: LinkKind,
    name: String,
    open: bool,
    expires: Option<i64>,
    max_downloads: Option<u32>,
    view_only: bool,
    source: String,
    size: u64,
    files: u32,
    waiting: u32,
    has_password: bool,
    created: i64,
    opens: u64,
    downloads: u64,
    last_opened: Option<i64>,
    days: BTreeMap<String, u64>,
    /// Older services do not count them.
    #[serde(default)]
    watching: u32,
}

#[derive(Deserialize)]
struct ServiceState {
    version: u32,
    bot: Option<String>,
    links: Vec<LinkState>,
    /// Older services do not have the page with all files.
    #[serde(default)]
    web: Option<WebState>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct WebState {
    on: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkInput<'a> {
    kind: LinkKind,
    name: &'a str,
    open: bool,
    items: &'a [Item],
    expires: Option<i64>,
    max_downloads: Option<u32>,
    view_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<Option<String>>,
    source: &'a str,
}

/// What the link stands for. Kept by the service for the user's PCs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Source {
    /// Tag of the drive.
    drive: String,
    path: String,
    /// Paths and contents by which a moved file or folder is found again.
    marks: Vec<(String, String)>,
    /// The user agreed to readable copies of encrypted files.
    plain: bool,
    /// Films that browsers do not play get an MP4 copy.
    playable: bool,
    /// The file was deleted. A new file with the same name must not appear in an old link.
    gone: bool,
    /// The file lies on this PC and not on a drive. Then `path` is a path in Windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pc: Option<Pc>,
    /// The PC that wrote the files of this link last, and when. Others may not know these files yet.
    #[serde(skip_serializing_if = "String::is_empty")]
    by: String,
    #[serde(skip_serializing_if = "is_zero")]
    at: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl Source {
    /// The same except for who wrote it.
    fn means(&self, other: &Source) -> bool {
        let plain = |s: &Source| Source {
            by: String::new(),
            at: 0,
            ..s.clone()
        };
        plain(self) == plain(other)
    }
}

// ── What the window shows ────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SharingStatus {
    pub ready: bool,
    /// Where people find the links and the page.
    pub url: Option<String>,
    /// The name the user has chosen for it.
    pub name: Option<String>,
    /// This PC can install new versions of the service.
    pub managed: bool,
    /// What the set-up does right now.
    pub setup: Option<String>,
    pub jobs: Vec<SharingJob>,
    /// The page with all files is on. Not set when the service is too old for it.
    pub web: Option<bool>,
    /// Why the service does not answer, and it is not only for a moment.
    pub trouble: Option<String>,
}

/// Work on a link that takes longer than a moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SharingJob {
    pub token: String,
    pub name: String,
    pub step: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SharedLink {
    pub token: String,
    pub url: String,
    pub kind: LinkKind,
    pub name: String,
    pub open: bool,
    pub expires: Option<i64>,
    pub max_downloads: Option<u32>,
    pub view_only: bool,
    pub has_password: bool,
    pub size: u64,
    pub files: u32,
    /// Files that are not ready yet.
    pub waiting: u32,
    pub created: i64,
    pub opens: u64,
    pub downloads: u64,
    pub last_opened: Option<i64>,
    pub days: BTreeMap<String, u64>,
    /// Not set when the drive is not on this PC.
    pub drive_id: Option<String>,
    pub path: String,
    pub deleted: bool,
    /// Films that browsers do not play get an MP4 copy.
    pub playable: bool,
    pub problem: Option<String>,
    /// Name of the PC the file lies on, when it is not on a drive.
    pub pc: Option<String>,
    /// That PC is this one.
    pub here: bool,
    /// Pages that show the link right now.
    pub watching: u32,
}

/// One visit of a link. Cloudflare estimates the place from the address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visit {
    pub id: String,
    /// The same browser has the same one on its next visit to this link.
    pub device: String,
    pub at: i64,
    pub last: i64,
    /// How long the page was open, in milliseconds.
    pub spent: i64,
    /// The page is open right now.
    pub here: bool,
    pub files: Vec<SeenFile>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub system: Option<String>,
    pub screen: Option<String>,
    pub from: Option<String>,
    pub language: Option<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub zone: Option<String>,
    pub network: Option<String>,
    pub ip: Option<String>,
    pub edge: Option<String>,
    pub protocol: Option<String>,
}

/// What a visitor did with one file. An empty path stands for the whole folder as an archive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenFile {
    pub path: String,
    pub opened: u32,
    pub downloads: u32,
    pub at: i64,
}

/// What the share window needs to know about a file or folder.
#[derive(Debug, Clone, Serialize)]
pub struct Shareable {
    pub drive_id: String,
    pub path: String,
    pub name: String,
    pub kind: LinkKind,
    pub size: u64,
    pub files: u32,
    /// Bytes that must be sent once more, because they are encrypted on Telegram.
    pub encrypted_bytes: u64,
    /// Films and music in formats that no browser plays.
    pub convert_bytes: u64,
    /// Still being uploaded. The link works afterwards.
    pub uploading: bool,
    pub link: Option<SharedLink>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LinkSettings {
    pub open: bool,
    pub expires: Option<i64>,
    pub max_downloads: Option<u32>,
    pub view_only: bool,
    /// Left out: stays as it is. Empty: none.
    pub password: Option<String>,
    /// Agrees to readable copies of encrypted files.
    pub plain: bool,
    /// Adds MP4 copies of films that browsers do not play. Left out: stays as it is.
    pub playable: Option<bool>,
}

// ── State of this PC ─────────────────────────────────────────────────────────

#[derive(Clone)]
struct Link {
    state: LinkState,
    /// Loaded when needed.
    items: Option<Vec<Item>>,
}

impl Link {
    fn new(token: &str, kind: LinkKind, name: &str) -> Self {
        Link {
            items: Some(Vec::new()),
            state: LinkState {
                token: token.into(),
                kind,
                name: name.into(),
                open: true,
                expires: None,
                max_downloads: None,
                view_only: false,
                source: String::new(),
                size: 0,
                files: 0,
                waiting: 0,
                has_password: false,
                created: now_ms(),
                opens: 0,
                downloads: 0,
                last_opened: None,
                days: BTreeMap::new(),
                watching: 0,
            },
        }
    }

    fn source(&self) -> Source {
        serde_json::from_str(&self.state.source).unwrap_or_default()
    }

    fn has_ended(&self) -> bool {
        let s = &self.state;
        !s.open || s.expires.is_some_and(|e| e <= now_ms()) || s.max_downloads.is_some_and(|m| s.downloads >= m as u64)
    }
}

#[derive(Default)]
struct Trouble {
    text: String,
    tries: u32,
    next_ms: i64,
}

struct KnownVisits {
    news: u64,
    at_ms: i64,
    all: Vec<Visit>,
}

#[derive(Default)]
struct Known {
    links: BTreeMap<String, Link>,
    bot: Option<String>,
    listed_ms: i64,
    /// The reports about links and visits that the list already contains.
    listed_news: (u64, u64),
    visits: HashMap<String, KnownVisits>,
    /// Drive revision for which a link was last compared.
    checked: HashMap<String, u64>,
    /// Links that wait for the files of another PC, and when to look again.
    later: HashMap<String, i64>,
    trouble: HashMap<String, Trouble>,
    jobs: BTreeMap<String, SharingJob>,
    /// Contents that Windows cannot convert.
    unplayable: HashSet<String>,
    /// Films whose drive or file is not here now, and when to look again.
    away: HashMap<String, i64>,
    /// Channels that were deleted on Telegram. Links still name copies in them.
    lost_channels: HashSet<String>,
}

pub(crate) struct Sharing {
    pub(crate) http: reqwest::Client,
    service: RwLock<Option<Service>>,
    known: Mutex<Known>,
    /// Links are written one at a time, so changes never overtake each other.
    writing: tokio::sync::Mutex<()>,
    /// Links are prepared one at a time.
    preparing: tokio::sync::Mutex<()>,
    channel: tokio::sync::Mutex<()>,
    /// Set for tests with real Telegram, so they never use the user's own channel.
    channel_tag: std::sync::OnceLock<String>,
    pub(crate) wake: tokio::sync::Notify,
    /// Links are ready, so there is time to convert films.
    settled: tokio::sync::Notify,
    pub(crate) setup: tokio::sync::Mutex<()>,
    setup_step: Mutex<Option<String>>,
    next_sweep_ms: std::sync::atomic::AtomicI64,
    /// The set-up that the service has, and when to send it again.
    pub(crate) owner_told: Mutex<(String, i64)>,
    local: LocalShares,
    web: web::WebPage,
    pub(crate) live: live::Live,
    rest: Rest,
    names: names::Names,
    /// The name is changed one at a time.
    naming: tokio::sync::Mutex<()>,
}

#[allow(deprecated)] // The successor needs a C compiler and more to build on Windows.
#[doc(hidden)]
pub fn http_client() -> TdResult<reqwest::Client> {
    // Fails when it was installed before, which is fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent("Orbstow")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| TdError::Storage(e.to_string()))
}

impl Sharing {
    pub fn load(dir: &std::path::Path) -> TdResult<Self> {
        let service = match read_secret(&dir.join(FILE)) {
            Ok(Some(raw)) => serde_json::from_slice(&raw).ok().filter(Service::is_connected),
            Ok(None) => None,
            Err(e) => {
                // Sharing must not keep the drives from starting.
                tracing::warn!("The sharing settings could not be opened: {e}");
                None
            }
        };
        // Decrypted files, in case the app was killed while it sent one.
        let _ = std::fs::remove_dir_all(dir.join(TEMP));
        Ok(Self {
            http: http_client()?,
            service: RwLock::new(service),
            known: Default::default(),
            writing: Default::default(),
            preparing: Default::default(),
            channel: Default::default(),
            channel_tag: Default::default(),
            wake: Default::default(),
            settled: Default::default(),
            setup: Default::default(),
            setup_step: Default::default(),
            next_sweep_ms: std::sync::atomic::AtomicI64::new(now_ms() + 10 * 60_000),
            owner_told: Mutex::default(),
            local: LocalShares::load(dir),
            web: Default::default(),
            rest: Rest::default(),
            live: Default::default(),
            names: Default::default(),
            naming: Default::default(),
        })
    }

    /// While uploads are paused.
    pub(crate) fn interrupt(&self) {
        self.local.interrupt_all();
    }

    pub(crate) fn resume(&self) {
        self.local.wake.notify_one();
    }

    pub(crate) fn service_access(&self) -> TdResult<Access> {
        Ok(self.service()?.access)
    }

    pub(crate) fn bot_name(&self) -> Option<String> {
        self.known.lock().unwrap().bot.clone()
    }

    fn service(&self) -> TdResult<Service> {
        let s = self.service.read().unwrap().clone();
        s.ok_or_else(|| TdError::InvalidInput("Turn on sharing first".into()))
    }

    pub fn access(&self) -> Option<Access> {
        self.service.read().unwrap().as_ref().map(|s| s.access.clone())
    }

    pub(crate) fn name(&self) -> Option<String> {
        self.service.read().unwrap().as_ref().and_then(|s| s.name.clone())
    }

    /// The name that was asked for, and the one it takes the place of.
    fn wanted_name(&self) -> Option<(String, Option<String>)> {
        let s = self.service.read().unwrap();
        let s = s.as_ref()?;
        Some((s.wanted_name.clone()?, s.instead_of.clone()))
    }

    /// What people see. The PCs themselves use the address in [`Access`].
    fn public_url(&self) -> Option<String> {
        let s = self.service.read().unwrap();
        let s = s.as_ref()?;
        Some(match &s.name {
            Some(n) => self.names.address(n),
            None => s.access.url.clone(),
        })
    }

    pub(crate) async fn call(
        &self,
        access: &Access,
        method: reqwest::Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> TdResult<bytes::Bytes> {
        let away =
            |_| TdError::Storage("The sharing service cannot be reached. Check your internet connection.".into());
        // All of these may arrive twice, and a short trouble of the network should not be noticed.
        let mut left = if method == reqwest::Method::POST { 0 } else { 2 };
        let res = loop {
            let mut req = self
                .http
                .request(method.clone(), format!("{}/api/{path}", access.url))
                .bearer_auth(&access.key);
            if let Some(b) = &body {
                req = req.header("content-type", "application/json").body(b.clone());
            }
            let again = match req.send().await {
                Ok(r) if !matches!(r.status().as_u16(), 502..=504) => break Ok(r),
                Err(e) if e.is_connect() || e.is_timeout() => break Err(e),
                r => r,
            };
            if left == 0 {
                break again;
            }
            left -= 1;
            let pause = 400 * (2 - left) as u64 + rand::Rng::random_range(&mut rand::rng(), 0..300);
            tokio::time::sleep(Duration::from_millis(pause)).await;
        };
        let (refusal, e) = match res {
            Err(e) => (Some(Refusal::Unknown), away(e)),
            Ok(res) => match res.status().as_u16() {
                200..=299 => {
                    if self.is_current(access) {
                        self.rest.works();
                    }
                    return res.bytes().await.map_err(away);
                }
                404 => (
                    // Elsewhere it may only mean that the service is older than this app.
                    (path == "state").then_some(Refusal::Unknown),
                    TdError::PermissionDenied(
                        "The sharing service does not know this key. Turn sharing off and on again.".into(),
                    ),
                ),
                409 => (
                    None,
                    TdError::AlreadyExists("Another PC changed this at the same time".into()),
                ),
                429 => {
                    let (r, e) = too_many(res.headers());
                    (Some(r), e)
                }
                n => (
                    (n >= 500).then_some(Refusal::Unknown),
                    TdError::Storage(format!("The sharing service answered with error {n}. Try again later.")),
                ),
            },
        };
        if let Some(r) = refusal {
            self.note_refusal(access, r, &e);
        }
        Err(e)
    }

    /// A request to the service before this one may still be on its way.
    fn is_current(&self, access: &Access) -> bool {
        self.access().is_none_or(|a| a == *access)
    }

    fn note_refusal(&self, access: &Access, r: Refusal, e: &TdError) {
        if self.is_current(access) {
            self.rest.refused(access, r, &e.user_message());
        }
    }

    /// Work that nobody waits for has to wait.
    fn is_resting(&self) -> bool {
        self.access().is_some_and(|a| self.rest.is_on(&a))
    }
}

/// Every refusal of the service itself names a time. One without it comes from Cloudflare.
fn too_many(headers: &reqwest::header::HeaderMap) -> (Refusal, TdError) {
    let after = headers.get("retry-after");
    match after.and_then(|h| h.to_str().ok()?.parse().ok()) {
        Some(seconds) => (Refusal::Seconds(seconds), TdError::FloodWait { seconds }),
        None => (
            Refusal::Day,
            TdError::Storage(format!(
                "Today's free requests at Cloudflare are used up. Links work again at {}.",
                rest::new_day()
            )),
        ),
    }
}

/// Describes what a file contains. The same after a rename or a move to another channel.
fn content_of(n: &Node) -> String {
    let parts = n.parts.iter().map(|p| p.sum.clone().unwrap_or_else(|| p.tag()));
    parts.collect::<Vec<_>>().join(",")
}

/// One file that belongs in a link.
struct Wanted {
    path: String,
    node: Node,
}

/// Finds what the link stands for. `None` when it was deleted. Follows renames and moves.
fn find(idx: &IndexStore, kind: LinkKind, src: &mut Source) -> Option<Vec<Wanted>> {
    let usable = |n: &&Node| !is_in_trash(&n.path) && n.is_dir() == (kind == LinkKind::Folder);
    let same = |n: &Node| {
        src.marks.iter().any(|(rel, content)| match kind {
            LinkKind::File => content_of(n) == *content,
            LinkKind::Folder => idx
                .get(&join_path(&n.path, rel))
                .is_some_and(|f| content_of(f) == *content),
        })
    };
    let here = idx.get(&src.path).filter(usable).filter(|n| !src.gone || same(n));
    let root = here.cloned().or_else(|| {
        // Some of the files may be gone, so each of them may lead to the folder.
        src.marks.iter().filter(|m| !m.1.is_empty()).find_map(|(rel, content)| {
            let hit = |n: &&Node| !n.is_dir() && !is_in_trash(&n.path) && content_of(n) == *content;
            let mut found = idx.iter().filter(hit);
            match kind {
                LinkKind::File => found.next().cloned(),
                LinkKind::Folder => found.find_map(|n| {
                    let base = n.path.strip_suffix(rel.as_str())?.strip_suffix('/')?;
                    idx.get(base).filter(|d| d.is_dir() && d.path != "/").cloned()
                }),
            }
        })
    })?;
    src.path = root.path.clone();
    src.gone = false;
    let wanted: Vec<Wanted> = match kind {
        LinkKind::File => vec![Wanted {
            path: root.name(),
            node: root,
        }],
        LinkKind::Folder => {
            let prefix = root.path.len() + 1;
            idx.subtree(&root.path)
                .into_iter()
                .filter(|n| !n.is_dir() && !is_temp_name(&n.name()) && !is_system_file(&n.name()))
                .take(MAX_FILES)
                .map(|node| Wanted {
                    path: node.path[prefix..].to_string(),
                    node,
                })
                .collect()
        }
    };
    let marks = wanted.iter().filter(|w| !w.node.parts.is_empty()).take(MARKS);
    let marks: Vec<_> = marks.map(|w| (w.path.clone(), content_of(&w.node))).collect();
    if !marks.is_empty() {
        src.marks = marks;
    }
    Some(wanted)
}

/// Whether another PC has put something into the link that this index has never seen. Everything
/// that was replaced or deleted here is still in the Trash, so it counts as seen.
fn lags_behind(idx: &IndexStore, source: &Source, have: &[Item], found: &[Wanted], gone: bool) -> bool {
    let seen: HashSet<String> = idx.iter().filter(|n| !n.parts.is_empty()).map(content_of).collect();
    let unseen = |content: &String| !content.is_empty() && !seen.contains(content);
    if have.iter().any(|i| unseen(&i.from)) || source.marks.iter().any(|m| unseen(&m.1)) {
        return true;
    }
    // Files that were still on their way have no content to compare.
    if gone {
        let key = key_of(&source.path);
        return !idx
            .iter()
            .any(|n| n.trashed_from.as_ref().is_some_and(|f| key_of(f) == key));
    }
    have.iter()
        .any(|i| i.from.is_empty() && i.size > 0 && !found.iter().any(|w| w.path == i.path))
}

fn is_encrypted(n: &Node) -> bool {
    n.parts.iter().any(|p| p.encrypted)
}

/// What a link shows now, without the work that is still to do.
struct Plan {
    items: Vec<Item>,
    /// Positions in `items` and the files to copy for them.
    todo: Vec<(usize, Node)>,
}

fn plan(wanted: Vec<Wanted>, have: &[Item]) -> Plan {
    let mut out = Plan {
        items: Vec::new(),
        todo: Vec::new(),
    };
    for w in wanted {
        let content = content_of(&w.node);
        let fresh = Item {
            path: w.path,
            size: w.node.size,
            mtime: w.node.mtime,
            parts: Vec::new(),
            from: content.clone(),
            playable: None,
        };
        let before = have.iter().find(|i| i.path == fresh.path);
        let same = before
            .into_iter()
            .chain(have)
            .find(|i| !content.is_empty() && i.from == content && i.size == fresh.size && i.is_ready());
        let item = match (same, before) {
            (Some(i), _) => Item {
                parts: i.parts.clone(),
                playable: i.playable.clone(),
                ..fresh
            },
            _ if fresh.size == 0 => fresh,
            (None, old) => {
                if w.node.pending.is_none() && !w.node.parts.is_empty() {
                    out.todo.push((out.items.len(), w.node));
                }
                // Visitors keep the last version until the new one is there.
                match old {
                    Some(i) if i.is_ready() => i.clone(),
                    _ => fresh,
                }
            }
        };
        out.items.push(item);
    }
    out
}

fn part_of(chat: &ChatRef, m: i32) -> FilePart {
    FilePart {
        msg_id: m,
        size: 0,
        chat: Some(chat.clone()),
        owned: true,
        encrypted: false,
        copy: None,
        sum: None,
    }
}

pub(crate) fn random_text(bytes: usize) -> String {
    let data: Vec<u8> = (0..bytes).map(|_| rand::random()).collect();
    URL_SAFE_NO_PAD.encode(data)
}

/// `orbstow-share.anna.workers.dev` or `anna.orbstow-share.workers.dev`.
fn is_service_host(host: &str) -> bool {
    let Some(names) = host.strip_suffix(".workers.dev") else {
        return false;
    };
    names
        .split_once('.')
        .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('.') && [a, b].contains(&WORKER))
}

/// Accepts an address as the user may paste it.
pub(crate) fn clean_url(raw: &str) -> TdResult<String> {
    let bad = || TdError::InvalidInput("Enter the address of your sharing service".into());
    let url = raw.trim().trim_end_matches('/');
    let full = match url.contains("://") {
        true => url.to_string(),
        false => format!("https://{url}"),
    };
    let u = reqwest::Url::parse(&full).map_err(|_| bad())?;
    let host = u.host_str().ok_or_else(bad)?;
    let local = ["127.0.0.1", "localhost"].contains(&host);
    if u.scheme() != "https" && !(local && u.scheme() == "http") {
        return Err(bad());
    }
    if !local && !is_service_host(host) {
        return Err(TdError::InvalidInput(
            "The address looks like orbstow-share.your-name.workers.dev".into(),
        ));
    }
    Ok(u.origin().ascii_serialization())
}

impl DriveEngine {
    // ── Turning it on and off ────────────────────────────────────────────────

    pub fn sharing_status(&self) -> SharingStatus {
        let url = self.sharing.public_url();
        let service = self.sharing.service.read().unwrap();
        SharingStatus {
            ready: service.as_ref().is_some_and(Service::is_connected),
            url,
            name: service.as_ref().and_then(|s| s.name.clone()),
            managed: service.as_ref().is_some_and(|s| s.cloudflare.is_some()),
            setup: self.sharing.setup_step.lock().unwrap().clone(),
            jobs: self.sharing.known.lock().unwrap().jobs.values().cloned().collect(),
            web: self.sharing.web.on(),
            trouble: service.as_ref().and_then(|s| self.sharing.rest.why(&s.access)),
        }
    }

    fn save_service(&self, s: Option<Service>) -> TdResult<()> {
        let path = self.data_dir().join(FILE);
        match &s {
            Some(s) => write_secret(&path, &serde_json::to_vec(s)?)?,
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        *self.sharing.service.write().unwrap() = s;
        Ok(())
    }

    fn change_service(&self, f: impl FnOnce(&mut Service)) -> TdResult<()> {
        let mut s = self.sharing.service()?;
        f(&mut s);
        self.save_service(Some(s))
    }

    /// Uses a service that is already running.
    pub async fn connect_sharing(&self, url: &str, key: &str) -> TdResult<()> {
        // With a name of the user's own, the service itself is somewhere else.
        let found = match url.contains('.') {
            true => self.services_named(url).await?.into_iter().next(),
            false => None,
        };
        let access = Access {
            url: found.map_or_else(|| clean_url(url), Ok)?,
            key: key.trim().into(),
        };
        self.use_service(access).await?;
        self.change_service(|s| s.by_hand = true)
    }

    pub(crate) async fn use_service(&self, access: Access) -> TdResult<()> {
        let state = self.read_state(&access).await?;
        let known = self.sharing.service.read().unwrap().clone();
        let known = known.filter(|s| s.access.url == access.url);
        self.save_service(Some(Service {
            access,
            channels: known.as_ref().map(|s| s.channels.clone()).unwrap_or_default(),
            cloudflare: known.as_ref().and_then(|s| s.cloudflare.clone()),
            by_hand: known.is_some_and(|s| s.by_hand),
            name: state.name.clone(),
            wanted_name: None,
            instead_of: None,
        }))?;
        *self.sharing.known.lock().unwrap() = Known::default();
        self.take_list(state);
        self.sharing.wake.notify_one();
        Ok(())
    }

    /// For a setup file: checked with the first use.
    pub(crate) fn take_service(&self, access: Access, cloudflare: Option<(String, String)>) -> TdResult<()> {
        self.save_service(Some(Service {
            access,
            channels: Vec::new(),
            by_hand: cloudflare.is_none(),
            cloudflare,
            name: None,
            wanted_name: None,
            instead_of: None,
        }))
    }

    pub(crate) fn sharing_access(&self) -> Option<Access> {
        self.sharing.access()
    }

    pub(crate) fn cloudflare(&self) -> Option<(String, String)> {
        let s = self.sharing.service.read().unwrap();
        s.as_ref().and_then(|s| s.cloudflare.clone())
    }

    #[doc(hidden)]
    pub fn keep_cloudflare(&self, token: &str, version: &str) -> TdResult<()> {
        self.change_service(|s| s.cloudflare = Some((token.trim().into(), version.into())))
    }

    pub(crate) fn set_setup_step(&self, step: Option<&str>) {
        *self.sharing.setup_step.lock().unwrap() = step.map(Into::into);
    }

    /// This PC forgets the service. Links keep working.
    pub fn disconnect_sharing(&self) -> TdResult<()> {
        self.save_service(None)?;
        *self.sharing.known.lock().unwrap() = Known::default();
        self.sharing.web.set_on(None);
        Ok(())
    }

    /// Keeps the copies of this data folder apart from the real ones. For tests with real Telegram.
    #[doc(hidden)]
    pub fn use_test_channel(&self, tag: &str) {
        let _ = self.sharing.channel_tag.set(tag.into());
    }

    /// The service that another PC of the user has set up, as written in the channel.
    pub async fn noted_service(&self) -> TdResult<Option<(String, String)>> {
        Ok(self.find_service().await?.0)
    }

    /// Also tells why a service did not answer that may be there later.
    pub(crate) async fn find_service(&self) -> TdResult<(Option<(String, String)>, Option<TdError>)> {
        let st = self.storage_for(None);
        let mut away = None;
        for chat in self.shared_channels().await? {
            if let Some((access, _)) = self.read_note(&*st, &chat).await? {
                match self.read_state(&access).await {
                    Ok(_) => return Ok((Some((access.url, access.key)), None)),
                    Err(e @ TdError::Storage(_)) => away = Some(e),
                    Err(_) => {} // deleted, or not for this app
                }
            }
        }
        Ok((None, away))
    }

    async fn shared_channels(&self) -> TdResult<Vec<ChatRef>> {
        let all = self.storage_for(None).discover_tagged_channels().await?;
        let tag = self.sharing.channel_tag.get().map_or(SHARED_TAG, |t| t);
        let ours = |about: &str| about.split_whitespace().any(|w| w == tag);
        Ok(all.into_iter().filter(|(_, a)| ours(a)).map(|(c, _)| c).collect())
    }

    async fn read_note(&self, st: &dyn StorageBackend, chat: &ChatRef) -> TdResult<Option<(Access, i32)>> {
        let notes = st.scan_media(chat, 0).await?;
        for n in notes.iter().rev().filter(|m| m.caption == NOTE && m.size < 4096) {
            let raw = st.read_part_range(&part_of(chat, n.msg_id), 0, n.size).await?;
            if let Ok(a) = serde_json::from_slice(&raw) {
                return Ok(Some((a, n.msg_id)));
            }
        }
        Ok(None)
    }

    async fn write_note(&self, st: &dyn StorageBackend, chat: &ChatRef, access: &Access) -> TdResult<()> {
        let old = self.read_note(st, chat).await?;
        if old.as_ref().is_some_and(|o| o.0 == *access) {
            return Ok(());
        }
        st.upload_bytes(chat, "orbstow-sharing.json", serde_json::to_vec(access)?.into(), NOTE)
            .await?;
        if let Some((_, id)) = old {
            st.delete_parts(&[part_of(chat, id)]).await?;
        }
        Ok(())
    }

    /// The channel for copies in an account, made when it is needed for the first time.
    pub(crate) async fn shared_channel(&self, account: Option<&str>) -> TdResult<ChatRef> {
        let _one = self.sharing.channel.lock().await;
        let service = self.sharing.service()?;
        if let Some(c) = service.channels.iter().find(|c| c.account.as_deref() == account) {
            return Ok(c.clone());
        }
        let st = self.storage_for(None);
        let known = self.shared_channels().await?;
        let chat = match known.into_iter().find(|c| c.account.as_deref() == account) {
            Some(c) => c,
            None => {
                let (title, tag) = match self.sharing.channel_tag.get() {
                    Some(tag) => ("TD-TEST shared files", tag.as_str()),
                    None => (CHANNEL_TITLE, SHARED_TAG),
                };
                let about = format!("{CHANNEL_ABOUT} {tag}");
                st.create_channel(title, &about, account).await?
            }
        };
        if !self.is_sandbox() {
            let known = self.sharing.known.lock().unwrap().bot.clone();
            let bot = match known {
                Some(b) => Some(b),
                None => self.read_state(&service.access).await?.bot,
            };
            let bot = bot.ok_or_else(|| TdError::Storage("The sharing service has no bot. Set it up again.".into()))?;
            let acc = self.accounts().get(chat.account.as_deref().unwrap_or_default());
            let acc = acc.ok_or_else(|| TdError::AuthRequired("Sign in to this Telegram account again".into()))?;
            acc.admit_bot(&chat, &bot).await?;
        }
        self.write_note(&*st, &chat, &service.access).await?;
        self.change_service(|s| s.channels.push(chat.clone()))?;
        Ok(chat)
    }

    // ── The list of links ────────────────────────────────────────────────────

    async fn read_state(&self, access: &Access) -> TdResult<ServiceState> {
        let raw = self.sharing.call(access, reqwest::Method::GET, "state", None).await?;
        let s: ServiceState = serde_json::from_slice(&raw)
            .map_err(|_| TdError::InvalidInput("This address is not an Orbstow sharing service".into()))?;
        if s.version > SERVICE_VERSION {
            return Err(TdError::InvalidInput(
                "The sharing service is newer than this app. Update Orbstow.".into(),
            ));
        }
        Ok(s)
    }

    /// Also true when the service does not answer, because then nobody knows.
    pub(crate) async fn has_links(&self, access: &Access) -> bool {
        self.read_state(access).await.map_or(true, |s| !s.links.is_empty())
    }

    fn take_list(&self, s: ServiceState) {
        if let Err(e) = self.keep_name(s.name.clone()) {
            tracing::info!("The name in the address was not saved: {e}");
        }
        let mut k = self.sharing.known.lock().unwrap();
        let mut old = std::mem::take(&mut k.links);
        for state in s.links {
            // Another PC may have changed the files of a link.
            let items = old.remove(&state.token).and_then(|o| {
                let same = (&o.state.source, o.state.files, o.state.size, o.state.waiting)
                    == (&state.source, state.files, state.size, state.waiting);
                o.items.filter(|_| same)
            });
            k.links.insert(state.token.clone(), Link { state, items });
        }
        k.bot = s.bot;
        self.sharing.web.set_on(s.web.map(|w| w.on));
        k.listed_ms = now_ms();
    }

    async fn refresh_list(&self, max_age_ms: i64) -> TdResult<()> {
        let live = &self.sharing.live;
        let fresh = || {
            let k = self.sharing.known.lock().unwrap();
            let age = now_ms() - k.listed_ms;
            if !live.hears_links() {
                return age < max_age_ms;
            }
            // The service says when something has changed. Only windows show the visits.
            let same_visits = max_age_ms > LIST_FRESH_MS || k.listed_news.1 == live.news.visits.load(Relaxed);
            age < live::ASK_ANYWAY_MS && k.listed_news.0 == live.news.links.load(Relaxed) && same_visits
        };
        if fresh() {
            return Ok(());
        }
        let access = self.sharing.service()?.access;
        // A change that is being written must not be replaced by the state before it.
        let _w = self.sharing.writing.lock().await;
        if fresh() {
            return Ok(()); // Somebody else has asked meanwhile.
        }
        let news = (live.news.links.load(Relaxed), live.news.visits.load(Relaxed));
        let state = self.read_state(&access).await?;
        self.take_list(state);
        self.sharing.known.lock().unwrap().listed_news = news;
        Ok(())
    }

    fn describe(&self, l: &Link) -> SharedLink {
        let s = &l.state;
        let src = l.source();
        let cfg = self.config();
        let k = self.sharing.known.lock().unwrap();
        SharedLink {
            token: s.token.clone(),
            url: format!("{}/s/{}", self.sharing.public_url().unwrap_or_default(), s.token),
            kind: s.kind,
            name: s.name.clone(),
            open: s.open,
            expires: s.expires,
            max_downloads: s.max_downloads,
            view_only: s.view_only,
            has_password: s.has_password,
            size: s.size,
            files: s.files,
            waiting: s.waiting,
            created: s.created,
            opens: s.opens,
            downloads: s.downloads,
            last_opened: s.last_opened,
            days: s.days.clone(),
            drive_id: cfg
                .drives
                .iter()
                .find(|d| d.marker_tag == src.drive)
                .map(|d| d.id.clone()),
            here: self.is_here(&src),
            path: src.path,
            deleted: src.gone,
            playable: src.playable,
            problem: k.trouble.get(&s.token).map(|t| t.text.clone()),
            pc: src.pc.map(|p| p.name),
            watching: s.watching,
        }
    }

    /// All links of the user, newest first.
    pub async fn shared_links(&self) -> TdResult<Vec<SharedLink>> {
        if self.sharing.access().is_none() {
            return Ok(Vec::new());
        }
        self.refresh_list(3_000).await?;
        let links: Vec<Link> = self.sharing.known.lock().unwrap().links.values().cloned().collect();
        let mut out: Vec<SharedLink> = links.iter().map(|l| self.describe(l)).collect();
        out.sort_by_key(|l| std::cmp::Reverse(l.created));
        Ok(out)
    }

    /// The newest visits of a link.
    pub async fn link_visits(&self, token: &str) -> TdResult<Vec<Visit>> {
        self.known_link(token)?;
        let live = &self.sharing.live;
        let news = live.news.visits.load(Relaxed);
        if live.hears_links() {
            let k = self.sharing.known.lock().unwrap();
            if let Some(v) = k.visits.get(token) {
                // The time of somebody who is there now goes on without a report.
                let max = match v.all.iter().any(|v| v.here) {
                    true => LIST_FRESH_MS / 2,
                    false => live::ASK_ANYWAY_MS,
                };
                if v.news == news && now_ms() - v.at_ms < max {
                    return Ok(v.all.clone());
                }
            }
        }
        let access = self.sharing.service()?.access;
        let url = format!("links/{token}/visits");
        let raw = self.sharing.call(&access, reqwest::Method::GET, &url, None).await?;
        let all: Vec<Visit> = serde_json::from_slice(&raw)?;
        // A service of an older version answers with something else.
        let all: Vec<Visit> = all.into_iter().filter(|v| !v.id.is_empty()).collect();
        let known = KnownVisits {
            news,
            at_ms: now_ms(),
            all: all.clone(),
        };
        self.sharing.known.lock().unwrap().visits.insert(token.into(), known);
        Ok(all)
    }

    fn known_link(&self, token: &str) -> TdResult<Link> {
        let k = self.sharing.known.lock().unwrap();
        k.links
            .get(token)
            .cloned()
            .ok_or_else(|| TdError::NotFound("This link no longer exists".into()))
    }

    fn link_to(&self, drive_tag: &str, path: &str) -> Option<Link> {
        let k = self.sharing.known.lock().unwrap();
        let hit = |l: &&Link| {
            let s = l.source();
            s.drive == drive_tag && !s.gone && crate::util::key_of(&s.path) == crate::util::key_of(path)
        };
        k.links.values().find(hit).cloned()
    }

    // ── Sharing a file or folder ─────────────────────────────────────────────

    /// What the share window shows for a file or folder.
    /// Without the name of a drive (an empty one), `path` is a path in Windows.
    pub async fn shareable(&self, drive: Option<&str>, path: &str) -> TdResult<Shareable> {
        if drive == Some("") {
            return self.shareable_local(path).await;
        }
        let rt = self.runtime(drive).await?;
        if self.sharing.access().is_some() {
            self.refresh_list(3_000).await?;
        }
        let (root, files) = {
            let idx = rt.index.read().await;
            let root = idx.get(path).filter(|n| !is_in_trash(&n.path) && n.path != "/");
            let root = root.cloned().ok_or_else(|| TdError::NotFound(path.into()))?;
            let all = match root.is_dir() {
                true => idx.subtree(&root.path),
                false => vec![root.clone()],
            };
            let usable = |n: &Node| !n.is_dir() && !is_temp_name(&n.name()) && !is_system_file(&n.name());
            (root, all.into_iter().filter(usable).collect::<Vec<_>>())
        };
        if files.len() > MAX_FILES {
            return Err(TdError::InvalidInput(format!(
                "A link can hold up to {MAX_FILES} files. This folder has {}.",
                files.len()
            )));
        }
        let link = self.link_to(&rt.profile().marker_tag, &root.path);
        Ok(Shareable {
            drive_id: rt.id.clone(),
            name: root.name(),
            kind: if root.is_dir() {
                LinkKind::Folder
            } else {
                LinkKind::File
            },
            size: files.iter().map(|n| n.size).sum(),
            files: files.len() as u32,
            encrypted_bytes: files.iter().filter(|n| is_encrypted(n)).map(|n| n.size).sum(),
            convert_bytes: files.iter().filter(|n| needs_copy(&n.path)).map(|n| n.size).sum(),
            uploading: files.iter().any(|n| n.pending.is_some()),
            link: link.map(|l| self.describe(&l)),
            path: root.path,
        })
    }

    /// Makes a link or changes its settings. Copies are made afterwards, in the background.
    pub async fn share(&self, drive: Option<&str>, path: &str, set: LinkSettings) -> TdResult<SharedLink> {
        if !self.sharing_status().ready {
            return Err(TdError::InvalidInput("Turn on sharing first".into()));
        }
        if set.expires.is_some_and(|e| set.open && e <= now_ms()) {
            return Err(TdError::InvalidInput("Choose a time in the future".into()));
        }
        if drive == Some("") {
            return self.share_local(path, set).await;
        }
        let what = self.shareable(drive, path).await?;
        let rt = self.runtime(Some(&what.drive_id)).await?;
        let tag = rt.profile().marker_tag;
        let old = self.link_to(&tag, &what.path);
        let plain = set.plain || old.as_ref().is_some_and(|l| l.source().plain);
        if what.encrypted_bytes > 0 && set.open && !plain {
            return Err(TdError::InvalidInput(
                "This is encrypted. Allow a readable copy to share it.".into(),
            ));
        }
        let playable = set
            .playable
            .unwrap_or_else(|| old.as_ref().is_some_and(|l| l.source().playable));
        let token = old.map_or_else(|| random_text(16), |l| l.state.token);
        let mut source = Source {
            drive: tag,
            path: what.path.clone(),
            plain,
            playable,
            by: self.pc_id()?,
            at: now_ms(),
            ..Default::default()
        };
        let wanted = find(&*rt.index.read().await, what.kind, &mut source).unwrap_or_default();
        self.apply(&token, set, |l| {
            let l = l.get_or_insert_with(|| Link::new(&token, what.kind, &what.name));
            l.state.name = what.name.clone();
            l.state.source = serde_json::to_string(&source).unwrap_or_default();
            l.items = Some(plan(wanted, l.items.as_deref().unwrap_or_default()).items);
        })
        .await
    }

    /// Changes the settings of a link, also when its file is gone or on another PC.
    pub async fn change_link(&self, token: &str, set: LinkSettings) -> TdResult<SharedLink> {
        self.known_link(token)?;
        let playable = set.playable;
        self.apply(token, set, |l| {
            if let (Some(l), Some(on)) = (l, playable) {
                let source = Source {
                    playable: on,
                    ..l.source()
                };
                l.state.source = serde_json::to_string(&source).unwrap_or_default();
            }
        })
        .await
    }

    async fn apply(
        &self,
        token: &str,
        set: LinkSettings,
        make: impl FnOnce(&mut Option<Link>),
    ) -> TdResult<SharedLink> {
        if set.max_downloads == Some(0) {
            return Err(TdError::InvalidInput("Allow at least one download".into()));
        }
        let before = match self.known_link(token) {
            Ok(_) => self.items_of(token).await?,
            Err(_) => Vec::new(),
        };
        let password = set.password.clone().map(|p| Some(p).filter(|p| !p.is_empty()));
        let link = self
            .write_link(token, password, |l| {
                make(l);
                let Some(l) = l else { return };
                if l.state.max_downloads != set.max_downloads {
                    l.state.downloads = 0;
                }
                l.state.open = set.open;
                l.state.expires = set.expires;
                l.state.max_downloads = set.max_downloads;
                l.state.view_only = set.view_only;
            })
            .await?;
        if !set.open {
            self.sharing.local.stop(token);
            // What stays behind is found by the daily check.
            if let Err(e) = self.delete_copies(before.iter().flat_map(Item::copies)).await {
                tracing::info!("Copies of a closed link were not deleted yet: {e}");
            }
        }
        {
            let mut k = self.sharing.known.lock().unwrap();
            k.checked.remove(token);
            k.trouble.remove(token);
        }
        self.sharing.wake.notify_one();
        self.sharing.local.wake.notify_one();
        Ok(self.describe(&link))
    }

    /// Deletes a link and its copies. The file itself is not touched.
    pub async fn remove_link(&self, token: &str) -> TdResult<()> {
        let access = self.sharing.service()?.access;
        let copies = self.items_of(token).await.unwrap_or_default();
        {
            let _w = self.sharing.writing.lock().await;
            self.sharing
                .call(&access, reqwest::Method::DELETE, &format!("links/{token}"), None)
                .await?;
            let mut k = self.sharing.known.lock().unwrap();
            k.links.remove(token);
            k.trouble.remove(token);
        }
        self.sharing.local.stop(token);
        self.forget_uploads(token).await?;
        // What stays behind is found by the daily check.
        if let Err(e) = self.delete_copies(copies.iter().flat_map(Item::copies)).await {
            tracing::info!("Copies of a link were not deleted yet: {e}");
        }
        Ok(())
    }

    async fn items_of(&self, token: &str) -> TdResult<Vec<Item>> {
        if let Some(items) = self.known_link(token)?.items {
            return Ok(items);
        }
        let access = self.sharing.service()?.access;
        let raw = self
            .sharing
            .call(&access, reqwest::Method::GET, &format!("links/{token}"), None)
            .await?;
        let items: Vec<Item> = serde_json::from_slice(&raw)?;
        if let Some(l) = self.sharing.known.lock().unwrap().links.get_mut(token) {
            l.items = Some(items.clone());
        }
        Ok(items)
    }

    /// Changes a link on the service. What is known here follows only after that.
    async fn write_link(
        &self,
        token: &str,
        password: Option<Option<String>>,
        change: impl FnOnce(&mut Option<Link>),
    ) -> TdResult<Link> {
        let access = self.sharing.service()?.access;
        if self.known_link(token).is_ok() {
            self.items_of(token).await?;
        }
        let _w = self.sharing.writing.lock().await;
        let mut link = self.known_link(token).ok();
        change(&mut link);
        let mut link = link.ok_or_else(|| TdError::NotFound("This link no longer exists".into()))?;
        let items = link.items.get_or_insert_with(Vec::new);
        if !link.state.open {
            items.clear();
        }
        let s = &mut link.state;
        s.files = items.len() as u32;
        s.size = items.iter().map(|i| i.size).sum();
        s.waiting = items.iter().filter(|i| !i.is_ready()).count() as u32;
        if let Some(p) = &password {
            s.has_password = p.is_some();
        }
        let input = LinkInput {
            kind: s.kind,
            name: &s.name,
            open: s.open,
            items,
            expires: s.expires,
            max_downloads: s.max_downloads,
            view_only: s.view_only,
            password,
            source: &s.source,
        };
        let body = serde_json::to_vec(&input)?;
        let path = format!("links/{token}");
        self.sharing
            .call(&access, reqwest::Method::PUT, &path, Some(body))
            .await?;
        let mut k = self.sharing.known.lock().unwrap();
        k.links.insert(token.into(), link.clone());
        Ok(link)
    }

    // ── Keeping links and files together ─────────────────────────────────────

    async fn drive_with_tag(&self, tag: &str) -> Option<Arc<DriveRuntime>> {
        let id = self.config().drives.iter().find(|d| d.marker_tag == tag)?.id.clone();
        self.runtime(Some(&id)).await.ok()
    }

    pub(crate) async fn run_sharing(self: Arc<Self>) {
        let mut updated = false;
        let mut looked: Option<tokio::time::Instant> = None;
        loop {
            tokio::select! {
                _ = self.stopped() => return,
                _ = self.sharing.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            }
            if self.sharing.access().is_none() {
                continue;
            }
            if self.sharing.is_resting() {
                // It is silent: the user may have given it a new address.
                if looked.is_none_or(|t| t.elapsed() > address::LOOK_EVERY) {
                    looked = Some(tokio::time::Instant::now());
                    if let Err(e) = self.follow_address().await {
                        tracing::info!("No new address of the service: {e}");
                    }
                }
                continue;
            }
            if !updated {
                match self.update_service().await {
                    Ok(()) => updated = true,
                    Err(e) => tracing::info!("The sharing service was not updated: {e}"),
                }
            }
            if updated {
                self.keep_owner_known().await;
            }
            tokio::select! {
                _ = self.stopped() => return,
                r = self.follow_files() => if let Err(e) = r {
                    tracing::info!("Links were not checked: {e}");
                },
            }
        }
    }

    /// Brings all links up to date with the drives on this PC.
    pub async fn follow_files(&self) -> TdResult<()> {
        // Opens and counters change all the time, but nobody waits for them here.
        self.refresh_list(10 * LIST_FRESH_MS).await?;
        self.replace_lost().await?;
        let links: Vec<(String, String)> = {
            let k = self.sharing.known.lock().unwrap();
            let sources = k.links.iter().map(|(t, l)| (t, l.source()));
            // Files that lie on a PC have their own round.
            let on_drives = sources.filter(|(_, s)| s.pc.is_none());
            on_drives.map(|(t, s)| (t.clone(), s.drive)).collect()
        };
        let mut stuck = HashSet::new();
        for (token, drive) in links {
            let Some(rt) = self.drive_with_tag(&drive).await else {
                continue;
            };
            // Another PC may know better than this one until both have exchanged their changes.
            if rt.other_pc_active() && rt.needs_backup().await && self.is_prepared(&token) {
                let now = now_ms();
                let calm = now - rt.last_change_ms.load(Relaxed) > CALM_MS;
                let rested = now - rt.last_backup_ms().unwrap_or(0) > BACKUP_GAP_MS;
                if !calm || !rested || rt.has_pending_uploads() || stuck.contains(&drive) {
                    continue;
                }
                // A visitor may wait for this change, so it does not wait for the usual quiet time.
                if let Err(e) = rt.sync_index().await {
                    tracing::info!("The changes for a link were not exchanged yet: {e}");
                    stuck.insert(drive);
                    continue;
                }
            }
            let rev = rt.index.read().await.rev();
            {
                let k = self.sharing.known.lock().unwrap();
                let waiting = k.trouble.get(&token).is_some_and(|t| now_ms() < t.next_ms);
                let Some(l) = k.links.get(&token) else { continue };
                // Ends on its own at some time, without a change in the drive.
                let over = l.has_ended() && l.state.files > 0;
                let again = k.later.get(&token).is_some_and(|t| now_ms() >= *t);
                let same = k.checked.get(&token) == Some(&rev) && !k.trouble.contains_key(&token) && !again;
                if waiting || (same && !over) {
                    continue;
                }
            }
            let r = self.prepare_link(&token, &rt).await;
            {
                let mut k = self.sharing.known.lock().unwrap();
                match r {
                    Ok(false) => k.later.insert(token.clone(), now_ms() + LOOK_AGAIN_MS),
                    _ => k.later.remove(&token),
                };
            }
            self.settle(&token, r.map(|_| Some(rev)));
        }
        self.sharing.settled.notify_one();
        let due = self.sharing.next_sweep_ms.load(Relaxed);
        if now_ms() >= due {
            let mut named = true;
            if self.sharing.name().is_some() || self.sharing.wanted_name().is_some() {
                if let Err(e) = self.confirm_name().await {
                    tracing::info!("The name in the address was not confirmed: {e}");
                    named = false;
                }
            }
            let wait = match self.clean_copies().await {
                Ok(()) if named => DAY_MS,
                Ok(()) => DAY_MS / 24,
                Err(e) => {
                    tracing::info!("Copies of old links were not checked: {e}");
                    DAY_MS / 24
                }
            };
            let next = now_ms() + wait;
            // Somebody who wants an earlier look meanwhile gets it.
            let _ = self.sharing.next_sweep_ms.compare_exchange(due, next, Relaxed, Relaxed);
        }
        Ok(())
    }

    /// Notes how the work on a link ended, and for which state of the drive.
    fn settle(&self, token: &str, r: TdResult<Option<u64>>) {
        let mut k = self.sharing.known.lock().unwrap();
        k.jobs.remove(token);
        match r {
            Ok(rev) => {
                if let Some(rev) = rev {
                    k.checked.insert(token.into(), rev);
                }
                k.trouble.remove(token);
            }
            // Paused or switched off.
            Err(TdError::Cancelled) => {}
            Err(e) => {
                let t = k.trouble.entry(token.into()).or_default();
                t.text = e.user_message();
                t.next_ms = now_ms() + (30_000 << t.tries.min(5));
                t.tries += 1;
                tracing::info!("A link is not ready: {e}");
            }
        }
    }

    fn is_prepared(&self, token: &str) -> bool {
        let k = self.sharing.known.lock().unwrap();
        k.links.get(token).is_none_or(|l| l.state.waiting == 0)
    }

    /// False when it has to wait for what another PC knows.
    async fn prepare_link(&self, token: &str, rt: &Arc<DriveRuntime>) -> TdResult<bool> {
        let _one = self.sharing.preparing.lock().await;
        let link = self.known_link(token)?;
        let have = self.items_of(token).await?;
        if link.has_ended() {
            return self.empty_link(token, &have).await.map(|()| true);
        }
        let before = link.source();
        let me = self.pc_id()?;
        let theirs = !before.by.is_empty() && before.by != me;
        let mut exchanged = false;
        let (mut source, name, mut plan) = loop {
            let mut source = before.clone();
            let idx = rt.index.read().await;
            let found = find(&idx, link.state.kind, &mut source);
            source.gone = found.is_none();
            let name = match source.gone {
                true => link.state.name.clone(),
                false => base_of(&source.path),
            };
            let found = found.unwrap_or_default();
            let behind = theirs && lags_behind(&idx, &before, &have, &found, source.gone);
            drop(idx);
            let plan = plan(found, &have);
            let same = plan.items == have && plan.todo.is_empty() && source.means(&before) && name == link.state.name;
            if same || !(theirs || rt.other_pc_active()) {
                break (source, name, plan);
            }
            // Both PCs have to know the same files before one of them changes what visitors see.
            if !exchanged {
                rt.sync_index().await?;
                exchanged = true;
                continue;
            }
            if behind && now_ms() - before.at < CATCH_UP_MS {
                tracing::info!("A link has files of another PC that are not known here yet");
                return Ok(false);
            }
            break (source, name, plan);
        };
        let all = plan.todo.len();
        if !source.plain {
            plan.todo.retain(|(_, n)| !is_encrypted(n));
        }
        let refused = plan.todo.len() < all;
        let want_playable = source.playable;
        let moved = !source.means(&before);
        (source.by, source.at) = (me, now_ms());
        let source = serde_json::to_string(&source)?;
        let mut items = plan.items;
        if !want_playable {
            items.iter_mut().for_each(|i| i.playable = None);
        }
        if items != have || moved || name != link.state.name || !plan.todo.is_empty() {
            self.put_items(token, &items, Some((&source, &name))).await?;
        }
        // Telegram copies most files on its side, many at once.
        let (send, copy): (Vec<_>, Vec<_>) = plan.todo.into_iter().partition(|(_, n)| is_encrypted(n));
        if !copy.is_empty() {
            self.set_job(token, &name, "Copying on Telegram", 0, 0);
            let copied = self.forward_files(rt, &copy).await?;
            for ((i, node), parts) in copy.iter().zip(copied) {
                items[*i] = ready_item(&items[*i], node, parts);
            }
            self.put_items(token, &items, None).await?;
        }
        let total: u64 = send.iter().map(|(_, n)| n.size).sum();
        let mut done = 0;
        for (i, node) in &send {
            let parts = match self.reuse(rt, node).await? {
                Some(p) => p,
                None => self.send_readable(rt, token, node, done, total).await?,
            };
            done += node.size;
            items[*i] = ready_item(&items[*i], node, parts);
            self.put_items(token, &items, None).await?;
        }
        self.delete_unused(&have, &items).await?;
        match refused {
            true => Err(TdError::InvalidInput(
                "A file is encrypted now. Share it again to allow a readable copy.".into(),
            )),
            false => Ok(true),
        }
    }

    /// Takes the files out of an ended link.
    async fn empty_link(&self, token: &str, have: &[Item]) -> TdResult<()> {
        if have.is_empty() {
            return Ok(());
        }
        self.put_items(token, &[], None).await?;
        self.delete_copies(have.iter().flat_map(Item::copies)).await
    }

    /// Deletes copies that the link no longer shows.
    async fn delete_unused(&self, before: &[Item], now: &[Item]) -> TdResult<()> {
        let used: HashSet<(&str, i32)> = now.iter().flat_map(Item::copies).map(|c| (&*c.c, c.m)).collect();
        let old = before
            .iter()
            .flat_map(Item::copies)
            .filter(|c| !used.contains(&(&*c.c, c.m)));
        self.delete_copies(old).await
    }

    fn set_job(&self, token: &str, name: &str, step: &str, done: u64, total: u64) {
        let job = SharingJob {
            token: token.into(),
            name: name.into(),
            step: step.into(),
            done_bytes: done,
            total_bytes: total,
        };
        self.sharing.known.lock().unwrap().jobs.insert(token.into(), job);
    }

    async fn put_items(&self, token: &str, items: &[Item], renamed: Option<(&str, &str)>) -> TdResult<()> {
        self.write_link(token, None, |l| {
            if let Some(l) = l {
                l.items = Some(items.to_vec());
                if let Some((source, name)) = renamed {
                    l.state.source = source.into();
                    l.state.name = name.into();
                }
            }
        })
        .await
        .map(drop)
    }

    /// Lets Telegram copy the messages of these files into the channel the service reads.
    async fn forward_files(&self, rt: &DriveRuntime, files: &[(usize, Node)]) -> TdResult<Vec<Vec<Copied>>> {
        let chat_of = |p: &FilePart| p.chat.clone().unwrap_or_else(|| ChatRef::saved_messages(None));
        let parts: Vec<FilePart> = files.iter().flat_map(|(_, n)| n.parts.clone()).collect();
        let mut made = self.forward_parts(&parts, &chat_of).await?;
        // A message may be lost although its safety copy exists.
        let missing: Vec<FilePart> = parts.iter().filter(|p| !made.contains_key(&p.tag())).cloned().collect();
        if !missing.is_empty() {
            let spare: Vec<(String, FilePart)> = {
                let idx = rt.index.read().await;
                let with = missing.iter().filter_map(|p| Some((p.tag(), idx.meta().copy_of(p)?)));
                with.collect()
            };
            let copies: Vec<FilePart> = spare.iter().map(|s| s.1.clone()).collect();
            let got = self.forward_parts(&copies, &chat_of).await?;
            for (tag, copy) in spare {
                if let Some(c) = got.get(&copy.tag()) {
                    made.insert(tag, c.clone());
                }
            }
        }
        files
            .iter()
            .map(|(_, n)| {
                let of = |p: &FilePart| {
                    made.get(&p.tag()).map(|c| Copied {
                        size: p.size,
                        ..c.clone()
                    })
                };
                let all: Option<Vec<Copied>> = n.parts.iter().map(of).collect();
                all.ok_or_else(|| TdError::Storage(format!("“{}” is missing on Telegram", n.name())))
            })
            .collect()
    }

    async fn forward_parts(
        &self,
        parts: &[FilePart],
        chat_of: &(dyn Fn(&FilePart) -> ChatRef + Sync),
    ) -> TdResult<HashMap<String, Copied>> {
        let st = self.storage_for(None);
        let mut by_chat: BTreeMap<String, (ChatRef, Vec<&FilePart>)> = BTreeMap::new();
        for p in parts {
            let chat = chat_of(p);
            by_chat
                .entry(chat.key())
                .or_insert_with(|| (chat, Vec::new()))
                .1
                .push(p);
        }
        let mut made = HashMap::new();
        for (from, list) in by_chat.into_values() {
            for batch in list.chunks(FORWARD_BATCH) {
                let ids: Vec<i32> = batch.iter().map(|p| p.msg_id).collect();
                let mut to = self.shared_channel(from.account.as_deref()).await?;
                let got = match st.forward_messages(&from, &ids, &to).await {
                    Err(TdError::ChannelMissing(_)) => {
                        // Either side may be gone. Without the channel for copies, make a new one.
                        self.forget_channel(&to)?;
                        to = self.shared_channel(from.account.as_deref()).await?;
                        st.forward_messages(&from, &ids, &to).await?
                    }
                    r => r?,
                };
                for (p, m) in batch.iter().zip(got) {
                    if let Some(m) = m {
                        let c = to.id.clone();
                        made.insert(p.tag(), Copied { c, m, size: p.size });
                    }
                }
            }
        }
        Ok(made)
    }

    fn forget_channel(&self, chat: &ChatRef) -> TdResult<()> {
        self.change_service(|s| s.channels.retain(|c| c.key() != chat.key()))?;
        let mut k = self.sharing.known.lock().unwrap();
        k.lost_channels.insert(chat.id.clone());
        Ok(())
    }

    /// Copies in a deleted channel are made again in another one.
    async fn replace_lost(&self) -> TdResult<()> {
        let lost = self.sharing.known.lock().unwrap().lost_channels.clone();
        if lost.is_empty() {
            return Ok(());
        }
        self.copy_again(|c| lost.contains(&c.c)).await?;
        let mut k = self.sharing.known.lock().unwrap();
        k.lost_channels.retain(|c| !lost.contains(c));
        Ok(())
    }

    /// Another link may already have a readable copy of the same file.
    async fn reuse(&self, rt: &DriveRuntime, node: &Node) -> TdResult<Option<Vec<Copied>>> {
        let account = rt.profile().account_id;
        let channel = self.shared_channel(account.as_deref()).await?;
        let content = content_of(node);
        let found = {
            let k = self.sharing.known.lock().unwrap();
            let items = k.links.values().flat_map(|l| l.items.iter().flatten());
            let mut same = items.filter(|i| i.from == content && i.size == node.size && i.is_ready());
            same.find(|i| i.parts.iter().all(|p| p.c == channel.id)).cloned()
        };
        let Some(item) = found else { return Ok(None) };
        let ids: Vec<i32> = item.parts.iter().map(|p| p.m).collect();
        let got = self
            .storage_for(None)
            .forward_messages(&channel, &ids, &channel)
            .await?;
        let copies = item.parts.iter().zip(got);
        Ok(copies.map(|(p, m)| m.map(|m| Copied { m, ..p.clone() })).collect())
    }

    /// Sends an encrypted file as a readable copy, piece by piece through a temporary file.
    async fn send_readable(
        &self,
        rt: &Arc<DriveRuntime>,
        token: &str,
        node: &Node,
        before: u64,
        total: u64,
    ) -> TdResult<Vec<Copied>> {
        let channel = self.shared_channel(rt.profile().account_id.as_deref()).await?;
        let dir = self.data_dir().join(TEMP);
        tokio::fs::create_dir_all(&dir).await?;
        let mut out = Vec::new();
        let mut at = 0;
        // Reading and sending each count half.
        let count = total * 2;
        while at < node.size {
            let end = (at + PLAIN_PART).min(node.size);
            if free_disk_space(&dir).is_some_and(|f| f < end - at + (512 << 20)) {
                return Err(TdError::Storage(format!(
                    "Sharing this file needs {} of free disk space for a moment.",
                    format_bytes(end - at)
                )));
            }
            let file = TempFile(dir.join(format!("{}.part", random_text(9))));
            let mut f = tokio::fs::File::create(&file.0).await?;
            let mut data = rt.read(node, at, end).await?;
            let mut got = 0;
            while let Some(b) = data.next().await {
                let b = b?;
                f.write_all(&b).await?;
                got += b.len() as u64;
                self.set_job(token, &node.name(), "Decrypting", (before + at) * 2 + got, count);
            }
            f.flush().await?;
            drop(f);
            let base = (before + at) * 2 + (end - at);
            let progress = |bytes: u64, _| self.set_job(token, &node.name(), "Sending", base + bytes, count);
            let cancel = Default::default();
            out.push(
                self.send_copy(&channel, &file.0, (0, end - at), &node.name(), &progress, &cancel)
                    .await?,
            );
            at = end;
        }
        Ok(out)
    }

    async fn send_copy(
        &self,
        channel: &ChatRef,
        file: &std::path::Path,
        (at, size): (u64, u64),
        name: &str,
        progress: &(dyn Fn(u64, u32) + Send + Sync),
        cancel: &CancellationToken,
    ) -> TdResult<Copied> {
        let m = self
            .storage_for(None)
            .upload_part(UploadRequest {
                chat: channel,
                file_name: name,
                caption: "",
                source: &PartSource::open(file, at, size, None)?,
                upload_id: &random_text(12),
                file_id: rand::random::<i64>(),
                start_block: 0,
                progress,
                cancel,
            })
            .await?;
        Ok(Copied {
            c: channel.id.clone(),
            m,
            size,
        })
    }

    // ── Films that browsers do not play ──────────────────────────────────────

    /// Converts one film after the other. Apart from the rest, because it can take long.
    pub(crate) async fn run_converting(self: Arc<Self>) {
        let work = async {
            loop {
                self.sharing.settled.notified().await;
                while self.convert_next().await {}
            }
        };
        tokio::select! {
            _ = work => {}
            _ = self.stopped() => {}
        }
    }

    /// Converts the next film of any link. False when there is none.
    pub async fn convert_next(&self) -> bool {
        let Some((token, item)) = self.next_to_convert().await else {
            return false;
        };
        let job = format!("{token} film");
        let cancel = CancellationToken::new();
        // Also stops Windows when this is dropped halfway.
        let _stop = cancel.clone().drop_guard();
        let r = self.convert(&token, &item, &job, &cancel).await;
        self.sharing.known.lock().unwrap().jobs.remove(&job);
        match r {
            Ok(()) => true,
            Err(TdError::Cancelled) => {
                // Others have their turn first. Without a pause this one would be tried all the time.
                let mut k = self.sharing.known.lock().unwrap();
                k.away.insert(format!("{token} {}", item.from), now_ms() + AWAY_MS);
                true
            }
            Err(e @ TdError::InvalidInput(_)) => {
                tracing::info!("No playable copy: {e}");
                self.sharing.known.lock().unwrap().unplayable.insert(item.from);
                let text = format!(
                    "“{}” cannot be played in the browser. The link offers it as a download.",
                    base_of(&item.path)
                );
                self.events.emit("warning", None, text);
                true
            }
            Err(e) => {
                // Tried again with the next round.
                tracing::info!("A playable copy has to wait: {e}");
                false
            }
        }
    }

    async fn next_to_convert(&self) -> Option<(String, Item)> {
        let tokens: Vec<String> = {
            let k = self.sharing.known.lock().unwrap();
            let open = k.links.iter().filter(|(_, l)| l.source().playable && !l.has_ended());
            open.map(|(t, _)| t.clone()).collect()
        };
        for t in tokens {
            let Ok(items) = self.items_of(&t).await else { continue };
            let k = self.sharing.known.lock().unwrap();
            let todo = items.into_iter().find(|i| {
                i.size > 0
                    && i.is_ready()
                    && i.playable.is_none()
                    && needs_copy(&i.path)
                    && !k.unplayable.contains(&i.from)
                    && k.away.get(&format!("{t} {}", i.from)).is_none_or(|at| *at <= now_ms())
            });
            if let Some(i) = todo {
                return Some((t, i));
            }
        }
        None
    }

    /// False as soon as the link was closed or the film replaced.
    fn still_wanted(&self, token: &str, from: &str) -> bool {
        let k = self.sharing.known.lock().unwrap();
        k.links.get(token).is_some_and(|l| {
            let has = |items: &Vec<Item>| items.iter().any(|i| i.from == from);
            l.source().playable && !l.has_ended() && l.items.as_ref().is_none_or(has)
        })
    }

    async fn convert(&self, token: &str, item: &Item, job: &str, cancel: &CancellationToken) -> TdResult<()> {
        let link = self.known_link(token)?;
        let mut source = link.source();
        // A film on this PC is read where it is. One on a drive is fetched first.
        let here = self.local_film(&source, link.state.kind, item);
        let on_this_pc = here.is_some();
        let (rt, node) = match &here {
            Some(_) => (None, None),
            None => {
                let rt = self.drive_with_tag(&source.drive).await.ok_or(TdError::Cancelled)?;
                let found = find(&*rt.index.read().await, link.state.kind, &mut source)
                    .and_then(|all| all.into_iter().find(|w| content_of(&w.node) == item.from));
                (Some(rt), Some(found.ok_or(TdError::Cancelled)?.node))
            }
        };
        let account = match &rt {
            Some(rt) => rt.profile().account_id,
            None if self.is_sandbox() => None,
            None => Some(self.main_account()?),
        };
        let name = base_of(&item.path);
        let dir = self.data_dir().join(TEMP);
        tokio::fs::create_dir_all(&dir).await?;
        if free_disk_space(&dir).is_some_and(|f| f < item.size * 2 + (512 << 20)) {
            return Err(TdError::Storage("Not enough free disk space to convert a film".into()));
        }
        let show = |step: &str, done: u64, total: u64| {
            let job_now = SharingJob {
                token: token.into(),
                name: name.clone(),
                step: step.into(),
                done_bytes: done,
                total_bytes: total,
            };
            self.sharing.known.lock().unwrap().jobs.insert(job.into(), job_now);
        };
        let check = || match self.still_wanted(token, &item.from) {
            true => Ok(()),
            false => Err(TdError::Cancelled),
        };

        // Windows goes by the ending, too.
        let end = name.rsplit_once('.').map_or("", |(_, e)| e);
        let original = TempFile(dir.join(format!("{}.{end}", random_text(9))));
        let film = TempFile(dir.join(format!("{}.mp4", random_text(9))));
        if let (Some(rt), Some(node)) = (&rt, &node) {
            let mut f = tokio::fs::File::create(&original.0).await?;
            let mut data = rt.read(node, 0, node.size).await?;
            let mut got = 0;
            while let Some(b) = data.next().await {
                let b = b?;
                f.write_all(&b).await?;
                got += b.len() as u64;
                show("Reading the film", got, node.size);
                check()?;
            }
            f.flush().await?;
        }

        let percent = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut work = tokio::task::spawn_blocking({
            let (from, to) = (here.unwrap_or_else(|| original.0.clone()), film.0.clone());
            let (percent, cancel) = (percent.clone(), cancel.clone());
            move || to_mp4(&from, &to, |p| percent.store(p as u64, Relaxed), &cancel)
        });
        let done = loop {
            tokio::select! {
                r = &mut work => break r,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    show("Converting for browsers", percent.load(Relaxed), 100);
                    if check().is_err() {
                        cancel.cancel();
                    }
                }
            }
        };
        done.map_err(|e| TdError::Storage(e.to_string()))??;
        drop(original);
        if on_this_pc && self.local_film(&source, link.state.kind, item).is_none() {
            return Err(TdError::Cancelled); // replaced while it was converted
        }

        let size = tokio::fs::metadata(&film.0).await?.len();
        let channel = self.shared_channel(account.as_deref()).await?;
        let mut parts = Vec::new();
        let mut at = 0;
        while at < size {
            let len = PLAIN_PART.min(size - at);
            let progress = |bytes: u64, _| {
                show("Sending the film", at + bytes, size);
                if check().is_err() {
                    cancel.cancel();
                }
            };
            let sent = self
                .send_copy(&channel, &film.0, (at, len), "film.mp4", &progress, cancel)
                .await;
            match sent {
                Ok(p) => parts.push(p),
                Err(e) => {
                    self.delete_copies(parts.iter()).await?;
                    return Err(e);
                }
            }
            at += len;
        }

        // The link may have changed meanwhile.
        let _one = self.sharing.preparing.lock().await;
        let mut items = self.items_of(token).await.unwrap_or_default();
        let playable = Playable { size, parts };
        let mut used = false;
        if check().is_ok() {
            // The same film may be in a folder more than once.
            let same = |i: &&mut Item| i.from == item.from && i.is_ready() && i.playable.is_none();
            for i in items.iter_mut().filter(same) {
                i.playable = Some(playable.clone());
                used = true;
            }
        }
        match used {
            true => self.put_items(token, &items, None).await,
            false => self.delete_copies(playable.parts.iter()).await,
        }
    }

    // ── Cleaning up ──────────────────────────────────────────────────────────

    /// Only ever touches the channels made for copies.
    async fn delete_copies(&self, copies: impl Iterator<Item = &Copied>) -> TdResult<()> {
        let channels = self.sharing.service()?.channels;
        let parts: Vec<FilePart> = copies
            .filter_map(|c| Some(part_of(channels.iter().find(|x| x.id == c.c)?, c.m)))
            .collect();
        if parts.is_empty() {
            return Ok(());
        }
        self.storage_for(None).delete_parts(&parts).await
    }

    /// Once a day: deletes copies no link uses, and notices copies that were deleted on Telegram.
    pub async fn clean_copies(&self) -> TdResult<()> {
        let service = self.sharing.service()?;
        let st = self.storage_for(None);
        for chat in &service.channels {
            let found = match st.scan_media(chat, 0).await {
                Err(TdError::ChannelMissing(_)) => {
                    self.forget_channel(chat)?;
                    Vec::new()
                }
                r => r?,
            };
            // Copies of another service are not ours to judge.
            if !found.is_empty() {
                match self.read_note(&*st, chat).await? {
                    Some((a, _)) if a.url == service.access.url => {}
                    Some(_) => continue,
                    None => self.write_note(&*st, chat, &service.access).await?,
                }
            }
            // Read before the list of used ones, so a piece that is published right now is in one of them.
            let on_the_way = self.sharing.local.pieces();
            let raw = self
                .sharing
                .call(&service.access, reqwest::Method::GET, "used", None)
                .await?;
            let used: HashSet<String> = serde_json::from_slice(&raw)?;
            let name = |m: i32| format!("{}:{m}", chat.id);
            // A fresh copy may belong to a link that is being prepared.
            let old = |caption: &str| {
                now_ms()
                    - if caption.ends_with(local::PIECE) {
                        7 * DAY_MS
                    } else {
                        DAY_MS
                    }
            };
            let unused: Vec<FilePart> = found
                .iter()
                .filter(|m| m.caption != NOTE && m.date_ms < old(&m.caption))
                .filter(|m| !used.contains(&name(m.msg_id)) && !on_the_way.contains(&name(m.msg_id)))
                .map(|m| part_of(chat, m.msg_id))
                .collect();
            if !unused.is_empty() {
                st.delete_parts(&unused).await?;
            }
            let there: HashSet<String> = found.iter().map(|m| name(m.msg_id)).collect();
            let prefix = format!("{}:", chat.id);
            let lost: HashSet<&String> = used
                .iter()
                .filter(|u| u.starts_with(&prefix) && !there.contains(*u))
                .collect();
            if !lost.is_empty() {
                self.copy_again(|c| lost.contains(&format!("{}:{}", c.c, c.m))).await?;
            }
        }
        Ok(())
    }

    /// The next round makes new copies for these.
    async fn copy_again(&self, gone: impl Fn(&Copied) -> bool) -> TdResult<()> {
        let _one = self.sharing.preparing.lock().await;
        let tokens: Vec<String> = self.sharing.known.lock().unwrap().links.keys().cloned().collect();
        for t in tokens {
            let mut items = self.items_of(&t).await?;
            let mut hit = false;
            for i in &mut items {
                if i.parts.iter().any(&gone) {
                    i.parts.clear();
                    hit = true;
                }
                if i.playable.as_ref().is_some_and(|p| p.parts.iter().any(&gone)) {
                    i.playable = None;
                    hit = true;
                }
            }
            if hit {
                self.put_items(&t, &items, None).await?;
                self.sharing.known.lock().unwrap().checked.remove(&t);
                self.sharing.wake.notify_one();
                self.sharing.local.wake.notify_one();
            }
        }
        Ok(())
    }
}

fn ready_item(shown: &Item, node: &Node, parts: Vec<Copied>) -> Item {
    Item {
        path: shown.path.clone(),
        size: node.size,
        mtime: node.mtime,
        parts,
        from: content_of(node),
        playable: None,
    }
}

/// Deleted again in any case, because it holds a decrypted file.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_cleaned() {
        for raw in [
            "orbstow-share.anna.workers.dev",
            " https://orbstow-share.anna.workers.dev/ ",
            "https://orbstow-share.anna.workers.dev/s/abc",
        ] {
            assert_eq!(clean_url(raw).unwrap(), "https://orbstow-share.anna.workers.dev");
        }
        assert_eq!(clean_url("http://127.0.0.1:8787").unwrap(), "http://127.0.0.1:8787");
        assert!(clean_url("anna.orbstow-share.workers.dev").is_ok());
        for bad in [
            "http://orbstow-share.anna.workers.dev",
            "",
            "ftp://x.dev",
            "share.example.dev",
            "other.anna.workers.dev",
            "orbstow-share.workers.dev",
            "orbstow-share.a.b.workers.dev",
        ] {
            assert!(clean_url(bad).is_err(), "{bad}");
        }
    }

    fn file(path: &str, sum: &str) -> Node {
        let mut p = part_of(&ChatRef::channel("1", None, None), 7);
        (p.size, p.sum) = (4, Some(sum.into()));
        Node::file(path, 4, vec![p], 1)
    }

    fn source(path: &str, marks: &[(&str, &str)]) -> Source {
        Source {
            path: path.into(),
            marks: marks.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn links_follow_renamed_files_and_folders() {
        let mut idx = IndexStore::in_memory();
        idx.mkdirp("/New/Sub").unwrap();
        idx.put_file(file("/New/Sub/a.txt", "aa")).unwrap();
        let mut s = source("/Old/Sub/b.txt", &[("b.txt", "aa")]);
        let w = find(&idx, LinkKind::File, &mut s).unwrap();
        assert_eq!((w[0].path.as_str(), s.path.as_str()), ("a.txt", "/New/Sub/a.txt"));
        let mut s = source("/Old", &[("Sub/a.txt", "aa")]);
        let w = find(&idx, LinkKind::Folder, &mut s).unwrap();
        assert_eq!((w[0].path.as_str(), s.path.as_str()), ("Sub/a.txt", "/New"));
    }

    #[test]
    fn a_new_file_never_appears_in_the_link_of_a_deleted_one() {
        let mut idx = IndexStore::in_memory();
        let mut s = source("/plan.txt", &[("plan.txt", "aa")]);
        assert!(find(&idx, LinkKind::File, &mut s).is_none());
        s.gone = true;
        idx.put_file(file("/plan.txt", "bb")).unwrap();
        assert!(find(&idx, LinkKind::File, &mut s).is_none(), "other content");
        idx.put_file(file("/plan.txt", "aa")).unwrap();
        assert!(find(&idx, LinkKind::File, &mut s).is_some(), "the same file is back");
    }
}
