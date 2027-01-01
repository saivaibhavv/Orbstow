//! WebDAV server on localhost. It is what the mounted drive letter talks to.
//!
//! Only protocol details live here; every file operation goes through [`DriveRuntime`].

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use futures_util::stream::{self, StreamExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::drive::DriveRuntime;
use crate::error::{TdError, TdResult};
use crate::index::Node;
use crate::util::{encode_href, http_date, is_in_trash, is_system_path, norm_path, now_ms, FAKE_DRIVE_TOTAL_BYTES};

/// Largest accepted XML request. Real ones are below 1 KiB.
const MAX_XML: usize = 64 * 1024;

pub struct WebDavServer {
    pub addr: SocketAddr,
    pub token: String,
    stop: CancellationToken,
}

struct Shared {
    drive: Arc<DriveRuntime>,
    token: String,
    patience: Patience,
}

/// Which files can't be read, and since when.
///
/// rclone repeats a request that failed on the server's side for minutes, and the program that
/// reads the file hangs meanwhile. A short loss of the connection should go unnoticed, a long one
/// should end in an error.
#[derive(Default)]
struct Patience(Mutex<HashMap<String, (Instant, Instant)>>);

impl Patience {
    const LIMIT: Duration = Duration::from_secs(20);
    /// Without the connection no file can be read, so they share one entry.
    const OFFLINE: &str = "";

    fn refuse(&self, path: &str, e: TdError) -> TdResult<Response> {
        let what = match e {
            TdError::Offline(_) => Self::OFFLINE,
            _ => path,
        };
        let now = Instant::now();
        let mut g = self.0.lock().unwrap();
        // What failed long ago says nothing about now.
        g.retain(|_, (_, last)| now - *last < Self::LIMIT * 2);
        let (since, last) = g.entry(what.into()).or_insert((now, now));
        *last = now;
        if now - *since < Self::LIMIT {
            return Err(e);
        }
        // Not one of the answers that rclone asks again after.
        Ok((StatusCode::FAILED_DEPENDENCY, e.to_string()).into_response())
    }

    fn worked(&self, path: &str) {
        let mut g = self.0.lock().unwrap();
        g.remove(path);
        g.remove(Self::OFFLINE);
    }
}

impl WebDavServer {
    /// Serves one drive on a free localhost port, protected by a random token.
    pub async fn start(drive: Arc<DriveRuntime>) -> TdResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let stop = CancellationToken::new();
        let app = Router::new().fallback(handle).with_state(Arc::new(Shared {
            drive,
            token: token.clone(),
            patience: Patience::default(),
        }));
        let stopped = stop.clone();
        tokio::spawn(async move {
            let serve = axum::serve(listener, app).with_graceful_shutdown(stopped.cancelled_owned());
            if let Err(e) = serve.await {
                tracing::error!("The local drive server stopped: {e}");
            }
        });
        Ok(Self { addr, token, stop })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Address for clients that cannot send a token header, such as Windows' own WebDAV client.
    pub fn url_with_token(&self) -> String {
        format!("http://{}/{}", self.addr, self.token)
    }
}

impl Drop for WebDavServer {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// Checks the token and splits the request path into (href prefix, drive path).
fn authorize(token: &str, headers: &HeaderMap, raw_path: &str) -> Option<(String, String)> {
    let decode = |p: &str| urlencoding::decode(p).map(|s| norm_path(&s)).ok();
    let bearer = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    if bearer.and_then(|b| b.strip_prefix("Bearer ")) == Some(token) {
        return Some((String::new(), decode(raw_path)?));
    }
    let rest = raw_path.strip_prefix('/')?.strip_prefix(token)?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    Some((format!("/{token}"), decode(rest)?))
}

fn is_rclone(headers: &HeaderMap) -> bool {
    header_str(headers, "user-agent").is_some_and(|a| a.starts_with("rclone/"))
}

async fn handle(State(s): State<Arc<Shared>>, req: Request) -> Response {
    let Some((prefix, path)) = authorize(&s.token, req.headers(), req.uri().path()) else {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response();
    };
    let method = req.method().clone();
    let headers = req.headers().clone();
    let d = &s.drive;
    let result = match method.as_str() {
        "OPTIONS" => Ok((
            StatusCode::OK,
            [(
                header::ALLOW,
                "OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, PROPPATCH, MKCOL, MOVE, COPY, LOCK, UNLOCK",
            )],
        )
            .into_response()),
        // For rclone a name in other case is another name. Before it renames "a.txt" to "A.txt", it looks for "A.txt" and
        // deletes that. Here both are one file, so it must neither find nor delete it.
        "PROPFIND" | "DELETE" if is_rclone(&headers) && d.has_other_case(&path).await => {
            Err(TdError::NotFound(path.clone()))
        }
        // The Trash belongs to the app window, and Windows' own folders are never stored.
        _ if is_in_trash(&path) || is_system_path(&path) => match method.as_str() {
            "PUT" | "MKCOL" | "MOVE" | "COPY" => Ok(StatusCode::FORBIDDEN.into_response()),
            _ => Err(TdError::NotFound(path.clone())),
        },
        "PROPFIND" => propfind(d, &headers, &prefix, &path).await,
        "PROPPATCH" => proppatch(d, req, &prefix, &path).await,
        "MKCOL" => match d.create_folder(&path).await {
            Ok(_) => Ok(StatusCode::CREATED.into_response()),
            Err(TdError::AlreadyExists(_)) => Ok(StatusCode::METHOD_NOT_ALLOWED.into_response()),
            Err(e) => Err(e),
        },
        "GET" | "HEAD" => get(&s, &headers, &path, method == Method::HEAD).await,
        "PUT" => put(d, req, &headers, &path).await,
        "DELETE" => d.delete(&path).await.map(|_| StatusCode::NO_CONTENT.into_response()),
        "MOVE" | "COPY" => transfer(d, &headers, &prefix, &path, method.as_str() == "COPY").await,
        "LOCK" => Ok(lock(&prefix, &path)),
        "UNLOCK" => Ok(StatusCode::NO_CONTENT.into_response()),
        _ => Ok(StatusCode::METHOD_NOT_ALLOWED.into_response()),
    };
    let mut resp = result.unwrap_or_else(|e| {
        let status = e.http_status();
        if status.is_server_error() {
            tracing::warn!(drive = %d.id, %method, "{e}");
        }
        (status, e.to_string()).into_response()
    });
    let h = resp.headers_mut();
    h.insert("DAV", HeaderValue::from_static("1,2"));
    h.insert("MS-Author-Via", HeaderValue::from_static("DAV"));
    resp
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

// ── Reading ──────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum ByteRange {
    Full,
    /// Half-open.
    Part(u64, u64),
    Unsatisfiable,
}

fn parse_range(value: Option<&str>, total: u64) -> ByteRange {
    // Malformed and multiple ranges may be ignored (RFC 9110); the client then gets the whole file.
    let Some((a, b)) = value
        .and_then(|v| v.strip_prefix("bytes="))
        .filter(|v| !v.contains(','))
        .and_then(|v| v.trim().split_once('-'))
    else {
        return ByteRange::Full;
    };
    match (a.trim().parse::<u64>(), b.trim().parse::<u64>()) {
        (Err(_), Ok(0)) => ByteRange::Unsatisfiable,
        (Err(_), Ok(last)) if a.trim().is_empty() && total > 0 => ByteRange::Part(total.saturating_sub(last), total),
        (Ok(from), _) if from >= total => ByteRange::Unsatisfiable,
        (Ok(from), Ok(to)) if to >= from => ByteRange::Part(from, to.saturating_add(1).min(total)),
        (Ok(from), Err(_)) if b.trim().is_empty() => ByteRange::Part(from, total),
        _ => ByteRange::Full,
    }
}

fn mime_of(node: &Node) -> String {
    mime_guess::from_path(&node.path).first_or_octet_stream().to_string()
}

async fn get(s: &Shared, headers: &HeaderMap, path: &str, head: bool) -> TdResult<Response> {
    let d = &s.drive;
    let node = d
        .index
        .read()
        .await
        .get(path)
        .cloned()
        .ok_or_else(|| TdError::NotFound(path.into()))?;
    if node.is_dir() {
        return Err(TdError::IsDirectory(path.into()));
    }
    let total = node.size;
    let mut resp = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, mime_of(&node))
        .header(header::LAST_MODIFIED, http_date(node.mtime))
        .header(header::ETAG, format!("\"{}\"", node.etag()));
    let (from, to) = match parse_range(header_str(headers, "range"), total) {
        ByteRange::Full => (0, total),
        ByteRange::Part(a, b) => {
            resp = resp
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {a}-{}/{total}", b - 1));
            (a, b)
        }
        ByteRange::Unsatisfiable => {
            let r = [(header::CONTENT_RANGE, format!("bytes */{total}"))];
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, r).into_response());
        }
    };
    let body = if head || from == to {
        Body::empty()
    } else {
        // The first piece is read before answering. If it can't be read, the client gets a clear
        // refusal: after an answer that only breaks off, rclone would ask again forever.
        let mut data = match d.read(&node, from, to).await {
            Ok(data) => data,
            Err(e) => return s.patience.refuse(path, e),
        };
        let first = match data.next().await {
            Some(Err(e @ (TdError::NotFound(_) | TdError::ChannelMissing(_)))) => {
                tracing::warn!(drive = %d.id, "Reading failed: {e}");
                return Ok(StatusCode::GONE.into_response());
            }
            Some(Err(e)) => return s.patience.refuse(path, e),
            first => stream::iter(first),
        };
        s.patience.worked(path);
        let id = d.id.clone();
        // An error inside the stream aborts the connection, so the client sees a failed read
        // instead of a truncated file.
        Body::from_stream(first.chain(data).inspect(move |r| {
            if let Err(e) = r {
                tracing::warn!(drive = %id, "Reading failed: {e}");
            }
        }))
    };
    resp.header(header::CONTENT_LENGTH, to - from)
        .body(body)
        .map_err(|e| TdError::Storage(e.to_string()))
}

// ── Writing ──────────────────────────────────────────────────────────────────

async fn put(d: &Arc<DriveRuntime>, req: Request, headers: &HeaderMap, path: &str) -> TdResult<Response> {
    if headers.contains_key(header::CONTENT_RANGE) {
        // Accepting it would replace the whole file with one fragment (RFC 9110 §14.4).
        return Err(TdError::InvalidInput("Partial writes are not supported".into()));
    }
    let expected = header_str(headers, "content-length").and_then(|s| s.parse().ok());
    let mtime = header_str(headers, "x-oc-mtime")
        .and_then(|s| s.parse::<f64>().ok())
        .map(|s| (s * 1000.0) as i64);
    let w = d
        .write_file(path, req.into_body().into_data_stream(), expected, mtime)
        .await?;
    if is_rclone(headers) && d.has_other_case(path).await {
        // It replaced a file whose name it did not know yet, and now looks for it under its own.
        d.move_or_copy(path, path, true, false).await?;
    }
    let status = if w.replaced {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::CREATED
    };
    let mut resp = (status, [(header::ETAG, format!("\"{}\"", w.etag))]).into_response();
    if mtime.is_some() {
        resp.headers_mut()
            .insert("X-OC-Mtime", HeaderValue::from_static("accepted"));
    }
    Ok(resp)
}

async fn transfer(d: &DriveRuntime, headers: &HeaderMap, prefix: &str, from: &str, copy: bool) -> TdResult<Response> {
    let bad = || TdError::InvalidInput("Missing or invalid Destination header".into());
    let dest = header_str(headers, "destination").ok_or_else(bad)?;
    let dest = match dest.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |i| &rest[i..]),
        None => dest,
    };
    let dest = dest.strip_prefix(prefix).ok_or_else(bad)?;
    let to = norm_path(&urlencoding::decode(dest).map_err(|_| bad())?);
    let overwrite = !header_str(headers, "overwrite").is_some_and(|s| s.eq_ignore_ascii_case("F"));
    let replaced = d.move_or_copy(from, &to, overwrite, copy).await?;
    Ok(if replaced {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::CREATED
    }
    .into_response())
}

// ── Properties ───────────────────────────────────────────────────────────────

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Not allowed in XML at all; one such name would break the whole folder listing.
            c if c < ' ' && !matches!(c, '\t' | '\n' | '\r') => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

fn multistatus(body: &str) -> Response {
    let xml = format!(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">{body}</D:multistatus>"#);
    (
        StatusCode::MULTI_STATUS,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        xml,
    )
        .into_response()
}

fn props(node: &Node, prefix: &str, root: Option<(&str, u64)>) -> String {
    use std::fmt::Write;
    let mut x = String::with_capacity(512);
    let href = xml_escape(&encode_href(&node.path, node.is_dir()));
    let name = root.map_or_else(|| node.name(), |(label, _)| label.to_string());
    let created = chrono::DateTime::from_timestamp_millis(node.ctime).unwrap_or_default();
    // Writing to a String cannot fail.
    let _ = write!(
        x,
        "<D:response><D:href>{prefix}{href}</D:href><D:propstat><D:prop><D:displayname>{}</D:displayname>\
         <D:getlastmodified>{}</D:getlastmodified><D:creationdate>{}</D:creationdate>",
        xml_escape(&name),
        http_date(node.mtime),
        created.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    );
    if node.is_dir() {
        x.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
    } else {
        let _ = write!(
            x,
            "<D:resourcetype/><D:getcontentlength>{}</D:getcontentlength><D:getcontenttype>{}</D:getcontenttype>\
             <D:getetag>\"{}\"</D:getetag>",
            node.size,
            xml_escape(&mime_of(node)),
            xml_escape(&node.etag()),
        );
    }
    if let Some((_, used)) = root {
        let _ = write!(
            x,
            "<D:quota-used-bytes>{used}</D:quota-used-bytes><D:quota-available-bytes>{}</D:quota-available-bytes>",
            FAKE_DRIVE_TOTAL_BYTES.saturating_sub(used)
        );
    }
    x.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
    x
}

async fn propfind(d: &DriveRuntime, headers: &HeaderMap, prefix: &str, path: &str) -> TdResult<Response> {
    // "infinity" is answered like "1", which RFC 4918 allows servers to do.
    let children = header_str(headers, "depth") != Some("0");
    let label = d.profile().label;
    let idx = d.index.read().await;
    let node = idx.get(path).ok_or_else(|| TdError::NotFound(path.into()))?;
    let root = (node.path == "/").then(|| (label.as_str(), idx.stats().bytes));
    let mut xml = props(node, prefix, root);
    if children && node.is_dir() {
        for c in idx.list(path).iter().filter(|c| !is_in_trash(&c.path)) {
            xml.push_str(&props(c, prefix, None));
        }
    }
    drop(idx);
    Ok(multistatus(&xml))
}

/// Text of the first element with one of these local names, whatever its namespace.
fn xml_value(xml: &[u8], names: &[&str]) -> Option<String> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_reader(xml);
    let (mut buf, mut found) = (Vec::new(), None::<String>);
    loop {
        match (r.read_event_into(&mut buf).ok()?, &mut found) {
            (Event::Start(e), _) => {
                found = names.iter().any(|n| *n == e.local_name().as_ref()).then(String::new);
            }
            (Event::Text(t), Some(text)) => text.push_str(&t),
            (Event::GeneralRef(c), Some(text)) => text.extend(c.resolve_char_ref().ok().flatten()),
            (Event::End(_), Some(text)) => return Some(text.trim().to_string()),
            (Event::Eof, _) => return None,
            _ => {}
        }
        buf.clear();
    }
}

/// Supports changing the modification time; other properties are accepted and ignored, because
/// Explorer reports an error for a copied file when they are refused.
async fn proppatch(d: &DriveRuntime, req: Request, prefix: &str, path: &str) -> TdResult<Response> {
    let body: Bytes = axum::body::to_bytes(req.into_body(), MAX_XML)
        .await
        .map_err(|e| TdError::InvalidInput(e.to_string()))?;
    let time = xml_value(&body, &["lastmodified", "getlastmodified", "Win32LastModifiedTime"]).and_then(|v| {
        let secs = v.parse::<f64>().ok().map(|s| (s * 1000.0) as i64);
        secs.or_else(|| {
            chrono::DateTime::parse_from_rfc2822(&v)
                .ok()
                .map(|t| t.timestamp_millis())
        })
    });
    let is_dir = match d.index.read().await.get(path) {
        Some(n) => n.is_dir(),
        None => return Err(TdError::NotFound(path.into())),
    };
    if let Some(t) = time.filter(|t| *t > 0 && *t < now_ms() + 366 * 86_400_000) {
        d.set_mtime(path, t).await?;
    }
    Ok(multistatus(&format!(
        "<D:response><D:href>{prefix}{}</D:href><D:propstat><D:prop><D:lastmodified/></D:prop>\
         <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        xml_escape(&encode_href(path, is_dir))
    )))
}

/// Windows' WebDAV client insists on locks before writing. One PC uses this server, so a lock
/// has nobody to exclude.
fn lock(prefix: &str, path: &str) -> Response {
    let token = format!("urn:uuid:{}", uuid::Uuid::new_v4());
    let href = xml_escape(&encode_href(path, false));
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><D:prop xmlns:D="DAV:"><D:lockdiscovery><D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:exclusive/></D:lockscope><D:depth>0</D:depth><D:timeout>Second-3600</D:timeout><D:locktoken><D:href>{token}</D:href></D:locktoken><D:lockroot><D:href>{prefix}{href}</D:href></D:lockroot></D:activelock></D:lockdiscovery></D:prop>"#
    );
    (
        StatusCode::OK,
        [
            ("content-type", "application/xml; charset=utf-8".to_string()),
            ("lock-token", format!("<{token}>")),
        ],
        xml,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        use ByteRange::*;
        let r = |s| parse_range(Some(s), 100);
        assert_eq!(parse_range(None, 100), Full);
        assert_eq!(r("bytes=0-9"), Part(0, 10));
        assert_eq!(r("bytes=90-"), Part(90, 100));
        assert_eq!(r("bytes=90-500"), Part(90, 100));
        assert_eq!(r("bytes=-10"), Part(90, 100));
        assert_eq!(r("bytes=-500"), Part(0, 100));
        assert_eq!(r("bytes=100-"), Unsatisfiable);
        assert_eq!(r("bytes=-0"), Unsatisfiable);
        assert_eq!(r("bytes=5-2"), Full);
        assert_eq!(r("bytes=0-1,5-6"), Full);
        assert_eq!(r("lines=0-1"), Full);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Unsatisfiable);
    }

    #[test]
    fn the_token_is_required() {
        let mut h = HeaderMap::new();
        assert_eq!(authorize("tok", &h, "/a"), None);
        assert_eq!(authorize("tok", &h, "/token/a"), None);
        assert_eq!(authorize("tok", &h, "/tok/a%20b"), Some(("/tok".into(), "/a b".into())));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer tok"));
        assert_eq!(authorize("tok", &h, "/a"), Some((String::new(), "/a".into())));
    }

    #[test]
    fn modification_time_is_found_in_any_namespace() {
        let x = br#"<D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><lastmodified xmlns="DAV:">1700000000</lastmodified></D:prop></D:set></D:propertyupdate>"#;
        assert_eq!(xml_value(x, &["lastmodified"]).as_deref(), Some("1700000000"));
        let x = b"<a><lastmodified>17&#48;0</lastmodified></a>";
        assert_eq!(xml_value(x, &["lastmodified"]).as_deref(), Some("1700"));
        assert_eq!(xml_value(b"<a>", &["lastmodified"]), None);
    }
}
