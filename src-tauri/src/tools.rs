//! Installs the two programs that connect a drive letter. The installer brings both along; without
//! them, for example after building from source, Windows' own package manager gets them.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use td_core::mount::MountTools;
use tokio::process::Command;

fn quiet(program: &str) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // no console window
    c
}

async fn winget(id: &str) -> Result<(), String> {
    let mut c = quiet("winget");
    c.args(["install", "--id", id, "--exact", "--source", "winget"])
        .args(["--silent", "--disable-interactivity"])
        .args(["--accept-source-agreements", "--accept-package-agreements"]);
    let out = c.output().await.map_err(|_| {
        "Windows' package manager (winget) is missing. Install “App Installer” from the Microsoft Store."
    })?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let last = text
        .lines()
        .map(str::trim)
        .rfind(|l| l.len() > 3)
        .unwrap_or("no details");
    tracing::warn!("winget install {id} ended with {}: {text}", out.status);
    Err(last.to_string())
}

/// The WinFsp installer that came with this app.
fn bundled_winfsp() -> Option<PathBuf> {
    let p = std::env::current_exe()
        .ok()?
        .with_file_name("vendor")
        .join("winfsp.msi");
    p.is_file().then_some(p)
}

async fn msi(file: &Path) -> Result<(), String> {
    // "/passive" shows progress and lets Windows ask for permission.
    let out = quiet("msiexec")
        .arg("/i")
        .arg(file)
        .args(["/passive", "/norestart"])
        .status()
        .await
        .map_err(|e| e.to_string())?;
    match out.code() {
        Some(0 | 3010 | 1641) => Ok(()),
        Some(1602 | 1223 | 1625) => Err("Windows needs your permission to install it.".into()),
        Some(1618) => Err("Another installation is running. Try again when it is done.".into()),
        code => Err(format!("Windows Installer reported {}.", code.unwrap_or(-1))),
    }
}

pub async fn install(have: MountTools, refresh: impl Fn() -> MountTools) -> Result<MountTools, String> {
    let mut problems = Vec::new();
    if !have.rclone_available {
        problems.extend(winget("Rclone.Rclone").await.err().map(|e| format!("rclone: {e}")));
    }
    if !have.winfsp_installed {
        let done = match bundled_winfsp() {
            Some(file) => msi(&file).await,
            None => winget("WinFsp.WinFsp").await,
        };
        problems.extend(done.err().map(|e| format!("WinFsp: {e}")));
    }
    // What counts is what is there now; winget also reports "already installed" as an error.
    let now = refresh();
    if now.ready() {
        return Ok(now);
    }
    Err(format!("Not everything could be installed. {}", problems.join(" ")))
}
