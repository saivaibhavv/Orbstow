//! Several PCs use one drive at the same time and do random things. Whatever the order, no content
//! may get lost and in the end all PCs must show the same files.
//!
//! A failure prints its seed. `SEED=17 cargo test -p td-core --test many_pcs` repeats it, with
//! `TIMES=100` a hundred times, because uploads end at a random moment. `FROM=1000 SEEDS=300` tries
//! 300 others.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{stream, StreamExt};
use td_core::drive::{DriveRuntime, EventBus};
use td_core::drives::{parse_tag, ChannelRole, DriveProfile};
use td_core::index::Node;
use td_core::storage::{MemoryStorage, StorageBackend};
use td_core::uploads::UploadLimiter;
use td_core::util::{base_of, is_in_trash, join_path, key_of};

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> Option<&'a T> {
        (!from.is_empty()).then(|| &from[self.below(from.len())])
    }
}

struct Pc {
    rt: Arc<DriveRuntime>,
    _dir: tempfile::TempDir,
}

impl Pc {
    async fn open(mem: &MemoryStorage, p: &DriveProfile) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (limiter, events) = (UploadLimiter::new(8), EventBus::default());
        let rt = DriveRuntime::open(p.clone(), dir.path().into(), Arc::new(mem.clone()), limiter, events)
            .await
            .unwrap();
        rt.set_test_timing();
        rt.start();
        Self { rt, _dir: dir }
    }

    /// Everything outside the Trash.
    async fn nodes(&self, dirs: bool) -> Vec<String> {
        let idx = self.rt.index.read().await;
        let wanted = |n: &&Node| n.is_dir() == dirs && n.path != "/" && !is_in_trash(&n.path);
        let mut out: Vec<String> = idx.iter().filter(wanted).map(|n| n.path.clone()).collect();
        out.sort();
        out
    }

    async fn write(&self, path: &str, text: &str) -> bool {
        let body = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(text.to_string()))]);
        self.rt.write_file(path, body, None, None).await.is_ok()
    }

    async fn content(&self, node: &Node) -> Result<String, String> {
        let mut s = self.rt.read(node, 0, node.size).await.map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(c) = s.next().await {
            out.extend_from_slice(&c.map_err(|e| e.to_string())?);
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Where each content is, Trash included.
    async fn places(&self) -> BTreeMap<String, BTreeSet<String>> {
        let all: Vec<Node> = self
            .rt
            .index
            .read()
            .await
            .iter()
            .filter(|n| !n.is_dir())
            .cloned()
            .collect();
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for n in all {
            let text = self.content(&n).await.unwrap_or_else(|e| e);
            let waiting = if n.pending.is_some() { " (waiting)" } else { "" };
            out.entry(text).or_default().insert(format!("{}{waiting}", n.path));
        }
        out
    }

    async fn uploaded(&self) {
        for _ in 0..4000 {
            if !self.rt.has_pending_uploads() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("uploads did not finish");
    }
}

/// What happened, to understand a failure.
#[derive(Default)]
struct Log {
    steps: Vec<String>,
    places: Vec<Vec<BTreeMap<String, BTreeSet<String>>>>,
}

impl Log {
    async fn add(&mut self, pcs: &[Pc], what: String) {
        let mut now = Vec::new();
        for pc in pcs {
            now.push(pc.places().await);
        }
        self.steps.push(what);
        self.places.push(now);
    }

    /// Every step after which `text` was somewhere else.
    fn story(&self, text: &str) -> String {
        let mut out = String::new();
        let mut last = Vec::new();
        for (step, pcs) in self.steps.iter().zip(&self.places) {
            let now: Vec<_> = pcs.iter().map(|p| p.get(text).cloned().unwrap_or_default()).collect();
            if now != last {
                out.push_str(&format!("  after {step}\n     {now:?}\n"));
                last = now;
            }
        }
        out
    }
}

const FOLDERS: [&str; 4] = ["Photos", "Work", "Work 2", "photos old"];
const FILES: [&str; 7] = ["a.txt", "b.txt", "A.TXT", "plan.docx", "b (2).txt", "ä.txt", "Work"];

async fn run(seed: u64, at: Arc<AtomicUsize>) -> Result<(), String> {
    let mut r = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mem = MemoryStorage::new();
    let p = DriveProfile {
        safety_copies: false,
        ..DriveProfile::new("T", "Random", "#fff", None)
    };
    let mut pcs = vec![Pc::open(&mem, &p).await];
    pcs[0].write("/start.txt", "start").await;
    pcs[0].uploaded().await;
    pcs[0].rt.sync_index().await.unwrap();
    for _ in 0..2 {
        let pc = Pc::open(&mem, &p).await;
        let found = mem.discover_tagged_channels().await.unwrap();
        let home = found
            .iter()
            .find(|(_, about)| parse_tag(about).is_some_and(|t| t.1 == ChannelRole::Home));
        pc.rt
            .restore_from_telegram(&[], home.map(|h| &h.0), None, None)
            .await
            .unwrap();
        pcs.push(pc);
    }

    // Contents nobody replaced. They must survive, if need be as a conflict copy or in the Trash.
    let mut alive: BTreeSet<String> = ["start".to_string()].into();
    let mut log = Log::default();
    for step in 0..60 {
        at.fetch_add(1, Relaxed);
        let who = r.below(pcs.len());
        let pc = &pcs[who];
        let (files, dirs) = (pc.nodes(false).await, pc.nodes(true).await);
        let some_dir = |r: &mut Random| dirs.get(r.below(dirs.len() + 1)).cloned().unwrap_or("/".into());
        let done = match r.below(14) {
            0..=3 => {
                let (dir, name) = (some_dir(&mut r), FILES[r.below(FILES.len())]);
                let (path, text) = (join_path(&dir, name), format!("{seed}-{step}"));
                let old = pc.rt.index.read().await.get(&path).cloned();
                if let Some(n) = old.filter(|n| !n.is_dir()) {
                    alive.remove(&pc.content(&n).await?);
                }
                if pc.write(&path, &text).await {
                    alive.insert(text.clone());
                }
                format!("write {path} = {text}")
            }
            4 => {
                let path = join_path(&some_dir(&mut r), FOLDERS[r.below(FOLDERS.len())]);
                let ok = pc.rt.create_folder(&path).await.is_ok();
                format!("mkdir {path} {ok}")
            }
            5 | 6 => {
                let all: Vec<String> = files.iter().chain(&dirs).cloned().collect();
                let Some(from) = r.pick(&all).cloned() else { continue };
                let is_dir = dirs.contains(&from);
                let names: &[&str] = if is_dir { &FOLDERS } else { &FILES };
                let to = join_path(&some_dir(&mut r), names[r.below(names.len())]);
                let ok = pc.rt.move_or_copy(&from, &to, false, false).await.is_ok();
                format!("move {from} -> {to} {ok}")
            }
            7 => {
                let all: Vec<String> = files.iter().chain(&dirs).cloned().collect();
                let Some(path) = r.pick(&all).cloned() else { continue };
                let ok = pc.rt.delete(&path).await.is_ok();
                format!("delete {path} {ok}")
            }
            8 => {
                let trash = pc.rt.index.read().await.list("/.Trash");
                let Some(n) = r.pick(&trash).cloned() else { continue };
                let ok = pc.rt.restore_from_trash(&n.path).await.is_ok();
                format!("restore {} (from {:?}) {ok}", n.path, n.trashed_from)
            }
            9 => {
                pc.uploaded().await;
                "wait for uploads".into()
            }
            10 if r.below(3) == 0 => {
                let (a, b) = (&pcs[0].rt, &pcs[1].rt);
                let (x, y) = tokio::join!(a.sync_index(), b.sync_index());
                format!("sync 0 and 1 at once: {:?} {:?}", x.unwrap(), y.unwrap())
            }
            _ => format!("sync {:?}", pc.rt.sync_index().await.unwrap()),
        };
        log.add(&pcs, format!("{step:2} pc{who}: {done}")).await;
    }

    for round in 0..6 {
        for (i, pc) in pcs.iter().enumerate() {
            at.fetch_add(1, Relaxed);
            pc.uploaded().await;
            let done = pc.rt.sync_index().await.unwrap();
            log.add(&pcs, format!("end {round} pc{i}: {done:?}")).await;
        }
    }
    let fail = |what: String| Err(format!("seed {seed}: {what}\n{}", log.steps.join("\n")));
    let mut views = Vec::new();
    for (i, pc) in pcs.iter().enumerate() {
        let all: Vec<Node> = pc
            .rt
            .index
            .read()
            .await
            .iter()
            .filter(|n| !n.is_dir())
            .cloned()
            .collect();
        let mut view = BTreeMap::new();
        for n in all {
            match pc.content(&n).await {
                Ok(text) => view.insert(key_of(&n.path), (base_of(&n.path), text)),
                Err(e) => return fail(format!("pc{i} cannot read {}: {e}", n.path)),
            };
        }
        let there: BTreeSet<&String> = view.values().map(|v| &v.1).collect();
        let lost: Vec<&String> = alive.iter().filter(|t| !there.contains(t)).collect();
        if !lost.is_empty() {
            return fail(format!("pc{i} lost {lost:?}\n{}", log.story(lost[0])));
        }
        let mut dirs = pc.nodes(true).await;
        dirs.iter_mut().for_each(|d| *d = key_of(d));
        views.push((view, dirs));
    }
    for (i, v) in views.iter().enumerate() {
        if *v != views[0] {
            return fail(format!("pc{i} shows {v:#?}\nbut pc0 shows {:#?}", views[0]));
        }
    }
    pcs.iter().for_each(|pc| pc.rt.stop());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_lost_whatever_several_pcs_do() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let seeds: Vec<u64> = match number("SEED") {
        Some(s) => vec![s; number("TIMES").unwrap_or(1) as usize],
        None => {
            let from = number("FROM").unwrap_or(1);
            (from..from + number("SEEDS").unwrap_or(40)).collect()
        }
    };
    let one = |s| async move {
        // Build machines can be very slow, so only standing still counts as a failure.
        let at = Arc::new(AtomicUsize::new(0));
        let mut work = std::pin::pin!(run(s, at.clone()));
        let mut before = usize::MAX;
        loop {
            tokio::select! {
                r = &mut work => return r,
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
            }
            let now = at.load(Relaxed);
            if now == before {
                return Err(format!("seed {s}: it hangs in step {now}"));
            }
            before = now;
        }
    };
    let mut results = stream::iter(seeds).map(|s| tokio::spawn(one(s))).buffer_unordered(6);
    let (mut failed, mut first) = (0, None);
    while let Some(r) = results.next().await {
        if let Err(e) = r.unwrap() {
            println!("FAILURE {e}");
            failed += 1;
            first.get_or_insert(e);
        }
    }
    if let Some(e) = first {
        panic!("{failed} runs failed, for example {e}");
    }
}
