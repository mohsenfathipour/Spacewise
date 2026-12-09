//! Suggestions that need more than a path rule: iPhone/iPad backups and Time Machine local snapshots.

use crate::actions::size_of;
use crate::model::{ActionKind, Category, Risk, Suggestion};
use crate::util::run;
use std::path::Path;
use std::time::Duration;

/// Local iPhone/iPad backups made by Finder. Reading them needs Full Disk Access.
pub fn device_backups(home: &Path) -> Vec<Suggestion> {
    let dir = home.join("Library/Application Support/MobileSync/Backup");
    let Ok(rd) = std::fs::read_dir(&dir) else { return vec![] };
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

/// Local snapshots on the startup volume. macOS counts their space as purgeable and does
/// not report a size, so the suggestion carries 0 bytes and says so.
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

pub fn delete_time_machine_snapshots() -> Result<(), String> {
    run(
        "/usr/bin/osascript",
        &["-e", "do shell script \"/usr/bin/tmutil deletelocalsnapshots /\" with administrator privileges"],
        Duration::from_secs(300),
    )
    .map(|_| ())
}
