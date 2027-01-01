//! Installing the sharing service, against a stand-in for Cloudflare's interface.

use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{json, Value};
use td_core::cloudflare::{Cloudflare, Package};

const TOKEN: &str = "0123456789abcdefghijklmnop";

#[derive(Clone, Default)]
struct Fake {
    seen: Arc<Mutex<Vec<(String, String, String)>>>,
    /// Migration tag of the installed script.
    installed: Arc<Mutex<Option<String>>>,
}

async fn answer(State(f): State<Fake>, req: Request) -> Response {
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    let auth = req.headers()["authorization"].to_str().unwrap().to_string();
    let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
    let body = String::from_utf8_lossy(&body).into_owned();
    f.seen
        .lock()
        .unwrap()
        .push((format!("{method} {path}"), auth.clone(), body.clone()));
    let ok = |v: Value| Json(json!({ "success": true, "errors": null, "result": v })).into_response();
    if auth == "Bearer files" {
        let last = body.contains("h2");
        return ok(if last { json!({ "jwt": "done" }) } else { json!({}) });
    }
    if auth != format!("Bearer {TOKEN}") {
        let text = json!({ "success": false, "errors": [{ "code": 9109, "message": "Invalid access token" }] });
        return (StatusCode::FORBIDDEN, Json(text)).into_response();
    }
    match (&method, path.as_str()) {
        (&Method::GET, "/accounts") => ok(json!([{ "id": "acc", "name": "Mine" }])),
        (&Method::GET, "/accounts/acc/workers/subdomain") => {
            let text = json!({ "success": false, "errors": [{ "code": 10007, "message": "none yet" }] });
            (StatusCode::NOT_FOUND, Json(text)).into_response()
        }
        (&Method::PUT, "/accounts/acc/workers/subdomain") if body.contains("\"anna-b\"") => {
            let text = json!({ "success": false, "errors": [{ "code": 10031, "message": "taken" }] });
            (StatusCode::CONFLICT, Json(text)).into_response()
        }
        (&Method::PUT, "/accounts/acc/workers/subdomain") => ok(serde_json::from_str(&body).unwrap()),
        (&Method::GET, "/accounts/acc/workers/scripts") => ok(match &*f.installed.lock().unwrap() {
            Some(tag) => json!([{ "id": "svc", "migration_tag": tag }]),
            None => json!([{ "id": "something-else" }]),
        }),
        (&Method::GET, p) if p.starts_with("/accounts/acc/workers/subdomains/") => {
            let (code, status) = match p.ends_with("/free-name") {
                true => (10032, StatusCode::NOT_FOUND),
                false => (10031, StatusCode::FORBIDDEN),
            };
            let text = json!({ "success": false, "errors": [{ "code": code, "message": "x" }] });
            (status, Json(text)).into_response()
        }
        (_, p) if p.ends_with("/assets-upload-session") => ok(json!({ "jwt": "files", "buckets": [["h1"], ["h2"]] })),
        (&Method::PUT, "/accounts/acc/workers/scripts/svc") => {
            *f.installed.lock().unwrap() = Some("v1".into());
            ok(json!({ "id": "svc" }))
        }
        (_, p) if p.ends_with("/subdomain") || p.ends_with("/schedules") => ok(json!({})),
        _ => panic!("unexpected {method} {path}"),
    }
}

fn package() -> Package {
    use std::io::Write;
    let text = json!({
        "name": "svc", "main": "worker.js", "compatibility_date": "2026-12-01",
        "bindings": [{ "type": "assets", "name": "ASSETS" }],
        "migrations": [{ "tag": "v1", "new_sqlite_classes": ["Gate"] }],
        "run_worker_first": ["/api/*"], "crons": ["17 3 * * *"],
        "modules": [{ "name": "worker.js", "type": "application/javascript+module", "data": "ZXhwb3J0IHt9" }],
        "assets": [
            { "path": "/a.js", "hash": "h1", "size": 1, "type": "text/javascript", "data": "YQ==" },
            { "path": "/b.js", "hash": "h2", "size": 1, "type": "text/javascript", "data": "Yg==" },
        ],
    });
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(text.to_string().as_bytes()).unwrap();
    Package::read(&z.finish().unwrap()).unwrap()
}

#[tokio::test]
async fn the_service_is_installed_and_later_updated_without_new_secrets() {
    let f = Fake::default();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", l.local_addr().unwrap());
    let app = Router::new().fallback(answer).with_state(f.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    let upload = |f: &Fake| {
        let all = f.seen.lock().unwrap();
        let (_, _, body) = all
            .iter()
            .rev()
            .find(|s| s.0 == "PUT /accounts/acc/workers/scripts/svc")
            .unwrap();
        let from = body.find("{\"").unwrap();
        let to = from + body[from..].find("\r\n").unwrap();
        serde_json::from_str::<Value>(&body[from..to]).unwrap()
    };

    let cf = Cloudflare::at(&api, TOKEN).unwrap();
    let url = cf.install(&package(), Some(("the key", "{}"))).await.unwrap();
    assert!(
        url.starts_with("https://svc.files-") && url.ends_with(".workers.dev"),
        "{url}"
    );
    let meta = upload(&f);
    assert_eq!(meta["assets"]["jwt"], "done");
    assert_eq!(meta["migrations"]["new_tag"], "v1");
    let secrets = meta["bindings"].as_array().unwrap().iter();
    assert_eq!(secrets.filter(|b| b["type"] == "secret_text").count(), 2);

    cf.install(&package(), None).await.unwrap();
    let meta = upload(&f);
    assert_eq!(meta["keep_bindings"], json!(["secret_text"]));
    assert!(meta.get("migrations").is_none() && !meta.to_string().contains("the key"));

    // The name on Telegram becomes the address, unless somebody else has it.
    for (name, address) in [("Anna_B", "anna-b-files"), ("bert", "bert")] {
        let cf = Cloudflare::at(&api, TOKEN).unwrap().for_user(Some(name));
        let url = cf.install(&package(), None).await.unwrap();
        assert_eq!(url, format!("https://svc.{address}.workers.dev"));
    }

    let wrong = Cloudflare::at(&api, "another-token-of-the-right-length").unwrap();
    let e = wrong.install(&package(), None).await.unwrap_err();
    assert!(e.user_message().contains("does not accept this token"));
}
