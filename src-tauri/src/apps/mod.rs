//! Installed apps with size and last-used date, so unused large apps can go, and their
//! uninstall (with leftover files). Each platform finds and removes apps its own way.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub path: String,
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub bytes: u64,
    /// Unix seconds from Spotlight's kMDItemLastUsedDate; None = never opened (or not indexed).
    pub last_used: Option<i64>,
    /// From the Mac App Store (has a receipt): reinstall from your purchases.
    pub app_store: bool,
    /// Owned by root: macOS asks for your password to remove it.
    pub needs_admin: bool,
    /// 64px PNG as a data URL, when the bundle has an .icns icon.
    pub icon: Option<String>,
    /// Where it came from on Windows/Linux ("Flatpak", "Snap", "Microsoft Store"…); empty on macOS.
    #[serde(default)]
    pub source: String,
    /// Folder to show when `path` is an id rather than a folder (Windows/Linux).
    #[serde(default)]
    pub location: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Leftover {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
    /// Selected by default. Shared vendor folders are not.
    pub default_on: bool,
}

/// Standard base64, for icons sent to the UI as data URLs.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Convert the bundle's .icns to a cached 64px PNG and return it as a data URL.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
