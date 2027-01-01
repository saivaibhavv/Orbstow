//! Files that are larger than one Telegram message and are therefore stored in several parts.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{stream, StreamExt};
use td_core::drive::{DriveRuntime, EventBus};
use td_core::drives::DriveProfile;
use td_core::error::TdResult;
use td_core::index::{ChatRef, FilePart, Node};
use td_core::storage::{
    ChannelProbe, DialogSummary, FloodWaitState, MemoryStorage, RemoteMediaItem, StorageBackend, UploadRequest,
    UPLOAD_BLOCK,
};
use td_core::uploads::UploadLimiter;

const MIB: u64 = 1024 * 1024;
const PART: u64 = 64 * MIB; // the smallest allowed

fn profile(part_mib: u64, safety_copies: bool) -> DriveProfile {
    DriveProfile {
        safety_copies,
        part_size_mib: part_mib,
        ..DriveProfile::new("T", "Test drive", "#fff", None)
    }
}

async fn open(dir: &Path, storage: Arc<dyn StorageBackend>, p: DriveProfile) -> Arc<DriveRuntime> {
    let open = DriveRuntime::open(p, dir.into(), storage, UploadLimiter::new(3), EventBus::default());
    let rt = open.await.unwrap();
    rt.set_test_timing();
    rt.start();
    rt
}

/// Every place has its own content: the pattern repeats with a prime length, so data that ends up
/// one byte, one block or one part too far is different.
struct Content(Vec<u8>);

const PERIOD: usize = 1_048_573;

impl Content {
    fn new(seed: u32) -> Self {
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 16) as u8
        };
        Self((0..PERIOD).map(|_| next()).collect())
    }

    fn read(&self, from: u64, to: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity((to - from) as usize);
        let mut at = (from % PERIOD as u64) as usize;
        while out.len() < out.capacity().min((to - from) as usize) {
            let n = (PERIOD - at).min((to - from) as usize - out.len());
            out.extend_from_slice(&self.0[at..at + n]);
            at = 0;
        }
        out
    }
}

/// Writes the file; `last` replaces its last byte.
async fn write(rt: &Arc<DriveRuntime>, path: &str, c: &Arc<Content>, size: u64, last: Option<u8>) {
    let step = 4 * MIB;
    let blocks: Vec<u64> = (0..size.div_ceil(step)).collect();
    let c = c.clone();
    let body = stream::iter(blocks).map(move |b| {
        let end = ((b + 1) * step).min(size);
        let mut data = c.read(b * step, end);
        if let Some(l) = last.filter(|_| end == size) {
            *data.last_mut().unwrap() = l;
        }
        Ok::<_, std::io::Error>(Bytes::from(data))
    });
    rt.write_file(path, body, Some(size), Some(1_700_000_000_000))
        .await
        .unwrap();
}

async fn node(rt: &DriveRuntime, path: &str) -> Node {
    rt.index.read().await.get(path).cloned().unwrap()
}

/// Reads `[from, to)` and compares every byte.
async fn check(rt: &Arc<DriveRuntime>, path: &str, c: &Content, from: u64, to: u64) -> TdResult<()> {
    let n = node(rt, path).await;
    let mut at = from;
    let mut data = rt.read(&n, from, to).await?;
    while let Some(piece) = data.next().await {
        let piece = piece?;
        let end = at + piece.len() as u64;
        assert!(c.read(at, end) == piece, "wrong data in {at}..{end}");
        at = end;
    }
    assert_eq!(at, to, "the end of the range is missing");
    Ok(())
}

async fn uploaded(rt: &DriveRuntime) {
    for _ in 0..12_000 {
        if !rt.has_pending_uploads() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the upload did not finish: {:?}", rt.queue_items(1).await);
}

/// Ranges around the places where one part ends and the next begins.
fn borders(size: u64, part: u64) -> Vec<(u64, u64)> {
    let mut out = vec![(0, 1), (size - 1, size), (size - 700_000, size)];
    let mut at = part;
    while at < size {
        let end = |n: u64| (at + n).min(size);
        out.extend([
            (at - 1, end(1)),
            (at - 1, at),
            (at, end(1)),
            (at - 600_001, end(900_007)),
        ]);
        at += part;
    }
    out
}

async fn stored_in_parts(passphrase: Option<&str>, last: u64, whole: usize) {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let (c, size) = (Arc::new(Content::new(7)), whole as u64 * PART + last);
    let p = DriveProfile {
        encryption_enabled: passphrase.is_some(),
        ..profile(64, false)
    };
    let rt = open(d.path(), Arc::new(mem.clone()), p.clone()).await;
    if let Some(p) = passphrase {
        rt.enable_encryption(p).await.unwrap();
    }
    for f in ["/Films", "/Other"] {
        rt.create_folder(f).await.unwrap();
    }
    mem.set_block_delay(Duration::from_millis(1));
    write(&rt, "/Films/big.mkv", &c, size, None).await;

    // The app is closed in the middle of the second part.
    let into_second = PART / UPLOAD_BLOCK + 40;
    while mem.blocks_received() < into_second {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    rt.stop();
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(rt);
    mem.set_block_delay(Duration::ZERO);
    let rt = open(d.path(), Arc::new(mem.clone()), p).await;
    check(&rt, "/Films/big.mkv", &c, PART - 5, PART + 5).await.unwrap();
    uploaded(&rt).await;
    let n = node(&rt, "/Films/big.mkv").await;
    let sizes: Vec<u64> = n.parts.iter().map(|p| p.size).collect();
    assert_eq!(sizes, [vec![PART; whole], vec![last]].concat());
    assert!(n.parts.iter().all(|p| p.sum.is_some()));
    let blocks: u64 = mem.blocks_received();
    let most = size.div_ceil(UPLOAD_BLOCK) + 3;
    assert!(blocks <= most, "nothing is sent twice: {blocks} of {most}");

    for (from, to) in borders(size, PART).into_iter().chain([(0, size)]) {
        check(&rt, "/Films/big.mkv", &c, from, to).await.unwrap();
    }

    // Only the part that changed is sent again, and the old file stays whole.
    let before = mem.blocks_received();
    write(&rt, "/Films/big.mkv", &c, size, Some(1)).await;
    uploaded(&rt).await;
    let sent = mem.blocks_received() - before;
    assert!(
        sent <= last.div_ceil(UPLOAD_BLOCK) + 1,
        "{sent} blocks for a change in the last part"
    );
    let old = rt.index.read().await.versions("/Films/big.mkv").remove(0).path;
    check(&rt, &old, &c, 0, size).await.unwrap();
    check(&rt, "/Films/big.mkv", &c, 0, size - 1).await.unwrap();
    let last_byte = async |path: &str| {
        let n = node(&rt, path).await;
        let data: Vec<_> = rt.read(&n, size - 1, size).await.unwrap().collect().await;
        data.into_iter().flat_map(|b| b.unwrap()).collect::<Vec<u8>>()
    };
    assert_eq!(last_byte("/Films/big.mkv").await, [1], "the change itself");

    // Into the folder of another channel: all parts come along, in the same order.
    rt.move_or_copy("/Films/big.mkv", "/Other/big.mkv", false, false)
        .await
        .unwrap();
    let mut moved = false;
    for _ in 0..500 {
        moved = {
            let idx = rt.index.read().await;
            let chat = idx.meta().folders.get("/other").map(|e| e.chat.key());
            let parts = &idx.get("/Other/big.mkv").unwrap().parts;
            chat.is_some() && parts.iter().all(|p| p.chat.as_ref().map(|c| c.key()) == chat)
        };
        if moved {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(moved, "all parts are in the other channel");
    let n = node(&rt, "/Other/big.mkv").await;
    let places: std::collections::HashSet<String> = n.parts.iter().map(|p| p.chat.as_ref().unwrap().key()).collect();
    assert_eq!((n.parts.len(), places.len()), (whole + 1, 1));
    check(&rt, "/Other/big.mkv", &c, 0, size - 1).await.unwrap();
    assert_eq!(last_byte("/Other/big.mkv").await, [1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_in_parts_survives_a_restart_changes_and_moves() {
    stored_in_parts(None, 1_300_001, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_file_in_parts_does_as_well() {
    stored_in_parts(Some("correct horse battery"), 25 * MIB + 9, 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_damaged_or_missing_part_is_replaced_by_its_copy() {
    let (d, mem) = (tempfile::tempdir().unwrap(), MemoryStorage::new());
    let (c, size) = (Arc::new(Content::new(9)), 2 * PART + 77);
    let rt = open(d.path(), Arc::new(mem.clone()), profile(64, true)).await;
    write(&rt, "/big.bin", &c, size, None).await;
    uploaded(&rt).await;
    while rt.protected_files().await != (1, 1) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let parts = node(&rt, "/big.bin").await.parts;
    mem.damage(&parts[1]);
    let first = check_sums(&rt, size).await;
    assert!(first.is_err(), "wrong data must not pass as good");
    check(&rt, "/big.bin", &c, 0, size).await.unwrap();
    mem.delete_message_remotely(&parts[0]);
    mem.delete_message_remotely(&parts[2]);
    check(&rt, "/big.bin", &c, 0, size).await.unwrap();
}

/// Reads everything without looking at the data.
async fn check_sums(rt: &Arc<DriveRuntime>, size: u64) -> TdResult<()> {
    let n = node(rt, "/big.bin").await;
    let mut data = rt.read(&n, 0, size).await?;
    while let Some(piece) = data.next().await {
        piece?;
    }
    Ok(())
}

// ── The real size ────────────────────────────────────────────────────────────

/// Telegram that compares what it gets with the expected content instead of keeping it.
struct Endless {
    small: MemoryStorage,
    content: Arc<Content>,
    part: u64,
    /// Message id to the place in the file.
    places: Mutex<HashMap<i32, (u64, u64)>>,
}

#[async_trait]
impl StorageBackend for Endless {
    fn backend_name(&self) -> &'static str {
        "Endless"
    }

    async fn upload_part(&self, req: UploadRequest<'_>) -> TdResult<i32> {
        let (_, n) = req.file_name.rsplit_once(".part").expect("several parts");
        let base = (n.parse::<u64>().unwrap() - 1) * self.part;
        let size = req.source.wire_len();
        assert!(size <= 2000 * MIB, "Telegram refuses more than 2000 MiB");
        let blocks = size.div_ceil(UPLOAD_BLOCK);
        assert!(blocks <= 4000, "Telegram refuses more than 4000 blocks");
        for b in req.start_block as u64..blocks {
            let (at, end) = (b * UPLOAD_BLOCK, ((b + 1) * UPLOAD_BLOCK).min(size));
            let data = req.source.read(at, (end - at) as usize).await?;
            assert!(
                data == self.content.read(base + at, base + end),
                "wrong data at {}",
                base + at
            );
            (req.progress)(end, b as u32 + 1);
        }
        let note = self
            .small
            .upload_bytes(req.chat, req.file_name, Bytes::from_static(b"x"), req.caption);
        let id = note.await?;
        self.places.lock().unwrap().insert(id, (base, size));
        Ok(id)
    }

    async fn read_part_range(&self, part: &FilePart, start: u64, end: u64) -> TdResult<Bytes> {
        let place = self.places.lock().unwrap().get(&part.msg_id).copied();
        match place {
            Some((base, size)) => Ok(self.content.read(base + start.min(size), base + end.min(size)).into()),
            None => self.small.read_part_range(part, start, end).await,
        }
    }

    async fn upload_bytes(&self, chat: &ChatRef, name: &str, data: Bytes, caption: &str) -> TdResult<i32> {
        self.small.upload_bytes(chat, name, data, caption).await
    }
    async fn delete_parts(&self, parts: &[FilePart]) -> TdResult<()> {
        self.small.delete_parts(parts).await
    }
    async fn create_channel(&self, title: &str, about: &str, account: Option<&str>) -> TdResult<ChatRef> {
        self.small.create_channel(title, about, account).await
    }
    async fn rename_channel(&self, chat: &ChatRef, title: &str) -> TdResult<()> {
        self.small.rename_channel(chat, title).await
    }
    async fn sync_drive_folder(
        &self,
        account: Option<&str>,
        folder_id: Option<i32>,
        title: &str,
        channels: &[ChatRef],
    ) -> TdResult<Option<i32>> {
        self.small.sync_drive_folder(account, folder_id, title, channels).await
    }
    async fn forward_messages(&self, from: &ChatRef, ids: &[i32], to: &ChatRef) -> TdResult<Vec<Option<i32>>> {
        self.small.forward_messages(from, ids, to).await
    }
    async fn list_dialogs(&self, account: Option<&str>) -> TdResult<Vec<DialogSummary>> {
        self.small.list_dialogs(account).await
    }
    async fn scan_media(&self, chat: &ChatRef, min_msg_id: i32) -> TdResult<Vec<RemoteMediaItem>> {
        self.small.scan_media(chat, min_msg_id).await
    }
    async fn probe_channels(&self, chats: &[ChatRef]) -> TdResult<Vec<ChannelProbe>> {
        self.small.probe_channels(chats).await
    }
    async fn message_captions(&self, chat: &ChatRef, ids: &[i32]) -> TdResult<HashMap<i32, String>> {
        self.small.message_captions(chat, ids).await
    }
    async fn edit_caption(&self, chat: &ChatRef, id: i32, caption: &str) -> TdResult<()> {
        self.small.edit_caption(chat, id, caption).await
    }
    async fn discover_tagged_channels(&self) -> TdResult<Vec<(ChatRef, String)>> {
        self.small.discover_tagged_channels().await
    }
    async fn ping_ms(&self) -> TdResult<u64> {
        self.small.ping_ms().await
    }
    async fn server_time_ms(&self) -> TdResult<i64> {
        self.small.server_time_ms().await
    }
    fn flood_wait(&self) -> FloodWaitState {
        self.small.flood_wait()
    }
}

/// 4.6 GB in parts of 1900 MiB: beyond the 2 GB and 4 GB where 32-bit numbers end.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "writes 4.6 GB to the temporary folder"]
async fn a_file_of_several_gigabytes_is_stored_and_read_exactly() {
    let d = tempfile::tempdir().unwrap();
    let (content, part) = (Arc::new(Content::new(3)), 1900 * MIB);
    let size = 2 * part + 600 * MIB + 12_345;
    assert!(size > u32::MAX as u64);
    let telegram = Arc::new(Endless {
        small: MemoryStorage::new(),
        content: content.clone(),
        part,
        places: Default::default(),
    });
    let rt = open(d.path(), telegram, profile(1900, false)).await;
    write(&rt, "/big.bin", &content, size, None).await;
    for (from, to) in borders(size, part) {
        check(&rt, "/big.bin", &content, from, to).await.unwrap(); // from the copy on this PC
    }
    uploaded(&rt).await;
    assert_eq!(node(&rt, "/big.bin").await.parts.len(), 3);
    let around = |at: u64| (at - 1_000_003, at + 1_000_003);
    let limits = [around(1 << 31), around(1 << 32)];
    for (from, to) in borders(size, part).into_iter().chain(limits).chain([(0, size)]) {
        check(&rt, "/big.bin", &content, from, to).await.unwrap();
    }
}
