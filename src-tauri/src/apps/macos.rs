//! macOS: app bundles in /Applications and ~/Applications, leftovers in ~/Library.

use super::{base64, AppInfo, Leftover};
use crate::actions::friendly;
use crate::fsmeta::{meta, size_of};
use crate::model::ActionReport;
use crate::util::run;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn app_dirs(home: &Path) -> Vec<PathBuf> {
    vec![PathBuf::from("/Applications"), home.join("Applications")]
}

fn bundles(home: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for dir in app_dirs(home) {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
            if md.is_dir() && p.extension().map_or(false, |x| x == "app") {
                v.push(p);
            } else if md.is_dir() && !p.file_name().map_or(true, |n| n.to_string_lossy().starts_with('.')) {
                // one level of folders, e.g. /Applications/Utilities or vendor folders
                if let Ok(rd2) = std::fs::read_dir(&p) {
                    for e2 in rd2.flatten() {
                        let p2 = e2.path();
                        let is_app = std::fs::symlink_metadata(&p2).map_or(false, |m| m.is_dir());
                        if is_app && p2.extension().map_or(false, |x| x == "app") {
                            v.push(p2);
                        }
                    }
                }
            }
        }
    }
    v
}

fn info(p: &Path) -> (String, String, String) {
    let plist: Option<plist::Dictionary> = plist::from_file(p.join("Contents/Info.plist")).ok();
    let get = |k: &str| {
        plist.as_ref().and_then(|d| d.get(k)).and_then(|v| v.as_string()).unwrap_or("").to_string()
    };
    let name = [get("CFBundleDisplayName"), get("CFBundleName")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    (name, get("CFBundleIdentifier"), get("CFBundleShortVersionString"))
}

/// Spotlight last-used dates for many bundles in one `mdls` call.
fn last_used(paths: &[PathBuf]) -> Vec<Option<i64>> {
    let mut out = vec![None; paths.len()];
    for (chunk_i, chunk) in paths.chunks(200).enumerate() {
        let mut args: Vec<&str> = vec!["-raw", "-name", "kMDItemLastUsedDate"];
        let strs: Vec<String> = chunk.iter().map(|p| p.display().to_string()).collect();
        args.extend(strs.iter().map(String::as_str));
        let Ok(s) = run("/usr/bin/mdls", &args, Duration::from_secs(30)) else { continue };
        for (i, v) in s.split('\0').enumerate().take(chunk.len()) {
            out[chunk_i * 200 + i] = parse_md_date(v.trim());
        }
    }
    out
}

/// "2026-11-30 09:12:44 +0000" → unix seconds
fn parse_md_date(s: &str) -> Option<i64> {
    if s.len() < 19 || s.starts_with('(') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + se)
}

fn icon(app: &Path, bundle_id: &str, cache: &Path) -> Option<String> {
    let plist: Option<plist::Dictionary> = plist::from_file(app.join("Contents/Info.plist")).ok();
    let res = app.join("Contents/Resources");
    let named = plist.as_ref().and_then(|d| d.get("CFBundleIconFile")).and_then(|v| v.as_string()).map(|n| {
        if n.ends_with(".icns") { res.join(n) } else { res.join(format!("{n}.icns")) }
    });
    let src = named.filter(|p| p.exists()).or_else(|| Some(res.join("AppIcon.icns")).filter(|p| p.exists()))?;
    let key: String = bundle_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' }).collect();
    let out = cache.join(format!("{key}.png"));
    let fresh = match (std::fs::metadata(&out), std::fs::metadata(&src)) {
        (Ok(o), Ok(s)) => o.modified().ok() >= s.modified().ok(),
        _ => false,
    };
    if !fresh {
        std::fs::create_dir_all(cache).ok()?;
        let (s, o) = (src.display().to_string(), out.display().to_string());
        run("/usr/bin/sips", &["-s", "format", "png", "-Z", "64", &s, "--out", &o], Duration::from_secs(15)).ok()?;
    }
    Some(format!("data:image/png;base64,{}", base64(&std::fs::read(&out).ok()?)))
}

pub fn list(home: &Path, icon_cache: Option<&Path>) -> Vec<AppInfo> {
    let paths = bundles(home);
    let used = last_used(&paths);
    let mut apps: Vec<AppInfo> = paths
        .par_iter()
        .zip(used.into_par_iter())
        .filter_map(|(p, last_used)| {
            let (name, bundle_id, version) = info(p);
            if bundle_id.starts_with("com.apple.") {
                return None; // part of macOS (Safari, Xcode excepted below)
            }
            let md = std::fs::symlink_metadata(p).ok()?;
            Some(AppInfo {
                path: p.display().to_string(),
                name,
                version,
                bytes: size_of(p),
                last_used,
                app_store: p.join("Contents/_MASReceipt/receipt").exists(),
                needs_admin: meta(&md).root_owned,
                icon: icon_cache.and_then(|c| icon(p, &bundle_id, c)),
                bundle_id,
                source: String::new(),
                location: None,
            })
        })
        .collect();
    // Xcode is com.apple.dt.Xcode, large, and removable: add it back.
    for p in &paths {
        if p.file_name().map_or(false, |n| n == "Xcode.app" || n.to_string_lossy().starts_with("Xcode-")) {
            if let Ok(md) = std::fs::symlink_metadata(p) {
                let (name, bundle_id, version) = info(p);
                apps.push(AppInfo {
                    icon: icon_cache.and_then(|c| icon(p, &bundle_id, c)),
                    path: p.display().to_string(), name, bundle_id, version, bytes: size_of(p),
                    last_used: last_used(std::slice::from_ref(p)).pop().flatten(),
                    app_store: p.join("Contents/_MASReceipt/receipt").exists(), needs_admin: meta(&md).root_owned,
                    source: String::new(),
                location: None,
                });
            }
        }
    }
    apps.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    apps
}

/// Only a bundle directly in an Applications folder (or one level below), never a macOS app.
pub fn check_app(home: &Path, p: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(p);
    if path.extension().map_or(true, |x| x != "app") {
        return Err("not an app".into());
    }
    let in_apps = app_dirs(home).iter().any(|d| {
        path.parent() == Some(d.as_path()) || path.parent().and_then(|x| x.parent()) == Some(d.as_path())
    });
    if !in_apps || p.contains("/../") {
        return Err("not in an Applications folder".into());
    }
    let md = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if md.file_type().is_symlink() {
        return Err("is a symlink".into());
    }
    let (_, id, _) = info(&path);
    if id.starts_with("com.apple.") && !id.starts_with("com.apple.dt.Xcode") {
        return Err("part of macOS".into());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn md_dates() {
        assert_eq!(super::parse_md_date("1970-01-02 00:00:00 +0000"), Some(86_400));
        assert_eq!(super::parse_md_date("2026-12-09 10:00:00 +0000"), Some(1_796_810_400));
        assert_eq!(super::parse_md_date("(null)"), None);
    }
}

// ---------- uninstall: leftover files ----------

/// Files an app leaves in ~/Library, matched by exact bundle id or exact app name only.
pub fn leftovers(home: &Path, app: &Path) -> Vec<Leftover> {
    let (name, id, _) = info(app);
    let file_name = app.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if id.is_empty() || id.starts_with("com.apple.") {
        return vec![];
    }
    let id_l = id.to_ascii_lowercase();
    let names: Vec<String> = [name.clone(), file_name]
        .into_iter()
        .filter(|n| n.len() >= 3)
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let lib = home.join("Library");
    // (folder, kind, match by name too?, default on)
    let places: &[(&str, &str, bool, bool)] = &[
        ("Application Support", "App data", true, true),
        ("Caches", "Cache", true, true),
        ("Preferences", "Preferences", false, true),
        ("Containers", "Sandbox container", false, true),
        ("Application Scripts", "Scripts", false, true),
        ("Saved Application State", "Window state", false, true),
        ("HTTPStorages", "Web storage", false, true),
        ("WebKit", "Web data", false, true),
        ("Cookies", "Cookies", false, true),
        ("Logs", "Logs", true, true),
        ("LaunchAgents", "Login item", false, true),
        ("Group Containers", "Shared vendor data", false, false),
    ];
    let mut out = Vec::new();
    for (folder, kind, by_name, default_on) in places {
        let Ok(rd) = std::fs::read_dir(lib.join(folder)) else { continue };
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().to_ascii_lowercase();
            let stem = fname
                .trim_end_matches(".plist")
                .trim_end_matches(".savedstate")
                .trim_end_matches(".binarycookies")
                .to_string();
            let by_id = stem == id_l || stem.starts_with(&format!("{id_l}."))
                // Group Containers: TEAMID.com.vendor.app or group.com.vendor.app
                || (*folder == "Group Containers" && (stem.ends_with(&format!(".{id_l}")) || stem.ends_with(&format!("group.{id_l}"))));
            let by_nm = *by_name && names.iter().any(|n| &stem == n);
            if !(by_id || by_nm) {
                continue;
            }
            let p = e.path();
            if std::fs::symlink_metadata(&p).map_or(true, |m| m.file_type().is_symlink()) {
                continue;
            }
            out.push(Leftover { path: p.display().to_string(), kind: kind.to_string(), bytes: size_of(&p), default_on: *default_on });
        }
    }
    // Vendor folders: Application Support/JetBrains/PhpStorm2026.3, Caches/Google/Chrome …
    if let Some(vendor) = id_l.split('.').nth(1).filter(|v| v.len() >= 3) {
        let short: Vec<String> = names
            .iter()
            .map(|n| n.strip_prefix(&format!("{vendor} ")).unwrap_or(n).replace(' ', ""))
            .filter(|n| n.len() >= 4)
            .collect();
        for (folder, kind) in [("Application Support", "App data"), ("Caches", "Cache"), ("Logs", "Logs")] {
            let Ok(rd) = std::fs::read_dir(lib.join(folder)) else { continue };
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().to_ascii_lowercase() != vendor {
                    continue;
                }
                let Ok(inner) = std::fs::read_dir(e.path()) else { continue };
                for x in inner.flatten() {
                    let n = x.file_name().to_string_lossy().to_ascii_lowercase().replace(' ', "");
                    if !short.iter().any(|s| n == *s || (n.starts_with(s.as_str()) && n[s.len()..].starts_with(|c: char| c.is_ascii_digit()))) {
                        continue;
                    }
                    let p = x.path();
                    if std::fs::symlink_metadata(&p).map_or(true, |m| m.file_type().is_symlink()) || out.iter().any(|o| o.path == p.display().to_string()) {
                        continue;
                    }
                    out.push(Leftover { path: p.display().to_string(), kind: kind.to_string(), bytes: size_of(&p), default_on: true });
                }
            }
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

pub fn is_running(app: &Path) -> bool {
    let pat = format!("{}/Contents/MacOS/", app.display());
    run("/usr/bin/pgrep", &["-f", &pat], Duration::from_secs(5)).map_or(false, |o| !o.trim().is_empty())
}

// ---------- removal ----------

/// Leftovers of the app at `p`, after checking it is a removable app.
pub fn leftovers_for(home: &Path, p: &str) -> Result<Vec<Leftover>, String> {
    Ok(leftovers(home, &check_app(home, p)?))
}

/// Folders "show in Finder" may point into besides the home folder.
pub fn reveal_roots(home: &Path) -> Vec<PathBuf> {
    app_dirs(home)
}

/// Move app bundles to the Trash. Root-owned apps go through Finder, which asks for your password.
pub fn remove(home: &Path, paths: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    for p in paths {
        let path = match check_app(home, p) {
            Ok(x) => x,
            Err(e) => {
                r.failed.push((p.clone(), e));
                continue;
            }
        };
        let root_owned = std::fs::symlink_metadata(&path).map_or(false, |m| meta(&m).root_owned);
        let ctx = {
            use trash::macos::{DeleteMethod, TrashContextExtMacos};
            let mut c = trash::TrashContext::default();
            c.set_delete_method(if root_owned { DeleteMethod::Finder } else { DeleteMethod::NsFileManager });
            c
        };
        match ctx.delete(&path) {
            Ok(()) => r.done.push(p.clone()),
            Err(e) => r.failed.push((p.clone(), friendly(e.to_string()))),
        }
    }
    r
}

/// Uninstall: the app plus the leftovers the user ticked. Leftovers are re-derived here, so
/// only files that really belong to this app can be removed.
pub fn uninstall(home: &Path, app: &str, chosen: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    let path = match check_app(home, app) {
        Ok(p) => p,
        Err(e) => {
            r.failed.push((app.into(), e));
            return r;
        }
    };
    if is_running(&path) {
        r.failed.push((app.into(), "the app is running. Quit it first.".into()));
        return r;
    }
    let valid: std::collections::HashSet<String> = leftovers(home, &path).into_iter().map(|l| l.path).collect();
    let mut ok = Vec::new();
    for c in chosen {
        if valid.contains(c) {
            ok.push(PathBuf::from(c));
        } else {
            r.failed.push((c.clone(), "not a leftover of this app".into()));
        }
    }
    let app_r = remove(home, &[app.to_string()]);
    let app_ok = app_r.failed.is_empty();
    r.done.extend(app_r.done);
    r.failed.extend(app_r.failed);
    if !app_ok {
        return r; // keep the app's data if the app itself could not be removed
    }
    let ctx = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut c = trash::TrashContext::default();
        c.set_delete_method(DeleteMethod::NsFileManager);
        c
    };
    for p in ok {
        match ctx.delete(&p) {
            Ok(()) => r.done.push(p.display().to_string()),
            Err(e) => r.failed.push((p.display().to_string(), friendly(e.to_string()))),
        }
    }
    r
}

