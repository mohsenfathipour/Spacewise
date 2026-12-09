//! Duplicate finder: size → partial hash (head + tail) → full BLAKE3.
//!
//! Scope is your own files: ~/Library, hidden top-level folders, dependency/VCS dirs and
//! document bundles (Photos library, .app, …) are skipped, because removing a "duplicate"
//! inside them breaks the thing that owns it. Online-only cloud files are skipped too:
//! reading them would download them.

use crate::fsmeta::{is_link, meta};
use crate::rules::{is_cloud_folder, now, protected, NOT_PROJECTS};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Instant;

const EDGE: u64 = 64 * 1024;

const SKIP_DIRS: &[&str] = &[
    "node_modules", ".git", ".svn", ".hg", "target", ".venv", "venv", "vendor", "Pods",
    "__pycache__", ".gradle", ".next", ".nuxt", "DerivedData", ".Trash", ".cache",
];
const BUNDLE_EXT: &[&str] = &[
    "app", "photoslibrary", "musiclibrary", "tvlibrary", "imovielibrary", "fcpbundle", "logicx",
    "band", "bundle", "framework", "plugin", "kext", "sparsebundle", "xcarchive", "lrdata",
    "lrlibrary", "aplibrary", "migratedphotolibrary", "photolibrary", "rtfd", "pages", "numbers", "key",
];

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupFile {
    pub path: String,
    pub modified: i64,
    /// Inside a git working tree: removing it changes that project.
    #[serde(default)]
    pub in_repo: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupGroup {
    pub id: String,
    pub size: u64,
    pub files: Vec<DupFile>,
    /// Index into `files` of the copy we suggest keeping.
    pub keep: usize,
    pub wasted: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupResult {
    pub groups: Vec<DupGroup>,
    pub scanned_files: u64,
    pub candidates: u64,
    pub hashed_bytes: u64,
    pub min_bytes: u64,
    #[serde(default)]
    pub include_repos: bool,
    pub duration_ms: u64,
    pub finished_at: i64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupProgress {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    pub elapsed_ms: u64,
}

#[derive(Default)]
pub struct DupCounters {
    pub phase: Mutex<&'static str>,
    pub done: AtomicU64,
    pub total: AtomicU64,
}

impl DupCounters {
    pub fn snapshot(&self, started: Instant) -> DupProgress {
        DupProgress {
            phase: *self.phase.lock().unwrap(),
            done: self.done.load(Relaxed),
            total: self.total.load(Relaxed),
            elapsed_ms: started.elapsed().as_millis() as u64,
        }
    }
    fn set(&self, phase: &'static str, total: u64) {
        *self.phase.lock().unwrap() = phase;
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
    }
}

#[derive(Clone)]
struct Cand {
    size: u64,
    dev: u64,
    ino: u64,
    path: PathBuf,
    mtime: i64,
    in_repo: bool,
}

struct Walk<'a> {
    home: &'a Path,
    dev: u64,
    min: u64,
    include_repos: bool,
    cancel: &'a AtomicBool,
    c: &'a DupCounters,
    out: Mutex<Vec<Cand>>,
    next_id: AtomicU64,
}

fn skip_dir(home: &Path, p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.starts_with('.') || SKIP_DIRS.contains(&name) {
        return true;
    }
    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
        if BUNDLE_EXT.contains(&ext.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    if let Ok(rel) = p.strip_prefix(home) {
        if let Some(first) = rel.components().next().and_then(|c| c.as_os_str().to_str()) {
            if rel.components().count() == 1 && (first.starts_with('.') || NOT_PROJECTS.contains(&first) || is_cloud_folder(rel)) {
                return true;
            }
        }
        if protected(rel).is_some_and(|why| why.starts_with("protected location")) {
            return true;
        }
    }
    false
}

fn walk(w: &Walk, dir: &Path, mut in_repo: bool) {
    if w.cancel.load(Relaxed) {
        return;
    }
    if !in_repo && dir.join(".git").exists() {
        if !w.include_repos {
            return; // a code repository: copies there belong to the project
        }
        in_repo = true;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut local = Vec::new();
    let mut subdirs = Vec::new();
    let mut n = 0;
    for e in rd.flatten() {
        let Ok(md) = e.metadata() else { continue };
        if is_link(&md) {
            continue;
        }
        let ft = md.file_type();
        let m = meta(&md);
        if ft.is_dir() {
            let p = e.path();
            if m.dev == w.dev && !skip_dir(w.home, &p) {
                subdirs.push(p);
            }
        } else if ft.is_file() {
            n += 1;
            let size = md.len();
            if size >= w.min && m.alloc > 0 && !m.dataless {
                // Windows has no cheap inode number: give each file its own, so no two count as hard links.
                let ino = if m.ino == 0 { w.next_id.fetch_add(1, Relaxed) } else { m.ino };
                local.push(Cand { size, dev: m.dev, ino, path: e.path(), mtime: m.mtime, in_repo });
            }
        }
    }
    w.c.done.fetch_add(n, Relaxed);
    if !local.is_empty() {
        w.out.lock().unwrap().extend(local);
    }
    subdirs.par_iter().for_each(|d| walk(w, d, in_repo));
}

fn partial_hash(path: &Path, size: u64) -> Option<[u8; 32]> {
    let mut f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; EDGE as usize];
    let n = read_full(&mut f, &mut buf).ok()?;
    h.update(&buf[..n]);
    if size > 2 * EDGE {
        f.seek(SeekFrom::End(-(EDGE as i64))).ok()?;
        let n = read_full(&mut f, &mut buf).ok()?;
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

fn read_full(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Full-content hash. `progress` receives bytes as they are read; `cancel` aborts.
pub fn full_hash(path: &Path, cancel: &AtomicBool, progress: &AtomicU64) -> Option<[u8; 32]> {
    let mut f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        progress.fetch_add(n as u64, Relaxed);
    }
    Some(*h.finalize().as_bytes())
}

/// Lower is a better copy to keep: avoid Downloads/Desktop and "copy"/"(1)" names; prefer older, then shorter paths.
fn keep_score(f: &DupFile) -> (u8, i64, usize) {
    let p = f.path.to_ascii_lowercase().replace('\\', "/");
    let name = p.rsplit('/').next().unwrap_or("");
    let mut penalty = 0;
    if f.in_repo {
        penalty += 4; // prefer removing a copy that is not part of a project
    }
    if p.contains("/downloads/") || p.contains("/desktop/") || p.contains("/tmp/") {
        penalty += 2;
    }
    if name.contains(" copy") || name.contains("(1)") || name.contains("(2)") || name.contains("-copy") {
        penalty += 1;
    }
    (penalty, f.modified, f.path.len())
}

/// Split each group by a key computed in parallel; keep sub-groups with ≥2 files.
fn refine<K: Eq + std::hash::Hash + Send>(
    groups: Vec<Vec<Cand>>,
    key: impl Fn(&Cand) -> Option<K> + Sync,
) -> Vec<Vec<Cand>> {
    groups
        .into_par_iter()
        .flat_map_iter(|g| {
            let keyed: Vec<(K, Cand)> = g.into_par_iter().filter_map(|c| key(&c).map(|k| (k, c))).collect();
            let mut m: HashMap<K, Vec<Cand>> = HashMap::new();
            for (k, c) in keyed {
                m.entry(k).or_default().push(c);
            }
            m.into_values().filter(|v| v.len() > 1)
        })
        .collect()
}

pub fn find(home: &Path, min_bytes: u64, include_repos: bool, c: &DupCounters, cancel: &AtomicBool) -> Option<DupResult> {
    let started = Instant::now();
    let dev = meta(&fs::metadata(home).ok()?).dev;

    c.set("Listing files", 0);
    let w = Walk { home, dev, min: min_bytes, include_repos, cancel, c, out: Mutex::new(Vec::new()), next_id: AtomicU64::new(1) };
    walk(&w, home, false);
    let scanned = c.done.load(Relaxed);
    let all = w.out.into_inner().unwrap();
    if cancel.load(Relaxed) {
        return None;
    }

    // 1. same size, counting each inode once (hard links are not duplicates)
    let mut by_size: HashMap<u64, Vec<Cand>> = HashMap::new();
    for cand in all {
        by_size.entry(cand.size).or_default().push(cand);
    }
    let size_groups: Vec<Vec<Cand>> = by_size
        .into_values()
        .filter_map(|mut v| {
            // Windows: the walk could not see file ids; read them now, only where sizes collide.
            #[cfg(windows)]
            if v.len() > 1 {
                for c in v.iter_mut() {
                    if let Some((dev, ino)) = crate::fsmeta::file_id(&c.path) {
                        (c.dev, c.ino) = (dev, ino);
                    }
                }
            }
            v.sort_by_key(|c| (c.dev, c.ino));
            v.dedup_by_key(|c| (c.dev, c.ino));
            (v.len() > 1).then_some(v)
        })
        .collect();
    let candidates: u64 = size_groups.iter().map(|g| g.len() as u64).sum();

    // 2. head + tail hash
    c.set("Comparing", candidates);
    let partial = refine(size_groups, |cand| {
        if cancel.load(Relaxed) {
            return None;
        }
        let r = partial_hash(&cand.path, cand.size);
        c.done.fetch_add(1, Relaxed);
        r
    });
    if cancel.load(Relaxed) {
        return None;
    }

    // 3. full hash, only where head + tail didn't already cover the whole file
    let to_hash: u64 = partial.iter().flatten().filter(|x| x.size > 2 * EDGE).map(|x| x.size).sum();
    c.set("Verifying contents", to_hash);
    let full = refine(partial, |cand| {
        if cand.size <= 2 * EDGE {
            return partial_hash(&cand.path, cand.size);
        }
        full_hash(&cand.path, cancel, &c.done)
    });
    if cancel.load(Relaxed) {
        return None;
    }

    let mut groups: Vec<DupGroup> = full
        .into_iter()
        .map(|g| {
            let size = g[0].size;
            let mut files: Vec<DupFile> = g
                .iter()
                .map(|x| DupFile { path: x.path.display().to_string(), modified: x.mtime, in_repo: x.in_repo })
                .collect();
            files.sort_by(|a, b| a.path.cmp(&b.path));
            let keep = (0..files.len()).min_by_key(|&i| keep_score(&files[i])).unwrap_or(0);
            let id = format!("{size}-{}", files[0].path);
            DupGroup { id, size, wasted: size * (files.len() as u64 - 1), files, keep }
        })
        .collect();
    groups.sort_by(|a, b| b.wasted.cmp(&a.wasted));

    Some(DupResult {
        groups,
        scanned_files: scanned,
        candidates,
        hashed_bytes: to_hash,
        min_bytes,
        include_repos,
        duration_ms: started.elapsed().as_millis() as u64,
        finished_at: now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_real_duplicates_only() {
        let base = std::env::temp_dir().join(format!("dups-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a")).unwrap();
        fs::create_dir_all(base.join("b")).unwrap();
        fs::create_dir_all(base.join("node_modules")).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut other = big.clone();
        *other.last_mut().unwrap() ^= 1; // same size, same head, different tail
        let mut mid = big.clone();
        mid[150_000] ^= 1; // same size, same head and tail, different middle
        fs::write(base.join("a/one.bin"), &big).unwrap();
        fs::write(base.join("b/two.bin"), &big).unwrap();
        fs::write(base.join("b/tail.bin"), &other).unwrap();
        fs::write(base.join("b/mid.bin"), &mid).unwrap();
        fs::write(base.join("node_modules/skip.bin"), &big).unwrap();
        fs::create_dir_all(base.join("repo/.git")).unwrap();
        fs::write(base.join("repo/copy.bin"), &big).unwrap();
        fs::hard_link(base.join("a/one.bin"), base.join("a/hardlink.bin")).unwrap();

        let r = find(&base, 1000, false, &DupCounters::default(), &AtomicBool::new(false)).unwrap();
        let with_repos = find(&base, 1000, true, &DupCounters::default(), &AtomicBool::new(false)).unwrap();
        let _ = fs::remove_dir_all(&base);
        assert_eq!(with_repos.groups[0].files.len(), 3);
        assert!(with_repos.groups[0].files.iter().any(|f| f.in_repo));

        assert_eq!(r.groups.len(), 1, "{:?}", r.groups);
        let g = &r.groups[0];
        assert_eq!(g.files.len(), 2);
        assert_eq!(g.wasted, big.len() as u64);
        let names: Vec<&str> = g.files.iter().map(|f| f.path.rsplit(['/', '\\']).next().unwrap()).collect();
        assert!(names.contains(&"two.bin"));
        assert!(names.contains(&"one.bin") || names.contains(&"hardlink.bin"));
    }
}
