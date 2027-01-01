//! The WebDAV protocol as rclone and Windows use it.

use std::sync::Arc;

use reqwest::{Client, Method, Response};
use td_core::drive::{DriveRuntime, EventBus};
use td_core::drives::DriveProfile;
use td_core::storage::MemoryStorage;
use td_core::uploads::UploadLimiter;
use td_core::webdav::WebDavServer;

struct Fixture {
    _dir: tempfile::TempDir,
    drive: Arc<DriveRuntime>,
    server: WebDavServer,
    http: Client,
    telegram: MemoryStorage,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let telegram = MemoryStorage::new();
        let drive = DriveRuntime::open(
            DriveProfile::new("T", "My drive", "#fff", None),
            dir.path().into(),
            Arc::new(telegram.clone()),
            UploadLimiter::new(3),
            EventBus::default(),
        )
        .await
        .unwrap();
        drive.set_test_timing();
        drive.start();
        let server = WebDavServer::start(drive.clone()).await.unwrap();
        Self {
            _dir: dir,
            drive,
            server,
            http: td_core::sharing::http_client().unwrap(),
            telegram,
        }
    }

    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Response {
        let mut r = self
            .http
            .request(
                Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{}{path}", self.server.url()),
            )
            .bearer_auth(&self.server.token)
            .body(body.to_string());
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        r.send().await.unwrap()
    }

    async fn status(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> u16 {
        self.send(method, path, headers, body).await.status().as_u16()
    }
}

#[tokio::test]
async fn requests_without_the_token_are_refused() {
    let f = Fixture::new().await;
    let r = f.http.get(f.server.url()).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let url = format!("{}/x.txt", f.server.url_with_token());
    assert_eq!(f.http.put(&url).body("hi").send().await.unwrap().status(), 201);
    let list = f
        .http
        .request(Method::from_bytes(b"PROPFIND").unwrap(), f.server.url_with_token())
        .send()
        .await
        .unwrap();
    let xml = list.text().await.unwrap();
    assert!(
        xml.contains(&format!("/{}/x.txt", f.server.token)),
        "links keep the token prefix: {xml}"
    );
}

#[tokio::test]
async fn write_read_and_ranges() {
    let f = Fixture::new().await;
    let r = f
        .send("PUT", "/a%20%26%20b.txt", &[("X-OC-Mtime", "1700000000")], "0123456789")
        .await;
    assert_eq!(r.status(), 201);
    assert_eq!(r.headers()["x-oc-mtime"], "accepted");
    let r = f.send("GET", "/a%20%26%20b.txt", &[], "").await;
    assert_eq!(r.headers()["last-modified"], "Tue, 14 Nov 2023 22:13:20 GMT");
    assert_eq!(r.headers()["content-length"], "10");
    assert_eq!(r.text().await.unwrap(), "0123456789");
    let r = f.send("GET", "/a%20%26%20b.txt", &[("Range", "bytes=2-4")], "").await;
    assert_eq!(
        (r.status().as_u16(), r.headers()["content-range"].to_str().unwrap()),
        (206, "bytes 2-4/10")
    );
    assert_eq!(r.text().await.unwrap(), "234");
    let r = f.send("GET", "/a%20%26%20b.txt", &[("Range", "bytes=10-")], "").await;
    assert_eq!(
        (r.status().as_u16(), r.headers()["content-range"].to_str().unwrap()),
        (416, "bytes */10")
    );
    assert_eq!(
        f.status("PUT", "/a%20%26%20b.txt", &[("Content-Range", "bytes 0-1/10")], "xx")
            .await,
        400
    );
    assert_eq!(f.status("PUT", "/a%20%26%20b.txt", &[], "new").await, 204);
}

#[tokio::test]
async fn listing_hides_the_trash_and_reports_quota() {
    let f = Fixture::new().await;
    assert_eq!(f.status("MKCOL", "/Docs", &[], "").await, 201);
    assert_eq!(f.status("MKCOL", "/Docs", &[], "").await, 405);
    assert_eq!(f.status("MKCOL", "/no/such/parent", &[], "").await, 409);
    f.send("PUT", "/Docs/x.txt", &[], "x").await;
    assert_eq!(f.status("DELETE", "/Docs/x.txt", &[], "").await, 204);
    let xml = f
        .send("PROPFIND", "/", &[("Depth", "1")], "")
        .await
        .text()
        .await
        .unwrap();
    assert!(xml.contains("/Docs/") && xml.contains("quota-available-bytes") && xml.contains("My drive"));
    assert!(!xml.contains(".Trash"), "{xml}");
    assert_eq!(f.status("PROPFIND", "/.Trash", &[("Depth", "0")], "").await, 404);
    assert_eq!(f.status("MKCOL", "/System%20Volume%20Information", &[], "").await, 403);
    let xml = f
        .send("PROPFIND", "/", &[("Depth", "0")], "")
        .await
        .text()
        .await
        .unwrap();
    assert!(!xml.contains("/Docs/"));
}

#[tokio::test]
async fn move_copy_and_overwrite_rules() {
    let f = Fixture::new().await;
    f.send("PUT", "/a.txt", &[], "A").await;
    f.send("PUT", "/b.txt", &[], "B").await;
    let to = |n: &str| format!("{}/{n}", f.server.url());
    let (b, c) = (to("b.txt"), to("c%20d.txt"));
    assert_eq!(
        f.status("MOVE", "/a.txt", &[("Destination", &b), ("Overwrite", "F")], "")
            .await,
        412
    );
    assert_eq!(f.status("COPY", "/a.txt", &[("Destination", &c)], "").await, 201);
    assert_eq!(f.status("MOVE", "/a.txt", &[("Destination", &b)], "").await, 204);
    assert_eq!(f.status("GET", "/a.txt", &[], "").await, 404);
    assert_eq!(f.send("GET", "/b.txt", &[], "").await.text().await.unwrap(), "A");
    assert_eq!(f.send("GET", "/c%20d.txt", &[], "").await.text().await.unwrap(), "A");
    // Changing only the case of a name is a rename, not a conflict with itself.
    let upper = to("B.txt");
    assert_eq!(
        f.status("MOVE", "/b.txt", &[("Destination", &upper), ("Overwrite", "F")], "")
            .await,
        201
    );
    let xml = f.send("PROPFIND", "/", &[], "").await.text().await.unwrap();
    assert!(xml.contains("/B.txt") && !xml.contains("/b.txt"));
}

#[tokio::test]
async fn modification_time_can_be_changed() {
    let f = Fixture::new().await;
    f.send("PUT", "/a.txt", &[], "A").await;
    let body = r#"<D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><lastmodified xmlns="DAV:">1700000000</lastmodified></D:prop></D:set></D:propertyupdate>"#;
    let r = f.send("PROPPATCH", "/a.txt", &[], body).await;
    assert_eq!(r.status(), 207);
    assert_eq!(
        f.drive.index.read().await.get("/a.txt").unwrap().mtime,
        1_700_000_000_000
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn files_that_are_gone_from_telegram_are_refused_clearly() {
    let f = Fixture::new().await;
    f.send("PUT", "/a.bin", &[], "0123456789").await;
    let part = loop {
        if let Some(p) = f.drive.index.read().await.get("/a.bin").unwrap().parts.first() {
            break p.clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    f.telegram.set_offline(true);
    assert_eq!(f.status("GET", "/a.bin", &[], "").await, 503);
    f.telegram.set_offline(false);
    assert_eq!(
        f.send("GET", "/a.bin", &[], "").await.text().await.unwrap(),
        "0123456789"
    );
    f.telegram.delete_message_remotely(&part);
    assert_eq!(f.status("GET", "/a.bin", &[], "").await, 410);
}

#[tokio::test]
async fn rclone_cannot_delete_a_file_by_renaming_it_in_other_case() {
    let f = Fixture::new().await;
    let rclone = ("User-Agent", "rclone/v1.76.1");
    assert_eq!(f.status("PUT", "/a.txt", &[rclone], "one").await, 201);
    let to = format!("{}/A.txt", f.server.url());
    // What it does for a rename: it looks for the target, deletes it, and moves the file.
    assert_eq!(f.status("PROPFIND", "/A.txt", &[rclone, ("Depth", "0")], "").await, 404);
    assert_eq!(f.status("DELETE", "/A.txt", &[rclone], "").await, 404);
    assert_eq!(
        f.status("MOVE", "/a.txt", &[rclone, ("Destination", &to)], "").await,
        201
    );
    assert_eq!(f.status("PROPFIND", "/A.txt", &[rclone, ("Depth", "0")], "").await, 207);
    // It finds what it has written under the name it used.
    assert_eq!(f.status("PUT", "/a.TXT", &[rclone], "two").await, 204);
    assert_eq!(f.status("PROPFIND", "/a.TXT", &[rclone, ("Depth", "0")], "").await, 207);
    // For Windows' own client both are one name.
    assert_eq!(f.status("PROPFIND", "/A.txt", &[("Depth", "0")], "").await, 207);
    assert_eq!(
        f.send("GET", "/a.TXT", &[rclone], "").await.text().await.unwrap(),
        "two"
    );
    assert_eq!(
        f.drive
            .index
            .read()
            .await
            .list("/")
            .iter()
            .filter(|n| !n.is_dir())
            .count(),
        1
    );
}
