//! Adding files and folders of this PC to a drive from the window.

use std::path::PathBuf;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::engine::DriveEngine;
use crate::error::{TdError, TdResult};
use crate::util::{is_system_path, join_path, mtime_ms};

/// What to do with a file whose name is already taken in the drive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SameName {
    /// Adds a number to the new file.
    #[default]
    KeepBoth,
    /// The new file takes its place; the old one is kept as an older version. Folders are merged.
    Replace,
    /// Leaves out files that are already there. Folders are merged.
    Skip,
}

/// Files being read from this PC. They show up in the upload queue one by one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Adding {
    pub drive_id: String,
    pub name: String,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Added {
    pub added: u64,
    pub skipped: u64,
    /// Files that could not be read, with the reason.
    pub failed: Vec<String>,
}

struct Found {
    source: PathBuf,
    target: String,
    size: u64,
    dir: bool,
}

/// Everything below the sources, folders before their content.
fn walk(sources: Vec<(PathBuf, String)>) -> Vec<Found> {
    let mut out = Vec::new();
    let mut todo = sources;
    todo.reverse();
    while let Some((source, target)) = todo.pop() {
        // A link to another folder could lead back here and never end.
        let Ok(meta) = std::fs::symlink_metadata(&source) else {
            out.push(Found {
                source,
                target,
                size: 0,
                dir: false,
            });
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            for e in std::fs::read_dir(&source).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                // Windows keeps thumbnails and folder settings in these.
                if !["desktop.ini", "thumbs.db"].contains(&name.to_lowercase().as_str()) {
                    todo.push((e.path(), join_path(&target, &name)));
                }
            }
        }
        out.push(Found {
            source,
            target,
            size: if meta.is_dir() { 0 } else { meta.len() },
            dir: meta.is_dir(),
        });
    }
    out
}

fn name_of(p: &std::path::Path) -> Option<String> {
    p.file_name().map(|n| n.to_string_lossy().into_owned())
}

impl DriveEngine {
    /// Names of `sources` that already exist in the folder, so the window can ask what to do.
    pub async fn taken_names(&self, drive: Option<&str>, folder: &str, sources: &[PathBuf]) -> TdResult<Vec<String>> {
        let rt = self.runtime(drive).await?;
        let idx = rt.index.read().await;
        let names = sources.iter().filter_map(|s| name_of(s));
        Ok(names.filter(|n| idx.get(&join_path(folder, n)).is_some()).collect())
    }

    pub fn adding(&self) -> Option<Adding> {
        self.adding.lock().unwrap().as_ref().map(|a| a.0.clone())
    }

    /// Stops after the current file. Files added so far stay.
    pub fn cancel_adding(&self) {
        if let Some((_, stop)) = self.adding.lock().unwrap().as_ref() {
            stop.cancel();
        }
    }

    /// Copies files and folders from this PC into a drive folder. A file that cannot be read does
    /// not stop the others.
    pub async fn add_files(
        &self,
        drive: Option<&str>,
        folder: &str,
        sources: Vec<PathBuf>,
        same: SameName,
    ) -> TdResult<Added> {
        let rt = self.runtime(drive).await?;
        // One after the other: two at once would only make the disk slower.
        let _turn = self.add_turn.lock().await;
        let mut roots = Vec::new();
        for src in sources {
            let Some(name) = name_of(&src) else { continue };
            let mut to = join_path(folder, &name);
            if same == SameName::KeepBoth {
                to = rt.index.read().await.free_path(&to);
            }
            if !is_system_path(&to) {
                roots.push((src, to));
            }
        }
        let found = tokio::task::spawn_blocking(move || walk(roots))
            .await
            .map_err(|e| TdError::Storage(e.to_string()))?;
        let stop = CancellationToken::new();
        let status = Adding {
            drive_id: rt.id.clone(),
            files_total: found.iter().filter(|f| !f.dir).count() as u64,
            bytes_total: found.iter().map(|f| f.size).sum(),
            ..Default::default()
        };
        *self.adding.lock().unwrap() = Some((status, stop.clone()));
        let mut out = Added::default();
        let mut result = Ok(());
        for f in found {
            if stop.is_cancelled() {
                break;
            }
            if let Some((a, _)) = self.adding.lock().unwrap().as_mut() {
                a.name = name_of(&f.source).unwrap_or_default();
            }
            match self.add_one(&rt, &f, same, &stop).await {
                Ok(true) => out.added += !f.dir as u64,
                Ok(false) => out.skipped += 1,
                Err(TdError::Cancelled) => break,
                Err(e @ (TdError::DiskFull | TdError::PermissionDenied(_) | TdError::NotFound(_))) => {
                    result = Err(e); // the same would happen to all others
                    break;
                }
                Err(e) => {
                    tracing::warn!("A file was not added: {e}");
                    let name = name_of(&f.source).unwrap_or_default();
                    out.failed.push(format!("{name}: {}", e.user_message()));
                }
            }
            if let Some((a, _)) = self.adding.lock().unwrap().as_mut() {
                a.files_done += !f.dir as u64;
            }
        }
        *self.adding.lock().unwrap() = None;
        self.refresh_explorer(&rt.id).await;
        result.map(|()| out)
    }

    async fn add_one(
        &self,
        rt: &std::sync::Arc<crate::drive::DriveRuntime>,
        f: &Found,
        same: SameName,
        stop: &CancellationToken,
    ) -> TdResult<bool> {
        let taken = rt.index.read().await.get(&f.target).map(|n| n.is_dir());
        if f.dir {
            return match taken {
                Some(true) => Ok(true),
                Some(false) => Err(TdError::AlreadyExists(f.target.clone())),
                None => rt.create_folder(&f.target).await.map(|_| true),
            };
        }
        if same == SameName::Skip && taken.is_some() {
            self.count_added(f.size);
            return Ok(false);
        }
        let file = tokio::fs::File::open(&f.source).await.map_err(|e| {
            let in_use = e.raw_os_error() == Some(32);
            TdError::InvalidInput(match in_use {
                true => "Another program is using this file".into(),
                false => format!("Windows cannot read this file ({e})"),
            })
        })?;
        let meta = file.metadata().await?;
        let (counter, stopped) = (self.adding.clone(), stop.clone());
        let body = tokio_util::io::ReaderStream::with_capacity(file, 1 << 20).map(move |chunk| {
            if stopped.is_cancelled() {
                return Err(std::io::Error::other("cancelled"));
            }
            if let (Ok(c), Some((a, _))) = (&chunk, counter.lock().unwrap().as_mut()) {
                a.bytes_done += c.len() as u64;
            }
            chunk
        });
        match rt.write_file(&f.target, body, Some(meta.len()), mtime_ms(&meta)).await {
            Err(_) if stop.is_cancelled() => Err(TdError::Cancelled),
            r => r.map(|_| true),
        }
    }

    fn count_added(&self, bytes: u64) {
        if let Some((a, _)) = self.adding.lock().unwrap().as_mut() {
            a.bytes_done += bytes;
        }
    }
}
