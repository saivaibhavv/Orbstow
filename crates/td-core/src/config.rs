use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::drives::{DriveProfile, TelegramAccount};
use crate::error::{TdError, TdResult};
use crate::pc_folders::PcFolder;
use crate::setup::{KeepKeys, KnownDrive};
use crate::util::write_atomic_utf8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum MountEngineMode {
    #[default]
    Auto,
    RcloneWinfsp,
    NativeWebdav,
}

const CONFIG_VERSION: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub theme: ThemeMode,
    pub start_on_login: bool,
    /// Minutes between checks for changes made elsewhere; 0 turns them off.
    pub auto_sync_interval_min: u32,
    pub max_concurrent_uploads: u32,
    /// Lets the app choose the two values above.
    pub automatic: bool,
    /// Looks for new versions of the app on GitHub.
    pub check_updates: bool,
    /// Installs them on its own while nothing is going on.
    pub install_updates: bool,
    /// Read from earlier versions only, see `setup.rs`.
    #[serde(skip_serializing)]
    pub(crate) api_id: i32,
    #[serde(skip_serializing)]
    pub(crate) api_hash_secret: Option<String>,
    /// Drives of an imported setup file, to suggest the same names and letters.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known_drives: Vec<KnownDrive>,
    /// Phone number of an imported set-up, to fill in the sign-in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub known_phone: String,
    /// This PC takes over drives that other PCs of the user have, except for these.
    pub same_drives: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// Keys of encrypted drives are part of the set-up that the user's own service keeps.
    pub keep_keys: KeepKeys,
    /// Tells this PC from the others of the user. Made when it is needed for the first time.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pc_id: String,
    pub drives: Vec<DriveProfile>,
    pub accounts: Vec<TelegramAccount>,
    /// Folders of this PC that are backed up.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pc_folders: Vec<PcFolder>,
    /// Drive shown in the Files, Media and Sync views.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_drive_id: Option<String>,
    /// Old global switch, folded into each drive on load.
    #[serde(skip_serializing)]
    auto_mount: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 0,
            theme: ThemeMode::System,
            start_on_login: false,
            auto_sync_interval_min: 15,
            max_concurrent_uploads: 3,
            automatic: true,
            check_updates: true,
            install_updates: true,
            known_drives: Vec::new(),
            known_phone: String::new(),
            same_drives: false,
            left_out: Vec::new(),
            keep_keys: KeepKeys::default(),
            api_id: 0,
            api_hash_secret: None,
            pc_id: String::new(),
            drives: Vec::new(),
            accounts: Vec::new(),
            pc_folders: Vec::new(),
            active_drive_id: None,
            auto_mount: false,
        }
    }
}

impl AppConfig {
    /// Loads the config. A damaged file is an error: silently starting with defaults would make
    /// the next save erase the user's drive list.
    pub fn load(path: &Path) -> TdResult<Self> {
        let raw = match std::fs::read_to_string(path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: CONFIG_VERSION,
                    ..Self::default()
                })
            }
            Err(e) => return Err(e.into()),
        };
        let mut cfg: Self = match serde_json::from_str(raw.trim_start_matches('\u{feff}')) {
            Ok(c) => c,
            Err(e) => {
                let copy = std::fs::read_to_string(path.with_extension("bak")).ok();
                let copy = copy.and_then(|t| serde_json::from_str(&t).ok()).ok_or(e)?;
                let _ = std::fs::rename(path, path.with_extension("damaged"));
                copy
            }
        };
        if cfg.version < 2 {
            // The old "auto-mount" switch was saved but never did anything. Honour what was asked.
            if cfg.auto_mount {
                cfg.drives.iter_mut().for_each(|d| d.auto_mount = true);
            }
            // Accounts used to be stored with placeholder phone numbers in demo builds.
            cfg.accounts.retain(|a| !a.phone.contains('\u{2022}'));
        }
        cfg.version = CONFIG_VERSION;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> TdResult<()> {
        let text = serde_json::to_string_pretty(self)?;
        write_atomic_utf8(path, &text)?;
        // Without this list the drives would have to be set up again.
        write_atomic_utf8(&path.with_extension("bak"), &text)
    }

    /// Uploads at the same time; 0 lets the app decide.
    pub fn upload_limit(&self) -> usize {
        if self.automatic {
            0
        } else {
            self.max_concurrent_uploads.max(1) as usize
        }
    }

    pub fn drive(&self, id: &str) -> TdResult<&DriveProfile> {
        self.drives
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| TdError::NotFound(format!("Drive {id}")))
    }
}

/// Resolves the app data directory, respecting `--data-dir` / `ORBSTOW_DATA_DIR` isolation.
pub fn resolve_data_dir(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    if let Ok(env_dir) = std::env::var("ORBSTOW_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(proj) = directories::ProjectDirs::from("dev", "PiCode", "Orbstow") {
        let dir = proj.data_local_dir().to_path_buf();
        // The name of the app before version 0.3.
        if let Some(old) = directories::ProjectDirs::from("com", "telegramdrive", "TelegramDrive") {
            adopt_old_data(old.data_local_dir(), &dir);
        }
        return dir;
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
}

/// Moves the data folder of an earlier version to its new place. Nothing is ever overwritten.
fn adopt_old_data(old: &Path, new: &Path) {
    if new.exists() || !old.join("config.json").is_file() {
        return;
    }
    let moved = std::fs::create_dir_all(new.parent().unwrap_or(new)).and_then(|()| std::fs::rename(old, new));
    if let Err(e) = moved {
        tracing::warn!("The data of the earlier version could not be moved: {e}");
    }
}

/// Checks whether animations should be reduced.
/// Honors `ORBSTOW_REDUCED_MOTION` env override (`1`/`true`/`on` -> reduced, `0`/`false`/`off` -> motion on),
/// otherwise queries Windows `SPI_GETCLIENTAREAANIMATION` ("Show animations in Windows").
pub fn should_reduce_motion() -> bool {
    if let Ok(val) = std::env::var("ORBSTOW_REDUCED_MOTION") {
        match val.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
        let mut animations_enabled: i32 = 1;
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut animations_enabled as *mut i32).cast(),
                0,
            )
        };
        if ok != 0 {
            return animations_enabled == 0;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_of_the_earlier_version_is_taken_over_once() {
        let d = tempfile::tempdir().unwrap();
        let (old, new) = (d.path().join("old/data"), d.path().join("new/app/data"));
        adopt_old_data(&old, &new);
        assert!(!new.exists(), "nothing to take over");
        for text in ["first", "second"] {
            std::fs::create_dir_all(&old).unwrap();
            std::fs::write(old.join("config.json"), text).unwrap();
            adopt_old_data(&old, &new);
        }
        assert_eq!(std::fs::read_to_string(new.join("config.json")).unwrap(), "first");
        assert!(old.exists(), "existing data is never replaced");
    }

    #[test]
    fn credentials_move_out_of_the_config_file() {
        use crate::setup::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        std::fs::write(
            &file,
            r#"{"version":2,"api_id":12345,"api_hash_secret":"super-secret-hash"}"#,
        )
        .unwrap();
        let mut cfg = AppConfig::load(&file).unwrap();
        let c = Credentials::load(dir.path(), &mut cfg).unwrap();
        assert_eq!(c.telegram(), Some((12345, "super-secret-hash")));
        cfg.save(&file).unwrap();
        for f in std::fs::read_dir(dir.path()).unwrap().flatten() {
            let raw = std::fs::read(f.path()).unwrap();
            assert!(
                !String::from_utf8_lossy(&raw).contains("super-secret"),
                "{:?}",
                f.path()
            );
        }
        let mut cfg = AppConfig::load(&file).unwrap();
        assert!(Credentials::load(dir.path(), &mut cfg).unwrap() == c);
    }

    #[test]
    fn a_damaged_file_is_reported_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        std::fs::write(&file, "{ broken").unwrap();
        assert!(AppConfig::load(&file).is_err());
        let cfg = AppConfig {
            max_concurrent_uploads: 7,
            ..Default::default()
        };
        cfg.save(&file).unwrap();
        std::fs::write(&file, [0; 300]).unwrap(); // what a power cut can leave behind
        assert_eq!(AppConfig::load(&file).unwrap().max_concurrent_uploads, 7);
    }

    #[test]
    fn upgrades_the_first_config_format() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        std::fs::write(
            &file,
            r##"{"theme":"dark","drive_letter":"T","auto_mount":true,"api_id":7,"api_hash_secret":"0123456789abcdef",
              "drives":[{"id":"d1","letter":"H","label":"Testt","marker_tag":"#td-testt","color":"emerald","tg_folder_id":4,
                "mount_engine":"auto","cache_enabled":false,"cache_size_gb":10,"part_size_mib":1900,
                "encryption_enabled":false,"auto_mount":false,"created_at_ms":1}],
              "accounts":[{"id":"acc-1","label":"Me","phone":"+10000000000","api_id":7,"has_api_hash":true,"connected":true,
                "color":"emerald","created_at_ms":1}]}"##,
        )
        .unwrap();
        let cfg = AppConfig::load(&file).unwrap();
        assert!(cfg.drives[0].auto_mount);
        assert_eq!(cfg.drives[0].tg_folder_id, Some(4));
        assert_eq!((cfg.accounts.len(), cfg.version), (1, CONFIG_VERSION));
        cfg.save(&file).unwrap();
        let again = AppConfig::load(&file).unwrap();
        assert_eq!(again.drives[0].marker_tag, "#td-testt");
    }
}
