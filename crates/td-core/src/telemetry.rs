//! Live transfer figures of one drive. Everything here is measured; nothing is estimated.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::util::{base_of, now_ms};

pub const HISTORY_SECONDS: usize = 60;
const MAX_COMPLETED: usize = 50;
const MAX_PROBES: usize = 60;
/// A download with no traffic for this long has ended.
const DOWNLOAD_IDLE_MS: i64 = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferKind {
    Upload,
    Download,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveTransfer {
    pub id: String,
    pub drive_id: String,
    pub kind: TransferKind,
    pub name: String,
    pub path: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current_part: u32,
    pub total_parts: u32,
    pub speed_bps: u64,
    pub started_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletedTransfer {
    pub id: String,
    pub drive_id: String,
    pub kind: TransferKind,
    pub name: String,
    pub path: String,
    pub total_bytes: u64,
    pub parts: u32,
    pub duration_ms: u64,
    pub finished_at_ms: i64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct SpeedPoint {
    pub ts_ms: i64,
    pub upload_bps: u64,
    pub download_bps: u64,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub upload_bps: u64,
    pub download_bps: u64,
    pub latency_ms: Option<u64>,
    pub history: Vec<SpeedPoint>,
    pub active: Vec<ActiveTransfer>,
    pub completed: Vec<CompletedTransfer>,
}

struct Live {
    t: ActiveTransfer,
    window: u64,
    last_ms: i64,
}

pub struct TelemetryStore {
    drive_id: String,
    history: VecDeque<SpeedPoint>,
    live: HashMap<String, Live>,
    completed: VecDeque<CompletedTransfer>,
    up: u64,
    down: u64,
    last_tick_ms: i64,
    latency_ms: Option<u64>,
    probes: VecDeque<Option<u64>>,
}

impl TelemetryStore {
    pub fn new(drive_id: &str) -> Self {
        Self {
            drive_id: drive_id.to_string(),
            history: VecDeque::new(),
            live: HashMap::new(),
            completed: VecDeque::new(),
            up: 0,
            down: 0,
            last_tick_ms: now_ms(),
            latency_ms: None,
            probes: VecDeque::new(),
        }
    }

    /// Records a connection check: round-trip time, or `None` when it failed.
    pub fn record_probe(&mut self, result: Option<u64>) {
        self.latency_ms = result;
        self.probes.push_back(result);
        while self.probes.len() > MAX_PROBES {
            self.probes.pop_front();
        }
    }

    pub fn reliability_pct(&self) -> Option<f64> {
        if self.probes.is_empty() {
            return None;
        }
        let ok = self.probes.iter().filter(|p| p.is_some()).count();
        Some(ok as f64 * 100.0 / self.probes.len() as f64)
    }

    pub fn online(&self) -> Option<bool> {
        self.probes.back().map(|p| p.is_some())
    }

    pub fn probes(&self) -> Vec<Option<u64>> {
        self.probes.iter().copied().collect()
    }

    pub fn start_upload(&mut self, id: &str, path: &str, done: u64, total: u64, part: u32, parts: u32) {
        let now = now_ms();
        self.live.insert(
            id.to_string(),
            Live {
                t: ActiveTransfer {
                    id: id.to_string(),
                    drive_id: self.drive_id.clone(),
                    kind: TransferKind::Upload,
                    name: base_of(path),
                    path: path.to_string(),
                    done_bytes: done,
                    total_bytes: total,
                    current_part: part,
                    total_parts: parts,
                    speed_bps: 0,
                    started_at_ms: now,
                },
                window: 0,
                last_ms: now,
            },
        );
    }

    /// `done` is the total confirmed by Telegram, so it can move back when a part is sent again.
    pub fn upload_progress(&mut self, id: &str, done: u64, part: u32) {
        if let Some(l) = self.live.get_mut(id) {
            let gained = done.saturating_sub(l.t.done_bytes);
            l.t.done_bytes = done;
            l.t.current_part = part;
            l.window += gained;
            l.last_ms = now_ms();
            self.up += gained;
        }
    }

    pub fn finish_upload(&mut self, id: &str, path: &str) {
        if let Some(mut l) = self.live.remove(id) {
            l.t.path = path.to_string();
            l.t.name = base_of(path);
            l.t.done_bytes = l.t.total_bytes;
            self.complete(l.t, now_ms());
        }
    }

    pub fn stop_upload(&mut self, id: &str) {
        self.live.remove(id);
    }

    /// Windows reads one file through many short requests; they show up as one download.
    pub fn download_progress(&mut self, path: &str, size: u64, parts: u32, bytes: u64) {
        let now = now_ms();
        self.down += bytes;
        let id = format!("dl:{}:{}", self.drive_id, path.to_lowercase());
        let l = self.live.entry(id.clone()).or_insert_with(|| Live {
            t: ActiveTransfer {
                id,
                drive_id: self.drive_id.clone(),
                kind: TransferKind::Download,
                name: base_of(path),
                path: path.to_string(),
                done_bytes: 0,
                total_bytes: size,
                current_part: 1,
                total_parts: parts.max(1),
                speed_bps: 0,
                started_at_ms: now,
            },
            window: 0,
            last_ms: now,
        });
        l.t.done_bytes = (l.t.done_bytes + bytes).min(size);
        l.window += bytes;
        l.last_ms = now;
    }

    fn complete(&mut self, t: ActiveTransfer, at: i64) {
        self.completed.push_front(CompletedTransfer {
            id: format!("{}@{at}", t.id),
            drive_id: t.drive_id,
            kind: t.kind,
            name: t.name,
            path: t.path,
            total_bytes: t.done_bytes,
            parts: t.total_parts,
            duration_ms: (at - t.started_at_ms).max(1) as u64,
            finished_at_ms: at,
        });
        self.completed.truncate(MAX_COMPLETED);
    }

    /// Closes the current one-second window.
    pub fn tick(&mut self) {
        let now = now_ms();
        let dt = (now - self.last_tick_ms).max(1) as f64 / 1000.0;
        self.last_tick_ms = now;
        self.history.push_back(SpeedPoint {
            ts_ms: now,
            upload_bps: (self.up as f64 / dt) as u64,
            download_bps: (self.down as f64 / dt) as u64,
            latency_ms: self.latency_ms.unwrap_or(0),
        });
        while self.history.len() > HISTORY_SECONDS {
            self.history.pop_front();
        }
        self.up = 0;
        self.down = 0;
        for l in self.live.values_mut() {
            let inst = l.window as f64 / dt;
            // Smooth over a few seconds: blocks arrive in bursts.
            l.t.speed_bps = (l.t.speed_bps as f64 * 0.7 + inst * 0.3) as u64;
            l.window = 0;
        }
        let ended: Vec<String> = self
            .live
            .iter()
            .filter(|(_, l)| {
                // A file that was read completely is most likely copied, so nothing more follows.
                let idle = match l.t.done_bytes >= l.t.total_bytes {
                    true => 500,
                    false => DOWNLOAD_IDLE_MS,
                };
                l.t.kind == TransferKind::Download && now - l.last_ms > idle
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in ended {
            if let Some(l) = self.live.remove(&k) {
                self.complete(l.t, l.last_ms);
            }
        }
    }

    pub fn upload(&self, id: &str) -> Option<&ActiveTransfer> {
        self.live.get(id).map(|l| &l.t)
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        let last = self.history.back().copied().unwrap_or_default();
        let mut active: Vec<ActiveTransfer> = self.live.values().map(|l| l.t.clone()).collect();
        active.sort_by(|a, b| a.started_at_ms.cmp(&b.started_at_ms).then_with(|| a.id.cmp(&b.id)));
        TelemetrySnapshot {
            upload_bps: last.upload_bps,
            download_bps: last.download_bps,
            latency_ms: self.latency_ms,
            history: self.history.iter().copied().collect(),
            active,
            completed: self.completed.iter().cloned().collect(),
        }
    }
}

impl TelemetrySnapshot {
    /// Adds another drive's figures. All drives tick together, so points line up from the end.
    pub fn merge(&mut self, other: TelemetrySnapshot) {
        self.upload_bps += other.upload_bps;
        self.download_bps += other.download_bps;
        self.latency_ms = match (self.latency_ms, other.latency_ms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if other.history.len() > self.history.len() {
            let missing = other.history.len() - self.history.len();
            let mut padded: Vec<SpeedPoint> = other.history[..missing]
                .iter()
                .map(|p| SpeedPoint {
                    ts_ms: p.ts_ms,
                    ..Default::default()
                })
                .collect();
            padded.append(&mut self.history);
            self.history = padded;
        }
        for (a, b) in self.history.iter_mut().rev().zip(other.history.iter().rev()) {
            a.upload_bps += b.upload_bps;
            a.download_bps += b.download_bps;
            a.latency_ms = a.latency_ms.max(b.latency_ms);
        }
        self.active.extend(other.active);
        self.completed.extend(other.completed);
        self.completed.sort_by_key(|c| std::cmp::Reverse(c.finished_at_ms));
        self.completed.truncate(MAX_COMPLETED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_reads_of_one_file_are_one_download() {
        let mut t = TelemetryStore::new("d");
        t.download_progress("/A.mp4", 100, 1, 30);
        t.download_progress("/a.mp4", 100, 1, 90);
        let s = t.snapshot();
        assert_eq!(s.active.len(), 1);
        assert_eq!(s.active[0].done_bytes, 100);
    }

    #[test]
    fn reliability_reflects_real_checks() {
        let mut t = TelemetryStore::new("d");
        assert_eq!(t.reliability_pct(), None);
        t.record_probe(Some(20));
        t.record_probe(None);
        assert_eq!(t.reliability_pct(), Some(50.0));
        assert_eq!(t.online(), Some(false));
        assert_eq!(t.snapshot().latency_ms, None);
    }

    #[test]
    fn merging_aligns_histories_of_different_length() {
        let p = |u| SpeedPoint {
            ts_ms: 1,
            upload_bps: u,
            ..Default::default()
        };
        let mut a = TelemetrySnapshot {
            history: vec![p(5)],
            ..Default::default()
        };
        a.merge(TelemetrySnapshot {
            history: vec![p(1), p(2)],
            ..Default::default()
        });
        assert_eq!(a.history.iter().map(|h| h.upload_bps).collect::<Vec<_>>(), [1, 7]);
    }
}
