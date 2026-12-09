//! Scan history and "what grew".
//!
//! After every scan we keep a snapshot: the size of each folder in the pruned tree
//! (folders ≥ the tree threshold, 25 MB), plus disk used. Growth compares two snapshots
//! and reports the *deepest* folders that explain the change, not every ancestor.

use crate::model::{DirNode, ScanResult};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Folders below this size are not in the tree, so a folder that appears "new" may have
/// existed before at up to this size.
pub const TREE_MIN: u64 = 25_000_000;
const MAX_SNAPSHOTS: usize = 120;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    pub at: i64,
    pub disk_used: u64,
    pub disk_total: u64,
    pub home: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Snapshot {
    pub meta: Meta,
    /// (path relative to home, allocated bytes)
    pub dirs: Vec<(String, u64)>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GrowthItem {
    pub path: String,
    pub before: u64,
    pub after: u64,
    pub delta: i64,
    /// Not in the earlier snapshot (new, or under 25 MB then).
    pub is_new: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Growth {
    pub base: Meta,
    pub current: Meta,
    pub requested_days: u32,
    pub grew: Vec<GrowthItem>,
    pub shrank: Vec<GrowthItem>,
}

pub fn snapshot(r: &ScanResult, disk_used: u64, disk_total: u64) -> Snapshot {
    let mut dirs = Vec::new();
    fn flat(n: &DirNode, root: &str, out: &mut Vec<(String, u64)>) {
        let rel = n.path.strip_prefix(root).unwrap_or(&n.path).trim_start_matches(['/', '\\']).to_string();
        out.push((rel, n.bytes));
        for c in &n.children {
            flat(c, root, out);
        }
    }
    flat(&r.tree, &r.root, &mut dirs);
    Snapshot { meta: Meta { at: r.finished_at, disk_used, disk_total, home: r.total_bytes }, dirs }
}

fn index_path(dir: &Path) -> PathBuf {
    dir.join("index.json")
}

pub fn list(dir: &Path) -> Vec<Meta> {
    std::fs::read(index_path(dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn load(dir: &Path, at: i64) -> Option<Snapshot> {
    serde_json::from_slice(&std::fs::read(dir.join(format!("{at}.json"))).ok()?).ok()
}

/// Save a snapshot and thin the history: everything from the last 14 days, then one
/// snapshot per day, at most MAX_SNAPSHOTS in total.
pub fn save(dir: &Path, s: &Snapshot) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(format!("{}.json", s.meta.at)), serde_json::to_vec(s)?)?;
    let mut metas = list(dir);
    metas.retain(|m| m.at != s.meta.at);
    metas.push(s.meta.clone());
    metas.sort_by_key(|m| m.at);

    let recent = s.meta.at - 14 * 86_400;
    let mut keep: Vec<Meta> = Vec::new();
    for m in metas {
        let same_day = keep.last().map_or(false, |k: &Meta| k.at / 86_400 == m.at / 86_400);
        if m.at < recent && same_day {
            let _ = std::fs::remove_file(dir.join(format!("{}.json", m.at)));
        } else {
            keep.push(m);
        }
    }
    while keep.len() > MAX_SNAPSHOTS {
        let m = keep.remove(0);
        let _ = std::fs::remove_file(dir.join(format!("{}.json", m.at)));
    }
    std::fs::write(index_path(dir), serde_json::to_vec(&keep)?)
}

/// Pick the latest snapshot and the one closest to `days` before it (or the oldest one we have).
pub fn growth(dir: &Path, days: u32, home: &Path, min: u64) -> Option<Growth> {
    let metas = list(dir);
    let cur = metas.last()?.clone();
    let target = cur.at - days as i64 * 86_400;
    let base = metas
        .iter()
        .filter(|m| m.at <= target)
        .max_by_key(|m| m.at)
        .or_else(|| metas.iter().find(|m| m.at < cur.at))?
        .clone();
    let a = load(dir, base.at)?;
    let b = load(dir, cur.at)?;
    let (grew, shrank) = diff(&a, &b, min);
    let abs = |items: Vec<GrowthItem>| -> Vec<GrowthItem> {
        items
            .into_iter()
            .map(|mut i| {
                i.path = home.join(&i.path).display().to_string();
                i
            })
            .collect()
    };
    Some(Growth { base, current: cur, requested_days: days, grew: abs(grew), shrank: abs(shrank) })
}

fn parent(rel: &str) -> Option<&str> {
    if rel.is_empty() {
        None
    } else {
        Some(rel.rsplit_once(['/', '\\']).map(|(p, _)| p).unwrap_or(""))
    }
}

/// Deepest folders whose change is not mostly explained by one of their sub-folders.
pub fn diff(a: &Snapshot, b: &Snapshot, min: u64) -> (Vec<GrowthItem>, Vec<GrowthItem>) {
    let before: HashMap<&str, u64> = a.dirs.iter().map(|(p, s)| (p.as_str(), *s)).collect();
    let after: HashMap<&str, u64> = b.dirs.iter().map(|(p, s)| (p.as_str(), *s)).collect();
    let mut paths: Vec<&str> = before.keys().chain(after.keys()).copied().collect();
    paths.sort_unstable();
    paths.dedup();

    let delta = |p: &str| after.get(p).copied().unwrap_or(0) as i64 - before.get(p).copied().unwrap_or(0) as i64;
    // largest growth / shrink among each folder's direct children
    let mut child_up: HashMap<&str, i64> = HashMap::new();
    let mut child_down: HashMap<&str, i64> = HashMap::new();
    for &p in &paths {
        if let Some(par) = parent(p) {
            let d = delta(p);
            let up = child_up.entry(par).or_insert(0);
            *up = (*up).max(d);
            let down = child_down.entry(par).or_insert(0);
            *down = (*down).min(d);
        }
    }

    let min = min as i64;
    let mut grew = Vec::new();
    let mut shrank = Vec::new();
    for &p in &paths {
        if p.is_empty() {
            continue; // home itself is the summary, not an item
        }
        let d = delta(p);
        let item = || GrowthItem {
            path: p.to_string(),
            before: before.get(p).copied().unwrap_or(0),
            after: after.get(p).copied().unwrap_or(0),
            delta: d,
            is_new: !before.contains_key(p),
        };
        if d >= min && child_up.get(p).copied().unwrap_or(0) < d * 6 / 10 {
            grew.push(item());
        } else if d <= -min && child_down.get(p).copied().unwrap_or(0) > d * 6 / 10 {
            shrank.push(item());
        }
    }
    grew.sort_by(|x, y| y.delta.cmp(&x.delta));
    shrank.sort_by(|x, y| x.delta.cmp(&y.delta));
    grew.truncate(20);
    shrank.truncate(10);
    (grew, shrank)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(dirs: &[(&str, u64)]) -> Snapshot {
        Snapshot {
            meta: Meta { at: 0, disk_used: 0, disk_total: 0, home: 0 },
            dirs: dirs.iter().map(|(p, s)| (p.to_string(), *s)).collect(),
        }
    }

    #[test]
    fn reports_deepest_cause() {
        const G: u64 = 1_000_000_000;
        let a = snap(&[("", 10 * G), ("Documents", 5 * G), ("Documents/db", 1 * G), ("Library", 4 * G), ("Library/Caches", 3 * G)]);
        let b = snap(&[
            ("", 13 * G),
            ("Documents", 8 * G),          // +3: explained by Documents/db
            ("Documents/db", 4 * G),       // +3 → reported
            ("Library", 3 * G),            // −1: explained by Caches
            ("Library/Caches", 2 * G),     // −1 → reported
            ("Downloads", G / 2),          // new, +0.5
        ]);
        let (grew, shrank) = diff(&a, &b, 100_000_000);
        let g: Vec<&str> = grew.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(g, vec!["Documents/db", "Downloads"]);
        assert!(grew[1].is_new);
        assert_eq!(shrank.len(), 1);
        assert_eq!(shrank[0].path, "Library/Caches");
    }

    #[test]
    fn spread_growth_reports_parent() {
        const M: u64 = 1_000_000;
        // 300 MB spread over three children of 100 MB: no single child explains it
        let a = snap(&[("", 0), ("P", 300 * M), ("P/a", 100 * M), ("P/b", 100 * M), ("P/c", 100 * M)]);
        let b = snap(&[("", 0), ("P", 600 * M), ("P/a", 200 * M), ("P/b", 200 * M), ("P/c", 200 * M)]);
        let (grew, _) = diff(&a, &b, 150 * M);
        assert_eq!(grew.len(), 1);
        assert_eq!(grew[0].path, "P");
    }
}
