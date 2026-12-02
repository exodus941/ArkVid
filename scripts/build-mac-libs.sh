#!/bin/bash
# Builds libmpv, ffmpeg and ffprobe from source for macOS 11 on Apple silicon, so the
# app runs on every Apple silicon Mac (Homebrew's build for this Mac needed macOS 27.2,
# the user's choice to widen it). FFmpeg's libraries are shared, so libmpv, ffmpeg and
# ffprobe use one copy (static, each carried the encoders: a 115 MB app); every other
# library is static inside them. Only system frameworks stay outside.
# Versions match what Homebrew shipped when this was written, so behaviour stays the same.
# Build tools: brew install meson ninja nasm pkgconf cmake.
# Vulkan for FFmpeg's libplacebo filter (the effects export): Khronos's prebuilt
# MoltenVK (the user's choice over building it, which needs Xcode) is unpacked into
# $DEPS/dl; FFmpeg loads it at run time. It needs macOS 12; on 11 the effects export is
# unavailable and the rest of the app runs.
# Output: $DEPS/out/{libmpv.2.dylib,ffmpeg,ffprobe}; build-macos.sh bundles them and the
# FFmpeg libraries they name.
set -euo pipefail
DEPS=${DEPS:-$HOME/Library/Caches/arkvid-macdeps}
SRC=$DEPS/src
P=$DEPS/prefix
mkdir -p "$SRC" "$P" "$DEPS/out"
export MACOSX_DEPLOYMENT_TARGET=11.0
export CFLAGS="-arch arm64 -mmacosx-version-min=11.0 -O2"
export CXXFLAGS="$CFLAGS"
export LDFLAGS="-arch arm64 -mmacosx-version-min=11.0"
export PKG_CONFIG_PATH="$P/lib/pkgconfig"
export PKG_CONFIG_LIBDIR="$P/lib/pkgconfig" # nothing from Homebrew's own libraries
export PATH="$P/bin:$PATH"
JOBS=$(sysctl -n hw.ncpu)
MESON=(meson setup --prefix="$P" --libdir=lib --buildtype=release --default-library=static -Db_ndebug=true)

fetch() { # name url ref
  [ -d "$SRC/$1" ] && return
  git clone --quiet --depth 1 --branch "$3" --recurse-submodules --shallow-submodules "$2" "$SRC/$1"
}
done_mark() { [ -f "$DEPS/.done-$1" ]; }
mark() { touch "$DEPS/.done-$1"; echo "== $1 built"; }
meson_build() { # name [options]
  local n=$1; shift
  done_mark "$n" && return
  rm -rf "$SRC/$n/build"
  (cd "$SRC/$n" && "${MESON[@]}" "$@" build >/dev/null && ninja -C build install >/dev/null)
  mark "$n"
}

fetch fribidi https://github.com/fribidi/fribidi.git v1.0.16
fetch freetype https://gitlab.freedesktop.org/freetype/freetype.git VER-2-14-1
fetch harfbuzz https://github.com/harfbuzz/harfbuzz.git 12.2.0
fetch libass https://github.com/libass/libass.git 0.17.5
fetch dav1d https://code.videolan.org/videolan/dav1d.git 1.5.5
fetch svtav1 https://gitlab.com/AOMediaCodec/SVT-AV1.git v4.3.0
fetch libvpx https://chromium.googlesource.com/webm/libvpx v1.17.0
fetch ffmpeg https://git.ffmpeg.org/ffmpeg.git n9.1
fetch libplacebo https://code.videolan.org/videolan/libplacebo.git v7.387.0
fetch vulkan-headers https://github.com/KhronosGroup/Vulkan-Headers.git v1.4.369
fetch glslang https://github.com/KhronosGroup/glslang.git 16.7.0
MVK_VER=1.4.2
MVK=$DEPS/dl/moltenvk-$MVK_VER
if [ ! -f "$MVK/libMoltenVK.dylib" ]; then
  rm -rf "$MVK" && mkdir -p "$MVK/x"
  gh release download "v$MVK_VER" -R KhronosGroup/MoltenVK -p MoltenVK-macos.tar -D "$MVK"
  tar -xf "$MVK/MoltenVK-macos.tar" -C "$MVK/x"
  # the arm64 half only
  lipo "$MVK/x/MoltenVK/MoltenVK/dynamic/dylib/macOS/libMoltenVK.dylib" -thin arm64 -output "$MVK/libMoltenVK.dylib"
fi
fetch mpv https://github.com/mpv-player/mpv.git v0.42.0
if [ ! -d "$SRC/x264" ]; then
  git clone --quiet https://code.videolan.org/videolan/x264.git "$SRC/x264"
  git -C "$SRC/x264" checkout --quiet b35605ace3ddf7c1a5d67a2eb553f034aef41d55
fi
if [ ! -d "$SRC/x265" ]; then
  curl -fsSL https://github.com/Multicorewareinc/x265/releases/download/4.3/x265_4.3.tar.gz | tar -xz -C "$SRC"
  mv "$SRC"/x265_4.3 "$SRC/x265"
fi

meson_build fribidi -Ddocs=false -Dtests=false -Dbin=false
meson_build freetype -Dharfbuzz=disabled -Dpng=disabled -Dbrotli=disabled -Dbzip2=disabled -Dzlib=system
meson_build harfbuzz -Dfreetype=enabled -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dicu=disabled -Dtests=disabled -Ddocs=disabled -Dutilities=disabled
meson_build libass -Dfontconfig=disabled -Dcoretext=enabled -Ddirectwrite=disabled -Dtest=disabled -Dprofile=disabled
meson_build dav1d -Denable_tools=false -Denable_tests=false

if ! done_mark x264; then
  (cd "$SRC/x264" && ./configure --prefix="$P" --enable-static --enable-pic --disable-cli >/dev/null && make -j"$JOBS" >/dev/null && make install >/dev/null)
  mark x264
fi
if ! done_mark x265; then
  rm -rf "$SRC/x265/b" && mkdir -p "$SRC/x265/b"
  (cd "$SRC/x265/b" && cmake ../source -G Ninja -DCMAKE_INSTALL_PREFIX="$P" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DENABLE_SHARED=OFF -DENABLE_CLI=OFF >/dev/null && ninja install >/dev/null)
  mark x265
fi
if ! done_mark svtav1; then
  rm -rf "$SRC/svtav1/b" && mkdir -p "$SRC/svtav1/b"
  (cd "$SRC/svtav1/b" && cmake .. -G Ninja -DCMAKE_INSTALL_PREFIX="$P" -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DBUILD_SHARED_LIBS=OFF -DBUILD_APPS=OFF -DBUILD_TESTING=OFF >/dev/null && ninja install >/dev/null)
  mark svtav1
fi
if ! done_mark libvpx; then
  (cd "$SRC/libvpx" && ./configure --prefix="$P" --target=arm64-darwin20-gcc --enable-static --disable-shared --enable-pic \
    --enable-vp9-highbitdepth --disable-examples --disable-tools --disable-docs --disable-unit-tests >/dev/null && make -j"$JOBS" >/dev/null && make install >/dev/null)
  mark libvpx
fi
if ! done_mark vulkan-headers; then
  rm -rf "$SRC/vulkan-headers/b"
  (cd "$SRC/vulkan-headers" && cmake -S . -B b -G Ninja -DCMAKE_INSTALL_PREFIX="$P" >/dev/null && ninja -C b install >/dev/null)
  # FFmpeg and libplacebo look for vulkan by pkg-config; the headers carry no .pc
  v=$(sed -n 's/^#define VK_HEADER_VERSION \([0-9]*\).*/\1/p' "$P/include/vulkan/vulkan_core.h")
  printf 'prefix=%s\nincludedir=${prefix}/include\n\nName: vulkan\nDescription: Vulkan headers (MoltenVK loads at run time)\nVersion: 1.4.%s\nCflags: -I${includedir}\n' "$P" "$v" > "$P/lib/pkgconfig/vulkan.pc"
  mark vulkan-headers
fi
if ! done_mark glslang; then
  rm -rf "$SRC/glslang/b"
  (cd "$SRC/glslang" && cmake -S . -B b -G Ninja -DCMAKE_INSTALL_PREFIX="$P" -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DBUILD_SHARED_LIBS=OFF -DENABLE_OPT=OFF \
    -DGLSLANG_TESTS=OFF -DENABLE_GLSLANG_BINARIES=OFF >/dev/null && ninja -C b install >/dev/null)
  mark glslang
fi
# libplacebo before FFmpeg: its filter needs it. Vulkan without a loader: FFmpeg hands
# it vkGetInstanceProcAddr from the MoltenVK it loads. Its glslang lookup searches the
# "vulkan-sdk" folder for SPIRV but not for glslang itself ("C++ static library
# 'glslang' not found"): the patch gives glslang the same folders.
sed -i '' "s/cxx.find_library('glslang', required: required, static: static)/cxx.find_library('glslang', required: required, static: static, dirs: vulkan_lib_dirs)/" "$SRC/libplacebo/src/glsl/meson.build"
CFLAGS="$CFLAGS -I$P/include" CXXFLAGS="$CXXFLAGS -I$P/include" meson_build libplacebo -Dvulkan=enabled -Dvk-proc-addr=disabled -Dvulkan-registry="$P/share/vulkan/registry/vk.xml" -Dvulkan-sdk="$P" \
  -Dopengl=enabled -Dshaderc=disabled -Dglslang=enabled -Dlcms=disabled -Ddemos=false -Dtests=false -Dd3d11=disabled
# its lookup also skipped glslang's default resource limits ("GetDefaultResources()"
# undefined), and glslang is C++: both go on its link line
pc="$P/lib/pkgconfig/libplacebo.pc"
grep -q default-resource-limits "$pc" || sed -i '' "s|^Libs: \(.*\)|Libs: \1 $P/lib/libglslang-default-resource-limits.a -lc++|" "$pc"
if ! done_mark ffmpeg; then
  (cd "$SRC/ffmpeg" && ./configure --prefix="$P" --enable-gpl --enable-version3 --enable-shared --disable-static --enable-pic --install-name-dir="$P/lib" \
    --pkg-config-flags=--static --disable-doc --disable-debug --disable-ffplay \
    --enable-libx264 --enable-libx265 --enable-libsvtav1 --enable-libvpx --enable-libdav1d \
    --enable-videotoolbox --enable-audiotoolbox --enable-vulkan --enable-libplacebo \
    --extra-cflags="$CFLAGS" --extra-ldflags="$LDFLAGS" --extra-libs="-lc++" >/dev/null \
    && make -j"$JOBS" >/dev/null && make install >/dev/null)
  mark ffmpeg
fi
if ! done_mark mpv; then
  # mpv 0.42 with Swift but without Vulkan: view.swift names MetalLayer, which only a
  # Vulkan build compiles ("cannot find type 'MetalLayer'"); Apple's CAMetalLayer has
  # the same isOpaque it reads
  sed -i '' 's/layer as? MetalLayer/layer as? CAMetalLayer/' "$SRC/mpv/video/out/mac/view.swift"
  rm -rf "$SRC/mpv/build"
  (cd "$SRC/mpv" && meson setup --prefix="$P" --libdir=lib --buildtype=release --default-library=shared -Db_ndebug=true \
    -Dlibmpv=true -Dcplayer=false -Dlua=disabled -Djavascript=disabled -Dswift-build=enabled -Dmanpage-build=disabled \
    -Dgl=enabled -Dplain-gl=enabled -Dvideotoolbox-gl=enabled -Dcoreaudio=enabled -Dmacos-media-player=disabled \
    -Dlcms2=disabled -Djpeg=disabled -Drubberband=disabled -Duchardet=disabled -Dzimg=disabled -Dvapoursynth=disabled \
    build >/dev/null && ninja -C build install >/dev/null)
  mark mpv
fi

rm -f "$DEPS"/out/*
cp "$P/lib/libmpv.2.dylib" "$P/bin/ffmpeg" "$P/bin/ffprobe" "$MVK/libMoltenVK.dylib" "$DEPS/out/"
for f in "$DEPS"/out/* "$P"/lib/libav*.dylib "$P"/lib/libsw*.dylib; do
  outside=$(otool -L "$f" | tail -n +2 | awk '{print $1}' | grep -vE "^(/System/|/usr/lib/|$P/lib/lib(av|sw|mpv)|@rpath/libMoltenVK)" || true)
  [ -z "$outside" ] || { echo "refused: $f needs $outside" >&2; exit 1; }
  [ -L "$f" ] || echo "$(basename "$f"): macOS $(vtool -show-build "$f" | awk '/minos/{print $2}')"
done
