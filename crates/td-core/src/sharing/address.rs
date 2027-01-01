//! Follows the service to a new address.
//!
//! The name of a Cloudflare account is part of the address of its Workers, and the user can change it on
//! Cloudflare's own page. This PC notices that and moves over, and the others follow.

use std::time::Duration;

use super::{clean_url, Access, Known, Service, WORKER};
use crate::cloudflare::Cloudflare;
use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};

/// How often a PC looks where a silent service went.
pub(super) const LOOK_EVERY: Duration = Duration::from_secs(5 * 60);

impl DriveEngine {
    fn address_keeper(&self) -> TdResult<Cloudflare> {
        let (token, _) = self
            .cloudflare()
            .ok_or_else(|| TdError::InvalidInput("Connect Cloudflare on this PC first".into()))?;
        Cloudflare::new(&token)
    }

    /// Goes to the new address when the service has one. Tells whether it did.
    pub async fn follow_address(&self) -> TdResult<bool> {
        let Some(old) = self.sharing_access() else {
            return Ok(false);
        };
        let mut told = None;
        if let Ok(cf) = self.address_keeper() {
            told = cf.address(WORKER).await?;
        }
        if told.as_ref().is_none_or(|u| *u == old.url) {
            told = self.noted_address(&old).await?;
        }
        let Some(url) = told.filter(|u| *u != old.url) else {
            return Ok(false);
        };
        let access = Access {
            url,
            key: old.key.clone(),
        };
        // A new name needs some minutes until it is known everywhere. Until then nothing changes here.
        self.read_state(&access).await?;
        self.move_service(access).await?;
        Ok(true)
    }

    /// What another PC has written down. Only the same service counts, which has the same key.
    async fn noted_address(&self, old: &Access) -> TdResult<Option<String>> {
        let st = self.storage_for(None);
        for chat in self.shared_channels().await? {
            if let Some((a, _)) = self.read_note(&*st, &chat).await? {
                if a.key == old.key && a.url != old.url {
                    return Ok(Some(clean_url(&a.url)?));
                }
            }
        }
        Ok(None)
    }

    #[doc(hidden)]
    pub async fn move_service_to(&self, url: &str) -> TdResult<()> {
        let key = self.sharing.service()?.access.key;
        self.move_service(Access { url: url.into(), key }).await
    }

    async fn move_service(&self, access: Access) -> TdResult<()> {
        let _one = self.sharing.setup.lock().await;
        // First for the other PCs. If that fails, this one stays as it is and tries all of it again.
        let st = self.storage_for(None);
        for chat in self.shared_channels().await? {
            // Another account may belong to another service.
            let note = self.read_note(&*st, &chat).await?;
            if note.is_some_and(|(a, _)| a.key == access.key) {
                self.write_note(&*st, &chat, &access).await?;
            }
        }
        tracing::info!("The sharing service has a new address");
        self.change_service(|s: &mut Service| s.access = access.clone())?;
        *self.sharing.known.lock().unwrap() = Known::default();
        self.sharing.wake.notify_one();
        if self.sharing.name().is_some() {
            self.confirm_name().await?;
        }
        Ok(())
    }
}
