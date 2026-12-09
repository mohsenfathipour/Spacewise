# Spacewise

A macOS menu bar app (Rust + Tauri 2) that shows free space at a glance, finds large files, and suggests what is safe to clean. It never deletes anything without your approval.

See [FEATURES.md](FEATURES.md) for the feature list and roadmap.

## Install

Download `Spacewise_<version>_aarch64.dmg` from [Releases](https://github.com/mohsenfathipour/Spacewise/releases), open it and drag Spacewise to Applications. Requires an Apple Silicon Mac with macOS 12 or later.

The build is not notarized yet, so macOS blocks the first launch. Either open System Settings → Privacy & Security and click **Open Anyway**, or run:

```sh
xattr -dr com.apple.quarantine /Applications/Spacewise.app
```

Then give Spacewise Full Disk Access (see [Permissions](#permissions)) so it can measure everything.

## Run from source

```sh
npm install                 # Tauri CLI only
npm run dev                 # dev build with the window open
# or, without the CLI:
cd src-tauri && cargo build && ./target/debug/spacewise
```

Build a standalone `.app` (needs about 2 GB free for the release build):

```sh
npm run build               # → src-tauri/target/release/bundle/macos/Spacewise.app
```

Headless scan, useful to check the rules:

```sh
cd src-tauri && cargo run --release --example scan [out.json]
```

## Layout

| Path | What |
|---|---|
| `src-tauri/src/scanner.rs` | Parallel walker (rayon): allocated bytes, no symlinks, one volume, hard links counted once, pruned tree |
| `src-tauri/src/rules.rs` | Known cache locations, build-artifact detection, protected paths, suggestion text |
| `src-tauri/src/docker.rs` | Docker reclaimable space via `docker system df`; whitelisted prune commands |
| `src-tauri/src/actions.rs` | Trash / permanent delete / empty Trash / reveal, all behind `check_path` |
| `src-tauri/src/fsevents.rs` | FSEvents history query used for incremental rescans |
| `src-tauri/src/duplicates.rs` | Duplicate finder (size → head/tail hash → full BLAKE3) |
| `src-tauri/src/history.rs` | Scan snapshots and the "what grew" diff |
| `src-tauri/src/apps.rs` | App list, last-used dates, icons, leftover files |
| `src-tauri/src/extras.rs` | Device backups, Time Machine local snapshots |
| `src-tauri/src/lib.rs` | Tauri commands, tray title, low-space monitor and notification |
| `ui/` | Plain HTML/CSS/JS, no build step |

## Safety

- Everything outside `$HOME`, symlinks, and top-level folders (`~/Documents`, `~/Library/Caches`, …) are refused.
- Cloud storage, iCloud, Docker's disk image, `~/.dropbox`, `~/.ssh` and keychains are never touched.
- Permanent delete is only accepted for items the last scan marked as regenerable.
- Docker actions run only `image prune -a`, `builder prune`, or `container prune`. Volumes are never pruned.

## Dropbox

Dropbox runs in legacy mode here, and there is no supported way for another app to set a file to online-only. The app lists large, old Dropbox files and opens them in Finder, where you choose **Make online-only**. Note that deleting a Dropbox file also deletes it from Dropbox.

## Permissions

Some folders (Mail, Safari, other apps' containers) can only be measured with **Full Disk Access**. Settings has a button that opens the right Privacy pane.

## License

[MIT](LICENSE)
