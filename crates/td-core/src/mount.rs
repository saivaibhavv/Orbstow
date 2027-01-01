//! Turns a drive's local WebDAV server into a Windows drive letter.
//!
//! The normal way is `rclone mount` on WinFsp. Windows' own WebDAV client works without extra
//! software, but only for files up to about 50 MB (4 GB after a registry change).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

use crate::config::MountEngineMode;
use crate::error::{TdError, TdResult};
use crate::util::now_ms;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Constant, because rclone names its cache folder after it. Files not yet handed over survive a
/// restart only when the name stays the same.
pub const REMOTE: &str = "tddrive";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountTools {
    pub winfsp_installed: bool,
    pub rclone_available: bool,
    #[serde(skip)]
    rclone: Option<PathBuf>,
}

impl MountTools {
    pub fn detect() -> Self {
        let rclone = find_rclone();
        let winfsp = [r"C:\Program Files (x86)\WinFsp", r"C:\Program Files\WinFsp"]
            .iter()
            .any(|p| Path::new(p).join(r"bin\winfsp-x64.dll").exists());
        Self {
            winfsp_installed: winfsp,
            rclone_available: rclone.is_some(),
            rclone,
        }
    }

    pub fn ready(&self) -> bool {
        self.winfsp_installed && self.rclone_available
    }
}

fn find_rclone() -> Option<PathBuf> {
    let name = if cfg!(windows) { "rclone.exe" } else { "rclone" };
    let beside_app = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let mut dirs: Vec<PathBuf> = beside_app.into_iter().flat_map(|d| [d.join("vendor"), d]).collect();
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    // A fresh winget install is not on this process's PATH yet.
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\WinGet\Links"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

fn drive_mask() -> u32 {
    #[cfg(windows)]
    // SAFETY: takes no arguments and only returns a bit mask.
    unsafe {
        windows_sys::Win32::Storage::FileSystem::GetLogicalDrives()
    }
    #[cfg(not(windows))]
    {
        0b111
    }
}

fn letter_bit(letter: &str) -> Option<u32> {
    let c = letter.chars().next()?.to_ascii_uppercase();
    c.is_ascii_uppercase().then(|| 1 << (c as u32 - 'A' as u32))
}

/// Letters Windows uses right now.
pub fn used_letters() -> Vec<String> {
    let mask = drive_mask();
    ('A'..='Z')
        .filter(|c| mask & (1 << (*c as u32 - 'A' as u32)) != 0)
        .map(String::from)
        .collect()
}

pub fn letter_in_use(letter: &str) -> bool {
    letter_bit(letter).is_some_and(|b| drive_mask() & b != 0)
}

/// A stick or another program can take the letter while rclone is still starting.
#[cfg(windows)]
fn is_rclone_drive(letter: &str) -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    if !letter_in_use(letter) {
        return false;
    }
    let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
    let mut name = [0u16; 64];
    // SAFETY: both buffers outlive the call, and `root` ends with a zero.
    let ok = unsafe {
        let len = name.len() as u32;
        GetVolumeInformationW(
            root.as_ptr(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            name.as_mut_ptr(),
            len,
        )
    };
    ok != 0 && String::from_utf16_lossy(&name).contains("rclone")
}

#[cfg(not(windows))]
fn is_rclone_drive(letter: &str) -> bool {
    letter_in_use(letter)
}

/// `h`, `H:` and `H:\` all mean `H`. A to C are reserved by Windows.
pub fn normalize_letter(raw: &str) -> TdResult<String> {
    let t = raw.trim().trim_end_matches(['\\', '/', ':']);
    match t.chars().collect::<Vec<_>>()[..] {
        [c] if ('D'..='Z').contains(&c.to_ascii_uppercase()) => Ok(c.to_ascii_uppercase().to_string()),
        _ => Err(TdError::InvalidInput("Choose a drive letter from D to Z".into())),
    }
}

pub struct MountRequest<'a> {
    pub letter: &'a str,
    pub label: &'a str,
    pub mode: MountEngineMode,
    /// Local WebDAV address and token.
    pub url: String,
    pub token: String,
    pub url_with_token: String,
    pub cache_dir: PathBuf,
    /// Gigabytes of opened files to keep on disk; `None` keeps nothing after closing a file.
    pub cache_gb: Option<u32>,
}

#[derive(Debug)]
enum Kind {
    Rclone {
        child: Box<Child>,
        control: Control,
        cache_dir: PathBuf,
        #[allow(dead_code)] // closing the handle ends rclone together with this process
        job: Option<Job>,
    },
    Native,
}

#[derive(Debug)]
pub struct Mount {
    pub letter: String,
    pub since_ms: i64,
    kind: Kind,
}

impl Mount {
    pub async fn start(req: MountRequest<'_>, tools: &MountTools) -> TdResult<Self> {
        let letter = normalize_letter(req.letter)?;
        if letter_in_use(&letter) {
            reclaim_letter(&letter, &req.cache_dir).await;
            if letter_in_use(&letter) {
                return Err(TdError::Mount(format!(
                    "{letter}: is already used by Windows. Choose another letter in the drive's settings."
                )));
            }
        }
        let kind = match (&tools.rclone, req.mode) {
            (Some(exe), MountEngineMode::Auto | MountEngineMode::RcloneWinfsp) if tools.winfsp_installed => {
                Self::start_rclone(&letter, &req, exe).await?
            }
            (_, MountEngineMode::RcloneWinfsp) => {
                return Err(TdError::Mount(
                    "WinFsp and rclone are not installed yet. Install them in Settings.".into(),
                ))
            }
            _ => {
                Self::start_native(&letter, &req).await?;
                Kind::Native
            }
        };
        Ok(Self {
            letter,
            since_ms: now_ms(),
            kind,
        })
    }

    pub fn mode(&self) -> &'static str {
        match self.kind {
            Kind::Rclone { .. } => "WinFsp",
            Kind::Native => "Windows WebDAV (50 MB per file)",
        }
    }

    async fn start_rclone(letter: &str, req: &MountRequest<'_>, exe: &Path) -> TdResult<Kind> {
        let tmp = req.cache_dir.join("tmp");
        std::fs::create_dir_all(&tmp)?;
        // A file rather than the environment: rclone adds a hash of environment settings to the name of
        // its cache folder. Address and token are new at every start, so files that were not handed over
        // yet would never be found again. The token is useless once this process ends.
        // The dialect "owncloud" can set modification times.
        let conf = req.cache_dir.join("rclone.conf");
        std::fs::write(
            &conf,
            format!(
                "[{REMOTE}]\ntype = webdav\nurl = {}\nvendor = owncloud\nbearer_token = {}\n",
                req.url, req.token
            ),
        )?;
        let log = req.cache_dir.join(format!("rclone-{letter}.log"));
        let control = Control::new()?;
        let label: String = req
            .label
            .chars()
            .filter(|c| !c.is_control() && !r#":\/*?"<>|"#.contains(*c))
            .collect();
        let label = if label.trim().is_empty() {
            "Orbstow"
        } else {
            label.trim()
        };

        if unsaved_files(&req.cache_dir) > 0 {
            if let Err(e) = Self::send_rest(req, exe, &conf, &log).await {
                tracing::warn!("Unsaved files were not handed over before connecting: {e}");
            }
        }
        let mut cmd = Self::rclone(req, exe, &conf, &log, &control)?;
        cmd.arg("mount").arg(format!("{REMOTE}:")).arg(format!("{letter}:"));
        cmd.arg(format!("--volname={label}"));
        // Otherwise Windows takes "a.txt" and "A.txt" for two files, and refuses to change the case of a folder's name.
        cmd.arg("--mount-case-insensitive=true");
        // Windows checks a program for viruses before it returns from starting it.
        let mut child = tokio::task::spawn_blocking(move || cmd.spawn())
            .await
            .map_err(|e| TdError::Mount(format!("rclone could not be started: {e}")))?
            .map_err(|e| TdError::Mount(format!("rclone could not be started: {e}")))?;
        #[cfg(windows)]
        let job = kill_with_this_process(&child);
        #[cfg(not(windows))]
        let job = None;

        let mut patience = Patience::new();
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(TdError::Mount(format!("rclone stopped ({status}). {}", log_tail(&log))));
            }
            if is_rclone_drive(letter) && tokio::fs::metadata(format!("{letter}:\\")).await.is_ok() {
                return Ok(Kind::Rclone {
                    child: Box::new(child),
                    control,
                    cache_dir: req.cache_dir.clone(),
                    job,
                });
            }
            if patience.is_over(|| control.is_listening()).await {
                let _ = child.kill().await;
                return Err(TdError::Mount(format!(
                    "{letter}: did not become ready. {}",
                    log_tail(&log)
                )));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// What is common to all uses of rclone. Other options would give its cache another meaning.
    fn rclone(req: &MountRequest<'_>, exe: &Path, conf: &Path, log: &Path, control: &Control) -> TdResult<Command> {
        let mut cmd = Command::new(exe);
        cmd.arg(format!("--config={}", conf.display()));
        cmd.arg(format!("--cache-dir={}", req.cache_dir.display()));
        cmd.arg(format!("--temp-dir={}", req.cache_dir.join("tmp").display()));
        cmd.args([
            // Everything is on this PC, so listings can be refreshed often.
            "--dir-cache-time=10s",
            "--poll-interval=0",
            "--no-checksum",
            // Short, because the drive engine has its own durable queue.
            "--vfs-write-back=1s",
            "--vfs-cache-poll-interval=30s",
            "--vfs-cache-min-free-space=2G",
            "--vfs-read-chunk-size=64M",
            "--vfs-read-chunk-size-limit=512M",
            "--buffer-size=4M",
            "--transfers=8",
            // Reads can pause for a long time while Telegram asks to wait.
            "--timeout=30m",
            "--contimeout=10s",
            "--low-level-retries=20",
            "--log-level=NOTICE",
            "--stats=0",
            "--rc",
        ]);
        cmd.arg(format!("--rc-addr=127.0.0.1:{}", control.port));
        match req.cache_gb {
            Some(gb) => {
                cmd.args([
                    "--vfs-cache-mode=full",
                    "--vfs-cache-max-age=720h",
                    "--vfs-read-ahead=8M",
                ]);
                cmd.arg(format!("--vfs-cache-max-size={}G", gb.max(1)));
            }
            // Windows programs open files for reading and writing at once, which needs this mode.
            None => {
                cmd.args(["--vfs-cache-mode=writes", "--vfs-cache-max-age=5m"]);
            }
        }
        // Not as arguments: command lines are visible to other programs.
        cmd.env("RCLONE_RC_USER", "td").env("RCLONE_RC_PASS", &control.password);
        let err = std::fs::File::create(log)?;
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(err);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        // Whoever stops waiting for this function also ends rclone.
        cmd.kill_on_drop(true);
        Ok(cmd)
    }

    /// Hands over the files that were not saved when the app ended. A mounted rclone does that as well, but until it
    /// reads a folder again, such a file looks empty there, and a program that adds something to it loses the rest
    /// (rclone issue 9876). So it happens before there is a drive letter.
    async fn send_rest(req: &MountRequest<'_>, exe: &Path, conf: &Path, log: &Path) -> TdResult<()> {
        const STUCK: Duration = Duration::from_secs(20);
        /// The engine may have all of a large file and still be at work on it.
        const SILENT: Duration = Duration::from_secs(120);
        let control = Control::new()?;
        let mut cmd = Self::rclone(req, exe, conf, log, &control)?;
        // Something has to open the files. Nobody knows the password of this server.
        cmd.args(["serve", "webdav", "--addr=127.0.0.1:0"])
            .arg(format!("{REMOTE}:"));
        cmd.env("RCLONE_USER", "td").env("RCLONE_PASS", &control.password);
        let failed = |e: String| TdError::Mount(format!("rclone could not be started: {e}"));
        let mut child = tokio::task::spawn_blocking(move || cmd.spawn())
            .await
            .map_err(|e| failed(e.to_string()))?
            .map_err(|e| failed(e.to_string()))?;
        #[cfg(windows)]
        let _job = kill_with_this_process(&child);

        let mut patience = Patience::new();
        let (mut quiet_since, mut before) = (Instant::now(), (0, 0));
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(TdError::Mount(format!("rclone stopped ({status}). {}", log_tail(log))));
            }
            if let Ok(v) = control.call("vfs/stats").await {
                let n = |k: &str| v["diskCache"][k].as_u64().unwrap_or(0);
                if n("uploadsInProgress") + n("uploadsQueued") == 0 {
                    break;
                }
                let stats = control.call("core/stats").await.unwrap_or_default();
                let now = (
                    stats["bytes"].as_u64().unwrap_or(0),
                    n("uploadsInProgress") + n("uploadsQueued"),
                );
                if now != before {
                    (quiet_since, before) = (Instant::now(), now);
                }
                // What cannot be sent now is tried again by the mounted rclone.
                let patience = if n("uploadsInProgress") > 0 { SILENT } else { STUCK };
                if quiet_since.elapsed() > patience {
                    tracing::warn!("Some unsaved files could not be handed over yet");
                    break;
                }
            } else if patience.is_over(|| control.is_listening()).await {
                return Err(TdError::Mount(format!("rclone did not answer. {}", log_tail(log))));
            } else {
                quiet_since = Instant::now();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let asked = control.call("core/quit").await.is_ok();
        let wait = Duration::from_secs(if asked { 8 } else { 0 });
        if tokio::time::timeout(wait, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        Ok(())
    }

    async fn start_native(letter: &str, req: &MountRequest<'_>) -> TdResult<()> {
        let rest = req.url_with_token.trim_start_matches("http://");
        let (host, token) = rest.split_once('/').unwrap_or((rest, ""));
        let unc = format!(r"\\{}\{token}", host.replace(':', "@"));
        let out = quiet("net")
            .args(["use", &format!("{letter}:"), &unc, "/persistent:no"])
            .kill_on_drop(true)
            .output()
            .await?;
        if out.status.success() {
            return Ok(());
        }
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        Err(TdError::Mount(format!(
            "Windows could not connect the drive. {why} Install WinFsp and rclone in Settings, or start the \
             Windows service “WebClient”."
        )))
    }

    /// False when rclone ended on its own.
    pub fn is_alive(&mut self) -> bool {
        match &mut self.kind {
            Kind::Rclone { child, .. } => matches!(child.try_wait(), Ok(None)),
            Kind::Native => letter_in_use(&self.letter),
        }
    }

    /// Waits until rclone has handed everything written in Explorer to the drive engine. Whatever is
    /// left after the time limit stays in rclone's cache folder and is picked up on the next mount.
    async fn save_everything(&mut self) {
        const LIMIT: Duration = Duration::from_secs(60);
        /// For files that a program still holds open: they are changed but not queued.
        const LIMIT_OPEN: Duration = Duration::from_secs(10);
        let started = Instant::now();
        let mut idle_since = None;
        while self.is_alive() && started.elapsed() < LIMIT {
            let Kind::Rclone { control, cache_dir, .. } = &self.kind else {
                return;
            };
            // No answer means "not known", never "nothing left".
            let queued = control.call("vfs/stats").await.ok().and_then(|v| {
                let n = |k: &str| v["diskCache"][k].as_u64();
                Some(n("uploadsInProgress")? + n("uploadsQueued")?)
            });
            if queued == Some(0) {
                // A file closed a moment ago is not in the queue yet, but already marked on disk.
                let dir = cache_dir.clone();
                let left = tokio::task::spawn_blocking(move || unsaved_files(&dir)).await;
                if left.is_ok_and(|n| n == 0) || idle_since.get_or_insert_with(Instant::now).elapsed() > LIMIT_OPEN {
                    return;
                }
            } else {
                idle_since = None;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Makes Explorer see changes that did not come through the drive letter.
    pub async fn refresh(&self) {
        if let Kind::Rclone { control, .. } = &self.kind {
            let _ = control.call("vfs/forget").await;
        }
    }

    pub async fn stop(mut self) -> TdResult<()> {
        self.save_everything().await;
        let letter = self.letter.clone();
        match &mut self.kind {
            Kind::Rclone { child, control, .. } => {
                let asked = control.call("core/quit").await.is_ok();
                let wait = Duration::from_secs(if asked { 8 } else { 0 });
                if tokio::time::timeout(wait, child.wait()).await.is_err() {
                    let _ = child.kill().await;
                }
            }
            Kind::Native => {
                let _ = quiet("net")
                    .args(["use", &format!("{letter}:"), "/delete", "/y"])
                    .output()
                    .await?;
            }
        }
        // Mounting again right away fails while Windows still holds the letter.
        let started = Instant::now();
        while letter_in_use(&letter) && started.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
}

/// How long to wait for rclone. On a busy PC the virus scanner can hold a program back for minutes
/// before its first line runs, so the short limit only counts from the moment rclone answers.
struct Patience {
    started: Instant,
    answered: Option<Instant>,
    next_look: Instant,
}

impl Patience {
    const TO_START: Duration = Duration::from_secs(300);
    const TO_MOUNT: Duration = Duration::from_secs(30);

    fn new() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            answered: None,
            next_look: now,
        }
    }

    async fn is_over<F: std::future::Future<Output = bool>>(&mut self, is_running: impl FnOnce() -> F) -> bool {
        if self.answered.is_none() && Instant::now() >= self.next_look {
            self.next_look = Instant::now() + Duration::from_secs(1);
            if is_running().await {
                self.answered = Some(Instant::now());
            }
        }
        match self.answered {
            Some(t) => t.elapsed() > Self::TO_MOUNT,
            None => self.started.elapsed() > Self::TO_START,
        }
    }
}

fn quiet(program: &str) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" ")
}

/// Client for rclone's remote control, which only listens on this PC.
#[derive(Debug)]
struct Control {
    port: u16,
    password: String,
}

impl Control {
    fn new() -> TdResult<Self> {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        Ok(Self {
            port,
            password: uuid::Uuid::new_v4().simple().to_string(),
        })
    }

    async fn is_listening(&self) -> bool {
        tokio::net::TcpStream::connect(("127.0.0.1", self.port)).await.is_ok()
    }

    async fn call(&self, command: &str) -> TdResult<serde_json::Value> {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let auth = STANDARD.encode(format!("td:{}", self.password));
        let talk = async {
            let mut s = tokio::net::TcpStream::connect(("127.0.0.1", self.port)).await?;
            // HTTP/1.0 keeps the answer free of chunked encoding.
            let head = format!(
                "POST /{command} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\n\
                 Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
            );
            s.write_all(head.as_bytes()).await?;
            let mut raw = Vec::new();
            s.read_to_end(&mut raw).await?;
            Ok::<_, std::io::Error>(raw)
        };
        let raw = tokio::time::timeout(Duration::from_secs(5), talk)
            .await
            .map_err(|_| TdError::Mount("rclone does not answer".into()))??;
        let text = String::from_utf8_lossy(&raw);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        if !head.lines().next().is_some_and(|l| l.contains(" 200")) {
            return Err(TdError::Mount(format!("rclone refused {command}")));
        }
        Ok(serde_json::from_str(body).unwrap_or_default())
    }
}

/// Ends an rclone left over from a crash. Only one that uses this drive's own cache folder is ours.
async fn reclaim_letter(letter: &str, cache_dir: &Path) {
    if !cfg!(windows) {
        return;
    }
    let script = "Get-CimInstance Win32_Process -Filter \"Name='rclone.exe'\" | \
        Where-Object { $_.CommandLine -and $_.CommandLine.Contains($env:TD_CACHE) } | \
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force }";
    let done = quiet("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("TD_CACHE", format!("--cache-dir={}", cache_dir.display()))
        .output()
        .await;
    if done.is_ok() {
        let started = Instant::now();
        while letter_in_use(letter) && started.elapsed() < Duration::from_secs(3) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[derive(Debug)]
struct Job(#[allow(dead_code)] isize);

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle was created by us and is closed exactly once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _) };
    }
}

/// Attaches a child process to a Windows Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
/// so Windows automatically terminates `rclone.exe` even if Orbstow crashes or is force-killed.
#[cfg(windows)]
fn kill_with_this_process(child: &Child) -> Option<Job> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // SAFETY: plain Win32 calls on handles that are checked and closed on every path.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return None;
        }
        let proc_handle = child.raw_handle()?;
        if AssignProcessToJobObject(job, proc_handle as _) == 0 {
            CloseHandle(job);
            return None;
        }
        Some(Job(job as isize))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CleanupReport {
    pub removed_namespaces: u64,
    pub freed_bytes: u64,
    pub kept_dirty: u64,
    pub skipped_uncertain: u64,
}

/// Safely removes stale rclone VFS cache namespaces ONLY when every file has a matching
/// metadata JSON record with explicit `"Dirty": false`. Any uncertainty keeps the namespace.
pub fn cleanup_old_vfs_cache(cache_dir: &Path, keep_namespace: Option<&str>) -> CleanupReport {
    let mut report = CleanupReport::default();
    let vfs_root = cache_dir.join("vfs");
    let meta_root = cache_dir.join("vfsMeta");
    if !vfs_root.is_dir() || !meta_root.is_dir() {
        return report;
    }
    let Ok(entries) = std::fs::read_dir(&vfs_root) else {
        report.skipped_uncertain += 1;
        return report;
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if keep_namespace == Some(name.as_str()) {
            continue;
        }
        let data_dir = entry.path();
        let meta_dir = meta_root.join(&name);
        if !data_dir.is_dir() || !meta_dir.is_dir() {
            report.skipped_uncertain += 1;
            continue;
        }

        let mut data_files = Vec::new();
        if !collect_regular_files(&data_dir, &data_dir, &mut data_files) {
            report.skipped_uncertain += 1;
            continue;
        }
        let mut meta_files = Vec::new();
        if !collect_regular_files(&meta_dir, &meta_dir, &mut meta_files) {
            report.skipped_uncertain += 1;
            continue;
        }

        if data_files.len() != meta_files.len() {
            report.skipped_uncertain += 1;
            continue;
        }

        let mut dirty = false;
        let mut uncertain = false;
        for (rel, full_meta) in &meta_files {
            if !data_files.iter().any(|(drel, _)| drel == rel) {
                uncertain = true;
                break;
            }
            let Ok(raw) = std::fs::read_to_string(full_meta) else {
                uncertain = true;
                break;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                uncertain = true;
                break;
            };
            match val.get("Dirty").and_then(|v| v.as_bool()) {
                Some(true) => {
                    dirty = true;
                    break;
                }
                Some(false) => {}
                None => {
                    uncertain = true;
                    break;
                }
            }
        }
        if uncertain {
            report.skipped_uncertain += 1;
            continue;
        }
        if dirty {
            report.kept_dirty += 1;
            continue;
        }

        let bytes: u64 = data_files
            .iter()
            .filter_map(|(_, p)| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum();
        if std::fs::remove_dir_all(&data_dir).is_ok() {
            let _ = std::fs::remove_dir_all(&meta_dir);
            report.removed_namespaces += 1;
            report.freed_bytes += bytes;
        } else {
            report.skipped_uncertain += 1;
        }
    }
    report
}

/// Files in rclone's cache that were changed and not handed to the drive engine yet.
pub fn unsaved_files(cache_dir: &Path) -> usize {
    let root = cache_dir.join("vfsMeta").join(REMOTE);
    let mut files = Vec::new();
    collect_regular_files(&root, &root, &mut files);
    let is_dirty = |p: &PathBuf| match std::fs::read(p) {
        // Half-written means that rclone is changing it right now.
        Ok(raw) => serde_json::from_slice::<serde_json::Value>(&raw).map_or(true, |v| v["Dirty"] == true),
        Err(_) => false,
    };
    files.iter().filter(|(_, p)| is_dirty(p)).count()
}

fn collect_regular_files(root: &Path, cur: &Path, out: &mut Vec<(String, PathBuf)>) -> bool {
    let Ok(rd) = std::fs::read_dir(cur) else {
        return false;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else {
            return false;
        };
        if ft.is_symlink() {
            return false;
        }
        let p = e.path();
        if ft.is_dir() {
            if !collect_regular_files(root, &p, out) {
                return false;
            }
        } else if ft.is_file() {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsaved_files_are_found_in_all_folders() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(unsaved_files(d.path()), 0);
        let sub = d.path().join("vfsMeta").join(REMOTE).join("Photos");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("saved.jpg"), r#"{"Size":3,"Dirty":false}"#).unwrap();
        assert_eq!(unsaved_files(d.path()), 0);
        std::fs::write(sub.join("changed.jpg"), r#"{"Size":3,"Dirty":true}"#).unwrap();
        std::fs::write(sub.join("half.jpg"), r#"{"Size":"#).unwrap();
        assert_eq!(unsaved_files(d.path()), 2);
    }

    #[tokio::test]
    async fn a_program_that_windows_holds_back_gets_more_time() {
        let ago = |s| Instant::now().checked_sub(Duration::from_secs(s)).unwrap();
        let mut p = Patience::new();
        p.started = ago(120);
        assert!(!p.is_over(|| async { false }).await, "still being checked by Windows");
        p.next_look = Instant::now();
        assert!(!p.is_over(|| async { true }).await, "the short limit starts now");
        p.answered = Some(ago(31));
        assert!(p.is_over(|| async { true }).await);
        let mut p = Patience::new();
        p.started = ago(301);
        assert!(p.is_over(|| async { false }).await);
    }

    #[test]
    fn letters() {
        assert_eq!(normalize_letter("h:\\").unwrap(), "H");
        assert_eq!(normalize_letter(" t ").unwrap(), "T");
        for bad in ["C", "", "HH", "1", "é"] {
            assert!(normalize_letter(bad).is_err(), "{bad}");
        }
        if cfg!(windows) {
            assert!(letter_in_use("C"));
        }
    }

    #[test]
    fn cleanup_keeps_dirty_and_removes_clean_namespaces() {
        let dir = tempfile::tempdir().unwrap();
        let clean_d = dir.path().join("vfs/clean");
        let clean_m = dir.path().join("vfsMeta/clean");
        let dirty_d = dir.path().join("vfs/dirty");
        let dirty_m = dir.path().join("vfsMeta/dirty");
        std::fs::create_dir_all(&clean_d).unwrap();
        std::fs::create_dir_all(&clean_m).unwrap();
        std::fs::create_dir_all(&dirty_d).unwrap();
        std::fs::create_dir_all(&dirty_m).unwrap();

        std::fs::write(clean_d.join("a.bin"), vec![1u8; 1024]).unwrap();
        std::fs::write(clean_m.join("a.bin"), r#"{"Dirty":false}"#).unwrap();
        std::fs::write(dirty_d.join("b.bin"), vec![2u8; 512]).unwrap();
        std::fs::write(dirty_m.join("b.bin"), r#"{"Dirty":true}"#).unwrap();

        let rep = cleanup_old_vfs_cache(dir.path(), None);
        assert_eq!(rep.removed_namespaces, 1);
        assert_eq!(rep.freed_bytes, 1024);
        assert_eq!(rep.kept_dirty, 1);
        assert!(!clean_d.exists());
        assert!(dirty_d.exists());
    }
}
