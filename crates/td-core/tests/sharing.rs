//! Links to files: the real engine with a small stand-in for the service on Cloudflare.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::stream;
use serde_json::{json, Value};
use td_core::config::ThemeMode;
use td_core::engine::{DriveEngine, NewDrive, SettingsPatch};
use td_core::index::{ChatRef, FilePart};
use td_core::sharing::{LinkSettings, NameState, SharedLink};
use td_core::storage::{MemoryStorage, StorageBackend};
use td_core::TdError;
use tokio::sync::broadcast;

const KEY: &str = "key-of-the-tests";

#[derive(Clone, Default)]
struct Service(
    Arc<Mutex<BTreeMap<String, Value>>>,
    Arc<Mutex<BTreeMap<String, Value>>>,
    Arc<Mutex<Vec<Value>>>,
    Arc<Calls>,
);

/// Connections of PCs, if this service has them.
#[derive(Default)]
struct Calls {
    to: OnceLock<broadcast::Sender<&'static str>>,
    lists: AtomicU32,
    name: Mutex<Option<String>>,
    forgets_names: AtomicBool,
}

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
        s.3.lists.fetch_add(1, Relaxed);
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
        Json(json!({ "version": 1, "bot": "test_bot", "links": links, "name": *s.3.name.lock().unwrap(), "web": { "on": false } })).into_response()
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
    async fn name(State(s): State<Service>, h: HeaderMap, Json(b): Json<Value>) -> StatusCode {
        assert!(known(&h));
        if s.3.forgets_names.load(Relaxed) {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        *s.3.name.lock().unwrap() = b["name"].as_str().map(Into::into);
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
        s.3.to.get().map(|c| c.send("pair"));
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
    async fn progress(State(s): State<Service>, Json(b): Json<Value>) -> Json<Value> {
        s.2.lock().unwrap().push(b);
        Json(json!({ "watching": 1 }))
    }
    async fn owner(State(s): State<Service>, Json(b): Json<Value>) -> Json<Value> {
        s.1.lock().unwrap().insert("owner".into(), b);
        Json(json!({ "reachable": true }))
    }
    async fn kept(State(s): State<Service>) -> Json<Value> {
        let all = s.1.lock().unwrap();
        Json(json!({ "setup": all.get("owner").map(|o| o["setup"].clone()) }))
    }
    async fn send_code(State(s): State<Service>) -> StatusCode {
        match s.1.lock().unwrap().contains_key("owner") {
            true => StatusCode::NO_CONTENT,
            false => StatusCode::NOT_FOUND,
        }
    }
    async fn use_code(State(s): State<Service>, Json(b): Json<Value>) -> Response {
        match (b["code"] == "12345678", s.1.lock().unwrap().get("owner")) {
            (true, Some(o)) => Json(json!({ "key": KEY, "setup": o["setup"] })).into_response(),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }
    async fn visits(UrlPath(t): UrlPath<String>) -> Json<Value> {
        let seen = json!([{ "path": "a.txt", "opened": 1, "downloads": 2, "at": 5 }]);
        Json(
            json!([{ "id": t, "device": "d", "at": 1, "last": 9, "spent": 8, "here": true, "files": seen, "city": "Pune" }]),
        )
    }
    async fn used(State(s): State<Service>) -> Json<Value> {
        let tokens: Vec<String> = s.0.lock().unwrap().keys().cloned().collect();
        let all = tokens.iter().flat_map(|t| s.shown(t)).flat_map(|i| i.1);
        Json(all.map(|(c, m)| format!("{c}:{m}")).collect())
    }
    async fn live(State(s): State<Service>, h: HeaderMap, ws: WebSocketUpgrade) -> Response {
        let Some(mut calls) = s.3.to.get().map(|c| c.subscribe()).filter(|_| known(&h)) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        ws.on_upgrade(move |mut ws| async move {
            while let Ok(m) = calls.recv().await {
                if ws.send(Message::Text(m.into())).await.is_err() {
                    return;
                }
            }
        })
    }
    let app = Router::new()
        .route("/api/live", get(live))
        .route("/api/state", get(state))
        .route("/api/used", get(used))
        .route("/api/name", put(name))
        .route("/api/links/{t}", put(write).get(items).delete(remove))
        .route("/api/owner", put(owner).get(kept))
        .route("/login", post(send_code).put(use_code))
        .route("/api/links/{t}/progress", put(progress))
        .route("/api/links/{t}/visits", get(visits))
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

fn free_letter() -> String {
    let used = td_core::mount::used_letters();
    ('J'..='Z').map(String::from).find(|l| !used.contains(l)).unwrap()
}

impl World {
    async fn new(passphrase: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::default();
        let url = serve(service.clone()).await;
        let e = DriveEngine::open(dir.path().into(), true).await.unwrap();
        let letter = free_letter();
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

    /// Shares something that is not on a drive.
    async fn share_pc(&self, path: &Path, set: LinkSettings) -> Result<SharedLink, TdError> {
        self.e.share(Some(""), &path.to_string_lossy(), set).await
    }

    /// Waits for the work on links to files of this PC.
    async fn until(&self, what: &str, done: impl AsyncFn() -> bool) {
        for _ in 0..600 {
            self.e.follow_local_files().await;
            if done().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{what}");
    }

    /// Starts the work and waits until some blocks were sent.
    async fn begin(&self, blocks: u64) -> u64 {
        let (e, start) = (self.e.clone(), self.telegram.blocks_received());
        tokio::spawn(async move { e.follow_local_files().await });
        for _ in 0..800 {
            if self.telegram.blocks_received() >= start + blocks {
                return start;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("nothing was sent");
    }

    async fn shows(&self, token: &str, name: &str, data: &[u8]) {
        let there = async || match self.service.shown(token).into_iter().find(|i| i.0 == name) {
            Some((_, copies)) => self.content(&copies).await.as_deref() == Some(data),
            None => false,
        };
        self.until(&format!("{name} is not shown"), there).await;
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

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_pc_is_called_instead_of_asking() {
    let w = World::new(None).await;
    w.e.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    w.save("/a.txt", b"one").await;
    let l = w.e.share(Some(&w.drive), "/a.txt", open()).await.unwrap();
    let (call, _) = broadcast::channel(8);
    w.service.3.to.set(call.clone()).unwrap();
    let mut news = w.e.service_news();
    w.e.start();
    tokio::time::timeout(Duration::from_secs(10), news.changed())
        .await
        .expect("not connected")
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    // An open window looks every few seconds. That is answered here.
    assert_eq!(w.e.shared_links().await.unwrap().len(), 1);
    let lists = || w.service.3.lists.load(Relaxed);
    let before = lists();
    tokio::time::sleep(Duration::from_secs(4)).await;
    w.e.shared_links().await.unwrap();
    assert_eq!(lists(), before);

    // Another PC deletes the link.
    w.service.0.lock().unwrap().remove(&l.token);
    news.mark_unchanged();
    call.send("links").unwrap();
    news.changed().await.unwrap();
    assert!(w.e.shared_links().await.unwrap().is_empty());

    // The answer to a code arrives at once, and not when this PC would have asked.
    let p = w.e.offer_pairing().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let new = DriveEngine::open(dir.path().into(), true).await.unwrap();
    new.join_pairing(&p.name, &p.code).await.unwrap();
    for _ in 0..50 {
        if w.e.pairing().is_some_and(|p| p.done) {
            w.e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the other PC was not let in at once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_pc_signs_in_with_a_code_from_the_chat() {
    let w = World::new(None).await;
    w.e.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    let name = w.e.sharing_status().url.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let new = DriveEngine::open(dir.path().into(), true).await.unwrap();
    assert!(matches!(
        new.request_login_code(&name).await,
        Err(TdError::InvalidInput(_))
    ));
    w.e.tell_owner().await.unwrap();
    let kept = w.service.1.lock().unwrap()["owner"].to_string();
    assert!(!kept.contains(&"ab".repeat(16)), "the set-up is locked");

    new.request_login_code(&name).await.unwrap();
    assert!(new.join_pairing(&name, "0000 0000").await.is_err());
    new.join_pairing(&name, "1234 5678").await.unwrap();
    assert_eq!(new.snapshot().await.api_id, 4711);
    assert!(new.sharing_status().ready && !new.sharing_status().managed);
}

const TOKEN: &str = "token-of-cloudflare-with-some-length";

#[tokio::test(flavor = "multi_thread")]
async fn all_pcs_follow_the_service_to_a_new_address() {
    let w = World::new(None).await;
    w.save("/a.txt", b"one").await;
    w.uploaded().await;
    let l = w.share("/a.txt", open()).await.unwrap();
    let old = w.e.sharing_status().url.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let other = second_pc(&w, dir.path()).await;
    other.connect_sharing(&old, KEY).await.unwrap();
    assert!(!other.follow_address().await.unwrap(), "nothing has changed");

    // The same service under another name.
    let new = serve(w.service.clone()).await;
    w.e.move_service_to(&new).await.unwrap();
    assert_eq!(w.e.sharing_status().url.as_deref(), Some(&*new));
    let moved = w.e.shared_links().await.unwrap();
    assert_eq!((moved.len(), &moved[0].token), (1, &l.token));
    assert!(moved[0].url.starts_with(&new), "links show the new address");

    assert!(other.follow_address().await.unwrap());
    assert_eq!(other.sharing_status().url.as_deref(), Some(&*new));
    assert_eq!(other.shared_links().await.unwrap().len(), 1);
    assert!(!other.follow_address().await.unwrap());

    // A service with another key is a different one.
    other.connect_sharing(&old, KEY).await.unwrap();
    let chats = other.noted_service().await.unwrap().unwrap();
    assert_eq!(chats, (new.clone(), KEY.to_string()));
    other.shutdown().await;
}

/// Where each name leads, and the proof of its owner.
type Book = Arc<Mutex<BTreeMap<String, (String, String)>>>;

/// Gives out names like `share/names`, and says at once that they work.
async fn names() -> (String, Book) {
    async fn find(State(b): State<Book>, UrlPath(n): UrlPath<String>) -> Json<Value> {
        match b.lock().unwrap().get(&n) {
            Some((t, _)) => Json(json!({ "state": "taken", "target": format!("http://{t}") })),
            None => Json(json!({ "state": "free" })),
        }
    }
    async fn take(
        State(b): State<Book>,
        UrlPath(n): UrlPath<String>,
        Json(v): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let target = v["target"].as_str().unwrap().to_string();
        let front = v["front"].as_str().unwrap().to_string();
        assert_eq!(front.len(), 43);
        let mut b = b.lock().unwrap();
        if b.get(&n).is_some_and(|(t, f)| *t != target && *f != front) {
            return (StatusCode::CONFLICT, Json(json!({ "state": "taken" })));
        }
        b.retain(|_, (t, _)| *t != target);
        b.insert(n, (target, front));
        (StatusCode::OK, Json(json!({ "state": "yours" })))
    }
    async fn give_up(State(b): State<Book>, UrlPath(n): UrlPath<String>) -> Json<Value> {
        b.lock().unwrap().remove(&n);
        Json(json!({ "state": "free" }))
    }
    let book = Book::default();
    let app = Router::new()
        .route("/names/names/{n}", get(find).put(take).delete(give_up))
        .route("/{n}/name-check", get(|| async { StatusCode::NO_CONTENT }))
        .with_state(book.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = format!("http://{}/{{}}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (place, book)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_of_ones_own_is_in_every_address() {
    let w = World::new(None).await;
    let (place, book) = names().await;
    w.e.use_names_at(&place);
    let shown = |name: &str| Some(place.replace("{}", name));
    w.save("/a.txt", b"one").await;
    w.uploaded().await;
    let l = w.share("/a.txt", open()).await.unwrap();
    let base = w.e.sharing_status().url.unwrap();
    assert!(l.url.starts_with(&base));

    let other = || ("elsewhere".to_string(), "other".to_string());
    book.lock().unwrap().insert("bert".into(), other());
    assert_eq!(w.e.check_name("bert").await.unwrap(), NameState::Taken);
    assert_eq!(w.e.check_name("a_b").await.unwrap(), NameState::Invalid);
    assert_eq!(w.e.check_name("anna").await.unwrap(), NameState::Free);
    assert!(matches!(w.e.take_name("bert").await, Err(TdError::AlreadyExists(_))));
    assert_eq!(w.e.sharing_status().name, None);

    assert!(w.e.take_name("anna").await.unwrap());
    assert_eq!(w.e.check_name("anna").await.unwrap(), NameState::Yours);
    let s = w.e.sharing_status();
    assert_eq!((s.name.as_deref(), s.url), (Some("anna"), shown("anna")));
    let links = w.e.shared_links().await.unwrap();
    assert_eq!(links[0].url, format!("{}/s/{}", shown("anna").unwrap(), l.token));

    // Another PC needs only the name, and then shows the same address.
    w.e.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    let p = w.e.offer_pairing().await.unwrap();
    assert_eq!(p.name, "anna");
    let dir = tempfile::tempdir().unwrap();
    let new = DriveEngine::open(dir.path().into(), true).await.unwrap();
    new.use_names_at(&place);
    new.join_pairing("Anna ", &p.code).await.unwrap();
    assert_eq!(new.shared_links().await.unwrap()[0].url, links[0].url);
    w.e.tell_owner().await.unwrap();
    new.request_login_code("anna").await.unwrap();

    // The service moves. Its name then leads to the new place.
    let moved = serve(w.service.clone()).await;
    w.e.move_service_to(&moved).await.unwrap();
    assert_eq!(book.lock().unwrap()["anna"].0, moved.replace("http://", ""));
    assert_eq!(w.e.sharing_status().url, shown("anna"));

    // Another PC has changed it, and then it is given up.
    *w.service.3.name.lock().unwrap() = Some("anna-2".into());
    w.e.confirm_name().await.unwrap();
    assert_eq!(w.e.sharing_status().url, shown("anna-2"));
    w.e.give_up_name().await.unwrap();
    assert_eq!(w.e.sharing_status().url, Some(moved));
    assert_eq!(*w.service.3.name.lock().unwrap(), None);
    assert!(!book.lock().unwrap().contains_key("anna-2"));

    // Somebody else got it while the service was away.
    w.e.take_name("anna").await.unwrap();
    book.lock().unwrap().insert("anna".into(), other());
    w.e.confirm_name().await.unwrap();
    assert_eq!(w.e.sharing_status().name, None);

    // The name is taken, but the service does not hear of it. That is made good later.
    w.service.3.forgets_names.store(true, Relaxed);
    assert!(w.e.take_name("carla").await.is_err());
    assert!(book.lock().unwrap().contains_key("carla"));
    assert_eq!(w.e.sharing_status().name, None);
    w.service.3.forgets_names.store(false, Relaxed);
    w.e.confirm_name().await.unwrap();
    assert_eq!(w.e.sharing_status().url, shown("carla"));
    assert_eq!(w.service.3.name.lock().unwrap().as_deref(), Some("carla"));

    // The same, but another PC of the user has chosen a name before this one looks again.
    w.service.3.forgets_names.store(true, Relaxed);
    assert!(w.e.take_name("dora").await.is_err());
    w.service.3.forgets_names.store(false, Relaxed);
    *w.service.3.name.lock().unwrap() = Some("emma".into());
    w.e.confirm_name().await.unwrap();
    assert_eq!(w.e.sharing_status().url, shown("emma"));
    assert_eq!(w.service.3.name.lock().unwrap().as_deref(), Some("emma"));
}

/// Another PC of the same user, which is a second engine at the same Telegram.
async fn second_pc(w: &World, dir: &Path) -> Arc<DriveEngine> {
    DriveEngine::open_on(dir.into(), Some(w.telegram.clone()))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_name_reaches_a_link_soon_with_two_pcs() {
    let w = World::new(None).await;
    w.save("/old name.txt", b"text").await;
    w.uploaded().await;
    let rt = w.e.runtime(Some(&w.drive)).await.unwrap();
    rt.sync_index().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let other = second_pc(&w, dir.path()).await;
    let n = NewDrive {
        label: "Shared".into(),
        letter: free_letter(),
        ..Default::default()
    };
    let there = other.restore_drive(&rt.profile().marker_tag, n).await.unwrap().id;
    let there = other.runtime(Some(&there)).await.unwrap();
    other.rename_path(None, "/old name.txt", "/between.txt").await.unwrap();
    there.sync_index().await.unwrap();
    rt.sync_index().await.unwrap();
    assert!(rt.other_pc_active());
    let l = w.share("/between.txt", open()).await.unwrap();

    w.e.rename_path(Some(&w.drive), "/between.txt", "/new name.txt")
        .await
        .unwrap();
    let t = std::time::Instant::now();
    while w.service.link(&l.token)["name"] != "new name.txt" {
        assert!(t.elapsed() < Duration::from_secs(45), "the link has the old name");
        w.e.follow_files().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pc_that_lags_behind_leaves_links_alone() {
    let w = World::new(None).await;
    w.save("/old.txt", b"old").await;
    w.uploaded().await;
    let rt = w.e.runtime(Some(&w.drive)).await.unwrap();
    rt.sync_index().await.unwrap();

    let dir = tempfile::tempdir().unwrap();
    let other = second_pc(&w, dir.path()).await;
    let tag = rt.profile().marker_tag;
    let n = NewDrive {
        label: "Shared".into(),
        letter: free_letter(),
        ..Default::default()
    };
    let there = other.restore_drive(&tag, n).await.unwrap().id;
    let url = w.e.sharing_status().url.unwrap();
    other.connect_sharing(&url, KEY).await.unwrap();

    // A new file, which the other PC has not heard of.
    w.save("/new.txt", b"first").await;
    w.uploaded().await;
    let l = w.share("/new.txt", open()).await.unwrap();
    other.shared_links().await.unwrap();
    other.follow_files().await.unwrap();
    assert_eq!(w.file(&l.token).await.1, b"first");

    // The same with other content, while this PC knows that there is another one.
    rt.sync_index().await.unwrap();
    other.create_folder(Some(&there), "/Theirs").await.unwrap();
    other.runtime(Some(&there)).await.unwrap().sync_index().await.unwrap();
    rt.sync_index().await.unwrap();
    assert!(rt.other_pc_active());
    w.save("/new.txt", b"second").await;
    w.uploaded().await;
    // It waits for a calm moment first, and then tells the other PC before the link changes.
    let t = std::time::Instant::now();
    while w.file(&l.token).await.1 != b"second" {
        assert!(t.elapsed() < Duration::from_secs(45), "the link has the old content");
        w.e.follow_files().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    other.shared_links().await.unwrap();
    other.follow_files().await.unwrap();
    assert_eq!(w.file(&l.token).await.1, b"second");

    // What the other PC does itself counts at once.
    let theirs = other.runtime(Some(&there)).await.unwrap();
    rt.sync_index().await.unwrap();
    theirs.sync_index().await.unwrap();
    other.delete_path(Some(&there), "/new.txt").await.unwrap();
    theirs.sync_index().await.unwrap();
    other.follow_files().await.unwrap();
    assert!(w.service.shown(&l.token).is_empty(), "the file was deleted");
    other.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_sign_in_brings_everything_back() {
    let w = World::new(Some("correct horse")).await;
    w.e.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    w.e.update_settings(SettingsPatch {
        theme: Some(ThemeMode::Dark),
        ..Default::default()
    })
    .unwrap();
    w.save("/a.txt", b"secret").await;
    w.uploaded().await;
    w.e.sync_now(None).await.unwrap();
    w.e.tell_owner().await.unwrap();

    // Without a token for Cloudflare nothing is shared, and nobody was asked about the keys.
    let d = tempfile::tempdir().unwrap();
    let new = second_pc(&w, d.path()).await;
    assert!(
        new.follow_account(true).await.unwrap().is_empty(),
        "its passphrase is missing"
    );
    assert_eq!(new.config().theme, ThemeMode::Dark);
    assert!(!new.sharing_status().ready);

    w.e.keep_cloudflare(TOKEN, "1.0.0").unwrap();
    w.e.update_settings(SettingsPatch {
        keep_keys: Some(true),
        ..Default::default()
    })
    .unwrap();
    w.e.tell_owner().await.unwrap();
    let kept = w.service.1.lock().unwrap()["owner"].to_string();
    assert!(!kept.contains(TOKEN), "the service sees only locked data");

    let d = tempfile::tempdir().unwrap();
    let new = second_pc(&w, d.path()).await;
    let added = new.follow_account(true).await.unwrap();
    assert_eq!(added.len(), 1);
    assert!(added[0].encryption_enabled, "nobody had to type the passphrase");
    assert_eq!(new.list_folder(None, "/").await.unwrap()[0].path, "/a.txt");
    assert!(new.sharing_status().ready && new.sharing_status().managed);
    assert!(new.config().keep_keys.on);
    let raw = std::fs::read_to_string(d.path().join("config.json")).unwrap();
    assert!(!raw.contains(TOKEN) && !raw.contains("drive_keys"));

    // The second PC has no token of its own, and the one of the first PC stays.
    new.disconnect_sharing().unwrap();
    let url = w.e.sharing_status().url.unwrap();
    new.connect_sharing(&url, KEY).await.unwrap();
    new.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    new.tell_owner().await.unwrap();
    let d = tempfile::tempdir().unwrap();
    let third = second_pc(&w, d.path()).await;
    assert!(third.bring_back_setup().await.unwrap());
    assert!(third.sharing_status().managed);

    // Switched off on one PC, the keys are gone for all.
    new.update_settings(SettingsPatch {
        keep_keys: Some(false),
        ..Default::default()
    })
    .unwrap();
    new.tell_owner().await.unwrap();
    w.e.tell_owner().await.unwrap();
    assert!(!w.e.config().keep_keys.on);
    let d = tempfile::tempdir().unwrap();
    let fourth = second_pc(&w, d.path()).await;
    assert!(fourth.follow_account(true).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setup_file_opens_encrypted_drives() {
    let w = World::new(Some("correct horse")).await;
    w.e.set_credentials(4711, &"ab".repeat(16)).await.unwrap();
    w.save("/a.txt", b"secret").await;
    w.uploaded().await;
    w.e.sync_now(None).await.unwrap();
    let file = w.e.export_setup("password of the file").await.unwrap();

    let d = tempfile::tempdir().unwrap();
    let new = second_pc(&w, d.path()).await;
    assert!(new.import_setup(&file, "another password").await.is_err());
    new.import_setup(&file, "password of the file").await.unwrap();
    assert_eq!(new.follow_account(true).await.unwrap().len(), 1);
    assert_eq!(new.list_folder(None, "/").await.unwrap()[0].path, "/a.txt");
}

/// A file that was not changed just now, so that nothing waits for it.
fn put_file(path: &Path, data: &[u8], age: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_outside_the_drives_is_shared_at_once_and_opens_when_it_is_sent() {
    let w = World::new(None).await;
    let pc = tempfile::tempdir().unwrap();
    let file = pc.path().join("film.mkv");
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
    put_file(&file, &big, 60);
    w.telegram.set_block_delay(Duration::from_millis(40));
    let l = w.share_pc(&file, open()).await.unwrap();
    assert!(l.here && l.pc.is_some() && l.drive_id.is_none() && l.waiting == 1);
    assert!(w.service.shown(&l.token).is_empty(), "the link exists before the file");
    w.shows(&l.token, "film.mkv", &big).await;
    let told = w.service.2.lock().unwrap().clone();
    assert!(told.iter().any(|p| p["path"] == "film.mkv" && p["total"] == 5_000_000));
    let info = w.e.shareable(Some(""), &file.to_string_lossy()).await.unwrap();
    assert_eq!(info.link.unwrap().token, l.token);

    // Changed: the same address, and the old copy goes.
    let (_, _, old) = w.file(&l.token).await;
    put_file(&file, b"new cut", 30);
    w.shows(&l.token, "film.mkv", b"new cut").await;
    w.until("the old copy stays", async || w.content(&old).await.is_none())
        .await;

    // Deleted: visitors keep the last version. A new file with that name is not shared by accident.
    std::fs::remove_file(&file).unwrap();
    w.until("not noticed", async || w.e.shared_links().await.unwrap()[0].deleted)
        .await;
    assert_eq!(w.file(&l.token).await.1, b"new cut");
    put_file(&file, b"private", 20);
    w.until("no problem shown", async || {
        w.e.shared_links().await.unwrap()[0].problem.is_some()
    })
    .await;
    assert_eq!(w.file(&l.token).await.1, b"new cut");
    w.share_pc(&file, open()).await.unwrap();
    w.shows(&l.token, "film.mkv", b"private").await;

    let visits = w.e.link_visits(&l.token).await.unwrap();
    assert_eq!(
        (visits[0].city.as_deref(), visits[0].files[0].downloads),
        (Some("Pune"), 2)
    );
    assert!(w.e.link_visits("unknown").await.is_err());

    let (_, _, last) = w.file(&l.token).await;
    w.e.remove_link(&l.token).await.unwrap();
    assert!(w.content(&last).await.is_none());
    assert!(file.exists(), "the file itself is not touched");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_outside_the_drives_is_followed() {
    let w = World::new(None).await;
    let pc = tempfile::tempdir().unwrap();
    let dir = pc.path().join("Trip");
    for (f, d) in [
        ("a.txt", "one"),
        ("Day 2/b.txt", "two"),
        ("desktop.ini", "x"),
        ("empty", ""),
    ] {
        put_file(&dir.join(f), d.as_bytes(), 60);
    }
    let l = w.share_pc(&dir, open()).await.unwrap();
    assert_eq!((l.files, l.waiting), (3, 2));
    w.shows(&l.token, "a.txt", b"one").await;
    w.shows(&l.token, "Day 2/b.txt", b"two").await;
    let sent = w.telegram.blocks_received();
    std::fs::create_dir(dir.join("Later")).unwrap();
    std::fs::rename(dir.join("a.txt"), dir.join("Later/a.txt")).unwrap();
    w.shows(&l.token, "Later/a.txt", b"one").await;
    assert_eq!(w.telegram.blocks_received(), sent, "a moved file is not sent again");
    std::fs::remove_file(dir.join("Day 2/b.txt")).unwrap();
    std::fs::write(dir.join("now.txt"), "just saved").unwrap();
    w.shows(&l.token, "now.txt", b"just saved").await;
    let names: Vec<String> = w.service.shown(&l.token).into_iter().map(|i| i.0).collect();
    assert!(!names.contains(&"Day 2/b.txt".to_string()), "{names:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_a_file_survives_pauses_errors_and_a_deleted_channel() {
    let w = World::new(None).await;
    let pc = tempfile::tempdir().unwrap();
    let file = pc.path().join("big.bin");
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i % 249) as u8).collect();
    put_file(&file, &big, 60);
    w.telegram.set_block_delay(Duration::from_millis(20));
    let l = w.share_pc(&file, open()).await.unwrap();
    let start = w.begin(5).await;
    // Other settings do not stop it.
    assert_eq!(w.share_pc(&file, open()).await.unwrap().token, l.token);
    w.shows(&l.token, "big.bin", &big).await;
    let blocks = (big.len() as u64).div_ceil(512 * 1024);
    assert_eq!(
        w.telegram.blocks_received() - start,
        blocks,
        "every block was sent once"
    );

    let second = pc.path().join("second.bin");
    put_file(&second, &big, 60);
    let s = w.share_pc(&second, open()).await.unwrap();
    let start = w.begin(5).await;
    w.e.pause_uploads(true).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let held = w.telegram.blocks_received();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(held > start && held < start + blocks, "{held} of {start} + {blocks}");
    assert_eq!(w.telegram.blocks_received(), held, "nothing is sent while paused");
    assert!(w.e.shared_links().await.unwrap().iter().all(|l| l.problem.is_none()));
    w.e.pause_uploads(false).await;
    w.shows(&s.token, "second.bin", &big).await;
    assert!(
        w.telegram.blocks_received() <= start + blocks + 1,
        "it goes on where it stopped"
    );

    // The channel is deleted on Telegram: a new one is made.
    let (_, _, copies) = {
        let (n, c) = w.service.shown(&s.token)[0].clone();
        (n, (), c)
    };
    w.telegram.delete_channel_remotely(&copies[0].0);
    let third = pc.path().join("third.txt");
    put_file(&third, b"third", 60);
    let t = w.share_pc(&third, open()).await.unwrap();
    w.shows(&t.token, "third.txt", b"third").await;
    w.e.follow_files().await.unwrap();
    w.shows(&s.token, "second.bin", &big).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_must_not_be_shared_is_refused() {
    let w = World::new(None).await;
    for p in [
        w._dir.path(),
        &w._dir.path().join("sharing"),
        Path::new("C:\\"),
        Path::new("a.txt"),
    ] {
        assert!(w.share_pc(p, open()).await.is_err(), "{p:?}");
    }
    let pc = tempfile::tempdir().unwrap();
    let none = w.share_pc(&pc.path().join("none.txt"), open()).await;
    assert!(matches!(none, Err(TdError::NotFound(_))));

    // An ended link is emptied, also while its file is being sent.
    let file = pc.path().join("a.bin");
    put_file(&file, &vec![7; 20_000_000], 60);
    w.telegram.set_block_delay(Duration::from_millis(30));
    let l = w.share_pc(&file, open()).await.unwrap();
    w.begin(3).await;
    w.share_pc(&file, LinkSettings::default()).await.unwrap();
    w.telegram.set_block_delay(Duration::from_millis(0));
    for _ in 0..20 {
        w.e.follow_local_files().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(w.service.shown(&l.token).is_empty());
    let left = std::fs::read_to_string(w._dir.path().join("sharing-uploads.json"));
    assert_eq!(left.unwrap(), "{}", "nothing is kept of a closed link");
    w.share_pc(&file, open()).await.unwrap();
    w.shows(&l.token, "a.bin", &vec![7; 20_000_000]).await;
}
