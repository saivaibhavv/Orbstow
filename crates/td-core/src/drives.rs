//! Drive and account records, and the shapes the UI receives for them.

use serde::{Deserialize, Serialize};

use crate::config::MountEngineMode;
use crate::index::ChatRef;
use crate::util::now_ms;

pub const COLORS: [&str; 5] = ["emerald", "sky", "amber", "violet", "rose"];

/// Largest part a free Telegram account can store is 2000 MiB; stay below it.
pub const MAX_PART_MIB: u64 = 1900;
pub const MIN_PART_MIB: u64 = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramAccount {
    /// `tg-<user id>`, the same on every PC.
    pub id: String,
    pub label: String,
    pub phone: String,
    #[serde(default)]
    pub user_id: i64,
    /// False once Telegram has ended the session. Being offline does not change this.
    pub connected: bool,
    pub color: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveProfile {
    pub id: String,
    pub letter: String,
    pub label: String,
    /// Unique tag written into the description of every channel of this drive.
    pub marker_tag: String,
    pub color: String,
    /// `None` spreads new folders across all signed-in accounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Written by earlier builds. Folder ids now live in the drive's own database.
    #[serde(default, skip_serializing)]
    pub tg_folder_id: Option<i32>,
    #[serde(default)]
    pub mount_engine: MountEngineMode,
    pub cache_enabled: bool,
    pub cache_size_gb: u32,
    pub part_size_mib: u64,
    pub encryption_enabled: bool,
    pub auto_mount: bool,
    /// Keeps a second copy of every file in a channel of its own.
    #[serde(default = "on")]
    pub safety_copies: bool,
    /// Age of the name and the colour, see `devices.rs`.
    #[serde(default)]
    pub look_at: i64,
    pub created_at_ms: i64,
}

fn on() -> bool {
    true
}

fn slug(label: &str) -> String {
    let mut out = String::new();
    for c in label.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(24);
    out.trim_matches('-').to_string()
}

impl DriveProfile {
    pub fn new(letter: &str, label: &str, color: &str, account_id: Option<String>) -> Self {
        let uid = uuid::Uuid::new_v4().simple().to_string();
        let slug = slug(label);
        let name = if slug.is_empty() { "drive" } else { &slug };
        Self {
            id: format!("drive-{uid}"),
            letter: letter.to_string(),
            label: label.to_string(),
            // The random suffix keeps two drives called "Personal" apart, including one that was
            // deleted and created again.
            marker_tag: format!("#td-{name}-{}", &uid[..8]),
            color: if COLORS.contains(&color) { color } else { COLORS[0] }.to_string(),
            account_id,
            tg_folder_id: None,
            mount_engine: MountEngineMode::Auto,
            cache_enabled: true,
            cache_size_gb: 10,
            part_size_mib: 1000,
            encryption_enabled: false,
            auto_mount: false,
            safety_copies: true,
            look_at: 0,
            created_at_ms: now_ms(),
        }
    }

    pub fn part_size_bytes(&self) -> u64 {
        self.part_size_mib.clamp(MIN_PART_MIB, MAX_PART_MIB) * 1024 * 1024
    }

    pub fn home_tag(&self) -> String {
        format!("{}-index", self.marker_tag)
    }

    pub fn safety_tag(&self) -> String {
        format!("{}-copy", self.marker_tag)
    }
}

/// What a channel of a drive is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelRole {
    Folder,
    /// Files in the drive root, and index backups.
    Home,
    /// Second copies of all files.
    Safety,
}

/// Finds our tag in a channel description: the drive's tag and the channel's role.
pub fn parse_tag(about: &str) -> Option<(String, ChannelRole)> {
    let tag = about.split_whitespace().rev().find(|w| w.starts_with("#td-"))?;
    for (suffix, role) in [("-index", ChannelRole::Home), ("-copy", ChannelRole::Safety)] {
        if let Some(base) = tag.strip_suffix(suffix).filter(|b| b.len() > 4) {
            return Some((base.to_string(), role));
        }
    }
    Some((tag.to_string(), ChannelRole::Folder))
}

/// `#td-my-files-1a2b3c4d` -> `my files`
pub fn label_from_tag(tag: &str) -> String {
    let body = tag.trim_start_matches("#td-");
    let name = match body.rsplit_once('-') {
        Some((n, suffix)) if suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_hexdigit()) => n,
        _ => body,
    };
    let name = name.replace('-', " ");
    if name.trim().is_empty() {
        "Restored drive".into()
    } else {
        name.trim().into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueItemStatus {
    Uploading,
    Queued,
    /// Waiting before the next automatic attempt.
    RetryWait,
    /// Needs the user (signed out, local copy missing).
    Blocked,
    /// Edited on two PCs; both versions were kept.
    Conflict,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: String,
    pub drive_id: String,
    pub drive_letter: String,
    pub file_name: String,
    pub path: String,
    pub folder: String,
    pub status: QueueItemStatus,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current_part: u32,
    pub total_parts: u32,
    pub speed_bps: u64,
    /// Error text, or the path of the conflicting copy.
    pub detail: Option<String>,
    pub retry_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveChannelLink {
    pub title: String,
    pub channel_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredDrive {
    pub tag: String,
    pub suggested_label: String,
    /// From an imported setup file.
    pub suggested_letter: Option<String>,
    pub suggested_color: Option<String>,
    pub channels: Vec<ChatRef>,
    pub home: Option<ChatRef>,
    pub safety: Option<ChatRef>,
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DriveStatus {
    Healthy,
    Syncing,
    /// Works, but something needs attention.
    Degraded,
    Offline,
    /// Not mounted.
    Idle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveHealthSnapshot {
    pub drive: DriveProfile,
    pub mounted: bool,
    pub mounting: bool,
    pub mounted_since_ms: Option<i64>,
    pub status: DriveStatus,
    /// Last measured round trip to Telegram, if any.
    pub latency_ms: Option<u64>,
    /// Share of recent connection checks that succeeded; `None` before the first check.
    pub reliability_pct: Option<f64>,
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub parts: u64,
    pub channels: u64,
    pub trash_files: u64,
    pub trash_bytes: u64,
    pub active_uploads: u32,
    pub pending_uploads: u32,
    pub pending_bytes: u64,
    pub conflicts: u32,
    pub upload_bps: u64,
    pub download_bps: u64,
    /// Recent connection checks: round trip in milliseconds, or `None` when Telegram did not answer.
    pub probes: Vec<Option<u64>>,
    pub mode: Option<String>,
    pub telegram_url: Option<String>,
    pub channel_links: Vec<DriveChannelLink>,
    pub last_backup_ms: Option<i64>,
    /// Files with a second copy on Telegram, out of `stored_files`.
    pub safe_files: u64,
    pub stored_files: u64,
    /// The drive is encrypted and this PC does not have its passphrase yet.
    pub locked: bool,
    pub problem: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_with_the_same_name_get_different_tags() {
        let a = DriveProfile::new("T", "My Files!", "sky", None);
        let b = DriveProfile::new("U", "My Files!", "nope", None);
        assert!(a.marker_tag.starts_with("#td-my-files-"));
        assert_ne!(a.marker_tag, b.marker_tag);
        assert_eq!(b.color, "emerald");
        assert_eq!(label_from_tag(&a.marker_tag), "my files");
    }

    #[test]
    fn reads_tags_from_channel_descriptions() {
        assert_eq!(
            parse_tag("Orbstow private storage #td-testt"),
            Some(("#td-testt".into(), ChannelRole::Folder))
        );
        assert_eq!(
            parse_tag("Orbstow master index backup #td-testt-index"),
            Some(("#td-testt".into(), ChannelRole::Home))
        );
        let p = DriveProfile::new("T", "A", "sky", None);
        assert_eq!(parse_tag(&p.safety_tag()), Some((p.marker_tag, ChannelRole::Safety)));
        assert_eq!(parse_tag("My holiday channel"), None);
        assert_eq!(label_from_tag("#td-testt"), "testt");
    }
}
