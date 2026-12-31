//! Finds new versions on GitHub. The updater only accepts files signed with the project's own key.

use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::AppState;

pub const RELEASES: &str = "https://github.com/saivaibhavv/Orbstow/releases/latest";

#[derive(Default)]
pub struct Updates(Mutex<Option<Update>>);

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    /// False for the portable version, which the user replaces by hand.
    pub can_install: bool,
    pub url: &'static str,
}

impl Updates {
    pub fn found(&self) -> Option<UpdateInfo> {
        self.0.lock().unwrap().as_ref().map(|u| UpdateInfo {
            version: u.version.clone(),
            can_install: is_installed(),
            url: RELEASES,
        })
    }
}

/// The installer puts its uninstaller next to the app.
fn is_installed() -> bool {
    std::env::current_exe().is_ok_and(|p| p.with_file_name("uninstall.exe").is_file())
}

/// Test copies must not ask GitHub or replace themselves.
fn is_enabled(app: &AppHandle) -> bool {
    app.state::<AppState>().primary && !cfg!(debug_assertions)
}

pub async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    if !is_enabled(app) {
        return Ok(None);
    }
    let problem = |e: tauri_plugin_updater::Error| {
        tracing::warn!("Looking for updates failed: {e}");
        "GitHub cannot be reached right now. Try again later.".to_string()
    };
    let updater = app
        .updater_builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(problem)?;
    let found = updater.check().await.map_err(problem)?;
    let updates = app.state::<Updates>();
    *updates.0.lock().unwrap() = found;
    let info = updates.found();
    let _ = app.emit("update-state", &info);
    Ok(info)
}

/// Looks shortly after the start and then four times a day. Only tells; the user decides when.
pub async fn watch(app: AppHandle) {
    let mut wait = Duration::from_secs(20);
    loop {
        tokio::time::sleep(wait).await;
        wait = Duration::from_secs(6 * 60 * 60);
        if app.state::<AppState>().engine.config().check_updates {
            let _ = check(&app).await;
        }
    }
}

pub async fn install(app: &AppHandle) -> Result<(), String> {
    let update = app.state::<Updates>().0.lock().unwrap().clone();
    let Some(mut update) = update.filter(|_| is_installed()) else {
        return Err("Download the new version from GitHub".into());
    };
    update.timeout = Some(Duration::from_secs(30 * 60));
    let file = update.download(|_, _| {}, || {}).await.map_err(|e| {
        tracing::warn!("Downloading the update failed: {e}");
        "The update could not be downloaded. Try again later.".to_string()
    })?;
    // From here on files are in use by the installer, so the drives must be gone first.
    app.state::<AppState>().engine.shutdown().await;
    // Starts the installer and ends this program. It only returns when that did not work.
    if let Err(e) = update.install(file) {
        tracing::error!("Installing the update failed: {e}");
    }
    app.restart()
}
