use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Notify when free space drops below this many GB.
    pub threshold_gb: f64,
    /// A project untouched this many days has "stale" build artifacts.
    pub stale_days: u64,
    /// Files at least this large appear in "Large files".
    pub large_file_mb: u64,
    /// Dropbox files untouched this many days are suggested for online-only.
    pub dropbox_days: u64,
    /// Ignore files smaller than this when looking for duplicates.
    pub dup_min_mb: u64,
    /// Also look inside code repositories (folders with .git).
    pub dup_include_repos: bool,
    pub notify: bool,
    pub launch_at_login: bool,
    /// Scan once a day in the background so "what grew" always has a reference point.
    pub auto_scan_daily: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            threshold_gb: 10.0,
            stale_days: 30,
            large_file_mb: 100,
            dropbox_days: 60,
            dup_min_mb: 1,
            dup_include_repos: false,
            notify: true,
            launch_at_login: false,
            auto_scan_daily: true,
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("settings.json"), serde_json::to_vec_pretty(self)?)
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}
