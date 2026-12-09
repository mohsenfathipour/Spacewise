## What's new

<!-- One bullet per user-visible change: what it does for the user, in a sentence or two. Delete this comment. -->
- **Change.** What it does.

## Install or upgrade

### macOS

With [Homebrew](https://brew.sh):

```sh
brew install --cask mohsenfathipour/tap/spacewise
```

Already installed with Homebrew? Run `brew upgrade --cask spacewise`.

Or download `Spacewise_{{VERSION}}_aarch64.dmg` below and drag Spacewise to Applications, replacing the old one.

Either way, this build isn't notarized with an Apple Developer ID yet:

- macOS blocks the first launch: open **System Settings → Privacy & Security** and click **Open Anyway**, or run `xattr -dr com.apple.quarantine /Applications/Spacewise.app`.
- Give Spacewise **Full Disk Access** in **System Settings → Privacy & Security → Full Disk Access** so it can measure the Trash, Mail and app data. Updates keep this permission.

Requires an Apple Silicon Mac with macOS 12 or later.

SHA-256 of the DMG: `{{SHA256}}`

### Windows (beta)

Download `Spacewise_{{VERSION}}_x64-setup.exe` (or the `.msi`) below and run it. It isn't code-signed yet, so SmartScreen may show "Windows protected your PC": click **More info → Run anyway**. Requires Windows 10 or 11 (x64).

### Linux (beta)

- Debian, Ubuntu: `sudo apt install ./Spacewise_{{VERSION}}_amd64.deb`
- Fedora, openSUSE: `sudo dnf install ./Spacewise-{{VERSION}}-1.x86_64.rpm`
- Other distributions: `chmod +x Spacewise_{{VERSION}}_amd64.AppImage` and run it.

The Windows and Linux files are built by GitHub Actions and attached a few minutes after the release is published.
