use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::util::now_ms;

const MAX_SPEED_POINTS: usize = 40;
const MAX_COMPLETED: usize = 30;
const MAX_FAILED: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferKind {
    Upload,
    Download,
    Forward,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveTransfer {
    pub id: String,
    pub kind: TransferKind,
    pub name: String,
    pub path: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current_part: u32,
    pub total_parts: u32,
    pub speed_bps: u64,
    pub started_at_ms: i64,
    pub channel: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedTransfer {
    pub id: String,
    pub name: String,
    pub path: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub error: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletedTransfer {
    pub id: String,
    pub kind: TransferKind,
    pub name: String,
    pub total_bytes: u64,
    pub parts: u32,
    pub duration_ms: u64,
    pub finished_at_ms: i64,
    pub channel: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub latency_ms: u64,
    pub history: Vec<SpeedPoint>,
    pub active: Vec<ActiveTransfer>,
    pub failed: Vec<FailedTransfer>,
    pub completed: Vec<CompletedTransfer>,
}

#[derive(Debug)]
pub struct TelemetryStore {
    history: VecDeque<SpeedPoint>,
    active: Vec<ActiveTransfer>,
    failed: VecDeque<FailedTransfer>,
    completed: VecDeque<CompletedTransfer>,
    pending_up_bytes: u64,
    pending_down_bytes: u64,
    last_tick_ms: i64,
    current_up_bps: u64,
    current_down_bps: u64,
    latency_ms: u64,
}

impl Default for TelemetryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryStore {
    pub fn new() -> Self {
        let now = now_ms();
        let mut history = VecDeque::with_capacity(MAX_SPEED_POINTS);
        for i in (0..MAX_SPEED_POINTS).rev() {
            history.push_back(SpeedPoint {
                ts_ms: now - (i as i64) * 1000,
                upload_bps: 0,
                download_bps: 0,
                latency_ms: 0,
            });
        }
        Self {
            history,
            active: Vec::new(),
            failed: VecDeque::new(),
            completed: VecDeque::new(),
            pending_up_bytes: 0,
            pending_down_bytes: 0,
            last_tick_ms: now,
            current_up_bps: 0,
            current_down_bps: 0,
            latency_ms: 0,
        }
    }

    pub fn record_upload_bytes(&mut self, bytes: u64) {
        self.pending_up_bytes += bytes;
    }

    pub fn record_download_bytes(&mut self, bytes: u64) {
        self.pending_down_bytes += bytes;
    }

    pub fn set_latency(&mut self, ms: u64) {
        self.latency_ms = ms;
    }

    pub fn push_sample(&mut self, upload_bps: u64, download_bps: u64, latency_ms: u64) {
        self.current_up_bps = upload_bps;
        self.current_down_bps = download_bps;
        self.latency_ms = latency_ms;
        self.history.push_back(SpeedPoint {
            ts_ms: now_ms(),
            upload_bps,
            download_bps,
            latency_ms,
        });
        while self.history.len() > MAX_SPEED_POINTS {
            self.history.pop_front();
        }
    }

    pub fn tick(&mut self) {
        let now = now_ms();
        let dt_ms = (now - self.last_tick_ms).max(1) as f64;
        self.last_tick_ms = now;
        let up_bps = ((self.pending_up_bytes as f64) * 1000.0 / dt_ms) as u64;
        let down_bps = ((self.pending_down_bytes as f64) * 1000.0 / dt_ms) as u64;
        self.pending_up_bytes = 0;
        self.pending_down_bytes = 0;
        self.push_sample(up_bps, down_bps, self.latency_ms);
    }

    pub fn start_transfer(&mut self, transfer: ActiveTransfer) {
        self.active.push(transfer);
    }

    pub fn update_transfer(&mut self, id: &str, done_bytes: u64, current_part: u32, speed_bps: u64) {
        if let Some(t) = self.active.iter_mut().find(|x| x.id == id) {
            t.done_bytes = done_bytes;
            t.current_part = current_part;
            t.speed_bps = speed_bps;
        }
    }

    pub fn finish_transfer(&mut self, id: &str, parts: u32) {
        if let Some(idx) = self.active.iter().position(|x| x.id == id) {
            let t = self.active.remove(idx);
            let now = now_ms();
            let dur = (now - t.started_at_ms).max(1) as u64;
            self.completed.push_front(CompletedTransfer {
                id: t.id,
                kind: t.kind,
                name: t.name,
                total_bytes: t.total_bytes.max(t.done_bytes),
                parts: parts.max(1),
                duration_ms: dur,
                finished_at_ms: now,
                channel: t.channel,
            });
            while self.completed.len() > MAX_COMPLETED {
                self.completed.pop_back();
            }
        }
    }

    pub fn fail_transfer(&mut self, id: &str, error: String) {
        if let Some(idx) = self.active.iter().position(|x| x.id == id) {
            let t = self.active.remove(idx);
            self.failed.push_front(FailedTransfer {
                id: t.id,
                name: t.name,
                path: t.path,
                done_bytes: t.done_bytes,
                total_bytes: t.total_bytes,
                error,
                at_ms: now_ms(),
            });
            while self.failed.len() > MAX_FAILED {
                self.failed.pop_back();
            }
        }
    }

    pub fn dismiss_failure(&mut self, id: &str) -> bool {
        if let Some(idx) = self.failed.iter().position(|x| x.id == id) {
            self.failed.remove(idx);
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        TelemetrySnapshot {
            upload_bps: self.current_up_bps,
            download_bps: self.current_down_bps,
            latency_ms: self.latency_ms,
            history: self.history.iter().cloned().collect(),
            active: self.active.clone(),
            failed: self.failed.iter().cloned().collect(),
            completed: self.completed.iter().cloned().collect(),
        }
    }
}
