#!/bin/bash
# Adds the Mac files to the release Windows published (tools/publish.ps1 makes it), from
# that commit or any later one. When the Mac build holds new features or fixes that Windows
# will also get, Cargo.toml carries the next version and this script creates that release
# itself, one ahead of Windows; the Windows release stays until publish.ps1 catches up to the
# same version (CLAUDE.md Releases).
#   1. a patch from every archived published app to this one, each checked by applying it
#   2. pushes the patches to the `patches` branch; uploads the zip, the DMG and the patch list to v<version>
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
if gh release view "v$VER" -R $REPO >/dev/null 2>&1; then AHEAD=0; else
  # one ahead of Windows: only the next version after the newest release
  newest=$(gh release list -R $REPO --limit 1 --json tagName --jq '.[0].tagName' | sed 's/^v//')
  [ "$(printf '%s\n' "$newest" "$VER" | sort -V | tail -1)" = "$VER" ] && [ "$newest" != "$VER" ] || { echo "refused: $VER is not newer than the newest release $newest" >&2; exit 1; }
  AHEAD=1
fi

WORK=$(mktemp -d "${TMPDIR:-/tmp}/arkvid-macrel.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
assets=("$DIST/ArkVid-macOS.zip" "$DIST/ArkVid-$VER-macOS.dmg")
patches=()
for old in "$ARCH"/*/ArkVid.app; do
  [ -d "$old" ] || continue
  from=$(basename "$(dirname "$old")")
  p=$WORK/ArkVid-macOS-$from-to-$VER.zpatch
  "$BIN" --make-mac-patch "$old" "$APP" "$p" >/dev/null
  "$BIN" --apply-mac-patch "$old" "$p" "$WORK/check-$from.app"
  diff -r "$WORK/check-$from.app" "$APP" >/dev/null || { echo "refused: the patch from $from does not remake the app" >&2; exit 1; }
  echo "patch from $from: $(stat -f%z "$p") bytes"
  patches+=("$p")
done

# the patches go in the public repo's `patches` branch (publish.ps1 makes it); the
# release carries only ArkVid-macOS-patches.json, which lists each one
if [ ${#patches[@]} -gt 0 ]; then
  git clone -q --depth 1 -b patches "https://github.com/$REPO.git" "$WORK/pb"
  # older Mac patches go: no list on a release names them any more
  rm -f "$WORK/pb"/ArkVid-macOS-*.zpatch
  cp "${patches[@]}" "$WORK/pb/"
  sep=""; printf '[' > "$WORK/ArkVid-macOS-patches.json"
  for p in "${patches[@]}"; do
    n=$(basename "$p")
    printf '%s{"asset":"%s","size":%s,"sha256":"%s","url":"https://raw.githubusercontent.com/%s/patches/%s"}' "$sep" "$n" "$(stat -f%z "$p")" "$(shasum -a 256 < "$p" | cut -d' ' -f1)" "$REPO" "$n" >> "$WORK/ArkVid-macOS-patches.json"
    sep=","
  done
  printf ']' >> "$WORK/ArkVid-macOS-patches.json"
  assets+=("$WORK/ArkVid-macOS-patches.json")
  (cd "$WORK/pb" && git add -A && git -c user.name=exodus941 -c user.email=100357602+exodus941@users.noreply.github.com commit -q -m "Mac patches to $VER" && git push -q origin patches)
fi

if [ $AHEAD = 1 ]; then
  # the Windows release stays: Windows copies read their exe from it until Windows catches up
  # (README links Windows users to the latest release, which now has no exe: say where it is)
  { printf 'Mac files. The newest Windows version is [%s](https://github.com/%s/releases/tag/v%s).\n\n' "$newest" "$REPO" "$newest"; tr -d '\r' < "$HERE/tools/release-notes.md"; } > "$WORK/notes.md"
  gh release create "v$VER" "${assets[@]}" -R $REPO --title "ArkVid $VER" --notes-file "$WORK/notes.md"
else
  gh release upload "v$VER" "${assets[@]}" -R $REPO --clobber
fi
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
