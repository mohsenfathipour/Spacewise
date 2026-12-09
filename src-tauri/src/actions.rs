//! Everything that changes the disk goes through here, behind `check_path`.

use crate::model::{ActionReport, TrashProgress};
use crate::rules::{PROTECTED_ROOTS, PROTECTED_TREES};
use crate::util::run;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Refuse anything outside $HOME, relative/`..` paths, symlinks, protected roots and trees.
pub fn check_path(home: &Path, p: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(p);
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err("not a plain absolute path".into());
    }
    let rel = path.strip_prefix(home).map_err(|_| "outside your home folder".to_string())?;
    let rel_s = rel.to_string_lossy();
    if PROTECTED_ROOTS.iter().any(|r| *r == rel_s) {
        return Err("protected folder".into());
    }
    if PROTECTED_TREES.iter().any(|t| rel.starts_with(t)) {
        return Err("protected location (cloud storage, Docker data or credentials)".into());
    }
    let md = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if md.file_type().is_symlink() {
        return Err("is a symlink".into());
    }
    Ok(path)
}

/// Allocated size, walked without following symlinks.
pub fn size_of(p: &Path) -> u64 {
    let Ok(md) = std::fs::symlink_metadata(p) else { return 0 };
    let mut n = md.blocks() * 512;
    if md.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                n += size_of(&e.path());
            }
        }
    }
    n
}

/// Folders macOS creates and guards with a "deny delete" ACL: removing them fails, but their
/// contents can go. Suggestions for these empty the folder instead of removing it.
pub const CONTENTS_ONLY: &[&str] = &["Library/Logs", "Library/Containers/com.apple.mail/Data/Library/Mail Downloads"];

fn contents_only(home: &Path, path: &Path) -> bool {
    path.strip_prefix(home).map_or(false, |rel| CONTENTS_ONLY.iter().any(|c| rel == Path::new(c)))
}

fn is_permission_error(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("permission") || e.contains("not permitted") || e.contains("os error 1)") || e.contains("os error 13")
}

/// Remove everything inside `dir` with `remove`, keeping `dir`. A child that can't be removed is
/// entered (two levels deep) so one protected subfolder doesn't stop the rest. Returns (removed, left).
fn clear_contents(dir: &Path, depth: u32, remove: &dyn Fn(&Path) -> Result<(), String>) -> (usize, usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (0, 1) };
    let (mut ok, mut left) = (0, 0);
    for e in rd.flatten() {
        let p = e.path();
        let is_dir = e.file_type().map_or(false, |t| t.is_dir());
        match remove(&p) {
            Ok(()) => ok += 1,
            Err(_) if is_dir && depth < 2 => {
                let (o, l) = clear_contents(&p, depth + 1, remove);
                ok += o;
                left += l.max(1);
            }
            Err(_) => left += 1,
        }
    }
    (ok, left)
}

fn report_contents(r: &mut ActionReport, p: &str, ok: usize, left: usize) {
    if ok > 0 || left == 0 {
        r.done.push(p.to_string());
    }
    if left > 0 {
        r.failed.push((p.to_string(), format!("emptied, but {left} item{} inside are in use or protected by macOS", if left == 1 { "" } else { "s" })));
    }
}

pub fn trash(home: &Path, paths: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    #[cfg(target_os = "macos")]
    let ctx = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut c = trash::TrashContext::default();
        c.set_delete_method(DeleteMethod::NsFileManager);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let ctx = trash::TrashContext::default();
    let remove = |p: &Path| ctx.delete(p).map_err(|e| e.to_string());
    for p in paths {
        match check_path(home, p) {
            Err(e) => r.failed.push((p.clone(), e)),
            // Moving to Trash frees nothing until the Trash is emptied, so freed_bytes stays 0.
            Ok(path) if contents_only(home, &path) => {
                let (ok, left) = clear_contents(&path, 0, &remove);
                report_contents(&mut r, p, ok, left);
            }
            Ok(path) => match remove(&path) {
                Ok(()) => r.done.push(p.clone()),
                // The folder itself is guarded (ACL, owned by root), but what's inside may not be.
                Err(e) if path.is_dir() && is_permission_error(&e) => {
                    let (ok, left) = clear_contents(&path, 0, &remove);
                    if ok == 0 {
                        r.failed.push((p.clone(), friendly(e)));
                    } else {
                        report_contents(&mut r, p, ok, left);
                    }
                }
                Err(e) => r.failed.push((p.clone(), friendly(e))),
            },
        }
    }
    r
}

/// Permanent delete. The caller has already checked that each path is a regenerable suggestion.
pub fn delete(home: &Path, paths: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    let remove = |p: &Path| {
        let md = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
        if md.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }.map_err(|e| e.to_string())
    };
    for p in paths {
        match check_path(home, p) {
            Err(e) => r.failed.push((p.clone(), e)),
            Ok(path) => {
                let bytes = size_of(&path);
                if contents_only(home, &path) {
                    let (ok, left) = clear_contents(&path, 0, &remove);
                    r.freed_bytes += bytes.saturating_sub(size_of(&path));
                    report_contents(&mut r, p, ok, left);
                    continue;
                }
                match remove(&path) {
                    Ok(()) => {
                        r.freed_bytes += bytes;
                        r.done.push(p.clone());
                    }
                    Err(e) => {
                        // remove_dir_all stops at the first error; count what did go away.
                        r.freed_bytes += bytes.saturating_sub(size_of(&path));
                        r.failed.push((p.clone(), friendly(e)));
                    }
                }
            }
        }
    }
    r
}

/// Empties ~/.Trash, reporting progress at most every 100 ms. Measures first so the caller
/// can show a real percentage; deleting is what takes the time on a big Trash.
pub fn empty_trash(home: &Path, report: &dyn Fn(&TrashProgress)) -> ActionReport {
    let mut r = ActionReport::default();
    let trash = home.join(".Trash");
    let entries: Vec<PathBuf> = match std::fs::read_dir(&trash) {
        Err(e) => {
            r.failed.push((trash.display().to_string(), friendly(e.to_string())));
            return r;
        }
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
    };
    let mut st = TrashState { p: TrashProgress { measuring: true, ..Default::default() }, last: Instant::now(), report };
    report(&st.p);
    for e in &entries {
        measure(e, &mut st);
    }
    st.p.measuring = false;
    report(&st.p);
    for e in &entries {
        remove_counted(e, &mut st, &mut r.failed);
    }
    report(&st.p);
    r.freed_bytes = st.p.bytes;
    // Keep the report short: one line per top-level item that kept something.
    let mut seen = std::collections::HashSet::new();
    r.failed.retain(|(p, _)| {
        let top = Path::new(p).strip_prefix(&trash).ok().and_then(|x| x.components().next()).map(|c| c.as_os_str().to_owned());
        seen.insert(top)
    });
    r.done.push(trash.display().to_string());
    r
}

struct TrashState<'a> {
    p: TrashProgress,
    last: Instant,
    report: &'a dyn Fn(&TrashProgress),
}

impl TrashState<'_> {
    fn tick(&mut self) {
        if self.last.elapsed() >= Duration::from_millis(100) {
            self.last = Instant::now();
            (self.report)(&self.p);
        }
    }
}

fn measure(p: &Path, st: &mut TrashState) {
    let Ok(md) = std::fs::symlink_metadata(p) else { return };
    st.p.total_files += 1;
    st.p.total_bytes += md.blocks() * 512;
    if md.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                measure(&e.path(), st);
            }
        }
    }
    st.tick();
}

fn remove_counted(p: &Path, st: &mut TrashState, failed: &mut Vec<(String, String)>) {
    let Ok(md) = std::fs::symlink_metadata(p) else { return };
    if md.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                remove_counted(&e.path(), st, failed);
            }
        }
    }
    let res = if md.is_dir() { std::fs::remove_dir(p) } else { std::fs::remove_file(p) };
    match res {
        Ok(()) => {
            st.p.files += 1;
            st.p.bytes += md.blocks() * 512;
        }
        // A folder that kept a protected child fails too; only report the child.
        Err(e) if md.is_dir() && e.raw_os_error() == Some(libc::ENOTEMPTY) => {}
        Err(e) => failed.push((p.display().to_string(), friendly(e.to_string()))),
    }
    st.tick();
}

pub fn run_docker(id: &str) -> ActionReport {
    let mut r = ActionReport::default();
    let (Some(bin), Some(args)) = (crate::docker::docker_bin(), crate::docker::command_for(id)) else {
        r.failed.push((id.into(), "unknown command".into()));
        return r;
    };
    match run(&bin, &args, Duration::from_secs(600)) {
        Ok(out) => {
            // "Total reclaimed space: 11.7GB"
            if let Some(line) = out.lines().rev().find(|l| l.contains("reclaimed space")) {
                r.freed_bytes = crate::docker::parse_size(line.rsplit(':').next().unwrap_or("").trim());
            }
            r.done.push(id.into());
        }
        Err(e) => r.failed.push((id.into(), e)),
    }
    r
}

/// Move app bundles to the Trash. Root-owned apps go through Finder, which asks for your password.
pub fn trash_apps(home: &Path, paths: &[String]) -> ActionReport {
    let mut r = ActionReport::default();
    for p in paths {
        let path = match crate::apps::check_app(home, p) {
            Ok(x) => x,
            Err(e) => {
                r.failed.push((p.clone(), e));
                continue;
            }
        };
        let root_owned = std::fs::symlink_metadata(&path).map_or(false, |m| m.uid() == 0);
        #[cfg(target_os = "macos")]
        let ctx = {
            use trash::macos::{DeleteMethod, TrashContextExtMacos};
            let mut c = trash::TrashContext::default();
            c.set_delete_method(if root_owned { DeleteMethod::Finder } else { DeleteMethod::NsFileManager });
            c
        };
        #[cfg(not(target_os = "macos"))]
        let ctx = trash::TrashContext::default();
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
    let path = match crate::apps::check_app(home, app) {
        Ok(p) => p,
        Err(e) => {
            r.failed.push((app.into(), e));
            return r;
        }
    };
    if crate::apps::is_running(&path) {
        r.failed.push((app.into(), "the app is running. Quit it first.".into()));
        return r;
    }
    let valid: std::collections::HashSet<String> = crate::apps::leftovers(home, &path).into_iter().map(|l| l.path).collect();
    let mut ok = Vec::new();
    for c in chosen {
        if valid.contains(c) {
            ok.push(PathBuf::from(c));
        } else {
            r.failed.push((c.clone(), "not a leftover of this app".into()));
        }
    }
    let app_r = trash_apps(home, &[app.to_string()]);
    let app_ok = app_r.failed.is_empty();
    r.done.extend(app_r.done);
    r.failed.extend(app_r.failed);
    if !app_ok {
        return r; // keep the app's data if the app itself could not be removed
    }
    #[cfg(target_os = "macos")]
    let ctx = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut c = trash::TrashContext::default();
        c.set_delete_method(DeleteMethod::NsFileManager);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let ctx = trash::TrashContext::default();
    for p in ok {
        match ctx.delete(&p) {
            Ok(()) => r.done.push(p.display().to_string()),
            Err(e) => r.failed.push((p.display().to_string(), friendly(e.to_string()))),
        }
    }
    r
}

pub fn run_command(id: &str) -> ActionReport {
    if id == "tm:snapshots" {
        let mut r = ActionReport::default();
        match crate::extras::delete_time_machine_snapshots() {
            Ok(()) => r.done.push(id.into()),
            Err(e) => r.failed.push((id.into(), if e.contains("-128") { "cancelled".into() } else { e })),
        }
        return r;
    }
    run_docker(id)
}

pub fn reveal(home: &Path, p: &str) -> Result<(), String> {
    let path = PathBuf::from(p);
    let in_apps = crate::apps::app_dirs(home).iter().any(|d| path.starts_with(d));
    if !(path.starts_with(home) || in_apps) || !path.exists() {
        return Err("not found".into());
    }
    std::process::Command::new("/usr/bin/open").arg("-R").arg(&path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn friendly(e: String) -> String {
    if e.contains("Operation not permitted") || e.contains("os error 1") {
        "macOS blocked access. Give Spacewise Full Disk Access in System Settings → Privacy & Security.".into()
    } else if e.contains("Permission denied") || e.contains("os error 13") {
        "permission denied (owned by another user or read-only)".into()
    } else if e.contains("permission to access") || e.contains("couldn’t be moved") {
        "macOS protects this item, so it can't be moved to the Trash".into()
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_what_it_can() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("spacewise-clear-{}", std::process::id()));
        let locked = d.join("locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        std::fs::write(d.join("a.log"), b"x").unwrap();
        std::fs::write(locked.join("b.log"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let remove = |p: &Path| if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }.map_err(|e| e.to_string());
        let (ok, left) = clear_contents(&d, 0, &remove);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(d.exists() && !d.join("a.log").exists());
        assert_eq!(ok, 1);
        assert!(left >= 1);
        std::fs::remove_dir_all(&d).unwrap();
        let home = crate::settings::home();
        assert!(contents_only(&home, &home.join("Library/Logs")));
        assert!(!contents_only(&home, &home.join("Library/Logs/JetBrains")));
    }

    #[test]
    fn empties_with_progress() {
        let d = std::env::temp_dir().join(format!("spacewise-trash-{}", std::process::id()));
        std::fs::create_dir_all(d.join("folder/sub")).unwrap();
        std::fs::write(d.join("a.bin"), vec![1u8; 10_000]).unwrap();
        std::fs::write(d.join("folder/sub/b.bin"), vec![1u8; 20_000]).unwrap();
        let events = std::cell::RefCell::new(0);
        let report = |_: &TrashProgress| *events.borrow_mut() += 1;
        let mut st = TrashState { p: TrashProgress::default(), last: Instant::now(), report: &report };
        let entries: Vec<PathBuf> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.path()).collect();
        for e in &entries { measure(e, &mut st); }
        assert_eq!(st.p.total_files, 4);
        let mut failed = vec![];
        for e in &entries { remove_counted(e, &mut st, &mut failed); }
        assert!(failed.is_empty());
        assert_eq!(st.p.files, 4);
        assert_eq!(st.p.bytes, st.p.total_bytes);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir(&d).unwrap();
    }

    #[test]
    fn guards() {
        let home = crate::settings::home();
        let h = home.display().to_string();
        assert!(check_path(&home, "/etc/hosts").is_err());
        assert!(check_path(&home, &h).is_err());
        assert!(check_path(&home, &format!("{h}/Documents")).is_err());
        assert!(check_path(&home, &format!("{h}/Library/Caches")).is_err());
        assert!(check_path(&home, &format!("{h}/Library/Caches/../../Documents")).is_err());
        assert!(check_path(&home, &format!("{h}/Library/Containers/com.docker.docker/Data")).is_err());
        assert!(check_path(&home, &format!("{h}/.dropbox/host.db")).is_err());
        assert!(check_path(&home, "relative/path").is_err());
    }

    #[test]
    fn docker_sizes() {
        use crate::docker::parse_size;
        assert_eq!(parse_size("11.7GB (59%)"), 11_700_000_000);
        assert_eq!(parse_size("843.1MB"), 843_100_000);
        assert_eq!(parse_size("0B"), 0);
        assert_eq!(parse_size("1.5kB"), 1_500);
    }
}
