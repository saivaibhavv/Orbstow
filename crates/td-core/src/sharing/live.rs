//! Constant connections to the user's service, so this PC never has to ask whether there is news.
//!
//! The service sleeps behind them, and Cloudflare counts neither that nor what it sends. Without
//! a connection everything works as before: the PC asks every now and then.

use std::sync::atomic::{AtomicBool, AtomicU64};

use base64::engine::general_purpose::STANDARD as B64;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::*;

const LOOK: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(50);
/// After a change of network a connection can be dead without notice.
const SILENT: Duration = Duration::from_secs(75);
const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);
/// In case a message is ever lost.
pub(super) const ASK_ANYWAY_MS: i64 = 60 * 60_000;

/// What the service reports. Each number grows with every report.
#[derive(Default)]
pub(crate) struct News {
    pub links: AtomicU64,
    pub visits: AtomicU64,
    pub sign_ins: AtomicU64,
}

/// One connection for links and one for the page with all files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    Links,
    Page,
}

pub(crate) struct Live {
    links: AtomicBool,
    page: AtomicBool,
    pub news: News,
    /// Another PC has answered a code.
    pub pair: tokio::sync::Notify,
    /// For the windows.
    pub changed: tokio::sync::watch::Sender<u64>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            links: AtomicBool::default(),
            page: AtomicBool::default(),
            news: News::default(),
            pair: tokio::sync::Notify::new(),
            changed: tokio::sync::watch::Sender::new(0),
        }
    }
}

impl Live {
    pub fn hears_links(&self) -> bool {
        self.links.load(Relaxed)
    }

    pub fn hears_page(&self) -> bool {
        self.page.load(Relaxed)
    }

    fn flag(&self, line: Line) -> &AtomicBool {
        match line {
            Line::Links => &self.links,
            Line::Page => &self.page,
        }
    }
}

type Socket = WebSocketStream<reqwest::Upgraded>;

async fn connect(sharing: &Sharing, access: &Access, line: Line) -> TdResult<Socket> {
    let path = match line {
        Line::Links => "live",
        Line::Page => "web/live",
    };
    let away = |e: reqwest::Error| TdError::Offline(e.to_string());
    // Made here and not by a library, so the proxy and the certificates are those of all other requests.
    let r = sharing
        .http
        .get(format!("{}/api/{path}", access.url))
        .bearer_auth(&access.key)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", B64.encode(rand::random::<[u8; 16]>()))
        .send()
        .await
        .map_err(away)?;
    if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let (refusal, e) = too_many(r.headers());
        sharing.note_refusal(access, refusal, &e);
        return Err(e);
    }
    if r.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        return Err(TdError::Storage(format!("The service answers {}", r.status())));
    }
    let raw = r.upgrade().await.map_err(away)?;
    Ok(WebSocketStream::from_raw_socket(raw, Role::Client, None).await)
}

impl DriveEngine {
    /// Changes whenever the service reports something that a window may show.
    pub fn service_news(&self) -> tokio::sync::watch::Receiver<u64> {
        self.sharing.live.changed.subscribe()
    }

    pub(crate) async fn run_live(self: Arc<Self>) {
        tokio::select! {
            _ = self.stopped() => {}
            _ = self.hold(Line::Links) => {}
            _ = self.hold(Line::Page) => {}
        }
    }

    async fn hold(&self, line: Line) {
        let mut wait = Duration::ZERO;
        loop {
            tokio::time::sleep(wait.max(Duration::from_secs(1))).await;
            let access = self.sharing.access().filter(|_| !self.sharing.is_resting());
            let Some(access) = access else {
                wait = LOOK;
                continue;
            };
            match connect(&self.sharing, &access, line).await {
                Ok(mut s) => {
                    let since = std::time::Instant::now();
                    self.sharing.live.flag(line).store(true, Relaxed);
                    // Something may have happened while nobody listened.
                    for what in match line {
                        Line::Links => &["links", "visits", "pair"][..],
                        Line::Page => &["work", "visits"][..],
                    } {
                        self.hear(line, what);
                    }
                    self.listen(&mut s, &access, line).await;
                    self.sharing.live.flag(line).store(false, Relaxed);
                    self.sharing.web.ask();
                    if since.elapsed() > Duration::from_secs(60) {
                        wait = Duration::ZERO;
                        continue;
                    }
                }
                Err(e) => tracing::debug!("No constant connection to the service: {e}"),
            }
            wait = (wait * 2).clamp(Duration::from_secs(2), LONGEST_WAIT);
        }
    }

    /// Until the connection ends or belongs to another service.
    async fn listen(&self, s: &mut Socket, access: &Access, line: Line) {
        let (mut heard, mut pinged) = (std::time::Instant::now(), std::time::Instant::now());
        // Not a new wait after every message, or a busy service would never let go.
        let mut look = tokio::time::interval(LOOK);
        loop {
            tokio::select! {
                m = s.next() => match m {
                    Some(Ok(m)) => {
                        heard = std::time::Instant::now();
                        if let Message::Text(t) = m {
                            self.hear(line, &t);
                        }
                    }
                    _ => return,
                },
                _ = look.tick() => {
                    let same = self.sharing.access().is_some_and(|a| a.url == access.url && a.key == access.key);
                    if !same || heard.elapsed() > SILENT {
                        return;
                    }
                    if pinged.elapsed() > PING {
                        pinged = std::time::Instant::now();
                        if s.send(Message::Ping(Default::default())).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }
    }

    fn hear(&self, line: Line, what: &str) {
        let live = &self.sharing.live;
        let count = |n: &AtomicU64| n.fetch_add(1, Relaxed);
        match (line, what) {
            (Line::Links, "links") => {
                count(&live.news.links);
                self.sharing.wake.notify_one();
                self.sharing.local.wake.notify_one();
            }
            (Line::Links, "visits") => {
                count(&live.news.visits);
            }
            (Line::Links, "pair") => live.pair.notify_one(),
            (Line::Page, "work") => self.sharing.web.ask(),
            (Line::Page, "visits") => {
                count(&live.news.sign_ins);
            }
            _ => return,
        }
        live.changed.send_modify(|n| *n += 1);
    }
}
