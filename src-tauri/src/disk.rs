use serde::Serialize;
use std::ffi::CString;
use std::path::Path;

#[derive(Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub total: u64,
    pub free: u64,
    pub used: u64,
}

/// Space of the volume holding user data. On APFS all volumes in the container
/// share free space, so `/System/Volumes/Data` gives the number Finder reports
/// (minus purgeable space, which macOS only frees on demand).
pub fn disk_info() -> DiskInfo {
    let target = if Path::new("/System/Volumes/Data").exists() {
        "/System/Volumes/Data"
    } else {
        "/"
    };
    let c = CString::new(target).unwrap();
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return DiskInfo { total: 0, free: 0, used: 0 };
    }
    let frsize = s.f_frsize as u64;
    let total = s.f_blocks as u64 * frsize;
    let free = s.f_bavail as u64 * frsize;
    DiskInfo { total, free, used: total.saturating_sub(free) }
}

pub fn format_gb(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 100.0 {
        format!("{gb:.0} GB")
    } else {
        format!("{gb:.1} GB")
    }
}
