//! What the scanner recognises, and how each finding becomes a suggestion.

use crate::model::{ActionKind, Category, Risk, Suggestion};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use crate::fsmeta::{mtime_of, tilde, under};

pub struct Known {
    pub rel: &'static str,
    pub category: Category,
    pub title: &'static str,
    pub detail: &'static str,
    pub risk: Risk,
    pub permanent_ok: bool,
}

const fn k(
    rel: &'static str,
    category: Category,
    title: &'static str,
    detail: &'static str,
    risk: Risk,
    permanent_ok: bool,
) -> Known {
    Known { rel, category, title, detail, risk, permanent_ok }
}

use Category::*;
use Risk::*;

/// Locations every platform shares (tools that use the same folder everywhere).
const COMMON: &[Known] = &[
    k(".cargo/registry/cache", PackageCaches, "Cargo crate archives", "Downloaded .crate files. Fetched again by the next build.", Safe, true),
    k(".cargo/registry/src", PackageCaches, "Cargo crate sources", "Unpacked crate sources. Re-extracted from archives or the registry.", Safe, true),
    k(".cargo/git/checkouts", PackageCaches, "Cargo git checkouts", "Git dependencies checked out by Cargo. Re-cloned when needed.", Safe, true),
    k(".gradle/caches", PackageCaches, "Gradle caches", "Downloaded dependencies and build caches. Rebuilt by the next Gradle build.", Safe, true),
    k(".gradle/wrapper/dists", PackageCaches, "Gradle distributions", "Gradle versions the wrapper downloaded. Fetched again per project.", Review, true),
    k(".m2/repository", PackageCaches, "Maven repository", "Downloaded Maven artifacts. Fetched again, unless you installed local-only artifacts here.", Review, true),
    k(".cache/huggingface", PackageCaches, "Hugging Face cache", "Downloaded models and datasets. Re-downloading large models can take a while.", Review, false),
];

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    pub const KNOWN: &[Known] = &[
        k("Library/Developer/Xcode/DerivedData", Xcode, "Xcode DerivedData", "Build intermediates and indexes. Xcode rebuilds them on the next build.", Safe, true),
        k("Library/Developer/Xcode/iOS DeviceSupport", Xcode, "iOS DeviceSupport", "Debug symbols for devices you once connected. Downloaded again when the device reconnects.", Safe, true),
        k("Library/Developer/Xcode/watchOS DeviceSupport", Xcode, "watchOS DeviceSupport", "Debug symbols for watches you once connected. Downloaded again when needed.", Safe, true),
        k("Library/Developer/Xcode/Archives", Xcode, "Xcode Archives", "Archived app builds. Keep the ones you may need to symbolicate crashes or resubmit.", Careful, false),
        k("Library/Developer/CoreSimulator/Caches", Xcode, "Simulator caches", "Dyld and runtime caches for iOS simulators. Rebuilt on next launch.", Safe, true),
        k("Library/Caches/Homebrew", PackageCaches, "Homebrew downloads", "Downloaded bottles and source archives. Same as `brew cleanup --prune=all`.", Safe, true),
        k(".npm/_cacache", PackageCaches, "npm cache", "Packages npm downloaded. Fetched again by the next install.", Safe, true),
        k("Library/Caches/Yarn", PackageCaches, "Yarn cache", "Packages Yarn downloaded. Fetched again by the next install.", Safe, true),
        k("Library/Caches/pnpm", PackageCaches, "pnpm cache", "Metadata cache for pnpm. Rebuilt automatically.", Safe, true),
        k("Library/pnpm/store", PackageCaches, "pnpm store", "Projects hard-link packages from here. Removing it means re-running `pnpm install` in each project.", Review, true),
        k("Library/Caches/pip", PackageCaches, "pip cache", "Wheels pip downloaded. Fetched again when needed.", Safe, true),
        k(".cache/pip", PackageCaches, "pip cache", "Wheels pip downloaded. Fetched again when needed.", Safe, true),
        k(".cache/uv", PackageCaches, "uv cache", "Python packages uv downloaded. Same as `uv cache clean`.", Safe, true),
        k("Library/Caches/pypoetry", PackageCaches, "Poetry cache", "Packages and virtualenvs cached by Poetry.", Review, true),
        k("Library/Caches/go-build", PackageCaches, "Go build cache", "Compiled Go packages. Same as `go clean -cache`.", Safe, true),
        k("Library/Caches/composer", PackageCaches, "Composer cache", "Packages and VCS clones Composer downloaded. Same as `composer clear-cache`.", Safe, true),
        k(".composer/cache", PackageCaches, "Composer cache", "Packages Composer downloaded. Same as `composer clear-cache`.", Safe, true),
        k("Library/Caches/CocoaPods", PackageCaches, "CocoaPods cache", "Downloaded pods. Fetched again by `pod install`.", Safe, true),
        k("Library/Caches/ms-playwright", PackageCaches, "Playwright browsers", "Browser builds for Playwright. Reinstall with `npx playwright install`.", Review, true),
        k("Library/Caches/JetBrains", AppCaches, "JetBrains IDE caches", "Indexes and caches of JetBrains IDEs. Rebuilt on next launch (first indexing is slow).", Review, true),
        k("Library/Containers/com.apple.mail/Data/Library/Mail Downloads", AppCaches, "Mail downloads", "Copies of attachments you opened from Mail. Empties the folder; the originals stay in your mailbox.", Safe, true),
        k("Library/Logs", Logs, "User logs", "Application and crash logs. Only useful when debugging an app. Empties the folder; files macOS protects are left in place.", Safe, true),
        k(".Trash", Trash, "Trash", "Files you already deleted. Space is only freed once the Trash is emptied.", Review, false),
    ];
    /// Folders whose children are app caches.
    pub const CACHES: Option<&str> = Some("Library/Caches");
    pub const DROPBOX: Option<&str> = Some("Dropbox");
    /// Top-level folders that never hold projects (no build-output suggestions inside).
    pub const NOT_PROJECTS: &[&str] = &["Library", "Applications"];
    pub const SKIP: &[&str] = &[
        "Library/CloudStorage",     // File Provider placeholders (Dropbox/OneDrive/Drive)
        "Library/Mobile Documents", // iCloud Drive (deleting here deletes in iCloud)
        "Library/Containers/com.apple.Safari/Data/Library/Caches/com.apple.Safari.SafeBrowsing",
    ];
    pub const PROTECTED_TREES: &[&str] = &[
        "Library/CloudStorage", "Library/Mobile Documents", "Library/Containers/com.docker.docker",
        "Library/Group Containers", "Library/Keychains", ".dropbox", ".ssh", ".gnupg",
    ];
    pub const PROTECTED_ROOTS: &[&str] = &[
        "", "Library", "Library/Caches", "Library/Application Support", "Library/Containers",
        "Library/Developer", "Library/Preferences", "Documents", "Desktop", "Downloads", "Dropbox",
        "Movies", "Music", "Pictures", "Applications", ".Trash", ".cargo", ".npm", ".gradle", ".m2", ".cache",
    ];
    /// Folders macOS guards with a "deny delete" ACL: emptied instead of removed.
    pub const CONTENTS_ONLY: &[&str] = &["Library/Logs", "Library/Containers/com.apple.mail/Data/Library/Mail Downloads"];
}

#[cfg(target_os = "linux")]
mod os {
    use super::*;
    pub const KNOWN: &[Known] = &[
        k(".npm/_cacache", PackageCaches, "npm cache", "Packages npm downloaded. Fetched again by the next install.", Safe, true),
        k(".cache/yarn", PackageCaches, "Yarn cache", "Packages Yarn downloaded. Fetched again by the next install.", Safe, true),
        k(".local/share/pnpm/store", PackageCaches, "pnpm store", "Projects hard-link packages from here. Removing it means re-running `pnpm install` in each project.", Review, true),
        k(".cache/pip", PackageCaches, "pip cache", "Wheels pip downloaded. Fetched again when needed.", Safe, true),
        k(".cache/uv", PackageCaches, "uv cache", "Python packages uv downloaded. Same as `uv cache clean`.", Safe, true),
        k(".cache/pypoetry", PackageCaches, "Poetry cache", "Packages and virtualenvs cached by Poetry.", Review, true),
        k(".cache/go-build", PackageCaches, "Go build cache", "Compiled Go packages. Same as `go clean -cache`.", Safe, true),
        k(".cache/composer", PackageCaches, "Composer cache", "Packages Composer downloaded. Same as `composer clear-cache`.", Safe, true),
        k(".cache/ms-playwright", PackageCaches, "Playwright browsers", "Browser builds for Playwright. Reinstall with `npx playwright install`.", Review, true),
        k(".cache/JetBrains", AppCaches, "JetBrains IDE caches", "Indexes and caches of JetBrains IDEs. Rebuilt on next launch (first indexing is slow).", Review, true),
        k(".cache/thumbnails", AppCaches, "Thumbnails", "Previews your file manager made. Recreated when you browse folders again.", Safe, true),
        k(".local/share/Trash", Trash, "Trash", "Files you already deleted. Space is only freed once the Trash is emptied.", Review, false),
    ];
    pub const CACHES: Option<&str> = Some(".cache");
    /// Dropbox for Linux has no online-only files, so it gets no Dropbox suggestions.
    pub const DROPBOX: Option<&str> = None;
    pub const NOT_PROJECTS: &[&str] = &["snap"];
    pub const SKIP: &[&str] = &[".gvfs", ".cache/doc"]; // FUSE mounts
    pub const PROTECTED_TREES: &[&str] = &[".dropbox", ".dropbox-dist", ".ssh", ".gnupg", ".pki", ".local/share/keyrings", ".mozilla", ".thunderbird"];
    pub const PROTECTED_ROOTS: &[&str] = &[
        "", ".cache", ".config", ".local", ".local/share", ".local/state", ".local/share/Trash",
        "Documents", "Desktop", "Downloads", "Dropbox", "Music", "Pictures", "Videos", "snap",
        ".cargo", ".npm", ".gradle", ".m2",
    ];
    pub const CONTENTS_ONLY: &[&str] = &[];
}

#[cfg(windows)]
mod os {
    use super::*;
    pub const KNOWN: &[Known] = &[
        k("AppData/Local/Temp", AppCaches, "Temporary files", "Files apps and installers left behind. Empties the folder; files in use are left in place.", Safe, true),
        k("AppData/Local/npm-cache", PackageCaches, "npm cache", "Packages npm downloaded. Fetched again by the next install.", Safe, true),
        k("AppData/Local/Yarn/Cache", PackageCaches, "Yarn cache", "Packages Yarn downloaded. Fetched again by the next install.", Safe, true),
        k("AppData/Local/pnpm/store", PackageCaches, "pnpm store", "Projects hard-link packages from here. Removing it means re-running `pnpm install` in each project.", Review, true),
        k("AppData/Local/pip/cache", PackageCaches, "pip cache", "Wheels pip downloaded. Fetched again when needed.", Safe, true),
        k("AppData/Local/uv/cache", PackageCaches, "uv cache", "Python packages uv downloaded. Same as `uv cache clean`.", Safe, true),
        k("AppData/Local/pypoetry/Cache", PackageCaches, "Poetry cache", "Packages and virtualenvs cached by Poetry.", Review, true),
        k("AppData/Local/go-build", PackageCaches, "Go build cache", "Compiled Go packages. Same as `go clean -cache`.", Safe, true),
        k("AppData/Local/Composer", PackageCaches, "Composer cache", "Packages Composer downloaded. Same as `composer clear-cache`.", Safe, true),
        k("AppData/Local/ms-playwright", PackageCaches, "Playwright browsers", "Browser builds for Playwright. Reinstall with `npx playwright install`.", Review, true),
        k("AppData/Local/NuGet/v3-cache", PackageCaches, "NuGet HTTP cache", "Package metadata NuGet downloaded. Same as `dotnet nuget locals http-cache --clear`.", Safe, true),
        k(".nuget/packages", PackageCaches, "NuGet packages", "Every NuGet package version your projects restored. Restored again by the next build.", Review, true),
        k("AppData/Local/JetBrains", AppCaches, "JetBrains IDE caches", "Indexes and caches of JetBrains IDEs. Rebuilt on next launch (first indexing is slow).", Review, true),
        k("AppData/Local/CrashDumps", Logs, "Crash dumps", "Memory dumps from apps that crashed. Only useful when debugging those crashes.", Safe, true),
    ];
    /// AppData\Local mixes caches with real app data, so only the known entries above are suggested.
    pub const CACHES: Option<&str> = None;
    pub const DROPBOX: Option<&str> = Some("Dropbox");
    pub const NOT_PROJECTS: &[&str] = &["AppData"];
    pub const SKIP: &[&str] = &["iCloudDrive", "AppData/Local/Packages", "AppData/Local/Docker/wsl"];
    pub const PROTECTED_TREES: &[&str] = &[
        "iCloudDrive", "AppData/Local/Packages", "AppData/Local/Docker", "AppData/Local/Microsoft",
        "AppData/Roaming/Microsoft", "AppData/Roaming/Dropbox", "AppData/Local/Dropbox", ".ssh", ".gnupg",
    ];
    pub const PROTECTED_ROOTS: &[&str] = &[
        "", "AppData", "AppData/Local", "AppData/Roaming", "AppData/LocalLow", "Documents", "Desktop", "Downloads",
        "Dropbox", "Music", "Pictures", "Videos", "Favorites", "Contacts", "Links", "Saved Games", "Searches",
        ".cargo", ".gradle", ".m2", ".cache", ".nuget",
    ];
    pub const CONTENTS_ONLY: &[&str] = &["AppData/Local/Temp"];
}

pub use os::{CACHES, CONTENTS_ONLY, DROPBOX, NOT_PROJECTS, PROTECTED_ROOTS, PROTECTED_TREES, SKIP};

/// Every known location for this platform: the shared ones, then the OS-specific ones.
pub fn known() -> &'static [&'static Known] {
    static ALL: std::sync::OnceLock<Vec<&'static Known>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| COMMON.iter().chain(os::KNOWN.iter()).collect())
}

/// Cloud-synced folders where deleting a file deletes it everywhere. OneDrive's folder
/// is named after the account ("OneDrive", "OneDrive - Company"), so it's matched by prefix.
pub fn is_cloud_folder(rel: &Path) -> bool {
    let Some(first) = rel.components().next().and_then(|c| c.as_os_str().to_str()) else { return false };
    cfg!(windows) && first.starts_with("OneDrive")
}

/// Why `rel` (relative to home) may not be removed, if it may not.
pub fn protected(rel: &Path) -> Option<&'static str> {
    let as_path = |r: &str| r.split('/').filter(|s| !s.is_empty()).collect::<PathBuf>();
    if PROTECTED_ROOTS.iter().any(|r| as_path(r) == rel) {
        return Some("protected folder");
    }
    if is_cloud_folder(rel) || PROTECTED_TREES.iter().any(|t| rel.starts_with(as_path(t))) {
        return Some("protected location (cloud storage, Docker data or credentials)");
    }
    None
}

#[derive(Clone, Debug)]
pub enum HitKind {
    Known(usize),
    CacheChild,
    Artifact { label: &'static str, regen: &'static str, risky: bool },
    Installer,
    DropboxFile,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub kind: HitKind,
    pub bytes: u64,
}

pub struct Rules {
    pub home: PathBuf,
    known: HashMap<PathBuf, usize>,
    pub skip: Vec<PathBuf>,
    pub caches: Option<PathBuf>,
    pub downloads: PathBuf,
    pub dropbox: Option<PathBuf>,
}

impl Rules {
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            known: known().iter().enumerate().map(|(i, k)| (under(home, k.rel), i)).collect(),
            skip: SKIP.iter().map(|s| under(home, s)).collect(),
            caches: CACHES.map(|c| under(home, c)),
            downloads: home.join("Downloads"),
            dropbox: DROPBOX.map(|d| under(home, d)),
        }
    }

    pub fn is_skipped(&self, p: &Path) -> bool {
        self.skip.iter().any(|s| s == p) || p.strip_prefix(&self.home).map_or(false, |r| r.components().count() == 1 && is_cloud_folder(r))
    }

    /// Classify a directory before descending into it.
    pub fn classify_dir(&self, path: &Path, parent: &Path) -> Option<HitKind> {
        if let Some(&i) = self.known.get(path) {
            return Some(HitKind::Known(i));
        }
        if self.caches.as_deref() == Some(parent) {
            return Some(HitKind::CacheChild);
        }
        // Build artifacts only in ordinary project folders: never inside ~/Library,
        // hidden tool dirs (~/.vscode/extensions, ~/.nvm, global npm installs …) or a node_modules tree.
        let rel = path.strip_prefix(&self.home).ok()?;
        let first = rel.components().next()?.as_os_str().to_str()?;
        if first.starts_with('.') || NOT_PROJECTS.contains(&first) {
            return None;
        }
        if rel.parent()?.components().any(|c| c.as_os_str() == "node_modules") {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        let has = |f: &str| parent.join(f).exists();
        let art = |label, regen, risky| Some(HitKind::Artifact { label, regen, risky });
        match name {
            "node_modules" if has("package.json") => art("node_modules", "npm/pnpm/yarn install", false),
            "target" if has("Cargo.toml") => art("Rust target/", "cargo build", false),
            "target" if has("pom.xml") => art("Maven target/", "mvn package", false),
            ".venv" | "venv" | "env" if path.join("pyvenv.cfg").exists() => art("Python virtualenv", "re-creating the venv and reinstalling requirements", false),
            ".next" | ".nuxt" | ".turbo" | ".parcel-cache" | ".svelte-kit" | ".angular"
                if has("package.json") => art("JS build cache", "the next dev/build run", false),
            ".gradle" if has("settings.gradle") || has("settings.gradle.kts") || has("build.gradle") || has("build.gradle.kts") => art("Gradle project cache", "the next Gradle build", false),
            "build" if has("build.gradle") || has("build.gradle.kts") => art("Gradle build/", "the next Gradle build", false),
            "build" | ".dart_tool" if has("pubspec.yaml") => art("Flutter build", "flutter build / pub get", false),
            "Pods" if has("Podfile") => art("CocoaPods Pods/", "pod install", false),
            "dist" | "build" if has("package.json") => art("JS build output", "the project's build script", true),
            _ => None,
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn mtime(p: &Path) -> i64 {
    std::fs::symlink_metadata(p).map(|m| mtime_of(&m)).unwrap_or(0)
}

/// When a project was last touched: newest mtime among the project dir and its
/// top-level entries, ignoring the artifact dirs themselves (they change on every build).
fn project_last_touched(project: &Path) -> i64 {
    let ignore = ["node_modules", "target", "build", "dist", ".next", ".turbo", ".gradle", "Pods", ".venv", "venv", ".DS_Store"];
    let mut newest = 0;
    if let Ok(rd) = std::fs::read_dir(project) {
        for e in rd.flatten() {
            if ignore.iter().any(|n| e.file_name() == *n) {
                continue;
            }
            if let Ok(m) = e.metadata() {
                newest = newest.max(mtime_of(&m));
            }
        }
    }
    newest
}

fn days_ago(t: i64) -> i64 {
    ((now() - t) / 86_400).max(0)
}

pub struct SuggestOpts {
    pub stale_days: u64,
    pub min_bytes: u64,
}

pub fn suggestions(hits: Vec<Hit>, home: &Path, o: &SuggestOpts) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let rel = |p: &Path| tilde(home, p);

    for h in hits {
        if h.bytes < o.min_bytes {
            continue;
        }
        let path = h.path.display().to_string();
        let modified = Some(mtime(&h.path));
        let s = match h.kind {
            HitKind::Known(i) => {
                let k = known()[i];
                let action = if k.category == Trash { ActionKind::EmptyTrash } else { ActionKind::Trash };
                Suggestion {
                    id: path.clone(), category: k.category, title: k.title.into(), detail: k.detail.into(),
                    path: Some(path), bytes: h.bytes, risk: k.risk, action, permanent_ok: k.permanent_ok, modified,
                }
            }
            HitKind::CacheChild => {
                let name = h.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Suggestion {
                    id: path.clone(), category: AppCaches, title: name,
                    detail: "App cache. Apps recreate their caches; quit the app first so it isn't using them.".into(),
                    path: Some(path), bytes: h.bytes, risk: Review, action: ActionKind::Trash, permanent_ok: true, modified,
                }
            }
            HitKind::Artifact { label, regen, risky } => {
                let project = h.path.parent().unwrap_or(home);
                let touched = project_last_touched(project);
                let age = days_ago(touched);
                let stale = age as u64 >= o.stale_days;
                let risk = if risky { Review } else if stale { Safe } else { Review };
                let pname = project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Suggestion {
                    id: path.clone(), category: BuildArtifacts, title: format!("{pname} · {label}"),
                    detail: format!(
                        "{} {}. Recreated by {regen}.",
                        if stale { "Project untouched for" } else { "Project active" },
                        if stale { format!("{age} days") } else { format!("{age} days ago") },
                    ),
                    path: Some(path), bytes: h.bytes, risk, action: ActionKind::Trash, permanent_ok: !risky, modified: Some(touched),
                }
            }
            HitKind::Installer => {
                let name = h.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let age = days_ago(modified.unwrap_or(0));
                Suggestion {
                    id: path.clone(), category: Downloads, title: name,
                    detail: format!("Installer or archive downloaded {age} days ago. Usually not needed after installing or extracting."),
                    path: Some(path), bytes: h.bytes, risk: Review, action: ActionKind::Trash, permanent_ok: false, modified,
                }
            }
            HitKind::DropboxFile => {
                let age = days_ago(modified.unwrap_or(0));
                Suggestion {
                    id: path.clone(), category: Dropbox, title: rel(&h.path),
                    detail: format!("Not modified for {age} days. In {}: right-click → Make online-only. It stays in Dropbox and downloads when opened.", crate::platform::FILE_MANAGER),
                    path: Some(path), bytes: h.bytes, risk: Safe, action: ActionKind::Reveal, permanent_ok: false, modified,
                }
            }
        };
        out.push(s);
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

pub fn is_installer(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".dmg", ".pkg", ".zip", ".iso", ".xip", ".tar.gz", ".tgz", ".rar", ".7z", ".mpkg", ".exe", ".msi", ".msix", ".deb", ".rpm", ".appimage"]
        .iter()
        .any(|e| n.ends_with(e))
}
