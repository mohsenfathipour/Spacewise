//! End-to-end check: full scan → change a file → incremental scan → compare with a fresh full scan.
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use spacewise_lib::{disk::format_gb, fsevents, scanner::*, settings::home};

fn opts() -> ScanOptions {
    ScanOptions { root: home(), large_file_bytes: 100_000_000, large_file_cap: 300, keep_dir_bytes: 25_000_000,
        stale_days: 30, dropbox_days: 60, dropbox_min_bytes: 20_000_000, suggest_min_bytes: 20_000_000 }
}

fn main() {
    let o = opts();
    let no = AtomicBool::new(false);
    let t = Instant::now();
    let a = scan(&o, &Counters::default(), &no).unwrap();
    println!("full #1: {} in {:?}", format_gb(a.total_bytes), t.elapsed());

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.incr-test");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("blob.bin"), vec![7u8; 120_000_000]).unwrap();
    std::thread::sleep(Duration::from_secs(3));

    let t = Instant::now();
    let start = fsevents::current_id();
    let units: HashSet<String> = match fsevents::changed_since(&o.root, a.event_id, start, Duration::from_secs(30)) {
        fsevents::Changes::Dirs(d) => fsevents::units(&o.root, &d),
        fsevents::Changes::Everything(why) => panic!("journal said everything: {why}"),
    };
    let mut sample: Vec<&String> = units.iter().collect();
    sample.sort();
    println!("{} changed units: {:?}", units.len(), &sample[..sample.len().min(12)]);
    let b = incremental(&o, &a, &units, start, &Counters::default(), &no).unwrap();
    println!("incremental: {} in {:?}, re-read {} folders", format_gb(b.total_bytes), t.elapsed(), b.updated_units.unwrap());

    let c = scan(&o, &Counters::default(), &no).unwrap();
    println!("full #2: {}", format_gb(c.total_bytes));
    let diff = b.total_bytes as i64 - c.total_bytes as i64;
    println!("incremental vs full #2: {:+.1} MB (activity between the two scans counts here)", diff as f64 / 1e6);
    let has_blob = |r: &spacewise_lib::model::ScanResult| r.large_files.iter().any(|f| f.path.ends_with(".incr-test/blob.bin"));
    println!("blob in large files: full#1={} incremental={} full#2={}", has_blob(&a), has_blob(&b), has_blob(&c));
    let ids = |r: &spacewise_lib::model::ScanResult| r.suggestions.iter().map(|s| s.id.clone()).collect::<HashSet<_>>();
    let (ib, ic) = (ids(&b), ids(&c));
    println!("suggestions: incremental {} / full {} · only in incremental {:?} · only in full {:?}",
        ib.len(), ic.len(), ib.difference(&ic).take(5).collect::<Vec<_>>(), ic.difference(&ib).take(5).collect::<Vec<_>>());
    std::fs::remove_dir_all(&dir).unwrap();
}
