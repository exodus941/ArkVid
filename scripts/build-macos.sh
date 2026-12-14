#!/bin/bash
# Builds $DIST/ArkVid.app for Apple silicon with libmpv, ffmpeg and ffprobe inside,
# built for macOS 11 by scripts/build-mac-libs.sh (BREW_LIBS=1: Homebrew's instead).
# Then $DIST/ArkVid-macOS.zip (the updater's asset) and the drag-to-Applications DMG.
# Signing: ad hoc unless SIGN_ID names a Developer ID certificate.
set -euo pipefail
cd "$(dirname "$0")/.."
BREW=$(brew --prefix)
# Release builds must not carry this Mac's paths (panic messages, debug info).
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build --remap-path-prefix=$PWD=/build/arkvid"
# the subtitle key from a file outside the repo, scrambled by build.rs
KEYFILE="$HOME/Library/Application Support/arkvid-secrets/opensubtitles.key"
if [ -f "$KEYFILE" ]; then export ARKVID_OPENSUBTITLES_KEY=$(tr -d '[:space:]' < "$KEYFILE"); fi
# the C parts of crates (zstd, ring) also target macOS 11
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release
TARGET=$(cargo metadata --format-version 1 --no-deps | python3 -c "import json,sys;print(json.load(sys.stdin)['target_directory'])")
# tr: Cargo.toml may come back from Windows with CRLF; a \r once ended up in the version
VERSION=$(tr -d '\r' < Cargo.toml | sed -n 's/^version = "\(.*\)"/\1/p' | head -1)
# outside the synced source folder: the bundle is large
DIST=${DIST:-$HOME/Library/Caches/arkvid-dist}
mkdir -p "$DIST"
APP=$DIST/ArkVid.app

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$TARGET/release/arkvid" "$APP/Contents/MacOS/ArkVid"
# libmpv, ffmpeg and ffprobe built for macOS 11 by scripts/build-mac-libs.sh; without
# them (BREW_LIBS=1), Homebrew's, which need this Mac's macOS version
LIBS=${DEPS:-$HOME/Library/Caches/arkvid-macdeps}/out
if [ "${BREW_LIBS:-0}" = 1 ]; then
  python3 scripts/bundle-libs.py "$APP" "$BREW/lib/libmpv.2.dylib" "$BREW/bin/ffmpeg" "$BREW/bin/ffprobe"
elif [ -f "$LIBS/libmpv.2.dylib" ]; then
  python3 scripts/bundle-libs.py "$APP" "$LIBS/libmpv.2.dylib" "$LIBS/ffmpeg" "$LIBS/ffprobe"
  # Vulkan for ffmpeg's libplacebo filter (the effects export); ffmpeg loads it by name
  [ -f "$LIBS/libMoltenVK.dylib" ] && cp "$LIBS/libMoltenVK.dylib" "$APP/Contents/Frameworks/"
else
  echo "no $LIBS/libmpv.2.dylib: run scripts/build-mac-libs.sh (or BREW_LIBS=1)" >&2; exit 1
fi

ICONSET=$(mktemp -d)/ArkVid.iconset
cargo run -q --release --example make_iconset -- "$ICONSET"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/ArkVid.icns"

# the oldest macOS the app runs on: the newest minimum among the bundled libraries
# (Homebrew builds for the macOS it runs on; 10 libraries once needed 27.2 while the
# plist said 27.0)
# MoltenVK (macOS 12) is left out: only the effects export loads it, and on 11 that
# export is unavailable while the app runs
MINOS=$(for f in "$APP"/Contents/Frameworks/*.dylib "$APP"/Contents/MacOS/*; do [ "${f##*/}" = libMoltenVK.dylib ] && continue; vtool -show-build "$f" 2>/dev/null | awk '/minos/{print $2}'; done | sort -V | tail -1)
echo "needs macOS $MINOS or later, $(uname -m)"
# CLAUDE.md macOS: the app runs on macOS 11; a bundled binary built for a newer one breaks that
[ "$(printf '%s\n' 11.0 "$MINOS" | sort -V | tail -1)" = 11.0 ] || { echo "refused: a bundled binary needs macOS $MINOS; build it for 11.0" >&2; exit 1; }

exts() { tr -d '\r' < src/playlist.rs | grep "pub const $1" | grep -o '"[a-z0-9]*"' | tr -d '"'; }
doc_type() { # name exts...
  local name=$1; shift
  printf '\t\t<dict>\n\t\t\t<key>CFBundleTypeName</key><string>%s</string>\n\t\t\t<key>CFBundleTypeRole</key><string>Viewer</string>\n\t\t\t<key>LSHandlerRank</key><string>Alternate</string>\n\t\t\t<key>CFBundleTypeExtensions</key>\n\t\t\t<array>\n' "$name"
  for e in "$@"; do printf '\t\t\t\t<string>%s</string>\n' "$e"; done
  printf '\t\t\t</array>\n\t\t</dict>\n'
}
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>ArkVid</string>
	<key>CFBundleDisplayName</key><string>ArkVid</string>
	<key>CFBundleIdentifier</key><string>io.github.exodus941.arkvid</string>
	<key>CFBundleExecutable</key><string>ArkVid</string>
	<key>CFBundleIconFile</key><string>ArkVid</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$VERSION</string>
	<key>CFBundleVersion</key><string>$VERSION</string>
	<key>LSMinimumSystemVersion</key><string>$MINOS</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>CFBundleDocumentTypes</key>
	<array>
$(doc_type "Video" $(exts VIDEO_EXT))
$(doc_type "Audio" $(exts AUDIO_EXT))
	</array>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

# Refuse a build that still names this Mac's user.
for word in "$(id -un)" "$(id -F 2>/dev/null | cut -d' ' -f1)"; do
  if [ -n "$word" ] && LC_ALL=C grep -a -q -i -- "$word" "$APP/Contents/MacOS/ArkVid"; then
    echo "refused: the binary contains '$word'" >&2; exit 1
  fi
done

# the subtitle key must be in scrambled, never readable
if [ -n "${ARKVID_OPENSUBTITLES_KEY:-}" ] && LC_ALL=C grep -a -q -- "$ARKVID_OPENSUBTITLES_KEY" "$APP/Contents/MacOS/ArkVid"; then
  echo "refused: the binary holds the subtitle key readable" >&2; exit 1
fi
[ -n "${ARKVID_OPENSUBTITLES_KEY:-}" ] || echo "warning: no subtitle key file; online search needs the user's own key" >&2

codesign --force --deep --sign "${SIGN_ID:--}" ${SIGN_ID:+--options runtime --timestamp} "$APP"
echo "built $APP ($VERSION, $(du -sh "$APP" | cut -f1))"

# Updater asset: ditto keeps the bundle's attributes; update.rs looks for this name.
rm -f $DIST/ArkVid-macOS.zip
ditto -c -k --keepParent "$APP" $DIST/ArkVid-macOS.zip
echo "built $DIST/ArkVid-macOS.zip ($(du -h $DIST/ArkVid-macOS.zip | cut -f1))"

DMG=$DIST/ArkVid-$VERSION-macOS.dmg
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -quiet -volname "ArkVid $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO -imagekey zlib-level=9 "$DMG"
rm -rf "$STAGE"
if [ -n "${SIGN_ID:-}" ]; then codesign --sign "$SIGN_ID" --timestamp "$DMG"; fi
echo "built $DMG ($(du -h "$DMG" | cut -f1))"
