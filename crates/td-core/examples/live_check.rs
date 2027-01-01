//! Checks the engine against real Telegram and prints how fast each step is.
//!
//!     cargo run --release -p td-core --example live_check -- <data folder to copy the sign-in from>
//!
//! With `ORBSTOW_SHARE_URL` and `ORBSTOW_SHARE_KEY` it also checks links with a sharing service,
//! and with `ORBSTOW_FILM` (an AVI or WMV file) a film that is converted for the browser.
//!
//! With `--large` it only stores and reads a file with a part of 1900 MiB, and with `--setup` it only
//! checks how another PC gets the set-up.
//!
//! It works in a temporary data folder with a *copy* of the sign-in. It creates two drives called
//! "TD-TEST …" and at the end deletes exactly the channels that carry the tags of such drives.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use futures_util::StreamExt;
use grammers_client::tl;
use td_core::config::AppConfig;
use td_core::engine::{DriveEngine, DrivePatch, NewDrive};
use td_core::index::{ChatRef, FilePart, Node};
use td_core::sharing::LinkSettings;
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
        let mut links = Vec::new();
        let r = sharing(e, &c.id, &big, &mut links).await;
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
    let file = format!("{url}/f/{}?dl=1", urlencoding::encode(name));
    Ok(web.get(file).send().await?.error_for_status()?.bytes().await?.to_vec())
}

async fn sharing(e: &Arc<DriveEngine>, id: &str, big: &[u8], links: &mut Vec<String>) -> Result<()> {
    let open = || LinkSettings {
        open: true,
        ..Default::default()
    };
    save(e, id, "/Docs/note.txt", b"first".to_vec()).await?;
    let t = Instant::now();
    let l = e.share(Some(id), "/Docs/note.txt", open()).await?;
    links.push(l.token.clone());
    println!("make a link                  {:?}", t.elapsed());
    ensure!(visit(&l.url, "note.txt").await? == b"first");
    println!("a visitor has the file after {:?}", t.elapsed());

    save(e, id, "/Docs/note.txt", b"second".to_vec()).await?;
    let t = Instant::now();
    while visit(&l.url, "note.txt").await? != b"second" {
        ensure!(t.elapsed() < Duration::from_secs(90), "the link still has the old file");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!("a changed file               {:?}", t.elapsed());
    let t = Instant::now();
    e.rename_path(Some(id), "/Docs/note.txt", "/Docs/Nötiz 2.txt").await?;
    ensure!(visit(&l.url, "Nötiz 2.txt").await? == b"second");
    println!("a renamed file               {:?}", t.elapsed());

    let b = e.share(Some(id), "/Docs/big.bin", open()).await?;
    links.push(b.token.clone());
    let t = Instant::now();
    let got = visit(&b.url, "big.bin").await?;
    ensure!(got == big, "the shared file differs");
    println!("80 MiB through a link        {}", rate(got.len(), t.elapsed()));

    let t = Instant::now();
    e.share(Some(id), "/Docs/big.bin", LinkSettings::default()).await?;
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
        let path = format!("/Docs/{name}");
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
        if let Ok(to) = std::env::var("ORBSTOW_FILM_COPY") {
            fs::write(to, &got)?;
        }
    }

    // An encrypted drive.
    let secret = DrivePatch {
        encryption_enabled: Some(true),
        passphrase: Some("live check".into()),
        ..Default::default()
    };
    e.update_drive(id, secret).await?;
    save(e, id, "/Docs/secret.bin", big[..3 * MIB].to_vec()).await?;
    ensure!(e.share(Some(id), "/Docs/secret.bin", open()).await.is_err());
    let plain = LinkSettings { plain: true, ..open() };
    let t = Instant::now();
    let s = e.share(Some(id), "/Docs/secret.bin", plain).await?;
    links.push(s.token.clone());
    ensure!(visit(&s.url, "secret.bin").await? == big[..3 * MIB]);
    println!("an encrypted file, readable  {:?}", t.elapsed());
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
        let r = web.get(format!("{}/f/from%20this%20pc.bin?dl=1", l.url)).send().await?;
        if r.status().is_success() {
            ensure!(r.bytes().await? == data, "the shared file of this PC differs");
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
    let state = web.get(format!("{url}/api/state")).bearer_auth(key).send().await?;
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

#[tokio::main]
async fn main() -> Result<()> {
    let from: PathBuf = std::env::args_os()
        .nth(1)
        .context("name the data folder to copy the sign-in from")?
        .into();
    let tmp = tempfile::tempdir()?;
    copy_sign_in(&from, tmp.path())?;
    let e = DriveEngine::open(tmp.path().into(), false).await?;
    // Never the channel with the real copies, nor its note about the real service.
    e.use_test_channel(SHARED);
    e.start();
    // `--clean <tag>…` only deletes what other tests of the app left behind.
    let mut tags: Vec<String> = std::env::args().skip_while(|a| a != "--clean").skip(1).collect();
    ensure!(
        tags.iter().all(|t| t.contains("td-test")),
        "only drives called TD-TEST can be cleaned up"
    );
    let result = match tags.is_empty() {
        true if std::env::args().any(|a| a == "--large") => largest_part(&e, &mut tags).await,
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
    for d in e.config().drives {
        e.remove_drive(&d.id, true).await?; // also removes the Telegram folder
    }
    delete_test_channels(&client, &storage, &tags).await?;
    e.shutdown().await;
    result
}
