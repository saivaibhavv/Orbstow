//! Folders of this PC that are backed up to a drive.
//!
//! One way only: the PC is the original and the drive holds the backup. What is deleted on the PC
//! stays in the backup unless the user wants it otherwise, and then it goes to the Trash. A file
//! is up to date when size and time are the same, so nothing is sent again after a new start, on
//! a new installation, or when a folder is added a second time. Only what this PC has sent is ever
//! moved or deleted there.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{stream, StreamExt};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::drive::DriveRuntime;
use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::index::{FilePart, IndexStore, Node};
use crate::util::{
    is_in_trash, is_system_file, is_system_path, is_temp_name, join_path, key_of, local_ms, mtime_ms, norm_path,
    safe_windows_name, write_atomic_bytes, TRASH_ROOT,
};

/// Every folder is compared completely this often. Changes are noticed at once as well.
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// Folders that cannot be watched, for example on a network drive or a memory stick.
const CHECK_UNWATCHED: Duration = Duration::from_secs(2 * 60);
const CHECK_MISSING: Duration = Duration::from_secs(30);
/// Programs save in several steps, so a change is looked at after this pause.
const SETTLE: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(20);
/// A file must have been left alone this long, a large one longer.
const REST_MS: i64 = 2_000;
const REST_LARGE_MS: i64 = 60_000;
const LARGE: u64 = 100 * 1024 * 1024;
/// Files wait on this PC's disk until they are sent, so only some are prepared ahead.
const AHEAD_BYTES: u64 = 1 << 30;
const AHEAD_FILES: u32 = 60;
/// Uploads that do not move for this long, for example without internet.
const STUCK: Duration = Duration::from_secs(3 * 60);
const LISTED: usize = 50;
/// The list of files that were sent is written this often during a round.
const SAVE_EVERY: Duration = Duration::from_secs(5);
const MAX_SAME_NAME: u32 = 1000;
/// Files with the same size and time are compared with at most this many others.
const COMPARED: usize = 4;
/// Two versions of the same size and second get another second, see `distinct_mtime`.
const SHIFTED_MS: i64 = 30_000;

/// A folder of this PC and where its backup is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PcFolder {
    pub id: String,
    pub source: PathBuf,
    pub drive_id: String,
    /// Folder on the drive.
    pub target: String,
    /// What is deleted on the PC also goes to the Trash of the drive.
    pub delete_too: bool,
    pub paused: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PcFolderState {
    /// Not looked at yet.
    #[default]
    Waiting,
    Checking,
    Sending,
    Done,
    /// The folder is not there, for example because its disk is not connected.
    Missing,
    Problem,
}

/// A file that is not in the backup, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeftOut {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PcFolderStatus {
    pub state: PcFolderState,
    /// Everything in the folder that belongs into the backup.
    pub files: u64,
    pub bytes: u64,
    /// This round: files that are new or changed.
    pub todo_files: u64,
    pub todo_bytes: u64,
    pub done_files: u64,
    pub done_bytes: u64,
    /// The file that is being read.
    pub name: String,
    pub checked_ms: Option<i64>,
    pub problem: Option<String>,
    pub left_out: Vec<LeftOut>,
    pub left_out_count: u64,
    /// Those of the round that is running. The window shows the ones of the last round until then.
    #[serde(skip)]
    found_out: (Vec<LeftOut>, u64),
    /// Files that exist only in OneDrive or another cloud and not on this PC.
    pub online_only: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PcFolderView {
    #[serde(flatten)]
    pub folder: PcFolder,
    pub status: PcFolderStatus,
    /// Files that are read but not on Telegram yet.
    pub waiting_files: u32,
    pub waiting_bytes: u64,
}

/// Suggestion for a folder to back up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PcPlace {
    /// `pictures`, `documents` and so on.
    pub kind: &'static str,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PcFolderSize {
    pub files: u64,
    pub bytes: u64,
    pub online_only: u64,
}

#[derive(Default)]
struct Signals {
    /// Folders in which Windows reported a change.
    changed: Mutex<HashSet<String>>,
    wake: Notify,
}

#[derive(Clone, Copy)]
struct Plan {
    due: Instant,
    /// A folder that changes all the time is not looked at without a break.
    not_before: Instant,
}

#[derive(Default)]
pub(crate) struct PcFolders {
    status: Mutex<HashMap<String, PcFolderStatus>>,
    plans: Mutex<HashMap<String, Plan>>,
    watchers: Mutex<HashMap<String, RecommendedWatcher>>,
    signals: Arc<Signals>,
    /// One folder after the other: two at once would only make the disk slower.
    turn: tokio::sync::Mutex<()>,
}

impl PcFolders {
    pub fn wake(&self) {
        self.signals.wake.notify_one();
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut PcFolderStatus)) {
        f(self.status.lock().unwrap().entry(id.into()).or_default());
    }

    fn leave_out(&self, id: &str, name: &str, reason: impl Into<String>) {
        self.update(id, |s| {
            s.found_out.1 += 1;
            if s.found_out.0.len() < LISTED {
                s.found_out.0.push(LeftOut {
                    name: name.into(),
                    reason: reason.into(),
                });
            }
        });
    }
}

// ── What is in the folder ────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct Local {
    /// Path inside the folder, with `/`.
    rel: String,
    path: PathBuf,
    size: u64,
    mtime: i64,
}

#[derive(Default)]
struct Scan {
    files: Vec<Local>,
    dirs: Vec<String>,
    unreadable: Vec<LeftOut>,
    /// Only in the cloud: not in the backup, but not deleted either.
    online_only: Vec<String>,
}

impl Scan {
    fn refuse(&mut self, rel: &str, reason: &str) {
        self.unreadable.push(LeftOut {
            name: rel.into(),
            reason: reason.into(),
        });
    }
}

/// Reading such a file would download it first.
#[cfg(windows)]
fn is_online_only(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

#[cfg(not(windows))]
fn is_online_only(_: &std::fs::Metadata) -> bool {
    false
}

/// Everything in `source` that belongs into the backup, folders before their content.
fn scan(source: &Path) -> std::io::Result<Scan> {
    let mut out = Scan::default();
    let mut todo = vec![(source.to_path_buf(), String::new())];
    while let Some((dir, rel)) = todo.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => {
                out.refuse(&rel, "Windows does not let the app read this folder");
                continue;
            }
        };
        for e in entries {
            let Ok(e) = e else {
                out.refuse(&rel, "Windows did not list this folder completely");
                continue;
            };
            let raw = e.file_name();
            let inside = |n: &str| {
                if rel.is_empty() {
                    n.to_string()
                } else {
                    format!("{rel}/{n}")
                }
            };
            let Some(name) = raw.to_str() else {
                out.refuse(
                    &inside(&raw.to_string_lossy()),
                    "The name has characters that are not valid",
                );
                continue;
            };
            let rel = inside(name);
            let Ok(meta) = e.metadata() else {
                out.refuse(&rel, "Windows cannot read this file");
                continue;
            };
            // A link to another folder could lead back here and never end.
            if meta.file_type().is_symlink() || is_system_file(name) || is_system_path(name) {
                continue;
            }
            if meta.is_dir() {
                out.dirs.push(rel.clone());
                todo.push((e.path(), rel));
            } else if is_online_only(&meta) {
                out.online_only.push(rel);
            } else if !is_temp_name(name) {
                out.files.push(Local {
                    rel,
                    path: e.path(),
                    size: meta.len(),
                    mtime: mtime_ms(&meta).unwrap_or(0),
                });
            }
        }
    }
    Ok(out)
}

/// Whether a file on the drive can be the one on the PC. Programs that copy to the drive may keep
/// only whole seconds.
fn same_file(node: &Node, size: u64, mtime: i64) -> bool {
    let shifted = |from: i64| (0..=SHIFTED_MS).contains(&(node.mtime - from)) && (node.mtime - from) % 1000 == 0;
    !node.is_dir() && node.size == size && (shifted(mtime) || shifted(mtime.div_euclid(1000) * 1000))
}

/// Compares the content of a file with the checksums of the parts on Telegram.
fn has_content(path: &Path, parts: &[FilePart]) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; 1 << 20];
    for p in parts {
        let Some(sum) = &p.sum else { return false };
        let (mut left, mut hasher) = (p.size, Sha256::new());
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            match file.read(&mut buf[..want]) {
                Ok(n) if n > 0 => {
                    hasher.update(&buf[..n]);
                    left -= n as u64;
                }
                _ => return false,
            }
        }
        if !hex::encode(hasher.finalize()).starts_with(sum.as_str()) {
            return false;
        }
    }
    !parts.is_empty() && matches!(file.read(&mut buf), Ok(0))
}

/// What this PC has put into the backup: lower-case path inside the folder, size and time. Folders
/// end with `/`. Only these are ever moved or deleted, so files that came from elsewhere are safe.
type Sent = BTreeMap<String, (u64, i64)>;

fn load_sent(file: &Path) -> Sent {
    let raw = std::fs::read(file).unwrap_or_default();
    serde_json::from_slice(&raw).unwrap_or_default()
}

/// What to do after a round.
enum Next {
    Rest,
    /// Some files were in use or still changing.
    Soon,
    Missing,
}

/// Why a round ended early.
enum Halt {
    /// Paused, removed or the app is closing.
    Stopped,
    Failed(TdError),
}

impl From<TdError> for Halt {
    fn from(e: TdError) -> Self {
        Self::Failed(e)
    }
}

enum Reuse {
    Done,
    /// Not on Telegram yet, so its content cannot be compared.
    Waiting,
    Other,
}

enum Sending {
    Done,
    Later,
    Refused(String),
}

/// Disks that stay in the PC. Watching a memory stick would keep Windows from ejecting it.
#[cfg(windows)]
fn can_watch(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const FIXED: u32 = 3;
    let Some(root) = path.ancestors().last().and_then(|r| r.to_str()) else {
        return false;
    };
    let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is a text that ends with zero and lives until the call returns.
    unsafe { GetDriveTypeW(wide.as_ptr()) == FIXED }
}

#[cfg(not(windows))]
fn can_watch(_: &Path) -> bool {
    true
}

fn pc_name() -> String {
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    safe_windows_name(&name, "My PC")
}

/// Same folder, or one inside the other.
fn overlap(a: &Path, b: &Path) -> bool {
    let key = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let (a, b) = (key(a), key(b));
    a.starts_with(&b) || b.starts_with(&a)
}

fn targets_overlap(a: &str, b: &str) -> bool {
    overlap(Path::new(&norm_path(a)), Path::new(&norm_path(b)))
}

impl DriveEngine {
    /// Folders of Windows that people usually want to back up.
    pub fn pc_places() -> Vec<PcPlace> {
        let Some(dirs) = directories::UserDirs::new() else {
            return Vec::new();
        };
        let all = [
            ("pictures", dirs.picture_dir()),
            ("documents", dirs.document_dir()),
            ("desktop", dirs.desktop_dir()),
            ("videos", dirs.video_dir()),
            ("music", dirs.audio_dir()),
            ("downloads", dirs.download_dir()),
        ];
        let found = all.into_iter().filter_map(|(kind, path)| Some((kind, path?)));
        found
            .filter(|(_, path)| path.is_dir())
            .map(|(kind, path)| PcPlace {
                kind,
                path: path.into(),
            })
            .collect()
    }

    /// Returns the folder as Windows writes it, or why it cannot be backed up.
    fn usable_source(&self, source: &Path) -> TdResult<PathBuf> {
        let refuse = |why: &str| Err(TdError::InvalidInput(why.into()));
        let (drive, plain) = self.locate(&source.to_string_lossy())?;
        if !drive.is_empty() {
            return refuse("This folder is already on an Orbstow drive");
        }
        let source = PathBuf::from(plain);
        if !source.is_absolute() || !source.is_dir() {
            return refuse("This folder does not exist");
        }
        if source.parent().is_none() {
            return refuse("Choose a folder, not a whole disk");
        }
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        if overlap(&real(&source), &real(self.data_dir())) {
            return refuse("The app keeps its own data in there. Choose another folder");
        }
        for f in self.config().pc_folders {
            if overlap(&real(&source), &real(&f.source)) {
                return Err(TdError::InvalidInput(format!(
                    "“{}” is already backed up",
                    f.source.display()
                )));
            }
        }
        Ok(source)
    }

    /// How much a backup of this folder would hold.
    pub async fn measure_pc_folder(&self, source: &Path) -> TdResult<PcFolderSize> {
        let source = self.usable_source(source)?;
        let s = tokio::task::spawn_blocking(move || scan(&source))
            .await
            .map_err(|e| TdError::Storage(e.to_string()))??;
        Ok(PcFolderSize {
            files: s.files.len() as u64,
            bytes: s.files.iter().map(|f| f.size).sum(),
            online_only: s.online_only.len() as u64,
        })
    }

    /// Starts to back up a folder. Without a target it goes to `/<name of the PC>/<folder>`.
    pub async fn add_pc_folder(
        &self,
        source: &Path,
        drive: &str,
        target: Option<&str>,
        delete_too: bool,
    ) -> TdResult<PcFolder> {
        let source = self.usable_source(source)?;
        let rt = self.runtime(Some(drive)).await?;
        let taken = |t: &str| {
            let all = self.config().pc_folders;
            all.iter().any(|f| f.drive_id == rt.id && targets_overlap(&f.target, t))
        };
        let target = match target.map(norm_path) {
            Some(t) => {
                if t == "/" || is_system_path(&t) || is_in_trash(&t) {
                    return Err(TdError::InvalidInput("Choose a folder on the drive".into()));
                }
                if taken(&t) {
                    return Err(TdError::InvalidInput(
                        "Another folder is already backed up to this place".into(),
                    ));
                }
                t
            }
            None => {
                let name = source.file_name().unwrap_or_default().to_string_lossy();
                let plain = format!("/{}/{}", pc_name(), safe_windows_name(&name, "Folder"));
                let more = (2..=MAX_SAME_NAME).map(|n| format!("{plain} {n}"));
                let free = std::iter::once(plain.clone()).chain(more).find(|t| !taken(t));
                free.ok_or_else(|| TdError::InvalidInput("Another folder is already backed up to this place".into()))?
            }
        };
        let folder = PcFolder {
            id: uuid::Uuid::new_v4().simple().to_string(),
            source,
            drive_id: rt.id.clone(),
            target,
            delete_too,
            paused: false,
        };
        self.change_config(|c| c.pc_folders.push(folder.clone()))?;
        self.pc_folders.signals.wake.notify_one();
        Ok(folder)
    }

    pub fn change_pc_folder(&self, id: &str, delete_too: bool, paused: bool) -> TdResult<()> {
        let found = self.change_config(|c| {
            let f = c.pc_folders.iter_mut().find(|f| f.id == id)?;
            (f.delete_too, f.paused) = (delete_too, paused);
            Some(())
        })?;
        found.ok_or_else(|| TdError::NotFound("This folder is not backed up any more".into()))?;
        self.check_pc_folder(id);
        Ok(())
    }

    /// Ends the backup of a folder. What is on the drive stays there.
    pub fn remove_pc_folder(&self, id: &str) -> TdResult<()> {
        self.change_config(|c| c.pc_folders.retain(|f| f.id != id))?;
        self.forget_pc_folders();
        Ok(())
    }

    /// Looks at a folder now and not at the next regular time.
    pub fn check_pc_folder(&self, id: &str) {
        self.pc_folders.plans.lock().unwrap().remove(id);
        self.pc_folders.signals.wake.notify_one();
    }

    /// Drops everything kept about folders that are not backed up any more.
    fn forget_pc_folders(&self) {
        let ids: HashSet<String> = self.config().pc_folders.into_iter().map(|f| f.id).collect();
        let me = &self.pc_folders;
        me.status.lock().unwrap().retain(|id, _| ids.contains(id));
        me.plans.lock().unwrap().retain(|id, _| ids.contains(id));
        me.watchers.lock().unwrap().retain(|id, _| ids.contains(id));
        for e in std::fs::read_dir(self.sent_dir()).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.strip_suffix(".json").is_some_and(|id| !ids.contains(id)) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    fn sent_dir(&self) -> PathBuf {
        self.data_dir().join("pc-folders")
    }

    fn sent_file(&self, id: &str) -> PathBuf {
        self.sent_dir().join(format!("{id}.json"))
    }

    fn pc_folder(&self, id: &str) -> Option<PcFolder> {
        self.config().pc_folders.into_iter().find(|f| f.id == id)
    }

    pub async fn pc_folder_views(&self) -> Vec<PcFolderView> {
        let mut out = Vec::new();
        for folder in self.config().pc_folders {
            let status = self.pc_folders.status.lock().unwrap().get(&folder.id).cloned();
            let (waiting_files, waiting_bytes) = match self.runtime(Some(&folder.drive_id)).await {
                Ok(rt) => rt.pending_below(&folder.target).await,
                Err(_) => (0, 0),
            };
            out.push(PcFolderView {
                status: status.unwrap_or_default(),
                waiting_files,
                waiting_bytes,
                folder,
            });
        }
        out
    }

    /// Lets Windows report changes.
    fn watch_pc_folders(&self, folders: &[PcFolder]) {
        let mut watchers = self.pc_folders.watchers.lock().unwrap();
        for f in folders {
            if f.paused {
                watchers.remove(&f.id);
                continue;
            }
            if watchers.contains_key(&f.id) || !f.source.is_dir() || !can_watch(&f.source) {
                continue;
            }
            let (id, signals) = (f.id.clone(), self.pc_folders.signals.clone());
            let changed = move |e: notify::Result<notify::Event>| {
                // An error means that reports were lost, so the folder is looked at as well.
                if e.is_ok_and(|e| e.kind.is_access()) {
                    return;
                }
                signals.changed.lock().unwrap().insert(id.clone());
                signals.wake.notify_one();
            };
            let made = notify::recommended_watcher(changed).and_then(|mut w| {
                w.watch(&f.source, RecursiveMode::Recursive)?;
                Ok(w)
            });
            match made {
                Ok(w) => drop(watchers.insert(f.id.clone(), w)),
                Err(e) => tracing::info!("A folder is checked from time to time only: {e}"),
            }
        }
    }

    pub(crate) async fn run_pc_folders(self: Arc<Self>) {
        self.forget_pc_folders();
        let mut wait = SETTLE;
        loop {
            tokio::select! {
                _ = self.stopped() => return,
                // Many changes at once are one change.
                _ = async {
                    self.pc_folders.signals.wake.notified().await;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                } => {}
                _ = tokio::time::sleep(wait) => {}
            }
            let folders = self.config().pc_folders;
            self.watch_pc_folders(&folders);
            let now = Instant::now();
            {
                let changed = std::mem::take(&mut *self.pc_folders.signals.changed.lock().unwrap());
                let mut plans = self.pc_folders.plans.lock().unwrap();
                for id in changed {
                    if let Some(p) = plans.get_mut(&id) {
                        p.due = p.due.min((now + SETTLE).max(p.not_before));
                    }
                }
            }
            for f in folders.iter().filter(|f| !f.paused) {
                let due = self.pc_folders.plans.lock().unwrap().get(&f.id).map(|p| p.due);
                if self.limiter.is_paused() || due.is_some_and(|d| d > now) {
                    continue;
                }
                tokio::select! {
                    _ = self.stopped() => return,
                    _ = self.back_up(f) => {}
                }
            }
            let (now, plans) = (Instant::now(), self.pc_folders.plans.lock().unwrap());
            let next = plans.values().map(|p| p.due).filter(|d| *d > now).min();
            wait = next.map_or(CHECK_MISSING, |d| (d - now).min(CHECK_MISSING));
        }
    }

    /// Looks at all folders and waits until their files are read.
    pub async fn back_up_pc_folders(&self) {
        for f in self.config().pc_folders.iter().filter(|f| !f.paused) {
            self.back_up(f).await;
        }
    }

    /// One round for one folder.
    async fn back_up(&self, f: &PcFolder) {
        let _turn = self.pc_folders.turn.lock().await;
        let started = Instant::now();
        let me = &self.pc_folders;
        me.update(&f.id, |s| {
            s.state = PcFolderState::Checking;
            (s.todo_files, s.todo_bytes, s.done_files, s.done_bytes) = (0, 0, 0, 0);
            s.found_out = Default::default();
        });
        let result = self.back_up_once(f).await;
        if self.pc_folder(&f.id).is_none() {
            return self.forget_pc_folders();
        }
        let wait = me.watchers.lock().unwrap().contains_key(&f.id);
        let wait = if wait { CHECK_EVERY } else { CHECK_UNWATCHED };
        let (state, problem, wait) = match result {
            Ok(Next::Rest) => (PcFolderState::Done, None, wait),
            Ok(Next::Soon) => (PcFolderState::Done, None, RETRY),
            Ok(Next::Missing) => {
                // The watch of a folder that is gone never reports anything again.
                me.watchers.lock().unwrap().remove(&f.id);
                (PcFolderState::Missing, None, CHECK_MISSING)
            }
            Err(Halt::Stopped) => (PcFolderState::Waiting, None, Duration::ZERO),
            Err(Halt::Failed(e)) => {
                tracing::warn!("A folder was not backed up: {e}");
                (PcFolderState::Problem, Some(e.user_message()), CHECK_UNWATCHED)
            }
        };
        me.update(&f.id, |s| {
            if state == PcFolderState::Done {
                s.checked_ms = Some(local_ms());
            }
            (s.state, s.problem) = (state, problem);
            (s.left_out, s.left_out_count) = std::mem::take(&mut s.found_out);
            s.name.clear();
        });
        let now = Instant::now();
        let plan = Plan {
            due: now + wait,
            not_before: now + (started.elapsed() * 4).clamp(Duration::from_secs(2), CHECK_UNWATCHED),
        };
        me.plans.lock().unwrap().insert(f.id.clone(), plan);
    }

    /// Ends the round when the user paused or removed the folder.
    fn keep_going(&self, id: &str) -> Result<PcFolder, Halt> {
        let f = self.pc_folder(id).filter(|f| !f.paused);
        f.filter(|_| !self.limiter.is_paused()).ok_or(Halt::Stopped)
    }

    async fn back_up_once(&self, f: &PcFolder) -> Result<Next, Halt> {
        let me = &self.pc_folders;
        let rt = self.runtime(Some(&f.drive_id)).await?;
        if rt.is_locked().await {
            let text = "Unlock this encrypted drive in the app first";
            return Err(TdError::PermissionDenied(text.into()).into());
        }
        let source = f.source.clone();
        if !source.is_dir() {
            return Ok(Next::Missing);
        }
        let found = tokio::task::spawn_blocking(move || scan(&source)).await;
        let found = match found.map_err(|e| TdError::Storage(e.to_string()))? {
            Ok(s) => s,
            Err(_) if !f.source.is_dir() => return Ok(Next::Missing),
            Err(e) => return Err(TdError::Io(e).into()),
        };
        me.update(&f.id, |s| {
            s.files = found.files.len() as u64;
            s.bytes = found.files.iter().map(|l| l.size).sum();
            s.online_only = found.online_only.len() as u64;
        });
        for l in &found.unreadable {
            me.leave_out(&f.id, &l.name, l.reason.clone());
        }
        let mut sent = load_sent(&self.sent_file(&f.id));
        let before = sent.clone();
        let result = self.back_up_found(f, &rt, &found, &mut sent).await;
        // Also after a pause: what was sent so far is known then.
        if sent != before {
            self.save_sent(&f.id, &sent)?;
            self.refresh_explorer(&rt.id).await;
        }
        result
    }

    fn save_sent(&self, id: &str, sent: &Sent) -> TdResult<()> {
        std::fs::create_dir_all(self.sent_dir())?;
        write_atomic_bytes(&self.sent_file(id), &serde_json::to_vec(sent)?)
    }

    async fn back_up_found(
        &self,
        f: &PcFolder,
        rt: &Arc<DriveRuntime>,
        found: &Scan,
        sent: &mut Sent,
    ) -> Result<Next, Halt> {
        let me = &self.pc_folders;
        let at = |rel: &str| join_path(&f.target, rel);
        // A folder that could not be read may still hold the files that seem to be gone.
        let complete = found.unreadable.is_empty();
        let names = found.files.iter().map(|l| &l.rel).chain(&found.online_only);
        let here: HashSet<String> = names.map(|n| n.to_lowercase()).collect();

        let mut todo = Vec::new();
        {
            let idx = rt.index.read().await;
            let mut trashed = HashMap::new();
            for top in idx.list(TRASH_ROOT) {
                let Some(from) = top.trashed_from.clone().filter(|_| !top.replaced) else {
                    continue;
                };
                for n in idx.subtree(&top.path) {
                    let original = format!("{from}{}", n.path.get(top.path.len()..).unwrap_or_default());
                    trashed.insert(key_of(&original), n);
                }
            }
            for l in &found.files {
                let (rel, target) = (l.rel.to_lowercase(), at(&l.rel));
                let mark = (l.size, l.mtime);
                match idx.get(&target) {
                    // One that somebody else has put there is not ours, also when it is the same.
                    Some(n) if same_file(n, l.size, l.mtime) => {
                        if let Some(m) = sent.get_mut(&rel) {
                            *m = mark;
                        }
                    }
                    // The user deleted it on the drive and does not want it back.
                    None if sent.get(&rel) == Some(&mark)
                        && trashed
                            .get(&key_of(&target))
                            .is_some_and(|n| same_file(n, l.size, l.mtime)) => {}
                    _ => todo.push(l),
                }
            }
        }
        me.update(&f.id, |s| {
            s.todo_files = todo.len() as u64;
            s.todo_bytes = todo.iter().map(|l| l.size).sum();
            s.state = PcFolderState::Sending;
        });

        let blocked = self.back_up_dirs(f, rt, found, sent).await?;
        let mut saved = Instant::now();
        let mut known = match todo.is_empty() {
            true => HashMap::new(),
            false => stored_files(rt).await,
        };
        let (mut again, mut moving) = (false, false);
        for l in todo {
            // Files wait here until Telegram has some of the earlier ones.
            let mut seen = (rt.pending_uploads(), Instant::now());
            loop {
                self.keep_going(&f.id)?;
                let (files, bytes) = rt.pending_uploads();
                if files == 0 || (bytes < AHEAD_BYTES && files < AHEAD_FILES) {
                    break;
                }
                if seen.0 != (files, bytes) {
                    seen = ((files, bytes), Instant::now());
                } else if seen.1.elapsed() > STUCK {
                    return Ok(Next::Soon); // folders on other drives get their turn
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            me.update(&f.id, |s| s.name = l.rel.clone());
            let key = l.rel.to_lowercase();
            let target = at(&l.rel);
            if blocked.iter().any(|b| key.starts_with(b)) {
                continue; // its folder is in the list already
            }
            let in_the_way = rt.index.read().await.get(&target).is_some_and(Node::is_dir);
            if in_the_way && !set_aside(rt, f, &target, sent).await? {
                me.leave_out(&f.id, &l.rel, "A folder on the drive has the same name");
                continue;
            }
            // The app may be closed at any time, and a first backup can take days.
            if saved.elapsed() > SAVE_EVERY {
                self.save_sent(&f.id, sent)?;
                saved = Instant::now();
            }
            let stamp = (l.size, l.mtime.div_euclid(1000));
            let gone = |path: &str| {
                let rel = inside(&f.target, path)?;
                (complete && sent.contains_key(&rel) && !here.contains(&rel)).then_some(rel)
            };
            let same = known.get(&stamp).into_iter().flatten();
            let mut same: Vec<(String, Option<String>)> = same
                .filter(|p| key_of(p) != key_of(&target))
                .map(|p| (p.clone(), gone(p)))
                .collect();
            // Moved files first, copies after them.
            same.sort_by_key(|(_, moved)| moved.is_none());
            let mut outcome = None;
            for (from, moved) in same.into_iter().take(COMPARED) {
                match self.reuse_stored(rt, l, &from, &target, moved.is_some()).await {
                    Ok(Reuse::Done) => {
                        if let Some(rel) = moved {
                            sent.remove(&rel);
                            if let Some(all) = known.get_mut(&stamp) {
                                all.retain(|p| *p != from);
                                all.push(target.clone());
                            }
                        }
                        outcome = Some(Ok(Sending::Done));
                    }
                    // It is still on its way to Telegram. Sending it twice would be a waste.
                    Ok(Reuse::Waiting) if moved.is_some() => {
                        moving = true;
                        outcome = Some(Ok(Sending::Later));
                    }
                    Ok(_) => continue,
                    Err(e) => outcome = Some(Err(e)),
                }
                break;
            }
            let outcome = match outcome {
                Some(o) => o,
                None => self.send_pc_file(&f.id, rt, l, &target).await,
            };
            match outcome {
                Ok(Sending::Done) => {
                    sent.insert(key, (l.size, l.mtime));
                    me.update(&f.id, |s| {
                        s.done_files += 1;
                        s.done_bytes += l.size;
                    });
                }
                Ok(Sending::Later) => again = true,
                Ok(Sending::Refused(why)) => {
                    again = true;
                    me.leave_out(&f.id, &l.rel, why);
                }
                Err(TdError::Cancelled) => return Err(Halt::Stopped),
                Err(e) => {
                    tracing::warn!("A file was not backed up: {e}");
                    again = true;
                    me.leave_out(&f.id, &l.rel, e.user_message());
                }
            }
        }
        if complete {
            self.back_up_deletions(f, rt, found, &here, sent, moving).await?;
        }
        Ok(if again { Next::Soon } else { Next::Rest })
    }

    /// Makes the folders of the backup, also empty ones. Returns those that cannot be made, because
    /// a file of somebody else has the name.
    async fn back_up_dirs(
        &self,
        f: &PcFolder,
        rt: &Arc<DriveRuntime>,
        found: &Scan,
        sent: &mut Sent,
    ) -> Result<Vec<String>, Halt> {
        let outer: Vec<String> = f
            .target
            .match_indices('/')
            .skip(1)
            .map(|(i, _)| f.target[..i].into())
            .collect();
        for path in outer.into_iter().chain([f.target.clone()]) {
            let there = rt.index.read().await.get(&path).map(Node::is_dir);
            match there {
                Some(true) => {}
                Some(false) => {
                    let text = format!("A file on the drive has the name of the backup folder “{path}”");
                    return Err(TdError::InvalidInput(text).into());
                }
                None => drop(rt.create_folder(&path).await?),
            }
        }
        let mut blocked: Vec<String> = Vec::new();
        for (i, rel) in found.dirs.iter().enumerate() {
            if i % 50 == 0 {
                self.keep_going(&f.id)?;
            }
            let (path, key) = (join_path(&f.target, rel), format!("{}/", rel.to_lowercase()));
            if blocked.iter().any(|b| key.starts_with(b)) {
                continue;
            }
            let there = rt.index.read().await.get(&path).map(Node::is_dir);
            if there == Some(false) && !set_aside(rt, f, &path, sent).await? {
                self.pc_folders
                    .leave_out(&f.id, rel, "A file on the drive has the same name");
                blocked.push(key);
                continue;
            }
            if there != Some(true) {
                rt.create_folder(&path).await?;
                sent.insert(key, (0, 0));
            }
        }
        Ok(blocked)
    }

    /// What is gone on the PC. Files go to the Trash only if the user wants that.
    async fn back_up_deletions(
        &self,
        f: &PcFolder,
        rt: &Arc<DriveRuntime>,
        found: &Scan,
        here: &HashSet<String>,
        sent: &mut Sent,
        moving: bool,
    ) -> Result<(), Halt> {
        let dirs: HashSet<String> = found.dirs.iter().map(|d| format!("{}/", d.to_lowercase())).collect();
        let is_here = |rel: &String| here.contains(rel) || dirs.contains(rel);
        let gone: Vec<(String, (u64, i64))> = sent
            .iter()
            .filter(|(rel, _)| !is_here(rel))
            .map(|(rel, mark)| (rel.clone(), *mark))
            .collect();
        // A folder that is suddenly empty is more often a disk or sync problem than a wish.
        let emptied = found.files.is_empty() && gone.iter().any(|(rel, _)| !rel.ends_with('/'));
        if moving || gone.is_empty() || (f.delete_too && emptied) {
            return Ok(());
        }
        // The last ones first, so a folder comes after its content.
        for (rel, (size, mtime)) in gone.into_iter().rev() {
            let f = self.keep_going(&f.id)?;
            let path = join_path(&f.target, rel.trim_end_matches('/'));
            let unwanted = |idx: &IndexStore| match idx.get(&path) {
                None => false,
                Some(n) if rel.ends_with('/') => n.is_dir() && !idx.has_children(&path),
                Some(n) => f.delete_too && same_file(n, size, mtime),
            };
            // Most of them stay, so look without stopping everybody else.
            let remove = unwanted(&*rt.index.read().await);
            if remove {
                rt.delete_if(&path, unwanted).await?;
            }
            sent.remove(&rel);
        }
        Ok(())
    }

    /// Uses a file that is already on the drive, if it has the same content.
    async fn reuse_stored(
        &self,
        rt: &Arc<DriveRuntime>,
        l: &Local,
        from: &str,
        to: &str,
        moved: bool,
    ) -> TdResult<Reuse> {
        let node = rt.index.read().await.get(from).cloned();
        let Some(node) = node.filter(|n| same_file(n, l.size, l.mtime)) else {
            return Ok(Reuse::Other);
        };
        if node.pending.is_some() {
            return Ok(Reuse::Waiting);
        }
        let (path, parts) = (l.path.clone(), node.parts.clone());
        let same = tokio::task::spawn_blocking(move || has_content(&path, &parts)).await;
        if !same.unwrap_or(false) || !is_unchanged(l) {
            return Ok(Reuse::Other);
        }
        // Somebody may have written to the drive while the content was compared.
        let content = |n: &Node| n.parts.iter().map(|p| (p.size, p.sum.clone())).collect::<Vec<_>>();
        let as_compared = |idx: &IndexStore| {
            let from = idx.get(from);
            from.is_some_and(|n| same_file(n, l.size, l.mtime) && content(n) == content(&node))
                && !idx.get(to).is_some_and(Node::is_dir)
        };
        let done = rt
            .move_or_copy_if(from, to, true, !moved, |idx| as_compared(idx))
            .await?;
        Ok(done.map_or(Reuse::Waiting, |_| Reuse::Done))
    }

    async fn send_pc_file(&self, id: &str, rt: &Arc<DriveRuntime>, l: &Local, to: &str) -> TdResult<Sending> {
        // Windows lists old values for files that are open or have several names.
        let Ok(meta) = std::fs::metadata(&l.path) else {
            return Ok(Sending::Later);
        };
        let now = Local {
            size: meta.len(),
            mtime: mtime_ms(&meta).unwrap_or(0),
            ..l.clone()
        };
        let there = rt.index.read().await.get(to).cloned();
        if there.as_ref().is_some_and(|n| same_file(n, now.size, now.mtime)) {
            return Ok(Sending::Done);
        }
        let rest = if now.size > LARGE && there.is_some() {
            REST_LARGE_MS
        } else {
            REST_MS
        };
        if (0..rest).contains(&(local_ms() - now.mtime)) {
            return Ok(Sending::Later);
        }
        let file = match tokio::fs::File::open(&l.path).await {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Sending::Later),
            Err(e) => {
                return Ok(Sending::Refused(match e.raw_os_error() {
                    Some(32 | 33) => "Another program is using this file".into(),
                    Some(5) => "Windows does not let the app read this file".into(),
                    _ => format!("Windows cannot read this file ({e})"),
                }))
            }
        };
        let stop = || std::io::Error::other("stopped");
        let body = tokio_util::io::ReaderStream::with_capacity(file, 1 << 20).map(|chunk| {
            // Without this, pausing would wait for the end of a large file.
            self.keep_going(id).map_err(|_| stop())?;
            chunk
        });
        // Half of an old and half of a new version must not become the backup.
        let end = stream::iter([()]).filter_map(|()| {
            let changed = (!is_unchanged(&now)).then(|| Err(std::io::Error::other("changed")));
            std::future::ready(changed)
        });
        match rt
            .write_file(to, Box::pin(body.chain(end)), Some(now.size), Some(now.mtime))
            .await
        {
            Ok(_) => Ok(Sending::Done),
            Err(_) if self.keep_going(id).is_err() => Err(TdError::Cancelled),
            Err(_) if !is_unchanged(&now) => Ok(Sending::Later),
            Err(e) => Err(e),
        }
    }
}

fn is_unchanged(l: &Local) -> bool {
    std::fs::metadata(&l.path).is_ok_and(|m| m.len() == l.size && mtime_ms(&m).unwrap_or(0) == l.mtime)
}

/// Path inside the backup, as it is written in `Sent`.
fn inside(target: &str, path: &str) -> Option<String> {
    let rel = key_of(path).strip_prefix(&key_of(target))?.to_string();
    rel.strip_prefix('/').map(Into::into)
}

/// A file became a folder on the PC or the other way round. The old one stays under another name.
/// False when something in there did not come from this backup. Then it is left alone.
async fn set_aside(rt: &Arc<DriveRuntime>, f: &PcFolder, path: &str, sent: &Sent) -> TdResult<bool> {
    let free = rt.index.read().await.free_path(path);
    let ours = |n: &Node| {
        inside(&f.target, &n.path).is_some_and(|rel| match n.is_dir() {
            true => sent.contains_key(&format!("{rel}/")),
            false => sent.get(&rel).is_some_and(|m| same_file(n, m.0, m.1)),
        })
    };
    let all_ours = |idx: &IndexStore| idx.subtree(path).iter().all(&ours);
    let done = rt
        .move_or_copy_if(path, &free, false, false, |idx| all_ours(idx))
        .await?;
    Ok(done.is_some())
}

/// Files of the drive by size and second, to find the ones that only have another place now.
async fn stored_files(rt: &Arc<DriveRuntime>) -> HashMap<(u64, i64), Vec<String>> {
    let mut out: HashMap<(u64, i64), Vec<String>> = HashMap::new();
    for n in rt.index.read().await.iter() {
        if !n.is_dir() && n.size > 0 && !is_in_trash(&n.path) {
            let key = (n.size, n.mtime.div_euclid(1000));
            out.entry(key).or_default().push(n.path.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_recognised_by_size_and_time() {
        let node = |size, mtime| Node::file("/a", size, Vec::new(), mtime);
        assert!(same_file(&node(5, 10_123), 5, 10_123));
        assert!(same_file(&node(5, 10_000), 5, 10_123), "only whole seconds were kept");
        assert!(
            same_file(&node(5, 12_123), 5, 10_123),
            "another version had this second"
        );
        assert!(!same_file(&node(6, 10_123), 5, 10_123));
        assert!(
            !same_file(&node(5, 10_123), 5, 10_900),
            "saved again in the same second"
        );
        assert!(!same_file(&node(5, 10_123), 5, 12_123), "a newer file");
        assert!(!same_file(&Node::dir("/a"), 0, 0));
    }

    #[test]
    fn folders_inside_each_other_are_noticed() {
        assert!(overlap(Path::new("/a/b"), Path::new("/A/B/c")));
        assert!(overlap(Path::new("/a/b"), Path::new("/a")));
        assert!(!overlap(Path::new("/a/b"), Path::new("/a/bc")));
        assert!(targets_overlap("/PC/Work", "/pc/work/2026"));
        assert!(!targets_overlap("/PC/Work", "/PC/Work 2"));
        assert_eq!(inside("/PC/Work", "/pc/work/A/b.txt").as_deref(), Some("a/b.txt"));
        assert_eq!(inside("/PC/Work", "/PC/Work 2/b.txt"), None);
    }
}
