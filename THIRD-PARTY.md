# Third-party parts

Release builds of `arkvid.exe` pack these programs inside and unpack them on first run.

| Part | License | Source |
|---|---|---|
| libmpv (`libmpv-2.dll`), x86_64-v3 and x86_64 builds | GPL-2.0-or-later | [mpv](https://github.com/mpv-player/mpv); builds from [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake) |
| FFmpeg (`ffmpeg.exe`, `ffprobe.exe` and their DLLs), GPL build | GPL-3.0-or-later | [FFmpeg](https://ffmpeg.org); builds from [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) |
| Every interface icon (`src/ui.rs`, `src/panel.rs`) | MIT | [Tabler Icons](https://github.com/tabler/tabler-icons) |
| Plus Jakarta Sans font (subtitles) | SIL Open Font License 1.1 (`assets/fonts/subs/OFL-PlusJakartaSans.txt`) | [tokotype/PlusJakartaSans](https://github.com/tokotype/PlusJakartaSans) |
| Figtree font (subtitles, the default) | SIL Open Font License 1.1 (`assets/fonts/subs/OFL-Figtree.txt`) | [erikdkennedy/figtree](https://github.com/erikdkennedy/figtree) |
| Geist and Geist Mono fonts | SIL Open Font License 1.1 (`assets/fonts/OFL-Geist.txt`) | [vercel/geist-font](https://github.com/vercel/geist-font) |

The Rust crates ArkVid uses are listed in `Cargo.toml` and `Cargo.lock`, each with its
own license.

The corresponding source for the bundled GPL programs is at the links above, for the
release tag that each ArkVid release names in its notes.
