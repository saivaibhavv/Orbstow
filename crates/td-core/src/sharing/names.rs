//! The user's own name in the address, `anna.orbstow-share.workers.dev`.
//!
//! The names belong to Orbstow's account at Cloudflare, see `share/names`. A name only leads visitors
//! to the user's own service. The PCs never go through it: their key goes straight to the service.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::OnceLock;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::{clean_url, Access, WORKER};
use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::util::now_ms;

/// Where a name leads. The name `names` is the service that gives them out.
const PLACE: &str = "https://{}.orbstow-share.workers.dev";
const ROOT: &str = ".orbstow-share.workers.dev";
/// Cloudflare needs a moment until a new address works.
const PATIENCE: Duration = Duration::from_secs(90);
/// It has many servers, and the first ones that know the address are not all of them.
const ENOUGH: u32 = 10;
const GAP: Duration = Duration::from_millis(800);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameState {
    Free,
    Taken,
    Yours,
    Invalid,
    /// All names are given out.
    Full,
    /// The name service does not accept this sharing service.
    Unknown,
    Busy,
    Away,
}

#[derive(Deserialize)]
struct Said {
    state: NameState,
    target: Option<String>,
}

#[derive(Default)]
pub(super) struct Names(OnceLock<String>);

impl Names {
    /// The address people see.
    pub(super) fn address(&self, name: &str) -> String {
        let place = self
            .0
            .get_or_init(|| std::env::var("ORBSTOW_NAMES").unwrap_or_else(|_| PLACE.into()));
        place.replace("{}", name)
    }

    /// Names of this PC, in tests, work at once.
    fn gap(&self) -> Duration {
        match self.address("names").starts_with("https:") {
            true => GAP,
            false => Duration::from_millis(10),
        }
    }

    fn desk(&self, name: &str) -> String {
        format!("{}/names/{name}", self.address("names"))
    }
}

/// Proves to the service that a visit came through the name. `share/src/front.ts` does the same.
fn front(key: &str, name: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any length is fine");
    mac.update(format!("front\n{name}").as_bytes());
    URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

fn host(url: &str) -> &str {
    url.split_once("://").map_or(url, |u| u.1)
}

pub(crate) fn looks_like_name(n: &str) -> bool {
    let inner = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (3..=30).contains(&n.len()) && n.bytes().all(inner) && !n.starts_with('-') && !n.ends_with('-') && !n.contains("--")
}

fn refusal(s: NameState) -> TdError {
    match s {
        NameState::Free | NameState::Yours | NameState::Away => {
            TdError::Storage("The name could not be changed. Try again later.".into())
        }
        NameState::Taken => TdError::AlreadyExists("This name is taken".into()),
        NameState::Invalid => TdError::InvalidInput("Use 3 to 30 small letters, digits and single hyphens".into()),
        NameState::Full => TdError::Storage("All names are given out at the moment. Your address still works.".into()),
        NameState::Unknown => {
            TdError::Storage("Your sharing service did not confirm the name. Try again later.".into())
        }
        NameState::Busy => TdError::Storage("Too many tries. Wait a minute.".into()),
    }
}

impl DriveEngine {
    /// For tests: names are given out here, `{}` stands for the name.
    #[doc(hidden)]
    pub fn use_names_at(&self, place: &str) {
        let _ = self.sharing.names.0.set(place.into());
    }

    async fn ask_names(&self, method: Method, url: &str, body: Option<serde_json::Value>) -> TdResult<Said> {
        let away = |_| TdError::Storage("The names cannot be reached. Check your internet connection.".into());
        let mut req = self.sharing.http.request(method, url);
        if let Some(b) = &body {
            req = req.json(b);
        }
        let res = req.send().await.map_err(away)?;
        let is_busy = res.status() == StatusCode::TOO_MANY_REQUESTS;
        match res.json().await {
            Ok(said) => Ok(said),
            Err(_) if is_busy => Err(refusal(NameState::Busy)),
            Err(_) => Err(refusal(NameState::Away)),
        }
    }

    /// The name on Telegram, if it can be one here.
    pub async fn suggested_name(&self) -> Option<String> {
        let me = self.client_of(&self.main_account().ok()?).ok()?.me().await.ok()??;
        let name = me.username?.to_lowercase().replace('_', "-");
        looks_like_name(&name).then_some(name)
    }

    pub async fn check_name(&self, name: &str) -> TdResult<NameState> {
        let access = self.sharing.service()?.access;
        if !looks_like_name(name) {
            return Ok(NameState::Invalid);
        }
        if self.sharing.name().as_deref() == Some(name) {
            return Ok(NameState::Yours);
        }
        let url = format!("{}?for={}", self.sharing.names.desk(name), host(&access.url));
        let said = self.ask_names(Method::GET, &url, None).await?;
        let mine = said.target.as_deref().map(host) == Some(host(&access.url));
        Ok(if mine { NameState::Yours } else { said.state })
    }

    async fn change_at_names(&self, method: Method, access: &Access, name: &str) -> TdResult<NameState> {
        let body = serde_json::json!({ "target": host(&access.url), "front": front(&access.key, name) });
        let said = self
            .ask_names(method, &self.sharing.names.desk(name), Some(body))
            .await?;
        Ok(said.state)
    }

    async fn tell_name(&self, access: &Access, name: Option<&str>) -> TdResult<()> {
        let body = serde_json::to_vec(&serde_json::json!({ "name": name }))?;
        self.sharing.call(access, Method::PUT, "name", Some(body)).await?;
        self.change_service(|s| {
            s.name = name.map(Into::into);
            (s.wanted_name, s.instead_of) = (None, None);
        })
    }

    pub(super) fn keep_name(&self, name: Option<String>) -> TdResult<()> {
        if self.sharing.name() == name {
            return Ok(());
        }
        self.change_service(|s| s.name = name)
    }

    /// Takes a name, instead of the one before. Tells whether it works already.
    pub async fn take_name(&self, name: &str) -> TdResult<bool> {
        let access = self.sharing.service()?.access;
        if !looks_like_name(name) {
            return Err(refusal(NameState::Invalid));
        }
        // An older service cannot tell its visitors apart when they come through a name.
        let state = self.read_state(&access).await?;
        if state.web.is_none() {
            return Err(TdError::InvalidInput(
                "Your sharing service needs an update first. This happens on its own.".into(),
            ));
        }
        let _one = self.sharing.naming.lock().await;
        // Two places have to agree. If this is interrupted between them, `confirm_name` ends it.
        self.change_service(|s| (s.wanted_name, s.instead_of) = (Some(name.into()), state.name))?;
        let r = self.change_at_names(Method::PUT, &access, name).await;
        match r {
            Ok(NameState::Yours) => {}
            Ok(s) => {
                if s != NameState::Away {
                    self.change_service(|s| s.wanted_name = None)?;
                }
                return Err(refusal(s));
            }
            Err(e) => {
                self.look_at_name_soon();
                return Err(e);
            }
        }
        if let Err(e) = self.tell_name(&access, Some(name)).await {
            self.look_at_name_soon();
            return Err(e);
        }
        let check = format!("{}/name-check", self.sharing.names.address(name));
        let works = async {
            let mut in_a_row = 0;
            while in_a_row < ENOUGH {
                let res = self.sharing.http.get(&check).header("connection", "close").send().await;
                match res.is_ok_and(|r| r.status() == StatusCode::NO_CONTENT) {
                    true => in_a_row += 1,
                    false => in_a_row = 0,
                }
                tokio::time::sleep(self.sharing.names.gap()).await;
            }
        };
        Ok(tokio::time::timeout(PATIENCE, works).await.is_ok())
    }

    fn look_at_name_soon(&self) {
        self.sharing.next_sweep_ms.store(now_ms() + 60_000, Relaxed);
    }

    /// Back to the address of the service itself.
    pub async fn give_up_name(&self) -> TdResult<()> {
        let access = self.sharing.service()?.access;
        let _one = self.sharing.naming.lock().await;
        let Some(name) = self.sharing.name() else {
            return Ok(());
        };
        match self.change_at_names(Method::DELETE, &access, &name).await? {
            NameState::Free | NameState::Taken => self.tell_name(&access, None).await,
            s => Err(refusal(s)),
        }
    }

    /// Once a day, and after a move: the name leads to where the service is now.
    pub async fn confirm_name(&self) -> TdResult<()> {
        let access = self.sharing.service()?.access;
        let _one = self.sharing.naming.lock().await;
        let now = self.read_state(&access).await?.name;
        if let Some((name, instead_of)) = self.sharing.wanted_name() {
            if now != instead_of {
                // Another PC has chosen a name since then, or the service knows this one already.
                self.change_service(|s| s.wanted_name = None)?;
            } else {
                match self.change_at_names(Method::PUT, &access, &name).await? {
                    NameState::Yours => return self.tell_name(&access, Some(&name)).await,
                    s @ (NameState::Away | NameState::Busy) => return Err(refusal(s)),
                    _ => self.change_service(|s| s.wanted_name = None)?,
                }
            }
        }
        // Another PC may have changed it.
        let Some(name) = now else {
            return self.keep_name(None);
        };
        match self.change_at_names(Method::PUT, &access, &name).await? {
            NameState::Yours => self.keep_name(Some(name)),
            // The service was away for so long that somebody else has it now.
            NameState::Taken => self.tell_name(&access, None).await,
            s => Err(refusal(s)),
        }
    }

    /// The services that somebody can mean with what they type at a sign-in, the likeliest first.
    pub(crate) async fn services_named(&self, typed: &str) -> TdResult<Vec<String>> {
        let typed = typed.trim().trim_end_matches('/').to_lowercase();
        let short = host(&typed).split('/').next().unwrap_or_default();
        let short = short.strip_suffix(":443").unwrap_or(short);
        let is_ours = short.ends_with(ROOT);
        let name = short.strip_suffix(ROOT).unwrap_or(short);
        let is_plain = !name.contains(['.', ':', '/']);
        let mut all = Vec::new();
        if looks_like_name(name) {
            let said = self.ask_names(Method::GET, &self.sharing.names.desk(name), None).await;
            match said {
                Ok(s) if is_ours && s.target.is_none() && s.state == NameState::Busy => return Err(refusal(s.state)),
                Ok(s) => all.extend(s.target.map(|t| clean_url(&t)).transpose()?),
                Err(e) if is_ours => return Err(e),
                Err(e) => tracing::info!("The names do not answer: {e}"),
            }
        }
        if is_ours {
            if all.is_empty() {
                return Err(TdError::InvalidInput("Nobody has this name. Check it.".into()));
            }
        } else if is_plain {
            all.push(clean_url(&format!("{WORKER}.{name}.workers.dev"))?);
        } else {
            all.push(clean_url(&typed)?);
        }
        all.dedup();
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked_before_anybody_is_asked() {
        for good in ["anna", "a1b", "anna-b-2", &"x".repeat(30)] {
            assert!(looks_like_name(good), "{good}");
        }
        for bad in [
            "",
            "ab",
            "-anna",
            "anna-",
            "a--b",
            "Anna",
            "a.b",
            "änna",
            &"x".repeat(31),
        ] {
            assert!(!looks_like_name(bad), "{bad}");
        }
    }

    #[test]
    fn the_proof_is_the_one_the_service_makes() {
        // From `frontKey("test-key", "anna")` in `share/src/front.ts`.
        assert_eq!(front("test-key", "anna"), "Ij7OMjaHmCdkrj-QOMkaLFy0zQMfLvfoAxsEi9EECBc");
    }
}
