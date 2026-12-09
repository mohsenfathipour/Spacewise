## What's new

<!-- One bullet per user-visible change: what it does for the user, in a sentence or two. Delete this comment. -->
- **Change.** What it does.

## Install or upgrade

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

SHA-256: `{{SHA256}}`
