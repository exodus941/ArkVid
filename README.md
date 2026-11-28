<img src="assets/icon.svg" width="128" height="128" alt="ArkVid icon">

# ArkVid

A minimal, fully dark video and music player for Windows and macOS, written in Rust on
libmpv.

## Download

### Windows

Get `arkvid.exe` from the [latest release](https://github.com/exodus941/ArkVid/releases/latest).
It is a single file: libmpv and FFmpeg are packed inside and unpack on first run.

- **Portable:** put it in any folder and run it. It keeps its settings in `ArkVid.ini`
  beside itself.
- **Installed:** on first run, ArkVid offers to install itself for your user, with no
  administrator rights. It copies itself to `AppData\Local\Programs\ArkVid` and adds
  Start menu and desktop shortcuts. Remove it from Settings > Apps.
- **Updates:** ArkVid checks this page at launch. A newer version downloads, replaces the
  exe and restarts at the same spot in the same video.

### macOS

Download `ArkVid-<version>-macOS.dmg` from the same page and drag ArkVid to
Applications. It runs on macOS 11 Big Sur or later, on Apple silicon. Cmd works wherever these
pages say Ctrl.

- The app is not signed with an Apple Developer ID. The first time you open it, macOS
  blocks it: open System Settings > Privacy & Security and click **Open Anyway**.
- **Updates:** ArkVid checks for a newer version at launch, replaces the app and
  restarts at the same spot.

## Features

- A control bar that shows only while the mouse is near it, in three styles (Ctrl+B).
- Frame stepping both ways (Ctrl+wheel), speed from 0.25x to 4x with no pitch change, and
  hold Ctrl for 2x, Ctrl+Shift for 4x, Ctrl+Alt+Shift for 8x.
- Volume to 200%, zoom, and one-click black bar removal.
- Gapless loops and playlists, a queue, and a playlist drawer that mixes video and music.
- A-B loops, and clip export: lossless keyframe cuts, or frame-exact smart cuts at 100,
  66, 50, 33 or 25% size.
- An HDR fixer, colour correction, image filters and upscaling shaders, all per video.
- Markers with optional names, kept in a small file beside each video.
- A subtitle finder for OpenSubtitles (add your free API key to `ArkVid.ini`). It loads a
  subtitle on its own only when it matches your exact file.
- Each video resumes where you left it (Resume in the playlist drawer turns it off).
- A crash or a freeze reopens the video at the same spot.

## Build

1. Install Rust.
2. Unpack `mpv-dev-x86_64-v3-*.7z` from
   [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases)
   into `vendor/mpv/`.
3. Unpack the `bin` files and LICENSE of `ffmpeg-master-latest-win64-gpl-shared.zip` from
   [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases) into
   `vendor/ffmpeg/`.
4. Run `cargo build --release`.

## License

GPL-3.0-or-later (see `LICENSE`), because libmpv and the bundled FFmpeg are GPL.
Third-party parts are listed in `THIRD-PARTY.md`.
