//! The icon next to the clock. A click opens the panel, a double click the window, a right click the menu.

use std::sync::{Arc, Mutex};

use tauri::menu::{CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use td_core::engine::DriveEngine;
use td_core::TdError;

const ID: &str = "main";

/// (drive id, menu text, mounted)
type Entries = Vec<(String, String, bool)>;
struct Shown(Mutex<Entries>);

fn menu(app: &AppHandle, drives: &Entries) -> tauri::Result<Menu<Wry>> {
    let mut m = MenuBuilder::new(app).item(&MenuItemBuilder::with_id("show", "Open Orbstow").build(app)?);
    if !drives.is_empty() {
        m = m.separator();
        for (id, text, mounted) in drives {
            m = m.item(
                &CheckMenuItemBuilder::with_id(format!("drive:{id}"), text)
                    .checked(*mounted)
                    .build(app)?,
            );
        }
    }
    m.separator()
        .item(&MenuItemBuilder::with_id("quit", "Quit").build(app)?)
        .build()
}

fn toggle(app: &AppHandle, id: String) {
    let engine = app.state::<crate::AppState>().engine.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mounted = engine.is_mounted(&id).await;
        let r = match mounted {
            true => engine.unmount(&id).await,
            false => engine.mount(&id).await.map(drop),
        };
        // Windows ticks the entry by itself on a click, so always draw the real state again.
        if let Some(s) = app.try_state::<Shown>() {
            s.0.lock().unwrap().clear();
        }
        if r.is_err_and(|e| !matches!(e, TdError::Cancelled)) {
            let _ = engine.select_drive(&id);
            crate::show_window(&app); // the drive's card shows what went wrong
        }
    });
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    app.manage(Shown(Mutex::default()));
    let mut b = TrayIconBuilder::with_id(ID)
        .menu(&menu(app, &Vec::new())?)
        .show_menu_on_left_click(false)
        .tooltip("Orbstow")
        .on_menu_event(|app, e| match e.id().as_ref() {
            "show" => crate::show_window(app),
            "quit" => crate::quit(app),
            id => {
                if let Some(id) = id.strip_prefix("drive:") {
                    toggle(app, id.to_string());
                }
            }
        })
        .on_tray_icon_event(|tray, e| match e {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } => crate::panel::toggle(tray.app_handle(), rect),
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => crate::show_window(tray.app_handle()),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

/// Redraws the menu when drives changed. Cheap enough to be called every second.
pub async fn refresh(app: &AppHandle, engine: &Arc<DriveEngine>) {
    let mut now = Entries::new();
    let cfg = engine.config();
    if cfg.accounts.iter().any(|a| a.connected) {
        for d in cfg.drives {
            let mounted = engine.is_mounted(&d.id).await;
            now.push((d.id, format!("{} ({}:)", d.label, d.letter), mounted));
        }
    }
    let (Some(shown), Some(tray)) = (app.try_state::<Shown>(), app.tray_by_id(ID)) else {
        return;
    };
    let mut shown = shown.0.lock().unwrap();
    if *shown != now {
        if let Ok(m) = menu(app, &now) {
            let _ = tray.set_menu(Some(m));
        }
        *shown = now;
    }
}
