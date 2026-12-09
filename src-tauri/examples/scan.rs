//! Headless scan of $HOME: `cargo run --example scan`
use spacewise_lib::{disk, docker, scanner::*};
use std::sync::atomic::AtomicBool;

fn main() {
    let o = ScanOptions {
        root: spacewise_lib::settings::home(),
        large_file_bytes: 100_000_000,
        large_file_cap: 300,
        keep_dir_bytes: 25_000_000,
        stale_days: 30,
        dropbox_days: 60,
        dropbox_min_bytes: 20_000_000,
        suggest_min_bytes: 20_000_000,
    };
    let c = Counters::default();
    let r = scan(&o, &c, &AtomicBool::new(false)).unwrap();
    let g = |b: u64| disk::format_gb(b);
    println!("scanned {} files, {} dirs, {} errors in {} ms; total {}", r.files, r.dirs, r.errors, r.duration_ms, g(r.total_bytes));
    println!("\nTop folders:");
    for c in r.tree.children.iter().take(12) { println!("  {:>9}  {}", g(c.bytes), c.name); }
    println!("\nLargest files:");
    for f in r.large_files.iter().take(10) { println!("  {:>9}  {}", g(f.bytes), f.path); }
    if let Some(out) = std::env::args().nth(1) {
        let mut full = r.clone();
        full.suggestions.extend(docker::suggestions());
        full.suggestions.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        std::fs::write(&out, serde_json::to_vec(&full).unwrap()).unwrap();
    }
    let mut s = r.suggestions; s.extend(docker::suggestions()); s.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    println!("\nSuggestions ({}, total {}):", s.len(), g(s.iter().map(|x| x.bytes).sum()));
    for x in s.iter().take(40) { println!("  {:>9}  {:<8} {:?}  {}  — {}", g(x.bytes), format!("{:?}", x.risk), x.category, x.title, x.detail); }
}
