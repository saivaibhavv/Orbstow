use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{TdError, TdResult};
use crate::util::{key_of, norm_path, now_ms, parent_of, write_atomic_utf8};

const TOMBSTONE_TTL_MS: i64 = 30 * 24 * 3600 * 1000;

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
}

impl ChatRef {
    pub fn channel(id: impl Into<String>, title: Option<String>, access_hash: Option<i64>) -> Self {
        Self {
            chat_type: ChatType::Channel,
            id: id.into(),
            access_hash,
            title,
        }
    }

    pub fn key(&self) -> String {
        match self.chat_type {
            ChatType::SelfChat => "self".to_string(),
            ChatType::Channel => format!("c{}", self.id),
            ChatType::Chat => format!("g{}", self.id),
            ChatType::User => format!("u{}", self.id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePart {
    pub msg_id: i32,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatRef>,
    /// True when this app uploaded the message (safe to delete when orphaned).
    #[serde(default)]
    pub owned: bool,
    /// True if stored encrypted with AES-256-GCM.
    #[serde(default)]
    pub encrypted: bool,
}

impl FilePart {
    pub fn tag(&self) -> String {
        match &self.chat {
            Some(c) => format!("{}:{}", c.key(), self.msg_id),
            None => format!("tdc:{}", self.msg_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.kind == NodeKind::Dir
    }
}

/// Maps a top-level folder in the drive (e.g. `/Photos`) to a private Telegram channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelEntry {
    pub path: String,
    pub title: String,
    pub chat: ChatRef,
    #[serde(default)]
    pub last_msg_id: i32,
    /// When true, the folder was detached from the drive; the Telegram channel and files stay safe.
    #[serde(default)]
    pub detached: bool,
    pub updated_at: i64,
}

/// Sync state for an imported Telegram dialog (Saved Messages, group, channel).
#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexMeta {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tombstones: BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<String, ChannelEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sync_chats: BTreeMap<String, SyncChatEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crypto: Option<crate::crypto::CryptoMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexData {
    pub app: String,
    pub version: u32,
    pub rev: u64,
    pub saved_at: i64,
    pub nodes: Vec<Node>,
    pub meta: IndexMeta,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexStats {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub multipart_files: u64,
    pub total_parts: u64,
    pub active_channels: u64,
    pub detached_channels: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelStorageStat {
    pub folder: String,
    pub title: String,
    pub files: u64,
    pub bytes: u64,
    pub parts: u64,
    pub detached: bool,
}

#[derive(Debug)]
pub struct IndexStore {
    file: PathBuf,
    nodes: HashMap<String, Node>,
    children: HashMap<String, HashSet<String>>,
    pub rev: u64,
    pub meta: IndexMeta,
    dirty: bool,
}

impl IndexStore {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        let mut s = Self {
            file: file.into(),
            nodes: HashMap::new(),
            children: HashMap::new(),
            rev: 0,
            meta: IndexMeta::default(),
            dirty: false,
        };
        s.reset();
        s
    }

    pub fn file_path(&self) -> &Path {
        &self.file
    }

    pub fn reset(&mut self) {
        self.nodes.clear();
        self.children.clear();
        self.meta = IndexMeta::default();
        self.rev = 0;
        let now = now_ms();
        self.nodes.insert(
            "/".to_string(),
            Node {
                path: "/".to_string(),
                kind: NodeKind::Dir,
                size: 0,
                parts: Vec::new(),
                mtime: now,
                ctime: now,
            },
        );
        self.children.insert("/".to_string(), HashSet::new());
    }

    pub fn load(&mut self) -> bool {
        let Ok(raw) = std::fs::read_to_string(&self.file) else {
            return false;
        };
        let Ok(data) = serde_json::from_str::<IndexData>(&raw) else {
            return false;
        };
        self.from_data(data);
        true
    }

    pub fn from_data(&mut self, data: IndexData) {
        self.reset();
        self.rev = data.rev;
        self.meta = data.meta;
        let mut sorted = data.nodes;
        sorted.sort_by_key(|n| n.path.len());
        for node in sorted {
            if node.path == "/" {
                continue;
            }
            self.insert_raw(node);
        }
        self.dirty = false;
    }

    pub fn to_data(&self) -> IndexData {
        let mut nodes: Vec<Node> = self.nodes.values().cloned().collect();
        nodes.sort_by(|a, b| a.path.cmp(&b.path));
        IndexData {
            app: "telegram-drive".to_string(),
            version: 1,
            rev: self.rev,
            saved_at: now_ms(),
            nodes,
            meta: self.meta.clone(),
        }
    }

    pub fn save_now(&mut self) -> TdResult<()> {
        let data = self.to_data();
        let json = serde_json::to_string_pretty(&data)?;
        write_atomic_utf8(&self.file, &json)?;
        self.dirty = false;
        Ok(())
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_changed(&mut self) {
        self.rev += 1;
        self.dirty = true;
    }

    fn insert_raw(&mut self, node: Node) {
        let n = norm_path(&node.path);
        let k = key_of(&n);
        let p = parent_of(&n);
        let pk = key_of(&p);
        if !self.nodes.contains_key(&pk) {
            let _ = self.mkdirp_inner(&p, true);
        }
        let is_dir = node.is_dir();
        let mut stored = node;
        stored.path = n;
        self.nodes.insert(k.clone(), stored);
        self.children.entry(pk).or_default().insert(k.clone());
        if is_dir {
            self.children.entry(k).or_default();
        }
    }

    pub fn get(&self, p: &str) -> Option<&Node> {
        self.nodes.get(&key_of(p))
    }

    pub fn get_mut(&mut self, p: &str) -> Option<&mut Node> {
        self.nodes.get_mut(&key_of(p))
    }

    pub fn list(&self, p: &str) -> Vec<Node> {
        let Some(keys) = self.children.get(&key_of(p)) else {
            return Vec::new();
        };
        let mut out: Vec<Node> = keys
            .iter()
            .filter_map(|k| self.nodes.get(k).cloned())
            .collect();
        out.sort_by(|a, b| {
            // Folders first, then case-insensitive name
            b.is_dir()
                .cmp(&a.is_dir())
                .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
        });
        out
    }

    pub fn all_nodes(&self) -> Vec<Node> {
        let mut out: Vec<Node> = self.nodes.values().cloned().collect();
        out.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
        out
    }

    pub fn search(&self, query: &str) -> Vec<Node> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<Node> = self
            .nodes
            .values()
            .filter(|n| n.path != "/" && n.path.to_lowercase().contains(&q))
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.is_dir()
                .cmp(&a.is_dir())
                .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
        });
        out
    }

    fn mkdirp_inner(&mut self, p: &str, silent: bool) -> TdResult<Node> {
        let n = norm_path(p);
        if n == "/" {
            return Ok(self.nodes.get("/").unwrap().clone());
        }
        if let Some(existing) = self.get(&n) {
            if !existing.is_dir() {
                return Err(TdError::NotDirectory(n));
            }
            return Ok(existing.clone());
        }
        let parent = parent_of(&n);
        let _ = self.mkdirp_inner(&parent, true)?;
        let now = now_ms();
        let node = Node {
            path: n.clone(),
            kind: NodeKind::Dir,
            size: 0,
            parts: Vec::new(),
            mtime: now,
            ctime: now,
        };
        self.insert_raw(node.clone());
        self.meta.tombstones.remove(&key_of(&n));
        if silent {
            self.rev += 1;
        } else {
            self.mark_changed();
        }
        Ok(node)
    }

    pub fn mkdirp(&mut self, p: &str) -> TdResult<Node> {
        self.mkdirp_inner(p, false)
    }

    pub fn mkdir(&mut self, p: &str) -> TdResult<Node> {
        let n = norm_path(p);
        if self.get(&n).is_some() {
            return Err(TdError::AlreadyExists(n));
        }
        let parent = parent_of(&n);
        match self.get(&parent) {
            Some(node) if node.is_dir() => {}
            _ => return Err(TdError::NotFound(parent)),
        }
        let node = self.mkdirp_inner(&n, true)?;
        self.mark_changed();
        Ok(node)
    }

    /// Inserts or replaces a file node and returns any previous parts (for delayed orphan cleanup).
    pub fn put_file(
        &mut self,
        p: &str,
        size: u64,
        parts: Vec<FilePart>,
        mtime: Option<i64>,
    ) -> TdResult<Vec<FilePart>> {
        let n = norm_path(p);
        let parent = parent_of(&n);
        match self.get(&parent) {
            Some(node) if node.is_dir() => {}
            _ => return Err(TdError::NotFound(parent)),
        }
        let old = self.get(&n).cloned();
        if let Some(ref o) = old {
            if o.is_dir() {
                return Err(TdError::IsDirectory(n));
            }
        }
        let now = now_ms();
        let node = Node {
            path: old.as_ref().map(|o| o.path.clone()).unwrap_or_else(|| n.clone()),
            kind: NodeKind::File,
            size,
            parts,
            mtime: mtime.unwrap_or(now),
            ctime: old.as_ref().map(|o| o.ctime).unwrap_or(now),
        };
        self.insert_raw(node);
        self.meta.tombstones.remove(&key_of(&n));
        self.mark_changed();
        Ok(old.map(|o| o.parts).unwrap_or_default())
    }

    /// Recursively removes a file or folder and returns all removed Telegram message parts.
    pub fn remove(&mut self, p: &str) -> TdResult<Vec<FilePart>> {
        let k = key_of(p);
        if k == "/" {
            return Err(TdError::PermissionDenied("Cannot delete root directory".into()));
        }
        let node = self.nodes.get(&k).cloned().ok_or_else(|| TdError::NotFound(norm_path(p)))?;
        let now = now_ms();
        let mut removed_parts = Vec::new();
        let mut stack = vec![k.clone()];
        while let Some(cur_key) = stack.pop() {
            if let Some(cur) = self.nodes.remove(&cur_key) {
                if cur.is_dir() {
                    if let Some(ch) = self.children.remove(&cur_key) {
                        stack.extend(ch);
                    }
                } else {
                    removed_parts.extend(cur.parts);
                }
                self.meta.tombstones.insert(cur_key, now);
            }
        }
        if let Some(parent_children) = self.children.get_mut(&key_of(&parent_of(&node.path))) {
            parent_children.remove(&k);
        }
        self.mark_changed();
        Ok(removed_parts)
    }

    /// Moves/renames a file or folder purely in the index (zero re-upload).
    pub fn move_node(&mut self, from: &str, to: &str, overwrite: bool) -> TdResult<Vec<FilePart>> {
        let src = self.get(from).cloned().ok_or_else(|| TdError::NotFound(norm_path(from)))?;
        let dst = norm_path(to);
        if key_of(&dst) == key_of(from) && src.path == dst {
            return Ok(Vec::new());
        }
        let from_k = key_of(from);
        let dst_k = key_of(&dst);
        if dst_k != from_k && format!("{dst_k}/").starts_with(&format!("{from_k}/")) {
            return Err(TdError::InvalidInput("Cannot move a folder into itself".into()));
        }
        let parent = parent_of(&dst);
        match self.get(&parent) {
            Some(node) if node.is_dir() => {}
            _ => return Err(TdError::NotFound(parent)),
        }
        let mut removed = Vec::new();
        if self.get(&dst).is_some() && dst_k != from_k {
            if !overwrite {
                return Err(TdError::AlreadyExists(dst));
            }
            removed = self.remove(&dst)?;
        }

        // Collect subtree (parent before children)
        let mut items = Vec::new();
        let mut queue = vec![from_k.clone()];
        while let Some(ck) = queue.pop() {
            if let Some(nd) = self.nodes.get(&ck).cloned() {
                if nd.is_dir() {
                    if let Some(ch) = self.children.get(&ck) {
                        queue.extend(ch.iter().cloned());
                    }
                }
                items.push(nd);
            }
        }
        items.sort_by_key(|n| n.path.len());

        let now = now_ms();
        for nd in &items {
            let k = key_of(&nd.path);
            self.nodes.remove(&k);
            self.children.remove(&k);
            self.meta.tombstones.insert(k, now);
        }
        if let Some(pch) = self.children.get_mut(&key_of(&parent_of(&src.path))) {
            pch.remove(&from_k);
        }

        let src_len = src.path.len();
        for mut nd in items {
            let suffix = &nd.path[src_len..];
            nd.path = format!("{dst}{suffix}");
            self.meta.tombstones.remove(&key_of(&nd.path));
            self.insert_raw(nd);
        }
        self.mark_changed();
        Ok(removed)
    }

    /// Copies a file or folder in the index, sharing the same Telegram message parts (instant, zero re-upload).
    pub fn copy_node(&mut self, from: &str, to: &str, overwrite: bool) -> TdResult<Vec<FilePart>> {
        let src = self.get(from).cloned().ok_or_else(|| TdError::NotFound(norm_path(from)))?;
        let dst = norm_path(to);
        let mut removed = Vec::new();
        if self.get(&dst).is_some() {
            if !overwrite {
                return Err(TdError::AlreadyExists(dst));
            }
            removed = self.remove(&dst)?;
        }
        let mut items = Vec::new();
        let mut queue = vec![key_of(from)];
        while let Some(ck) = queue.pop() {
            if let Some(nd) = self.nodes.get(&ck).cloned() {
                if nd.is_dir() {
                    if let Some(ch) = self.children.get(&ck) {
                        queue.extend(ch.iter().cloned());
                    }
                }
                items.push(nd);
            }
        }
        items.sort_by_key(|n| n.path.len());
        let src_len = src.path.len();
        for mut nd in items {
            let suffix = &nd.path[src_len..];
            nd.path = format!("{dst}{suffix}");
            self.meta.tombstones.remove(&key_of(&nd.path));
            self.insert_raw(nd);
        }
        self.mark_changed();
        Ok(removed)
    }

    pub fn stats(&self) -> IndexStats {
        let mut st = IndexStats::default();
        for node in self.nodes.values() {
            if node.path == "/" {
                continue;
            }
            if node.is_dir() {
                st.folders += 1;
            } else {
                st.files += 1;
                st.bytes += node.size;
                st.total_parts += node.parts.len() as u64;
                if node.parts.len() > 1 {
                    st.multipart_files += 1;
                }
            }
        }
        for entry in self.meta.folders.values() {
            if entry.detached {
                st.detached_channels += 1;
            } else {
                st.active_channels += 1;
            }
        }
        st
    }

    pub fn channel_stats(&self) -> Vec<ChannelStorageStat> {
        let mut out = Vec::new();
        for entry in self.meta.folders.values() {
            let prefix = key_of(&entry.path);
            let prefix_slash = format!("{prefix}/");
            let mut files = 0u64;
            let mut bytes = 0u64;
            let mut parts = 0u64;
            for node in self.nodes.values() {
                if node.is_dir() {
                    continue;
                }
                let nk = key_of(&node.path);
                if nk.starts_with(&prefix_slash) {
                    files += 1;
                    bytes += node.size;
                    parts += node.parts.len() as u64;
                }
            }
            out.push(ChannelStorageStat {
                folder: entry.path.clone(),
                title: entry.title.clone(),
                files,
                bytes,
                parts,
                detached: entry.detached,
            });
        }
        out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.title.cmp(&b.title)));
        out
    }

    /// Returns true if the given Telegram message part tag is still referenced by any file node.
    pub fn is_part_referenced(&self, tag: &str) -> bool {
        self.nodes.values().any(|n| {
            !n.is_dir() && n.parts.iter().any(|p| p.tag() == tag)
        })
    }

    /// Collects all known message part tags for duplicate-free sync imports.
    pub fn known_part_tags(&self) -> HashSet<String> {
        let mut set = HashSet::new();
        for n in self.nodes.values() {
            if !n.is_dir() {
                for p in &n.parts {
                    set.insert(p.tag());
                }
            }
        }
        set
    }

    /// Finds a non-colliding path like `/dir/file (2).ext`.
    pub fn free_path(&self, desired: &str) -> String {
        let n = norm_path(desired);
        if self.get(&n).is_none() {
            return n;
        }
        let parent = parent_of(&n);
        let base = crate::util::base_of(&n);
        let (stem, ext) = match base.rfind('.') {
            Some(i) if i > 0 => (&base[..i], &base[i..]),
            _ => (base.as_str(), ""),
        };
        for i in 2..10_000 {
            let candidate = if parent == "/" {
                format!("/{stem} ({i}){ext}")
            } else {
                format!("{parent}/{stem} ({i}){ext}")
            };
            if self.get(&candidate).is_none() {
                return candidate;
            }
        }
        format!("{desired}_{}", now_ms())
    }
}

fn node_sig(n: Option<&Node>) -> Option<String> {
    n.map(|x| {
        if x.is_dir() {
            "d".to_string()
        } else {
            serde_json::to_string(&(x.size, &x.parts, x.mtime)).unwrap_or_default()
        }
    })
}

/// Three-way merge between `base`, `local`, and `remote` indices for multi-PC synchronization.
pub fn merge_indices(
    base: Option<&IndexData>,
    local: &IndexData,
    remote: &IndexData,
) -> (IndexData, bool) {
    let to_map = |d: Option<&IndexData>| -> HashMap<String, Node> {
        d.map(|x| {
            x.nodes
                .iter()
                .filter(|n| n.path != "/")
                .map(|n| (key_of(&n.path), n.clone()))
                .collect()
        })
        .unwrap_or_default()
    };

    let b = to_map(base);
    let l = to_map(Some(local));
    let r = to_map(Some(remote));
    let mut keys: HashSet<String> = HashSet::new();
    keys.extend(l.keys().cloned());
    keys.extend(r.keys().cloned());

    let now = now_ms();
    let mut tombstones: BTreeMap<String, i64> = BTreeMap::new();
    for src in [&local.meta.tombstones, &remote.meta.tombstones] {
        for (k, &ts) in src {
            if now - ts <= TOMBSTONE_TTL_MS {
                tombstones
                    .entry(k.clone())
                    .and_modify(|e| *e = (*e).max(ts))
                    .or_insert(ts);
            }
        }
    }

    let mut merged_nodes = Vec::new();
    if let Some(root) = local.nodes.iter().find(|n| n.path == "/") {
        merged_nodes.push(root.clone());
    } else {
        merged_nodes.push(Node {
            path: "/".into(),
            kind: NodeKind::Dir,
            size: 0,
            parts: Vec::new(),
            mtime: now,
            ctime: now,
        });
    }

    let mut equal_to_remote = true;
    for k in keys {
        let nb = b.get(&k);
        let nl = l.get(&k);
        let nr = r.get(&k);
        let sb = node_sig(nb);
        let sl = node_sig(nl);
        let sr = node_sig(nr);

        let chosen = if sl == sr {
            nl.or(nr).cloned()
        } else if sl == sb {
            // Only remote changed
            nr.cloned()
        } else if sr == sb {
            // Only local changed
            equal_to_remote = false;
            nl.cloned()
        } else {
            // Conflict: newer mtime wins, prefer local on tie
            let mt_l = nl.map(|x| x.mtime).unwrap_or(-1);
            let mt_r = nr.map(|x| x.mtime).unwrap_or(-1);
            if mt_r > mt_l {
                nr.cloned()
            } else {
                equal_to_remote = false;
                nl.cloned()
            }
        };

        if let Some(node) = chosen {
            let tomb_at = tombstones.get(&k).copied().unwrap_or(0);
            if tomb_at > node.mtime && !node.is_dir() {
                continue;
            }
            merged_nodes.push(node);
        }
    }

    // Merge folder-to-channel mapping by channel ID (latest updated_at wins, max last_msg_id)
    let mut by_channel: HashMap<String, ChannelEntry> = HashMap::new();
    for side in [
        base.map(|x| &x.meta.folders),
        Some(&remote.meta.folders),
        Some(&local.meta.folders),
    ]
    .into_iter()
    .flatten()
    {
        for entry in side.values() {
            let id = entry.chat.id.clone();
            by_channel
                .entry(id)
                .and_modify(|cur| {
                    let max_id = cur.last_msg_id.max(entry.last_msg_id);
                    if entry.updated_at >= cur.updated_at {
                        *cur = entry.clone();
                    }
                    cur.last_msg_id = max_id;
                })
                .or_insert_with(|| entry.clone());
        }
    }
    let mut folders = BTreeMap::new();
    for entry in by_channel.into_values() {
        folders.insert(key_of(&entry.path), entry);
    }

    // Merge sync_chats
    let mut sync_chats = BTreeMap::new();
    let mut chat_keys: HashSet<String> = HashSet::new();
    chat_keys.extend(local.meta.sync_chats.keys().cloned());
    chat_keys.extend(remote.meta.sync_chats.keys().cloned());
    for ck in chat_keys {
        let cl = local.meta.sync_chats.get(&ck);
        let cr = remote.meta.sync_chats.get(&ck);
        let cb = base.and_then(|x| x.meta.sync_chats.get(&ck));
        let mut chosen = match (cl, cr) {
            (Some(l), Some(r)) if l.updated_at >= r.updated_at => l.clone(),
            (_, Some(r)) => r.clone(),
            (Some(l), None) => l.clone(),
            (None, None) => continue,
        };
        chosen.last_msg_id = cl
            .map(|x| x.last_msg_id)
            .unwrap_or(0)
            .max(cr.map(|x| x.last_msg_id).unwrap_or(0))
            .max(cb.map(|x| x.last_msg_id).unwrap_or(0));
        sync_chats.insert(ck, chosen);
    }

    let crypto = match (&local.meta.crypto, &remote.meta.crypto) {
        (Some(l), Some(r)) => Some(if l.updated_at >= r.updated_at { l.clone() } else { r.clone() }),
        (Some(l), None) => Some(l.clone()),
        (None, Some(r)) => Some(r.clone()),
        (None, None) => None,
    };

    merged_nodes.sort_by(|a, b| a.path.cmp(&b.path));
    let merged = IndexData {
        app: "telegram-drive".to_string(),
        version: 1,
        rev: local.rev.max(remote.rev) + 1,
        saved_at: now,
        nodes: merged_nodes,
        meta: IndexMeta {
            tombstones,
            folders,
            sync_chats,
            crypto,
        },
    };
    (merged, equal_to_remote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_crud_move_copy_and_atomic_save() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("index.json");
        let mut store = IndexStore::new(&file);
        store.mkdir("/Photos").unwrap();
        let part = FilePart {
            msg_id: 42,
            size: 1024,
            chat: Some(ChatRef::channel("100", Some("Photos".into()), None)),
            owned: true,
            encrypted: false,
        };
        store.put_file("/Photos/cat.png", 1024, vec![part.clone()], None).unwrap();
        assert!(store.get("/photos/CAT.PNG").is_some()); // Windows case-insensitivity

        store.copy_node("/Photos/cat.png", "/Photos/cat-copy.png", false).unwrap();
        assert_eq!(store.list("/Photos").len(), 2);

        store.move_node("/Photos", "/Pictures", false).unwrap();
        assert!(store.get("/Photos").is_none());
        assert!(store.get("/Pictures/cat.png").is_some());

        store.save_now().unwrap();
        let mut reloaded = IndexStore::new(&file);
        assert!(reloaded.load());
        assert_eq!(reloaded.stats().files, 2);
        assert_eq!(reloaded.stats().folders, 1);
    }

    #[test]
    fn three_way_merge_keeps_both_sides_and_deletions() {
        let dir = tempfile::tempdir().unwrap();
        let mut base = IndexStore::new(dir.path().join("b.json"));
        base.mkdir("/Docs").unwrap();
        base.put_file("/Docs/a.txt", 10, vec![], Some(100)).unwrap();
        base.put_file("/Docs/b.txt", 20, vec![], Some(100)).unwrap();
        let base_data = base.to_data();

        let mut local = IndexStore::new(dir.path().join("l.json"));
        local.from_data(base_data.clone());
        local.remove("/Docs/a.txt").unwrap(); // local deleted a.txt
        local.put_file("/Docs/local.txt", 5, vec![], Some(200)).unwrap();

        let mut remote = IndexStore::new(dir.path().join("r.json"));
        remote.from_data(base_data.clone());
        remote.put_file("/Docs/remote.txt", 7, vec![], Some(250)).unwrap();

        let (merged, _) = merge_indices(Some(&base_data), &local.to_data(), &remote.to_data());
        let mut out = IndexStore::new(dir.path().join("m.json"));
        out.from_data(merged);
        assert!(out.get("/Docs/a.txt").is_none());
        assert!(out.get("/Docs/b.txt").is_some());
        assert!(out.get("/Docs/local.txt").is_some());
        assert!(out.get("/Docs/remote.txt").is_some());
    }
}
