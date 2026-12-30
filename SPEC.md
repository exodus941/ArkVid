# ArkVid spec

A Rust video and music player for Windows and macOS, built on libmpv.
The layout follows IINA. The UI is minimal and fully dark.

Status: agreed on 2026-11-26. Built on Windows on 2026-11-26; open items are at the end.

## Platform and packaging

- One exe. ArkVid embeds libmpv (with ffmpeg) and unpacks it to the app folder on first run.
  - The embedded build is shinchiro's x86_64-v3 (AVX2). On a CPU without AVX2, ArkVid silently downloads the plain x86_64 build instead.
  - Dev setup: unpack `mpv-dev-x86_64-v3-*.7z` from shinchiro/mpv-winbuild-cmake into `vendor/mpv/`, and the `bin` files plus LICENSE of BtbN's `ffmpeg-master-latest-win64-gpl-shared.zip` into `vendor/ffmpeg/`. Neither is committed.
  - Release builds zstd-pack both into the exe (120.0 MB); the first run unpacks them to the local app folder in about 3 s.
- Portable or installed, as in ArkImage:
  - A portable copy keeps `ArkVid.ini` next to the exe.
  - On first run, ArkVid offers a per-user install with no admin rights, to `AppData\Local\Programs\ArkVid`.
  - After an install, settings move to `AppData\Roaming\ArkVid`. Every copy then uses them.
  - A folder that ArkVid cannot write to falls back to AppData.
- License: GPL-3, because libmpv is GPL.

## Interface

- IINA layout: a control bar along the bottom edge, over the video.
- The playlist is in a side drawer.
- No large settings window. Most behaviour is fixed.
- Every UI animation takes 250 ms. Hover changes in the bar, panels and menus blend over 250 ms (ease-out).
- Every icon is from Tabler Icons.
- All buttons sit in the bottom bar for now. We sort them later.
- Three bar styles, switched with Ctrl / Cmd + B:
  1. Panel: a dark panel, 88 px.
  2. Glass: no panel, white icons over a fade from black, 112 px.
  3. Liquid Glass (the user, 2026-12-30): a slab 80 px high at the window's foot, 8 px inside the window's edges, that bends and blurs the video under it. The metrics are the user's, in `assets/shaders/glass.glsl`: corners 8 px, curved edge 16 px, bend 32 px, colour split 25%, blur 32 px, #101010 at 66%; no outline, rim or shadow. Where no picture is under it (black bars beside or below the video, an empty window) the same slab is painted.
- Audio track (bar button, right-click menu, A): shown only when the video has more than one audio track. The button opens a menu above it with each track (language, title, codec, channels); the current one is ticked. A picks the next track. The OSD names the track.
- EZS Smooth Motion (Windows; bar button and Video menu): 2x frame generation by EZS-Core (github.com/mhassan999/EZS-Core). The button opens a menu: Disabled, Enabled (this video), Enabled only for this folder (every file directly in the video's folder, not its subfolders; kept in ArkVid.ini as smooth_folders). Off by default. Colour, filters, HDR Fixer, zoom and crop stay applied; the sound is delayed by the picture's latency (half a frame plus the model's time). On a built-in graphics card (Intel, or AMD under 1 GB of its own memory) a warning asks first. Exports with the on-screen effects include the made frames at twice the frame rate.
- Audio device (bar button, right-click menu): shown only when the system has more than one audio output. The menu lists System default, then each output. The choice persists in ArkVid.ini (audio_device); an output that is gone at the next start falls back to the system default. When mpv reports that no output opened for a file with sound, ArkVid falls back to the system default, selects the last track again and retries every 3 s. A quiet passage keeps its output open and never counts. At each start on Windows, before any sound opens, ArkVid checks Windows' stored per-program channel volumes for its own exe: when every channel is near zero (under 1%), it sets them to 100%. Nothing changes while ArkVid runs.
- Both audio buttons give way on a narrow bar (Audio device first), so no control overlaps; the right-click menu still has both. A press anywhere else in the window closes an open menu.
- The loaded file is protected (Windows): ArkVid holds it so other programs cannot delete, move or rename it. The next file, Stop, ArkVid's own Delete and quitting let go. macOS cannot stop an open file being deleted.
- Always on top (bar button, right-click menu, T): the window stays above other windows. The setting persists.
- Picture-in-picture (bar button, right-click menu, a double right click; the menu the first click opened closes unused):
  - The same window turns borderless, with square corners and a light shadow (24 px, 25 % at the edge), above every other window (games too).
  - It keeps the video's shape: a resize from any edge or corner keeps the width over height, so no black bars show. A new video with another shape keeps the window's larger side.
  - Its first size is a third of the screen's width (a third of its height for a tall video), at the bottom right. A move or resize is remembered (`pip_rect`): the next one opens at the same gaps from the screen corner it was nearest, with the same larger side as the video's longer side. Example: 640x360 at 40 px from the right and 60 from the bottom opens a 4:3 video at 640x480 and a 9:16 one at 360x640, at those gaps.
  - A click on the video plays or pauses. A press that moves 4 px drags the window; the 8 px edges resize it (smallest 560 x 315).
  - The bar is Glass, shown on hover: the seek track across the top; Previous, Play, Next, 5 s back, 5 s forward (Tabler chevrons), volume; then Subtitles (steps through the tracks and off), Restore full view and the time ("0:37 / 2:49"; a click switches to the remaining time). The bar's bottom and side 6 px resize the window.
  - Subtitle elevation scales with the window: it keeps the share of the full window's height it had there.
  - No right-click menu. The OSD is three quarters size (36 px tall, 13.5 px text) and sits 16 px from the edges. Text too wide for the window ends in "…"; the pill stays one line.
  - Restore full view, a double click (left or right) on the video, a click on the taskbar button, or a focus from outside (Alt+Tab) brings the full window back as it was.
- The bar shows while the cursor is near the bottom (the bar plus one bar height above) and hides at once when it moves above. It also hides 2 s after the mouse stops, unless the cursor is on the bar.

### Bottom bar buttons

IINA's standard controls, plus:

1. Stop: stops playback and unloads the file.
2. Previous frame / Next frame.
3. Previous video / Next video (the user, 2026-12-02):
   - Playlist mode: the playlist holds 2 or more files; the buttons walk it.
   - One file open: the buttons walk its folder (`folder.rs`), and the playlist holds the new file.
     - Order: the folder's own sort in Explorer (column and direction), or the Finder on a Mac. No saved sort: by name, digits by value; Downloads by date, newest first.
     - Episodes: names with S02E03, 2x03, "Episode 3" or "Show - 03" group per show. Each show plays as one run, by season and episode (E02 before E10), at the place of its first episode. Other files keep the folder's order.
     - At either end the OSD says "Last episode" or "First video in this folder", and nothing changes.
4. Loop toggle.
5. Snapshot.
6. Filters.
7. HDR Fixer.
8. Colour Correction.
9. In and Out points (A and B buttons); the Loop button loops A to B.
10. Loop Cutter, with a small settings menu, and Quick Convert beside it.
11. Zoom selector.
12. Smart Black Bar Removal.
13. Subtitle selector.
14. Playback speed: 0.25x to 4x in 0.25x steps, with no pitch change.

## Playback
- A 256 MB rewind cache keeps backward seeks instant (128 MB below 8 GB of installed RAM). Read-ahead follows the drive the file is on: 64 MB from an SSD (no seek penalty and TRIM support); 256 MB from a spinning disk, USB stick, card reader, network share or unknown drive.
- Volume goes up to 200%.
- At the end of a file, the video pauses on its last frame and stays loaded. Stop is different: it closes the video and unloads it.
- With loop on, the file loops with no gap and no dropped frame. Measured over 3 loops of a 2 s clip: frame-drop-count, decoder-frame-drop-count and vo-delayed-frame-count all 0.
- Gapless playback between tracks in a playlist.

### Speed hold

| Hold | Speed |
|---|---|
| Ctrl / Cmd | 2x |
| Ctrl / Cmd + Shift | 4x |
| Ctrl / Cmd + Alt / Option + Shift | 8x |

- The speed-up starts after the keys are held alone for 250 ms.
- A scroll or key press within those 250 ms cancels it, so Ctrl shortcuts and Ctrl+scroll still work.
- Audio mutes above 4x.
- The speed hold is off in text fields (Ctrl+Alt is AltGr on many Windows layouts).

### Frame step

- Buttons step one frame forward or back.
- Ctrl / Cmd + scroll wheel or touchpad: one wheel click is one frame.
- Back steps use mpv's reverse mode, which decodes a stretch between keyframes once and keeps its frames (copy-back decoding into a 1 GiB buffer). Measured on 1080p H.264, 250-frame stretches: 31 to 47 ms a step after the first two (about 400 ms), against 267 ms before. A file whose stretch does not fit (frames x frame size over 0.8 GiB, as 4K 10-bit with long stretches) keeps decoding from the keyframe (405 ms), so it never skips frames. Play and forward steps leave reverse mode at the same frame.

## Zoom

- Ready options, including Fit to screen.
- Smart Black Bar Removal: a button. It detects the bars once and crops them. It does not adapt later in the film.

## Markers

- Add markers at timestamps. A name is optional.
- Two bar buttons left of Loop Cutter: Add marker (at the current time, with the name panel) and Markers (a list: click a row to jump, its X deletes it at once). K adds one too, and the right-click menu has a Markers submenu. Right-click on a marker tick renames it; the seek bar's own right-click does nothing.
- Markers are private. They do not export as chapters.

## Per-video file

- It lives in ArkVid's local app folder (`sidecars\<hash of the video's path>.arkvid`), never in the video's folder (the user, 2026-12-02).
- It holds: last position, markers, colour correction, zoom.
- It is created the first time the video's settings are saved.
- A `movie.mkv.arkvid` that an older version left beside the video moves to the app folder when the video opens, and the old file is deleted.

## Image processing (playback only)

All three run as GPU shaders in one chain. Each one has a toggle to show the original at once. They apply to an export only with "Export video with applied effects" on (Loop Cutter or Quick Convert).

- **HDR Fixer:** off by default. mpv tone mapping with per-scene peak detection. Aim: HDR looks right on an SDR screen. It cannot match a hand-graded SDR release.
- **Colour Correction:** brightness, contrast, saturation, gamma, temperature, curves, LUT files. Saved per video.
- **Filters:** ArkImage's full filter library, rewritten as GPU shaders. ArkImage draws on the CPU, so its code does not carry over. Names and settings stay the same.
  - The panel is ArkImage's Filters tab (2026-12-01): the preset list at the left, New Preset above it, the selected preset's fields at the right.
  - Fields: Kernel (a menu), Halo prevention 0-100 %, Amount, Radius, Threshold, Grain smoothing 0-100. Each number has a slider and a value box; click the box to type.
  - Built-in presets are locked. Hover a row to clone it, or to delete your own.
  - The first field row holds the preset name and Save. Edits show on the video at once and reach the ini only on Save. Save is greyed until something changes; a press shows a circle-check alone for 2.5 s. New, Clone and Delete save at once. A new preset or a clone is selected with its name ready to type over. Double-click your own preset to rename it. The wheel scrolls the list.
  - Your presets are shared by every window (`filter_presets` in ArkVid.ini) and follow another window's change live. Each video keeps its own preset and its on/off switch; it takes the preset's current values when it opens.
  - Halo prevention is mpv's antiring strength. The threshold is soft: the gain rises from 0 at the threshold to full at twice it. Grain smoothing is an edge-aware 3x3 average after sharpening.
  - An older video file's Clamp ringing reads as 0 or 100 % halo prevention.

## A-B loop and clip export

- Encoding uses the graphics card first: NVIDIA NVENC, Intel Quick Sync, AMD AMF, then Windows' Media Foundation for any other card. Each is tested once with a tiny encode; the CPU encoder takes over when none works or a piece fails. Measured, HEVC 10-bit 4K smart cut: NVENC 13.0 s, Quick Sync 23.7 s, CPU 80.9 s; all frame-exact.
- Re-encoded pieces hold the frames shown in [A, B) as the source's packet list counts them. A rounded duration once added a frame when A fell between two frames.

- Set A and B (I and O). The section between them loops while the Loop button is in A-B form.
- I (or O) on the play head's own A (or B), within half a frame, removes that point. Removing one closes the Loop Cutter. While the play head sits on A (or B), that button turns red (#FB7185) instead of blue. Each point shows its own tick on the seek bar; the band between them needs both.
- The seek bar takes clicks over the whole blank strip round its line, along its whole length, in every bar style: 20 px above and 20 px below, from the bar's top edge to the buttons (the user, 2026-12-30).
- A press or drag on the seek bar snaps to A, B or a marker within 8 px (times the interface scale). Measured: 5 px right and 7 px left of each land on it; 12 px does not.
- The Loop Cutter stays off until A and B are both set: the bar button and the menu row are grey, and C or L shows "Set A (I) and B (O) first".
- Export the section to a new file. Two modes; each chip's hint sits under the chips:
  1. **Lossless:** stream copy, cut at the nearest keyframes. "No re-encode; cuts land on keyframes."
  2. **Smart Cut:** exact cut points. "Cuts land on exact frames." Its export row is a format dropdown with an Export button beside it (Lossless keeps one Export Clip button). The list opens upward when the panel ends below it.
     - **Source:** the smart cut below, in the source's format.
     - **H.264**, **H.265**, **MOV (ProRes)** and **AV1:** the whole range re-encoded to that format at the source's own video bitrate over A to B (packet sizes), with its frame rate, pixel format, colour tags and frame timing. Graphics card first, CPU last. Measured over 20 s: source 7.04 Mbps, H.264 6.83, H.265 6.98, 600 of 600 frames.
     - ProRes is 422 HQ, or 4444 for a 4:4:4 source; its rate is fixed by the profile (8 s clip: 90.8 MB). AV1: av1_nvenc, av1_qsv, av1_amf, then libsvtav1 (4:2:0) or libaom-av1.
     - Container: ProRes is always MOV; an MKV source stays MKV; anything else gives MP4.
- Every export keeps the frame rate, the colour tags, the metadata, the chapters (cut to A..B and timed from 0, none of zero length) and every audio and subtitle track, copied where the container holds them. Otherwise: lossless audio goes to ALAC and lossy audio to AAC at its own rate; text subtitles go to MP4 text; picture subtitles stay out of MP4 and MOV. MKV also keeps attached fonts. Subtitles that start before A stay out.
- **Export video with applied effects** (a toggle above the export row, off at every start, never saved): the clip gets colour correction, the filter shaders, the LUT and the HDR Fixer as shown, through ffmpeg's libplacebo filter with mpv's own shaders and values. Lossless is grey while it is on; the hint reads "Color correction, filters and HDR fixer settings will be applied to the exported output." An HDR source comes out SDR BT.709, tone-mapped (Fixer on) or clipped (off). Measured: brightness +45 took frame luma from 126 to 205.
     - The re-encode copies the source codec, profile, level, pixel format and colour tags, at a very high quality.
     - The joins must play without a stutter. Tested on H.264, HEVC and AV1: every frame matches the source.
     - Open-GOP HEVC (CRA keyframes, x265's default) does not join behind a re-encoded piece. For such files smart cut encodes the whole A-B range at the same settings.
- **Scale** at 100%, 66%, 50%, 33% or 25%; its label shows the result size at the right ("1920×1080"). Any scale but 100% re-encodes.
- Only buttons take Initial Caps; labels such as the effects toggle are sentence case.
- Clip names: `<video>_<A>-<B>-<format>`, each time as `00h01m23s12f` (hours, minutes, seconds, frame), the format as h264, h265, prores or av1 (Lossless and Source: the source's codec).
- **Quick Convert** (Q; the bar button right of the Loop Cutter, and a menu row): the whole file to another format. It holds Scale, the effects toggle and the format dropdown with Export. With effects off, the source's own format is not in the list, and the default is H.264, or H.265 for an H.264 source. With effects on, all four show and the default is H.264. Its file: `<video>_<format>`. A save goes through the same dialog and status line as a clip; the status wraps a long file name between letters.
- While an export encodes, the status line shows its percentage ("Encoding to AV1 7%") and its Export button becomes Cancel. Cancel stops ffmpeg, deletes the part-written file and shows "Export cancelled." Measured on a 2 h 1080p H.264 file: 7% after 60 s; Cancel stopped it within 3 s. The whole file to H.265 (hevc_nvenc): 23 min 31 s, 216000 of 216000 frames.
- Export first asks where to save, with the name filled in. The dialog opens in the folder used last (`export_dir`); the first time, the video's own folder, or Videos when it cannot be written. "Show in folder" appears when the export ends and opens that folder with the clip selected.
- Exports use the bundled ffmpeg: BtbN's master GPL shared build (ffmpeg, ffprobe, DLLs). The release cuts need its `trim` bitstream filter, which release 9.0 lacks.

## Playlist and queue

- Holds music and video together.
- A list in the style of foobar2000: sortable columns, drag to reorder, multi-select.
- Files dropped on the window: the first plays at once; the others of the same drop join the list after it.
- An "Up next" queue above it, in the style of Spotify. Queued files play next and leave the playlist as it is.
- No album art. No tag editor.

## Subtitles

- The subtitle panel has two columns, 600 px wide, 16 px padding, 24 px between columns. Small labels name each control; the first label's capitals sit 16 px from the top.
  - Left: Load file and Find online in one row; under them a search field and its button: the user's own words, not the file's name (Enter or the button searches; an empty field searches by the file; up to 40 results); the sync line and its buttons; then one list of Off, the tracks (tagged "embedded" or "file") and the online results. The list scrolls (wheel) and ends where the right column ends. A cut-off name ends in "…" and shows in full in a tooltip.
  - The selected row has a 4 px accent strip at its right edge with a tail fading to the left (screen blend). Other rows get a faint fill on hover. Rows stop 8 px before the scrollbar.
  - Right: Font; Size (pt) and Weight (the weights the font has); Leading and Tracking (percent); Colour (swatch, hex, H S B); Stroke, Shadow opacity, Shadow spread (the blur radius), Shadow distance and Elevation (screen px, -512 to 512, up positive), each a slider with a number field; an "Override SRT formatting" switch.
  - Tab and Shift+Tab move through the fields and menus in reading order: Font, Size, Weight, Leading, Tracking, hex, H, S, B, Stroke, the three shadow values, Elevation. Tab applies the field it leaves. Esc closes the weight menu.
  - H, S and B drags each cross their whole range in 200 px. A drag starts from the value as shown, with no jump; Shift (5x) pressed mid-drag goes on from the current value.
  - Sliders snap to their default when the knob comes within 1.25 % of the track or 4 px of it, whichever is wider.
  - A number field away from its default (size, leading, tracking, stroke, the three shadow values, elevation) shows a reset button at its right on hover, in place of its unit. Resetting the size makes it follow the screen again.
  - Defaults (the user's, 2026-11-29): Figtree Regular 400 (built in), leading 100 %, tracking 0 %, white, stroke 2 px, shadow opacity 13 %, spread 0.5 px, distance 1.6 px, elevation 0, override off. Size follows the height of the screen the window is on: 32 at 1080 px, 40 at 1440, 48 at 2160, straight lines between and beyond, rounded to the nearest 4. A value the user changes stays; a set size stops following the screen. Settings from before these defaults (no `sub_style_version = 2`) take them once.
  - Font: the field opens on every Google Fonts name, 8 rows at a time, scrolled to the font in use; typing narrows it. Names only.
  - Number fields change by dragging sideways (Shift: 5 times faster) or by typing: a click selects the value, Enter or a click elsewhere applies it, Esc cancels. Leading and tracking take up to 4 decimals typed; drags snap them to 0.25 %.
  - H, S and B keep their own values while edited, so H moves on white and greys.
  - Every change shows at once, also while paused.
  - "Override SRT formatting" removes a plain subtitle file's own tags (colour, bold, italic); a styled .ass track keeps them. Off by default.
- The Google Fonts name list is built into the app: each build fetches it (the copy in assets/ when offline). At launch ArkVid refreshes its own cache silently, once a week.
- Picking a font or weight downloads that weight's static file from Google Fonts (libass draws only the default weight of a variable font), installs it for the user, overwriting an older copy, and keeps a copy in ArkVid's font folder. The OSD says "Downloading Inter Thin…", then "Inter Thin installed". Installed fonts stay.
- Settings has "Restore default settings" above "Check for updates". A confirmation panel ("Restore default settings?", Cancel and Restore) comes first. Restore sets every app setting to its default and applies it at once; the user's own subtitle key and the answered install question stay. Per-video settings stay.
- The look applies to plain subtitles only; styled .ass files keep their own. It is stored in ArkVid.ini (`sub_font` to `sub_shadow_spread`).
- Sync: the subtitle panel says in words how far the subtitles run early or late ("Sync: subtitles 100 ms later"), with "< Earlier 50 ms" and "Later 50 ms >" buttons; < and > do the same. Each new file starts on time.

- The user's own key is stored encrypted for their Windows account (DPAPI) as `opensubtitles_key_protected`; a key pasted into `opensubtitles_api_key` is encrypted on the next start. One that cannot be unlocked (another PC or user) is kept as it was, and the built-in key fills in.
- When the key is refused (401, 403) or its daily limit is used up (406, 429), a panel asks for the user's own key: a button opens opensubtitles.com/consumers, a field takes the pasted key (Ctrl+V), Save stores it in ArkVid.ini and searches again. The automatic search on load asks once a session; a search the user starts always asks.
- Panels: 16 px side and bottom padding, 8 px between stacked controls. Every button and field in the app is 32 px tall (`gfx::CONTROL_H`), so controls side by side line up; tests in `panel.rs` and `playlist.rs` check it.
- Releases carry ArkVid's own OpenSubtitles key, scrambled (XOR with a pad made at build time), so the finder works without setup. A key in ArkVid.ini takes its place. The public source has no key.

- An online subtitle is saved beside the video under the video's own name: "Movie.srt" for "Movie.mkv". A file that has the name already moves to "Movie.2.srt", then 3 and up; none is overwritten. Picking a numbered one in the list swaps the two names. A folder that takes no files: the app folder's `subs`.
- Automatic finder: match the file by hash on OpenSubtitles, then by file name. This is the same method as Stremio's.
- The user supplies the OpenSubtitles API key.
- Stremio code may be reused if its license allows. Some of Stremio's matching runs on its server. Check which parts are public before relying on them.

### Series tracks

- An audio or subtitle track picked in one episode is picked in the other episodes of its series: the same show in the same folder, as Previous / Next finds it. Other videos keep their own defaults.
- The match is by language, then title, then place in the list, never by track number alone. Without a match the file's own defaults play.
- "Off" carries over too. A subtitle file from Load File is matched by season and episode number in the folder it came from. After an online subtitle, the next episode is searched for online and loads only an exact match.
- Choices are kept in `series.json` in the local app folder: 300 shows, the one used longest ago goes first.

## Recovery

- Smoothing that fails or hangs restarts by itself; after three restarts in five minutes, or a hang, the video goes on without it and the OSD says so.
- A video track that mpv turned off is turned on again. Sound that stops while the video plays is started again. A sound track shorter than the video is left alone after one try.
- Each recovery is a line in `freeze.log` in the local app folder.

## Keys

| Key | Action |
|---|---|
| Space | Play / pause. With the bar hidden the bar stays hidden |
| Left / Right | Seek 5 s exactly; Shift 10 s, Ctrl / Cmd 30 s. With the bar hidden the bar stays hidden, and a 2 px accent line along the window's bottom shows the position while the OSD shows: ACCENT at 66% (normal blend), fading in 250 ms and out 600 ms, eased |
| Up / Down, wheel | Volume 5%. With the bar hidden, Up and Down leave it hidden |
| , and . | Previous / next frame |
| Ctrl + wheel | One frame per wheel click |
| PageUp / PageDown | Previous / next file |
| [ and ], - and = | Speed down / up one slider step |
| < and > | Subtitles 50 ms earlier / later |
| R | Loop: off, whole video, A-B (A-B only with both points) |
| I / O | Add In Point / Add Out Point |
| K | Marker at the current time |
| M | Mute |
| W | Snapshot menu: Unfiltered (Actual) Frame or Filtered Onscreen Output. A save dialog follows, in the folder used last (first time: Pictures\ArkVid), with the name filled in. |
| Ctrl+I (Cmd+I) | Unfiltered snapshot, no menu |
| Enter / Esc | In a question (delete, restore defaults, preset delete): confirm / cancel |
| P | Playlist drawer |
| T | Always on top |
| U | Picture-in-picture |
| X | Stop |
| C or L | Loop Cutter |
| Q | Quick Convert |
| S | Subtitles panel |
| E | EZS Smooth Motion on for this video, or off (outside the playlist drawer) |
| A | Next audio track (only with more than one) |
| Up / Down, Enter (Snapshot, Zoom, Subtitles, Markers, Filters panel) | Move through the list (snapshot kinds, zoom levels, subtitle tracks, markers, filter presets) and pick the lit row. While one of these panels is open, the keys do not change the volume. |
| Z | Zoom panel |
| B | Smart Black Bar Removal |
| H | HDR Fixer |
| G | Colour Correction |
| V | Filters |
| D | Total or remaining time |
| Shift + K | Markers list |
| Delete | Move the playing file to the Recycle Bin (Trash), after a confirmation |
| Shift + Delete | Delete the playing file directly, after a confirmation |
| Tab / Shift + Tab (subtitle panel) | Next / previous field |
| E, Delete, Enter (drawer) | Queue, remove, play the selected rows |
| Ctrl + O | Add files |
| Ctrl + B | Next bar style |
| F, Alt+Enter (Ctrl+Cmd+F on the Mac), double-click | Fullscreen; Enter alone does nothing in the player (the user, 2026-12-19); in picture-in-picture, F goes back to the full window in fullscreen |
| Esc | Close a panel, the drawer or fullscreen; with nothing open, open files |

## Like ArkImage

- Multi-instance mode (right-click menu; `multi_instance` in the ini; off by default; the user, 2026-12-29).
  - Off: a file from Explorer or Finder plays in the open window. It takes the place of the current file and clears the playlist and Up next. Files selected and opened together make one playlist. On Windows, Explorer gives the files to the open window directly and starts no second ArkVid (the user, 2026-12-30); two double-clicks one after another each play. Starting ArkVid again with no file brings the window to the front.
  - Turned off with several windows open: none closes. The window opened last takes each new file; when it closes, the newest one left does.
  - On: every file from Explorer or Finder opens a window of its own.
- Windows, with Multi-instance mode on: starting the same exe again opens a new window. Starting a different ArkVid exe hands its files to the open window, which plays them in place of the current video. A file opened from File Explorer always opens a new window: of the installed copy if there is one, else of the exe Explorer starts.
- A bar button opens files (Ctrl+O); the drawer's Add button adds them to the playlist.
- Resume (playlist drawer, `resume_playback` in the ini): each video reopens where it was left. On by default.
- In and Out points: buttons A and B (Tabler square-letter-a/b; keys I and O) set them at the play head. An Out point before the In point swaps them. A play head outside A to B jumps to A. The points belong to the file and clear on the next one.
- The loop button: with both points set it cycles A-B (Tabler a-b icon, blue, only A to B plays), off (points kept), whole video (blue), A-B. Without both points it toggles off and whole video. Setting the second point turns A-B on. L presses it.
- Delete the playing file: Del moves it to the Recycle Bin (Trash on the Mac); Shift+Del deletes it directly. Both pause and ask first (Cancel / Delete). The right-click menu has both. The file's sidecar goes with it, and the next file in the playlist plays, or playback stops.
- Several windows share one settings file with no manager process. A save writes only the settings that window changed, so the last change from any window wins and new windows inherit it.
  - Bar style and the subtitle look follow live: every open window takes them within a second.
  - Every other setting waits: open windows keep their value until they start again.
  - Per-file settings (HDR Fixer, zoom, crop, colour, filters, markers, position) stay with each file, never shared.
- Crash recovery: a hidden backup process gets the playlist, file, position, pause and window place 4 times a second. A crash, or 15 s without answering, reopens them at that position. Three crashes in a row stop the chain.
- A watchdog writes the main thread's stack to `freeze.log` (local app folder) after 3 s without a beat. A modal dialog does not count.
- Updates: at launch, the newest GitHub release with `arkvid.exe` downloads, is checked, replaces the exe and restarts it at the same position. While it downloads, the OSD shows "Downloading ArkVid x.x.x…" until it ends; a failed download says so.
- OSD, upper left: a frosted pill after ArkImage's (32 px blur, #101010 at 150/255, round ends), 48 px tall, 20 px side padding, 16 px from the video's edges, Geist Medium 18 px (times in Geist Mono). It shows volume, mute, speed, pause, seeks, frame steps and messages at full strength until 1.25 s, fading in and out over 250 ms (gone at 1.5 s). The OSD copies and blurs the screen under itself 30 times a second (2.6 ms a frame) and is excluded from screen capture, so it is not in screenshots or recordings.
- With no file open, the bar stays up, the OSD says how to open files, and a click on the empty video opens the file dialog.
- The Open button is the first button on the bar.
- Playback speed is a slider with 12 stops: 0.25x steps to 2x, then 2.5x, 3x, 3.5x and 4x. A held speed (8x) shows at the top stop.
- Right-click on the video opens a menu with every bar action: Open; Play/Pause, Stop, Previous and Next video; Loop (submenu: Loop, Add In Point, Add Out Point, Loop Cutter, Quick Convert); Speed (submenu of the 12 stops); Subtitles; Mute; Video (submenu: Zoom with its own submenu, Black Bar Removal, HDR Fixer, Colour Correction, Filters); Snapshot; Playlist; Fullscreen; Bar style (submenu); Check for updates. The first row, above a separator, is Install ArkVid on a portable copy and Reinstall ArkVid once installed. Rows show shortcuts and current values; toggles show a tick.
- Menus are popup windows of their own: they open down and right of the cursor, flip left or move up near an edge, and stay inside the monitor's work area even past the video window's edges. A submenu opens beside its row. Esc, a click elsewhere, leaving the app, or moving or resizing the window closes them. A menu taller than the work area is cut to it and scrolls: a strip at the top or bottom shows only where there is more, and resting the cursor on it scrolls 6 px a frame. The main menu has no tick column (Mute reads Unmute while muted); submenus of choices keep one.
- Tooltips show at once (no delay), fade in and out over 125 ms, and let the mouse through.
- With a panel open, every other bar button still shows its tooltip, over the panel; only the button that owns the open panel shows none.
- Every button label is in Initial Caps (units such as "ms" stay as written). A test fails on any other.
- Every text field edits like the system's. Arrows, Home and End move the caret; Ctrl steps words (Option on the Mac, Cmd to the ends); Shift selects. A click places the caret, a drag selects, a double click takes the word. Cut, Copy, Paste, Select all, Undo and Redo have their usual keys. A right click opens a menu: Undo, Cut, Copy, Paste, Delete, Select all.
- A click on the right-hand time switches it between the total and the time left ("-00:40:00"), saved as `show_remaining`.
- The seek track takes the room between the controls; the times drop out when it would be under 48 px.
- The window title always names the app and its version: "ArkVid 0.7.8", or "<video> - ArkVid 0.7.8".
- A gear button opens Settings: the bar style (Panel, Glass, Liquid Glass; Ctrl+B too), Check for updates with the version, and Install ArkVid while the running copy is not installed. A check the user asks for reports its result in the OSD.
- A click on the video pauses or plays at once; a double click goes fullscreen and undoes the first click's pause, as MPC-HC.
- Media keys and the system media controls work, also with ArkVid in the background: play/pause, play, pause, stop, next and previous (through ArkVid's playlist), forward and rewind (10 s). Volume keys change the system volume, as in every player.
- A sideways scroll does nothing: no timeline scrubbing on Windows or macOS.
- A new OSD message over one that shows replaces it at full strength, with no new fade-in.
- The window is at least 1280 px wide: the Panel bar needs 1264 px with every button (the user chose 1280, 2026-12-02).
- Every bar tooltip names its keyboard shortcut.

## Open items

- macOS: the interface windows are Windows code (layered child windows). The Mac needs its own overlay; see `mac-handoff.md`.
- Open-GOP HEVC smart cut copies nothing yet (see above).
