//! Links to files that lie on this PC and not on a drive.
//!
//! The link exists at once. Its page shows how far the upload is and opens the file when it is
//! done. Only this PC can read the file, so only this PC works on the link. What is sent goes into
//! the channel for copies, in pieces that are continued after a pause, an error or a restart.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::SystemTime;

use futures_util::{stream, FutureExt};

use super::*;
use crate::captions::with_upload_id;
use crate::util::{is_system_file, write_atomic_bytes};

/// What was sent of files that are not finished yet.
const UPLOADS: &str = "sharing-uploads.json";
const AT_ONCE: usize = 3;
const SAVE_EVERY_BLOCKS: u32 = 16;
/// How often the page of a link hears about the progress: while somebody looks, and otherwise.
const REPORT: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(20)];
/// The list of ready files is written again after this time, not after every small file.
const WRITE_EVERY: Duration = Duration::from_secs(4);
/// Files are looked at again this often. A change is sent when the file has come to rest.
const LOOK_EVERY: Duration = Duration::from_secs(30);
const REST_MS: i64 = 2_000;
const SAMPLES: u64 = 32;
const SAMPLE: u64 = 256 << 10;
/// Ends the caption of the pieces. A large file can take days, so the clean-up gives them more time.
pub(super) const PIECE: &str = "#td-piece";

/// The PC a file lies on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Pc {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalFile {
    /// Path inside the link.
    name: String,
    path: PathBuf,
    size: u64,
    mtime: i64,
}

impl LocalFile {
    fn at(path: &Path, name: String, meta: &std::fs::Metadata) -> Self {
        let time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let since = time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        Self {
            name,
            path: path.into(),
            size: meta.len(),
            mtime: since.as_millis() as i64,
        }
    }

    /// Another one means other content. In a link the fingerprint of the content follows.
    fn mark(&self) -> String {
        format!("pc:{}:{}", self.size, self.mtime)
    }

    fn is_version(&self, from: &str) -> bool {
        let rest = from.strip_prefix(&self.mark());
        rest.is_some_and(|r| r.is_empty() || r.starts_with(':'))
    }

    /// Files from an archive often have the same name, size and time, and still differ.
    fn has_fingerprint(&self, from: &str) -> bool {
        let print = from.strip_prefix(&self.mark()).and_then(|r| r.strip_prefix(':'));
        print.is_some_and(|p| self.fingerprint().is_ok_and(|mine| mine == p))
    }

    /// Of the whole content, and for large files of samples from all over it.
    fn fingerprint(&self) -> std::io::Result<String> {
        use sha2::Digest;
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(&self.path)?;
        let mut sum = sha2::Sha256::new();
        if self.size <= SAMPLES * SAMPLE {
            std::io::copy(&mut f, &mut sum)?;
        } else {
            let mut buf = vec![0; SAMPLE as usize];
            for i in 0..SAMPLES {
                f.seek(SeekFrom::Start((self.size - SAMPLE) / (SAMPLES - 1) * i))?;
                f.read_exact(&mut buf)?;
                sum.update(&buf);
            }
            f.seek(SeekFrom::End(-(SAMPLE as i64)))?;
            f.read_exact(&mut buf)?;
            sum.update(&buf);
        }
        Ok(hex::encode(&sum.finalize()[..16]))
    }

    /// Names its upload.
    fn key(&self, token: &str) -> String {
        format!("{token}\n{}\n{}", self.name, self.mark())
    }

    fn is_unchanged(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| Self::at(&self.path, self.name.clone(), &m) == *self)
    }

    fn title(&self) -> String {
        base_of(&self.name)
    }
}

/// What lies at a path, and a folder inside it that could not be read.
struct Found {
    kind: LinkKind,
    files: Vec<LocalFile>,
    unreadable: Option<String>,
}

fn scan(root: &Path) -> TdResult<Found> {
    let meta = std::fs::metadata(root).map_err(|e| trouble_with(root, e))?;
    if !meta.is_dir() {
        return Ok(Found {
            kind: LinkKind::File,
            files: vec![LocalFile::at(root, name_of(root), &meta)],
            unreadable: None,
        });
    }
    let mut out = Found {
        kind: LinkKind::Folder,
        files: Vec::new(),
        unreadable: None,
    };
    let mut open = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = open.pop() {
        let list = match std::fs::read_dir(&dir) {
            Ok(l) => l,
            Err(e) if dir == root => return Err(trouble_with(&dir, e)),
            Err(_) => {
                out.unreadable = Some(name_of(&dir));
                continue;
            }
        };
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let (Ok(kind), inside) = (e.file_type(), format!("{prefix}{name}")) else {
                continue;
            };
            // A link to another folder could lead in a circle, or out of what the user has chosen.
            if kind.is_symlink() || is_temp_name(&name) || is_system_file(&name) {
                continue;
            }
            if kind.is_dir() {
                open.push((e.path(), format!("{inside}/")));
            } else if let Ok(m) = std::fs::metadata(e.path()) {
                // Asked of the file, because what the folder says about it can be out of date.
                out.files.push(LocalFile::at(&e.path(), inside, &m));
            }
            if out.files.len() > MAX_FILES {
                return Err(TdError::InvalidInput(format!(
                    "A link can hold up to {MAX_FILES} files. This folder has more."
                )));
            }
        }
    }
    out.files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn scan_of(root: PathBuf) -> impl FnOnce() -> TdResult<Found> + Send + 'static {
    move || scan(&root)
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn trouble_with(path: &Path, e: std::io::Error) -> TdError {
    let name = name_of(path);
    match (e.kind(), e.raw_os_error()) {
        (std::io::ErrorKind::NotFound, _) => TdError::NotFound(path.display().to_string()),
        (_, Some(32 | 33)) => TdError::Storage(format!("“{name}” is in use by another program. It is sent later.")),
        (std::io::ErrorKind::PermissionDenied, _) => {
            TdError::PermissionDenied(format!("Windows does not let you read “{name}”."))
        }
        _ => TdError::Storage(format!("“{name}” cannot be read: {e}")),
    }
}

/// One file on its way, kept on disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Sent {
    /// Finished pieces.
    parts: Vec<Copied>,
    upload_id: String,
    /// Telegram's id for the piece that is being sent, and how many blocks of it have arrived.
    file_id: i64,
    blocks: u32,
}

impl Sent {
    fn next_piece(&mut self) {
        self.upload_id = random_text(12);
        self.file_id = (rand::random::<u64>() >> 1) as i64;
        self.blocks = 0;
    }
}

#[derive(Default)]
pub(super) struct LocalShares {
    pub wake: tokio::sync::Notify,
    sent: Mutex<HashMap<String, Sent>>,
    file: PathBuf,
    /// Links that are being worked on, how to stop that, and if something happened meanwhile.
    busy: Mutex<HashMap<String, (CancellationToken, bool)>>,
}

impl LocalShares {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join(UPLOADS);
        let sent = std::fs::read(&file)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok());
        Self {
            sent: Mutex::new(sent.unwrap_or_default()),
            file,
            ..Default::default()
        }
    }

    fn change<R>(&self, f: impl FnOnce(&mut HashMap<String, Sent>) -> R) -> R {
        let mut all = self.sent.lock().unwrap();
        let r = f(&mut all);
        // Without this file an upload only starts again from the beginning.
        let saved = serde_json::to_vec(&*all).map_err(TdError::from);
        if let Err(e) = saved.and_then(|raw| write_atomic_bytes(&self.file, &raw)) {
            tracing::warn!("The progress of shared files was not saved: {e}");
        }
        r
    }

    pub fn stop(&self, token: &str) {
        if let Some((c, _)) = self.busy.lock().unwrap().get(token) {
            c.cancel();
        }
    }

    pub fn interrupt_all(&self) {
        self.busy.lock().unwrap().values().for_each(|(c, _)| c.cancel());
    }

    /// Pieces of files that are still on their way.
    pub fn pieces(&self) -> HashSet<String> {
        let all = self.sent.lock().unwrap();
        let parts = all.values().flat_map(|s| &s.parts);
        parts.map(|p| format!("{}:{}", p.c, p.m)).collect()
    }

    /// Forgets uploads, and returns their pieces.
    fn take(&self, old: impl Fn(&str) -> bool) -> Vec<Copied> {
        if !self.sent.lock().unwrap().keys().any(|k| old(k)) {
            return Vec::new();
        }
        self.change(|all| {
            let keys: Vec<String> = all.keys().filter(|k| old(k)).cloned().collect();
            let gone = keys.iter().filter_map(|k| all.remove(k));
            gone.flat_map(|s| s.parts).collect()
        })
    }
}

/// Frees the link for the next round, also when the work is dropped.
struct Busy<'a>(&'a LocalShares, String);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        let was = self.0.busy.lock().unwrap().remove(&self.1);
        if was.is_some_and(|(_, again)| again) {
            self.0.wake.notify_one();
        }
    }
}

impl DriveEngine {
    /// Names this PC for the service.
    pub(super) fn pc_id(&self) -> TdResult<String> {
        let known = self.config().pc_id;
        if !known.is_empty() {
            return Ok(known);
        }
        self.change_config(|c| {
            // Somebody else may have asked at the same time.
            if c.pc_id.is_empty() {
                c.pc_id = random_text(9);
            }
            c.pc_id.clone()
        })
    }

    fn this_pc(&self) -> TdResult<Pc> {
        let id = self.pc_id()?;
        let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
        Ok(Pc { id, name })
    }

    pub(super) fn is_here(&self, src: &Source) -> bool {
        src.pc.as_ref().is_some_and(|p| p.id == self.config().pc_id)
    }

    fn local_link(&self, path: &str) -> Option<Link> {
        let k = self.sharing.known.lock().unwrap();
        let hit = |l: &&Link| {
            let s = l.source();
            self.is_here(&s) && s.path.to_lowercase() == path.to_lowercase()
        };
        k.links.values().find(hit).cloned()
    }

    /// Refuses what must not get out by accident.
    fn check_local(&self, path: &str) -> TdResult<PathBuf> {
        let p = PathBuf::from(path);
        if !p.is_absolute() || p.file_name().is_none() {
            return Err(TdError::InvalidInput("Choose a file or a folder".into()));
        }
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let plain = |p: &Path| PathBuf::from(real(p).to_string_lossy().to_lowercase());
        let (own, it) = (plain(self.data_dir()), plain(&p));
        if own.starts_with(&it) || it.starts_with(&own) {
            return Err(TdError::InvalidInput(
                "This folder holds the sign-in of Orbstow, so it cannot be shared.".into(),
            ));
        }
        Ok(p)
    }

    pub(super) async fn shareable_local(&self, path: &str) -> TdResult<Shareable> {
        let p = self.check_local(path)?;
        if self.sharing.access().is_some() {
            self.refresh_list(3_000).await?;
        }
        let link = self.local_link(path);
        let found = blocking({
            let p = p.clone();
            move || scan(&p)
        })
        .await;
        let found = match (found, &link) {
            // The link keeps what was sent, so it can still be changed.
            (Err(TdError::NotFound(_)), Some(l)) => Found {
                kind: l.state.kind,
                files: Vec::new(),
                unreadable: None,
            },
            (r, _) => r?,
        };
        let sum = |f: &dyn Fn(&LocalFile) -> bool| found.files.iter().filter(|x| f(x)).map(|x| x.size).sum();
        Ok(Shareable {
            drive_id: String::new(),
            path: path.into(),
            name: name_of(&p),
            kind: found.kind,
            size: sum(&|_| true),
            files: found.files.len() as u32,
            encrypted_bytes: 0,
            convert_bytes: sum(&|f| needs_copy(&f.name)),
            uploading: false,
            link: link.map(|l| self.describe(&l)),
        })
    }

    pub(super) async fn share_local(&self, path: &str, set: LinkSettings) -> TdResult<SharedLink> {
        let what = self.shareable_local(path).await?;
        let old = self.local_link(path);
        let pc = self.this_pc()?;
        let playable = set
            .playable
            .unwrap_or_else(|| old.as_ref().is_some_and(|l| l.source().playable));
        let source = Source {
            path: path.into(),
            pc: Some(pc),
            playable,
            ..Default::default()
        };
        let source = serde_json::to_string(&source)?;
        let p = PathBuf::from(path);
        let found = blocking(move || scan(&p)).await.ok();
        let token = old.map_or_else(|| random_text(16), |l| l.state.token);
        let link = self
            .apply(&token, set, |l| {
                let l = l.get_or_insert_with(|| Link::new(&token, what.kind, &what.name));
                l.state.source = source;
                // What has changed in a link that exists is found out with the next upload.
                if let Some(f) = found.filter(|_| l.items.as_ref().is_none_or(Vec::is_empty)) {
                    l.items = Some(plan_local(&f.files, &[], |_, _| false).0);
                }
            })
            .await;
        self.sharing.local.wake.notify_one();
        link
    }

    // ── Sending ──────────────────────────────────────────────────────────────

    /// Every link has a task of its own, so a film of many hours does not hold up a small file.
    pub(crate) async fn run_local_shares(self: Arc<Self>) {
        let mut wait = Duration::from_secs(5);
        loop {
            tokio::select! {
                _ = self.stopped() => return,
                _ = self.sharing.local.wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
            wait = LOOK_EVERY;
            if self.sharing.access().is_none() || self.sharing.is_resting() || self.limiter.is_paused() {
                continue;
            }
            let listed = self.refresh_list(10 * LIST_FRESH_MS).await;
            let replaced = self.replace_lost().await;
            if let Err(e) = listed.and(replaced) {
                tracing::info!("Links were not checked: {e}");
                continue;
            }
            self.forget_removed().await;
            for token in self.local_links() {
                let me = self.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = me.follow_local(&token) => {}
                        _ = me.stopped() => {}
                    }
                });
            }
        }
    }

    /// Uploads for links that were removed on another PC.
    async fn forget_removed(&self) {
        let links: HashSet<String> = self.sharing.known.lock().unwrap().links.keys().cloned().collect();
        let old = self
            .sharing
            .local
            .take(|k| !links.contains(k.split('\n').next().unwrap_or_default()));
        if let Err(e) = self.delete_copies(old.iter()).await {
            tracing::info!("Pieces of a removed link were not deleted yet: {e}");
        }
    }

    /// Brings the links to files of this PC up to date, and waits until that is done.
    pub async fn follow_local_files(&self) {
        let all = self.local_links();
        futures_util::future::join_all(all.iter().map(|t| self.follow_local(t))).await;
    }

    fn local_links(&self) -> Vec<String> {
        let k = self.sharing.known.lock().unwrap();
        let here = k.links.iter().filter(|(_, l)| self.is_here(&l.source()));
        here.map(|(t, _)| t.clone()).collect()
    }

    async fn follow_local(&self, token: &str) {
        let waits = {
            let k = self.sharing.known.lock().unwrap();
            k.trouble.get(token).is_some_and(|t| now_ms() < t.next_ms)
        };
        let cancel = CancellationToken::new();
        {
            let mut busy = self.sharing.local.busy.lock().unwrap();
            if let Some(b) = busy.get_mut(token) {
                b.1 = true;
                return;
            }
            if waits {
                return;
            }
            busy.insert(token.into(), (cancel.clone(), false));
        }
        let _busy = Busy(&self.sharing.local, token.into());
        let r = self.prepare_local(token, &cancel).await;
        self.settle(token, r.map(|()| None));
        self.sharing.settled.notify_one();
    }

    async fn prepare_local(&self, token: &str, cancel: &CancellationToken) -> TdResult<()> {
        let source = self.known_link(token)?.source();
        let root = PathBuf::from(&source.path);
        let look = || blocking(scan_of(root.clone()));
        let mut found = look().await;
        if matches!(found, Err(TdError::NotFound(_))) && !source.gone {
            // Many programs save a file by replacing it. Then it is missing for a moment.
            tokio::time::sleep(Duration::from_millis(REST_MS as u64)).await;
            found = look().await;
        }

        // Finding out what to do excludes the converter. Sending does not.
        let steady = self.sharing.preparing.lock().await;
        let link = self.known_link(token)?;
        let have = self.items_of(token).await?;
        if link.has_ended() {
            self.forget_uploads(token).await?;
            return self.empty_link(token, &have).await;
        }
        let mut source = link.source();
        let name = &link.state.name;
        let found = match found {
            Err(TdError::NotFound(_)) => {
                // A USB drive may come back. Until then visitors keep what was sent.
                if !source.gone {
                    source.gone = true;
                    let text = serde_json::to_string(&source)?;
                    self.put_items(token, &have, Some((&text, name))).await?;
                }
                return match have.iter().all(Item::is_ready) {
                    true => Ok(()),
                    false => Err(TdError::NotFound(format!(
                        "“{name}” is not on this PC any more, so it was not sent completely"
                    ))),
                };
            }
            r => r?,
        };
        if found.kind != link.state.kind {
            return Err(TdError::InvalidInput(format!(
                "“{name}” was a file and is a folder now, or the other way round. Share it again."
            )));
        }
        if source.gone && found.kind == LinkKind::File && !have.iter().any(|i| found.files[0].is_version(&i.from)) {
            return Err(TdError::InvalidInput(
                "Another file has this name now. Share it again to show it in the link.".into(),
            ));
        }
        source.gone = false;
        let text = serde_json::to_string(&source)?;
        let (files, before) = (found.files.clone(), have.clone());
        let plan = move || Ok(plan_local(&files, &before, |f, i| f.has_fingerprint(&i.from)));
        let (mut items, todo) = blocking(plan).await?;
        if !source.playable {
            items.iter_mut().for_each(|i| i.playable = None);
        }
        if items != have || text != link.state.source {
            self.put_items(token, &items, Some((&text, name))).await?;
        }
        drop(steady);
        self.delete_unused(&have, &items).await?;
        // What was sent of versions that no longer exist.
        let keys: HashSet<String> = todo.iter().map(|f| f.key(token)).collect();
        let prefix = format!("{token}\n");
        let old = self.sharing.local.take(|k| k.starts_with(&prefix) && !keys.contains(k));
        self.delete_copies(old.iter()).await?;

        // Programs save large files little by little. Those wait until they have come to rest.
        let rested = now_ms() - REST_MS;
        let (todo, fresh): (Vec<_>, Vec<_>) = todo.into_iter().partition(|f| f.mtime < rested);
        if !todo.is_empty() {
            self.send_files(token, name, todo, cancel).await?;
        }
        if !fresh.is_empty() {
            tokio::time::sleep(Duration::from_millis(REST_MS as u64)).await;
            let (still, moving): (Vec<_>, Vec<_>) = fresh.into_iter().partition(LocalFile::is_unchanged);
            if !still.is_empty() {
                self.send_files(token, name, still, cancel).await?;
            }
            if !moving.is_empty() {
                self.sharing.local.wake.notify_one();
            }
        }
        match found.unreadable {
            Some(dir) => Err(TdError::PermissionDenied(format!(
                "Windows does not let you read “{dir}”. The link shows the other files."
            ))),
            None => Ok(()),
        }
    }

    async fn send_files(
        &self,
        token: &str,
        name: &str,
        todo: Vec<LocalFile>,
        cancel: &CancellationToken,
    ) -> TdResult<()> {
        let total: u64 = todo.iter().map(|f| f.size).sum();
        // Continues where the last round has stopped.
        let before = |f: &LocalFile| {
            let sent = self.sharing.local.sent.lock().unwrap();
            let parts = sent.get(&f.key(token)).map(|s| s.parts.iter().map(|p| p.size).sum());
            AtomicU64::new(parts.unwrap_or(0))
        };
        let done: Vec<AtomicU64> = todo.iter().map(before).collect();
        let latest = AtomicU64::new(0);
        let show = |i: usize, bytes: u64| {
            done[i].store(bytes, Relaxed);
            latest.store(i as u64, Relaxed);
            let all = done.iter().map(|d| d.load(Relaxed)).sum();
            self.set_job(token, name, "Uploading", all, total);
        };
        show(0, done[0].load(Relaxed));

        // Visitors see the progress of the file that moved last.
        let report = async {
            while self.known_link(token).is_ok_and(|l| !l.has_ended()) {
                let i = latest.load(Relaxed) as usize;
                let (f, sent) = (&todo[i], done[i].load(Relaxed));
                let looks = self.report(token, &f.name, sent, f.size).await.unwrap_or(0);
                tokio::time::sleep(REPORT[usize::from(looks == 0)]).await;
            }
            // Removed on another PC, or its time is over.
            cancel.cancel();
            std::future::pending::<()>().await;
        };
        let send = async {
            // Boxed, because the compiler cannot prove otherwise that this may change threads.
            let work = (0..todo.len()).map(|i| {
                let (f, show) = (&todo[i], &show);
                async move { (f, self.send_local(token, f, &move |b| show(i, b), cancel).await) }.boxed()
            });
            let mut work = stream::iter(work.collect::<Vec<_>>()).buffer_unordered(AT_ONCE);
            let (mut ready, mut first, mut written) = (Vec::new(), None, std::time::Instant::now());
            while let Some((f, r)) = work.next().await {
                match r {
                    Ok((parts, print)) => ready.push((f, parts, print)),
                    // The others are sent all the same.
                    Err(e) => drop(first.get_or_insert(e)),
                }
                if written.elapsed() > WRITE_EVERY {
                    self.put_ready(token, std::mem::take(&mut ready)).await?;
                    written = std::time::Instant::now();
                }
            }
            self.put_ready(token, ready).await?;
            first.map_or(Ok(()), Err)
        };
        tokio::select! {
            r = send => r,
            _ = report => Ok(()),
        }
    }

    /// Returns how many pages are open.
    async fn report(&self, token: &str, path: &str, done: u64, total: u64) -> Option<u64> {
        let access = self.sharing.access()?;
        let body = serde_json::json!({ "path": path, "done": done, "total": total });
        let url = format!("links/{token}/progress");
        let body = Some(body.to_string().into_bytes());
        let raw = self
            .sharing
            .call(&access, reqwest::Method::PUT, &url, body)
            .await
            .ok()?;
        let answer: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        answer["watching"].as_u64()
    }

    /// Sends one file and returns its messages and its fingerprint.
    async fn send_local(
        &self,
        token: &str,
        f: &LocalFile,
        show: &(dyn Fn(u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> TdResult<(Vec<Copied>, String)> {
        let _place = tokio::select! {
            p = self.limiter.acquire() => p.for_bytes(f.size),
            _ = cancel.cancelled() => return Err(TdError::Cancelled),
        };
        let account = match self.is_sandbox() {
            true => None,
            false => Some(self.main_account()?),
        };
        let uploads = &self.sharing.local;
        let key = f.key(token);
        let saved = uploads.sent.lock().unwrap().get(&key).cloned();
        let channels = self.sharing.service()?.channels;
        // Pieces in a channel that was deleted are lost.
        let there = |s: &Sent| s.parts.iter().all(|p| channels.iter().any(|c| c.id == p.c));
        let mut sent = saved.filter(there).unwrap_or_else(|| {
            let mut s = Sent::default();
            s.next_piece();
            s
        });
        let mut again = 0;
        loop {
            let at: u64 = sent.parts.iter().map(|p| p.size).sum();
            if at >= f.size {
                break;
            }
            let channel = self.shared_channel(account.as_deref()).await?;
            let len = PLAIN_PART.min(f.size - at);
            let source = PartSource::open(&f.path, at, len, None).map_err(|e| match e {
                TdError::Io(e) => trouble_with(&f.path, e),
                e => e,
            })?;
            uploads.change(|all| all.insert(key.clone(), sent.clone()));
            let reached = AtomicU32::new(sent.blocks);
            let progress = |bytes: u64, blocks: u32| {
                reached.store(blocks, Relaxed);
                show(at + bytes.min(len));
                if blocks.is_multiple_of(SAVE_EVERY_BLOCKS) {
                    uploads.change(|all| {
                        if let Some(s) = all.get_mut(&key) {
                            s.blocks = blocks;
                        }
                    });
                }
            };
            let got = self
                .storage_for(None)
                .upload_part(UploadRequest {
                    chat: &channel,
                    file_name: &f.title(),
                    caption: &with_upload_id(&sent.upload_id, PIECE),
                    source: &source,
                    upload_id: &sent.upload_id,
                    file_id: sent.file_id,
                    start_block: sent.blocks,
                    progress: &progress,
                    cancel,
                })
                .await;
            match got {
                Ok(m) => {
                    sent.parts.push(Copied {
                        c: channel.id.clone(),
                        m,
                        size: len,
                    });
                    sent.next_piece();
                    uploads.change(|all| all.insert(key.clone(), sent.clone()));
                }
                // Telegram keeps unfinished pieces only for some time.
                Err(TdError::UploadExpired) if again < 3 => {
                    sent.next_piece();
                    again += 1;
                }
                Err(TdError::ChannelMissing(_)) if again < 3 => {
                    self.forget_channel(&channel)?;
                    sent = Sent::default();
                    sent.next_piece();
                    again += 1;
                }
                Err(e) => {
                    sent.blocks = reached.load(Relaxed);
                    uploads.change(|all| all.insert(key.clone(), sent.clone()));
                    return Err(e);
                }
            }
            if !f.is_unchanged() {
                // A mix of two versions must never be shown.
                uploads.change(|all| all.remove(&key));
                self.delete_copies(sent.parts.iter()).await?;
                self.sharing.local.wake.notify_one();
                return Err(changed_meanwhile(f));
            }
        }
        let file = f.clone();
        let print = blocking(move || file.fingerprint().map_err(|e| trouble_with(&file.path, e))).await?;
        // For a change after the last piece.
        if !f.is_unchanged() {
            uploads.change(|all| all.remove(&key));
            self.delete_copies(sent.parts.iter()).await?;
            self.sharing.local.wake.notify_one();
            return Err(changed_meanwhile(f));
        }
        Ok((sent.parts, print))
    }

    /// Shows finished files in the link, unless it changed meanwhile.
    async fn put_ready(&self, token: &str, ready: Vec<(&LocalFile, Vec<Copied>, String)>) -> TdResult<()> {
        if ready.is_empty() {
            return Ok(());
        }
        let _one = self.sharing.preparing.lock().await;
        let have = self.items_of(token).await.unwrap_or_default();
        let closed = self.known_link(token).is_ok_and(|l| l.has_ended()) || self.known_link(token).is_err();
        let mut items = have.clone();
        let mut lost = Vec::new();
        for (f, parts, print) in &ready {
            match items.iter_mut().find(|i| i.path == f.name && !closed) {
                Some(i) => {
                    *i = f.item(parts.clone());
                    i.from = format!("{}:{print}", f.mark());
                }
                None => lost.extend(parts.iter().cloned()),
            }
        }
        if items != have {
            self.put_items(token, &items, None).await?;
        }
        self.sharing.local.change(|all| {
            for (f, ..) in &ready {
                all.remove(&f.key(token));
            }
        });
        self.delete_copies(lost.iter()).await?;
        self.delete_unused(&have, &items).await
    }

    /// Deletes what was sent for a link that is switched off.
    pub(super) async fn forget_uploads(&self, token: &str) -> TdResult<()> {
        let prefix = format!("{token}\n");
        let old = self.sharing.local.take(|k| k.starts_with(&prefix));
        self.delete_copies(old.iter()).await
    }

    /// The original of a film in a link, when it lies here unchanged.
    pub(super) fn local_film(&self, src: &Source, kind: LinkKind, item: &Item) -> Option<PathBuf> {
        let root = PathBuf::from(&src.path);
        let path = match kind {
            LinkKind::File => root,
            LinkKind::Folder => root.join(item.path.replace('/', "\\")),
        };
        let meta = std::fs::metadata(&path).ok()?;
        let same = LocalFile::at(&path, item.path.clone(), &meta).is_version(&item.from);
        (same && self.is_here(src)).then_some(path)
    }
}

impl LocalFile {
    fn item(&self, parts: Vec<Copied>) -> Item {
        Item {
            path: self.name.clone(),
            size: self.size,
            mtime: self.mtime,
            parts,
            from: self.mark(),
            playable: None,
        }
    }
}

fn changed_meanwhile(f: &LocalFile) -> TdError {
    TdError::Storage(format!(
        "“{}” was changed while it was being sent. It is sent again.",
        f.title()
    ))
}

/// What the link shows now, and the files that still have to be sent. Visitors keep the old
/// version of a file until the new one is there.
fn plan_local(
    files: &[LocalFile],
    have: &[Item],
    same_content: impl Fn(&LocalFile, &Item) -> bool,
) -> (Vec<Item>, Vec<LocalFile>) {
    let mut todo = Vec::new();
    let items = files.iter().map(|f| {
        let old = have.iter().find(|i| i.path == f.name);
        let there = |i: &&Item| f.size > 0 && f.is_version(&i.from) && i.is_ready();
        // Moved or copied inside the folder: the same content somewhere else.
        let moved = || have.iter().filter(there).find(|i| same_content(f, i));
        match (old.filter(there).or_else(moved), old) {
            (Some(i), _) => Item {
                path: f.name.clone(),
                ..i.clone()
            },
            _ if f.size == 0 => f.item(Vec::new()),
            (None, old) => {
                todo.push(f.clone());
                match old {
                    Some(i) if i.is_ready() => i.clone(),
                    _ => f.item(Vec::new()),
                }
            }
        }
    });
    (items.collect(), todo)
}

pub(super) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> TdResult<T> + Send + 'static) -> TdResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| TdError::Storage(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64, mtime: i64) -> LocalFile {
        LocalFile {
            name: name.into(),
            path: name.into(),
            size,
            mtime,
        }
    }

    #[test]
    fn only_new_content_is_sent() {
        let part = |m| {
            vec![Copied {
                c: "1".into(),
                m,
                size: 5,
            }]
        };
        let have = [
            file("a", 5, 1).item(part(1)),
            file("x/b", 5, 2).item(part(2)),
            file("x/c", 5, 4).item(part(3)),
        ];
        let now = [
            file("a", 6, 9),
            file("y/b", 5, 2),
            file("new", 5, 3),
            file("empty", 0, 3),
            file("z/c", 5, 4),
        ];
        let (items, todo) = plan_local(&now, &have, |f, _| f.name != "z/c");
        assert_eq!(items[0], have[0], "the old version stays until the new one is there");
        assert_eq!((items[1].path.as_str(), &items[1].parts), ("y/b", &part(2)), "moved");
        assert!(!items[2].is_ready() && items[3].is_ready());
        let names: Vec<&str> = todo.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["a", "new", "z/c"],
            "the same name, size and time are not enough"
        );
    }

    #[test]
    fn a_fingerprint_notices_other_content() {
        let d = tempfile::tempdir().unwrap();
        let make = |name: &str, data: &[u8]| {
            std::fs::write(d.path().join(name), data).unwrap();
            LocalFile {
                path: d.path().join(name),
                ..file(name, data.len() as u64, 7)
            }
        };
        let mut large = vec![3u8; (SAMPLES * SAMPLE) as usize + 4321];
        for data in [vec![1u8; 10], large.clone()] {
            let (a, mut changed) = (make("a", &data), data);
            let from = format!("{}:{}", a.mark(), a.fingerprint().unwrap());
            assert!(a.is_version(&from) && make("b", &changed).has_fingerprint(&from));
            *changed.last_mut().unwrap() += 1;
            let other = make("c", &changed);
            assert!(other.is_version(&from) && !other.has_fingerprint(&from));
        }
        large.truncate(5);
        assert!(!make("d", &large).is_version("pc:50:7"));
    }

    #[test]
    fn folders_are_read_without_helper_files_and_circles() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("In/Deep")).unwrap();
        for f in ["b.txt", "In/Deep/a.txt", "desktop.ini", "In/Thumbs.db", "~$plan.docx"] {
            std::fs::write(d.path().join(f), b"x").unwrap();
        }
        let f = scan(d.path()).unwrap();
        let names: Vec<&str> = f.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["In/Deep/a.txt", "b.txt"]);
        assert!(matches!(scan(&d.path().join("none")), Err(TdError::NotFound(_))));
    }
}
