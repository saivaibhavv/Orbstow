//! Two PCs of one user show the same drives. Two engines at the same sandbox stand for them.

use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use futures_util::stream;
use td_core::engine::{DriveEngine, DrivePatch, NewDrive};
use td_core::storage::MemoryStorage;

async fn pc(dir: &Path, telegram: &MemoryStorage) -> Arc<DriveEngine> {
    DriveEngine::open_on(dir.into(), Some(telegram.clone())).await.unwrap()
}

fn free() -> Vec<String> {
    let used = td_core::mount::used_letters();
    ('J'..='Z').map(String::from).filter(|l| !used.contains(l)).collect()
}

async fn add(e: &DriveEngine, label: &str, letter: &str, color: &str) -> String {
    let n = NewDrive {
        label: label.into(),
        letter: letter.into(),
        color: color.into(),
        ..Default::default()
    };
    let id = e.create_drive(n).await.unwrap().id;
    e.follow_looks().await;
    id
}

/// Exchanges what both PCs know.
async fn exchange(from: &DriveEngine, to: &DriveEngine) {
    for e in [from, to] {
        for d in e.config().drives {
            e.sync_now(Some(&d.id)).await.unwrap();
        }
        e.follow_looks().await;
    }
}

fn names(e: &DriveEngine) -> Vec<(String, String)> {
    let mut all: Vec<_> = e.config().drives.into_iter().map(|d| (d.label, d.color)).collect();
    all.sort();
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_pc_gets_all_drives_with_their_names() {
    let (da, db, telegram) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        MemoryStorage::new(),
    );
    let (a, b, l) = (pc(da.path(), &telegram).await, pc(db.path(), &telegram).await, free());
    let photos = add(&a, "Photos", &l[0], "sky").await;
    add(&a, "Empty yet", &l[1], "rose").await;
    let body = stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(b"picture"))]);
    let rt = a.runtime(Some(&photos)).await.unwrap();
    rt.write_file("/a.jpg", body, None, None).await.unwrap();
    while a.pending_uploads().await.0 > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    exchange(&a, &b).await;

    // The letter of “Photos” is already used on this PC.
    add(&b, "Local", &l[0], "amber").await;
    let added = b.follow_account(true).await.unwrap();
    assert_eq!(added.len(), 2);
    let here = |label: &str| b.config().drives.into_iter().find(|d| d.label == label).unwrap();
    assert!(![&l[0], &l[1]].contains(&&here("Photos").letter), "it makes room");
    assert_ne!(here("Photos").letter, here("Empty yet").letter);
    assert!(here("Photos").auto_mount);
    let of = b.list_folder(Some(&here("Photos").id), "/").await.unwrap();
    assert_eq!(of[0].path, "/a.jpg");
    assert!(
        b.follow_account(false).await.unwrap().is_empty(),
        "nothing is added twice"
    );

    // A drive made later arrives as well, in both directions.
    exchange(&b, &a).await;
    assert_eq!(a.follow_account(true).await.unwrap().len(), 1);
    add(&a, "Later", &l[3], "violet").await;
    exchange(&a, &b).await;
    assert_eq!(b.follow_account(false).await.unwrap().len(), 1);
    assert_eq!(names(&a), names(&b));
    assert_eq!(names(&a).len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_name_reaches_the_other_pc_and_the_letter_stays() {
    let (da, db, telegram) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        MemoryStorage::new(),
    );
    let (a, b, l) = (pc(da.path(), &telegram).await, pc(db.path(), &telegram).await, free());
    let id = add(&a, "Photos", &l[0], "sky").await;
    exchange(&a, &b).await;
    let there = b.follow_account(true).await.unwrap().remove(0);
    assert_eq!(there.letter, l[0], "a free letter is the same everywhere");

    let patch = |label: &str, color: Option<&str>, letter: Option<&str>| DrivePatch {
        label: Some(label.into()),
        color: color.map(Into::into),
        letter: letter.map(Into::into),
        ..Default::default()
    };
    a.update_drive(&id, patch("Pictures", Some("rose"), Some(&l[2])))
        .await
        .unwrap();
    exchange(&a, &b).await;
    assert_eq!(names(&b), [("Pictures".to_string(), "rose".to_string())]);
    assert_eq!(b.config().drives[0].letter, l[0], "letters belong to one PC");

    b.update_drive(&there.id, patch("Bilder", None, None)).await.unwrap();
    exchange(&b, &a).await;
    exchange(&a, &b).await;
    assert_eq!(names(&a), [("Bilder".to_string(), "rose".to_string())]);
    assert_eq!(names(&a), names(&b));
    assert_eq!(a.config().drives[0].letter, l[2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drive_that_was_removed_here_stays_away() {
    let (da, db, telegram) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        MemoryStorage::new(),
    );
    let (a, b, l) = (pc(da.path(), &telegram).await, pc(db.path(), &telegram).await, free());
    add(&a, "Old", &l[0], "sky").await;
    exchange(&a, &b).await;

    // An update from an earlier version: the user never added this drive here.
    assert!(b.follow_account(false).await.unwrap().is_empty());
    add(&a, "New", &l[1], "sky").await;
    exchange(&a, &b).await;
    let new = b.follow_account(false).await.unwrap();
    assert_eq!(new.len(), 1, "only the drive made after the update");

    b.remove_drive(&new[0].id, false).await.unwrap();
    assert!(b.follow_account(false).await.unwrap().is_empty());
    assert!(b.follow_account(true).await.unwrap().is_empty());
    let found = b.discover_drives().await.unwrap();
    assert_eq!(found.len(), 2, "both can still be added by hand");

    // Added by hand, and with another name it has that name everywhere.
    let n = NewDrive {
        label: "Mine".into(),
        letter: l[4].clone(),
        ..Default::default()
    };
    let tag = &new[0].marker_tag;
    b.restore_drive(tag, n).await.unwrap();
    exchange(&b, &a).await;
    assert!(names(&a).iter().any(|n| n.0 == "Mine") && a.config().drives.len() == 2);
    b.remove_drive(&b.config().drives[0].id.clone(), false).await.unwrap();
    assert!(b.follow_account(true).await.unwrap().is_empty());
}
