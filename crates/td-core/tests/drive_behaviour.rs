//! End-to-end behaviour of one drive on the in-memory backend, including the ways the first
//! version lost data.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{stream, StreamExt};
use td_core::drive::{DriveRuntime, EventBus};
use td_core::drives::{DriveProfile, QueueItemStatus};
use td_core::storage::{MemoryStorage, StorageBackend, UPLOAD_BLOCK};
use td_core::uploads::UploadLimiter;
use td_core::TdError;

fn profile() -> DriveProfile {
    DriveProfile::new("T", "Test drive", "#fff", None)
}

async fn open(dir: &Path, mem: &MemoryStorage, p: DriveProfile) -> Arc<DriveRuntime> {
    let rt = DriveRuntime::open(
        p,
        dir.into(),
        Arc::new(mem.clone()),
        UploadLimiter::new(3),
        EventBus::default(),
    )
    .await
    .unwrap();
    rt.set_test_timing();
    rt.start();
    rt
}

async fn put(rt: &Arc<DriveRuntime>, path: &str, data: &[u8]) {
    let body = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::copy_from_slice(data))]);
    rt.write_file(path, body, Some(data.len() as u64), None).await.unwrap();
}

async fn get(rt: &Arc<DriveRuntime>, path: &str) -> Vec<u8> {
    let node = rt
        .index
        .read()
        .await
        .get(path)
        .cloned()
        .unwrap_or_else(|| panic!("{path} is missing"));
    let mut s = rt.read(&node, 0, node.size).await.unwrap();
    let mut out = Vec::new();
    while let Some(c) = s.next().await {
        out.extend_from_slice(&c.unwrap());
    }
    out
}

async fn exists(rt: &DriveRuntime, path: &str) -> bool {
    rt.index.read().await.get(path).is_some()
}

async fn until(what: &str, mut f: impl AsyncFnMut() -> bool) {
    for _ in 0..1000 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for: {what}");
}

async fn uploaded(rt: &Arc<DriveRuntime>) {
    until("uploads", async || !rt.has_pending_uploads()).await;
}

fn noise(len: usize, seed: u8) -> Vec<u8> {
    let mut x = seed as u32 + 1;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 16) as u8
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_readable_before_and_after_upload() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    mem.set_block_delay(Duration::from_millis(50));
    let rt = open(d.path(), &mem, profile()).await;
    rt.create_folder("/Docs").await.unwrap();
    let data = noise(3 * UPLOAD_BLOCK as usize + 17, 1);
    put(&rt, "/Docs/a.bin", &data).await;
    assert!(rt.has_pending_uploads());
    assert_eq!(get(&rt, "/Docs/a.bin").await, data);
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/Docs/a.bin").await, data);
    assert_eq!(std::fs::read_dir(rt.staging_dir()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_during_upload_keeps_the_file() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    mem.set_block_delay(Duration::from_millis(60));
    let rt = open(d.path(), &mem, profile()).await;
    let data = noise(6 * UPLOAD_BLOCK as usize, 2);
    put(&rt, "/old.bin", &data).await;
    until("upload start", async || rt.is_uploading("/old.bin")).await;
    rt.move_or_copy("/old.bin", "/new.bin", false, false).await.unwrap();
    uploaded(&rt).await;
    assert!(!exists(&rt, "/old.bin").await);
    assert_eq!(get(&rt, "/new.bin").await, data);
}

#[tokio::test(flavor = "multi_thread")]
async fn overwrite_and_delete_during_upload_do_not_resurrect_old_data() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    mem.set_block_delay(Duration::from_millis(60));
    let rt = open(d.path(), &mem, profile()).await;
    put(&rt, "/f.bin", &noise(6 * UPLOAD_BLOCK as usize, 3)).await;
    put(&rt, "/gone.tmp", &noise(6 * UPLOAD_BLOCK as usize, 4)).await;
    until("upload start", async || rt.is_uploading("/f.bin")).await;
    let second = noise(1000, 5);
    put(&rt, "/f.bin", &second).await;
    rt.delete("/gone.tmp").await.unwrap();
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/f.bin").await, second);
    assert!(!exists(&rt, "/gone.tmp").await);
    while rt.collect_garbage().await.unwrap() > 0 {}
    assert_eq!(mem.part_count(), 1, "only the newest version is stored");
}

#[tokio::test(flavor = "multi_thread")]
async fn office_style_save_through_a_temporary_file() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    put(&rt, "/report.docx", b"version 1").await;
    uploaded(&rt).await;
    put(&rt, "/~WRD0001.tmp", b"version 2").await;
    rt.move_or_copy("/report.docx", "/~WRL0002.tmp", false, false)
        .await
        .unwrap();
    rt.move_or_copy("/~WRD0001.tmp", "/report.docx", false, false)
        .await
        .unwrap();
    rt.delete("/~WRL0002.tmp").await.unwrap();
    assert_eq!(get(&rt, "/report.docx").await, b"version 2");
    assert_eq!(
        rt.index.read().await.list("/").len(),
        1,
        "no leftovers, not even in the Trash"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_uploads_retry_and_resume() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    mem.fail_uploads([TdError::Offline("no network".into())]);
    let rt = open(d.path(), &mem, profile()).await;
    let data = noise(UPLOAD_BLOCK as usize, 6);
    put(&rt, "/x.bin", &data).await;
    until("a retry state", async || {
        rt.queue_items(10)
            .await
            .first()
            .is_some_and(|q| q.status == QueueItemStatus::RetryWait)
    })
    .await;
    assert_eq!(get(&rt, "/x.bin").await, data);
    assert!(rt.retry_uploads(None));
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/x.bin").await, data);
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_continue_after_a_restart() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    mem.set_block_delay(Duration::from_millis(15));
    let p = profile();
    let rt = open(d.path(), &mem, p.clone()).await;
    let blocks = 60;
    let data = noise(blocks * UPLOAD_BLOCK as usize, 7);
    put(&rt, "/big.bin", &data).await;
    until("some progress", async || mem.blocks_received() > 24).await;
    rt.stop();
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(rt);
    let before = mem.blocks_received();
    let rt = open(d.path(), &mem, p).await;
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/big.bin").await, data);
    assert!(
        mem.blocks_received() - before < blocks as u64,
        "the upload resumed instead of starting over"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn identical_files_share_messages_and_survive_deleting_one() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    let data = noise(5000, 8);
    put(&rt, "/a.bin", &data).await;
    uploaded(&rt).await;
    put(&rt, "/b.bin", &data).await;
    uploaded(&rt).await;
    assert_eq!(mem.part_count(), 1);
    rt.delete("/a.bin").await.unwrap();
    rt.empty_trash().await.unwrap();
    rt.collect_garbage().await.unwrap();
    assert_eq!(get(&rt, "/b.bin").await, data);
    // After the last user is gone, the same content must be uploaded again.
    rt.delete("/b.bin").await.unwrap();
    rt.empty_trash().await.unwrap();
    while rt.collect_garbage().await.unwrap() > 0 {}
    assert_eq!(mem.part_count(), 0);
    put(&rt, "/c.bin", &data).await;
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/c.bin").await, data);
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_files_need_no_message() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    put(&rt, "/empty.txt", b"").await;
    assert!(!rt.has_pending_uploads());
    assert_eq!(get(&rt, "/empty.txt").await, b"");
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_writes_leave_the_old_file_untouched() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    put(&rt, "/k.txt", b"kept").await;
    let short = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(b"par"))]);
    assert!(rt.write_file("/k.txt", short, Some(10), None).await.is_err());
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/k.txt").await, b"kept");
    assert_eq!(std::fs::read_dir(rt.staging_dir()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_drives_reveal_neither_names_nor_content() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let mut p = profile();
    p.encryption_enabled = true;
    let rt = open(d.path(), &mem, p).await;
    let body = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(b"x"))]);
    assert!(
        rt.write_file("/locked.txt", body, None, None).await.is_err(),
        "no key yet"
    );
    rt.enable_encryption("correct horse battery").await.unwrap();
    let mut data = noise(2 * 1024 * 1024 + 99, 9);
    data[..14].copy_from_slice(b"SECRET-CONTENT");
    put(&rt, "/secret-name.txt", &data).await;
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/secret-name.txt").await, data);
    let node = rt.index.read().await.get("/secret-name.txt").cloned().unwrap();
    let mut s = rt.read(&node, 1024 * 1024 - 5, 1024 * 1024 + 5).await.unwrap();
    let mut mid = Vec::new();
    while let Some(c) = s.next().await {
        mid.extend_from_slice(&c.unwrap());
    }
    assert_eq!(mid, data[1024 * 1024 - 5..1024 * 1024 + 5]);
    rt.sync_index().await.unwrap();
    for b in mem.stored_bytes() {
        assert!(!b.windows(14).any(|w| w == b"SECRET-CONTENT"));
    }
    assert!(
        mem.captions().iter().all(|c| !c.contains("secret-name")),
        "{:?}",
        mem.captions()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_become_channels_and_system_folders_do_not() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    rt.create_folder("/Photos").await.unwrap();
    assert!(rt.create_folder("/System Volume Information").await.is_err());
    assert!(rt.create_folder("/$RECYCLE.BIN").await.is_err());
    put(&rt, "/Photos/p.jpg", b"jpg").await;
    put(&rt, "/root.txt", b"root").await;
    uploaded(&rt).await;
    until("one Telegram folder with both channels", async || {
        mem.drive_folders()
            .iter()
            .any(|(_, t, c)| t == "Test drive" && c.len() == 2)
    })
    .await;
    let titles: Vec<String> = mem.channels().into_iter().map(|c| c.1).collect();
    assert_eq!(titles.len(), 2, "{titles:?}");
    assert!(titles.contains(&"Photos".to_string()));
    rt.move_or_copy("/Photos", "/Pictures", false, false).await.unwrap();
    until("the channel to be renamed", async || {
        mem.channels().iter().any(|c| c.1 == "Pictures")
    })
    .await;
    assert_eq!(mem.channels().len(), 2);
    assert_eq!(get(&rt, "/Pictures/p.jpg").await, b"jpg");
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_between_folders_moves_the_messages() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    rt.create_folder("/A").await.unwrap();
    rt.create_folder("/B").await.unwrap();
    put(&rt, "/A/x.txt", b"hello").await;
    uploaded(&rt).await;
    rt.move_or_copy("/A/x.txt", "/B/x.txt", false, false).await.unwrap();
    until("relocation", async || {
        let idx = rt.index.read().await;
        let b = idx.meta().folders.get("/b").map(|e| e.chat.key());
        let at = idx
            .get("/B/x.txt")
            .and_then(|n| n.parts[0].chat.as_ref().map(|c| c.key()));
        b.is_some() && at == b
    })
    .await;
    while rt.collect_garbage().await.unwrap() > 0 {}
    assert_eq!(mem.part_count(), 1);
    assert_eq!(get(&rt, "/B/x.txt").await, b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn deletions_on_telegram_are_mirrored_only_after_a_second_check() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    rt.create_folder("/A").await.unwrap();
    put(&rt, "/A/one.txt", b"1").await;
    put(&rt, "/A/two.txt", b"2").await;
    put(&rt, "/keep.txt", b"3").await;
    uploaded(&rt).await;
    rt.reconcile().await.unwrap();
    let part = rt.index.read().await.get("/A/one.txt").unwrap().parts[0].clone();
    mem.delete_message_remotely(&part);
    rt.reconcile().await.unwrap();
    assert!(!exists(&rt, "/A/one.txt").await);
    assert!(exists(&rt, "/A/two.txt").await);

    let chat = rt.index.read().await.meta().folders["/a"].chat.clone();
    mem.delete_channel_remotely(&chat.id);
    rt.reconcile().await.unwrap();
    assert!(exists(&rt, "/A/two.txt").await, "a single failed check removes nothing");
    rt.reconcile().await.unwrap();
    assert!(!exists(&rt, "/A").await);
    assert_eq!(get(&rt, "/keep.txt").await, b"3");
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_into_a_deleted_channel_creates_a_new_one() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    rt.create_folder("/A").await.unwrap();
    put(&rt, "/A/one.txt", b"1").await;
    uploaded(&rt).await;
    let chat = rt.index.read().await.meta().folders["/a"].chat.clone();
    mem.delete_channel_remotely(&chat.id);
    put(&rt, "/A/two.txt", b"22").await;
    uploaded(&rt).await;
    assert_eq!(get(&rt, "/A/two.txt").await, b"22");
    let now = rt.index.read().await.meta().folders["/a"].chat.clone();
    assert_ne!(now.key(), chat.key());
}

#[tokio::test(flavor = "multi_thread")]
async fn trash_round_trip() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    rt.create_folder("/A").await.unwrap();
    rt.create_folder("/A/sub").await.unwrap();
    put(&rt, "/A/sub/f.txt", b"data").await;
    uploaded(&rt).await;
    rt.delete("/A").await.unwrap();
    assert!(!exists(&rt, "/A").await);
    let item = rt.index.read().await.list("/.Trash")[0].path.clone();
    assert_eq!(rt.restore_from_trash(&item).await.unwrap(), "/A");
    assert_eq!(get(&rt, "/A/sub/f.txt").await, b"data");
}

/// The channels a second PC would discover for a drive.
async fn discover(
    mem: &MemoryStorage,
    p: &DriveProfile,
) -> (Vec<td_core::index::ChatRef>, Option<td_core::index::ChatRef>) {
    let (mut channels, mut home) = (Vec::new(), None);
    for (chat, about) in mem.discover_tagged_channels().await.unwrap() {
        match td_core::drives::parse_tag(&about) {
            Some((t, true)) if t == p.marker_tag => home = Some(chat),
            Some((t, false)) if t == p.marker_tag => channels.push(chat),
            _ => {}
        }
    }
    (channels, home)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drive_can_be_restored_on_another_pc() {
    for encrypted in [false, true] {
        let (d, d2, mem) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            MemoryStorage::new(),
        );
        let mut p = profile();
        p.encryption_enabled = encrypted;
        let rt = open(d.path(), &mem, p.clone()).await;
        if encrypted {
            rt.enable_encryption("correct horse battery").await.unwrap();
        }
        rt.create_folder("/A").await.unwrap();
        put(&rt, "/A/one.txt", b"one").await;
        put(&rt, "/root.txt", b"root").await;
        put(
            &rt,
            "/A/gone.txt",
            b"deleted, but its message still waits for the cleanup",
        )
        .await;
        uploaded(&rt).await;
        rt.delete("/A/gone.txt").await.unwrap();
        rt.empty_trash().await.unwrap();
        assert!(rt.sync_index().await.unwrap().uploaded);
        put(&rt, "/A/late.txt", b"added after the backup").await;
        uploaded(&rt).await;

        let (channels, home) = discover(&mem, &p).await;
        let other = open(d2.path(), &mem, p.clone()).await;
        if encrypted {
            let r = other.restore_from_telegram(&channels, home.as_ref(), None).await;
            assert!(matches!(r, Err(TdError::AuthRequired(_))));
        }
        let phrase = encrypted.then_some("correct horse battery");
        other
            .restore_from_telegram(&channels, home.as_ref(), phrase)
            .await
            .unwrap();
        assert_eq!(get(&other, "/A/one.txt").await, b"one");
        assert_eq!(get(&other, "/root.txt").await, b"root");
        assert_eq!(get(&other, "/A/late.txt").await, b"added after the backup");
        assert!(!exists(&other, "/A/gone.txt").await, "a deleted file must not return");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drive_without_any_backup_is_rebuilt_from_captions() {
    let (d, d2, mem) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        MemoryStorage::new(),
    );
    let mut p = profile();
    p.part_size_mib = 64; // the smallest allowed
    let rt = open(d.path(), &mem, p.clone()).await;
    let data = noise(64 * 1024 * 1024 + 5, 11);
    rt.create_folder("/Videos").await.unwrap();
    put(&rt, "/Videos/clip.mp4", &data).await;
    uploaded(&rt).await;
    assert_eq!(mem.part_count(), 2);
    let (channels, home) = discover(&mem, &p).await;
    let other = open(d2.path(), &mem, p).await;
    other
        .restore_from_telegram(&channels, home.as_ref(), None)
        .await
        .unwrap();
    assert_eq!(get(&other, "/Videos/clip.mp4").await, data);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_pcs_merge_and_conflicts_keep_both_versions() {
    let (d, d2, mem) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        MemoryStorage::new(),
    );
    let p = profile();
    let a = open(d.path(), &mem, p.clone()).await;
    put(&a, "/shared.txt", b"start").await;
    put(&a, "/doomed.txt", b"bye").await;
    uploaded(&a).await;
    a.sync_index().await.unwrap();
    let (channels, home) = discover(&mem, &p).await;
    let b = open(d2.path(), &mem, p).await;
    b.restore_from_telegram(&channels, home.as_ref(), None).await.unwrap();

    put(&a, "/only-a.txt", b"a").await;
    put(&a, "/shared.txt", b"changed on A").await;
    a.delete("/doomed.txt").await.unwrap();
    uploaded(&a).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    put(&b, "/only-b.txt", b"b").await;
    put(&b, "/shared.txt", b"changed on B!").await;
    uploaded(&b).await;
    a.sync_index().await.unwrap();
    let r = b.sync_index().await.unwrap();
    assert!(r.merged && r.uploaded && r.conflicts == 1, "{r:?}");
    let r = a.sync_index().await.unwrap();
    assert!(r.merged && r.conflicts == 0, "{r:?}");

    for rt in [&a, &b] {
        assert!(exists(rt, "/only-a.txt").await && exists(rt, "/only-b.txt").await);
        assert!(!exists(rt, "/doomed.txt").await);
    }
    let c = b.conflicts().remove(0);
    let mut versions = [get(&a, &c.path).await, get(&a, &c.copy).await];
    versions.sort();
    assert_eq!(versions, [b"changed on A".to_vec(), b"changed on B!".to_vec()]);
    assert!(b.resolve_conflict(&c.id, "keep-newer").await.unwrap());
    assert!(!exists(&b, &c.copy).await);
    // Nothing changed since: no needless backups.
    a.sync_index().await.unwrap();
    assert!(!a.sync_index().await.unwrap().uploaded);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_few_snapshots_are_kept() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let rt = open(d.path(), &mem, profile()).await;
    for i in 0..15 {
        rt.create_folder(&format!("/f{i}")).await.unwrap();
        assert!(rt.sync_index().await.unwrap().uploaded);
    }
    let snaps = mem.captions().iter().filter(|c| c.starts_with("td|index|")).count();
    assert!(snaps <= 11, "{snaps}");
}
