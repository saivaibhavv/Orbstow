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

/// The version that was last installed without asking. A broken installer must not run at every start.
const TRIED: &str = "update-tried";

/// Installs a new version before the drives are connected, so no open file can get lost.
pub async fn install_at_start(app: &AppHandle) {
    let engine = app.state::<AppState>().engine.clone();
    let config = engine.config();
    if !is_enabled(app) || !is_installed() || !config.check_updates || !config.install_updates {
        return;
    }
    // Without a connection the drives must not wait for this.
    let found = tokio::time::timeout(Duration::from_secs(6), check(app)).await;
    let Ok(Ok(Some(new))) = found else { return };
    let note = engine.data_dir().join(TRIED);
    if std::fs::read_to_string(&note).is_ok_and(|v| v == new.version) {
        return; // the window offers it instead
    }
    if std::fs::write(&note, &new.version).is_ok() {
        tracing::info!("Installing version {}", new.version);
        if let Err(e) = install(app).await {
            tracing::warn!("{e}");
        }
    }
}

/// Looks shortly after the start and then four times a day. Only tells: drives are in use now.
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
