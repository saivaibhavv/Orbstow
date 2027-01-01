//! The in-memory file tree of one drive, persisted incrementally to SQLite.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::crypto::CryptoMetadata;
use crate::db::{DriveDb, IndexDelta, JobOp};
use crate::devices::DriveLook;
use crate::error::{TdError, TdResult};
use crate::util::{base_of, is_in_trash, join_path, key_of, norm_path, now_ms, parent_of, TRASH_ROOT};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatType {
    SelfChat,
    Channel,
    Chat,
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChatRef {
    #[serde(rename = "type")]
    pub chat_type: ChatType,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_hash: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Account that can open this chat. Access hashes are only valid for the account that got them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

impl ChatRef {
    pub fn channel(id: impl Into<String>, title: Option<String>, access_hash: Option<i64>) -> Self {
        Self {
            chat_type: ChatType::Channel,
            id: id.into(),
            access_hash,
            title,
            account: None,
        }
    }

    pub fn saved_messages(account: Option<String>) -> Self {
        Self {
            chat_type: ChatType::SelfChat,
            id: "self".into(),
            access_hash: None,
            title: Some("Saved Messages".into()),
            account,
        }
    }

    pub fn key(&self) -> String {
        match self.chat_type {
            // "Saved Messages" is a different chat for every account.
            ChatType::SelfChat => match &self.account {
                Some(a) => format!("self@{a}"),
                None => "self".to_string(),
            },
            ChatType::Channel => format!("c{}", self.id),
            ChatType::Chat => format!("g{}", self.id),
            ChatType::User => format!("u{}", self.id),
        }
    }

    pub fn is_channel(&self) -> bool {
        self.chat_type == ChatType::Channel
    }

    /// Telegram Web K address of the chat.
    pub fn web_url(&self) -> String {
        match self.chat_type {
            ChatType::Channel | ChatType::Chat => format!("https://web.telegram.org/k/#-{}", self.id),
            ChatType::User => format!("https://web.telegram.org/k/#{}", self.id),
            ChatType::SelfChat => "https://web.telegram.org/k/".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePart {
    pub msg_id: i32,
    /// Plaintext size.
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatRef>,
    /// True when this app uploaded the message, so it may delete it once no file uses it.
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    pub encrypted: bool,
    /// Tag of a second message with the same data, see `safety.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    /// Start of the SHA-256 of the plaintext, to notice damaged data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum: Option<String>,
}

impl FilePart {
    pub fn tag(&self) -> String {
        match &self.chat {
            Some(c) => format!("{}:{}", c.key(), self.msg_id),
            None => format!("self:{}", self.msg_id),
        }
    }

    /// Tags of all messages that hold this data.
    fn tags(&self) -> impl Iterator<Item = String> {
        [Some(self.tag()), self.copy.clone()].into_iter().flatten()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Dir,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: NodeKind,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<FilePart>,
    pub mtime: i64,
    pub ctime: i64,
    /// Upload job that still holds this file's data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    /// Original path of an item in the Trash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_at: Option<i64>,
    /// An older version of `trashed_from`, kept when that file was saved again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaced: bool,
    /// Name before an application renamed the file to a temporary one, as Office does when saving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

impl Node {
    pub fn dir(path: impl Into<String>) -> Self {
        let now = now_ms();
        Self {
            path: path.into(),
            kind: NodeKind::Dir,
            size: 0,
            parts: Vec::new(),
            mtime: now,
            ctime: now,
            pending: None,
            trashed_from: None,
            trashed_at: None,
            replaced: false,
            origin: None,
        }
    }

    pub fn file(path: impl Into<String>, size: u64, parts: Vec<FilePart>, mtime: i64) -> Self {
        Self {
            path: path.into(),
            kind: NodeKind::File,
            size,
            parts,
            mtime,
            ctime: now_ms(),
            pending: None,
            trashed_from: None,
            trashed_at: None,
            replaced: false,
            origin: None,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.kind == NodeKind::Dir
    }

    pub fn name(&self) -> String {
        base_of(&self.path)
    }

    /// Changes whenever the content changes, and stays the same when an upload completes.
    pub fn etag(&self) -> String {
        format!("{:x}-{:x}", self.mtime, self.size)
    }
}

/// Maps a top-level folder (e.g. `/Photos`) to its private Telegram channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEntry {
    pub path: String,
    pub title: String,
    pub chat: ChatRef,
    #[serde(default)]
    pub last_msg_id: i32,
    /// The folder was removed from the drive; its Telegram channel was left alone.
    #[serde(default)]
    pub detached: bool,
    pub updated_at: i64,
}

/// Sync state of an imported Telegram chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncChatEntry {
    pub chat: ChatRef,
    pub title: String,
    pub enabled: bool,
    #[serde(default)]
    pub last_msg_id: i32,
    #[serde(default)]
    pub synced_at: i64,
    #[serde(default)]
    pub imported_count: u64,
    pub updated_at: i64,
}

/// At most one older version of a file is kept per minute.
const VERSION_GAP_MS: i64 = 60_000;

/// Key under which older builds stored the index backup channel among the synced chats.
const LEGACY_HOME_KEY: &str = "__index_backup__";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IndexMeta {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<String, ChannelEntry>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sync_chats: BTreeMap<String, SyncChatEntry>,
    /// Channel for files in the drive root and for index backups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<ChatRef>,
    /// Channel that holds a second copy of every file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safety: Option<ChatRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crypto: Option<CryptoMetadata>,
    /// Name and colour on all PCs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<DriveLook>,
    /// The last change from the web page that is part of this index.
    #[serde(skip_serializing_if = "is_zero")]
    pub web_op: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl IndexMeta {
    /// The safety copy of a part as a part of its own.
    pub fn copy_of(&self, p: &FilePart) -> Option<FilePart> {
        let chat = self.safety.as_ref()?;
        let id = p.copy.as_ref()?.strip_prefix(&chat.key())?.strip_prefix(':')?;
        Some(FilePart {
            msg_id: id.parse().ok()?,
            size: p.size,
            chat: Some(chat.clone()),
            owned: true,
            encrypted: p.encrypted,
            copy: None,
            sum: p.sum.clone(),
        })
    }
}

/// Portable form used for backups and for syncing between PCs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexData {
    pub app: String,
    pub version: u32,
    pub rev: u64,
    pub saved_at: i64,
    pub nodes: Vec<Node>,
    pub meta: IndexMeta,
    /// Messages about to be deleted. Without this list a restore could take them for lost files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discarded: Vec<FilePart>,
    /// Snapshots whose content is part of this one. Finds the right common ancestor for a merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStats {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub multipart_files: u64,
    pub total_parts: u64,
    pub active_channels: u64,
    pub detached_channels: u64,
    pub trash_files: u64,
    pub trash_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelStorageStat {
    pub folder: String,
    pub title: String,
    pub files: u64,
    pub bytes: u64,
    pub parts: u64,
    pub detached: bool,
    pub url: String,
}

/// What removing or replacing entries left behind.
#[derive(Debug, Default)]
pub struct Removed {
    /// Parts that may no longer be used by any file.
    pub parts: Vec<FilePart>,
    /// Upload jobs that may no longer belong to any file.
    pub jobs: Vec<String>,
}

pub struct IndexStore {
    db: DriveDb,
    nodes: HashMap<String, Node>,
    children: HashMap<String, BTreeSet<String>>,
    /// How many files (or running uploads) use each Telegram message.
    refs: HashMap<String, u32>,
    /// Upload job -> entries waiting for it.
    waiting: HashMap<String, BTreeSet<String>>,
    counters: IndexStats,
    rev: u64,
    meta: IndexMeta,
    dirty: HashSet<String>,
    meta_dirty: bool,
}

impl IndexStore {
    /// Loads the index, importing a legacy `index.json` once.
    pub fn open(db: DriveDb, legacy_json: Option<&Path>) -> TdResult<Self> {
        let mut s = Self::empty(db);
        let rows = s.db.load_nodes()?;
        let has_rows = !rows.is_empty() || s.db.get("meta").is_some();
        if has_rows {
            let mut nodes = Vec::with_capacity(rows.len());
            for r in rows {
                nodes.push(serde_json::from_str::<Node>(&r)?);
            }
            let meta = match s.db.get("meta") {
                Some(m) => serde_json::from_str(&m)?,
                None => IndexMeta::default(),
            };
            let rev = s.db.get("rev").and_then(|r| r.parse().ok()).unwrap_or(0);
            s.fill(nodes, meta, rev);
            s.dirty.clear();
            s.meta_dirty = false;
        } else if let Some(path) = legacy_json.filter(|p| p.exists()) {
            let data: IndexData = serde_json::from_str(&std::fs::read_to_string(path)?)?;
            s.replace_all(data);
            s.flush()?;
            let _ = std::fs::rename(path, path.with_extension("json.migrated"));
        }
        Ok(s)
    }

    pub fn in_memory() -> Self {
        Self::empty(DriveDb::in_memory().expect("in-memory SQLite is always available"))
    }

    fn empty(db: DriveDb) -> Self {
        let mut s = Self {
            db,
            nodes: HashMap::new(),
            children: HashMap::new(),
            refs: HashMap::new(),
            waiting: HashMap::new(),
            counters: IndexStats::default(),
            rev: 0,
            meta: IndexMeta::default(),
            dirty: HashSet::new(),
            meta_dirty: false,
        };
        s.nodes.insert("/".into(), Node::dir("/"));
        s.children.insert("/".into(), BTreeSet::new());
        s
    }

    fn fill(&mut self, mut nodes: Vec<Node>, meta: IndexMeta, rev: u64) {
        nodes.sort_by_key(|n| n.path.len());
        for n in nodes {
            if n.path != "/" {
                self.insert_raw(n);
            }
        }
        self.meta = meta;
        self.rev = rev;
        if let Some(old) = self.meta.sync_chats.remove(LEGACY_HOME_KEY) {
            self.meta.home.get_or_insert(old.chat);
            self.meta_dirty = true;
        }
    }

    /// Replaces the whole tree (restore and multi-PC sync), keeping running uploads' holds.
    pub fn replace_all(&mut self, data: IndexData) {
        let mut holds: HashMap<String, u32> = self.refs.clone();
        for n in self.nodes.values() {
            for t in n.parts.iter().flat_map(FilePart::tags) {
                if let Some(c) = holds.get_mut(&t) {
                    *c -= 1;
                }
            }
        }
        holds.retain(|_, c| *c > 0);
        let old_keys: Vec<String> = self.nodes.keys().filter(|k| *k != "/").cloned().collect();
        self.nodes.retain(|k, _| k == "/");
        self.children.clear();
        self.children.insert("/".into(), BTreeSet::new());
        self.refs = holds;
        self.waiting.clear();
        self.counters = IndexStats::default();
        self.dirty.extend(old_keys);
        self.fill(data.nodes, data.meta, data.rev.max(self.rev));
        self.meta_dirty = true;
        self.rev += 1;
    }

    /// Writes changed rows, optionally together with an upload job change.
    pub fn flush_with(&mut self, job: JobOp<'_>) -> TdResult<()> {
        if self.dirty.is_empty() && !self.meta_dirty && matches!(job, JobOp::None) {
            return Ok(());
        }
        let mut delta = IndexDelta {
            rev: self.rev,
            ..Default::default()
        };
        for k in &self.dirty {
            match self.nodes.get(k) {
                Some(n) => delta.upserts.push((k.clone(), serde_json::to_string(n)?)),
                None => delta.deletes.push(k.clone()),
            }
        }
        if self.meta_dirty {
            delta.meta = Some(serde_json::to_string(&self.meta)?);
        }
        self.db.apply(&delta, job)?;
        self.dirty.clear();
        self.meta_dirty = false;
        Ok(())
    }

    pub fn flush(&mut self) -> TdResult<()> {
        self.flush_with(JobOp::None)
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn meta(&self) -> &IndexMeta {
        &self.meta
    }

    pub fn update_meta<R>(&mut self, f: impl FnOnce(&mut IndexMeta) -> R) -> R {
        let out = f(&mut self.meta);
        self.meta_dirty = true;
        self.rev += 1;
        out
    }

    // ── Bookkeeping: every change to `nodes` goes through these two ──────────

    fn count(&mut self, n: &Node, add: bool) {
        let c = &mut self.counters;
        let apply = |field: &mut u64, by: u64| {
            *field = if add { *field + by } else { field.saturating_sub(by) };
        };
        if is_in_trash(&n.path) {
            if !n.is_dir() {
                apply(&mut c.trash_files, 1);
                apply(&mut c.trash_bytes, n.size);
            }
        } else if n.is_dir() {
            apply(&mut c.folders, 1);
        } else {
            apply(&mut c.files, 1);
            apply(&mut c.bytes, n.size);
            apply(&mut c.total_parts, n.parts.len() as u64);
            if n.parts.len() > 1 {
                apply(&mut c.multipart_files, 1);
            }
        }
    }

    fn insert_raw(&mut self, mut node: Node) {
        node.path = norm_path(&node.path);
        let k = key_of(&node.path);
        let parent = parent_of(&node.path);
        let pk = key_of(&parent);
        if !self.nodes.contains_key(&pk) {
            self.insert_raw(Node::dir(parent));
        }
        if self.nodes.contains_key(&k) {
            self.take_raw(&k);
        }
        for t in node.parts.iter().flat_map(FilePart::tags) {
            *self.refs.entry(t).or_insert(0) += 1;
        }
        if let Some(job) = &node.pending {
            self.waiting.entry(job.clone()).or_default().insert(k.clone());
        }
        self.count(&node, true);
        if node.is_dir() {
            self.children.entry(k.clone()).or_default();
        }
        self.children.entry(pk).or_default().insert(k.clone());
        self.dirty.insert(k.clone());
        self.nodes.insert(k, node);
    }

    /// Removes one entry. A folder's child set is left in place for the caller to walk.
    fn take_raw(&mut self, k: &str) -> Option<Node> {
        let node = self.nodes.remove(k)?;
        for t in node.parts.iter().flat_map(FilePart::tags) {
            self.unref(&t);
        }
        if let Some(job) = &node.pending {
            if let Some(set) = self.waiting.get_mut(job) {
                set.remove(k);
                if set.is_empty() {
                    self.waiting.remove(job);
                }
            }
        }
        self.count(&node, false);
        if let Some(sib) = self.children.get_mut(&key_of(&parent_of(&node.path))) {
            sib.remove(k);
        }
        self.dirty.insert(k.to_string());
        Some(node)
    }

    fn unref(&mut self, tag: &str) {
        if let Some(c) = self.refs.get_mut(tag) {
            *c -= 1;
            if *c == 0 {
                self.refs.remove(tag);
            }
        }
    }

    /// Protects a message from cleanup while an upload that uses it is not yet committed.
    pub fn hold(&mut self, part: &FilePart) {
        for t in part.tags() {
            *self.refs.entry(t).or_insert(0) += 1;
        }
    }

    pub fn release(&mut self, part: &FilePart) {
        for t in part.tags() {
            self.unref(&t);
        }
    }

    // ── Reading ──────────────────────────────────────────────────────────────

    pub fn get(&self, p: &str) -> Option<&Node> {
        self.nodes.get(&key_of(p))
    }

    pub fn list(&self, p: &str) -> Vec<Node> {
        let Some(keys) = self.children.get(&key_of(p)) else {
            return Vec::new();
        };
        let mut out: Vec<Node> = keys.iter().filter_map(|k| self.nodes.get(k).cloned()).collect();
        out.sort_by_key(|n| !n.is_dir()); // stable: names stay sorted within each group
        out
    }

    pub fn has_children(&self, p: &str) -> bool {
        self.children.get(&key_of(p)).is_some_and(|c| !c.is_empty())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values().filter(|n| n.path != "/")
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<Node> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<Node> = self
            .iter()
            .filter(|n| !is_in_trash(&n.path) && n.name().to_lowercase().contains(&q))
            .cloned()
            .collect();
        out.sort_by_cached_key(|n| (!n.is_dir(), key_of(&n.path)));
        out.truncate(limit);
        out
    }

    /// Everything at and below `p`, parents first.
    pub fn subtree(&self, p: &str) -> Vec<Node> {
        let mut out = Vec::new();
        let mut stack = vec![key_of(p)];
        while let Some(k) = stack.pop() {
            if let Some(n) = self.nodes.get(&k) {
                if let Some(ch) = self.children.get(&k) {
                    stack.extend(ch.iter().cloned());
                }
                out.push(n.clone());
            }
        }
        out.sort_by_key(|n| n.path.len());
        out
    }

    pub fn is_part_referenced(&self, tag: &str) -> bool {
        self.refs.contains_key(tag)
    }

    /// Current paths of the files that wait for an upload job.
    pub fn waiting_for(&self, job: &str) -> Vec<String> {
        self.waiting
            .get(job)
            .into_iter()
            .flatten()
            .filter_map(|k| self.nodes.get(k).map(|n| n.path.clone()))
            .collect()
    }

    pub fn stats(&self) -> IndexStats {
        let mut st = self.counters.clone();
        for e in self.meta.folders.values() {
            if e.detached {
                st.detached_channels += 1;
            } else {
                st.active_channels += 1;
            }
        }
        st
    }

    pub fn channel_stats(&self) -> Vec<ChannelStorageStat> {
        let mut out: Vec<ChannelStorageStat> = self
            .meta
            .folders
            .values()
            .map(|e| {
                let mut st = ChannelStorageStat {
                    folder: e.path.clone(),
                    title: e.title.clone(),
                    files: 0,
                    bytes: 0,
                    parts: 0,
                    detached: e.detached,
                    url: e.chat.web_url(),
                };
                for n in self.subtree(&e.path).iter().filter(|n| !n.is_dir()) {
                    st.files += 1;
                    st.bytes += n.size;
                    st.parts += n.parts.len() as u64;
                }
                st
            })
            .collect();
        out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.title.cmp(&b.title)));
        out
    }

    /// Finds a non-colliding path like `/dir/file (2).ext`.
    pub fn free_path(&self, desired: &str) -> String {
        let n = norm_path(desired);
        if self.get(&n).is_none() {
            return n;
        }
        let parent = parent_of(&n);
        let base = base_of(&n);
        let (stem, ext) = match base.rfind('.') {
            Some(i) if i > 0 => (&base[..i], &base[i..]),
            _ => (base.as_str(), ""),
        };
        (2u64..)
            .map(|i| join_path(&parent, &format!("{stem} ({i}){ext}")))
            .find(|c| self.get(c).is_none())
            .expect("the counter is unbounded")
    }

    // ── Changing ─────────────────────────────────────────────────────────────

    fn require_dir(&self, p: &str) -> TdResult<()> {
        match self.get(p) {
            Some(n) if n.is_dir() => Ok(()),
            Some(_) => Err(TdError::NotDirectory(norm_path(p))),
            None => Err(TdError::ParentMissing(norm_path(p))),
        }
    }

    pub fn mkdirp(&mut self, p: &str) -> TdResult<Node> {
        let n = norm_path(p);
        if let Some(existing) = self.get(&n) {
            return if existing.is_dir() {
                Ok(existing.clone())
            } else {
                Err(TdError::NotDirectory(n))
            };
        }
        self.mkdirp(&parent_of(&n))?;
        let node = Node::dir(n);
        self.insert_raw(node.clone());
        self.rev += 1;
        Ok(node)
    }

    pub fn mkdir(&mut self, p: &str) -> TdResult<Node> {
        let n = norm_path(p);
        if self.get(&n).is_some() {
            return Err(TdError::AlreadyExists(n));
        }
        self.require_dir(&parent_of(&n))?;
        self.mkdirp(&n)
    }

    /// Inserts or replaces a file. The existing name's letter case and creation time are kept.
    pub fn put_file(&mut self, mut node: Node) -> TdResult<Removed> {
        let n = norm_path(&node.path);
        self.require_dir(&parent_of(&n))?;
        let mut removed = Removed::default();
        node.path = n.clone();
        if let Some(old) = self.get(&n) {
            if old.is_dir() {
                return Err(TdError::IsDirectory(n));
            }
            node.path = old.path.clone();
            node.ctime = old.ctime;
            removed.parts = old.parts.clone();
            removed.jobs = old.pending.iter().cloned().collect();
        }
        self.insert_raw(node);
        self.rev += 1;
        Ok(removed)
    }

    /// Edits an entry in place. The path must not be changed here; use [`Self::move_node`].
    pub fn update(&mut self, p: &str, f: impl FnOnce(&mut Node)) -> bool {
        let Some(mut node) = self.get(p).cloned() else {
            return false;
        };
        let path = node.path.clone();
        f(&mut node);
        node.path = path;
        self.insert_raw(node);
        self.rev += 1;
        true
    }

    pub fn remove(&mut self, p: &str) -> TdResult<Removed> {
        let k = key_of(p);
        if k == "/" {
            return Err(TdError::PermissionDenied("The drive root cannot be deleted".into()));
        }
        if !self.nodes.contains_key(&k) {
            return Err(TdError::NotFound(norm_path(p)));
        }
        let mut removed = Removed::default();
        for n in self.subtree(p).into_iter().rev() {
            let nk = key_of(&n.path);
            self.take_raw(&nk);
            self.children.remove(&nk);
            removed.parts.extend(n.parts);
            removed.jobs.extend(n.pending);
        }
        self.rev += 1;
        Ok(removed)
    }

    fn check_target(&self, from: &str, to: &str, overwrite: bool) -> TdResult<Node> {
        let src = self
            .get(from)
            .cloned()
            .ok_or_else(|| TdError::NotFound(norm_path(from)))?;
        let (from_k, to_k) = (key_of(from), key_of(to));
        if from_k == "/" || to_k == "/" {
            return Err(TdError::PermissionDenied("The drive root cannot be moved".into()));
        }
        if to_k.starts_with(&format!("{from_k}/")) {
            return Err(TdError::InvalidInput("A folder cannot be placed inside itself".into()));
        }
        if from_k.starts_with(&format!("{to_k}/")) {
            return Err(TdError::InvalidInput(
                "A folder cannot replace one that contains it".into(),
            ));
        }
        self.require_dir(&parent_of(to))?;
        if from_k != to_k && self.get(to).is_some() && !overwrite {
            return Err(TdError::AlreadyExists(norm_path(to)));
        }
        Ok(src)
    }

    /// Moves or renames without touching Telegram. Pending uploads follow the file.
    pub fn move_node(&mut self, from: &str, to: &str, overwrite: bool) -> TdResult<Removed> {
        let src = self.check_target(from, to, overwrite)?;
        let dst = norm_path(to);
        if src.path == dst {
            return Ok(Removed::default());
        }
        let mut removed = Removed::default();
        if key_of(&dst) != key_of(&src.path) && self.get(&dst).is_some() {
            removed = self.remove(&dst)?;
        }
        let items = self.subtree(&src.path);
        for n in items.iter().rev() {
            let k = key_of(&n.path);
            self.take_raw(&k);
            self.children.remove(&k);
        }
        for mut n in items {
            n.path = format!("{dst}{}", &n.path[src.path.len()..]);
            self.insert_raw(n);
        }
        self.rev += 1;
        Ok(removed)
    }

    /// Copies by sharing the same Telegram messages. Nothing is re-uploaded.
    pub fn copy_node(&mut self, from: &str, to: &str, overwrite: bool) -> TdResult<Removed> {
        let src = self.check_target(from, to, overwrite)?;
        let dst = norm_path(to);
        if key_of(&dst) == key_of(&src.path) {
            return Err(TdError::PermissionDenied("Source and destination are the same".into()));
        }
        let items = self.subtree(&src.path);
        let removed = if self.get(&dst).is_some() {
            self.remove(&dst)?
        } else {
            Removed::default()
        };
        for mut n in items {
            n.path = format!("{dst}{}", &n.path[src.path.len()..]);
            n.trashed_from = None;
            n.trashed_at = None;
            n.replaced = false;
            self.insert_raw(n);
        }
        self.rev += 1;
        Ok(removed)
    }

    /// Moves an item into the Trash and remembers where it came from.
    pub fn trash(&mut self, p: &str) -> TdResult<String> {
        let original = self
            .get(p)
            .map(|n| n.path.clone())
            .ok_or_else(|| TdError::NotFound(norm_path(p)))?;
        self.mkdirp(TRASH_ROOT)?;
        let dst = self.free_path(&join_path(TRASH_ROOT, &base_of(&original)));
        self.move_node(&original, &dst, false)?;
        self.update(&dst, |n| {
            n.trashed_from = Some(original);
            n.trashed_at = Some(now_ms());
        });
        Ok(dst)
    }

    /// Keeps the stored content of the file `p` as an older version of `original`, before `p` is
    /// replaced or deleted. Costs nothing: the version uses the messages that are already there.
    /// `new_size` is the size of what replaces it, if known.
    pub fn keep_version(&mut self, p: &str, original: &str, new_size: Option<u64>) -> TdResult<bool> {
        let Some(node) = self.get(p).cloned() else {
            return Ok(false);
        };
        if node.is_dir() || node.parts.is_empty() || node.pending.is_some() || is_in_trash(&node.path) {
            return Ok(false);
        }
        let newest = self.versions(original).first().and_then(|v| v.trashed_at);
        // Programs that save every few seconds would push out everything older. But a file that
        // suddenly lost most of its content may be damaged, so the good one is always kept.
        let shrunk = new_size.is_some_and(|s| s < node.size / 2);
        if !shrunk && newest.is_some_and(|t| now_ms() - t < VERSION_GAP_MS) {
            return Ok(false);
        }
        self.mkdirp(TRASH_ROOT)?;
        let path = self.free_path(&join_path(TRASH_ROOT, &base_of(original)));
        self.insert_raw(Node {
            path,
            trashed_from: Some(norm_path(original)),
            trashed_at: Some(now_ms()),
            replaced: true,
            origin: None,
            ..node
        });
        self.rev += 1;
        Ok(true)
    }

    /// Other PCs notice a change by size and time in seconds. Some programs keep the time on purpose
    /// (encrypted containers do), so different content of the same size gets another second.
    pub fn distinct_mtime(&self, p: &str, size: u64, mtime: i64) -> i64 {
        let second = |ms: i64| ms.div_euclid(1000);
        let current = self.get(p).filter(|n| !n.is_dir() && n.size == size).map(|n| n.mtime);
        let old = self.versions(p).into_iter().filter(|n| n.size == size).map(|n| n.mtime);
        let taken: HashSet<i64> = old.chain(current).map(second).collect();
        let mut t = mtime;
        while taken.contains(&second(t)) {
            t += 1000;
        }
        t
    }

    /// Older versions of a file, newest first.
    pub fn versions(&self, original: &str) -> Vec<Node> {
        let k = key_of(original);
        let mut out = self.list(TRASH_ROOT);
        out.retain(|n| n.replaced && n.trashed_from.as_deref().is_some_and(|f| key_of(f) == k));
        out.sort_by_key(|n| std::cmp::Reverse(n.trashed_at));
        out
    }

    /// Drops versions that are too old, too many, or the same as the current file.
    pub fn expire_versions(&mut self, before_ms: i64, keep: usize) -> TdResult<Removed> {
        let mut by_file: HashMap<String, Vec<Node>> = HashMap::new();
        for n in self.list(TRASH_ROOT).into_iter().filter(|n| n.replaced) {
            let k = key_of(n.trashed_from.as_deref().unwrap_or("/"));
            by_file.entry(k).or_default().push(n);
        }
        let mut removed = Removed::default();
        for (file, mut versions) in by_file {
            versions.sort_by_key(|n| std::cmp::Reverse(n.trashed_at));
            let current = self.get(&file).cloned();
            for (i, v) in versions.iter().enumerate() {
                let same = current
                    .as_ref()
                    .is_some_and(|c| c.pending.is_none() && same_parts(c, v));
                if i >= keep || same || v.trashed_at.unwrap_or(0) < before_ms {
                    removed.parts.extend(self.remove(&v.path)?.parts);
                }
            }
        }
        Ok(removed)
    }

    /// Puts a trashed item back, next to any newer item with the same name. An older version takes
    /// the place of the current file, which becomes a version itself.
    pub fn untrash(&mut self, p: &str) -> TdResult<String> {
        let node = self.get(p).cloned().ok_or_else(|| TdError::NotFound(norm_path(p)))?;
        if key_of(&parent_of(&node.path)) != key_of(TRASH_ROOT) {
            return Err(TdError::InvalidInput("Only items in the Trash can be restored".into()));
        }
        let wanted = node.trashed_from.clone().unwrap_or_else(|| format!("/{}", node.name()));
        self.mkdirp(&parent_of(&wanted))?;
        let swap = self.get(&wanted).filter(|n| node.replaced && !n.is_dir()).cloned();
        let target = match &swap {
            Some(c) if c.pending.is_none() => c.path.clone(),
            _ => self.free_path(&wanted),
        };
        if let Some(current) = swap.filter(|c| c.path == target) {
            let kept = self.free_path(&join_path(TRASH_ROOT, &base_of(&wanted)));
            self.move_node(&current.path, &kept, false)?;
            self.update(&kept, |n| {
                n.trashed_from = Some(wanted.clone());
                n.trashed_at = Some(now_ms());
                n.replaced = true;
            });
        }
        self.move_node(&node.path, &target, false)?;
        self.update(&target, |n| {
            n.trashed_from = None;
            n.trashed_at = None;
            n.replaced = false;
        });
        Ok(target)
    }

    /// Attaches uploaded parts to every file that waited for `job`. Returns how many there were.
    pub fn commit_job(&mut self, job: &str, parts: &[FilePart]) -> usize {
        let paths = self.waiting_for(job);
        for p in &paths {
            self.update(p, |n| {
                n.parts = parts.to_vec();
                n.pending = None;
            });
        }
        paths.len()
    }

    /// Earlier builds did not record which account owns a chat. Fill in the drive's account.
    pub fn assign_account(&mut self, account: &str) {
        let missing = |c: &Option<ChatRef>| c.as_ref().is_none_or(|c| c.account.is_none());
        let fix = |c: &mut Option<ChatRef>| match c {
            Some(c) => {
                c.account.get_or_insert_with(|| account.to_string());
            }
            None => *c = Some(ChatRef::saved_messages(Some(account.to_string()))),
        };
        let paths: Vec<String> = self
            .iter()
            .filter(|n| n.parts.iter().any(|p| missing(&p.chat)))
            .map(|n| n.path.clone())
            .collect();
        for p in paths {
            self.update(&p, |n| n.parts.iter_mut().for_each(|p| fix(&mut p.chat)));
        }
        let m = &self.meta;
        let chats = m
            .folders
            .values()
            .map(|e| &e.chat)
            .chain(m.sync_chats.values().map(|e| &e.chat));
        if chats.chain(&m.home).any(|c| c.account.is_none()) {
            self.update_meta(|m| {
                let folders = m.folders.values_mut().map(|e| &mut e.chat);
                let synced = m.sync_chats.values_mut().map(|e| &mut e.chat);
                for c in folders.chain(synced).chain(m.home.as_mut()) {
                    c.account.get_or_insert_with(|| account.to_string());
                }
            });
        }
    }

    // ── Backup and sync ──────────────────────────────────────────────────────

    /// Exports everything stored on Telegram. A file that is still uploading is represented by its
    /// last synced version, so another PC does not mistake it for a deletion.
    pub fn export(&self, base: Option<&IndexData>) -> IndexData {
        let prior: HashMap<String, &Node> = base
            .map(|b| b.nodes.iter().map(|n| (key_of(&n.path), n)).collect())
            .unwrap_or_default();
        let mut nodes: Vec<Node> = self
            .iter()
            .filter_map(|n| match n.pending {
                Some(_) => prior.get(&key_of(&n.path)).map(|p| (*p).clone()),
                None => Some(n.clone()),
            })
            .collect();
        nodes.sort_by(|a, b| a.path.cmp(&b.path));
        IndexData {
            app: "telegram-drive".into(),
            version: 2,
            rev: self.rev,
            saved_at: now_ms(),
            nodes,
            meta: self.meta.clone(),
            discarded: Vec::new(),
            history: Vec::new(),
        }
    }
}

// ── Three-way merge ──────────────────────────────────────────────────────────

/// Two PCs changed the same file. Both versions are kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub id: String,
    /// Path that kept the newer version.
    pub path: String,
    /// Path of the older version.
    pub copy: String,
    pub at_ms: i64,
}

/// Compares message ids only: two PCs may hold different access hashes for the same chat.
pub(crate) fn same_parts(a: &Node, b: &Node) -> bool {
    a.size == b.size && a.parts.len() == b.parts.len() && a.parts.iter().zip(&b.parts).all(|(x, y)| x.tag() == y.tag())
}

/// The same bytes, maybe in other messages: two PCs can move a file to a new channel at the same time.
pub(crate) fn same_data(a: &Node, b: &Node) -> bool {
    let same = |x: &FilePart, y: &FilePart| match (&x.sum, &y.sum) {
        (Some(s), Some(t)) => x.size == y.size && s == t,
        _ => x.tag() == y.tag() || (x.size == y.size && a.mtime == b.mtime),
    };
    a.size == b.size && a.parts.len() == b.parts.len() && a.parts.iter().zip(&b.parts).all(|(x, y)| same(x, y))
}

/// Decides between two changes, on every PC in the same way.
fn rank(n: &Node) -> (bool, i64, Vec<(i32, String)>, &str) {
    let parts = n.parts.iter().map(|p| (p.msg_id, p.tag())).collect();
    (n.is_dir(), n.mtime, parts, &n.path)
}

fn same_content(a: &Node, b: &Node) -> bool {
    a.kind == b.kind
        && a.size == b.size
        && a.trashed_from == b.trashed_from
        && a.path == b.path
        && (a.is_dir() || (a.mtime == b.mtime && same_parts(a, b)))
}

fn conflict_path(taken: &HashMap<String, Node>, path: &str) -> String {
    let base = base_of(path);
    let (stem, ext) = match base.rfind('.') {
        Some(i) if i > 0 => (&base[..i], &base[i..]),
        _ => (base.as_str(), ""),
    };
    let dir = parent_of(path);
    let trash = is_in_trash(path);
    (1u32..)
        .map(|i| {
            let n = if i == 1 { String::new() } else { format!(" {i}") };
            let name = match trash {
                true => format!("{stem} ({}){ext}", i + 1),
                false => format!("{stem} (conflict copy{n}){ext}"),
            };
            join_path(&dir, &name)
        })
        .find(|p| !taken.contains_key(&key_of(p)))
        .expect("the counter is unbounded")
}

/// Replays the renames one PC made (`mine`, compared with `base`) on `base` and on the other PC's
/// files. Without this, a change made on the other PC would bring back the old name.
fn follow_renames(base: &mut [Node], mine: &[Node], other: &mut [Node]) {
    let keys = |nodes: &[Node]| -> HashSet<String> { nodes.iter().map(|n| key_of(&n.path)).collect() };
    let (in_base, in_mine, in_other) = (keys(base), keys(mine), keys(other));
    // New names, found by the message that holds the start of the file.
    let mut moved_to: HashMap<String, Vec<&Node>> = HashMap::new();
    for n in mine {
        if let Some(p) = n.parts.first() {
            if !in_base.contains(&key_of(&n.path)) && !is_in_trash(&n.path) {
                moved_to.entry(p.tag()).or_default().push(n);
            }
        }
    }
    let usable = |from: &str, to: &str| in_other.contains(&key_of(from)) && !in_other.contains(&key_of(to));
    let (mut dirs, mut files) = (BTreeMap::<String, String>::new(), HashMap::<String, String>::new());
    for b in base.iter() {
        let k = key_of(&b.path);
        if b.parts.is_empty() || in_mine.contains(&k) || is_in_trash(&b.path) {
            continue;
        }
        let Some([to]) = moved_to.get(&b.parts[0].tag()).map(Vec::as_slice) else {
            continue;
        };
        if !same_parts(b, to) {
            continue;
        }
        // Equal endings belong to the part that did not change: /A/x/f and /B/x/f mean /A became /B.
        let (mut old, mut new) = (b.path.clone(), to.path.clone());
        while parent_of(&old) != "/" && parent_of(&new) != "/" && key_of(&base_of(&old)) == key_of(&base_of(&new)) {
            (old, new) = (parent_of(&old), parent_of(&new));
        }
        let (old_k, new_k) = (key_of(&old), key_of(&new));
        let whole_dir = old_k != k && !in_mine.contains(&old_k) && !in_base.contains(&new_k);
        if whole_dir {
            if usable(&old, &new) {
                dirs.entry(old_k).or_insert(new);
            }
        } else if usable(&b.path, &to.path) {
            files.insert(k, to.path.clone());
        }
    }
    if dirs.is_empty() && files.is_empty() {
        return;
    }
    let target = |path: &str| -> Option<String> {
        if let Some(to) = files.get(&key_of(path)) {
            return Some(to.clone());
        }
        let (mut dir, mut rest) = (path.to_string(), String::new());
        while dir != "/" {
            if let Some(to) = dirs.get(&key_of(&dir)) {
                return Some(format!("{to}{rest}"));
            }
            rest = format!("/{}{rest}", base_of(&dir));
            dir = parent_of(&dir);
        }
        None
    };
    // Two files must never end up at one path, or one of them would be lost. They stay where they
    // are, and the merge then treats them like any other change.
    let mut stay: HashSet<String> = HashSet::new();
    loop {
        let before = stay.len();
        for nodes in [&*base, &*other] {
            let mut at: HashMap<String, Vec<&Node>> = HashMap::new();
            for n in nodes {
                let to = target(&n.path).filter(|_| !stay.contains(&key_of(&n.path)));
                at.entry(key_of(to.as_deref().unwrap_or(&n.path))).or_default().push(n);
            }
            let clash = at
                .into_values()
                .filter(|g| g.len() > 1 && g.iter().any(|n| !n.is_dir()));
            let moved: Vec<String> = clash
                .flatten()
                .filter(|n| target(&n.path).is_some())
                .map(|n| key_of(&n.path))
                .collect();
            stay.extend(moved);
        }
        if stay.len() == before {
            break;
        }
    }
    for n in base.iter_mut().chain(other.iter_mut()) {
        if let Some(to) = target(&n.path).filter(|_| !stay.contains(&key_of(&n.path))) {
            n.path = to;
        }
    }
}

/// Merges changes made here (`local`) and on another PC (`remote`) since `base`.
/// An edit always beats a delete, a change follows a rename, and two edits of one file are both kept.
pub fn merge_indices(base: &IndexData, local: &IndexData, remote: &IndexData) -> (IndexData, Vec<Conflict>) {
    let (mut base, mut local, mut remote) = (base.clone(), local.clone(), remote.clone());
    follow_renames(&mut base.nodes, &local.nodes, &mut remote.nodes);
    follow_renames(&mut base.nodes, &remote.nodes, &mut local.nodes);
    let (base, local, remote) = (&base, &local, &remote);
    let map = |d: &IndexData| -> HashMap<String, Node> {
        d.nodes
            .iter()
            .filter(|n| n.path != "/")
            .map(|n| (key_of(&n.path), n.clone()))
            .collect()
    };
    let (b, l, r) = (map(base), map(local), map(remote));
    let keys: BTreeSet<String> = l.keys().chain(r.keys()).cloned().collect();

    let mut out: HashMap<String, Node> = HashMap::new();
    let mut losers: Vec<(String, Node)> = Vec::new();
    for k in keys {
        let (nb, nl, nr) = (b.get(&k), l.get(&k), r.get(&k));
        let unchanged = |x: Option<&Node>| match (x, nb) {
            (Some(x), Some(b)) => same_content(x, b),
            (None, None) => true,
            _ => false,
        };
        let pick = match (nl, nr) {
            // Folders differ in their date or in upper and lower case, which a rename may change.
            (Some(a), Some(c)) if a.is_dir() && c.is_dir() => {
                let renamed = |x: &Node| nb.is_some_and(|b| b.path != x.path);
                let take_a = match (renamed(a), renamed(c)) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => rank(a) >= rank(c),
                };
                Some(if take_a { a } else { c }.clone())
            }
            (Some(a), Some(c)) if same_content(a, c) => Some(a.clone()),
            _ if unchanged(nl) => nr.cloned(),
            _ if unchanged(nr) => nl.cloned(),
            (Some(a), None) => Some(a.clone()),
            (None, Some(c)) => Some(c.clone()),
            (Some(a), Some(c)) => {
                let (win, lose) = if rank(a) >= rank(c) { (a, c) } else { (c, a) };
                // Same data with a different timestamp is not a conflict worth showing.
                if same_data(win, lose) && !win.is_dir() {
                    Some(win.clone())
                } else {
                    losers.push((win.path.clone(), lose.clone()));
                    Some(win.clone())
                }
            }
            (None, None) => None,
        };
        if let Some(mut n) = pick {
            // Whichever side is taken, a safety copy the other one made is still good.
            for (i, p) in n.parts.iter_mut().enumerate() {
                let parts = [nl, nr].into_iter().flatten().filter_map(|x| x.parts.get(i));
                let tag = p.tag();
                for x in parts.filter(|x| x.tag() == tag) {
                    p.copy = p.copy.take().or_else(|| x.copy.clone());
                    p.sum = p.sum.take().or_else(|| x.sum.clone());
                }
            }
            out.insert(k, n);
        }
    }

    // A kept edit may sit in a folder the other side deleted, or replaced with a file.
    let mut paths: Vec<String> = out.values().map(|n| n.path.clone()).collect();
    paths.sort();
    for p in paths {
        let mut d = parent_of(&p);
        while d != "/" && !out.get(&key_of(&d)).is_some_and(Node::is_dir) {
            if let Some(file) = out.insert(key_of(&d), Node::dir(d.clone())) {
                losers.push((d.clone(), file));
            }
            d = parent_of(&d);
        }
    }

    let mut conflicts = Vec::new();
    for (path, mut node) in losers {
        let copy = conflict_path(&out, &path);
        node.path = copy.clone();
        if is_in_trash(&path) {
            // Two deleted items with one name. They keep their origin and date; nobody must decide.
            out.insert(key_of(&copy), node);
            continue;
        }
        node.trashed_from = None;
        node.trashed_at = None;
        node.replaced = false;
        out.insert(key_of(&copy), node);
        conflicts.push(Conflict {
            id: uuid::Uuid::new_v4().to_string(),
            path,
            copy,
            at_ms: now_ms(),
        });
    }

    let mut nodes: Vec<Node> = out.into_values().collect();
    nodes.sort_by(|a, b| a.path.cmp(&b.path));
    let merged = IndexData {
        app: "telegram-drive".into(),
        version: 2,
        rev: local.rev.max(remote.rev) + 1,
        saved_at: now_ms(),
        nodes,
        meta: merge_meta(&base.meta, &local.meta, &remote.meta),
        discarded: Vec::new(),
        history: Vec::new(),
    };
    (merged, conflicts)
}

/// A channel one side replaced or removed wins over the one both knew. Of two new ones all PCs take
/// the same.
fn merge_channel(
    base: &IndexMeta,
    a: &IndexMeta,
    b: &IndexMeta,
    of: fn(&IndexMeta) -> &Option<ChatRef>,
) -> Option<ChatRef> {
    let key = |m: &IndexMeta| of(m).as_ref().map(ChatRef::key);
    let (ka, kb) = (key(a), key(b));
    let take_b = ka.is_none() || ka == key(base) || (kb.is_some() && kb != key(base) && kb < ka);
    if take_b { of(b) } else { of(a) }.clone()
}

fn merge_meta(base: &IndexMeta, local: &IndexMeta, remote: &IndexMeta) -> IndexMeta {
    // A channel is identified by its id; the most recent rename or detach wins.
    let mut by_channel: HashMap<String, ChannelEntry> = HashMap::new();
    for e in base
        .folders
        .values()
        .chain(remote.folders.values())
        .chain(local.folders.values())
    {
        by_channel
            .entry(format!(
                "{}|{}",
                e.chat.key(),
                if e.title == "Shared" { &e.path } else { "" }
            ))
            .and_modify(|cur| {
                let max_id = cur.last_msg_id.max(e.last_msg_id);
                if e.updated_at >= cur.updated_at {
                    *cur = e.clone();
                }
                cur.last_msg_id = max_id;
            })
            .or_insert_with(|| e.clone());
    }
    let mut entries: Vec<ChannelEntry> = by_channel.into_values().collect();
    entries.sort_by_key(|e| (e.detached, e.updated_at, e.chat.key()));
    let mut folders: BTreeMap<String, ChannelEntry> = BTreeMap::new();
    for e in entries {
        // Two PCs may each have created a channel for the same folder name. The oldest active one
        // stays mapped; files in the other keep working because every part records its own chat.
        folders.entry(key_of(&e.path)).or_insert(e);
    }

    let mut sync_chats = remote.sync_chats.clone();
    for (k, l) in &local.sync_chats {
        sync_chats
            .entry(k.clone())
            .and_modify(|r| {
                let max_id = r.last_msg_id.max(l.last_msg_id);
                if l.updated_at >= r.updated_at {
                    *r = l.clone();
                }
                r.last_msg_id = max_id;
            })
            .or_insert_with(|| l.clone());
    }

    IndexMeta {
        folders,
        sync_chats,
        home: merge_channel(base, local, remote, |m| &m.home).or_else(|| local.home.clone()),
        safety: merge_channel(base, local, remote, |m| &m.safety),
        crypto: local.crypto.clone().or_else(|| remote.crypto.clone()),
        look: DriveLook::newest(local, remote),
        web_op: local.web_op.max(remote.web_op),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(id: i32) -> FilePart {
        FilePart {
            msg_id: id,
            size: 10,
            chat: Some(ChatRef::channel("100", None, None)),
            owned: true,
            encrypted: false,
            copy: None,
            sum: None,
        }
    }

    fn file(path: &str, id: i32, mtime: i64) -> Node {
        Node::file(path, 10, vec![part(id)], mtime)
    }

    fn data(nodes: Vec<Node>) -> IndexData {
        IndexData {
            app: String::new(),
            version: 2,
            rev: 1,
            saved_at: 0,
            nodes,
            meta: IndexMeta::default(),
            discarded: Vec::new(),
            history: Vec::new(),
        }
    }

    fn names(d: &IndexData) -> Vec<&str> {
        d.nodes.iter().map(|n| n.path.as_str()).collect()
    }

    #[test]
    fn two_renames_to_one_name_keep_both_files() {
        let (x, z) = (|p| file(p, 1, 5), |p| file(p, 2, 6));
        let photo = |p| file(p, 3, 7);
        let base = data(vec![x("/x"), z("/z"), Node::dir("/A"), photo("/A/p")]);
        // Here a file went into the folder. The other PC renamed it and moved another file to that name.
        let here = data(vec![
            z("/z"),
            Node::dir("/A"),
            photo("/A/p"),
            x("/A/f"),
            file("/x", 4, 8),
        ]);
        let there = data(vec![x("/x"), Node::dir("/B"), photo("/B/p"), z("/B/f")]);
        for (a, b) in [(&here, &there), (&there, &here)] {
            let (m, _) = merge_indices(&base, a, b);
            for id in 1..=4 {
                let tag = part(id).tag();
                let there = m.nodes.iter().any(|n| n.parts.iter().any(|p| p.tag() == tag));
                assert!(there, "file {id} is lost: {:?}", names(&m));
            }
        }
    }

    #[test]
    fn two_deleted_files_with_one_name_both_stay_in_the_trash() {
        let old = |id, from: &str| Node {
            trashed_from: Some(from.into()),
            trashed_at: Some(now_ms()),
            replaced: true,
            ..file("/.Trash/a.txt", id, id as i64)
        };
        let base = data(vec![Node::dir("/.Trash")]);
        let here = data(vec![Node::dir("/.Trash"), old(1, "/a.txt")]);
        let there = data(vec![Node::dir("/.Trash"), old(2, "/Work/a.txt")]);
        let (m, conflicts) = merge_indices(&base, &here, &there);
        assert!(conflicts.is_empty());
        let mut s = IndexStore::in_memory();
        s.replace_all(m);
        s.expire_versions(now_ms() - 1000, 10).unwrap();
        let kept: Vec<Option<String>> = s
            .list(TRASH_ROOT)
            .into_iter()
            .inspect(|n| assert!(n.trashed_at.is_some()))
            .map(|n| n.trashed_from)
            .collect();
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(Option::is_some));
    }

    #[test]
    fn a_file_makes_room_for_a_folder_with_the_same_name() {
        let base = data(vec![Node::dir("/A"), file("/A/f", 1, 5)]);
        let here = data(vec![file("/A", 2, 6)]);
        let there = data(vec![Node::dir("/A"), file("/A/f", 3, 9)]);
        let (m, conflicts) = merge_indices(&base, &here, &there);
        assert_eq!(names(&m), ["/A", "/A (conflict copy)", "/A/f"]);
        assert!(m.nodes[0].is_dir());
        assert_eq!(conflicts.len(), 1);
    }

    #[test]
    fn survives_reopen_and_ignores_letter_case() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drive.db");
        {
            let mut s = IndexStore::open(DriveDb::open(&path).unwrap(), None).unwrap();
            s.mkdir("/Photos").unwrap();
            s.put_file(file("/Photos/cat.png", 42, 5)).unwrap();
            s.flush().unwrap();
            s.move_node("/Photos", "/Pictures", false).unwrap();
            s.flush().unwrap();
        }
        let s = IndexStore::open(DriveDb::open(&path).unwrap(), None).unwrap();
        assert!(s.get("/Photos").is_none());
        assert!(s.get("/pictures/CAT.PNG").is_some());
        assert_eq!((s.stats().files, s.stats().folders), (1, 1));
        assert!(s.is_part_referenced(&part(42).tag()));
    }

    #[test]
    fn imports_a_legacy_index_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let json = dir.path().join("index.json");
        std::fs::write(
            &json,
            r#"{"app":"telegram-drive","version":1,"rev":9,"saved_at":1,"nodes":[
                {"path":"/","type":"dir","mtime":1,"ctime":1},
                {"path":"/New folder","type":"dir","mtime":1,"ctime":1},
                {"path":"/New folder/a.pdf","type":"file","size":45,"mtime":2,"ctime":2,
                 "parts":[{"msg_id":3,"size":45,"chat":{"type":"channel","id":"77","access_hash":5},"owned":true}]}],
                "meta":{"tombstones":{"/x":1},"folders":{"/new folder":{"path":"/New folder","title":"New folder",
                 "chat":{"type":"channel","id":"77","access_hash":5},"updated_at":1}}}}"#,
        )
        .unwrap();
        let db = DriveDb::open(&dir.path().join("drive.db")).unwrap();
        let s = IndexStore::open(db.clone(), Some(&json)).unwrap();
        assert_eq!(s.get("/New folder/a.pdf").unwrap().parts[0].msg_id, 3);
        assert_eq!(s.meta().folders.len(), 1);
        assert!(!json.exists() && dir.path().join("index.json.migrated").exists());
        drop(s);
        assert_eq!(IndexStore::open(db, Some(&json)).unwrap().stats().files, 1);
    }

    #[test]
    fn copy_onto_itself_is_refused_and_keeps_the_file() {
        let mut s = IndexStore::in_memory();
        s.put_file(file("/a.txt", 1, 1)).unwrap();
        assert!(s.copy_node("/a.txt", "/A.TXT", true).is_err());
        assert!(s.get("/a.txt").is_some());
        // Changing only the letter case is a real rename.
        s.move_node("/a.txt", "/A.txt", true).unwrap();
        assert_eq!(s.get("/a.txt").unwrap().path, "/A.txt");
        assert_eq!(s.stats().files, 1);
    }

    #[test]
    fn a_folder_cannot_swallow_itself_or_its_parent() {
        let mut s = IndexStore::in_memory();
        s.mkdirp("/a/b").unwrap();
        assert!(s.move_node("/a", "/a/b/c", true).is_err());
        assert!(s.copy_node("/a", "/a/b/c", true).is_err());
        assert!(s.move_node("/a/b", "/a", true).is_err());
        assert!(s.get("/a/b").is_some());
    }

    #[test]
    fn message_references_follow_copies_and_holds() {
        let mut s = IndexStore::in_memory();
        let tag = part(1).tag();
        s.put_file(file("/a", 1, 1)).unwrap();
        s.copy_node("/a", "/b", false).unwrap();
        s.remove("/a").unwrap();
        assert!(s.is_part_referenced(&tag));
        s.hold(&part(1));
        s.remove("/b").unwrap();
        assert!(s.is_part_referenced(&tag));
        s.release(&part(1));
        assert!(!s.is_part_referenced(&tag));
    }

    #[test]
    fn a_pending_upload_follows_renames_and_commits_to_the_new_name() {
        let mut s = IndexStore::in_memory();
        s.mkdir("/Docs").unwrap();
        let mut n = Node::file("/Docs/draft.txt", 10, vec![], 1);
        n.pending = Some("job".into());
        s.put_file(n).unwrap();
        s.move_node("/Docs/draft.txt", "/Docs/final.txt", false).unwrap();
        s.move_node("/Docs", "/Papers", false).unwrap();
        assert_eq!(s.waiting_for("job"), ["/Papers/final.txt"]);
        assert_eq!(s.commit_job("job", &[part(5)]), 1);
        assert_eq!(s.get("/Papers/final.txt").unwrap().parts, [part(5)]);
        assert!(s.get("/Docs/draft.txt").is_none());
        assert!(s.waiting_for("job").is_empty());
    }

    #[test]
    fn trash_restores_to_the_original_folder() {
        let mut s = IndexStore::in_memory();
        s.mkdirp("/Docs/2026").unwrap();
        s.put_file(file("/Docs/2026/a.txt", 1, 1)).unwrap();
        let t = s.trash("/Docs/2026/a.txt").unwrap();
        assert_eq!((s.stats().files, s.stats().trash_files), (0, 1));
        s.remove("/Docs").unwrap();
        assert_eq!(s.untrash(&t).unwrap(), "/Docs/2026/a.txt");
        assert_eq!((s.stats().files, s.stats().trash_files), (1, 0));
        assert!(s.get("/Docs/2026/a.txt").unwrap().trashed_from.is_none());
    }

    #[test]
    fn merge_combines_both_sides() {
        let base = data(vec![Node::dir("/D"), file("/D/a", 1, 1), file("/D/b", 2, 1)]);
        let local = data(vec![Node::dir("/D"), file("/D/b", 2, 1), file("/D/l", 3, 2)]);
        let remote = data(vec![
            Node::dir("/D"),
            file("/D/a", 1, 1),
            file("/D/b", 2, 1),
            file("/D/r", 4, 2),
        ]);
        let (m, c) = merge_indices(&base, &local, &remote);
        assert_eq!(names(&m), ["/D", "/D/b", "/D/l", "/D/r"]);
        assert!(c.is_empty());
    }

    #[test]
    fn merge_keeps_both_edits_and_prefers_edit_over_delete() {
        let base = data(vec![Node::dir("/D"), file("/D/a.txt", 1, 1), file("/D/b", 2, 1)]);
        let local = data(vec![Node::dir("/D"), file("/D/a.txt", 10, 5)]);
        let remote = data(vec![Node::dir("/D"), file("/D/a.txt", 11, 9), file("/D/b", 12, 9)]);
        let (m, c) = merge_indices(&base, &local, &remote);
        assert_eq!(names(&m), ["/D", "/D/a (conflict copy).txt", "/D/a.txt", "/D/b"]);
        assert_eq!(m.nodes[2].parts[0].msg_id, 11);
        assert_eq!(m.nodes[1].parts[0].msg_id, 10);
        assert_eq!(c.len(), 1);

        // The other PC deleted the folder while a file in it was edited here.
        let local = data(vec![Node::dir("/D"), file("/D/a.txt", 10, 5)]);
        let (m, _) = merge_indices(&base, &local, &data(vec![]));
        assert_eq!(names(&m), ["/D", "/D/a.txt"]);
    }

    #[test]
    fn export_keeps_the_synced_version_of_a_file_being_replaced() {
        let mut s = IndexStore::in_memory();
        s.put_file(file("/a", 1, 1)).unwrap();
        let base = s.export(None);
        let mut n = Node::file("/a", 99, vec![], 7);
        n.pending = Some("j".into());
        s.put_file(n).unwrap();
        let mut n = Node::file("/new", 5, vec![], 7);
        n.pending = Some("k".into());
        s.put_file(n).unwrap();
        let out = s.export(Some(&base));
        assert_eq!(names(&out), ["/a"]);
        assert_eq!(out.nodes[0].parts, [part(1)]);
    }

    #[test]
    fn changes_follow_a_rename_made_on_the_other_pc() {
        let base = data(vec![
            Node::dir("/Trip"),
            file("/Trip/a.jpg", 1, 1),
            file("/Trip/b.jpg", 2, 1),
            file("/note.txt", 3, 1),
        ]);
        // Here: the folder and the note got new names. There: a new picture, an edit and a deletion.
        let local = data(vec![
            Node::dir("/Italy"),
            file("/Italy/a.jpg", 1, 1),
            file("/Italy/b.jpg", 2, 1),
            file("/plan.txt", 3, 1),
        ]);
        let remote = data(vec![
            Node::dir("/Trip"),
            file("/Trip/a.jpg", 1, 1),
            file("/Trip/c.jpg", 4, 2),
            file("/note.txt", 5, 9),
        ]);
        for (l, r) in [(&local, &remote), (&remote, &local)] {
            let (m, c) = merge_indices(&base, l, r);
            assert_eq!(names(&m), ["/Italy", "/Italy/a.jpg", "/Italy/c.jpg", "/plan.txt"]);
            assert_eq!(m.nodes[3].parts[0].msg_id, 5);
            assert!(c.is_empty());
        }
    }

    #[test]
    fn a_rename_never_loses_to_a_deletion_or_another_rename() {
        let base = data(vec![file("/a", 1, 1), file("/b", 2, 1)]);
        let local = data(vec![file("/a2", 1, 1), file("/b", 2, 1)]);
        let (m, _) = merge_indices(&base, &local, &data(vec![file("/b", 2, 1)]));
        assert_eq!(names(&m), ["/a2", "/b"]);
        let (m, _) = merge_indices(&base, &local, &data(vec![file("/a3", 1, 1), file("/b", 2, 1)]));
        assert_eq!(names(&m), ["/a2", "/a3", "/b"]);
        // An edit there must not vanish into the Trash here.
        let mut gone = file("/.Trash/a", 1, 1);
        gone.trashed_from = Some("/a".into());
        let local = data(vec![Node::dir("/.Trash"), gone, file("/b", 2, 1)]);
        let (m, _) = merge_indices(&base, &local, &data(vec![file("/a", 9, 5), file("/b", 2, 1)]));
        assert!(names(&m).contains(&"/a"));
    }

    #[test]
    fn older_versions_are_kept_swapped_and_expire() {
        let mut s = IndexStore::in_memory();
        s.put_file(file("/a.txt", 1, 1)).unwrap();
        assert!(s.keep_version("/a.txt", "/a.txt", None).unwrap());
        s.put_file(file("/a.txt", 2, 2)).unwrap();
        assert!(
            !s.keep_version("/a.txt", "/a.txt", None).unwrap(),
            "only one per minute"
        );
        let old = s.versions("/A.TXT");
        assert_eq!(old[0].parts, [part(1)]);

        // Restoring swaps the two contents.
        assert_eq!(s.untrash(&old[0].path).unwrap(), "/a.txt");
        assert_eq!(s.get("/a.txt").unwrap().parts, [part(1)]);
        let old = s.versions("/a.txt");
        assert_eq!((old.len(), &old[0].parts[0]), (1, &part(2)));

        assert!(s.expire_versions(0, 10).unwrap().parts.is_empty());
        assert_eq!(s.expire_versions(now_ms() + 1, 10).unwrap().parts, [part(2)]);
        assert!(s.versions("/a.txt").is_empty());
    }
}
