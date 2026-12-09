//! Linux: Flatpak and Snap apps, AppImages in the usual folders, and .deb packages that
//! install a desktop app. Each is removed the way its packaging expects; data folders
//! in the home folder are offered as leftovers.

use super::{base64, AppInfo, Leftover};
use crate::fsmeta::{is_link, mtime_of, size_of};
use crate::model::ActionReport;
use crate::util::run;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn which(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_str()?.split(':').map(|d| Path::new(d).join(bin)).find(|p| p.is_file())
}

fn newest_mtime(p: &Path) -> Option<i64> {
    let own = std::fs::symlink_metadata(p).ok().map(|m| mtime_of(&m));
    let kids = std::fs::read_dir(p).ok().into_iter().flatten().flatten().filter_map(|e| e.metadata().ok().map(|m| mtime_of(&m)));
    own.into_iter().chain(kids).max().filter(|t| *t > 0)
}

// ---------- desktop entries & icons ----------

#[derive(Default, Clone)]
struct Desktop {
    name: String,
    icon: String,
    exec: String,
    hidden: bool,
}

fn read_desktop(p: &Path) -> Option<Desktop> {
    let text = std::fs::read_to_string(p).ok()?;
    let mut d = Desktop::default();
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "Name" => d.name = v.trim().into(),
            "Icon" => d.icon = v.trim().into(),
            "Exec" => d.exec = v.trim().into(),
            "NoDisplay" | "Hidden" if v.trim() == "true" => d.hidden = true,
            "Type" if v.trim() != "Application" => d.hidden = true,
            _ => {}
        }
    }
    Some(d)
}

fn icon_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/share/icons"),
        home.join(".local/share/flatpak/exports/share/icons"),
        "/var/lib/flatpak/exports/share/icons".into(),
        "/usr/share/icons".into(),
        "/var/lib/snapd/desktop/icons".into(),
    ]
}

/// Icon as a data URL: an absolute PNG path, or a name looked up in the hicolor theme.
fn icon(home: &Path, name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let file = if name.starts_with('/') {
        Some(PathBuf::from(name)).filter(|p| p.extension().map_or(false, |x| x == "png"))
    } else {
        let mut found = None;
        'outer: for root in icon_roots(home) {
            for size in ["64x64", "48x48", "128x128", "96x96", "256x256", "32x32"] {
                let p = root.join("hicolor").join(size).join("apps").join(format!("{name}.png"));
                if p.is_file() {
                    found = Some(p);
                    break 'outer;
                }
            }
            let p = root.join(format!("{name}.png"));
            if p.is_file() {
                found = Some(p);
                break;
            }
        }
        found.or_else(|| Some(PathBuf::from(format!("/usr/share/pixmaps/{name}.png"))).filter(|p| p.is_file()))
    }?;
    let bytes = std::fs::read(&file).ok().filter(|b| b.len() < 300_000)?;
    Some(format!("data:image/png;base64,{}", base64(&bytes)))
}

// ---------- Flatpak ----------

fn flatpaks(home: &Path) -> Vec<AppInfo> {
    let Some(bin) = which("flatpak") else { return vec![] };
    let Ok(out) = run(bin.to_str().unwrap_or("flatpak"), &["list", "--app", "--columns=application,name,version,installation"], Duration::from_secs(30)) else {
        return vec![];
    };
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [id, name, version, inst] = f[..] else { return None };
            let base = if inst == "user" { home.join(".local/share/flatpak/app") } else { PathBuf::from("/var/lib/flatpak/app") };
            let loc = base.join(id);
            let data = home.join(".var/app").join(id);
            Some(AppInfo {
                path: format!("flatpak:{inst}:{id}"),
                name: name.into(),
                bundle_id: id.into(),
                version: version.into(),
                bytes: size_of(&loc),
                last_used: newest_mtime(&data),
                app_store: true,
                needs_admin: inst != "user",
                icon: icon(home, id),
                source: "Flatpak".into(),
                location: Some(loc.display().to_string()),
            })
        })
        .collect()
}

// ---------- Snap ----------

/// Snaps that other snaps run on, not apps.
fn snap_is_platform(name: &str, notes: &str) -> bool {
    ["base", "core", "snapd", "gadget", "kernel"].iter().any(|n| notes.split(',').any(|x| x == *n))
        || name == "bare"
        || name.starts_with("core")
        || name.starts_with("gnome-")
        || name.starts_with("kf5-")
        || name.starts_with("kf6-")
        || name.starts_with("mesa-")
        || name == "gtk-common-themes"
        || name == "snapd-desktop-integration"
}

fn snaps(home: &Path) -> Vec<AppInfo> {
    if which("snap").is_none() {
        return vec![];
    }
    let Ok(out) = run("snap", &["list"], Duration::from_secs(30)) else { return vec![] };
    let files: Vec<PathBuf> = std::fs::read_dir("/var/lib/snapd/snaps").map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    out.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 4 {
                return None;
            }
            let (name, version, notes) = (f[0], f[1], f.get(5).copied().unwrap_or(""));
            if snap_is_platform(name, notes) {
                return None;
            }
            // every kept revision takes space
            let bytes = files
                .iter()
                .filter(|p| p.file_name().map_or(false, |n| n.to_string_lossy().starts_with(&format!("{name}_"))))
                .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                .sum();
            let gui = PathBuf::from(format!("/snap/{name}/current/meta/gui/icon.png"));
            Some(AppInfo {
                path: format!("snap:{name}"),
                name: name.into(),
                bundle_id: name.into(),
                version: version.into(),
                bytes,
                last_used: newest_mtime(&home.join("snap").join(name)),
                app_store: true,
                needs_admin: true,
                icon: icon(home, gui.to_str().unwrap_or("")).or_else(|| icon(home, name)),
                source: "Snap".into(),
                location: Some(format!("/snap/{name}")),
            })
        })
        .collect()
}

// ---------- AppImage ----------

fn appimage_dirs(home: &Path) -> Vec<PathBuf> {
    ["Applications", "AppImages", ".local/bin", "Downloads", "bin"].iter().map(|d| home.join(d)).collect()
}

fn appimages(home: &Path) -> Vec<PathBuf> {
    appimage_dirs(home)
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().map_or(false, |x| x.eq_ignore_ascii_case("appimage")) && p.is_file())
        .collect()
}

/// "Obsidian-1.6.7.AppImage" → "Obsidian"
fn appimage_name(p: &Path) -> String {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    stem.split(['-', '_']).next().unwrap_or(&stem).to_string()
}

fn appimage_list(home: &Path) -> Vec<AppInfo> {
    appimages(home)
        .into_iter()
        .filter_map(|p| {
            let md = std::fs::metadata(&p).ok()?;
            let atime = {
                use std::os::unix::fs::MetadataExt;
                md.atime()
            };
            Some(AppInfo {
                path: p.display().to_string(),
                name: appimage_name(&p),
                bundle_id: String::new(),
                version: String::new(),
                bytes: md.len(),
                last_used: Some(atime).filter(|t| *t > 0),
                app_store: false,
                needs_admin: false,
                icon: None,
                source: "AppImage".into(),
                location: None,
            })
        })
        .collect()
}

// ---------- .deb packages with a desktop app ----------

fn deb_apps(home: &Path) -> Vec<AppInfo> {
    if which("dpkg-query").is_none() {
        return vec![];
    }
    let entries: Vec<(PathBuf, Desktop)> = std::fs::read_dir("/usr/share/applications")
        .map(|rd| rd.flatten().map(|e| e.path()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.extension().map_or(false, |x| x == "desktop"))
        .filter_map(|p| read_desktop(&p).filter(|d| !d.hidden && !d.name.is_empty()).map(|d| (p, d)))
        .collect();
    if entries.is_empty() {
        return vec![];
    }
    // which package owns each desktop file, from dpkg's file lists
    let mut owner: HashMap<String, String> = HashMap::new();
    for e in std::fs::read_dir("/var/lib/dpkg/info").into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().map_or(true, |x| x != "list") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let pkg = p.file_stem().map(|s| s.to_string_lossy().split(':').next().unwrap_or("").to_string()).unwrap_or_default();
        for l in text.lines().filter(|l| l.starts_with("/usr/share/applications/") && l.ends_with(".desktop")) {
            owner.insert(l.to_string(), pkg.clone());
        }
    }
    let mut by_pkg: HashMap<String, Desktop> = HashMap::new();
    for (p, d) in entries {
        if let Some(pkg) = owner.get(&p.display().to_string()) {
            by_pkg.entry(pkg.clone()).or_insert(d);
        }
    }
    let pkgs: Vec<&str> = by_pkg.keys().map(String::as_str).collect();
    if pkgs.is_empty() {
        return vec![];
    }
    let mut args = vec!["-W", "-f=${Package}\t${Version}\t${Installed-Size}\t${Priority}\t${Essential}\t${Section}\n"];
    args.extend(pkgs.iter().copied());
    let info = run("dpkg-query", &args, Duration::from_secs(30)).unwrap_or_default();
    info.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [pkg, version, kb, prio, essential, section] = f[..] else { return None };
            // parts of the desktop and the system are not offered
            if essential == "yes" || matches!(prio, "required" | "important" | "standard") {
                return None;
            }
            if section.ends_with("gnome") || section.ends_with("kde") || section.ends_with("admin") || section.ends_with("libs") {
                return None;
            }
            let d = by_pkg.get(pkg)?;
            Some(AppInfo {
                path: format!("deb:{pkg}"),
                name: d.name.clone(),
                bundle_id: pkg.into(),
                version: version.into(),
                bytes: kb.parse::<u64>().unwrap_or(0) * 1024,
                last_used: None,
                app_store: false,
                needs_admin: true,
                icon: icon(home, &d.icon),
                source: "Debian package".into(),
                location: None,
            })
        })
        .collect()
}

// ---------- listing ----------

pub fn list(home: &Path, _icon_cache: Option<&Path>) -> Vec<AppInfo> {
    let parts: Vec<Vec<AppInfo>> = [0, 1, 2, 3]
        .into_par_iter()
        .map(|i| match i {
            0 => flatpaks(home),
            1 => snaps(home),
            2 => appimage_list(home),
            _ => deb_apps(home),
        })
        .collect();
    let mut apps: Vec<AppInfo> = parts.into_iter().flatten().collect();
    apps.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    apps
}

enum Kind {
    Flatpak { user: bool, id: String },
    Snap(String),
    AppImage(PathBuf),
    Deb(String),
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// Parse an app id from the UI and check it names something installed.
fn parse(home: &Path, id: &str) -> Result<Kind, String> {
    let bad = || Err("not an app Spacewise listed".to_string());
    if let Some(rest) = id.strip_prefix("flatpak:") {
        let (inst, app) = rest.split_once(':').ok_or("bad id")?;
        if !valid_name(app) {
            return bad();
        }
        return Ok(Kind::Flatpak { user: inst == "user", id: app.into() });
    }
    if let Some(name) = id.strip_prefix("snap:") {
        return if valid_name(name) { Ok(Kind::Snap(name.into())) } else { bad() };
    }
    if let Some(pkg) = id.strip_prefix("deb:") {
        return if valid_name(pkg) { Ok(Kind::Deb(pkg.into())) } else { bad() };
    }
    let p = PathBuf::from(id);
    let ok = p.extension().map_or(false, |x| x.eq_ignore_ascii_case("appimage"))
        && appimage_dirs(home).iter().any(|d| p.parent() == Some(d.as_path()))
        && std::fs::symlink_metadata(&p).map_or(false, |m| m.is_file());
    if ok {
        Ok(Kind::AppImage(p))
    } else {
        bad()
    }
}

// ---------- leftovers ----------

fn names_of(home: &Path, k: &Kind) -> Vec<String> {
    let mut v = match k {
        Kind::Flatpak { id, .. } => vec![id.rsplit('.').next().unwrap_or(id).to_string()],
        Kind::Snap(n) | Kind::Deb(n) => vec![n.clone()],
        Kind::AppImage(p) => vec![appimage_name(p)],
    };
    if let Kind::Deb(pkg) = k {
        // the desktop name too: "google-chrome-stable" keeps its data in ~/.config/google-chrome
        if let Some(a) = deb_apps(home).into_iter().find(|a| a.bundle_id == *pkg) {
            v.push(a.name.replace(' ', "-"));
        }
        if let Some(stem) = pkg.strip_suffix("-stable") {
            v.push(stem.into());
        }
    }
    let mut v: Vec<String> = v.into_iter().map(|n| n.to_lowercase()).filter(|n| n.len() >= 3).collect();
    v.dedup();
    v
}

fn leftovers(home: &Path, k: &Kind) -> Vec<Leftover> {
    let mut out = Vec::new();
    let mut add = |p: PathBuf, kind: &str| {
        if std::fs::symlink_metadata(&p).map_or(true, |m| is_link(&m)) {
            return;
        }
        out.push(Leftover { path: p.display().to_string(), kind: kind.into(), bytes: size_of(&p), default_on: true });
    };
    match k {
        Kind::Flatpak { id, .. } => add(home.join(".var/app").join(id), "App data"),
        Kind::Snap(n) => add(home.join("snap").join(n), "App data"),
        _ => {}
    }
    let names: HashSet<String> = names_of(home, k).into_iter().collect();
    for (rel, kind) in [(".config", "Settings"), (".local/share", "App data"), (".cache", "Cache")] {
        let Ok(rd) = std::fs::read_dir(home.join(rel)) else { continue };
        for e in rd.flatten() {
            if names.contains(&e.file_name().to_string_lossy().to_lowercase()) {
                add(e.path(), kind);
            }
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

pub fn leftovers_for(home: &Path, id: &str) -> Result<Vec<Leftover>, String> {
    Ok(leftovers(home, &parse(home, id)?))
}

pub fn reveal_roots(_home: &Path) -> Vec<PathBuf> {
    vec!["/snap".into(), "/var/lib/flatpak/app".into()]
}

// ---------- removal ----------

fn remove_kind(home: &Path, k: &Kind) -> Result<(), String> {
    let long = Duration::from_secs(900);
    match k {
        // flatpak and snap ask for a password through polkit when they need one
        Kind::Flatpak { user, id } => {
            run("flatpak", &["uninstall", "-y", "--noninteractive", if *user { "--user" } else { "--system" }, id], long).map(|_| ())
        }
        Kind::Snap(n) => run("snap", &["remove", n], long).map(|_| ()),
        Kind::AppImage(p) => {
            let r = crate::actions::trash(home, &[p.display().to_string()]);
            r.failed.into_iter().next().map_or(Ok(()), |(_, e)| Err(e))
        }
        Kind::Deb(pkg) => {
            // Only when nothing else would go with it: a simulated run must remove just this package.
            let sim = run("apt-get", &["-s", "remove", pkg], Duration::from_secs(60))?;
            let removed: Vec<&str> = sim.lines().filter(|l| l.starts_with("Remv ")).collect();
            if removed.len() != 1 {
                return Err(format!(
                    "removing it would also remove {} other package{}. Use your package manager.",
                    removed.len().saturating_sub(1),
                    if removed.len() == 2 { "" } else { "s" }
                ));
            }
            run("pkexec", &["apt-get", "remove", "-y", pkg], long).map(|_| ())
        }
    }
}

pub fn remove(home: &Path, ids: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    for id in ids {
        match parse(home, id).and_then(|k| remove_kind(home, &k)) {
            Ok(()) => r.done.push(id.clone()),
            Err(e) => r.failed.push((id.clone(), e)),
        }
    }
    r
}

pub fn uninstall(home: &Path, id: &str, chosen: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    let k = match parse(home, id) {
        Ok(k) => k,
        Err(e) => {
            r.failed.push((id.into(), e));
            return r;
        }
    };
    let valid: HashSet<String> = leftovers(home, &k).into_iter().map(|l| l.path).collect();
    let mut ok = Vec::new();
    for c in chosen {
        if valid.contains(c) {
            ok.push(c.clone());
        } else {
            r.failed.push((c.clone(), "not a leftover of this app".into()));
        }
    }
    if let Err(e) = remove_kind(home, &k) {
        r.failed.push((id.into(), e));
        return r;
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
    fn names() {
        assert_eq!(super::appimage_name(std::path::Path::new("/h/Applications/Obsidian-1.6.7.AppImage")), "Obsidian");
        assert!(super::snap_is_platform("core22", "base"));
        assert!(!super::snap_is_platform("firefox", "-"));
        assert!(super::valid_name("org.gimp.GIMP"));
        assert!(!super::valid_name("--help"));
    }
}
