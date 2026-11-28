#!/bin/bash
# Builds a release and collects the files the GitHub release needs in target/release-files/:
# the zip for a first install, the signed update the app fetches itself, and latest.json which
# tells the app what the newest version is.
#
# Usage: scripts/release.sh "What is new in this version"
#
# Needs the update signing key, by default in ~/.tauri/mixmaster.key. Installed apps only accept
# updates signed with that key, so it must never be lost and never be committed.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

NOTES="${1:-}"
KEY="${MIXMASTER_SIGNING_KEY:-$HOME/.tauri/mixmaster.key}"
REPO="trefvik/Mixmaster"
ARCH="macos-arm64"
TARGET="darwin-aarch64"

[ -f "$KEY" ] || { echo "No update signing key at $KEY" >&2; exit 1; }

V=$(node -p "require('./package.json').version")
for f in src-tauri/tauri.conf.json core/Cargo.toml src-tauri/Cargo.toml; do
  grep -Eq "^ *\"?version\"? *[:=] *\"$V\"" "$f" || { echo "$f is not on version $V" >&2; exit 1; }
done

TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
  npm run build -- --config '{"bundle":{"createUpdaterArtifacts":true}}'

B=target/release/bundle/macos
OUT=target/release-files
codesign --verify --deep --strict "$B/Mixmaster.app"

mkdir -p "$OUT"
rm -f "$OUT"/*
ditto -c -k --keepParent "$B/Mixmaster.app" "$OUT/Mixmaster-$V-$ARCH.zip"
cp "$B/Mixmaster.app.tar.gz" "$OUT/Mixmaster-$V-$ARCH.app.tar.gz"

V="$V" NOTES="$NOTES" SIG="$(cat "$B/Mixmaster.app.tar.gz.sig")" TARGET="$TARGET" \
URL="https://github.com/$REPO/releases/download/v$V/Mixmaster-$V-$ARCH.app.tar.gz" \
node -e '
  const e = process.env;
  const json = { version: e.V, notes: e.NOTES, pub_date: new Date().toISOString(),
    platforms: { [e.TARGET]: { signature: e.SIG, url: e.URL } } };
  require("fs").writeFileSync(process.argv[1], JSON.stringify(json, null, 2) + "\n");
' "$OUT/latest.json"

ls -l "$OUT"
echo
echo "Publish with:"
echo "  git tag -a v$V -m \"Mixmaster $V\" && git push origin main v$V"
echo "  gh release create v$V $OUT/* --title \"Mixmaster $V\" --notes \"...\""
