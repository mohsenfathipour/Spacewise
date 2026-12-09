# Spacewise — Feature List

Stack: Tauri 2 (Rust core + minimal web UI), macOS menu bar app + dashboard window.

## Apps reviewed

| App | Strength worth taking | Gap we fill |
|---|---|---|
| DaisyDisk | Fast scan, sunburst map, "collector" staging before delete | Shows size, not *what is safe to delete* |
| GrandPerspective / MacDirStat | Treemap, free | No suggestions, dated UI |
| OmniDiskSweeper / ncdu / dua / dust | Sorted size tree, keyboard-first, very fast (dua/dust are Rust) | No GUI / no recommendations |
| CleanMyMac / BuhoCleaner | "Smart scan" with categories, menu bar free-space widget | Opaque, paid, little dev awareness |
| Czkawka (Rust) | Duplicates, similar images, empty folders, big files | No menu bar, no dev caches |
| DevCleaner for Xcode | DerivedData / simulators / device support | Xcode only |
| kondo / npkill / ClearDisk / cdm | Find stale node_modules/target; itemized list before delete | Single-purpose or CLI only |
| macOS Storage settings | Built-in, zero install | Coarse, no detail |

## MVP (v0.1)

1. **Menu bar status**: free space always visible (e.g. `6.8 GB`), colour turns amber/red under thresholds.
2. **Dashboard**: usage bar, "reclaimable" total, top categories, last scan time.
3. **Fast parallel scanner** (rayon/jwalk), counts *allocated* bytes (not logical size), hard-link aware, does not cross volumes, skips cloud placeholders, cancelable, live progress.
4. **Largest files & folders**: sortable list + drill-down tree; filter by size/age/type; Reveal in Finder; Quick Look.
5. **Suggestions engine** — each suggestion has category, size, *why*, risk level (Safe / Review / Careful), and how to regenerate:
   - Build artifacts: `node_modules`, Rust `target/`, `.venv`, `build/`, `dist/`, `.next`, `.gradle` — only in projects not touched for N days.
   - Xcode: DerivedData, Archives, iOS DeviceSupport, unavailable simulators (`xcrun simctl delete unavailable`).
   - Docker: dangling images, stopped containers, build cache, unused volumes (via `docker system df` / `prune`) + Docker.raw size.
   - Package caches: Homebrew, npm/pnpm/yarn, pip, cargo registry, Gradle/Maven, CocoaPods.
   - System: `~/Library/Caches`, logs, old Downloads (DMG/ZIP/PKG installers), Trash size.
6. **Review & clean flow**: checkbox list → summary ("free 24.3 GB?") → action. Default = Move to Trash; "Delete permanently" only for regenerable caches, with explicit confirmation. Tool-native commands (docker prune, brew cleanup, simctl) preferred over raw rm.
7. **Safety**: never touch system paths, Dropbox/iCloud internals, or open files; allow-list/ignore-list; action log with undo (restore from Trash).
8. **Background monitor**: launch-at-login, checks free space every few minutes, notification below threshold (default 10 GB) with a link to suggestions. Never deletes on its own.

## Done after v0.1

- Visual dashboard: segmented disk bar, ranked "where the space can come from", folder treemap, hover tooltips.
- Duplicate finder: size → head/tail hash → full BLAKE3; skips ~/Library, hidden dirs, git repos (opt-in), bundles, online-only files; re-verifies before trashing; never removes every copy.
- Animated scan view: radar, live race of top folders, path ticker.
- Growth: snapshot per scan, daily background scan, 1/7/30-day comparison of the deepest folders that grew or shrank, usage-over-time charts.

- Incremental rescans: FSEvents history since the last scan; only changed top-level folders are re-read. Falls back to a full scan when events were dropped, settings changed, or the last full scan is over 7 days old. Option-click Rescan forces a full scan.
- iPhone/iPad backups, Mail downloads, Time Machine local snapshots (`tmutil`, asks for your password).
- Apps: size, last used (Spotlight), icons; select unused; uninstall moves the app and its leftovers (caches, prefs, containers, saved state, vendor folders) to Trash. Refuses while the app is running.

## v0.2

- Dropbox: one-click online-only. Today it suggests and reveals in Finder, because Dropbox has no public API for this.

## v0.2: Windows and Linux

- [x] Windows: Recycle Bin, `%TEMP%` and developer caches, installed programs and Store apps with their own uninstallers, OneDrive kept out of suggestions
- [x] Linux: XDG Trash, `~/.cache`, Flatpak, Snap, AppImage and `.deb` apps
- [x] Fast rescans from a file watcher while the app runs
- [x] CI builds `.exe`/`.msi` and `.deb`/`.rpm`/`.AppImage` and attaches them to each release

## Later

- Similar image detection, rules ("always clean X older than 30d"), CLI mode sharing the same Rust core, export report.
