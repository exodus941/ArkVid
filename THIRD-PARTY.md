# Third-party parts

Release builds of `arkvid.exe` pack these programs inside and unpack them on first run.

| Part | License | Source |
|---|---|---|
| libmpv (`libmpv-2.dll`), x86_64-v3 and x86_64 builds | GPL-2.0-or-later | [mpv](https://github.com/mpv-player/mpv); builds from [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake) |
| FFmpeg (`ffmpeg.exe`, `ffprobe.exe` and their DLLs), GPL build | GPL-3.0-or-later | [FFmpeg](https://ffmpeg.org); builds from [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) |
| EZS-Core: EZS Smooth Motion's 2x frame generation (Windows) | Used with its author's permission | [mhassan999/EZS-Core](https://github.com/mhassan999/EZS-Core) by mhassan999 |
| RIFE v4.15 lite model weights, inside EZS-Core | MIT | [Practical-RIFE](https://github.com/hzwer/Practical-RIFE) by hzwer |
| Every interface icon (`src/ui.rs`, `src/panel.rs`) | MIT | [Tabler Icons](https://github.com/tabler/tabler-icons) |
| Plus Jakarta Sans font (subtitles) | SIL Open Font License 1.1 (`assets/fonts/subs/OFL-PlusJakartaSans.txt`) | [tokotype/PlusJakartaSans](https://github.com/tokotype/PlusJakartaSans) |
| Figtree font (subtitles, the default) | SIL Open Font License 1.1 (`assets/fonts/subs/OFL-Figtree.txt`) | [erikdkennedy/figtree](https://github.com/erikdkennedy/figtree) |
| Rajdhani SemiBold font (the FPS counter) | SIL Open Font License 1.1 (`assets/fonts/OFL-Rajdhani.txt`) | [Rajdhani](https://fonts.google.com/specimen/Rajdhani) by Indian Type Foundry |
| Geist and Geist Mono fonts | SIL Open Font License 1.1 (`assets/fonts/OFL-Geist.txt`) | [vercel/geist-font](https://github.com/vercel/geist-font) |

The Rust crates ArkVid uses are listed in `Cargo.toml` and `Cargo.lock`, each with its
own license.

The corresponding source for the bundled GPL programs is at the links above, for the
release tag that each ArkVid release names in its notes.
