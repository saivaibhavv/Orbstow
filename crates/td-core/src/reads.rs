//! Streaming reads: local copy while a file is uploading, otherwise ordered parallel downloads.

use std::collections::VecDeque;
use std::future::Future;
use std::io::SeekFrom;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream::{self, BoxStream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::task::AbortOnDropHandle;

use crate::crypto::{self, HEADER_LEN};
use crate::drive::DriveRuntime;
use crate::error::{TdError, TdResult};
use crate::index::{FilePart, Node};
use crate::uploads::short_sum;

/// Matches the download blocks, so plain reads never fetch a block twice.
const PIECE: u64 = 512 * 1024;
const MAX_AHEAD: usize = 24;

pub type ByteStream = BoxStream<'static, TdResult<Bytes>>;

/// Splits `[start, end)` of a file into aligned reads of its parts.
fn plan(parts: &[FilePart], start: u64, end: u64) -> Vec<(usize, u64, u64)> {
    let mut out = Vec::new();
    let mut base = 0;
    for (i, p) in parts.iter().enumerate() {
        let from = start.max(base) - base;
        let to = end.min(base + p.size).saturating_sub(base);
        let mut at = from;
        while at < to {
            let next = ((at / PIECE + 1) * PIECE).min(to);
            out.push((i, at, next));
            at = next;
        }
        base += p.size;
    }
    out
}

/// Runs `fetch` for all pieces and yields the results in order.
///
/// Data that is already on its way delays everything asked for later, for example after the user
/// jumps in a video. So the number of running fetches follows the line: about half a second of data.
fn read_ahead<P, F, R>(pieces: Vec<P>, fetch: F) -> ByteStream
where
    P: Send + 'static,
    F: Fn(P) -> R + Send + 'static,
    R: Future<Output = TdResult<Bytes>> + Send + 'static,
{
    type Running = VecDeque<AbortOnDropHandle<(TdResult<Bytes>, Duration)>>;
    let state = (pieces.into_iter(), Running::new(), 2usize, fetch);
    stream::unfold(state, |(mut todo, mut running, mut window, fetch)| async move {
        while running.len() < window {
            let Some(p) = todo.next() else { break };
            let work = fetch(p);
            running.push_back(AbortOnDropHandle::new(tokio::spawn(async move {
                let t = Instant::now();
                (work.await, t.elapsed())
            })));
        }
        let (data, took) = match running.pop_front()?.await {
            Ok(r) => r,
            Err(e) => (Err(TdError::Storage(format!("Reading stopped: {e}"))), Duration::ZERO),
        };
        if took < Duration::from_millis(500) {
            window = (window + 1).min(MAX_AHEAD);
        } else if took > Duration::from_millis(1000) {
            window = (window - window / 4 - 1).max(2);
        }
        if data.is_err() {
            // Nothing after a gap can be used.
            (todo, running) = (Vec::new().into_iter(), Running::new());
        }
        Some((data, (todo, running, window, fetch)))
    })
    .boxed()
}

impl DriveRuntime {
    /// Streams bytes `[start, end)` of the file at `path`, as described by `node`.
    pub async fn read(self: &Arc<Self>, node: &Node, start: u64, end: u64) -> TdResult<ByteStream> {
        let end = end.min(node.size);
        if start >= end {
            return Ok(stream::empty().boxed());
        }
        let mut node = node.clone();
        if let Some(job) = node.pending.clone() {
            match tokio::fs::File::open(self.staged_copy(&job)).await {
                Ok(f) => return Self::read_local(f, start, end).await,
                Err(_) => {
                    // The upload may have finished between looking up the file and opening the copy.
                    let idx = self.index.read().await;
                    let fresh = idx
                        .get(&node.path)
                        .filter(|n| n.pending.is_none() && n.size == node.size);
                    node = fresh
                        .cloned()
                        .ok_or_else(|| TdError::Storage("The local copy of this file is missing".into()))?;
                }
            }
        }
        if node.parts.iter().map(|p| p.size).sum::<u64>() < end {
            return Err(TdError::Storage(
                "Some parts of this file are missing on Telegram".into(),
            ));
        }
        if node.parts.iter().any(|p| p.encrypted) && self.key().is_none() {
            return Err(TdError::PermissionDenied(
                "Unlock this encrypted drive in the app first".into(),
            ));
        }
        let pieces = plan(&node.parts, start, end);
        let me = self.clone();
        let count = node.parts.len() as u32;
        let parts = node.parts.clone();
        let node = Arc::new(node);
        let fetch = move |(i, from, to): (usize, u64, u64)| {
            let (me, node) = (me.clone(), node.clone());
            async move {
                let data = me.read_piece(&node.parts[i], from, to).await?;
                if data.len() as u64 != to - from {
                    return Err(TdError::Storage("Telegram returned an incomplete file".into()));
                }
                me.telemetry
                    .lock()
                    .unwrap()
                    .download_progress(&node.path, node.size, count, data.len() as u64);
                Ok(data)
            }
        };
        Ok(self.clone().verified(parts, start, end, read_ahead(pieces, fetch)))
    }

    /// Compares every part that is read completely with its checksum. Wrong data is never handed
    /// out to the end: the reader gets an error, asks again, and then gets the safety copy.
    fn verified(self: Arc<Self>, parts: Vec<FilePart>, start: u64, end: u64, data: ByteStream) -> ByteStream {
        let mut at = 0;
        let mut checks: VecDeque<(u64, u64, FilePart)> = VecDeque::new();
        for p in parts {
            let (from, to) = (at, at + p.size);
            at = to;
            if p.sum.is_some() && start <= from && to <= end && p.size > 0 {
                checks.push_back((from, to, p));
            }
        }
        if checks.is_empty() {
            return data;
        }
        let state = (self, data, checks, Sha256::new(), start);
        stream::unfold(state, |(me, mut data, mut checks, mut sum, mut pos)| async move {
            let mut item = data.next().await?;
            if let (Ok(b), Some((from, to, part))) = (&item, checks.front()) {
                // A chunk never reaches into the next part, see `plan`.
                if pos >= *from {
                    sum.update(b);
                }
                pos += b.len() as u64;
                if pos >= *to {
                    let got = hex::encode(sum.finalize_reset());
                    if part.sum.as_deref() != Some(&short_sum(&got)) {
                        me.mark_damaged(part);
                        me.storage.forget_cached(part).await;
                        item = Err(TdError::Storage("Telegram returned damaged data".into()));
                    }
                    checks.pop_front();
                }
            }
            Some((item, (me, data, checks, sum, pos)))
        })
        .boxed()
    }

    async fn read_local(mut f: tokio::fs::File, start: u64, end: u64) -> TdResult<ByteStream> {
        f.seek(SeekFrom::Start(start)).await?;
        let s = stream::try_unfold((f, end - start), |(mut f, left)| async move {
            if left == 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; left.min(512 * 1024) as usize];
            let n = f.read(&mut buf).await?;
            if n == 0 {
                return Err(TdError::Storage("The local copy ended early".into()));
            }
            buf.truncate(n);
            Ok(Some((Bytes::from(buf), (f, left - n as u64))))
        });
        Ok(s.boxed())
    }

    /// Uses the safety copy when the message itself is gone or damaged.
    async fn read_piece(&self, part: &FilePart, from: u64, to: u64) -> TdResult<Bytes> {
        let first = match self.is_damaged(part) {
            true => Err(TdError::Crypto("This file is damaged on Telegram".into())),
            false => self.read_message(part, from, to).await,
        };
        let Err(TdError::NotFound(_) | TdError::ChannelMissing(_) | TdError::Crypto(_)) = first else {
            return first;
        };
        let copy = self.index.read().await.meta().copy_of(part);
        match copy {
            Some(c) => self.read_message(&c, from, to).await,
            // It may have been the connection, so the message gets another chance.
            None if self.is_damaged(part) => self.read_message(part, from, to).await,
            None => first,
        }
    }

    async fn read_message(&self, part: &FilePart, from: u64, to: u64) -> TdResult<Bytes> {
        if !part.encrypted {
            return self.storage.read_part_range(part, from, to).await;
        }
        let key = self
            .key()
            .ok_or_else(|| TdError::PermissionDenied("Unlock this encrypted drive in the app first".into()))?;
        let header = self.storage.read_part_range(part, 0, HEADER_LEN).await?;
        let cipher = key.part_cipher(&crypto::parse_header(&header)?);
        let (a, b, first) = crypto::wire_range(from, to, part.size);
        let wire = self.storage.read_part_range(part, a, b).await?;
        let size = part.size;
        tokio::task::spawn_blocking(move || cipher.open_range(&wire, first, from, to, size))
            .await
            .map_err(|e| TdError::Crypto(e.to_string()))?
            .map(Bytes::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_cover_the_range_once_and_stay_aligned() {
        let part = |size| FilePart {
            msg_id: 1,
            size,
            chat: None,
            owned: true,
            encrypted: false,
            copy: None,
            sum: None,
        };
        let parts = [part(PIECE * 2 + 10), part(PIECE), part(5)];
        let total = PIECE * 3 + 15;
        for (s, e) in [
            (0, total),
            (5, PIECE + 1),
            (PIECE * 2 + 9, PIECE * 2 + 11),
            (total - 1, total),
        ] {
            let p = plan(&parts, s, e);
            assert_eq!(p.iter().map(|(_, a, b)| b - a).sum::<u64>(), e - s);
            assert!(p.iter().all(|(_, a, b)| a / PIECE == (b - 1) / PIECE));
        }
    }
}
