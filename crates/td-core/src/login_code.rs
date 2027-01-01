//! Signs in another PC of the user with a code in their own Telegram chat, when no other PC and no
//! setup file is at hand.
//!
//! A signed-in PC leaves the set-up at the user's own sharing service, locked with the key of that
//! service. Asked by the new PC, the user's own bot writes a code to the user's chat. Whoever has
//! the code gets the set-up once. The sign-in at Telegram follows as on every new PC.
//!
//! The same set-up comes back after a sign-in with phone or QR code, see `bring_back_setup`.

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::util::now_ms;

const AGAIN_MS: i64 = 10 * 60_000;

#[derive(Serialize)]
struct Owner {
    chat: i64,
    setup: String,
    /// Checksum of the one it was made from. The service refuses it when that is not the latest.
    replaces: Option<String>,
}

#[derive(Deserialize)]
struct Reachable {
    reachable: bool,
}

#[derive(Deserialize)]
struct Unlocked {
    key: String,
    setup: String,
}

/// Codes from the chat have eight digits and nothing else.
pub(crate) fn chat_code(raw: &str) -> Option<String> {
    let code: String = raw.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit())).then_some(code)
}

fn away<E>(_: E) -> TdError {
    TdError::Storage("This name cannot be reached. Check it, and your internet connection.".into())
}

impl DriveEngine {
    /// The service that sends codes and takes them back. With a name of the user's own that is the
    /// one it leads to, and nobody else gets the code.
    async fn service_named(&self, name: &str) -> TdResult<String> {
        let first = self.services_named(name).await?.into_iter().next();
        first.ok_or_else(|| away(()))
    }

    /// Leaves the set-up at the service, after each start and after every change.
    pub(crate) async fn keep_owner_known(&self) {
        let Ok(mark) = self.setup_mark().await else { return };
        {
            let mut told = self.sharing.owner_told.lock().unwrap();
            if told.0 == mark && now_ms() < told.1 {
                return;
            }
            *told = (mark.clone(), now_ms() + AGAIN_MS);
        }
        if let Err(e) = self.tell_owner().await {
            tracing::info!("The set-up was not saved yet: {e}");
            return;
        }
        *self.sharing.owner_told.lock().unwrap() = (mark, i64::MAX);
    }

    pub async fn tell_owner(&self) -> TdResult<()> {
        let access = self.sharing.service_access()?;
        let accounts = self.config().accounts;
        let account = accounts.iter().find(|a| a.connected && a.user_id > 0);
        let account = account.ok_or_else(|| TdError::AuthRequired("Nobody is signed in".into()))?;
        let tell = async || -> TdResult<bool> {
            let mut tries = 0;
            loop {
                let (setup, old) = self.setup_to_keep(&access).await?;
                let body = serde_json::to_vec(&Owner {
                    chat: account.user_id,
                    setup: String::from_utf8_lossy(&setup).into_owned(),
                    replaces: old.map(|o| hex::encode(Sha256::digest(o))),
                })?;
                let put = reqwest::Method::PUT;
                match self.sharing.call(&access, put, "owner", Some(body)).await {
                    Ok(raw) => return Ok(serde_json::from_slice::<Reachable>(&raw)?.reachable),
                    // Another PC was faster. Its changes must not be lost.
                    Err(TdError::AlreadyExists(_)) if tries < 4 => tries += 1,
                    Err(e) => return Err(e),
                }
            }
        };
        let reachable = tell().await? || self.is_sandbox();
        // This channel names the service, so that a sign-in without a code finds it too.
        self.shared_channel(Some(&account.id)).await?;
        if reachable {
            return Ok(());
        }
        // Telegram lets a bot write only to people who have written to it first.
        let bot = self.sharing.bot_name();
        let bot = bot.ok_or_else(|| TdError::NotFound("The service has no bot".into()))?;
        self.client_of(&account.id)?.start_bot(&bot).await?;
        match tell().await? {
            true => Ok(()),
            false => Err(TdError::Storage("The bot cannot write to this account".into())),
        }
    }

    /// Lets the service send a code to the user's own chat.
    pub async fn request_login_code(&self, name: &str) -> TdResult<()> {
        let url = self.service_named(name).await?;
        let res = self.sharing.http.post(format!("{url}/login")).send().await;
        match res.map_err(away)?.status() {
            s if s.is_success() => Ok(()),
            StatusCode::NOT_FOUND => Err(TdError::InvalidInput(
                "This name cannot send codes yet. Open Orbstow once on your other PC, or use a setup file.".into(),
            )),
            StatusCode::TOO_MANY_REQUESTS => Err(TdError::Storage(
                "Too many codes were sent. Try again in an hour, or use a setup file.".into(),
            )),
            StatusCode::BAD_GATEWAY => Err(TdError::Storage(
                "Telegram did not deliver the code. Try again in a moment.".into(),
            )),
            _ => Err(away(())),
        }
    }

    pub(crate) async fn use_login_code(&self, name: &str, code: &str) -> TdResult<()> {
        let url = self.service_named(name).await?;
        let body = serde_json::json!({ "code": code });
        let res = self.sharing.http.put(format!("{url}/login")).json(&body).send().await;
        let res = res.map_err(away)?;
        match res.status() {
            s if s.is_success() => {}
            StatusCode::TOO_MANY_REQUESTS => return Err(TdError::Storage("Too many tries. Wait a minute.".into())),
            _ => {
                return Err(TdError::InvalidInput(
                    "The name or the code is wrong, or the code is too old. Let the bot send a new one.".into(),
                ))
            }
        }
        let got: Unlocked = res.json().await.map_err(away)?;
        self.import_setup(got.setup.as_bytes(), &got.key).await
    }
}

#[cfg(test)]
mod tests {
    use super::chat_code;

    #[test]
    fn codes_from_the_chat_are_told_apart() {
        assert_eq!(chat_code(" 1234 5678 ").as_deref(), Some("12345678"));
        for other in ["1234567", "ABCDE-FGHJK", "2345678923", ""] {
            assert_eq!(chat_code(other), None, "{other}");
        }
    }
}
