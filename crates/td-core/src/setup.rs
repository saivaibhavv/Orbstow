//! The user's own access data for Telegram, and the file that carries a set-up to another PC.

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

/// What a setup file contains. Sign-ins are left out: Telegram ends a session that is used on two
/// PCs. Passphrases of encrypted drives are left out as well.
#[derive(Serialize, Deserialize)]
struct Setup {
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
        let c = self.config();
        let credentials = self.credentials();
        if credentials.telegram().is_none() {
            return Err(TdError::InvalidInput("There is nothing to export yet".into()));
        }
        let setup = Setup {
            credentials,
            theme: c.theme,
            start_on_login: c.start_on_login,
            check_updates: c.check_updates,
            install_updates: c.install_updates,
            automatic: c.automatic,
            auto_sync_interval_min: c.auto_sync_interval_min,
            max_concurrent_uploads: c.max_concurrent_uploads,
            drives: c
                .drives
                .iter()
                .map(|d| KnownDrive {
                    tag: d.marker_tag.clone(),
                    label: d.label.clone(),
                    letter: d.letter.clone(),
                    color: d.color.clone(),
                })
                .collect(),
            sharing: self.sharing_access(),
            cloudflare: self.cloudflare().map(|c| c.0),
        };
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

    /// Takes over a file made by [`Self::export_setup`]. Drives already here are not touched.
    pub async fn import_setup(&self, file: &[u8], passphrase: &str) -> TdResult<()> {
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
        let s: Setup = serde_json::from_slice(&plain)?;
        self.use_credentials(s.credentials)?;
        self.change_config(|c| {
            c.theme = s.theme;
            c.start_on_login = s.start_on_login;
            c.check_updates = s.check_updates;
            c.install_updates = s.install_updates;
            c.automatic = s.automatic;
            c.auto_sync_interval_min = s.auto_sync_interval_min;
            c.max_concurrent_uploads = s.max_concurrent_uploads.clamp(1, 8);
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
}
