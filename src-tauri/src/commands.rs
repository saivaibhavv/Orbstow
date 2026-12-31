//! Commands the window calls. Each is a thin wrapper around the engine.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use td_core::config::AppConfig;
use td_core::drives::{DiscoveredDrive, DriveProfile};
use td_core::engine::{DrivePatch, EngineSnapshot, LoginState, NewDrive, SettingsPatch};
use td_core::index::{ChatRef, Node};
use td_core::mount::{CleanupReport, MountTools};
use td_core::storage::DialogSummary;
use td_core::TdError;

use crate::updates::{UpdateInfo, Updates};
use crate::AppState;

#[derive(Debug, Serialize)]
pub struct CommandError {
    code: &'static str,
    message: String,
}

impl From<TdError> for CommandError {
    fn from(e: TdError) -> Self {
        tracing::info!("command failed: {e}");
        Self {
            code: e.code(),
            message: e.user_message(),
        }
    }
}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self {
            code: "failed",
            message,
        }
    }
}

type Answer<T> = Result<T, CommandError>;
type App<'a> = State<'a, AppState>;

#[tauri::command]
async fn get_snapshot(state: App<'_>) -> Answer<EngineSnapshot> {
    Ok(state.engine.snapshot().await)
}

/// Called when the page is drawn, so the window never appears empty.
#[tauri::command]
fn window_ready(app: AppHandle, state: App<'_>) {
    if !state.minimized {
        crate::show_window(&app);
    }
}

// ── Settings and tools ───────────────────────────────────────────────────────

#[tauri::command]
async fn update_settings(app: AppHandle, state: App<'_>, patch: SettingsPatch) -> Answer<AppConfig> {
    if let Some(on) = patch.start_on_login {
        crate::apply_autostart(&app, on)?;
    }
    let config = state.engine.update_settings(patch)?;
    crate::apply_theme(&app, config.theme);
    Ok(config)
}

#[tauri::command]
async fn install_mount_tools(state: App<'_>) -> Answer<MountTools> {
    let engine = state.engine.clone();
    Ok(crate::tools::install(engine.refresh_tools(), || engine.refresh_tools()).await?)
}

#[tauri::command]
async fn cleanup_cache(state: App<'_>) -> Answer<CleanupReport> {
    Ok(state.engine.cleanup_cache().await)
}

#[tauri::command]
fn update_state(updates: State<'_, Updates>) -> Option<UpdateInfo> {
    updates.found()
}

#[tauri::command]
async fn check_update(app: AppHandle) -> Answer<Option<UpdateInfo>> {
    Ok(crate::updates::check(&app).await?)
}

/// Downloads the new version, disconnects the drives, and starts again with it.
#[tauri::command]
async fn install_update(app: AppHandle) -> Answer<()> {
    Ok(crate::updates::install(&app).await?)
}

// ── Accounts ─────────────────────────────────────────────────────────────────

#[tauri::command]
async fn start_qr_login(state: App<'_>) -> Answer<LoginState> {
    Ok(state.engine.start_qr_login().await?)
}

#[tauri::command]
async fn send_login_code(state: App<'_>, phone: String) -> Answer<LoginState> {
    Ok(state.engine.send_login_code(&phone).await?)
}

#[tauri::command]
async fn verify_login_code(state: App<'_>, code: String) -> Answer<LoginState> {
    Ok(state.engine.verify_login_code(&code).await?)
}

#[tauri::command]
async fn verify_password(state: App<'_>, password: String) -> Answer<LoginState> {
    Ok(state.engine.verify_password(&password).await?)
}

#[tauri::command]
async fn cancel_login(state: App<'_>) -> Answer<()> {
    state.engine.cancel_login().await;
    Ok(())
}

#[tauri::command]
async fn sign_out(state: App<'_>, account_id: String) -> Answer<()> {
    Ok(state.engine.sign_out(&account_id).await?)
}

#[tauri::command]
async fn remove_account(state: App<'_>, account_id: String, force: bool) -> Answer<()> {
    Ok(state.engine.remove_account(&account_id, force).await?)
}

// ── Drives ───────────────────────────────────────────────────────────────────

#[tauri::command]
async fn create_drive(state: App<'_>, drive: NewDrive) -> Answer<DriveProfile> {
    Ok(state.engine.create_drive(drive).await?)
}

#[tauri::command]
async fn update_drive(state: App<'_>, drive_id: String, patch: DrivePatch) -> Answer<DriveProfile> {
    Ok(state.engine.update_drive(&drive_id, patch).await?)
}

#[tauri::command]
async fn unlock_drive(state: App<'_>, drive_id: String, passphrase: String) -> Answer<()> {
    Ok(state.engine.unlock_drive(&drive_id, &passphrase).await?)
}

#[tauri::command]
async fn remove_drive(state: App<'_>, drive_id: String, force: bool) -> Answer<()> {
    Ok(state.engine.remove_drive(&drive_id, force).await?)
}

#[tauri::command]
async fn select_drive(state: App<'_>, drive_id: String) -> Answer<()> {
    Ok(state.engine.select_drive(&drive_id)?)
}

#[tauri::command]
async fn mount_drive(state: App<'_>, drive_id: String) -> Answer<Option<String>> {
    match state.engine.mount(&drive_id).await {
        Err(TdError::Cancelled) => Ok(None), // the user stopped it, which is no error
        r => Ok(Some(r?)),
    }
}

#[tauri::command]
async fn unmount_drive(state: App<'_>, drive_id: String) -> Answer<()> {
    Ok(state.engine.unmount(&drive_id).await?)
}

#[tauri::command]
async fn discover_drives(state: App<'_>) -> Answer<Vec<DiscoveredDrive>> {
    Ok(state.engine.discover_drives().await?)
}

#[tauri::command]
async fn restore_drive(state: App<'_>, tag: String, drive: NewDrive) -> Answer<DriveProfile> {
    Ok(state.engine.restore_drive(&tag, drive).await?)
}

#[tauri::command]
async fn sync_now(state: App<'_>, drive_id: Option<String>) -> Answer<()> {
    Ok(state.engine.sync_now(drive_id.as_deref()).await?)
}

// ── Files ────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn list_folder(state: App<'_>, drive_id: Option<String>, path: String) -> Answer<Vec<Node>> {
    Ok(state.engine.list_folder(drive_id.as_deref(), &path).await?)
}

#[tauri::command]
async fn list_trash(state: App<'_>, drive_id: Option<String>) -> Answer<Vec<Node>> {
    Ok(state.engine.list_trash(drive_id.as_deref()).await?)
}

#[tauri::command]
async fn list_category(state: App<'_>, drive_id: Option<String>, category: String) -> Answer<Vec<Node>> {
    Ok(state.engine.list_category(drive_id.as_deref(), &category).await?)
}

#[tauri::command]
async fn search_files(state: App<'_>, drive_id: Option<String>, query: String) -> Answer<Vec<Node>> {
    Ok(state.engine.search(drive_id.as_deref(), &query).await?)
}

#[tauri::command]
async fn create_folder(state: App<'_>, drive_id: Option<String>, path: String) -> Answer<Node> {
    Ok(state.engine.create_folder(drive_id.as_deref(), &path).await?)
}

#[tauri::command]
async fn rename_path(state: App<'_>, drive_id: Option<String>, from: String, to: String) -> Answer<()> {
    Ok(state.engine.rename_path(drive_id.as_deref(), &from, &to).await?)
}

#[tauri::command]
async fn delete_path(state: App<'_>, drive_id: Option<String>, path: String) -> Answer<()> {
    Ok(state.engine.delete_path(drive_id.as_deref(), &path).await?)
}

#[tauri::command]
async fn restore_path(state: App<'_>, drive_id: Option<String>, path: String) -> Answer<String> {
    Ok(state.engine.restore_path(drive_id.as_deref(), &path).await?)
}

#[tauri::command]
async fn empty_trash(state: App<'_>, drive_id: Option<String>) -> Answer<u64> {
    Ok(state.engine.empty_trash(drive_id.as_deref()).await?)
}

#[tauri::command]
async fn restore_channel(state: App<'_>, drive_id: Option<String>, folder: String) -> Answer<()> {
    Ok(state.engine.restore_channel(drive_id.as_deref(), &folder).await?)
}

/// For files dropped onto the window.
#[tauri::command]
async fn add_files(state: App<'_>, drive_id: Option<String>, folder: String, paths: Vec<PathBuf>) -> Answer<u64> {
    Ok(state.engine.add_files(drive_id.as_deref(), &folder, paths).await?)
}

#[tauri::command]
async fn pick_and_add(
    app: AppHandle,
    state: App<'_>,
    drive_id: Option<String>,
    folder: String,
    folders: bool,
) -> Answer<u64> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file();
    if let Some(w) = crate::main_window(&app) {
        dialog = dialog.set_parent(&w);
    }
    let done = move |picked| drop(tx.send(picked));
    if folders {
        dialog.pick_folders(done);
    } else {
        dialog.pick_files(done);
    }
    let picked = rx.await.ok().flatten().unwrap_or_default();
    let paths: Vec<PathBuf> = picked.into_iter().filter_map(|p| p.into_path().ok()).collect();
    if paths.is_empty() {
        return Ok(0);
    }
    Ok(state.engine.add_files(drive_id.as_deref(), &folder, paths).await?)
}

/// Opens a folder of the mounted drive, or shows a file selected in its folder.
#[tauri::command]
async fn open_in_explorer(state: App<'_>, drive_id: String, path: Option<String>) -> Answer<()> {
    let path = state
        .engine
        .explorer_path(&drive_id, path.as_deref().unwrap_or("/"))
        .await?;
    let shown = tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path).map_err(|e| format!("Windows cannot open {path}: {e}"))?;
        let r = match meta.is_dir() {
            true => tauri_plugin_opener::open_path(&path, None::<&str>),
            false => tauri_plugin_opener::reveal_item_in_dir(&path),
        };
        r.map_err(|e| e.to_string())
    });
    Ok(shown.await.map_err(|e| e.to_string())??)
}

// ── Chats, uploads, links ────────────────────────────────────────────────────

#[tauri::command]
async fn list_dialogs(state: App<'_>, drive_id: Option<String>) -> Answer<Vec<DialogSummary>> {
    Ok(state.engine.list_dialogs(drive_id.as_deref()).await?)
}

#[tauri::command]
async fn import_chat(state: App<'_>, drive_id: Option<String>, chat: ChatRef, title: String) -> Answer<u64> {
    Ok(state.engine.import_chat(drive_id.as_deref(), &chat, &title).await?)
}

#[tauri::command]
async fn set_chat_sync(state: App<'_>, drive_id: Option<String>, key: String, enabled: bool) -> Answer<bool> {
    Ok(state.engine.set_chat_sync(drive_id.as_deref(), &key, enabled).await?)
}

#[tauri::command]
async fn cancel_upload(state: App<'_>, drive_id: String, id: String) -> Answer<bool> {
    Ok(state.engine.cancel_upload(&drive_id, &id).await?)
}

#[tauri::command]
async fn retry_uploads(state: App<'_>, drive_id: Option<String>, id: Option<String>) -> Answer<bool> {
    Ok(state.engine.retry_uploads(drive_id.as_deref(), id.as_deref()).await)
}

#[tauri::command]
async fn resolve_conflict(state: App<'_>, drive_id: String, id: String, choice: String) -> Answer<bool> {
    Ok(state.engine.resolve_conflict(&drive_id, &id, &choice).await?)
}

fn is_allowed_url(url: &str) -> bool {
    [
        "https://web.telegram.org/",
        "https://t.me/",
        "https://my.telegram.org/",
        "https://github.com/saivaibhavv/",
        "https://saivaibhavv.github.io/",
    ]
    .iter()
    .any(|p| url.starts_with(p))
}

#[tauri::command]
async fn open_url(url: String) -> Answer<()> {
    if !is_allowed_url(&url) {
        return Err(TdError::InvalidInput("Only links to Telegram and Orbstow can be opened".into()).into());
    }
    Ok(tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())?)
}

pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        get_snapshot,
        window_ready,
        update_settings,
        install_mount_tools,
        cleanup_cache,
        update_state,
        check_update,
        install_update,
        start_qr_login,
        send_login_code,
        verify_login_code,
        verify_password,
        cancel_login,
        sign_out,
        remove_account,
        create_drive,
        update_drive,
        unlock_drive,
        remove_drive,
        select_drive,
        mount_drive,
        unmount_drive,
        discover_drives,
        restore_drive,
        sync_now,
        list_folder,
        list_trash,
        list_category,
        search_files,
        create_folder,
        rename_path,
        delete_path,
        restore_path,
        empty_trash,
        restore_channel,
        add_files,
        pick_and_add,
        open_in_explorer,
        list_dialogs,
        import_chat,
        set_chat_sync,
        cancel_upload,
        retry_uploads,
        resolve_conflict,
        open_url,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_links_open() {
        assert!(is_allowed_url("https://web.telegram.org/k/#-123"));
        assert!(!is_allowed_url("https://web.telegram.org.evil.example/"));
        assert!(!is_allowed_url("file:///C:/Windows"));
        assert!(is_allowed_url(crate::updates::RELEASES));
    }
}
