//! The desktop shell: window, tray, start with Windows and the commands the window calls.

mod commands;
mod tools;
mod tray;
mod updates;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewWindow, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;
use td_core::config::{resolve_data_dir, ThemeMode};
use td_core::engine::DriveEngine;

pub struct AppState {
    pub engine: Arc<DriveEngine>,
    /// Started with Windows: stay in the tray until the user opens the window.
    minimized: bool,
    /// The normal installation, not a sandbox or a separate data folder.
    pub primary: bool,
    quitting: AtomicBool,
}

#[derive(Debug, Default, PartialEq)]
struct Args {
    data_dir: Option<PathBuf>,
    sandbox: bool,
    minimized: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Args {
    let mut out = Args::default();
    let mut args = args;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--sandbox" => out.sandbox = true,
            "--minimized" => out.minimized = true,
            "--data-dir" => out.data_dir = args.next().map(PathBuf::from),
            other => {
                if let Some(v) = other.strip_prefix("--data-dir=") {
                    out.data_dir = Some(v.into());
                }
            }
        }
    }
    out
}

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

pub fn show_window(app: &AppHandle) {
    if let Some(w) = main_window(app) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Finishes saves, disconnects the drives and ends the app. Uploads continue at the next start.
pub fn quit(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(w) = main_window(app) {
        let _ = w.hide();
    }
    let (app, engine) = (app.clone(), state.engine.clone());
    tauri::async_runtime::spawn(async move {
        engine.shutdown().await;
        app.exit(0);
    });
}

pub fn apply_theme(app: &AppHandle, theme: ThemeMode) {
    let theme = match theme {
        ThemeMode::Dark => Some(tauri::Theme::Dark),
        ThemeMode::Light => Some(tauri::Theme::Light),
        ThemeMode::System => None,
    };
    if let Some(w) = main_window(app) {
        let _ = w.set_theme(theme);
    }
}

/// Registers or removes the app from the programs Windows starts at sign-in.
pub fn apply_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    // A test copy must never replace the entry of the installed app.
    if !app.state::<AppState>().primary || cfg!(debug_assertions) {
        return Ok(());
    }
    let a = app.autolaunch();
    let r = match on {
        true => a.enable(), // also corrects the path after the app was moved
        false if a.is_enabled().unwrap_or(false) => a.disable(),
        false => Ok(()),
    };
    r.map_err(|e| format!("Windows did not accept the start setting: {e}"))
}

fn log_to_file(dir: &std::path::Path) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
    let file = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("orbstow")
        .filename_suffix("log")
        .max_log_files(7)
        .build(dir.join("logs"))
        .ok()?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,td_core=info,orbstow_lib=info"));
    let to_file = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(writer);
    tracing_subscriber::registry()
        .with(filter)
        .with(to_file)
        .try_init()
        .ok()?;
    std::panic::set_hook(Box::new(|info| tracing::error!("panic: {info}")));
    Some(guard)
}

/// The window does not exist yet when this is needed.
fn fatal(message: &str) -> ! {
    tracing::error!("{message}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (wide(message), wide("Orbstow"));
        // SAFETY: both strings end with a zero and live until the call returns.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            )
        };
    }
    #[cfg(not(windows))]
    eprintln!("{message}");
    std::process::exit(1)
}

/// Sends the state to the window once per second, but only while someone can see it.
async fn push_snapshots(app: AppHandle, engine: Arc<DriveEngine>) {
    let mut every = tokio::time::interval(Duration::from_secs(1));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        tray::refresh(&app, &engine).await;
        let Some(w) = main_window(&app) else { continue };
        if w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false) {
            let _ = w.emit("engine-snapshot", engine.snapshot().await);
        }
    }
}

/// Shows events in the window, or as a Windows notification when it is closed.
async fn push_events(app: AppHandle, engine: Arc<DriveEngine>) {
    let mut events = engine.subscribe();
    loop {
        match events.recv().await {
            Ok(e) => {
                let hidden = main_window(&app).is_none_or(|w| !w.is_visible().unwrap_or(false));
                if hidden && matches!(e.level.as_str(), "error" | "warning") {
                    let _ = app.notification().builder().title("Orbstow").body(&e.message).show();
                }
                let _ = app.emit("engine-event", e);
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => return,
        }
    }
}

pub fn run() {
    let args = parse_args(std::env::args().skip(1));
    let primary = args.data_dir.is_none() && !args.sandbox;
    let data_dir = resolve_data_dir(match (&args.data_dir, args.sandbox) {
        // The sandbox must never see the real drives.
        (None, true) => Some(resolve_data_dir(None).with_file_name("sandbox")),
        (dir, _) => dir.clone(),
    });
    let _log = log_to_file(&data_dir);

    let mut builder = tauri::Builder::default();
    if primary {
        // Must be the first plugin, so a second start ends before it touches anything.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| show_window(app)));
    }
    let app = builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::SIZE
                        | tauri_plugin_window_state::StateFlags::POSITION
                        | tauri_plugin_window_state::StateFlags::MAXIMIZED,
                )
                .build(),
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let opened = tauri::async_runtime::block_on(DriveEngine::open(data_dir, args.sandbox));
            let engine = opened.unwrap_or_else(|e| fatal(&format!("Orbstow cannot start. {}", e.user_message())));
            app.manage(AppState {
                engine: engine.clone(),
                minimized: args.minimized,
                primary,
                quitting: AtomicBool::new(false),
            });
            let config = engine.config();
            apply_theme(&handle, config.theme);
            if let Err(e) = apply_autostart(&handle, config.start_on_login) {
                tracing::warn!("{e}");
            }
            tray::create(&handle)?;
            app.manage(updates::Updates::default());
            tauri::async_runtime::spawn(updates::watch(handle.clone()));
            tauri::async_runtime::spawn(push_events(handle.clone(), engine.clone()));
            tauri::async_runtime::spawn(push_snapshots(handle.clone(), engine.clone()));
            tauri::async_runtime::spawn(async move { engine.start() });
            if !args.minimized {
                // Normally the window shows itself once it is drawn, see `window_ready`.
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    if main_window(&handle).is_some_and(|w| !w.is_visible().unwrap_or(true)) {
                        show_window(&handle);
                    }
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // The drives stay connected; "Quit" in the tray ends the app.
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(commands::handler())
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| fatal(&format!("Orbstow cannot open its window: {e}")));

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            // Does nothing after `quit`. Otherwise, for example when Windows shuts down, be quick.
            let engine = app.state::<AppState>().engine.clone();
            tauri::async_runtime::block_on(async move {
                let _ = tokio::time::timeout(Duration::from_secs(4), engine.shutdown()).await;
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_command_line() {
        let parse = |s: &str| parse_args(s.split_whitespace().map(String::from));
        assert_eq!(parse(""), Args::default());
        let all = parse("--minimized --sandbox --data-dir C:/x");
        assert!(all.minimized && all.sandbox && all.data_dir == Some("C:/x".into()));
        assert_eq!(parse("--data-dir=D:/y").data_dir, Some("D:/y".into()));
    }
}
