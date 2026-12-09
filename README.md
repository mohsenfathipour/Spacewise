<div align="center">

<img src="docs/icon.png" width="128" height="128" alt="Spacewise app icon">

# Spacewise

**Free up disk space safely, on macOS, Windows and Linux.**<br>
A fast, open-source menu bar and tray storage manager written in Rust. It finds large files, developer junk, duplicates and unused apps, and explains what is safe to remove.<br>
Nothing is deleted without your approval.

[![Latest release](https://img.shields.io/github/v/release/mohsenfathipour/Spacewise?style=flat-square&color=30b886)](https://github.com/mohsenfathipour/Spacewise/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/mohsenfathipour/Spacewise/total?style=flat-square&color=257de0)](https://github.com/mohsenfathipour/Spacewise/releases)
[![macOS 12+](https://img.shields.io/badge/macOS-12%2B-111?style=flat-square&logo=apple)](https://github.com/mohsenfathipour/Spacewise/releases/latest)
[![Windows 10+](https://img.shields.io/badge/Windows-10%2B-0078d4?style=flat-square)](#windows-beta)
[![Linux](https://img.shields.io/badge/Linux-x64-f8bf00?style=flat-square&logo=linux&logoColor=white)](#linux-beta)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square&logo=rust)](https://www.rust-lang.org)
[![Tauri 2](https://img.shields.io/badge/Tauri-2-24c8db?style=flat-square&logo=tauri)](https://tauri.app)
[![MIT license](https://img.shields.io/github/license/mohsenfathipour/Spacewise?style=flat-square)](LICENSE)

[**Download**](https://github.com/mohsenfathipour/Spacewise/releases/latest) · [Homebrew](#homebrew) · [Windows](#windows-beta) · [Linux](#linux-beta) · [Features](#features) · [What it cleans](#what-it-cleans) · [Safety](#safety) · [FAQ](#faq)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
  <img src="docs/screenshots/overview-light.png" alt="Spacewise main window: free disk space, a bar showing system, your files and space that can be freed, and a ranked list of where the space can come from" width="860">
</picture>

</div>

## Why Spacewise

"Your disk is almost full" usually means hunting through Finder, About This Mac and a few Terminal commands. Disk analyzers show *where* the space went, but not *what is safe to delete*. One-click cleaners hide what they remove.

Spacewise sits between the two:

- 🟢 **Free space in your menu bar**, all the time, with a notification before you run out.
- 🧭 **Suggestions with reasons.** Every item says what it is, why it's safe, and how it comes back (for example "Recreated by `npm install`").
- 🛠️ **Built for developers.** Knows about `node_modules`, Rust `target/`, Python virtualenvs, Xcode DerivedData, simulators, Docker images and a dozen package caches.
- 🗑️ **You decide.** Items go to the Trash by default. Permanent delete is only offered for things that regenerate.
- ⚡ **Fast.** A parallel Rust scanner reads a full home folder in about 20 seconds, and rescans only what changed since last time.

## Features

<table>
<tr>
<td width="50%" valign="top">

### Suggestions
Ranked by how much space each category can give back, grouped by risk: **Safe**, **Review**, **Careful**. Select the safe ones in one click.

</td>
<td width="50%" valign="top">

### Folder map
A treemap of your home folder. Click into any folder to see what's inside, with sizes measured as real disk usage, not file length.

</td>
</tr>
<tr>
<td><img src="docs/screenshots/overview-dark.png" alt="Suggestions ranked by reclaimable space"></td>
<td><img src="docs/screenshots/folders.png" alt="Treemap of the home folder"></td>
</tr>
<tr>
<td valign="top">

### What grew this week
Compare with 1, 7 or 30 days ago and see the exact folders that grew or shrank. Charts of disk and home-folder usage over time.

</td>
<td valign="top">

### App uninstaller
Every app with its size and when you last opened it. **Select unused** picks apps idle for 90+ days. Uninstall removes the app *and* its leftovers: caches, preferences, containers, saved state.

</td>
</tr>
<tr>
<td><img src="docs/screenshots/growth.png" alt="Growth over the last 7 days"></td>
<td><img src="docs/screenshots/apps.png" alt="App list with last-used dates and sizes"></td>
</tr>
<tr>
<td valign="top">

### Duplicate finder
Finds identical files by content (size, then a quick hash, then a full BLAKE3 hash). Keeps the copy in the best place and never removes every copy.

</td>
<td valign="top">

### Live scan
Watch the biggest folders race as the scan runs. Later scans re-read only the folders that changed: from the FSEvents journal on macOS, and from a file watcher while Spacewise runs on Windows and Linux.

</td>
</tr>
<tr>
<td><img src="docs/screenshots/duplicates.png" alt="Duplicate files grouped with the copy to keep"></td>
<td><img src="docs/screenshots/scanning.png" alt="Scan in progress"></td>
</tr>
</table>

Also included: a **large files** list, **Dropbox** files you can make online-only, **low-space notifications**, a **daily background scan**, **launch at login**, light and dark mode, and keyboard shortcuts.

## What it cleans

| Category | Examples | How it comes back |
|---|---|---|
| Build output | `node_modules`, Rust `target/`, `.venv`, `.next`, `dist/`, Gradle `build/` | Your next install or build |
| Xcode | DerivedData, Archives, iOS DeviceSupport, simulator caches | Next build, or reconnecting the device |
| Docker | Unused images, build cache, stopped containers (never volumes) | `docker pull` / next build |
| Package caches | Homebrew, npm, Yarn, pnpm, pip, uv, Poetry, Cargo, Go, Gradle, Maven, Composer, CocoaPods, Playwright, Hugging Face | Downloaded again when needed |
| App caches & logs | `~/Library/Caches`, JetBrains caches, `~/Library/Logs` | The app recreates them |
| Old downloads | Installers and archives you haven't opened in a while | Download again |
| Backups & snapshots | Old iPhone/iPad backups, Time Machine local snapshots, Mail downloads | New backup |
| Trash | Files you already deleted | — |
| Apps | Unused apps and their leftover files | Reinstall |

## Install

### Homebrew

```sh
brew install --cask mohsenfathipour/tap/spacewise
```

Update with `brew upgrade --cask spacewise`. Then follow steps 2 and 3 below.

### Download

1. Download **`Spacewise_<version>_aarch64.dmg`** from the [latest release](https://github.com/mohsenfathipour/Spacewise/releases/latest), open it and drag **Spacewise** to **Applications**.
2. The build isn't notarized yet, so macOS blocks the first launch. Open **System Settings → Privacy & Security** and click **Open Anyway**, or run:
   ```sh
   xattr -dr com.apple.quarantine /Applications/Spacewise.app
   ```
3. Give Spacewise **Full Disk Access** (System Settings → Privacy & Security → Full Disk Access) so it can measure Mail, Safari and app containers. Settings in the app has a button that opens the right pane. Builds aren't notarized with an Apple Developer ID yet. Since 0.1.2 every release is signed with the same certificate, so macOS keeps this permission across updates; if Spacewise ever shows a yellow "can't see everything" banner, turn it off and on again in that list.

Requires an Apple Silicon Mac with macOS 12 Monterey or later.

### Windows (beta)

Download **`Spacewise_<version>_x64-setup.exe`** (or the `.msi`) from the [latest release](https://github.com/mohsenfathipour/Spacewise/releases/latest) and run it. The installer isn't code-signed yet, so SmartScreen may say "Windows protected your PC": click **More info → Run anyway**. Spacewise lives in the system tray (click the arrow near the clock if it's hidden).

On Windows, removed files go to the Recycle Bin, the Apps tab lists installed programs and Microsoft Store apps and runs each program's own uninstaller, and the suggestions cover `AppData\Local\Temp`, crash dumps, developer caches and the Recycle Bin. Requires Windows 10 or 11 (x64) with WebView2, which the installer adds if it's missing.

### Linux (beta)

From the [latest release](https://github.com/mohsenfathipour/Spacewise/releases/latest):

- Debian, Ubuntu: `sudo apt install ./spacewise_<version>_amd64.deb`
- Fedora, openSUSE: `sudo dnf install ./Spacewise-<version>-1.x86_64.rpm`
- Anything else: `chmod +x Spacewise_<version>_amd64.AppImage` and run it.

The tray icon needs a desktop with StatusNotifier support (KDE, Cinnamon, XFCE; on GNOME install the *AppIndicator* extension). The Apps tab covers Flatpak, Snap, AppImage and `.deb` desktop apps; removed files go to the desktop Trash (`~/.local/share/Trash`).

## Safety

Spacewise is built so that a wrong click can't hurt you:

- **Nothing happens without approval.** The app suggests; you select and confirm.
- **Trash first.** Everything goes to the Trash, so you can put it back. Permanent delete is only accepted for items the last scan marked as regenerable.
- **Protected paths.** Anything outside your home folder, symlinks, top-level folders like `~/Documents`, iCloud Drive, Dropbox and other cloud folders, `~/.ssh`, `~/.gnupg`, keychains and Docker's disk image are never touched.
- **Tool-native commands.** Docker cleanup runs only `docker image prune -a`, `docker builder prune` or `docker container prune`. Volumes are never pruned.
- **Running apps are left alone.** The uninstaller refuses to remove an app that is open.
- **Local only.** No account, no telemetry, no network calls. Your file list never leaves your Mac.

## FAQ

<details>
<summary><b>How do I free up disk space on my Mac?</b></summary>

Open Spacewise, wait for the first scan, and start with the **Safe** items on the Suggestions tab: package caches, build output of projects you haven't touched in a while, Xcode DerivedData and the Trash. They usually add up to tens of gigabytes on a developer machine. Then check **Large files**, **Duplicates** and **Apps** for things you no longer need.
</details>

<details>
<summary><b>Is it safe to delete <code>node_modules</code>, <code>target/</code> or DerivedData?</b></summary>

Yes. They are generated from your source code and come back on the next `npm install`, `cargo build` or Xcode build. Spacewise marks folders in projects you touched in the last 30 days as **Review**, because rebuilding them takes time.
</details>

<details>
<summary><b>What is "System Data" and can Spacewise clean it?</b></summary>

macOS counts caches, logs, Time Machine local snapshots, iPhone backups and app data as System Data. Spacewise finds the parts that live in your home folder and the local snapshots, and shows exactly what each one is. It doesn't touch macOS system files.
</details>

<details>
<summary><b>Why does it need Full Disk Access?</b></summary>

Without it macOS hides some folders (Mail, Safari, other apps' containers) and the numbers come out too low. Spacewise only reads sizes; it never uploads anything.
</details>

<details>
<summary><b>Can it make Dropbox files online-only?</b></summary>

Dropbox has no public way for another app to do this. Spacewise lists large Dropbox files you haven't opened in a while and shows them in Finder, where you right-click → **Make online-only**. Deleting a Dropbox file would delete it from Dropbox everywhere, so Spacewise never does that.
</details>

<details>
<summary><b>How is it different from DaisyDisk, CleanMyMac or GrandPerspective?</b></summary>

Disk analyzers like DaisyDisk and GrandPerspective show where space went; Spacewise also tells you what is safe to remove and why. Unlike all-in-one cleaners it is free, open source, works offline, knows developer tools, and shows every item before anything is removed.
</details>

<details>
<summary><b>Does it work on Intel Macs?</b></summary>

Not the current download. You can [build it from source](#build-from-source) on an Intel Mac; a universal build is planned.
</details>

## Build from source

Needs Rust (stable) and Node.js.

### Run from source

```sh
npm install                 # Tauri CLI only
npm run dev                 # dev build with the window open
# or, without the CLI:
cd src-tauri && cargo build && ./target/debug/spacewise
```

Build a signed release and a DMG in `dist/`:

```sh
./scripts/release.sh
```

The script signs with a local self-signed "Spacewise Local Signing" certificate if one is set up in `~/.spacewise-signing/`, so macOS keeps Full Disk Access across your own rebuilds; otherwise it signs ad hoc. It also writes `dist/release-notes.md` from [`docs/release-notes-template.md`](docs/release-notes-template.md), with the version and checksum filled in, and updates the Homebrew cask if [`homebrew-tap`](https://github.com/mohsenfathipour/homebrew-tap) is checked out next to this repo.

Build a standalone `.app` (needs about 2 GB free for the release build):

```sh
npm run build               # → src-tauri/target/release/bundle/macos/Spacewise.app
```

Headless scan, useful to check the rules:

```sh
cd src-tauri && cargo run --release --example scan [out.json]
```

### Project layout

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

## Roadmap

See [FEATURES.md](FEATURES.md). Next up: signed and notarized builds, a universal (Intel + Apple Silicon) binary, similar-image detection and cleanup rules.

## Contributing

Issues and pull requests are welcome. If Spacewise misses a cache or build folder you know is safe to remove, open an issue with the path and how it is regenerated — new rules live in [`src-tauri/src/rules.rs`](src-tauri/src/rules.rs).

If Spacewise saved you some gigabytes, a ⭐ helps others find it.

## License

[MIT](LICENSE) © 2026 Mohsen Fathipour

<sub>Keywords: free up disk space Mac, Mac storage full, disk space analyzer, disk cleaner for macOS, clean node_modules, delete Xcode DerivedData, Docker disk usage, find large files Mac, duplicate file finder, app uninstaller, menu bar disk space monitor, open-source CleanMyMac alternative, DaisyDisk alternative.</sub>
