//! Real drive letters through WinFsp and rclone, used the way Windows programs use them.
//! Needs both installed and mounts drives, so it only runs on request:
//! `cargo test -p td-core --test explorer -- --ignored --test-threads=1`
#![cfg(windows)]

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use td_core::engine::{DriveEngine, DrivePatch, NewDrive};
use td_core::TdError;

fn free_letters() -> Vec<String> {
    let used = td_core::mount::used_letters();
    // From the end, away from the letters people choose.
    ('N'..='Z')
        .rev()
        .map(String::from)
        .filter(|l| !used.contains(l))
        .collect()
}

async fn mounted(dir: &Path, label: &str, letter: &str) -> (Arc<DriveEngine>, String, PathBuf) {
    let e = DriveEngine::open(dir.into(), true).await.unwrap();
    e.start();
    let id = add(&e, label, letter).await;
    (e, id, PathBuf::from(format!("{letter}:\\")))
}

async fn add(e: &Arc<DriveEngine>, label: &str, letter: &str) -> String {
    let n = NewDrive {
        label: label.into(),
        letter: letter.into(),
        ..Default::default()
    };
    let id = e.create_drive(n).await.unwrap().id;
    e.mount(&id).await.unwrap();
    id
}

async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    tokio::task::spawn_blocking(f).await.unwrap()
}

async fn until(what: &str, limit: Duration, mut f: impl AsyncFnMut() -> bool) {
    let t = Instant::now();
    while !f().await {
        assert!(t.elapsed() < limit, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn in_engine(e: &DriveEngine, id: &str, path: &str) -> Option<u64> {
    let rt = e.runtime(Some(id)).await.unwrap();
    let idx = rt.index.read().await;
    idx.get(path).map(|n| n.size)
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 7u32;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 16) as u8
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn windows_programs_can_work_on_the_drive() {
    let d = tempfile::tempdir().unwrap();
    let (e, id, root) = mounted(d.path(), "TD Test", &free_letters()[0]).await;
    let r = root.clone();
    blocking(move || {
        // Names from everyday use.
        let docs = r.join("Документы & Fotos #1 100%");
        fs::create_dir(&docs).unwrap();
        for name in [
            "plain.txt",
            "with space (1).txt",
            "日本語.txt",
            "emoji 🚀.txt",
            "a+b=c;d,e'f.txt",
            "UPPER.TXT",
        ] {
            fs::write(docs.join(name), name).unwrap();
            assert_eq!(fs::read_to_string(docs.join(name)).unwrap(), name);
        }
        fs::write(docs.join("empty.txt"), "").unwrap();
        assert_eq!(fs::read_dir(&docs).unwrap().count(), 7);
        assert!(docs.join("upper.txt").exists(), "Windows ignores case");

        // Rename and move, also over folders.
        fs::rename(docs.join("plain.txt"), docs.join("Plain.txt")).unwrap();
        fs::create_dir_all(r.join("Other\\deep\\er")).unwrap();
        fs::rename(docs.join("Plain.txt"), r.join("Other\\deep\\er\\moved.txt")).unwrap();
        assert!(!docs.join("plain.txt").exists());
        assert_eq!(
            fs::read_to_string(r.join("Other\\deep\\er\\moved.txt")).unwrap(),
            "plain.txt"
        );
        fs::rename(r.join("Other"), r.join("Renamed")).unwrap();
        assert_eq!(
            fs::read_to_string(r.join("Renamed\\deep\\er\\moved.txt")).unwrap(),
            "plain.txt"
        );

        // How Office saves: write a temporary file, then swap it in.
        let doc = r.join("report.docx");
        fs::write(&doc, "version 1").unwrap();
        fs::write(r.join("~tmp1.tmp"), "version 2").unwrap();
        fs::rename(&doc, r.join("~bak.tmp")).unwrap();
        fs::rename(r.join("~tmp1.tmp"), &doc).unwrap();
        fs::remove_file(r.join("~bak.tmp")).unwrap();
        assert_eq!(fs::read_to_string(&doc).unwrap(), "version 2");

        // Change a file in the middle and at the end.
        let mut f = fs::OpenOptions::new().read(true).write(true).open(&doc).unwrap();
        f.seek(SeekFrom::Start(8)).unwrap();
        f.write_all(b"3").unwrap();
        f.seek(SeekFrom::End(0)).unwrap();
        f.write_all(b" end").unwrap();
        drop(f);
        assert_eq!(fs::read_to_string(&doc).unwrap(), "version 3 end");
        fs::OpenOptions::new()
            .write(true)
            .open(&doc)
            .unwrap()
            .set_len(7)
            .unwrap();
        assert_eq!(fs::read_to_string(&doc).unwrap(), "version");

        fs::remove_dir_all(&docs).unwrap();
        assert!(!docs.exists());
    })
    .await;
    until("the last save", Duration::from_secs(20), async || {
        in_engine(&e, &id, "/report.docx").await == Some(7) && e.pending_uploads().await.0 == 0
    })
    .await;
    assert_eq!(in_engine(&e, &id, "/Renamed/deep/er/moved.txt").await, Some(9));
    let names: Vec<_> = e
        .list_folder(Some(&id), "/")
        .await
        .unwrap()
        .into_iter()
        .map(|n| n.path)
        .collect();
    assert_eq!(names, ["/Renamed", "/report.docx"]);
    e.shutdown().await;
    assert!(!root.exists(), "the letter is free again");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn a_large_file_survives_unmounting_right_after_the_copy() {
    let d = tempfile::tempdir().unwrap();
    let letter = free_letters()[0].clone();
    let (e, id, root) = mounted(d.path(), "TD Big", &letter).await;
    let data = Arc::new(noise(200 << 20));
    let (r, src) = (root.clone(), data.clone());
    let took = blocking(move || {
        let t = Instant::now();
        fs::write(r.join("big.bin"), &src[..]).unwrap();
        t.elapsed()
    })
    .await;
    println!("copied 200 MiB in {took:?}");
    e.unmount(&id).await.unwrap();
    assert_eq!(
        in_engine(&e, &id, "/big.bin").await,
        Some(200 << 20),
        "saved before the letter went away"
    );
    until("upload", Duration::from_secs(60), async || {
        e.pending_uploads().await.0 == 0
    })
    .await;
    e.cleanup_cache().await;
    e.mount(&id).await.unwrap();
    let r = root.clone();
    blocking(move || {
        let mut f = fs::File::open(r.join("big.bin")).unwrap();
        // Video players jump around first.
        let mut part = vec![0; 100_000];
        for at in [150 << 20, 3, 77_777_777] {
            f.seek(SeekFrom::Start(at)).unwrap();
            f.read_exact(&mut part).unwrap();
            assert!(
                part == data[at as usize..at as usize + part.len()],
                "wrong bytes at {at}"
            );
        }
        let t = Instant::now();
        assert!(fs::read(r.join("big.bin")).unwrap() == data[..]);
        println!("read 200 MiB in {:?}", t.elapsed());
    })
    .await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn several_drives_renames_letters_and_crashes() {
    let d = tempfile::tempdir().unwrap();
    let l = free_letters();
    let (e, a, root_a) = mounted(d.path(), "TD One", &l[0]).await;
    let b = add(&e, "TD Two", &l[1]).await;
    let root_b = PathBuf::from(format!("{}:\\", l[1]));
    let (ra, rb) = (root_a.clone(), root_b.clone());
    blocking(move || {
        fs::write(ra.join("a.txt"), "one").unwrap();
        assert_eq!(fs::read_dir(&rb).unwrap().count(), 0, "drives do not mix");
    })
    .await;

    // Created in the window, visible in Explorer.
    e.create_folder(Some(&b), "/From the app").await.unwrap();
    let rb = root_b.clone();
    until("folder in Explorer", Duration::from_secs(12), async || {
        rb.join("From the app").exists()
    })
    .await;

    // Another letter and name while mounted.
    let patch = DrivePatch {
        letter: Some(l[2].clone()),
        label: Some("TD Uno".into()),
        ..Default::default()
    };
    e.update_drive(&a, patch).await.unwrap();
    let root_a2 = PathBuf::from(format!("{}:\\", l[2]));
    assert!(!root_a.exists());
    assert_eq!(fs::read_to_string(root_a2.join("a.txt")).unwrap(), "one");

    // rclone ends unexpectedly: only this drive's own process, found by its cache folder.
    let cache = d.path().join("drives").join(&a).join("cache");
    let kill = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='rclone.exe'\" | Where-Object {{ $_.CommandLine.Contains('{}') }} \
         | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}",
        cache.display()
    );
    let st = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &kill])
        .status()
        .unwrap();
    assert!(st.success());
    until("the letter to go away", Duration::from_secs(5), async || {
        !root_a2.exists()
    })
    .await;
    until("reconnect", Duration::from_secs(20), async || {
        root_a2.join("a.txt").exists()
    })
    .await;
    assert!(root_b.exists(), "the other drive was not touched");
    until(
        "both drives to be shown as mounted",
        Duration::from_secs(2),
        async || {
            let s = e.snapshot().await;
            s.drives.iter().all(|d| d.mounted && !d.mounting && d.problem.is_none())
        },
    )
    .await;

    // A letter that is taken gives a clear message and changes nothing.
    let taken = DrivePatch {
        letter: Some(l[1].clone()),
        ..Default::default()
    };
    assert!(e
        .update_drive(&a, taken)
        .await
        .unwrap_err()
        .to_string()
        .contains("TD Two"));
    e.shutdown().await;
    assert!(!root_a2.exists() && !root_b.exists());
}

/// Files that rclone could not hand over before the app ended must arrive after the next start.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn unsaved_files_arrive_after_a_restart() {
    let d = tempfile::tempdir().unwrap();
    let letter = free_letters()[0].clone();
    let (e, id, root) = mounted(d.path(), "TD Restart", &letter).await;
    let data = noise(3 << 20);
    let (path, src) = (root.join("open.bin"), data.clone());
    // A program that still has the file open while the app ends.
    let file = blocking(move || {
        let mut f = fs::File::create(path).unwrap();
        f.write_all(&src).unwrap();
        f
    })
    .await;
    e.cleanup_cache().await;
    e.unmount(&id).await.unwrap();
    blocking(move || drop(file)).await;
    assert_eq!(in_engine(&e, &id, "/open.bin").await, None, "still in rclone's cache");
    let refused = e.remove_drive(&id, false).await;
    assert!(refused.is_err(), "removing the drive would lose the file");
    e.cleanup_cache().await;
    e.shutdown().await;
    drop(e);

    let e = reopened(d.path()).await;
    e.mount(&id).await.unwrap();
    until("the file", Duration::from_secs(30), async || {
        in_engine(&e, &id, "/open.bin").await == Some(3 << 20)
    })
    .await;
    let read = blocking(move || fs::read(root.join("open.bin")).unwrap()).await;
    assert!(read == data);
    e.shutdown().await;
}

/// The old engine frees its data folder when its last background task ends.
async fn reopened(dir: &Path) -> Arc<DriveEngine> {
    let t = Instant::now();
    loop {
        match DriveEngine::open(dir.into(), true).await {
            Ok(e) => {
                e.start();
                return e;
            }
            Err(e) => assert!(t.elapsed() < Duration::from_secs(10), "{e}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Windows can hold a program back for minutes, so everything else must keep working meanwhile.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn connecting_can_be_cancelled() {
    let d = tempfile::tempdir().unwrap();
    let e = DriveEngine::open(d.path().into(), true).await.unwrap();
    let letter = free_letters()[0].clone();
    let n = NewDrive {
        label: "TD Cancel".into(),
        letter: letter.clone(),
        ..Default::default()
    };
    let id = e.create_drive(n).await.unwrap().id;
    let (e2, id2) = (e.clone(), id.clone());
    let mounting = tokio::spawn(async move { e2.mount(&id2).await });
    until("connecting", Duration::from_secs(5), async || {
        e.snapshot().await.drives[0].mounting
    })
    .await;
    let t = Instant::now();
    assert_eq!(e.mounted_letter(&id).await, None);
    e.cleanup_cache().await;
    e.unmount(&id).await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
    assert!(matches!(mounting.await.unwrap(), Err(TdError::Cancelled)));
    let s = e.snapshot().await;
    assert!(!s.drives[0].mounted && !s.drives[0].mounting && s.drives[0].problem.is_none());

    // Nothing of the cancelled attempt is in the way of the next one.
    assert_eq!(e.mount(&id).await.unwrap(), letter);
    assert_eq!(e.mounted_letter(&id).await, Some(letter.clone()));
    e.shutdown().await;
    assert!(!td_core::mount::letter_in_use(&letter));
}

/// Databases, virtual disks and programs that save in unusual ways.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn files_that_break_easily_stay_intact() {
    let d = tempfile::tempdir().unwrap();
    let letter = &free_letters()[0];
    let (e, id, root) = mounted(d.path(), "Fragile", letter).await;
    let dir = root.clone();
    let disk = blocking(move || {
        use std::io::{Seek, SeekFrom, Write};
        // A database that is open for a while, with both kinds of journal.
        for (name, mode) in [("plain.db", "DELETE"), ("wal.db", "WAL")] {
            let mut db = rusqlite::Connection::open(dir.join(name)).unwrap();
            let _ = db.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |r| r.get::<_, String>(0));
            db.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, text TEXT)")
                .unwrap();
            for round in 0..5 {
                let tx = db.transaction().unwrap();
                for n in 0..200 {
                    tx.execute("INSERT INTO t (text) VALUES (?1)", [format!("row {round}/{n}")])
                        .unwrap();
                }
                tx.commit().unwrap();
                db.execute("DELETE FROM t WHERE id % 7 = 0", []).unwrap();
            }
            db.close().unwrap();
        }
        // A disk image: fixed size, written in random places.
        let mut disk = noise(6 << 20);
        let mut f = std::fs::File::create(dir.join("disk.vhdx")).unwrap();
        f.write_all(&disk).unwrap();
        for n in 0..60usize {
            let at = (n * 7_919_993) % (disk.len() - 4096);
            let block = vec![n as u8; 4096];
            f.seek(SeekFrom::Start(at as u64)).unwrap();
            f.write_all(&block).unwrap();
            disk[at..at + 4096].copy_from_slice(&block);
        }
        drop(f);
        // A log that grows, and a file that is cut short and written again.
        for n in 0..20 {
            let mut log = std::fs::File::options()
                .create(true)
                .append(true)
                .open(dir.join("app.log"))
                .unwrap();
            writeln!(log, "line {n}").unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "a long first version").unwrap();
        std::fs::write(dir.join("notes.txt"), "short").unwrap();
        // Saved as Office does it: new file under a temporary name, old one aside, swap, delete.
        std::fs::write(dir.join("letter.docx"), "old letter").unwrap();
        for version in ["second", "third"] {
            std::fs::write(dir.join("~WRD0001.tmp"), version).unwrap();
            std::fs::rename(dir.join("letter.docx"), dir.join("~WRL0002.tmp")).unwrap();
            std::fs::rename(dir.join("~WRD0001.tmp"), dir.join("letter.docx")).unwrap();
            std::fs::remove_file(dir.join("~WRL0002.tmp")).unwrap();
        }
        disk
    })
    .await;
    e.unmount(&id).await.unwrap();
    until("uploads", Duration::from_secs(60), async || {
        e.pending_uploads().await.0 == 0
    })
    .await;
    // The local cache must not hide a mistake.
    e.cleanup_cache().await;
    e.mount(&id).await.unwrap();
    blocking(move || {
        for name in ["plain.db", "wal.db"] {
            let db = rusqlite::Connection::open(root.join(name)).unwrap();
            let ok: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
            let rows: i64 = db.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0)).unwrap();
            assert_eq!(ok, "ok", "{name}");
            assert!((850..=870).contains(&rows), "{name} has {rows} rows");
        }
        assert!(
            std::fs::read(root.join("disk.vhdx")).unwrap() == disk,
            "the disk image changed"
        );
        let log = std::fs::read_to_string(root.join("app.log")).unwrap();
        assert_eq!(log.lines().count(), 20);
        assert_eq!(std::fs::read_to_string(root.join("notes.txt")).unwrap(), "short");
        assert_eq!(std::fs::read_to_string(root.join("letter.docx")).unwrap(), "third");
        let left: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(!left.iter().any(|n| n.to_string_lossy().contains("~W")), "{left:?}");
    })
    .await;
    e.shutdown().await;
}

/// A copy must end with an error instead of hanging when Telegram has the data no longer.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "mounts real drive letters"]
async fn unreadable_files_give_an_error_soon() {
    let (d, src) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let letter = free_letters()[0].clone();
    let (e, id, root) = mounted(d.path(), "TD Lost", &letter).await;
    let patch = DrivePatch {
        safety_copies: Some(false),
        ..Default::default()
    };
    e.update_drive(&id, patch).await.unwrap();
    let data = noise(5 << 20);
    let names = ["lost.bin", "later.bin"];
    for (i, name) in names.iter().enumerate() {
        fs::write(src.path().join(name), &data[i..]).unwrap();
    }
    let paths = names.iter().map(|n| src.path().join(n)).collect();
    e.add_files(Some(&id), "/", paths, Default::default()).await.unwrap();
    let rt = e.runtime(Some(&id)).await.unwrap();
    until("the uploads", Duration::from_secs(20), async || {
        let idx = rt.index.read().await;
        names
            .iter()
            .all(|n| idx.get(&format!("/{n}")).is_some_and(|n| n.pending.is_none()))
    })
    .await;
    let lost = rt.index.read().await.get("/lost.bin").unwrap().parts[0].clone();
    let telegram = e.sandbox_storage().unwrap();
    telegram.delete_message_remotely(&lost);

    let read = |name: &'static str| {
        let path = root.join(name);
        async move {
            let t = Instant::now();
            let r = tokio::time::timeout(Duration::from_secs(60), blocking(move || fs::read(path))).await;
            println!(
                "{name}: {:?} after {:?}",
                r.as_ref().map(|r| r.as_ref().map(Vec::len)),
                t.elapsed()
            );
            r.expect("Windows still waits")
        }
    };
    assert!(read("lost.bin").await.is_err());
    telegram.set_offline(true);
    assert!(read("later.bin").await.is_err());
    telegram.set_offline(false);
    // rclone still remembers the error while Windows closes the file, so a program that opens it in
    // the same moment can get the error once more.
    let back = Instant::now();
    let got = loop {
        match read("later.bin").await {
            Ok(got) => break got,
            Err(e) => assert!(back.elapsed() < Duration::from_secs(5), "still unreadable: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(got == data[1..], "readable again with a connection");
    e.shutdown().await;
}
