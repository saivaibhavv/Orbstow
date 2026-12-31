use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TdResult;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme: ThemeMode,
    pub drive_letter: String,
    pub drive_label: String,
    pub mount_engine: MountEngineMode,
    /// When true, rclone uses `--vfs-cache-mode=full` with `cache_size_gb`.
    /// When false, direct streaming upload (`minimal` cache).
    pub cache_enabled: bool,
    pub cache_size_gb: u32,
    /// File split threshold in MiB (e.g. 500, 1000, 1500, 1900).
    pub part_size_mib: u64,
    /// Encrypt chunks locally with AES-256-GCM before uploading to Telegram.
    pub encryption_enabled: bool,
    pub auto_mount: bool,
    pub start_on_login: bool,
    pub auto_sync_interval_min: u32,
    pub webdav_port: u16,
    pub auto_retry_flood_wait: bool,
    pub max_concurrent_uploads: u32,
    /// User-supplied Telegram API ID (0 if unset).
    pub api_id: i32,
    /// Whether an API hash has been saved (never returned plaintext to UI after save).
    pub has_api_hash: bool,
    /// Internal persisted API hash (excluded from public UI projection via `redacted()`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_hash_secret: Option<String>,
    pub cache_dir: Option<String>,
    /// Multi-drive profiles mounted on this machine.
    #[serde(default)]
    pub drives: Vec<crate::drives::DriveProfile>,
    /// Connected Telegram accounts (segregated per drive or pooled together).
    #[serde(default)]
    pub accounts: Vec<crate::drives::TelegramAccount>,
    /// `"segregated"` (assign each drive to one account) or `"pooled"` (combine accounts).
    #[serde(default = "default_account_mode")]
    pub account_mode: String,
}

fn default_account_mode() -> String {
    "segregated".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            drive_letter: "T".to_string(),
            drive_label: "TelegramDrive".to_string(),
            mount_engine: MountEngineMode::Auto,
            cache_enabled: false,
            cache_size_gb: 10,
            part_size_mib: 1900,
            encryption_enabled: false,
            auto_mount: true,
            start_on_login: false,
            auto_sync_interval_min: 15,
            webdav_port: 0, // 0 = pick random free loopback port
            auto_retry_flood_wait: true,
            max_concurrent_uploads: 2,
            api_id: 0,
            has_api_hash: false,
            api_hash_secret: None,
            cache_dir: None,
            drives: vec![crate::drives::DriveProfile::default_primary()],
            accounts: vec![crate::drives::TelegramAccount::new_default()],
            account_mode: default_account_mode(),
        }
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
        cfg.has_api_hash = cfg
            .api_hash_secret
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if cfg.drives.is_empty() {
            cfg.drives.push(crate::drives::DriveProfile::default_primary());
        }
        if cfg.accounts.is_empty() {
            cfg.accounts.push(crate::drives::TelegramAccount::new_default());
        }
        cfg
    }

    pub fn save(&mut self, path: &Path) -> TdResult<()> {
        self.has_api_hash = self
            .api_hash_secret
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let json = serde_json::to_string_pretty(self)?;
        write_atomic_utf8(path, &json)
    }

    /// Safe copy sent to the UI without exposing the stored Telegram API hash secret.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.api_hash_secret = None;
        copy
    }

    pub fn part_size_bytes(&self) -> u64 {
        let mib = self.part_size_mib.clamp(64, 1950);
        mib * 1024 * 1024
    }
}

/// Resolves the app data directory, respecting `--data-dir` / `TELEGRAMDRIVE_DATA_DIR` isolation.
pub fn resolve_data_dir(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    if let Ok(env_dir) = std::env::var("TELEGRAMDRIVE_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(proj) = directories::ProjectDirs::from("com", "telegramdrive", "TelegramDrive") {
        return proj.data_local_dir().to_path_buf();
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
}

/// Checks whether animations should be reduced.
/// Honors `TELEGRAMDRIVE_REDUCED_MOTION` env override (`1`/`true`/`on` -> reduced, `0`/`false`/`off` -> motion on),
/// otherwise queries Windows `SPI_GETCLIENTAREAANIMATION` ("Show animations in Windows").
pub fn should_reduce_motion() -> bool {
    if let Ok(val) = std::env::var("TELEGRAMDRIVE_REDUCED_MOTION") {
        match val.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
        };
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
    fn config_roundtrip_and_redaction() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        let mut cfg = AppConfig::default();
        cfg.drive_letter = "Z".into();
        cfg.api_id = 12345;
        cfg.api_hash_secret = Some("super-secret-hash".into());
        cfg.save(&file).unwrap();

        let loaded = AppConfig::load(&file);
        assert_eq!(loaded.drive_letter, "Z");
        assert!(loaded.has_api_hash);
        let safe = loaded.redacted();
        assert!(safe.has_api_hash);
        assert!(safe.api_hash_secret.is_none());
    }
}
