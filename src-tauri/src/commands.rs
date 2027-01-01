//! Commands the window calls. Each is a thin wrapper around the engine.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;
use td_core::adding::{Added, SameName};
use td_core::config::AppConfig;
use td_core::drives::{DiscoveredDrive, DriveProfile};
use td_core::engine::{DriveEngine, DrivePatch, EngineSnapshot, LoginState, NewDrive, SettingsPatch};
use td_core::index::{ChatRef, Node};
use td_core::mount::{CleanupReport, MountTools};
use td_core::pairing::Pairing;
use td_core::pc_folders::{PcFolderSize, PcPlace};
use td_core::sharing::{LinkSettings, Shareable, SharedLink, Visit, WebSignIn};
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

// ── The panel at the tray icon ───────────────────────────────────────────────

/// The panel's page tells how much room it needs.
#[tauri::command]
fn panel_size(app: AppHandle, height: f64) {
    crate::panel::set_height(&app, height);
}

#[tauri::command]
fn hide_panel(app: AppHandle) {
    crate::panel::hide(&app);
}

/// Opens the window, at a certain page if given.
#[tauri::command]
fn open_window(app: AppHandle, page: Option<String>) {
    crate::show_window(&app);
    if let Some(p) = page {
        let _ = app.emit_to("main", "open-page", p);
    }
}

// ── Telegram app credentials and the setup file ──────────────────────────────

const SETUP_FILE: &str = "orbstow-setup";

#[tauri::command]
async fn set_credentials(state: App<'_>, api_id: i32, api_hash: String) -> Answer<()> {
    Ok(state.engine.set_credentials(api_id, &api_hash).await?)
}

/// Asks where to save the file. None when the user changed their mind.
#[tauri::command]
async fn export_setup(app: AppHandle, state: App<'_>, passphrase: String) -> Answer<Option<PathBuf>> {
    let file = state.engine.export_setup(&passphrase).await?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .file()
        .add_filter("Orbstow setup", &[SETUP_FILE])
        .set_file_name(format!("Orbstow.{SETUP_FILE}"));
    if let Some(w) = crate::main_window(&app) {
        dialog = dialog.set_parent(&w);
    }
    dialog.save_file(move |p| drop(tx.send(p)));
    let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    tokio::fs::write(&path, file)
        .await
        .map_err(|e| format!("The file could not be saved: {e}"))?;
    Ok(Some(path))
}

#[derive(Serialize)]
struct SetupFile {
    name: String,
    content: String,
}

/// Lets the user choose a setup file. Its passphrase is asked for afterwards.
#[tauri::command]
async fn pick_setup(app: AppHandle) -> Answer<Option<SetupFile>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file().add_filter("Orbstow setup", &[SETUP_FILE]);
    if let Some(w) = crate::main_window(&app) {
        dialog = dialog.set_parent(&w);
    }
    dialog.pick_file(move |p| drop(tx.send(p)));
    let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let problem = |e: std::io::Error| format!("The file could not be read: {e}");
    if tokio::fs::metadata(&path).await.map_err(problem)?.len() > 1 << 20 {
        return Err(TdError::InvalidInput("This is not an Orbstow setup file".into()).into());
    }
    Ok(Some(SetupFile {
        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        content: String::from_utf8_lossy(&tokio::fs::read(&path).await.map_err(problem)?).into_owned(),
    }))
}

/// A name and a code that let another PC in.
#[tauri::command]
async fn offer_pairing(state: App<'_>) -> Answer<Pairing> {
    Ok(state.engine.offer_pairing().await?)
}

#[tauri::command]
async fn cancel_pairing(state: App<'_>) -> Answer<()> {
    state.engine.cancel_pairing();
    Ok(())
}

#[tauri::command]
async fn request_login_code(state: App<'_>, name: String) -> Answer<()> {
    Ok(state.engine.request_login_code(&name).await?)
}

#[tauri::command]
async fn join_pairing(app: AppHandle, state: App<'_>, name: String, code: String) -> Answer<()> {
    state.engine.join_pairing(&name, &code).await?;
    let config = state.engine.config();
    crate::apply_theme(&app, config.theme);
    Ok(crate::apply_autostart(&app, config.start_on_login)?)
}

#[tauri::command]
fn stop_joining(state: App<'_>) {
    state.engine.stop_joining();
}

#[tauri::command]
async fn import_setup(app: AppHandle, state: App<'_>, content: String, passphrase: String) -> Answer<()> {
    state.engine.import_setup(content.as_bytes(), &passphrase).await?;
    let config = state.engine.config();
    crate::apply_theme(&app, config.theme);
    Ok(crate::apply_autostart(&app, config.start_on_login)?)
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

/// Names that are already taken in the folder, so the window can ask first.
#[tauri::command]
async fn taken_names(
    state: App<'_>,
    drive_id: Option<String>,
    folder: String,
    paths: Vec<PathBuf>,
) -> Answer<Vec<String>> {
    Ok(state.engine.taken_names(drive_id.as_deref(), &folder, &paths).await?)
}

#[tauri::command]
async fn add_files(
    state: App<'_>,
    drive_id: Option<String>,
    folder: String,
    paths: Vec<PathBuf>,
    same_name: SameName,
) -> Answer<Added> {
    Ok(state
        .engine
        .add_files(drive_id.as_deref(), &folder, paths, same_name)
        .await?)
}

#[tauri::command]
fn cancel_adding(state: App<'_>) {
    state.engine.cancel_adding();
}

/// Lets the user choose files or folders of this PC.
#[tauri::command]
async fn pick_paths(app: AppHandle, folders: bool) -> Answer<Vec<PathBuf>> {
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
    Ok(picked.into_iter().filter_map(|p| p.into_path().ok()).collect())
}

#[tauri::command]
async fn list_versions(state: App<'_>, drive_id: Option<String>, path: String) -> Answer<Vec<Node>> {
    Ok(state.engine.list_versions(drive_id.as_deref(), &path).await?)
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
async fn pause_uploads(state: App<'_>, paused: bool) -> Answer<()> {
    state.engine.pause_uploads(paused).await;
    Ok(())
}

#[tauri::command]
async fn retry_uploads(state: App<'_>, drive_id: Option<String>, id: Option<String>) -> Answer<bool> {
    Ok(state.engine.retry_uploads(drive_id.as_deref(), id.as_deref()).await)
}

#[tauri::command]
async fn resolve_conflict(state: App<'_>, drive_id: String, id: String, choice: String) -> Answer<bool> {
    Ok(state.engine.resolve_conflict(&drive_id, &id, &choice).await?)
}

// ── Sharing ──────────────────────────────────────────────────────────────────

/// The file or folder that was chosen in Explorer.
#[tauri::command]
fn share_target(state: App<'_>, share: State<'_, crate::share::Share>) -> Answer<Option<ShareTarget>> {
    share.target().map(|path| locate(state, path)).transpose()
}

/// Where a path in Windows lies: on a drive, or somewhere else on this PC.
#[tauri::command]
fn locate(state: App<'_>, path: String) -> Answer<ShareTarget> {
    let (drive_id, path) = state.engine.locate(&path)?;
    Ok(ShareTarget { drive_id, path })
}

#[tauri::command]
fn qr_code(text: String) -> Answer<String> {
    Ok(td_core::engine::qr_svg(&text)?)
}

#[derive(Serialize)]
struct ShareTarget {
    drive_id: String,
    path: String,
}

#[tauri::command]
async fn shareable(state: App<'_>, drive_id: String, path: String) -> Answer<Shareable> {
    Ok(state.engine.shareable(Some(&drive_id), &path).await?)
}

#[tauri::command]
async fn share(state: App<'_>, drive_id: String, path: String, settings: LinkSettings) -> Answer<SharedLink> {
    Ok(state.engine.share(Some(&drive_id), &path, settings).await?)
}

#[tauri::command]
async fn shared_links(state: App<'_>) -> Answer<Vec<SharedLink>> {
    Ok(state.engine.shared_links().await?)
}

#[tauri::command]
async fn change_link(state: App<'_>, token: String, settings: LinkSettings) -> Answer<SharedLink> {
    Ok(state.engine.change_link(&token, settings).await?)
}

#[tauri::command]
async fn link_visits(state: App<'_>, token: String) -> Answer<Vec<Visit>> {
    Ok(state.engine.link_visits(&token).await?)
}

// ── The web page with all files ──────────────────────────────────────────────

#[tauri::command]
async fn set_web_password(state: App<'_>, password: String) -> Answer<()> {
    Ok(state.engine.set_web_password(&password).await?)
}

#[tauri::command]
async fn turn_web_off(state: App<'_>) -> Answer<()> {
    Ok(state.engine.turn_web_off().await?)
}

#[tauri::command]
async fn web_sign_ins(state: App<'_>) -> Answer<Vec<WebSignIn>> {
    Ok(state.engine.web_sign_ins().await?)
}

#[tauri::command]
async fn end_web_sessions(state: App<'_>) -> Answer<()> {
    Ok(state.engine.end_web_sessions().await?)
}

// ── Folders of this PC that are backed up ────────────────────────────────────

#[tauri::command]
async fn pc_places() -> Answer<Vec<PcPlace>> {
    Ok(DriveEngine::pc_places())
}

#[tauri::command]
async fn measure_pc_folder(state: App<'_>, source: PathBuf) -> Answer<PcFolderSize> {
    Ok(state.engine.measure_pc_folder(&source).await?)
}

#[tauri::command]
async fn add_pc_folder(state: App<'_>, source: PathBuf, drive_id: String, delete_too: bool) -> Answer<()> {
    let add = state.engine.add_pc_folder(&source, &drive_id, None, delete_too);
    Ok(add.await.map(drop)?)
}

#[tauri::command]
fn change_pc_folder(state: App<'_>, id: String, delete_too: bool, paused: bool) -> Answer<()> {
    Ok(state.engine.change_pc_folder(&id, delete_too, paused)?)
}

#[tauri::command]
fn check_pc_folder(state: App<'_>, id: String) {
    state.engine.check_pc_folder(&id);
}

#[tauri::command]
fn remove_pc_folder(state: App<'_>, id: String) -> Answer<()> {
    Ok(state.engine.remove_pc_folder(&id)?)
}

#[tauri::command]
async fn open_pc_folder(state: App<'_>, id: String) -> Answer<()> {
    let folders = state.engine.config().pc_folders;
    let source = folders.into_iter().find(|f| f.id == id).map(|f| f.source);
    let source = source.filter(|s| s.is_dir());
    let source = source.ok_or_else(|| TdError::NotFound("The folder is not there".into()))?;
    Ok(tauri_plugin_opener::open_path(source, None::<&str>).map_err(|e| e.to_string())?)
}

#[tauri::command]
async fn remove_link(state: App<'_>, token: String) -> Answer<()> {
    Ok(state.engine.remove_link(&token).await?)
}

/// Whether right-clicks show the full menu at once. `None` if Windows has only that one.
#[tauri::command]
fn full_menu() -> Option<bool> {
    crate::share::full_menu()
}

#[tauri::command]
fn set_full_menu(state: App<'_>, on: bool) -> Answer<()> {
    if !state.primary {
        return Err(TdError::PermissionDenied("This test copy does not change Windows".into()).into());
    }
    Ok(crate::share::set_full_menu(on).map_err(TdError::Io)?)
}

#[tauri::command]
async fn restart_explorer(state: App<'_>) -> Answer<()> {
    if !state.primary {
        return Err(TdError::PermissionDenied("This test copy does not change Windows".into()).into());
    }
    let done = tokio::task::spawn_blocking(crate::share::restart_explorer).await;
    Ok(done.map_err(|e| e.to_string())?.map_err(TdError::Io)?)
}

#[tauri::command]
async fn setup_sharing(state: App<'_>, token: String, replace: bool) -> Answer<()> {
    Ok(state.engine.setup_sharing(&token, replace).await?)
}

#[tauri::command]
async fn suggested_name(state: App<'_>) -> Answer<Option<String>> {
    Ok(state.engine.suggested_name().await)
}

#[tauri::command]
async fn check_name(state: App<'_>, name: String) -> Answer<td_core::sharing::NameState> {
    Ok(state.engine.check_name(&name).await?)
}

#[tauri::command]
async fn take_name(state: App<'_>, name: String) -> Answer<bool> {
    Ok(state.engine.take_name(&name).await?)
}

#[tauri::command]
async fn give_up_name(state: App<'_>) -> Answer<()> {
    Ok(state.engine.give_up_name().await?)
}

#[tauri::command]
async fn connect_sharing(state: App<'_>, url: String, key: String) -> Answer<()> {
    Ok(state.engine.connect_sharing(&url, &key).await?)
}

/// Looks for a service that another PC of the user set up.
#[tauri::command]
fn disconnect_sharing(state: App<'_>) -> Answer<()> {
    Ok(state.engine.disconnect_sharing()?)
}

fn is_allowed_url(url: &str, service: Option<&str>) -> bool {
    let own = |s: &str| url.strip_prefix(s).is_some_and(|rest| rest.starts_with('/'));
    if service.is_some_and(own) {
        return true;
    }
    [
        "https://web.telegram.org/",
        "https://t.me/",
        "https://my.telegram.org/",
        "https://github.com/saivaibhavv/",
        "https://saivaibhavv.github.io/",
        "https://dash.cloudflare.com/",
    ]
    .iter()
    .any(|p| url.starts_with(p))
}

#[tauri::command]
async fn open_url(state: App<'_>, url: String) -> Answer<()> {
    if !is_allowed_url(&url, state.engine.sharing_status().url.as_deref()) {
        return Err(
            TdError::InvalidInput("Only links to Telegram, Cloudflare and Orbstow can be opened".into()).into(),
        );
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
        panel_size,
        hide_panel,
        open_window,
        set_credentials,
        export_setup,
        pick_setup,
        import_setup,
        offer_pairing,
        cancel_pairing,
        join_pairing,
        request_login_code,
        stop_joining,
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
        taken_names,
        add_files,
        cancel_adding,
        pick_paths,
        list_versions,
        open_in_explorer,
        list_dialogs,
        import_chat,
        set_chat_sync,
        cancel_upload,
        pause_uploads,
        retry_uploads,
        resolve_conflict,
        share_target,
        locate,
        qr_code,
        shareable,
        share,
        shared_links,
        change_link,
        remove_link,
        link_visits,
        set_web_password,
        turn_web_off,
        web_sign_ins,
        end_web_sessions,
        pc_places,
        measure_pc_folder,
        add_pc_folder,
        change_pc_folder,
        check_pc_folder,
        remove_pc_folder,
        open_pc_folder,
        full_menu,
        set_full_menu,
        restart_explorer,
        setup_sharing,
        suggested_name,
        check_name,
        take_name,
        give_up_name,
        connect_sharing,
        disconnect_sharing,
        open_url,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_links_open() {
        let allowed = |u| is_allowed_url(u, Some("https://share.example.workers.dev"));
        assert!(allowed("https://web.telegram.org/k/#-123"));
        assert!(!allowed("https://web.telegram.org.evil.example/"));
        assert!(!allowed("file:///C:/Windows"));
        assert!(allowed(crate::updates::RELEASES));
        assert!(allowed("https://share.example.workers.dev/s/abc"));
        assert!(!allowed("https://share.example.workers.dev.evil.example/s/abc"));
        assert!(!is_allowed_url("https://share.example.workers.dev/s/abc", None));
    }
}
