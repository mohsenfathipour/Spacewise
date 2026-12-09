//! "Which folders changed since the last scan?" for fast rescans.
//!
//! macOS answers from the FSEvents journal, which survives restarts. Windows and Linux
//! have no such journal, so a watcher records changes while Spacewise runs; after a
//! restart (or if the watcher missed anything) the answer is "everything" and the next
//! scan is a full one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub enum Changes {
    /// Folders whose contents changed.
    Dirs(HashSet<PathBuf>),
    /// History is missing or events were dropped: only a full scan is reliable.
    Everything(&'static str),
}

/// Changed folders as rescan units relative to `root`: "", "A" or "A<sep>B".
pub fn units(root: &Path, dirs: &HashSet<PathBuf>) -> HashSet<String> {
    let data_prefix = Path::new("/System/Volumes/Data");
    let sep = std::path::MAIN_SEPARATOR.to_string();
    dirs.iter()
        .filter_map(|d| {
            let d = d.strip_prefix(data_prefix).map(|x| Path::new("/").join(x)).unwrap_or_else(|_| d.clone());
            let rel = d.strip_prefix(root).ok()?;
            let parts: Vec<String> = rel.components().take(2).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            Some(parts.join(&sep))
        })
        .collect()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Changes;
    use crate::fsevents as fse;
    use std::path::Path;
    use std::time::Duration;

    pub fn start(_root: &Path) {}

    pub fn current_id() -> u64 {
        fse::current_id()
    }

    pub fn changed_since(root: &Path, since: u64, until: u64) -> Changes {
        match fse::changed_since(root, since, until, Duration::from_secs(30)) {
            fse::Changes::Dirs(d) => Changes::Dirs(d),
            fse::Changes::Everything(why) => Changes::Everything(why),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::Changes;
    use notify::{Event, EventKind, RecursiveMode, Watcher};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    /// Ids are `base + seq`, where `base` comes from the launch time, so an id from a
    /// previous run is always below this run's `base` and reads as "unknown history".
    struct State {
        base: u64,
        seq: u64,
        /// Newest event seq per changed folder (trimmed to 3 levels under root).
        dirs: HashMap<PathBuf, u64>,
        /// Last seq at which the watcher dropped events or failed.
        lost_at: Option<u64>,
        root: PathBuf,
        _watcher: Option<notify::RecommendedWatcher>,
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();

    fn state() -> &'static Mutex<State> {
        STATE.get_or_init(|| {
            let base = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(1)) << 20;
            Mutex::new(State { base, seq: 1, dirs: HashMap::new(), lost_at: Some(0), root: PathBuf::new(), _watcher: None })
        })
    }

    fn trim(root: &Path, p: &Path) -> Option<PathBuf> {
        let rel = p.strip_prefix(root).ok()?;
        Some(root.join(rel.components().take(3).collect::<PathBuf>()))
    }

    /// Start watching `root` for the rest of the process. Safe to call once.
    pub fn start(root: &Path) {
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let handler = {
                let root = root.clone();
                move |res: notify::Result<Event>| {
                    let mut st = state().lock().unwrap();
                    st.seq += 1;
                    let seq = st.seq;
                    match res {
                        Ok(ev) if ev.need_rescan() => st.lost_at = Some(seq),
                        Ok(ev) if matches!(ev.kind, EventKind::Access(_)) => {}
                        Ok(ev) => {
                            for p in ev.paths {
                                // the folder whose listing changed is the parent of the path
                                let dir = p.parent().map(Path::to_path_buf).unwrap_or(p);
                                if let Some(d) = trim(&root, &dir) {
                                    st.dirs.insert(d, seq);
                                }
                            }
                        }
                        Err(_) => st.lost_at = Some(seq),
                    }
                }
            };
            let watcher = notify::recommended_watcher(handler).and_then(|mut w| w.watch(&root, RecursiveMode::Recursive).map(|_| w));
            let mut st = state().lock().unwrap();
            st.root = root;
            match watcher {
                Ok(w) => {
                    st._watcher = Some(w);
                    st.seq += 1;
                    // history is valid from here on
                    st.lost_at = Some(st.seq);
                    st.seq += 1;
                }
                Err(_) => st.lost_at = Some(u64::MAX),
            }
        });
    }

    pub fn current_id() -> u64 {
        let st = state().lock().unwrap();
        st.base + st.seq
    }

    pub fn changed_since(_root: &Path, since: u64, _until: u64) -> Changes {
        let mut st = state().lock().unwrap();
        if st._watcher.is_none() {
            return Changes::Everything("not watching");
        }
        if since < st.base {
            return Changes::Everything("Spacewise was restarted");
        }
        let since = since - st.base;
        if st.lost_at.map_or(true, |l| l >= since) {
            return Changes::Everything("the watcher missed changes");
        }
        // Folders touched after `since`, including during the coming rescan: re-reading one
        // twice costs little, missing one would leave a stale size.
        st.dirs.retain(|_, s| *s > since);
        Changes::Dirs(st.dirs.keys().cloned().collect())
    }
}

pub use imp::{changed_since, current_id, start};
