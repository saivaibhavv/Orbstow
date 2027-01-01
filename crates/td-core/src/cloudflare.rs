//! Puts the sharing service into the user's own Cloudflare account, and updates it there.
//!
//! The built service comes with the app (`share/pack.mjs`). The user only has to paste an API token.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use reqwest::multipart::{Form, Part};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::secrets::{read_secret, write_secret};
use crate::sharing::{http_client, random_text, Access};
use crate::telegram::Bot;

const API: &str = "https://api.cloudflare.com/client/v4";
const BOT_FILE: &str = "sharing-bot.dat";

#[derive(Deserialize)]
struct Module {
    name: String,
    #[serde(rename = "type")]
    mime: String,
    data: String,
}

#[derive(Deserialize)]
struct Asset {
    path: String,
    hash: String,
    size: u64,
    #[serde(rename = "type")]
    mime: String,
    data: String,
}

/// See `share/pack.mjs`.
#[derive(Deserialize)]
pub struct Package {
    name: String,
    main: String,
    compatibility_date: String,
    bindings: Vec<Value>,
    migrations: Vec<Value>,
    run_worker_first: Vec<String>,
    crons: Vec<String>,
    modules: Vec<Module>,
    assets: Vec<Asset>,
    /// Changes with every change of the service.
    #[serde(skip)]
    pub version: String,
}

fn package_file() -> Option<PathBuf> {
    let app = std::env::current_exe().ok()?;
    let dir = app.parent()?;
    let places = [dir.join("vendor"), dir.to_path_buf()];
    places
        .into_iter()
        .map(|d| d.join("share.json.gz"))
        .find(|p| p.is_file())
}

impl Package {
    pub fn read(raw: &[u8]) -> TdResult<Self> {
        use sha2::{Digest, Sha256};
        let mut text = String::new();
        flate2::read::GzDecoder::new(raw).read_to_string(&mut text)?;
        let mut p: Self = serde_json::from_str(&text)?;
        p.version = hex::encode(&Sha256::digest(text.as_bytes())[..8]);
        Ok(p)
    }

    /// The one that came with this app.
    pub fn bundled() -> TdResult<Self> {
        let file = package_file()
            .ok_or_else(|| TdError::NotFound("The sharing service is not part of this copy of Orbstow".into()))?;
        Self::read(&std::fs::read(file)?)
    }

    /// Steps that the database still needs, from the version it has.
    fn migrations_from(&self, tag: Option<&str>) -> Option<Value> {
        let name = |m: &Value| m["tag"].as_str().map(String::from);
        let last = name(self.migrations.last()?)?;
        if tag == Some(&last) {
            return None;
        }
        let done = tag.and_then(|t| self.migrations.iter().position(|m| name(m).as_deref() == Some(t)));
        let steps: Vec<Value> = self.migrations[done.map_or(0, |i| i + 1)..]
            .iter()
            .cloned()
            .map(|mut m| {
                m.as_object_mut().map(|o| o.remove("tag"));
                m
            })
            .collect();
        let mut out = json!({ "new_tag": last, "steps": steps });
        if let Some(t) = tag {
            out["old_tag"] = json!(t);
        }
        Some(out)
    }
}

#[derive(Deserialize)]
struct Problem {
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct Answer<T> {
    result: Option<T>,
    #[serde(default)]
    errors: Option<Vec<Problem>>,
}

/// Cloudflare's interface, with the token of the user.
pub struct Cloudflare {
    http: reqwest::Client,
    api: String,
    token: String,
    /// For the address of an account that has none yet.
    name: Option<String>,
}

/// What the service needs to know and nobody else may see.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAccess<'a> {
    pub api_id: i32,
    pub api_hash: &'a str,
    pub token: &'a str,
    pub username: &'a str,
}

impl Cloudflare {
    pub fn new(token: &str) -> TdResult<Self> {
        Self::at(API, token)
    }

    #[doc(hidden)]
    pub fn at(api: &str, token: &str) -> TdResult<Self> {
        let token = token.trim();
        if token.len() < 20 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(TdError::InvalidInput(
                "This is not a Cloudflare API token. Copy the whole token.".into(),
            ));
        }
        Ok(Self {
            http: http_client()?,
            api: api.into(),
            token: token.into(),
            name: None,
        })
    }

    /// Makes addresses like `orbstow-share.anna.workers.dev` from the name on Telegram.
    pub fn for_user(mut self, username: Option<&str>) -> Self {
        let name = username.unwrap_or_default().to_lowercase().replace('_', "-");
        let fits = (3..=55).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        self.name = fits.then(|| name.trim_matches('-').to_string());
        self
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(180))
    }

    async fn send<T: DeserializeOwned>(&self, req: reqwest::RequestBuilder) -> TdResult<Option<T>> {
        let away = |_| TdError::Storage("Cloudflare cannot be reached. Check your internet connection.".into());
        let res = req.send().await.map_err(away)?;
        let status = res.status();
        let raw = res.bytes().await.map_err(away)?;
        let answer = serde_json::from_slice::<Answer<T>>(&raw);
        if status.is_success() {
            return Ok(answer?.result);
        }
        let first = answer.ok().and_then(|a| a.errors?.into_iter().next());
        tracing::info!("Cloudflare answered {status}");
        Err(match (status.as_u16(), first) {
            (401 | 403, _) => TdError::PermissionDenied(
                "Cloudflare does not accept this token. Create it with the button and copy all of it.".into(),
            ),
            (_, Some(p)) => TdError::Storage(format!("Cloudflare: {} ({})", p.message, p.code)),
            (n, None) => TdError::Storage(format!("Cloudflare answered with error {n}. Try again later.")),
        })
    }

    async fn need<T: DeserializeOwned>(&self, req: reqwest::RequestBuilder) -> TdResult<T> {
        let r = self.send(req).await?;
        r.ok_or_else(|| TdError::Storage("Cloudflare gave an empty answer. Try again later.".into()))
    }

    /// The account the token belongs to.
    pub async fn account(&self) -> TdResult<String> {
        #[derive(Deserialize)]
        struct Account {
            id: String,
        }
        let list: Vec<Account> = self.need(self.request(Method::GET, "/accounts?per_page=5")).await?;
        match &list[..] {
            [one] => Ok(one.id.clone()),
            [] => Err(TdError::PermissionDenied(
                "This token belongs to no account. Create it with the button.".into(),
            )),
            _ => Err(TdError::InvalidInput(
                "This token works for several accounts. Create one for a single account.".into(),
            )),
        }
    }

    /// `name.workers.dev` of the account. New accounts have none.
    async fn subdomain(&self, account: &str) -> TdResult<String> {
        #[derive(Deserialize)]
        struct Sub {
            subdomain: Option<String>,
        }
        let path = format!("/accounts/{account}/workers/subdomain");
        // Without one the answer is an error.
        if let Some(s) = self.own_subdomain(account).await {
            return Ok(s);
        }
        // Somebody else may have the name already.
        let names = self.name.iter().flat_map(|n| [n.clone(), format!("{n}-files")]);
        let chance = format!("files-{}", hex::encode(rand::random::<[u8; 4]>()));
        let mut last = TdError::Storage("Cloudflare gave no address".into());
        for name in names.chain([chance]) {
            let wish = self.request(Method::PUT, &path).json(&json!({ "subdomain": name }));
            match self.need::<Sub>(wish).await {
                Ok(r) => return Ok(r.subdomain.unwrap_or(name)),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    pub(crate) async fn own_subdomain(&self, account: &str) -> Option<String> {
        #[derive(Deserialize)]
        struct Sub {
            subdomain: Option<String>,
        }
        let path = format!("/accounts/{account}/workers/subdomain");
        let r = self.send::<Sub>(self.request(Method::GET, &path)).await;
        r.ok().flatten()?.subdomain.filter(|s| !s.is_empty())
    }

    /// Where the service of this account is, or would be.
    pub async fn address(&self, script: &str) -> TdResult<Option<String>> {
        let sub = self.own_subdomain(&self.account().await?).await;
        Ok(sub.map(|s| format!("https://{script}.{s}.workers.dev")))
    }

    /// Sends the files of the page that Cloudflare does not have yet.
    async fn send_assets(&self, script: &str, p: &Package) -> TdResult<String> {
        #[derive(Deserialize)]
        struct Session {
            jwt: Option<String>,
            #[serde(default)]
            buckets: Vec<Vec<String>>,
        }
        let manifest: BTreeMap<&str, Value> = p
            .assets
            .iter()
            .map(|a| (&*a.path, json!({ "hash": a.hash, "size": a.size })))
            .collect();
        let req = self.request(Method::POST, &format!("{script}/assets-upload-session"));
        let s: Session = self.need(req.json(&json!({ "manifest": manifest }))).await?;
        let by_hash: HashMap<&str, &Asset> = p.assets.iter().map(|a| (&*a.hash, a)).collect();
        let account = script.split("/workers/").next().unwrap_or_default();
        let pass = s.jwt.clone().unwrap_or_default();
        let mut done = s.jwt;
        for bucket in &s.buckets {
            let mut form = Form::new();
            for hash in bucket {
                let a = by_hash
                    .get(&**hash)
                    .ok_or_else(|| TdError::Storage("Cloudflare asked for an unknown file".into()))?;
                let part = Part::text(a.data.clone()).file_name(hash.clone());
                form = form.part(hash.clone(), part.mime_str(&a.mime).map_err(odd)?);
            }
            let url = format!("{}{account}/workers/assets/upload?base64=true", self.api);
            let req = self.http.post(url).bearer_auth(&pass).multipart(form);
            let r: Option<Session> = self.send(req.timeout(Duration::from_secs(300))).await?;
            if let Some(jwt) = r.and_then(|r| r.jwt) {
                done = Some(jwt);
            }
        }
        done.ok_or_else(|| TdError::Storage("Cloudflare did not accept the files of the page".into()))
    }

    /// Installs or updates the service and returns its address. Without `secrets` it keeps its own.
    pub async fn install(&self, p: &Package, secrets: Option<(&str, &str)>) -> TdResult<String> {
        #[derive(Deserialize)]
        struct Script {
            id: String,
            migration_tag: Option<String>,
        }
        let account = self.account().await?;
        let sub = self.subdomain(&account).await?;
        let all: Vec<Script> = self
            .need(self.request(Method::GET, &format!("/accounts/{account}/workers/scripts")))
            .await?;
        let old = all.iter().find(|s| s.id == p.name);
        let script = format!("/accounts/{account}/workers/scripts/{}", p.name);
        let jwt = self.send_assets(&script, p).await?;

        let mut bindings = p.bindings.clone();
        let mut meta = json!({
            "main_module": p.main,
            "compatibility_date": p.compatibility_date,
            "assets": { "jwt": jwt, "config": { "run_worker_first": p.run_worker_first } },
            "observability": { "enabled": false },
        });
        match secrets {
            Some((key, access)) => {
                for (name, text) in [("KEY", key), ("ACCESS", access)] {
                    bindings.push(json!({ "type": "secret_text", "name": name, "text": text }));
                }
            }
            None => meta["keep_bindings"] = json!(["secret_text"]),
        }
        meta["bindings"] = json!(bindings);
        if let Some(m) = p.migrations_from(old.and_then(|s| s.migration_tag.as_deref())) {
            meta["migrations"] = m;
        }
        let mut form = Form::new().part(
            "metadata",
            Part::text(meta.to_string()).mime_str("application/json").map_err(odd)?,
        );
        for m in &p.modules {
            let data = B64.decode(&m.data).map_err(|e| TdError::Storage(e.to_string()))?;
            let part = Part::bytes(data).file_name(m.name.clone());
            form = form.part(m.name.clone(), part.mime_str(&m.mime).map_err(odd)?);
        }
        self.send::<Value>(self.request(Method::PUT, &script).multipart(form))
            .await?;
        let on = json!({ "enabled": true, "previews_enabled": false });
        self.send::<Value>(self.request(Method::POST, &format!("{script}/subdomain")).json(&on))
            .await?;
        let crons: Vec<Value> = p.crons.iter().map(|c| json!({ "cron": c })).collect();
        self.send::<Value>(self.request(Method::PUT, &format!("{script}/schedules")).json(&crons))
            .await?;
        Ok(format!("https://{}.{sub}.workers.dev", p.name))
    }
}

fn odd(e: reqwest::Error) -> TdError {
    TdError::Storage(e.to_string())
}

const OTHER_ACCOUNT: &str = "Your links belong to another Cloudflare account";

impl DriveEngine {
    /// Makes the bot once and keeps it, so a second try does not make another one.
    async fn sharing_bot(&self) -> TdResult<Bot> {
        let file = self.data_dir().join(BOT_FILE);
        if let Some(raw) = read_secret(&file)? {
            return Ok(serde_json::from_slice(&raw)?);
        }
        let first = self.config().accounts.into_iter().find(|a| a.connected);
        let acc = first.and_then(|a| self.accounts().get(&a.id));
        let acc = acc.ok_or_else(|| TdError::AuthRequired("Sign in with your Telegram account first".into()))?;
        let bot = acc.create_bot().await?;
        write_secret(&file, &serde_json::to_vec(&bot)?)?;
        Ok(bot)
    }

    /// Turns on sharing with the user's own Cloudflare account. Changing to another account ends
    /// the links there, so that needs `replace`.
    pub async fn setup_sharing(&self, token: &str, replace: bool) -> TdResult<()> {
        let _one = self.sharing.setup.lock().await;
        let r = self.setup_steps(token, replace).await;
        self.set_setup_step(None);
        r
    }

    async fn setup_steps(&self, token: &str, replace: bool) -> TdResult<()> {
        if self.is_sandbox() {
            return Err(TdError::InvalidInput(
                "The sandbox has no bot. Connect a service instead.".into(),
            ));
        }
        let credentials = self.credentials();
        let Some((api_id, api_hash)) = credentials.telegram() else {
            return Err(TdError::AuthRequired(
                "Enter your Telegram app credentials first".into(),
            ));
        };
        self.set_setup_step(Some("Checking the token"));
        let me = match self.main_account().and_then(|a| self.client_of(&a)) {
            Ok(c) => c.me().await.ok().flatten().and_then(|u| u.username),
            Err(_) => None,
        };
        let cf = Cloudflare::new(token)?.for_user(me.as_deref());
        cf.account().await?;
        let package = tokio::task::spawn_blocking(Package::bundled)
            .await
            .map_err(|e| TdError::Storage(e.to_string()))??;
        // Another PC may have set it up. Its links and its key stay valid.
        let known = match self.sharing_access() {
            Some(a) => Some(a),
            None => self.noted_service().await?.map(|(url, key)| Access { url, key }),
        };
        let address = cf.address(&package.name).await?;
        let (here, other): (Option<_>, Option<_>) = match known {
            Some(a) if address.as_ref() == Some(&a.url) => (Some(a), None),
            k => (None, k),
        };
        if let Some(a) = other.as_ref().filter(|_| !replace) {
            if self.has_links(a).await {
                return Err(TdError::AlreadyExists(OTHER_ACCOUNT.into()));
            }
        }
        if let Some(access) = here {
            self.set_setup_step(Some("Updating your service"));
            if cf.install(&package, None).await? == access.url {
                self.use_service(access).await?;
                return self.keep_cloudflare(token, &package.version);
            }
        }
        self.set_setup_step(Some("Creating a bot on Telegram"));
        let bot = self.sharing_bot().await?;
        self.set_setup_step(Some("Installing the service at Cloudflare"));
        let key = random_text(32);
        let access = serde_json::to_string(&BotAccess {
            api_id,
            api_hash,
            token: &bot.token,
            username: &bot.username,
        })?;
        let url = cf.install(&package, Some((&key, &access))).await?;
        self.set_setup_step(Some("Waiting for the service to start"));
        let access = Access { url, key };
        // A new address takes a moment until it is known everywhere.
        let mut tries = 0;
        loop {
            match self.use_service(access.clone()).await {
                Ok(()) => break,
                Err(e) if tries >= 30 => return Err(e),
                Err(_) => tries += 1,
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
        self.keep_cloudflare(token, &package.version)?;
        if let Some(old) = other {
            self.forget_setup(&old).await;
        }
        Ok(())
    }

    /// Installs the service that came with a new version of the app.
    pub(crate) async fn update_service(&self) -> TdResult<()> {
        let Some((token, installed)) = self.cloudflare() else {
            return Ok(());
        };
        let package = tokio::task::spawn_blocking(Package::bundled)
            .await
            .map_err(|e| TdError::Storage(e.to_string()))??;
        if package.version == installed {
            return Ok(());
        }
        let _one = self.sharing.setup.lock().await;
        Cloudflare::new(&token)?.install(&package, None).await?;
        self.keep_cloudflare(&token, &package.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_database_steps_are_sent() {
        let p: Package = serde_json::from_value(json!({
            "name": "x", "main": "w.js", "compatibility_date": "2026-12-01", "bindings": [], "run_worker_first": [],
            "crons": [], "modules": [], "assets": [],
            "migrations": [{ "tag": "v1", "new_sqlite_classes": ["A"] }, { "tag": "v2", "new_sqlite_classes": ["B"] }],
        }))
        .unwrap();
        let first = p.migrations_from(None).unwrap();
        assert_eq!(first["steps"].as_array().unwrap().len(), 2);
        assert!(first.get("old_tag").is_none());
        let next = p.migrations_from(Some("v1")).unwrap();
        assert_eq!(
            next,
            json!({ "old_tag": "v1", "new_tag": "v2", "steps": [{ "new_sqlite_classes": ["B"] }] })
        );
        assert!(p.migrations_from(Some("v2")).is_none());
    }

    #[test]
    fn obvious_mistakes_are_no_tokens() {
        assert!(Cloudflare::new("hello").is_err());
        assert!(Cloudflare::new("two words that are long enough to pass").is_err());
        assert!(Cloudflare::new(&"a1_-".repeat(10)).is_ok());
    }
}
