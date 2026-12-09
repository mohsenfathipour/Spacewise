//! Parallel directory walker.
//!
//! - counts *allocated* bytes (`st_blocks * 512`), so sparse files (Docker.raw)
//!   and online-only cloud placeholders are measured by what they really occupy;
//! - never follows symlinks and never crosses onto another volume;
//! - counts each hard-linked inode once;
//! - keeps only a pruned directory tree (dirs ≥ `keep_dir_bytes`) to bound memory.

use crate::fsmeta;
use crate::model::{DirNode, FileEntry, ScanProgress, ScanResult, TopProgress};
use crate::rules::{self, Hit, HitKind, Rules, SuggestOpts};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct ScanOptions {
    pub root: PathBuf,
    pub large_file_bytes: u64,
    pub large_file_cap: usize,
    pub keep_dir_bytes: u64,
    pub stale_days: u64,
    pub dropbox_days: u64,
    pub dropbox_min_bytes: u64,
    pub suggest_min_bytes: u64,
}

#[derive(Default)]
pub struct Counters {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub current: Mutex<String>,
    pub tops: Mutex<Vec<(String, Arc<AtomicU64>)>>,
}

impl Counters {
    pub fn snapshot(&self, started: Instant) -> ScanProgress {
        ScanProgress {
            files: self.files.load(Relaxed),
            dirs: self.dirs.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
            errors: self.errors.load(Relaxed),
            elapsed_ms: started.elapsed().as_millis() as u64,
            current: self.current.lock().map(|c| c.clone()).unwrap_or_default(),
            tops: {
                let mut t: Vec<TopProgress> = self
                    .tops
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(name, b)| TopProgress { name: name.clone(), bytes: b.load(Relaxed) })
                    .filter(|t| t.bytes > 0)
                    .collect();
                t.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                t.truncate(8);
                t
            },
        }
    }
}

struct Ctx<'a> {
    o: &'a ScanOptions,
    rules: Rules,
    dev: u64,
    now: i64,
    c: &'a Counters,
    cancel: &'a AtomicBool,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
    large: Mutex<BinaryHeap<Reverse<(u64, String, i64)>>>,
    hits: Mutex<Vec<Hit>>,
}

impl Ctx<'_> {
    fn offer_large(&self, bytes: u64, path: &Path, mtime: i64) {
        let mut h = self.large.lock().unwrap();
        if h.len() < self.o.large_file_cap {
            h.push(Reverse((bytes, path.display().to_string(), mtime)));
        } else if h.peek().map_or(false, |Reverse((min, _, _))| bytes > *min) {
            h.pop();
            h.push(Reverse((bytes, path.display().to_string(), mtime)));
        }
    }

    fn hit(&self, path: PathBuf, kind: HitKind, bytes: u64) {
        self.hits.lock().unwrap().push(Hit { path, kind, bytes });
    }
}

/// Read one directory's own entries: count its files (with the file-level rules) and
/// return its sub-directories on the same volume.
fn list_dir(ctx: &Ctx, path: &Path, quiet: bool) -> Option<(u64, u64, Vec<PathBuf>)> {
    let rd = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(_) => {
            ctx.c.errors.fetch_add(1, Relaxed);
            return None;
        }
    };
    ctx.c.dirs.fetch_add(1, Relaxed);
    if let Ok(mut cur) = ctx.c.current.try_lock() {
        cur.clear();
        cur.push_str(&path.to_string_lossy());
    }
    let in_downloads = path == ctx.rules.downloads;
    let in_dropbox = !quiet && ctx.rules.dropbox.as_ref().map_or(false, |d| path.starts_with(d));
    let mut own_bytes = 0u64;
    let mut own_files = 0u64;
    let mut subdirs = Vec::new();

    for e in rd.flatten() {
        // DirEntry::metadata does not follow symlinks on Unix.
        let Ok(md) = e.metadata() else {
            ctx.c.errors.fetch_add(1, Relaxed);
            continue;
        };
        let ft = md.file_type();
        if fsmeta::is_link(&md) {
            continue;
        }
        let m = fsmeta::meta(&md);
        if ft.is_dir() {
            if m.dev == ctx.dev {
                subdirs.push(e.path());
            }
            continue;
        }
        let alloc = m.alloc;
        if m.nlink > 1 && ft.is_file() && !ctx.hardlinks.lock().unwrap().insert((m.dev, m.ino)) {
            continue; // already counted through another link
        }
        own_bytes += alloc;
        own_files += 1;
        if !ft.is_file() || alloc == 0 {
            continue;
        }
        if alloc >= ctx.o.large_file_bytes {
            ctx.offer_large(alloc, &e.path(), m.mtime);
        }
        if in_downloads && rules::is_installer(&e.file_name().to_string_lossy()) && ctx.now - m.mtime > 14 * 86_400 {
            ctx.hit(e.path(), HitKind::Installer, alloc);
        }
        if in_dropbox
            && alloc >= ctx.o.dropbox_min_bytes
            && ctx.now - m.mtime > ctx.o.dropbox_days as i64 * 86_400
        {
            ctx.hit(e.path(), HitKind::DropboxFile, alloc);
        }
    }
    ctx.c.files.fetch_add(own_files, Relaxed);
    ctx.c.bytes.fetch_add(own_bytes, Relaxed);
    Some((own_bytes, own_files, subdirs))
}

fn new_node(path: &Path) -> DirNode {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    DirNode { name, path: path.display().to_string(), ..Default::default() }
}

/// Assemble a node from its own files and its children. Folders at depth 0 and 1 keep
/// every child (needed for incremental rescans); deeper ones keep only the large ones.
fn finish(ctx: &Ctx, mut node: DirNode, own: (u64, u64), mut children: Vec<DirNode>, quiet: bool, depth: u32) -> DirNode {
    node.own_bytes = own.0;
    node.own_files = own.1;
    node.bytes = own.0 + children.iter().map(|c| c.bytes).sum::<u64>();
    node.files = own.1 + children.iter().map(|c| c.files).sum::<u64>();
    if !quiet {
        if depth >= 2 {
            children.retain(|c| c.bytes >= ctx.o.keep_dir_bytes);
        }
        children.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        node.complete = depth < 2;
        node.children = children;
    }
    node
}

/// Walk `path`. `quiet` = inside something already classified (don't classify again,
/// don't keep a subtree; we only need its total size).
fn walk(ctx: &Ctx, path: &Path, quiet: bool, top: Option<&AtomicU64>, depth: u32) -> DirNode {
    let node = new_node(path);
    if ctx.cancel.load(Relaxed) {
        return node;
    }
    let Some((own_bytes, own_files, subdirs)) = list_dir(ctx, path, quiet) else { return node };
    if let Some(t) = top {
        t.fetch_add(own_bytes, Relaxed);
    }

    // At the root, give each top-level folder its own live counter for the progress view.
    let tops: Vec<Arc<AtomicU64>> = if top.is_none() && depth == 0 {
        let v: Vec<Arc<AtomicU64>> = subdirs.iter().map(|_| Arc::new(AtomicU64::new(0))).collect();
        *ctx.c.tops.lock().unwrap() = subdirs
            .iter()
            .zip(&v)
            .map(|(p, a)| (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), a.clone()))
            .collect();
        v
    } else {
        Vec::new()
    };

    let children: Vec<DirNode> = subdirs
        .par_iter()
        .enumerate()
        .filter(|(_, p)| !ctx.rules.is_skipped(p))
        .map(|(i, p)| {
            let kind = if quiet { None } else { ctx.rules.classify_dir(p, path) };
            let t = tops.get(i).map(|a| a.as_ref()).or(top);
            let child = walk(ctx, p, quiet || kind.is_some(), t, depth + 1);
            if let Some(kind) = kind {
                ctx.hit(p.clone(), kind, child.bytes);
            }
            child
        })
        .collect();
    finish(ctx, node, (own_bytes, own_files), children, quiet, depth)
}

fn make_ctx<'a>(o: &'a ScanOptions, counters: &'a Counters, cancel: &'a AtomicBool) -> Option<Ctx<'a>> {
    let dev = fsmeta::meta(&fs::metadata(&o.root).ok()?).dev;
    Some(Ctx {
        o,
        rules: Rules::new(&crate::settings::home()),
        dev,
        now: rules::now(),
        c: counters,
        cancel,
        hardlinks: Mutex::new(HashSet::new()),
        large: Mutex::new(BinaryHeap::new()),
        hits: Mutex::new(Vec::new()),
    })
}

fn collect(ctx: Ctx) -> (Vec<FileEntry>, Vec<Hit>) {
    let large: Vec<FileEntry> = ctx
        .large
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|Reverse((bytes, path, modified))| FileEntry { path, bytes, modified })
        .collect();
    (large, ctx.hits.into_inner().unwrap())
}

impl ScanOptions {
    /// Options that change what a scan reports. A cached result is only reusable with the same ones.
    pub fn sig(&self) -> String {
        format!(
            "v2;{};{};{};{};{};{};{}",
            self.large_file_bytes, self.large_file_cap, self.keep_dir_bytes, self.stale_days,
            self.dropbox_days, self.dropbox_min_bytes, self.suggest_min_bytes
        )
    }
}

pub fn scan(o: &ScanOptions, counters: &Counters, cancel: &AtomicBool) -> Option<ScanResult> {
    let started = Instant::now();
    let event_id = crate::changes::current_id();
    let ctx = make_ctx(o, counters, cancel)?;
    let tree = walk(&ctx, &o.root, false, None, 0);
    if cancel.load(Relaxed) {
        return None;
    }
    let (mut large, hits) = collect(ctx);
    large.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    let home = crate::settings::home();
    let suggestions = rules::suggestions(hits, &home, &SuggestOpts { stale_days: o.stale_days, min_bytes: o.suggest_min_bytes });
    let now = rules::now();
    Some(ScanResult {
        root: o.root.display().to_string(),
        total_bytes: tree.bytes,
        files: counters.files.load(Relaxed),
        dirs: counters.dirs.load(Relaxed),
        errors: counters.errors.load(Relaxed),
        duration_ms: started.elapsed().as_millis() as u64,
        finished_at: now,
        large_files: large,
        tree,
        suggestions,
        event_id,
        opts_sig: o.sig(),
        full_at: now,
        updated_units: None,
        no_access: false,
    })
}

// ---------- incremental ----------

struct Plan<'a> {
    root: &'a Path,
    /// Changed units, relative to root: "", "A" or "A/B".
    units: &'a HashSet<String>,
    reused: Mutex<Vec<String>>,
    reused_own: Mutex<Vec<String>>,
    rewalked: AtomicU64,
}

impl Plan<'_> {
    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(self.root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default()
    }
    fn touches(&self, rel: &str) -> bool {
        rel.is_empty() || self.units.iter().any(|u| u == rel || u.starts_with(&format!("{rel}{}", std::path::MAIN_SEPARATOR)))
    }
}

/// Rebuild `path` from the previous node, re-reading only what changed.
/// `kind` is how the parent classified this folder (e.g. node_modules, a known cache).
fn update(ctx: &Ctx, plan: &Plan, path: &Path, prev: Option<&DirNode>, depth: u32, kind: Option<HitKind>) -> DirNode {
    let rel = plan.rel(path);
    let rewalk = |kind: Option<HitKind>| {
        plan.rewalked.fetch_add(1, Relaxed);
        let n = walk(ctx, path, kind.is_some(), None, depth);
        if let Some(k) = kind {
            ctx.hit(path.to_path_buf(), k, n.bytes);
        }
        n
    };
    let Some(prev) = prev else { return rewalk(kind) };
    if !plan.touches(&rel) {
        // untouched: reuse as is (its suggestions and large files are kept too)
        ctx.c.files.fetch_add(prev.files, Relaxed);
        ctx.c.bytes.fetch_add(prev.bytes, Relaxed);
        plan.reused.lock().unwrap().push(prev.path.clone());
        return prev.clone();
    }
    if depth >= 2 || kind.is_some() || !prev.complete {
        return rewalk(kind);
    }
    let node = new_node(path);
    let direct = plan.units.contains(&rel);
    let (own, subdirs) = if direct {
        // entries directly in this folder changed: re-read them (files, added/removed folders)
        let Some((b, f, s)) = list_dir(ctx, path, false) else { return node };
        ((b, f), s)
    } else {
        ctx.c.files.fetch_add(prev.own_files, Relaxed);
        ctx.c.bytes.fetch_add(prev.own_bytes, Relaxed);
        plan.reused_own.lock().unwrap().push(prev.path.clone());
        ((prev.own_bytes, prev.own_files), prev.children.iter().map(|c| PathBuf::from(&c.path)).collect())
    };
    let children: Vec<DirNode> = subdirs
        .par_iter()
        .filter(|p| !ctx.rules.is_skipped(p))
        .map(|p| {
            let child_prev = prev.children.iter().find(|c| Path::new(&c.path) == p.as_path());
            let k = ctx.rules.classify_dir(p, path);
            update(ctx, plan, p, child_prev, depth + 1, k)
        })
        .collect();
    finish(ctx, node, own, children, false, depth)
}

/// Rescan only the units FSEvents reported as changed since `prev` was taken.
pub fn incremental(
    o: &ScanOptions,
    prev: &ScanResult,
    units: &HashSet<String>,
    event_id: u64,
    counters: &Counters,
    cancel: &AtomicBool,
) -> Option<ScanResult> {
    use crate::model::Category;
    let started = Instant::now();
    let ctx = make_ctx(o, counters, cancel)?;
    let plan = Plan { root: &o.root, units, reused: Mutex::new(Vec::new()), reused_own: Mutex::new(Vec::new()), rewalked: AtomicU64::new(0) };
    let tree = update(&ctx, &plan, &o.root, Some(&prev.tree), 0, None);
    if cancel.load(Relaxed) {
        return None;
    }
    let (new_large, hits) = collect(ctx);
    let reused = plan.reused.into_inner().unwrap();
    let reused_own: HashSet<String> = plan.reused_own.into_inner().unwrap().into_iter().collect();
    let under = |p: &str| reused.iter().any(|r| p == r || p.starts_with(&format!("{r}{}", std::path::MAIN_SEPARATOR)));
    let parent_of = |p: &str| Path::new(p).parent().map(|x| x.display().to_string()).unwrap_or_default();

    let mut large: Vec<FileEntry> = prev
        .large_files
        .iter()
        .filter(|f| under(&f.path) || reused_own.contains(&parent_of(&f.path)))
        .cloned()
        .chain(new_large)
        .collect();
    large.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    large.dedup_by(|a, b| a.path == b.path);
    large.truncate(o.large_file_cap);

    let home = crate::settings::home();
    let mut suggestions: Vec<_> = prev
        .suggestions
        .iter()
        .filter(|s| !matches!(s.category, Category::Docker | Category::DeviceBackups | Category::System))
        .filter(|s| {
            let Some(p) = &s.path else { return false };
            under(p) || (matches!(s.category, Category::Downloads | Category::Dropbox) && reused_own.contains(&parent_of(p)))
        })
        .cloned()
        .collect();
    suggestions.extend(rules::suggestions(hits, &home, &SuggestOpts { stale_days: o.stale_days, min_bytes: o.suggest_min_bytes }));
    suggestions.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    let mut seen = HashSet::new();
    suggestions.retain(|s| seen.insert(s.id.clone()));

    Some(ScanResult {
        root: o.root.display().to_string(),
        total_bytes: tree.bytes,
        files: tree.files,
        dirs: prev.dirs,
        errors: counters.errors.load(Relaxed),
        duration_ms: started.elapsed().as_millis() as u64,
        finished_at: rules::now(),
        large_files: large,
        tree,
        suggestions,
        event_id,
        opts_sig: o.sig(),
        full_at: prev.full_at,
        updated_units: Some(plan.rewalked.load(Relaxed) as u32),
        no_access: false,
    })
}

/// Shared cancel flag + counters for one running scan.
pub struct Running {
    pub counters: Arc<Counters>,
    pub cancel: Arc<AtomicBool>,
}
