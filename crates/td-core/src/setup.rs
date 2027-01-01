//! The user's own access data for Telegram, and the file that carries a set-up to another PC.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};

use crate::cloudflare::Package;
use crate::config::{AppConfig, ThemeMode};
use crate::crypto::{CryptoMetadata, DriveKey};
use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::secrets::{read_secret, write_secret};
use crate::sharing::Access;
use crate::telegram::AccountClient;

const FILE: &str = "credentials.dat";
/// Keys of encrypted drives that came with a set-up, until the drives are added.
const KEYS: &str = "drive-keys.dat";
const SETUP_APP: &str = "orbstow-setup";

/// Every user registers their own app with Telegram. Kept encrypted for this Windows user.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credentials {
    pub api_id: i32,
    pub api_hash: String,
}

impl Credentials {
    pub fn load(dir: &Path, config: &mut AppConfig) -> TdResult<Self> {
        if let Some(raw) = read_secret(&dir.join(FILE))? {
            return Ok(serde_json::from_slice(&raw)?);
        }
        // Earlier versions wrote them into the config file.
        let old = Self {
            api_id: config.api_id,
            api_hash: config.api_hash_secret.take().unwrap_or_default(),
        };
        if old.telegram().is_none() {
            return Ok(Self::default());
        }
        old.save(dir)?;
        Ok(old)
    }

    pub fn save(&self, dir: &Path) -> TdResult<()> {
        write_secret(&dir.join(FILE), &serde_json::to_vec(self)?)
    }

    pub fn telegram(&self) -> Option<(i32, &str)> {
        (self.api_id > 0 && !self.api_hash.is_empty()).then_some((self.api_id, self.api_hash.as_str()))
    }
}

/// Settings of a drive that Telegram does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownDrive {
    pub tag: String,
    pub label: String,
    pub letter: String,
    pub color: String,
}

/// Whether the user's service may keep the keys of encrypted drives. The newest choice of all PCs counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeepKeys {
    pub on: bool,
    pub at: i64,
}

/// Everything the user has typed once, for the next PC. Sign-ins are left out: Telegram ends a
/// session that is used on two PCs.
#[derive(Serialize, Deserialize)]
pub(crate) struct Setup {
    credentials: Credentials,
    theme: ThemeMode,
    start_on_login: bool,
    check_updates: bool,
    install_updates: bool,
    automatic: bool,
    auto_sync_interval_min: u32,
    max_concurrent_uploads: u32,
    drives: Vec<KnownDrive>,
    /// The user's service for public links.
    #[serde(default)]
    sharing: Option<Access>,
    /// The API token for that service, so the other PC is connected as well.
    #[serde(default)]
    cloudflare: Option<String>,
    /// Keys of encrypted drives by tag. They replace the passphrase.
    #[serde(default)]
    drive_keys: BTreeMap<String, String>,
    #[serde(default)]
    keep_keys: KeepKeys,
    #[serde(default)]
    phone: String,
}

impl Setup {
    /// Adds what only the older one knows, because each PC may have other drives.
    fn complete(&mut self, old: Setup) {
        if old.keep_keys.at > self.keep_keys.at {
            self.keep_keys = old.keep_keys;
        }
        for d in old.drives {
            let test = d.tag.starts_with(crate::devices::TEST_TAG);
            if !test && !self.drives.iter().any(|x| x.tag == d.tag) {
                self.drives.push(d);
            }
        }
        for (tag, key) in old.drive_keys {
            self.drive_keys.entry(tag).or_insert(key);
        }
        if !self.keep_keys.on {
            self.drive_keys.clear();
        }
        self.sharing = self.sharing.take().or(old.sharing);
        self.cloudflare = self.cloudflare.take().or(old.cloudflare);
        if self.phone.is_empty() {
            self.phone = old.phone;
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SealedSetup {
    app: String,
    version: u32,
    key: CryptoMetadata,
    data: String,
}

async fn slow<T: Send + 'static>(f: impl FnOnce() -> TdResult<T> + Send + 'static) -> TdResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| TdError::Crypto(e.to_string()))?
}

impl DriveEngine {
    /// Checks the credentials with Telegram and keeps them. Accounts stay signed in.
    pub async fn set_credentials(&self, api_id: i32, api_hash: &str) -> TdResult<()> {
        let api_hash = api_hash.trim().to_lowercase();
        if api_id <= 0 || api_hash.len() != 32 || !api_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(TdError::InvalidInput(
                "The App api_id is a number and the App api_hash has 32 characters. Copy both from my.telegram.org."
                    .into(),
            ));
        }
        if !self.is_sandbox() {
            let dir = self.data_dir().join("accounts").join("pending-check");
            let client = AccountClient::open(&dir.join("session.dat"), api_id, &api_hash)?;
            let checked = tokio::time::timeout(Duration::from_secs(40), client.poll_qr()).await;
            drop(client);
            let _ = std::fs::remove_dir_all(&dir);
            checked.map_err(|_| TdError::Offline("no answer".into()))??;
        }
        self.use_credentials(Credentials { api_id, api_hash })
    }

    /// Writes an encrypted file for another PC.
    pub async fn export_setup(&self, passphrase: &str) -> TdResult<Vec<u8>> {
        seal(self.setup().await?, passphrase).await
    }

    async fn setup(&self) -> TdResult<Setup> {
        let c = self.config();
        let credentials = self.credentials();
        if credentials.telegram().is_none() {
            return Err(TdError::InvalidInput("There is nothing to export yet".into()));
        }
        // Keys of drives that were not added here yet are passed on.
        let mut drive_keys = self.kept_keys();
        for d in &c.drives {
            let key = self.runtime(Some(&d.id)).await.ok().and_then(|rt| rt.key());
            if let Some(key) = key {
                drive_keys.insert(d.marker_tag.clone(), B64.encode(key.to_bytes()));
            }
        }
        let mut drives: Vec<KnownDrive> = c
            .drives
            .iter()
            .map(|d| KnownDrive {
                tag: d.marker_tag.clone(),
                label: d.label.clone(),
                letter: d.letter.clone(),
                color: d.color.clone(),
            })
            .collect();
        let more = c.known_drives.into_iter();
        let more: Vec<_> = more.filter(|k| !drives.iter().any(|d| d.tag == k.tag)).collect();
        drives.extend(more);
        let phone = c.accounts.iter().find(|a| a.connected).map(|a| a.phone.clone());
        Ok(Setup {
            credentials,
            theme: c.theme,
            start_on_login: c.start_on_login,
            check_updates: c.check_updates,
            install_updates: c.install_updates,
            automatic: c.automatic,
            auto_sync_interval_min: c.auto_sync_interval_min,
            max_concurrent_uploads: c.max_concurrent_uploads,
            drives,
            sharing: self.sharing_access(),
            cloudflare: self.cloudflare().map(|c| c.0),
            drive_keys,
            keep_keys: c.keep_keys,
            phone: phone.unwrap_or_default(),
        })
    }

    /// Something that changes with the set-up, without looking at the service.
    pub(crate) async fn setup_mark(&self) -> TdResult<String> {
        use sha2::Digest;
        let raw = serde_json::to_vec(&self.setup().await?)?;
        Ok(hex::encode(sha2::Sha256::digest(raw)))
    }

    /// The set-up for the user's own service, together with what other PCs have left there.
    /// Also returns what it replaces, see [`Self::kept_at`].
    pub(crate) async fn setup_to_keep(&self, access: &Access) -> TdResult<(Vec<u8>, Option<String>)> {
        let sealed = self.kept_at(access).await?;
        let old = match &sealed {
            Some(s) => open_kept(s, access).await,
            None => None,
        };
        if let Some(theirs) = old.as_ref().map(|o| o.keep_keys) {
            self.change_config(|c| {
                if theirs.at > c.keep_keys.at {
                    c.keep_keys = theirs;
                }
            })?;
        }
        // Read after the wait for the service, because the user may have changed something meanwhile.
        let mut new = self.setup().await?;
        if let Some(old) = old {
            new.complete(old);
        }
        new.keep_keys = self.config().keep_keys;
        if !new.keep_keys.on {
            new.drive_keys.clear();
        }
        Ok((seal(new, &access.key).await?, sealed))
    }

    /// What the user's PCs have left at their service.
    async fn kept_setup(&self, access: &Access) -> TdResult<Option<Setup>> {
        Ok(match self.kept_at(access).await? {
            Some(s) => open_kept(&s, access).await,
            None => None,
        })
    }

    /// The same, still locked.
    async fn kept_at(&self, access: &Access) -> TdResult<Option<String>> {
        #[derive(Deserialize)]
        struct Kept {
            setup: Option<String>,
        }
        let raw = match self.sharing.call(access, reqwest::Method::GET, "owner", None).await {
            Ok(raw) => raw,
            // A service from before version 1.0 does not have it.
            Err(TdError::PermissionDenied(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(serde_json::from_slice::<Kept>(&raw)?.setup)
    }

    /// The user's keys must not stay behind in a Cloudflare account they no longer use.
    pub(crate) async fn forget_setup(&self, old: &Access) {
        let call = self.sharing.call(old, reqwest::Method::DELETE, "owner", None);
        if let Err(e) = call.await {
            tracing::warn!("The set-up at the service used before could not be deleted: {e}");
        }
    }

    /// Takes over a file made by [`Self::export_setup`]. Drives already here are not touched.
    pub async fn import_setup(&self, file: &[u8], passphrase: &str) -> TdResult<()> {
        let s = open(file, passphrase).await?;
        self.use_credentials(s.credentials.clone())?;
        self.take_setup(s, true)
    }

    /// After a sign-in with phone or QR code: the user's Telegram account names their service, and
    /// the service has the rest.
    pub async fn bring_back_setup(&self) -> TdResult<bool> {
        self.take_kept_setup(self.is_new_pc()).await
    }

    pub(crate) fn is_new_pc(&self) -> bool {
        let c = self.config();
        c.drives.is_empty() && c.accounts.len() == 1
    }

    pub(crate) async fn take_kept_setup(&self, new_pc: bool) -> TdResult<bool> {
        if self.sharing_access().is_some() {
            return Ok(false);
        }
        let (found, away) = self.find_service().await?;
        let Some((url, key)) = found else {
            return away.map_or(Ok(false), Err);
        };
        let Some(mut s) = self.kept_setup(&Access { url, key }).await? else {
            return Ok(false);
        };
        // Nothing is shared from this PC without the user's own Cloudflare account.
        if s.cloudflare.is_none() {
            s.sharing = None;
        }
        self.take_setup(s, new_pc)?;
        Ok(true)
    }

    fn take_setup(&self, s: Setup, settings: bool) -> TdResult<()> {
        let mut keys = self.kept_keys();
        keys.extend(s.drive_keys);
        if !keys.is_empty() {
            write_secret(&self.data_dir().join(KEYS), &serde_json::to_vec(&keys)?)?;
        }
        self.change_config(|c| {
            if settings {
                c.theme = s.theme;
                c.start_on_login = s.start_on_login;
                c.check_updates = s.check_updates;
                c.install_updates = s.install_updates;
                c.automatic = s.automatic;
                c.auto_sync_interval_min = s.auto_sync_interval_min;
                c.max_concurrent_uploads = s.max_concurrent_uploads.clamp(1, 8);
            }
            if s.keep_keys.at > c.keep_keys.at {
                c.keep_keys = s.keep_keys;
            }
            c.known_phone = s.phone;
            c.known_drives = s.drives;
        })?;
        self.apply_limits();
        if let Some(a) = s.sharing.filter(|_| self.sharing_access().is_none()) {
            // This PC updates the service with its next version, and never to an older one.
            let version = Package::bundled().map(|p| p.version).unwrap_or_default();
            self.take_service(a, s.cloudflare.map(|t| (t, version)))?;
        }
        Ok(())
    }

    fn kept_keys(&self) -> BTreeMap<String, String> {
        match read_secret(&self.data_dir().join(KEYS)) {
            Ok(raw) => raw.and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default(),
            Err(e) => {
                tracing::warn!("The kept keys of encrypted drives cannot be opened: {e}");
                BTreeMap::new()
            }
        }
    }

    /// The key of an encrypted drive, if another PC of the user has left it.
    pub(crate) fn kept_key(&self, tag: &str) -> Option<DriveKey> {
        let raw = B64.decode(self.kept_keys().get(tag)?).ok()?;
        DriveKey::from_bytes(&raw).ok()
    }
}

async fn seal(setup: Setup, passphrase: &str) -> TdResult<Vec<u8>> {
    let phrase = passphrase.to_string();
    slow(move || {
        let (key, meta) = DriveKey::create(&phrase)?;
        let sealed = SealedSetup {
            app: SETUP_APP.into(),
            version: 1,
            key: meta,
            data: B64.encode(key.seal_blob(&serde_json::to_vec(&setup)?)?),
        };
        Ok(serde_json::to_vec_pretty(&sealed)?)
    })
    .await
}

async fn open_kept(sealed: &str, access: &Access) -> Option<Setup> {
    match open(sealed.as_bytes(), &access.key).await {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::warn!("The set-up at the service cannot be read and is replaced: {e}");
            None
        }
    }
}

async fn open(file: &[u8], passphrase: &str) -> TdResult<Setup> {
    let bad = || TdError::InvalidInput("This is not an Orbstow setup file".into());
    let sealed: SealedSetup = serde_json::from_slice(file).map_err(|_| bad())?;
    if sealed.app != SETUP_APP {
        return Err(bad());
    }
    if sealed.version > 1 {
        return Err(TdError::InvalidInput(
            "This file comes from a newer version of Orbstow. Update this PC first.".into(),
        ));
    }
    let raw = B64.decode(&sealed.data).map_err(|_| bad())?;
    let phrase = passphrase.to_string();
    let plain = slow(move || DriveKey::unlock(&phrase, &sealed.key)?.open_blob(&raw)).await?;
    Ok(serde_json::from_slice(&plain)?)
}
