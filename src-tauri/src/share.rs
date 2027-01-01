//! "Share with Orbstow" in Explorer, and the small window it opens.

use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::AppState;

pub const LABEL: &str = "share";

/// The path in Windows that was chosen last.
#[derive(Default)]
pub struct Share(Mutex<Option<String>>);

impl Share {
    pub fn target(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
}

/// Opens the window for a path in Windows, or shows the path in the window that is open.
pub fn open(app: &AppHandle, path: String) {
    *app.state::<Share>().0.lock().unwrap() = Some(path);
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = app.emit_to(LABEL, "share-target", ());
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let app = app.clone();
    // Building a window inside an event handler would block the event loop.
    std::thread::spawn(move || {
        let built = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("index.html#share".into()))
            .title("Share")
            .inner_size(460.0, 640.0)
            .min_inner_size(360.0, 420.0)
            .maximizable(false)
            .center()
            .focused(true)
            .visible(false)
            .build();
        match built {
            Ok(w) => {
                crate::apply_theme(&app, app.state::<AppState>().engine.config().theme);
                crate::keep_on_screen(&w);
                let _ = w.show();
                let _ = w.set_focus();
            }
            Err(e) => tracing::warn!("The share window cannot be opened: {e}"),
        }
    });
}

/// Keeps the entry in Explorer's menu for the letters that belong to Orbstow.
pub async fn keep_explorer_entry(app: AppHandle) {
    // A test copy must never replace the entry of the installed app.
    if !app.state::<AppState>().primary || cfg!(debug_assertions) {
        return;
    }
    let mut written = None;
    loop {
        let config = app.state::<AppState>().engine.config();
        let mut letters: Vec<String> = config.drives.iter().map(|d| d.letter.clone()).collect();
        letters.sort();
        if written.as_ref() != Some(&letters) {
            #[cfg(windows)]
            if let Err(e) = explorer::write("Orbstow.Share", &letters) {
                tracing::warn!("The entry in Explorer could not be written: {e}");
            }
            written = Some(letters);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

#[cfg(windows)]
mod explorer {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    /// Files and folders. Drives themselves cannot be shared.
    const CLASSES: [&str; 2] = ["*", "Directory"];

    fn key(class: &str, name: &str) -> String {
        format!(r"Software\Classes\{class}\shell\{name}")
    }

    /// Explorer's search words for "is on one of these letters".
    pub fn on_letters(letters: &[String]) -> String {
        let one = |l: &String| format!(r#"System.ItemPathDisplay:~<"{l}:\""#);
        letters.iter().map(one).collect::<Vec<_>>().join(" OR ")
    }

    pub fn write(name: &str, letters: &[String]) -> std::io::Result<()> {
        if letters.is_empty() {
            return remove(name);
        }
        let exe = std::env::current_exe()?;
        let exe = exe.display();
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for class in CLASSES {
            let (k, _) = user.create_subkey(key(class, name))?;
            k.set_value("MUIVerb", &"Share with Orbstow")?;
            k.set_value("Icon", &format!("\"{exe}\",0"))?;
            k.set_value("AppliesTo", &on_letters(letters))?;
            k.set_value("MultiSelectModel", &"Single")?;
            let (c, _) = k.create_subkey("command")?;
            c.set_value("", &format!("\"{exe}\" --share \"%1\""))?;
        }
        Ok(())
    }

    pub fn remove(name: &str) -> std::io::Result<()> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for class in CLASSES {
            match user.delete_subkey_all(key(class, name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_entry_appears_only_on_the_drives() {
        assert_eq!(
            super::explorer::on_letters(&["P".into(), "T".into()]),
            r#"System.ItemPathDisplay:~<"P:\" OR System.ItemPathDisplay:~<"T:\""#
        );
    }
}
