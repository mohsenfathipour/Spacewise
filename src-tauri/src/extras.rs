//! Suggestions that need more than a path rule: iPhone/iPad backups, Time Machine local
//! snapshots (macOS) and the Recycle Bin (Windows: it lives outside the home folder).

use crate::actions::size_of;
use crate::model::{ActionKind, Category, Risk, Suggestion};
#[cfg(target_os = "macos")]
use crate::util::run;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::time::Duration;

/// Everything this module suggests on the current OS.
pub fn suggestions(home: &Path) -> Vec<Suggestion> {
    #[allow(unused_mut)]
    let mut v = device_backups(home);
    #[cfg(target_os = "macos")]
    v.extend(time_machine_snapshots());
    #[cfg(windows)]
    v.extend(recycle_bin());
    v
}

/// Where Finder (macOS) or iTunes / Apple Devices (Windows) keep local device backups.
fn backup_dirs(home: &Path) -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        vec![home.join("Library/Application Support/MobileSync/Backup")]
    } else if cfg!(windows) {
        vec![
            home.join("AppData").join("Roaming").join("Apple Computer").join("MobileSync").join("Backup"),
            home.join("Apple").join("MobileSync").join("Backup"),
        ]
    } else {
        vec![]
    }
}

/// Local iPhone/iPad backups. On macOS reading them needs Full Disk Access.
pub fn device_backups(home: &Path) -> Vec<Suggestion> {
    let mut v = Vec::new();
    for dir in backup_dirs(home) {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        v.extend(backups_in(rd));
    }
    v
}

fn backups_in(rd: std::fs::ReadDir) -> Vec<Suggestion> {
    let mut v = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let info: Option<plist::Dictionary> = plist::from_file(p.join("Info.plist")).ok();
        let s = |k: &str| info.as_ref().and_then(|d| d.get(k)).and_then(|x| x.as_string()).map(str::to_string);
        let name = s("Device Name").or_else(|| s("Display Name")).unwrap_or_else(|| "Unknown device".into());
        let product = s("Product Name").or_else(|| s("Product Type")).unwrap_or_default();
        let last = info
            .as_ref()
            .and_then(|d| d.get("Last Backup Date"))
            .and_then(|x| x.as_date())
            .map(|d| std::time::SystemTime::from(d))
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        let bytes = size_of(&p);
        if bytes < 50_000_000 {
            continue;
        }
        let age = last.map(|t| (crate::rules::now() - t) / 86_400);
        let path = p.display().to_string();
        v.push(Suggestion {
            id: path.clone(),
            category: Category::DeviceBackups,
            title: format!("{name}{}", if product.is_empty() { String::new() } else { format!(" · {product}") }),
            detail: match age {
                Some(a) => format!("Backup from {a} days ago. Keep it unless the device backs up to iCloud or you have a newer backup."),
                None => "Local device backup. Keep it unless the device backs up to iCloud or you have a newer backup.".into(),
            },
            path: Some(path),
            bytes,
            risk: if age.map_or(false, |a| a > 180) { Risk::Review } else { Risk::Careful },
            action: ActionKind::Trash,
            permanent_ok: false,
            modified: last,
        });
    }
    v
}

#[cfg(windows)]
fn recycle_bin() -> Vec<Suggestion> {
    let Ok(items) = trash::os_limited::list() else { return vec![] };
    let bytes: u64 = items.iter().map(crate::actions::recycled_size).sum();
    if items.is_empty() || bytes == 0 {
        return vec![];
    }
    vec![Suggestion {
        id: "recycle-bin".into(),
        category: Category::Trash,
        title: "Recycle Bin".into(),
        detail: format!("{} items you already deleted. Space is only freed once the Recycle Bin is emptied.", items.len()),
        path: None,
        bytes,
        risk: Risk::Review,
        action: ActionKind::EmptyTrash,
        permanent_ok: false,
        modified: None,
    }]
}

/// Local snapshots on the startup volume. macOS counts their space as purgeable and does
/// not report a size, so the suggestion carries 0 bytes and says so.
#[cfg(target_os = "macos")]
pub fn time_machine_snapshots() -> Vec<Suggestion> {
    let Ok(out) = run("/usr/bin/tmutil", &["listlocalsnapshots", "/"], Duration::from_secs(20)) else {
        return vec![];
    };
    let n = out.lines().filter(|l| l.contains("com.apple.TimeMachine")).count();
    if n == 0 {
        return vec![];
    }
    vec![Suggestion {
        id: "tm:snapshots".into(),
        category: Category::System,
        title: format!("Time Machine local snapshots ({n})"),
        detail: "Hourly snapshots kept on this disk until a backup drive is connected. macOS frees them on its own when space runs low; deleting asks for your password.".into(),
        path: None,
        bytes: 0,
        risk: Risk::Review,
        action: ActionKind::Command,
        permanent_ok: false,
        modified: None,
    }]
}

#[cfg(target_os = "macos")]
pub fn delete_time_machine_snapshots() -> Result<(), String> {
    run(
        "/usr/bin/osascript",
        &["-e", "do shell script \"/usr/bin/tmutil deletelocalsnapshots /\" with administrator privileges"],
        Duration::from_secs(300),
    )
    .map(|_| ())
}
