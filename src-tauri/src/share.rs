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
            .inner_size(480.0, 720.0)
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

/// Keeps the entry in Explorer's menu: for everything as soon as sharing is connected, and only on
/// Orbstow's own drives before that.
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
        let everywhere = app.state::<AppState>().engine.sharing_status().ready;
        let now = Some((letters, everywhere));
        if written != now {
            #[cfg(windows)]
            if let Some(Err(e)) = now.as_ref().map(|(l, all)| explorer::write("Orbstow.Share", l, *all)) {
                tracing::warn!("The entry in Explorer could not be written: {e}");
            }
            written = now;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Windows 11 puts entries of most programs under "Show more options". `None` where there is no
/// such short menu, otherwise whether the user has switched it off.
pub fn full_menu() -> Option<bool> {
    #[cfg(windows)]
    return explorer::has_short_menu().then(|| explorer::full_menu(explorer::SHORT_MENU));
    #[cfg(not(windows))]
    None
}

/// Explorer uses the new setting after its next start.
pub fn set_full_menu(on: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    explorer::set_full_menu(explorer::SHORT_MENU, on)?;
    let _ = on;
    Ok(())
}

/// Ends Explorer and waits until the desktop is back.
pub fn restart_explorer() -> std::io::Result<()> {
    #[cfg(windows)]
    explorer::restart()?;
    Ok(())
}

#[cfg(windows)]
mod explorer {
    use std::io;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    /// The part of Explorer that draws the short menu. With an empty entry for this user it is not
    /// found, and Explorer shows the full menu.
    pub const SHORT_MENU: &str = r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";
    /// Says that the app made the entry, so the uninstaller may remove it.
    const MADE_BY_APP: &str = "Orbstow";

    pub fn has_short_menu() -> bool {
        let version = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let key = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(version);
        let build = key.and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"));
        build.is_ok_and(|b| b.parse::<u32>().is_ok_and(|b| b >= 22000))
    }

    pub fn full_menu(key: &str) -> bool {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let server = user.open_subkey(format!(r"{key}\InprocServer32"));
        server.is_ok_and(|k| k.get_value::<String, _>("").is_ok_and(|v| v.is_empty()))
    }

    pub fn set_full_menu(key: &str, on: bool) -> io::Result<()> {
        if full_menu(key) == on {
            return Ok(());
        }
        let user = RegKey::predef(HKEY_CURRENT_USER);
        if !on {
            return user.delete_subkey_all(key);
        }
        let (k, _) = user.create_subkey(key)?;
        k.set_value(MADE_BY_APP, &1u32)?;
        k.create_subkey("InprocServer32")?.0.set_value("", &"")
    }

    /// Process that shows the desktop and the taskbar.
    fn shell() -> Option<u32> {
        let mut pid = 0;
        // SAFETY: both calls only read, and `pid` outlives them. No window gives no process.
        unsafe { GetWindowThreadProcessId(GetShellWindow(), &mut pid) };
        (pid != 0).then_some(pid)
    }

    pub fn restart() -> io::Result<()> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let old = shell();
        if let Some(pid) = old {
            let mut end = Command::new("taskkill");
            end.args(["/F", "/PID", &pid.to_string()]);
            if !end.creation_flags(CREATE_NO_WINDOW).status()?.success() {
                return Err(io::Error::other("Explorer could not be restarted"));
            }
        }
        // Windows starts it again on its own. If not, the user must not be left without a desktop.
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            if shell().is_some_and(|p| Some(p) != old) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        Command::new(format!(r"{windows}\explorer.exe")).spawn().map(drop)
    }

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

    pub fn write(name: &str, letters: &[String], everywhere: bool) -> std::io::Result<()> {
        if letters.is_empty() && !everywhere {
            return remove(name);
        }
        let exe = std::env::current_exe()?;
        let exe = exe.display();
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for class in CLASSES {
            let (k, _) = user.create_subkey(key(class, name))?;
            k.set_value("MUIVerb", &"Share with Orbstow")?;
            k.set_value("Icon", &format!("\"{exe}\",0"))?;
            match everywhere {
                true => match k.delete_value("AppliesTo") {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                },
                false => k.set_value("AppliesTo", &on_letters(letters))?,
            }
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
    fn the_full_menu_is_switched_on_and_off() {
        // Not the real entry: a test must not change the menus of this PC.
        let key = format!(r"Software\Orbstow test {}", std::process::id());
        use super::explorer::{full_menu, set_full_menu};
        assert!(!full_menu(&key));
        set_full_menu(&key, false).unwrap();
        for on in [true, true, false] {
            set_full_menu(&key, on).unwrap();
            assert_eq!(full_menu(&key), on);
        }
        let user = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        assert!(user.open_subkey(&key).is_err(), "nothing is left behind");
    }

    #[test]
    fn the_entry_appears_only_on_the_drives() {
        assert_eq!(
            super::explorer::on_letters(&["P".into(), "T".into()]),
            r#"System.ItemPathDisplay:~<"P:\" OR System.ItemPathDisplay:~<"T:\""#
        );
    }
}
