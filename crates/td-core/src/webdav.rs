use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use futures_util::StreamExt;
use tokio::net::TcpListener;
use tokio::sync::{watch, RwLock};
use uuid::Uuid;

use crate::crypto::ChunkCipher;
use crate::error::{TdError, TdResult};
use crate::folders::FolderCoordinator;
use crate::index::{FilePart, IndexStore, Node};
use crate::storage::StorageBackend;
use crate::telemetry::{ActiveTransfer, TelemetryStore, TransferKind};
use crate::util::{
    base_of, encode_href, norm_path, now_ms, FAKE_DRIVE_TOTAL_BYTES,
};

const CANCEL_GRACE_MS: i64 = 20_000;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn parse_range_header(hdr: &str, total: u64) -> Option<(u64, u64)> {
    let spec = hdr.strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    if total == 0 {
        return None;
    }
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        let start = total.saturating_sub(suffix);
        Some((start, total - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        let end: u64 = if end_s.is_empty() {
            total - 1
        } else {
            end_s.parse().ok()?
        };
        if start > end || start >= total {
            return None;
        }
        Some((start, end.min(total - 1)))
    }
}

fn prop_xml(node: &Node, used_bytes: u64, drive_label: &str) -> String {
    let is_dir = node.is_dir();
    let mtime = chrono::DateTime::from_timestamp_millis(node.mtime)
        .unwrap_or_else(chrono::Utc::now);
    let ctime = chrono::DateTime::from_timestamp_millis(node.ctime)
        .unwrap_or_else(chrono::Utc::now);
    let display = if node.path == "/" {
        drive_label.to_string()
    } else {
        base_of(&node.path)
    };
    let mut props = format!(
        "<D:displayname>{}</D:displayname><D:getlastmodified>{}</D:getlastmodified><D:creationdate>{}</D:creationdate>",
        xml_escape(&display),
        mtime.to_rfc2822().replace("+0000", "GMT"),
        ctime.to_rfc3339(),
    );
    if is_dir {
        props.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
        if node.path == "/" {
            let avail = FAKE_DRIVE_TOTAL_BYTES.saturating_sub(used_bytes);
            props.push_str(&format!(
                "<D:quota-used-bytes>{used_bytes}</D:quota-used-bytes><D:quota-available-bytes>{avail}</D:quota-available-bytes>"
            ));
        }
    } else {
        let mime = mime_guess::from_path(&node.path)
            .first_or_octet_stream()
            .to_string();
        let etag = node
            .parts
            .iter()
            .map(|p| p.tag())
            .collect::<Vec<_>>()
            .join("-");
        props.push_str(&format!(
            "<D:resourcetype/><D:getcontentlength>{}</D:getcontentlength><D:getcontenttype>{}</D:getcontenttype><D:getetag>\"{}-{}\"</D:getetag>",
            node.size,
            xml_escape(&mime),
            xml_escape(&etag),
            node.size
        ));
    }
    props.push_str("<D:supportedlock><D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry></D:supportedlock>");
    format!(
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>{props}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        xml_escape(&encode_href(&node.path, is_dir))
    )
}

pub struct DriveServerState {
    pub index: Arc<RwLock<IndexStore>>,
    pub storage: Arc<dyn StorageBackend>,
    pub folders: Arc<FolderCoordinator>,
    pub telemetry: Arc<Mutex<TelemetryStore>>,
    pub token: Option<String>,
    pub drive_label: String,
    pub part_size: Arc<RwLock<u64>>,
    pub cipher: Arc<RwLock<Option<ChunkCipher>>>,
    /// Transfer ID -> cancel sender
    pub cancel_tokens: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// Virtual path -> expiry ms (prevents rclone from silently retrying a cancelled PUT)
    pub cancelled_paths: Mutex<HashMap<String, i64>>,
}

impl DriveServerState {
    pub fn cancel_transfer(&self, id: &str) -> bool {
        let tx = self.cancel_tokens.lock().unwrap().remove(id);
        if let Some(tx) = tx {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }

    fn is_path_cancelled(&self, path: &str) -> bool {
        let now = now_ms();
        let mut g = self.cancelled_paths.lock().unwrap();
        g.retain(|_, exp| *exp > now);
        g.contains_key(&path.to_lowercase())
    }

    fn mark_path_cancelled(&self, path: &str) {
        let mut g = self.cancelled_paths.lock().unwrap();
        g.insert(path.to_lowercase(), now_ms() + CANCEL_GRACE_MS);
    }
}

pub struct RunningWebDav {
    pub port: u16,
    pub addr: SocketAddr,
    shutdown: Option<watch::Sender<bool>>,
    pub state: Arc<DriveServerState>,
}

impl RunningWebDav {
    pub async fn start(bind_port: u16, state: Arc<DriveServerState>) -> TdResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", bind_port)).await?;
        let addr = listener.local_addr()?;
        let port = addr.port();
        let (tx, mut rx) = watch::channel(false);

        let app = Router::new().fallback(handle_request).with_state(state.clone());

        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.changed().await;
                })
                .await;
        });

        Ok(Self {
            port,
            addr,
            shutdown: Some(tx),
            state,
        })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
    }
}

impl Drop for RunningWebDav {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn handle_request(State(state): State<Arc<DriveServerState>>, req: Request) -> Response {
    // Authenticate Bearer token when configured
    if let Some(ref expected) = state.token {
        let ok = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s == format!("Bearer {expected}"))
            .unwrap_or(false);
        if !ok {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::UNAUTHORIZED;
            resp.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer"),
            );
            return resp;
        }
    }

    let raw_path = req.uri().path();
    let decoded = urlencoding::decode(raw_path)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw_path.to_string());
    let path = norm_path(&decoded);
    let method = req.method().clone();

    let headers = req.headers().clone();
    let result = match method.as_str() {
        "OPTIONS" => Ok(options_response()),
        "PROPFIND" => handle_propfind(&state, &headers, &path).await,
        "PROPPATCH" => Ok(status_with_dav(StatusCode::NO_CONTENT)),
        "MKCOL" => handle_mkcol(&state, &path).await,
        "GET" | "HEAD" => handle_get_head(&state, &headers, &path, method == Method::HEAD).await,
        "PUT" => handle_put(&state, req, &path).await,
        "DELETE" => handle_delete(&state, &path).await,
        "MOVE" => handle_move_copy(&state, &headers, &path, false).await,
        "COPY" => handle_move_copy(&state, &headers, &path, true).await,
        "LOCK" => Ok(handle_lock(&path)),
        "UNLOCK" => Ok(status_with_dav(StatusCode::NO_CONTENT)),
        _ => Ok(status_with_dav(StatusCode::METHOD_NOT_ALLOWED)),
    };

    match result {
        Ok(mut resp) => {
            attach_dav_headers(&mut resp);
            resp
        }
        Err(err) => {
            let mut resp = (err.http_status(), err.to_string()).into_response();
            attach_dav_headers(&mut resp);
            resp
        }
    }
}

fn attach_dav_headers(resp: &mut Response) {
    let h = resp.headers_mut();
    h.insert("DAV", HeaderValue::from_static("1,2"));
    h.insert("MS-Author-Via", HeaderValue::from_static("DAV"));
}

fn status_with_dav(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

fn options_response() -> Response {
    let mut resp = status_with_dav(StatusCode::OK);
    resp.headers_mut().insert(
        header::ALLOW,
        HeaderValue::from_static(
            "OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, PROPPATCH, MKCOL, MOVE, COPY, LOCK, UNLOCK",
        ),
    );
    resp
}

fn handle_lock(path: &str) -> Response {
    let token = format!("urn:uuid:{}", Uuid::new_v4());
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><D:prop xmlns:D="DAV:"><D:lockdiscovery><D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:exclusive/></D:lockscope><D:depth>0</D:depth><D:owner><D:href>{}</D:href></D:owner><D:timeout>Second-3600</D:timeout><D:locktoken><D:href>{token}</D:href></D:locktoken></D:activelock></D:lockdiscovery></D:prop>"#,
        xml_escape(path)
    );
    let mut resp = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        xml,
    )
        .into_response();
    if let Ok(hv) = HeaderValue::from_str(&format!("<{token}>")) {
        resp.headers_mut().insert("Lock-Token", hv);
    }
    resp
}

async fn handle_propfind(
    state: &Arc<DriveServerState>,
    headers: &http::HeaderMap,
    path: &str,
) -> TdResult<Response> {
    let depth = headers
        .get("depth")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim() == "0")
        .unwrap_or(false);

    let (node, children, used_bytes) = {
        let idx = state.index.read().await;
        let node = idx
            .get(path)
            .cloned()
            .ok_or_else(|| TdError::NotFound(path.to_string()))?;
        let children = if !depth && node.is_dir() {
            idx.list(path)
        } else {
            Vec::new()
        };
        let used = idx.stats().bytes;
        (node, children, used)
    };

    let mut xml = String::from(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
    xml.push_str(&prop_xml(&node, used_bytes, &state.drive_label));
    for child in &children {
        xml.push_str(&prop_xml(child, used_bytes, &state.drive_label));
    }
    xml.push_str("</D:multistatus>");

    Ok((
        StatusCode::MULTI_STATUS,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        xml,
    )
        .into_response())
}

async fn handle_mkcol(state: &Arc<DriveServerState>, path: &str) -> TdResult<Response> {
    {
        let mut idx = state.index.write().await;
        idx.mkdir(path)?;
        let _ = idx.save_now();
    }
    // Automatically provision private Telegram channel for top-level folder
    if let Some(top) = crate::util::top_channel_folder(path) {
        if norm_path(path) == top {
            let _ = state.folders.ensure_channel_for_top(&top).await?;
        }
    }
    Ok(status_with_dav(StatusCode::CREATED))
}

async fn handle_get_head(
    state: &Arc<DriveServerState>,
    headers: &http::HeaderMap,
    path: &str,
    head_only: bool,
) -> TdResult<Response> {
    let node = {
        let idx = state.index.read().await;
        idx.get(path)
            .cloned()
            .ok_or_else(|| TdError::NotFound(path.to_string()))?
    };
    if node.is_dir() {
        return Err(TdError::IsDirectory(path.to_string()));
    }

    let total = node.size;
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| parse_range_header(s, total));

    let (start, end, status) = match range {
        Some((s, e)) => (s, e, StatusCode::PARTIAL_CONTENT),
        None => (0, total.saturating_sub(1), StatusCode::OK),
    };
    let content_len = if total == 0 { 0 } else { end - start + 1 };
    let mime = mime_guess::from_path(&node.path)
        .first_or_octet_stream()
        .to_string();

    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(hv) = HeaderValue::from_str(&mime) {
        h.insert(header::CONTENT_TYPE, hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&content_len.to_string()) {
        h.insert(header::CONTENT_LENGTH, hv);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        if let Ok(hv) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
            h.insert(header::CONTENT_RANGE, hv);
        }
    }

    if head_only || total == 0 {
        return Ok(resp);
    }

    let tid = Uuid::new_v4().to_string();
    let started = now_ms();
    {
        let mut tel = state.telemetry.lock().unwrap();
        tel.start_transfer(ActiveTransfer {
            id: tid.clone(),
            kind: TransferKind::Download,
            name: base_of(&node.path),
            path: node.path.clone(),
            done_bytes: 0,
            total_bytes: content_len,
            current_part: 1,
            total_parts: node.parts.len().max(1) as u32,
            speed_bps: 0,
            started_at_ms: started,
            channel: node.parts.first().and_then(|p| p.chat.as_ref().and_then(|c| c.title.clone())),
        });
    }

    let cipher = state.cipher.read().await.clone();
    let mut assembled = Vec::with_capacity(content_len.min(16 * 1024 * 1024) as usize);
    let mut cursor = 0u64;
    let mut done_bytes = 0u64;

    for (idx, part) in node.parts.iter().enumerate() {
        let part_start = cursor;
        let part_end = cursor + part.size;
        cursor = part_end;
        if part_end <= start {
            continue;
        }
        if part_start > end {
            break;
        }

        let local_s = start.saturating_sub(part_start);
        let local_e = (end + 1).min(part_end) - part_start;

        let slice = if part.encrypted {
            let c = cipher
                .as_ref()
                .ok_or_else(|| TdError::Crypto("Encrypted file requires passphrase".into()))?;
            let raw = state.storage.read_part_range(part, 0, u64::MAX).await?;
            let dec = c.decrypt(&raw)?;
            let s = (local_s as usize).min(dec.len());
            let e = (local_e as usize).min(dec.len());
            Bytes::copy_from_slice(&dec[s..e])
        } else {
            state.storage.read_part_range(part, local_s, local_e).await?
        };

        let n = slice.len() as u64;
        done_bytes += n;
        assembled.extend_from_slice(&slice);

        let elapsed = (now_ms() - started).max(1) as f64;
        let speed = ((done_bytes as f64) * 1000.0 / elapsed) as u64;
        {
            let mut tel = state.telemetry.lock().unwrap();
            tel.record_download_bytes(n);
            tel.update_transfer(&tid, done_bytes, (idx + 1) as u32, speed);
        }
    }

    {
        let mut tel = state.telemetry.lock().unwrap();
        tel.finish_transfer(&tid, node.parts.len().max(1) as u32);
    }

    *resp.body_mut() = Body::from(assembled);
    Ok(resp)
}

async fn handle_put(
    state: &Arc<DriveServerState>,
    req: Request,
    path: &str,
) -> TdResult<Response> {
    if state.is_path_cancelled(path) {
        return Err(TdError::PermissionDenied("Upload recently cancelled".into()));
    }

    let expected_total = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let part_size = (*state.part_size.read().await).max(1);
    let cipher = state.cipher.read().await.clone();
    let target_chat = state.folders.ensure_channel_for_file(path).await?;
    let file_name = base_of(path);
    let tid = Uuid::new_v4().to_string();
    let started = now_ms();
    let est_parts = if expected_total > 0 {
        expected_total.div_ceil(part_size) as u32
    } else {
        1
    };

    let (cancel_tx, cancel_rx) = watch::channel(false);
    state.cancel_tokens.lock().unwrap().insert(tid.clone(), cancel_tx);

    {
        let mut tel = state.telemetry.lock().unwrap();
        tel.start_transfer(ActiveTransfer {
            id: tid.clone(),
            kind: TransferKind::Upload,
            name: file_name.clone(),
            path: path.to_string(),
            done_bytes: 0,
            total_bytes: expected_total,
            current_part: 1,
            total_parts: est_parts.max(1),
            speed_bps: 0,
            started_at_ms: started,
            channel: target_chat.as_ref().and_then(|c| c.title.clone()),
        });
    }

    let mut body_stream = req.into_body().into_data_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut uploaded_parts: Vec<FilePart> = Vec::new();
    let mut total_written: u64 = 0;

    let res: TdResult<()> = async {
        while let Some(chunk_res) = body_stream.next().await {
            let cancelled = { *cancel_rx.borrow() };
            if cancelled {
                state.mark_path_cancelled(path);
                return Err(TdError::Cancelled);
            }
            let chunk = chunk_res.map_err(|e| TdError::Storage(format!("Stream error: {e}")))?;
            let chunk_len = chunk.len() as u64;
            buf.extend_from_slice(&chunk);
            total_written += chunk_len;

            {
                let elapsed = (now_ms() - started).max(1) as f64;
                let speed = ((total_written as f64) * 1000.0 / elapsed) as u64;
                let mut tel = state.telemetry.lock().unwrap();
                tel.record_upload_bytes(chunk_len);
                tel.update_transfer(
                    &tid,
                    total_written,
                    (uploaded_parts.len() + 1) as u32,
                    speed,
                );
            }

            // Flush full chunks immediately into Telegram parts
            while buf.len() as u64 >= part_size {
                let split_bytes = buf.drain(..part_size as usize).collect::<Vec<u8>>();
                let part_num = uploaded_parts.len() + 1;
                let part_name = format!("{file_name}.part{part_num:03}");
                let (payload, encrypted) = match &cipher {
                    Some(c) => (Bytes::from(c.encrypt(&split_bytes)?), true),
                    None => (Bytes::from(split_bytes), false),
                };
                let up = state
                    .storage
                    .upload_part(target_chat.as_ref(), &part_name, payload)
                    .await?;
                uploaded_parts.push(FilePart {
                    msg_id: up.msg_id,
                    size: part_size, // Logical plaintext size for range reads
                    chat: up.chat,
                    owned: true,
                    encrypted,
                });
            }
        }

        // Flush remaining bytes (or upload empty file placeholder if size == 0)
        if !buf.is_empty() || uploaded_parts.is_empty() {
            let logical_len = buf.len() as u64;
            let part_name = if uploaded_parts.is_empty() {
                file_name.clone()
            } else {
                format!("{file_name}.part{:03}", uploaded_parts.len() + 1)
            };
            let (payload, encrypted) = match &cipher {
                Some(c) => (Bytes::from(c.encrypt(&buf)?), true),
                None => (Bytes::from(buf), false),
            };
            let up = state
                .storage
                .upload_part(target_chat.as_ref(), &part_name, payload)
                .await?;
            uploaded_parts.push(FilePart {
                msg_id: up.msg_id,
                size: logical_len,
                chat: up.chat,
                owned: true,
                encrypted,
            });
        }
        Ok(())
    }
    .await;

    state.cancel_tokens.lock().unwrap().remove(&tid);

    if let Err(err) = res {
        // Clean up partially uploaded parts
        if !uploaded_parts.is_empty() {
            let _ = state.storage.delete_parts(&uploaded_parts).await;
        }
        state.telemetry.lock().unwrap().fail_transfer(&tid, err.to_string());
        return Err(err);
    }

    let part_count = uploaded_parts.len() as u32;
    let old_parts = {
        let mut idx = state.index.write().await;
        let old = idx.put_file(path, total_written, uploaded_parts, None)?;
        let _ = idx.save_now();
        old
    };

    // Delay orphan deletion slightly for replaced files
    if !old_parts.is_empty() {
        let storage = state.storage.clone();
        let index = state.index.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let still_unused: Vec<FilePart> = {
                let idx = index.read().await;
                old_parts
                    .into_iter()
                    .filter(|p| p.owned && !idx.is_part_referenced(&p.tag()))
                    .collect()
            };
            if !still_unused.is_empty() {
                let _ = storage.delete_parts(&still_unused).await;
            }
        });
    }

    state.telemetry.lock().unwrap().finish_transfer(&tid, part_count);
    Ok(status_with_dav(StatusCode::CREATED))
}

async fn handle_delete(state: &Arc<DriveServerState>, path: &str) -> TdResult<Response> {
    // Protect top-level channel folders from wiping Telegram messages
    let detached_channel = state.folders.before_delete(path).await;
    let removed_parts = {
        let mut idx = state.index.write().await;
        let parts = idx.remove(path)?;
        let _ = idx.save_now();
        parts
    };

    if !detached_channel && !removed_parts.is_empty() {
        let to_delete: Vec<FilePart> = {
            let idx = state.index.read().await;
            removed_parts
                .into_iter()
                .filter(|p| p.owned && !idx.is_part_referenced(&p.tag()))
                .collect()
        };
        if !to_delete.is_empty() {
            let _ = state.storage.delete_parts(&to_delete).await;
        }
    }
    Ok(status_with_dav(StatusCode::NO_CONTENT))
}

async fn handle_move_copy(
    state: &Arc<DriveServerState>,
    headers: &http::HeaderMap,
    from: &str,
    is_copy: bool,
) -> TdResult<Response> {
    let dest_hdr = headers
        .get("destination")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| TdError::InvalidInput("Missing Destination header".into()))?;
    let dest_path = if let Some(idx) = dest_hdr.find("://") {
        let rest = &dest_hdr[idx + 3..];
        rest.find('/').map(|i| &rest[i..]).unwrap_or("/")
    } else {
        dest_hdr
    };
    let decoded = urlencoding::decode(dest_path)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| dest_path.to_string());
    let to = norm_path(&decoded);

    let overwrite = headers
        .get("overwrite")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim() != "F")
        .unwrap_or(true);

    let removed_parts = {
        let mut idx = state.index.write().await;
        let existed = idx.get(&to).is_some();
        let parts = if is_copy {
            idx.copy_node(from, &to, overwrite)?
        } else {
            idx.move_node(from, &to, overwrite)?
        };
        let _ = idx.save_now();
        (existed, parts)
    };

    if !removed_parts.1.is_empty() {
        let to_del: Vec<FilePart> = {
            let idx = state.index.read().await;
            removed_parts
                .1
                .into_iter()
                .filter(|p| p.owned && !idx.is_part_referenced(&p.tag()))
                .collect()
        };
        if !to_del.is_empty() {
            let _ = state.storage.delete_parts(&to_del).await;
        }
    }

    let _ = state.folders.on_moved(from, &to, is_copy).await;
    Ok(status_with_dav(if removed_parts.0 {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::CREATED
    }))
}
