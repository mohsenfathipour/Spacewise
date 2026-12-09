//! Windows: installed programs from the registry's Uninstall keys, plus Microsoft Store
//! apps. Programs are removed by running their own uninstaller; leftovers in AppData go
//! to the Recycle Bin.

use super::{AppInfo, Leftover};
use crate::actions::friendly;
use crate::fsmeta::size_of;
use crate::model::ActionReport;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use winreg::enums::*;
use winreg::RegKey;

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

/// Where an entry lives: (hive name, hive, registry view flag).
const VIEWS: &[(&str, HKEY, u32)] = &[
    ("HKLM64", HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
    ("HKLM32", HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
    ("HKCU", HKEY_CURRENT_USER, 0),
];

use winreg::HKEY;

struct Entry {
    id: String,
    name: String,
    version: String,
    publisher: String,
    location: Option<PathBuf>,
    estimated: u64,
    uninstall: String,
    machine: bool,
}

fn open(view: &str, sub: &str) -> Option<RegKey> {
    let (_, hive, flag) = VIEWS.iter().find(|v| v.0 == view)?;
    RegKey::predef(*hive).open_subkey_with_flags(format!(r"{UNINSTALL}\{sub}"), KEY_READ | flag).ok()
}

fn entries() -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for (view, hive, flag) in VIEWS {
        let Ok(root) = RegKey::predef(*hive).open_subkey_with_flags(UNINSTALL, KEY_READ | flag) else { continue };
        for sub in root.enum_keys().flatten() {
            let Ok(k) = root.open_subkey_with_flags(&sub, KEY_READ | flag) else { continue };
            let s = |n: &str| k.get_value::<String, _>(n).unwrap_or_default().trim().to_string();
            let n = |n: &str| k.get_value::<u32, _>(n).unwrap_or(0);
            let name = s("DisplayName");
            let uninstall = s("UninstallString");
            // Windows components, updates and patches are not apps you remove here.
            if name.is_empty() || uninstall.is_empty() || n("SystemComponent") == 1 || !s("ParentKeyName").is_empty() {
                continue;
            }
            if matches!(s("ReleaseType").as_str(), "Update" | "Hotfix" | "Security Update") {
                continue;
            }
            let location = Some(s("InstallLocation").trim_matches('"').to_string())
                .filter(|l| !l.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir() && p.parent().is_some());
            let e = Entry {
                id: format!("reg:{view}:{sub}"),
                version: s("DisplayVersion"),
                publisher: s("Publisher"),
                estimated: n("EstimatedSize") as u64 * 1024,
                machine: *hive == HKEY_LOCAL_MACHINE,
                name,
                location,
                uninstall,
            };
            // The same program is often listed in both registry views.
            if !out.iter().any(|o| o.name == e.name && o.version == e.version) {
                out.push(e);
            }
        }
    }
    out
}

fn entry(id: &str) -> Option<Entry> {
    entries().into_iter().find(|e| e.id == id)
}

fn still_installed(id: &str) -> bool {
    let mut parts = id.splitn(3, ':');
    let (Some("reg"), Some(view), Some(sub)) = (parts.next(), parts.next(), parts.next()) else { return false };
    open(view, sub).is_some()
}

// ---------- Microsoft Store ----------

struct StoreApp {
    full_name: String,
    family: String,
    name: String,
    version: String,
    location: PathBuf,
}

fn powershell(script: &str, timeout: Duration) -> Result<String, String> {
    crate::util::run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", script], timeout)
}

fn store_apps() -> Vec<StoreApp> {
    // Tab-separated so names with spaces survive.
    let script = "Get-AppxPackage | Where-Object { $_.SignatureKind -eq 'Store' -and -not $_.IsFramework -and -not $_.NonRemovable } | \
        ForEach-Object { \"$($_.PackageFullName)`t$($_.PackageFamilyName)`t$($_.Name)`t$($_.Version)`t$($_.InstallLocation)\" }";
    let Ok(out) = powershell(script, Duration::from_secs(60)) else { return vec![] };
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim().split('\t').collect();
            let [full, family, name, version, loc] = f[..] else { return None };
            Some(StoreApp { full_name: full.into(), family: family.into(), name: name.into(), version: version.into(), location: loc.into() })
        })
        .collect()
}

/// "Microsoft.WindowsCalculator" → "Windows Calculator"; good enough without reading the manifest.
fn store_title(name: &str) -> String {
    let n = name.rsplit('.').next().unwrap_or(name);
    let mut s = String::new();
    for (i, c) in n.chars().enumerate() {
        if i > 0 && c.is_uppercase() && !s.ends_with(' ') {
            s.push(' ');
        }
        s.push(c);
    }
    s
}

// ---------- listing ----------

pub fn list(_home: &Path, _icon_cache: Option<&Path>) -> Vec<AppInfo> {
    let mut apps: Vec<AppInfo> = entries()
        .into_par_iter()
        .map(|e| {
            let bytes = e.location.as_deref().map(size_of).filter(|b| *b > 0).unwrap_or(e.estimated);
            AppInfo {
                path: e.id.clone(),
                bundle_id: e.publisher.clone(),
                name: e.name,
                version: e.version,
                bytes,
                last_used: None,
                app_store: false,
                needs_admin: e.machine,
                icon: None,
                source: if e.machine { "Installed for all users".into() } else { "Installed for you".into() },
                location: e.location.map(|p| p.display().to_string()),
            }
        })
        .collect();
    apps.extend(store_apps().into_par_iter().map(|a| AppInfo {
        path: format!("appx:{}", a.full_name),
        name: store_title(&a.name),
        bundle_id: a.family,
        version: a.version,
        bytes: size_of(&a.location),
        last_used: None,
        app_store: true,
        needs_admin: false,
        icon: None,
        source: "Microsoft Store".into(),
        location: Some(a.location.display().to_string()),
    }).collect::<Vec<_>>());
    apps.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    apps
}

// ---------- leftovers ----------

fn names_for(e: &Entry) -> Vec<String> {
    let mut names = vec![e.name.clone()];
    // "7-Zip 24.08 (x64)" → "7-Zip"
    let short: String = e.name.split_whitespace().take_while(|w| !w.starts_with(|c: char| c.is_ascii_digit() || c == '(')).collect::<Vec<_>>().join(" ");
    names.push(short);
    if let Some(n) = e.location.as_ref().and_then(|l| l.file_name()) {
        names.push(n.to_string_lossy().into_owned());
    }
    let mut names: Vec<String> = names.into_iter().map(|n| n.to_lowercase()).filter(|n| n.len() >= 3).collect();
    names.sort();
    names.dedup();
    names
}

/// Folders named exactly like the program, in AppData (directly or under the publisher).
fn leftovers(home: &Path, e: &Entry) -> Vec<Leftover> {
    let names = names_for(e);
    let publisher = e.publisher.to_lowercase();
    let mut out: Vec<Leftover> = Vec::new();
    let mut add = |p: PathBuf, kind: &str| {
        if std::fs::symlink_metadata(&p).map_or(true, |m| crate::fsmeta::is_link(&m)) || out.iter().any(|o| Path::new(&o.path) == p) {
            return;
        }
        if e.location.as_deref().map_or(false, |l| p.starts_with(l) || l.starts_with(&p)) {
            return; // the program folder itself: its uninstaller deals with it
        }
        out.push(Leftover { path: p.display().to_string(), kind: kind.into(), bytes: size_of(&p), default_on: true });
    };
    for (rel, kind) in [("AppData/Roaming", "App data"), ("AppData/Local", "Local data and cache"), ("AppData/LocalLow", "Local data")] {
        let base = crate::fsmeta::under(home, rel);
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        for x in rd.flatten() {
            let n = x.file_name().to_string_lossy().to_lowercase();
            if names.contains(&n) {
                add(x.path(), kind);
            } else if publisher.len() >= 3 && (n == publisher || publisher.starts_with(&format!("{n} "))) {
                // AppData/Roaming/<Publisher>/<Program>
                let Ok(inner) = std::fs::read_dir(x.path()) else { continue };
                for y in inner.flatten() {
                    if names.contains(&y.file_name().to_string_lossy().to_lowercase()) {
                        add(y.path(), kind);
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

pub fn leftovers_for(home: &Path, id: &str) -> Result<Vec<Leftover>, String> {
    if id.starts_with("appx:") {
        return Ok(vec![]); // Windows removes a Store app's data with it
    }
    let e = entry(id).ok_or("this program is no longer installed")?;
    Ok(leftovers(home, &e))
}

pub fn reveal_roots(_home: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(p) = std::env::var_os(var) {
            v.push(PathBuf::from(p));
        }
    }
    v
}

// ---------- removal ----------

/// Split an UninstallString into program and arguments: `"C:\x\unins.exe" /S` or
/// `C:\x\unins.exe /S` or `MsiExec.exe /X{GUID}`.
fn split_command(s: &str) -> (String, String) {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
    }
    let lower = s.to_ascii_lowercase();
    if let Some(i) = lower.find(".exe") {
        let end = i + 4;
        return (s[..end].to_string(), s[end..].trim().to_string());
    }
    match s.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.trim().to_string()),
        None => (s.to_string(), String::new()),
    }
}

/// Run the program's own uninstaller and wait until its registry entry is gone.
fn run_uninstaller(e: &Entry) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let (exe, args) = split_command(&e.uninstall);
    let mut cmd = Command::new(&exe);
    cmd.raw_arg(&args);
    if let Some(dir) = Path::new(&exe).parent().filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    let status = cmd.status().map_err(|err| format!("couldn't start the uninstaller: {}", friendly(err.to_string())))?;
    // Many uninstallers copy themselves to Temp and exit at once, so watch the registry.
    let deadline = Instant::now() + Duration::from_secs(600);
    while still_installed(&e.id) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
    }
    if still_installed(&e.id) {
        return Err(if status.success() {
            "the uninstaller didn't finish (cancelled?)".into()
        } else {
            format!("the uninstaller stopped (exit code {})", status.code().unwrap_or(-1))
        });
    }
    Ok(())
}

fn remove_one(id: &str) -> Result<(), String> {
    if let Some(full) = id.strip_prefix("appx:") {
        if full.contains(['\'', '"', '`', ';', '$']) {
            return Err("unexpected package name".into());
        }
        powershell(&format!("Remove-AppxPackage -Package '{full}'"), Duration::from_secs(300))?;
        return Ok(());
    }
    let e = entry(id).ok_or("this program is no longer installed")?;
    run_uninstaller(&e)
}

pub fn remove(_home: &Path, ids: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    for id in ids {
        match remove_one(id) {
            Ok(()) => r.done.push(id.clone()),
            Err(e) => r.failed.push((id.clone(), e)),
        }
    }
    r
}

/// Uninstall, then move the chosen leftovers to the Recycle Bin. Leftovers are re-derived
/// first so only folders that belong to this program can go.
pub fn uninstall(home: &Path, id: &str, chosen: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    let valid: std::collections::HashSet<String> = match leftovers_for(home, id) {
        Ok(l) => l.into_iter().map(|l| l.path).collect(),
        Err(e) => {
            r.failed.push((id.into(), e));
            return r;
        }
    };
    let mut ok = Vec::new();
    for c in chosen {
        if valid.contains(c) {
            ok.push(c.clone());
        } else {
            r.failed.push((c.clone(), "not a leftover of this program".into()));
        }
    }
    if let Err(e) = remove_one(id) {
        r.failed.push((id.into(), e));
        return r; // keep the program's data if it is still installed
    }
    r.done.push(id.into());
    let t = crate::actions::trash(home, &ok);
    r.done.extend(t.done);
    r.failed.extend(t.failed);
    r
}

#[cfg(test)]
mod tests {
    #[test]
    fn splits_uninstall_strings() {
        use super::split_command as s;
        assert_eq!(s(r#""C:\Program Files\X\unins000.exe" /S"#), (r"C:\Program Files\X\unins000.exe".into(), "/S".into()));
        assert_eq!(s("MsiExec.exe /X{1234}"), ("MsiExec.exe".into(), "/X{1234}".into()));
        assert_eq!(s(r"C:\Program Files\Y\uninstall.exe --x"), (r"C:\Program Files\Y\uninstall.exe".into(), "--x".into()));
    }
}
