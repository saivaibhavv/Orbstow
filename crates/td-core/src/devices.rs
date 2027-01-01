//! The same drives on all PCs of the user, with the same names and colours.
//!
//! Every drive carries its [`DriveLook`] in its own index on Telegram, so a change of the name
//! reaches the other PCs together with the files. A letter belongs to one PC: the one of the first
//! PC is used where it is free, and another one where it is not.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::drive::DriveRuntime;
use crate::drives::{DiscoveredDrive, DriveProfile, COLORS};
use crate::engine::{DriveEngine, NewDrive};
use crate::error::{TdError, TdResult};
use crate::index::IndexMeta;
use crate::mount::used_letters;
use crate::util::now_ms;

const LOOK_AGAIN_MS: i64 = 15 * 60_000;
const SETTINGS_TRIES: u32 = 10;
/// Drives of `examples/live_check.rs`, which exist for a few minutes only.
pub(crate) const TEST_TAG: &str = "#td-td-test-";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveLook {
    pub label: String,
    pub color: String,
    /// What the first PC uses.
    pub letter: String,
    /// When the user changed it last. The newest one counts on all PCs.
    pub at: i64,
}

impl DriveLook {
    fn of(p: &DriveProfile, at: i64) -> Self {
        Self {
            label: p.label.clone(),
            color: p.color.clone(),
            letter: p.letter.clone(),
            at,
        }
    }

    pub(crate) fn newest(a: &IndexMeta, b: &IndexMeta) -> Option<Self> {
        let all = [&a.look, &b.look].into_iter().flatten();
        all.max_by_key(|l| (l.at, &l.label, &l.color)).cloned()
    }
}

#[derive(Default)]
pub(crate) struct Devices {
    signed_in: AtomicBool,
    looking: AtomicBool,
    /// How often the saved settings are still asked for, and if this PC was new at the sign-in.
    settings: Mutex<(u32, bool)>,
    pub(crate) wake: tokio::sync::Notify,
    /// Drives the user was told about, because they cannot be added without help.
    told: Mutex<HashSet<String>>,
}

impl Devices {
    pub(crate) fn new_sign_in(&self) {
        self.looking.store(true, Relaxed);
        self.signed_in.store(true, Relaxed);
        self.wake.notify_one();
    }
}

/// `wanted` if it is free, otherwise the next one after it.
fn free_letter(wanted: &str, taken: &HashSet<String>) -> Option<String> {
    let first = wanted.chars().next().filter(|c| ('D'..='Z').contains(c)).unwrap_or('P');
    let all = (first..='Z').chain('D'..first).map(String::from);
    all.into_iter().find(|l| !taken.contains(l))
}

impl DriveRuntime {
    async fn set_look(&self, look: DriveLook) -> TdResult<()> {
        {
            let mut idx = self.index.write().await;
            idx.update_meta(|m| m.look = Some(look));
            idx.flush()?;
        }
        self.touch();
        Ok(())
    }

    async fn look(&self) -> Option<DriveLook> {
        self.index.read().await.meta().look.clone()
    }
}

impl DriveEngine {
    /// The drives of this account are being looked for after a new sign-in.
    pub fn is_finding_drives(&self) -> bool {
        self.devices.looking.load(Relaxed)
    }

    pub(crate) async fn run_devices(self: Arc<Self>) {
        let (mut next, mut next_settings) = (0, 0);
        let mut to_connect: Vec<String> = Vec::new();
        loop {
            tokio::select! {
                _ = self.stopped() => return,
                _ = self.devices.wake.notified() => next = 0,
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            }
            if now_ms() >= next_settings && self.devices.settings.lock().unwrap().0 > 0 {
                next_settings = now_ms() + 60_000;
                self.settings_back().await;
            }
            let new = self.devices.signed_in.load(Relaxed);
            if now_ms() >= next && self.config().accounts.iter().any(|a| a.connected) {
                match self.follow_account(new).await {
                    Ok(added) => {
                        self.devices.signed_in.store(false, Relaxed);
                        to_connect.extend(added.into_iter().map(|d| d.id));
                        next = now_ms() + LOOK_AGAIN_MS;
                    }
                    Err(e) => {
                        tracing::info!("The drives of this account were not checked: {e}");
                        next = now_ms() + 60_000;
                    }
                }
                self.devices.looking.store(false, Relaxed);
            }
            // On a new PC the two helper programs are installed after the sign-in.
            if self.refresh_tools_if_missing() {
                for id in to_connect.drain(..) {
                    let me = self.clone();
                    tokio::spawn(async move { me.mount(&id).await }); // failures are on the drive's card
                }
            }
            self.follow_looks().await;
        }
    }

    /// Brings the saved settings back. Without a connection it is tried again later.
    async fn settings_back(&self) {
        let (left, new_pc) = *self.devices.settings.lock().unwrap();
        let left = match self.take_kept_setup(new_pc).await {
            Ok(back) => {
                if back {
                    self.events.emit("success", None, "Your settings are back");
                }
                0
            }
            Err(e) => {
                tracing::info!("No settings were brought back: {e}");
                left.saturating_sub(1)
            }
        };
        self.devices.settings.lock().unwrap().0 = left;
    }

    /// Adds drives that other PCs of the user have. Drives that were removed here stay away.
    pub async fn follow_account(&self, new_sign_in: bool) -> TdResult<Vec<DriveProfile>> {
        if new_sign_in {
            *self.devices.settings.lock().unwrap() = (SETTINGS_TRIES, self.is_new_pc());
            self.settings_back().await;
        }
        let found = self.discover_drives().await?;
        let c = self.config();
        let wanted = |d: &DiscoveredDrive| !c.left_out.contains(&d.tag) && !d.tag.starts_with(TEST_TAG);
        let new: Vec<DiscoveredDrive> = found.into_iter().filter(wanted).collect();
        if !c.same_drives && !new_sign_in {
            // First start after an update: whatever is missing here was the user's choice.
            self.change_config(|c| {
                c.same_drives = true;
                c.left_out.extend(new.into_iter().map(|d| d.tag));
            })?;
            return Ok(Vec::new());
        }
        let mut added = Vec::new();
        for d in new {
            // Without this channel the drive is being created or deleted right now.
            if d.home.is_none() && d.channels.is_empty() {
                continue;
            }
            let (tag, label) = (d.tag.clone(), d.suggested_label.clone());
            match self.add_found(d).await {
                Ok(p) => added.push(p),
                Err(TdError::AuthRequired(why)) => {
                    if self.devices.told.lock().unwrap().insert(tag) {
                        let text = format!("“{label}” is also yours. {why}, under Add drive, Restore a drive.");
                        self.events.emit("warning", None, text);
                    }
                }
                Err(e) => tracing::info!("A drive of another PC was not added: {e}"),
            }
        }
        if !c.same_drives {
            self.change_config(|c| c.same_drives = true)?;
        }
        Ok(added)
    }

    fn letter_near(&self, wanted: &str) -> TdResult<String> {
        let mut taken: HashSet<String> = used_letters().into_iter().collect();
        taken.extend(self.config().drives.into_iter().map(|d| d.letter));
        free_letter(wanted, &taken).ok_or_else(|| TdError::Storage("All drive letters are in use".into()))
    }

    async fn add_found(&self, d: DiscoveredDrive) -> TdResult<DriveProfile> {
        let _admin = self.drive_admin.lock().await;
        if self.config().drives.iter().any(|x| x.marker_tag == d.tag) {
            return Err(TdError::AlreadyExists("The user was faster".into()));
        }
        let n = NewDrive {
            letter: self.letter_near(d.suggested_letter.as_deref().unwrap_or_default())?,
            label: d.suggested_label.clone(),
            color: d.suggested_color.clone().unwrap_or_default(),
            ..Default::default()
        };
        let p = self.restore_found(d, &n, true).await?;
        let wanted = self.runtime(Some(&p.id)).await?.look().await.map(|l| l.letter);
        let text = match wanted {
            Some(w) if w != p.letter => format!(
                "“{}” is on this PC now, as {}: because {w}: is taken",
                p.label, p.letter
            ),
            _ => format!("“{}” is on this PC now, as {}:", p.label, p.letter),
        };
        self.events.emit("success", Some(&p.id), text);
        Ok(p)
    }

    /// After a restore: the name of the drive on all PCs, or a new one the user has typed.
    pub(crate) async fn settle_look(
        &self,
        rt: &DriveRuntime,
        p: &mut DriveProfile,
        as_elsewhere: bool,
    ) -> TdResult<()> {
        let Some(look) = rt.look().await else { return Ok(()) };
        if !as_elsewhere && (&look.label, &look.color) != (&p.label, &p.color) {
            p.look_at = now_ms();
            let letter = look.letter;
            return rt
                .set_look(DriveLook {
                    letter,
                    ..DriveLook::of(p, p.look_at)
                })
                .await;
        }
        p.take_look(&look);
        if as_elsewhere {
            p.letter = self.letter_near(&look.letter)?;
            p.auto_mount = true;
        }
        Ok(())
    }

    /// The user gave a drive another name or colour.
    pub(crate) async fn tell_look(&self, rt: &DriveRuntime, p: &mut DriveProfile) -> TdResult<()> {
        p.look_at = now_ms();
        let letter = rt.look().await.map_or_else(|| p.letter.clone(), |l| l.letter);
        rt.set_look(DriveLook {
            letter,
            ..DriveLook::of(p, p.look_at)
        })
        .await
    }

    /// Takes over names and colours from other PCs, and gives each drive a look that has none.
    pub async fn follow_looks(&self) {
        for p in self.config().drives {
            let Ok(rt) = self.runtime(Some(&p.id)).await else {
                continue;
            };
            if rt.is_locked().await {
                continue;
            }
            let Some(look) = rt.look().await else {
                // A drive that is on Telegram may have one there, so look there first.
                let checked = rt.index.read().await.meta().home.is_none() || rt.synced_since_start();
                if checked {
                    if let Err(e) = rt.set_look(DriveLook::of(&p, p.look_at.max(1))).await {
                        tracing::warn!("The name of a drive was not saved: {e}");
                    }
                }
                continue;
            };
            // The user may be changing other settings of this drive.
            let _admin = self.drive_admin.lock().await;
            let Some(p) = self.config().drives.into_iter().find(|d| d.id == p.id) else {
                continue;
            };
            // The same order as in `DriveLook::newest`, so that all PCs choose the same one.
            if (look.at, &look.label, &look.color) <= (p.look_at, &p.label, &p.color) {
                continue;
            }
            let mut now = p.clone();
            now.take_look(&look);
            if now == p {
                continue;
            }
            let saved = self.change_config(|c| {
                if let Some(d) = c.drives.iter_mut().find(|d| d.id == p.id) {
                    d.take_look(&look);
                }
            });
            if let Err(e) = saved {
                tracing::warn!("The new name of a drive was not saved: {e}");
                continue;
            }
            // Explorer shows it with the next connection. Open files are more important than a name.
            rt.set_profile(now);
            if look.label != p.label {
                let text = format!("“{}” is now called “{}”, as on your other PC", p.label, look.label);
                self.events.emit("info", Some(&p.id), text);
            }
        }
    }
}

impl DriveProfile {
    fn take_look(&mut self, l: &DriveLook) {
        if !l.label.trim().is_empty() {
            self.label = l.label.clone();
        }
        if COLORS.contains(&l.color.as_str()) {
            self.color = l.color.clone();
        }
        self.look_at = l.at;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_letter_gives_way_to_the_next_free_one() {
        let taken = |s: &str| s.chars().map(String::from).collect::<HashSet<_>>();
        assert_eq!(free_letter("P", &taken("CDE")).as_deref(), Some("P"));
        assert_eq!(free_letter("P", &taken("CPQ")).as_deref(), Some("R"));
        assert_eq!(free_letter("Z", &taken("CDZ")).as_deref(), Some("E"));
        for odd in ["", "A", "?"] {
            assert_eq!(free_letter(odd, &taken("C")).as_deref(), Some("P"), "{odd}");
        }
        let all: String = ('D'..='Z').collect();
        assert_eq!(free_letter("P", &taken(&all)), None);
    }
}
