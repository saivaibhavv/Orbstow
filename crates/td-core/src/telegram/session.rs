//! A Telegram session file, sealed with Windows data protection.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use grammers_session::types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

use crate::error::{TdError, TdResult};
use crate::secrets::{read_secret, write_secret};

/// Only what is needed to stay signed in. Peers and update state are rebuilt at runtime, which
/// keeps contact data off the disk. Older plaintext files contain them; they are ignored here.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Persisted {
    home_dc: i32,
    dc_options: Vec<DcOption>,
}

#[derive(Debug, Clone)]
pub struct SessionError(String);

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionError {}

pub struct FileSession {
    path: Mutex<PathBuf>,
    data: Mutex<SessionData>,
}

impl FileSession {
    /// Opens or prepares a session. Nothing is written before Telegram assigns a key.
    pub fn open(path: &Path) -> TdResult<Self> {
        let mut data = SessionData::default();
        if let Some(raw) = read_secret(path)? {
            let p: Persisted = serde_json::from_slice(&raw)?;
            data.home_dc = p.home_dc;
            data.dc_options.extend(p.dc_options.into_iter().map(|d| (d.id, d)));
        }
        Ok(Self {
            path: Mutex::new(path.into()),
            data: Mutex::new(data),
        })
    }

    /// Seals the plaintext session of an earlier version. The plaintext is deleted only after the
    /// sealed copy was read back successfully.
    pub fn migrate_plaintext(old: &Path, new: &Path) -> TdResult<bool> {
        if new.exists() || !old.exists() {
            return Ok(false);
        }
        let p: Persisted = serde_json::from_slice(&std::fs::read(old)?)?;
        write_secret(new, &serde_json::to_vec(&p)?)?;
        let check: Persisted = serde_json::from_slice(&read_secret(new)?.unwrap_or_default())?;
        if check != p {
            std::fs::remove_file(new)?;
            return Err(TdError::Crypto("The session could not be protected".into()));
        }
        std::fs::remove_file(old)?;
        Ok(true)
    }

    fn save(&self) -> Result<(), SessionError> {
        let p = {
            let g = self.data.lock().unwrap();
            Persisted {
                home_dc: g.home_dc,
                dc_options: g.dc_options.values().cloned().collect(),
            }
        };
        let raw = serde_json::to_vec(&p).map_err(|e| SessionError(e.to_string()))?;
        let path = self.path.lock().unwrap();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| SessionError(e.to_string()))?;
        }
        write_secret(&path, &raw).map_err(|e| SessionError(e.to_string()))
    }

    /// Moves the session to its final place once the account is known.
    pub fn relocate(&self, to: &Path) -> TdResult<()> {
        let old = std::mem::replace(&mut *self.path.lock().unwrap(), to.into());
        self.save().map_err(|e| TdError::Storage(e.to_string()))?;
        if old != to {
            let _ = std::fs::remove_file(old);
        }
        Ok(())
    }

    pub fn delete(&self) {
        let _ = std::fs::remove_file(&*self.path.lock().unwrap());
        *self.data.lock().unwrap() = SessionData::default();
    }
}

impl Session for FileSession {
    type Error = SessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        Ok(self.data.lock().unwrap().home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let changed = std::mem::replace(&mut self.data.lock().unwrap().home_dc, dc_id) != dc_id;
            if changed {
                self.save()?;
            }
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        Ok(self.data.lock().unwrap().dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let dc = dc.clone();
        Box::pin(async move {
            // Called about ten times per connection, almost always with known values.
            let changed = self.data.lock().unwrap().dc_options.insert(dc.id, dc.clone()).as_ref() != Some(&dc);
            if changed && dc.auth_key.is_some() {
                self.save()?;
            }
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move { Ok(self.data.lock().unwrap().peer_infos.get(&peer).cloned()) })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut g = self.data.lock().unwrap();
            g.peer_infos
                .entry(peer.id())
                .or_insert_with(|| peer.clone())
                .extend_info(&peer);
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        Box::pin(async move { Ok(self.data.lock().unwrap().updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut g = self.data.lock().unwrap();
            let s = &mut g.updates_state;
            match update {
                UpdateState::All(all) => *s = all,
                UpdateState::Primary { pts, date, seq } => (s.pts, s.date, s.seq) = (pts, date, seq),
                UpdateState::Secondary { qts } => s.qts = qts,
                UpdateState::Channel { id, pts } => {
                    s.channels.retain(|c| c.id != id);
                    s.channels.push(ChannelState { id, pts });
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keys_survive_a_restart_and_are_not_stored_in_plain_text() {
        let dir = tempfile::tempdir().unwrap();
        let (tmp, path) = (dir.path().join("new/session.dat"), dir.path().join("acc/session.dat"));
        let s = FileSession::open(&tmp).unwrap();
        let mut dc = s.dc_option(2).unwrap().unwrap();
        dc.auth_key = Some([7; 256]);
        s.set_dc_option(&dc).await.unwrap();
        s.set_home_dc_id(4).await.unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        s.relocate(&path).unwrap();
        assert!(!tmp.exists());
        let again = FileSession::open(&path).unwrap();
        assert_eq!(again.home_dc_id().unwrap(), 4);
        assert_eq!(again.dc_option(2).unwrap().unwrap().auth_key, Some([7; 256]));
        #[cfg(windows)]
        assert!(!std::fs::read(&path).unwrap().windows(8).any(|w| w == b"home_dc\""));
    }

    #[test]
    fn plaintext_sessions_are_migrated_once() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old.json"), dir.path().join("session.dat"));
        let d = SessionData::default();
        // Older files carry more fields than we keep.
        let mut v = serde_json::to_value(Persisted {
            home_dc: 5,
            dc_options: d.dc_options.values().cloned().collect(),
        })
        .unwrap();
        v["peer_infos"] = serde_json::json!([]);
        std::fs::write(&old, v.to_string()).unwrap();
        assert!(FileSession::migrate_plaintext(&old, &new).unwrap());
        assert!(!old.exists());
        assert_eq!(FileSession::open(&new).unwrap().home_dc_id().unwrap(), 5);
        assert!(!FileSession::migrate_plaintext(&old, &new).unwrap());
        // A damaged file must not be destroyed.
        let new2 = dir.path().join("other.dat");
        std::fs::write(&old, "{").unwrap();
        assert!(FileSession::migrate_plaintext(&old, &new2).is_err());
        assert!(old.exists());
    }
}
