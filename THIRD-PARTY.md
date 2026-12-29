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

## rust-glass

The Liquid Glass bar's lens (`assets/shaders/glass.glsl`) follows
[rust-glass](https://github.com/MasterKPG/rust-glass), used under the MIT License:

> Copyright (c) 2026 Mohammad Amara
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.
