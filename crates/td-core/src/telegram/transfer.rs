//! Uploading and downloading file data.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use futures_util::stream::{self, FuturesUnordered, StreamExt, TryStreamExt};
use grammers_tl_types as tl;
use moka::future::Cache;
use tokio_util::sync::CancellationToken;

use super::account::{AccountClient, Fail};
use crate::error::{TdError, TdResult};
use crate::storage::{PartSource, ProgressFn, UPLOAD_BLOCK};

/// Telegram would send up to 1 MiB, but the protocol library cannot receive messages that large.
const CHUNK: u64 = 512 * 1024;
const CHUNK_CACHE_BYTES: u64 = 96 * 1024 * 1024;
/// Files above this size use the "big file" upload call.
const BIG_FILE: u64 = 10 * 1024 * 1024;
const MAX_IN_FLIGHT: usize = 16;

/// Where Telegram keeps the data of one message.
#[derive(Debug, Clone)]
pub(crate) struct RemoteFile {
    pub dc: i32,
    pub location: tl::enums::InputFileLocation,
    pub size: u64,
}

/// (chat, message)
pub(crate) type FileKey = (Arc<str>, i32);

pub(crate) struct Transfers {
    /// File references stay valid for about an hour and are refreshed when they expire.
    pub files: Cache<FileKey, Arc<RemoteFile>>,
    /// Messages never change their data, so cached chunks cannot become stale.
    chunks: Cache<(FileKey, u64), Bytes>,
}

impl Default for Transfers {
    fn default() -> Self {
        Self {
            files: Cache::builder()
                .max_capacity(20_000)
                .time_to_live(Duration::from_secs(45 * 60))
                .build(),
            chunks: Cache::builder()
                .weigher(|_, b: &Bytes| b.len().max(1) as u32)
                .max_capacity(CHUNK_CACHE_BYTES)
                .time_to_idle(Duration::from_secs(120))
                .build(),
        }
    }
}

/// Shared by all callers that waited for the same chunk, hence the copy.
fn copy_error(e: &TdError) -> TdError {
    match e {
        TdError::Offline(s) => TdError::Offline(s.clone()),
        TdError::NotFound(s) => TdError::NotFound(s.clone()),
        TdError::ChannelMissing(s) => TdError::ChannelMissing(s.clone()),
        TdError::AuthRequired(s) => TdError::AuthRequired(s.clone()),
        TdError::FloodWait { seconds } => TdError::FloodWait { seconds: *seconds },
        e => TdError::Storage(e.to_string()),
    }
}

pub(crate) enum Source<'a> {
    Part(&'a PartSource),
    Memory(Bytes),
}

impl Source<'_> {
    fn len(&self) -> u64 {
        match self {
            Source::Part(p) => p.wire_len(),
            Source::Memory(b) => b.len() as u64,
        }
    }

    async fn read(&self, at: u64, len: usize) -> TdResult<Bytes> {
        match self {
            Source::Part(p) => p.read(at, len).await,
            Source::Memory(b) => Ok(b.slice(at as usize..at as usize + len)),
        }
    }
}

/// Grows while the line keeps up and shrinks when blocks take long, so slow connections do not
/// time out and fast ones are used fully.
struct Window(usize);

impl Window {
    fn done(&mut self, took: Duration) {
        if took < Duration::from_secs(4) {
            self.0 = (self.0 + 1).min(MAX_IN_FLIGHT);
        } else if took > Duration::from_secs(12) {
            self.0 = (self.0 / 2).max(1);
        }
    }
}

impl AccountClient {
    /// Uploads all blocks from `start` and returns the handle that turns them into a message.
    pub(crate) async fn upload_blocks(
        &self,
        source: Source<'_>,
        file_id: i64,
        start: u32,
        name: &str,
        progress: &ProgressFn<'_>,
        cancel: &CancellationToken,
    ) -> TdResult<tl::enums::InputFile> {
        let total = source.len();
        let count = total.div_ceil(UPLOAD_BLOCK) as u32;
        let big = total > BIG_FILE;
        let mut window = Window(4);
        let mut next = start.min(count);
        let mut sent = vec![false; count as usize];
        sent[..next as usize].fill(true);
        let (mut leading, mut done_bytes) = (next, (next as u64 * UPLOAD_BLOCK).min(total));
        let mut running = FuturesUnordered::new();
        loop {
            while next < count && running.len() < window.0 {
                let n = next;
                next += 1;
                let at = n as u64 * UPLOAD_BLOCK;
                // Read here, one at a time: that is the fastest order for hard disks.
                let bytes = source.read(at, (total - at).min(UPLOAD_BLOCK) as usize).await?;
                running.push(async move {
                    let t = Instant::now();
                    let (len, bytes) = (bytes.len() as u64, bytes.to_vec());
                    let ok = if big {
                        let req = tl::functions::upload::SaveBigFilePart {
                            file_id,
                            file_part: n as i32,
                            file_total_parts: count as i32,
                            bytes,
                        };
                        self.transfer(None, &req).await
                    } else {
                        let req = tl::functions::upload::SaveFilePart {
                            file_id,
                            file_part: n as i32,
                            bytes,
                        };
                        self.transfer(None, &req).await
                    };
                    ok.map(|saved| (n, len, saved, t.elapsed()))
                });
            }
            let r = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(TdError::Cancelled),
                r = running.next() => r,
            };
            let Some(r) = r else { break };
            let (n, len, saved, took) = r?;
            if !saved {
                return Err(TdError::Storage("Telegram did not store an uploaded block".into()));
            }
            window.done(took);
            sent[n as usize] = true;
            done_bytes += len;
            while leading < count && sent[leading as usize] {
                leading += 1;
            }
            progress(done_bytes, leading);
        }
        Ok(if big {
            tl::types::InputFileBig {
                id: file_id,
                parts: count as i32,
                name: name.into(),
            }
            .into()
        } else {
            tl::types::InputFile {
                id: file_id,
                parts: count as i32,
                name: name.into(),
                md5_checksum: String::new(),
            }
            .into()
        })
    }

    /// Reads `[start, end)` of a message's file.
    pub(crate) async fn read_range(
        &self,
        chat: &tl::enums::InputPeer,
        key: &FileKey,
        start: u64,
        end: u64,
    ) -> TdResult<Bytes> {
        if start >= end {
            return Ok(Bytes::new());
        }
        let pieces: Vec<Bytes> = stream::iter(start / CHUNK..=(end - 1) / CHUNK)
            .map(|n| async move {
                let data = self
                    .transfers
                    .chunks
                    .try_get_with((key.clone(), n), self.fetch_chunk(chat, key, n))
                    .await
                    .map_err(|e: Arc<TdError>| copy_error(&e))?;
                let base = n * CHUNK;
                let from = (start.max(base) - base).min(data.len() as u64) as usize;
                let to = (end - base).min(data.len() as u64) as usize;
                Ok::<_, TdError>(data.slice(from..to.max(from)))
            })
            .buffered(4)
            .try_collect()
            .await?;
        if let [one] = &pieces[..] {
            return Ok(one.clone());
        }
        let mut out = BytesMut::with_capacity((end - start) as usize);
        pieces.iter().for_each(|p| out.extend_from_slice(p));
        Ok(out.freeze())
    }

    pub(crate) async fn forget_chunks(&self, key: &FileKey, size: u64) {
        for n in 0..=size / CHUNK + 1 {
            self.transfers.chunks.invalidate(&(key.clone(), n)).await;
        }
    }

    async fn fetch_chunk(&self, chat: &tl::enums::InputPeer, key: &FileKey, n: u64) -> TdResult<Bytes> {
        let mut dc = None;
        for _ in 0..5 {
            let file = self
                .transfers
                .files
                .try_get_with(key.clone(), self.locate(chat, key.1))
                .await
                .map_err(|e: Arc<TdError>| copy_error(&e))?;
            if n * CHUNK >= file.size {
                return Ok(Bytes::new());
            }
            let at_dc = dc.unwrap_or(file.dc);
            let req = tl::functions::upload::GetFile {
                precise: true,
                cdn_supported: false,
                location: file.location.clone(),
                offset: (n * CHUNK) as i64,
                limit: CHUNK as i32,
            };
            match self.transfer(Some(at_dc), &req).await {
                Ok(tl::enums::upload::File::File(f)) => {
                    let want = (file.size - n * CHUNK).min(CHUNK);
                    // Photo sizes are only estimates, documents are exact.
                    let exact = matches!(
                        file.location,
                        tl::enums::InputFileLocation::InputDocumentFileLocation(_)
                    );
                    if exact && f.bytes.len() as u64 != want {
                        return Err(TdError::Storage("Telegram returned an incomplete block".into()));
                    }
                    return Ok(f.bytes.into());
                }
                Ok(_) => return Err(TdError::Storage("Telegram redirected the download".into())),
                Err(f) if f.is("FILE_REFERENCE_*") => self.transfers.files.invalidate(key).await,
                Err(Fail::Rpc(e)) if e.code == 303 => dc = e.value.map(|v| v as i32),
                Err(f) if f.is("AUTH_KEY_UNREGISTERED") => self.forget_dc(at_dc).await,
                Err(f) => return Err(f.into()),
            }
        }
        Err(TdError::Storage("Telegram kept redirecting the download".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_follows_the_line_speed() {
        let mut w = Window(4);
        (0..100).for_each(|_| w.done(Duration::from_millis(300)));
        assert_eq!(w.0, MAX_IN_FLIGHT);
        w.done(Duration::from_secs(6));
        assert_eq!(w.0, MAX_IN_FLIGHT);
        (0..10).for_each(|_| w.done(Duration::from_secs(20)));
        assert_eq!(w.0, 1);
    }
}
