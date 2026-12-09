//! File metadata the scanner and actions need, the same way on every OS.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub struct Meta {
    /// Volume id; 0 where the OS doesn't expose one cheaply (Windows: junctions are skipped instead).
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
    /// Bytes the file occupies on disk (sparse and online-only files count what they really use).
    pub alloc: u64,
    pub mtime: i64,
    /// Online-only placeholder (iCloud/Dropbox/OneDrive): no local data to measure or hash.
    pub dataless: bool,
    pub root_owned: bool,
}

pub fn mtime_of(md: &Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(unix)]
pub fn meta(md: &Metadata) -> Meta {
    use std::os::unix::fs::MetadataExt;
    #[cfg(target_os = "macos")]
    let dataless = {
        use std::os::macos::fs::MetadataExt as MacExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        md.st_flags() & SF_DATALESS != 0
    };
    #[cfg(not(target_os = "macos"))]
    let dataless = false;
    Meta {
        dev: md.dev(),
        ino: md.ino(),
        nlink: md.nlink(),
        alloc: md.blocks() * 512,
        mtime: md.mtime(),
        dataless,
        root_owned: md.uid() == 0,
    }
}

#[cfg(windows)]
pub fn meta(md: &Metadata) -> Meta {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    let attrs = md.file_attributes();
    let dataless = attrs & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0;
    // NTFS allocates in 4 KiB clusters by default; placeholders occupy nothing locally.
    let alloc = if dataless || md.is_dir() { 0 } else { md.len().div_ceil(4096) * 4096 };
    Meta { dev: 0, ino: 0, nlink: 1, alloc, mtime: mtime_of(md), dataless, root_owned: false }
}

/// Symlinks, and on Windows junctions and other reparse points: never walked into or counted.
pub fn is_link(md: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if md.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    md.file_type().is_symlink()
}

/// Bytes a file or folder occupies, walked without following links.
pub fn size_of(p: &Path) -> u64 {
    let Ok(md) = std::fs::symlink_metadata(p) else { return 0 };
    if is_link(&md) {
        return 0;
    }
    let mut n = meta(&md).alloc;
    if md.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                n += size_of(&e.path());
            }
        }
    }
    n
}

/// (volume serial, file index) of a file, the same for every hard link to it.
#[cfg(windows)]
pub fn file_id(p: &Path) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    // access 0: enough to read metadata, works on files other programs hold open
    let f = std::fs::OpenOptions::new().access_mode(0).open(p).ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) };
    (ok != 0).then(|| (info.dwVolumeSerialNumber as u64 + 1, (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64))
}

/// `home` joined with a '/'-separated relative path, using the OS separator.
pub fn under(home: &Path, rel: &str) -> PathBuf {
    let mut p = home.to_path_buf();
    p.extend(rel.split('/').filter(|s| !s.is_empty()));
    p
}

/// "~/a/b" for display, with the OS separator.
pub fn tilde(home: &Path, p: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~{}{}", std::path::MAIN_SEPARATOR, r.display()),
        Err(_) => p.display().to_string(),
    }
}
