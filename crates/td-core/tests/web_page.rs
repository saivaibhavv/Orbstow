//! The web page with all files: the real engine with a small stand-in for the service on Cloudflare.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use td_core::engine::{DriveEngine, NewDrive};
use td_core::index::ChatRef;
use td_core::storage::{MemoryStorage, StorageBackend};

const KEY: &str = "key-of-the-tests";
const TIME: i64 = 1_700_000_000_000;

#[derive(Default)]
struct Page {
    password: Option<String>,
    active: bool,
    drives: BTreeMap<String, Value>,
    bodies: BTreeMap<String, Value>,
    /// Changes made on the page, as they wait for a PC.
    ops: Vec<(u64, Value)>,
    /// Does not notice that a PC has carried out something.
    forgetful: bool,
    closing: bool,
    failed: Vec<String>,
    puts: u32,
    polls: u32,
    /// Connections of PCs, if this service has them.
    live: Option<tokio::sync::broadcast::Sender<&'static str>>,
}

type Service = Arc<Mutex<Page>>;

async fn serve(s: Service) -> String {
    async fn state(State(s): State<Service>) -> Json<Value> {
        let on = s.lock().unwrap().password.is_some();
        Json(json!({ "version": 1, "bot": "test_bot", "links": [], "web": { "on": on } }))
    }
    async fn on(State(s): State<Service>, Json(b): Json<Value>) -> StatusCode {
        s.lock().unwrap().password = b["password"].as_str().map(Into::into);
        StatusCode::NO_CONTENT
    }
    async fn off(State(s): State<Service>) -> StatusCode {
        let mut s = s.lock().unwrap();
        (s.password, s.closing) = (None, true);
        close(&mut s);
        StatusCode::NO_CONTENT
    }
    /// Changes that are not in the drives yet stay.
    fn close(s: &mut Page) {
        if s.ops.is_empty() {
            let live = s.live.take();
            *s = Page {
                live,
                ..Page::default()
            };
        }
    }
    async fn done(State(s): State<Service>, Json(b): Json<Value>) -> StatusCode {
        let mut s = s.lock().unwrap();
        assert!(s.closing);
        s.ops.retain(|(id, _)| *id > b["op"].as_u64().unwrap());
        close(&mut s);
        StatusCode::NO_CONTENT
    }
    async fn poll(State(s): State<Service>, Json(b): Json<Value>) -> Json<Value> {
        let mut s = s.lock().unwrap();
        s.polls += 1;
        let known = b["drives"].as_array().unwrap().iter();
        let drives: serde_json::Map<String, Value> = known
            .filter_map(|t| {
                let tag = t.as_str().unwrap();
                let d = s.drives.get(tag)?;
                // Not more at once.
                let ops: Vec<Value> = s.ops.iter().take(200).map(|(id, op)| json!([id, op])).collect();
                let state = json!({ "at": d["at"], "op": d["op"], "sum": d["sum"], "rooms": d["rooms"], "ops": ops });
                Some((tag.to_string(), state))
            })
            .collect();
        Json(
            json!({ "on": s.password.is_some(), "closing": s.closing, "bot": "test_bot", "active": s.active, "waiting": !s.ops.is_empty(), "drives": drives }),
        )
    }
    async fn bodies(State(s): State<Service>, Json(b): Json<BTreeMap<String, Value>>) -> StatusCode {
        s.lock().unwrap().bodies.extend(b);
        StatusCode::NO_CONTENT
    }
    async fn drive(State(s): State<Service>, UrlPath(tag): UrlPath<String>, Json(d): Json<Value>) -> Json<Value> {
        let mut s = s.lock().unwrap();
        let age = |d: &Value| (d["at"].as_i64().unwrap(), d["op"].as_u64().unwrap());
        if s.drives.get(&tag).is_some_and(|old| age(&d) < age(old)) {
            return Json(json!({ "stale": true }));
        }
        let hashes = d["dirs"].as_object().unwrap().values();
        let need: Vec<Value> = hashes
            .filter(|h| !s.bodies.contains_key(h.as_str().unwrap()))
            .cloned()
            .collect();
        if need.is_empty() {
            let done = d["op"].as_u64().unwrap();
            if !s.forgetful {
                s.ops.retain(|(id, _)| *id > done);
            }
            let failed = d["failed"].as_array().unwrap().iter();
            let failed: Vec<String> = failed.map(|f| f[1].as_str().unwrap().to_string()).collect();
            s.failed.extend(failed);
            s.puts += 1;
            s.drives.insert(tag, d);
        }
        Json(json!({ "need": need }))
    }
    async fn live(State(s): State<Service>, ws: WebSocketUpgrade) -> Response {
        let Some(mut news) = s.lock().unwrap().live.as_ref().map(|l| l.subscribe()) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        ws.on_upgrade(move |mut ws| async move {
            while let Ok(m) = news.recv().await {
                if m == "end" || ws.send(Message::Text(m.into())).await.is_err() {
                    return;
                }
            }
        })
    }
    let app = Router::new()
        .route("/api/web/live", get(live))
        .route("/api/state", get(state))
        .route("/api/web", put(on).delete(off))
        .route("/api/web/poll", post(poll))
        .route("/api/web/done", put(done))
        .route("/api/web/bodies", put(bodies))
        .route("/api/web/drives/{tag}", put(drive))
        .with_state(s);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    url
}

struct World {
    _dir: tempfile::TempDir,
    url: String,
    e: Arc<DriveEngine>,
    drive: String,
    tag: String,
    page: Service,
    telegram: MemoryStorage,
}

impl World {
    async fn new(passphrase: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let page = Service::default();
        let url = serve(page.clone()).await;
        let e = DriveEngine::open(dir.path().into(), true).await.unwrap();
        let p = e.create_drive(NewDrive {
            label: "My Files".into(),
            letter: free_letter(&[]),
            passphrase: passphrase.map(Into::into),
            ..Default::default()
        });
        let p = p.await.unwrap();
        e.connect_sharing(&url, KEY).await.unwrap();
        assert_eq!(e.sharing_status().web, Some(false));
        e.set_web_password("correct horse").await.unwrap();
        page.lock().unwrap().active = true;
        Self {
            _dir: dir,
            url,
            drive: p.id,
            tag: p.marker_tag,
            page,
            telegram: e.sandbox_storage().unwrap(),
            e,
        }
    }

    async fn save(&self, path: &str, data: &'static [u8]) {
        let rt = self.e.runtime(Some(&self.drive)).await.unwrap();
        rt.set_test_timing();
        for (i, _) in path.match_indices('/').skip(1) {
            let _ = rt.create_folder(&path[..i]).await; // may exist
        }
        let body = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(data))]);
        rt.write_file(path, body, Some(data.len() as u64), Some(TIME))
            .await
            .unwrap();
        for _ in 0..500 {
            if self.e.pending_uploads().await.0 == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("uploads did not finish");
    }

    /// Lets the engine look at the page until it shows what is expected.
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        for _ in 0..200 {
            self.e.follow_web().await.unwrap();
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: {:#}", self.page.lock().unwrap().drives[&self.tag]);
    }

    fn folder(&self, key: &str) -> Value {
        let s = self.page.lock().unwrap();
        let Some(d) = s.drives.get(&self.tag) else {
            return Value::Null;
        };
        d["dirs"][key].as_str().map_or(Value::Null, |h| s.bodies[h].clone())
    }

    fn names(&self, key: &str) -> Vec<String> {
        let f = self.folder(key);
        let of = |k: &str| f[k].as_array().cloned().unwrap_or_default();
        let all = of("d").into_iter().chain(of("f"));
        let names = all.map(|n| n[0].as_str().unwrap().to_string());
        names.filter(|n| n != ".Trash").collect() // the service does not show it there
    }

    fn room(&self, key: &str) -> Option<String> {
        let s = self.page.lock().unwrap();
        s.drives[&self.tag]["rooms"][key].as_str().map(Into::into)
    }

    /// Changes on the page, and waits until a PC has carried them out.
    async fn change(&self, ops: impl IntoIterator<Item = Value>) {
        {
            let mut s = self.page.lock().unwrap();
            let last = s.drives[&self.tag]["op"].as_u64().unwrap();
            s.ops.extend(ops.into_iter().zip(last + 1..).map(|(op, id)| (id, op)));
        }
        self.until("the changes were not made", || self.page.lock().unwrap().ops.is_empty())
            .await;
    }

    /// The bot posts a file, as it does for an upload on the page.
    async fn posted(&self, room: &str, data: &'static [u8]) -> Value {
        let chat = ChatRef::channel(room, None, None);
        let m = self
            .telegram
            .upload_bytes(&chat, "x", Bytes::from_static(data), "td|v2|");
        json!([{ "c": room, "m": m.await.unwrap(), "size": data.len() }])
    }

    async fn read(&self, path: &str) -> Option<Vec<u8>> {
        let rt = self.e.runtime(Some(&self.drive)).await.unwrap();
        let node = rt.index.read().await.get(path).cloned()?;
        let mut s = rt.read(&node, 0, node.size).await.unwrap();
        let mut out = Vec::new();
        while let Some(b) = s.next().await {
            out.extend(b.unwrap());
        }
        Some(out)
    }
}

fn free_letter(not: &[String]) -> String {
    let used = td_core::mount::used_letters();
    let mut all = ('J'..='Z').map(String::from);
    all.find(|l| !used.contains(l) && !not.contains(l)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_shows_a_drive_as_it_is_now() {
    let w = World::new(None).await;
    w.save("/Photos/Goa/a.jpg", b"picture").await;
    w.save("/note.txt", b"first").await;
    w.until("no list", || w.names("/") == ["Photos", "note.txt"]).await;
    assert_eq!(w.names("/photos/goa"), ["a.jpg"]);
    let line = w.folder("/photos/goa")["f"][0].clone();
    assert_eq!((&line[1], &line[2]), (&json!(7), &json!(TIME)));
    assert_eq!(line[3][0][0].as_str(), w.room("/photos").as_deref(), "{line}");
    assert!(w.room("/").is_some());

    // Nothing is sent again without a change.
    let puts = w.page.lock().unwrap().puts;
    for _ in 0..3 {
        w.e.follow_web().await.unwrap();
    }
    assert_eq!(w.page.lock().unwrap().puts, puts);

    // While somebody looks at the page, it follows at once and not with the next backup.
    w.save("/note.txt", b"second version").await;
    w.e.create_folder(Some(&w.drive), "/New").await.unwrap();
    w.until("not up to date", || w.names("/") == ["New", "Photos", "note.txt"])
        .await;
    assert_eq!(w.folder("/")["f"][0][1], 14);

    // Older versions are not in the Trash of the page, deleted files are.
    w.e.delete_path(Some(&w.drive), "/Photos/Goa/a.jpg").await.unwrap();
    w.until("not deleted", || w.names("/.trash") == ["a.jpg"]).await;
    assert_eq!(w.folder("/.trash")["f"][0][4][0], "/Photos/Goa/a.jpg");
    assert!(w.names("/photos/goa").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_of_an_encrypted_drive_is_sent() {
    let w = World::new(Some("a long passphrase")).await;
    w.save("/secret.txt", b"secret").await;
    w.e.follow_web().await.unwrap();
    let s = w.page.lock().unwrap();
    let d = &s.drives[&w.tag];
    assert_eq!(
        (&d["encrypted"], &d["dirs"], &d["rooms"]),
        (&json!(true), &json!({}), &json!({}))
    );
    assert!(s.bodies.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_done_on_the_page_happens_in_the_drive() {
    let w = World::new(None).await;
    w.save("/Work/plan.txt", b"plan").await;
    w.save("/readme.txt", b"readme").await;
    w.until("no list", || w.names("/").len() == 2).await;
    let home = w.room("/").unwrap();
    let work = w.room("/work").unwrap();
    let (new, big) = (
        w.posted(&home, b"from far away").await,
        w.posted(&work, b"better plan").await,
    );
    w.change([
        json!({ "do": "mkdir", "path": "/Trip", "at": TIME }),
        // Its folder is new, so the bot could only use the home channel.
        json!({ "do": "add", "path": "/Trip/Day 1/a.txt", "size": 13, "mtime": TIME, "parts": new, "replace": false, "at": TIME }),
        json!({ "do": "add", "path": "/Work/plan.txt", "size": 11, "mtime": TIME, "parts": big, "replace": true, "at": TIME }),
        json!({ "do": "add", "path": "/empty.txt", "size": 0, "mtime": TIME, "parts": [], "replace": false, "at": TIME }),
        json!({ "do": "copy", "from": "/readme.txt", "to": "/Trip/readme.txt", "is": [6, TIME] }),
        json!({ "do": "move", "from": "/readme.txt", "to": "/README.md", "is": [6, TIME] }),
    ])
    .await;
    assert_eq!(w.names("/"), ["Trip", "Work", "empty.txt", "README.md"]);
    assert_eq!(w.read("/Trip/Day 1/a.txt").await.unwrap(), b"from far away");
    assert_eq!(w.read("/Work/plan.txt").await.unwrap(), b"better plan");
    assert_eq!(w.read("/Trip/readme.txt").await.unwrap(), b"readme");
    assert_eq!(w.read("/readme.txt").await, None);
    let old = w.e.list_versions(Some(&w.drive), "/Work/plan.txt").await.unwrap();
    assert_eq!(old.len(), 1, "the replaced file is kept");

    // The older version has the name in the Trash that the page gives to the deleted file.
    w.change([
        json!({ "do": "delete", "path": "/Work/plan.txt", "to": "/.Trash/plan.txt", "is": [11, TIME], "at": TIME }),
        json!({ "do": "delete", "path": "/Trip", "to": "/.Trash/Trip", "at": TIME }),
    ])
    .await;
    assert_eq!(w.names("/"), ["Work", "empty.txt", "README.md"]);
    w.change([
        json!({ "do": "restore", "path": "/.Trash/plan.txt", "to": "/Work/plan.txt", "was": ["/Work/plan.txt", TIME] }),
        json!({ "do": "restore", "path": "/.Trash/Trip", "to": "/Trip", "was": ["/Trip", TIME] }),
        // Its deletion is no longer in the Trash, and no other may take its place.
        json!({ "do": "restore", "path": "/.Trash/plan.txt", "to": "/Work/plan.txt", "was": ["/Work/plan.txt", TIME] }),
    ])
    .await;
    assert_eq!(w.names("/work"), ["plan.txt"]);
    assert_eq!(w.read("/Work/plan.txt").await.unwrap(), b"better plan");
    assert_eq!(w.read("/Trip/Day 1/a.txt").await.unwrap(), b"from far away");
    assert!(w.page.lock().unwrap().failed.is_empty());

    // Two files had the same place. The older deletion is the one the user wants back.
    w.change([json!({ "do": "delete", "path": "/Trip/readme.txt", "to": "/.Trash/readme.txt", "is": [6, TIME], "at": TIME + 1 })])
        .await;
    w.save("/Trip/readme.txt", b"second").await;
    w.change([
        json!({ "do": "delete", "path": "/Trip/readme.txt", "to": "/.Trash/readme (2).txt", "is": [6, TIME], "at": TIME + 2 }),
        json!({ "do": "restore", "path": "/.Trash/readme.txt", "to": "/Trip/readme.txt", "was": ["/Trip/readme.txt", TIME + 1] }),
    ])
    .await;
    assert_eq!(w.read("/Trip/readme.txt").await.unwrap(), b"readme");

    // A folder is copied once, also when the service did not hear of it.
    w.page.lock().unwrap().forgetful = true;
    w.page.lock().unwrap().ops = vec![(1_000, json!({ "do": "copy", "from": "/Trip", "to": "/Copy" }))];
    for _ in 0..3 {
        w.e.follow_web().await.unwrap();
    }
    assert_eq!(w.names("/"), ["Copy", "Trip", "Work", "empty.txt", "README.md"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_made_once_and_never_to_another_file() {
    let w = World::new(None).await;
    w.save("/a.txt", b"one").await;
    w.save("/b.txt", b"two").await;
    w.until("no list", || w.names("/").len() == 2).await;
    let parts = w.posted(&w.room("/").unwrap(), b"up").await;

    // The service hears nothing of it, as when the PC is switched off at the wrong moment.
    w.page.lock().unwrap().forgetful = true;
    w.page.lock().unwrap().ops = vec![
        (
            5,
            json!({ "do": "copy", "from": "/a.txt", "to": "/a (2).txt", "is": [3, TIME] }),
        ),
        (
            6,
            json!({ "do": "add", "path": "/up.txt", "size": 2, "mtime": TIME, "parts": parts, "replace": false, "at": TIME }),
        ),
    ];
    for _ in 0..4 {
        w.e.follow_web().await.unwrap();
    }
    // Even if the drive was set back to the state before.
    let rt = w.e.runtime(Some(&w.drive)).await.unwrap();
    rt.index.write().await.update_meta(|m| m.web_op = 0);
    w.e.follow_web().await.unwrap();
    assert_eq!(w.names("/"), ["a (2).txt", "a.txt", "b.txt", "up.txt"]);
    {
        let mut s = w.page.lock().unwrap();
        (s.forgetful, s.ops) = (false, Vec::new());
    }

    // The file was replaced on the PC after the user saw it on the page.
    w.save("/b.txt", b"six").await;
    w.change([
        json!({ "do": "delete", "path": "/b.txt", "to": "/.Trash/b.txt", "is": [3, TIME], "at": TIME }),
        json!({ "do": "move", "from": "/gone.txt", "to": "/c.txt", "is": [3, TIME] }),
        json!({ "do": "mkdir", "path": "/Still works", "at": TIME }),
    ])
    .await;
    assert_eq!(w.read("/b.txt").await.unwrap(), b"six", "the same size and time");
    assert!(w.names("/").contains(&"Still works".to_string()));
    let failed = w.page.lock().unwrap().failed.clone();
    assert_eq!(
        failed[0],
        "“b.txt” was not deleted. It was changed on a PC at the same time."
    );
    assert_eq!(failed[1], "“gone.txt” was not moved. “gone.txt” no longer exists");
}

async fn second_pc(w: &World, dir: &Path) -> Arc<DriveEngine> {
    let e = DriveEngine::open_on(dir.into(), Some(w.telegram.clone()))
        .await
        .unwrap();
    let first = w.e.config().drives[0].letter.clone();
    let n = NewDrive {
        label: "My Files".into(),
        letter: free_letter(&[first]),
        ..Default::default()
    };
    e.restore_drive(&w.tag, n).await.unwrap();
    e.connect_sharing(&w.url, KEY).await.unwrap();
    e
}

#[tokio::test(flavor = "multi_thread")]
async fn two_pcs_and_the_page_agree() {
    let w = World::new(None).await;
    w.save("/a.txt", b"one").await;
    w.e.sync_now(None).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let other = second_pc(&w, dir.path()).await;
    w.until("no list", || w.names("/") == ["a.txt"]).await;
    other.follow_web().await.unwrap();

    // The other PC carries it out. This one learns it from Telegram and does not do it again.
    let op = json!({ "do": "copy", "from": "/a.txt", "to": "/b.txt", "is": [3, TIME] });
    w.page.lock().unwrap().ops = vec![(7, op)];
    w.page.lock().unwrap().forgetful = true;
    other.follow_web().await.unwrap();
    assert_eq!(w.names("/"), ["a.txt", "b.txt"]);
    w.e.follow_web().await.unwrap();
    w.e.sync_now(None).await.unwrap();
    other.sync_now(None).await.unwrap();
    for e in [&w.e, &other] {
        let id = e.config().drives[0].id.clone();
        let all = e.list_folder(Some(&id), "/").await.unwrap();
        let names: Vec<String> = all.iter().map(|n| n.name()).collect();
        assert_eq!(names, ["a.txt", "b.txt"]);
        assert!(e.runtime(Some(&id)).await.unwrap().conflicts().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_be_turned_off_and_needs_a_real_password() {
    let w = World::new(None).await;
    w.save("/a.txt", b"one").await;
    w.until("no list", || w.names("/") == ["a.txt"]).await;
    assert!(w.e.set_web_password("short").await.is_err());
    // What was done on the page before is not lost.
    let many = (1..=250).map(|n| (n, json!({ "do": "mkdir", "path": format!("/Last/{n}"), "at": TIME })));
    w.page.lock().unwrap().ops = many.collect();
    w.e.turn_web_off().await.unwrap();
    assert!(w.page.lock().unwrap().password.is_none());
    w.e.follow_web().await.unwrap();
    assert_eq!(w.e.sharing_status().web, Some(false));
    assert_eq!(w.e.list_folder(Some(&w.drive), "/Last").await.unwrap().len(), 250);
    assert!(!w.e.follow_web().await.unwrap());
    assert!(w.page.lock().unwrap().drives.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_pc_asks_only_when_it_is_called() {
    let w = World::new(None).await;
    w.save("/a.txt", b"one").await;
    let (call, _) = tokio::sync::broadcast::channel(8);
    w.page.lock().unwrap().live = Some(call.clone());
    let mut news = w.e.service_news();
    w.e.start();
    let soon = |what: &'static str, done: Box<dyn Fn(&Page) -> bool>| {
        let page = w.page.clone();
        async move {
            for _ in 0..200 {
                if done(&page.lock().unwrap()) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("{what}");
        }
    };
    soon(
        "not connected",
        Box::new(|p| p.live.as_ref().unwrap().receiver_count() == 1),
    )
    .await;
    soon("no list", Box::new(|p| !p.drives.is_empty())).await;
    news.changed().await.unwrap();

    // Somebody has the page open, and nothing happens: there is not one question. Without the connection there would
    // be one every 3 seconds. On a busy PC the start takes longer, so it may need a second look.
    let mut silent = false;
    for _ in 0..5 {
        let polls = w.page.lock().unwrap().polls;
        tokio::time::sleep(Duration::from_secs(8)).await;
        silent = w.page.lock().unwrap().polls == polls;
        if silent {
            break;
        }
    }
    assert!(silent, "it asks again and again");

    // A change on the page is carried out as soon as the service calls.
    let last = w.page.lock().unwrap().drives[&w.tag]["op"].as_u64().unwrap();
    let op = json!({ "do": "mkdir", "path": "/Called", "at": TIME });
    w.page.lock().unwrap().ops = vec![(last + 1, op)];
    call.send("work").unwrap();
    soon("not carried out", Box::new(|p| p.ops.is_empty())).await;
    assert!(w.e.list_folder(Some(&w.drive), "/Called").await.is_ok());

    // A lost connection comes back.
    call.send("end").unwrap();
    soon(
        "still connected",
        Box::new(|p| p.live.as_ref().unwrap().receiver_count() == 0),
    )
    .await;
    soon(
        "not connected again",
        Box::new(|p| p.live.as_ref().unwrap().receiver_count() == 1),
    )
    .await;
    w.e.shutdown().await;
}
