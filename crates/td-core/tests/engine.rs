//! The application core without Telegram: several drives, settings, restarts and sign-in rules.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream;
use td_core::adding::SameName;
use td_core::engine::{DriveEngine, DrivePatch, LoginStep, NewDrive, SettingsPatch};
use td_core::TdError;

/// Letters nothing on this PC uses. Only names are reserved; nothing is mounted here.
fn letters() -> Vec<String> {
    let used = td_core::mount::used_letters();
    ('J'..='Z').map(String::from).filter(|l| !used.contains(l)).collect()
}

async fn open(dir: &Path) -> Arc<DriveEngine> {
    // The lock of an engine that was just dropped can be held by its last task for a moment.
    for _ in 0..100 {
        match DriveEngine::open(dir.into(), true).await {
            Ok(e) => return e,
            Err(TdError::Storage(_)) => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(e) => panic!("{e}"),
        }
    }
    panic!("the data folder stayed locked");
}

async fn close(e: Arc<DriveEngine>) {
    e.shutdown().await;
}

fn drive(label: &str, letter: &str) -> NewDrive {
    NewDrive {
        label: label.into(),
        letter: letter.into(),
        ..Default::default()
    }
}

async fn put(e: &DriveEngine, id: &str, path: &str, data: &'static [u8]) {
    let rt = e.runtime(Some(id)).await.unwrap();
    let body = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(data))]);
    rt.write_file(path, body, Some(data.len() as u64), None).await.unwrap();
}

async fn uploaded(e: &DriveEngine) {
    for _ in 0..500 {
        if e.pending_uploads().await.0 == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("uploads did not finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_installation_has_no_drives_and_needs_a_sign_in() {
    let d = tempfile::tempdir().unwrap();
    let e = DriveEngine::open(d.path().into(), false).await.unwrap();
    let s = e.snapshot().await;
    assert!(s.needs_credentials);
    assert!(!s.signed_in && s.drives.is_empty() && s.queue.is_empty() && s.active_drive_id.is_none());
    assert_eq!(s.stats.files, 0);
    assert!(
        s.telemetry.history.is_empty(),
        "nothing is measured, so nothing is shown"
    );
    assert_eq!(s.login.step, LoginStep::Idle);
    let r = e.create_drive(drive("Personal", &letters()[0])).await;
    assert!(matches!(r, Err(TdError::AuthRequired(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_data_folder_is_used_by_one_process_only() {
    let d = tempfile::tempdir().unwrap();
    let _first = open(d.path()).await;
    assert!(DriveEngine::open(d.path().into(), true).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn drives_are_separate_and_survive_a_restart() {
    let d = tempfile::tempdir().unwrap();
    let l = letters();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Work", &l[0])).await.unwrap();
    let b = e.create_drive(drive("Work", &l[1])).await.unwrap();
    assert_ne!(a.marker_tag, b.marker_tag);
    e.create_folder(Some(&a.id), "/Docs").await.unwrap();
    put(&e, &a.id, "/Docs/plan.txt", b"only in a").await;
    uploaded(&e).await;

    assert!(e.list_folder(Some(&b.id), "/").await.unwrap().is_empty());
    let s = e.snapshot().await;
    let files: Vec<u64> = s.drives.iter().map(|d| d.files).collect();
    assert_eq!(files, [1, 0]);
    assert_eq!(
        s.active_drive_id.as_deref(),
        Some(b.id.as_str()),
        "a new drive is selected"
    );
    e.select_drive(&a.id).unwrap();
    assert_eq!(e.snapshot().await.stats.files, 1);
    close(e).await;

    let e = open(d.path()).await;
    let s = e.snapshot().await;
    assert_eq!(s.drives.len(), 2);
    assert_eq!(s.active_drive_id.as_deref(), Some(a.id.as_str()));
    assert!(
        !s.drives.iter().any(|d| d.mounted),
        "nothing mounts unless the user asked for it"
    );
    assert_eq!(e.list_folder(None, "/Docs").await.unwrap()[0].path, "/Docs/plan.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_drive_leaves_nothing_behind_and_can_be_restored() {
    let d = tempfile::tempdir().unwrap();
    let l = letters();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Photos", &l[0])).await.unwrap();
    e.create_folder(None, "/Trip").await.unwrap();
    put(&e, &a.id, "/Trip/a.jpg", b"picture").await;
    put(&e, &a.id, "/root.txt", b"root").await;
    uploaded(&e).await;
    // Moving to another channel leaves the old message behind until the next cleanup. It must not
    // come back as a file.
    e.create_folder(None, "/Best").await.unwrap();
    e.rename_path(None, "/root.txt", "/Best/root.txt").await.unwrap();
    e.remove_drive(&a.id, false).await.unwrap();
    assert!(!d.path().join("drives").join(&a.id).exists());

    // The same name and letter start empty.
    let again = e.create_drive(drive("Photos", &l[0])).await.unwrap();
    assert!(e.list_folder(None, "/").await.unwrap().is_empty());
    let found = e.discover_drives().await.unwrap();
    assert_eq!(found.len(), 1, "the drive that is set up here is not offered");
    assert_eq!(
        (found[0].tag.as_str(), found[0].suggested_label.as_str()),
        (a.marker_tag.as_str(), "Photos")
    );

    let back = e.restore_drive(&found[0].tag, drive("Photos 2", &l[1])).await.unwrap();
    assert_eq!(back.marker_tag, a.marker_tag);
    let names = |v: Vec<td_core::index::Node>| v.into_iter().map(|n| n.path).collect::<Vec<_>>();
    assert_eq!(
        names(e.list_folder(Some(&back.id), "/").await.unwrap()),
        ["/Best", "/Trip"]
    );
    assert_eq!(
        names(e.list_folder(Some(&back.id), "/Trip").await.unwrap()),
        ["/Trip/a.jpg"]
    );
    assert!(e.list_folder(Some(&again.id), "/").await.unwrap().is_empty());
    assert!(e.discover_drives().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_drive_with_unfinished_uploads_needs_force() {
    let d = tempfile::tempdir().unwrap();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Busy", &letters()[0])).await.unwrap();
    e.sandbox_storage().unwrap().set_offline(true);
    put(&e, &a.id, "/new.txt", b"not on Telegram yet").await;
    assert!(matches!(
        e.remove_drive(&a.id, false).await,
        Err(TdError::PermissionDenied(_))
    ));
    assert_eq!(e.snapshot().await.drives.len(), 1);
    e.remove_drive(&a.id, true).await.unwrap();
    assert!(e.snapshot().await.drives.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn names_and_letters_are_checked() {
    let d = tempfile::tempdir().unwrap();
    let l = letters();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("  My   drive ", &l[0])).await.unwrap();
    assert_eq!(a.label, "My drive");
    for (label, letter) in [
        ("", l[1].as_str()),
        ("x", "C"),
        ("x", "A"),
        ("x", "7"),
        ("x", l[0].as_str()),
    ] {
        assert!(
            e.create_drive(drive(label, letter)).await.is_err(),
            "{label:?} on {letter}"
        );
    }
    assert!(e.create_drive(drive(&"n".repeat(33), &l[1])).await.is_err());

    let b = e.create_drive(drive("Other", &l[1])).await.unwrap();
    let to = |letter: &str| DrivePatch {
        letter: Some(letter.into()),
        ..Default::default()
    };
    assert!(e.update_drive(&b.id, to(&l[0])).await.is_err());
    assert_eq!(e.update_drive(&b.id, to(&l[2])).await.unwrap().letter, l[2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_drive_keeps_its_files_and_tag() {
    let d = tempfile::tempdir().unwrap();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Old", &letters()[0])).await.unwrap();
    e.create_folder(None, "/Docs").await.unwrap();
    put(&e, &a.id, "/Docs/a.txt", b"text").await;
    uploaded(&e).await;
    let p = DrivePatch {
        label: Some("New".into()),
        part_size_mib: Some(1_000_000),
        ..Default::default()
    };
    let b = e.update_drive(&a.id, p).await.unwrap();
    assert_eq!((b.label.as_str(), &b.marker_tag, &b.id), ("New", &a.marker_tag, &a.id));
    assert!(b.part_size_mib < 2000, "a part must fit into one Telegram message");
    assert_eq!(e.list_folder(None, "/Docs").await.unwrap().len(), 1);
    let mem = e.sandbox_storage().unwrap();
    for _ in 0..200 {
        if mem.drive_folders().iter().any(|f| f.1 == "New") && !mem.drive_folders().iter().any(|f| f.1 == "Old") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the Telegram folder was not renamed: {:?}", mem.drive_folders());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_drive_needs_its_passphrase_after_a_restore() {
    let d = tempfile::tempdir().unwrap();
    let l = letters();
    let e = open(d.path()).await;
    let new = |label: &str, letter: &str, phrase: &str| NewDrive {
        passphrase: Some(phrase.into()),
        ..drive(label, letter)
    };
    assert!(e.create_drive(new("Safe", &l[0], "short")).await.is_err());
    let a = e.create_drive(new("Safe", &l[0], "correct horse")).await.unwrap();
    assert!(a.encryption_enabled);
    put(&e, &a.id, "/secret.txt", b"very private").await;
    uploaded(&e).await;
    let mem = e.sandbox_storage().unwrap();
    assert!(mem
        .stored_bytes()
        .iter()
        .all(|b| !b.windows(12).any(|w| w == b"very private")));
    e.remove_drive(&a.id, false).await.unwrap();

    assert!(e
        .restore_drive(&a.marker_tag, new("Safe", &l[0], "wrong horse"))
        .await
        .is_err());
    assert!(
        e.snapshot().await.drives.is_empty(),
        "a failed restore leaves no half-made drive"
    );
    let b = e
        .restore_drive(&a.marker_tag, new("Safe", &l[0], "correct horse"))
        .await
        .unwrap();
    assert!(b.encryption_enabled);
    assert_eq!(e.list_folder(None, "/").await.unwrap()[0].path, "/secret.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_are_limited_and_saved() {
    let d = tempfile::tempdir().unwrap();
    let e = open(d.path()).await;
    e.update_settings(SettingsPatch {
        max_concurrent_uploads: Some(99),
        start_on_login: Some(true),
        ..Default::default()
    })
    .unwrap();
    close(e).await;
    let c = open(d.path()).await.config();
    assert_eq!((c.max_concurrent_uploads, c.start_on_login), (8, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_folder_on_telegram_or_here_is_handled_apart() {
    let d = tempfile::tempdir().unwrap();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Main", &letters()[0])).await.unwrap();
    e.create_folder(None, "/Docs").await.unwrap();
    put(&e, &a.id, "/Docs/a.txt", b"text").await;
    uploaded(&e).await;
    let mem = e.sandbox_storage().unwrap();
    let id = mem.channels().into_iter().find(|c| c.1.contains("Docs")).unwrap().0;
    mem.delete_channel_remotely(&id);
    // One bad answer is not trusted; the second check normally follows a minute later.
    e.runtime(None).await.unwrap().set_test_timing();
    e.sync_now(None).await.unwrap();
    e.sync_now(None).await.unwrap();
    assert!(e.list_folder(None, "/").await.unwrap().is_empty());
    assert!(e.snapshot().await.channels.is_empty());

    // The name is free again. Deleting the folder here keeps its channel until the Trash is emptied.
    e.create_folder(None, "/Docs").await.unwrap();
    put(&e, &a.id, "/Docs/b.txt", b"text").await;
    uploaded(&e).await;
    e.delete_path(None, "/Docs").await.unwrap();
    assert!(e.list_folder(None, "/").await.unwrap().is_empty());
    let s = e.snapshot().await;
    assert_eq!((s.stats.files, s.stats.trash_files), (0, 1));
    assert!(
        s.channels.iter().any(|c| c.folder == "/Docs" && c.detached),
        "{:?}",
        s.channels
    );
    e.restore_channel(None, "/Docs").await.unwrap();
    assert_eq!(e.list_folder(None, "/Docs").await.unwrap()[0].path, "/Docs/b.txt");
    assert!(e.snapshot().await.channels.iter().all(|c| !c.detached));
}

async fn add(e: &DriveEngine, files: Vec<std::path::PathBuf>, same: SameName) -> (u64, u64, usize) {
    let r = e.add_files(None, "/", files, same).await.unwrap();
    assert!(e.adding().is_none());
    (r.added, r.skipped, r.failed.len())
}

#[tokio::test(flavor = "multi_thread")]
async fn same_names_are_replaced_skipped_or_kept() {
    let (d, src) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let e = open(d.path()).await;
    e.create_drive(drive("Main", &letters()[0])).await.unwrap();
    let album = src.path().join("Album");
    std::fs::create_dir_all(&album).unwrap();
    std::fs::write(album.join("a.txt"), "one").unwrap();
    std::fs::write(album.join("desktop.ini"), "x").unwrap();
    add(&e, vec![album.clone()], SameName::KeepBoth).await;
    uploaded(&e).await;
    assert_eq!(
        e.taken_names(None, "/", std::slice::from_ref(&album)).await.unwrap(),
        ["Album"]
    );

    std::fs::write(album.join("a.txt"), "second").unwrap();
    std::fs::write(album.join("b.txt"), "new").unwrap();
    assert_eq!(add(&e, vec![album.clone()], SameName::Skip).await, (1, 1, 0));
    uploaded(&e).await;
    let sizes = |l: Vec<td_core::index::Node>| l.into_iter().map(|n| (n.path, n.size)).collect::<Vec<_>>();
    let now = sizes(e.list_folder(None, "/Album").await.unwrap());
    assert_eq!(now, [("/Album/a.txt".into(), 3), ("/Album/b.txt".into(), 3)]);

    assert_eq!(add(&e, vec![album], SameName::Replace).await, (2, 0, 0));
    uploaded(&e).await;
    assert_eq!(e.list_folder(None, "/").await.unwrap().len(), 1, "folders are merged");
    assert_eq!(e.list_folder(None, "/Album").await.unwrap()[0].size, 6);
    let old = e.list_versions(None, "/Album/a.txt").await.unwrap();
    assert_eq!(old.iter().map(|n| n.size).collect::<Vec<_>>(), [3]);
    e.restore_path(None, &old[0].path).await.unwrap();
    assert_eq!(e.list_folder(None, "/Album").await.unwrap()[0].size, 3);
    assert_eq!(e.list_versions(None, "/Album/a.txt").await.unwrap()[0].size, 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_uploads_wait_and_then_continue() {
    let d = tempfile::tempdir().unwrap();
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Main", &letters()[0])).await.unwrap();
    e.pause_uploads(true).await;
    put(&e, &a.id, "/a.txt", b"later").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let s = e.snapshot().await;
    assert!(s.paused && s.queue.len() == 1, "{:?}", s.queue);
    e.pause_uploads(false).await;
    uploaded(&e).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setup_file_carries_credentials_settings_and_drive_names() {
    let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hash = "0123456789abcdef0123456789abcdef";
    let e = open(d1.path()).await;
    assert!(e.export_setup("a long phrase").await.is_err(), "nothing to export");
    for (id, h) in [(0, hash), (5, "short"), (5, "zz23456789abcdef0123456789abcdef")] {
        assert!(e.set_credentials(id, h).await.is_err());
    }
    e.set_credentials(12345, hash).await.unwrap();
    let a = e.create_drive(drive("Photos", &letters()[0])).await.unwrap();
    e.update_settings(SettingsPatch {
        automatic: Some(false),
        max_concurrent_uploads: Some(5),
        ..Default::default()
    })
    .unwrap();
    let file = e.export_setup("a long phrase").await.unwrap();
    let text = String::from_utf8(file.clone()).unwrap();
    assert!(!text.contains(hash) && !text.contains("Photos"));

    let e2 = open(d2.path()).await;
    assert!(e2.import_setup(b"{}", "a long phrase").await.is_err());
    assert!(e2.import_setup(&file, "a wrong phrase").await.is_err());
    assert_eq!(e2.snapshot().await.api_id, 0);
    e2.import_setup(&file, "a long phrase").await.unwrap();
    let c = e2.config();
    assert_eq!((c.automatic, c.max_concurrent_uploads, c.drives.len()), (false, 5, 0));
    assert_eq!(
        (&c.known_drives[0].tag, &c.known_drives[0].letter),
        (&a.marker_tag, &a.letter)
    );
    assert_eq!(e2.snapshot().await.api_id, 12345);
    close(e2).await;
    assert_eq!(
        open(d2.path()).await.snapshot().await.api_id,
        12345,
        "kept after a restart"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn files_and_folders_from_this_pc_can_be_added() {
    let (d, src) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let e = open(d.path()).await;
    let a = e.create_drive(drive("Main", &letters()[0])).await.unwrap();
    std::fs::create_dir_all(src.path().join("Album/Day 1")).unwrap();
    std::fs::write(src.path().join("Album/Day 1/a.jpg"), "a").unwrap();
    std::fs::write(src.path().join("note.txt"), "note").unwrap();
    let from = |n: &str| src.path().join(n);
    assert_eq!(
        add(&e, vec![from("Album"), from("note.txt")], SameName::KeepBoth).await,
        (2, 0, 0)
    );
    assert_eq!(add(&e, vec![from("note.txt")], SameName::KeepBoth).await, (1, 0, 0));
    uploaded(&e).await;
    let names: Vec<_> = e
        .list_folder(None, "/")
        .await
        .unwrap()
        .into_iter()
        .map(|n| n.path)
        .collect();
    assert_eq!(names, ["/Album", "/note (2).txt", "/note.txt"]);
    assert_eq!(e.list_folder(None, "/Album/Day 1").await.unwrap()[0].size, 1);
    let both = vec![from("missing.txt"), from("note.txt")];
    assert_eq!(
        add(&e, both, SameName::Skip).await,
        (0, 1, 1),
        "one bad file does not stop the others"
    );
    let photos = e.list_category(None, "Photos").await.unwrap();
    assert_eq!(
        photos.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(),
        ["/Album/Day 1/a.jpg"]
    );

    for bad in ["/", "/ ", "/a:b", "/con", "/end."] {
        let r = e.create_folder(None, bad).await;
        assert!(matches!(r, Err(TdError::InvalidInput(_))), "{bad:?} gave {r:?}");
    }
    let r = e
        .rename_path(Some(&a.id), "/note.txt", "/note (2).txt")
        .await
        .unwrap_err();
    assert_eq!(
        (r.code(), r.user_message().as_str()),
        ("exists", "“note (2).txt” already exists here")
    );
}
