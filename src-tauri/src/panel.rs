//! The small window above the clock: what is going on, and the switches used most.

use std::sync::atomic::{AtomicI64, Ordering};

use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, Rect, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

pub const LABEL: &str = "panel";
const WIDTH: f64 = 360.0;
const MARGIN: f64 = 12.0;

/// When it was hidden last, and where the tray icon is.
#[derive(Default)]
pub struct Panel {
    hidden_ms: AtomicI64,
    icon: std::sync::Mutex<Option<PhysicalPosition<f64>>>,
}

fn now_ms() -> i64 {
    td_core::util::now_ms()
}

pub fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LABEL)
}

pub fn hide(app: &AppHandle) {
    if let Some(w) = window(app).filter(|w| w.is_visible().unwrap_or(false)) {
        let _ = w.hide();
        app.state::<Panel>().hidden_ms.store(now_ms(), Ordering::SeqCst);
    }
}

/// A click on the tray icon. Built at the first click, because a page takes memory.
pub fn toggle(app: &AppHandle, icon: Rect) {
    let scale = app.primary_monitor().ok().flatten().map_or(1.0, |m| m.scale_factor());
    let (pos, size) = (
        icon.position.to_physical::<f64>(scale),
        icon.size.to_physical::<f64>(scale),
    );
    let state = app.state::<Panel>();
    *state.icon.lock().unwrap() = Some(PhysicalPosition::new(
        pos.x + size.width / 2.0,
        pos.y + size.height / 2.0,
    ));
    // The click itself already took the focus away and closed an open panel.
    if now_ms() - state.hidden_ms.load(Ordering::SeqCst) < 300 {
        return;
    }
    match window(app) {
        Some(w) if w.is_visible().unwrap_or(false) => hide(app),
        Some(w) => {
            place(app, &w, None);
            let _ = w.show();
            let _ = w.set_focus();
        }
        // The page shows itself with `panel_size` once it knows its height.
        None => {
            let app = app.clone();
            // Building a window inside an event handler would block the event loop.
            std::thread::spawn(move || {
                let built = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("index.html#panel".into()))
                    .title("Orbstow")
                    .inner_size(WIDTH, 420.0)
                    .decorations(false)
                    .resizable(false)
                    .maximizable(false)
                    .minimizable(false)
                    .skip_taskbar(true)
                    .always_on_top(true)
                    .visible(false)
                    .build();
                match built {
                    Ok(_) => crate::apply_theme(&app, app.state::<crate::AppState>().engine.config().theme),
                    Err(e) => {
                        tracing::warn!("The panel cannot be opened: {e}");
                        crate::show_window(&app);
                    }
                }
            });
        }
    }
}

/// Fits the window to its content and keeps it next to the tray icon.
pub fn set_height(app: &AppHandle, height: f64) {
    let Some(w) = window(app) else { return };
    let first = w.url().is_ok()
        && !w.is_visible().unwrap_or(true)
        && app.state::<Panel>().hidden_ms.load(Ordering::SeqCst) == 0;
    place(app, &w, Some(height));
    if first {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn place(app: &AppHandle, w: &WebviewWindow, height: Option<f64>) {
    let icon = *app.state::<Panel>().icon.lock().unwrap();
    let Some(icon) = icon else { return };
    let monitor = app.monitor_from_point(icon.x, icon.y).ok().flatten();
    let Some(m) = monitor.or_else(|| app.primary_monitor().ok().flatten()) else {
        return;
    };
    let (area, k) = (m.work_area(), m.scale_factor());
    let old = w.outer_size().unwrap_or_default();
    let size = match height {
        Some(h) => {
            let max = area.size.height as f64 - 2.0 * MARGIN * k;
            PhysicalSize::new((WIDTH * k) as u32, (h * k).ceil().clamp(120.0 * k, max) as u32)
        }
        None => old,
    };
    if size != old {
        let _ = w.set_size(size);
    }
    let _ = w.set_position(beside(
        (icon.x, icon.y),
        (
            area.position.x as f64,
            area.position.y as f64,
            area.size.width as f64,
            area.size.height as f64,
        ),
        (size.width as f64, size.height as f64),
        MARGIN * k,
    ));
}

/// Centred on the icon, inside the area that the taskbar leaves free. Works for every side of the
/// screen the taskbar can be on.
fn beside(icon: (f64, f64), area: (f64, f64, f64, f64), size: (f64, f64), gap: f64) -> PhysicalPosition<i32> {
    let fit = |at: f64, start: f64, len: f64, own: f64| {
        let low = start + gap;
        (at - own / 2.0).min(start + len - own - gap).max(low)
    };
    PhysicalPosition::new(
        fit(icon.0, area.0, area.2, size.0) as i32,
        fit(icon.1, area.1, area.3, size.1) as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_next_to_the_icon_and_on_the_screen() {
        let area = (0.0, 0.0, 1920.0, 1032.0); // taskbar at the bottom
        assert_eq!(
            beside((1800.0, 1056.0), area, (360.0, 500.0), 12.0),
            PhysicalPosition::new(1548, 520)
        );
        assert_eq!(
            beside((1000.0, 1056.0), area, (360.0, 500.0), 12.0),
            PhysicalPosition::new(820, 520)
        );
        let left = (-1872.0, 0.0, 1872.0, 1080.0); // second screen on the left, taskbar on its left
        assert_eq!(
            beside((-1896.0, 1000.0), left, (360.0, 500.0), 12.0),
            PhysicalPosition::new(-1860, 568)
        );
    }
}
