use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::config::MountEngineMode;
use crate::error::{TdError, TdResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MounterStatus {
    pub mounted: bool,
    pub letter: Option<String>,
    pub mode: Option<String>,
    pub winfsp_installed: bool,
    pub rclone_available: bool,
    pub sandbox_mode: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CleanupReport {
    pub removed_namespaces: u64,
    pub freed_bytes: u64,
    pub kept_dirty: u64,
    pub skipped_uncertain: u64,
}

/// Manages mounting the local WebDAV server as a Windows drive letter.
/// Primary mode: `rclone mount` + WinFsp (no 50 MB limit, optional VFS cache).
/// Fallback mode: native Windows `net use` WebClient (50 MB per-file limit).
pub struct Mounter {
    rclone_path: Option<PathBuf>,
    cache_dir: PathBuf,
    child: Option<Child>,
    pub mounted_letter: Option<String>,
    pub active_mode: Option<String>,
    pub sandbox_mode: bool,
}

impl Mounter {
    pub fn new(cache_dir: PathBuf, sandbox_mode: bool) -> Self {
        let rclone_path = find_rclone_binary();
        Self {
            rclone_path,
            cache_dir,
            child: None,
            mounted_letter: None,
            active_mode: None,
            sandbox_mode,
        }
    }

    pub fn winfsp_installed() -> bool {
        let candidates = [
            r"C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll",
            r"C:\Program Files\WinFsp\bin\winfsp-x64.dll",
        ];
        candidates.iter().any(|p| Path::new(p).exists())
    }

    pub fn rclone_available(&self) -> bool {
        self.rclone_path.is_some()
    }

    pub fn free_drive_letters() -> Vec<String> {
        #[cfg(windows)]
        {
            let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
            let mut out = Vec::new();
            for i in 3..26 {
                // D: through Z:
                if (mask & (1 << i)) == 0 {
                    out.push(((b'A' + i as u8) as char).to_string());
                }
            }
            out
        }
        #[cfg(not(windows))]
        {
            ('D'..='Z').map(|c| c.to_string()).collect()
        }
    }

    /// Returns drive letters currently occupied by the Windows operating system (e.g. C:, D:).
    pub fn system_used_letters() -> Vec<String> {
        #[cfg(windows)]
        {
            let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
            let mut out = Vec::new();
            for i in 0..26 {
                if (mask & (1 << i)) != 0 {
                    out.push(((b'A' + i as u8) as char).to_string());
                }
            }
            out
        }
        #[cfg(not(windows))]
        {
            vec!["A".into(), "B".into(), "C".into()]
        }
    }

    pub fn status(&self) -> MounterStatus {
        let winfsp = Self::winfsp_installed();
        let rclone = self.rclone_available();
        let warning = if !self.sandbox_mode && !winfsp {
            Some("WinFsp is not installed — using Windows WebDAV fallback (50 MB limit per file). Install WinFsp for unlimited file sizes.".to_string())
        } else if !self.sandbox_mode && !rclone {
            Some("rclone binary not found — install rclone or place it in vendor/rclone.exe for WinFsp high-speed mounting.".to_string())
        } else {
            None
        };
        MounterStatus {
            mounted: self.mounted_letter.is_some(),
            letter: self.mounted_letter.clone(),
            mode: self.active_mode.clone(),
            winfsp_installed: winfsp,
            rclone_available: rclone,
            sandbox_mode: self.sandbox_mode,
            warning,
        }
    }

    pub fn mount(
        &mut self,
        letter: &str,
        port: u16,
        token: &str,
        label: &str,
        cache_enabled: bool,
        cache_size_gb: u32,
        engine_mode: MountEngineMode,
    ) -> TdResult<String> {
        let clean = letter
            .chars()
            .find(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_else(|| "T".to_string());

        if self.sandbox_mode {
            self.mounted_letter = Some(clean.clone());
            self.active_mode = Some("Sandbox Virtual Mount".to_string());
            return Ok(clean);
        }

        let use_rclone = matches!(engine_mode, MountEngineMode::Auto | MountEngineMode::RcloneWinfsp)
            && self.rclone_available()
            && Self::winfsp_installed();

        if use_rclone {
            self.mount_rclone(&clean, port, token, label, cache_enabled, cache_size_gb)?;
            self.mounted_letter = Some(clean.clone());
            self.active_mode = Some("rclone + WinFsp".to_string());
            return Ok(clean);
        }

        if matches!(engine_mode, MountEngineMode::RcloneWinfsp) {
            return Err(TdError::Mount(
                "rclone + WinFsp requested, but WinFsp or rclone.exe is not installed.".into(),
            ));
        }

        self.mount_net_use(&clean, port)?;
        self.mounted_letter = Some(clean.clone());
        self.active_mode = Some("Windows WebDAV (50 MB limit)".to_string());
        Ok(clean)
    }

    fn mount_rclone(
        &mut self,
        letter: &str,
        port: u16,
        token: &str,
        label: &str,
        cache_enabled: bool,
        cache_size_gb: u32,
    ) -> TdResult<()> {
        let rclone = self
            .rclone_path
            .clone()
            .ok_or_else(|| TdError::Mount("rclone binary not found".into()))?;
        std::fs::create_dir_all(&self.cache_dir)?;
        let tmp_dir = self.cache_dir.join("tmp");
        std::fs::create_dir_all(&tmp_dir)?;
        let empty_conf = self.cache_dir.join("rclone-empty.conf");
        if !empty_conf.exists() {
            std::fs::write(&empty_conf, "")?;
        }

        let mut cmd = Command::new(rclone);
        cmd.args([
            "mount",
            ":webdav:",
            &format!("{letter}:"),
            &format!("--config={}", empty_conf.display()),
            &format!("--webdav-url=http://127.0.0.1:{port}/"),
            "--webdav-vendor=other",
            &format!("--cache-dir={}", self.cache_dir.display()),
            &format!("--temp-dir={}", tmp_dir.display()),
            &format!("--volname={label}"),
            "--vfs-read-chunk-size=16M",
            "--vfs-read-chunk-size-limit=256M",
            "--buffer-size=1M",
            "--dir-cache-time=15s",
        ]);
        if cache_enabled {
            cmd.args([
                "--vfs-cache-mode=full",
                &format!("--vfs-cache-max-size={}G", cache_size_gb.max(1)),
                "--vfs-cache-max-age=168h",
                "--vfs-write-back=3s",
            ]);
        } else {
            cmd.args([
                "--vfs-cache-mode=minimal",
                "--vfs-write-back=3s",
                "--vfs-cache-max-age=1m",
                "--vfs-cache-poll-interval=15s",
            ]);
        }
        // Pass bearer token via environment variable rather than command line argv.
        cmd.env("RCLONE_WEBDAV_BEARER_TOKEN", token);
        cmd.stdout(Stdio::null()).stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| TdError::Mount(format!("Failed to start rclone: {e}")))?;
        self.child = Some(child);
        Ok(())
    }

    fn mount_net_use(&mut self, letter: &str, port: u16) -> TdResult<()> {
        let target = format!(r"\\127.0.0.1@{port}\DavWWWRoot");
        let output = Command::new("net")
            .args(["use", &format!("{letter}:"), &target, "/persistent:no"])
            .output()
            .map_err(|e| TdError::Mount(format!("Failed to run net use: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(TdError::Mount(format!(
                "Windows WebDAV mount failed (ensure WebClient service is running): {}",
                stderr.trim()
            )));
        }
        Ok(())
    }

    pub fn unmount(&mut self) -> TdResult<()> {
        let letter = self.mounted_letter.take();
        let mode = self.active_mode.take();

        if self.sandbox_mode {
            return Ok(());
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        } else if let (Some(l), Some(m)) = (letter, mode) {
            if m.contains("Windows WebDAV") {
                let _ = Command::new("net")
                    .args(["use", &format!("{l}:"), "/delete", "/y"])
                    .status();
            }
        }
        Ok(())
    }
}

impl Drop for Mounter {
    fn drop(&mut self) {
        let _ = self.unmount();
    }
}

fn find_rclone_binary() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    if let Some(dir) = exe_dir {
        for cand in [dir.join("vendor/rclone.exe"), dir.join("rclone.exe")] {
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    if Path::new("vendor/rclone.exe").exists() {
        return Some(PathBuf::from("vendor/rclone.exe"));
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for entry in std::env::split_paths(&path_var) {
            let cand = entry.join(if cfg!(windows) { "rclone.exe" } else { "rclone" });
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    None
}

/// Safely removes stale rclone VFS cache namespaces ONLY when every file has a matching
/// metadata JSON record with explicit `"Dirty": false`. Any uncertainty keeps the namespace.
pub fn cleanup_old_vfs_cache(cache_dir: &Path, keep_namespace: Option<&str>) -> CleanupReport {
    let mut report = CleanupReport::default();
    let vfs_root = cache_dir.join("vfs");
    let meta_root = cache_dir.join("vfsMeta");
    if !vfs_root.is_dir() || !meta_root.is_dir() {
        return report;
    }
    let Ok(entries) = std::fs::read_dir(&vfs_root) else {
        report.skipped_uncertain += 1;
        return report;
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if keep_namespace == Some(name.as_str()) {
            continue;
        }
        let data_dir = entry.path();
        let meta_dir = meta_root.join(&name);
        if !data_dir.is_dir() || !meta_dir.is_dir() {
            report.skipped_uncertain += 1;
            continue;
        }

        let mut data_files = Vec::new();
        if !collect_regular_files(&data_dir, &data_dir, &mut data_files) {
            report.skipped_uncertain += 1;
            continue;
        }
        let mut meta_files = Vec::new();
        if !collect_regular_files(&meta_dir, &meta_dir, &mut meta_files) {
            report.skipped_uncertain += 1;
            continue;
        }

        if data_files.len() != meta_files.len() {
            report.skipped_uncertain += 1;
            continue;
        }

        let mut dirty = false;
        let mut uncertain = false;
        for (rel, full_meta) in &meta_files {
            if !data_files.iter().any(|(drel, _)| drel == rel) {
                uncertain = true;
                break;
            }
            let Ok(raw) = std::fs::read_to_string(full_meta) else {
                uncertain = true;
                break;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                uncertain = true;
                break;
            };
            match val.get("Dirty").and_then(|v| v.as_bool()) {
                Some(true) => {
                    dirty = true;
                    break;
                }
                Some(false) => {}
                None => {
                    uncertain = true;
                    break;
                }
            }
        }
        if uncertain {
            report.skipped_uncertain += 1;
            continue;
        }
        if dirty {
            report.kept_dirty += 1;
            continue;
        }

        let bytes: u64 = data_files
            .iter()
            .filter_map(|(_, p)| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum();
        if std::fs::remove_dir_all(&data_dir).is_ok() {
            let _ = std::fs::remove_dir_all(&meta_dir);
            report.removed_namespaces += 1;
            report.freed_bytes += bytes;
        } else {
            report.skipped_uncertain += 1;
        }
    }
    report
}

fn collect_regular_files(root: &Path, cur: &Path, out: &mut Vec<(String, PathBuf)>) -> bool {
    let Ok(rd) = std::fs::read_dir(cur) else {
        return false;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else {
            return false;
        };
        if ft.is_symlink() {
            return false;
        }
        let p = e.path();
        if ft.is_dir() {
            if !collect_regular_files(root, &p, out) {
                return false;
            }
        } else if ft.is_file() {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_keeps_dirty_and_removes_clean_namespaces() {
        let dir = tempfile::tempdir().unwrap();
        let clean_d = dir.path().join("vfs/clean");
        let clean_m = dir.path().join("vfsMeta/clean");
        let dirty_d = dir.path().join("vfs/dirty");
        let dirty_m = dir.path().join("vfsMeta/dirty");
        std::fs::create_dir_all(&clean_d).unwrap();
        std::fs::create_dir_all(&clean_m).unwrap();
        std::fs::create_dir_all(&dirty_d).unwrap();
        std::fs::create_dir_all(&dirty_m).unwrap();

        std::fs::write(clean_d.join("a.bin"), vec![1u8; 1024]).unwrap();
        std::fs::write(clean_m.join("a.bin"), r#"{"Dirty":false}"#).unwrap();
        std::fs::write(dirty_d.join("b.bin"), vec![2u8; 512]).unwrap();
        std::fs::write(dirty_m.join("b.bin"), r#"{"Dirty":true}"#).unwrap();

        let rep = cleanup_old_vfs_cache(dir.path(), None);
        assert_eq!(rep.removed_namespaces, 1);
        assert_eq!(rep.freed_bytes, 1024);
        assert_eq!(rep.kept_dirty, 1);
        assert!(!clean_d.exists());
        assert!(dirty_d.exists());
    }
}
