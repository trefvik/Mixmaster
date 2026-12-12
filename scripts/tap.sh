#!/bin/bash
# Writes the Homebrew cask for the version in package.json and publishes it to the tap
# (github.com/trefvik/homebrew-mixmaster), so `brew install --cask trefvik/mixmaster/mixmaster`
# installs the newest release. Run it after the GitHub release is published: the cask points at
# the DMG in that release, and its checksum is taken from the same DMG in target/release-files/.
#
# Usage: scripts/tap.sh            write the cask and publish it
#        scripts/tap.sh --dry-run  only write it, to target/homebrew/Casks/mixmaster.rb
set -euo pipefail
cd "$(dirname "$0")/.."

REPO="trefvik/Mixmaster"
TAP="trefvik/homebrew-mixmaster"
ARCH="macos-universal"

V=$(node -p "require('./package.json').version")
DMG="target/release-files/Mixmaster-$V-$ARCH.dmg"
[ -f "$DMG" ] || { echo "No $DMG, run scripts/release.sh first" >&2; exit 1; }
SHA=$(shasum -a 256 "$DMG" | cut -d' ' -f1)

OUT=target/homebrew/Casks/mixmaster.rb
mkdir -p "$(dirname "$OUT")"
cat > "$OUT" <<EOF
cask "mixmaster" do
  version "$V"
  sha256 "$SHA"

  url "https://github.com/$REPO/releases/download/v#{version}/Mixmaster-#{version}-$ARCH.dmg"
  name "Mixmaster"
  desc "Mini-mastering of recorded DJ mixes"
  homepage "https://github.com/$REPO"

  livecheck do
    url :url
    strategy :github_latest
  end

  # The app updates itself from its menu, so brew upgrade leaves it alone.
  auto_updates true
  depends_on :macos

  app "Mixmaster.app"

  # The app is not signed by Apple. Without this, macOS refuses to open it the first time.
  postflight_steps do
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Mixmaster.app"]
  end

  zap trash: [
    "~/Library/Caches/local.mixmaster",
    "~/Library/WebKit/local.mixmaster",
  ]
end
EOF
echo "Wrote $OUT for $V"

[ "${1:-}" = "--dry-run" ] && exit 0

# The DMG must be live in the release before the cask points at it.
gh release view "v$V" -R "$REPO" --json assets -q '.assets[].digest' | grep -qx "sha256:$SHA" \
  || { echo "Release v$V has no DMG with this checksum, publish the release first" >&2; exit 1; }

PATH_IN_TAP="Casks/mixmaster.rb"
OLD=$(gh api "repos/$TAP/contents/$PATH_IN_TAP" -q .sha 2>/dev/null || true)
gh api -X PUT "repos/$TAP/contents/$PATH_IN_TAP" \
  -f message="Mixmaster $V" \
  -f content="$(base64 < "$OUT" | tr -d '\n')" \
  ${OLD:+-f sha="$OLD"} -q .commit.html_url
