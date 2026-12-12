#!/bin/bash
# Builds a universal release (Apple silicon and Intel in one app) and collects the files the GitHub
# release needs in target/release-files/: the DMG for a first install, the signed update the app
# fetches itself, and latest.json which tells the app what the newest version is.
#
# Usage: scripts/release.sh "What is new in this version"
#
# Needs the update signing key, by default in ~/.tauri/mixmaster.key. Installed apps only accept
# updates signed with that key, so it must never be lost and never be committed.
#
# Building the DMG lays out its window through Finder, so a Finder window opens and closes during
# the build, and the first time macOS asks to let the terminal control Finder.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

NOTES="${1:-}"
KEY="${MIXMASTER_SIGNING_KEY:-$HOME/.tauri/mixmaster.key}"
REPO="trefvik/Mixmaster"
ARCH="macos-universal"
# The updater looks up its own architecture in latest.json, so the one universal update is listed
# under both. Each half of the universal app asks for its own.
TARGETS="darwin-aarch64 darwin-x86_64"

[ -f "$KEY" ] || { echo "No update signing key at $KEY" >&2; exit 1; }
for t in aarch64-apple-darwin x86_64-apple-darwin; do
  rustup target list --installed | grep -qx "$t" || { echo "Missing Rust target, run: rustup target add $t" >&2; exit 1; }
done

V=$(node -p "require('./package.json').version")
for f in src-tauri/tauri.conf.json core/Cargo.toml src-tauri/Cargo.toml; do
  grep -Eq "^ *\"?version\"? *[:=] *\"$V\"" "$f" || { echo "$f is not on version $V" >&2; exit 1; }
done

TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
  npm run build -- --target universal-apple-darwin --bundles app,dmg \
  --config '{"bundle":{"createUpdaterArtifacts":true}}'

B=target/universal-apple-darwin/release/bundle
OUT=target/release-files
codesign --verify --deep --strict "$B/macos/Mixmaster.app"
lipo "$B/macos/Mixmaster.app/Contents/MacOS/mixmaster" -verify_arch arm64 x86_64 \
  || { echo "The app is not universal" >&2; exit 1; }
DMG=$(ls "$B"/dmg/Mixmaster_"$V"_*.dmg)
hdiutil verify -quiet "$DMG"

mkdir -p "$OUT"
rm -f "$OUT"/*
cp "$DMG" "$OUT/Mixmaster-$V-$ARCH.dmg"
cp "$B/macos/Mixmaster.app.tar.gz" "$OUT/Mixmaster-$V-$ARCH.app.tar.gz"

V="$V" NOTES="$NOTES" SIG="$(cat "$B/macos/Mixmaster.app.tar.gz.sig")" TARGETS="$TARGETS" \
URL="https://github.com/$REPO/releases/download/v$V/Mixmaster-$V-$ARCH.app.tar.gz" \
node -e '
  const e = process.env;
  const platforms = {};
  for (const t of e.TARGETS.split(" ")) platforms[t] = { signature: e.SIG, url: e.URL };
  const json = { version: e.V, notes: e.NOTES, pub_date: new Date().toISOString(), platforms };
  require("fs").writeFileSync(process.argv[1], JSON.stringify(json, null, 2) + "\n");
' "$OUT/latest.json"

ls -l "$OUT"
echo
echo "Publish with:"
echo "  git tag -a v$V -m \"Mixmaster $V\" && git push origin main v$V"
echo "  gh release create v$V $OUT/* --title \"Mixmaster $V\" --notes \"...\""
echo "  scripts/tap.sh"
