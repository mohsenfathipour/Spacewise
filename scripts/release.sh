#!/bin/sh
# Builds Spacewise.app, signs it, and packages dist/Spacewise_<version>_aarch64.dmg.
#
# Signing: if ~/.spacewise-signing/signing.keychain-db exists (a local self-signed
# "Spacewise Local Signing" certificate), the app is signed with it, so macOS keeps
# Full Disk Access across updates. Otherwise it is signed ad hoc.
set -eu
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/.*"version": "\([^"]*\)".*/\1/p' src-tauri/tauri.conf.json | head -1)
APP=src-tauri/target/release/bundle/macos/Spacewise.app
SIGN_DIR="${SPACEWISE_SIGNING_DIR:-$HOME/.spacewise-signing}"
KC="$SIGN_DIR/signing.keychain-db"
IDENTITY="Spacewise Local Signing"

npx tauri build

if [ -f "$KC" ] && [ -f "$SIGN_DIR/keychain-password" ]; then
  security unlock-keychain -p "$(cat "$SIGN_DIR/keychain-password")" "$KC"
  codesign --force --deep --keychain "$KC" -s "$IDENTITY" "$APP"
  echo "Signed with \"$IDENTITY\""
else
  codesign --force --deep -s - "$APP"
  echo "Signed ad hoc (no local signing keychain found)"
fi
codesign --verify --deep --strict "$APP"

mkdir -p dist
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
DMG="dist/Spacewise_${VERSION}_aarch64.dmg"
rm -f "$DMG"
hdiutil create -volname Spacewise -srcfolder "$STAGE" -format UDZO "$DMG" >/dev/null
rm -rf "$STAGE"
SHA=$(shasum -a 256 "$DMG" | cut -d' ' -f1)
echo "$SHA  $DMG"

# Release notes from the template, with version and checksum filled in.
NOTES=dist/release-notes.md
sed -e "s/{{VERSION}}/$VERSION/g" -e "s/{{SHA256}}/$SHA/g" docs/release-notes-template.md > "$NOTES"
echo "Wrote $NOTES. Fill in \"What's new\", then publish:"
echo "  git tag v$VERSION && git push origin main v$VERSION"
echo "  gh release create v$VERSION $DMG --verify-tag --title \"Spacewise $VERSION\" --notes-file $NOTES"

# Keep the Homebrew cask in step if the tap is checked out next to this repo.
CASK="${SPACEWISE_TAP_DIR:-../homebrew-tap}/Casks/spacewise.rb"
if [ -f "$CASK" ]; then
  sed -i '' -e "s/^  version \".*\"/  version \"$VERSION\"/" -e "s/^  sha256 \".*\"/  sha256 \"$SHA\"/" "$CASK"
  echo "Updated $CASK to $VERSION. Commit and push it after the GitHub release is published."
fi
