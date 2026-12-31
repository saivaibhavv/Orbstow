use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, State, WindowEvent,
};
use td_core::{
    config::resolve_data_dir,
    engine::{AuthState, DriveEngine, EngineSnapshot},
    index::Node,
    mount::CleanupReport,
    storage::DialogSummary,
    AppConfig,
};

pub struct AppState {
    pub engine: Arc<DriveEngine>,
}

fn parse_cli_args() -> (Option<PathBuf>, bool) {
    let args: Vec<String> = std::env::args().collect();
    let mut data_dir: Option<PathBuf> = None;
    let mut sandbox = std::env::var("TELEGRAMDRIVE_SANDBOX")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--sandbox" => sandbox = true,
            "--data-dir" => {
                if let Some(val) = args.get(i + 1) {
                    data_dir = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            s if s.starts_with("--data-dir=") => {
                data_dir = Some(PathBuf::from(&s["--data-dir=".len()..]));
            }
            _ => {}
        }
        i += 1;
    }
    (data_dir, sandbox)
}

#[tauri::command]
async fn get_snapshot(state: State<'_, AppState>) -> Result<EngineSnapshot, String> {
    Ok(state.engine.snapshot().await)
}

#[tauri::command]
async fn mount_drive(state: State<'_, AppState>) -> Result<String, String> {
    state.engine.mount_drive().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn unmount_drive(state: State<'_, AppState>) -> Result<(), String> {
    state.engine.unmount_drive().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_in_explorer(state: State<'_, AppState>) -> Result<(), String> {
    let snap = state.engine.snapshot().await;
    if snap.mounter.sandbox_mode {
        return Ok(()); // Safe no-op in sandbox preview
    }
    let Some(letter) = snap.mounter.letter else {
        return Err("Drive is not mounted yet.".into());
    };
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(format!("{letter}:\\"))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn update_config(
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> Result<AppConfig, String> {
    state.engine.update_config(patch).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_folder(state: State<'_, AppState>, path: String) -> Result<Vec<Node>, String> {
    Ok(state.engine.list_folder(&path).await)
}

#[tauri::command]
async fn search_files(state: State<'_, AppState>, query: String) -> Result<Vec<Node>, String> {
    Ok(state.engine.search_files(&query).await)
}

#[tauri::command]
async fn create_folder(state: State<'_, AppState>, path: String) -> Result<Node, String> {
    state.engine.create_folder(&path).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_path(state: State<'_, AppState>, path: String) -> Result<(), String> {
    state.engine.delete_path(&path).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn restore_channel(state: State<'_, AppState>, folder_path: String) -> Result<(), String> {
    state
        .engine
        .restore_channel(&folder_path)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_dialogs(state: State<'_, AppState>) -> Result<Vec<DialogSummary>, String> {
    state.engine.list_dialogs().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn sync_dialog(state: State<'_, AppState>, chat_id: String) -> Result<u64, String> {
    state.engine.sync_dialog(&chat_id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn cancel_transfer(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    Ok(state.engine.cancel_transfer(&id).await)
}

#[tauri::command]
async fn dismiss_failure(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    Ok(state.engine.dismiss_failure(&id))
}

#[tauri::command]
async fn cleanup_cache(state: State<'_, AppState>) -> Result<CleanupReport, String> {
    Ok(state.engine.cleanup_cache())
}

#[tauri::command]
async fn start_qr_login(state: State<'_, AppState>) -> Result<AuthState, String> {
    state.engine.start_qr_login().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn send_login_code(state: State<'_, AppState>, phone: String) -> Result<AuthState, String> {
    state
        .engine
        .send_login_code(&phone)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn verify_login_code(state: State<'_, AppState>, code: String) -> Result<AuthState, String> {
    state
        .engine
        .verify_login_code(&code)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn verify_2fa_password(
    state: State<'_, AppState>,
    password: String,
) -> Result<AuthState, String> {
    state
        .engine
        .verify_2fa_password(&password)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_api_credentials(
    state: State<'_, AppState>,
    api_id: i32,
    api_hash: String,
) -> Result<AuthState, String> {
    state
        .engine
        .save_api_credentials(api_id, &api_hash)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn complete_sandbox_login(
    state: State<'_, AppState>,
    user_name: String,
) -> Result<AuthState, String> {
    state
        .engine
        .complete_sandbox_login(&user_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn sign_out(state: State<'_, AppState>) -> Result<AuthState, String> {
    state.engine.sign_out().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn trigger_sandbox_flood_wait(
    state: State<'_, AppState>,
    seconds: u64,
) -> Result<(), String> {
    state.engine.set_sandbox_flood_wait(seconds);
    Ok(())
}

#[tauri::command]
async fn install_mount_deps(state: State<'_, AppState>) -> Result<String, String> {
    #[cfg(windows)]
    {
        let rclone_ok = td_core::Mounter::new(
            state.engine.data_dir.join("cache"),
            state.engine.is_sandbox(),
        )
        .rclone_available();
        let winfsp_ok = td_core::Mounter::winfsp_installed();

        let mut actions = Vec::new();
        if !rclone_ok {
            let status = std::process::Command::new("winget")
                .args([
                    "install",
                    "--id",
                    "Rclone.Rclone",
                    "--exact",
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                    "--silent",
                ])
                .status()
                .map_err(|e| format!("Failed to start winget for rclone: {e}"))?;
            if status.success() {
                actions.push("rclone installed");
            } else {
                actions.push("rclone install failed (try manually)");
            }
        }
        if !winfsp_ok {
            let status = std::process::Command::new("winget")
                .args([
                    "install",
                    "--id",
                    "WinFsp.WinFsp",
                    "--exact",
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                    "--silent",
                ])
                .status()
                .map_err(|e| format!("Failed to start winget for WinFsp: {e}"))?;
            if status.success() {
                actions.push("WinFsp installed");
            } else {
                actions.push("WinFsp needs admin approval (run installer manually)");
            }
        }
        if actions.is_empty() {
            return Ok("WinFsp and rclone are already installed.".into());
        }
        return Ok(actions.join(" · "));
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        Ok("Automatic driver install is Windows-only.".into())
    }
}

#[tauri::command]
async fn create_drive(
    state: State<'_, AppState>,
    label: String,
    letter: String,
    color: String,
    account_id: Option<String>,
) -> Result<td_core::DriveProfile, String> {
    state
        .engine
        .create_drive(label, letter, color, account_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn add_account(
    state: State<'_, AppState>,
    label: String,
    phone: String,
    api_id: i32,
    color: String,
) -> Result<td_core::TelegramAccount, String> {
    state
        .engine
        .add_account(label, phone, api_id, color)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn remove_account(state: State<'_, AppState>, account_id: String) -> Result<(), String> {
    state
        .engine
        .remove_account(&account_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_account_mode(state: State<'_, AppState>, mode: String) -> Result<(), String> {
    state
        .engine
        .set_account_mode(mode)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn toggle_drive_mount(state: State<'_, AppState>, drive_id: String) -> Result<bool, String> {
    state
        .engine
        .toggle_drive_mount(&drive_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn resolve_queue_item(
    state: State<'_, AppState>,
    id: String,
    resolution: String,
) -> Result<bool, String> {
    Ok(state.engine.resolve_queue_item(&id, &resolution))
}

fn setup_tray(app: &AppHandle, engine: Arc<DriveEngine>) -> tauri::Result<()> {
    let show = MenuItemBuilder::with_id("show", "Show TelegramDrive").build(app)?;
    let toggle_mount = MenuItemBuilder::with_id("mount", "Mount / Unmount Drive").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Quit").build(app)?;
    let menu = MenuBuilder::new(app)
        .item(&show)
        .item(&toggle_mount)
        .separator()
        .item(&quit)
        .build()?;

    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("TelegramDrive")
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
            "mount" => {
                let eng = engine.clone();
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    if eng.snapshot().await.mounter.mounted {
                        let _ = eng.unmount_drive().await;
                    } else {
                        let _ = eng.mount_drive().await;
                    }
                    let snap = eng.snapshot().await;
                    let _ = handle.emit("engine-snapshot", snap);
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if let Some(win) = tray.app_handle().get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let _ = builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt::try_init();
    let (explicit_dir, sandbox) = parse_cli_args();
    let data_dir = resolve_data_dir(explicit_dir);

    let engine = tauri::async_runtime::block_on(async {
        DriveEngine::new(data_dir, sandbox)
            .await
            .expect("failed to initialize TelegramDrive engine")
    });
    let engine = Arc::new(engine);
    let tray_engine = engine.clone();
    let tick_engine = engine.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .manage(AppState { engine })
        .setup(move |app| {
            let _ = setup_tray(app.handle(), tray_engine);

            // Push live telemetry snapshot once per second
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(1));
                loop {
                    interval.tick().await;
                    tick_engine.tick_telemetry().await;
                    let snap = tick_engine.snapshot().await;
                    let _ = handle.emit("engine-snapshot", snap);
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Keep running in tray on close unless explicitly quit
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            mount_drive,
            unmount_drive,
            open_in_explorer,
            update_config,
            list_folder,
            search_files,
            create_folder,
            delete_path,
            restore_channel,
            list_dialogs,
            sync_dialog,
            cancel_transfer,
            dismiss_failure,
            cleanup_cache,
            start_qr_login,
            send_login_code,
            verify_login_code,
            verify_2fa_password,
            save_api_credentials,
            complete_sandbox_login,
            sign_out,
            trigger_sandbox_flood_wait,
            install_mount_deps,
            create_drive,
            add_account,
            remove_account,
            set_account_mode,
            toggle_drive_mount,
            resolve_queue_item,
        ])
        .run(tauri::generate_context!())
        .expect("error while running TelegramDrive");
}
