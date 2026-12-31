use std::path::Path;
use crate::error::TdResult;

/// Root folder reserved for imported Telegram chats (never mapped to its own created channel).
pub const TELEGRAM_ROOT_FOLDER: &str = "/Telegram";

/// Default chunk size just under Telegram's 2 GiB non-premium single-file limit (1900 MiB).
pub const DEFAULT_PART_SIZE_BYTES: u64 = 1900 * 1024 * 1024;

/// Fake total capacity exposed to Windows Explorer so the drive behaves like unlimited cloud storage (1 PiB).
pub const FAKE_DRIVE_TOTAL_BYTES: u64 = 1024_u64.pow(5);

/// Writes UTF-8 bytes atomically: creates a `.new` sibling file, flushes & syncs, then renames over target.
pub fn write_atomic_utf8(path: &Path, content: &str) -> TdResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp_name = format!(
        "{}.new",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
    );
    let tmp = path.with_file_name(tmp_name);
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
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

    let stem_upper = trimmed
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let is_reserved = matches!(
        stem_upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM0" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT0" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if is_reserved {
        trimmed.insert(0, '_');
    }
    if trimmed.is_empty() {
        return if fallback.is_empty() { "unnamed".to_string() } else { fallback.to_string() };
    }
    if trimmed.chars().count() > 150 {
        let ext = Path::new(&trimmed)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", &e[..e.len().min(11)]))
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
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif" | "tif" | "tiff" | "svg"
        | "ico" | "raw" | "cr2" | "nef" | "dng" | "psd" => return "Photos",
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "3gp" | "ts" | "mts"
        | "m2ts" | "mpg" | "mpeg" | "vob" => return "Videos",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "oga" | "opus" | "m4a" | "wma" | "aif" | "aiff"
        | "mid" | "midi" => return "Music",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx" | "txt" | "rtf" | "odt"
        | "ods" | "odp" | "csv" | "epub" | "mobi" | "azw" | "azw3" | "md" | "json" | "xml"
        | "htm" | "html" | "srt" | "ass" => return "Documents",
        "exe" | "msi" | "msix" | "appx" | "apk" | "apks" | "xapk" | "apkm" | "aab" | "dmg"
        | "pkg" | "deb" | "rpm" | "appimage" | "bat" | "cmd" | "ps1" | "jar" | "sh" | "reg" => {
            return "Programs"
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "iso" | "img"
        | "cab" => return "Archives",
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
