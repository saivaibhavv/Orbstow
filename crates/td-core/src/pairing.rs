//! Signs in another PC of the user with a name and a code, without phone or file.
//!
//! The signed-in PC shows both. The user's own sharing service passes two messages between the
//! PCs, and can read neither: they are locked with a key made from the code.
//!
//! 1. The signed-in PC leaves the set-up (Telegram app, settings, list of drives).
//! 2. The new PC takes it, asks Telegram for a sign-in of its own, and leaves the request.
//! 3. The signed-in PC confirms the request at Telegram, as a phone does with a QR code.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::crypto::DriveKey;
use crate::engine::{DriveEngine, LoginStep};
use crate::error::{TdError, TdResult};
use crate::login_code::chat_code;
use crate::util::now_ms;

/// 32 characters that are hard to mix up, so ten of them are 50 random bits.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const LENGTH: usize = 10;
const LIFETIME_MS: i64 = 10 * 60_000;
const ASK_EVERY: Duration = Duration::from_secs(2);
/// Name of the service at Cloudflare, see `share/wrangler.json`.
pub(crate) const WORKER: &str = "orbstow-share";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pairing {
    pub name: String,
    pub code: String,
    pub until_ms: i64,
    /// The other PC was let in.
    pub done: bool,
}

#[derive(Default)]
pub(crate) struct Pairings {
    offer: Mutex<Option<(Pairing, CancellationToken)>>,
    joining: AtomicBool,
}

#[derive(Serialize, Deserialize)]
struct Offer {
    offer: String,
}

#[derive(Serialize, Deserialize)]
struct Answer {
    answer: Option<String>,
}

fn new_code() -> String {
    let pick = || LETTERS[rand::random::<u8>() as usize % LETTERS.len()] as char;
    (0..LENGTH).map(|_| pick()).collect()
}

/// As it is shown, in two halves.
fn pretty(code: &str) -> String {
    format!("{}-{}", &code[..LENGTH / 2], &code[LENGTH / 2..])
}

fn clean_code(raw: &str) -> TdResult<String> {
    let code: String = raw.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect();
    if code.len() != LENGTH || !code.bytes().all(|b| LETTERS.contains(&b)) {
        return Err(TdError::InvalidInput(format!(
            "The code has {LENGTH} letters and digits, or 8 digits if it came through Telegram."
        )));
    }
    Ok(code)
}

/// `https://orbstow-share.anna.workers.dev` is shown as `anna`.
fn name_of(url: &str) -> String {
    let host = url.split_once("://").map_or(url, |u| u.1);
    let own = host.strip_prefix(WORKER).and_then(|h| h.strip_prefix('.'));
    let short = own.and_then(|h| h.strip_suffix(".workers.dev"));
    short.map(String::from).unwrap_or_else(|| {
        if url.starts_with("http:") {
            url.into()
        } else {
            host.into()
        }
    })
}

async fn key_of(code: String) -> TdResult<DriveKey> {
    tokio::task::spawn_blocking(move || DriveKey::from_code(&code))
        .await
        .map_err(|e| TdError::Crypto(e.to_string()))
}

impl DriveEngine {
    pub fn pairing(&self) -> Option<Pairing> {
        let mut o = self.pairings.offer.lock().unwrap();
        if o.as_ref().is_some_and(|(p, _)| !p.done && p.until_ms <= now_ms()) {
            o.take();
        }
        o.as_ref().map(|(p, _)| p.clone())
    }

    /// This PC waits for the other one to let it in.
    pub fn is_joining(&self) -> bool {
        self.pairings.joining.load(Relaxed)
    }

    /// Lets one other PC in. Whoever knows the code can sign in, so it is valid once and not long.
    pub async fn offer_pairing(self: &Arc<Self>) -> TdResult<Pairing> {
        self.cancel_pairing();
        let access = self
            .sharing_access()
            .ok_or_else(|| TdError::InvalidInput("Turn on sharing first".into()))?;
        let account = self.main_account()?;
        let code = new_code();
        let offer = String::from_utf8_lossy(&self.export_setup(&code).await?).into_owned();
        let key = key_of(code.clone()).await?;
        let room = format!("pair/{}", key.room());
        let body = serde_json::to_vec(&Offer { offer })?;
        self.sharing.call(&access, Method::PUT, &room, Some(body)).await?;

        let p = Pairing {
            name: self.sharing.name().unwrap_or_else(|| name_of(&access.url)),
            code: pretty(&code),
            until_ms: now_ms() + LIFETIME_MS,
            done: false,
        };
        let stop = CancellationToken::new();
        *self.pairings.offer.lock().unwrap() = Some((p.clone(), stop.clone()));
        let me = self.clone();
        tokio::spawn(async move {
            let wait = async {
                let mut last = None;
                loop {
                    // The service says when there is an answer.
                    let every = match me.sharing.live.hears_links() {
                        true => 10 * ASK_EVERY,
                        false => ASK_EVERY,
                    };
                    tokio::select! {
                        _ = me.sharing.live.pair.notified() => {}
                        _ = tokio::time::sleep(every) => {}
                    }
                    let raw = me.sharing.call(&access, Method::GET, &room, None).await;
                    let answer = raw.ok().and_then(|r| serde_json::from_slice::<Answer>(&r).ok());
                    let Some(answer) = answer.and_then(|a| a.answer) else {
                        continue;
                    };
                    if last.as_ref() == Some(&answer) {
                        continue;
                    }
                    // A request lives for half a minute, and then the other PC sends a new one.
                    match me.let_in(&account, &key, &answer).await {
                        Ok(()) => return,
                        Err(e) => tracing::info!("Another PC could not be let in yet: {e}"),
                    }
                    last = Some(answer);
                }
            };
            let limit = Duration::from_millis(LIFETIME_MS as u64);
            let done = tokio::select! {
                r = tokio::time::timeout(limit, wait) => r.is_ok(),
                _ = stop.cancelled() => false,
                _ = me.stopped() => false,
            };
            if done {
                if let Some((p, _)) = me.pairings.offer.lock().unwrap().as_mut() {
                    p.done = true;
                }
                me.events.emit("success", None, "Your other PC is signed in");
            }
            let _ = me.sharing.call(&access, Method::DELETE, &room, None).await;
        });
        Ok(p)
    }

    pub fn cancel_pairing(&self) {
        if let Some((_, stop)) = self.pairings.offer.lock().unwrap().take() {
            stop.cancel();
        }
    }

    async fn let_in(&self, account: &str, key: &DriveKey, answer: &str) -> TdResult<()> {
        let raw = B64.decode(answer).map_err(|e| TdError::Crypto(e.to_string()))?;
        let request = key.open_blob(&raw)?;
        if self.is_sandbox() {
            return Ok(());
        }
        self.client_of(account)?.confirm_login(request).await
    }

    /// Takes the set-up from the other PC. The sign-in that is started next is confirmed there.
    pub async fn join_pairing(self: &Arc<Self>, name: &str, code: &str) -> TdResult<()> {
        if let Some(code) = chat_code(code) {
            return self.use_login_code(name, &code).await;
        }
        let code = clean_code(code)?;
        let key = key_of(code.clone()).await?;
        let wrong = "The name or the code is wrong, or the code is too old. Ask for a new one on your other PC.";
        let away = |()| TdError::Storage("This name cannot be reached. Check it, and your internet connection.".into());
        let mut found = Err(away(()));
        let mut room = String::new();
        for url in self.services_named(name).await? {
            room = format!("{url}/pair/{}", key.room());
            found = match self.sharing.http.get(&room).send().await {
                Ok(r) if r.status().is_success() => Ok(r),
                Ok(r) if r.status().as_u16() == 429 => Err(TdError::Storage("Too many tries. Wait a minute.".into())),
                Ok(_) => Err(TdError::InvalidInput(wrong.into())),
                Err(_) => Err(away(())),
            };
            if found.is_ok() {
                break;
            }
        }
        let res = found?;
        let offer: Offer = res.json().await.map_err(|_| TdError::InvalidInput(wrong.into()))?;
        self.import_setup(offer.offer.as_bytes(), &code).await?;

        self.pairings.joining.store(true, Relaxed);
        let me = self.clone();
        tokio::spawn(async move {
            let work = me.ask_to_be_let_in(&room, &key);
            tokio::select! {
                _ = tokio::time::timeout(Duration::from_millis(LIFETIME_MS as u64), work) => {}
                _ = me.stopped() => {}
            }
            me.pairings.joining.store(false, Relaxed);
        });
        Ok(())
    }

    pub fn stop_joining(&self) {
        self.pairings.joining.store(false, Relaxed);
    }

    async fn ask_to_be_let_in(&self, room: &str, key: &DriveKey) {
        let accounts = || self.config().accounts.iter().filter(|a| a.connected).count();
        let before = accounts();
        let mut sent = None;
        while self.is_joining() {
            let request = self.login_request();
            if request.is_some() && request != sent {
                let sealed = key.seal_blob(request.as_deref().unwrap_or_default());
                let Ok(sealed) = sealed else { return };
                let body = Answer {
                    answer: Some(B64.encode(sealed)),
                };
                match self.sharing.http.put(room).json(&body).send().await {
                    Ok(r) if r.status().is_success() => sent = request,
                    Ok(r) if r.status().as_u16() == 404 => return, // the code is too old
                    _ => {}
                }
            }
            let over = accounts() > before || self.login_state().step == LoginStep::Password;
            if over || (self.is_sandbox() && sent.is_some()) {
                return;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short() {
        for (url, name) in [
            ("https://orbstow-share.anna.workers.dev", "anna"),
            ("http://127.0.0.1:8787", "http://127.0.0.1:8787"),
        ] {
            assert_eq!(name_of(url), name);
        }
    }

    #[test]
    fn codes_are_read_as_people_type_them() {
        let code = new_code();
        let typed = format!(" {} ", pretty(&code).to_lowercase().replace('-', " "));
        assert_eq!(clean_code(&typed).unwrap(), code);
        for bad in ["", "ABC", "ABCDE-FGH0O", "ABCDE-FGHJKL"] {
            assert!(clean_code(bad).is_err(), "{bad}");
        }
    }
}
