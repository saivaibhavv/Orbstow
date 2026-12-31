use std::sync::{Arc, Mutex};

use bytes::Bytes;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use reqwest::{Client, Method, StatusCode};
use td_core::{
    crypto::ChunkCipher,
    engine::DriveEngine,
    folders::FolderCoordinator,
    index::IndexStore,
    storage::MemoryStorage,
    telemetry::TelemetryStore,
    webdav::{DriveServerState, RunningWebDav},
};
use tokio::sync::RwLock;

#[tokio::test]
async fn webdav_splits_large_files_serves_ranges_and_protects_channels() {
    let tmp = tempfile::tempdir().unwrap();
    let index = Arc::new(RwLock::new(IndexStore::new(tmp.path().join("index.json"))));
    let mem = MemoryStorage::new();
    let storage: Arc<dyn td_core::StorageBackend> = Arc::new(mem.clone());
    let folders = Arc::new(FolderCoordinator::new(index.clone(), storage.clone()));
    let telemetry = Arc::new(Mutex::new(TelemetryStore::new()));
    let token = "test-bearer-token-123".to_string();

    let state = Arc::new(DriveServerState {
        index: index.clone(),
        storage: storage.clone(),
        folders: folders.clone(),
        telemetry: telemetry.clone(),
        token: Some(token.clone()),
        drive_label: "TelegramDrive".into(),
        part_size: Arc::new(RwLock::new(3000)), // 3 KB chunks for testing multi-part split
        cipher: Arc::new(RwLock::new(None)),
        cancel_tokens: Mutex::new(Default::default()),
        cancelled_paths: Mutex::new(Default::default()),
    });

    let mut server = RunningWebDav::start(0, state).await.unwrap();
    let base = format!("http://127.0.0.1:{}", server.port);
    let auth = format!("Bearer {token}");
    let client = Client::new();

    // 1. Unauthorized request must return 401
    let res = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. MKCOL creates folder + private Telegram channel
    let mkcol = Method::from_bytes(b"MKCOL").unwrap();
    let res = client
        .request(mkcol.clone(), format!("{base}/Movies"))
        .header(AUTHORIZATION, &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(mem.channels().len(), 1);
    assert_eq!(mem.channels()[0].1, "Movies");

    // 3. PUT 10,000-byte file -> auto-split into 4 parts (3000+3000+3000+1000)
    let payload: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
    let res = client
        .put(format!("{base}/Movies/epic.bin"))
        .header(AUTHORIZATION, &auth)
        .header(CONTENT_LENGTH, payload.len())
        .body(payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    {
        let idx = index.read().await;
        let node = idx.get("/Movies/epic.bin").unwrap();
        assert_eq!(node.size, 10_000);
        assert_eq!(node.parts.len(), 4);
    }
    assert_eq!(mem.part_count(), 4);

    // 4. GET compiles all 4 parts seamlessly into exact original file
    let res = client
        .get(format!("{base}/Movies/epic.bin"))
        .header(AUTHORIZATION, &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let downloaded = res.bytes().await.unwrap();
    assert_eq!(downloaded, Bytes::from(payload.clone()));

    // 5. Range GET spanning parts 1, 2, and 3
    let res = client
        .get(format!("{base}/Movies/epic.bin"))
        .header(AUTHORIZATION, &auth)
        .header(RANGE, "bytes=2500-7500")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        res.headers().get(CONTENT_RANGE).unwrap().to_str().unwrap(),
        "bytes 2500-7500/10000"
    );
    let slice = res.bytes().await.unwrap();
    assert_eq!(&slice[..], &payload[2500..=7500]);

    // 6. PROPFIND lists /Movies with epic.bin
    let propfind = Method::from_bytes(b"PROPFIND").unwrap();
    let res = client
        .request(propfind, format!("{base}/Movies"))
        .header(AUTHORIZATION, &auth)
        .header("Depth", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 207);
    let xml = res.text().await.unwrap();
    assert!(xml.contains("epic.bin"));
    assert!(xml.contains("<D:getcontentlength>10000</D:getcontentlength>"));

    // 7. MOVE /Movies -> /Cinema renames private Telegram channel (zero re-upload)
    let mv = Method::from_bytes(b"MOVE").unwrap();
    let res = client
        .request(mv, format!("{base}/Movies"))
        .header(AUTHORIZATION, &auth)
        .header("Destination", format!("{base}/Cinema"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(mem.channels()[0].1, "Cinema");
    assert_eq!(mem.part_count(), 4);

    // 8. DELETE /Cinema detaches folder safely — all 4 Telegram messages stay intact!
    let res = client
        .delete(format!("{base}/Cinema"))
        .header(AUTHORIZATION, &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(mem.part_count(), 4); // Channel & parts protected!
    assert!(index.read().await.get("/Cinema").is_none());
    assert!(index.read().await.meta.folders.values().any(|e| e.detached && e.title == "Cinema"));

    // Restore detached channel brings it right back!
    folders.restore_detached("/Cinema").await.unwrap();
    assert!(index.read().await.get("/Cinema").is_some());

    server.stop();
}

#[tokio::test]
async fn webdav_encrypts_and_decrypts_transparently() {
    let tmp = tempfile::tempdir().unwrap();
    let index = Arc::new(RwLock::new(IndexStore::new(tmp.path().join("index.json"))));
    let mem = MemoryStorage::new();
    let storage: Arc<dyn td_core::StorageBackend> = Arc::new(mem.clone());
    let folders = Arc::new(FolderCoordinator::new(index.clone(), storage.clone()));
    let telemetry = Arc::new(Mutex::new(TelemetryStore::new()));
    let cipher = ChunkCipher::from_new_passphrase("vault-secret-2026").unwrap();

    let state = Arc::new(DriveServerState {
        index: index.clone(),
        storage,
        folders,
        telemetry,
        token: None,
        drive_label: "TelegramDrive".into(),
        part_size: Arc::new(RwLock::new(4096)),
        cipher: Arc::new(RwLock::new(Some(cipher))),
        cancel_tokens: Mutex::new(Default::default()),
        cancelled_paths: Mutex::new(Default::default()),
    });

    let mut server = RunningWebDav::start(0, state).await.unwrap();
    let base = format!("http://127.0.0.1:{}", server.port);
    let client = Client::new();

    let secret = b"top secret bytes stored safely on telegram!";
    let res = client
        .put(format!("{base}/secret.txt"))
        .body(secret.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);

    let res = client.get(format!("{base}/secret.txt")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.bytes().await.unwrap();
    assert_eq!(&body[..], secret);

    server.stop();
}

#[tokio::test]
async fn sandbox_engine_boot_search_sync_and_mount() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = DriveEngine::new(tmp.path().to_path_buf(), true).await.unwrap();
    let snap = engine.snapshot().await;
    assert!(snap.stats.files >= 8);
    assert!(snap.stats.multipart_files >= 2);
    assert_eq!(snap.detached_channels.len(), 1);

    // Search works
    let hits = engine.search_files("4k").await;
    assert!(hits.iter().any(|n| n.path.contains("product-launch-4k.mkv")));

    // Sync Saved Messages imports files into /Telegram/Saved Messages/<Category>
    let imported = engine.sync_dialog("self").await.unwrap();
    assert!(imported >= 3);
    let second_sync = engine.sync_dialog("self").await.unwrap();
    assert_eq!(second_sync, 0); // Idempotent!

    // Sandbox mount & unmount
    let letter = engine.mount_drive().await.unwrap();
    assert_eq!(letter, "T");
    assert!(engine.snapshot().await.mounter.mounted);
    engine.unmount_drive().await.unwrap();
    assert!(!engine.snapshot().await.mounter.mounted);
}
