use serde::{Deserialize, Serialize};

use crate::config::MountEngineMode;
use crate::util::now_ms;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramAccount {
    pub id: String,
    pub label: String,
    pub phone: String,
    pub api_id: i32,
    pub has_api_hash: bool,
    pub connected: bool,
    pub color: String,
    pub created_at_ms: i64,
}

impl TelegramAccount {
    pub fn new_default() -> Self {
        Self {
            id: "acc-personal".to_string(),
            label: "Personal Telegram".to_string(),
            phone: "+91 ••••• •••42".to_string(),
            api_id: 0,
            has_api_hash: false,
            connected: true,
            color: "emerald".to_string(),
            created_at_ms: now_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveProfile {
    pub id: String,
    pub letter: String,
    pub label: String,
    pub marker_tag: String,
    pub color: String, // "emerald" | "sky" | "amber" | "violet" | "rose"
    /// Linked Telegram account ID (`None` = pooled across all connected accounts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub mount_engine: MountEngineMode,
    pub cache_enabled: bool,
    pub cache_size_gb: u32,
    pub part_size_mib: u64,
    pub encryption_enabled: bool,
    pub auto_mount: bool,
    pub created_at_ms: i64,
}

impl DriveProfile {
    pub fn default_primary() -> Self {
        Self {
            id: "drive-personal".to_string(),
            letter: "T".to_string(),
            label: "Personal".to_string(),
            marker_tag: "#td-personal".to_string(),
            color: "emerald".to_string(),
            account_id: Some("acc-personal".to_string()),
            mount_engine: MountEngineMode::Auto,
            cache_enabled: false,
            cache_size_gb: 10,
            part_size_mib: 1900,
            encryption_enabled: false,
            auto_mount: true,
            created_at_ms: now_ms(),
        }
    }

    pub fn new_custom(
        id: String,
        letter: String,
        label: String,
        color: String,
        account_id: Option<String>,
    ) -> Self {
        let slug: String = label
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let tag = if slug.is_empty() {
            format!("#td-{}", &id[..id.len().min(8)])
        } else {
            format!("#td-{slug}")
        };
        Self {
            id,
            letter: letter.to_ascii_uppercase(),
            label,
            marker_tag: tag,
            color,
            account_id,
            mount_engine: MountEngineMode::Auto,
            cache_enabled: false,
            cache_size_gb: 10,
            part_size_mib: 1900,
            encryption_enabled: false,
            auto_mount: false,
            created_at_ms: now_ms(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueItemStatus {
    Uploading,
    Verifying,
    Conflict,
    Queued,
    RetryWait,
    Merged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeQueueItem {
    pub id: String,
    pub drive_id: String,
    pub drive_letter: String,
    pub file_name: String,
    pub path: String,
    pub channel: String,
    pub status: QueueItemStatus,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current_part: u32,
    pub total_parts: u32,
    pub speed_bps: u64,
    pub conflict_reason: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveHealthSnapshot {
    pub drive: DriveProfile,
    pub mounted: bool,
    pub status: String, // "healthy" | "syncing" | "degraded" | "idle" | "error"
    pub latency_ms: u64,
    pub uptime_pct: f64,
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub parts: u64,
    pub channels: u64,
    pub active_uploads: u32,
    pub conflicts: u32,
    pub upload_bps: u64,
    pub download_bps: u64,
    pub sparkline: Vec<u64>,
    pub mode: String,
}
