//! Links to files: the real engine with a small stand-in for the service on Cloudflare.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::stream;
use serde_json::{json, Value};
use td_core::engine::{DriveEngine, NewDrive};
use td_core::index::{ChatRef, FilePart};
use td_core::sharing::{LinkSettings, SharedLink};
use td_core::storage::{MemoryStorage, StorageBackend};
use td_core::TdError;

const KEY: &str = "key";

#[derive(Clone, Default)]
struct Service(Arc<Mutex<BTreeMap<String, Value>>>, Arc<Mutex<BTreeMap<String, Value>>>);

impl Service {
    fn link(&self, token: &str) -> Value {
        self.0.lock().unwrap()[token].clone()
    }

    /// Files a visitor can open now.
    fn shown(&self, token: &str) -> Vec<(String, Vec<(String, i32)>)> {
        let l = self.link(token);
        let parts = |i: &Value| {
            let list = i["parts"].as_array().unwrap().iter();
            list.map(|p| (p["c"].as_str().unwrap().into(), p["m"].as_i64().unwrap() as i32))
                .collect()
        };
        let items = l["items"].as_array().unwrap().iter();
        items
            .map(|i| (i["path"].as_str().unwrap().into(), parts(i)))
            .filter(|i: &(String, Vec<_>)| !i.1.is_empty())
            .collect()
    }
}

fn known(h: &HeaderMap) -> bool {
    h.get("authorization").is_some_and(|v| v == &format!("Bearer {KEY}"))
}

async fn serve(s: Service) -> String {
    async fn state(State(s): State<Service>, h: HeaderMap) -> Response {
        if !known(&h) {
            return StatusCode::NOT_FOUND.into_response();
        }
        let g = s.0.lock().unwrap();
        let links: Vec<Value> = g
            .iter()
            .map(|(t, l)| {
                let items = l["items"].as_array().unwrap();
                let size: u64 = items.iter().map(|i| i["size"].as_u64().unwrap()).sum();
                let waits = |i: &&Value| i["size"] != 0 && i["parts"].as_array().unwrap().is_empty();
                let mut l = l.clone();
                l["token"] = json!(t);
                l["size"] = json!(size);
                l["files"] = json!(items.len());
                l["waiting"] = json!(items.iter().filter(waits).count());
                l
            })
            .collect();
        Json(json!({ "version": 1, "bot": "test_bot", "links": links })).into_response()
    }
    async fn write(
        State(s): State<Service>,
        UrlPath(t): UrlPath<String>,
        h: HeaderMap,
        Json(mut l): Json<Value>,
    ) -> StatusCode {
        assert!(known(&h));
        let mut g = s.0.lock().unwrap();
        let old = g.get(&t).cloned().unwrap_or_default();
        l["hasPassword"] = match l.get("password") {
            Some(p) => json!(!p.is_null()),
            None => json!(old["hasPassword"] == true),
        };
        for (k, v) in [("created", 1), ("opens", 0), ("downloads", 0)] {
            l[k] = old.get(k).cloned().unwrap_or(json!(v));
        }
        l["days"] = json!({});
        l["lastOpened"] = Value::Null;
        g.insert(t, l);
        StatusCode::NO_CONTENT
    }
    async fn offer(State(s): State<Service>, UrlPath(t): UrlPath<String>, Json(b): Json<Value>) {
        s.1.lock().unwrap().insert(t, b);
    }
    async fn offered(State(s): State<Service>, UrlPath(t): UrlPath<String>) -> Response {
        match s.1.lock().unwrap().get(&t) {
            Some(p) => Json(json!({ "offer": p["offer"] })).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }
    async fn answer(State(s): State<Service>, UrlPath(t): UrlPath<String>, Json(b): Json<Value>) {
        s.1.lock().unwrap().get_mut(&t).unwrap()["answer"] = b["answer"].clone();
    }
    async fn answered(State(s): State<Service>, UrlPath(t): UrlPath<String>) -> Json<Value> {
        Json(json!({ "answer": s.1.lock().unwrap()[&t]["answer"] }))
    }
    async fn ended(State(s): State<Service>, UrlPath(t): UrlPath<String>) {
        s.1.lock().unwrap().remove(&t);
    }
    async fn items(State(s): State<Service>, UrlPath(t): UrlPath<String>) -> Json<Value> {
        Json(s.link(&t)["items"].clone())
    }
    async fn remove(State(s): State<Service>, UrlPath(t): UrlPath<String>) -> StatusCode {
        s.0.lock().unwrap().remove(&t);
        StatusCode::NO_CONTENT
    }
    async fn used(State(s): State<Service>) -> Json<Value> {
        let tokens: Vec<String> = s.0.lock().unwrap().keys().cloned().collect();
        let all = tokens.iter().flat_map(|t| s.shown(t)).flat_map(|i| i.1);
        Json(all.map(|(c, m)| format!("{c}:{m}")).collect())
    }
    let app = Router::new()
        .route("/api/state", get(state))
        .route("/api/used", get(used))
        .route("/api/links/{t}", put(write).get(items).delete(remove))
        .route("/api/pair/{t}", put(offer).get(answered).delete(ended))
        .route("/pair/{t}", get(offered).put(answer))
        .with_state(s);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    url
}

struct World {
    _dir: tempfile::TempDir,
    e: Arc<DriveEngine>,
    drive: String,
    service: Service,
    telegram: MemoryStorage,
}

impl World {
    async fn new(passphrase: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::default();
        let url = serve(service.clone()).await;
        let e = DriveEngine::open(dir.path().into(), true).await.unwrap();
        let used = td_core::mount::used_letters();
        let letter = ('J'..='Z').map(String::from).find(|l| !used.contains(l)).unwrap();
        let p = e.create_drive(NewDrive {
            label: "Shared".into(),
            letter,
            passphrase: passphrase.map(Into::into),
            ..Default::default()
        });
        let drive = p.await.unwrap().id;
        e.connect_sharing(&url, KEY).await.unwrap();
        Self {
            _dir: dir,
            drive,
            service,
            telegram: e.sandbox_storage().unwrap(),
            e,
        }
    }

    async fn save(&self, path: &str, data: &'static [u8]) {
        let rt = self.e.runtime(Some(&self.drive)).await.unwrap();
        for (i, _) in path.match_indices('/').skip(1) {
            let _ = rt.create_folder(&path[..i]).await; // may exist
        }
        let body = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(data))]);
        rt.write_file(path, body, Some(data.len() as u64), None).await.unwrap();
    }

    async fn uploaded(&self) {
        for _ in 0..500 {
            if self.e.pending_uploads().await.0 == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("uploads did not finish");
    }

    async fn share(&self, path: &str, set: LinkSettings) -> Result<SharedLink, TdError> {
        let l = self.e.share(Some(&self.drive), path, set).await?;
        self.e.follow_files().await.unwrap();
        Ok(l)
    }

    async fn content(&self, copies: &[(String, i32)]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for (c, m) in copies {
            let part = FilePart {
                msg_id: *m,
                size: 0,
                chat: Some(ChatRef::channel(c.clone(), None, Some(1))),
                owned: true,
                encrypted: false,
                copy: None,
                sum: None,
            };
            out.extend(self.telegram.read_part_range(&part, 0, u64::MAX).await.ok()?);
        }
        Some(out)
    }

    /// The only file of a link as a visitor gets it.
    async fn file(&self, token: &str) -> (String, Vec<u8>, Vec<(String, i32)>) {
        let shown = self.service.shown(token);
        assert_eq!(shown.len(), 1, "{shown:?}");
        let (name, copies) = shown[0].clone();
        (name, self.content(&copies).await.expect("the copy exists"), copies)
    }
}

fn open() -> LinkSettings {
    LinkSettings {
        open: true,
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_follows_its_file() {
    let w = World::new(None).await;
    w.save("/Docs/plan.txt", b"first").await;
    w.uploaded().await;
    let sent = w.telegram.blocks_received();
    let l = w.share("/Docs/plan.txt", open()).await.unwrap();
    let (name, data, copies) = w.file(&l.token).await;
    assert_eq!((name.as_str(), &data[..]), ("plan.txt", &b"first"[..]));
    assert_eq!(w.telegram.blocks_received(), sent, "nothing is uploaded again");

    // Renamed and moved: the same address, the same copy.
    w.e.rename_path(Some(&w.drive), "/Docs/plan.txt", "/Docs/plan 2.txt")
        .await
        .unwrap();
    w.e.follow_files().await.unwrap();
    let (name, _, same) = w.file(&l.token).await;
    assert_eq!((name.as_str(), &same), ("plan 2.txt", &copies));

    // Edited: visitors see the old version until the new one is there.
    w.save("/Docs/plan 2.txt", b"second version").await;
    w.e.follow_files().await.unwrap();
    assert!(!w.service.shown(&l.token).is_empty());
    w.uploaded().await;
    w.e.follow_files().await.unwrap();
    let (_, data, now) = w.file(&l.token).await;
    assert_eq!(data, b"second version");
    assert!(w.content(&copies).await.is_none(), "the old copy is deleted");

    // Deleted, and then another file with that name.
    w.e.delete_path(Some(&w.drive), "/Docs/plan 2.txt").await.unwrap();
    w.e.follow_files().await.unwrap();
    assert!(w.service.shown(&l.token).is_empty());
    assert!(w.content(&now).await.is_none());
    w.save("/Docs/plan 2.txt", b"private").await;
    w.uploaded().await;
    w.e.follow_files().await.unwrap();
    assert!(
        w.service.shown(&l.token).is_empty(),
        "a new file is not shared by accident"
    );
    let all = w.e.shared_links().await.unwrap();
    assert!(all.len() == 1 && all[0].deleted);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_link_has_no_copies_and_opens_again_at_the_same_address() {
    let w = World::new(None).await;
    w.save("/a.txt", b"data").await;
    let early = w.share("/a.txt", open()).await.unwrap();
    w.uploaded().await;
    w.e.follow_files().await.unwrap();
    let (_, _, copies) = w.file(&early.token).await;

    let set = LinkSettings {
        password: Some("secret".into()),
        ..Default::default()
    };
    let closed = w.share("/a.txt", set).await.unwrap();
    assert!(closed.token == early.token && closed.has_password && !closed.open);
    assert!(w.content(&copies).await.is_none());
    let again = w.share("/a.txt", open()).await.unwrap();
    assert!(again.token == early.token && again.has_password);
    assert_eq!(w.file(&again.token).await.1, b"data");

    // An expired link needs no copies either.
    let soon = LinkSettings {
        expires: Some(td_core::util::now_ms() + 300),
        ..open()
    };
    w.e.change_link(&again.token, soon).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    w.e.follow_files().await.unwrap();
    assert!(w.service.shown(&again.token).is_empty());

    w.e.remove_link(&again.token).await.unwrap();
    assert!(w.e.shared_links().await.unwrap().is_empty());
    w.save("/a.txt", b"other").await;
    w.uploaded().await;
    assert_ne!(w.share("/a.txt", open()).await.unwrap().token, again.token);
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_files_are_shared_only_with_consent_and_then_readable() {
    let w = World::new(Some("correct horse")).await;
    w.save("/Trip/film.mp4", b"moving pictures").await;
    w.uploaded().await;
    let info = w.e.shareable(Some(&w.drive), "/Trip/film.mp4").await.unwrap();
    assert_eq!(info.encrypted_bytes, 15);
    assert!(w.share("/Trip/film.mp4", open()).await.is_err());
    let yes = LinkSettings { plain: true, ..open() };
    let l = w.share("/Trip/film.mp4", yes.clone()).await.unwrap();
    assert_eq!(w.file(&l.token).await.1, b"moving pictures");

    let sent = w.telegram.blocks_received();
    let folder = w.share("/Trip", yes).await.unwrap();
    assert_eq!(w.file(&folder.token).await.1, b"moving pictures");
    assert_eq!(
        w.telegram.blocks_received(),
        sent,
        "one readable copy is enough for two links"
    );
    let left = std::fs::read_dir(w._dir.path().join("sharing")).unwrap().count();
    assert_eq!(left, 0, "no decrypted file stays on this PC");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_link_shows_what_is_in_the_folder() {
    let w = World::new(None).await;
    w.save("/Trip/a.txt", b"one").await;
    w.save("/Trip/Day 2/b.txt", b"two").await;
    w.uploaded().await;
    let l = w.share("/Trip", open()).await.unwrap();
    let names = || w.service.shown(&l.token).into_iter().map(|i| i.0).collect::<Vec<_>>();
    assert_eq!(names(), ["a.txt", "Day 2/b.txt"]);
    w.save("/Trip/c.txt", b"three").await;
    w.uploaded().await;
    w.e.rename_path(Some(&w.drive), "/Trip", "/Journey").await.unwrap();
    w.e.delete_path(Some(&w.drive), "/Journey/a.txt").await.unwrap();
    w.e.follow_files().await.unwrap();
    let mut now = names();
    now.sort();
    assert_eq!(now, ["Day 2/b.txt", "c.txt"]);
    assert_eq!(w.service.link(&l.token)["name"], "Journey");
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_copies_are_made_again_and_other_pcs_find_the_service() {
    let w = World::new(None).await;
    w.save("/a.txt", b"data").await;
    w.uploaded().await;
    let l = w.share("/a.txt", open()).await.unwrap();
    let (_, _, copies) = w.file(&l.token).await;
    w.telegram.delete_message_remotely(&FilePart {
        msg_id: copies[0].1,
        size: 0,
        chat: Some(ChatRef::channel(copies[0].0.clone(), None, Some(1))),
        owned: true,
        encrypted: false,
        copy: None,
        sum: None,
    });
    w.e.clean_copies().await.unwrap();
    w.e.follow_files().await.unwrap();
    assert_eq!(w.file(&l.token).await.1, b"data");

    // The whole channel is gone.
    w.telegram.delete_channel_remotely(&copies[0].0);
    w.e.clean_copies().await.unwrap();
    w.save("/b.txt", b"more").await;
    w.uploaded().await;
    w.e.follow_files().await.unwrap();
    let b = w.share("/b.txt", open()).await.unwrap();
    assert_eq!(w.file(&b.token).await.1, b"more");

    // Forgets the service and finds it again through Telegram, as a second PC does.
    w.e.disconnect_sharing().unwrap();
    assert!(w.e.shared_links().await.unwrap().is_empty());
    let (url, key) = w.e.noted_service().await.unwrap().expect("the channel names it");
    assert!(
        !w.e.sharing_status().ready,
        "nothing is shared before the user connects it"
    );
    w.e.connect_sharing(&url, &key).await.unwrap();
    assert_eq!(w.e.shared_links().await.unwrap().len(), 2);
    assert!(w.e.discover_drives().await.unwrap().is_empty(), "it is not a drive");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_key_or_address_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let url = serve(Service::default()).await;
    let e = DriveEngine::open(Path::new(dir.path()).into(), true).await.unwrap();
    let wrong = e.connect_sharing(&url, "other").await;
    assert!(matches!(wrong, Err(TdError::PermissionDenied(_))));
    assert!(e.connect_sharing("http://example.com", KEY).await.is_err());
    assert!(e.connect_sharing("http://127.0.0.1:1", KEY).await.is_err());
    assert!(!e.sharing_status().ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_that_cannot_be_converted_stays_a_download() {
    let w = World::new(None).await;
    w.save("/old.avi", b"no film at all").await;
    w.uploaded().await;
    let info = w.e.shareable(Some(&w.drive), "/old.avi").await.unwrap();
    assert_eq!(info.convert_bytes, 14);
    let set = LinkSettings {
        playable: Some(true),
        ..open()
    };
    let l = w.share("/old.avi", set).await.unwrap();
    assert_eq!(w.file(&l.token).await.1, b"no film at all");
    assert!(w.e.convert_next().await, "tried once");
    assert!(!w.e.convert_next().await, "and not again");
    assert!(w.e.sharing_status().jobs.is_empty());
    let left = std::fs::read_dir(w._dir.path().join("sharing")).unwrap().count();
    assert_eq!(left, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_on_a_drive_of_another_pc_is_left_to_that_pc() {
    let w = World::new(None).await;
    w.save("/old.avi", b"film").await;
    w.uploaded().await;
    let set = LinkSettings {
        playable: Some(true),
        ..open()
    };
    w.share("/old.avi", set).await.unwrap();
    let (url, _) = w.e.noted_service().await.unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let other = DriveEngine::open(dir.path().into(), true).await.unwrap();
    other.connect_sharing(&url, KEY).await.unwrap();
    assert_eq!(other.shared_links().await.unwrap().len(), 1);
    assert!(other.convert_next().await, "looked at once");
    assert!(!other.convert_next().await, "and not all the time");
}

/// Server editions of Windows, as on build machines, come without the converter.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the media features of Windows"]
async fn films_get_a_copy_that_browsers_play() {
    let w = World::new(None).await;
    // Windows looks at the content, and this is an uncompressed sound of one second.
    let mut wav =
        b"RIFF\x24\xfa\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\0\x7d\0\0".to_vec();
    wav.resize(wav.len() + 32_000, 0);
    w.save("/old.wma", wav.leak()).await;
    w.uploaded().await;
    let set = LinkSettings {
        playable: Some(true),
        ..open()
    };
    let l = w.share("/old.wma", set).await.unwrap();
    assert!(w.e.convert_next().await);
    assert!(!w.e.convert_next().await, "done");
    let copy = w.service.link(&l.token)["items"][0]["playable"].clone();
    let parts = vec![(
        copy["parts"][0]["c"].as_str().unwrap().to_string(),
        copy["parts"][0]["m"].as_i64().unwrap() as i32,
    )];
    let film = w.content(&parts).await.expect("the film exists");
    assert_eq!(
        (film.len() as u64, &film[4..8]),
        (copy["size"].as_u64().unwrap(), &b"ftyp"[..])
    );

    // A new name keeps the film, and without the option it is deleted.
    w.e.rename_path(Some(&w.drive), "/old.wma", "/older.wma").await.unwrap();
    w.e.follow_files().await.unwrap();
    assert_eq!(w.service.link(&l.token)["items"][0]["playable"], copy);
    let off = LinkSettings {
        playable: Some(false),
        ..open()
    };
    w.e.change_link(&l.token, off).await.unwrap();
    w.e.follow_files().await.unwrap();
    assert!(w.service.link(&l.token)["items"][0]["playable"].is_null());
    assert!(w.content(&parts).await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn another_pc_gets_the_set_up_with_a_code() {
    let w = World::new(None).await;
    w.e.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    let p = w.e.offer_pairing().await.unwrap();
    let offer = w.service.1.lock().unwrap().values().next().unwrap().to_string();
    assert!(!offer.contains(&"ab".repeat(16)), "the service sees only locked data");

    let dir = tempfile::tempdir().unwrap();
    let new = DriveEngine::open(dir.path().into(), true).await.unwrap();
    assert!(new.join_pairing(&p.name, "AAAAA-AAAAA").await.is_err());
    new.join_pairing(&p.name, &p.code.to_lowercase()).await.unwrap();
    assert_eq!(new.snapshot().await.api_id, 4711);
    assert_eq!(new.config().known_drives.len(), 1);
    assert!(new.sharing_status().ready);
    for _ in 0..100 {
        if w.e.pairing().is_some_and(|p| p.done) && w.service.1.lock().unwrap().is_empty() {
            assert!(!new.is_joining());
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the other PC was not let in");
}
