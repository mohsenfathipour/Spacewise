//! The small OS-specific pieces: disk space, showing a file, the Trash, permissions.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
pub const OS: &str = "macos";
#[cfg(windows)]
pub const OS: &str = "windows";
#[cfg(target_os = "linux")]
pub const OS: &str = "linux";

#[cfg(target_os = "macos")]
pub const FILE_MANAGER: &str = "Finder";
#[cfg(windows)]
pub const FILE_MANAGER: &str = "File Explorer";
#[cfg(target_os = "linux")]
pub const FILE_MANAGER: &str = "your file manager";

#[cfg(windows)]
pub const TRASH: &str = "Recycle Bin";
#[cfg(not(windows))]
pub const TRASH: &str = "Trash";

/// What the UI needs to word things for this OS.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    pub os: &'static str,
    pub file_manager: &'static str,
    pub trash: &'static str,
    pub sep: char,
}

pub fn info() -> PlatformInfo {
    PlatformInfo { os: OS, file_manager: FILE_MANAGER, trash: TRASH, sep: std::path::MAIN_SEPARATOR }
}

#[derive(Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub total: u64,
    pub free: u64,
    pub used: u64,
}

/// Space of the volume holding the user's data.
#[cfg(unix)]
pub fn disk_info() -> DiskInfo {
    // On APFS all volumes in the container share free space, so /System/Volumes/Data gives
    // the number Finder reports (minus purgeable space, which macOS only frees on demand).
    let home = crate::settings::home();
    let target = if Path::new("/System/Volumes/Data").exists() { PathBuf::from("/System/Volumes/Data") } else { home };
    let Ok(c) = std::ffi::CString::new(target.to_string_lossy().as_bytes()) else { return DiskInfo { total: 0, free: 0, used: 0 } };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return DiskInfo { total: 0, free: 0, used: 0 };
    }
    let frsize = s.f_frsize as u64;
    let total = s.f_blocks as u64 * frsize;
    let free = s.f_bavail as u64 * frsize;
    DiskInfo { total, free, used: total.saturating_sub(free) }
}

#[cfg(windows)]
pub fn disk_info() -> DiskInfo {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let home = crate::settings::home();
    let wide: Vec<u16> = home.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) } == 0 {
        return DiskInfo { total: 0, free: 0, used: 0 };
    }
    DiskInfo { total, free: avail, used: total.saturating_sub(free) }
}

pub fn format_gb(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 100.0 {
        format!("{gb:.0} GB")
    } else {
        format!("{gb:.1} GB")
    }
}

/// Show a file selected in the file manager.
pub fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        let mut arg = std::ffi::OsString::from("/select,\"");
        arg.push(path.as_os_str());
        arg.push("\"");
        std::process::Command::new("explorer.exe").raw_arg(arg).spawn()
    };
    #[cfg(target_os = "linux")]
    let r = {
        // Most file managers implement the FileManager1 D-Bus interface; otherwise open the folder.
        let uri = format!("file://{}", path.display());
        let shown = std::process::Command::new("dbus-send")
            .args(["--session", "--dest=org.freedesktop.FileManager1", "--type=method_call",
                   "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .status()
            .map_or(false, |s| s.success());
        if shown {
            return Ok(());
        }
        let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        std::process::Command::new("xdg-open").arg(dir).spawn()
    };
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// macOS hides ~/.Trash from apps without Full Disk Access, so it doubles as a probe.
/// Other systems have no such permission.
pub fn full_disk_access(home: &Path) -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    match std::fs::read_dir(home.join(".Trash")) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::PermissionDenied && e.raw_os_error() != Some(1),
    }
}

pub fn open_privacy_settings() {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .spawn();
}

/// Folders whose contents make up the user's Trash (empty on Windows: the Recycle Bin is per drive).
pub fn trash_dirs(home: &Path) -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        vec![home.join(".Trash")]
    } else if cfg!(target_os = "linux") {
        let t = home.join(".local/share/Trash");
        vec![t.join("files"), t.join("info"), t.join("expunged")]
    } else {
        vec![]
    }
}

/// Where the docker CLI usually lives: GUI apps don't get the shell's PATH.
pub fn docker_candidates() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["/usr/local/bin/docker", "/opt/homebrew/bin/docker", "/Applications/Docker.app/Contents/Resources/bin/docker"]
    } else if cfg!(windows) {
        &[r"C:\Program Files\Docker\Docker\resources\bin\docker.exe", r"C:\ProgramData\DockerDesktop\version-bin\docker.exe"]
    } else {
        &["/usr/bin/docker", "/usr/local/bin/docker", "/snap/bin/docker"]
    }
}
