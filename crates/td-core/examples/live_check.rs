//! Checks the engine against real Telegram and prints how fast each step is.
//!
//!     cargo run --release -p td-core --example live_check -- <data folder to copy the sign-in from>
//!
//! With `ORBSTOW_SHARE_URL` and `ORBSTOW_SHARE_KEY` it also checks links with a sharing service,
//! or with `--my-service` with the one of the data folder. What it keeps for the user's other PCs is put back afterwards.
//! With `ORBSTOW_FILM` (an AVI or WMV file) a film that is converted for the browser.
//!
//! With `--large` it only stores and reads a file with a part of 1900 MiB, and with `--setup` it only
//! checks how another PC gets the set-up.
//!
//! With `--on-drive <name>` and `--my-service` it checks the page and links in a new folder of a drive that
//! exists, which needs no new channel. The folder is deleted afterwards. `--links` leaves the page out.
//!
//! It works in a temporary data folder with a *copy* of the sign-in. It creates two drives called
//! "TD-TEST …" and at the end deletes exactly the channels that carry the tags of such drives.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use futures_util::StreamExt;
use grammers_client::tl;
use serde_json::{json, Value};
use td_core::config::AppConfig;
use td_core::drive::DriveRuntime;
use td_core::engine::{DriveEngine, DrivePatch, NewDrive};
use td_core::index::{ChatRef, FilePart, Node};
use td_core::sharing::{LinkSettings, NameState};
use td_core::storage::StorageBackend;
use td_core::telegram::{AccountClient, DriveStorage};

const MIB: usize = 1 << 20;
const SHARED: &str = "#td-td-test-shared";
const HELLO: &str = "hello from the live check";

fn copy_sign_in(from: &Path, to: &Path) -> Result<()> {
    let mut cfg = AppConfig::load(&from.join("config.json"))?;
    cfg.drives.clear();
    cfg.active_drive_id = None;
    cfg.accounts.truncate(1);
    cfg.auto_sync_interval_min = 0;
    // Drives of the user must not come along on their own.
    cfg.same_drives = false;
    let id = cfg.accounts.first().context("no account in that folder")?.id.clone();
    let target = to.join("accounts").join(&id);
    fs::create_dir_all(&target)?;
    let sealed = from.join("accounts").join(&id).join("session.dat");
    if sealed.exists() {
        fs::copy(sealed, target.join("session.dat"))?;
    } else {
        fs::copy(from.join("telegram.session.json"), to.join("telegram.session.json"))?;
    }
    cfg.save(&to.join("config.json"))?;
    let credentials = from.join("credentials.dat");
    if credentials.exists() {
        fs::copy(credentials, to.join("credentials.dat"))?;
        return Ok(());
    }
    // For a folder written by version 0.3 or older.
    let api_id = std::env::var("ORBSTOW_API_ID").context("set ORBSTOW_API_ID and ORBSTOW_API_HASH")?;
    let api_hash = std::env::var("ORBSTOW_API_HASH").context("set ORBSTOW_API_HASH")?;
    let api_id = api_id.parse()?;
    td_core::setup::Credentials { api_id, api_hash }.save(to)?;
    Ok(())
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = std::process::id();
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 16) as u8
        })
        .collect()
}

/// Waits until rclone handed `path` over and it is stored on Telegram. Returns both times.
async fn uploaded(e: &DriveEngine, id: &str, path: &str, size: u64) -> Result<(Duration, Duration)> {
    let t = Instant::now();
    let rt = e.runtime(Some(id)).await?;
    while !rt.index.read().await.get(path).is_some_and(|n| n.size == size) {
        ensure!(
            t.elapsed() < Duration::from_secs(60),
            "{path} did not arrive in the drive engine"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let handed_over = t.elapsed();
    while e.pending_uploads().await.0 > 0 {
        ensure!(
            t.elapsed() < Duration::from_secs(240),
            "uploads did not finish: {:?}",
            e.snapshot().await.queue
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok((handed_over, t.elapsed() - handed_over))
}

fn rate(bytes: usize, t: Duration) -> String {
    format!("{:.1} MiB/s in {t:.1?}", bytes as f64 / MIB as f64 / t.as_secs_f64())
}

async fn blocking<R: Send + 'static>(f: impl FnOnce() -> std::io::Result<R> + Send + 'static) -> Result<R> {
    Ok(tokio::task::spawn_blocking(f).await??)
}

async fn run(e: &Arc<DriveEngine>, tags: &mut Vec<String>) -> Result<()> {
    let used = td_core::mount::used_letters();
    let mut free = ('N'..='Z').rev().map(String::from).filter(|l| !used.contains(l));
    let (la, lb) = (
        free.next().context("no free letter")?,
        free.next().context("no free letter")?,
    );

    let t = Instant::now();
    let account = e.config().accounts[0].id.clone();
    let storage = DriveStorage::new(e.accounts(), Some(account));
    println!("first answer from Telegram   {:?}", {
        storage.ping_ms().await?;
        t.elapsed()
    });
    println!("round trip                   {} ms", storage.ping_ms().await?);

    let new = |label: &str, letter: &str| NewDrive {
        label: label.into(),
        letter: letter.into(),
        ..Default::default()
    };
    let a = e.create_drive(new("TD-TEST Alpha", &la)).await?;
    tags.push(a.marker_tag.clone());
    let b = e.create_drive(new("TD-TEST Beta", &lb)).await?;
    tags.push(b.marker_tag.clone());
    let t = Instant::now();
    e.mount(&a.id).await?;
    println!("mount                        {:?}", t.elapsed());
    e.mount(&b.id).await?;
    let (ra, rb) = (PathBuf::from(format!("{la}:\\")), PathBuf::from(format!("{lb}:\\")));

    let r = ra.clone();
    let t = Instant::now();
    blocking(move || {
        fs::create_dir(r.join("Docs"))?;
        fs::write(r.join("Docs\\hello.txt"), HELLO)
    })
    .await?;
    println!("folder and small file        {:?} until Explorer is done", t.elapsed());
    uploaded(e, &a.id, "/Docs/hello.txt", HELLO.len() as u64).await?;
    println!("                             {:?} until it is on Telegram", t.elapsed());

    // 80 MiB with 64 MiB parts makes two messages.
    let part = DrivePatch {
        part_size_mib: Some(64),
        ..Default::default()
    };
    e.update_drive(&a.id, part).await?;
    let big = Arc::new(noise(80 * MIB));
    let (r, src) = (ra.clone(), big.clone());
    blocking(move || fs::write(r.join("Docs\\big.bin"), &src[..])).await?;
    let (handed_over, sent) = uploaded(e, &a.id, "/Docs/big.bin", big.len() as u64).await?;
    println!("hand-over of 80 MiB          {handed_over:?} after the copy");
    println!("upload of 80 MiB             {}", rate(big.len(), sent));
    let rt = e.runtime(Some(&a.id)).await?;
    let node = rt
        .index
        .read()
        .await
        .get("/Docs/big.bin")
        .cloned()
        .context("big.bin is not in the index")?;
    ensure!(node.parts.len() == 2, "expected two parts, got {}", node.parts.len());

    // Without any local copy, read back through the drive letter.
    e.unmount(&a.id).await?;
    let cache = e.data_dir().join("drives").join(&a.id).join("cache");
    fs::remove_dir_all(&cache)?;
    e.mount(&a.id).await?;
    let r = ra.clone();
    let t = Instant::now();
    let head = blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = fs::File::open(r.join("Docs\\big.bin"))?;
        f.seek(SeekFrom::Start(70 << 20))?;
        let mut b = vec![0; 4096];
        f.read_exact(&mut b)?;
        Ok(b)
    })
    .await?;
    println!(
        "jump into the second part    {:?} (includes connecting to the file's data centre)",
        t.elapsed()
    );
    ensure!(head[..] == big[70 * MIB..70 * MIB + 4096], "wrong bytes after a jump");
    for at in [30 * MIB as u64, 55 * MIB as u64] {
        let r = ra.clone();
        let t = Instant::now();
        blocking(move || {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = fs::File::open(r.join("Docs\\big.bin"))?;
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut vec![0; 4096])
        })
        .await?;
        println!("another jump                 {:?}", t.elapsed());
    }
    let r = ra.clone();
    let t = Instant::now();
    let back = blocking(move || fs::read(r.join("Docs\\big.bin"))).await?;
    println!("download of 80 MiB           {}", rate(back.len(), t.elapsed()));
    ensure!(back == big[..], "the file came back changed");

    // Moving to another top-level folder moves the messages without uploading again.
    let r = ra.clone();
    let t = Instant::now();
    blocking(move || {
        fs::create_dir(r.join("Archive"))?;
        fs::rename(r.join("Docs\\hello.txt"), r.join("Archive\\hello.txt"))
    })
    .await?;
    let moved = Instant::now();
    loop {
        let idx = rt.index.read().await;
        let home = idx.meta().folders.get("/archive").map(|f| f.chat.key());
        let now = idx
            .get("/Archive/hello.txt")
            .and_then(|n| n.parts[0].chat.as_ref().map(ChatRef::key));
        if home.is_some() && home == now {
            break;
        }
        drop(idx);
        ensure!(
            moved.elapsed() < Duration::from_secs(60),
            "the message was not moved to the new channel"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!("move to another channel      {:?}", t.elapsed());
    ensure!(fs::read_to_string(ra.join("Archive\\hello.txt"))? == HELLO);
    ensure!(fs::read_dir(&rb)?.count() == 0, "files leaked into the other drive");

    // A deletion made in Telegram itself.
    let part = rt
        .index
        .read()
        .await
        .get("/Archive/hello.txt")
        .context("hello.txt")?
        .parts[0]
        .clone();
    storage.delete_parts(std::slice::from_ref(&part)).await?;
    let t = Instant::now();
    e.sync_now(Some(&a.id)).await?;
    ensure!(
        rt.index.read().await.get("/Archive/hello.txt").is_none(),
        "a deleted message was not noticed"
    );
    println!("sync incl. remote deletion   {:?}", t.elapsed());

    folder_backup(e, &b.id, "/PC/Work").await?;

    // Another PC: remove the drive here and restore it from Telegram.
    let t = Instant::now();
    e.remove_drive(&a.id, false).await?;
    println!("remove incl. final backup    {:?}", t.elapsed());
    let t = Instant::now();
    let found = e.discover_drives().await?;
    ensure!(
        found.iter().any(|d| d.tag == a.marker_tag),
        "the removed drive was not found on Telegram"
    );
    let c = e.restore_drive(&a.marker_tag, new("TD-TEST Alpha", &la)).await?;
    println!("find and restore a drive     {:?}", t.elapsed());
    let n = e.list_folder(Some(&c.id), "/Docs").await?;
    // The safety copies were made after `node` was read.
    let same = |n: &Node| {
        n.parts
            .iter()
            .map(FilePart::tag)
            .eq(node.parts.iter().map(FilePart::tag))
    };
    println!(
        "parts with a safety copy     {} of 2",
        n[0].parts.iter().filter(|p| p.copy.is_some()).count()
    );
    ensure!(
        n.len() == 1 && n[0].size == big.len() as u64 && same(&n[0]),
        "restored: {n:?}"
    );
    if let (Ok(url), Ok(key)) = (std::env::var("ORBSTOW_SHARE_URL"), std::env::var("ORBSTOW_SHARE_KEY")) {
        e.connect_sharing(&url, &key).await?;
        // A page that is in use already belongs to the user.
        match e.sharing_status().web {
            Some(false) => {
                let r = web_page(e, &c.id, &url, "/Docs").await;
                if r.is_err() {
                    e.turn_web_off().await?;
                }
                r?;
            }
            Some(true) => println!("web page                     not checked: it is in use"),
            None => println!("web page                     not checked: the service is too old"),
        }
        let mut links = Vec::new();
        let r = sharing(e, &c.id, "/Docs", &big, &mut links).await;
        for l in links {
            e.remove_link(&l).await?;
        }
        r?;
    }
    println!("everything matched");
    Ok(())
}

async fn save(e: &DriveEngine, id: &str, path: &str, data: Vec<u8>) -> Result<()> {
    let rt = e.runtime(Some(id)).await?;
    let len = data.len() as u64;
    let body = futures_util::stream::iter([Ok::<_, std::io::Error>(bytes::Bytes::from(data))]);
    rt.write_file(path, body, Some(len), None).await?;
    uploaded(e, id, path, len).await?;
    Ok(())
}

/// Opens a link as a visitor does, until it shows `name`.
async fn visit(url: &str, name: &str) -> Result<Vec<u8>> {
    let t = Instant::now();
    let web = td_core::sharing::http_client()?;
    loop {
        let text = web.get(format!("{url}/info")).send().await?.text().await?;
        let v: serde_json::Value = serde_json::from_str(&text)?;
        if v["state"] == "open" && v["name"] == name {
            break;
        }
        ensure!(t.elapsed() < Duration::from_secs(90), "the link shows {v}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    fetch(&format!("{url}/f/{}?dl=1", urlencoding::encode(name))).await
}

/// A file through several connections, as downloaders do. Some networks slow each connection to `workers.dev` down.
async fn fetch(url: &str) -> Result<Vec<u8>> {
    const PIECE: usize = MIB;
    let web = td_core::sharing::http_client()?;
    let first = web
        .get(url)
        .header("range", "bytes=0-0")
        .send()
        .await?
        .error_for_status()?;
    let size: usize = match first.headers().get("content-range") {
        Some(h) => h.to_str()?.rsplit('/').next().context("no size")?.parse()?,
        None => return Ok(first.bytes().await?.to_vec()),
    };
    let next = AtomicUsize::new(0);
    let lanes = (0..12.min(size.div_ceil(PIECE))).map(|_| async {
        let web = reqwest::Client::builder()
            .http1_only()
            .read_timeout(Duration::from_secs(30))
            .build()?;
        let mut got = Vec::new();
        loop {
            let at = next.fetch_add(PIECE, Relaxed);
            if at >= size {
                return Ok::<_, anyhow::Error>(got);
            }
            let range = format!("bytes={at}-{}", (at + PIECE).min(size) - 1);
            let r = web.get(url).header("range", range).send().await?.error_for_status()?;
            got.push((at, r.bytes().await?));
        }
    });
    let mut all: Vec<_> = futures_util::future::try_join_all(lanes).await?.concat();
    all.sort_by_key(|p| p.0);
    Ok(all.into_iter().flat_map(|p| p.1).collect())
}

/// The service reads with one of four helpers, chosen by the link. Each of them has its own sign-in.
async fn all_helpers(e: &Arc<DriveEngine>, links: &mut Vec<String>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let helper = |t: &str| t.bytes().fold(0u32, |n, c| n.wrapping_mul(31).wrapping_add(c.into())) % 4;
    let (mut seen, t) = ([false; 4], Instant::now());
    while seen.contains(&false) {
        ensure!(links.len() < 40, "too many links");
        let (path, data) = (dir.path().join(format!("{}.txt", links.len())), noise(1000));
        fs::write(&path, &data)?;
        let open = LinkSettings {
            open: true,
            ..Default::default()
        };
        let l = e.share(Some(""), &path.to_string_lossy(), open).await?;
        links.push(l.token.clone());
        let n = helper(&l.token) as usize;
        if std::mem::replace(&mut seen[n], true) {
            e.remove_link(&l.token).await?;
            continue;
        }
        let file = format!("{}/f/{}.txt", l.url, links.len() - 1);
        let (since, web) = (Instant::now(), td_core::sharing::http_client()?);
        loop {
            let r = web.get(&file).send().await?;
            if r.status().is_success() {
                ensure!(r.bytes().await? == data, "the file differs");
                break;
            }
            ensure!(
                since.elapsed() < Duration::from_secs(40),
                "helper {n} answers {}",
                r.status()
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        println!("  helper {n} reads after       {:?}", since.elapsed());
    }
    println!("all helpers of the service   {:?}", t.elapsed());
    Ok(())
}

async fn sharing(e: &Arc<DriveEngine>, id: &str, dir: &str, big: &[u8], links: &mut Vec<String>) -> Result<()> {
    let open = || LinkSettings {
        open: true,
        ..Default::default()
    };
    if std::env::var("ORBSTOW_HOLD").is_ok() {
        // A file of this PC, because other PCs of the user do not touch its link.
        let here = tempfile::tempdir()?;
        let path = here.path().join("big.bin");
        fs::write(&path, big)?;
        let b = e.share(Some(""), &path.to_string_lossy(), open()).await?;
        links.push(b.token.clone());
        println!("link of this PC: {}", b.url);
        return hold(&b.url, big.len()).await;
    }
    all_helpers(e, links).await?;
    save(e, id, &format!("{dir}/note.txt"), b"first".to_vec()).await?;
    let t = Instant::now();
    let l = e.share(Some(id), &format!("{dir}/note.txt"), open()).await?;
    links.push(l.token.clone());
    println!("make a link                  {:?}", t.elapsed());
    ensure!(visit(&l.url, "note.txt").await? == b"first");
    println!("a visitor has the file after {:?}", t.elapsed());

    save(e, id, &format!("{dir}/note.txt"), b"second".to_vec()).await?;
    let t = Instant::now();
    while visit(&l.url, "note.txt").await? != b"second" {
        ensure!(t.elapsed() < Duration::from_secs(90), "the link still has the old file");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!("a changed file               {:?}", t.elapsed());
    let t = Instant::now();
    e.rename_path(Some(id), &format!("{dir}/note.txt"), &format!("{dir}/Nötiz 2.txt"))
        .await?;
    ensure!(visit(&l.url, "Nötiz 2.txt").await? == b"second");
    println!("a renamed file               {:?}", t.elapsed());

    let b = e.share(Some(id), &format!("{dir}/big.bin"), open()).await?;
    links.push(b.token.clone());
    if !dir.starts_with("/Docs") {
        hold(&b.url, big.len()).await?;
    }
    let t = Instant::now();
    let got = visit(&b.url, "big.bin").await?;
    ensure!(got == big, "the shared file differs");
    println!("a large file through a link  {}", rate(got.len(), t.elapsed()));

    let t = Instant::now();
    e.share(Some(id), &format!("{dir}/big.bin"), LinkSettings::default())
        .await?;
    ensure!(
        td_core::sharing::http_client()?
            .get(format!("{}/f/big.bin", b.url))
            .send()
            .await?
            .status()
            == 404
    );
    println!("switch a link off            {:?}", t.elapsed());
    pc_file(e, links).await?;
    code_from_the_chat(e).await?;

    if let Ok(film) = std::env::var("ORBSTOW_FILM") {
        let (name, data) = (Path::new(&film).file_name().context("no name")?, fs::read(&film)?);
        let name = name.to_string_lossy();
        let path = format!("{dir}/{name}");
        save(e, id, &path, data.clone()).await?;
        let playable = LinkSettings {
            playable: Some(true),
            ..open()
        };
        let t = Instant::now();
        let f = e.share(Some(id), &path, playable).await?;
        links.push(f.token.clone());
        ensure!(visit(&f.url, &name).await? == data, "the shared film differs");
        println!("a film to download           {:?}", t.elapsed());
        let web = td_core::sharing::http_client()?;
        loop {
            let text = web.get(format!("{}/info", f.url)).send().await?.text().await?;
            let v: serde_json::Value = serde_json::from_str(&text)?;
            if v["items"][0]["playable"] == true {
                break;
            }
            ensure!(t.elapsed() < Duration::from_secs(240), "no copy that plays: {v}");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let url = format!("{}/f/{}?play=1", f.url, urlencoding::encode(&name));
        let r = web.get(url).send().await?.error_for_status()?;
        ensure!(r.headers()["content-type"] == "video/mp4");
        let got = r.bytes().await?;
        ensure!(&got[4..8] == b"ftyp", "the copy is no MP4 file");
        println!("it plays in the browser      {:?}", t.elapsed());
        look_from_outside("ORBSTOW_FILM_HOLD", &f.url).await?;
        if let Ok(to) = std::env::var("ORBSTOW_FILM_COPY") {
            fs::write(to, &got)?;
        }
    }

    // A drive of the user stays as it is. Only the test's own drive uses this folder itself.
    if dir != "/Docs" {
        return Ok(());
    }

    // An encrypted drive.
    let secret = DrivePatch {
        encryption_enabled: Some(true),
        passphrase: Some("live check".into()),
        ..Default::default()
    };
    e.update_drive(id, secret).await?;
    save(e, id, &format!("{dir}/secret.bin"), big[..3 * MIB].to_vec()).await?;
    ensure!(e.share(Some(id), &format!("{dir}/secret.bin"), open()).await.is_err());
    let plain = LinkSettings { plain: true, ..open() };
    let t = Instant::now();
    let s = e.share(Some(id), &format!("{dir}/secret.bin"), plain).await?;
    links.push(s.token.clone());
    ensure!(visit(&s.url, "secret.bin").await? == big[..3 * MIB]);
    println!("an encrypted file, readable  {:?}", t.elapsed());
    Ok(())
}

/// The page with all files, used as somebody at another computer does.
struct Browser {
    web: reqwest::Client,
    at: String,
    drive: String,
    cookie: String,
}

impl Browser {
    async fn ask(&self, method: &str, path: &str, body: Option<Vec<u8>>, ticket: &str) -> Result<reqwest::Response> {
        let mut r = self
            .web
            .request(method.parse()?, format!("{}/web/{path}", self.at))
            .header("origin", &self.at)
            .header("cookie", &self.cookie)
            .header("x-ticket", ticket);
        if let Some(b) = body {
            r = r.body(b);
        }
        Ok(r.send().await?)
    }

    async fn json(&self, method: &str, path: &str, body: Value) -> Result<Value> {
        let body = (!body.is_null()).then(|| body.to_string().into_bytes());
        let r = self.ask(method, path, body, "").await?;
        let (status, text) = (r.status(), r.text().await?);
        ensure!(status.is_success(), "{path} answers {status}: {text}");
        Ok(serde_json::from_str(&text)?)
    }

    /// Waits until a folder shows `name`, and returns what the page knows about it.
    async fn wait_for(&self, folder: &str, name: &str) -> Result<Value> {
        let t = Instant::now();
        let path = format!("d/{}/list?p={}", self.drive, urlencoding::encode(folder));
        loop {
            let r = self.ask("GET", &path, None, "").await?;
            let status = r.status();
            let v: Value = serde_json::from_str(&r.text().await?).unwrap_or_default();
            let all = v["entries"].as_array().cloned().unwrap_or_default();
            if let Some(e) = all.into_iter().find(|e| e["name"] == name && e["closed"].is_null()) {
                return Ok(e);
            }
            ensure!(
                t.elapsed() < Duration::from_secs(120),
                "the page answers {status} and shows {v}"
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    async fn read(&self, path: &str) -> Result<Vec<u8>> {
        let path: Vec<_> = path.split('/').skip(1).map(urlencoding::encode).collect();
        let r = self
            .ask("GET", &format!("d/{}/f/{}", self.drive, path.join("/")), None, "")
            .await?;
        Ok(r.error_for_status()?.bytes().await?.to_vec())
    }

    async fn upload(&self, drive: &str, path: &str, data: &[u8]) -> Result<()> {
        let wish = json!({ "drive": drive, "path": path, "size": data.len(), "mtime": 1_690_000_000_000_i64 });
        let t = self.json("POST", "up", wish).await?;
        let (ticket, piece) = (t["ticket"].as_str().context("no ticket")?, t["piece"].as_u64());
        let piece = piece.context("no piece size")? as usize;
        for (i, part) in data.chunks(piece).enumerate() {
            // As the page does: a piece that got lost is sent again.
            let mut tries = 0;
            loop {
                let path = format!("up/0/{}", i * piece);
                let why = match self.ask("PUT", &path, Some(part.to_vec()), ticket).await {
                    Ok(r) if r.status().is_success() => break,
                    Ok(r) => format!("{} {}", r.status(), r.text().await?),
                    Err(e) => format!("{e:#}"),
                };
                tries += 1;
                println!("  a piece again              {why}");
                ensure!(tries < 4, "a piece does not arrive");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
        self.json("POST", "up/part", json!({ "ticket": ticket, "n": 0 }))
            .await?;
        self.json("POST", "up/end", json!({ "ticket": ticket })).await?;
        Ok(())
    }
}

/// In how many of these channels the bot of the service is.
async fn bots_in(e: &DriveEngine, rooms: &[ChatRef]) -> Result<usize> {
    let account = e.config().accounts[0].id.clone();
    let client = e.accounts().get(&account).context("signed out")?;
    use std::env::var;
    let (url, key) = (var("ORBSTOW_SHARE_URL")?, var("ORBSTOW_SHARE_KEY")?);
    let state = td_core::sharing::http_client()?
        .get(format!("{url}/api/state"))
        .bearer_auth(key);
    let state: Value = serde_json::from_slice(&state.send().await?.error_for_status()?.bytes().await?)?;
    let ours = state["bot"].as_str().context("the service has no bot")?.to_string();
    let mut n = 0;
    for c in rooms {
        let channel = tl::types::InputChannel {
            channel_id: c.id.parse()?,
            access_hash: c.access_hash.context("no access")?,
        };
        let req = tl::functions::channels::GetParticipants {
            channel: channel.into(),
            filter: tl::enums::ChannelParticipantsFilter::ChannelParticipantsBots,
            offset: 0,
            limit: 50,
            hash: 0,
        };
        if let tl::enums::channels::ChannelParticipants::Participants(p) = client.raw().invoke(&req).await? {
            let is_ours = |u: &tl::enums::User| match u {
                tl::enums::User::User(u) => u.username.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(&ours)),
                _ => false,
            };
            n += usize::from(p.users.iter().any(is_ours));
        }
    }
    Ok(n)
}

async fn rooms_of(rt: &DriveRuntime) -> Vec<ChatRef> {
    let idx = rt.index.read().await;
    let m = idx.meta();
    let all = m
        .home
        .iter()
        .chain(m.folders.values().filter(|f| !f.detached).map(|f| &f.chat));
    all.cloned().collect()
}

/// This run has turned the page on, and not the user.
static OUR_PAGE: AtomicBool = AtomicBool::new(false);

/// Everything after this goes through a name, as with a user who has taken one.
async fn named(e: &Arc<DriveEngine>, url: &str) -> Result<String> {
    let name = format!("td-test-{}", std::process::id());
    let t = Instant::now();
    ensure!(e.check_name(&name).await? == NameState::Free, "the name is not free");
    let works = e.take_name(&name).await?;
    println!("a name, works: {works}          {:?}", t.elapsed());
    ensure!(e.check_name(&name).await? == NameState::Yours);
    let named = e.sharing_status().url.context("no address")?;
    let fresh = td_core::sharing::http_client()?;
    let mut missed = 0;
    for _ in 0..40 {
        // Each over a new connection, so it can reach another server of Cloudflare.
        let r = fresh.get(format!("{named}/name-check")).header("connection", "close");
        missed += usize::from(r.send().await?.status() != 204);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    println!("new visitors who find it     {} of 40", 40 - missed);
    ensure!(missed == 0, "the name does not work everywhere yet");
    ensure!(named != url && named.contains(&name));
    let web = td_core::sharing::http_client()?;
    for path in ["api/state", "login", "name-check"] {
        let status = web.get(format!("{named}/{path}")).send().await?.status().as_u16();
        ensure!(
            status == if path == "name-check" { 204 } else { 404 },
            "{path} answers {status}"
        );
    }
    let t = Instant::now();
    for _ in 0..10 {
        web.get(format!("{named}/"))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
    }
    let through = t.elapsed() / 10;
    let t = Instant::now();
    for _ in 0..10 {
        web.get(format!("{url}/"))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
    }
    println!("the page by name / without   {through:?} / {:?}", t.elapsed() / 10);
    Ok(named)
}

async fn web_page(e: &Arc<DriveEngine>, id: &str, url: &str, dir: &str) -> Result<()> {
    let rt = e.runtime(Some(id)).await?;
    let tag = rt.profile().marker_tag;
    let rooms = rooms_of(&rt).await;
    save(e, id, &format!("{dir}/for the page.bin"), noise(5 * MIB + 3)).await?;
    let password = uuid::Uuid::new_v4().to_string();
    let t = Instant::now();
    OUR_PAGE.store(true, Relaxed);
    e.set_web_password(&password).await?;
    let mut b = Browser {
        web: td_core::sharing::http_client()?,
        at: url.trim_end_matches('/').to_string(),
        drive: urlencoding::encode(&tag).into_owned(),
        cookie: String::new(),
    };
    let wrong = json!({ "password": "not this one", "keep": false }).to_string();
    b.ask("POST", "in", Some(wrong.into_bytes()), "").await?;
    ensure!(b.ask("GET", "live", None, "").await?.status() == 401);
    let right = json!({ "password": password, "keep": false }).to_string();
    let r = b.ask("POST", "in", Some(right.into_bytes()), "").await?;
    let set = r.headers().get_all("set-cookie").iter();
    let all: Vec<&str> = set.filter_map(|c| c.to_str().ok()?.split(';').next()).collect();
    b.cookie = all.join("; ");
    let status = r.status();
    ensure!(!b.cookie.is_empty(), "signing in: {status} {}", r.text().await?);

    b.wait_for(dir, "for the page.bin").await?;
    println!("the page shows the drive     {:?}", t.elapsed());
    let n = bots_in(e, &rooms).await?;
    ensure!(n == rooms.len(), "the bot is in {n} of {} channels", rooms.len());
    ensure!(
        b.read(&format!("{dir}/for the page.bin")).await? == noise(5 * MIB + 3),
        "the page sends a different file"
    );

    let sent = noise(9 * MIB + 17);
    let t = Instant::now();
    b.upload(&tag, &format!("{dir}/Aus dem Büro.bin"), &sent).await?;
    println!("9 MiB through the page       {}", rate(sent.len(), t.elapsed()));
    ensure!(
        b.read(&format!("{dir}/Aus dem Büro.bin")).await? == sent,
        "the upload differs"
    );
    let wait = |path: String, there: bool| async move {
        let t = Instant::now();
        let (folder, _) = path.rsplit_once('/').context("no folder")?;
        loop {
            let all = e.list_folder(Some(id), folder).await.unwrap_or_default();
            if all.iter().any(|n| n.path == path) == there {
                return Ok::<_, anyhow::Error>(());
            }
            ensure!(t.elapsed() < Duration::from_secs(120), "{path} on the drive");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    wait(format!("{dir}/Aus dem Büro.bin"), true).await?;
    println!("it is on the drive after     {:?}", t.elapsed());
    let list = e.list_folder(Some(id), dir).await?;
    let got = list
        .iter()
        .find(|n| n.path == format!("{dir}/Aus dem Büro.bin"))
        .context("gone")?;
    ensure!(got.size == sent.len() as u64, "the drive has {} bytes", got.size);
    // Read as Windows does, straight from Telegram with the account of the user.
    let letter = rt.profile().letter;
    e.mount(id).await?;
    let file = PathBuf::from(format!("{letter}:{}\\Aus dem Büro.bin", dir.replace('/', "\\")));
    let got = blocking(move || fs::read(file)).await?;
    e.unmount(id).await?;
    ensure!(got == sent, "the drive has a different file");

    // On a test drive this is a top folder, which has to get a channel.
    let new = match dir {
        "/Docs" => "/From the page".to_string(),
        _ => format!("{dir}/From the page"),
    };
    let (a, c) = (format!("{new}/a.txt"), format!("{new}/b.txt"));
    // A new folder gets its own channel on the PC. What was sent before goes there too.
    b.upload(&tag, &a, b"new folder").await?;
    wait(a.clone(), true).await?;
    let t = Instant::now();
    let wish = json!([{ "do": "move", "from": a, "to": c }]);
    b.json("POST", &format!("d/{}/do", b.drive), wish).await?;
    wait(c.clone(), true).await?;
    println!("renamed on the page          {:?}", t.elapsed());
    b.wait_for(&new, "b.txt").await?;
    ensure!(b.read(&c).await? == b"new folder");

    let t = Instant::now();
    save(e, id, &format!("{dir}/live.txt"), b"live".to_vec()).await?;
    b.wait_for(dir, "live.txt").await?;
    println!("a new file is on the page    {:?}", t.elapsed());

    e.turn_web_off().await?;
    ensure!(b.ask("GET", "live", None, "").await?.status() == 401);
    let t = Instant::now();
    while bots_in(e, &rooms).await? > 0 {
        ensure!(
            t.elapsed() < Duration::from_secs(120),
            "the bot is still in the channels"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    println!("off, and the bot is out      {:?}", t.elapsed());
    Ok(())
}

/// A folder of this PC: everything arrives, and a renamed file is not sent again.
async fn folder_backup(e: &Arc<DriveEngine>, drive: &str, target: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (photo, inner) = (noise(3 * MIB + 5), dir.path().join("2026"));
    fs::create_dir(&inner)?;
    fs::write(inner.join("photo.jpg"), &photo)?;
    fs::write(dir.path().join("note.txt"), HELLO)?;
    let t = Instant::now();
    let f = e.add_pc_folder(dir.path(), drive, Some(target), false).await?;
    let rt = e.runtime(Some(drive)).await?;
    let wait = async |path: String| -> Result<Node> {
        let t = Instant::now();
        loop {
            let n = rt.index.read().await.get(&path).cloned();
            if let Some(n) = n.filter(|n| n.pending.is_none()) {
                return Ok(n);
            }
            ensure!(
                t.elapsed() < Duration::from_secs(90),
                "{path} is not in the backup: {:?}",
                e.pc_folder_views().await
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let first = wait(format!("{target}/2026/photo.jpg")).await?;
    wait(format!("{target}/note.txt")).await?;
    println!("a folder is backed up        {:?}", t.elapsed());
    let t = Instant::now();
    fs::rename(inner.join("photo.jpg"), dir.path().join("renamed.jpg"))?;
    let moved = wait(format!("{target}/renamed.jpg")).await?;
    ensure!(
        moved
            .parts
            .iter()
            .map(FilePart::tag)
            .eq(first.parts.iter().map(FilePart::tag)),
        "a renamed file was sent again"
    );
    println!("a renamed file in there      {:?}", t.elapsed());
    let mut data = rt.read(&moved, 0, moved.size).await?;
    let mut got = Vec::new();
    while let Some(piece) = data.next().await {
        got.extend_from_slice(&piece?);
    }
    ensure!(got == photo, "the backup differs");
    e.remove_pc_folder(&f.id)?;
    Ok(())
}

/// A file outside the drives, and what the service tells about the visitor.
async fn pc_file(e: &Arc<DriveEngine>, links: &mut Vec<String>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let data = noise(5 * MIB + 3);
    let path = dir.path().join("from this pc.bin");
    fs::write(&path, &data)?;
    let t = Instant::now();
    let open = LinkSettings {
        open: true,
        ..Default::default()
    };
    let l = e.share(Some(""), &path.to_string_lossy(), open).await?;
    links.push(l.token.clone());
    let web = td_core::sharing::http_client()?;
    loop {
        let file = format!("{}/f/from%20this%20pc.bin?dl=1", l.url);
        let r = web.get(&file).header("range", "bytes=0-0").send().await?;
        if r.status().is_success() {
            ensure!(fetch(&file).await? == data, "the shared file of this PC differs");
            break;
        }
        ensure!(t.elapsed() < Duration::from_secs(120), "the file never arrived");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!("a file of this PC by link    {:?}", t.elapsed());
    visit(&l.url, "from this pc.bin").await?;
    let visits = e.link_visits(&l.token).await?;
    let v = visits.first().context("the visit is not listed")?;
    let known = [&v.agent, &v.country, &v.network, &v.ip].map(Option::is_some);
    println!(
        "visits with program, country, network, address: {} {known:?}",
        visits.len()
    );
    Ok(())
}

/// The user's bot sends a code to their chat, and an empty data folder signs in with it.
async fn code_from_the_chat(e: &Arc<DriveEngine>) -> Result<()> {
    let url = e.sharing_status().url.context("no service")?;
    let web = td_core::sharing::http_client()?;
    let key = std::env::var("ORBSTOW_SHARE_KEY")?;
    // Names lead visitors to the service, and not the PCs.
    let service = std::env::var("ORBSTOW_SHARE_URL")?;
    let state = web.get(format!("{service}/api/state")).bearer_auth(key).send().await?;
    let state: serde_json::Value = serde_json::from_str(&state.text().await?)?;
    let bot = state["bot"].as_str().context("the service has no bot")?;
    let t = Instant::now();
    e.tell_owner().await?;
    let client = e
        .accounts()
        .get(&e.config().accounts[0].id)
        .context("signed out")?
        .raw();
    let chat = client.resolve_username(bot).await?.context("the bot was not found")?;
    let chat = chat.to_ref().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let chat = chat.context("the bot cannot be addressed")?;
    let last = client.iter_messages(chat).next().await?.map_or(0, |m| m.id());

    let dir = tempfile::tempdir()?;
    let new = DriveEngine::open(dir.path().into(), false).await?;
    new.request_login_code(&url).await?;
    let code = loop {
        let m = client.iter_messages(chat).next().await?.filter(|m| m.id() > last);
        let digits = |t: &str| t.split(|c: char| !c.is_ascii_digit()).collect::<String>();
        if let Some(c) = m.map(|m| digits(m.text())).and_then(|d| d.get(..8).map(String::from)) {
            break c;
        }
        ensure!(t.elapsed() < Duration::from_secs(60), "no code in the chat");
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    println!("a code in the chat           {:?}", t.elapsed());
    ensure!(
        new.join_pairing(&url, "0000 0000").await.is_err(),
        "a wrong code was accepted"
    );
    new.join_pairing(&url, &code).await?;
    ensure!(new.join_pairing(&url, &code).await.is_err(), "a code works only once");
    let s = new.snapshot().await;
    ensure!(!s.needs_credentials && s.sharing.ready, "the set-up did not arrive");
    println!("a new PC has the set-up      {:?}", t.elapsed());
    new.shutdown().await;
    Ok(())
}

/// A new PC that only signed in with a phone number: its Telegram account leads to the set-up.
async fn setup_after_a_plain_sign_in(from: &Path) -> Result<()> {
    let dir = tempfile::tempdir()?;
    copy_sign_in(from, dir.path())?;
    let new = DriveEngine::open(dir.path().into(), false).await?;
    new.use_test_channel(SHARED);
    let t = Instant::now();
    let back = new.bring_back_setup().await;
    let c = new.config();
    new.shutdown().await;
    ensure!(back?, "the account did not lead to the set-up");
    ensure!(!c.known_phone.is_empty(), "the set-up is not complete");
    println!("set-up after a plain sign-in {:?}", t.elapsed());
    Ok(())
}

/// Only what concerns other PCs of the user.
async fn other_pcs(e: &Arc<DriveEngine>, from: &Path) -> Result<()> {
    e.accounts().all().first().context("signed out")?.1.me().await?;
    let var = |n: &str| std::env::var(n).with_context(|| format!("set {n}"));
    e.connect_sharing(&var("ORBSTOW_SHARE_URL")?, &var("ORBSTOW_SHARE_KEY")?)
        .await?;
    code_from_the_chat(e).await?;
    setup_after_a_plain_sign_in(from).await
}

/// Only the page with all files.
async fn only_the_page(e: &Arc<DriveEngine>, tags: &mut Vec<String>) -> Result<()> {
    let var = |n: &str| std::env::var(n).with_context(|| format!("set {n}"));
    let url = var("ORBSTOW_SHARE_URL")?;
    e.accounts().all().first().context("signed out")?.1.me().await?;
    let d = e
        .create_drive(NewDrive {
            label: "TD-TEST Page".into(),
            letter: "Y".into(),
            ..Default::default()
        })
        .await?;
    tags.push(d.marker_tag.clone());
    e.create_folder(Some(&d.id), "/Docs").await?;
    e.connect_sharing(&url, &var("ORBSTOW_SHARE_KEY")?).await?;
    ensure!(e.sharing_status().web == Some(false), "the page is in use");
    let r = web_page(e, &d.id, &url, "/Docs").await;
    e.turn_web_off().await?;
    r
}

/// What the drive has outside of `dir`, with the messages that hold it.
async fn others(e: &DriveEngine, id: &str, dir: &str) -> Result<Vec<(String, u64, i64, Vec<String>)>> {
    let rt = e.runtime(Some(id)).await?;
    let idx = rt.index.read().await;
    let ours = |p: &str| p == dir || p.starts_with(&format!("{dir}/"));
    let all = idx
        .iter()
        .filter(|n| !ours(&n.path) && !n.trashed_from.as_deref().is_some_and(ours));
    let line = |n: &Node| {
        let parts = n.parts.iter().map(|p| format!("{:?}", p.tag())).collect();
        (n.path.clone(), n.size, n.mtime, parts)
    };
    Ok(all.map(line).collect())
}

/// Deletes a folder of this test, and what the Trash has of it.
async fn remove_for_good(e: &DriveEngine, id: &str, dir: &str) -> Result<()> {
    let rt = e.runtime(Some(id)).await?;
    if rt.index.read().await.get(dir).is_some() {
        e.delete_path(Some(id), dir).await?;
    }
    let gone: Vec<String> = {
        let idx = rt.index.read().await;
        let ours = |f: &str| f == dir || f.starts_with(&format!("{dir}/"));
        idx.iter()
            .filter(|n| n.trashed_from.as_deref().is_some_and(ours))
            .map(|n| n.path.clone())
            .collect()
    };
    for p in &gone {
        if rt.index.read().await.get(p).is_some() {
            e.delete_path(Some(id), p).await?;
        }
    }
    Ok(())
}

/// Page and links on a drive that the user has, in a folder of their own. Needs no new channel.
/// Nothing else there is changed, and the drive is never removed.
async fn on_drive(e: &Arc<DriveEngine>, from: &Path, label: &str) -> Result<()> {
    let var = |n: &str| std::env::var(n).with_context(|| format!("set {n}"));
    let (url, key) = (var("ORBSTOW_SHARE_URL")?, var("ORBSTOW_SHARE_KEY")?);
    let real = AppConfig::load(&from.join("config.json"))?.drives;
    let real = real.into_iter().find(|d| d.label == label).context("no such drive")?;
    ensure!(!real.encryption_enabled, "the drive is encrypted");
    e.accounts().all().first().context("signed out")?.1.me().await?;
    let used = td_core::mount::used_letters();
    let letter = ('N'..='Z').rev().map(String::from).find(|l| !used.contains(l));
    let n = NewDrive {
        label: real.label.clone(),
        color: real.color.clone(),
        letter: letter.context("no free letter")?,
        ..Default::default()
    };
    let t = Instant::now();
    let d = e.restore_drive(&real.marker_tag, n).await?;
    println!("the drive is here            {:?}", t.elapsed());
    let rt = e.runtime(Some(&d.id)).await?;
    let top = {
        let idx = rt.index.read().await;
        let all = idx.meta().folders.values().filter(|f| !f.detached);
        let there = all.map(|f| f.path.clone()).find(|p| idx.get(p).is_some());
        there
    };
    println!("in a folder with a channel   {}", top.is_some());
    let top = top.unwrap_or_default();
    // What a run left that was broken off. Only folders that such a run has noted are its own.
    let notes = std::env::temp_dir().join("orbstow-live-check.txt");
    let noted = fs::read_to_string(&notes).unwrap_or_default();
    for p in noted
        .lines()
        .filter_map(|l| l.strip_prefix(&format!("{}\t", real.marker_tag)))
    {
        if rt.index.read().await.get(p).is_some() {
            println!("removing what an earlier run left");
            remove_for_good(e, &d.id, p).await?;
        }
    }
    let dir = format!("{top}/Orbstow test {}", uuid::Uuid::new_v4().simple());
    fs::write(&notes, format!("{}\t{dir}\n", real.marker_tag))?;
    let before = others(e, &d.id, &dir).await?;
    println!("files and folders there      {}", before.len());
    let r = on_drive_in(e, &d.id, &dir, &url, &key).await;
    if let Err(e) = &r {
        println!("FAILED: {e:#}");
    }

    if OUR_PAGE.load(Relaxed) && e.sharing_status().web == Some(true) {
        e.turn_web_off().await?;
        // The bot leaves the channels, which only this engine knows to do.
        let (t, rooms) = (Instant::now(), rooms_of(&rt).await);
        while bots_in(e, &rooms).await? > 0 {
            if t.elapsed() > Duration::from_secs(180) {
                println!("NOTE: the bot is still in some channels of the drive");
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }
    remove_for_good(e, &d.id, &dir).await?;
    fs::remove_file(&notes)?;
    rt.sync_index().await?;
    let after = others(e, &d.id, &dir).await?;
    let lost = before.iter().filter(|x| !after.contains(x)).count();
    let new = after.iter().filter(|x| !before.contains(x)).count();
    println!("other files: {lost} changed or gone, {new} new");
    let t = Instant::now();
    while !rt.nothing_to_delete()? {
        rt.collect_garbage().await?;
        if t.elapsed() > Duration::from_secs(150) {
            println!("NOTE: some messages of the test are deleted later by the app");
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    rt.sync_index().await?;
    ensure!(lost == 0, "other files of the drive have changed");
    r
}

/// Waits until a large file is there, and measures it.
async fn hold(url: &str, size: usize) -> Result<()> {
    let web = td_core::sharing::http_client()?;
    let file = format!("{url}/f/big.bin?dl=1");
    let t = Instant::now();
    let mut last = String::new();
    loop {
        let status = web.get(&file).header("range", "bytes=0-9").send().await?.status();
        if status == 206 {
            break;
        }
        let info = web.get(format!("{url}/info")).send().await?.text().await?;
        let now = format!("{status} {info}");
        if now != last {
            println!(
                "  after {:.1?}: {}",
                t.elapsed(),
                now.chars().take(300).collect::<String>()
            );
            last = now;
        }
        ensure!(t.elapsed() < Duration::from_secs(120), "the link does not open");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!("a large file by link         {:?}", t.elapsed());
    look_from_outside("ORBSTOW_HOLD", url).await?;
    let t = Instant::now();
    let got = fetch(&file).await?;
    ensure!(got.len() == size, "the file is not complete");
    println!("through 12 connections       {}", rate(size, t.elapsed()));
    Ok(())
}

/// Keeps a link open for as many seconds as `var` says, for a look at it in a browser.
async fn look_from_outside(var: &str, url: &str) -> Result<()> {
    if let Ok(s) = std::env::var(var) {
        println!("for {s} s: {url}");
        tokio::time::sleep(Duration::from_secs(s.parse()?)).await;
    }
    Ok(())
}

async fn on_drive_in(e: &Arc<DriveEngine>, id: &str, dir: &str, url: &str, key: &str) -> Result<()> {
    e.create_folder(Some(id), dir).await?;
    let big = noise(20 * MIB + 7);
    let t = Instant::now();
    save(e, id, &format!("{dir}/big.bin"), big.clone()).await?;
    println!("upload of 20 MiB             {}", rate(big.len(), t.elapsed()));
    e.connect_sharing(url, key).await?;
    let with_name = std::env::args().any(|a| a == "--name") && e.sharing_status().name.is_none();
    let mut links = Vec::new();
    let r = async {
        let url = match with_name {
            true => named(e, url).await?,
            false => url.to_string(),
        };
        match e.sharing_status().web {
            _ if std::env::args().any(|a| a == "--links") => {}
            Some(false) => web_page(e, id, &url, dir).await?,
            on => println!("web page                     not checked: {on:?}"),
        }
        sharing(e, id, dir, &big, &mut links).await
    }
    .await;
    for l in links {
        e.remove_link(&l).await?;
    }
    if with_name {
        let name = e.sharing_status().url.unwrap_or_default();
        e.give_up_name().await?;
        let (t, web) = (Instant::now(), td_core::sharing::http_client()?);
        while web.get(&name).send().await?.status() != 404 {
            ensure!(
                t.elapsed() < Duration::from_secs(60),
                "the old name still leads somewhere"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        println!("the name is given up, over   {:?}", t.elapsed());
    }
    r
}

/// A file with a part of the largest size. Takes a while: 2 GB up and down.
async fn largest_part(e: &Arc<DriveEngine>, tags: &mut Vec<String>) -> Result<()> {
    const PERIOD: usize = 1_048_573;
    let (part, size) = (1900 * MIB as u64, 1900 * MIB as u64 + 7 * MIB as u64 + 11);
    let d = e
        .create_drive(NewDrive {
            label: "TD-TEST Large".into(),
            letter: "Y".into(),
            ..Default::default()
        })
        .await?;
    tags.push(d.marker_tag.clone());
    let patch = DrivePatch {
        part_size_mib: Some(1900),
        ..Default::default()
    };
    e.update_drive(&d.id, patch).await?;
    let pattern = bytes::Bytes::from(noise(PERIOD));
    let p = pattern.clone();
    let body = futures_util::stream::iter(0..size.div_ceil(PERIOD as u64)).map(move |i| {
        let n = (size - i * PERIOD as u64).min(PERIOD as u64) as usize;
        Ok::<_, std::io::Error>(p.slice(..n))
    });
    let rt = e.runtime(Some(&d.id)).await?;
    rt.write_file("/large.bin", body, Some(size), None).await?;
    let t = Instant::now();
    while e.pending_uploads().await.0 > 0 {
        ensure!(
            t.elapsed() < Duration::from_secs(3600),
            "{:?}",
            e.snapshot().await.queue
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    println!("upload of 1907 MiB           {}", rate(size as usize, t.elapsed()));
    let n = rt.index.read().await.get("/large.bin").cloned().context("large.bin")?;
    let sizes: Vec<u64> = n.parts.iter().map(|p| p.size).collect();
    ensure!(sizes == [part, size - part], "{sizes:?}");
    let all = (0, size);
    for (from, to) in [(part - 700_001, part + 900_001), (size - 5, size), all] {
        let (t, mut at) = (Instant::now(), from);
        let mut data = rt.read(&n, from, to).await?;
        while let Some(piece) = data.next().await {
            let piece = piece?;
            let mut done = 0;
            while done < piece.len() {
                let p = (at % PERIOD as u64) as usize;
                let n = (PERIOD - p).min(piece.len() - done);
                ensure!(piece[done..done + n] == pattern[p..p + n], "wrong data at {at}");
                (at, done) = (at + n as u64, done + n);
            }
        }
        ensure!(at == to, "the end is missing");
        println!("read {:>10} bytes        {:.1?}", to - from, t.elapsed());
    }
    Ok(())
}

async fn delete_test_channels(client: &AccountClient, storage: &DriveStorage, tags: &[String]) -> Result<()> {
    for (chat, about) in storage.discover_tagged_channels().await? {
        let mine = about
            .split_whitespace()
            // Tags made from the test names; the second part finds what an aborted run left behind.
            .any(|w| {
                tags.iter()
                    .any(|t| w == t || w == format!("{t}-index") || w == format!("{t}-copy"))
                    || w.starts_with("#td-td-test-")
            });
        if !mine {
            continue;
        }
        let (Ok(channel_id), Some(access_hash)) = (chat.id.parse(), chat.access_hash) else {
            bail!("channel {} cannot be addressed", chat.id)
        };
        let channel = tl::types::InputChannel {
            channel_id,
            access_hash,
        };
        let req = tl::functions::channels::DeleteChannel {
            channel: channel.into(),
        };
        while let Err(e) = client.raw().invoke(&req).await {
            match &e {
                grammers_client::InvocationError::Rpc(r) if r.code == 420 => {
                    tokio::time::sleep(Duration::from_secs(r.value.unwrap_or(5) as u64 + 1)).await;
                }
                _ => return Err(e.into()),
            }
        }
        println!("deleted test channel {}", chat.id);
    }
    Ok(())
}

/// The set-up that the sharing service keeps. The tests must not leave anything of theirs in it.
struct KeptSetUp {
    url: String,
    key: String,
    before: Option<String>,
}

impl KeptSetUp {
    async fn read(url: &str, key: &str) -> Result<Option<String>> {
        let web = td_core::sharing::http_client()?;
        let r = web.get(format!("{url}/api/owner")).bearer_auth(key).send().await?;
        ensure!(r.status().is_success(), "the service answers {}", r.status());
        let v: Value = serde_json::from_slice(&r.bytes().await?)?;
        Ok(v["setup"].as_str().map(String::from))
    }

    async fn remember(url: String, key: String) -> Result<Self> {
        let before = Self::read(&url, &key).await?;
        println!("the service keeps a set-up   {}", before.is_some());
        Ok(Self { url, key, before })
    }

    async fn put_back(&self, chat: i64) -> Result<()> {
        if Self::read(&self.url, &self.key).await? == self.before {
            println!("the kept set-up is unchanged");
            return Ok(());
        }
        let web = td_core::sharing::http_client()?;
        let Some(setup) = &self.before else {
            // This also closes links, so only when there are none.
            let state = web.get(format!("{}/api/state", self.url)).bearer_auth(&self.key);
            let state: Value = serde_json::from_slice(&state.send().await?.bytes().await?)?;
            if state["links"].as_array().is_none_or(|l| !l.is_empty()) || state["web"]["on"] == true {
                println!("NOTE: the service had no set-up before and has one of this test now");
                return Ok(());
            }
            let gone = web.delete(format!("{}/api/owner", self.url)).bearer_auth(&self.key);
            ensure!(gone.send().await?.status().is_success(), "the set-up was not removed");
            println!("the set-up of this test was removed");
            return Ok(());
        };
        let body = json!({ "chat": chat, "setup": setup });
        let put = web.put(format!("{}/api/owner", self.url)).bearer_auth(&self.key);
        ensure!(
            put.json(&body).send().await?.status().is_success(),
            "the set-up was not put back"
        );
        ensure!(Self::read(&self.url, &self.key).await? == self.before);
        println!("the kept set-up was put back");
        Ok(())
    }
}

/// Address and key of the service that the app in this folder uses. They stay in this process.
fn use_service_of(from: &Path) -> Result<()> {
    let raw = td_core::secrets::read_secret(&from.join("sharing.dat"))?.context("no service in that folder")?;
    let v: Value = serde_json::from_slice(&raw)?;
    for (name, part) in [("ORBSTOW_SHARE_URL", "url"), ("ORBSTOW_SHARE_KEY", "key")] {
        std::env::set_var(name, v["access"][part].as_str().context("not connected")?);
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    // `RUST_LOG=td_core=debug` shows what the engine has to say.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let from: PathBuf = std::env::args_os()
        .nth(1)
        .context("name the data folder to copy the sign-in from")?
        .into();
    if std::env::args().any(|a| a == "--my-service") {
        use_service_of(&from)?;
    }
    let kept = match (std::env::var("ORBSTOW_SHARE_URL"), std::env::var("ORBSTOW_SHARE_KEY")) {
        (Ok(url), Ok(key)) => Some(KeptSetUp::remember(url, key).await?),
        _ => None,
    };
    let tmp = tempfile::tempdir()?;
    copy_sign_in(&from, tmp.path())?;
    let e = DriveEngine::open(tmp.path().into(), false).await?;
    let on: Option<String> = std::env::args().skip_while(|a| a != "--on-drive").nth(1);
    if on.is_none() {
        // Never the channel with the real copies, nor its note about the real service.
        e.use_test_channel(SHARED);
    }
    e.start();
    if let Some(label) = on {
        let r = on_drive(&e, &from, &label).await;
        let chat = e.config().accounts[0].user_id;
        // Without removing the drive: that would also change the chats on Telegram.
        e.shutdown().await;
        if let Some(k) = kept {
            k.put_back(chat).await?;
        }
        return r;
    }
    // `--clean <tag>…` only deletes what other tests of the app left behind.
    let mut tags: Vec<String> = std::env::args().skip_while(|a| a != "--clean").skip(1).collect();
    ensure!(
        tags.iter().all(|t| t.contains("td-test")),
        "only drives called TD-TEST can be cleaned up"
    );
    let result = match tags.is_empty() {
        true if std::env::args().any(|a| a == "--large") => largest_part(&e, &mut tags).await,
        true if std::env::args().any(|a| a == "--page") => only_the_page(&e, &mut tags).await,
        true if std::env::args().any(|a| a == "--setup") => other_pcs(&e, &from).await,
        true => run(&e, &mut tags).await,
        false => Ok(()),
    };
    if let Err(e) = &result {
        println!("FAILED: {e:#}");
    }

    let account = e.config().accounts[0].id.clone();
    let client = e.accounts().get(&account).context("signed out")?;
    let storage = DriveStorage::new(e.accounts(), Some(account));
    let cleaned = async {
        for d in e.config().drives {
            e.remove_drive(&d.id, true).await?; // also removes the Telegram folder
        }
        delete_test_channels(&client, &storage, &tags).await
    }
    .await;
    let chat = e.config().accounts[0].user_id;
    e.shutdown().await;
    if let Some(k) = kept {
        k.put_back(chat).await?;
    }
    cleaned?;
    result
}
