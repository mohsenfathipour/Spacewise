//! `cargo run --release --example apps`: list apps and the leftovers of the 3 largest.
use spacewise_lib::{apps, disk::format_gb, settings::home};
fn main() {
    let h = home();
    let t = std::time::Instant::now();
    let list = apps::list(&h, Some(&std::env::temp_dir().join("spacewise-icons")));
    std::fs::write(std::env::temp_dir().join("spacewise-apps.json"), serde_json::to_vec(&list).unwrap()).unwrap();
    println!("{} apps in {} ms, total {}", list.len(), t.elapsed().as_millis(), format_gb(list.iter().map(|a| a.bytes).sum()));
    for a in list.iter().take(15) {
        let used = a.last_used.map(|u| format!("{} days ago", (spacewise_lib::rules::now() - u) / 86400)).unwrap_or("never/unknown".into());
        println!("{:>9}  {:<28} {:<40} last used {used}{}", format_gb(a.bytes), a.name, a.bundle_id, if a.needs_admin { " [root]" } else { "" });
    }
    for a in list.iter().filter(|a| ["PhpStorm", "Google Chrome", "Docker", "Cursor"].contains(&a.name.as_str())) {
        println!("\nLeftovers of {}:", a.name);
        for l in apps::leftovers_for(&h, &a.path).unwrap_or_default() {
            println!("  {:>9}  {:<20} {}{}", format_gb(l.bytes), l.kind, l.path.replace(h.to_str().unwrap(), "~"), if l.default_on { "" } else { "  (off by default)" });
        }
    }
}
