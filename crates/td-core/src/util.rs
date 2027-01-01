use std::sync::atomic::{AtomicI64, Ordering};

use crate::error::TdResult;
use std::path::Path;

/// Root folder reserved for imported Telegram chats (never mapped to its own created channel).
pub const TELEGRAM_ROOT_FOLDER: &str = "/Telegram";

/// Hidden in-drive folder that holds deleted items until the user empties it.
pub const TRASH_ROOT: &str = "/.Trash";

/// Fake total capacity exposed to Windows Explorer so the drive behaves like unlimited cloud storage (1 PiB).
pub const FAKE_DRIVE_TOTAL_BYTES: u64 = 1024_u64.pow(5);

/// Writes UTF-8 bytes atomically: creates a `.new` sibling file, flushes & syncs, then renames over target.
pub fn write_atomic_utf8(path: &Path, content: &str) -> TdResult<()> {
    write_atomic_bytes(path, content.as_bytes())
}

/// Writes bytes atomically through a uniquely named sibling file, so two writers never share a
/// half-written temporary and a crash leaves either the old or the new content.
pub fn write_atomic_bytes(path: &Path, content: &[u8]) -> TdResult<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!("{name}.{}.new", uuid::Uuid::new_v4().simple()));
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(written?)
}

/// Normalizes a virtual drive path to Unix forward slashes with a leading `/` and no trailing slash (except `/`).
pub fn norm_path(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Case-insensitive key for Windows filesystem semantics.
pub fn key_of(raw: &str) -> String {
    norm_path(raw).to_lowercase()
}

/// Parent directory path (`/` for `/` and top-level entries).
pub fn parent_of(raw: &str) -> String {
    let n = norm_path(raw);
    match n.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => n[..idx].to_string(),
    }
}

/// Basename segment of a virtual path (empty string for `/`).
pub fn base_of(raw: &str) -> String {
    let n = norm_path(raw);
    if n == "/" {
        return String::new();
    }
    match n.rfind('/') {
        Some(idx) => n[idx + 1..].to_string(),
        None => n,
    }
}

/// Top-level folder containing `p` (e.g., `/Photos/2026/a.png` -> `Some("/Photos")`).
/// Returns `None` for root `/` and for `/Telegram/...` reserved sync folder.
pub fn top_channel_folder(p: &str) -> Option<String> {
    let n = norm_path(p);
    let mut segs = n.split('/').filter(|s| !s.is_empty());
    let first = segs.next()?;
    let top = format!("/{first}");
    if key_of(&top) == key_of(TELEGRAM_ROOT_FOLDER) {
        return None;
    }
    Some(top)
}

/// True for `/.Trash` itself and everything inside it.
pub fn is_in_trash(p: &str) -> bool {
    let k = key_of(p);
    k == "/.trash" || k.starts_with("/.trash/")
}

/// Joins a folder path and a child name.
pub fn join_path(dir: &str, name: &str) -> String {
    let d = norm_path(dir);
    if d == "/" {
        format!("/{name}")
    } else {
        format!("{d}/{name}")
    }
}

/// Folders Windows creates on every volume. They must never become Telegram channels.
pub fn is_system_path(p: &str) -> bool {
    let k = key_of(p);
    let first = k.trim_start_matches('/').split('/').next().unwrap_or("");
    matches!(
        first,
        "$recycle.bin" | "system volume information" | "recycler" | "$extend" | "found.000"
    )
}

/// Short-lived files that applications write and then rename or delete within seconds.
/// Uploading them immediately wastes bandwidth, and they do not belong in the Trash.
pub fn is_temp_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("~$")
        || n.starts_with("~wrl")
        || n.starts_with("~wrd")
        || n.starts_with(".~lock.")
        || [
            ".tmp",
            ".temp",
            ".crdownload",
            ".partial",
            ".opdownload",
            ".swp",
            // Lock files of Access, AutoCAD and InDesign.
            ".laccdb",
            ".dwl",
            ".dwl2",
            ".idlk",
        ]
        .iter()
        .any(|e| n.ends_with(e))
}

/// Files that Windows and macOS put into folders for themselves. They do not belong in a link.
pub fn is_system_file(name: &str) -> bool {
    ["desktop.ini", "thumbs.db", "ehthumbs.db", ".ds_store"].contains(&name.to_lowercase().as_str())
}

/// RFC 9110 HTTP date, e.g. `Sun, 06 Nov 1994 08:49:37 GMT`.
pub fn http_date(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

/// Bytes available to the current user on the volume that holds `path`.
pub fn free_disk_space(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0u64;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Last change of a file on this PC.
pub fn mtime_ms(meta: &std::fs::Metadata) -> Option<i64> {
    let t = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(t.as_millis()).ok()
}

/// Sanitizes a string for use as a Windows file or folder name.
pub fn safe_windows_name(raw: &str, fallback: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (ch as u32) < 0x20 {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut trimmed = collapsed.trim_end_matches(['.', ' ']).to_string();

    let stem_upper = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    let is_reserved = matches!(
        stem_upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        trimmed.insert(0, '_');
    }
    if trimmed.is_empty() {
        return if fallback.is_empty() {
            "unnamed".to_string()
        } else {
            fallback.to_string()
        };
    }
    if trimmed.chars().count() > 150 {
        let ext = Path::new(&trimmed)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.chars().take(11).collect::<String>()))
            .unwrap_or_default();
        let keep = 150usize.saturating_sub(ext.chars().count());
        let prefix: String = trimmed.chars().take(keep).collect();
        return format!("{prefix}{ext}");
    }
    trimmed
}

/// Maps a filename and optional MIME type into a human-friendly sync category folder.
pub fn categorize_file(name: &str, mime: Option<&str>) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif" | "tif" | "tiff" | "svg" | "ico" | "raw"
        | "cr2" | "nef" | "dng" | "psd" => return "Photos",
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "3gp" | "ts" | "mts" | "m2ts" | "mpg"
        | "mpeg" | "vob" => return "Videos",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "oga" | "opus" | "m4a" | "wma" | "aif" | "aiff" | "mid" | "midi" => {
            return "Music"
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx" | "txt" | "rtf" | "odt" | "ods" | "odp"
        | "csv" | "epub" | "mobi" | "azw" | "azw3" | "md" | "json" | "xml" | "htm" | "html" | "srt" | "ass" => {
            return "Documents"
        }
        "exe" | "msi" | "msix" | "appx" | "apk" | "apks" | "xapk" | "apkm" | "aab" | "dmg" | "pkg" | "deb" | "rpm"
        | "appimage" | "bat" | "cmd" | "ps1" | "jar" | "sh" | "reg" => return "Programs",
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "iso" | "img" | "cab" => {
            return "Archives"
        }
        _ => {}
    }

    if let Some(m) = mime {
        let m = m.to_ascii_lowercase();
        if m.starts_with("image/") {
            return "Photos";
        }
        if m.starts_with("video/") {
            return "Videos";
        }
        if m.starts_with("audio/") {
            return "Music";
        }
        if m.contains("pdf") || m.contains("msword") || m.contains("officedocument") || m.starts_with("text/") {
            return "Documents";
        }
        if m.contains("android.package") || m.contains("msdownload") || m.contains("x-msi") {
            return "Programs";
        }
        if m.contains("zip") || m.contains("rar") || m.contains("7z") || m.contains("compressed") || m.contains("tar") {
            return "Archives";
        }
    }

    "Other"
}

/// Current epoch timestamp in milliseconds.
pub fn now_ms() -> i64 {
    local_ms() + CLOCK_ERROR_MS.load(Ordering::Relaxed)
}

/// How wrong the clock of this PC is. Old versions and deleted files are kept for a number of days,
/// and a clock that jumps ahead by years must not end that time.
static CLOCK_ERROR_MS: AtomicI64 = AtomicI64::new(0);

/// Takes Telegram's time if this PC is wrong by more than ten minutes. Returns the difference.
pub fn follow_clock(server_ms: i64) -> i64 {
    let error = server_ms - local_ms();
    let error = if error.abs() > 10 * 60_000 { error } else { 0 };
    CLOCK_ERROR_MS.store(error, Ordering::Relaxed);
    error
}

/// The time as this PC has it. Everything else uses `now_ms`.
pub fn local_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Formats a byte count nicely for UI / logs (decimal-friendly binary units).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else if val >= 100.0 {
        format!("{val:.0} {}", UNITS[idx])
    } else if val >= 10.0 {
        format!("{val:.1} {}", UNITS[idx])
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

/// Encodes a virtual path into a WebDAV href preserving `/` separators.
pub fn encode_href(path: &str, is_dir: bool) -> String {
    let n = norm_path(path);
    if n == "/" {
        return "/".to_string();
    }
    let encoded = n
        .split('/')
        .map(|seg| urlencoding::encode(seg).into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if is_dir && !encoded.ends_with('/') {
        format!("{encoded}/")
    } else {
        encoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_and_relative_paths() {
        assert_eq!(norm_path(r"\Photos\2026\..\2025\pic.jpg"), "/Photos/2025/pic.jpg");
        assert_eq!(norm_path("///a//b/"), "/a/b");
        assert_eq!(norm_path(""), "/");
        assert_eq!(parent_of("/Photos/a.jpg"), "/Photos");
        assert_eq!(parent_of("/Photos"), "/");
        assert_eq!(base_of("/Photos/a.jpg"), "a.jpg");
        assert_eq!(top_channel_folder("/Photos/2026/a.png"), Some("/Photos".into()));
        assert_eq!(top_channel_folder("/Telegram/Saved/Photos/a.png"), None);
        assert_eq!(top_channel_folder("/"), None);
    }

    #[test]
    fn recognises_system_temp_and_trash_paths() {
        assert!(is_system_path("/$RECYCLE.BIN/S-1-5"));
        assert!(is_system_path("/System Volume Information"));
        assert!(!is_system_path("/Photos/System Volume Information.txt"));
        assert!(is_temp_name("~$report.docx"));
        assert!(is_temp_name("download.crdownload"));
        assert!(!is_temp_name("report.docx"));
        assert!(is_in_trash("/.trash/a.txt"));
        assert!(!is_in_trash("/.trashcan"));
        assert_eq!(http_date(784_111_777_000), "Sun, 06 Nov 1994 08:49:37 GMT");
    }

    #[test]
    fn long_names_with_multibyte_extensions_do_not_panic() {
        let name = format!("{}.{}", "a".repeat(200), "é".repeat(30));
        assert!(safe_windows_name(&name, "x").chars().count() <= 150);
    }

    #[test]
    fn sanitizes_windows_reserved_names() {
        assert_eq!(safe_windows_name("CON.txt", "x"), "_CON.txt");
        assert_eq!(safe_windows_name("a<b>c:d/e.txt", "x"), "a_b_c_d_e.txt");
        assert_eq!(safe_windows_name("   ...  ", "fallback"), "fallback");
    }

    #[test]
    fn categorizes_by_extension_and_mime() {
        assert_eq!(categorize_file("vacation.heic", None), "Photos");
        assert_eq!(categorize_file("movie.mkv", None), "Videos");
        assert_eq!(categorize_file("track.flac", None), "Music");
        assert_eq!(categorize_file("notes.md", None), "Documents");
        assert_eq!(categorize_file("setup.msi", None), "Programs");
        assert_eq!(categorize_file("backup.7z", None), "Archives");
        assert_eq!(categorize_file("blob", Some("image/webp")), "Photos");
        assert_eq!(categorize_file("mystery.xyz", None), "Other");
    }
}
