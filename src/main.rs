#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! ArkVid. mpv draws the video into our window (`wid`), so it keeps its full
//! GPU pipeline (gpu-next, d3d11, tone mapping, shaders). The interface is
//! layered child windows above mpv's video window: the bar, one panel, the
//! playlist drawer and a tooltip.

/// The modifier key names the interface shows: Ctrl and Alt, Cmd and Option on the Mac
/// (Cmd works wherever Ctrl does).
#[cfg(not(target_os = "macos"))]
macro_rules! ctrl {
    () => {
        "Ctrl"
    };
}
#[cfg(target_os = "macos")]
macro_rules! ctrl {
    () => {
        "Cmd"
    };
}
/// The fullscreen shortcut on each system
#[cfg(not(target_os = "macos"))]
macro_rules! full_key {
    () => {
        "Alt+Enter"
    };
}
#[cfg(target_os = "macos")]
macro_rules! full_key {
    () => {
        "Ctrl+Cmd+F"
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! alt {
    () => {
        "Alt"
    };
}
#[cfg(target_os = "macos")]
macro_rules! alt {
    () => {
        "Option"
    };
}

#[cfg(windows)]
mod chanvol;
#[cfg(windows)]
mod smooth_win;
// EZS Smooth Motion on the Mac: EZS-Core's Metal port, Apple's frame interpolation as the
// fallback engine (the user's call, 2026-12-14)
#[cfg(target_os = "macos")]
mod smooth_mac;
#[cfg(target_os = "macos")]
mod apple_fi;
/// The platform's smooth motion module: the same Smooth, lowest_refresh, adapter and
/// ask_integrated on both
#[cfg(windows)]
use smooth_win as smooth_sys;
#[cfg(target_os = "macos")]
use smooth_mac as smooth_sys;
mod config;
#[cfg(target_os = "macos")]
mod filelock;
mod errors;
mod export;
mod filters;
mod folder;
mod icon;
mod delta;
#[cfg(target_os = "macos")]
mod macpatch;
mod menu;
#[cfg_attr(target_os = "macos", path = "osd_mac.rs")]
mod osd;
mod update;
mod backup;
#[cfg(windows)]
mod stackdump;
mod ipc;
mod drive;
mod gfx;
mod install;
mod libinit;
mod mpv;
#[cfg_attr(target_os = "macos", path = "overlay_mac.rs")]
mod overlay_win;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_video;
#[cfg(target_os = "macos")]
mod mac_media;
mod panel;
mod playlist;
mod rename;
mod series;
#[cfg(windows)]
mod shellopen;
mod sidecar;
mod textedit;
mod subs;
mod substyle;
mod gfonts;
mod ui;

use config::Config;
use export::Progress;
use overlay_win::{Kind, OvEvent, Overlay};
use panel::{PHit, Pw, Ui};
use playlist::{DHit, DrawState, Dw, Entry, Playlist};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sidecar::{Marker, Sidecar};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ui::{Act, Bar, Style, View};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use textedit::{Edit, Step};
use winit::window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId, WindowLevel};

/// One open menu window. `area` is what shows on screen; a menu taller than the screen's
/// work area shows part of itself, `scroll` px down its full height.
/// The loop button: off, the whole file, or A to B (only with both points set).
#[derive(Clone, Copy, PartialEq, Debug)]
enum LoopMode {
    Off,
    All,
    Ab,
}

/// The full window's state before picture-in-picture.
#[derive(Clone, Copy)]
struct PipBack {
    maximized: bool,
    /// the window's place and size when not maximized or fullscreen
    rect: Option<(i32, i32, u32, u32)>,
    fullscreen: bool,
    style: Style,
}

/// Picture-in-picture's size for a larger side `long` and a video shape `aspect`.
fn pip_shape(long: u32, aspect: f32) -> (u32, u32) {
    if aspect >= 1.0 {
        (long, (long as f32 / aspect).round() as u32)
    } else {
        ((long as f32 * aspect).round() as u32, long)
    }
}

/// The screen (x, y, w, h) holding the centre of `r`, or the window's own.
fn monitor_of(w: &Window, r: (i32, i32, u32, u32)) -> (i32, i32, u32, u32) {
    let (cx, cy) = (r.0 + r.2 as i32 / 2, r.1 + r.3 as i32 / 2);
    w.available_monitors()
        .find(|m| {
            let (p, s) = (m.position(), m.size());
            cx >= p.x && cy >= p.y && cx < p.x + s.width as i32 && cy < p.y + s.height as i32
        })
        .or_else(|| w.current_monitor())
        .map(|m| (m.position().x, m.position().y, m.size().width, m.size().height))
        .unwrap_or((0, 0, 1920, 1080))
}

/// Where a picture-in-picture window of `size` goes so that it keeps `old`'s gaps to
/// the screen corner `old` was nearest (by its centre); kept on the screen.
fn pip_anchor(mon: (i32, i32, u32, u32), old: (i32, i32, u32, u32), size: (u32, u32)) -> (i32, i32) {
    let (mx, my, mw, mh) = (mon.0, mon.1, mon.2 as i32, mon.3 as i32);
    let (ox, oy, ow, oh) = (old.0, old.1, old.2 as i32, old.3 as i32);
    let (nw, nh) = (size.0 as i32, size.1 as i32);
    let right = ox + ow / 2 > mx + mw / 2;
    let bottom = oy + oh / 2 > my + mh / 2;
    let x = if right { mx + mw - (mx + mw - (ox + ow)) - nw } else { ox };
    let y = if bottom { my + mh - (my + mh - (oy + oh)) - nh } else { oy };
    (x.clamp(mx, (mx + mw - nw).max(mx)), y.clamp(my, (my + mh - nh).max(my)))
}

/// A remembered picture-in-picture rect still lies mostly on some screen.
fn pip_on_screen(w: &Window, (x, y, pw, ph): (i32, i32, u32, u32)) -> bool {
    let (cx, cy) = (x + pw as i32 / 2, y + ph as i32 / 2);
    w.available_monitors().any(|m| {
        let (p, s) = (m.position(), m.size());
        cx >= p.x && cy >= p.y && cx < p.x + s.width as i32 && cy < p.y + s.height as i32
    })
}

struct MenuWin {
    level: menu::Level,
    area: menu::Area,
    full_h: i32,
    scroll: i32,
    /// the rows' hits in full-menu coordinates
    hits: Vec<PHit>,
    hover: Option<Pw>,
    fades: gfx::Fades<Pw>,
}

/// The speed slider's stops: 0.25x steps up to 2x, then 0.5x steps up to 4x.
const SPEED_STOPS: [f64; 12] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 3.5, 4.0];

/// The stop nearest to `speed` (a held 8x shows at the top stop).
fn speed_stop(speed: f64) -> usize {
    (0..SPEED_STOPS.len()).min_by(|&a, &b| (SPEED_STOPS[a] - speed).abs().total_cmp(&(SPEED_STOPS[b] - speed).abs())).unwrap_or(3)
}

/// The window title: the name and the version, "ArkVid 0.6.9".
/// "ArkVid 0.8.0", or "ArkVid-Test 0.8.0" for a test copy (ArkVid-Test.exe): the
/// user tells the two apart while test copies run beside their own.
static APP_TITLE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let test = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().eq_ignore_ascii_case("arkvid-test"))).unwrap_or(false);
    format!("{} {}", if test { "ArkVid-Test" } else { "ArkVid" }, env!("CARGO_PKG_VERSION"))
});

/// Fixed playback behaviour from SPEC.md.

const MPV_OPTS: &[(&str, &str)] = &[
    ("vo", "gpu-next"),
    ("hwdec", "auto-safe"),
    // stop on the last frame of the last file; earlier files go on to the next
    ("keep-open", "yes"),
    ("volume-max", "200"),
    ("background-color", "#000000"),
    // mpv owns and paints the video window from the start, so an empty or
    // resized window shows black, not stale white
    ("force-window", "yes"),
    ("idle", "yes"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("input-cursor-passthrough", "yes"), // the mouse reaches our window, not mpv's
    ("osc", "no"),
    // the system's media controls (Windows: the media overlay and the keyboard's media
    // keys, also while ArkVid is in the background); the keys arrive as the key names
    // bound in MEDIA_KEYS
    ("media-controls", "yes"),
    ("osd-level", "0"),
    ("terminal", "yes"),
    ("msg-level", "all=warn"),
    // HDR Fixer off by default (the user's call); apply_hdr turns it on per file
    ("tone-mapping", "clip"),
    ("hdr-compute-peak", "no"),
    // perfect loops and gapless playlists
    ("gapless-audio", "yes"),
    ("prefetch-playlist", "yes"),
    ("cache", "yes"),
    // back steps keep a stretch of decoded frames here (see App::step_back)
    ("video-reversal-buffer", "1GiB"),
    ("demuxer-max-bytes", "64MiB"),
    ("audio-pitch-correction", "yes"),
    ("screenshot-format", "png"),
    ("screenshot-template", "%F %wH-%wM-%wS"),
    ("sub-auto", "fuzzy"),
    // Plain subtitles (SRT and the like; styled .ass files keep their own look): the
    // outline colour and softness here; font, size, colour, stroke and shadow come from
    // the subtitle panel (substyle.rs, ArkVid.ini). The user found mpv's default too grey
    // with a harsh outline.
    ("sub-border-color", "#E6000000"),
    // subtitles skip the video's colour, HDR and shader steps, so white stays white
    ("blend-subtitles", "no"),
];

/// The subtitle panel: 16 px sides, two 272 px columns 24 px apart.
const SUB_COL_W: f32 = 272.0;
const SUB_PANEL_W: f32 = 16.0 + SUB_COL_W + 24.0 + SUB_COL_W + 16.0;
/// Rows the font menu shows at once.
const FONT_ROWS: usize = 8;
/// Where its first label line starts, so the label's capitals sit 16 px from the top.
const SUB_TOP: f32 = 13.0;
/// The Filters panel's kernel menu shows this many rows; the wheel scrolls it.
const KERNEL_ROWS: usize = 8;
/// How long Save shows its check after a press.
const SAVED_CHECK: Duration = Duration::from_millis(2500);
/// Help under the preset fields (ArkImage's, without its Enter line).
/// Renderer options waiting for the render_set thread.
type RenderQ = Arc<(std::sync::Mutex<Vec<(String, String)>>, std::sync::Condvar)>;

/// mpv's "no crop": an empty video-crop left a crop in place on the Mac (measured: the
/// picture stayed cropped until "0x0+0+0" was set).
const NO_CROP: &str = "0x0+0+0";

/// The video-crop value for a stored crop ("" is none).
fn crop_value(c: &str) -> &str {
    if c.is_empty() { NO_CROP } else { c }
}

const FILTER_NOTES: [&str; 2] = ["Built-in presets are locked: clone one to change it.", "Double-click yours to rename it. Click a value to type it."];

/// How far one design px of drag moves each style number.
fn sub_num_step(i: u8) -> f32 {
    match i {
        0 | 1 | 2 => 0.25,
        // H, S and B each cross their whole range in 200 px
        3 => 1.8,
        6 | 8 => 1.0,
        7 | 9 | 10 => 0.05,
        _ => 0.5,
    }
}

trait RoundTo {
    fn round_to(self, i: u8) -> f32;
}

/// Size keeps one decimal, leading and tracking four (the user's choice); H, S, B whole.
impl RoundTo for f32 {
    fn round_to(self, i: u8) -> f32 {
        match i {
            0 | 7 | 9 | 10 => (self * 10.0).round() / 10.0,
            1 | 2 => (self * 10_000.0).round() / 10_000.0,
            _ => self.round(),
        }
    }
}

/// "Regular 400" and the like.
fn weight_name(w: u16) -> String {
    let n = match w {
        100 => "Thin",
        200 => "ExtraLight",
        300 => "Light",
        400 => "Regular",
        500 => "Medium",
        600 => "SemiBold",
        700 => "Bold",
        800 => "ExtraBold",
        900 => "Black",
        _ => "",
    };
    if n.is_empty() { w.to_string() } else { format!("{n} {w}") }
}

/// Every UI animation takes 250 ms (SPEC).
const ANIM: Duration = Duration::from_millis(250);
/// The bar hides this long after the mouse stops.
const IDLE_HIDE: Duration = Duration::from_millis(2000);
/// The speed hold starts after the keys are held alone this long.
/// Tooltips fade in and out over 125 ms.
const TIP_FADE: f32 = 0.125;
/// Picture-in-picture's shadow: width in design px and opacity at the window's edge.
#[cfg(windows)]
const PIP_SHADOW_PX: f32 = 24.0;
#[cfg(windows)]
const PIP_SHADOW_ALPHA: f32 = 0.25;
/// The OSD's size in picture-in-picture, against the full window's.
const PIP_OSD_SCALE: f32 = 0.75;
/// The OSD's distance from picture-in-picture's top left edges, in design px.
const PIP_OSD_MARGIN: f32 = 16.0;
const HOLD_DELAY: Duration = Duration::from_millis(250);
const TIP_DELAY: Duration = Duration::ZERO;

const BAR: u8 = 0;
const PANEL: u8 = 1;
const DRAWER: u8 = 2;
const TIP: u8 = 3;
/// the right-click menu's windows: the menu, a submenu, and Zoom inside Video
const MENU0: u8 = 4;
const MENU_LEVELS: usize = 3;
/// The seek line: a 2 px progress line along the window's bottom while an arrow-key
/// seek's OSD shows with the bar hidden. Mouse-transparent, like the tip.
const LINE: u8 = MENU0 + MENU_LEVELS as u8;
/// The FPS counter's overlay (upper right; it lets the mouse through)
const FPS: u8 = LINE + 1;
/// How long a reconfig with no output open waits before it counts as a failure.
const AUDIO_DOUBT: Duration = Duration::from_millis(300);
const LINE_H: f32 = 2.0;
/// The seek line's strength at full fade: 66%, normal blend (the user's choice, 2026-12-06).
const LINE_ALPHA: f32 = 0.66;
/// The OSD shows a message at full strength for OSD_HOLD, fading in and out over
/// OSD_FADE: gone OSD_HOLD + OSD_FADE after it appears. Hold 1.25 s (the user's choice,
/// 2026-12-06; it was 1.5 s).
/// Scrub seeks a second at most, while the seek handle is dragged.
const SCRUB_RATE: f64 = 24.0;
const OSD_HOLD: f32 = 1.25;
const OSD_FADE: f32 = 0.25;
/// The seek line's fade in and out, in seconds (smoothstep).
const LINE_IN: f32 = 0.25;
const LINE_OUT: f32 = 0.6;

static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

#[derive(Debug)]
pub enum UserEv {
    Wake,
    FileLoaded,
    EndFile,
    /// mpv opened, closed or failed to open the sound output
    AudioReconfig,
    /// script-message from mpv's IPC (test hooks)
    Message(Vec<String>),
    /// files from a second launch (ipc.rs): they replace what plays
    Open(Vec<String>),
    /// an update check's outcome; true when the user asked for it
    Update(update::Outcome, bool),
    /// the answer to the install question (asked on its own thread)
    InstallAnswer(bool),
    /// the answer to the Smooth motion warning on a built-in graphics card
    SmoothAnswer(u8),
    /// a snapshot's file, or why it failed
    /// a snapshot taken: its temporary file and the name the save dialog suggests
    Snapshot(Result<(String, String), String>),
    /// a file deleted from the bin (true: for good), or why not
    Deleted(String, bool, Result<(), String>),
    /// Google Fonts' family list, or why it failed
    FontList(Result<Vec<gfonts::Family>, String>),
    /// one weight of a font family downloaded and installed, or why not
    FontInstalled(String, u16, Result<(), String>),
    /// macOS: files Finder sent (double-click, Open With, a drop on the Dock icon)
    #[cfg(target_os = "macos")]
    FinderOpen(Vec<String>),
    /// a launch in single-window mode gave this window its files, and when (ipc.rs)
    OpenHere(Vec<String>, u64, ipc::Claim),
    /// Explorer handed files to this process (shellopen.rs): one double-click or selection
    #[cfg(windows)]
    ShellOpen(Vec<String>, ipc::Claim),
    /// macOS: Cmd+Q or Quit from the Dock; quits as the close button does
    #[cfg(target_os = "macos")]
    Quit,
    /// a Dock click on the running app (macOS): picture-in-picture ends
    Reopen,
    /// a two-finger double tap (macOS Smart zoom): a double right click
    SmartZoom,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Open {
    Act(Act),
    Marker(usize),
    /// asks for the user's own OpenSubtitles key; the reason the built-in one failed
    SubKey,
    /// "Delete this file?" (true: for good, not to the bin)
    ConfirmDelete(bool),
    /// "Restore default settings?" with Restore and Cancel
    ConfirmRestore,
    /// the playing file's new name
    Rename,
}

struct Hold {
    tier: u8,
    since: Instant,
    cancelled: bool,
    /// Set once active: speed and mute to restore.
    restore: Option<(f64, bool)>,
}

#[derive(Default)]
struct Cutter {
    rx: Option<Receiver<Progress>>,
    status: String,
    last: Option<PathBuf>,
}

#[derive(Default)]
struct SubState {
    rx: Option<Receiver<Result<Vec<subs::Found>, String>>>,
    dl: Option<Receiver<Result<subs::Saved, String>>>,
    results: Vec<subs::Found>,
    status: String,
    auto: bool,
    /// the user's own search words (the panel's field)
    query: String,
}

#[cfg(windows)]
type Held = std::fs::File;
#[cfg(target_os = "macos")]
type Held = filelock::Lock;

struct App {
    cfg: Config,
    files: Vec<String>,
    proxy: EventLoopProxy<UserEv>,
    window: Option<Arc<Window>>,
    hwnd: isize,
    mpv: Option<Arc<mpv::Mpv>>,
    ov: Vec<Overlay>,
    bar: Bar,
    view: View,
    drawn: Option<(View, Style, u32, u32)>,
    alpha: f32,
    show: bool,
    fade_from: (f32, Instant),
    was_fading: bool,
    last_move: Instant,
    cursor_hidden: bool,
    /// back steps run in mpv's reverse mode (play-dir backward), which decodes a stretch
    /// once and keeps the frames: 267 ms a step from the keyframe before, about 31 ms here
    reverse: bool,
    /// reverse mode was just entered: the next frame-step is swallowed
    reverse_fresh: bool,
    /// a step may have been swallowed: check_back_step steps once more if it did not move
    step_retry: bool,
    /// keep asking mpv to play until then (after leaving reverse mode)
    play_until: Option<Instant>,
    /// this file's stretches do not fit mpv's reverse buffer: back steps decode from the
    /// keyframe as before. None until the first back step checks it.
    no_reverse: Option<bool>,
    /// a reverse step in flight: where it started, where it should land, when it began
    back_expect: Option<(f64, f64, Instant)>,
    /// the cursor in the video window, client pixels (where a right-click opens the menu)
    cursor_at: (f64, f64),
    /// the open right-click menus, outermost first: which menu, its screen area, its rows' hits
    menus: Vec<MenuWin>,
    /// a scroll strip the cursor rests on: (menu, -1 up or 1 down)
    menu_scrolling: Option<(usize, i32)>,
    menu_hover: Option<(usize, Pw)>,
    hovering_bar: bool,
    drag: Option<Act>,
    mods: ModifiersState,
    last_click: Option<Instant>,
    size: (u32, u32),
    // panel
    open: Option<Open>,
    phits: Vec<PHit>,
    phover: Option<Pw>,
    /// hover blends of the panel and of the bar (250 ms)
    pfades: gfx::Fades<Pw>,
    /// tooltip fade: from, to, start (125 ms each way)
    tip_fade: (f32, f32, Instant),
    bfades: gfx::Fades<Act>,
    pdrag: Option<Pw>,
    /// the cursor over the panel, in window pixels (tooltips of cut-off rows)
    pcursor: (f32, f32),
    /// the subtitle list's scroll in design px, and the most it can scroll
    sub_scroll: f32,
    sub_scroll_max: std::rc::Rc<std::cell::Cell<f32>>,
    /// the Filters panel: the preset list's first row and the most it can scroll, the
    /// kernel menu (open, first row), and the last row press, for a double click
    filter_scroll: usize,
    filter_scroll_max: std::rc::Rc<std::cell::Cell<usize>>,
    kernels_open: bool,
    kernel_first: usize,
    /// the open format menu (Pw::CutFormat or Pw::ConvFormat), the Loop Cutter's Smart
    /// format (0 Source .. 4 AV1), and Quick Convert's pick (None: the default rule)
    fmt_open: Option<Pw>,
    /// the list row Up / Down moved to in an open panel; Enter picks it
    kfocus: Option<Pw>,
    cut_fmt: u8,
    conv_fmt: Option<u8>,
    filter_press: Option<(usize, Instant)>,
    /// when Save was pressed: its check shows for 2.5 s
    filter_saved_at: Option<Instant>,
    /// the last dropped file: a drop of several files arrives as one event each
    drop_at: Option<Instant>,
    /// a seek-bar drag silenced the sound: the release brings it back
    scrub_play: bool,
    /// a seek-bar drag paused a playing video: the release plays it again
    scrub_resume: bool,
    /// scrubbing: when the last seek went out, and a newer spot waiting for its turn
    /// (SCRUB_RATE a second at most; the tick sends the waiting one)
    scrub_sent: Option<Instant>,
    scrub_wait: Option<f64>,
    /// The user's presets when the Filters panel opened: a changed value box offers
    /// undo to them.
    filter_snap: Vec<filters::Preset>,
    /// What apply_shaders last set in mpv (set_once).
    applied: std::collections::HashMap<String, String>,
    render_q: Option<RenderQ>,
    /// The preset row asking "delete?" (its place among all presets).
    preset_del: Option<usize>,
    /// Hold to compare: the filter shown while a compare button is held, and which.
    ab_hold: Option<filters::Filter>,
    ab_held: Option<u8>,
    /// The selected preset before its last kernel change and before its last value
    /// change; a slider drag counts once, from press to release (slide_from).
    ab_kernel: Option<filters::Preset>,
    ab_value: Option<filters::Preset>,
    slide_from: Option<filters::Preset>,
    /// the subtitle style field being typed in (its text is `edit`)
    sub_edit: Option<Pw>,
    /// its value is still selected: the first key replaces it
    /// the mouse is selecting text in the field being typed in
    text_drag: bool,
    /// when Explorer or Finder last gave this window a file (open_here)
    opened_at: Option<u64>,
    /// Liquid Glass: the picture in the window (x, y, width, height), and when it was read
    picture: (f32, f32, f32, f32),
    glass_at: Instant,
    /// the last presses on a text field: when, where, how many in a row
    text_click: Option<(Instant, f32, u8)>,
    /// the hue, saturation and brightness last set: white and greys have no hue of their
    /// own, so the colour alone would snap H back to 0 (the user's H drag did nothing)
    sub_hsb: Option<(f32, f32, f32)>,
    /// the Shift speed the field drag runs at (1 or 5)
    sub_drag_fast: f32,
    /// picture-in-picture: how to go back, when it started, a focus waiting for its
    /// click, and a move or resize to remember
    pip: Option<PipBack>,
    pip_since: Instant,
    pip_focus: Option<Instant>,
    pip_moved: bool,
    /// the video shape picture-in-picture keeps
    pip_aspect: f32,
    /// the In and Out points, and what the loop button does
    ab: (Option<f64>, Option<f64>),
    loop_mode: LoopMode,
    /// the full window's video height when picture-in-picture began (elevation scale)
    pip_full_h: f32,
    /// the settings file as last seen (live bar style and subtitle look)
    cfg_check: Instant,
    cfg_mtime: Option<std::time::SystemTime>,
    #[cfg(windows)]
    shadow: Option<Overlay>,
    /// where a press on the picture-in-picture video went down, until it drags
    pip_press: Option<(f64, f64)>,
    /// the last right click, for a double right click
    last_right: Option<Instant>,
    /// what sub-ass-override is set to now ("scale" is mpv's default)
    sub_override_now: &'static str,
    /// the video height and elevation sub-pos was last set for
    sub_pos_key: (i32, i32),
    /// a number field pressed: the field, the press x, its value then, and whether it moved
    sub_drag: Option<(Pw, f32, f32, bool)>,
    /// the weight menu is open
    sub_weights_open: bool,
    /// Google Fonts' families: the local cache or the built-in list, refreshed at launch
    gfonts: Vec<gfonts::Family>,
    /// the font menu's first row shown, and the most it can scroll
    font_scroll: usize,
    font_scroll_max: std::rc::Rc<std::cell::Cell<usize>>,
    /// the font folder was last named with a trailing "." (see FontInstalled)
    fonts_dir_flip: bool,
    pdirty: bool,
    // drawer
    pl: Playlist,
    drawer: bool,
    dhits: Vec<DHit>,
    dstate: DrawState,
    dpress: Option<(usize, f32, bool)>, // row, y, dragging
    dlast: Option<(usize, Instant)>,
    ddirty: bool,
    expected_next: Option<String>,
    // tooltip / toast
    tip_act: Option<(Act, Instant)>,
    toast: Option<(String, Instant)>,
    /// the OSD in the upper left (osd.rs): its window, what it shows, what it last drew
    osd: Option<osd::Osd>,
    osd_msg: Option<(String, bool, Instant)>,
    /// An arrow-key seek with the bar hidden: the bar stays down and the seek line shows.
    seek_line: Option<Instant>,
    /// What the seek line last showed: width, height, y, alpha.
    line_last: Option<(i32, i32, i32, u8)>,
    /// an update downloading: the OSD says so until it ends
    updating: Option<String>,
    /// what the OSD last drew and when: a redraw makes Windows send messages that wake the
    /// loop again, so redraws are capped (90 wakes a second when they were not)
    osd_last: Option<(String, i32, i32, u8, Instant)>,
    /// the position at the last poll, to tell a seek from playback
    last_pos: (f64, Instant),
    /// what the tooltip shows and where, so it moves with the cursor
    tip_shown: Option<(String, i32, i32)>,
    /// the cursor over the bar, in bar pixels: hover tooltips follow it
    tip_cursor: (f32, f32),
    // per-video
    video: Option<PathBuf>,
    /// why the subtitle key prompt is open
    subkey_reason: String,
    subkey_asked: bool,
    /// crash recovery: the backup process and the state it last got (backup.rs)
    guard: Option<backup::Guard>,
    /// after a takeover: the state to reopen, until its file has loaded
    restore: Option<backup::State>,
    /// the video's audio tracks (id, label, current) and the system's outputs (mpv name,
    /// description), read once a second (refresh_audio)
    audio_tracks: Vec<(i64, String, bool)>,
    audio_devs: Vec<(String, String)>,
    audio_read: Option<Instant>,
    /// an audio track is on but no sound output opened: since when (refresh_audio retries)
    audio_lost: Option<Instant>,
    /// a reconfig found no output open: checked again AUDIO_DOUBT later, since a device
    /// switch passes through that state (on the Mac a picked output fell back at once)
    audio_doubt: Option<Instant>,
    /// the audio track last heard: the one the recovery turns back on
    audio_aid: i64,
    /// Smooth motion running on this file (smooth_win.rs, smooth_mac.rs), and the sound delay it set
    #[cfg(any(windows, target_os = "macos"))]
    smooth: Option<smooth_sys::Smooth>,
    smooth_delay: f64,
    /// when the monitors' refresh was last read for smoothing
    smooth_hz_at: Option<Instant>,
    /// frames announced and shown when the picture last moved (smooth_watch), the recent
    /// failures, and whether smoothing gave up: 1 until it is turned on again, 2 for good (a hang)
    smooth_seen: Option<(u32, u32, Instant)>,
    smooth_fails: Vec<Instant>,
    smooth_broken: u8,
    /// the sound's and the video's position at the last look (stream_watch), how many looks
    /// the sound stood still, the reopens since it last moved, and the times the video
    /// track was turned on again in this file
    sound_at: (f64, f64, Instant),
    sound_still: u32,
    sound_tries: u32,
    video_tries: u32,
    /// where this file's sound track proved to have ended before the video
    sound_end: Option<f64>,
    /// the tracks now set came from a series' choice
    series_on: bool,
    /// the Mac: the engine the running smoothing started with (0 EZS-Core, 1 Apple)
    #[cfg(target_os = "macos")]
    smooth_on_engine: Option<u8>,
    /// the FPS counter: the last count and when, and the text and window size shown
    fps_at: Option<(Instant, u32)>,
    fps_shown: Option<(String, (u32, u32))>,
    /// the open file, held so another program cannot delete, move or rename it while
    /// ArkVid has it loaded (hold_video)
    held: Option<(PathBuf, Held)>,
    side_path: PathBuf,
    side: Sidecar,
    side_saved: Option<Sidecar>,
    last_save: Instant,
    // features
    hold: Option<Hold>,
    cutter: Cutter,
    bars_rx: Option<Receiver<Result<Option<String>, String>>>,
    subs: SubState,
    edit: Option<Edit>,
    shader_dir: PathBuf,
    dur_tx: Option<Sender<String>>,
    dur_rx: Option<Receiver<(String, f64)>>,
    dump: Option<String>,
    dll: Option<PathBuf>,
    /// macOS: go full screen at this time (asked for while the window still opens, the
    /// request is dropped)
    fs_at: Option<Instant>,
}

/// Per-file read-ahead option for loadfile, by the drive the file is on.
fn read_ahead(path: &str) -> String {
    let k = drive::kind(path);
    log(&format!("drive {k:?}: read-ahead {}", k.read_ahead()));
    format!("demuxer-max-bytes={}", k.read_ahead())
}

/// Rewind cache: 256 MiB, or 128 MiB on a machine with less than 8 GB of RAM.
fn rewind_cache() -> &'static str {
    if installed_ram_gb() < 8.0 {
        "128MiB"
    } else {
        "256MiB"
    }
}

/// Installed RAM in GB (as sold, not as usable). ARKVID_TEST_RAM_GB overrides it.
fn installed_ram_gb() -> f64 {
    if let Some(v) = std::env::var("ARKVID_TEST_RAM_GB").ok().and_then(|v| v.parse().ok()) {
        return v;
    }
    #[cfg(windows)]
    {
        let mut kb = 0u64;
        if unsafe { windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory(&mut kb) } != 0 {
            return kb as f64 / (1024.0 * 1024.0);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(b) = mac::ram_bytes() {
        return b as f64 / (1024.0 * 1024.0 * 1024.0);
    }
    16.0
}

/// Apple's frame interpolation exists on this Mac (macOS 15.4+ and supported), asked once.
#[cfg(target_os = "macos")]
fn apple_ok() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| match apple_fi::available() {
        Ok(()) => true,
        Err(e) => {
            log(&format!("apple frame interpolation: {e}"));
            false
        }
    })
}

/// A panel control that holds text.
fn is_text(w: Pw) -> bool {
    matches!(w, Pw::RenameField | Pw::SubKeyField | Pw::MarkerName | Pw::SubFont | Pw::SubHex | Pw::SubQuery | Pw::SubNum(_) | Pw::FilterRename | Pw::FilterNum(_))
}

/// The clipboard, or in a test the file ARKVID_TEST_CLIP: a test never touches the user's.
fn pasted_text() -> Option<String> {
    match std::env::var_os("ARKVID_TEST_CLIP") {
        Some(f) => std::fs::read_to_string(f).ok(),
        None => overlay_win::clipboard_text(),
    }
}

fn copy_text(t: &str, hwnd: isize) -> bool {
    match std::env::var_os("ARKVID_TEST_CLIP") {
        Some(f) => std::fs::write(f, t).is_ok(),
        None => overlay_win::set_clipboard_text(t, hwnd),
    }
}

/// A step of the start is done (ARKVID_LOG): what a slow start waits on. `main` also says
/// how long Windows took to load the exe and reach it.
fn mark(what: &str) {
    log(&format!("start: {what}"));
}

#[cfg(windows)]
fn process_age_ms() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    unsafe {
        let (mut c, mut e, mut k, mut u, mut now): (FILETIME, FILETIME, FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
        GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
        GetSystemTimePreciseAsFileTime(&mut now);
        t(now).saturating_sub(t(c)) / 10_000
    }
}

fn log(msg: &str) {
    if std::env::var_os("ARKVID_DUMP_BAR").is_some() || std::env::var_os("ARKVID_LOG").is_some() {
        eprintln!("[{:>6}] {msg}", START.get().map(|t| t.elapsed().as_millis()).unwrap_or(0));
    }
}

impl App {
    fn mpv(&self) -> &mpv::Mpv {
        self.mpv.as_ref().unwrap()
    }

    fn cmd(&self, args: &[&str]) {
        let t0 = Instant::now();
        if let Err(e) = self.mpv().command(args) {
            log(&e);
        }
        let ms = t0.elapsed().as_millis();
        if ms > 500 {
            log(&format!("slow mpv command {}: {ms} ms", args.first().unwrap_or(&"")));
        }
    }

    fn set(&self, k: &str, v: &str) {
        if let Err(e) = self.mpv().set(k, v) {
            log(&e);
        }
    }

    fn getf(&self, k: &str) -> Option<f64> {
        self.mpv().get(k).and_then(|s| s.parse().ok())
    }

    fn toast(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        log(&format!("toast: {m}"));
        self.osd(m, false);
    }

    /// Show `text` in the OSD; `mono` sets it in Geist Mono (times).
    fn osd(&mut self, text: impl Into<String>, mono: bool) {
        // a message over one that still shows takes its place at full strength: a fresh
        // fade-in on each volume notch made the OSD blink
        let now = Instant::now();
        let showing = self.osd_msg.as_ref().is_some_and(|m| m.2.elapsed() < Duration::from_secs_f32(OSD_HOLD));
        let start = if showing { now.checked_sub(Duration::from_millis(250)).unwrap_or(now) } else { now };
        self.osd_msg = Some((text.into(), mono, start));
    }

    /// The seek line: ACCENT, 2 px tall, from the left edge to the play position, on the
    /// window's bottom. It shows while the OSD of a silent seek shows (OSD_HOLD + OSD_FADE from the last
    /// press, with the OSD's fade) and goes when the bar comes up.
    /// The FPS counter (EZS Smooth Motion menu): pictures shown a second, in the accent
    /// colour, Rajdhani SemiBold 16 px with a 2 px black stroke, 4 px from the top and right
    /// edges (the user's spec). Smoothing: what its window showed; else mpv's frame rate.
    fn place_fps(&mut self) {
        if !self.cfg.smooth_fps || self.video.is_none() || self.size.0 == 0 {
            if self.fps_shown.take().is_some() {
                if let Some(o) = self.ov.get_mut(FPS as usize) {
                    o.set_visible(false);
                }
            }
            return;
        }
        let now = Instant::now();
        let due = self.fps_at.is_none_or(|(t, _)| now - t >= Duration::from_secs(1));
        if !due && self.fps_shown.as_ref().is_some_and(|f| f.1 == self.size) {
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        let shown = self.smooth.as_ref().map(|s| s.counts().2);
        #[cfg(not(any(windows, target_os = "macos")))]
        let shown: Option<u32> = None;
        let fps = match (shown, self.fps_at) {
            (Some(n), Some((t, n0))) if n >= n0 => (n - n0) as f64 / (now - t).as_secs_f64().max(0.001),
            (Some(_), _) => 0.0,
            (None, _) => self.getf("estimated-vf-fps").unwrap_or(0.0),
        };
        if due {
            self.fps_at = Some((now, shown.unwrap_or(0)));
        }
        // the number alone (the user's call)
        let text = format!("{fps:.0}");
        if self.fps_shown.as_ref().is_some_and(|f| f.0 == text && f.1 == self.size) {
            return;
        }
        let s = self.bar.scale;
        let px = (16.0 * s).round();
        let stroke = (2.0 * s).round().max(1.0) as i32;
        let margin = (4.0 * s).round() as i32;
        let tw = self.bar.fonts.width(&text, px, gfx::Face::Counter).ceil() as i32;
        let cap = self.bar.fonts.cap_height(px, gfx::Face::Counter).ceil() as i32;
        let (w, h) = (tw + 2 * stroke + 2, cap + 2 * stroke + 2);
        let Some(mut ink) = resvg::tiny_skia::Pixmap::new(w as u32, h as u32) else { return };
        self.bar.fonts.draw(&mut ink, &text, px, gfx::Face::Counter, stroke as f32 + 1.0, (stroke + cap + 1) as f32, gfx::ACCENT);
        // the stroke: the text's coverage grown by `stroke` px in every direction, in black
        let a: Vec<u8> = ink.pixels().iter().map(|p| p.alpha()).collect();
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let mut m = 0u8;
                for dy in -stroke..=stroke {
                    for dx in -stroke..=stroke {
                        if dx * dx + dy * dy > stroke * stroke {
                            continue;
                        }
                        let (sx, sy) = (x + dx, y + dy);
                        if sx >= 0 && sy >= 0 && sx < w && sy < h {
                            m = m.max(a[(sy * w + sx) as usize]);
                        }
                    }
                }
                let i = ((y * w + x) * 4) as usize;
                // black stroke under the accent text (premultiplied)
                let t = ink.pixels()[(y * w + x) as usize];
                let ta = t.alpha() as u32;
                let sa = m as u32 * (255 - ta) / 255;
                out[i] = t.red();
                out[i + 1] = t.green();
                out[i + 2] = t.blue();
                out[i + 3] = (ta + sa).min(255) as u8;
            }
        }
        // placed by its painted edge, the stroke included: 4 px from the top and right
        let (mut right, mut top) = (0, h);
        for yy in 0..h {
            for xx in 0..w {
                if out[((yy * w + xx) * 4 + 3) as usize] > 0 {
                    right = right.max(xx);
                    top = top.min(yy);
                }
            }
        }
        let x = self.size.0 as i32 - margin - (right + 1);
        let y = margin - top;
        let o = &mut self.ov[FPS as usize];
        o.present(&out, w, h, x, y, 255);
        o.set_visible(true);
        if std::env::var_os("ARKVID_HITS").is_some() {
            log(&format!("fps counter {text} at {x},{y} {w}x{h}"));
        }
        self.fps_shown = Some((text, self.size));
    }

    fn place_line(&mut self) {
        const HOLD: f32 = OSD_HOLD;
        const FADE: f32 = OSD_FADE;
        let Some(o) = self.ov.get_mut(LINE as usize) else { return };
        let e = self.seek_line.map(|t| t.elapsed().as_secs_f32()).unwrap_or(f32::MAX);
        let dur = self.view.dur;
        if self.show || e >= HOLD + FADE || dur <= 0.0 || self.size.0 == 0 {
            if self.line_last.take().is_some() {
                o.set_visible(false);
                log("seek line: hidden");
            }
            if e >= HOLD + FADE {
                self.seek_line = None;
            }
            return;
        }
        // eased: in over LINE_IN, out over the last LINE_OUT, ending with the OSD
        let ease = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let a = (ease(e / LINE_IN).min(ease((HOLD + FADE - e) / LINE_OUT)) * LINE_ALPHA * 255.0).round() as u8;
        let pos = self.mpv().get("time-pos").and_then(|p| p.parse::<f64>().ok()).unwrap_or(self.last_pos.0);
        let frac = (pos / dur).clamp(0.0, 1.0);
        let w = ((self.size.0 as f64 * frac).round() as i32).max(1);
        let h = (LINE_H * self.bar.scale).round().max(1.0) as i32;
        let y = self.size.1 as i32 - h;
        if self.line_last == Some((w, h, y, a)) {
            return;
        }
        let first = self.line_last.is_none();
        self.line_last = Some((w, h, y, a));
        let c = gfx::ACCENT;
        let px: Vec<u8> = [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255].repeat((w * h) as usize);
        let o = &mut self.ov[LINE as usize];
        o.present(&px, w, h, 0, y, a);
        o.set_visible(true);
        if std::env::var_os("ARKVID_HITS").is_some() {
            log(&format!("seek line alpha {a} at {e:.3}"));
        }
        if first {
            log(&format!("seek line: shown w {w} h {h} y {y} of {}x{} frac {frac:.4}", self.size.0, self.size.1));
        }
    }

    /// The OSD for what changed since the last poll: volume, mute, speed, pause, seeks.
    fn osd_changes(&mut self, old: &View, v: &View, idle: bool, pos: f64) {
        self.sub_override_follow();
        self.sub_pos_follow(false);
        self.sub_size_follow();
        let now = Instant::now();
        let (p0, t0) = self.last_pos;
        self.last_pos = (pos, now);
        if idle || old.dur <= 0.0 || v.dur <= 0.0 {
            return;
        }
        let t = format!("{} / {}", gfx::fmt_time(pos), gfx::fmt_time(v.dur));
        if (v.volume - old.volume).abs() >= 0.5 {
            self.osd(format!("Volume {:.0}%", v.volume), false);
        } else if v.mute != old.mute {
            self.osd(if v.mute { "Muted" } else { "Sound on" }, false);
        } else if (v.speed - old.speed).abs() > 0.001 {
            self.osd(format!("Speed {:.2}\u{00D7}", v.speed), false);
        } else if v.paused != old.paused {
            self.osd(format!("{}  {t}", if v.paused { "Paused" } else { "Playing" }), false);
        } else {
            // a jump the clock does not explain is a seek or a frame step
            let expect = p0 + if old.paused { 0.0 } else { (now - t0).as_secs_f64() * v.speed };
            if (pos - expect).abs() > 0.75 || (old.paused && v.paused && (pos - p0).abs() > 0.0005) {
                self.osd(t, true);
            }
        }
    }

    /// Draw and place the OSD: the newest message (fading in and out over 250 ms around
    /// OSD_HOLD), or, with no file open, how to open one, for as long as nothing is open.
    /// It is drawn again every tick while it shows, so the frosted video under it moves.
    fn place_osd(&mut self) {
        const HOLD: f32 = OSD_HOLD;
        const FADE: f32 = OSD_FADE;
        let idle = self.video.is_none() && self.view.dur <= 0.0;
        let msg = match &self.osd_msg {
            Some((m, mono, t)) if t.elapsed().as_secs_f32() < HOLD + FADE => {
                let e = t.elapsed().as_secs_f32();
                // in over FADE, out over the last FADE
                let a = (e / FADE).min(1.0).min((HOLD + FADE - e) / FADE).clamp(0.0, 1.0);
                Some((m.clone(), *mono, a))
            }
            _ => None,
        };
        let msg = msg
            .or_else(|| self.updating.as_ref().map(|v| (format!("Downloading ArkVid {v}\u{2026}"), false, 1.0)))
            .or_else(|| idle.then(|| ("Click anywhere or drop files to open them".to_string(), false, 1.0)));
        let minimized = self.window.as_ref().map(|w| w.is_minimized().unwrap_or(false)).unwrap_or(true);
        if self.osd.is_none() {
            return;
        }
        let Some((text, mono, fade)) = msg.filter(|_| !minimized) else {
            self.osd.as_mut().unwrap().hide();
            self.osd_last = None;
            return;
        };
        let s = self.bar.scale;
        // picture-in-picture has no frame around it: the OSD sits further in
        let margin = if self.pip.is_some() { PIP_OSD_MARGIN } else { osd::MARGIN };
        let p = self.menu_point((margin * s).round() as i32, (margin * s).round() as i32);
        // picture-in-picture's pill is three quarters size: 36 px tall, 13.5 px text
        let s = if self.pip.is_some() { s * PIP_OSD_SCALE } else { s };
        // a message over video redraws at most 30 times a second (the video under it
        // moves); the idle hint sits over black and redraws only when it changes
        let fa = (fade * 255.0).round() as u8;
        if let Some((t, x, y, a, at)) = &self.osd_last {
            let same = *t == text && *x == p.x && *y == p.y && *a == fa;
            let live = self.osd_msg.is_some() || self.updating.is_some();
            if same && (!live || at.elapsed() < Duration::from_millis(33)) {
                return;
            }
        }
        self.osd_last = Some((text.clone(), p.x, p.y, fa, Instant::now()));
        let face = if mono { gfx::Face::Mono } else { gfx::Face::Medium };
        let px = osd::TEXT_PX * s;
        let max = (self.size.0 as f32 - 2.0 * (margin + osd::PAD) * s).max(40.0 * s);
        let text = self.bar.fonts.fit(&text, px, face, max);
        let (w, h) = ((self.bar.fonts.width(&text, px, face) + 2.0 * osd::PAD * s).round() as usize, (osd::H * s).round() as usize);
        // the screen under the pill and a blur radius around it, blurred
        #[cfg(windows)]
        let m = (osd::BLUR * s).round() as usize;
        #[cfg(windows)]
        let (cw, chh) = (w + 2 * m, h + 2 * m);
        #[cfg(windows)]
        let mut under = osd::Osd::capture(p.x - m as i32, p.y - m as i32, cw as i32, chh as i32);
        #[cfg(windows)]
        osd::blur(&mut under, cw, chh, m);
        // the pill's shape, smooth at its round ends
        let mut mask = resvg::tiny_skia::Pixmap::new(w as u32, h as u32).unwrap();
        gfx::rrect(&mut mask, gfx::rect(0.0, 0.0, w as f32, h as f32), h as f32 / 2.0, &gfx::paint(0xFFFFFF, 1.0));
        let mut pm = resvg::tiny_skia::Pixmap::new(w as u32, h as u32).unwrap();
        let (ta, tint) = (osd::TINT_A, osd::TINT);
        {
            let out = pm.data_mut();
            let mk = mask.data();
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    let a = mk[i + 3] as f32 / 255.0;
                    #[cfg(windows)]
                    {
                        let j = ((y + m) * cw + x + m) * 4;
                        for c in 0..3 {
                            let v = under[j + c] as f32 * (1.0 - ta) + tint[c] as f32 * ta;
                            out[i + c] = (v * a).round() as u8;
                        }
                        out[i + 3] = mk[i + 3];
                    }
                    // macOS: the blur view under this picture holds the video; the
                    // tint goes on top at its own alpha
                    #[cfg(target_os = "macos")]
                    {
                        for c in 0..3 {
                            out[i + c] = (tint[c] as f32 * ta * a).round() as u8;
                        }
                        out[i + 3] = (255.0 * ta * a).round() as u8;
                    }
                }
            }
        }
        // the cap height sits in the middle of the pill
        let base = ((h as f32 + self.bar.fonts.cap_height(px, face)) / 2.0).round();
        self.bar.fonts.draw(&mut pm, &text, px, face, osd::PAD * s, base, 0xE8E8E8);
        // test hook: the exact picture shown (the OSD is excluded from screen capture)
        if let Some(f) = std::env::var_os("ARKVID_DUMP_OSD") {
            let _ = pm.save_png(f);
        }
        if std::env::var_os("ARKVID_LOG_EVENTS").is_some() {
            log(&format!("osd {text} alpha {fa}"));
        }
        let osd = self.osd.as_mut().unwrap();
        osd.present(pm.data(), w as i32, h as i32, p.x, p.y, fa);
    }

    // ---------------------------------------------------------------- state

    /// A scrub seek, at most SCRUB_RATE a second (the user's 24, to spare the CPU); a spot
    /// that comes too soon waits, and the tick sends the newest one. Exact: a keyframe seek
    /// between two keyframes landed on the one before or the one after, by where playback
    /// was, and a slow drag flickered between them (8 backward jumps in 39 one-pixel steps).
    fn scrub_seek(&mut self, t: f64) {
        if self.scrub_sent.is_some_and(|s| s.elapsed() < Duration::from_secs_f64(1.0 / SCRUB_RATE)) {
            self.scrub_wait = Some(t);
            return;
        }
        self.scrub_wait = None;
        self.scrub_sent = Some(Instant::now());
        log(&format!("scrub seek {t:.3}"));
        self.cmd(&["seek", &format!("{t:.3}"), "absolute+exact"]);
    }

    fn poll_view(&mut self) {
        if let Some(t) = self.scrub_wait {
            if self.view.drag_seek.is_some() {
                self.scrub_seek(t);
            } else {
                self.scrub_wait = None;
            }
        }
        self.hold_video();
        if self.audio_doubt.is_some_and(|t| t.elapsed() >= AUDIO_DOUBT) {
            self.check_sound();
        }
        self.refresh_audio(false);
        let m = self.mpv();
        let f = |n: &str| m.get(n).and_then(|s| s.parse::<f64>().ok());
        let b = |n: &str| m.get(n).as_deref() == Some("yes");
        let idle = b("idle-active");
        let mut v = View {
            remaining: self.cfg.show_remaining,
            paused: b("pause") || idle,
            pos: if idle { 0.0 } else { f("time-pos").unwrap_or(0.0) },
            dur: if idle { 0.0 } else { f("duration").unwrap_or(0.0) },
            cached: f("demuxer-cache-time").unwrap_or(0.0),
            volume: f("volume").unwrap_or(100.0),
            mute: b("mute"),
            looping: self.loop_mode != LoopMode::Off,
            ab_a: self.ab.0,
            ab_b: self.ab.1,
            on_a: false,
            on_b: false,
            ab_loop: self.loop_mode == LoopMode::Ab,
            speed: f("speed").unwrap_or(1.0),
            hdr: self.side.hdr,
            crop: !self.side.crop.is_empty(),
            color: self.side.color.on && !self.side.color.is_neutral(),
            filter: self.side.filter.on,
            zoomed: self.side.zoom != "fit",
            subs: m.get("sid").map(|s| s != "no" && s != "auto").unwrap_or(false),
            list: self.drawer,
            top: self.cfg.always_on_top,
            open: match self.open {
                Some(Open::Act(a)) => Some(a),
                _ => None,
            },
            markers: self.side.markers.iter().map(|m| m.t).collect(),
            hover: self.view.hover,
            hov: self.view.hov.clone(),
            drag_seek: self.view.drag_seek,
            audio_tracks: self.audio_tracks.len() > 1,
            audio_devs: self.audio_devs.len() > 1,
            smooth: self.smooth_mode() > 0,
        };
        // While the speed hold runs, the bar shows the held speed but the
        // speed menu keeps its own value.
        let raw_pos = v.pos;
        // on a point within half a frame: its button turns red (set_point's own test)
        let fps = f("container-fps").filter(|x| *x > 0.0).unwrap_or(30.0);
        let near = |p: Option<f64>| !idle && p.is_some_and(|p| (p - raw_pos).abs() < 0.5 / fps);
        (v.on_a, v.on_b) = (near(self.ab.0), near(self.ab.1));
        v.pos = (v.pos * 10.0).round() / 10.0;
        v.cached = (v.cached * 2.0).round() / 2.0;
        let old = std::mem::replace(&mut self.view, v);
        let (nv, idle_now) = (self.view.clone(), idle);
        #[cfg(target_os = "macos")]
        {
            let title = self.video.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            mac_media::update(&title, nv.dur, raw_pos, !nv.paused && !idle_now, nv.speed);
        }
        self.osd_changes(&old, &nv, idle_now, raw_pos);
    }

    fn set_show(&mut self, show: bool) {
        if show != self.show {
            self.fade_from = (self.alpha, Instant::now());
            self.show = show;
            log(&format!("bar show={show}"));
            if show {
                self.ov[BAR as usize].set_visible(true);
            }
        }
        self.show_cursor(show || !self.is_fullscreen());
    }

    fn show_cursor(&mut self, on: bool) {
        if let Some(w) = &self.window {
            w.set_cursor_visible(on);
        }
        self.cursor_hidden = !on;
    }

    fn is_fullscreen(&self) -> bool {
        self.window.as_ref().map(|w| w.fullscreen().is_some()).unwrap_or(false)
    }

    /// Picture-in-picture: the same window, borderless with square corners, a third of
    /// the screen each way (or where the user last left it), above every other window.
    /// The bar is Glass with its own buttons; the right-click menu is off.
    fn enter_pip(&mut self) {
        let Some(w) = self.window.clone() else { return };
        self.close_menu();
        self.open_panel(None);
        if self.drawer {
            self.toggle_drawer();
        }
        let rect = w.outer_position().ok().map(|p| (p.x, p.y, w.inner_size().width, w.inner_size().height));
        self.pip_full_h = self.getf("osd-dimensions/h").unwrap_or(0.0) as f32;
        let back = PipBack { maximized: w.is_maximized(), rect, fullscreen: w.fullscreen().is_some(), style: self.bar.style };
        log(&format!("picture-in-picture from maximized {} fullscreen {} rect {:?}", back.maximized, back.fullscreen, back.rect));
        w.set_fullscreen(None);
        w.set_maximized(false);
        w.set_min_inner_size(Some(LogicalSize::new(ui::PIP_MIN_W as f64, ui::PIP_MIN_W as f64 * 9.0 / 16.0)));
        w.set_decorations(false);
        w.set_window_level(WindowLevel::AlwaysOnTop);
        overlay_win::square_corners(self.hwnd, true);
        // the window takes the video's shape: no black bars
        let aspect = self.video_aspect();
        self.pip_aspect = aspect;
        overlay_win::set_aspect(aspect);
        let (x, y, pw, ph) = match self.cfg.pip_rect.filter(|r| pip_on_screen(&w, *r)) {
            // the remembered size's larger side stays; the other follows the video
            // at the same gaps from the screen corner it was nearest
            Some((x, y, rw, rh)) => {
                let (pw, ph) = pip_shape(rw.max(rh), aspect);
                let (nx, ny) = pip_anchor(monitor_of(&w, (x, y, rw, rh)), (x, y, rw, rh), (pw, ph));
                (nx, ny, pw, ph)
            }
            None => {
                let (mx, my, mw, mh) = w.current_monitor().map(|m| (m.position().x, m.position().y, m.size().width, m.size().height)).unwrap_or((0, 0, 1920, 1080));
                // a third of the screen's width (or of its height, for a tall video)
                let (pw, ph) = if aspect >= 1.0 { (mw / 3, (mw as f32 / 3.0 / aspect).round() as u32) } else { (((mh as f32 / 3.0) * aspect).round() as u32, mh / 3) };
                let gap = (24.0 * self.bar.scale) as i32;
                (mx + mw as i32 - pw as i32 - gap, my + mh as i32 - ph as i32 - gap * 3, pw, ph)
            }
        };
        let _ = w.request_inner_size(PhysicalSize::new(pw, ph));
        w.set_outer_position(PhysicalPosition::new(x, y));
        self.pip = Some(back);
        self.pip_since = Instant::now();
        self.pip_focus = None;
        self.bar.style = Style::Glass;
        self.bar.pip = true;
        overlay_win::set_bar_edge((6.0 * self.bar.scale).round() as i32);
        self.place_shadow();
        self.place_bar(true);
        log(&format!("picture-in-picture at {x},{y} {pw}x{ph}"));
    }

    /// Back to the full window as it was.
    fn exit_pip(&mut self) {
        let Some(back) = self.pip.take() else { return };
        self.pip_focus = None;
        self.save_pip_rect();
        if let Some(w) = self.window.clone() {
            overlay_win::square_corners(self.hwnd, false);
            w.set_decorations(true);
            w.set_min_inner_size(Some(LogicalSize::new(1280.0, 540.0)));
            w.set_minimized(false);
            // the window's own size first, then maximized or fullscreen over it
            if let Some((x, y, rw, rh)) = back.rect.filter(|_| !back.maximized && !back.fullscreen) {
                let _ = w.request_inner_size(PhysicalSize::new(rw, rh));
                w.set_outer_position(PhysicalPosition::new(x, y));
            }
            w.set_maximized(back.maximized);
            if back.fullscreen {
                w.set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
            w.focus_window();
        }
        self.apply_on_top();
        self.bar.style = back.style;
        self.bar.pip = false;
        overlay_win::set_bar_edge(0);
        overlay_win::set_aspect(0.0);
        #[cfg(windows)]
        if let Some(sh) = self.shadow.as_mut() {
            sh.set_visible(false);
        }
        self.place_bar(true);
        log("picture-in-picture ended");
    }

    /// The video's display shape (width over height), 16:9 with no video.
    fn video_aspect(&self) -> f32 {
        match (self.getf("dwidth"), self.getf("dheight")) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => (w / h) as f32,
            _ => 16.0 / 9.0,
        }
    }

    /// Picture-in-picture's shadow: black, 24 px wide, 25 % at the window's edge and
    /// fading to nothing (half the width and opacity of Windows' own).
    fn place_shadow(&mut self) {
        #[cfg(windows)]
        {
            let Some(w) = self.window.clone() else { return };
            if self.pip.is_none() || w.is_minimized() == Some(true) {
                return;
            }
            let (Ok(p), sz) = (w.outer_position(), w.outer_size()) else { return };
            let r = (PIP_SHADOW_PX * self.bar.scale).round() as i32;
            let (ww, wh) = (sz.width as i32, sz.height as i32);
            let (sw, sh) = (ww + 2 * r, wh + 2 * r);
            if sw <= 0 || sh <= 0 {
                return;
            }
            let mut px = vec![0u8; (sw * sh * 4) as usize];
            for y in 0..sh {
                let dy = if y < r { r - y } else if y >= r + wh { y - (r + wh) + 1 } else { 0 };
                for x in 0..sw {
                    let dx = if x < r { r - x } else if x >= r + ww { x - (r + ww) + 1 } else { 0 };
                    let d = ((dx * dx + dy * dy) as f32).sqrt() / r as f32;
                    let k = (1.0 - d).max(0.0);
                    let a = (PIP_SHADOW_ALPHA * k * k * 255.0).round() as u8;
                    px[((y * sw + x) * 4 + 3) as usize] = a;
                }
            }
            let main = self.hwnd;
            let sh_win = self.shadow.get_or_insert_with(Overlay::new_shadow);
            sh_win.present(&px, sw, sh, p.x - r, p.y - r, 255);
            sh_win.set_visible(true);
            sh_win.below(main);
        }
    }

    /// Remember where the picture-in-picture window is, for the next time.
    fn save_pip_rect(&mut self) {
        let Some(w) = &self.window else { return };
        if w.is_minimized() == Some(true) {
            return;
        }
        let (Ok(p), s) = (w.outer_position(), w.outer_size()) else { return };
        // a size read mid-change (65535 high once) is not kept
        let fits = w.current_monitor().map(|m| s.width <= m.size().width && s.height <= m.size().height).unwrap_or(true);
        if s.width >= 160 && s.height >= 90 && fits {
            self.cfg.pip_rect = Some((p.x, p.y, s.width, s.height));
            self.cfg.save();
        }
    }

    /// Which resize edge the cursor is on in picture-in-picture (8 px from an edge).
    fn pip_edge(&self) -> Option<ResizeDirection> {
        let (x, y) = self.cursor_at;
        let (w, h) = (self.size.0 as f64, self.size.1 as f64);
        let e = 8.0 * self.bar.scale as f64;
        let (l, r, t, b) = (x < e, x > w - e, y < e, y > h - e);
        Some(match (l, r, t, b) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::West,
            (_, true, ..) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (.., true) => ResizeDirection::South,
            _ => return None,
        })
    }

    /// Keep the window above others, or not, as the setting says.
    fn apply_on_top(&self) {
        if self.pip.is_some() {
            return;
        }
        if let Some(w) = &self.window {
            w.set_window_level(if self.cfg.always_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
        }
        log(&format!("always on top: {}", self.cfg.always_on_top));
    }

    fn toggle_fullscreen(&self) {
        log("fullscreen toggled");
        if let Some(w) = &self.window {
            w.set_fullscreen(if w.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) });
        }
    }

    /// The cursor left the window (not just onto the bar): hide the bar now.
    fn left_window(&mut self) {
        if self.open.is_some() || self.drawer || self.drag.is_some() || !self.cursor_outside() {
            return;
        }
        self.hovering_bar = false;
        self.set_show(false);
    }

    #[cfg(windows)]
    fn cursor_outside(&self) -> bool {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
        // test hook: 1 the cursor is outside, 0 it is inside (on the bar)
        if let Some(v) = std::env::var_os("ARKVID_TEST_OUTSIDE") {
            return v == "1";
        }
        let mut p = POINT { x: 0, y: 0 };
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            if GetCursorPos(&mut p) == 0 || GetWindowRect(self.hwnd as _, &mut r) == 0 {
                return false;
            }
        }
        p.x < r.left || p.x >= r.right || p.y < r.top || p.y >= r.bottom
    }

    #[cfg(target_os = "macos")]
    fn cursor_outside(&self) -> bool {
        if let Some(v) = std::env::var_os("ARKVID_TEST_OUTSIDE") {
            return v == "1";
        }
        mac::cursor_outside(self.hwnd)
    }

    fn poke(&mut self) {
        self.last_move = Instant::now();
        self.set_show(true);
    }

    // ------------------------------------------------------------ per video

    fn save_side(&mut self) {
        let Some(v) = self.video.clone() else { return };
        if self.side_saved.as_ref() == Some(&self.side) {
            return;
        }
        self.side_path = sidecar::save(&v, &self.side_path, &self.side);
        self.side_saved = Some(self.side.clone());
        log(&format!("sidecar saved: {}", self.side_path.display()));
    }

    /// After a crash: the playlist, the file, and the window as they were.
    fn restore_session(&mut self, s: backup::State) {
        if let Some(w) = &self.window {
            if s.fs {
                w.set_fullscreen(Some(Fullscreen::Borderless(None)));
            } else if s.max {
                w.set_maximized(true);
            } else if s.w > 0 && s.h > 0 {
                w.set_outer_position(winit::dpi::PhysicalPosition::new(s.x, s.y));
                let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(s.w, s.h));
            }
        }
        let list = if s.list.is_empty() { vec![s.current.clone()] } else { s.list.clone() };
        self.pl.add(&list);
        for p in &list {
            if let Some(tx) = &self.dur_tx {
                let _ = tx.send(p.clone());
            }
        }
        let i = self.pl.items.iter().position(|e| e.path == s.current).unwrap_or(0);
        let e = self.pl.play_index(i);
        self.play_entry(e);
        self.ddirty = true;
    }

    /// Normal exit: save, and tell the backup to stand down.
    fn quit(&mut self, el: &ActiveEventLoop) {
        // taken, so no later tick replaces the backup that just stood down (one did
        // on the Mac: a new backup saw the window end without "bye")
        if let Some(mut g) = self.guard.take() {
            g.bye();
        }
        self.side.position = self.view.pos;
        self.save_side();
        self.cfg.volume = self.view.volume;
        #[cfg(target_os = "macos")]
        {
            self.cfg.fullscreen = self.is_fullscreen();
        }
        self.cfg.save();
        ipc::unregister();
        #[cfg(windows)]
        shellopen::stop();
        // let go of the loaded file (the Mac lock clears its flag on drop)
        self.held = None;
        // and keep the next tick from taking it again
        self.video = None;
        el.exit();
    }

    /// The state the backup needs to reopen this window after a crash.
    fn backup_state(&self) -> backup::State {
        let w = self.window.as_ref();
        let pos = w.and_then(|w| w.outer_position().ok()).unwrap_or_default();
        let size = w.map(|w| w.inner_size()).unwrap_or_default();
        backup::State {
            list: self.pl.items.iter().map(|e| e.path.clone()).collect(),
            // the file as it is named now (mpv keeps the name it opened, before a rename)
            current: self.video.as_ref().map(|v| v.to_string_lossy().into_owned()).unwrap_or_else(|| self.mpv().get("path").unwrap_or_default()),
            pos: self.getf("time-pos").unwrap_or(0.0),
            paused: self.view.paused,
            x: pos.x,
            y: pos.y,
            w: size.width,
            h: size.height,
            // macOS: winit's is_maximized briefly adds a title bar; read NSWindow isZoomed
            #[cfg(target_os = "macos")]
            max: mac::is_zoomed(self.hwnd),
            #[cfg(not(target_os = "macos"))]
            max: w.map(|w| w.is_maximized()).unwrap_or(false),
            fs: self.is_fullscreen(),
        }
    }

    /// Times the seek bar snaps to: A, B and every marker.
    fn snap_marks(&self) -> Vec<f64> {
        let mut v: Vec<f64> = self.side.markers.iter().map(|m| m.t).collect();
        v.extend(self.ab.0);
        v.extend(self.ab.1);
        v
    }

    /// Set the In (A) or Out (B) point at the play head. B before A swaps them. Both
    /// set: the loop goes to A-B. A play head outside A to B jumps to A.
    fn set_point(&mut self, a: bool) {
        if self.video.is_none() {
            return;
        }
        let t = self.getf("time-pos").unwrap_or(self.view.pos);
        // On the point already: the same key takes it away
        let fps = self.getf("container-fps").filter(|f| *f > 0.0).unwrap_or(30.0);
        let cur = if a { self.ab.0 } else { self.ab.1 };
        if cur.is_some_and(|p| (p - t).abs() < 0.5 / fps) {
            if a { self.ab.0 = None } else { self.ab.1 = None }
            if self.open == Some(Open::Act(Act::Cut)) {
                self.open_panel(None);
            }
            self.apply_loop();
            log(&format!("points {:?}, loop {:?}", self.ab, self.loop_mode));
            self.osd(format!("{} point removed", if a { "In" } else { "Out" }), false);
            return;
        }
        if a { self.ab.0 = Some(t) } else { self.ab.1 = Some(t) }
        if let (Some(x), Some(y)) = self.ab {
            if y < x {
                self.ab = (Some(y), Some(x));
            }
        }
        if let (Some(x), Some(y)) = self.ab {
            self.loop_mode = LoopMode::Ab;
            if t < x || t > y {
                self.cmd(&["seek", &format!("{x}"), "absolute+exact"]);
            }
        }
        self.apply_loop();
        log(&format!("points {:?}, loop {:?}", self.ab, self.loop_mode));
        self.osd(format!("{} point {}", if a { "In" } else { "Out" }, gfx::fmt_time(t)), false);
    }

    /// Tell mpv the loop: none, the whole file, or A to B.
    fn apply_loop(&mut self) {
        let ab = matches!((self.loop_mode, self.ab), (LoopMode::Ab, (Some(_), Some(_))));
        if !ab && self.loop_mode == LoopMode::Ab {
            self.loop_mode = LoopMode::Off;
        }
        self.set("loop-file", if self.loop_mode == LoopMode::All { "inf" } else { "no" });
        let (a, b) = if ab { (format!("{}", self.ab.0.unwrap_or(0.0)), format!("{}", self.ab.1.unwrap_or(0.0))) } else { ("no".into(), "no".into()) };
        self.set("ab-loop-a", &a);
        self.set("ab-loop-b", &b);
        self.place_bar(true);
    }

    fn on_file_loaded(&mut self) {
        // In and Out points belong to the file they were set on
        if self.ab != (None, None) {
            self.ab = (None, None);
            if self.loop_mode == LoopMode::Ab {
                self.loop_mode = LoopMode::Off;
            }
            self.apply_loop();
        }
        self.forward();
        self.set("sub-delay", "0");
        self.no_reverse = None;
        let path = self.mpv().get("path").unwrap_or_default();
        // mpv went on to the file we queued as next (entry 1 of its two-entry
        // list): move the model with it. Paths are not compared: mpv may
        // report them with other slashes.
        let pos = self.getf("playlist-pos").unwrap_or(0.0) as i64;
        if self.expected_next.is_some() && pos >= 1 {
            self.pl.advance();
        }
        self.expected_next = None;
        self.sync_next();
        self.ddirty = true;

        self.save_side();
        let p = PathBuf::from(&path);
        let local = p.exists();
        self.video = if local { Some(p.clone()) } else { None };
        if local {
            let (s, sp) = sidecar::load(&p);
            self.side = s;
            self.side_path = sp;
            self.side_saved = None;
            // first open creates the file (SPEC: created the first time the video opens)
            self.save_side();
        } else {
            self.side = Sidecar::default();
        }
        // the filter takes its preset's values as they are now
        if let Some(i) = filters::index_of(&self.cfg.filter_presets, &self.side.filter) {
            let on = self.side.filter.on;
            self.side.filter = filters::all(&self.cfg.filter_presets).swap_remove(i).to_filter(on);
        }
        self.apply_all();
        let dur = self.getf("duration").unwrap_or(0.0);
        let resume = self.side.position;
        // the restored file may not have loaded, and this is another one the user opened:
        // the old position and pause are not for it
        let path = self.mpv().get("path").unwrap_or_default();
        let restore = self.restore.take().filter(|s| s.current == path);
        if let Some(s) = restore {
            // after a crash: the exact position, whatever the Resume setting
            self.cmd(&["seek", &format!("{:.3}", s.pos), "absolute+exact"]);
            self.set("pause", if s.paused { "yes" } else { "no" });
            self.toast(format!("Recovered at {}", gfx::fmt_time(s.pos)));
            log(&format!("recovered at {:.3}", s.pos));
        } else if self.cfg.resume_playback && resume > 5.0 && (dur <= 0.0 || resume < dur - 5.0) {
            self.cmd(&["seek", &format!("{resume:.3}"), "absolute+exact"]);
            self.toast(format!("Resumed at {}", gfx::fmt_time(resume)));
        }
        let title = self.mpv().get("media-title").unwrap_or_default();
        if let Some(w) = &self.window {
            w.set_title(&format!("{title} - {}", *APP_TITLE));
        }
        log(&format!(
            "loaded: {title} | vo={} hwdec={}",
            self.mpv().get("current-vo").unwrap_or_default(),
            self.mpv().get("hwdec-current").unwrap_or_default()
        ));
        if let Some(i) = self.pl.now_index() {
            if self.pl.items[i].dur.is_none() && dur > 0.0 {
                self.pl.items[i].dur = Some(dur);
            }
        }
        self.subs.results.clear();
        self.subs.status.clear();
        self.subs.query.clear();
        self.sound_tries = 0;
        self.video_tries = 0;
        self.sound_end = None;
        if !self.series_apply() {
            self.auto_subs();
        }
        self.raise_all();
    }

    fn raise_all(&self) {
        for o in &self.ov {
            if o.visible() {
                o.raise();
            }
        }
    }

    /// mpv's playlist holds the current file and the next one only.
    fn sync_next(&mut self) {
        let count = self.getf("playlist-count").unwrap_or(0.0) as i64;
        if count > 1 {
            self.cmd(&["playlist-clear"]); // keeps the current file
        }
        if let Some(n) = self.pl.next() {
            if self.pl.now.is_some() {
                self.cmd(&["loadfile", &n.path, "append", "-1", &read_ahead(&n.path)]);
                self.expected_next = Some(n.path);
            }
        }
    }

    fn play_entry(&mut self, e: Option<Entry>) {
        if let Some(e) = e {
            self.save_side();
            self.expected_next = None;
            // a new file plays forward, whatever the last one was stepping
            self.forward();
            self.cmd(&["loadfile", &e.path, "replace", "-1", &read_ahead(&e.path)]);
            self.set("pause", "no");
            self.ddirty = true;
        }
    }

    /// One file open: step to the next (+1) or previous (-1) episode, or file in
    /// the folder's Explorer order. The playlist keeps that one file.
    fn folder_step(&mut self, dir: i32) {
        let Some(cur) = self.pl.now_entry().or_else(|| self.pl.items.first().cloned()) else { return };
        let (kind, list) = folder::order(Path::new(&cur.path));
        // the same folder: match on the name (the opened path may use / where the list has \)
        let want = Path::new(&cur.path).file_name().map(|n| n.to_string_lossy().to_lowercase());
        let same = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_lowercase()) == want;
        let Some(i) = list.iter().position(same) else { return };
        let j = i as i64 + dir as i64;
        if j < 0 || j >= list.len() as i64 {
            let what = if kind == folder::Kind::Episodes { "episode" } else { "video in this folder" };
            self.osd(format!("{} {what}", if dir > 0 { "Last" } else { "First" }), false);
            return;
        }
        let p = list[j as usize].to_string_lossy().into_owned();
        log(&format!("folder step {kind:?} {} of {}: {p}", j + 1, list.len()));
        self.pl.items = vec![Entry::new(&p)];
        let e = self.pl.play_index(0);
        self.play_entry(e);
    }

    /// Files from Explorer or Finder for this window, in single-window mode: they play in
    /// place of the current file and the whole playlist. Explorer starts one process for each
    /// file of a selection where it does not hand them over itself (shellopen.rs), so files of
    /// launches made within 500 ms of each other join (`at`, ipc::born). At a second, by arrival,
    /// the second of two quick double-clicks joined and did not play (the user, 2026-12-30).
    /// With no files (the app started again), the window only comes to the front.
    fn open_here(&mut self, files: Vec<String>, at: u64) {
        let soon = self.opened_at.is_some_and(|t| at.abs_diff(t) < 500);
        if self.mpv.is_none() {
            // before the window: it opens with them, in place of the first ones unless they
            // are one selection
            if !files.is_empty() {
                if !soon {
                    self.files.clear();
                }
                self.files.extend(files);
                self.opened_at = Some(at);
            }
            return;
        }
        if let Some(w) = &self.window {
            if w.is_minimized() == Some(true) {
                w.set_minimized(false);
            }
            #[cfg(target_os = "macos")]
            mac::unhide();
            if std::env::var_os("ARKVID_TEST_NOACTIVATE").is_none() {
                w.focus_window();
            }
        }
        if files.is_empty() {
            log("opened again: this window comes forward");
            return;
        }
        let joins = soon && !self.pl.items.is_empty();
        self.opened_at = Some(at);
        log(&format!("open here ({}): {files:?}", if joins { "joins the last" } else { "replaces" }));
        if joins {
            self.add_list(files);
            self.sync_next();
        } else {
            // an open Rename or Delete question was about the old file
            self.open_panel(None);
            self.pl.items.clear();
            self.pl.queue.clear();
            self.pl.sel.clear();
            self.pl.anchor = None;
            self.pl.cursor = None;
            self.pl.now = None;
            self.add_files(files, true);
        }
    }

    fn add_files(&mut self, paths: Vec<String>, play: bool) {
        let first = self.pl.items.len();
        if !self.add_list(paths) {
            return;
        }
        let idle = self.mpv().get("idle-active").as_deref() == Some("yes");
        if play || idle {
            let e = self.pl.play_index(first);
            self.play_entry(e);
        } else {
            // the next file may have changed
            self.sync_next();
        }
    }

    /// Put files, and the media in folders, at the playlist's end; false with none.
    fn add_list(&mut self, paths: Vec<String>) -> bool {
        let mut list = Vec::new();
        for p in paths {
            let pb = PathBuf::from(&p);
            if pb.is_dir() {
                let mut v: Vec<PathBuf> = std::fs::read_dir(&pb)
                    .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| playlist::is_media(p)).collect())
                    .unwrap_or_default();
                v.sort();
                list.extend(v.into_iter().map(|p| p.to_string_lossy().into_owned()));
            } else {
                list.push(p);
            }
        }
        if list.is_empty() {
            return false;
        }
        self.pl.add(&list);
        for p in &list {
            if let Some(tx) = &self.dur_tx {
                let _ = tx.send(p.clone());
            }
        }
        self.ddirty = true;
        true
    }

    // ---------------------------------------------------- apply per-video

    fn apply_all(&mut self) {
        self.apply_smooth();
        self.apply_zoom();
        let crop = self.side.crop.clone();
        self.set("video-crop", crop_value(&crop));
        self.apply_hdr();
        self.apply_shaders();
    }

    /// The PC's graphics cards for the EZS Smooth Motion menu, fastest first: name, chosen.
    #[cfg(windows)]
    fn card_rows(&self) -> Vec<(String, bool)> {
        let chosen = self.smooth_cards();
        ezs_core::gpu::cards().into_iter().map(|c| {
            let on = chosen.contains(&c.name);
            (c.name, on)
        }).collect()
    }

    /// The cards EZS Smooth Motion uses: the user's choice of those the PC has, else the
    /// discrete card (the fastest with 1.5 GB of its own memory or more), else the fastest.
    #[cfg(windows)]
    fn smooth_cards(&self) -> Vec<String> {
        let all = ezs_core::gpu::cards();
        let mine: Vec<String> = self.cfg.smooth_cards.iter().filter(|n| all.iter().any(|c| &c.name == *n)).cloned().collect();
        if !mine.is_empty() {
            return mine.into_iter().take(if self.cfg.smooth_multi { 2 } else { 1 }).collect();
        }
        all.iter().find(|c| c.memory_mb >= 1536).or(all.first()).map(|c| vec![c.name.clone()]).unwrap_or_default()
    }

    /// A card row clicked: it adds or removes its card. One card stays chosen at least; two
    /// may be; a third takes the place of the one chosen first. Running smoothing starts
    /// again on the new cards.
    #[cfg(windows)]
    fn pick_card(&mut self, i: u8) {
        let names: Vec<String> = self.card_rows().into_iter().map(|c| c.0).collect();
        self.cfg.smooth_cards = self.smooth_cards();
        let list = &mut self.cfg.smooth_cards;
        if let Some(name) = names.get(i as usize) {
            if let Some(p) = list.iter().position(|n| n == name) {
                if list.len() > 1 {
                    list.remove(p);
                }
            } else {
                list.push(name.clone());
                if list.len() > if self.cfg.smooth_multi { 2 } else { 1 } {
                    list.remove(0);
                }
            }
        }
        self.cfg.save();
        log(&format!("smooth cards: {:?}", self.cfg.smooth_cards));
        self.restart_smooth();
    }

    /// Multi-GPU on or off. Off keeps the card chosen first.
    #[cfg(windows)]
    fn toggle_multi(&mut self) {
        self.cfg.smooth_multi = !self.cfg.smooth_multi;
        self.cfg.smooth_cards = self.smooth_cards();
        self.cfg.save();
        log(&format!("smooth multi {} cards {:?}", self.cfg.smooth_multi, self.cfg.smooth_cards));
        self.restart_smooth();
    }

    /// Running smoothing starts again, on the cards chosen now.
    #[cfg(windows)]
    fn restart_smooth(&mut self) {
        if let Some(sm) = self.smooth.take() {
            self.set("vo", "gpu-next");
            sm.stop();
            self.apply_smooth();
        }
    }

    /// Smooth motion on or off as this file's setting says.
    fn apply_smooth(&mut self) {
        #[cfg(windows)]
        {
            // a hang that could not be ended: no second start in this window
            let want = self.smooth_mode() > 0 && self.video.is_some() && self.smooth_broken == 0;
            if want && self.smooth.is_none() {
                let (w, h) = self.size;
                match smooth_win::Smooth::start(self.mpv.clone().unwrap(), self.hwnd, w, h, self.smooth_cards()) {
                    Ok(sm) => {
                        self.smooth = Some(sm);
                        self.set("vo", "libmpv");
                        log("smooth motion on");
                    }
                    Err(e) => {
                        log(&format!("smooth motion failed: {e}"));
                        self.side.smooth = false;
                        self.osd(format!("EZS Smooth Motion failed: {e}"), false);
                    }
                }
            } else if !want {
                if let Some(sm) = self.smooth.take() {
                    // mpv takes its own window output back before the render context goes
                    self.set("vo", "gpu-next");
                    sm.stop();
                    self.set("audio-delay", "0");
                    self.smooth_delay = 0.0;
                    log("smooth motion off");
                }
            }
        }
        // the Mac: mpv always draws through the render API (vo=libmpv), so no vo switch;
        // an engine change while running stops and starts again
        #[cfg(target_os = "macos")]
        {
            let want = self.smooth_mode() > 0 && self.video.is_some() && self.smooth_broken == 0;
            let engine = self.smooth_engine();
            if want && self.smooth_on_engine.is_some_and(|e| e != engine) {
                if let Some(sm) = self.smooth.take() {
                    sm.stop();
                    log("smooth motion: engine change, restarting");
                }
            }
            if want && self.smooth.is_none() {
                let (w, h) = self.size;
                let e = if engine == 1 { smooth_mac::Engine::Apple } else { smooth_mac::Engine::Ezs };
                let dim = |p: &str| self.mpv().get(p).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
                smooth_mac::start_video(dim("video-params/dw"), dim("video-params/dh"));
                match smooth_mac::Smooth::start(e, self.hwnd, w, h) {
                    Ok(sm) => {
                        self.smooth = Some(sm);
                        self.smooth_on_engine = Some(engine);
                        self.smooth_hz_at = None;
                        log(&format!("smooth motion on ({})", if engine == 1 { "apple" } else { "ezs" }));
                    }
                    Err(e) => {
                        log(&format!("smooth motion failed: {e}"));
                        self.side.smooth = false;
                        self.smooth_on_engine = None;
                        if self.smooth_delay != 0.0 {
                            self.set("audio-delay", "0");
                            self.smooth_delay = 0.0;
                        }
                        self.osd(format!("EZS Smooth Motion failed: {e}"), false);
                    }
                }
            } else if !want {
                if let Some(sm) = self.smooth.take() {
                    sm.stop();
                    self.set("audio-delay", "0");
                    self.smooth_delay = 0.0;
                    self.smooth_on_engine = None;
                    log("smooth motion off");
                }
            }
        }
    }

    /// The Mac's smooth motion engine: 0 EZS-Core (the default), 1 Apple's frame
    /// interpolation. Apple's falls back to EZS-Core where the system lacks it.
    #[cfg(target_os = "macos")]
    fn smooth_engine(&self) -> u8 {
        (self.cfg.smooth_engine == "apple" && apple_ok()) as u8
    }

    /// Set the Mac's engine (the EZS Smooth Motion menu, pipe arkvid-smooth-engine).
    #[cfg(target_os = "macos")]
    fn pick_engine(&mut self, engine: u8) {
        if engine == 1 && !apple_ok() {
            log("smooth engine apple: not on this system");
            return;
        }
        let name = if engine == 1 { "apple" } else { "ezs" };
        if self.cfg.smooth_engine != name {
            self.cfg.smooth_engine = name.to_string();
            self.cfg.save();
        }
        log(&format!("smooth engine {name}"));
        // another engine, picked by hand, gets its own tries
        if self.smooth_broken == 1 {
            self.smooth_broken = 0;
        }
        self.smooth_fails.clear();
        self.apply_smooth();
        self.pdirty = true;
    }

    /// Each tick while smoothing: the output follows the window, and the sound waits as
    /// long as the picture does. Once a second, the lowest refresh rate of the monitors the
    /// window touches (it moves, or spans two).
    fn smooth_tick(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        self.smooth_watch();
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(sm) = &self.smooth {
            if self.smooth_hz_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                self.smooth_hz_at = Some(Instant::now());
                sm.set_max_hz(smooth_sys::lowest_refresh(self.hwnd));
                // the engine needs no more pixels than the video has
                #[cfg(target_os = "macos")]
                if let (Some(w), Some(h)) = (self.mpv().get("video-params/dw").and_then(|v| v.parse::<u32>().ok()), self.mpv().get("video-params/dh").and_then(|v| v.parse::<u32>().ok())) {
                    sm.set_video(w, h);
                }
                // the video's own rate at the playback speed: the 2x rate must fit by it too
                #[cfg(target_os = "macos")]
                {
                    let num = |p: &str| self.mpv().get(p).and_then(|v| v.parse::<f64>().ok());
                    sm.set_fps(num("container-fps").unwrap_or(0.0) * num("speed").unwrap_or(1.0));
                }
            }
            let d = sm.latency().as_secs_f64();
            if (d - self.smooth_delay).abs() > 0.004 {
                self.smooth_delay = d;
                self.set("audio-delay", &format!("{d:.3}"));
            }
        }
    }

    /// Smoothing that fails or hangs while the video plays. The picture stood still
    /// and the sound played on, with nothing to notice it. It restarts; after three
    /// restarts in five minutes, or a hang that cannot be ended, the video goes on without
    /// smoothing and the OSD says so. Each one is a line in freeze.log.
    #[cfg(any(windows, target_os = "macos"))]
    fn smooth_watch(&mut self) {
        let Some(sm) = &self.smooth else {
            self.smooth_seen = None;
            return;
        };
        #[cfg(windows)]
        let mut why = sm.failure();
        // macOS hands out no drawable to a window nobody can see: no picture is no fault there
        #[cfg(target_os = "macos")]
        let seen = mac::visible(self.hwnd);
        #[cfg(target_os = "macos")]
        let mut why = sm.failure(seen && self.mpv().get("core-idle").as_deref() == Some("no"));
        #[cfg(target_os = "macos")]
        if !seen {
            self.smooth_seen = None;
            if why.is_none() {
                return;
            }
        }
        if why.is_none() {
            // frames announced and none shown for 1.5 s
            let (rings, shown) = sm.progress();
            match self.smooth_seen {
                Some((r, p, at)) if p == shown && rings > r + 3 && !self.view.paused => {
                    if at.elapsed() > Duration::from_millis(1500) {
                        why = Some(format!("no picture for 1.5 s, {} frames waiting", rings - r));
                    }
                }
                // nothing waits yet: the 1.5 s count from the frames that wait, not from the
                // last picture (an engine build, a stall of the network)
                Some((r, p, _)) if p == shown && !self.view.paused => self.smooth_seen = Some((r, p, Instant::now())),
                _ => self.smooth_seen = Some((rings, shown, Instant::now())),
            }
        }
        let Some(why) = why else { return };
        self.smooth_seen = None;
        self.smooth_fails.retain(|t| t.elapsed() < Duration::from_secs(300));
        self.smooth_fails.push(Instant::now());
        let n = self.smooth_fails.len();
        let Some(sm) = self.smooth.take() else { return };
        // the Mac's GL layer draws again by itself (vo=libmpv stays)
        #[cfg(windows)]
        self.set("vo", "gpu-next");
        let ended = sm.stop();
        #[cfg(target_os = "macos")]
        {
            self.smooth_on_engine = None;
        }
        self.set("audio-delay", "0");
        self.smooth_delay = 0.0;
        let again = ended && n <= 3;
        let line = format!("smooth motion failed ({n} in 5 min): {why}; {}", if again { "restarting" } else { "off" });
        log(&line);
        errors::note(&line);
        if again {
            self.apply_smooth();
        } else {
            self.smooth_broken = if ended { 1 } else { 2 };
            self.osd("EZS Smooth Motion stopped working: playing without it", false);
        }
        self.pdirty = true;
    }

    /// Twice a second while a video plays: a picture or sound that stopped on its own comes
    /// back. A video track that mpv turned off (an output that failed to start) is turned on
    /// again. Sound that stands still, or has no position, while the clock runs for 2 s gets
    /// its output reopened, then a seek to the same spot. At most twice each until it is
    /// back: a sound track shorter than the video has ended for good.
    fn stream_watch(&mut self) {
        if self.sound_at.2.elapsed() < Duration::from_millis(500) {
            return;
        }
        let Some(m) = self.mpv.clone() else { return };
        let get = |p: &str| m.get(p);
        let num = |p: &str| get(p).and_then(|v| v.parse::<f64>().ok());
        let clock = num("time-pos").unwrap_or(0.0);
        let sound = num("audio-pts").unwrap_or(-1.0);
        let has_sound = get("aid").is_some_and(|v| v != "no" && v != "auto") && get("current-ao").is_some_and(|v| !v.is_empty());
        let no_video = self.video.is_some() && get("vid").as_deref() == Some("no");
        let (s0, c0, _) = self.sound_at;
        self.sound_at = (sound, clock, Instant::now());
        let mut lines = Vec::new();
        if no_video && self.video_tries < 2 {
            let n = num("track-list/count").unwrap_or(0.0) as i64;
            let id = (0..n)
                .find(|i| get(&format!("track-list/{i}/type")).as_deref() == Some("video") && get(&format!("track-list/{i}/image")).as_deref() != Some("yes"))
                .and_then(|i| get(&format!("track-list/{i}/id")));
            // a file without a video track stays as it is
            self.video_tries += 1;
            if let Some(id) = id {
                lines.push(format!("video track off at {clock:.2} s: turned on again (try {})", self.video_tries));
                self.set("vid", &id);
            }
        }
        // playing on: the clock moved as it does in half a second, not by a seek
        let plays = has_sound && !self.view.paused && self.drag.is_none() && (0.1..3.0).contains(&(clock - c0)) && !self.reverse;
        // past a point where the track proved to have ended: silence is right
        let ended = self.sound_end.is_some_and(|e| clock > e - 1.0) && sound < 0.0;
        if !plays || ended {
            self.sound_still = 0;
        } else if sound >= 0.0 && (sound - s0).abs() > 0.02 {
            self.sound_still = 0;
            self.sound_tries = 0;
            if self.sound_end.is_some_and(|e| clock < e + 4.0 && clock > e) {
                // the seek brought it back: it had not ended
                self.sound_end = None;
            }
        } else {
            self.sound_still += 1;
            if self.sound_still >= 4 && self.sound_tries < 2 {
                self.sound_still = 0;
                self.sound_tries += 1;
                // A position that stands still: first a new output. No position: mpv holds
                // the track for ended, and only a seek (here: to the same spot) starts it
                // again. That is one try: a track that did end stays silent.
                let first = self.sound_tries == 1 && sound >= 0.0;
                if sound < 0.0 {
                    self.sound_tries = 2;
                    self.sound_end = Some(clock - 2.0);
                }
                lines.push(format!("sound stood still at {clock:.2} s while the video played: {}", if first { "output reopened" } else { "sound started again by a seek" }));
                if first {
                    self.cmd(&["ao-reload"]);
                } else {
                    self.cmd(&["seek", "0", "relative+exact"]);
                }
            }
        }
        for l in lines {
            log(&l);
            errors::note(&l);
        }
    }

    /// The folder a file's "only for this folder" setting is kept under: its own folder,
    /// never a parent (subfolders are separate, the user's call).
    fn video_folder(&self) -> Option<String> {
        self.video.as_ref().and_then(|v| v.parent()).map(|d| d.to_string_lossy().to_lowercase())
    }

    /// EZS Smooth Motion for this file: 0 off, 1 on for it, 2 on for its whole folder.
    fn smooth_mode(&self) -> u8 {
        if self.video_folder().is_some_and(|f| self.cfg.smooth_folders.contains(&f)) {
            2
        } else {
            self.side.smooth as u8
        }
    }

    /// A choice from the EZS Smooth Motion menu. Turning it on with a built-in graphics
    /// card asks first (the user's call): it may be too slow for steady frames.
    fn pick_smooth(&mut self, mode: u8) {
        if self.video.is_none() || mode > 2 {
            return;
        }
        if mode > 0 && self.smooth_mode() == 0 {
            #[cfg(any(windows, target_os = "macos"))]
            {
                let (name, integrated) = smooth_sys::adapter();
                let integrated = integrated || std::env::var_os("ARKVID_TEST_IGPU").is_some();
                if integrated {
                    log(&format!("smooth motion: built-in graphics ({name}): asking"));
                    let proxy = self.proxy.clone();
                    let test = std::env::var("ARKVID_TEST_SMOOTH_ANSWER").ok();
                    std::thread::spawn(move || {
                        let yes = match test.as_deref() {
                            Some(a) => a == "yes",
                            None => smooth_sys::ask_integrated(&name),
                        };
                        let _ = proxy.send_event(UserEv::SmoothAnswer(if yes { mode } else { 0 }));
                    });
                    return;
                }
            }
        }
        self.set_smooth(mode);
    }

    fn set_smooth(&mut self, mode: u8) {
        let folder = self.video_folder();
        if let Some(f) = &folder {
            let had = self.cfg.smooth_folders.contains(f);
            if mode == 2 && !had {
                self.cfg.smooth_folders.push(f.clone());
                self.cfg.save();
            } else if mode != 2 && had {
                self.cfg.smooth_folders.retain(|x| x != f);
                self.cfg.save();
            }
        }
        // the folder's setting lives in the settings file; the file's own is for "Enabled"
        self.side.smooth = mode == 1;
        if mode > 0 {
            // turned on again by hand after it gave up
            if self.smooth_broken == 2 {
                self.osd("EZS Smooth Motion needs a restart of ArkVid", false);
            } else {
                self.smooth_broken = 0;
                self.smooth_fails.clear();
            }
        }
        self.apply_smooth();
        self.save_side();
        let on = mode > 0;
        if self.smooth_running() == on {
            self.osd(["EZS Smooth Motion: off", "EZS Smooth Motion: on", "EZS Smooth Motion: on for this folder"][mode as usize], false);
        }
        log(&format!("smooth mode {mode}"));
        self.pdirty = true;
    }

    fn smooth_running(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        return self.smooth.is_some();
        #[cfg(not(any(windows, target_os = "macos")))]
        false
    }

    fn apply_hdr(&self) {
        let (tm, peak) = if self.side.hdr { ("auto", "yes") } else { ("clip", "no") };
        self.set("tone-mapping", tm);
        self.set("hdr-compute-peak", peak);
    }

    fn apply_zoom(&self) {
        let z = self.side.zoom.as_str();
        let (panscan, keep, unscaled, zoom) = match z {
            "fill" => ("1", "yes", "no", "0"),
            "stretch" => ("0", "no", "no", "0"),
            "50" => ("0", "yes", "yes", "-1"),
            "100" => ("0", "yes", "yes", "0"),
            "200" => ("0", "yes", "yes", "1"),
            _ => ("0", "yes", "no", "0"),
        };
        self.set("panscan", panscan);
        self.set("keepaspect", keep);
        self.set("video-unscaled", unscaled);
        self.set("video-zoom", zoom);
    }

    /// Colour correction and filters share mpv's shader list and options.
    /// Set an mpv property only when it differs from what apply_shaders set last: each
    /// set waits on the video thread, and a slider step set about 20 (133 ms in all).
    fn set_once(&mut self, k: &str, v: &str) {
        if self.applied.get(k).map(String::as_str) != Some(v) {
            self.render_set(k, v);
            self.applied.insert(k.to_string(), v.to_string());
        }
    }

    /// Renderer options (shader values, scaler, colour, the shader list) go to mpv on a
    /// thread of their own: each set waits for the next drawn frame, 54 to 72 ms paused
    /// (measured), and a slider drag on the main thread stuttered. The thread keeps only
    /// the newest value of each, in first-asked order.
    fn render_set(&mut self, k: &str, v: &str) {
        let q = self.render_q.get_or_insert_with(|| {
            let q: RenderQ = Arc::new((std::sync::Mutex::new(Vec::new()), std::sync::Condvar::new()));
            let (q2, mpv) = (q.clone(), self.mpv.clone().unwrap());
            std::thread::spawn(move || loop {
                let jobs = {
                    let mut g = q2.0.lock().unwrap();
                    while g.is_empty() {
                        g = q2.1.wait(g).unwrap();
                    }
                    std::mem::take(&mut *g)
                };
                for (k, v) in jobs {
                    let r = if k == "glsl-shaders" {
                        let _ = mpv.command(&["change-list", "glsl-shaders", "clr", ""]);
                        v.split('\n').filter(|s: &&str| !s.is_empty()).try_for_each(|s| mpv.command(&["change-list", "glsl-shaders", "append", s]))
                    } else {
                        mpv.set(&k, &v)
                    };
                    if let Err(e) = r {
                        log(&e);
                    }
                }
            });
            q
        });
        let mut g = q.0.lock().unwrap();
        match g.iter_mut().find(|(a, _)| a == k) {
            Some(e) => e.1 = v.to_string(),
            None => g.push((k.to_string(), v.to_string())),
        }
        q.1.notify_one();
    }

    fn apply_shaders(&mut self) {
        let t0 = Instant::now();
        let c = self.side.color.clone();
        let on = c.on;
        let v = |x: i32| if on { x.to_string() } else { "0".into() };
        self.set_once("brightness", &v(c.brightness));
        self.set_once("contrast", &v(c.contrast));
        self.set_once("saturation", &v(c.saturation));
        self.set_once("gamma", &v(c.gamma));
        // mpv's `lut` reads .cube only (a .3dl gave "Missing LUT size", picture unchanged):
        // a .3dl, and every LUT on the Mac, goes in as a shader below
        let as_shader = cfg!(target_os = "macos") || c.lut.to_lowercase().ends_with(".3dl");
        let lut = if on && !as_shader { c.lut.clone() } else { String::new() };
        self.set_once("lut", &lut);
        let dir = self.shader_dir.to_string_lossy().replace('\\', "/");
        // a held compare button shows its filter; the file keeps its own
        let (props, mut shaders) = filters::apply(self.ab_hold.as_ref().unwrap_or(&self.side.filter), &dir);
        for (k, val) in props {
            self.set_once(&k, &val);
        }
        let color_active = on && (c.temperature != 0 || c.shadows != 0 || c.mids != 0 || c.highlights != 0);
        if color_active {
            shaders.push(format!("{dir}/color.glsl"));
        }
        // macOS: mpv's "gpu" renderer ignores `lut`; the LUT goes in as a shader, last
        if on && as_shader && !c.lut.is_empty() {
            match filters::lut_shader(&c.lut, &self.shader_dir) {
                Some(p) => shaders.push(p.to_string_lossy().into_owned()),
                None => self.toast("LUT not loaded: the file is not a 3D .cube or .3dl table."),
            }
        }
        // last, so it bends the picture as shown
        if self.bar.seen.is_some() {
            shaders.push(format!("{dir}/glass.glsl"));
        }
        self.set_once("glsl-shaders", &shaders.join("\n"));
        let opts = self.shader_opts();
        self.set_once("glsl-shader-opts", &opts);
        log(&format!("shaders: {shaders:?}"));
        if std::env::var_os("ARKVID_TIME_PANEL").is_some() {
            log(&format!("apply shaders {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0));
        }
    }

    /// The values of every shader in the list.
    fn shader_opts(&self) -> String {
        let c = &self.side.color;
        let mut opts = format!(
            "temperature={:.2},shadows={:.2},mids={:.2},highlights={:.2}",
            c.temperature as f64 / 100.0,
            c.shadows as f64 / 100.0,
            c.mids as f64 / 100.0,
            c.highlights as f64 / 100.0
        );
        opts.push(',');
        opts.push_str(&filters::sharpen_opts(self.ab_hold.as_ref().unwrap_or(&self.side.filter)));
        if self.bar.seen.is_some() {
            // the slab in the picture's pixels; past the picture the bar paints the rest
            let (p, g) = (self.picture, self.glass_slab());
            opts.push_str(&format!(
                ",glass_a={:.3},glass_x0={:.1},glass_y0={:.1},glass_x1={:.1},glass_y1={:.1},glass_s={:.3}",
                self.alpha.clamp(0.0, 1.0),
                g.0 - p.0,
                g.1 - p.1,
                g.2 - p.0,
                g.3 - p.1,
                self.bar.scale,
            ));
        }
        opts
    }

    /// Liquid Glass: where the picture is, and the glass's opacity with the bar's. The bar is
    /// at the window's foot and as wide as the window, as in the other styles (the user,
    /// 2026-12-30). mpv draws the glass where the picture is under it; the bar paints the
    /// slab where there is none (black sides, a black strip below, an empty window).
    fn glass_follow(&mut self) {
        let liquid = self.bar.style == Style::Liquid && self.pip.is_none();
        // one question to mpv, and none while a control is held: each waits for mpv, which is
        // busy seeking then (eight a time made presses wait 50 ms instead of 10)
        if liquid && self.drag.is_none() && (!self.bar.on_glass || self.glass_at.elapsed() >= Duration::from_millis(100)) {
            let mut r = (0.0, 0.0, 0.0, 0.0);
            if self.video.is_some() {
                let t0 = Instant::now();
                let d: serde_json::Value = self.mpv().get("osd-dimensions").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
                if t0.elapsed() >= Duration::from_millis(100) {
                    log(&format!("glass: mpv answered after {} ms", t0.elapsed().as_millis()));
                }
                // mpv writes the numbers bare or in quotes, by version
                let f = |n: &str| d[n].as_f64().or_else(|| d[n].as_str().and_then(|t| t.parse().ok())).unwrap_or(0.0) as f32;
                let (l, t) = (f("ml").max(0.0), f("mt").max(0.0));
                r = (l, t, (f("w") - l - f("mr").max(0.0)).max(0.0), (f("h") - t - f("mb").max(0.0)).max(0.0));
            }
            self.glass_at = Instant::now();
            let was = self.bar.seen;
            self.picture = r;
            self.bar.seen = self.glass_seen();
            if !self.bar.on_glass || was != self.bar.seen {
                self.bar.on_glass = true;
                log(&format!("glass true: picture {r:?}, under the slab {:?}", self.bar.seen));
                self.apply_shaders();
                self.place_bar(true);
                self.pdirty = true;
            }
        } else if !liquid && self.bar.on_glass {
            self.bar.on_glass = false;
            self.bar.seen = None;
            self.apply_shaders();
            self.place_bar(true);
        }
        if self.bar.seen.is_some() {
            let o = self.shader_opts();
            self.set_once("glsl-shader-opts", &o);
        }
    }

    /// Liquid Glass's slab in the window: left, top, right, bottom, whole pixels.
    fn glass_slab(&self) -> (f32, f32, f32, f32) {
        let (s, w, h) = (self.bar.scale, self.size.0 as f32, self.size.1 as f32);
        let r = |v: f32| (v * s).round();
        (r(8.0), h - r(112.0) + r(24.0), w - r(8.0), h - r(112.0) + r(24.0) + r(80.0))
    }

    /// The part of the slab with the picture under it, in the bar's pixels.
    fn glass_seen(&self) -> Option<(f32, f32, f32, f32)> {
        let (p, g) = (self.picture, self.glass_slab());
        let (l, t, r, b) = (p.0.max(g.0), p.1.max(g.1), (p.0 + p.2).min(g.2), (p.1 + p.3).min(g.3));
        let top = self.size.1 as f32 - self.bar.height_px() as f32;
        (r - l >= 1.0 && b - t >= 1.0).then_some((l, t - top, r, b - top))
    }

    /// The picture settings shown on screen, for an export with effects: the same
    /// values, shaders and LUT as apply_shaders, and the HDR fixer.
    fn screen_fx(&mut self) -> export::Effects {
        let c = self.side.color.clone();
        let mut fx = export::Effects { hdr_fix: self.side.hdr, smooth: self.smooth_mode() > 0, ..Default::default() };
        // the Mac: the export's frames come from the engine the menu picked
        #[cfg(target_os = "macos")]
        {
            fx.smooth_apple = self.smooth_engine() == 1;
        }
        let dir = self.shader_dir.to_string_lossy().replace('\\', "/");
        let (_, mut shaders) = filters::apply(&self.side.filter, &dir);
        if c.on {
            (fx.brightness, fx.contrast, fx.saturation, fx.gamma) = (c.brightness, c.contrast, c.saturation, c.gamma);
            if c.temperature != 0 || c.shadows != 0 || c.mids != 0 || c.highlights != 0 {
                shaders.push(format!("{dir}/color.glsl"));
            }
            if c.lut.to_lowercase().ends_with(".cube") {
                fx.lut = c.lut.clone();
            } else if !c.lut.is_empty() {
                if let Some(p) = filters::lut_shader(&c.lut, &self.shader_dir) {
                    shaders.push(p.to_string_lossy().into_owned());
                }
            }
        }
        fx.shaders = shaders;
        fx.opts = format!(
            "temperature={:.2},shadows={:.2},mids={:.2},highlights={:.2},{}",
            c.temperature as f64 / 100.0,
            c.shadows as f64 / 100.0,
            c.mids as f64 / 100.0,
            c.highlights as f64 / 100.0,
            filters::sharpen_opts(&self.side.filter)
        );
        fx
    }

    // ------------------------------------------------------------- actions

    fn act(&mut self, a: Act, right: bool, x: f32) {
        match a {
            // picture-in-picture has no room for the subtitle panel: the button steps
            // through the tracks and off
            Act::Sub if self.pip.is_some() => {
                self.cmd(&["cycle", "sub"]);
                self.series_keep(series::Kind::Sub, false);
                let sid = self.mpv().get("sid").unwrap_or_default();
                let name = if sid == "no" || sid.is_empty() { "Subtitles off".to_string() } else { format!("Subtitles: track {sid}") };
                self.osd(name, false);
            }
            Act::Stop => {
                self.save_side();
                self.cmd(&["stop"]);
                self.pl.now = None;
                self.video = None;
                self.side = Sidecar::default();
                self.apply_smooth();
                self.side_saved = None;
                self.ddirty = true;
                if let Some(w) = &self.window {
                    w.set_title(&APP_TITLE);
                }
            }
            Act::Prev => {
                if self.view.pos > 3.0 {
                    self.cmd(&["seek", "0", "absolute"]);
                } else if self.pl.items.len() <= 1 && self.pl.queue.is_empty() {
                    self.folder_step(-1);
                } else {
                    let e = self.pl.prev();
                    self.play_entry(e);
                }
            }
            Act::Next => {
                if self.pl.items.len() <= 1 && self.pl.queue.is_empty() {
                    self.folder_step(1);
                } else if self.pl.next().is_some() {
                    let e = self.pl.advance();
                    self.play_entry(e);
                }
            }
            Act::Play => {
                if self.mpv().get("idle-active").as_deref() == Some("yes") {
                    if let Some(i) = self.pl.cursor.or(if self.pl.items.is_empty() { None } else { Some(0) }) {
                        let e = self.pl.play_index(i);
                        self.play_entry(e);
                    } else {
                        self.open_files_dialog(true);
                    }
                } else if self.mpv().get("eof-reached").as_deref() == Some("yes") {
                    self.forward();
                    self.cmd(&["seek", "0", "absolute"]);
                    self.set("pause", "no");
                } else if self.reverse {
                    // reverse mode is always paused: leave it and play. A toggle here ran
                    // while the decoder switched and paused again (3 of 5 tries)
                    self.forward();
                    self.set("pause", "no");
                    // a step still in flight pauses again when it lands: play is asked
                    // again on the next ticks until it holds (it held 2 times of 5 without)
                    self.play_until = Some(Instant::now() + Duration::from_secs(1));
                } else {
                    self.cmd(&["cycle", "pause"]);
                }
            }
            Act::FPrev => self.step_back(),
            Act::FNext => {
                // the first step after reverse mode follows the seek that leaves it; on
                // the Mac's mpv it showed the same frame, so it is checked like a back step
                // Leaving reverse mode, the step is a seek to the next frame: a frame-step
                // sent with the seek that leaves it jumped 28 frames on Windows (0.8.1 too).
                let here = self.getf("time-pos");
                if self.reverse {
                    let fps = self.getf("container-fps").filter(|f| *f > 0.0).unwrap_or(30.0);
                    self.forward_to(here.map(|t| t + 1.0 / fps));
                } else {
                    self.cmd(&["frame-step"]);
                }
            }
            // with A and B set: A-B, off, whole video, A-B; without: off and on
            Act::Loop => {
                let both = self.ab.0.is_some() && self.ab.1.is_some();
                self.loop_mode = match (self.loop_mode, both) {
                    (LoopMode::Ab, _) => LoopMode::Off,
                    (LoopMode::Off, _) => LoopMode::All,
                    (LoopMode::All, true) => LoopMode::Ab,
                    (LoopMode::All, false) => LoopMode::Off,
                };
                self.apply_loop();
                // turned on while stopped on the last frame: start the loop
                if self.loop_mode == LoopMode::All && self.mpv().get("eof-reached").as_deref() == Some("yes") {
                    self.cmd(&["seek", "0", "absolute"]);
                    self.set("pause", "no");
                }
                self.osd(match self.loop_mode { LoopMode::Off => "Loop off", LoopMode::All => "Loop on", LoopMode::Ab => "A-B loop" }, false);
            }
            Act::PointA => self.set_point(true),
            Act::PointB => self.set_point(false),
            Act::Bars => self.black_bars(),
            Act::Hdr => {
                self.side.hdr = !self.side.hdr;
                self.apply_hdr();
                self.toast(if self.side.hdr { "HDR Fixer on" } else { "HDR Fixer off" });
            }
            Act::Mute => self.cmd(&["cycle", "mute"]),
            Act::Smooth => self.open_menu_over(Act::Smooth, menu::Level::Smooth),
            Act::Audio => self.open_menu_over(Act::Audio, menu::Level::Audio),
            Act::Device => self.open_menu_over(Act::Device, menu::Level::Device),
            Act::Full => self.toggle_fullscreen(),
            Act::Open => self.open_files_dialog(true),
            // a marker at the current time, with the name panel open
            Act::MarkAdd => {
                if self.video.is_some() {
                    let t = self.view.pos;
                    self.add_marker(t, true);
                }
            }
            Act::Time => {
                self.cfg.show_remaining = !self.cfg.show_remaining;
                self.cfg.save();
                self.view.remaining = self.cfg.show_remaining;
                self.place_bar(true);
            }
            Act::List => self.toggle_drawer(),
            Act::Back5 => self.cmd(&["seek", "-5", "relative+exact"]),
            Act::Fwd5 => self.cmd(&["seek", "5", "relative+exact"]),
            Act::Pip => {
                if self.pip.is_some() {
                    self.exit_pip();
                } else {
                    self.enter_pip();
                }
            }
            Act::Top => {
                self.cfg.always_on_top = !self.cfg.always_on_top;
                self.cfg.save();
                self.apply_on_top();
                self.osd(if self.cfg.always_on_top { "Always on top: on" } else { "Always on top: off" }, false);
            }
            Act::Seek => {
                let t = self.bar.seek_snap(x, self.view.dur, &self.snap_marks());
                if right {
                    return;
                }
                // each seek of a drag sounded a short burst of the new spot: the frames go on
                // as usual, the sound goes silent until the release (a filter of its own, so
                // the volume and mute stay the user's)
                if self.view.drag_seek.is_none() && !self.scrub_play {
                    self.scrub_play = true;
                    self.cmd(&["af", "add", "@arkscrub:lavfi=[volume=0]"]);
                    // playback holds still while the handle is held, so the release plays
                    // from the spot it was dragged to (the user's call)
                    if !self.view.paused {
                        self.scrub_resume = true;
                        self.set("pause", "yes");
                    }
                }
                // a resting cursor sends the same spot again; a keyframe seek lands on the
                // keyframe in the jump's direction, which flips with where playback is: the
                // picture flickered between the keyframes before and after the spot
                if self.view.drag_seek.is_some_and(|d| (d - t).abs() < 0.0005) {
                    return;
                }
                self.view.drag_seek = Some(t);
                self.scrub_seek(t);
            }
            Act::Marker(i) => {
                if right {
                    self.open_panel(Some(Open::Marker(i)));
                    self.edit = Some(Edit::end(self.side.markers.get(i).map(|m| m.name.clone()).unwrap_or_default()));
                } else if let Some(m) = self.side.markers.get(i) {
                    let t = m.t;
                    self.cmd(&["seek", &format!("{t:.3}"), "absolute+exact"]);
                }
            }
            Act::Vol => {
                let v = (self.bar.track_frac(Act::Vol, x) * 200.0).round();
                self.set("volume", &format!("{v}"));
                self.set("mute", "no");
            }
            Act::Cut if self.open != Some(Open::Act(Act::Cut)) && (self.ab.0.is_none() || self.ab.1.is_none()) => {
                self.osd("Set A (I) and B (O) first", false);
            }
            Act::Speed | Act::Zoom | Act::Sub | Act::Cut | Act::Convert | Act::Color | Act::Filter | Act::Style | Act::Markers | Act::Snap => {
                let o = Some(Open::Act(a));
                self.open_panel(if self.open == o { None } else { o });
            }
        }
    }

    /// A PNG named "<video> HH-MM-SS.mmm.png" in Pictures/ArkVid. `onscreen` false: the
    /// source frame, 1:1 at the video's resolution, no filters (export::snapshot);
    /// true: the whole frame at the video's resolution as the player draws it, with
    /// filters, colour and HDR Fixer, but without zoom, pan or the black-bar crop (the
    /// user, 2026-12-01), "<...> onscreen.png". Runs on a thread; the outcome comes back
    /// as a toast.
    fn snapshot(&mut self, onscreen: bool) {
        let Some(src) = self.video.as_ref().map(|v| v.to_string_lossy().into_owned()).or_else(|| self.mpv().get("path")).filter(|p| !p.is_empty()) else { return };
        let t = self.getf("time-pos").unwrap_or(0.0);
        let stem = Path::new(&src).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ms = (t * 1000.0).round() as u64;
        let name = format!("{stem} {:02}-{:02}-{:02}.{:03}{}.png", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000, if onscreen { " onscreen" } else { "" });
        // the frame is taken now, into a temporary file; the save dialog follows
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out = std::env::temp_dir().join(format!("arkvid-snap-{}-{n}.png", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let proxy = self.proxy.clone();
        let mpv = self.mpv.clone().unwrap();
        // the whole frame: zoom, pan and crop step aside for the one render
        let size = (self.mpv().get("video-params/dw").and_then(|v| v.parse::<u32>().ok()), self.mpv().get("video-params/dh").and_then(|v| v.parse::<u32>().ok()));
        let keep: Vec<(&str, String)> = if onscreen {
            ["video-zoom", "video-pan-x", "video-pan-y", "video-crop"].into_iter().map(|k| (k, self.mpv().get(k).unwrap_or_default())).collect()
        } else {
            Vec::new()
        };
        for (k, _) in &keep {
            self.set(k, if *k == "video-crop" { NO_CROP } else { "0" });
        }
        std::thread::spawn(move || {
            let r = if onscreen {
                let r = match size {
                    #[cfg(target_os = "macos")]
                    (Some(w), Some(h)) => {
                        // mpv takes the reset view on its next redraw: wait for one (up to 0.5 s)
                        let (l0, s0) = mac_video::draws();
                        let t0 = Instant::now();
                        while mac_video::draws() == (l0, s0) && t0.elapsed() < Duration::from_millis(500) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        mac_video::render_to(&out.to_string_lossy(), w, h).recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string()).and_then(|r| r)
                    }
                    #[cfg(not(target_os = "macos"))]
                    (Some(w), Some(h)) => {
                        // the crop leaves the output about 150 ms after its reset: wait for the
                        // full size (up to 1 s), or the shot comes out cropped
                        let full = || mpv.get("video-out-params/dw").and_then(|v| v.parse::<u32>().ok()) == Some(w) && mpv.get("video-out-params/dh").and_then(|v| v.parse::<u32>().ok()) == Some(h);
                        let t0 = Instant::now();
                        while !full() && t0.elapsed() < Duration::from_secs(1) {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        mpv.command(&["screenshot-to-file", &out.to_string_lossy(), "video"])
                    }
                    _ => Err("no video size".into()),
                };
                for (k, v) in &keep {
                    let _ = mpv.set(k, v);
                }
                r.map(|_| out.display().to_string())
            } else {
                export::snapshot(Path::new(&src), t, &out).map(|_| out.display().to_string())
            };
            log(&format!("snapshot: {r:?}"));
            let _ = proxy.send_event(UserEv::Snapshot(r.map(|p| (p, name))));
        });
    }

    /// A file dropped on the window: the first of a drop plays; the rest of the same
    /// drop (one event each, within 300 ms) join the list.
    fn drop_file(&mut self, s: String) {
        let first = self.drop_at.is_none_or(|t| t.elapsed() > Duration::from_millis(300));
        self.drop_at = Some(Instant::now());
        log(&format!("dropped {s}, play {first}"));
        self.add_files(vec![s], first);
    }

    /// The open dialog.
    fn ask_open(&self, title: &str, filter: &[(&str, &str)], multi: bool) -> Vec<String> {
        // a test copy never shows it: one came up from an Esc with no panel open
        let f = if std::env::var_os("ARKVID_TEST_SAVE_AS").is_some() { Vec::new() } else { overlay_win::open_files(self.hwnd, title, filter, multi) };
        log(&format!("open dialog \"{title}\": {} files", f.len()));
        f
    }

    /// The save dialog in `dir` with `name` filled in. ARKVID_TEST_SAVE_AS=<folder>|cancel
    /// answers for it, and it never shows: a test dialog came up in front of the user.
    fn ask_save(&self, title: &str, dir: &str, name: &str, ext: &str, kind: &str) -> Option<String> {
        log(&format!("save dialog in {dir} as {name}"));
        let r = match std::env::var("ARKVID_TEST_SAVE_AS") {
            Ok(a) if a == "cancel" => None,
            Ok(a) => Some(Path::new(&a).join(name).display().to_string()),
            Err(_) => overlay_win::save_file(self.hwnd, title, dir, name, ext, kind),
        };
        if r.is_none() {
            log("save dialog cancelled");
        }
        r
    }

    /// Ask where the snapshot goes, in the folder used last (first time: Pictures/ArkVid),
    /// with its name filled in; then move it there. Cancel drops it.
    fn snapshot_save(&mut self, tmp: &str, name: &str) {
        let mut dir = self.cfg.snapshot_dir.clone();
        if dir.is_empty() || !Path::new(&dir).is_dir() {
            let d = dirs::picture_dir().unwrap_or_else(|| PathBuf::from(".")).join("ArkVid");
            let _ = std::fs::create_dir_all(&d);
            dir = d.display().to_string();
        }
        let Some(to) = self.ask_save("Save Snapshot", &dir, name, "png", "PNG image") else {
            let _ = std::fs::remove_file(tmp);
            return;
        };
        // a move across drives is a copy and a delete
        let r = std::fs::rename(tmp, &to).or_else(|_| std::fs::copy(tmp, &to).map(|_| ()));
        let _ = std::fs::remove_file(tmp);
        log(&format!("snapshot saved to {to}: {r:?}"));
        match r {
            Ok(()) => {
                if let Some(d) = Path::new(&to).parent() {
                    self.cfg.snapshot_dir = d.display().to_string();
                    self.cfg.save();
                }
                self.toast(format!("Snapshot saved to {to}"));
            }
            Err(e) => self.toast(errors::plain("Snapshot failed", &e.to_string())),
        }
    }

    fn black_bars(&mut self) {
        if !self.side.crop.is_empty() {
            self.side.crop.clear();
            self.set("video-crop", NO_CROP);
            self.toast("Black bars restored");
            return;
        }
        let Some(v) = self.video.clone() else { return };
        let (pos, dur) = (self.view.pos, self.view.dur);
        let (tx, rx) = channel();
        self.bars_rx = Some(rx);
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = tx.send(export::detect_bars(&v, pos, dur));
            let _ = p.send_event(UserEv::Wake);
        });
        self.toast("Looking for black bars");
    }

    fn add_marker(&mut self, t: f64, open: bool) {
        self.side.markers.push(Marker { t, name: String::new() });
        self.side.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
        let i = self.side.markers.iter().position(|m| m.t == t).unwrap_or(0);
        self.toast(format!("Marker at {}", gfx::fmt_time(t)));
        if open {
            self.open_panel(Some(Open::Marker(i)));
            self.edit = Some(Edit::default());
        }
        self.save_side();
    }

    fn toggle_drawer(&mut self) {
        self.drawer = !self.drawer;
        self.ddirty = true;
        if !self.drawer {
            self.ov[DRAWER as usize].set_visible(false);
        }
    }

    /// `play`: the files replace what plays (Open button, Ctrl+O); else they join the queue (drawer +).
    fn open_files_dialog(&mut self, play: bool) {
        let mut pats = String::new();
        for e in playlist::VIDEO_EXT.iter().chain(playlist::AUDIO_EXT) {
            pats.push_str(&format!("*.{e};"));
        }
        let title = if play { "Open in ArkVid" } else { "Add to ArkVid" };
        let files = self.ask_open(title, &[("Media files", &pats), ("All files", "*.*")], true);
        if !files.is_empty() {
            self.add_files(files, play);
        }
    }

    /// A click on the title bar, or a drag by it, closes the open panel and menu (the
    /// user, 2026-12-16). A question, the subtitle key form and the playlist stay.
    fn title_press(&mut self) {
        if !overlay_win::take_title_press() {
            return;
        }
        self.close_menu();
        let question = matches!(self.open, Some(Open::ConfirmDelete(_) | Open::ConfirmRestore | Open::SubKey | Open::Rename)) || self.preset_del.is_some();
        if self.open.is_some() && !question {
            log("title bar: panel closed");
            self.open_panel(None);
        }
    }

    fn open_panel(&mut self, o: Option<Open>) {
        // a panel opening closes the right-click menu, so it never floats in front of it
        if o.is_some() && !self.menus.is_empty() {
            self.close_menu();
        }
        if self.open != o {
            self.kfocus = None;
            if self.sub_edit.is_some() {
                self.sub_commit();
            }
            self.ab_press(None);
            self.preset_del = None;
            if o == Some(Open::Act(Act::Filter)) {
                self.filter_snap = self.cfg.filter_presets.clone();
            }
            self.sub_weights_open = false;
            self.kernels_open = false;
            self.sub_drag = None;
            self.open = o;
            self.phover = None;
            self.pdrag = None;
            if !matches!(o, Some(Open::Marker(_))) {
                self.edit = None;
            }
        }
        self.pdirty = true;
        if o.is_none() {
            self.ov[PANEL as usize].set_visible(false);
        }
    }

    // --------------------------------------------------------------- panels

    /// One frame back. In reverse mode a step shows a kept frame; the first step after
    /// entering it re-anchors on the exact frame (mpv else jumped 3 s on the first step).
    fn step_back(&mut self) {
        let Some(here) = self.getf("time-pos") else { return };
        let fps = self.getf("container-fps").filter(|f| *f > 0.0).unwrap_or(30.0);
        if self.no_reverse.is_none() {
            let fits = self.reverse_fits(here, fps);
            self.no_reverse = Some(!fits);
        }
        if self.no_reverse == Some(true) {
            self.cmd(&["frame-back-step"]);
            return;
        }
        let want = (here - 1.0 / fps).max(0.0);
        if !self.reverse {
            // into reverse mode by a seek to the previous frame itself: a frame-step right
            // after the switch showed the same frame again (the first press did nothing)
            self.set("pause", "yes");
            // copy-back decoding: the card's fixed pool of 30 frames cannot hold a
            // stretch (decoding failed and fell to the CPU); copies go to the 1 GiB buffer
            self.set("hwdec", "auto-copy-safe");
            self.set("play-direction", "backward");
            self.cmd(&["seek", &format!("{want:.6}"), "absolute+exact"]);
            self.reverse = true;
            self.reverse_fresh = true;
        } else {
            // Some mpv builds swallow the first frame-step after the seek into reverse
            // mode, others do not (the Mac's mpv: a blind second step skipped a frame).
            // So one step, and check_back_step sends another if it did not move.
            self.step_retry = std::mem::take(&mut self.reverse_fresh);
            self.cmd(&["frame-step"]);
        }
        self.back_expect = Some((here, want, Instant::now()));
    }

    /// Whether the stretch from the keyframe before `here` to the next one fits mpv's
    /// 1 GiB reverse buffer as decoded frames. It did not on a 4K 10-bit file with a
    /// keyframe every 250 frames (about 6 GB): mpv skipped 3 s, and switching back
    /// flushed its cache, so steps then took 900 ms instead of 405.
    fn reverse_fits(&self, here: f64, fps: f64) -> bool {
        let Some(src) = self.video.clone() else { return false };
        let (w, h) = (self.getf("width").unwrap_or(1920.0), self.getf("height").unwrap_or(1080.0));
        // with hardware decoding the format reads "d3d11"; the frames' own one is hw-pixelformat
        let pf = self.mpv().get("video-params/hw-pixelformat").filter(|v| !v.is_empty()).or_else(|| self.mpv().get("video-params/pixelformat")).unwrap_or_default();
        // more than 8 bits a sample: p010/p016 and the yuv...p10le style names ("nv12"
        // is 8-bit; matching "12" in it once doubled the estimate)
        let deep = pf.starts_with("p01") || pf.starts_with("p21") || pf.starts_with("p41") || ["10le", "10be", "12le", "12be", "16le", "16be"].iter().any(|e| pf.ends_with(e));
        let frame_bytes = w * h * if deep { 3.0 } else { 1.5 };
        let Ok(pk) = export::packets(&src, (here - 20.0).max(0.0), here + 20.0) else { return false };
        let keys: Vec<f64> = pk.iter().filter(|p| p.key).map(|p| p.pts).collect();
        let before = keys.iter().copied().filter(|k| *k <= here + 1e-3).fold(f64::NAN, f64::max);
        let after = keys.iter().copied().filter(|k| *k > here + 1e-3).fold(f64::NAN, f64::min);
        let gop = if before.is_nan() { 20.0 * fps } else if after.is_nan() { (here - before + 1.0) * fps } else { (after - before) * fps };
        let need = gop * frame_bytes;
        let fits = need < 0.8 * 1024.0 * 1024.0 * 1024.0;
        log(&format!("back steps: {gop:.0} frames a stretch, {:.0} MB decoded: {}", need / 1e6, if fits { "reverse mode" } else { "decode from keyframes" }));
        fits
    }

    /// Leave reverse mode (before playing or stepping forward).
    fn forward(&mut self) {
        let here = self.getf("time-pos");
        self.forward_to(here);
    }

    /// Leave reverse mode and show the frame at `to`.
    fn forward_to(&mut self, to: Option<f64>) {
        if self.reverse {
            // the decoder switch lost the place: playing after steps began at 0:00
            let here = to;
            self.set("play-direction", "forward");
            self.set("hwdec", "auto-safe");
            if let Some(t) = here {
                self.cmd(&["seek", &format!("{t:.6}"), "absolute+exact"]);
            }
            self.reverse = false;
            self.reverse_fresh = false;
            self.back_expect = None;
        }
    }

    /// A reverse step that landed more than a frame early skipped frames: the file's
    /// stretches overflow mpv's reverse buffer (long-GOP 4K). Back to the frame it should
    /// show, and back steps decode from the keyframe for this file.
    fn check_back_step(&mut self) {
        let Some((from, want, at)) = self.back_expect else { return };
        let Some(now) = self.getf("time-pos") else { return };
        if (now - from).abs() < 1e-6 {
            // a swallowed step (see step_back, forward step after reverse): once more
            if self.step_retry && at.elapsed() > Duration::from_millis(400) {
                self.step_retry = false;
                log("step did not move: stepping once more");
                self.cmd(&["frame-step"]);
            }
            if at.elapsed() > Duration::from_secs(5) {
                self.back_expect = None;
            }
            return;
        }
        self.back_expect = None;
        let fps = self.getf("container-fps").filter(|f| *f > 0.0).unwrap_or(30.0);
        if now < want - 0.6 / fps {
            log(&format!("reverse step jumped to {now:.3} (wanted {want:.3}): back steps decode from keyframes for this file"));
            self.no_reverse = Some(true);
            self.forward();
            self.cmd(&["seek", &format!("{want:.6}"), "absolute+exact"]);
        }
    }

    /// Move the subtitles `d` seconds later (negative: earlier). Positive sub-delay
    /// shows them later. Back to 0 for each new file (on_file_loaded).
    fn sub_sync(&mut self, d: f64) {
        let v = ((self.getf("sub-delay").unwrap_or(0.0) + d) * 1000.0).round() / 1000.0;
        self.set("sub-delay", &format!("{v:.3}"));
        let ms = (v * 1000.0).round();
        self.osd(if ms == 0.0 { "Subtitles on time".to_string() } else if ms > 0.0 { format!("Subtitles {ms:.0} ms later") } else { format!("Subtitles {:.0} ms earlier", -ms) }, false);
        self.pdirty = true;
    }

    fn speed_step(&mut self, d: i32) {
        let i = (speed_stop(self.view.speed) as i32 + d).clamp(0, SPEED_STOPS.len() as i32 - 1) as usize;
        self.set("speed", &format!("{:.2}", SPEED_STOPS[i]));
        self.pdirty = true;
    }

    fn set_bar_style(&mut self, v: u8) {
        self.bar.style = Style::from_u8(v);
        let v = self.bar.style.to_u8();
        self.cfg.bar_style = v;
        self.cfg.save();
        self.place_bar(true);
        // the bar's height changes: the open panel moves with it
        self.pdirty = true;
        let name = panel::STYLE_ROWS.iter().find(|r| r.0 == v).map_or("", |r| r.1);
        self.osd(format!("Bar style: {name}"), false);
    }

    // --------------------------------------------------------------- menu

    fn menu_state(&self) -> menu::State {
        menu::State {
            looping: self.view.looping,
            speed_stop: speed_stop(self.view.speed),
            speed: self.view.speed,
            muted: self.view.mute,
            zoom: ZOOMS.iter().position(|(k, _)| *k == self.side.zoom).unwrap_or(0),
            hdr: self.side.hdr,
            smooth: self.smooth_mode(),
            smooth_fps: self.cfg.smooth_fps,
            #[cfg(target_os = "macos")]
            smooth_engine: Some((self.smooth_engine(), apple_ok())),
            #[cfg(not(target_os = "macos"))]
            smooth_engine: None,
            #[cfg(windows)]
            cards: self.card_rows(),
            #[cfg(not(windows))]
            cards: Vec::new(),
            multi: self.cfg.smooth_multi,
            style: self.bar.style.to_u8(),
            #[cfg(windows)]
            installed: install::is_installed() || install::running_installed(),
            // nothing to install on the Mac (drag to Applications): no Install row
            #[cfg(not(windows))]
            installed: true,
            markers: self.side.markers.iter().map(|m| (gfx::fmt_time(m.t), m.name.clone())).collect(),
            on_top: self.cfg.always_on_top,
            multi_instance: self.cfg.multi_instance,
            tracks: self.audio_tracks.iter().map(|t| (t.1.clone(), t.2)).collect(),
            devices: self.audio_device_rows(),
        }
    }

    /// The monitor's work area (screen pixels) around screen point (x, y).
    #[cfg(windows)]
    fn work_area(x: i32, y: i32) -> menu::Area {
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        unsafe {
            let m = MonitorFromPoint(windows_sys::Win32::Foundation::POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(m, &mut mi);
            let r = mi.rcWork;
            menu::Area { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
        }
    }

    /// Draw menu `level` whole with its hover: (pixels, width, height, hits).
    fn draw_menu(&mut self, level: menu::Level, hover: Option<Pw>) -> (Vec<u8>, i32, i32, Vec<PHit>) {
        let rows = menu::rows(level, &self.menu_state());
        // output names run long ("Speakers (M-Audio M-Track Solo and Duo)")
        let base = match level { menu::Level::Speed => 160.0, menu::Level::Device => 360.0, menu::Level::Smooth => 280.0, menu::Level::Text => 184.0, _ => 232.0 };
        // submenus of choices keep a tick column; the main menu has none
        let ticks = !matches!(level, menu::Level::Main | menu::Level::Text);
        // as wide as its longest row needs: "Audio device" with its output was cut short
        let texts: Vec<(&str, &str)> = rows.iter().flatten().map(|(_, l, r, _)| (l.as_str(), r.as_str())).collect();
        let width = panel::menu_width(&texts, ticks, &mut self.bar.fonts).max(base);
        // Rename and Show in Finder need a file
        let no_file = self.video.is_none();
        let text_off = if level == menu::Level::Text { self.text_off() } else { Vec::new() };
        let cut_off = self.ab.0.is_none() || self.ab.1.is_none();
        // the Mac: Apple's frame interpolation is greyed where the system lacks it
        #[cfg(target_os = "macos")]
        let apple_off = !apple_ok();
        #[cfg(not(target_os = "macos"))]
        let apple_off = false;
        let (pm, hits) = panel::render(width, 0.0, self.bar.scale, hover, &mut self.bar.fonts, &mut self.bar.icons, |ui| {
            for r in &rows {
                match r {
                    None => ui.sep(),
                    // Loop Cutter waits for both points
                    Some((menu::Item::Cutter, label, right, _)) if cut_off => ui.menu_row_off(label, right, ticks),
                    Some((menu::Item::Rename | menu::Item::Reveal, label, right, _)) if no_file => ui.menu_row_off(label, right, ticks),
                    Some((item, label, right, _)) if text_off.contains(item) => ui.menu_row_off(label, right, ticks),
                    Some((menu::Item::SmoothEngine(1), label, right, _)) if apple_off => ui.menu_row_off(label, right, ticks),
                    Some((item, label, right, on)) => ui.menu_row(Pw::Menu(item.code()), label, right, *on, ticks),
                }
            }
        });
        (pm.data().to_vec(), pm.width() as i32, pm.height() as i32, hits)
    }

    /// The height of a scroll strip, in pixels.
    fn strip_h(&self) -> i32 {
        (24.0 * self.bar.scale).round() as i32
    }

    /// Which scroll strips menu `i` shows: (top, bottom). Only a menu taller than its
    /// window has them, and each only while there is more to see on its side.
    fn strips(&self, i: usize) -> (bool, bool) {
        let m = &self.menus[i];
        if m.full_h <= m.area.h {
            return (false, false);
        }
        (m.scroll > 0, m.scroll + m.area.h < m.full_h)
    }

    /// Draw menu `i` into its window: the whole menu, or the part that shows with its
    /// frame redrawn around it and the scroll strips at the ends that have more.
    fn show_menu(&mut self, i: usize) {
        let (level, hover, area, scroll) = {
            let m = &self.menus[i];
            (m.level, m.hover, m.area, m.scroll)
        };
        panel::set_fades(self.menus[i].fades.now());
        let (px, w, full_h, hits) = self.draw_menu(level, hover);
        self.menus[i].full_h = full_h;
        self.menus[i].hits = hits;
        // test hook: each menu's picture as shown (menu-<i>.png in the folder named)
        let dump = std::env::var_os("ARKVID_DUMP_MENU").map(std::path::PathBuf::from);
        if full_h <= area.h {
            if let Some(d) = &dump {
                if let Some(p) = resvg::tiny_skia::Pixmap::from_vec(px.clone(), resvg::tiny_skia::IntSize::from_wh(w as u32, full_h as u32).unwrap()) {
                    let _ = p.save_png(d.join(format!("menu-{i}.png")));
                }
            }
            self.ov[MENU0 as usize + i].present(&px, w, full_h, area.x, area.y, 255);
            return;
        }
        let s = self.bar.scale;
        let (vh, wu) = (area.h, w as usize);
        let mut pm = resvg::tiny_skia::Pixmap::new(w as u32, vh as u32).unwrap();
        gfx::rrect(&mut pm, gfx::rect(0.0, 0.0, w as f32, vh as f32), s * 12.0, &gfx::paint(gfx::LINE, 1.0));
        gfx::rrect(&mut pm, gfx::rect(s, s, w as f32 - 2.0 * s, vh as f32 - 2.0 * s), s * 11.0, &gfx::paint(gfx::PANEL, 0.97));
        // the rows, inside the frame: the corners keep the new frame's rounding
        let corner = (12.0 * s).ceil() as usize;
        let edge = s.ceil() as usize;
        {
            let out = pm.data_mut();
            for y in edge..(vh as usize).saturating_sub(edge) {
                let sy = y + scroll as usize;
                let near_end = y < corner || y + corner >= vh as usize;
                let (x0, x1) = if near_end { (corner, wu.saturating_sub(corner)) } else { (edge, wu.saturating_sub(edge)) };
                if x1 > x0 && sy < full_h as usize {
                    let a = (y * wu + x0) * 4;
                    let b = (sy * wu + x0) * 4;
                    out[a..a + (x1 - x0) * 4].copy_from_slice(&px[b..b + (x1 - x0) * 4]);
                }
            }
        }
        let (top, bottom) = self.strips(i);
        let sh = self.strip_h() as f32;
        let chevron = |up: bool| if up { r#"<path d="M6 15l6 -6l6 6" fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"# } else { r#"<path d="M6 9l6 6l6 -6" fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"# };
        for (on, y0, up) in [(top, s, true), (bottom, vh as f32 - s - sh, false)] {
            if !on {
                continue;
            }
            let band = gfx::rect(s, y0, w as f32 - 2.0 * s, sh);
            gfx::rrect(&mut pm, band, s * 11.0, &gfx::paint(gfx::PANEL, 1.0));
            gfx::fill(&mut pm, gfx::rect(s * 8.0, if up { y0 + sh - s } else { y0 }, w as f32 - 16.0 * s, s.max(1.0)), &gfx::paint(gfx::LINE, 1.0));
            self.bar.icons.draw(&mut pm, chevron(up), gfx::S300, 16.0 * s, w as f32 / 2.0, y0 + sh / 2.0);
        }
        if let Some(d) = &dump {
            let _ = pm.save_png(d.join(format!("menu-{i}.png")));
        }
        log(&format!("menu {i}: {}x{vh} of {full_h}, scroll {scroll}, strips {:?}", w, self.strips(i)));
        self.ov[MENU0 as usize + i].present(pm.data(), w, vh, area.x, area.y, 255);
    }

    /// Where a menu at window pixel (x, y) is placed: screen pixels on Windows, window
    /// pixels on the Mac.
    fn menu_point(&self, x: i32, y: i32) -> MenuPt {
        #[cfg(windows)]
        {
            let mut p = windows_sys::Win32::Foundation::POINT { x, y };
            unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(self.hwnd as _, &mut p) };
            MenuPt { x: p.x, y: p.y }
        }
        #[cfg(not(windows))]
        MenuPt { x, y }
    }

    /// The work area menus must stay inside. ARKVID_TEST_WORK_H shrinks its height (tests
    /// of a small screen).
    fn menu_work(&self, x: i32, y: i32) -> menu::Area {
        #[cfg(windows)]
        let mut a = Self::work_area(x, y);
        // macOS: menus are views in the window, so the window is their work area
        #[cfg(target_os = "macos")]
        let mut a = {
            let _ = (x, y);
            menu::Area { x: 0, y: 0, w: self.size.0 as i32, h: self.size.1 as i32 }
        };
        if let Some(h) = std::env::var("ARKVID_TEST_WORK_H").ok().and_then(|v| v.parse::<i32>().ok()) {
            a.h = a.h.min(h);
        }
        a
    }

    /// Right-click: the menu opens down and right of the cursor, inside the screen.
    /// A right click within 400 ms of the last one: close the menu unused and go into
    /// picture-in-picture, or in it, back to the full window (as a double left click).
    /// Returns whether it did.
    fn right_double(&mut self) -> bool {
        let now = Instant::now();
        if self.last_right.is_some_and(|t| now - t < Duration::from_millis(400)) {
            self.last_right = None;
            self.close_menu();
            if self.pip.is_some() {
                log("picture-in-picture double right click: back to the full window");
                self.exit_pip();
            } else {
                log("double right click: picture-in-picture");
                self.enter_pip();
            }
            return true;
        }
        self.last_right = Some(now);
        false
    }

    fn open_menu(&mut self) {
        // no right-click menu in picture-in-picture
        if self.pip.is_some() {
            return;
        }
        self.close_menu();
        self.open_panel(None);
        let p = self.menu_point(self.cursor_at.0 as i32, self.cursor_at.1 as i32);
        let work = self.menu_work(p.x, p.y);
        let (_, w, full_h, hits) = self.draw_menu(menu::Level::Main, None);
        // taller than the screen: as tall as the work area, and it scrolls
        let h = full_h.min(work.h);
        let (x, y) = menu::place_at_cursor(p.x, p.y, w, h, work);
        self.menus.push(MenuWin { level: menu::Level::Main, area: menu::Area { x, y, w, h }, full_h, scroll: 0, hits, hover: None, fades: Default::default() });
        self.show_menu(0);
        self.ov[MENU0 as usize].set_visible(true);
        log(&format!("menu at {x},{y} {w}x{h} of {full_h} for a click at {},{}; work area {:?}", p.x, p.y, work));
    }

    fn close_menu(&mut self) {
        if !self.menus.is_empty() {
            log("menu closed");
        }
        for i in 0..MENU_LEVELS {
            if let Some(o) = self.ov.get_mut(MENU0 as usize + i) {
                o.set_visible(false);
            }
        }
        self.menus.clear();
        self.menu_hover = None;
        self.menu_scrolling = None;
    }

    /// Redraw menu `i` for a new hover, and open or close the submenus it leads to.
    fn menu_hover_to(&mut self, i: usize, hover: Option<Pw>) {
        if i >= self.menus.len() {
            return;
        }
        self.menus[i].hover = hover;
        self.show_menu(i);
        let opens = match hover {
            Some(Pw::Menu(c)) => menu::Item::from_code(c).and_then(|it| it.opens()),
            _ => None,
        };
        // a hover on a plain row closes deeper menus; on a submenu row, opens its own
        let keep = i + 1;
        let already = self.menus.get(keep).map(|m| Some(m.level) == opens).unwrap_or(false);
        if hover.is_none() || already {
            return;
        }
        for j in keep..MENU_LEVELS {
            self.ov[MENU0 as usize + j].set_visible(false);
        }
        self.menus.truncate(keep);
        let (Some(level2), Some(Pw::Menu(c))) = (opens, hover) else { return };
        if keep >= MENU_LEVELS {
            return;
        }
        let (area, scroll) = (self.menus[i].area, self.menus[i].scroll);
        let row_y = self.menus[i].hits.iter().find(|ht| ht.w == Pw::Menu(c)).map(|ht| area.y + ht.r.top() as i32 - scroll).unwrap_or(area.y);
        let work = self.menu_work(area.x, area.y);
        let (_, w2, full2, hits2) = self.draw_menu(level2, None);
        let h2 = full2.min(work.h);
        let pad = (8.0 * self.bar.scale).round() as i32;
        let (x, y) = menu::place_beside(area, row_y, w2, h2, pad, work);
        self.menus.push(MenuWin { level: level2, area: menu::Area { x, y, w: w2, h: h2 }, full_h: full2, scroll: 0, hits: hits2, hover: None, fades: Default::default() });
        self.show_menu(keep);
        self.ov[MENU0 as usize + keep].set_visible(true);
    }

    /// The row under window point (x, y) of menu `i`, or the scroll strip there.
    fn menu_hit(&self, i: usize, x: f32, y: f32) -> (Option<Pw>, i32) {
        let m = &self.menus[i];
        let (top, bottom) = self.strips(i);
        let sh = self.strip_h() as f32;
        if top && y < sh {
            return (None, -1);
        }
        if bottom && y >= m.area.h as f32 - sh {
            return (None, 1);
        }
        (panel::hit(&m.hits, x, y + m.scroll as f32).map(|h| h.w), 0)
    }

    /// Scroll a menu that rests under the cursor on a strip: 6 px a frame, 360 px a second.
    fn menu_scroll_tick(&mut self) {
        let Some((i, dir)) = self.menu_scrolling else { return };
        if i >= self.menus.len() {
            self.menu_scrolling = None;
            return;
        }
        let step = (6.0 * self.bar.scale).round() as i32;
        let m = &mut self.menus[i];
        let max = (m.full_h - m.area.h).max(0);
        let next = (m.scroll + dir * step).clamp(0, max);
        if next == m.scroll {
            self.menu_scrolling = None;
            return;
        }
        m.scroll = next;
        // submenus belong to rows that moved: close them
        for j in i + 1..MENU_LEVELS {
            self.ov[MENU0 as usize + j].set_visible(false);
        }
        self.menus.truncate(i + 1);
        self.show_menu(i);
    }

    fn menu_event(&mut self, i: usize, k: Kind) {
        if i >= self.menus.len() {
            return;
        }
        match k {
            Kind::Move(x, y) => {
                let (h, strip) = self.menu_hit(i, x, y);
                self.menu_scrolling = (strip != 0).then_some((i, strip));
                if self.menu_hover != h.map(|w| (i, w)) {
                    self.menu_hover = h.map(|w| (i, w));
                    self.menu_hover_to(i, h);
                }
            }
            Kind::Leave => self.menu_scrolling = None,
            // a second right click soon after the one that opened the menu: picture-in-picture
            // (not from a text field's menu)
            Kind::Down(_, _, true) if self.menus[0].level != menu::Level::Text && self.right_double() => {}
            Kind::Up(x, y) => {
                if let (Some(Pw::Menu(c)), _) = self.menu_hit(i, x, y) {
                    if let Some(item) = menu::Item::from_code(c) {
                        if item.opens().is_none() {
                            self.close_menu();
                            self.menu_act(item);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn menu_act(&mut self, item: menu::Item) {
        use menu::Item as I;
        log(&format!("menu: {item:?}"));
        match item {
            I::Open => self.open_files_dialog(true),
            I::Play => self.act(Act::Play, false, 0.0),
            I::Stop => self.act(Act::Stop, false, 0.0),
            I::Prev => self.act(Act::Prev, false, 0.0),
            I::Next => self.act(Act::Next, false, 0.0),
            I::Subtitles => self.menu_panel(Act::Sub),
            I::Track(i) => self.pick_track(i as usize),
            I::Device(i) => self.pick_device(i as usize),
            I::AudioSub | I::DeviceSub => {}
            I::Smooth => {}
            I::SmoothMode(m) => self.pick_smooth(m),
            #[cfg(target_os = "macos")]
            I::SmoothEngine(e) => self.pick_engine(e),
            #[cfg(not(target_os = "macos"))]
            I::SmoothEngine(_) => {}
            #[cfg(windows)]
            I::SmoothCard(i) => self.pick_card(i),
            #[cfg(not(windows))]
            I::SmoothCard(_) => {}
            #[cfg(windows)]
            I::SmoothMulti => self.toggle_multi(),
            #[cfg(not(windows))]
            I::SmoothMulti => {}
            I::SmoothFps => {
                self.cfg.smooth_fps = !self.cfg.smooth_fps;
                self.cfg.save();
                log(&format!("fps counter {}", self.cfg.smooth_fps));
            }
            I::Mute => self.act(Act::Mute, false, 0.0),
            I::Snapshot => self.act(Act::Snap, false, 0.0),
            I::OnTop => self.act(Act::Top, false, 0.0),
            I::MultiInstance => {
                self.cfg.multi_instance = !self.cfg.multi_instance;
                self.cfg.save();
                log(&format!("multi-instance {}", self.cfg.multi_instance));
                self.osd(if self.cfg.multi_instance { "Multi-instance mode: on" } else { "Multi-instance mode: off" }, false);
            }
            I::Rename => self.ask_rename(),
            I::Reveal => self.reveal_playing(),
            I::Delete => self.ask_delete(false),
            I::DeleteForGood => self.ask_delete(true),
            I::Pip => self.act(Act::Pip, false, 0.0),
            I::Playlist => self.toggle_drawer(),
            I::Fullscreen => self.toggle_fullscreen(),
            I::Updates => self.panel_click(Pw::CheckUpdates, 0.0),
            I::Install => self.panel_click(Pw::Install, 0.0),
            I::LoopToggle => self.act(Act::Loop, false, 0.0),
            I::AbLoop => self.act(Act::PointA, false, 0.0),
            I::AbOut => self.act(Act::PointB, false, 0.0),
            I::Cutter => self.menu_panel(Act::Cut),
            I::Convert => self.menu_panel(Act::Convert),
            I::Speed(i) => {
                let sp = SPEED_STOPS[(i as usize).min(SPEED_STOPS.len() - 1)];
                self.set("speed", &format!("{sp:.2}"));
            }
            I::Bars => self.act(Act::Bars, false, 0.0),
            I::Hdr => self.act(Act::Hdr, false, 0.0),
            I::Color => self.menu_panel(Act::Color),
            I::Filters => self.menu_panel(Act::Filter),
            I::Zoom(i) => self.panel_click(Pw::Zoom(i), 0.0),
            I::FitWindow => self.panel_click(Pw::Zoom(99), 0.0),
            I::Style(i) => self.set_bar_style(i),
            I::AddMarker => {
                let t = self.view.pos;
                self.add_marker(t, false);
            }
            I::Marker(i) => {
                if let Some(m) = self.side.markers.get(i as usize) {
                    let t = m.t;
                    self.cmd(&["seek", &format!("{t:.3}"), "absolute+exact"]);
                }
            }
            I::TextUndo | I::TextCut | I::TextCopy | I::TextPaste | I::TextDelete | I::TextAll => self.text_act(item),
            I::LoopSub | I::SpeedSub | I::VideoSub | I::StyleSub | I::ZoomSub | I::MarkersSub => {}
        }
    }

    /// A menu row that opens a bar panel: the bar comes up, and the panel above its button.
    /// Read the audio tracks and outputs again: at most once a second, or now when `now`.
    fn refresh_audio(&mut self, now: bool) {
        if !now && self.audio_read.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.audio_read = Some(Instant::now());
        let m = self.mpv();
        let n = m.get("track-list/count").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let mut tracks = Vec::new();
        for i in 0..n {
            if m.get(&format!("track-list/{i}/type")).as_deref() != Some("audio") {
                continue;
            }
            let g = |k: &str| m.get(&format!("track-list/{i}/{k}")).unwrap_or_default();
            let id = g("id").parse().unwrap_or(0);
            let mut parts: Vec<String> = [g("lang"), g("title")].into_iter().filter(|s| !s.is_empty()).collect();
            let codec = g("codec");
            let ch = g("demux-channel-count");
            if !codec.is_empty() {
                parts.push(if ch.is_empty() { codec } else { format!("{codec} {ch} ch") });
            }
            let label = format!("{}. {}", tracks.len() + 1, if parts.is_empty() { format!("Track {id}") } else { parts.join(" \u{00B7} ") });
            tracks.push((id, label, g("selected") == "yes"));
        }
        let c = m.get("audio-device-list/count").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let mut devs = Vec::new();
        for i in 0..c {
            let name = m.get(&format!("audio-device-list/{i}/name")).unwrap_or_default();
            // "auto" is the system default: its own row (audio_device_rows); a name without
            // a driver prefix ("openal") is another route to the default, not an output
            if !name.contains('/') {
                continue;
            }
            // macOS: mpv lists every output twice, as coreaudio/ and avfoundation/; the
            // menu showed each output twice. coreaudio is mpv's default driver there.
            if cfg!(target_os = "macos") && name.starts_with("avfoundation/") {
                continue;
            }
            let desc = m.get(&format!("audio-device-list/{i}/description")).unwrap_or_else(|| name.clone());
            devs.push((name, desc));
        }
        if devs != self.audio_devs {
            log(&format!("audio outputs: {}", devs.iter().map(|d| d.1.as_str()).collect::<Vec<_>>().join(" | ")));
        }
        if tracks.len() != self.audio_tracks.len() {
            log(&format!("audio tracks: {}", tracks.len()));
        }
        if let Some(t) = tracks.iter().find(|t| t.2) {
            self.audio_aid = t.0;
        }
        self.audio_tracks = tracks;
        self.audio_devs = devs;
        // a failed output is retried every 3 s until one opens (check_sound starts it)
        if self.audio_lost.is_some_and(|t| t.elapsed() >= Duration::from_secs(3)) {
            self.check_sound();
        }
    }

    /// After mpv's audio-reconfig event: when the file has sound but no output opened (the
    /// device was busy, unplugged or failed to start), mpv turns the audio track off and
    /// stays silent for the whole file. Drop a chosen output for the system default, turn
    /// the last track back on and reopen the output. A quiet passage keeps its output open,
    /// so it never counts. ArkVid never turns audio off itself (mute is separate).
    fn check_sound(&mut self) {
        let Some(m) = self.mpv.as_ref() else { return };
        let n = m.get("track-list/count").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let ids: Vec<(i64, bool)> = (0..n)
            .filter(|i| m.get(&format!("track-list/{i}/type")).as_deref() == Some("audio"))
            .map(|i| (m.get(&format!("track-list/{i}/id")).and_then(|s| s.parse().ok()).unwrap_or(0), m.get(&format!("track-list/{i}/selected")).as_deref() == Some("yes")))
            .collect();
        let playing = !ids.is_empty() && m.get("idle-active").as_deref() != Some("yes");
        let open = m.get("current-ao").is_some_and(|s| !s.is_empty()) && ids.iter().any(|t| t.1);
        if !playing || open {
            // Windows' live channel volumes for this session, all near zero: a helper sets
            // them back (chanvol.rs); the store's copy was repaired at start
            #[cfg(windows)]
            if open {
                chanvol::spawn_live();
            }
            self.audio_doubt = None;
            if self.audio_lost.take().is_some() && open {
                log("sound output open again");
            }
            return;
        }
        if self.audio_lost.is_none() {
            match self.audio_doubt {
                None => {
                    self.audio_doubt = Some(Instant::now());
                    return;
                }
                Some(t) if t.elapsed() < AUDIO_DOUBT => return,
                _ => {}
            }
        }
        self.audio_doubt = None;
        let dev = m.get("audio-device").unwrap_or_default();
        let aid = if ids.iter().any(|t| t.0 == self.audio_aid) { self.audio_aid } else { ids[0].0 };
        let first = self.audio_lost.is_none();
        self.audio_lost = Some(Instant::now());
        if dev != "auto" && !dev.is_empty() {
            log(&format!("no sound output on {dev}: system default"));
            self.set("audio-device", "auto");
            self.osd("Sound device did not start: system default", false);
        } else {
            log("no sound output: retrying");
            if first {
                self.osd("No sound device answered: retrying", false);
            }
        }
        self.set("aid", &aid.to_string());
        self.cmd(&["ao-reload"]);
    }

    /// The Audio device menu: the system default first, then each output; one is current.
    fn audio_device_rows(&self) -> Vec<(String, bool)> {
        let cur = self.mpv.as_ref().and_then(|m| m.get("audio-device")).unwrap_or_else(|| "auto".into());
        let mut v = vec![("System default".to_string(), cur == "auto" || cur.is_empty())];
        v.extend(self.audio_devs.iter().map(|(n, d)| (d.clone(), *n == cur)));
        v
    }

    fn pick_track(&mut self, i: usize) {
        let Some((id, label, _)) = self.audio_tracks.get(i).cloned() else { return };
        self.set("aid", &id.to_string());
        log(&format!("audio track {id}"));
        self.osd(format!("Audio: {label}"), false);
        self.refresh_audio(true);
        self.series_keep(series::Kind::Audio, false);
    }

    /// Row `i` of the Audio device menu: 0 is the system default. The choice is kept in
    /// the settings; an output that is gone at the next start falls back to the default.
    fn pick_device(&mut self, i: usize) {
        let (name, desc) = if i == 0 { ("auto".to_string(), "System default".to_string()) } else {
            let Some(d) = self.audio_devs.get(i - 1).cloned() else { return };
            d
        };
        self.set("audio-device", &name);
        self.cfg.audio_device = if name == "auto" { String::new() } else { name.clone() };
        self.cfg.save();
        log(&format!("audio device {name}"));
        self.osd(format!("Audio device: {desc}"), false);
        self.refresh_audio(true);
    }

    /// The saved output, if the system still has it; otherwise the default stays.
    fn apply_audio_device(&mut self) {
        let want = self.cfg.audio_device.clone();
        if want.is_empty() {
            return;
        }
        self.refresh_audio(true);
        if self.audio_devs.iter().any(|d| d.0 == want) {
            self.set("audio-device", &want);
            log(&format!("audio device {want} (saved)"));
        } else {
            log(&format!("saved audio device {want} is gone: system default"));
        }
    }

    /// A button's menu (Audio track, Audio device): it opens above the button, inside the
    /// screen; a second press closes it.
    fn open_menu_over(&mut self, a: Act, level: menu::Level) {
        if self.menus.first().is_some_and(|m| m.level == level) {
            self.close_menu();
            return;
        }
        self.refresh_audio(true);
        self.close_menu();
        self.open_panel(None);
        let Some(r) = self.bar.rect_of(a) else { return };
        // above the bar's content, as the panels open
        let top = self.size.1 as f32 - self.bar.height_px() as f32 + self.bar.content_top_px();
        let p = self.menu_point(r.left() as i32, top as i32);
        let work = self.menu_work(p.x, p.y);
        let (_, w, full_h, hits) = self.draw_menu(level, None);
        let h = full_h.min(work.h);
        let gap = (8.0 * self.bar.scale).round() as i32;
        let x = p.x.clamp(work.x, (work.x + work.w - w).max(work.x));
        let y = (p.y - gap - h).clamp(work.y, (work.y + work.h - h).max(work.y));
        self.menus.push(MenuWin { level, area: menu::Area { x, y, w, h }, full_h, scroll: 0, hits, hover: None, fades: Default::default() });
        self.show_menu(0);
        self.ov[MENU0 as usize].set_visible(true);
        log(&format!("{level:?} menu at {x},{y} {w}x{h} over the button"));
    }

    fn menu_panel(&mut self, a: Act) {
        self.poke();
        self.open_panel(Some(Open::Act(a)));
    }

    fn build_panel(&mut self) {
        let t0 = Instant::now();
        self.build_panel_inner();
        let ms = t0.elapsed().as_millis();
        if ms > 30 {
            log(&format!("slow panel: {ms} ms"));
        } else if std::env::var_os("ARKVID_TIME_PANEL").is_some() {
            log(&format!("panel build {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0));
        }
    }

    fn build_panel_inner(&mut self) {
        let Some(open) = self.open else { return };
        let s = self.bar.scale;
        let side = self.side.clone();
        let speed = self.view.speed;
        let tracks = self.sub_tracks();
        let sid = self.mpv().get("sid").unwrap_or_default();
        let ab = (self.view.ab_a, self.view.ab_b);
        let fx_ok = export::fx_ready();
        let cfg = (self.cfg.export_mode, self.cfg.export_scale, self.cfg.export_fx && fx_ok);
        let cut_status = self.cutter.status.clone();
        let cut_last = self.cutter.last.is_some();
        let cut_busy = self.cutter.rx.is_some();
        let fmt_open = self.fmt_open;
        let cut_fmt = self.cut_fmt;
        let (conv_list, conv_sel) = self.conv_formats();
        let scaled = self.scaled_size();
        let subs_results: Vec<(String, String)> = self.subs.results.iter().map(|f| (f.name.clone(), f.lang.clone())).collect();
        let subs_status = self.subs.status.clone();
        let subs_query = self.subs.query.clone();
        let sub_delay = self.getf("sub-delay").unwrap_or(0.0);
        let st = self.cfg.sub.clone();
        let hsb = self.sub_hsb();
        let sub_edit = self.sub_edit;
        let edit_text = self.edit.clone().unwrap_or_default();
        // number fields away from their defaults (each gets a reset button on hover)
        let changed: Vec<Pw> = [0u8, 1, 2, 6, 7, 8, 9, 10].into_iter().filter(|&i| self.sub_changed(i)).map(Pw::SubNum).collect();
        let sub_scroll = self.sub_scroll;
        let scroll_max = self.sub_scroll_max.clone();
        let presets = self.cfg.filter_presets.clone();
        // hold to compare: which buttons work, their tooltips, the caption while held
        let ab_now = self.filter_now().unwrap_or_else(|| filters::all(&presets).into_iter().nth(filters::index_of(&presets, &self.side.filter).unwrap_or(0)).unwrap_or_else(|| filters::builtins().swap_remove(0)));
        let abt: Vec<(bool, String, String)> = (0..3u8).map(|n| {
            let from = self.ab_from(n);
            let (tip, cap) = filters::ab_text(n, &ab_now, from.as_ref(), self.video.is_some());
            (from.is_some(), tip, cap)
        }).collect();
        let ab_on = [abt[0].0, abt[1].0, abt[2].0];
        let ab_tips = [abt[0].1.clone(), abt[1].1.clone(), abt[2].1.clone()];
        let ab_held = self.ab_held;
        let ab_caption = ab_held.map(|h| abt[h as usize].2.clone()).unwrap_or_else(|| "Hold to see the video with:".into());
        let filter_changed: Vec<Pw> = (0..5u8).filter(|&i| self.filter_undo(i).is_some()).map(Pw::FilterNum).collect();
        let filter_scroll = self.filter_scroll;
        let preset_del = self.preset_del;
        let filter_max = self.filter_scroll_max.clone();
        let kernels_open = self.kernels_open;
        let kernel_first = self.kernel_first;
        let save = if self.filter_saved_at.is_some() { panel::SaveState::Done } else if self.filter_dirty() { panel::SaveState::On } else { panel::SaveState::Off };
        let weights_open = self.sub_weights_open;
        let weights = self.font_weights();
        // the font menu: every name, or the matches of what is typed; FONT_ROWS of them
        // shown from font_scroll
        let (font_rows, font_total, font_first) = if sub_edit == Some(Pw::SubFont) {
            let hits = gfonts::search(&self.gfonts, &edit_text, usize::MAX);
            let max = hits.len().saturating_sub(FONT_ROWS);
            self.font_scroll_max.set(max);
            let first = self.font_scroll.min(max);
            (hits.iter().enumerate().skip(first).take(FONT_ROWS).map(|(i, f)| (Pw::SubFontPick(i), f.name.clone(), f.name == self.cfg.sub.font)).collect::<Vec<_>>(), hits.len(), first)
        } else {
            (Vec::new(), 0, 0)
        };
        let edit = self.edit.clone();
        let style = self.bar.style.to_u8();
        let subkey_reason = self.subkey_reason.clone();
        let own_key = !self.cfg.opensubtitles_api_key.is_empty();
        // a portable copy can still be installed later, from Settings
        #[cfg(windows)]
        let can_install = !install::is_installed() && !install::running_installed();
        #[cfg(not(windows))]
        let can_install = false;
        let (width, build): (f32, Box<dyn Fn(&mut Ui)>) = match open {
            // the Mac note says Cmd and Option: wider
            Open::Act(Act::Speed) => (if cfg!(target_os = "macos") { 256.0 } else { 208.0 }, Box::new(move |ui: &mut Ui| {
                ui.header("Playback speed", None);
                let last = (SPEED_STOPS.len() - 1) as f32;
                ui.slider(Pw::SpeedSlider, "Speed", speed_stop(speed) as f32, 0.0, last, &format!("{speed:.2}\u{00D7}"), false);
                ui.note(concat!("Hold ", ctrl!(), " 2\u{00D7} \u{00B7} +Shift 4\u{00D7} \u{00B7} +", alt!(), " 8\u{00D7}"), gfx::S500);
            })),
            Open::ConfirmDelete(forever) => {
                let name = self.video.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                (360.0, Box::new(move |ui: &mut Ui| {
                    ui.header(if forever { "Delete this file for good?" } else if cfg!(target_os = "macos") { "Move this file to the Trash?" } else { "Move this file to the Recycle Bin?" }, None);
                    ui.note(&name, gfx::S300);
                    ui.note(if forever { "It cannot be brought back." } else if cfg!(target_os = "macos") { "You can put it back from the Trash." } else { "You can restore it from the Recycle Bin." }, gfx::S400);
                    ui.gap(8.0);
                    ui.buttons2((Pw::DeleteNo, "Cancel", false), (Pw::DeleteYes, "Delete", true));
                }))
            }
            Open::Rename => (360.0, Box::new(move |ui: &mut Ui| {
                ui.header("Rename", None);
                ui.field(Pw::RenameField, edit.as_deref().unwrap_or(""), "Name", true);
                ui.buttons2((Pw::RenameNo, "Cancel", false), (Pw::RenameYes, "Rename", true));
            })),
            Open::ConfirmRestore => (320.0, Box::new(move |ui: &mut Ui| {
                ui.header("Restore default settings?", None);
                ui.note("Every ArkVid setting goes back to its default.", gfx::S300);
                ui.note("Your own subtitle key stays.", gfx::S400);
                ui.gap(8.0);
                ui.buttons2((Pw::RestoreNo, "Cancel", false), (Pw::RestoreYes, "Restore", true));
            })),
            Open::SubKey => (360.0, Box::new(move |ui: &mut Ui| {
                ui.header("Subtitle key", None);
                ui.note(&subkey_reason, gfx::ROSE);
                let limit = subkey_reason.contains("limit");
                match (own_key, limit) {
                    (true, false) => ui.note("Check your key in ArkVid.ini, or paste a new one.", gfx::S300),
                    (true, true) => ui.note("Your key's limit resets in 24 hours, or paste another.", gfx::S300),
                    (false, _) => {
                        ui.note("ArkVid's shared key serves everyone. A free key", gfx::S300);
                        ui.note("of your own has its own daily limit.", gfx::S300);
                    }
                }
                ui.button(Pw::SubKeyGet, "Get A Free Key At OpenSubtitles.com", false);
                ui.field(Pw::SubKeyField, edit.as_deref().unwrap_or(""), concat!("Paste your API key (", ctrl!(), "+V)"), true);
                ui.buttons2((Pw::SubKeySave, "Save", true), (Pw::SubKeyLater, "Not Now", false));
            })),
            Open::Act(Act::Style) => (panel::STYLE_PANEL_W, Box::new(move |ui: &mut Ui| {
                ui.header("Bar style", None);
                for (i, l, r) in panel::STYLE_ROWS {
                    ui.item(Pw::BarStyle(i), l, r, style == i);
                }
                ui.note(concat!(ctrl!(), "+B switches styles too"), gfx::S500);
                ui.sep();
                ui.item(Pw::RestoreAsk, "Restore default settings", "", false);
                ui.item(Pw::CheckUpdates, "Check for updates", concat!("v", env!("CARGO_PKG_VERSION")), false);
                if can_install {
                    ui.item(Pw::Install, "Install ArkVid", "for your user", false);
                }
            })),
            Open::Act(Act::Snap) => (288.0, Box::new(move |ui: &mut Ui| {
                ui.header("Snapshot", None);
                ui.item(Pw::Snap(false), "Unfiltered (Actual) Frame", concat!(ctrl!(), "+I"), false);
                ui.item(Pw::Snap(true), "Filtered Onscreen Output", "", false);
            })),
            Open::Act(Act::Zoom) => (232.0, Box::new(move |ui: &mut Ui| {
                ui.header("Zoom", None);
                for (i, (k, l)) in ZOOMS.iter().enumerate() {
                    ui.item(Pw::Zoom(i as u8), l, "", side.zoom == *k);
                }
                ui.sep();
                ui.item(Pw::Zoom(99), "Fit window to video", "", false);
            })),
            Open::Act(Act::Sub) => (SUB_PANEL_W, Box::new(move |ui: &mut Ui| {
                // Two columns (the user's design, 2026-11-29): the right one holds the
                // look; the left one the ways to get subtitles, sync, and the list,
                // which scrolls and ends where the right column ends.
                let (l, r) = ((16.0, 16.0 + SUB_COL_W), (16.0 + SUB_COL_W + 24.0, 16.0 + 2.0 * SUB_COL_W + 24.0));
                let top = ui.d(SUB_TOP);
                ui.changed = changed.clone();
                let ed = |w: Pw| if sub_edit == Some(w) { Some(&*edit_text) } else { None };
                ui.y = top;
                ui.column(r.0, r.1);
                ui.label("Font");
                let font_r = ui.field_full(Pw::SubFont, &st.font, "\u{25BE}", ed(Pw::SubFont));
                ui.gap(8.0);
                ui.labels2("Size", "Weight");
                let size = substyle::fmt(st.size);
                let wname = weight_name(st.weight);
                let rs = ui.fields_row(&[(Pw::SubNum(0), &size, "pt", ed(Pw::SubNum(0)), true), (Pw::SubWeight, &wname, "\u{25BE}", None, false)]);
                ui.gap(8.0);
                ui.labels2("Leading", "Tracking");
                let (lead, track) = (substyle::fmt_n(st.leading, 4), substyle::fmt_n(st.tracking, 4));
                ui.fields_row(&[(Pw::SubNum(1), &lead, "%", ed(Pw::SubNum(1)), true), (Pw::SubNum(2), &track, "%", ed(Pw::SubNum(2)), true)]);
                ui.gap(8.0);
                ui.label("Colour");
                ui.colour_row(Pw::SubSwatch, st.color, Pw::SubHex, &st.hex(), ed(Pw::SubHex));
                let (hh, ss, bb) = hsb;
                let (hh, ss, bb) = (format!("{:.0}", hh), format!("{:.0}", ss), format!("{:.0}", bb));
                ui.fields_row(&[(Pw::SubNum(3), &hh, "\u{00B0} H", ed(Pw::SubNum(3)), true), (Pw::SubNum(4), &ss, "% S", ed(Pw::SubNum(4)), true), (Pw::SubNum(5), &bb, "% B", ed(Pw::SubNum(5)), true)]);
                ui.gap(8.0);
                let (stroke, opac, spread, dist) = (substyle::fmt(st.stroke), format!("{:.0}", st.shadow_opacity), substyle::fmt(st.shadow_spread), substyle::fmt(st.shadow_distance));
                ui.label("Stroke");
                ui.slider_row(Pw::SubSlider(0), st.stroke * 10.0, 0.0, substyle::STROKE.1 * 10.0, (Pw::SubNum(7), &stroke, "px", ed(Pw::SubNum(7))));
                ui.gap(8.0);
                ui.label("Shadow opacity");
                ui.slider_row(Pw::SubSlider(1), st.shadow_opacity, 0.0, 100.0, (Pw::SubNum(8), &opac, "%", ed(Pw::SubNum(8))));
                ui.gap(8.0);
                ui.label("Shadow spread");
                ui.slider_row(Pw::SubSlider(2), st.shadow_spread * 10.0, 0.0, substyle::SHADOW_SPREAD.1 * 10.0, (Pw::SubNum(9), &spread, "px", ed(Pw::SubNum(9))));
                ui.gap(8.0);
                ui.label("Shadow distance");
                ui.slider_row(Pw::SubSlider(3), st.shadow_distance * 10.0, 0.0, substyle::SHADOW_DISTANCE.1 * 10.0, (Pw::SubNum(10), &dist, "px", ed(Pw::SubNum(10))));
                ui.gap(8.0);
                ui.label("Elevation (up)");
                let elev = substyle::fmt(st.elevation);
                ui.slider_row(Pw::SubSlider(4), st.elevation, substyle::ELEVATION.0, substyle::ELEVATION.1, (Pw::SubNum(6), &elev, "px", ed(Pw::SubNum(6))));
                ui.gap(8.0);
                ui.toggle_row(Pw::SubOverride, "Override SRT formatting", st.override_srt);
                let bottom = ui.y - ui.tail;

                ui.y = top;
                ui.column(l.0, l.1);
                ui.label("Subtitles");
                ui.buttons2((Pw::SubLoadFile, "Load File\u{2026}", false), (Pw::SubSearch, "Find Online", true));
                // the user's own words, not the file's name (the user, 2026-12-16)
                ui.search_row(Pw::SubQuery, Pw::SubQueryGo, &subs_query, "Search online by name", ed(Pw::SubQuery));
                ui.gap(8.0);
                // sync: the subtitles' delay, 50 ms a step (also < and >); the user asked
                // for the words: which way each button moves them
                let ms = (sub_delay * 1000.0).round();
                let now = if ms == 0.0 { "Sync: on time".to_string() } else if ms > 0.0 { format!("Sync: subtitles {ms:.0} ms later") } else { format!("Sync: subtitles {:.0} ms earlier", -ms) };
                ui.label(&now);
                ui.buttons2((Pw::SubSyncMinus, "Earlier 50 ms", false), (Pw::SubSyncPlus, "Later 50 ms", false));
                ui.gap(8.0);
                let mut rows: Vec<(Pw, String, String, bool)> = vec![(Pw::SubOff, "Off".into(), String::new(), sid == "no" || sid.is_empty())];
                for (id, name, ext) in &tracks {
                    rows.push((Pw::SubTrack(*id), name.clone(), if *ext { "file" } else { "embedded" }.into(), sid == id.to_string()));
                }
                for (i, (name, lang)) in subs_results.iter().enumerate() {
                    let tag = if lang.is_empty() { "OpenSubtitles".to_string() } else { format!("OpenSubtitles \u{00B7} {lang}") };
                    rows.push((Pw::SubResult(i), name.clone(), tag, false));
                }
                if !subs_status.is_empty() {
                    rows.push((Pw::Menu(u16::MAX - 1), subs_status.clone(), String::new(), false));
                }
                scroll_max.set(ui.list(&rows, sub_scroll, bottom));
                ui.y = bottom;
                ui.tail = 0.0;

                // menus last: they draw over the controls and win the clicks
                if weights_open {
                    let rows: Vec<(Pw, String, bool)> = weights.iter().map(|&w| (Pw::SubWeightPick(w), weight_name(w), w == st.weight)).collect();
                    ui.dropdown(rs[1], &rows);
                } else if sub_edit == Some(Pw::SubFont) {
                    ui.dropdown_scrolled(font_r, &font_rows, font_total, font_first);
                }
            })),
            Open::Act(Act::Cut) => (296.0, Box::new(move |ui: &mut Ui| {
                ui.header("Loop Cutter", None);
                match ab {
                    (Some(a), Some(b)) => ui.note(&format!("A {}  \u{2192}  B {}  ({:.1} s)", gfx::fmt_time(a), gfx::fmt_time(b), b - a), gfx::S300),
                    _ => ui.note("Set A and B with the A-B button first (L).", gfx::ROSE),
                }
                ui.note("Cut", gfx::S500);
                // effects on: Lossless is off, and the cut is Smart Cut
                let mode = if cfg.2 { 1 } else { cfg.0 };
                ui.chips_off(&[Pw::CutMode(0), Pw::CutMode(1)], &["Lossless", "Smart Cut"], Some(mode as usize), if cfg.2 { &[0] } else { &[] });
                let hint = if cfg.2 {
                    "Color correction, filters and HDR fixer settings will be applied to the exported output."
                } else if mode == 0 {
                    "No re-encode; cuts land on keyframes."
                } else {
                    "Cuts land on exact frames."
                };
                ui.note_wrap(hint, gfx::S400);
                scale_rows(ui, cfg.1, &scaled);
                if cfg.1 != 100 {
                    ui.note("Scaled clips are re-encoded.", gfx::S400);
                }
                fx_row(ui, fx_ok, cfg.2);
                let mut menu = None;
                if mode == 1 {
                    let r = ui.combo_go(Pw::CutFormat, export::Mode::label(cut_fmt), Pw::CutExport, if cut_busy { "Cancel" } else { "Export" }, false);
                    if fmt_open == Some(Pw::CutFormat) {
                        menu = Some(r);
                    }
                } else if cut_busy {
                    ui.button(Pw::CutExport, "Cancel", false);
                } else {
                    ui.button(Pw::CutExport, "Export Clip", true);
                }
                if !cut_status.is_empty() {
                    ui.note_wrap(&cut_status, gfx::S400);
                }
                if cut_last {
                    ui.button(Pw::CutReveal, "Show In Folder", false);
                }
                if let Some(r) = menu {
                    let rows: Vec<(Pw, String, bool)> = (0..5u8).map(|i| (Pw::CutFormatPick(i), export::Mode::label(i).to_string(), i == cut_fmt)).collect();
                    ui.dropdown(r, &rows);
                }
            })),
            Open::Act(Act::Convert) => (296.0, Box::new(move |ui: &mut Ui| {
                ui.header("Quick Convert", None);
                scale_rows(ui, cfg.1, &scaled);
                fx_row(ui, fx_ok, cfg.2);
                if cfg.2 {
                    ui.note_wrap("Color correction, filters and HDR fixer settings will be applied to the exported output.", gfx::S400);
                    ui.gap(8.0);
                }
                let r = ui.combo_go(Pw::ConvFormat, export::Mode::label(conv_sel), Pw::ConvExport, if cut_busy { "Cancel" } else { "Export" }, false);
                if !cut_status.is_empty() {
                    ui.note_wrap(&cut_status, gfx::S400);
                }
                if cut_last {
                    ui.button(Pw::CutReveal, "Show In Folder", false);
                }
                if fmt_open == Some(Pw::ConvFormat) {
                    let rows: Vec<(Pw, String, bool)> = conv_list.iter().map(|&i| (Pw::ConvFormatPick(i), export::Mode::label(i).to_string(), i == conv_sel)).collect();
                    ui.dropdown(r, &rows);
                }
            })),
            Open::Act(Act::Color) => (296.0, Box::new(move |ui: &mut Ui| {
                let c = &side.color;
                ui.header("Colour Correction", Some((Pw::ColorOn, c.on)));
                let vals = [c.brightness, c.contrast, c.saturation, c.gamma, c.temperature, c.shadows, c.mids, c.highlights];
                for (i, name) in COLOR_NAMES.iter().enumerate() {
                    ui.slider(Pw::ColorSlider(i as u8), name, vals[i] as f32, -100.0, 100.0, &format!("{:+}", vals[i]), true);
                }
                let lut = Path::new(&c.lut).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "No LUT".into());
                ui.note(&format!("LUT: {lut}"), gfx::S400);
                ui.buttons2((Pw::ColorLut, "Load LUT\u{2026}", false), (Pw::ColorLutClear, "Clear LUT", false));
                ui.button(Pw::ColorReset, "Reset", false);
            })),
            Open::Act(Act::Filter) => (panel::FILTER_PANEL_W, Box::new(move |ui: &mut Ui| {
                // ArkImage's Filters tab (2026-12-01): the preset list at the left, the
                // selected preset's fields at the right; built-in presets are locked
                let f = &side.filter;
                ui.header("Filters", Some((Pw::FilterOn, f.on)));
                let top = ui.y;
                let sel = filters::index_of(&presets, f);
                let locked = sel.is_none_or(filters::is_builtin);
                let ed = |w: Pw| if sub_edit == Some(w) { Some(&*edit_text) } else { None };
                let lx = (16.0, 16.0 + panel::FILTER_LIST_W);
                // the fields column starts with the preset name and Save (the user, 2026-12-01)
                let name = sel.map(|i| if i < filters::builtin_count() { filters::builtins()[i].name.clone() } else { presets[i - filters::builtin_count()].name.clone() }).unwrap_or_default();
                ui.column(lx.1 + 24.0, lx.1 + 24.0 + panel::FILTER_FIELDS_W);
                ui.name_save_row("Preset name", &name, ed(Pw::FilterRename), locked, save);
                ui.dim = locked;
                ui.changed = filter_changed.clone();
                let kr = ui.field_combo("Kernel", Pw::FilterKernel, filters::KERNELS[f.kernel as usize]);
                let fields: [(&str, f32, f32, f32, String, &str); 5] = [
                    ("Halo prevention", f.halo as f32, 0.0, filters::HALO_MAX as f32, f.halo.to_string(), "%"),
                    ("Sharpening", f.amount as f32, 0.0, filters::AMOUNT_MAX as f32, format!("{:.2}", f.amount as f32 / 100.0), ""),
                    ("Radius", f.radius as f32, filters::RADIUS_MIN as f32, filters::RADIUS_MAX as f32, format!("{:.2}", f.radius as f32 / 100.0), "px"),
                    ("Threshold", f.threshold as f32, 0.0, filters::THRESHOLD_MAX as f32, f.threshold.to_string(), ""),
                    ("Grain smoothing", f.grain as f32, 0.0, filters::GRAIN_MAX as f32, f.grain.to_string(), ""),
                ];
                for (i, (label, v, lo, hi, shown, unit)) in fields.iter().enumerate() {
                    let id = Pw::FilterNum(i as u8);
                    ui.field_slider(label, Pw::FilterSlider(i as u8), *v, *lo, *hi, (id, shown, unit, ed(id)));
                }
                ui.dim = false;
                ui.gap(4.0);
                ui.ab_row(&ab_caption, ab_held.is_some(), ab_on, ab_held, &ab_tips);
                for n in FILTER_NOTES {
                    ui.note_wrap(n, gfx::S500);
                }
                ui.gap(8.0);
                let bottom = ui.y - ui.d(8.0);

                ui.y = top;
                ui.column(lx.0, lx.1);
                ui.button(Pw::FilterNew, "New Preset", false);
                ui.gap(4.0);
                let all = filters::all(&presets);
                let nb = filters::builtin_count();
                let mut rows = vec![panel::PresetRow::Header("Built-in")];
                for (i, p) in all.iter().enumerate() {
                    if i == nb {
                        rows.push(panel::PresetRow::Header("Yours"));
                    }
                    rows.push(panel::PresetRow::Preset(i, &p.name, i < nb, sel == Some(i), None));
                }
                ui.del_ask = preset_del;
                filter_max.set(ui.preset_list(&rows, filter_scroll, bottom));
                ui.y = bottom;
                ui.tail = 0.0;

                // the kernel menu last: it draws over the fields and wins the clicks
                if kernels_open && !locked {
                    let n = filters::KERNELS.len() - 1;
                    let rows: Vec<(Pw, String, bool)> = (1..=n).skip(kernel_first).take(KERNEL_ROWS).map(|k| (Pw::FilterKernelPick(k as u8), filters::KERNELS[k].to_string(), k == f.kernel as usize)).collect();
                    ui.dropdown_scrolled(kr, &rows, n, kernel_first);
                }
            })),
            Open::Act(Act::Markers) => (296.0, Box::new(move |ui: &mut Ui| {
                ui.header("Markers", None);
                if side.markers.is_empty() {
                    ui.note("No markers yet. Add one with the button beside", gfx::S400);
                    ui.note("this one, or press K.", gfx::S400);
                }
                for (i, m) in side.markers.iter().enumerate() {
                    let label = if m.name.is_empty() { format!("Marker {}", i + 1) } else { m.name.clone() };
                    ui.item_x(Pw::MarkerJump(i), Pw::MarkerRemove(i), &label, &gfx::fmt_time(m.t));
                }
            })),
            Open::Marker(i) => (264.0, Box::new(move |ui: &mut Ui| {
                let t = side.markers.get(i).map(|m| m.t).unwrap_or(0.0);
                ui.header(&format!("Marker at {}", gfx::fmt_time(t)), None);
                ui.field(Pw::MarkerName, edit.as_deref().unwrap_or(""), "Name (optional)", edit.is_some());
                ui.buttons2((Pw::MarkerSave, "Save", true), (Pw::MarkerDelete, "Delete", false));
            })),
            Open::Act(_) => return,
        };
        panel::set_fades(self.pfades.now());
        if let Some(e) = &self.edit {
            panel::set_edit(e.anchor(), e.caret());
        }
        let (pm, hits) = panel::render(width, panel::PANEL_AIR, s, self.phover, &mut self.bar.fonts, &mut self.bar.icons, |ui| build(ui));
        // test hook: the panel's own picture (screen captures can be covered by other windows)
        if let Some(f) = std::env::var_os("ARKVID_DUMP_PANEL") {
            let _ = pm.save_png(f);
        }
        // anchor above the button (or marker), inside the window
        let anchor = match open {
            Open::Act(a) => self.bar.rect_of(a),
            Open::Marker(i) => self.bar.rect_of(Act::Marker(i)),
            Open::SubKey => self.bar.rect_of(Act::Sub),
            Open::ConfirmRestore => self.bar.rect_of(Act::Style),
            Open::ConfirmDelete(_) | Open::Rename => None,
        };
        // above the bar's content, not above Glass's fade
        let bar_top = self.size.1 as f32 - self.bar.height_px() as f32 + self.bar.content_top_px();
        let cx = anchor.map(|r| r.left() + r.width() / 2.0).unwrap_or(self.size.0 as f32 / 2.0);
        let (pw, ph) = (pm.width() as f32, pm.height() as f32);
        let x = (cx - pw / 2.0).clamp(8.0 * s, (self.size.0 as f32 - pw - 8.0 * s).max(8.0 * s));
        let y = (bar_top - ph - 8.0 * s).max(8.0 * s);
        let o = &mut self.ov[PANEL as usize];
        o.set_visible(true);
        o.present(pm.data(), pw as i32, ph as i32, x.round() as i32, y.round() as i32, 255);
        if std::env::var_os("ARKVID_HITS").is_some() {
            let (px, py) = (x.round(), y.round());
            let list: Vec<String> = hits.iter().map(|h| format!("{:?}@{},{}", h.w, (px + h.r.left() + h.r.width() / 2.0).round(), (py + h.r.top() + h.r.height() / 2.0).round())).collect();
            log(&format!("panel {open:?} at {px},{py} {pw}x{ph}: {}", list.join(" ")));
        }
        self.phits = hits;
        self.pdirty = false;
    }

    /// The subtitle style's number fields: 0 size, 1 leading, 2 tracking, 3 hue,
    /// 4 saturation, 5 brightness.
    /// Del or Shift+Del: pause, then ask before deleting the playing file.
    /// Keep a handle on the loaded file that shares reading and writing but not deleting:
    /// Explorer and other programs then cannot delete, move or rename it ("open in
    /// ArkVid"). It follows `video`; a stop, the next file or a quit lets go.
    fn hold_video(&mut self) {
        if self.held.as_ref().map(|h| &h.0) == self.video.as_ref() {
            return;
        }
        if let Some((old, _)) = self.held.take() {
            log(&format!("let go of {}", old.display()));
        }
        let Some(p) = self.video.clone() else { return };
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE
            match std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(&p) {
                Ok(f) => {
                    log(&format!("holding {}", p.display()));
                    self.held = Some((p, f));
                }
                Err(e) => log(&format!("cannot hold {}: {e}", p.display())),
            }
        }
        // macOS: an open file can always be deleted, so the file gets Finder's Locked
        // flag while it is loaded (filelock.rs, the user's choice)
        #[cfg(target_os = "macos")]
        match filelock::Lock::take(&p) {
            Ok(l) => {
                log(&format!("holding {}", p.display()));
                self.held = Some((p, l));
            }
            Err(e) => log(&format!("cannot hold {}: {e}", p.display())),
        }
    }

    /// The Rename panel for the playing file, its name without the extension selected
    /// (ArkImage's Rename).
    fn ask_rename(&mut self) {
        let Some(p) = self.video.clone() else { return };
        if self.pip.is_some() {
            return;
        }
        self.close_menu();
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.open_panel(Some(Open::Rename));
        self.edit = Some(Edit::all(rename::split_ext(&name).0));
        self.poke();
    }

    /// The panel field being typed in.
    fn text_field(&self) -> Option<Pw> {
        self.edit.as_ref()?;
        self.sub_edit.or(match self.open {
            Some(Open::Rename) => Some(Pw::RenameField),
            Some(Open::SubKey) => Some(Pw::SubKeyField),
            Some(Open::Marker(_)) => Some(Pw::MarkerName),
            _ => None,
        })
    }

    /// Text typed or pasted into the field in edit, in place of its selection. Rename takes
    /// only what a file name can hold, 255 units with its extension; numbers take digits, a
    /// dot and a minus; the colour field hex digits.
    fn edit_type(&mut self, s: &str) {
        let Some(w) = self.text_field() else { return };
        let ext = self.video.as_ref().and_then(|v| v.file_name()).map(|n| rename::split_ext(&n.to_string_lossy()).1.encode_utf16().count()).unwrap_or(0);
        let ok = move |c: char| match w {
            Pw::RenameField => rename::allowed(c),
            Pw::SubHex => c.is_ascii_hexdigit() || c == '#',
            Pw::SubNum(_) | Pw::FilterNum(_) => c.is_ascii_digit() || c == '.' || c == '-',
            _ => true,
        };
        let fits = move |t: &str| match w {
            Pw::RenameField => t.encode_utf16().count() + ext <= 255,
            Pw::SubKeyField => t.chars().count() <= 128,
            Pw::SubQuery => t.chars().count() <= 120,
            _ => t.chars().count() <= 48,
        };
        let Some(e) = &mut self.edit else { return };
        if e.insert(s, ok, fits) {
            self.text_changed();
        }
    }

    /// The text in edit changed: the font matches start from the top again.
    fn text_changed(&mut self) {
        self.font_scroll = 0;
        self.pdirty = true;
    }

    /// Cut, copy, paste and the rest, from the field's right-click menu or a shortcut.
    fn text_act(&mut self, item: menu::Item) {
        use menu::Item as I;
        let Some(e) = &mut self.edit else { return };
        let changed = match item {
            I::TextUndo => e.undo(),
            I::TextCut | I::TextCopy => {
                if e.selected().is_empty() || !copy_text(e.selected(), self.hwnd) {
                    return;
                }
                item == I::TextCut && e.delete(Step::Char, false)
            }
            I::TextPaste => {
                // one line: a field has no second
                if let Some(t) = pasted_text() {
                    self.edit_type(t.trim().lines().next().unwrap_or(""));
                }
                return;
            }
            I::TextDelete => !e.selected().is_empty() && e.delete(Step::Char, true),
            I::TextAll => {
                e.select_all();
                false
            }
            _ => false,
        };
        if changed {
            self.text_changed();
        }
        self.pdirty = true;
    }

    /// The rows of the text menu with nothing to work on.
    fn text_off(&self) -> Vec<menu::Item> {
        use menu::Item as I;
        let Some(e) = &self.edit else { return Vec::new() };
        let mut off = Vec::new();
        if !e.can_undo() {
            off.push(I::TextUndo);
        }
        if e.selected().is_empty() {
            off.extend([I::TextCut, I::TextCopy, I::TextDelete]);
        }
        if pasted_text().is_none_or(|t| t.trim().is_empty()) {
            off.push(I::TextPaste);
        }
        if e.selected().len() == e.len() {
            off.push(I::TextAll);
        }
        off
    }

    /// A key for the field in edit: caret, selection, clipboard, undo and typing. Returns
    /// whether it was one (Enter, Esc and Tab are the panel's).
    fn text_key(&mut self, key: &Key) -> bool {
        use menu::Item as I;
        let mac = cfg!(target_os = "macos");
        let m = self.mods;
        let (shift, ctrl) = (m.shift_key(), m.control_key() || m.super_key());
        let Some(e) = &mut self.edit else { return false };
        // the Mac: Option steps words, Cmd goes to the ends
        let step = if mac && m.super_key() {
            Step::Line
        } else if if mac { m.alt_key() } else { m.control_key() } {
            Step::Word
        } else {
            Step::Char
        };
        let changed = match key {
            Key::Named(k @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                e.go(step, *k == NamedKey::ArrowRight, shift);
                false
            }
            Key::Named(k @ (NamedKey::Home | NamedKey::End)) => {
                e.go(Step::Line, *k == NamedKey::End, shift);
                false
            }
            Key::Named(NamedKey::Backspace) => e.delete(step, false),
            Key::Named(NamedKey::Delete) if shift && !mac => return self.text_shortcut(I::TextCut),
            Key::Named(NamedKey::Delete) => e.delete(step, true),
            Key::Named(NamedKey::Insert) if shift => return self.text_shortcut(I::TextPaste),
            Key::Named(NamedKey::Insert) if ctrl => return self.text_shortcut(I::TextCopy),
            Key::Named(NamedKey::Space) => {
                self.edit_type(" ");
                return true;
            }
            // AltGr is Ctrl+Alt on Windows: it types
            Key::Character(c) if !ctrl || (!mac && m.alt_key()) => {
                self.edit_type(&c.clone());
                return true;
            }
            Key::Character(c) => match c.to_lowercase().as_str() {
                "a" => return self.text_shortcut(I::TextAll),
                "c" => return self.text_shortcut(I::TextCopy),
                "x" => return self.text_shortcut(I::TextCut),
                "v" => return self.text_shortcut(I::TextPaste),
                "z" if shift => e.redo(),
                "z" => return self.text_shortcut(I::TextUndo),
                "y" => e.redo(),
                _ => return false,
            },
            _ => return false,
        };
        if changed {
            self.text_changed();
        }
        self.pdirty = true;
        true
    }

    fn text_shortcut(&mut self, item: menu::Item) -> bool {
        self.text_act(item);
        true
    }

    /// A press on the field in edit at panel x: the caret goes there (Shift selects up to
    /// it), a second press selects the word, a third everything. A number or a colour is
    /// one word.
    fn text_press(&mut self, w: Pw, x: f32) {
        let now = Instant::now();
        let n = match self.text_click {
            Some((t, at, n)) if now - t < Duration::from_millis(400) && (x - at).abs() < 4.0 * self.bar.scale => n + 1,
            _ => 1,
        };
        self.text_click = Some((now, x, n));
        let shift = self.mods.shift_key();
        // a press on a panel leaves the window as it was: a field needs the keyboard
        if let Some(win) = self.window.as_ref().filter(|w| !w.has_focus() && std::env::var_os("ARKVID_TEST_NOACTIVATE").is_none()) {
            win.focus_window();
        }
        let at = panel::edit_at(x, false);
        let Some(e) = &mut self.edit else { return };
        let one = matches!(w, Pw::SubNum(_) | Pw::FilterNum(_) | Pw::SubHex);
        match n {
            1 => {
                e.place(at, shift);
                self.text_drag = true;
            }
            2 if !one => e.select_word(at),
            _ => e.select_all(),
        }
        self.pdirty = true;
    }

    /// The right-click menu of the text field `w`: Undo, Cut, Copy, Paste, Delete, Select
    /// all. A field not in edit yet goes into it first, its text selected.
    fn text_menu(&mut self, w: Pw, x: f32, y: f32) {
        if self.text_field() != Some(w) {
            match w {
                Pw::SubNum(i) => {
                    self.sub_edit = Some(w);
                    self.edit = Some(Edit::all(substyle::fmt_n(self.sub_num(i).round_to(i), 4)));
                }
                _ => self.panel_click(w, 0.0),
            }
        } else if let Some(e) = &mut self.edit {
            // a press outside the selection moves the caret; inside, the selection stays
            let (at, (a, b)) = (panel::edit_at(x, false), e.range());
            if a == b || at < a || at > b {
                e.place(at, false);
            }
        }
        self.pdirty = true;
        if self.edit.is_none() {
            return;
        }
        let (ox, oy) = (self.ov[PANEL as usize].x, self.ov[PANEL as usize].y);
        let p = self.menu_point(ox + x as i32, oy + y as i32);
        let work = self.menu_work(p.x, p.y);
        let (_, mw, full_h, hits) = self.draw_menu(menu::Level::Text, None);
        let h = full_h.min(work.h);
        let (mx, my) = menu::place_at_cursor(p.x, p.y, mw, h, work);
        self.menus.push(MenuWin { level: menu::Level::Text, area: menu::Area { x: mx, y: my, w: mw, h }, full_h, scroll: 0, hits, hover: None, fades: Default::default() });
        self.show_menu(0);
        self.ov[MENU0 as usize].set_visible(true);
        log(&format!("text menu for {w:?} at {mx},{my} {mw}x{h}"));
    }

    /// Rename the playing file. It plays on: the player lets go of its lock, the file and
    /// its own subtitles take the new name, and the settings, the playlist and the title
    /// follow. With no name typed, Rename does nothing.
    fn rename_save(&mut self) {
        let Some(old) = self.video.clone() else { return };
        let typed = self.edit.clone().unwrap_or_default();
        // what a name can't hold goes here too, whatever way the text came in
        let stem_new = typed.chars().filter(|c| rename::allowed(*c)).collect::<String>().trim().to_string();
        if stem_new.is_empty() {
            return;
        }
        self.edit = None;
        self.open_panel(None);
        let name = old.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // as it was: nothing to do
        if stem_new == rename::split_ext(&name).0 {
            return;
        }
        self.save_side();
        // the settings file's name comes from the full path as the system spells it, and on
        // Windows a path that is gone is spelled another way: read it while the file exists
        let from = sidecar::fallback(&old);
        // the lock stops every rename, ArkVid's own too
        self.held = None;
        match rename::rename(&old, &stem_new) {
            Ok(new) => {
                let subs = rename::subtitles_follow(&old, &new);
                log(&format!("rename {} to {} ({} subtitles)", old.display(), new.display(), subs.len()));
                let (o, n) = (old.to_string_lossy().into_owned(), new.to_string_lossy().into_owned());
                for e in self.pl.items.iter_mut().filter(|e| e.path == o) {
                    *e = playlist::Entry { dur: e.dur, ..playlist::Entry::new(&n) };
                }
                // this video's settings move to the new name's file
                let to = sidecar::fallback(&new);
                if from != to && from.exists() {
                    let _ = std::fs::rename(&from, &to);
                }
                self.side_path = to;
                self.video = Some(new.clone());
                self.ddirty = true;
                let title = new.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if let Some(w) = &self.window {
                    w.set_title(&format!("{title} - {}", *APP_TITLE));
                }
                self.osd(format!("Renamed to {title}"), false);
            }
            Err(e) => {
                log(&format!("rename {} failed: {e}", old.display()));
                self.osd(errors::plain("Rename failed", &e.to_string()), false);
            }
        }
        // the lock comes back on the file as it is named now
        self.hold_video();
    }

    /// The playing file, selected in Finder (Explorer on Windows).
    fn reveal_playing(&mut self) {
        let Some(p) = self.video.clone() else { return };
        self.close_menu();
        log(&format!("show in folder: {}", p.display()));
        // test hook: a test never puts Finder or Explorer in front of the user
        if std::env::var_os("ARKVID_TEST_NO_REVEAL").is_none() {
            overlay_win::reveal(&p.to_string_lossy());
        }
    }

    fn ask_delete(&mut self, forever: bool) {
        if self.video.is_none() || self.pip.is_some() {
            return;
        }
        self.close_menu();
        self.set("pause", "yes");
        self.open_panel(Some(Open::ConfirmDelete(forever)));
    }

    /// Delete the playing file (to the bin, or for good) with its sidecar. The player
    /// lets go of it first: the next file plays, or playback stops. A thread retries for
    /// 3 s while Windows still holds the file open.
    fn delete_playing(&mut self, forever: bool) {
        let Some(path) = self.video.clone() else { return };
        // ArkVid's own Delete: let go of the file first
        self.held = None;
        let p = path.to_string_lossy().to_string();
        let side = sidecar::fallback(&path);
        let idx = self.pl.items.iter().position(|e| e.path == p);
        let has_next = self.pl.next().is_some_and(|n| n.path != p);
        if has_next {
            let e = self.pl.advance();
            self.play_entry(e);
        } else {
            self.cmd(&["stop"]);
            self.video = None;
            self.pl.now = None;
        }
        if let Some(i) = idx {
            self.pl.sel = [i].into_iter().collect();
            self.pl.remove_selected();
            self.sync_next();
        }
        self.side_saved = None;
        self.ddirty = true;
        log(&format!("delete {} ({})", p, if forever { "for good" } else { "to the bin" }));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let gone = |f: &Path| -> Result<(), String> {
                if !f.exists() {
                    return Ok(());
                }
                if forever {
                    std::fs::remove_file(f).map_err(|e| e.to_string())
                } else {
                    overlay_win::trash(&f.to_string_lossy())
                }
            };
            let mut r = Err(String::new());
            for _ in 0..30 {
                r = gone(&path);
                if r.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if r.is_ok() {
                let _ = gone(&side);
            }
            log(&format!("delete result: {r:?}"));
            let _ = proxy.send_event(UserEv::Deleted(p, forever, r));
        });
    }

    /// Every app setting back to its default (Config::restored), applied at once.
    /// Once a second: when another window saved the settings file, take its bar style
    /// and subtitle look at once (the user's choice: those two follow live). Other
    /// settings stay as this window has them until it starts again.
    fn settings_follow(&mut self) {
        if self.cfg_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.cfg_check = Instant::now();
        let ini = self.cfg.dir.join(config::INI);
        let Ok(m) = std::fs::metadata(&ini).and_then(|m| m.modified()) else { return };
        if self.cfg_mtime == Some(m) {
            return;
        }
        self.cfg_mtime = Some(m);
        let disk = config::Config::read(&self.cfg.dir);
        let (d, base) = (disk.values(), self.cfg.base_values());
        let differs = |k: &str| d.get(k) != base.get(k);
        if differs("bar_style") {
            self.cfg.bar_style = disk.bar_style;
            self.cfg.adopt(&disk, &["bar_style"]);
            let st = Style::from_u8(disk.bar_style);
            match self.pip.as_mut() {
                Some(back) => back.style = st,
                None => {
                    self.bar.style = st;
                    self.place_bar(true);
                    self.pdirty = true;
                }
            }
            log(&format!("settings: bar style {} from another window", disk.bar_style));
        }
        // which window takes the next file is one answer for all of them
        if differs("multi_instance") {
            self.cfg.multi_instance = disk.multi_instance;
            self.cfg.adopt(&disk, &["multi_instance"]);
            log(&format!("settings: multi-instance {} from another window", disk.multi_instance));
        }
        let sub_keys: Vec<String> = config::parse(&substyle::SubStyle::default().ini()).into_keys().collect();
        if sub_keys.iter().any(|k| differs(k)) {
            self.cfg.sub = disk.sub.clone();
            let keys: Vec<&str> = sub_keys.iter().map(String::as_str).collect();
            self.cfg.adopt(&disk, &keys);
            self.sub_hsb = None;
            self.sub_size_follow();
            self.apply_sub_style();
            self.sub_override_follow();
            self.pdirty = true;
            log("settings: subtitle look from another window");
        }
        // presets are shared: another window's new, changed or deleted preset shows here,
        // and this file follows its preset's new values
        if differs("filter_presets") {
            self.cfg.filter_presets = disk.filter_presets.clone();
            self.cfg.keep_presets();
            self.cfg.adopt(&disk, &["filter_presets"]);
            self.filter_follow_preset();
            self.pdirty = true;
            log("settings: filter presets from another window");
        }
    }

    /// The file uses preset `i` (among all presets), with the filter on.
    fn filter_select(&mut self, i: usize) {
        let Some(p) = filters::all(&self.cfg.filter_presets).into_iter().nth(i) else { return };
        self.side.filter = p.to_filter(true);
        self.apply_shaders();
        self.save_side();
        self.pdirty = true;
    }

    /// The selected preset's place among the user's own, when it is one.
    fn filter_user(&self) -> Option<usize> {
        filters::index_of(&self.cfg.filter_presets, &self.side.filter)?.checked_sub(filters::builtin_count())
    }

    /// Set field `i` of the selected user preset (0 halo, 1 amount, 2 radius, 3 threshold,
    /// 4 grain, 5 kernel), in stored units; the file follows. A built-in stays as it is.
    fn filter_set(&mut self, i: u8, v: i64) {
        let Some(u) = self.filter_user() else { return };
        let from = self.cfg.filter_presets[u].clone();
        let p = &mut self.cfg.filter_presets[u];
        match i {
            0 => p.halo = v.clamp(0, filters::HALO_MAX as i64) as u8,
            1 => p.amount = v.clamp(0, filters::AMOUNT_MAX as i64) as u16,
            2 => p.radius = v.clamp(filters::RADIUS_MIN as i64, filters::RADIUS_MAX as i64) as u16,
            3 => p.threshold = v.clamp(0, filters::THRESHOLD_MAX as i64) as u8,
            4 => p.grain = v.clamp(0, filters::GRAIN_MAX as i64) as u8,
            _ => p.kernel = v.clamp(1, filters::KERNELS.len() as i64 - 1) as u8,
        }
        self.side.filter = p.to_filter(true);
        self.apply_shaders();
        if i == 5 {
            self.save_side();
        }
        // a drag counts once, at its release
        if self.slide_from.is_none() {
            self.ab_note(from);
        }
        self.pdirty = true;
    }

    /// The selected user preset as it is now.
    fn filter_now(&self) -> Option<filters::Preset> {
        self.filter_user().map(|u| self.cfg.filter_presets[u].clone())
    }

    /// Record an edit of the selected preset: `from` is the preset before it.
    fn ab_note(&mut self, from: filters::Preset) {
        let Some(now) = self.filter_now() else { return };
        if now == from || now.name != from.name {
            return;
        }
        if now.kernel != from.kernel {
            self.ab_kernel = Some(from);
        } else {
            self.ab_value = Some(from);
        }
    }

    /// What compare button `n` shows: 0 No Filter; 1 and 2 the selected preset before
    /// its last kernel or value change. None: the button is off.
    fn ab_from(&self, n: u8) -> Option<filters::Preset> {
        self.video.as_ref()?;
        let now = self.filter_now();
        let same = |p: &Option<filters::Preset>| p.clone().filter(|p| now.as_ref().is_some_and(|n| n.name == p.name));
        match n {
            0 => Some(filters::builtins().swap_remove(0)),
            1 => same(&self.ab_kernel),
            _ => same(&self.ab_value),
        }
    }

    /// Press (Some) or release (None) of a compare button.
    fn ab_press(&mut self, n: Option<u8>) {
        let p = n.and_then(|n| self.ab_from(n));
        if p.is_none() && self.ab_hold.is_none() {
            return;
        }
        self.ab_held = if p.is_some() { n } else { None };
        self.ab_hold = p.map(|p| p.to_filter(true));
        log(&format!("compare {:?}", self.ab_held));
        self.apply_shaders();
        self.pdirty = true;
    }

    /// The value field `i` had when the panel opened, if it differs now (the undo
    /// button's value). Only on the same preset, by place and name.
    fn filter_undo(&self, i: u8) -> Option<i64> {
        let u = self.filter_user()?;
        let (now, was) = (self.cfg.filter_presets.get(u)?, self.filter_snap.get(u)?);
        let v = was.field(i);
        (was.name == now.name && v != now.field(i)).then_some(v)
    }

    /// Unsaved preset changes: values or a name since the last save, or a name being typed.
    fn filter_dirty(&self) -> bool {
        let typed = self.sub_edit == Some(Pw::FilterRename) && self.edit.as_deref().map(filters::clean).is_some_and(|t| !t.is_empty() && t != self.side.filter.preset);
        self.filter_user().is_some() && (typed || self.cfg.presets_changed())
    }

    /// Save a new or deleted preset at once. Unsaved edits of another preset go with it.
    fn filter_save_now(&mut self) {
        self.cfg.keep_presets();
        self.cfg.save();
    }

    /// Start typing a new name for the selected user preset, its name selected.
    fn filter_rename_start(&mut self) {
        if self.filter_user().is_none() {
            return;
        }
        self.sub_edit = Some(Pw::FilterRename);
        self.edit = Some(Edit::all(self.side.filter.preset.clone()));
        self.pdirty = true;
    }

    /// Rename the selected user preset; an empty or taken name keeps the old one.
    fn filter_rename(&mut self, t: &str) {
        let Some(u) = self.filter_user() else { return };
        let name = filters::clean(t);
        if name.is_empty() || filters::all(&self.cfg.filter_presets).iter().enumerate().any(|(j, p)| p.name == name && j != filters::builtin_count() + u) {
            return;
        }
        self.cfg.filter_presets[u].name = name.clone();
        self.side.filter.preset = name;
        self.save_side();
    }

    /// The file's filter takes its preset's current values, when the preset exists.
    fn filter_follow_preset(&mut self) {
        let f = &self.side.filter;
        let Some(i) = filters::index_of(&self.cfg.filter_presets, f) else { return };
        let p = filters::all(&self.cfg.filter_presets).swap_remove(i);
        let nf = p.to_filter(f.on);
        if nf != *f {
            self.side.filter = nf;
            self.apply_shaders();
        }
    }

    fn restore_defaults(&mut self) {
        self.cfg = self.cfg.restored();
        self.cfg.save();
        self.set_bar_style(self.cfg.bar_style);
        self.apply_on_top();
        self.set("volume", &format!("{}", self.cfg.volume));
        self.sub_hsb = None;
        self.sub_size_follow();
        self.apply_sub_style();
        self.sub_override_follow();
        log("settings restored to their defaults");
        self.osd("Settings restored to their defaults", false);
    }

    /// Number field `i` differs from its default (a size the user set counts as changed).
    fn sub_changed(&self, i: u8) -> bool {
        let (st, d) = (&self.cfg.sub, substyle::SubStyle::default());
        match i {
            0 => !st.size_auto,
            1 => st.leading != d.leading,
            2 => st.tracking != d.tracking,
            6 => st.elevation != d.elevation,
            7 => st.stroke != d.stroke,
            8 => st.shadow_opacity != d.shadow_opacity,
            9 => st.shadow_spread != d.shadow_spread,
            10 => st.shadow_distance != d.shadow_distance,
            _ => false,
        }
    }

    /// H, S and B as last set while they still give the colour, else from the colour.
    fn sub_hsb(&self) -> (f32, f32, f32) {
        let c = self.cfg.sub.color;
        self.sub_hsb.filter(|&(h, s, b)| substyle::from_hsb(h, s, b) == c).unwrap_or_else(|| substyle::to_hsb(c))
    }

    fn sub_num(&self, i: u8) -> f32 {
        let st = &self.cfg.sub;
        let (h, s, b) = self.sub_hsb();
        match i {
            0 => st.size,
            1 => st.leading,
            2 => st.tracking,
            6 => st.elevation,
            7 => st.stroke,
            8 => st.shadow_opacity,
            9 => st.shadow_spread,
            10 => st.shadow_distance,
            3 => h,
            4 => s,
            _ => b,
        }
    }

    fn set_sub_num(&mut self, i: u8, v: f32) {
        let v = v.round_to(i);
        let st = &mut self.cfg.sub;
        match i {
            0 => {
                st.size = v.clamp(substyle::SIZE.0, substyle::SIZE.1);
                st.size_auto = false;
            }
            1 => st.leading = v.clamp(substyle::LEADING.0, substyle::LEADING.1),
            2 => st.tracking = v.clamp(substyle::TRACKING.0, substyle::TRACKING.1),
            6 => st.elevation = v.clamp(substyle::ELEVATION.0, substyle::ELEVATION.1),
            7 => st.stroke = v.clamp(substyle::STROKE.0, substyle::STROKE.1),
            8 => st.shadow_opacity = v.clamp(0.0, 100.0),
            9 => st.shadow_spread = v.clamp(substyle::SHADOW_SPREAD.0, substyle::SHADOW_SPREAD.1),
            10 => st.shadow_distance = v.clamp(substyle::SHADOW_DISTANCE.0, substyle::SHADOW_DISTANCE.1),
            _ => {
                let (mut h, mut s, mut b) = self.sub_hsb();
                match i {
                    3 => h = v.rem_euclid(360.0),
                    4 => s = v.clamp(0.0, 100.0),
                    _ => b = v.clamp(0.0, 100.0),
                }
                self.cfg.sub.color = substyle::from_hsb(h, s, b);
                self.sub_hsb = Some((h, s, b));
            }
        }
        self.apply_sub_style_live();
    }

    /// Apply what was typed in the style field, or leave the value as it was.
    /// Tab and Shift+Tab: apply the field in edit and move to the next or previous
    /// field or menu of the subtitle panel, in reading order.
    fn sub_tab(&mut self, back: bool) {
        const ORDER: [Pw; 16] = [
            Pw::SubFont, Pw::SubNum(0), Pw::SubWeight, Pw::SubNum(1), Pw::SubNum(2), Pw::SubHex,
            Pw::SubNum(3), Pw::SubNum(4), Pw::SubNum(5), Pw::SubNum(7), Pw::SubNum(8),
            Pw::SubNum(9), Pw::SubNum(10), Pw::SubNum(6), Pw::SubQuery, Pw::SubFont,
        ];
        let n = ORDER.len() - 1;
        let cur = if self.sub_weights_open { Some(Pw::SubWeight) } else { self.sub_edit };
        let at = cur.and_then(|c| ORDER[..n].iter().position(|w| *w == c));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        if self.sub_edit == Some(Pw::SubFont) {
            // a half-typed font search is dropped
            self.sub_edit = None;
            self.edit = None;
        } else {
            self.sub_commit();
        }
        self.sub_weights_open = false;
        match ORDER[next] {
            Pw::SubWeight => self.sub_weights_open = true,
            Pw::SubNum(i) => {
                self.sub_edit = Some(Pw::SubNum(i));
                self.edit = Some(Edit::all(substyle::fmt_n(self.sub_num(i).round_to(i), 4)));
            }
            w => self.panel_click(w, 0.0),
        }
        if std::env::var_os("ARKVID_HITS").is_some() {
            log(&format!("tab to {:?}", ORDER[next]));
        }
        self.pdirty = true;
    }

    /// Tab / Shift+Tab through the Filters panel's text fields: the preset name, then
    /// its five values, round. A built-in preset is locked and has none.
    fn filter_tab(&mut self, back: bool) {
        if self.filter_user().is_none() {
            return;
        }
        const ORDER: [Pw; 6] = [Pw::FilterRename, Pw::FilterNum(0), Pw::FilterNum(1), Pw::FilterNum(2), Pw::FilterNum(3), Pw::FilterNum(4)];
        let n = ORDER.len();
        let at = self.sub_edit.and_then(|c| ORDER.iter().position(|w| *w == c));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.kernels_open = false;
        self.sub_commit();
        match ORDER[next] {
            Pw::FilterRename => self.filter_rename_start(),
            w => self.panel_click(w, 0.0),
        }
        if std::env::var_os("ARKVID_HITS").is_some() {
            log(&format!("tab to {:?}", ORDER[next]));
        }
        self.pdirty = true;
    }

    fn sub_commit(&mut self) {
        let (Some(w), Some(t)) = (self.sub_edit.take(), self.edit.take()) else { return };
        match w {
            Pw::FilterNum(i) => {
                if let Ok(v) = t.trim().parse::<f32>() {
                    // amount and radius are typed as 0.60, stored in hundredths
                    let v = if i == 1 || i == 2 { v * 100.0 } else { v };
                    self.filter_set(i, v.round() as i64);
                    self.save_side();
                }
                self.pdirty = true;
                return;
            }
            Pw::FilterRename => {
                self.filter_rename(&t);
                self.pdirty = true;
                return;
            }
            Pw::SubNum(i) => {
                if let Ok(v) = t.trim().parse::<f32>() {
                    self.set_sub_num(i, v);
                }
            }
            Pw::SubQuery => {
                self.subs.query = t.trim().to_string();
                self.pdirty = true;
                return;
            }
            Pw::SubHex => {
                if let Some(c) = substyle::SubStyle::parse_hex(&t) {
                    self.cfg.sub.color = c;
                }
            }
            _ => {}
        }
        self.apply_sub_style();
    }

    /// Send the style to mpv and redraw the panel (no save: drags save at the end).
    fn apply_sub_style_live(&mut self) {
        // without waiting: a font change makes libass look through every installed font
        for (k, v) in self.cfg.sub.mpv_options() {
            let _ = self.mpv().set_async(k, &v);
        }
        self.sub_pos_follow(true);
        // a paused frame redraws its subtitles for some options only (tracking and leading
        // did not): hiding and showing them makes mpv draw them again with every option
        if self.mpv().get("pause").as_deref() == Some("yes") && self.mpv().get("sub-visibility").as_deref() == Some("yes") {
            let _ = self.mpv().set_async("sub-visibility", "no");
            let _ = self.mpv().set_async("sub-visibility", "yes");
        }
        self.pdirty = true;
    }

    fn apply_sub_style(&mut self) {
        self.apply_sub_style_live();
        self.cfg.save();
    }

    /// An automatic size follows the height of the screen the window is on (32 at 1080,
    /// 40 at 1440, 48 at 2160), also after a move to another screen.
    fn sub_size_follow(&mut self) {
        if !self.cfg.sub.size_auto {
            return;
        }
        let Some(h) = self.window.as_ref().and_then(|w| w.current_monitor()).map(|m| m.size().height as f32) else { return };
        let size = substyle::default_size(h);
        if size != self.cfg.sub.size {
            self.cfg.sub.size = size;
            let _ = self.mpv().set_async("sub-font-size", &substyle::fmt(size));
            self.pdirty = true;
        }
    }

    /// Subtitle elevation as mpv's sub-pos, from the video area's height in screen px;
    /// set again when the height changes (a resize, full screen).
    fn sub_pos_follow(&mut self, force: bool) {
        let h = self.getf("osd-dimensions/h").unwrap_or(0.0) as f32;
        // picture-in-picture scales the elevation with the window: it keeps the share
        // of the full window's height it had there
        let h = match (&self.pip, self.pip_full_h) {
            (Some(_), full) if full > 0.0 => full,
            _ => h,
        };
        let key = (h.round() as i32, self.cfg.sub.elevation.round() as i32);
        if force || key != self.sub_pos_key {
            self.sub_pos_key = key;
            let _ = self.mpv().set_async("sub-pos", &substyle::sub_pos(self.cfg.sub.elevation, h));
        }
    }

    /// "Override SRT formatting": plain subtitles lose their own tags (mpv's strip);
    /// a styled .ass track keeps everything. Follows each track change.
    fn sub_override_follow(&mut self) {
        let codec = self.mpv().get("current-tracks/sub/codec").unwrap_or_default();
        let want = if self.cfg.sub.override_srt && !codec.is_empty() && codec != "ass" && codec != "ssa" { "strip" } else { "scale" };
        if self.sub_override_now != want {
            self.sub_override_now = want;
            let _ = self.mpv().set_async("sub-ass-override", want);
        }
    }

    /// The weights the chosen font has (Google's list), or the nine steps.
    fn font_weights(&self) -> Vec<u16> {
        let font = &self.cfg.sub.font;
        self.gfonts.iter().find(|f| f.name.eq_ignore_ascii_case(font)).map(|f| f.weights.clone()).unwrap_or_else(|| (1..=9).map(|i| i * 100).collect())
    }

    /// Download the `i`th search hit and install it; it becomes the subtitle font then.
    fn pick_font(&mut self, i: usize) {
        let q = self.edit.clone().unwrap_or_default();
        // Enter takes the first match; with nothing typed it keeps the font
        let name = if q.trim().is_empty() && i == usize::MAX { None } else { gfonts::search(&self.gfonts, &q, usize::MAX).get(if i == usize::MAX { 0 } else { i }).map(|f| f.name.clone()) };
        self.sub_edit = None;
        self.edit = None;
        self.pdirty = true;
        let Some(name) = name else { return };
        // keep the weight if the new family has it, else the nearest it has
        let mut weight = self.cfg.sub.weight;
        if let Some(f) = self.gfonts.iter().find(|f| f.name == name) {
            if let Some(&n) = f.weights.iter().min_by_key(|&&x| (x as i32 - weight as i32).abs()) {
                weight = n;
            }
        }
        self.use_face(name, weight);
    }

    /// Switch subtitles to one weight of a family: at once when its file is here, else
    /// after downloading and installing it (Google Fonts, about 100 to 400 KB).
    fn use_face(&mut self, name: String, weight: u16) {
        let dir = config::local_dir().join("fonts");
        let bundled = (name == "Figtree" || name == "Plus Jakarta Sans") && (weight == 400 || weight == 700);
        if bundled || dir.join(gfonts::file_name(&name, weight)).exists() {
            self.cfg.sub.font = name;
            self.cfg.sub.weight = weight;
            self.apply_sub_style();
            return;
        }
        self.osd(format!("Downloading {}\u{2026}", gfonts::face_name(&name, weight)), false);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            // libass reads ArkVid's font folder too: a copy there works at once
            let r = gfonts::download_weight(&name, weight).and_then(|f| std::fs::copy(&f, dir.join(gfonts::file_name(&name, weight))).map(|_| ()).map_err(|_| "ArkVid couldn't keep a copy of the font.".to_string()));
            let _ = proxy.send_event(UserEv::FontInstalled(name, weight, r));
        });
    }

    /// The audio or subtitle tracks of the file, as series.rs compares them.
    fn series_tracks(&self, kind: series::Kind) -> Vec<series::Track> {
        let get = |p: String| self.mpv().get(&p).unwrap_or_default();
        let want = if kind == series::Kind::Audio { "audio" } else { "sub" };
        let n = get("track-list/count".into()).parse::<i64>().unwrap_or(0);
        (0..n)
            .filter(|i| get(format!("track-list/{i}/type")) == want)
            .map(|i| series::Track {
                id: get(format!("track-list/{i}/id")).parse().unwrap_or(0),
                lang: get(format!("track-list/{i}/lang")),
                title: get(format!("track-list/{i}/title")),
                file: if get(format!("track-list/{i}/external")) == "yes" { get(format!("track-list/{i}/external-filename")) } else { String::new() },
            })
            .collect()
    }

    /// The user picked an audio or subtitle track: the other episodes of the series take
    /// the same one (the user, 2026-12-16).
    fn series_keep(&mut self, kind: series::Kind, online: bool) {
        let Some(key) = self.video.as_deref().and_then(series::key) else { return };
        let id = self.mpv().get(if kind == series::Kind::Audio { "aid" } else { "sid" }).unwrap_or_default();
        let c = match id.parse::<i64>() {
            Ok(id) => series::Choice::of(&self.series_tracks(kind), id).map(|c| series::Choice { online, ..c }),
            Err(_) => Some(series::Choice { off: true, ..Default::default() }),
        };
        if let Some(c) = c {
            log(&format!("series: {kind:?} kept: {c:?}"));
            series::save(&key, kind, &c);
            self.series_on = true;
        }
    }

    /// Show a downloaded subtitle. The files beside the video changed names, so mpv reads
    /// the one that moved aside again under its new name.
    fn show_saved(&mut self, s: &subs::Saved) {
        self.drop_subs(&[Some(s.path.as_path()), s.aside.as_deref()]);
        if let Some(a) = &s.aside {
            self.cmd(&["sub-add", &a.to_string_lossy(), "auto"]);
        }
        self.cmd(&["sub-add", &s.path.to_string_lossy(), "select", "", &s.lang]);
        log(&format!("subtitle saved: {}, aside {:?}", s.path.display(), s.aside));
    }

    /// Take subtitle files off mpv's list (the files stay).
    fn drop_subs(&self, files: &[Option<&Path>]) {
        for t in self.series_tracks(series::Kind::Sub) {
            if !t.file.is_empty() && files.iter().flatten().any(|f| f.file_name() == Path::new(&t.file).file_name()) {
                self.cmd(&["sub-remove", &t.id.to_string()]);
            }
        }
    }

    /// The user picked one of the video's numbered subtitles ("Movie.2.srt"): it gets the
    /// video's name, and the one that had it takes the number. False: not such a file.
    fn swap_sub(&mut self, id: i64) -> bool {
        let Some(v) = self.video.clone() else { return false };
        let Some(t) = self.series_tracks(series::Kind::Sub).into_iter().find(|t| t.id == id) else { return false };
        let f = PathBuf::from(&t.file);
        if t.file.is_empty() || !subs::is_aside(&v, &f) {
            return false;
        }
        let had = subs::exact(&v).exists();
        if let Err(e) = subs::promote(&v, &f) {
            log(&format!("subtitle names not swapped: {e}"));
            return false;
        }
        self.show_saved(&subs::Saved { path: subs::exact(&v), aside: had.then_some(f), lang: t.lang });
        true
    }

    /// A subtitle file the user chose.
    fn load_sub(&mut self, p: &str) {
        self.cmd(&["sub-add", p, "select"]);
        self.series_keep(series::Kind::Sub, false);
    }

    /// A file opened: its series' audio and subtitle choice, where this file has them; else
    /// the file's own defaults. True: the subtitle question is settled, no online search.
    fn series_apply(&mut self) -> bool {
        use series::Kind;
        let key = self.video.as_deref().and_then(series::key);
        let of = |k: Kind| key.as_deref().and_then(|s| series::load(s, k));
        let (audio, sub) = (of(Kind::Audio), of(Kind::Sub));
        // mpv keeps a track's number for the next file, whatever that number is there
        let left = std::mem::replace(&mut self.series_on, audio.is_some() || sub.is_some());
        let mut settled = false;
        for (kind, prop, c) in [(Kind::Audio, "aid", audio), (Kind::Sub, "sid", sub)] {
            let Some(c) = c else {
                if left || self.series_on {
                    self.set(prop, "auto");
                }
                continue;
            };
            let mut id = if c.off { None } else { c.pick(&self.series_tracks(kind)) };
            // a subtitle file: the one for this episode, from the folder the first came from
            if kind == Kind::Sub && !c.off && !c.file.is_empty() && !c.online {
                let f = self.video.as_deref().and_then(|v| series::file_for(v, Path::new(&c.file)));
                if let Some(f) = f {
                    let have = self.series_tracks(kind).into_iter().find(|t| Path::new(&t.file).file_name() == f.file_name()).map(|t| t.id);
                    id = have.or_else(|| {
                        self.cmd(&["sub-add", &f.to_string_lossy(), "select"]);
                        self.mpv().get("sid").and_then(|v| v.parse().ok())
                    });
                }
            }
            let to = match id {
                Some(i) => i.to_string(),
                None if c.off => "no".into(),
                None => "auto".into(),
            };
            log(&format!("series: {kind:?} {to}"));
            if self.mpv().get(prop).as_deref() != Some(to.as_str()) {
                self.set(prop, &to);
            }
            if kind == Kind::Sub {
                settled = c.off || id.is_some();
                if !settled && c.online && !self.cfg.subtitle_key().is_empty() {
                    // found online last time: this episode is searched too; only an exact
                    // match for the file loads by itself
                    self.search_subs(true);
                    settled = true;
                }
            }
        }
        settled
    }

    fn sub_tracks(&self) -> Vec<(i64, String, bool)> {
        let m = self.mpv();
        let n = m.get("track-list/count").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let mut v = Vec::new();
        for i in 0..n {
            if m.get(&format!("track-list/{i}/type")).as_deref() != Some("sub") {
                continue;
            }
            let id = m.get(&format!("track-list/{i}/id")).and_then(|s| s.parse().ok()).unwrap_or(0);
            let lang = m.get(&format!("track-list/{i}/lang")).unwrap_or_default();
            let title = m.get(&format!("track-list/{i}/title")).unwrap_or_default();
            let ext = m.get(&format!("track-list/{i}/external")).as_deref() == Some("yes");
            // a file track is named by its file (for "v.srt" mpv's label read "srt")
            let file = if ext { m.get(&format!("track-list/{i}/external-filename")).and_then(|p| std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned())) } else { None };
            let mut label = match file {
                Some(f) => f,
                None => [lang, title].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{00B7} "),
            };
            if label.is_empty() {
                label = format!("Track {id}");
            }
            v.push((id, label, ext));
        }
        v
    }

    fn panel_click(&mut self, w: Pw, x: f32) {
        match w {
            Pw::SpeedSlider => self.panel_slide(w, x),
            Pw::Menu(_) => {}
            Pw::BarStyle(i) => self.set_bar_style(i),
            Pw::SubKeyGet => {
                overlay_win::open_url("https://www.opensubtitles.com/consumers");
            }
            Pw::SubKeyField => {}
            Pw::SubKeySave => self.subkey_save(),
            Pw::SubKeyLater => {
                self.edit = None;
                self.open_panel(None);
            }
            Pw::Install => {
                self.open_panel(None);
                self.on_install_answer(true);
            }
            Pw::CheckUpdates => {
                self.open_panel(None);
                if update::enabled() {
                    self.osd("Checking for updates\u{2026}", false);
                    update::spawn_check(self.proxy.clone(), true);
                } else {
                    // a development build never replaces itself
                    self.osd("Updates are off in a development build", false);
                }
            }
            Pw::Snap(onscreen) => {
                self.open_panel(None);
                self.snapshot(onscreen);
            }
            Pw::Zoom(99) => {
                let (w, h) = (self.getf("dwidth").unwrap_or(0.0), self.getf("dheight").unwrap_or(0.0));
                if w > 0.0 && h > 0.0 {
                    if let Some(win) = &self.window {
                        // no larger than 90% of the monitor, same shape
                        let (mut fw, mut fh) = (w, h);
                        if let Some(m) = win.current_monitor() {
                            let ms = m.size();
                            let k = (ms.width as f64 * 0.9 / w).min(ms.height as f64 * 0.9 / h).min(1.0);
                            fw = (w * k).round();
                            fh = (h * k).round();
                        }
                        let _ = win.request_inner_size(PhysicalSize::new(fw as u32, fh as u32));
                    }
                    self.side.zoom = "fit".into();
                    self.apply_zoom();
                }
            }
            Pw::Zoom(i) => {
                self.side.zoom = ZOOMS[i as usize].0.into();
                self.apply_zoom();
            }
            Pw::SubOff => {
                self.set("sid", "no");
                self.series_keep(series::Kind::Sub, false);
            }
            Pw::SubTrack(id) => {
                if !self.swap_sub(id) {
                    self.set("sid", &id.to_string());
                }
                self.series_keep(series::Kind::Sub, false);
            }
            Pw::SubLoadFile => {
                let f = self.ask_open("Load subtitles", &[("Subtitles", "*.srt;*.ass;*.ssa;*.vtt;*.sub;*.sup"), ("All files", "*.*")], false);
                if let Some(p) = f.first() {
                    self.load_sub(p);
                }
            }
            Pw::SubSearch => self.search_subs(false),
            Pw::SubQuery => {
                if self.sub_edit != Some(w) {
                    self.sub_edit = Some(w);
                    self.edit = Some(Edit::all(self.subs.query.clone()));
                }
            }
            Pw::SubQueryGo => self.search_words(),
            Pw::SubHex | Pw::SubFont => {
                self.sub_edit = Some(w);
                // the font field starts empty: what is typed searches Google Fonts
                self.edit = Some(Edit::all(if w == Pw::SubHex { self.cfg.sub.hex() } else { String::new() }));
                if w == Pw::SubFont {
                    // the menu opens on the font in use
                    let at = self.gfonts.iter().position(|f| f.name.eq_ignore_ascii_case(&self.cfg.sub.font)).unwrap_or(0);
                    self.font_scroll = at.saturating_sub(FONT_ROWS / 2);
                }
            }
            Pw::SubSwatch => {
                self.sub_edit = Some(Pw::SubHex);
                self.edit = Some(Edit::all(self.cfg.sub.hex()));
            }
            Pw::SubWeight => {
                self.sub_weights_open = !self.sub_weights_open;
            }
            Pw::SubWeightPick(wt) => {
                self.sub_weights_open = false;
                let font = self.cfg.sub.font.clone();
                self.use_face(font, wt);
            }
            Pw::SubFontPick(i) => self.pick_font(i),
            Pw::SubSlider(_) => self.panel_slide(w, x),
            Pw::SubNum(_) => {}
            Pw::RestoreAsk => self.open_panel(Some(Open::ConfirmRestore)),
            Pw::DeleteNo => self.open_panel(None),
            Pw::RenameNo => {
                self.edit = None;
                self.open_panel(None);
            }
            Pw::RenameYes => self.rename_save(),
            Pw::RenameField => {}
            Pw::DeleteYes => {
                let forever = matches!(self.open, Some(Open::ConfirmDelete(true)));
                self.open_panel(None);
                self.delete_playing(forever);
            }
            Pw::RestoreNo => self.open_panel(Some(Open::Act(Act::Style))),
            Pw::RestoreYes => {
                self.open_panel(None);
                self.restore_defaults();
            }
            Pw::SubReset(i) => {
                let d = substyle::SubStyle::default();
                let st = &mut self.cfg.sub;
                match i {
                    0 => st.size_auto = true,
                    1 => st.leading = d.leading,
                    2 => st.tracking = d.tracking,
                    6 => st.elevation = d.elevation,
                    7 => st.stroke = d.stroke,
                    8 => st.shadow_opacity = d.shadow_opacity,
                    9 => st.shadow_spread = d.shadow_spread,
                    _ => st.shadow_distance = d.shadow_distance,
                }
                self.sub_size_follow();
                self.apply_sub_style();
            }
            Pw::SubOverride => {
                self.cfg.sub.override_srt = !self.cfg.sub.override_srt;
                self.cfg.save();
                self.sub_override_follow();
                self.pdirty = true;
            }
            Pw::SubSyncMinus => self.sub_sync(-0.05),
            Pw::SubSyncPlus => self.sub_sync(0.05),
            Pw::SubResult(i) => self.download_sub(i),
            // Lossless cannot carry effects: its chip is off while they are on
            Pw::CutMode(0) if self.cfg.export_fx => {}
            Pw::CutMode(m) => {
                self.cfg.export_mode = m;
                self.cfg.save();
            }
            Pw::CutFx => {
                self.cfg.export_fx = !self.cfg.export_fx;
                self.cfg.save();
            }
            Pw::CutScale(v) => {
                self.cfg.export_scale = v;
                self.cfg.save();
            }
            // while an export runs, its button is Cancel
            Pw::CutExport | Pw::ConvExport if self.cutter.rx.is_some() => export::cancel(),
            Pw::CutExport => self.export_clip(),
            Pw::CutFormat | Pw::ConvFormat if self.cutter.rx.is_some() => {}
            Pw::CutFormat | Pw::ConvFormat => {
                self.fmt_open = if self.fmt_open == Some(w) { None } else { Some(w) };
                self.pdirty = true;
            }
            Pw::CutFormatPick(i) => {
                self.cut_fmt = i;
                self.fmt_open = None;
                self.pdirty = true;
            }
            Pw::ConvFormatPick(i) => {
                self.conv_fmt = Some(i);
                self.fmt_open = None;
                self.pdirty = true;
            }
            Pw::ConvExport => self.convert_file(),
            Pw::CutReveal => {
                if let Some(p) = &self.cutter.last {
                    overlay_win::reveal(&p.to_string_lossy());
                }
            }
            Pw::ColorOn => {
                self.side.color.on = !self.side.color.on;
                self.apply_shaders();
            }
            Pw::ColorSlider(_) | Pw::FilterSlider(_) => self.panel_slide(w, x),
            Pw::ColorLut => {
                let f = self.ask_open("Load LUT", &[("LUT files", "*.cube;*.3dl"), ("All files", "*.*")], false);
                if let Some(p) = f.first() {
                    self.side.color.lut = p.clone();
                    self.side.color.on = true;
                    self.apply_shaders();
                }
            }
            Pw::ColorLutClear => {
                self.side.color.lut.clear();
                self.apply_shaders();
            }
            Pw::ColorReset => {
                self.side.color = sidecar::Color::default();
                self.apply_shaders();
            }
            Pw::FilterOn => {
                self.side.filter.on = !self.side.filter.on;
                self.apply_shaders();
            }
            Pw::FilterRow(i) => {
                // a second press within 500 ms renames the user's own preset
                let now = Instant::now();
                let again = matches!(self.filter_press, Some((j, t)) if j == i && now.duration_since(t) < Duration::from_millis(500));
                self.filter_press = Some((i, now));
                self.filter_select(i);
                if again && !filters::is_builtin(i) {
                    self.filter_rename_start();
                }
            }
            Pw::FilterNew | Pw::FilterClone(_) => {
                let all = filters::all(&self.cfg.filter_presets);
                let p = match w {
                    Pw::FilterClone(i) => filters::Preset { name: filters::clone_name(&self.cfg.filter_presets, &all[i].name), ..all[i].clone() },
                    _ => filters::Preset { name: filters::new_name(&self.cfg.filter_presets), ..all[0].clone() },
                };
                self.cfg.filter_presets.push(p);
                self.filter_save_now();
                self.filter_select(filters::builtin_count() + self.cfg.filter_presets.len() - 1);
                // the new row is last: the list shows its end
                self.filter_scroll = usize::MAX;
                self.filter_rename_start();
            }
            // the row asks first: its copy button becomes a check, its trash a cross
            Pw::FilterDelete(i) => {
                if i >= filters::builtin_count() {
                    self.preset_del = Some(i);
                }
            }
            Pw::PresetDeleteNo => self.preset_del = None,
            Pw::PresetDeleteYes => {
                let Some(i) = self.preset_del.take() else { return };
                let Some(u) = i.checked_sub(filters::builtin_count()) else { return };
                if u >= self.cfg.filter_presets.len() {
                    return;
                }
                let name = self.cfg.filter_presets.remove(u).name;
                self.filter_save_now();
                // a file on the deleted preset takes the row above it
                if self.side.filter.preset == name {
                    self.filter_select(i - 1);
                }
            }
            Pw::FilterKernel => {
                self.kernels_open = !self.kernels_open;
                // the menu opens with the kernel in use in its middle
                let n = filters::KERNELS.len() - 1;
                self.kernel_first = (self.side.filter.kernel as usize - 1).saturating_sub(KERNEL_ROWS / 2).min(n - KERNEL_ROWS);
            }
            Pw::FilterAb(n) => self.ab_press(Some(n)),
            Pw::FilterUndo(i) => {
                if let Some(v) = self.filter_undo(i) {
                    self.filter_set(i, v);
                    self.save_side();
                }
            }
            Pw::FilterKernelPick(k) => {
                self.kernels_open = false;
                self.filter_set(5, k as i64);
            }
            Pw::FilterNum(i) => {
                let f = &self.side.filter;
                self.sub_edit = Some(w);
                self.edit = Some(Edit::all(match i {
                    0 => f.halo.to_string(),
                    1 => format!("{:.2}", f.amount as f32 / 100.0),
                    2 => format!("{:.2}", f.radius as f32 / 100.0),
                    3 => f.threshold.to_string(),
                    _ => f.grain.to_string(),
                }));
            }
            Pw::FilterRename => {
                if self.sub_edit != Some(Pw::FilterRename) {
                    self.filter_rename_start();
                }
            }
            Pw::FilterSave => {
                if self.sub_edit == Some(Pw::FilterRename) {
                    self.sub_commit();
                }
                if !self.filter_dirty() {
                    return;
                }
                self.cfg.keep_presets();
                self.cfg.save();
                self.save_side();
                // the button shows a check for 2.5 s
                self.filter_saved_at = Some(Instant::now());
            }
            Pw::FilterList => {}
            Pw::MarkerName => {
                if self.edit.is_none() {
                    self.edit = Some(Edit::default());
                }
            }
            Pw::MarkerSave => self.marker_save(),
            Pw::MarkerJump(i) => {
                if let Some(m) = self.side.markers.get(i) {
                    let t = m.t;
                    self.cmd(&["seek", &format!("{t:.3}"), "absolute+exact"]);
                }
            }
            // no confirmation: the list stays open on the rest
            Pw::MarkerRemove(i) => {
                if i < self.side.markers.len() {
                    self.side.markers.remove(i);
                    self.phover = None;
                }
            }
            Pw::MarkerDelete => {
                if let Some(Open::Marker(i)) = self.open {
                    if i < self.side.markers.len() {
                        self.side.markers.remove(i);
                    }
                }
                self.open_panel(None);
                self.save_side();
            }
        }
        self.pdirty = true;
        self.save_side();
    }

    /// Ask for the user's own OpenSubtitles key: the built-in one was refused or used up.
    fn subkey_prompt(&mut self, reason: String) {
        self.subkey_reason = reason;
        // after the panel opens: opening it drops the text of the panel before (the field
        // took no key while this came first)
        self.open_panel(Some(Open::SubKey));
        self.edit = Some(Edit::default());
        // the panel sits above the bar: bring the bar up with it
        self.poke();
        log(&format!("subtitle key prompt: {}", self.subkey_reason));
    }

    fn subkey_save(&mut self) {
        let key = self.edit.clone().unwrap_or_default().trim().to_string();
        if key.is_empty() {
            return;
        }
        self.cfg.opensubtitles_api_key = key;
        self.cfg.save();
        self.edit = None;
        self.open_panel(None);
        self.osd("Subtitle key saved", false);
        // the search that failed runs again with the new key
        self.search_subs(false);
    }

    fn marker_save(&mut self) {
        if let (Some(Open::Marker(i)), Some(name)) = (self.open, self.edit.clone()) {
            if let Some(m) = self.side.markers.get_mut(i) {
                m.name = name.trim().to_string();
            }
        }
        self.edit = None;
        self.open_panel(None);
        self.save_side();
    }

    fn panel_slide(&mut self, w: Pw, x: f32) {
        let Some(h) = self.phits.iter().find(|h| h.w == w).copied() else { return };
        let Some((min, max, tr)) = h.slide else { return };
        let px = x - self.ov[PANEL as usize].x as f32;
        let mut f = ((px - tr.left()) / tr.width()).clamp(0.0, 1.0);
        // subtitle sliders snap to their default within 1.25% of the track or 4 px
        if let Pw::SubSlider(i) = w {
            let d = substyle::SubStyle::default();
            let dv = match i {
                0 => d.stroke * 10.0,
                1 => d.shadow_opacity,
                2 => d.shadow_spread * 10.0,
                3 => d.shadow_distance * 10.0,
                _ => d.elevation,
            };
            let df = (dv - min) / (max - min);
            if ((f - df) * tr.width()).abs() <= (0.0125 * tr.width()).max(4.0 * self.bar.scale) {
                f = df;
            }
        }
        let v = (min + (max - min) * f).round() as i32;
        if w == Pw::SpeedSlider {
            let sp = SPEED_STOPS[(v.max(0) as usize).min(SPEED_STOPS.len() - 1)];
            self.set("speed", &format!("{sp:.2}"));
            self.pdirty = true;
            return;
        }
        match w {
            Pw::ColorSlider(i) => {
                let c = &mut self.side.color;
                c.on = true;
                let slot = match i {
                    0 => &mut c.brightness,
                    1 => &mut c.contrast,
                    2 => &mut c.saturation,
                    3 => &mut c.gamma,
                    4 => &mut c.temperature,
                    5 => &mut c.shadows,
                    6 => &mut c.mids,
                    _ => &mut c.highlights,
                };
                // snap to 0 near the middle
                *slot = if v.abs() <= 2 { 0 } else { v };
            }
            Pw::SubSlider(i) => {
                let st = &mut self.cfg.sub;
                match i {
                    0 => st.stroke = v as f32 / 10.0,
                    1 => st.shadow_opacity = v as f32,
                    2 => st.shadow_spread = v as f32 / 10.0,
                    3 => st.shadow_distance = v as f32 / 10.0,
                    _ => st.elevation = v as f32,
                }
                self.apply_sub_style_live();
                return;
            }
            Pw::FilterSlider(i) => self.filter_set(i, v as i64),
            _ => {}
        }
        self.apply_shaders();
        self.pdirty = true;
    }

    // --------------------------------------------------------------- export

    /// The rows Up / Down walk in the open panel, top to bottom; None: the panel has no
    /// such list, and the keys keep their usual work.
    fn key_list(&self) -> Option<Vec<Pw>> {
        let Some(Open::Act(a)) = self.open else { return None };
        Some(match a {
            Act::Snap => vec![Pw::Snap(false), Pw::Snap(true)],
            Act::Zoom => (0..ZOOMS.len() as u8).map(Pw::Zoom).chain([Pw::Zoom(99)]).collect(),
            Act::Sub => std::iter::once(Pw::SubOff).chain(self.sub_tracks().into_iter().map(|t| Pw::SubTrack(t.0))).chain((0..self.subs.results.len()).map(Pw::SubResult)).collect(),
            Act::Markers => (0..self.side.markers.len()).map(Pw::MarkerJump).collect(),
            Act::Filter => (0..filters::all(&self.cfg.filter_presets).len()).map(Pw::FilterRow).collect(),
            _ => return None,
        })
    }

    /// Up / Down move the lit row (from none: the first or the last), scrolling it into
    /// view; Enter picks it as a click would.
    fn key_nav(&mut self, k: NamedKey, list: &[Pw]) {
        if list.is_empty() {
            return;
        }
        let at = self.kfocus.and_then(|w| list.iter().position(|&x| x == w));
        let i = match (k, at) {
            (NamedKey::Enter, Some(i)) => {
                self.panel_click(list[i], 0.0);
                self.pdirty = true;
                return;
            }
            (NamedKey::Enter, None) => return,
            (NamedKey::ArrowDown, None) => 0,
            (_, None) => list.len() - 1,
            (NamedKey::ArrowDown, Some(i)) => (i + 1).min(list.len() - 1),
            (_, Some(i)) => i.saturating_sub(1),
        };
        self.kfocus = Some(list[i]);
        self.phover = Some(list[i]);
        match self.open {
            // the subtitle list scrolls in pixels (32 a row); the status line may follow
            Some(Open::Act(Act::Sub)) => {
                let rows = list.len() + usize::from(!self.subs.status.is_empty());
                let vis = rows as f32 * 32.0 - self.sub_scroll_max.get();
                let (top, bot) = (i as f32 * 32.0, (i + 1) as f32 * 32.0);
                if top < self.sub_scroll {
                    self.sub_scroll = top;
                } else if bot > self.sub_scroll + vis {
                    self.sub_scroll = bot - vis;
                }
            }
            // the preset list scrolls in rows, with a heading row before each group
            Some(Open::Act(Act::Filter)) => {
                let row = i + 1 + usize::from(i >= filters::builtin_count());
                let total = list.len() + 1 + usize::from(list.len() > filters::builtin_count());
                let fit = total - self.filter_scroll_max.get().min(total);
                let first = self.filter_scroll.min(self.filter_scroll_max.get());
                self.filter_scroll = if row < first + 1 && i == 0 { 0 } else if row < first { row } else if row >= first + fit { row + 1 - fit } else { first };
            }
            _ => {}
        }
        self.pdirty = true;
    }

    /// The Loop Cutter: Lossless, or Smart Cut to the format in its menu.
    fn export_clip(&mut self) {
        if self.cutter.rx.is_some() {
            return;
        }
        let (Some(a), Some(b)) = (self.view.ab_a, self.view.ab_b) else {
            self.cutter.status = "Set A and B first.".into();
            return;
        };
        let fx = (self.cfg.export_fx && export::fx_ready()).then(|| self.screen_fx());
        let mode = if self.cfg.export_mode == 0 && fx.is_none() { export::Mode::Lossless } else { export::Mode::from_index(self.cut_fmt) };
        self.start_export(Some((a, b)), mode, fx, "Export Clip");
    }

    /// Quick Convert: the whole file to the format in its menu.
    fn convert_file(&mut self) {
        if self.cutter.rx.is_some() || self.video.is_none() {
            return;
        }
        let fx = (self.cfg.export_fx && export::fx_ready()).then(|| self.screen_fx());
        let (_, sel) = self.conv_formats();
        self.start_export(None, export::Mode::from_index(sel), fx, "Quick Convert");
    }

    /// Quick Convert's formats (1 H.264 .. 4 AV1) and the one selected. Without effects
    /// the source's own format is left out (the same file again); the default is H.264,
    /// or H.265 for an H.264 source without effects (the user, 2026-12-02).
    fn conv_formats(&self) -> (Vec<u8>, u8) {
        let fx = self.cfg.export_fx && export::fx_ready();
        let codec = self.mpv().get("video-format").unwrap_or_default();
        let own = export::index_of_codec(&codec);
        let list: Vec<u8> = (1..=4u8).filter(|&i| fx || Some(i) != own).collect();
        let default = if !fx && own == Some(1) { 2 } else { 1 };
        let sel = self.conv_fmt.filter(|i| list.contains(i)).unwrap_or(default);
        (list, sel)
    }

    /// The picture size after the Scale setting, as ffmpeg makes it: "1920x1080".
    fn scaled_size(&self) -> String {
        let (w, h) = (self.getf("width").unwrap_or(0.0), self.getf("height").unwrap_or(0.0));
        if w <= 0.0 || h <= 0.0 {
            return String::new();
        }
        let f = self.cfg.export_scale as f64 / 100.0;
        let ow = ((w * f / 2.0).floor() * 2.0).max(2.0);
        let oh = ((ow * h / w / 2.0).round() * 2.0).max(2.0);
        format!("{ow:.0}\u{00D7}{oh:.0}")
    }

    /// Ask where the file goes, then run the export on a thread.
    fn start_export(&mut self, range: Option<(f64, f64)>, mode: export::Mode, fx: Option<export::Effects>, title: &str) {
        let Some(src) = self.video.clone() else { return };
        let scale = self.cfg.export_scale;
        // ask where the file goes: the folder used last (first time: the video's own, or
        // Videos when that cannot be written), the usual name filled in
        let ext = export::clip_container(&src, mode);
        let auto = export::out_path(&src, range, mode, &ext);
        let name = auto.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut dir = self.cfg.export_dir.clone();
        if dir.is_empty() || !Path::new(&dir).is_dir() {
            dir = auto.parent().map(|d| d.display().to_string()).unwrap_or_default();
        }
        let kind = format!("{} video", ext.to_uppercase());
        let Some(to) = self.ask_save(title, &dir, &name, &ext, &kind) else { return };
        let to = PathBuf::from(to);
        if let Some(d) = to.parent() {
            self.cfg.export_dir = d.display().to_string();
            self.cfg.save();
        }
        let (tx, rx) = channel();
        self.cutter.rx = Some(rx);
        self.cutter.status = "Starting".into();
        self.pdirty = true;
        let p = self.proxy.clone();
        let (txw, rxw) = channel::<Progress>();
        std::thread::spawn(move || export::export(src, range, mode, scale, Some(to), fx, txw));
        std::thread::spawn(move || {
            for m in rxw {
                let end = matches!(m, Progress::Done(_) | Progress::Failed(_));
                let _ = tx.send(m);
                let _ = p.send_event(UserEv::Wake);
                if end {
                    break;
                }
            }
        });
    }

    // ------------------------------------------------------------ subtitles

    fn auto_subs(&mut self) {
        if self.cfg.subtitle_key().is_empty() || self.video.is_none() {
            return;
        }
        let audio = self.pl.now_entry().map(|e| e.is_audio()).unwrap_or(false);
        if audio || !self.sub_tracks().is_empty() {
            return;
        }
        self.search_subs(true);
    }

    /// Search online by the field's words; an empty field searches by the file.
    fn search_words(&mut self) {
        self.run_search(false, self.subs.query.clone());
    }

    fn search_subs(&mut self, auto: bool) {
        self.run_search(auto, String::new());
    }

    fn run_search(&mut self, auto: bool, words: String) {
        let Some(v) = self.video.clone() else { return };
        let key = self.cfg.subtitle_key();
        let langs = self.cfg.sub_languages.clone();
        let (tx, rx) = channel();
        self.subs.rx = Some(rx);
        self.subs.auto = auto;
        self.subs.status = "Searching".into();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = tx.send(if words.is_empty() { subs::search(&v, &key, &langs) } else { subs::search_text(&words, &key, &langs) });
            let _ = p.send_event(UserEv::Wake);
        });
        self.pdirty = true;
    }

    fn download_sub(&mut self, i: usize) {
        let (Some(v), Some(f)) = (self.video.clone(), self.subs.results.get(i).cloned()) else { return };
        let key = self.cfg.subtitle_key();
        let (tx, rx) = channel();
        self.subs.dl = Some(rx);
        self.subs.status = format!("Downloading {}", f.name);
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = tx.send(subs::download(&v, &f, &key));
            let _ = p.send_event(UserEv::Wake);
        });
    }

    fn poll_jobs(&mut self) {
        if let Some(rx) = &self.cutter.rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    Progress::Step(s) => {
                        self.cutter.status = s;
                        self.pdirty = true;
                    }
                    Progress::Done(p) => {
                        self.cutter.status = format!("Saved {}", p.file_name().unwrap_or_default().to_string_lossy());
                        self.cutter.last = Some(p.clone());
                        self.cutter.rx = None;
                        log(&format!("export done: {}", p.display()));
                        self.toast("Export saved");
                        // the panel shows "Show In Folder" now, not at the next redraw
                        self.pdirty = true;
                        break;
                    }
                    Progress::Failed(e) => {
                        self.cutter.status = if e == export::CANCELLED { "Export cancelled.".into() } else { errors::plain("Export failed", &e) };
                        self.cutter.rx = None;
                        log(&format!("export failed: {e}"));
                        self.pdirty = true;
                        break;
                    }
                }
                self.pdirty = true;
            }
        }
        if let Some(rx) = &self.bars_rx {
            if let Ok(r) = rx.try_recv() {
                self.bars_rx = None;
                match r {
                    Ok(Some(c)) => {
                        log(&format!("crop: {c}"));
                        self.side.crop = c.clone();
                        self.set("video-crop", &c);
                        self.toast(format!("Black bars removed ({c})"));
                        self.save_side();
                    }
                    Ok(None) => self.toast("No black bars found"),
                    Err(e) => self.toast(errors::plain("Black bar check failed", &e)),
                }
            }
        }
        if let Some(rx) = &self.subs.rx {
            if let Ok(r) = rx.try_recv() {
                self.subs.rx = None;
                match r {
                    Ok(v) => {
                        let exact = v.first().map(|f| f.hash_match).unwrap_or(false);
                        self.subs.status = match (v.is_empty(), exact) {
                            (true, _) => "Nothing found".into(),
                            (false, true) => format!("{} found; first matches this exact file", v.len()),
                            (false, false) => format!("{} found by name; pick one", v.len()),
                        };
                        log(&format!("subtitle search: {}", self.subs.status));
                        self.subs.results = v;
                        // automatic loading only for an exact file match: a name
                        // match can belong to another film or cut
                        if self.subs.auto && exact {
                            self.download_sub(0);
                        }
                    }
                    Err(e) => {
                        log(&format!("subtitle search: {e}"));
                        self.subs.status = errors::plain("Subtitle search failed", e.trim_start_matches(subs::KEY_REFUSED).trim_start_matches(subs::LIMIT_REACHED));
                        // the automatic search on each video load asks once a session;
                        // a search the user starts always asks
                        let key_fix = e.starts_with(subs::KEY_REFUSED) || e.starts_with(subs::LIMIT_REACHED);
                        if key_fix && (!self.subs.auto || !self.subkey_asked) {
                            self.subkey_asked = true;
                            self.subkey_prompt(self.subs.status.clone());
                        }
                    }
                }
                self.pdirty = true;
            }
        }
        if let Some(rx) = &self.subs.dl {
            if let Ok(r) = rx.try_recv() {
                self.subs.dl = None;
                match r {
                    Ok(p) => {
                        self.show_saved(&p);
                        // the user's own pick, not one ArkVid loaded by itself
                        if !self.subs.auto {
                            self.series_keep(series::Kind::Sub, true);
                        }
                        self.subs.status = "Loaded".into();
                        self.toast("Subtitles loaded");
                    }
                    Err(e) => self.subs.status = errors::plain("Subtitle download failed", e.trim_start_matches(subs::KEY_REFUSED).trim_start_matches(subs::LIMIT_REACHED)),
                }
                self.pdirty = true;
            }
        }
        if let Some(rx) = &self.dur_rx {
            let mut any = false;
            while let Ok((p, d)) = rx.try_recv() {
                for e in self.pl.items.iter_mut().chain(self.pl.queue.iter_mut()) {
                    if e.path == p {
                        e.dur = Some(d);
                        any = true;
                    }
                }
            }
            if any {
                self.ddirty = true;
            }
        }
    }

    // ---------------------------------------------------------- speed hold

    fn hold_tier(&self) -> u8 {
        let m = self.mods;
        let ctrl = m.control_key() || m.super_key();
        if !ctrl || self.edit.is_some() {
            return 0;
        }
        match (m.shift_key(), m.alt_key()) {
            (true, true) => 8,
            (true, false) => 4,
            (false, false) => 2,
            (false, true) => 0, // Ctrl+Alt alone is AltGr on many layouts
        }
    }

    fn mods_changed(&mut self) {
        let tier = self.hold_tier();
        match (&mut self.hold, tier) {
            (None, 0) => {}
            (None, t) => {
                log(&format!("hold armed {t}x"));
                self.hold = Some(Hold { tier: t, since: Instant::now(), cancelled: false, restore: None });
            }
            (Some(_), 0) => self.hold_release(),
            (Some(h), t) => {
                if h.tier != t {
                    h.tier = t;
                    if h.restore.is_some() {
                        self.hold_apply();
                    } else {
                        h.since = Instant::now();
                    }
                }
            }
        }
    }

    fn hold_cancel(&mut self) {
        if let Some(h) = &mut self.hold {
            if h.restore.is_none() {
                h.cancelled = true;
            }
        }
    }

    fn hold_tick(&mut self) {
        let fire = matches!(&self.hold, Some(h) if !h.cancelled && h.restore.is_none() && h.since.elapsed() >= HOLD_DELAY);
        if fire {
            let speed = self.getf("speed").unwrap_or(1.0);
            let mute = self.mpv().get("mute").as_deref() == Some("yes");
            if let Some(h) = &mut self.hold {
                h.restore = Some((speed, mute));
            }
            self.hold_apply();
        }
    }

    fn hold_apply(&mut self) {
        let Some(h) = &self.hold else { return };
        let (t, mute) = (h.tier, h.restore.map(|r| r.1).unwrap_or(false));
        self.set("speed", &format!("{t}"));
        // audio mutes above 4x (SPEC)
        self.set("mute", if t > 4 || mute { "yes" } else { "no" });
        log(&format!("hold speed {t}x"));
    }

    fn hold_release(&mut self) {
        if let Some(h) = self.hold.take() {
            if let Some((sp, mute)) = h.restore {
                self.set("speed", &format!("{sp}"));
                self.set("mute", if mute { "yes" } else { "no" });
                log(&format!("hold released, speed {sp}"));
            }
        }
    }

    // ------------------------------------------------------------- drawing

    fn place_bar(&mut self, force: bool) {
        let (w, h) = self.size;
        self.bar.width = w as f32;
        let bh = self.bar.height_px();
        let key = (self.view.clone(), self.bar.style, w, h);
        let a = (self.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        if force || self.drawn.as_ref() != Some(&key) {
            let pm = self.bar.draw(&self.view);
            self.ov[BAR as usize].present(pm.data(), pm.width() as i32, bh as i32, 0, h as i32 - bh as i32, a);
            if let Some(p) = &self.dump {
                let _ = pm.save_png(p);
            }
            if std::env::var_os("ARKVID_HITS").is_some() {
                let top = h as f32 - bh as f32;
                let list: Vec<String> = self.bar.hits.iter().filter(|h| !matches!(h.act, Act::Marker(_) | Act::Seek | Act::Vol)).map(|h| format!("{:?}@{},{}", h.act, (h.r.left() + h.r.width() / 2.0).round(), (top + h.r.top() + h.r.height() / 2.0).round())).collect();
                log(&format!("bar: {}", list.join(" ")));
                let t = self.bar.seek_track;
                log(&format!("seek track {:.1}..{:.1} at {:.0}", t.left(), t.right(), top + t.top() + t.height() / 2.0));
            }
            self.drawn = Some(key);
            // panels that show live values follow the bar
            if matches!(self.open, Some(Open::Act(Act::Speed | Act::Cut | Act::Convert | Act::Sub))) {
                self.pdirty = true;
            }
        } else {
            self.ov[BAR as usize].fade(a);
        }
    }

    fn place_drawer(&mut self) {
        if !self.drawer {
            return;
        }
        let s = self.bar.scale;
        let dw = (playlist::DRAWER_W * s).round().min(self.size.0 as f32);
        let dh = (self.size.1 as f32 - self.bar.height_px() as f32).max(100.0);
        let (pm, hits) = playlist::draw(&self.pl, &self.dstate, s, dw, dh, &mut self.bar.fonts, &mut self.bar.icons);
        let o = &mut self.ov[DRAWER as usize];
        o.set_visible(true);
        o.present(pm.data(), dw as i32, dh as i32, self.size.0 as i32 - dw as i32, 0, 255);
        if std::env::var_os("ARKVID_HITS").is_some() {
            let x0 = self.size.0 as f32 - dw;
            let list: Vec<String> = hits.iter().filter(|h| !matches!(h.w, Dw::Row(i) if i > 6)).map(|h| format!("{:?}@{},{}", h.w, (x0 + h.r.left() + h.r.width() / 2.0).round(), (h.r.top() + h.r.height() / 2.0).round())).collect();
            log(&format!("drawer: {}", list.join(" ")));
            let order: Vec<String> = self.pl.items.iter().map(|e| e.title.clone()).collect();
            log(&format!("order: {} | sel {:?} | queue {}", order.join(", "), self.pl.sel, self.pl.queue.len()));
        }
        self.dhits = hits;
        self.ddirty = false;
    }

    fn place_tip(&mut self) {
        let s = self.bar.scale;
        let tip = if let Some((m, t)) = &self.toast {
            if t.elapsed() < Duration::from_millis(1800) { Some((m.clone(), None)) } else { None }
        } else {
            None
        };
        if tip.is_none() {
            self.toast = None;
        }
        let tip = tip.or_else(|| match self.tip_act {
            Some((a, t)) if t.elapsed() >= TIP_DELAY && self.show && self.open != Some(Open::Act(a)) => {
                let name = match a {
                    Act::Marker(i) => self.side.markers.get(i).map(|m| {
                        let n = if m.name.is_empty() { "Marker".to_string() } else { m.name.clone() };
                        format!("{n} \u{00B7} {}", gfx::fmt_time(m.t))
                    }).unwrap_or_default(),
                    _ => a.tip(),
                };
                let top = self.size.1 as f32 - self.bar.height_px() as f32;
                Some((name, Some((self.tip_cursor.0, top + self.tip_cursor.1))))
            }
            _ => None,
        });
        // a cut-off name in a panel list shows in full
        // no tooltip while a compare button is held; it comes back on release
        let tip = tip.or_else(|| self.phover.filter(|_| self.open.is_some() && self.ab_held.is_none()).and_then(panel::tip_for).map(|n| (n, Some(self.pcursor))));
        let Some((text, anchor)) = tip else {
            // fade out over 125 ms, then hide
            if self.tip_fade.1 > 0.0 {
                self.tip_fade = (self.tip_alpha(), 0.0, Instant::now());
            }
            if self.tip_shown.is_some() {
                let a = self.tip_alpha();
                if a <= 0.0 {
                    self.tip_shown = None;
                    self.ov[TIP as usize].set_visible(false);
                } else {
                    self.ov[TIP as usize].fade((a * 255.0).round() as u8);
                }
                if std::env::var_os("ARKVID_HITS").is_some() {
                    log(&format!("tip alpha {:.2}", a.max(0.0)));
                }
            }
            return;
        };
        if self.tip_fade.1 < 1.0 {
            self.tip_fade = (if self.tip_shown.is_some() { self.tip_alpha() } else { 0.0 }, 1.0, Instant::now());
        }
        let alpha = (self.tip_alpha() * 255.0).round() as u8;
        let pm = panel::pill(&text, s, &mut self.bar.fonts);
        let (pw, ph) = (pm.width() as f32, pm.height() as f32);
        // A hover tooltip follows the cursor: up and to the left of its hotspot, so the arrow
        // never covers it. Where the left edge would cut it, it goes to the right; where the
        // top edge would, it goes below, clear of the 32 px arrow. A toast sits top centre.
        let (ww, wh) = (self.size.0 as f32, self.size.1 as f32);
        let (x, y) = match anchor {
            Some((cx, cy)) => tip_spot(cx, cy, pw, ph, ww, s),
            None => (ww / 2.0 - pw / 2.0, 24.0 * s),
        };
        let x = x.clamp(8.0 * s, (ww - pw - 8.0 * s).max(8.0 * s));
        let y = y.clamp(0.0, (wh - ph).max(0.0));
        let key = Some((text.clone(), x.round() as i32, y.round() as i32));
        if key == self.tip_shown {
            if self.tip_moving() {
                self.ov[TIP as usize].fade(alpha);
                if std::env::var_os("ARKVID_HITS").is_some() {
                    log(&format!("tip alpha {:.2}", alpha as f32 / 255.0));
                }
            }
            return;
        }
        if std::env::var_os("ARKVID_HITS").is_some() {
            log(&format!("tip {:?} at {},{}", text, x.round(), y.round()));
        }
        self.tip_shown = key;
        let o = &mut self.ov[TIP as usize];
        o.set_visible(true);
        o.present(pm.data(), pw as i32, ph as i32, x.round() as i32, y.round() as i32, alpha);
    }

    /// The tooltip's opacity now (0..1), eased over TIP_FADE.
    fn tip_alpha(&self) -> f32 {
        let (from, to, t0) = self.tip_fade;
        let k = (t0.elapsed().as_secs_f32() / TIP_FADE).min(1.0);
        from + (to - from) * k
    }

    fn tip_moving(&self) -> bool {
        self.tip_fade.2.elapsed().as_secs_f32() < TIP_FADE
    }

    // --------------------------------------------------------------- input

    fn overlay_events(&mut self) {
        for OvEvent { id, kind } in overlay_win::take_events() {
            if !matches!(kind, Kind::Move(..)) {
                log(&format!("ui event {id} {kind:?}"));
            }
            match id {
                BAR => self.bar_event(kind),
                PANEL => self.panel_event(kind),
                DRAWER => self.drawer_event(kind),
                i if i >= MENU0 => self.menu_event((i - MENU0) as usize, kind),
                _ => {}
            }
        }
    }

    fn bar_event(&mut self, k: Kind) {
        match k {
            Kind::Move(x, y) => {
                self.hovering_bar = true;
                self.tip_cursor = (x, y);
                self.poke();
                if let Some(d @ (Act::Seek | Act::Vol)) = self.drag {
                    self.act(d, false, x);
                }
                let h = self.drag.or(self.bar.hit(x, y));
                if h != self.view.hover {
                    self.tip_act = h.map(|a| (a, Instant::now()));
                }
                self.view.hover = h;
            }
            Kind::Down(x, y, right) => {
                self.tip_act = None;
                // a press anywhere else closes an open menu (its own button toggles it)
                if !self.menus.is_empty() && !matches!(self.bar.hit(x, y), Some(Act::Audio | Act::Device | Act::Smooth)) {
                    self.close_menu();
                }
                if let Some(a) = self.bar.hit(x, y) {
                    if !a.has_panel() && !matches!(a, Act::Marker(_)) && !(a == Act::Seek && right) && self.open.is_some() {
                        self.open_panel(None);
                    }
                    // only a slider is held. A button that opens a dialog never gets its release:
                    // it stayed held, and Liquid Glass did not come up for the file (1.3.0)
                    self.drag = Some(a).filter(|a| matches!(a, Act::Seek | Act::Vol));
                    self.act(a, right, x);
                } else {
                    self.open_panel(None);
                }
            }
            Kind::Up(..) | Kind::Lost => {
                if let (Some(Act::Seek), Some(held)) = (self.drag, self.view.drag_seek) {
                    // a lost press ends where the handle last was
                    let t = if let Kind::Up(x, _) = k { self.bar.seek_snap(x, self.view.dur, &self.snap_marks()) } else { held };
                    if k == Kind::Lost {
                        log("seek drag lost the mouse: ended");
                    }
                    self.scrub_wait = None;
                    self.cmd(&["seek", &format!("{t:.3}"), "absolute+exact"]);
                    self.view.drag_seek = None;
                }
                if std::mem::take(&mut self.scrub_play) {
                    self.cmd(&["af", "remove", "@arkscrub"]);
                }
                if std::mem::take(&mut self.scrub_resume) {
                    self.set("pause", "no");
                }
                self.drag = None;
            }
            Kind::Wheel(d) => {
                // over the bar: volume
                self.cmd(&["add", "volume", &format!("{}", (d * 5.0).round())]);
            }
            Kind::Leave => {
                if self.drag.is_none() {
                    self.hovering_bar = false;
                    self.view.hover = None;
                    self.tip_act = None;
                }
                self.left_window();
            }
        }
    }

    fn panel_event(&mut self, k: Kind) {
        let ox = self.ov[PANEL as usize].x as f32;
        let oy = self.ov[PANEL as usize].y as f32;
        self.poke();
        match k {
            Kind::Move(x, y) => {
                self.pcursor = (x + ox, y + oy);
                if let Some(w) = self.pdrag {
                    self.panel_slide(w, x + ox);
                }
                if let Some((w, x0, v0, moved)) = self.sub_drag {
                    let dx = (x - x0) / self.bar.scale;
                    let fast = if self.mods.shift_key() { 5.0 } else { 1.0 };
                    if moved || dx.abs() > 3.0 {
                        let (mut x0, mut v0) = (x0, v0);
                        if !moved {
                            // the value starts moving from where it was, with no jump
                            // over the 3 px dead zone
                            x0 = x;
                            if let Pw::SubNum(i) = w {
                                v0 = self.sub_num(i);
                            }
                            self.sub_drag_fast = fast;
                        } else if fast != self.sub_drag_fast {
                            // Shift pressed or let go mid-drag: go on from here
                            x0 = x;
                            if let Pw::SubNum(i) = w {
                                v0 = self.sub_num(i);
                            }
                            self.sub_drag_fast = fast;
                        }
                        self.sub_drag = Some((w, x0, v0, true));
                        let dx = (x - x0) / self.bar.scale;
                        if let Pw::SubNum(i) = w {
                            let v = v0 + dx * sub_num_step(i) * fast;
                            // drags snap leading and tracking to 0.25 %; typing keeps 4 decimals
                            let v = if i == 1 || i == 2 { (v * 4.0).round() / 4.0 } else { v };
                            self.set_sub_num(i, v);
                        }
                    }
                }
                if self.text_drag {
                    let at = panel::edit_at(x, true);
                    if let Some(e) = self.edit.as_mut().filter(|e| e.caret() != at) {
                        e.place(at, true);
                        self.pdirty = true;
                    }
                    return;
                }
                let h = panel::hit(&self.phits, x, y).map(|h| h.w);
                overlay_win::text_cursor(self.ov[PANEL as usize].id(), h.is_some_and(|w| is_text(w) && (!matches!(w, Pw::SubNum(_)) || self.text_field() == Some(w))));
                if h != self.phover {
                    self.phover = h;
                    self.pdirty = true;
                }
                self.hovering_bar = true;
            }
            Kind::Down(x, y, right) => {
                self.close_menu();
                let hit = panel::hit(&self.phits, x, y);
                if std::env::var_os("ARKVID_HITS").is_some() {
                    log(&format!("panel down at {},{}: {:?}", (x + ox).round(), (y + oy).round(), hit.map(|h| h.w)));
                }
                // a click away from the field being typed in applies it; a click away
                // from the weight menu closes it
                if self.sub_edit.is_some() && hit.map(|h| h.w) != self.sub_edit && !matches!(hit.map(|h| h.w), Some(Pw::SubFontPick(_))) {
                    self.sub_commit();
                }
                if self.sub_weights_open && !matches!(hit.map(|h| h.w), Some(Pw::SubWeight | Pw::SubWeightPick(_))) {
                    self.sub_weights_open = false;
                    self.pdirty = true;
                }
                if self.fmt_open.is_some() && !matches!(hit.map(|h| h.w), Some(Pw::CutFormat | Pw::ConvFormat | Pw::CutFormatPick(_) | Pw::ConvFormatPick(_) | Pw::Menu(u16::MAX))) {
                    self.fmt_open = None;
                    self.pdirty = true;
                }
                if self.kernels_open && !matches!(hit.map(|h| h.w), Some(Pw::FilterKernel | Pw::FilterKernelPick(_) | Pw::Menu(u16::MAX))) {
                    self.kernels_open = false;
                    self.pdirty = true;
                }
                if self.preset_del.is_some() && !matches!(hit.map(|h| h.w), Some(Pw::PresetDeleteYes | Pw::PresetDeleteNo)) {
                    self.preset_del = None;
                    self.pdirty = true;
                }
                if let Some(h) = hit {
                    if right && is_text(h.w) {
                        self.text_menu(h.w, x, y);
                        return;
                    }
                    // in the field being typed in, the mouse works on its text
                    if self.text_field() == Some(h.w) {
                        self.text_press(h.w, x);
                        return;
                    }
                    if h.slide.is_some() {
                        self.pdrag = Some(h.w);
                        if matches!(h.w, Pw::FilterSlider(_)) {
                            self.slide_from = self.filter_now();
                        }
                    }
                    if let Pw::SubNum(i) = h.w {
                        self.sub_drag = Some((h.w, x, self.sub_num(i), false));
                    } else {
                        self.panel_click(h.w, x + ox);
                    }
                }
            }
            Kind::Up(..) | Kind::Lost => {
                self.text_drag = false;
                self.ab_press(None);
                if let Some(from) = self.slide_from.take() {
                    self.ab_note(from);
                }
                if let Some((w, _, _, moved)) = self.sub_drag.take() {
                    if moved {
                        self.cfg.save();
                    } else if let Pw::SubNum(i) = w {
                        // a click without a drag types a value
                        self.sub_edit = Some(w);
                        self.edit = Some(Edit::all(substyle::fmt_n(self.sub_num(i).round_to(i), 4)));
                        self.pdirty = true;
                    }
                }
                if let Some(w) = self.pdrag.take() {
                    if matches!(w, Pw::SubSlider(_)) {
                        self.cfg.save();
                    } else if matches!(w, Pw::FilterSlider(_)) {
                        // the preset waits for Save; the video keeps it now
                        self.save_side();
                    } else {
                        self.save_side();
                    }
                }
            }
            Kind::Wheel(d) => {
                if self.kernels_open {
                    let max = filters::KERNELS.len() - 1 - KERNEL_ROWS;
                    let n = (d.abs().round().max(1.0)) as usize;
                    self.kernel_first = if d > 0.0 { self.kernel_first.saturating_sub(n) } else { (self.kernel_first + n).min(max) };
                    self.phover = None;
                    self.pdirty = true;
                } else if self.open == Some(Open::Act(Act::Filter)) {
                    let max = self.filter_scroll_max.get();
                    let n = (d.abs().round().max(1.0)) as usize;
                    let at = self.filter_scroll.min(max);
                    self.filter_scroll = if d > 0.0 { at.saturating_sub(n) } else { (at + n).min(max) };
                    self.phover = None;
                    self.pdirty = true;
                } else if self.sub_edit == Some(Pw::SubFont) {
                    let n = (d.abs().round().max(1.0)) as usize;
                    self.font_scroll = if d > 0.0 { self.font_scroll.min(self.font_scroll_max.get()).saturating_sub(n) } else { (self.font_scroll + n).min(self.font_scroll_max.get()) };
                    self.phover = None;
                    self.pdirty = true;
                } else if self.open == Some(Open::Act(Act::Sub)) {
                    self.sub_scroll = (self.sub_scroll - d * 32.0).clamp(0.0, self.sub_scroll_max.get());
                    self.pdirty = true;
                    // the rows moved under the cursor: the next move finds the new one
                    self.phover = None;
                }
            }
            Kind::Leave => {
                if self.pdrag.is_none() {
                    self.phover = None;
                    self.pdirty = true;
                    self.hovering_bar = false;
                }
            }
        }
    }

    fn drawer_event(&mut self, k: Kind) {
        self.poke();
        let ctrl = self.mods.control_key() || self.mods.super_key();
        let shift = self.mods.shift_key();
        let hit = |hits: &[DHit], x: f32, y: f32| hits.iter().find(|h| gfx::inside(&h.r, x, y)).map(|h| h.w);
        match k {
            Kind::Move(x, y) => {
                if let Some((row, y0, dragging)) = self.dpress {
                    if dragging || (y - y0).abs() > 6.0 * self.bar.scale {
                        if !dragging {
                            if !self.pl.sel.contains(&row) {
                                self.pl.click(row, false, false);
                            }
                            self.dpress = Some((row, y0, true));
                        }
                        let over_queue = matches!(hit(&self.dhits, x, y), Some(Dw::QueueZone | Dw::QueueRow(_) | Dw::QueueRemove(_)));
                        self.dstate.drop_queue = over_queue;
                        self.dstate.drop_at = if over_queue { None } else { Some(playlist::drop_index(&self.dhits, y, self.pl.items.len())) };
                        self.ddirty = true;
                        return;
                    }
                }
                let h = hit(&self.dhits, x, y);
                if h != self.dstate.hover {
                    self.dstate.hover = h;
                    self.ddirty = true;
                }
            }
            Kind::Down(x, y, right) => {
                self.close_menu();
                let Some(w) = hit(&self.dhits, x, y) else { return };
                match w {
                    Dw::Add => self.open_files_dialog(false),
                    Dw::Shuffle => {
                        let seed = START.get().map(|t| t.elapsed().as_nanos() as u64).unwrap_or(7);
                        self.pl.shuffle(seed);
                        self.sync_next();
                    }
                    Dw::Resume => {
                        self.cfg.resume_playback = !self.cfg.resume_playback;
                        self.cfg.save();
                        self.dstate.resume = self.cfg.resume_playback;
                        self.ddirty = true;
                        self.toast(if self.cfg.resume_playback { "Videos resume where you left them" } else { "Videos start from the beginning" });
                    }
                    Dw::Repeat => {
                        self.pl.repeat = !self.pl.repeat;
                        self.cfg.repeat_playlist = self.pl.repeat;
                        self.cfg.save();
                        self.sync_next();
                    }
                    Dw::Clear => {
                        self.pl.items.clear();
                        self.pl.queue.clear();
                        self.pl.sel.clear();
                        self.pl.cursor = None;
                        if matches!(self.pl.now, Some(playlist::Now::Item(_))) {
                            self.pl.now = Some(playlist::Now::None);
                        }
                        self.sync_next();
                    }
                    Dw::Close => self.toggle_drawer(),
                    Dw::Header(c) => {
                        self.pl.sort_by(c);
                        self.sync_next();
                    }
                    Dw::QueueRemove(i) => {
                        if i < self.pl.queue.len() {
                            self.pl.queue.remove(i);
                            self.sync_next();
                        }
                    }
                    Dw::QueueRow(_) | Dw::QueueZone => {}
                    Dw::Row(i) => {
                        if right {
                            if !self.pl.sel.contains(&i) {
                                self.pl.click(i, false, false);
                            }
                            self.pl.queue_selected();
                            self.sync_next();
                            self.toast("Added to Up next");
                        } else {
                            let dbl = matches!(self.dlast, Some((r, t)) if r == i && t.elapsed() < Duration::from_millis(400));
                            if dbl {
                                let e = self.pl.play_index(i);
                                self.play_entry(e);
                                self.dlast = None;
                            } else {
                                if !(self.pl.sel.contains(&i) && !ctrl && !shift) {
                                    self.pl.click(i, ctrl, shift);
                                }
                                self.dlast = Some((i, Instant::now()));
                                self.dpress = Some((i, y, false));
                            }
                        }
                    }
                }
                self.ddirty = true;
            }
            Kind::Up(..) | Kind::Lost => {
                if let Some((row, _, dragging)) = self.dpress.take().filter(|_| k != Kind::Lost) {
                    if dragging {
                        if self.dstate.drop_queue {
                            self.pl.queue_selected();
                            self.toast("Added to Up next");
                        } else if let Some(at) = self.dstate.drop_at {
                            self.pl.move_selected(at);
                        }
                        self.sync_next();
                    } else if !ctrl && !shift {
                        self.pl.click(row, false, false);
                    }
                }
                self.dstate.drop_at = None;
                self.dstate.drop_queue = false;
                self.ddirty = true;
            }
            Kind::Wheel(d) => {
                self.pl.scroll = (self.pl.scroll - d * 3.0 * 28.0 * self.bar.scale).max(0.0);
                self.ddirty = true;
            }
            Kind::Leave => {
                self.dstate.hover = None;
                self.ddirty = true;
            }
        }
    }

    /// The wheel over the video: Ctrl/Cmd steps frames, otherwise volume.
    fn wheel(&mut self, dy: f32) {
        self.hold_cancel();
        if self.mods.control_key() || self.mods.super_key() {
            // one wheel click is one frame (SPEC: Frame step)
            let n = dy.abs().round().max(1.0) as i32;
            let a = if dy > 0.0 { Act::FPrev } else { Act::FNext };
            for _ in 0..n {
                self.act(a, false, 0.0);
            }
        } else {
            self.cmd(&["add", "volume", &format!("{}", (dy * 5.0).round())]);
        }
    }

    fn key(&mut self, key: &Key) {
        self.hold_cancel();
        // a key closes a text field's menu; Esc does only that
        if self.menus.first().is_some_and(|m| m.level == menu::Level::Text) {
            self.close_menu();
            if matches!(key, Key::Named(NamedKey::Escape)) {
                return;
            }
        }
        let ctrl = self.mods.control_key() || self.mods.super_key();
        // Fullscreen: Alt+Enter on Windows, Ctrl+Cmd+F on the Mac, as other apps there;
        // Enter alone never (the user, 2026-12-19). The Enter that confirmed a file dialog
        // kept reaching the player and toggled it.
        #[cfg(not(target_os = "macos"))]
        let full = matches!(key, Key::Named(NamedKey::Enter)) && self.mods.alt_key();
        #[cfg(target_os = "macos")]
        let full = matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("f")) && self.mods.control_key() && self.mods.super_key();
        if full {
            self.toggle_fullscreen();
            return;
        }
        // a question that is open takes Enter (confirm) and Esc (cancel) before anything else
        let (enter, esc) = (matches!(key, Key::Named(NamedKey::Enter)), matches!(key, Key::Named(NamedKey::Escape)));
        if enter || esc {
            let answer = match self.open {
                Some(Open::ConfirmDelete(_)) => Some(if enter { Pw::DeleteYes } else { Pw::DeleteNo }),
                Some(Open::ConfirmRestore) => Some(if enter { Pw::RestoreYes } else { Pw::RestoreNo }),
                _ if self.preset_del.is_some() => Some(if enter { Pw::PresetDeleteYes } else { Pw::PresetDeleteNo }),
                _ => None,
            };
            if let Some(w) = answer {
                log(&format!("question answered by key: {w:?}"));
                self.panel_click(w, 0.0);
                self.pdirty = true;
                return;
            }
        }
        // Tab moves between a panel's fields
        if matches!(key, Key::Named(NamedKey::Tab)) && self.open == Some(Open::Act(Act::Sub)) {
            self.sub_tab(self.mods.shift_key());
            return;
        }
        if matches!(key, Key::Named(NamedKey::Tab)) && self.open == Some(Open::Act(Act::Filter)) {
            self.filter_tab(self.mods.shift_key());
            return;
        }
        // Esc closes the weight menu first
        if matches!(key, Key::Named(NamedKey::Escape)) && self.kernels_open {
            self.kernels_open = false;
            self.pdirty = true;
            return;
        }
        if matches!(key, Key::Named(NamedKey::Escape)) && self.sub_weights_open {
            self.sub_weights_open = false;
            self.pdirty = true;
            return;
        }
        // text field first
        if self.text_key(key) {
            return;
        }
        if self.edit.is_some() && self.sub_edit.is_some() {
            match key {
                Key::Named(NamedKey::Enter) => {
                    if self.sub_edit == Some(Pw::SubFont) {
                        self.pick_font(usize::MAX);
                    } else if self.sub_edit == Some(Pw::SubQuery) {
                        self.sub_commit();
                        self.search_words();
                    } else {
                        self.sub_commit();
                    }
                }
                Key::Named(NamedKey::Escape) => {
                    self.sub_edit = None;
                    self.edit = None;
                }
                _ => {}
            }
            self.pdirty = true;
            return;
        }
        if self.edit.is_some() {
            match key {
                Key::Named(NamedKey::Enter) => {
                    if self.open == Some(Open::Rename) {
                        self.rename_save();
                    } else if self.open == Some(Open::SubKey) {
                        self.subkey_save();
                    } else {
                        self.marker_save();
                    }
                }
                Key::Named(NamedKey::Escape) => {
                    self.edit = None;
                    self.open_panel(None);
                }
                _ => {}
            }
            self.pdirty = true;
            return;
        }
        // Up / Down / Enter in a panel with a list (snapshot, zoom, subtitles, markers,
        // filter presets) move and pick there instead (the user, 2026-12-02)
        if let (Key::Named(k @ (NamedKey::ArrowUp | NamedKey::ArrowDown | NamedKey::Enter)), Some(list)) = (key, self.key_list()) {
            self.key_nav(*k, &list);
            return;
        }
        let drawer_keys = self.drawer && !self.pl.sel.is_empty();
        // with the bar hidden these leave it hidden, as Left and Right do; the OSD says what
        // they did (the user, 2026-12-29)
        let quiet = !self.show && matches!(key, Key::Named(NamedKey::Space | NamedKey::ArrowUp | NamedKey::ArrowDown));
        match key {
            Key::Named(NamedKey::Space) => self.act(Act::Play, false, 0.0),
            // 5 s, Shift 10 s, Ctrl / Cmd 30 s; exact (mpv's default snapped to keyframes:
            // a 5 s press moved 9 s on a file with 8 s between keyframes)
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                let s = if ctrl { 30 } else if self.mods.shift_key() { 10 } else { 5 };
                let s = if matches!(key, Key::Named(NamedKey::ArrowLeft)) { -s } else { s };
                self.cmd(&["seek", &s.to_string(), "relative+exact"]);
                // with the bar hidden the seek is silent: the bar stays down, and a line
                // along the bottom shows where the video is
                if !self.show {
                    // a press while the line shows keeps it at full strength
                    let now = Instant::now();
                    let up = self.line_last.is_some() && self.seek_line.is_some_and(|t| t.elapsed().as_secs_f32() >= LINE_IN);
                    self.seek_line = Some(if up { now.checked_sub(Duration::from_secs_f32(LINE_IN)).unwrap_or(now) } else { now });
                    log("seek line: silent seek");
                    return;
                }
            }
            Key::Named(NamedKey::ArrowUp) => self.cmd(&["add", "volume", "5"]),
            Key::Named(NamedKey::ArrowDown) => self.cmd(&["add", "volume", "-5"]),
            Key::Named(NamedKey::PageUp) => self.act(Act::Prev, false, 0.0),
            Key::Named(NamedKey::PageDown) => self.act(Act::Next, false, 0.0),
            Key::Named(NamedKey::Enter) if drawer_keys => {
                if let Some(&i) = self.pl.sel.iter().next() {
                    let e = self.pl.play_index(i);
                    self.play_entry(e);
                }
            }
            Key::Named(NamedKey::Delete) if drawer_keys => {
                self.pl.remove_selected();
                self.sync_next();
                self.ddirty = true;
            }
            Key::Named(NamedKey::F2) => self.ask_rename(),
            // Ctrl+Enter (Cmd+Enter): the playing file in Finder or Explorer (ArkImage's key)
            Key::Named(NamedKey::Enter) if ctrl => self.reveal_playing(),
            // Del: the playing file to the bin; Shift+Del: for good. Both ask first.
            Key::Named(NamedKey::Delete) => self.ask_delete(self.mods.shift_key()),
            // Mac keyboards: the Delete key (Backspace) does what Del does on Windows
            Key::Named(NamedKey::Backspace) if cfg!(target_os = "macos") && drawer_keys => {
                self.pl.remove_selected();
                self.sync_next();
                self.ddirty = true;
            }
            Key::Named(NamedKey::Backspace) if cfg!(target_os = "macos") => self.ask_delete(self.mods.shift_key()),
            // Esc closes what is open first (a panel, the drawer, fullscreen); with nothing
            // open, it opens files
            Key::Named(NamedKey::Escape) => {
                if !self.menus.is_empty() {
                    self.close_menu();
                } else if self.open.is_some() {
                    self.open_panel(None);
                } else if self.drawer {
                    self.toggle_drawer();
                } else if self.is_fullscreen() {
                    self.toggle_fullscreen();
                } else {
                    self.open_files_dialog(true);
                }
            }
            Key::Character(c) => match (c.to_lowercase().as_str(), ctrl) {
                ("b", true) => {
                    let next = self.bar.style.next().to_u8();
                    self.set_bar_style(next);
                }
                ("o", true) => self.open_files_dialog(true),
                ("a", true) if self.drawer => {
                    self.pl.sel = (0..self.pl.items.len()).collect();
                    self.ddirty = true;
                }
                // F in picture-in-picture goes back to the full window, fullscreen
                ("f", false) if self.pip.is_some() => {
                    self.exit_pip();
                    if let Some(w) = &self.window {
                        w.set_fullscreen(Some(Fullscreen::Borderless(None)));
                    }
                }
                ("f", false) => self.toggle_fullscreen(),
                (",", false) => self.act(Act::FPrev, false, 0.0),
                (".", false) => self.act(Act::FNext, false, 0.0),
                ("m", false) => self.act(Act::Mute, false, 0.0),
                ("l", false) | ("c", false) => self.act(Act::Cut, false, 0.0),
                ("r", false) => self.act(Act::Loop, false, 0.0),
                // Ctrl+I (Cmd+I): the unfiltered snapshot, no menu
                ("i", true) => self.snapshot(false),
                ("i", false) => self.act(Act::PointA, false, 0.0),
                ("o", false) => self.act(Act::PointB, false, 0.0),
                ("w", false) => self.act(Act::Snap, false, 0.0),
                ("s", false) => self.act(Act::Sub, false, 0.0),
                // A: the next audio track, when there is more than one
                ("a", false) if self.audio_tracks.len() > 1 => {
                    let i = self.audio_tracks.iter().position(|t| t.2).map(|i| (i + 1) % self.audio_tracks.len()).unwrap_or(0);
                    self.pick_track(i);
                }
                ("k", false) if self.mods.shift_key() => self.act(Act::Markers, false, 0.0),
                ("x", false) => self.act(Act::Stop, false, 0.0),
                ("q", false) => self.act(Act::Convert, false, 0.0),
                ("z", false) => self.act(Act::Zoom, false, 0.0),
                ("b", false) => self.act(Act::Bars, false, 0.0),
                ("h", false) => self.act(Act::Hdr, false, 0.0),
                ("g", false) => self.act(Act::Color, false, 0.0),
                ("v", false) => self.act(Act::Filter, false, 0.0),
                ("d", false) => self.act(Act::Time, false, 0.0),
                ("u", false) => self.act(Act::Pip, false, 0.0),
                ("k", false) => {
                    let t = self.view.pos;
                    self.add_marker(t, false);
                }
                ("p", false) => self.toggle_drawer(),
                ("t", false) => self.act(Act::Top, false, 0.0),
                ("e", false) if drawer_keys => {
                    self.pl.queue_selected();
                    self.sync_next();
                    self.ddirty = true;
                    self.toast("Added to Up next");
                }
                // E: EZS Smooth Motion on for this video, or off (Disabled, folder too)
                ("e", false) => {
                    let m = if self.smooth_mode() > 0 { 0 } else { 1 };
                    self.pick_smooth(m);
                }
                // [ and ] step the speed through the slider's stops (SPEC: Keys)
                ("[", false) | ("-", false) => self.speed_step(-1),
                // = is the unshifted + key (the user's choice); + works too
                ("]", false) | ("=", false) | ("+", false) => self.speed_step(1),
                // subtitle sync, 50 ms a press: < shows them earlier, > later
                ("<", false) => self.sub_sync(-0.05),
                (">", false) => self.sub_sync(0.05),
                _ => {}
            },
            _ => {}
        }
        if !quiet {
            self.poke();
        }
    }
}

const ZOOMS: [(&str, &str); 6] = [
    ("fit", "Fit to screen"),
    ("fill", "Fill screen (crop)"),
    ("stretch", "Stretch"),
    ("50", "50% (half size)"),
    ("100", "100% (native pixels)"),
    ("200", "200%"),
];

const COLOR_NAMES: [&str; 8] = ["Brightness", "Contrast", "Saturation", "Gamma", "Temperature", "Shadows", "Midtones", "Highlights"];

impl ApplicationHandler<UserEv> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title(APP_TITLE.as_str())
            // test copies open without taking the keyboard: a key the user typed elsewhere
            // once reached a test window and took a snapshot
            .with_active(std::env::var_os("ARKVID_TEST_NOACTIVATE").is_none())
            .with_window_icon(icon::window_icon(32))
            .with_inner_size(LogicalSize::new(1280.0, 720.0))
            // always opens maximized; 1280x720 is the size it restores to
            .with_maximized(true)
            .with_min_inner_size(LogicalSize::new(1280.0, 540.0)) // the Panel bar needs 1264 px (ui::fit_tests)
            .with_window_level(if self.cfg.always_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_taskbar_icon(icon::window_icon(256));
        }
        // test copies: ARKVID_TEST_POS=x,y (screen pixels) puts the window on a monitor
        // the user does not work on; it still opens maximized there
        if let Some((x, y)) = std::env::var("ARKVID_TEST_POS").ok().and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some((x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?))
        }) {
            attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(x, y));
        }
        let window = Arc::new(el.create_window(attrs).expect("window"));
        mark("window");
        let hwnd = match window.window_handle().expect("handle").as_raw() {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            // the NSView, as mpv's wid takes it
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(h) => h.ns_view.as_ptr() as isize,
            _ => panic!("unsupported platform"),
        };
        self.hwnd = hwnd;
        overlay_win::hook_main(hwnd);
        #[cfg(target_os = "macos")]
        mac::hook_smart_zoom(hwnd);
        let wid = hwnd.to_string();
        let mut opts = MPV_OPTS.to_vec();
        #[cfg(windows)]
        opts.push(("wid", &wid));
        // mpv's child window took every dropped file for itself; without its target the
        // drop reaches ArkVid's window
        #[cfg(windows)]
        opts.push(("drag-and-drop", "no"));
        // macOS: mpv draws through the render API into our own layer (mac_video.rs);
        // the window is forced once that layer exists
        #[cfg(target_os = "macos")]
        {
            let _ = &wid;
            // media-controls is mpv's Mac video output's; mac_media.rs does it here
            // osc: mpv's Lua controller; the Mac libmpv is built without Lua, so the
            // option does not exist (setting it ended the app at start)
            opts.retain(|(k, _)| !["vo", "force-window", "media-controls", "osc"].contains(k));
            opts.push(("vo", "libmpv"));
        }
        let fonts = write_sub_fonts();
        let fonts = fonts.to_string_lossy();
        opts.push(("sub-fonts-dir", &fonts));
        // the size follows the screen until the user sets one
        if self.cfg.sub.size_auto {
            if let Some(m) = self.window.as_ref().and_then(|w| w.current_monitor()) {
                self.cfg.sub.size = substyle::default_size(m.size().height as f32);
            }
        }
        let style = self.cfg.sub.mpv_options();
        for (k, v) in &style {
            opts.push((k, v.as_str()));
        }
        let back = rewind_cache();
        log(&format!("rewind cache {back}"));
        opts.push(("demuxer-max-back-bytes", back));
        let vol = format!("{}", self.cfg.volume);
        opts.push(("volume", &vol));
        let ipc = std::env::var("ARKVID_IPC").unwrap_or_default();
        if !ipc.is_empty() {
            opts.push(("input-ipc-server", &ipc));
        }
        let mpv = Arc::new(mpv::Mpv::new(self.dll.as_deref(), &opts).unwrap_or_else(|e| fatal(&e)));
        mark("mpv");
        #[cfg(target_os = "macos")]
        {
            mac_video::attach(&mpv, hwnd).unwrap_or_else(|e| fatal(&e));
            let p = std::sync::Mutex::new(self.proxy.clone());
            mac_media::start(Box::new(move |m| {
                let a: Vec<String> = std::iter::once("arkvid-media".to_string()).chain(m.split(' ').map(String::from)).collect();
                let _ = p.lock().unwrap().send_event(UserEv::Message(a));
            }));
            let _ = mpv.set("force-window", "yes");
        }
        let p = self.proxy.clone();
        overlay_win::set_wake(Box::new(move || {
            let _ = p.send_event(UserEv::Wake);
        }));
        self.ov = (0..4).map(|i| Overlay::new(hwnd, i)).collect();
        for i in 0..MENU_LEVELS as u8 {
            self.ov.push(Overlay::new_popup(hwnd, MENU0 + i));
        }
        self.ov.push(Overlay::new(hwnd, LINE));
        self.ov.push(Overlay::new(hwnd, FPS));
        mark("overlays");
        for (key, cmd) in MEDIA_KEYS {
            let _ = mpv.command(&["keybind", key, cmd]);
        }
        spawn_events(mpv.clone(), self.proxy.clone());
        mark("media keys");
        let sz = window.inner_size();
        self.size = (sz.width, sz.height);
        self.bar.scale = window.scale_factor() as f32;
        // macOS: full screen at the last quit opens full screen (mac-handoff.md, item 11)
        #[cfg(target_os = "macos")]
        if self.cfg.fullscreen && self.restore.is_none() {
            self.fs_at = Some(Instant::now() + Duration::from_millis(500));
        }
        self.mpv = Some(mpv);
        self.apply_audio_device();
        mark("audio device");
        export::warm();
        self.window = Some(window);
        self.osd = Some(osd::Osd::new(hwnd as isize));
        let (tx, rx) = spawn_prober(self.dll.clone(), self.proxy.clone());
        self.dur_tx = Some(tx);
        self.dur_rx = Some(rx);
        let files = std::mem::take(&mut self.files);
        mark("osd and prober");
        if let Some(s) = self.restore.clone() {
            self.restore_session(s);
        } else if !files.is_empty() {
            self.add_files(files, true);
        }
        self.poll_view();
        mark("first status");
        self.poke();
        self.place_bar(true);
        self.maybe_offer_install();
        mark("file given to mpv");
    }

    fn user_event(&mut self, el: &ActiveEventLoop, e: UserEv) {
        if std::env::var_os("ARKVID_LOG_EVENTS").is_some() {
            log(&format!("user event {:?}", std::mem::discriminant(&e)));
        }
        if let UserEv::Update(o, _) = &e {
            log(&format!("update event: {o:?}"));
        }
        match e {
            UserEv::Update(update::Outcome::Found(v), _) => {
                log(&format!("update found: {v}"));
                self.updating = Some(v);
            }
            UserEv::Update(update::Outcome::Failed(e), manual) if manual || self.updating.is_some() => {
                self.updating = None;
                let m = errors::plain("Update failed", &e);
                self.osd(if m.starts_with("Update failed") { m } else { format!("Update failed: {m}") }, false);
            }
            UserEv::Update(update::Outcome::Ready(v), _) => {
                self.updating = None;
                // the new exe reopens this playlist and video at the exact position
                log(&format!("updated to {v}: restarting"));
                let s = self.backup_state();
                update::restart(&s);
                self.quit(el);
                return;
            }
            // a check the user asked for says how it went; the launch check stays quiet
            UserEv::Update(update::Outcome::UpToDate, true) => self.osd(format!("ArkVid {} is up to date", env!("CARGO_PKG_VERSION")), false),
            UserEv::Update(..) => {}
            UserEv::InstallAnswer(yes) => self.on_install_answer(yes),
            UserEv::SmoothAnswer(mode) => {
                log(&format!("smooth motion warning: {}", if mode > 0 { "go on" } else { "cancel" }));
                if mode > 0 {
                    self.set_smooth(mode);
                }
            }
            UserEv::FontList(r) => {
                if let Ok(v) = r {
                    self.gfonts = v;
                    self.pdirty = true;
                }
            }
            UserEv::FontInstalled(name, weight, r) => match r {
                Ok(()) => {
                    self.osd(format!("{} installed", gfonts::face_name(&name, weight)), false);
                    // libass reads its font folder when it starts: naming the folder again
                    // (written another way, so mpv sees a change) makes it read the new file
                    self.fonts_dir_flip = !self.fonts_dir_flip;
                    let dir = config::local_dir().join("fonts");
                    let dir = if self.fonts_dir_flip { dir.join(".") } else { dir };
                    let _ = self.mpv().set_async("sub-fonts-dir", &dir.to_string_lossy());
                    self.cfg.sub.font = name;
                    self.cfg.sub.weight = weight;
                    self.apply_sub_style();
                }
                Err(e) => self.osd(e, false),
            },
            UserEv::FileLoaded => self.on_file_loaded(),
            UserEv::EndFile => self.save_side(),
            UserEv::AudioReconfig => self.check_sound(),
            UserEv::Message(a) if a.first().map(String::as_str) == Some("arkvid-media") => match a.get(1).map(String::as_str) {
                Some("playpause") => self.act(Act::Play, false, 0.0),
                Some("play") => {
                    self.forward();
                    self.set("pause", "no");
                }
                Some("next") => self.act(Act::Next, false, 0.0),
                Some("prev") => self.act(Act::Prev, false, 0.0),
                Some("stop") => self.act(Act::Stop, false, 0.0),
                Some("pause") => self.set("pause", "yes"),
                // Control Center's position slider (macOS)
                Some("seekto") => {
                    if let Some(t) = a.get(2) {
                        self.cmd(&["seek", t, "absolute+exact"]);
                    }
                }
                _ => {}
            },
            UserEv::Message(a) => self.test_message(&a),
            UserEv::Open(files) => {
                if let Some(w) = &self.window {
                    w.set_minimized(false);
                    w.focus_window();
                }
                if !files.is_empty() {
                    self.add_files(files, true);
                }
            }
            UserEv::OpenHere(files, at, claim) => {
                // too late after a freeze: another window has them
                if claim.take() {
                    self.open_here(files, at);
                } else {
                    log(&format!("open here: answered too late, {files:?} went elsewhere"));
                }
            }
            #[cfg(windows)]
            UserEv::ShellOpen(files, claim) => {
                if !claim.take() {
                    log(&format!("explorer drop: answered too late, {files:?} went elsewhere"));
                } else if self.cfg.multi_instance {
                    // each file a window of its own
                    if let Ok(exe) = std::env::current_exe() {
                        for f in &files {
                            let _ = std::process::Command::new(&exe).arg("--new").arg(f).spawn();
                        }
                    }
                } else if !ipc::open_in_newest(&files) {
                    // COM asks any one of the open windows; the one opened last is this one.
                    // The call holds the whole selection, so it never joins the last files
                    self.opened_at = None;
                    self.open_here(files, ipc::now_ms());
                }
            }
            UserEv::Wake => {}
            UserEv::Snapshot(Ok((tmp, name))) => self.snapshot_save(&tmp, &name),
            UserEv::Deleted(p, forever, r) => {
                let name = Path::new(&p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(p.clone());
                match r {
                    Ok(()) if forever => self.osd(format!("Deleted {name}"), false),
                    Ok(()) if cfg!(target_os = "macos") => self.osd(format!("Moved {name} to the Trash"), false),
                    Ok(()) => self.osd(format!("Moved {name} to the Recycle Bin"), false),
                    Err(e) => self.toast(errors::plain("Could not delete the file", &e)),
                }
            }
            UserEv::Snapshot(Err(e)) => self.toast(errors::plain("Snapshot failed", &e)),
            // the first files Finder sends play here (they launched this window); later
            // ones go to the window opened last, or in Multi-instance mode to a new one
            #[cfg(target_os = "macos")]
            UserEv::FinderOpen(files) => {
                log(&format!("finder open {files:?}"));
                if self.mpv.is_none() {
                    // before the window: they open with it
                    self.files.extend(files);
                } else if !config::Config::read(&self.cfg.dir).multi_instance {
                    // Finder tells one running copy, not always the window opened last; that
                    // window gets the files even when this one is empty
                    if !ipc::open_in_newest(&files) {
                        self.open_here(files, ipc::now_ms());
                    }
                } else if self.video.is_none() && self.pl.items.is_empty() && self.restore.is_none() {
                    self.add_files(files, true);
                } else if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg("--new").args(&files).spawn();
                }
            }
            #[cfg(target_os = "macos")]
            UserEv::Quit => self.quit(el),
            UserEv::SmartZoom => {
                self.last_right = Some(Instant::now());
                self.right_double();
            }
            UserEv::Reopen => {
                if self.pip.is_some() {
                    log("Dock click: back to the full window");
                    self.exit_pip();
                }
            }
        }
        // No raise here: this ran on every event (400 a second with the mouse over a
        // panel), and each re-stack under the cursor made Windows send a mouse-leave, so
        // hover highlights blinked. mpv's video window is re-created when a file loads,
        // and on_file_loaded raises the overlays then.
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        if std::env::var_os("ARKVID_LOG_EVENTS").is_some() {
            log(&format!("window event {:?}", std::mem::discriminant(&ev)));
        }
        match ev {
            WindowEvent::CloseRequested => self.quit(el),
            // Windows runs its own loop while the window is dragged: no tick comes until
            // it ends, so the OSD follows each move here
            #[cfg(windows)]
            WindowEvent::Moved(_) => {
                // the menu belongs to where the window was: it closes when the window moves
                self.close_menu();
                self.title_press();
                self.place_osd();
                if self.pip.is_some() {
                    self.pip_moved = true;
                    self.place_shadow();
                }
            }
            // a click on the taskbar button minimizes the picture-in-picture window:
            // the full window comes back instead
            WindowEvent::Resized(s) if self.pip.is_some() && (s.width == 0 || self.window.as_ref().and_then(|w| w.is_minimized()) == Some(true)) => {
                log("picture-in-picture minimized: back to the full window");
                self.exit_pip();
            }
            WindowEvent::Resized(s) => {
                if self.pip.is_some() {
                    self.pip_moved = true;
                    self.place_shadow();
                }
                self.close_menu();
                self.size = (s.width, s.height);
                #[cfg(any(windows, target_os = "macos"))]
                if let Some(sm) = &self.smooth {
                    sm.resize(s.width, s.height);
                }
                // pictures of the old size are dropped while the size changes: no hang
                self.smooth_seen = None;
                self.place_bar(true);
                self.place_osd();
                self.pdirty = true;
                self.ddirty = true;
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.bar.scale = scale_factor as f32;
                #[cfg(target_os = "macos")]
                mac_video::set_scale(scale_factor);
                self.place_bar(true);
            }
            WindowEvent::CursorLeft { .. } => self.left_window(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_at = (position.x, position.y);
                #[cfg(target_os = "macos")]
                if mac::resize_move(self.hwnd, self.cursor_at) {
                    return;
                }
                if let Some((px, py)) = self.pip_press {
                    let s = self.bar.scale as f64;
                    if (position.x - px).abs() > 4.0 * s || (position.y - py).abs() > 4.0 * s {
                        self.pip_press = None;
                        self.last_click = None;
                        if let Some(Err(e)) = self.window.as_ref().map(|w| w.drag_window()) {
                            log(&format!("picture-in-picture drag: {e}"));
                        }
                    }
                }
                if self.pip.is_some() {
                    if let Some(w) = &self.window {
                        w.set_cursor(match self.pip_edge() {
                            Some(ResizeDirection::NorthWest | ResizeDirection::SouthEast) => CursorIcon::NwseResize,
                            Some(ResizeDirection::NorthEast | ResizeDirection::SouthWest) => CursorIcon::NeswResize,
                            Some(ResizeDirection::West | ResizeDirection::East) => CursorIcon::EwResize,
                            Some(_) => CursorIcon::NsResize,
                            None => CursorIcon::Default,
                        });
                    }
                }
                self.hovering_bar = false;
                if self.view.hover.is_some() && self.drag.is_none() {
                    self.view.hover = None;
                    self.tip_act = None;
                }
                self.last_move = Instant::now();
                self.show_cursor(true);
                // the bar shows only while the cursor is near it: the bar plus one bar height above
                let zone = self.size.1 as f64 - 2.0 * self.bar.height_px() as f64;
                if position.y >= zone {
                    self.poke();
                } else if self.open.is_none() && !self.drawer && self.drag.is_none() && !(self.video.is_none() && self.view.dur <= 0.0) {
                    if self.show {
                        log(&format!("cursor at y={:.0} above the bar zone {zone:.0}", position.y));
                    }
                    self.set_show(false);
                    self.show_cursor(true);
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Right, .. } => {
                if !self.right_double() {
                    self.open_menu();
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if !self.menus.is_empty() => {
                self.close_menu();
            }
            WindowEvent::Focused(false) => self.close_menu(),
            // picture-in-picture took the focus with no click in it (its taskbar button,
            // Alt+Tab): the full window comes back, unless a click follows at once
            WindowEvent::Focused(true) if self.pip.is_some() && self.pip_since.elapsed() > Duration::from_millis(700) && !overlay_win::sizing() => {
                self.pip_focus = Some(Instant::now());
            }
            // picture-in-picture: the video drags the window, its edges resize it
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if self.pip.is_some() => {
                self.pip_focus = None;
                // a double click goes back to the full window as it was
                let now = Instant::now();
                if self.pip_edge().is_none() && self.last_click.is_some_and(|t| now - t < Duration::from_millis(400)) {
                    self.last_click = None;
                    log("picture-in-picture double click: back to the full window");
                    self.exit_pip();
                    // undo the first click's play or pause
                    if !(self.video.is_none() && self.view.dur <= 0.0) {
                        self.act(Act::Play, false, 0.0);
                    }
                    return;
                }
                self.last_click = Some(now);
                // an edge resizes at once; the video drags once the cursor moves 4 px,
                // so a double click is not lost to the drag
                match self.pip_edge() {
                    Some(d) => {
                        #[cfg(target_os = "macos")]
                        {
                            use ResizeDirection as R;
                            let l = matches!(d, R::West | R::NorthWest | R::SouthWest);
                            let r = matches!(d, R::East | R::NorthEast | R::SouthEast);
                            let t = matches!(d, R::North | R::NorthWest | R::NorthEast);
                            let b = matches!(d, R::South | R::SouthWest | R::SouthEast);
                            mac::resize_start(self.hwnd, self.cursor_at, (l, r, t, b), self.pip_aspect as f64, ui::PIP_MIN_W as f64);
                        }
                        #[cfg(windows)]
                        if let Some(Err(e)) = self.window.as_ref().map(|w| w.drag_resize_window(d)) {
                            log(&format!("picture-in-picture resize: {e}"));
                        }
                    }
                    None => self.pip_press = Some(self.cursor_at),
                }
            }
            // a click that did not drag plays or pauses
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } if self.pip.is_some() => {
                #[cfg(target_os = "macos")]
                if mac::resize_end() {
                    self.save_pip_rect();
                    return;
                }
                if self.pip_press.take().is_some() && !(self.video.is_none() && self.view.dur <= 0.0) {
                    self.act(Act::Play, false, 0.0);
                }
            }
            WindowEvent::MouseInput { button: MouseButton::Right, .. } if self.pip.is_some() => {}
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                // with no file open, a click on the empty video opens files; a click that
                // only closes a panel or the drawer does not
                let idle = self.video.is_none() && self.view.dur <= 0.0;
                let closing = self.open.is_some() || self.drawer;
                self.open_panel(None);
                if idle && !closing {
                    self.last_click = None;
                    self.open_files_dialog(true);
                    return;
                }
                // a click pauses or plays at once; a double click goes fullscreen and
                // undoes its first click's pause, as MPC-HC (waiting to tell them apart would
                // delay every pause by the double-click time). A click that closes a panel
                // only closes it.
                let now = Instant::now();
                if self.last_click.is_some_and(|t| now - t < Duration::from_millis(400)) {
                    self.toggle_fullscreen();
                    if !idle {
                        self.act(Act::Play, false, 0.0);
                    }
                    self.last_click = None;
                } else {
                    if !idle && !closing {
                        self.act(Act::Play, false, 0.0);
                    }
                    self.last_click = Some(now);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y / 40.0) as f32,
                };
                // sideways scrolls (two-finger swipes) do nothing: no scrubbing, and with
                // Ctrl held they must not step a frame either
                if dy != 0.0 {
                    self.wheel(dy);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                self.mods_changed();
            }
            // is_synthetic: a key still held when the window gets the focus back. Enter that
            // closed the snapshot save dialog arrived so and toggled fullscreen.
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed => {
                let modifier = matches!(
                    event.logical_key,
                    Key::Named(NamedKey::Control | NamedKey::Shift | NamedKey::Alt | NamedKey::Super | NamedKey::Meta | NamedKey::AltGraph)
                );
                // a held Alt+Enter repeats: one press is one fullscreen
                let held_enter = event.repeat && matches!(event.logical_key, Key::Named(NamedKey::Enter));
                if !modifier && !held_enter {
                    self.key(&event.logical_key);
                }
            }
            WindowEvent::DroppedFile(p) => {
                self.drop_file(p.to_string_lossy().into_owned());
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.fs_at.is_some_and(|t| Instant::now() >= t) {
            self.fs_at = None;
            log(&format!("start full screen; now {}", self.is_fullscreen()));
            #[cfg(target_os = "macos")]
            mac::enter_fullscreen(self.hwnd);
        }
        // ARKVID_LOG: loop wakes and the slowest one per 5 s, to keep idle cost visible
        let tick = Instant::now();
        {
            static STAT: std::sync::Mutex<(u32, Option<Instant>, Duration)> = std::sync::Mutex::new((0, None, Duration::ZERO));
            let mut st = STAT.lock().unwrap();
            st.0 += 1;
            let t0 = *st.1.get_or_insert(tick);
            if t0.elapsed() >= Duration::from_secs(5) {
                log(&format!("{} loop wakes in 5 s", st.0));
                *st = (0, Some(tick), Duration::ZERO);
            }
        }
        #[cfg(windows)]
        stackdump::beat();
        if self.guard.is_some() && self.restore.is_none() && self.mpv.is_some() {
            let t = Instant::now();
            let s = self.backup_state();
            let t1 = t.elapsed();
            let g = self.guard.as_mut().unwrap();
            g.tick();
            let t2 = t.elapsed();
            g.state(s);
            if t.elapsed() > Duration::from_millis(100) {
                log(&format!("slow backup step: state {t1:?}, tick {t2:?}, send {:?}", t.elapsed()));
            }
        }
        if self.mpv.is_none() {
            return;
        }
        #[cfg(target_os = "macos")]
        overlay_win::check_lost();
        self.overlay_events();
        self.title_press();
        self.poll_jobs();
        self.hold_tick();
        self.smooth_tick();
        self.poll_view();
        self.stream_watch();
        let now = Instant::now();
        // the position is saved every 5 s while playing
        if self.video.is_some() && now - self.last_save > Duration::from_secs(5) {
            self.last_save = now;
            self.side.position = self.view.pos;
            self.save_side();
        }
        // with no file open the bar stays up: there is nothing to watch
        let idle = self.video.is_none() && self.view.dur <= 0.0;
        let busy = idle || self.open.is_some() || self.drawer || self.hovering_bar || self.drag.is_some();
        if self.show && !busy && now - self.last_move > IDLE_HIDE {
            self.set_show(false);
        }
        if !self.show && !self.cursor_hidden && self.is_fullscreen() && now - self.last_move > IDLE_HIDE {
            self.show_cursor(false);
        }
        let target = if self.show { 1.0 } else { 0.0 };
        let (from, t0) = self.fade_from;
        let k = ((now - t0).as_secs_f32() / ANIM.as_secs_f32()).min(1.0);
        let e = 1.0 - (1.0 - k) * (1.0 - k);
        self.alpha = from + (target - from) * e;
        let fading = k < 1.0;
        if !fading && self.was_fading {
            log(&format!("fade to {target} done after {} ms", (now - t0).as_millis()));
        }
        self.was_fading = fading;
        self.glass_follow();
        if self.alpha <= 0.0 && !self.show {
            self.ov[BAR as usize].set_visible(false);
        } else {
            self.place_bar(false);
        }
        // picture-in-picture: focus with no click brings the full window back; a moved
        // or resized window is remembered
        // a resize from the bar's edge activates the window too: not a taskbar click
        if overlay_win::sizing() {
            self.pip_focus = None;
        }
        if self.pip_focus.is_some_and(|t| t.elapsed() > Duration::from_millis(250)) {
            log("picture-in-picture focused from outside: back to the full window");
            self.exit_pip();
        }
        // a new video with another shape: the larger side stays, the other follows
        if self.pip.is_some() {
            let a = self.video_aspect();
            if (a - self.pip_aspect).abs() > 0.002 {
                self.pip_aspect = a;
                overlay_win::set_aspect(a);
                if let Some(w) = self.window.clone() {
                    let s = w.inner_size();
                    let (pw, ph) = pip_shape(s.width.max(s.height), a);
                    let _ = w.request_inner_size(PhysicalSize::new(pw, ph));
                    // it keeps its gaps to the nearest screen corner
                    if let Ok(p) = w.outer_position() {
                        let old = (p.x, p.y, s.width, s.height);
                        let (x, y) = pip_anchor(monitor_of(&w, old), old, (pw, ph));
                        w.set_outer_position(PhysicalPosition::new(x, y));
                    }
                }
            }
        }
        self.settings_follow();
        if self.pip_moved && self.pip.is_some() && self.drag.is_none() {
            self.pip_moved = false;
            self.save_pip_rect();
        }
        // hover blends: redraw while one moves
        let mut hover_moving = false;
        if self.pfades.follow(self.phover.filter(|_| self.open.is_some())) {
            self.pdirty = true;
            hover_moving = true;
        }
        if self.bfades.follow(self.view.hover) {
            hover_moving = true;
        }
        self.view.hov = self.bfades.now();
        for i in 0..self.menus.len() {
            let h = self.menus[i].hover;
            if self.menus[i].fades.follow(h) {
                hover_moving = true;
                self.show_menu(i);
            }
        }
        if self.open.is_some() && self.pdirty {
            self.build_panel();
        }
        if self.drawer && self.ddirty {
            self.place_drawer();
        }
        self.place_tip();
        self.place_osd();
        self.place_line();
        self.place_fps();
        self.menu_scroll_tick();
        // no "playing, so go forward" check here: frame-step unpauses for one frame, and
        // such a check turned back steps into forward ones. Every way to play calls forward().
        self.check_back_step();
        if let Some(t) = self.play_until {
            if Instant::now() > t || self.mpv().get("pause").as_deref() == Some("no") {
                self.play_until = None;
            } else {
                self.set("pause", "no");
            }
        }
        if self.osd_msg.as_ref().is_some_and(|m| m.2.elapsed() >= Duration::from_secs_f32(OSD_HOLD + OSD_FADE)) {
            self.osd_msg = None;
        }
        // the frosted video under a showing OSD moves: 30 frames a second
        // the OSD's frosted video moves under it while it shows
        let osd_live = self.osd_msg.is_some() || self.updating.is_some() || self.menu_scrolling.is_some() || self.back_expect.is_some() || self.play_until.is_some();
        let next = if self.seek_line.is_some() {
            // the seek line's fade: 60 steps a second
            now + Duration::from_millis(16)
        } else if osd_live {
            now + Duration::from_millis(33)
        } else if fading || hover_moving || self.tip_moving() || self.drag.is_some() || self.pdrag.is_some() || self.hold.is_some() {
            now + Duration::from_millis(16)
        } else if self.show || self.toast.is_some() || self.osd_msg.is_some() || self.tip_act.is_some() {
            // wake at the bar's hide time, unless that is past: the bar is kept up (no file,
            // a panel, the cursor on it), and a past time woke the loop every 4 ms
            let hide_at = self.last_move + IDLE_HIDE + Duration::from_millis(1);
            let soon = now + Duration::from_millis(100);
            if hide_at > now { soon.min(hide_at) } else { soon }
        } else {
            // while a video plays, the backup gets the position 4 times a second
            let playing = self.guard.is_some() && self.video.is_some() && !self.view.paused;
            now + Duration::from_millis(if playing { 250 } else { 500 })
        };
        if let Some(t) = self.filter_saved_at {
            if t.elapsed() >= SAVED_CHECK {
                self.filter_saved_at = None;
                self.pdirty = true;
                if self.open.is_some() {
                    self.build_panel();
                }
            }
        }
        let next = match self.filter_saved_at {
            Some(t) => next.min(t + SAVED_CHECK),
            None => next,
        };
        el.set_control_flow(ControlFlow::WaitUntil(next.max(now + Duration::from_millis(4))));
    }
}

impl App {
    /// Test hooks, only with ARKVID_IPC: `script-message arkvid-mods ctrl,shift`
    /// sets the held modifiers as winit would report them; `arkvid-mods none`
    /// releases them; `arkvid-wheel <notches>` sends a wheel turn.
    fn test_message(&mut self, a: &[String]) {
        if std::env::var_os("ARKVID_IPC").is_none() {
            return;
        }
        match a.first().map(String::as_str) {
            // arkvid-freeze <ms>: hold the main thread, to test the watchdog
            Some("arkvid-freeze") => {
                let ms = a.get(1).and_then(|v| v.parse().ok()).unwrap_or(4000);
                std::thread::sleep(Duration::from_millis(ms));
            }
            // arkvid-crash: end the process as a crash would, to test the backup
            Some("arkvid-crash") => std::process::abort(),
            // arkvid-step-back / arkvid-play: ArkVid's own back step and play
            Some("arkvid-step-back") => self.act(Act::FPrev, false, 0.0),
            Some("arkvid-play") => self.act(Act::Play, false, 0.0),
            // arkvid-menu-scroll <menu> <-1|1>: as if the cursor rested on a scroll strip
            Some("arkvid-menu-scroll") => {
                let i = a.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                let d = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(1);
                self.menu_scrolling = Some((i, d));
            }
            // arkvid-edit <text>: set the open text field; arkvid-enter: press Enter in it
            Some("arkvid-edit") => {
                self.edit = Some(Edit::end(a.get(1).cloned().unwrap_or_default()));
                self.pdirty = true;
            }
            Some("arkvid-enter") => self.key(&Key::Named(NamedKey::Enter)),
            // arkvid-keypress tab|esc|<char>: a key as the window gets it
            Some("arkvid-keypress") => match a.get(1).map(String::as_str) {
                Some("tab") => self.key(&Key::Named(NamedKey::Tab)),
                Some("esc") => self.key(&Key::Named(NamedKey::Escape)),
                Some("del") => self.key(&Key::Named(NamedKey::Delete)),
                Some("enter") => self.key(&Key::Named(NamedKey::Enter)),
                Some("up") => self.key(&Key::Named(NamedKey::ArrowUp)),
                Some("down") => self.key(&Key::Named(NamedKey::ArrowDown)),
                Some("left") => self.key(&Key::Named(NamedKey::ArrowLeft)),
                Some("right") => self.key(&Key::Named(NamedKey::ArrowRight)),
                Some("space") => self.key(&Key::Named(NamedKey::Space)),
                Some("back") => self.key(&Key::Named(NamedKey::Backspace)),
                Some("home") => self.key(&Key::Named(NamedKey::Home)),
                Some("end") => self.key(&Key::Named(NamedKey::End)),
                Some("f2") => self.key(&Key::Named(NamedKey::F2)),
                Some(c) => self.key(&Key::Character(c.into())),
                None => {}
            },
            #[cfg(target_os = "macos")]
            Some("arkvid-smart-zoom") => mac::test_smart_zoom(self.hwnd),
            Some("arkvid-pip") => self.act(Act::Pip, false, 0.0),
            // arkvid-smooth: the Smooth motion button; arkvid-smooth-stats logs its counts
            // arkvid-smooth <0|1|2>: Disabled, Enabled, Enabled only for this folder
            Some("arkvid-smooth") => self.pick_smooth(a.get(1).and_then(|m| m.parse().ok()).unwrap_or(1)),
            // arkvid-smooth-engine ezs|apple: the Mac's engine, as the menu sets it
            #[cfg(target_os = "macos")]
            Some("arkvid-smooth-engine") => self.pick_engine((a.get(1).map(String::as_str) == Some("apple")) as u8),
            // arkvid-multi: the Multi-instance mode row
            Some("arkvid-multi") => self.menu_act(menu::Item::MultiInstance),
            // arkvid-smooth-multi: the Multi-GPU row
            Some("arkvid-smooth-multi") => self.menu_act(menu::Item::SmoothMulti),
            // arkvid-smooth-card <row>: the menu's card row (0 the fastest card)
            Some("arkvid-smooth-card") => self.menu_act(menu::Item::SmoothCard(a.get(1).and_then(|m| m.parse().ok()).unwrap_or(0))),
            // arkvid-smooth-break error|hang: the smoothing thread fails that way
            #[cfg(any(windows, target_os = "macos"))]
            Some("arkvid-smooth-break") => {
                if let Some(sm) = &self.smooth {
                    sm.test_break(if a.get(1).map(String::as_str) == Some("hang") { 2 } else { 1 });
                }
            }
            Some("arkvid-smooth-stats") => {
                #[cfg(any(windows, target_os = "macos"))]
                if let Some(sm) = &self.smooth {
                    let (m, h, p) = sm.counts();
                    log(&format!("smooth stats: made {m}, held {h}, shown {p}, latency {:.1} ms", sm.latency().as_secs_f64() * 1000.0));
                }
            }
            // arkvid-style: the Bar style panel, as its button opens it
            // arkvid-audio-track <row>: a row of the Audio track menu; arkvid-sub-file <path>:
            // what Load File does with the chosen file
            Some("arkvid-audio-track") => self.pick_track(a.get(1).and_then(|v| v.parse().ok()).unwrap_or(0)),
            Some("arkvid-sub-file") => {
                if let Some(p) = a.get(1) {
                    self.load_sub(p);
                }
            }
            Some("arkvid-style") => self.act(Act::Style, false, 0.0),
            Some("arkvid-subsearch") => self.search_subs(false),
            // arkvid-restart: act as if an update was swapped in
            Some("arkvid-restart") => {
                let _ = self.proxy.send_event(UserEv::Update(update::Outcome::Ready("test".into()), false));
            }
            // arkvid-drop <path>: as a file dropped on the window
            Some("arkvid-drop") => {
                if let Some(p) = a.get(1) {
                    self.drop_file(p.clone());
                }
            }
            Some("arkvid-mods") => {
                let spec = a.get(1).map(String::as_str).unwrap_or("none");
                let mut m = ModifiersState::empty();
                for k in spec.split(',') {
                    match k {
                        "ctrl" => m |= ModifiersState::CONTROL,
                        "shift" => m |= ModifiersState::SHIFT,
                        "alt" => m |= ModifiersState::ALT,
                        "cmd" => m |= ModifiersState::SUPER,
                        _ => {}
                    }
                }
                self.mods = m;
                self.mods_changed();
            }
            // macOS test hook: a click or move at window pixel (x, y), sent through the
            // window as AppKit events (posted mouse events never reach a background app)
            #[cfg(target_os = "macos")]
            // macOS test hook: layer draws and spare draws so far
            #[cfg(target_os = "macos")]
            Some("arkvid-draws") => {
                let (l, sp) = mac_video::draws();
                log(&format!("draws: layer {l} spare {sp}"));
            }
            #[cfg(target_os = "macos")]
            Some("arkvid-dump-video") => mac_video::dump_to(a.get(1).map(String::as_str).unwrap_or("")),
            #[cfg(target_os = "macos")]
            Some("arkvid-key") => mac::test_key(self.hwnd, a.get(1).map(String::as_str).unwrap_or("")),
            #[cfg(target_os = "macos")]
            Some("arkvid-click") => {
                let n = |i: usize| a.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                mac::test_mouse(self.hwnd, n(1), n(2), a.get(3).map(String::as_str).unwrap_or("left"));
            }
            // a cursor move over the bar, in window pixels as ARKVID_HITS logs them: posted
            // moves get an instant mouse-leave
            Some("arkvid-bar-move") => {
                let n = |i: usize| a.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                let top = self.size.1 as f32 - self.bar.height_px() as f32;
                // arkvid-bar-move <x> <y> [down|up]: a press or release there
                match a.get(3).map(String::as_str) {
                    Some("down") => self.bar_event(Kind::Down(n(1), n(2) - top, false)),
                    Some("up") => self.bar_event(Kind::Up(n(1), n(2) - top)),
                    Some("lost") => self.bar_event(Kind::Lost),
                    _ => self.bar_event(Kind::Move(n(1), n(2) - top)),
                }
            }
            // a cursor move or press in the open panel, in window pixels
            Some("arkvid-panel") => {
                let n = |i: usize| a.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                let (ox, oy) = (self.ov[PANEL as usize].x as f32, self.ov[PANEL as usize].y as f32);
                let (x, y) = (n(1) - ox, n(2) - oy);
                match a.get(3).map(String::as_str) {
                    Some("down") => self.panel_event(Kind::Down(x, y, false)),
                    Some("right") => self.panel_event(Kind::Down(x, y, true)),
                    Some("up") => self.panel_event(Kind::Up(x, y)),
                    Some("wheel") => self.panel_event(Kind::Wheel(n(4))),
                    _ => self.panel_event(Kind::Move(x, y)),
                }
            }
            Some("arkvid-wheel") => {
                let n: f32 = a.get(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                self.wheel(n);
            }
            _ => {}
        }
    }

    fn maybe_offer_install(&mut self) {
        #[cfg(windows)]
        {
            let ask = std::env::var_os("ARKVID_ASK_INSTALL").is_some() || !cfg!(debug_assertions);
            if !ask || self.cfg.install_offered || install::is_installed() || install::running_installed() {
                return;
            }
            self.cfg.install_offered = true;
            self.cfg.save();
            // The question runs on its own thread, apart from the window. Asked inside
            // the window's event loop, it never appeared: a message box shows only once
            // its thread's queue is idle, and the loading window kept it busy (0.6.6
            // copy: the box stayed hidden on another monitor, the window disabled, 87% of
            // a core). The answer comes back as an event; the window stays usable.
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let yes = install::ask_install(0);
                let _ = proxy.send_event(UserEv::InstallAnswer(yes));
            });
        }
    }

    fn on_install_answer(&mut self, yes: bool) {
        #[cfg(windows)]
        if yes {
            match install::install() {
                Ok(_) => {
                    install::open_default_apps();
                    self.cfg = Config::load();
                    self.toast("ArkVid is installed");
                }
                Err(e) => self.toast(errors::plain("Install failed", &e)),
            }
        }
        #[cfg(not(windows))]
        let _ = yes;
    }
}

/// Media keys, as mpv names them, and what they do. Play and pause go to mpv directly;
/// next, previous and stop go through ArkVid's own playlist (`media_key`). mpv's default
/// bindings are off (input-default-bindings), so nothing else answers them.
const MEDIA_KEYS: &[(&str, &str)] = &[
    ("PLAYPAUSE", "script-message arkvid-media playpause"),
    ("PLAY", "script-message arkvid-media play"),
    ("PAUSE", "set pause yes"),
    ("STOP", "script-message arkvid-media stop"),
    ("NEXT", "script-message arkvid-media next"),
    ("PREV", "script-message arkvid-media prev"),
    ("FORWARD", "seek 10 relative+exact"),
    ("REWIND", "seek -10 relative+exact"),
];

/// mpv events on their own thread; every event wakes the UI.
fn spawn_events(mpv: Arc<mpv::Mpv>, proxy: EventLoopProxy<UserEv>) {
    std::thread::spawn(move || loop {
        let (ev, args) = mpv.wait_event_args(-1.0);
        let u = match ev {
            mpv::EVENT_SHUTDOWN => break,
            mpv::EVENT_FILE_LOADED => UserEv::FileLoaded,
            mpv::EVENT_END_FILE => UserEv::EndFile,
            mpv::EVENT_AUDIO_RECONFIG => UserEv::AudioReconfig,
            mpv::EVENT_CLIENT_MESSAGE => UserEv::Message(args),
            mpv::EVENT_PLAYBACK_RESTART => {
                // the first one after a start is what the user waits for
                log("picture");
                UserEv::Wake
            }
            _ => UserEv::Wake,
        };
        let _ = proxy.send_event(u);
    });
}

/// A second, silent mpv that reads each playlist file's duration.
fn spawn_prober(dll: Option<PathBuf>, proxy: EventLoopProxy<UserEv>) -> (Sender<String>, Receiver<(String, f64)>) {
    let (tx, rx) = channel::<String>();
    let (otx, orx) = channel::<(String, f64)>();
    std::thread::spawn(move || {
        let opts = [("vo", "null"), ("ao", "null"), ("idle", "yes"), ("pause", "yes"), ("msg-level", "all=no"), ("load-scripts", "no"), ("ytdl", "no")];
        let Ok(m) = mpv::Mpv::new(dll.as_deref(), &opts) else { return };
        for path in rx {
            if m.command(&["loadfile", &path]).is_err() {
                continue;
            }
            let t0 = Instant::now();
            let mut dur = None;
            while t0.elapsed() < Duration::from_secs(5) {
                match m.wait_event(1.0) {
                    mpv::EVENT_FILE_LOADED => {
                        dur = m.get("duration").and_then(|s| s.parse::<f64>().ok());
                        break;
                    }
                    mpv::EVENT_END_FILE => break,
                    _ => {}
                }
            }
            let _ = m.command(&["stop"]);
            if let Some(d) = dur {
                let _ = otx.send((path, d));
                let _ = proxy.send_event(UserEv::Wake);
            }
        }
    });
    (tx, orx)
}

struct MenuPt {
    x: i32,
    y: i32,
}

fn fatal(msg: &str) -> ! {
    show_error(msg);
    std::process::exit(1)
}

fn show_error(msg: &str) {
    eprintln!("ArkVid: {msg}");
    let msg = &errors::plain("ArkVid could not start", msg);
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
        let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        MessageBoxW(std::ptr::null_mut(), w(msg).as_ptr(), w("ArkVid").as_ptr(), MB_ICONERROR);
    }
    #[cfg(target_os = "macos")]
    mac::alert("ArkVid", msg);
}

/// Write the shader files mpv reads, once per run.
fn write_shaders() -> PathBuf {
    let dir = config::local_dir().join("shaders");
    let _ = std::fs::create_dir_all(&dir);
    let px = include_str!("../assets/shaders/pixelart.glsl");
    let files = [
        ("color.glsl", include_str!("../assets/shaders/color.glsl").to_string()),
        ("glass.glsl", include_str!("../assets/shaders/glass.glsl").to_string()),
        ("sharpen.glsl", include_str!("../assets/shaders/sharpen.glsl").to_string()),
        ("easu.glsl", include_str!("../assets/shaders/easu.glsl").to_string()),
        ("pixelart-20.glsl", px.replace("#define MODE 20", "#define MODE 20")),
        ("pixelart-21.glsl", px.replace("#define MODE 20", "#define MODE 21")),
    ];
    for (n, body) in files {
        let p = dir.join(n);
        if std::fs::read_to_string(&p).ok().as_deref() != Some(body.as_str()) {
            let _ = std::fs::write(&p, body);
        }
    }
    dir
}

/// Write the subtitle font files mpv reads (Plus Jakarta Sans, OFL), once per change.
fn write_sub_fonts() -> PathBuf {
    let dir = config::local_dir().join("fonts");
    let _ = std::fs::create_dir_all(&dir);
    let files: [(&str, &[u8]); 8] = [
        ("Figtree-Regular.ttf", include_bytes!("../assets/fonts/subs/Figtree-Regular.ttf")),
        ("Figtree-Italic.ttf", include_bytes!("../assets/fonts/subs/Figtree-Italic.ttf")),
        ("Figtree-Bold.ttf", include_bytes!("../assets/fonts/subs/Figtree-Bold.ttf")),
        ("Figtree-BoldItalic.ttf", include_bytes!("../assets/fonts/subs/Figtree-BoldItalic.ttf")),
        ("PlusJakartaSans-Regular.ttf", include_bytes!("../assets/fonts/subs/PlusJakartaSans-Regular.ttf")),
        ("PlusJakartaSans-Italic.ttf", include_bytes!("../assets/fonts/subs/PlusJakartaSans-Italic.ttf")),
        ("PlusJakartaSans-Bold.ttf", include_bytes!("../assets/fonts/subs/PlusJakartaSans-Bold.ttf")),
        ("PlusJakartaSans-BoldItalic.ttf", include_bytes!("../assets/fonts/subs/PlusJakartaSans-BoldItalic.ttf")),
    ];
    for (n, body) in files {
        let p = dir.join(n);
        if std::fs::metadata(&p).map(|m| m.len()).ok() != Some(body.len() as u64) {
            let _ = std::fs::write(&p, body);
        }
    }
    dir
}

/// Where a tooltip of `pw` x `ph` goes for a cursor hotspot at `cx`,`cy` in a window
/// `ww` wide: upper left, else upper right, and below the arrow when the top is too close.
fn tip_spot(cx: f32, cy: f32, pw: f32, ph: f32, ww: f32, s: f32) -> (f32, f32) {
    let (gap, edge, arrow) = (8.0 * s, 8.0 * s, 32.0 * s);
    let left = cx - gap - pw;
    let x = if left >= edge || cx + gap + pw > ww - edge { left } else { cx + gap };
    let above = cy - gap - ph;
    let y = if above >= edge { above } else { cy + arrow };
    (x, y)
}

fn main() {
    let _ = START.set(Instant::now());
    #[cfg(windows)]
    mark(&format!("main, {} ms after Windows made the process", process_age_ms()));
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    {
        if args.iter().any(|a| a == "--uninstall") {
            match install::uninstall() {
                Ok(()) => std::process::exit(0),
                Err(e) => fatal(&e),
            }
        }
        if args.iter().any(|a| a == "--install") {
            match install::install() {
                Ok(p) => {
                    println!("installed {}", p.display());
                    std::process::exit(0)
                }
                Err(e) => fatal(&e),
            }
        }
    }
    // --make-patch <old exe> <new exe> <patch>: the publish script's delta step
    // the order Previous / Next walks from one file, written to a text file
    if args.first().map(String::as_str) == Some("--folder-order") && args.len() >= 3 {
        let (k, v) = folder::order(std::path::Path::new(&args[1]));
        let dir = std::path::Path::new(&args[1]).parent().unwrap_or(std::path::Path::new("."));
        let mut out = format!("{k:?} explorer sort {:?}\n", folder::explorer_sort(dir));
        for p in v {
            out.push_str(&format!("{}\n", p.display()));
        }
        let _ = std::fs::write(&args[2], out);
        return;
    }
    if args.first().map(String::as_str) == Some("--make-patch") && args.len() >= 4 {
        let (old, new) = (std::fs::read(&args[1]), std::fs::read(&args[2]));
        let r = match (old, new) {
            (Ok(o), Ok(n)) => delta::make(&o, &n).and_then(|p| std::fs::write(&args[3], &p).map(|_| p.len()).map_err(|e| e.to_string())),
            _ => Err("cannot read the exes".into()),
        };
        match r {
            Ok(n) => {
                println!("patch {n} bytes");
                std::process::exit(0)
            }
            Err(e) => fatal(&e),
        }
    }
    // --make-mac-patch <old .app> <new .app> <patch>: the Mac release step (scripts/mac-release.sh)
    #[cfg(target_os = "macos")]
    if args.first().map(String::as_str) == Some("--make-mac-patch") && args.len() >= 4 {
        match macpatch::make(Path::new(&args[1]), Path::new(&args[2])).and_then(|p| std::fs::write(&args[3], &p).map(|_| p.len()).map_err(|e| e.to_string())) {
            Ok(n) => {
                println!("patch {n} bytes");
                std::process::exit(0)
            }
            Err(e) => fatal(&e),
        }
    }
    // --apply-mac-patch <old .app> <patch> <out .app>: checks a patch as the updater runs it
    #[cfg(target_os = "macos")]
    if args.first().map(String::as_str) == Some("--apply-mac-patch") && args.len() >= 4 {
        match std::fs::read(&args[2]).map_err(|e| e.to_string()).and_then(|p| macpatch::apply(Path::new(&args[1]), &p, Path::new(&args[3]))) {
            Ok(()) => std::process::exit(0),
            Err(e) => fatal(&e),
        }
    }
    // --backup <crashes>: wait as the crash backup; on a crash, become the window
    let mut takeover = None;
    // --fix-channels <pid>: the live channel repair, in a process of its own (chanvol.rs)
    #[cfg(windows)]
    if args.first().map(String::as_str) == Some("--fix-channels") {
        for l in chanvol::repair_live(args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0)) {
            println!("{l}");
        }
        std::process::exit(0);
    }
    if args.first().map(String::as_str) == Some("--backup") {
        let n = |i: usize| args.get(i).and_then(|n| n.parse().ok()).unwrap_or(0);
        match backup::run_backup(n(1), n(2)) {
            Some(t) => takeover = Some(t),
            None => std::process::exit(0),
        }
    }
    // --resume <pid> <state file>: started by an update; reopen what the old exe played
    let mut updated = false;
    if args.first().map(String::as_str) == Some("--resume") && args.len() >= 3 {
        let pid = args[1].parse().unwrap_or(0);
        if let Some(state) = update::take_resume(pid, Path::new(&args[2])) {
            takeover = Some(backup::Takeover { crashes: 0, state });
        }
        updated = true;
    }
    update::cleanup();
    let dll = libinit::prepare().unwrap_or_else(|e| fatal(&e));
    mark("libraries unpacked");
    #[cfg(target_os = "macos")]
    filelock::sweep();
    // Windows' stored per-program channel volumes, all near zero, silence this exe with
    // every visible setting right (chanvol.rs): repaired before any sound opens
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        for f in chanvol::repair(&exe) {
            log(&format!("Windows volume store {f}"));
        }
    }
    mark("volume store checked");
    // Test hook: --export <src> <a> <b> <lossless|smart|h264|h265> <scale> runs one export.
    if args.first().map(String::as_str) == Some("--export") && args.len() >= 6 {
        let (tx, rx) = channel();
        let mode = match args[4].as_str() { "lossless" => export::Mode::Lossless, "h264" => export::Mode::H264, "h265" => export::Mode::H265, "prores" => export::Mode::ProRes, "av1" => export::Mode::Av1, _ => export::Mode::Smart };
        // a and b both "all": the whole file (Quick Convert)
        let range = (args[2] != "all").then(|| (args[2].parse().unwrap_or(0.0), args[3].parse().unwrap_or(0.0)));
        // absolute: the encode runs in a temp folder
        let src = std::path::absolute(&args[1]).unwrap_or_else(|_| PathBuf::from(&args[1]));
        // ARKVID_EXPORT_SMOOTH=1: the export with EZS Smooth Motion's frames (a test hook)
        // ARKVID_EXPORT_SMOOTH=apple: the Mac's Apple engine instead of EZS-Core
        let fx = std::env::var_os("ARKVID_EXPORT_SMOOTH").map(|v| export::Effects { smooth: true, smooth_apple: cfg!(target_os = "macos") && v == "apple", ..Default::default() });
        export::export(src, range, mode, args[5].parse().unwrap_or(100), None, fx, tx);
        for m in rx.try_iter() {
            println!("{m:?}");
        }
        std::process::exit(0);
    }
    #[cfg(windows)]
    stackdump::start();
    let cfg = Config::load();
    let resume_on = cfg.resume_playback;
    mark("settings read");
    // after an update with nothing open, the pid and state path are not files
    let files: Vec<String> = if takeover.is_some() || updated { Vec::new() } else { args.into_iter().filter(|a| !a.starts_with("--")).collect() };
    let from_explorer = std::env::args().any(|a| a == "--new");
    // Multi-instance mode off: the window opened last takes the files, and this launch ends.
    // A restart after an update or a crash is that window itself. On the Mac --new comes from
    // ArkVid, for a new window, and Finder's files come later (FinderOpen).
    let turn = ipc::turn();
    let own_window = takeover.is_some() || updated || (cfg!(target_os = "macos") && (from_explorer || files.is_empty()));
    if !cfg.multi_instance && !own_window && ipc::open_in_newest(&files) {
        std::process::exit(0);
    }
    // Multi-instance mode, or no window open:
    // a running ArkVid of another exe takes the files and this launch ends; the same
    // exe, or a file from File Explorer (--new), opens a window of its own (ipc.rs)
    let listener = match ipc::listen() {
        Some(l) => Some(l),
        None if !from_explorer && takeover.is_none() && ipc::forward(&files) => std::process::exit(0),
        None => None,
    };
    let window_listener = ipc::register();
    drop(turn);
    // the files of this launch may be the first of a selection
    let opened_at = Some(ipc::born()).filter(|_| !files.is_empty());
    #[cfg(windows)]
    std::thread::spawn(install::refresh_registration);
    mark("hand-over socket");
    let el = EventLoop::<UserEv>::with_user_event().build().expect("event loop");
    // macOS: Finder's files for this launch come as an open event during startup,
    // before the window exists, so the hooks go on as soon as the loop is built
    #[cfg(target_os = "macos")]
    {
        let p = std::sync::Mutex::new(el.create_proxy());
        mac::hook_open_files(Box::new(move |files| {
            let _ = p.lock().unwrap().send_event(UserEv::FinderOpen(files));
        }));
        let p = std::sync::Mutex::new(el.create_proxy());
        mac::hook_terminate(Box::new(move || {
            let _ = p.lock().unwrap().send_event(UserEv::Quit);
        }));
        let p = std::sync::Mutex::new(el.create_proxy());
        let z = std::sync::Mutex::new(el.create_proxy());
        mac::on_smart_zoom(Box::new(move || {
            let _ = z.lock().unwrap().send_event(UserEv::SmartZoom);
        }));
        mac::hook_reopen(Box::new(move || {
            let _ = p.lock().unwrap().send_event(UserEv::Reopen);
        }));
    }
    let mut bar = Bar::new();
    bar.style = Style::from_u8(cfg.bar_style);
    mark("fonts and icons");
    let mut pl = Playlist::default();
    pl.repeat = cfg.repeat_playlist;
    let mut app = App {
        files,
        proxy: el.create_proxy(),
        window: None,
        hwnd: 0,
        mpv: None,
        ov: Vec::new(),
        bar,
        view: View::default(),
        drawn: None,
        alpha: 0.0,
        show: false,
        fade_from: (0.0, Instant::now()),
        was_fading: false,
        last_move: Instant::now(),
        cursor_hidden: false,
        reverse: false,
        reverse_fresh: false,
        step_retry: false,
        play_until: None,
        no_reverse: None,
        back_expect: None,
        cursor_at: (0.0, 0.0),
        menus: Vec::new(),
        menu_scrolling: None,
        menu_hover: None,
        hovering_bar: false,
        drag: None,
        mods: ModifiersState::empty(),
        last_click: None,
        size: (1280, 720),
        open: None,
        phits: Vec::new(),
        phover: None,
        pfades: Default::default(),
        tip_fade: (0.0, 0.0, Instant::now()),
        bfades: Default::default(),
        pdrag: None,
        pcursor: (0.0, 0.0),
        sub_scroll: 0.0,
        sub_scroll_max: Default::default(),
        filter_scroll: 0,
        filter_scroll_max: Default::default(),
        kernels_open: false,
        fmt_open: None,
        kfocus: None,
        cut_fmt: 0,
        conv_fmt: None,
        kernel_first: 0,
        filter_press: None,
        filter_saved_at: None,
        drop_at: None,
        scrub_play: false,
        scrub_resume: false,
        scrub_sent: None,
        scrub_wait: None,
        filter_snap: Vec::new(),
        applied: std::collections::HashMap::new(),
        render_q: None,
        preset_del: None,
        ab_hold: None,
        ab_held: None,
        ab_kernel: None,
        ab_value: None,
        slide_from: None,
        sub_edit: None,
        text_drag: false,
        opened_at,
        picture: (0.0, 0.0, 0.0, 0.0),
        glass_at: Instant::now(),
        text_click: None,
        sub_hsb: None,
        sub_drag_fast: 1.0,
        pip: None,
        pip_since: Instant::now(),
        pip_focus: None,
        pip_moved: false,
        pip_press: None,
        pip_aspect: 0.0,
        ab: (None, None),
        loop_mode: LoopMode::Off,
        pip_full_h: 0.0,
        cfg_check: Instant::now(),
        cfg_mtime: None,
        #[cfg(windows)]
        shadow: None,
        last_right: None,
        sub_override_now: "scale",
        sub_pos_key: (0, 0),
        sub_drag: None,
        sub_weights_open: false,
        gfonts: gfonts::list_now(),
        font_scroll: 0,
        font_scroll_max: Default::default(),
        fonts_dir_flip: false,
        pdirty: false,
        pl,
        drawer: false,
        dhits: Vec::new(),
        dstate: DrawState { hover: None, drop_at: None, drop_queue: false, resume: resume_on },
        dpress: None,
        dlast: None,
        ddirty: false,
        expected_next: None,
        tip_act: None,
        toast: None,
        osd: None,
        osd_msg: None,
        seek_line: None,
        line_last: None,
        updating: None,
        osd_last: None,
        last_pos: (0.0, Instant::now()),
        tip_shown: None,
        tip_cursor: (0.0, 0.0),
        video: None,
        subkey_reason: String::new(),
        subkey_asked: false,
        guard: None,
        restore: takeover.as_ref().map(|t| t.state.clone()),
        audio_tracks: Vec::new(),
        audio_devs: Vec::new(),
        audio_read: None,
        audio_lost: None,
        audio_doubt: None,
        audio_aid: 0,
        #[cfg(any(windows, target_os = "macos"))]
        smooth: None,
        smooth_delay: 0.0,
        smooth_hz_at: None,
        smooth_seen: None,
        smooth_fails: Vec::new(),
        smooth_broken: 0,
        sound_at: (0.0, 0.0, Instant::now()),
        sound_still: 0,
        sound_tries: 0,
        video_tries: 0,
        sound_end: None,
        series_on: false,
        #[cfg(target_os = "macos")]
        smooth_on_engine: None,
        fps_at: None,
        fps_shown: None,
        held: None,
        side_path: PathBuf::new(),
        side: Sidecar::default(),
        side_saved: None,
        last_save: Instant::now(),
        hold: None,
        cutter: Cutter::default(),
        bars_rx: None,
        subs: SubState::default(),
        edit: None,
        shader_dir: write_shaders(),
        dur_tx: None,
        dur_rx: None,
        dump: std::env::var("ARKVID_DUMP_BAR").ok(),
        dll,
        fs_at: None,
        cfg,
    };
    ipc::serve(listener, el.create_proxy());
    ipc::serve_window(window_listener, el.create_proxy());
    #[cfg(windows)]
    shellopen::serve(el.create_proxy());
    if update::enabled() && !updated {
        update::spawn_check(el.create_proxy(), false);
        // the font list refreshes silently at launch (a week between fetches)
        let proxy = el.create_proxy();
        std::thread::spawn(move || {
            if let Some(v) = gfonts::refresh() {
                let _ = proxy.send_event(UserEv::FontList(Ok(v)));
            }
        });
    }
    if updated {
        app.toast(format!("Updated to {}", env!("CARGO_PKG_VERSION")));
    }
    app.guard = backup::Guard::start(takeover.as_ref().map(|t| t.crashes).unwrap_or(0));
    el.run_app(&mut app).expect("run");
}

#[cfg(test)]
mod tip_tests {
    use super::tip_spot;

    /// Upper left by default; right side at the left edge; below the arrow at the top.
    #[test]
    fn tooltip_keeps_clear_of_the_cursor_and_the_edges() {
        let (pw, ph, ww) = (100.0, 28.0, 1000.0);
        assert_eq!(tip_spot(500.0, 500.0, pw, ph, ww, 1.0), (392.0, 464.0));
        assert_eq!(tip_spot(50.0, 500.0, pw, ph, ww, 1.0), (58.0, 464.0));
        assert_eq!(tip_spot(500.0, 20.0, pw, ph, ww, 1.0), (392.0, 52.0));
        assert_eq!(tip_spot(50.0, 20.0, pw, ph, ww, 1.0), (58.0, 52.0));
        assert_eq!(tip_spot(500.0, 500.0, pw, ph, ww, 2.0), (384.0, 456.0));
    }
}

#[cfg(test)]
mod pip_tests {
    use super::*;

    /// The user's example: 640x360, 40 px from the right and 60 from the bottom of a
    /// 1920x1080 screen; a 4:3 video opens at 640x480 with the same gaps; a tall one at
    /// 360x640. Top-left windows keep their top-left.
    #[test]
    fn pip_keeps_its_corner_gaps() {
        let mon = (0, 0, 1920, 1080);
        let old = (1920 - 40 - 640, 1080 - 60 - 360, 640, 360);
        assert_eq!(pip_shape(640, 4.0 / 3.0), (640, 480));
        assert_eq!(pip_shape(640, 9.0 / 16.0), (360, 640));
        assert_eq!(pip_anchor(mon, old, (640, 480)), (1920 - 40 - 640, 1080 - 60 - 480));
        assert_eq!(pip_anchor(mon, old, (360, 640)), (1920 - 40 - 360, 1080 - 60 - 640));
        assert_eq!(pip_anchor(mon, (30, 50, 640, 360), (640, 480)), (30, 50));
        let mon2 = (1920, 0, 2560, 1440);
        assert_eq!(pip_anchor(mon2, (1920 + 2560 - 20 - 640, 30, 640, 360), (640, 480)), (1920 + 2560 - 20 - 640, 30));
    }
}

/// Scale: its label with the result size at the right, then the chips.
fn scale_rows(ui: &mut Ui, scale: u8, size: &str) {
    ui.note_pair("Scale", size, gfx::S500);
    let sizes = [100u8, 66, 50, 33, 25];
    let ids: Vec<Pw> = sizes.iter().map(|&v| Pw::CutScale(v)).collect();
    ui.chips(&ids, &["100%", "66%", "50%", "33%", "25%"], sizes.iter().position(|&v| v == scale));
}

/// The effects switch; grey, with the reason, when this ffmpeg cannot run them.
fn fx_row(ui: &mut Ui, fx_ok: bool, on: bool) {
    ui.dim = !fx_ok;
    ui.toggle_row(Pw::CutFx, "Export video with applied effects", on);
    ui.dim = false;
    if !fx_ok {
        ui.note_wrap(if cfg!(target_os = "macos") { "The effects export needs macOS 12 or later." } else { "This build's FFmpeg cannot run the libplacebo filter, which the effects export needs." }, gfx::S500);
        ui.gap(8.0);
    }
}
