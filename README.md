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

### Playback

- A control bar that shows only while the mouse is near it, in four styles: Panel, Glass,
  Compact and Compact Glass (Ctrl+B).
- **EZS Smooth Motion** (Windows): one click doubles the frame rate with frames made by
  [EZS-Core](https://github.com/mhassan999/EZS-Core). It is set per video and off until
  you turn it on. Colour, filters and the HDR Fixer stay applied, and the sound waits for
  the picture. On built-in graphics, ArkVid warns first.
- Frame stepping both ways (Ctrl+wheel), speed from 0.25x to 4x with no pitch change, and
  hold Ctrl for 2x, Ctrl+Shift for 4x, Ctrl+Alt+Shift for 8x.
- Scrubbing shows the exact frame under the handle, and playback holds still until you
  let go. Left and Right with the bar hidden seek quietly, with a thin line for the
  position.
- Previous and Next walk the video's folder in Explorer's order.
- Picture-in-picture, always on top, and fullscreen.

### Sound

- Volume to 200%, an audio track button and an audio device button (each shows when
  there is a choice).
- If the sound output fails to start, ArkVid switches to the system default. If Windows
  has ArkVid's sound saved at zero, ArkVid restores it.

### Picture

- Zoom, one-click black bar removal, an HDR Fixer, colour correction, sharpening filters
  and upscaling shaders, all per video.

### Clips and files

- A-B loops and the Loop Cutter: lossless keyframe cuts, frame-exact smart cuts, or
  H.264, H.265, ProRes or AV1 at 100, 66, 50, 33 or 25% size. Quick Convert does the same
  for a whole file.
- Exports keep the frame rate, colours, HDR, chapters, subtitles, every audio track and
  the metadata. They can bake in the on-screen effects, EZS Smooth Motion's frames
  included.
- Snapshots of the frame as stored, or of the picture with its effects.
- On Windows, a video open in ArkVid cannot be deleted, moved or renamed by other
  programs. ArkVid's own Delete still works.

### Subtitles

- A subtitle panel with every track and online result in one list, and full styling with
  any Google Font.
- A subtitle finder for OpenSubtitles. It loads a subtitle on its own only when it
  matches your exact file.

### Memory

- Each video resumes where you left it, with its own settings and named markers. They
  are kept in ArkVid's own folder, never beside your videos.
- A crash or a freeze reopens the video at the same spot.

## Credits

- [EZS-Core](https://github.com/mhassan999/EZS-Core) by mhassan999: the frame generation
  behind EZS Smooth Motion.
- [Practical-RIFE](https://github.com/hzwer/Practical-RIFE) by hzwer: the motion model
  inside EZS-Core (MIT).
- [mpv](https://github.com/mpv-player/mpv), [FFmpeg](https://ffmpeg.org) and
  [Tabler Icons](https://github.com/tabler/tabler-icons). The full list, with licenses,
  is in `THIRD-PARTY.md`.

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
