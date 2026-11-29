#!/bin/bash
# Adds the Mac files to the release Windows published (tools/publish.ps1 makes it).
# Run after scripts/build-macos.sh, from the same commit Windows published from.
#   1. a patch from every archived published app to this one, each checked by applying it
#   2. uploads the zip, the DMG and the patches to v<version>
#   3. downloads them back and compares SHA-256
#   4. archives the published zip and app: later patches start from these exact files
# Archive: ~/Library/Caches/arkvid-releases-mac/<version>/; never delete or rebuild one.
set -euo pipefail
REPO=exodus941/ArkVid
DIST=$HOME/Library/Caches/arkvid-dist
ARCH=$HOME/Library/Caches/arkvid-releases-mac
HERE=$(cd "$(dirname "$0")/.." && pwd)
VER=$(grep -m1 '^version' "$HERE/Cargo.toml" | tr -d '\r' | sed 's/.*"\(.*\)".*/\1/')
APP=$DIST/ArkVid.app
BIN=$APP/Contents/MacOS/ArkVid
got=$(plutil -extract CFBundleVersion raw "$APP/Contents/Info.plist")
[ "$got" = "$VER" ] || { echo "refused: the built app is $got, Cargo.toml says $VER" >&2; exit 1; }
[ ! -e "$ARCH/$VER" ] || { echo "refused: $VER is archived already (published)" >&2; exit 1; }
gh release view "v$VER" -R $REPO >/dev/null || { echo "refused: no v$VER release yet; Windows publishes first" >&2; exit 1; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/arkvid-macrel.XXXXXX")
assets=("$DIST/ArkVid-macOS.zip" "$DIST/ArkVid-$VER-macOS.dmg")
for old in "$ARCH"/*/ArkVid.app; do
  [ -d "$old" ] || continue
  from=$(basename "$(dirname "$old")")
  p=$WORK/ArkVid-macOS-$from-to-$VER.zpatch
  "$BIN" --make-mac-patch "$old" "$APP" "$p" >/dev/null
  "$BIN" --apply-mac-patch "$old" "$p" "$WORK/check-$from.app"
  diff -r "$WORK/check-$from.app" "$APP" >/dev/null || { echo "refused: the patch from $from does not remake the app" >&2; exit 1; }
  echo "patch from $from: $(stat -f%z "$p") bytes"
  assets+=("$p")
done

gh release upload "v$VER" "${assets[@]}" -R $REPO --clobber
mkdir -p "$WORK/dl"
for a in "${assets[@]}"; do
  n=$(basename "$a")
  gh release download "v$VER" -R $REPO -p "$n" -D "$WORK/dl" --clobber
  [ "$(shasum -a 256 < "$a")" = "$(shasum -a 256 < "$WORK/dl/$n")" ] || { echo "MISMATCH $n" >&2; exit 1; }
  echo "match $n $(shasum -a 256 < "$a" | cut -c1-12)"
done

mkdir -p "$ARCH/$VER"
cp "$WORK/dl/ArkVid-macOS.zip" "$ARCH/$VER/"
ditto -x -k "$ARCH/$VER/ArkVid-macOS.zip" "$ARCH/$VER"
codesign -v "$ARCH/$VER/ArkVid.app"
echo "archived $VER"
