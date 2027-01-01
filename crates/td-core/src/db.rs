//! Per-drive SQLite store: the file index, the upload queue, deferred deletions and small settings.
//!
//! Index changes and the upload job they belong to are written in one transaction, so after a
//! crash a file entry and its queued upload either both exist or neither does.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::error::{TdError, TdResult};
use crate::index::{ChatRef, FilePart};
use crate::util::now_ms;

/// One file waiting to reach Telegram. The job is tied to file entries by `id`, never by path, so
/// renaming, moving or replacing a file while it uploads cannot attach the data to the wrong name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadJob {
    pub id: String,
    /// File name inside the drive's staging folder.
    pub staging: String,
    pub name: String,
    pub total: u64,
    pub part_size: u64,
    #[serde(default)]
    pub encrypted: bool,
    /// SHA-256 of each part's plaintext.
    #[serde(default)]
    pub hashes: Vec<String>,
    /// Parts already stored on Telegram.
    #[serde(default)]
    pub parts: Vec<FilePart>,
    /// Progress inside the current part, so a restart does not resend gigabytes.
    #[serde(default)]
    pub resume: Option<PartResume>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub not_before_ms: i64,
    #[serde(default)]
    pub error: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartResume {
    pub part: u32,
    pub file_id: i64,
    /// Leading 512 KiB blocks that Telegram has confirmed.
    pub blocks: u32,
}

/// Index rows changed since the last write.
#[derive(Default)]
pub struct IndexDelta {
    pub upserts: Vec<(String, String)>,
    pub deletes: Vec<String>,
    pub meta: Option<String>,
    pub rev: u64,
}

pub enum JobOp<'a> {
    None,
    Put(&'a UploadJob),
    Delete(&'a str),
}

#[derive(Clone)]
pub struct DriveDb {
    conn: Arc<Mutex<Connection>>,
    /// The file was damaged and replaced by yesterday's copy.
    rescued: bool,
}

fn sql(e: rusqlite::Error) -> TdError {
    TdError::Storage(format!("Local database error: {e}"))
}

/// False only when SQLite says the content is damaged. Other problems are errors.
fn is_intact(path: &Path) -> TdResult<bool> {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    let check = || -> rusqlite::Result<String> {
        let c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
    };
    match check() {
        Ok(answer) => Ok(answer == "ok"),
        Err(e) if matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase)) => Ok(false),
        Err(e) => Err(sql(e)),
    }
}

impl DriveDb {
    pub fn open(path: &Path) -> TdResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if is_intact(path)? {
            return Self::init(Connection::open(path).map_err(sql)?);
        }
        tracing::error!("The database {} is damaged", path.display());
        let copy = path.with_extension("bak");
        if !copy.exists() || !is_intact(&copy)? {
            return Err(TdError::Storage(
                "The list of files on this PC is damaged. Remove this drive here and use “Restore a drive”. \
                 The files are still on Telegram."
                    .into(),
            ));
        }
        // Kept for the case that something can still be read from it.
        std::fs::rename(path, path.with_extension("damaged"))?;
        for side in ["db-wal", "db-shm"] {
            let _ = std::fs::remove_file(path.with_extension(side));
        }
        std::fs::copy(&copy, path)?;
        let mut db = Self::init(Connection::open(path).map_err(sql)?)?;
        db.rescued = true;
        Ok(db)
    }

    pub fn was_rescued(&self) -> bool {
        self.rescued
    }

    /// Writes a checked copy next to the database. Uses its own connection, so nobody has to wait.
    pub fn copy_file(path: &Path) -> TdResult<()> {
        let new = path.with_extension("bak.new");
        let _ = std::fs::remove_file(&new);
        let from = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(sql)?;
        from.execute("VACUUM INTO ?1", params![new.to_string_lossy()])
            .map_err(sql)?;
        if !is_intact(&new)? {
            return Err(TdError::Storage("The copy of the database is not usable".into()));
        }
        std::fs::File::options().write(true).open(&new)?.sync_all()?;
        Ok(std::fs::rename(&new, path.with_extension("bak"))?)
    }

    pub fn in_memory() -> TdResult<Self> {
        Self::init(Connection::open_in_memory().map_err(sql)?)
    }

    fn init(conn: Connection) -> TdResult<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(sql)?;
        // FULL keeps an accepted upload durable across a power cut, not only an app crash.
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE IF NOT EXISTS nodes (key TEXT PRIMARY KEY, json TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, json TEXT NOT NULL, created_ms INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS chunks (
                 sha256 TEXT NOT NULL, chat TEXT NOT NULL, encrypted INTEGER NOT NULL,
                 tag TEXT NOT NULL, json TEXT NOT NULL,
                 PRIMARY KEY (sha256, chat, encrypted)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS chunks_by_tag ON chunks (tag);
             CREATE TABLE IF NOT EXISTS garbage (
                 tag TEXT PRIMARY KEY, json TEXT NOT NULL, due_ms INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .map_err(sql)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            rescued: false,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // Every write is a single statement or a transaction, so a panicking thread cannot leave
        // the connection in a half-applied state.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ── Index ────────────────────────────────────────────────────────────────

    pub fn load_nodes(&self) -> TdResult<Vec<String>> {
        let g = self.lock();
        let mut st = g.prepare("SELECT json FROM nodes").map_err(sql)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    pub fn apply(&self, delta: &IndexDelta, job: JobOp<'_>) -> TdResult<()> {
        let mut g = self.lock();
        let tx = g.transaction().map_err(sql)?;
        {
            let mut up = tx
                .prepare_cached("INSERT OR REPLACE INTO nodes (key, json) VALUES (?1, ?2)")
                .map_err(sql)?;
            for (k, json) in &delta.upserts {
                up.execute(params![k, json]).map_err(sql)?;
            }
            let mut del = tx.prepare_cached("DELETE FROM nodes WHERE key = ?1").map_err(sql)?;
            for k in &delta.deletes {
                del.execute(params![k]).map_err(sql)?;
            }
        }
        if let Some(meta) = &delta.meta {
            put_kv(&tx, "meta", meta)?;
        }
        put_kv(&tx, "rev", &delta.rev.to_string())?;
        match job {
            JobOp::None => {}
            JobOp::Put(j) => put_job(&tx, j)?,
            JobOp::Delete(id) => {
                tx.execute("DELETE FROM jobs WHERE id = ?1", params![id]).map_err(sql)?;
            }
        }
        tx.commit().map_err(sql)
    }

    // ── Small settings ───────────────────────────────────────────────────────

    pub fn get(&self, key: &str) -> Option<String> {
        self.lock()
            .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set(&self, key: &str, value: &str) -> TdResult<()> {
        self.lock()
            .execute(
                "INSERT OR REPLACE INTO kv (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn get_json<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.get(key).and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn set_json<T: Serialize>(&self, key: &str, value: &T) -> TdResult<()> {
        self.set(key, &serde_json::to_string(value)?)
    }

    // ── Upload jobs ──────────────────────────────────────────────────────────

    pub fn save_job(&self, job: &UploadJob) -> TdResult<()> {
        // Updates only: a job cancelled while its worker was finishing a block must stay deleted.
        self.lock()
            .execute(
                "UPDATE jobs SET json = ?2 WHERE id = ?1",
                params![job.id, serde_json::to_string(job)?],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn insert_job(&self, job: &UploadJob) -> TdResult<()> {
        put_job(&self.lock(), job)
    }

    pub fn delete_job(&self, id: &str) -> TdResult<()> {
        self.lock()
            .execute("DELETE FROM jobs WHERE id = ?1", params![id])
            .map_err(sql)?;
        Ok(())
    }

    pub fn jobs(&self) -> TdResult<Vec<UploadJob>> {
        let g = self.lock();
        let mut st = g
            .prepare("SELECT json FROM jobs ORDER BY created_ms, id")
            .map_err(sql)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(sql)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(serde_json::from_str(&r.map_err(sql)?)?);
        }
        Ok(out)
    }

    // ── Content reuse ────────────────────────────────────────────────────────

    /// Finds an identical part already stored in the same chat. The caller must still check that
    /// the index references it, because unreferenced messages are deleted.
    pub fn find_chunk(&self, sha256: &str, chat: &ChatRef, encrypted: bool) -> Option<FilePart> {
        self.lock()
            .query_row(
                "SELECT json FROM chunks WHERE sha256 = ?1 AND chat = ?2 AND encrypted = ?3",
                params![sha256, chat.key(), encrypted],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn remember_chunk(&self, sha256: &str, part: &FilePart) -> TdResult<()> {
        let Some(chat) = &part.chat else { return Ok(()) };
        self.lock()
            .execute(
                "INSERT OR REPLACE INTO chunks (sha256, chat, encrypted, tag, json) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    sha256,
                    chat.key(),
                    part.encrypted,
                    part.tag(),
                    serde_json::to_string(part)?
                ],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// Must run before the messages are deleted, so no new file can start using them.
    pub fn forget_chunks(&self, parts: &[FilePart]) -> TdResult<()> {
        let mut g = self.lock();
        let tx = g.transaction().map_err(sql)?;
        for p in parts {
            tx.execute("DELETE FROM chunks WHERE tag = ?1", params![p.tag()])
                .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    // ── Deferred deletion of messages no file uses any more ──────────────────

    pub fn add_garbage(&self, parts: &[FilePart], delay_ms: i64) -> TdResult<()> {
        let mut g = self.lock();
        let tx = g.transaction().map_err(sql)?;
        for p in parts.iter().filter(|p| p.owned) {
            tx.execute(
                "INSERT OR REPLACE INTO garbage (tag, json, due_ms) VALUES (?1, ?2, ?3)",
                params![p.tag(), serde_json::to_string(p)?, now_ms() + delay_ms],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    /// What was due at least `grace_ms` ago.
    pub fn due_garbage(&self, grace_ms: i64, limit: u32) -> TdResult<Vec<FilePart>> {
        self.garbage_until(now_ms() - grace_ms, limit)
    }

    pub fn all_garbage(&self) -> TdResult<Vec<FilePart>> {
        self.garbage_until(i64::MAX, u32::MAX)
    }

    fn garbage_until(&self, due_ms: i64, limit: u32) -> TdResult<Vec<FilePart>> {
        let g = self.lock();
        let mut st = g
            .prepare("SELECT json FROM garbage WHERE due_ms <= ?1 ORDER BY due_ms LIMIT ?2")
            .map_err(sql)?;
        let rows = st
            .query_map(params![due_ms, limit], |r| r.get::<_, String>(0))
            .map_err(sql)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(serde_json::from_str(&r.map_err(sql)?)?);
        }
        Ok(out)
    }

    pub fn clear_garbage(&self, parts: &[FilePart]) -> TdResult<()> {
        let mut g = self.lock();
        let tx = g.transaction().map_err(sql)?;
        for p in parts {
            tx.execute("DELETE FROM garbage WHERE tag = ?1", params![p.tag()])
                .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    /// Uploads left behind by builds that stored them by path in `staging_jobs`.
    pub fn take_legacy_jobs(&self) -> Vec<(String, String, u64, u64)> {
        let g = self.lock();
        let read = || -> rusqlite::Result<Vec<(String, String, u64, u64)>> {
            let mut st = g.prepare(
                "SELECT virtual_path, staging_path, total_bytes, part_size FROM staging_jobs ORDER BY updated_at_ms",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, i64>(2)?.max(0) as u64,
                    r.get::<_, i64>(3)?.max(1) as u64,
                ))
            })?;
            rows.collect()
        };
        read().unwrap_or_default()
    }

    pub fn drop_legacy_tables(&self) {
        let _ = self.lock().execute_batch(
            "DROP TABLE IF EXISTS staging_jobs; DROP TABLE IF EXISTS chunk_dedup;
             DELETE FROM kv WHERE key = 'index_snapshot';",
        );
    }
}

fn put_kv(tx: &Transaction<'_>, key: &str, value: &str) -> TdResult<()> {
    tx.execute(
        "INSERT OR REPLACE INTO kv (key, value) VALUES (?1, ?2)",
        params![key, value],
    )
    .map_err(sql)?;
    Ok(())
}

fn put_job(c: &Connection, job: &UploadJob) -> TdResult<()> {
    c.execute(
        "INSERT OR REPLACE INTO jobs (id, json, created_ms) VALUES (?1, ?2, ?3)",
        params![job.id, serde_json::to_string(job)?, job.created_ms],
    )
    .map_err(sql)?;
    Ok(())
}
