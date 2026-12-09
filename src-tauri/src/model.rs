use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Regenerated automatically or by one command; nothing of yours is lost.
    Safe,
    /// Probably fine, but look at it first.
    Review,
    /// May contain something you need.
    Careful,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    BuildArtifacts,
    Xcode,
    Docker,
    PackageCaches,
    AppCaches,
    Logs,
    Downloads,
    Trash,
    Dropbox,
    DeviceBackups,
    System,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum ActionKind {
    /// Move `path` to the Trash (or delete it permanently if `permanent_ok`).
    Trash,
    /// Run the whitelisted command identified by the suggestion id.
    Command,
    /// Empty the user's Trash.
    EmptyTrash,
    /// We cannot act; show it in Finder (e.g. Dropbox "Make online-only").
    Reveal,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub id: String,
    pub category: Category,
    pub title: String,
    pub detail: String,
    pub path: Option<String>,
    pub bytes: u64,
    pub risk: Risk,
    pub action: ActionKind,
    pub permanent_ok: bool,
    pub modified: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub bytes: u64,
    pub modified: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct DirNode {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub files: u64,
    pub children: Vec<DirNode>,
    /// Files directly in this folder (not in sub-folders).
    #[serde(default)]
    pub own_bytes: u64,
    #[serde(default)]
    pub own_files: u64,
    /// `children` lists every sub-folder (not pruned, not inside a classified folder).
    #[serde(default)]
    pub complete: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub root: String,
    pub total_bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub errors: u64,
    pub duration_ms: u64,
    pub finished_at: i64,
    pub large_files: Vec<FileEntry>,
    pub tree: DirNode,
    pub suggestions: Vec<Suggestion>,
    /// FSEvents id taken when this scan started: the next scan asks what changed since.
    #[serde(default)]
    pub event_id: u64,
    /// Options that shape the result; an incremental scan needs the same ones.
    #[serde(default)]
    pub opts_sig: String,
    /// When the last full (non-incremental) scan finished.
    #[serde(default)]
    pub full_at: i64,
    /// Folders re-read by an incremental scan; None for a full scan.
    #[serde(default)]
    pub updated_units: Option<u32>,
    /// Scanned without Full Disk Access: the Trash, Mail and some app data were invisible.
    #[serde(default)]
    pub no_access: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub errors: u64,
    pub elapsed_ms: u64,
    /// Directory being read right now (sampled).
    pub current: String,
    /// Running size of each top-level folder, largest first.
    pub tops: Vec<TopProgress>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TopProgress {
    pub name: String,
    pub bytes: u64,
}

/// Emitted while the Trash is emptied. `measuring` is true during the first pass that sizes it.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrashProgress {
    pub measuring: bool,
    pub files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActionReport {
    pub done: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub freed_bytes: u64,
}
