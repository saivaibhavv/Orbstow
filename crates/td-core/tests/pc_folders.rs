//! Folders of the PC that are backed up: the real engine and real files, Telegram in memory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use td_core::engine::{DriveEngine, NewDrive};
use td_core::pc_folders::{PcFolder, PcFolderState, PcFolderView};
use td_core::storage::MemoryStorage;
use td_core::TdError;

struct World {
    dir: tempfile::TempDir,
    e: Arc<DriveEngine>,
    drive: String,
    telegram: MemoryStorage,
}

impl World {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Work")).unwrap();
        let e = DriveEngine::open(dir.path().join("data"), true).await.unwrap();
        let used = td_core::mount::used_letters();
        let letter = ('J'..='Z').map(String::from).find(|l| !used.contains(l)).unwrap();
        let made = e.create_drive(NewDrive {
            label: "Backup".into(),
            letter,
            ..Default::default()
        });
        Self {
            drive: made.await.unwrap().id,
            telegram: e.sandbox_storage().unwrap(),
            e,
            dir,
        }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("Work")
    }

    /// Writes a file that was last changed some minutes ago.
    fn put(&self, name: &str, data: &[u8], minutes_ago: u64) {
        let path = self.work().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        let time = SystemTime::now() - Duration::from_secs(minutes_ago * 60);
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(time).unwrap();
    }

    async fn add(&self, delete_too: bool) -> PcFolder {
        let (e, drive) = (&self.e, &self.drive);
        e.add_pc_folder(&self.work(), drive, Some("/PC/Work"), delete_too)
            .await
            .unwrap()
    }

    /// One round, and everything it found is on Telegram.
    async fn round(&self) -> PcFolderView {
        self.e.back_up_pc_folders().await;
        for _ in 0..500 {
            if self.e.pending_uploads().await.0 == 0 {
                return self.e.pc_folder_views().await.remove(0);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("uploads did not finish");
    }

    async fn stored(&self) -> Vec<String> {
        let rt = self.e.runtime(Some(&self.drive)).await.unwrap();
        let idx = rt.index.read().await;
        let files = idx.iter().filter(|n| !n.is_dir() && !n.path.starts_with("/.Trash"));
        let mut all: Vec<String> = files.map(|n| n.path.clone()).collect();
        all.sort();
        all
    }

    async fn versions(&self, path: &str) -> usize {
        let rt = self.e.runtime(Some(&self.drive)).await.unwrap();
        let n = rt.index.read().await.versions(path).len();
        n
    }

    async fn has(&self, path: &str) -> bool {
        let rt = self.e.runtime(Some(&self.drive)).await.unwrap();
        let there = rt.index.read().await.get(path).is_some();
        there
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_backed_up_and_only_changes_are_sent() {
    let w = World::new().await;
    w.put("plan.txt", b"first", 10);
    w.put("2026/Trip/a.jpg", b"picture", 20);
    w.put("2026/empty.txt", b"", 20);
    w.put("desktop.ini", b"x", 20);
    w.put("~$plan.docx", b"x", 20);
    std::fs::create_dir(w.work().join("Later")).unwrap();
    w.add(false).await;
    let v = w.round().await;
    assert_eq!((v.status.state, v.status.files), (PcFolderState::Done, 3));
    assert_eq!((v.status.done_files, v.status.left_out_count), (3, 0));
    let all = [
        "/PC/Work/2026/Trip/a.jpg",
        "/PC/Work/2026/empty.txt",
        "/PC/Work/plan.txt",
    ];
    assert_eq!(w.stored().await, all);
    assert!(w.has("/PC/Work/Later").await, "empty folders belong to the backup");

    let sent = w.telegram.blocks_received();
    let v = w.round().await;
    assert_eq!((v.status.todo_files, w.telegram.blocks_received()), (0, sent));

    // A changed file replaces the old one, which stays as an older version.
    w.put("plan.txt", b"second version", 5);
    assert_eq!(w.round().await.status.done_files, 1);
    assert_eq!(w.versions("/PC/Work/plan.txt").await, 1);
    // Back to the first one, several times: it must not be sent in every round from then on.
    for (data, age) in [(&b"first"[..], 10), (b"second version", 5), (b"first", 10)] {
        w.put("plan.txt", data, age);
        w.round().await;
    }
    assert_eq!(w.round().await.status.todo_files, 0);

    // Removing the backup and adding it again sends nothing.
    let id = w.e.pc_folder_views().await[0].folder.id.clone();
    w.e.remove_pc_folder(&id).unwrap();
    assert_eq!(w.stored().await, all);
    let sent = w.telegram.blocks_received();
    w.add(false).await;
    w.round().await;
    assert_eq!(w.telegram.blocks_received(), sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn moved_and_copied_files_are_not_sent_again() {
    let w = World::new().await;
    w.put("a/film.mkv", b"a long film", 30);
    w.put("a/other.mkv", b"other film!", 30); // same size and time, other content
    w.add(false).await;
    w.round().await;
    let sent = w.telegram.blocks_received();
    std::fs::rename(w.work().join("a"), w.work().join("b")).unwrap();
    std::fs::rename(w.work().join("b/film.mkv"), w.work().join("b/Film 2.mkv")).unwrap();
    w.round().await;
    assert_eq!(w.stored().await, ["/PC/Work/b/Film 2.mkv", "/PC/Work/b/other.mkv"]);
    assert!(!w.has("/PC/Work/a").await, "the empty folder is gone as well");
    let copied = std::fs::copy(w.work().join("b/Film 2.mkv"), w.work().join("copy.mkv"));
    assert_eq!(copied.unwrap(), 11);
    w.round().await;
    assert_eq!(w.stored().await.len(), 3);
    assert_eq!(w.telegram.blocks_received(), sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleted_files_stay_in_the_backup_unless_the_user_wants_it_otherwise() {
    let w = World::new().await;
    for n in ["a.txt", "b.txt", "old/c.txt"] {
        w.put(n, n.as_bytes(), 30);
    }
    let f = w.add(false).await;
    w.round().await;
    std::fs::remove_file(w.work().join("a.txt")).unwrap();
    w.round().await;
    assert_eq!(w.stored().await.len(), 3);

    w.e.change_pc_folder(&f.id, true, false).unwrap();
    // A file that did not come from this folder is never touched.
    let rt = w.e.runtime(Some(&w.drive)).await.unwrap();
    rt.move_or_copy("/PC/Work/b.txt", "/PC/Work/mine.txt", false, true)
        .await
        .unwrap();
    std::fs::remove_dir_all(w.work().join("old")).unwrap();
    w.round().await;
    let left = ["/PC/Work/a.txt", "/PC/Work/b.txt", "/PC/Work/mine.txt"];
    assert_eq!(w.stored().await, left);
    assert!(w.has("/.Trash/c.txt").await && !w.has("/PC/Work/old").await);

    // An empty folder or one that is gone is more likely a problem than a wish.
    std::fs::remove_file(w.work().join("b.txt")).unwrap();
    w.round().await;
    assert_eq!(w.stored().await, left);
    std::fs::remove_dir(w.work()).unwrap();
    assert_eq!(w.round().await.status.state, PcFolderState::Missing);
    assert_eq!(w.stored().await, left);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_user_deletes_on_the_drive_does_not_come_back() {
    let w = World::new().await;
    w.put("a.txt", b"a", 30);
    w.put("dir/b.txt", b"b", 30);
    w.add(false).await;
    w.round().await;
    w.e.delete_path(Some(&w.drive), "/PC/Work/a.txt").await.unwrap();
    w.e.delete_path(Some(&w.drive), "/PC/Work/dir/b.txt").await.unwrap();
    assert_eq!(w.round().await.status.todo_files, 0);
    assert!(w.stored().await.is_empty());
    // Until it changes.
    w.put("a.txt", b"new", 1);
    w.round().await;
    assert_eq!(w.stored().await, ["/PC/Work/a.txt"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_in_use_wait_and_do_not_stop_the_others() {
    let w = World::new().await;
    for n in ["a.txt", "b.txt", "c.txt"] {
        w.put(n, n.as_bytes(), 30);
    }
    w.put("fresh.txt", b"still being saved", 0);
    w.add(false).await;
    #[cfg(windows)]
    let lock = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut o = std::fs::File::options();
        o.read(true).share_mode(0).open(w.work().join("b.txt")).unwrap()
    };
    let v = w.round().await;
    assert_eq!(w.stored().await, ["/PC/Work/a.txt", "/PC/Work/c.txt"]);
    assert_eq!(v.status.left_out.len(), 1);
    assert_eq!(v.status.left_out[0].name, "b.txt");
    assert!(v.status.left_out[0].reason.contains("using this file"));
    drop(lock);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(w.round().await.status.left_out_count, 0);
    assert_eq!(w.stored().await.len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_becomes_a_folder_and_the_other_way_round() {
    let w = World::new().await;
    w.put("x", b"file", 30);
    w.put("y/inner.txt", b"inner", 30);
    w.add(true).await;
    w.round().await;
    std::fs::remove_file(w.work().join("x")).unwrap();
    std::fs::remove_dir_all(w.work().join("y")).unwrap();
    w.put("x/new.txt", b"new", 20);
    w.put("y", b"now a file", 20);
    w.round().await;
    w.round().await;
    let all = w.stored().await;
    assert!(all.contains(&"/PC/Work/x/new.txt".into()) && all.contains(&"/PC/Work/y".into()));
    assert!(all.iter().any(|p| p.ends_with("inner.txt")), "nothing is lost: {all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn unsuitable_folders_are_refused() {
    let w = World::new().await;
    let add = async |p: &Path, to: Option<&str>| w.e.add_pc_folder(p, &w.drive, to, false).await;
    let refused = |r: Result<PcFolder, TdError>| matches!(r, Err(TdError::InvalidInput(_)));
    assert!(refused(add(w.dir.path(), None).await), "holds the data of the app");
    assert!(refused(add(&w.dir.path().join("data/drives"), None).await));
    assert!(refused(add(&w.dir.path().join("nothing"), None).await));
    assert!(refused(add(w.work().ancestors().last().unwrap(), None).await));
    assert!(refused(add(&w.work(), Some("/")).await));
    let first = add(&w.work(), None).await.unwrap();
    assert!(first.target.ends_with("/Work") && first.target.matches('/').count() == 2);
    assert!(refused(add(&w.work(), None).await), "already backed up");
    std::fs::create_dir_all(w.work().join("inner")).unwrap();
    assert!(refused(add(&w.work().join("inner"), None).await));
    // Another folder with the same name gets its own place.
    std::fs::create_dir_all(w.dir.path().join("More/Work")).unwrap();
    let second = add(&w.dir.path().join("More/Work"), None).await.unwrap();
    assert_eq!(second.target, format!("{} 2", first.target));

    w.e.remove_drive(&w.drive, true).await.unwrap();
    assert!(w.e.config().pc_folders.is_empty(), "no backup without its drive");
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_noticed_at_once_and_pauses_are_respected() {
    let w = World::new().await;
    w.put("a.txt", b"a", 30);
    let f = w.add(false).await;
    w.e.start();
    let until = async |n: usize| {
        for _ in 0..300 {
            if w.stored().await.len() == n {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    };
    assert!(until(1).await);
    w.put("b.txt", b"b", 30);
    assert!(until(2).await, "Windows reports the new file");

    w.e.change_pc_folder(&f.id, false, true).unwrap();
    w.put("c.txt", b"c", 30);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(w.stored().await.len(), 2);
    w.e.change_pc_folder(&f.id, false, false).unwrap();
    assert!(until(3).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_others_have_put_into_the_backup_is_left_alone() {
    let w = World::new().await;
    let rt = w.e.runtime(Some(&w.drive)).await.unwrap();
    // On the drive before the backup: an empty folder, a folder with a file, and a plain file.
    for dir in ["/PC", "/PC/Work", "/PC/Work/Empty", "/PC/Work/Mine"] {
        rt.create_folder(dir).await.unwrap();
    }
    let write = async |path: &str| {
        let body = futures_util::stream::iter([Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"not from here"))]);
        rt.write_file(path, body, Some(13), Some(1_700_000_000_000))
            .await
            .unwrap();
    };
    write("/PC/Work/Mine/a.txt").await;
    write("/PC/Work/Notes").await;
    std::fs::create_dir(w.work().join("Empty")).unwrap();
    w.put("Mine", b"a file with the name of the folder", 30);
    w.put("Notes/inner.txt", b"a folder with the name of the file", 30);
    w.put("other.txt", b"fine", 30);
    w.add(true).await;
    let v = w.round().await;
    let all = ["/PC/Work/Mine/a.txt", "/PC/Work/Notes", "/PC/Work/other.txt"];
    assert_eq!(w.stored().await, all);
    let mut names: Vec<&str> = v.status.left_out.iter().map(|l| l.name.as_str()).collect();
    names.sort();
    assert_eq!((v.status.left_out_count, names), (2, vec!["Mine", "Notes"]));

    // Gone on the PC, but the folder on the drive was never made by the backup.
    std::fs::remove_dir(w.work().join("Empty")).unwrap();
    std::fs::remove_file(w.work().join("other.txt")).unwrap();
    w.round().await;
    assert!(w.has("/PC/Work/Empty").await && !w.has("/PC/Work/other.txt").await);
}
