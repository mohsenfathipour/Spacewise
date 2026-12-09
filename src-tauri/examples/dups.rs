//! Headless duplicate search of $HOME: `cargo run --release --example dups [out.json]`
use std::sync::atomic::AtomicBool;
use spacewise_lib::{disk::format_gb, duplicates::*, settings::home};

fn main() {
    let r = find(&home(), 1_000_000, false, &DupCounters::default(), &AtomicBool::new(false)).unwrap();
    println!(
        "{} files listed, {} same-size candidates, {} hashed, {} groups, wasted {} in {} ms",
        r.scanned_files, r.candidates, format_gb(r.hashed_bytes), r.groups.len(),
        format_gb(r.groups.iter().map(|g| g.wasted).sum()), r.duration_ms
    );
    for g in r.groups.iter().take(12) {
        println!("\n{} × {} (wasted {})", g.files.len(), format_gb(g.size), format_gb(g.wasted));
        for (i, f) in g.files.iter().enumerate() {
            println!("  {} {}", if i == g.keep { "keep" } else { "    " }, f.path);
        }
    }
    if let Some(out) = std::env::args().nth(1) {
        std::fs::write(out, serde_json::to_vec(&r).unwrap()).unwrap();
    }
}
