#!/usr/bin/env bash
# Build the two release artifacts from a signed app and verify what will be uploaded.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ $# -ne 3 ]]; then
  echo "Usage: $0 <Candid.app> <version tag> <output directory>" >&2
  exit 2
fi
APP="$1"
TAG="$2"
OUT="$3"
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || "$TAG" != "v$VERSION" ]]; then
  echo "Tag $TAG does not match app version $VERSION" >&2
  exit 1
fi

SCRATCH="$(mktemp -d /tmp/candid-release.XXXXXX)"
MOUNT="$SCRATCH/mount"
cleanup() {
  local code=$?
  if [[ -d "$MOUNT/Candid.app" ]]; then
    if ! hdiutil detach "$MOUNT"; then
      echo "Could not detach the release image. Its mount point is $MOUNT." >&2
      exit 1
    fi
  fi
  rm -rf "$SCRATCH"
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$SCRATCH/stage" "$MOUNT" "$SCRATCH/cli"
/usr/bin/ditto "$APP" "$SCRATCH/stage/Candid.app"
ln -s /Applications "$SCRATCH/stage/Applications"
DMG="Candid-$TAG-arm64.dmg"
CLI="candid-cli-$TAG-macos-universal.tar.gz"
hdiutil create -volname "Candid $TAG" -srcfolder "$SCRATCH/stage" -format UDZO "$SCRATCH/$DMG"
tar -C "$APP/Contents/Helpers" -czf "$SCRATCH/$CLI" candid
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$MOUNT" "$SCRATCH/$DMG"
MOUNTED_APP="$MOUNT/Candid.app"
HELPER="$MOUNTED_APP/Contents/Helpers/candid"
/usr/bin/codesign --verify --deep --strict --verbose=2 "$MOUNTED_APP"
/usr/bin/lipo "$MOUNTED_APP/Contents/MacOS/Candid" -verify_arch arm64
/usr/bin/lipo "$HELPER" -verify_arch arm64
/usr/bin/lipo "$HELPER" -verify_arch x86_64
tar -xzf "$SCRATCH/$CLI" -C "$SCRATCH/cli" candid
cmp "$HELPER" "$SCRATCH/cli/candid"
python3 "$SCRIPT_DIR/check_bundled_core.py" "$HELPER" "$SCRATCH/cli/candid" "$VERSION"
hdiutil detach "$MOUNT"

(cd "$SCRATCH" && shasum -a 256 "$DMG" "$CLI" > SHA256SUMS.txt)
mkdir -p "$OUT"
mv "$SCRATCH/$DMG" "$SCRATCH/$CLI" "$SCRATCH/SHA256SUMS.txt" "$OUT/"
