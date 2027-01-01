//! The web page with all files, behind a password of the user.
//!
//! The page cannot write to a drive. This module sends the service a list of each drive, and
//! carries out the changes that were made on the page, with the same functions as Explorer. The
//! last change that was carried out is part of the drive's index, so no PC does it twice.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::*;
use crate::folders::is_top_level;
use crate::telegram::BotUser;
use crate::util::{key_of, norm_path, parent_of, TRASH_ROOT};

const IDLE: Duration = Duration::from_secs(30);
/// While somebody uses the page.
const ACTIVE: Duration = Duration::from_secs(3);
/// Programs often write a file in several steps.
const QUIET_MS: i64 = 1_000;
/// Between two backups that are made only for the page.
const SAVE_GAP_MS: i64 = 15_000;
const SEND_AT_ONCE: usize = 4_000_000;
const MIN_PASSWORD: usize = 8;
const ADMITTED: &str = "web_bot";
/// In place of the revision: the page knows nothing of what is in the drive.
const ENCRYPTED: u64 = u64::MAX;
const TRASH_KEY: &str = "/.trash";

#[derive(Default)]
pub(super) struct WebPage {
    /// Not set when the service is too old for it.
    on: Mutex<Option<bool>>,
    /// What this PC knows to be on the service, by the tag of the drive.
    sent: Mutex<HashMap<String, Sent>>,
    /// Changes that did not work, until the service knows.
    failed: Mutex<HashMap<String, Vec<(u64, String)>>>,
    next_admit_ms: std::sync::atomic::AtomicI64,
    /// One round at a time.
    round: tokio::sync::Mutex<()>,
    wake: tokio::sync::Notify,
    /// The page is off, but not all changes made on it are in the drives.
    closing: AtomicBool,
    /// The service has to be asked, because something has happened there.
    due: AtomicBool,
    /// Somebody uses the page.
    active: AtomicBool,
    /// The number of reports it is from, and when.
    sign_ins: Mutex<Option<(u64, i64, Vec<WebSignIn>)>>,
    /// When it was asked for the last time, and which drives this PC had then.
    asked: Mutex<(i64, Vec<String>)>,
}

impl WebPage {
    pub(super) fn ask(&self) {
        self.due.store(true, Relaxed);
        self.wake.notify_one();
    }

    pub(super) fn set_on(&self, on: Option<bool>) {
        let was = std::mem::replace(&mut *self.on.lock().unwrap(), on);
        if on == Some(true) && was != on {
            self.ask();
        }
    }

    pub(super) fn on(&self) -> Option<bool> {
        *self.on.lock().unwrap()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Sent {
    /// Everything the list is made of.
    made_of: (u64, usize, String, String),
    sum: String,
    /// The bot is in all channels.
    complete: bool,
}

#[derive(Deserialize)]
struct Poll {
    on: bool,
    active: bool,
    /// There are changes, maybe for another PC. If that one does not do it, this one has to.
    #[serde(default)]
    waiting: bool,
    /// The page is off, and the service keeps only the changes that are not in the drives yet.
    #[serde(default)]
    closing: bool,
    /// The bot that the service has now. The channels in `rooms` are open for this one.
    #[serde(default)]
    bot: Option<String>,
    drives: HashMap<String, Remote>,
}

/// What the service has of a drive.
#[derive(Default, Deserialize)]
struct Remote {
    at: i32,
    op: u64,
    sum: String,
    rooms: HashMap<String, String>,
    ops: Vec<(u64, Op)>,
}

/// The file that the user saw: size, time and its messages. An upload may be stored with another
/// time, and a file can move to another channel, but never both at once.
#[derive(Debug, Clone, Deserialize)]
struct Shown(u64, i64, #[serde(default)] Option<String>);
type Seen = Option<Shown>;

/// A change made on the page, see `share/src/tree.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
enum Op {
    Mkdir {
        path: String,
    },
    Add {
        path: String,
        size: u64,
        mtime: i64,
        parts: Vec<Copied>,
        replace: bool,
    },
    Move {
        from: String,
        to: String,
        is: Seen,
    },
    Copy {
        from: String,
        to: String,
        is: Seen,
    },
    Delete {
        path: String,
        is: Seen,
        at: i64,
    },
    Restore {
        path: String,
        was: Option<(String, i64)>,
    },
}

impl Op {
    /// For the note on the page when it did not work.
    fn failed(&self, e: &TdError) -> String {
        let (path, what) = match self {
            Self::Mkdir { path } => (path, "created"),
            Self::Add { path, .. } => (path, "added to the drive"),
            Self::Move { from, .. } => (from, "moved"),
            Self::Copy { from, .. } => (from, "copied"),
            Self::Delete { path, .. } => (path, "deleted"),
            Self::Restore { path, .. } => (path, "restored"),
        };
        let name = base_of(path);
        format!("“{name}” was not {what}. {}", e.user_message())
    }
}

#[derive(Serialize)]
struct DriveInput<'a> {
    label: &'a str,
    color: &'a str,
    encrypted: bool,
    home: Option<&'a str>,
    at: i32,
    op: u64,
    rooms: &'a BTreeMap<String, String>,
    dirs: &'a BTreeMap<String, String>,
    sum: &'a str,
    failed: &'a [(u64, String)],
}

#[derive(Deserialize)]
struct Taken {
    #[serde(default)]
    need: Vec<String>,
    #[serde(default)]
    stale: bool,
}

/// One sign-in on the page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSignIn {
    pub id: String,
    pub at: i64,
    pub last: i64,
    /// It can still use the page.
    pub active: bool,
    pub uploads: u32,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub system: Option<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub network: Option<String>,
    pub ip: Option<String>,
}

fn sum_of(data: &[u8]) -> String {
    hex::encode(&Sha256::digest(data)[..16])
}

/// The channels that the bot was let into, for this bot only.
#[derive(Default, Serialize, Deserialize)]
struct Admitted {
    bot: String,
    chats: Vec<ChatRef>,
}

/// Whether the next channel would fail for the same reason.
fn concerns_all(e: &TdError) -> bool {
    matches!(e, TdError::FloodWait { .. } | TdError::Offline(_))
}

/// Every folder in small letters, with its content as the page reads it.
fn folders_of(idx: &IndexStore, open: &HashSet<String>) -> BTreeMap<String, Vec<u8>> {
    let mut all: BTreeMap<String, [BTreeMap<String, Value>; 2]> = BTreeMap::new();
    all.entry("/".into()).or_default();
    for n in idx.iter().filter(|n| !n.replaced) {
        let (key, parent) = (key_of(&n.path), key_of(&parent_of(&n.path)));
        let mut line = vec![json!(n.name())];
        if n.is_dir() {
            all.entry(key.clone()).or_default();
        } else {
            line.push(json!(n.size));
        }
        line.push(json!(n.mtime));
        if !n.is_dir() {
            let readable = |p: &FilePart| match &p.chat {
                Some(c) if c.is_channel() && !p.encrypted && open.contains(&c.id) => {
                    Some(json!([c.id, p.msg_id, p.size]))
                }
                _ => None,
            };
            line.push(match n.pending {
                Some(_) => Value::Null,
                None => json!(n
                    .parts
                    .iter()
                    .map(readable)
                    .collect::<Option<Vec<_>>>()
                    .unwrap_or_default()),
            });
        }
        if let (Some(from), true) = (&n.trashed_from, parent == TRASH_KEY) {
            line.push(json!([from, n.trashed_at.unwrap_or(n.mtime)]));
        }
        all.entry(parent).or_default()[usize::from(!n.is_dir())].insert(key, Value::Array(line));
    }
    let body = |[d, f]: [BTreeMap<String, Value>; 2]| {
        let list = |m: BTreeMap<String, Value>| m.into_values().collect::<Vec<_>>();
        json!({ "d": list(d), "f": list(f) }).to_string().into_bytes()
    };
    all.into_iter().map(|(k, b)| (k, body(b))).collect()
}
fn fits(n: Option<&Node>, seen: &Seen) -> bool {
    match (n, seen) {
        (Some(n), Some(Shown(size, mtime, mark))) => {
            // All of them, because only a later part of a large file may have changed.
            let messages = || {
                let one = |p: &FilePart| Some(format!("{}:{}", p.chat.as_ref()?.id, p.msg_id));
                Some(n.parts.iter().map(one).collect::<Option<Vec<_>>>()?.join(","))
            };
            // Another version of the same size has another time, see `distinct_mtime`.
            !n.is_dir() && n.size == *size && (n.mtime == *mtime || mark.is_some() && *mark == messages())
        }
        (Some(n), None) => n.is_dir(),
        (None, _) => false,
    }
}

fn changed_meanwhile() -> TdError {
    TdError::InvalidInput("It was changed on a PC at the same time.".into())
}

impl DriveRuntime {
    async fn web_op(&self) -> u64 {
        self.index.read().await.meta().web_op
    }

    /// Does what the user did on the page. A change that is already done is fine, because a PC may
    /// have been switched off before it could say so.
    async fn carry_out(&self, id: u64, op: &Op) -> TdResult<()> {
        match op {
            Op::Mkdir { path } => {
                Self::check_writable(path)?;
                {
                    let mut idx = self.index.write().await;
                    idx.mkdirp(path)?;
                    idx.flush()?;
                }
                self.touch();
                self.folders_changed();
                Ok(())
            }
            Op::Add {
                path,
                size,
                mtime,
                parts,
                replace,
            } => self.adopt(path, *size, *mtime, parts, *replace).await,
            Op::Move { from, to, is } => self.relocate_for_page(id, from, to, is, false).await,
            Op::Copy { from, to, is } => self.relocate_for_page(id, from, to, is, true).await,
            Op::Delete { path, is, at } => {
                Self::check_writable(path)?;
                if self.index.read().await.get(path).is_none() {
                    return Ok(());
                }
                // With the time of the page, which tells this deletion from others.
                match self.delete_at(path, *at, |idx| fits(idx.get(path), is)).await? {
                    true => Ok(()),
                    false => Err(changed_meanwhile()),
                }
            }
            Op::Restore { path, was } => {
                let item = {
                    let idx = self.index.read().await;
                    // It may have another name in the Trash here, but it is the same deletion.
                    let ours = |n: &Node| match was {
                        Some((from, at)) => {
                            n.trashed_at.unwrap_or(n.mtime) == *at
                                && n.trashed_from.as_ref().is_some_and(|t| key_of(t) == key_of(from))
                        }
                        None => key_of(&n.path) == key_of(path),
                    };
                    match idx.list(TRASH_ROOT).into_iter().find(|n| !n.replaced && ours(n)) {
                        Some(n) => n.path,
                        None if was.as_ref().is_some_and(|w| idx.get(&w.0).is_some()) => return Ok(()),
                        None => return Err(TdError::NotFound(norm_path(path))),
                    }
                };
                self.restore_from_trash(&item).await.map(drop)
            }
        }
    }

    async fn relocate_for_page(&self, id: u64, from: &str, to: &str, is: &Seen, copy: bool) -> TdResult<()> {
        Self::check_writable(from)?;
        Self::check_writable(to)?;
        let target = {
            let mut idx = self.index.write().await;
            let same_place = key_of(from) == key_of(to);
            let done = match (is, idx.get(from)) {
                (Some(_), src) if copy || src.is_none() => !same_place && fits(idx.get(to), is),
                (None, None) => idx.get(to).is_some_and(Node::is_dir),
                _ => false,
            };
            if done {
                return Ok(());
            }
            if idx.get(from).is_none() {
                return Err(TdError::NotFound(norm_path(from)));
            }
            if !fits(idx.get(from), is) {
                return Err(changed_meanwhile());
            }
            if same_place && !copy {
                norm_path(to)
            } else {
                // The name was free on the page, but a PC may have used it since.
                let target = idx.free_path(to);
                if !key_of(to).starts_with(&format!("{}/", key_of(from))) {
                    idx.mkdirp(&parent_of(to))?;
                }
                target
            }
        };
        // Saved together, because a second try could not tell that a folder was already copied.
        let note = |idx: &mut IndexStore| {
            let ok = fits(idx.get(from), is);
            if ok {
                idx.update_meta(|m| m.web_op = id);
            }
            ok
        };
        let done = self.move_or_copy_if(from, &target, false, copy, note).await?;
        done.map(drop).ok_or_else(changed_meanwhile)
    }

    /// Takes a file into the drive that the bot has received.
    async fn adopt(&self, path: &str, size: u64, mtime: i64, sent: &[Copied], replace: bool) -> TdResult<()> {
        Self::check_writable(path)?;
        let (path, removed) = {
            let mut idx = self.index.write().await;
            let chat = |id: &str| {
                let m = idx.meta();
                let ours = m.home.iter().chain(m.folders.values().map(|e| &e.chat));
                ours.into_iter().find(|c| c.is_channel() && c.id == id).cloned()
            };
            let parts: Option<Vec<FilePart>> = sent
                .iter()
                .map(|p| {
                    Some(FilePart {
                        size: p.size,
                        ..part_of(&chat(&p.c)?, p.m)
                    })
                })
                .collect();
            let parts = parts.ok_or_else(|| TdError::ChannelMissing(base_of(path)))?;
            if parts.iter().any(|p| idx.is_part_referenced(&p.tag())) {
                return Ok(());
            }
            let mut path = norm_path(path);
            if idx.mkdirp(&parent_of(&path)).is_err() {
                // A file has the name of its folder now. The upload must not be lost.
                path = idx.free_path(&join_path("/", &base_of(&path)));
            }
            let mut mtime = mtime;
            if let Some(old) = idx.get(&path).cloned() {
                if size == 0 && old.size == 0 && !old.is_dir() {
                    return Ok(());
                }
                if replace && !old.is_dir() && old.pending.is_none() {
                    mtime = idx.distinct_mtime(&path, size, mtime);
                    // The page promises that the old one is kept, also when it is a minute old.
                    idx.keep_version(&path, &path, Some(0))?;
                } else {
                    path = idx.free_path(&path);
                }
            }
            let removed = idx.put_file(Node::file(&path, size, parts, mtime))?;
            idx.flush()?;
            (path, removed)
        };
        self.dispose(removed, 10 * 60_000).await?;
        self.mark_misplaced(&path);
        self.folders_changed();
        self.touch();
        Ok(())
    }

    /// Channels that hold files of this drive, with the home channel first.
    async fn rooms(&self) -> Vec<ChatRef> {
        let idx = self.index.read().await;
        let m = idx.meta();
        let active = m.folders.values().filter(|e| !e.detached).map(|e| &e.chat);
        let files = idx.iter().flat_map(|n| &n.parts).filter(|p| p.owned && !p.encrypted);
        let all = m.home.iter().chain(active).chain(files.filter_map(|p| p.chat.as_ref()));
        let mut seen = HashSet::new();
        all.filter(|c| c.is_channel() && seen.insert(c.id.clone()))
            .cloned()
            .collect()
    }
}

impl DriveEngine {
    fn web_service(&self) -> TdResult<Access> {
        let access = self.sharing.service()?.access;
        match self.sharing.web.on() {
            Some(_) => Ok(access),
            None => Err(TdError::InvalidInput(
                "Your sharing service is too old for this page. Update it first.".into(),
            )),
        }
    }

    /// Turns the page on or changes its password. Everybody has to sign in again.
    pub async fn set_web_password(&self, password: &str) -> TdResult<()> {
        if password.chars().count() < MIN_PASSWORD {
            return Err(TdError::InvalidInput(format!(
                "Use at least {MIN_PASSWORD} characters for the password"
            )));
        }
        let access = self.web_service()?;
        let body = serde_json::to_vec(&json!({ "password": password }))?;
        self.sharing.call(&access, Method::PUT, "web", Some(body)).await?;
        self.sharing.web.set_on(Some(true));
        self.sharing.web.wake.notify_one();
        Ok(())
    }

    /// Turns the page off at once. Changes that were made on it before are still carried out.
    pub async fn turn_web_off(&self) -> TdResult<()> {
        let access = self.web_service()?;
        self.sharing.call(&access, Method::DELETE, "web", None).await?;
        self.sharing.web.set_on(Some(false));
        self.sharing.web.sent.lock().unwrap().clear();
        self.sharing.web.closing.store(true, Relaxed);
        self.sharing.web.ask();
        if let Err(e) = self.follow_web().await {
            tracing::info!("The last changes of the web page have to wait: {e}");
        }
        Ok(())
    }

    /// The newest sign-ins on the page.
    pub async fn web_sign_ins(&self) -> TdResult<Vec<WebSignIn>> {
        let access = self.web_service()?;
        let (live, web) = (&self.sharing.live, &self.sharing.web);
        let news = live.news.sign_ins.load(Relaxed);
        if let Some((n, at, all)) = &*web.sign_ins.lock().unwrap() {
            if live.hears_page() && *n == news && now_ms() - at < LIST_FRESH_MS {
                return Ok(all.clone());
            }
        }
        let raw = self.sharing.call(&access, Method::GET, "web/visits", None).await?;
        let all: Vec<WebSignIn> = serde_json::from_slice(&raw)?;
        *web.sign_ins.lock().unwrap() = Some((news, now_ms(), all.clone()));
        Ok(all)
    }

    pub async fn end_web_sessions(&self) -> TdResult<()> {
        let access = self.web_service()?;
        let end = self.sharing.call(&access, Method::DELETE, "web/visits", None);
        end.await?;
        *self.sharing.web.sign_ins.lock().unwrap() = None;
        Ok(())
    }

    pub(crate) async fn run_web(self: Arc<Self>) {
        let mut wait = IDLE;
        loop {
            tokio::select! {
                _ = self.stopped() => return,
                _ = self.sharing.web.wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
            if self.sharing.access().is_none() || self.sharing.is_resting() || !self.must_ask().await {
                continue; // A look at the drives here costs nothing, so the pace can stay.
            }
            wait = IDLE;
            tokio::select! {
                _ = self.stopped() => return,
                r = self.follow_web() => match r {
                    Ok(true) => wait = ACTIVE,
                    Ok(false) => {}
                    Err(e) => {
                        self.sharing.web.due.store(true, Relaxed);
                        tracing::info!("The web page was not brought up to date: {e}");
                    }
                },
            }
        }
    }

    /// Carries out what was done on the page and sends it the drives. True while somebody uses it.
    pub async fn follow_web(&self) -> TdResult<bool> {
        let _one = self.sharing.web.round.lock().await;
        let drives = self.runtimes().await;
        // Another PC may have turned it on or off.
        let called = self.sharing.web.due.swap(false, Relaxed) && self.sharing.live.hears_page();
        let called = called || self.sharing.web.closing.load(Relaxed);
        if self.sharing.web.on() != Some(true) && !called {
            if self.sharing.web.on() == Some(false) {
                self.dismiss_bot(&drives).await;
            }
            return Ok(false);
        }
        let access = self.sharing.service()?.access;
        let all: Vec<String> = self.config().drives.into_iter().map(|d| d.marker_tag).collect();
        let tags: Vec<String> = drives.iter().map(|d| d.profile().marker_tag).collect();
        let body = serde_json::to_vec(&json!({ "device": self.pc_id()?, "drives": tags, "all": all }))?;
        let raw = self.sharing.call(&access, Method::POST, "web/poll", Some(body)).await?;
        let mut poll: Poll = serde_json::from_slice(&raw)?;
        *self.sharing.web.asked.lock().unwrap() = (now_ms(), all);
        self.sharing.web.set_on(Some(poll.on));
        self.sharing.web.closing.store(poll.closing, Relaxed);
        if poll.waiting {
            self.sharing.web.due.store(true, Relaxed);
        }
        if !poll.on {
            for (rt, tag) in drives.iter().zip(tags) {
                let ops = poll.drives.remove(&tag).map(|r| r.ops).unwrap_or_default();
                if !ops.is_empty() {
                    rt.log_failure(
                        "The last changes of the web page",
                        self.finish_web(&access, rt, &tag, &ops).await,
                    );
                }
            }
            self.dismiss_bot(&drives).await;
            return Ok(false);
        }
        if poll.bot.is_some() && poll.bot != self.sharing.bot_name() {
            // Another PC has changed the bot.
            let state = self.read_state(&access).await?;
            self.take_list(state);
        }
        self.sharing.web.active.store(poll.active, Relaxed);
        for (rt, tag) in drives.iter().zip(tags) {
            let remote = poll.drives.remove(&tag);
            if let Err(e) = self.follow_drive(&access, rt, &tag, remote, poll.active).await {
                rt.log_failure("Updating the web page", Err(e));
            }
        }
        Ok(poll.active)
    }

    /// What was done on the page before it was turned off.
    async fn finish_web(&self, access: &Access, rt: &DriveRuntime, tag: &str, ops: &[(u64, Op)]) -> TdResult<()> {
        rt.sync_index().await?;
        self.carry_out_all(rt, tag, ops).await?;
        let o = rt.sync_index().await?;
        if !o.uploaded && rt.needs_backup().await {
            return Ok(()); // The service asks again, and nothing is done twice.
        }
        for (_, why) in self.sharing.web.failed.lock().unwrap().remove(tag).unwrap_or_default() {
            tracing::info!("A change from the web page did not work: {why}");
        }
        let body = serde_json::to_vec(&json!({ "drive": tag, "op": rt.web_op().await }))?;
        self.sharing.call(access, Method::PUT, "web/done", Some(body)).await?;
        Ok(())
    }

    /// Whether the service may have something new, or this PC has something that the service does not know.
    async fn must_ask(&self) -> bool {
        let web = &self.sharing.web;
        let now = now_ms();
        if !self.sharing.live.hears_page() || web.due.load(Relaxed) {
            return true;
        }
        if web.on() != Some(true) {
            return web.on() == Some(false); // to take the bot out of the channels, without asking
        }
        {
            let (at, had) = &*web.asked.lock().unwrap();
            let has = self.config().drives.into_iter().map(|d| d.marker_tag);
            if now - at > live::ASK_ANYWAY_MS || !has.eq(had.iter().cloned()) || !web.failed.lock().unwrap().is_empty()
            {
                return true;
            }
        }
        for rt in self.runtimes().await {
            let p = rt.profile();
            let sent = web.sent.lock().unwrap().get(&p.marker_tag).cloned();
            let Some(Sent { made_of, complete, .. }) = sent else {
                return true;
            };
            let rev = match made_of.0 {
                ENCRYPTED => ENCRYPTED,
                _ => rt.index.read().await.rev(),
            };
            let same = (made_of.0, &made_of.2, &made_of.3) == (rev, &p.label, &p.color);
            // While nobody looks, changes are sent after the regular backup.
            let later = !web.active.load(Relaxed) && rt.needs_backup().await;
            if (!same && !later) || (!complete && now >= web.next_admit_ms.load(Relaxed)) {
                return true;
            }
        }
        false
    }

    async fn follow_drive(
        &self,
        access: &Access,
        rt: &Arc<DriveRuntime>,
        tag: &str,
        remote: Option<Remote>,
        active: bool,
    ) -> TdResult<()> {
        let p = rt.profile();
        let web = &self.sharing.web;
        let encrypted = p.encryption_enabled || rt.index.read().await.meta().crypto.is_some();
        if encrypted {
            // The page knows only that it exists.
            let sum = sum_of(format!("{}\n{}\nencrypted", p.label, p.color).as_bytes());
            let sent = Sent {
                made_of: (ENCRYPTED, 0, p.label.clone(), p.color.clone()),
                sum: sum.clone(),
                complete: true,
            };
            if remote.is_some_and(|r| r.sum == sum) {
                web.sent.lock().unwrap().insert(tag.into(), sent);
                return Ok(());
            }
            let none = BTreeMap::new();
            let d = DriveInput {
                label: &p.label,
                color: &p.color,
                encrypted,
                home: None,
                at: 0,
                op: 0,
                rooms: &none,
                dirs: &none,
                sum: &sum,
                failed: &[],
            };
            self.put_drive(access, tag, &d).await?;
            web.sent.lock().unwrap().insert(tag.into(), sent);
            return Ok(());
        }

        let is_new = remote.is_none();
        let remote = remote.unwrap_or_default();
        // Another PC may know more until both have exchanged their changes.
        if !rt.synced_since_start() || rt.snapshot() == 0 {
            rt.sync_index().await?;
        }
        let mut saved = !rt.needs_backup().await;
        if !remote.ops.is_empty() {
            if !saved || rt.other_pc_active() {
                rt.sync_index().await?;
            }
            self.carry_out_all(rt, tag, &remote.ops).await?;
            let o = rt.sync_index().await?;
            saved = o.uploaded || !rt.needs_backup().await;
            if !saved {
                return Ok(()); // The service asks again, and nothing is done twice.
            }
        } else if !saved && !is_new {
            let now = now_ms();
            if !active || now - rt.last_change_ms.load(Relaxed) < QUIET_MS {
                return Ok(()); // The regular backup comes first.
            }
            if rt.other_pc_active() {
                if now - rt.last_backup_ms().unwrap_or(0) < SAVE_GAP_MS {
                    return Ok(());
                }
                rt.sync_index().await?;
                saved = !rt.needs_backup().await;
            }
        }

        let admitted = self.admit(rt, &remote).await?;
        let complete = rt.rooms().await.iter().all(|c| admitted.contains(&c.id));
        let made_of = (
            rt.index.read().await.rev(),
            admitted.len(),
            p.label.clone(),
            p.color.clone(),
        );
        let before = web.sent.lock().unwrap().get(tag).cloned();
        let failed = web.failed.lock().unwrap().get(tag).cloned().unwrap_or_default();
        let op = match saved {
            true => rt.web_op().await,
            false => rt.web_op().await.min(remote.op),
        };
        let news = op > remote.op || !failed.is_empty();
        if !news
            && before
                .as_ref()
                .is_some_and(|b| b.made_of == made_of && b.sum == remote.sum)
        {
            return Ok(());
        }

        let (at, home, rooms, bodies) = {
            let idx = rt.index.read().await;
            let m = idx.meta();
            let home = m.home.as_ref().map(|h| h.id.clone());
            let mut rooms = BTreeMap::new();
            for h in home.iter().filter(|h| admitted.contains(*h)) {
                rooms.insert("/".to_string(), h.clone());
            }
            for e in m.folders.values().filter(|e| !e.detached && is_top_level(&e.path)) {
                if admitted.contains(&e.chat.id) {
                    rooms.insert(key_of(&e.path), e.chat.id.clone());
                }
            }
            (rt.snapshot(), home, rooms, folders_of(&idx, &admitted))
        };
        let dirs: BTreeMap<String, String> = bodies.iter().map(|(k, b)| (k.clone(), sum_of(b))).collect();
        let sum = sum_of(&serde_json::to_vec(&(&p.label, &p.color, &home, &rooms, &dirs))?);
        let newer = (at, op) > (remote.at, remote.op) || before.is_none_or(|b| b.sum != sum);
        if (sum != remote.sum && newer) || news {
            let d = DriveInput {
                label: &p.label,
                color: &p.color,
                encrypted,
                home: home.as_deref(),
                at,
                op,
                rooms: &rooms,
                dirs: &dirs,
                sum: &sum,
                failed: &failed,
            };
            let mut r = self.put_drive(access, tag, &d).await?;
            if !r.need.is_empty() {
                let need: HashSet<&str> = r.need.iter().map(String::as_str).collect();
                let mut ready: Vec<(&str, &[u8])> = Vec::new();
                let mut known = HashSet::new();
                for (k, b) in &bodies {
                    let hash = dirs[k].as_str();
                    if need.contains(hash) && known.insert(hash) {
                        ready.push((hash, b));
                    }
                }
                self.put_bodies(access, &ready).await?;
                r = self.put_drive(access, tag, &d).await?;
            }
            if r.stale {
                return Ok(()); // Another PC was faster. Its changes arrive here soon.
            }
            if !r.need.is_empty() {
                return Err(TdError::Storage("The service did not keep the list of files".into()));
            }
            web.failed.lock().unwrap().remove(tag);
        }
        web.sent
            .lock()
            .unwrap()
            .insert(tag.into(), Sent { made_of, sum, complete });
        Ok(())
    }

    async fn carry_out_all(&self, rt: &DriveRuntime, tag: &str, ops: &[(u64, Op)]) -> TdResult<()> {
        let mut did = false;
        for (id, op) in ops {
            let before = rt.web_op().await;
            if *id <= before {
                continue;
            }
            match rt.carry_out(*id, op).await {
                Ok(()) => did = true,
                // This PC has a problem, not the change.
                Err(e @ (TdError::Io(_) | TdError::Storage(_) | TdError::DiskFull)) => {
                    rt.index.write().await.update_meta(|m| m.web_op = before);
                    return Err(e);
                }
                Err(e) => {
                    let mut all = self.sharing.web.failed.lock().unwrap();
                    all.entry(tag.into()).or_default().push((*id, op.failed(&e)));
                }
            }
            let mut idx = rt.index.write().await;
            idx.update_meta(|m| m.web_op = *id);
            idx.flush()?;
        }
        if did {
            self.refresh_explorer(&rt.id).await;
        }
        Ok(())
    }

    async fn put_drive(&self, access: &Access, tag: &str, d: &DriveInput<'_>) -> TdResult<Taken> {
        let path = format!("web/drives/{}", tag.replace('#', "%23"));
        let body = serde_json::to_vec(d)?;
        let raw = self.sharing.call(access, Method::PUT, &path, Some(body)).await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    async fn put_bodies(&self, access: &Access, all: &[(&str, &[u8])]) -> TdResult<()> {
        let mut left = all;
        while !left.is_empty() {
            let mut out = b"{".to_vec();
            let mut n = 0;
            while n < left.len() && (n == 0 || out.len() + left[n].1.len() < SEND_AT_ONCE) {
                if n > 0 {
                    out.push(b',');
                }
                out.extend(format!("\"{}\":", left[n].0).bytes());
                out.extend(left[n].1);
                n += 1;
            }
            out.push(b'}');
            self.sharing.call(access, Method::PUT, "web/bodies", Some(out)).await?;
            left = &left[n..];
        }
        Ok(())
    }

    // ── The bot in the channels ──────────────────────────────────────────────

    /// Lets the bot into the channels of a drive. Returns the ids of those it can use.
    async fn admit(&self, rt: &DriveRuntime, remote: &Remote) -> TdResult<HashSet<String>> {
        let bot = self.sharing.bot_name();
        let bot = bot.ok_or_else(|| TdError::Storage("The sharing service has no bot. Set it up again.".into()))?;
        let mut known: Admitted = rt.db.get_json(ADMITTED).unwrap_or_default();
        if known.bot != bot {
            known = Admitted {
                bot: bot.clone(),
                chats: Vec::new(),
            };
        }
        let rooms = rt.rooms().await;
        let mut ids: HashSet<String> = known.chats.iter().map(|c| c.id.clone()).collect();
        // Another PC has done it.
        ids.extend(remote.rooms.values().cloned());
        let missing: Vec<&ChatRef> = rooms.iter().filter(|c| !ids.contains(&c.id)).collect();
        let next = &self.sharing.web.next_admit_ms;
        if !missing.is_empty() && now_ms() >= next.load(Relaxed) {
            let mut users: HashMap<String, BotUser> = HashMap::new();
            for chat in missing {
                match self.set_bot(chat, &bot, true, &mut users).await {
                    Ok(()) => {
                        ids.insert(chat.id.clone());
                        known.chats.push(chat.clone());
                        rt.db.set_json(ADMITTED, &known)?;
                    }
                    Err(e) => {
                        let wait = match &e {
                            TdError::FloodWait { seconds } => *seconds as i64 * 1_000,
                            _ => 5 * 60_000,
                        };
                        next.store(now_ms() + wait, Relaxed);
                        let all_fail = concerns_all(&e);
                        rt.log_failure("Opening a channel for the web page", Err(e));
                        if all_fail {
                            break;
                        }
                    }
                }
            }
        }
        let here: HashSet<String> = rooms.into_iter().map(|c| c.id).collect();
        ids.retain(|i| here.contains(i));
        Ok(ids)
    }

    async fn set_bot(
        &self,
        chat: &ChatRef,
        bot: &str,
        admitted: bool,
        users: &mut HashMap<String, BotUser>,
    ) -> TdResult<()> {
        if self.is_sandbox() {
            return Ok(());
        }
        let account = chat.account.clone().unwrap_or_default();
        let acc = self.accounts().get(&account);
        let acc = acc.ok_or_else(|| TdError::AuthRequired("Sign in to this Telegram account again".into()))?;
        let user = match users.get(&account) {
            Some(u) => *u,
            None => *users.entry(account).or_insert(acc.find_bot(bot).await?),
        };
        acc.set_bot_rights(chat, user, admitted).await
    }

    /// Takes the bot out of the channels again, after the page was turned off.
    async fn dismiss_bot(&self, drives: &[Arc<DriveRuntime>]) {
        let next = &self.sharing.web.next_admit_ms;
        let mut failed_until = 0;
        for rt in drives {
            let Some(mut known) = rt.db.get_json::<Admitted>(ADMITTED).filter(|a| !a.chats.is_empty()) else {
                continue;
            };
            let mut users = HashMap::new();
            for chat in known.chats.clone() {
                if now_ms() < next.load(Relaxed) {
                    return;
                }
                match self.set_bot(&chat, &known.bot, false, &mut users).await {
                    Ok(()) | Err(TdError::ChannelMissing(_)) => {
                        known.chats.retain(|c| c.id != chat.id);
                        rt.log_failure("Closing a channel for the web page", rt.db.set_json(ADMITTED, &known));
                    }
                    Err(e) => {
                        let wait = match &e {
                            TdError::FloodWait { seconds } => *seconds as i64 * 1_000,
                            _ => 60 * 60_000,
                        };
                        let all_fail = concerns_all(&e);
                        failed_until = failed_until.max(now_ms() + wait);
                        rt.log_failure("Closing a channel for the web page", Err(e));
                        if all_fail {
                            next.store(failed_until, Relaxed);
                            return;
                        }
                    }
                }
            }
        }
        if failed_until > 0 {
            next.store(failed_until, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_file_is_known_by_all_its_messages() {
        let part = |m: i32| -> FilePart {
            serde_json::from_value(json!({
                "msg_id": m, "size": 5, "owned": true, "chat": { "type": "channel", "id": "77" }
            }))
            .unwrap()
        };
        let mut n = Node::dir("/film.mp4");
        (n.kind, n.size, n.mtime) = (crate::index::NodeKind::File, 10, 7);
        n.parts = vec![part(1), part(2)];
        let seen = Some(Shown(10, 1, Some("77:1,77:2".into())));
        // An upload may get another time when it is stored.
        assert!(fits(Some(&n), &seen));
        // Saved again at the same size, and only the second part is new.
        n.parts[1] = part(3);
        assert!(!fits(Some(&n), &seen));
        assert!(!fits(None, &seen));
    }
}
