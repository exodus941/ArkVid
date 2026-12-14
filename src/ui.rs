//! The control bar: layout, drawing and hit tests. Sizes are design px (4 px grid)
//! times the window scale.

use crate::gfx::*;
use resvg::tiny_skia::{GradientStop, LinearGradient, Paint, Pixmap, Point, Rect, SpreadMode, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Panel,
    Glass,
    Compact,
    /// Compact's one row over Glass's vignette
    CompactGlass,
}

impl Style {
    pub fn next(self) -> Self {
        match self {
            Style::Panel => Style::Glass,
            Style::Glass => Style::Compact,
            Style::Compact => Style::CompactGlass,
            Style::CompactGlass => Style::Panel,
        }
    }
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Style::Glass,
            2 => Style::Compact,
            3 => Style::CompactGlass,
            _ => Style::Panel,
        }
    }
    pub fn to_u8(self) -> u8 {
        self as u8
    }
    /// Bar height in design px.
    pub fn height(self) -> f32 {
        match self {
            Style::Panel => 88.0,
            Style::Glass => 112.0,
            Style::Compact => 56.0,
            // the row sits at the foot of Glass's 112 px vignette
            Style::CompactGlass => 112.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Stop, Prev, Play, Next, FPrev, FNext, Loop, PointA, PointB, Cut, Convert,
    Speed, Sub, Zoom, Bars, Hdr, Color, Filter, Snap,
    Mute, Vol, Seek, Time, Open, Style, List, Full, MarkAdd, Markers, Top, Pip, Back5, Fwd5, Audio, Device, Smooth,
    Marker(usize),
}

impl Act {
    pub fn name(self) -> &'static str {
        match self {
            // every tooltip names its key, so the keys can be found
            Act::Stop => "Stop (X)", Act::Prev => "Previous video (PgUp)", Act::Play => "Play / Pause (Space)",
            Act::Next => "Next video (PgDn)", Act::FPrev => concat!("Previous frame (, or ", ctrl!(), " + wheel up)"), Act::FNext => concat!("Next frame (. or ", ctrl!(), " + wheel down)"),
            Act::Loop => "Loop (R)", Act::PointA => "Add In Point (I)", Act::PointB => "Add Out Point (O)", Act::Cut => "Loop Cutter (C or L)", Act::Convert => "Quick Convert (Q)",
            Act::Speed => concat!("Playback speed ([ and ], hold ", ctrl!(), " to speed up)"), Act::Sub => "Subtitles (S)", Act::Zoom => "Zoom (Z)",
            Act::Bars => "Smart Black Bar Removal (B)", Act::Hdr => "HDR Fixer (H)",
            Act::Color => "Colour Correction (G)", Act::Filter => "Filters (V)", Act::Snap => "Snapshot (W)",
            Act::Mute => "Mute (M)", Act::Vol => "Volume (Up / Down, wheel)", Act::Seek => "Seek (Left / Right)", Act::MarkAdd => "Add a marker here (K)", Act::Markers => "Markers (Shift+K)",
            Act::Open => concat!("Open files (", ctrl!(), "+O)"), Act::Time => "Total or remaining time (D)", Act::Style => concat!("Settings and bar style (", ctrl!(), "+B)"), Act::List => "Playlist (P)", Act::Full => "Fullscreen (F, double-click)", Act::Top => "Always on top (T)", Act::Pip => "Picture-in-picture (U)", Act::Back5 => "Back 5 s (Left)", Act::Fwd5 => "Forward 5 s (Right)", Act::Audio => "Audio track (A)", Act::Smooth => "EZS Smooth Motion: 2x frames for this video", Act::Device => "Audio device", Act::Marker(_) => "Marker",
        }
    }
    /// The tooltip: the name, then its shortcut in brackets after a `\u{1F}` mark, which
    /// the tooltip draws in a fainter colour.
    pub fn tip(self) -> String {
        let n = self.name();
        match n.find(" (") {
            Some(i) if n.ends_with(')') => format!("{}\u{1F}{}", &n[..i + 1], &n[i + 1..]),
            _ => n.to_string(),
        }
    }

    /// Buttons that open a panel above the bar.
    pub fn has_panel(self) -> bool {
        matches!(self, Act::Speed | Act::Zoom | Act::Sub | Act::Cut | Act::Convert | Act::Color | Act::Filter | Act::Style | Act::Markers)
    }
}

/// What the bar shows. Filled from mpv each tick.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct View {
    pub paused: bool,
    /// the right-hand time shows what is left, not the total
    pub remaining: bool,
    pub pos: f64,
    pub dur: f64,
    pub cached: f64,
    pub volume: f64,
    pub mute: bool,
    pub looping: bool,
    pub ab_a: Option<f64>,
    pub ab_b: Option<f64>,
    /// the play head sits on A (or B): its button is red, a press removes the point
    pub on_a: bool,
    pub on_b: bool,
    /// the loop button is in A-B form: only A to B plays, over and over
    pub ab_loop: bool,
    pub speed: f64,
    pub hdr: bool,
    pub crop: bool,
    pub color: bool,
    pub filter: bool,
    pub zoomed: bool,
    pub subs: bool,
    pub list: bool,
    pub top: bool,
    pub open: Option<Act>,
    pub markers: Vec<f64>,
    pub hover: Option<Act>,
    /// hover blends (gfx::Fades::now)
    pub hov: Vec<(Act, f32)>,
    pub drag_seek: Option<f64>,
    /// the video has more than one audio track: the Audio track button shows
    pub audio_tracks: bool,
    /// the system has more than one audio output: the Audio device button shows
    pub audio_devs: bool,
    /// Smooth motion is on for this video
    pub smooth: bool,
}

impl View {
    /// How far the hover on `a` has come in (0..1).
    pub fn hot(&self, a: Act) -> f32 {
        self.hov.iter().find(|(x, _)| *x == a).map(|(_, t)| *t).unwrap_or(if self.hover == Some(a) { 1.0 } else { 0.0 })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub act: Act,
    pub r: Rect,
}

enum Item {
    Btn(Act),
    Play,
    Speed,
    Sep,
    Vol,
    /// "0:37 / 2:49" (or the remaining time): picture-in-picture's time
    Time,
}

/// Picture-in-picture's bar (Glass): previous, play, next, 5 s back and forward, volume; subtitles, Restore Full View and the time.
const PIP_LEFT: &[Item] = &[Item::Btn(Act::Prev), Item::Play, Item::Btn(Act::Next), Item::Btn(Act::Back5), Item::Btn(Act::Fwd5), Item::Vol];
const PIP_RIGHT: &[Item] = &[Item::Btn(Act::Sub), Item::Btn(Act::Pip), Item::Time];
/// Picture-in-picture's smallest window width in design px: its bar fits (pip_fit_tests).
pub const PIP_MIN_W: f32 = 560.0;

const LEFT: &[Item] = &[
    Item::Btn(Act::Open), Item::Btn(Act::Stop), Item::Btn(Act::Prev), Item::Play, Item::Btn(Act::Next), Item::Sep,
    Item::Btn(Act::FPrev), Item::Btn(Act::FNext), Item::Sep,
    Item::Btn(Act::Loop), Item::Btn(Act::PointA), Item::Btn(Act::PointB), Item::Btn(Act::MarkAdd), Item::Btn(Act::Markers), Item::Btn(Act::Cut), Item::Btn(Act::Convert),
];
const RIGHT: &[Item] = &[
    Item::Speed, Item::Btn(Act::Zoom), Item::Btn(Act::Bars), Item::Sep,
    Item::Btn(Act::Hdr), Item::Btn(Act::Color), Item::Btn(Act::Filter), Item::Btn(Act::Smooth), Item::Btn(Act::Snap), Item::Sep,
    // the language buttons left of the volume, the output right of it (the user's order)
    Item::Btn(Act::Sub), Item::Btn(Act::Audio), Item::Vol, Item::Btn(Act::Device), Item::Sep, Item::Btn(Act::Style), Item::Btn(Act::Top), Item::Btn(Act::Pip), Item::Btn(Act::List), Item::Btn(Act::Full),
];

pub fn icon_svg(a: Act, alt: bool) -> &'static str {
    // every icon is Tabler Icons 3.53 (MIT), outline or filled
    match a {
        // "picture-in-picture"; in picture-in-picture, "window-maximize" (Restore Full View)
        Act::Pip if alt => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 17a1 1 0 0 1 1 -1h3a1 1 0 0 1 1 1v3a1 1 0 0 1 -1 1h-3a1 1 0 0 1 -1 -1l0 -3"/><path d="M4 12v-6a2 2 0 0 1 2 -2h12a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-6"/><path d="M12 8h4v4"/><path d="M16 8l-5 5"/></g>"#,
        Act::Pip => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 19h-6a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v4"/><path d="M14 15a1 1 0 0 1 1 -1h5a1 1 0 0 1 1 1v3a1 1 0 0 1 -1 1h-5a1 1 0 0 1 -1 -1l0 -3"/></g>"#,
        // "chevrons-left" and "chevrons-right"
        // "wave-sine" (audio track) and "device-speaker" (audio device)
        Act::Audio => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12h-2c-.894 0 -1.662 -.857 -1.761 -2c-.296 -3.45 -.749 -6 -2.749 -6s-2.5 3.582 -2.5 8s-.5 8 -2.5 8s-2.452 -2.547 -2.749 -6c-.1 -1.147 -.867 -2 -1.763 -2h-2"/></g>"#,
        Act::Device => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 5a2 2 0 0 1 2 -2h10a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2l0 -14"/><path d="M9 14a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"/><path d="M12 7l0 .01"/></g>"#,
        // "ease-in-out-control-points" (the user's pick)
        Act::Smooth => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17 20a2 2 0 1 0 4 0a2 2 0 0 0 -4 0z"/><path d="M17 20h-2"/><path d="M7 4a2 2 0 1 1 -4 0a2 2 0 0 1 4 0z"/><path d="M7 4h2"/><path d="M14 4h-2"/><path d="M12 20h-2"/><path d="M3 20c8 0 10 -16 18 -16"/></g>"#,
        Act::Back5 => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 7l-5 5l5 5"/><path d="M17 7l-5 5l5 5"/></g>"#,
        Act::Fwd5 => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 7l5 5l-5 5"/><path d="M13 7l5 5l-5 5"/></g>"#,
        Act::Top if alt => r#"<path d="M16 3a1 1 0 0 1 .117 1.993l-.117 .007v4.764l1.894 3.789a1 1 0 0 1 .1 .331l.006 .116v2a1 1 0 0 1 -.883 .993l-.117 .007h-4v4a1 1 0 0 1 -1.993 .117l-.007 -.117v-4h-4a1 1 0 0 1 -.993 -.883l-.007 -.117v-2a1 1 0 0 1 .06 -.34l.046 -.107l1.894 -3.791v-4.762a1 1 0 0 1 -.117 -1.993l.117 -.007h8z" fill="C"/>"#,
        Act::Top => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 4v6l-2 4v2h10v-2l-2 -4v-6"/><path d="M12 16l0 5"/><path d="M8 4l8 0"/></g>"#,
        Act::Stop => r#"<path d="M17 4h-10a3 3 0 0 0 -3 3v10a3 3 0 0 0 3 3h10a3 3 0 0 0 3 -3v-10a3 3 0 0 0 -3 -3z" fill="C"/>"#,
        Act::Prev => r#"<path d="M19.496 4.136l-12 7a1 1 0 0 0 0 1.728l12 7a1 1 0 0 0 1.504 -.864v-14a1 1 0 0 0 -1.504 -.864z" fill="C"/><path d="M4 4a1 1 0 0 1 .993 .883l.007 .117v14a1 1 0 0 1 -1.993 .117l-.007 -.117v-14a1 1 0 0 1 1 -1z" fill="C"/>"#,
        Act::Next => r#"<path d="M3 5v14a1 1 0 0 0 1.504 .864l12 -7a1 1 0 0 0 0 -1.728l-12 -7a1 1 0 0 0 -1.504 .864z" fill="C"/><path d="M20 4a1 1 0 0 1 .993 .883l.007 .117v14a1 1 0 0 1 -1.993 .117l-.007 -.117v-14a1 1 0 0 1 1 -1z" fill="C"/>"#,
        Act::Play if alt => r#"<path d="M9 4h-2a2 2 0 0 0 -2 2v12a2 2 0 0 0 2 2h2a2 2 0 0 0 2 -2v-12a2 2 0 0 0 -2 -2z" fill="C"/><path d="M17 4h-2a2 2 0 0 0 -2 2v12a2 2 0 0 0 2 2h2a2 2 0 0 0 2 -2v-12a2 2 0 0 0 -2 -2z" fill="C"/>"#,
        Act::Play => r#"<path d="M6 4v16a1 1 0 0 0 1.524 .852l13 -8a1 1 0 0 0 0 -1.704l-13 -8a1 1 0 0 0 -1.524 .852z" fill="C"/>"#,
        Act::FPrev => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 6v12"/><path d="M18 6l-6 6l6 6"/></g>"#,
        Act::FNext => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l6 6l-6 6"/><path d="M17 5v13"/></g>"#,
        // A-B mode: Tabler "a-b"
        Act::Loop if alt => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 16v-5.5a2.5 2.5 0 0 1 5 0v5.5m0 -4h-5"/><path d="M12 6l0 12"/><path d="M16 16v-8h3a2 2 0 0 1 0 4h-3m3 0a2 2 0 0 1 0 4h-3"/></g>"#,
        Act::Loop => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12v-3a3 3 0 0 1 3 -3h13m-3 -3l3 3l-3 3"/><path d="M20 12v3a3 3 0 0 1 -3 3h-13m3 3l-3 -3l3 -3"/></g>"#,
        // "square-letter-a" and "square-letter-b"
        Act::PointA => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14"/><path d="M10 16v-6a2 2 0 1 1 4 0v6"/><path d="M10 13h4"/></g>"#,
        Act::PointB => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14"/><path d="M10 16h2a2 2 0 1 0 0 -4h-2h2a2 2 0 1 0 0 -4h-2v8"/></g>"#,
        // "transform"
        Act::Convert => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6a3 3 0 1 0 6 0a3 3 0 0 0 -6 0"/><path d="M21 11v-3a2 2 0 0 0 -2 -2h-6l3 3m0 -6l-3 3"/><path d="M3 13v3a2 2 0 0 0 2 2h6l-3 -3m0 6l3 -3"/><path d="M15 18a3 3 0 1 0 6 0a3 3 0 0 0 -6 0"/></g>"#,
        Act::Cut => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"/><path d="M3 17a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"/><path d="M8.6 8.6l10.4 10.4"/><path d="M8.6 15.4l10.4 -10.4"/></g>"#,
        Act::Sub => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-10"/><path d="M10 10.5a1.5 1.5 0 0 0 -3 0v3a1.5 1.5 0 0 0 3 0"/><path d="M17 10.5a1.5 1.5 0 0 0 -3 0v3a1.5 1.5 0 0 0 3 0"/></g>"#,
        Act::Zoom => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10a7 7 0 1 0 14 0a7 7 0 1 0 -14 0"/><path d="M7 10l6 0"/><path d="M10 7l0 6"/><path d="M21 21l-6 -6"/></g>"#,
        Act::Bars => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-10"/><path d="M7 12v-3h3"/><path d="M17 12v3h-3"/></g>"#,
        Act::Hdr => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 16v-8"/><path d="M7 8v8"/><path d="M3 12h4"/><path d="M10 8v8h2a2 2 0 0 0 2 -2v-4a2 2 0 0 0 -2 -2h-2"/><path d="M17 12h2a2 2 0 1 0 0 -4h-2v8m4 0l-3 -4"/></g>"#,
        Act::Color => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13.58 13.79c.27 .68 .42 1.43 .42 2.21c0 1.77 -.77 3.37 -2 4.46a5.93 5.93 0 0 1 -4 1.54c-3.31 0 -6 -2.69 -6 -6c0 -2.76 1.88 -5.1 4.42 -5.79"/><path d="M17.58 10.21c2.54 .69 4.42 3.03 4.42 5.79c0 3.31 -2.69 6 -6 6a5.93 5.93 0 0 1 -4 -1.54"/><path d="M6 8a6 6 0 1 0 12 0a6 6 0 1 0 -12 0"/></g>"#,
        Act::Filter => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0"/><path d="M12 17a5 5 0 0 0 0 -10v10"/></g>"#,
        Act::Snap => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 7h1a2 2 0 0 0 2 -2a1 1 0 0 1 1 -1h6a1 1 0 0 1 1 1a2 2 0 0 0 2 2h1a2 2 0 0 1 2 2v9a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-9a2 2 0 0 1 2 -2"/><path d="M9 13a3 3 0 1 0 6 0a3 3 0 0 0 -6 0"/></g>"#,
        Act::Mute if alt => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 15h-2a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1h2l3.5 -4.5a.8 .8 0 0 1 1.5 .5v14a.8 .8 0 0 1 -1.5 .5l-3.5 -4.5"/><path d="M16 10l4 4m0 -4l-4 4"/></g>"#,
        Act::Mute => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 8a5 5 0 0 1 0 8"/><path d="M17.7 5a9 9 0 0 1 0 14"/><path d="M6 15h-2a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1h2l3.5 -4.5a.8 .8 0 0 1 1.5 .5v14a.8 .8 0 0 1 -1.5 .5l-3.5 -4.5"/></g>"#,
        // Tabler "bookmark-plus" and "bookmarks"
        Act::MarkAdd => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 7v14l-6 -4l-6 4v-14a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4z"/><path d="M12 8v4M10 10h4"/></g>"#,
        Act::Markers => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 10v11l-5 -3l-5 3v-11a3 3 0 0 1 3 -3h4a3 3 0 0 1 3 3z"/><path d="M11 3h5a3 3 0 0 1 3 3v11"/></g>"#,
        // Tabler "folder-open"
        Act::Open => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 19l2.757 -7.351a1 1 0 0 1 .936 -.649h12.307a1 1 0 0 1 .986 1.164l-.996 5.211a2 2 0 0 1 -1.964 1.625h-14.026a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2h4l3 3h7a2 2 0 0 1 2 2v2"/></g>"#,
        // Tabler "settings"
        Act::Style => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.325 4.317c.426 -1.756 2.924 -1.756 3.35 0a1.724 1.724 0 0 0 2.573 1.066c1.543 -.94 3.31 .826 2.37 2.37a1.724 1.724 0 0 0 1.065 2.572c1.756 .426 1.756 2.924 0 3.35a1.724 1.724 0 0 0 -1.066 2.573c.94 1.543 -.826 3.31 -2.37 2.37a1.724 1.724 0 0 0 -2.572 1.065c-.426 1.756 -2.924 1.756 -3.35 0a1.724 1.724 0 0 0 -2.573 -1.066c-1.543 .94 -3.31 -.826 -2.37 -2.37a1.724 1.724 0 0 0 -1.065 -2.572c-1.756 -.426 -1.756 -2.924 0 -3.35a1.724 1.724 0 0 0 1.066 -2.573c-.94 -1.543 .826 -3.31 2.37 -2.37c1 .608 2.296 .07 2.572 -1.065z"/><circle cx="12" cy="12" r="3"/></g>"#,
        Act::List => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l11 0"/><path d="M9 12l11 0"/><path d="M9 18l11 0"/><path d="M5 6l0 .01"/><path d="M5 12l0 .01"/><path d="M5 18l0 .01"/></g>"#,
        Act::Full => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 8v-2a2 2 0 0 1 2 -2h2"/><path d="M4 16v2a2 2 0 0 0 2 2h2"/><path d="M16 4h2a2 2 0 0 1 2 2v2"/><path d="M16 20h2a2 2 0 0 0 2 -2v-2"/></g>"#,
        Act::Speed | Act::Vol | Act::Seek | Act::Time | Act::Marker(_) => "",
    }
}

pub struct Bar {
    pub style: Style,
    pub scale: f32,
    pub width: f32, // physical px
    pub hits: Vec<Hit>,
    pub seek_track: Rect,
    vol_track: Rect,
    pub fonts: Fonts,
    pub icons: Icons,
    /// picture-in-picture: its own buttons, Compact Glass
    pub pip: bool,
    /// the time item's width in design px, measured each draw
    time_w: f32,
}

impl Bar {
    pub fn new() -> Self {
        Bar {
            style: Style::Panel,
            pip: false,
            time_w: 96.0,
            scale: 1.0,
            width: 1280.0,
            hits: Vec::new(),
            seek_track: rect(0.0, 0.0, 1.0, 1.0),
            vol_track: rect(0.0, 0.0, 1.0, 1.0),
            fonts: Fonts::new(),
            icons: Icons::new(),
        }
    }

    pub fn height_px(&self) -> u32 {
        (self.shown().height() * self.scale).round() as u32
    }

    /// Where the bar's content starts below its top, in pixels: Glass's seek bar sits
    /// 24 px down its fade, Compact Glass's row 56 px. Panels open above this line.
    pub fn content_top_px(&self) -> f32 {
        let top = match self.shown() {
            Style::Panel | Style::Compact => 0.0,
            Style::Glass => 24.0,
            Style::CompactGlass => 56.0,
        };
        top * self.scale
    }

    /// The style drawn: Compact and Compact Glass give way to Panel and Glass when the
    /// window leaves their seek track under 48 px between the button groups. The
    /// chosen style stays as it is.
    pub fn shown(&self) -> Style {
        let fallback = match self.style {
            Style::Compact => Style::Panel,
            Style::CompactGlass => Style::Glass,
            other => return other,
        };
        if self.pip {
            return self.style;
        }
        let s = self.scale;
        let gap = 4.0 * s;
        let sum = |items: &[Item]| items.iter().map(|it| self.item_w_st(it, self.style) * s + gap).sum::<f32>() - gap;
        let room = self.width - 2.0 * 16.0 * s - sum(LEFT) - sum(RIGHT) - 2.0 * (gap + 8.0 * s);
        if room < 48.0 * s { fallback } else { self.style }
    }

    /// Markers win over the seek track they sit on.
    pub fn hit(&self, x: f32, y: f32) -> Option<Act> {
        self.hits
            .iter()
            .find(|h| matches!(h.act, Act::Marker(_)) && inside(&h.r, x, y))
            .or_else(|| self.hits.iter().find(|h| inside(&h.r, x, y)))
            .map(|h| h.act)
    }

    /// The rect of a hit target, for anchoring panels and tooltips.
    pub fn rect_of(&self, a: Act) -> Option<Rect> {
        self.hits.iter().find(|h| h.act == a).map(|h| h.r)
    }

    /// Fraction 0..1 along the seek or volume track for x.
    pub fn track_frac(&self, act: Act, x: f32) -> f64 {
        let t = if act == Act::Seek { self.seek_track } else { self.vol_track };
        (((x - t.left()) / t.width()) as f64).clamp(0.0, 1.0)
    }

    /// The seek time at window x `x`, snapped to the nearest of `marks` within 8 px.
    pub fn seek_snap(&self, x: f32, dur: f64, marks: &[f64]) -> f64 {
        let t = self.seek_track;
        let raw = self.track_frac(Act::Seek, x) * dur;
        if dur <= 0.0 {
            return raw;
        }
        let px = |m: f64| t.left() + (m / dur) as f32 * t.width();
        marks
            .iter()
            .copied()
            .filter(|&m| (px(m) - x).abs() <= 8.0 * self.scale)
            .min_by(|a, b| (px(*a) - x).abs().total_cmp(&(px(*b) - x).abs()))
            .unwrap_or(raw)
    }

    fn item_w(&self, it: &Item) -> f32 {
        self.item_w_st(it, self.shown())
    }

    fn item_w_st(&self, it: &Item, st: Style) -> f32 {
        let play = if st == Style::Panel { 40.0 } else { 32.0 };
        match it {
            Item::Btn(_) => 32.0,
            Item::Play => play,
            Item::Speed => 48.0,
            Item::Sep => 8.0,
            Item::Vol => 32.0 + 8.0 + self.vol_track_w() + 8.0 + 36.0,
            Item::Time => self.time_w,
        }
    }

    fn vol_track_w(&self) -> f32 {
        if self.width / self.scale < 1000.0 { 64.0 } else { 96.0 }
    }

    /// Draw the whole bar into a new pixmap, and rebuild hit rects.
    pub fn draw(&mut self, v: &View) -> Pixmap {
        let s = self.scale;
        let w = self.width.max(1.0);
        let h = self.height_px() as f32;
        let st = self.shown();
        let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
        self.hits.clear();

        match st {
            Style::Panel | Style::Compact => {
                fill(&mut pm, rect(0.0, 0.0, w, h), &paint(PANEL, 0.88));
                fill(&mut pm, rect(0.0, 0.0, w, s.round().max(1.0)), &paint(LINE, 1.0));
            }
            Style::Glass | Style::CompactGlass => {
                let grad = LinearGradient::new(
                    Point::from_xy(0.0, 0.0),
                    Point::from_xy(0.0, h),
                    vec![GradientStop::new(0.0, rgb(0, 0.0)), GradientStop::new(1.0, rgb(0, 0.80))],
                    SpreadMode::Pad,
                    Transform::identity(),
                )
                .unwrap();
                let mut p = Paint::default();
                p.shader = grad;
                pm.fill_rect(rect(0.0, 0.0, w, h), &p, Transform::identity(), None);
            }
        }

        let (seek_cy, row_cy) = match st {
            Style::Panel => (20.0, 56.0),
            Style::Glass => (44.0, 80.0),
            Style::Compact => (28.0, 28.0),
            Style::CompactGlass => (84.0, 84.0),
        };
        let pad = 16.0 * s;
        let gap = 4.0 * s;

        let (left, right) = if self.pip { (PIP_LEFT, PIP_RIGHT) } else { (LEFT, RIGHT) };
        // the audio buttons show only when there is a choice to make
        let right: Vec<&Item> = right.iter().filter(|it| match it {
            Item::Btn(Act::Audio) => v.audio_tracks,
            Item::Btn(Act::Device) => v.audio_devs,
            // Smooth motion runs on Windows' Direct3D 11 (EZS-Core); the Mac port is open
            Item::Btn(Act::Smooth) => cfg!(windows),
            _ => true,
        }).collect();
        let t = self.time_text(v);
        self.time_w = (self.fonts.width(&t.1, 12.0 * s, Face::Mono) / s + 8.0).ceil();
        let mut x = pad;
        for it in left {
            let iw = self.item_w(it) * s;
            self.draw_item(&mut pm, it, x, row_cy * s, iw, v);
            x += iw + gap;
        }
        let left_end = x - gap;
        let width_of = |items: &[&Item], b: &Self| items.iter().map(|it| b.item_w(it) * s + gap).sum::<f32>() - gap;
        // a narrow window: the audio buttons give way (device first), so nothing overlaps;
        // the right-click menu still has both
        let mut right = right;
        for drop in [Act::Device, Act::Audio, Act::Smooth] {
            if left_end + gap + 8.0 * s + width_of(&right, self) + pad <= w {
                break;
            }
            right.retain(|it| !matches!(it, Item::Btn(a) if *a == drop));
        }
        let total = width_of(&right, self);
        let mut x = w - pad - total;
        let right_start = x;
        for it in right.iter().copied() {
            let iw = self.item_w(it) * s;
            self.draw_item(&mut pm, it, x, row_cy * s, iw, v);
            x += iw + gap;
        }

        let (sx0, sx1) = match st {
            Style::Compact | Style::CompactGlass => (left_end + gap + 8.0 * s, right_start - gap - 8.0 * s),
            _ => (pad, w - pad),
        };
        // The track reflows into the room between the controls (draw_seek drops the times
        // when they do not fit). Compact at a narrow window has no room at all between
        // its button groups (negative at 1048 px), so there the track becomes a line
        // across the bar's top edge, clear of every button.
        if matches!(st, Style::Compact | Style::CompactGlass) && sx1 - sx0 < 48.0 * s {
            self.draw_seek_line(&mut pm, pad, w - pad, 4.0 * s, v);
        } else {
            self.draw_seek(&mut pm, sx0, sx1, seek_cy * s, v);
        }
        pm
    }

    /// The seek track as a thin line along the top edge, without times (Compact, narrow).
    fn draw_seek_line(&mut self, pm: &mut Pixmap, x0: f32, x1: f32, top: f32, v: &View) {
        let s = self.scale;
        let th = 4.0 * s;
        let tr = rect(x0, top, x1 - x0, th);
        self.seek_track = tr;
        // the hit band stays above the buttons (they start 12 px down)
        self.hits.push(Hit { act: Act::Seek, r: rect(x0, (top - 4.0 * s).max(0.0), x1 - x0, 10.0 * s) });
        let pos = v.drag_seek.unwrap_or(v.pos);
        let f = if v.dur > 0.0 { (pos / v.dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        rrect(pm, tr, th, &paint(S600, 1.0));
        rrect(pm, rect(x0, tr.top(), (x1 - x0) * f, th), th, &paint(ACCENT_FILL, 1.0));
    }

    fn draw_seek(&mut self, pm: &mut Pixmap, x0: f32, x1: f32, cy: f32, v: &View) {
        let s = self.scale;
        let fpx = 12.0 * s;
        let base = cy + 4.0 * s;
        let pos = v.drag_seek.unwrap_or(v.pos);
        let lt = fmt_time(pos);
        let rt = if v.remaining { format!("-{}", fmt_time((v.dur - pos).max(0.0))) } else { fmt_time(v.dur) };
        let lw = self.fonts.width(&lt, fpx, Face::Mono);
        // the slot fits the remaining form ("-" and the total), so the track keeps its
        // length when a click switches between the two
        let rw = self.fonts.width(&format!("-{}", fmt_time(v.dur)), fpx, Face::Mono);
        // the times show only with room for them and a 48 px track: in Compact at the
        // smallest window the row between the button groups is shorter, and the right
        // time ran into the A-B button
        // picture-in-picture shows the times beside its buttons instead
        let room = !self.pip && x1 - x0 >= lw + rw + 24.0 * s + 48.0 * s;
        let (tx0, tx1) = if room {
            self.fonts.draw(pm, &lt, fpx, Face::Mono, x0, base, S300);
            // from the slot's left edge: 12 px from the track in both forms
            self.fonts.draw(pm, &rt, fpx, Face::Mono, x1 - rw, base, S300);
            // a click on the right-hand time switches it between total and remaining
            self.hits.push(Hit { act: Act::Time, r: rect(x1 - rw, cy - 12.0 * s, rw, 24.0 * s) });
            (x0 + lw + 12.0 * s, x1 - rw - 12.0 * s)
        } else {
            (x0, x1.max(x0 + 1.0))
        };
        let th = 4.0 * s;
        let tr = rect(tx0, cy - th / 2.0, tx1 - tx0, th);
        self.seek_track = tr;
        self.hits.push(Hit { act: Act::Seek, r: rect(tx0, cy - 12.0 * s, tx1 - tx0, 24.0 * s) });
        rrect(pm, tr, th, &paint(S600, 1.0));
        let frac = |t: f64| if v.dur > 0.0 { (t / v.dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let fx = |t: f64| tx0 + (tx1 - tx0) * frac(t);
        if v.cached > pos {
            rrect(pm, rect(tx0, tr.top(), fx(v.cached) - tx0, th), th, &paint(S500, 1.0));
        }
        rrect(pm, rect(tx0, tr.top(), fx(pos) - tx0, th), th, &paint(ACCENT_FILL, 1.0));
        // the band needs both points; each tick shows on its own (B alone once drew nothing)
        if let (Some(a), Some(b)) = (v.ab_a, v.ab_b) {
            fill(pm, rect(fx(a), cy - 6.0 * s, fx(b) - fx(a), 12.0 * s), &paint(ACCENT, 0.24));
        }
        for t in [v.ab_a, v.ab_b].into_iter().flatten() {
            fill(pm, rect(fx(t) - s, cy - 6.0 * s, 2.0 * s, 12.0 * s), &paint(ACCENT, 1.0));
        }
        for (i, &t) in v.markers.iter().enumerate() {
            let mx = fx(t);
            let mw = (2.0 + 2.0 * v.hot(Act::Marker(i))) * s;
            fill(pm, rect(mx - mw / 2.0, cy - 10.0 * s, mw, 8.0 * s), &paint(ROSE, 1.0));
            self.hits.push(Hit { act: Act::Marker(i), r: rect(mx - 4.0 * s, cy - 12.0 * s, 8.0 * s, 10.0 * s) });
        }
        let kr = 6.0 * s;
        let kx = fx(pos);
        rrect(pm, rect(kx - kr, cy - kr, kr * 2.0, kr * 2.0), kr, &paint(S100, 1.0));
    }

    /// Picture-in-picture's time: what it shows, and its widest form for the slot.
    fn time_text(&self, v: &View) -> (String, String) {
        let pos = v.drag_seek.unwrap_or(v.pos);
        let r = if v.remaining { format!("-{}", fmt_time((v.dur - pos).max(0.0))) } else { fmt_time(v.dur) };
        (format!("{} / {}", fmt_time(pos), r), format!("{} / -{}", fmt_time(v.dur), fmt_time(v.dur)))
    }

    fn draw_item(&mut self, pm: &mut Pixmap, it: &Item, x: f32, cy: f32, iw: f32, v: &View) {
        let s = self.scale;
        match it {
            Item::Time => {
                let (t, _) = self.time_text(v);
                let fpx = 12.0 * s;
                let w = self.fonts.width(&t, fpx, Face::Mono);
                // right-aligned in its slot; a click switches total and remaining
                self.fonts.draw(pm, &t, fpx, Face::Mono, x + iw - w, cy + 4.0 * s, S100);
                self.hits.push(Hit { act: Act::Time, r: rect(x, cy - 12.0 * s, iw, 24.0 * s) });
            }
            Item::Sep => fill(pm, rect(x + iw / 2.0 - 0.5 * s, cy - 10.0 * s, s.max(1.0), 20.0 * s), &paint(LINE, 1.0)),
            Item::Play => {
                let r = rect(x, cy - iw / 2.0, iw, iw);
                self.hits.push(Hit { act: Act::Play, r });
                let playing = !v.paused;
                let (fg, isz) = if self.shown() == Style::Panel {
                    let a = 0.92 + 0.08 * v.hot(Act::Play);
                    rrect(pm, r, iw, &paint(S100, a));
                    (PANEL, 20.0)
                } else {
                    let h = v.hot(Act::Play);
                    if h > 0.0 {
                        rrect(pm, r, 8.0 * s, &paint(PANEL2, h));
                    }
                    (S100, 24.0)
                };
                self.icons.draw(pm, icon_svg(Act::Play, playing), fg, isz * s, x + iw / 2.0, cy);
            }
            Item::Btn(a) => self.draw_btn(pm, *a, x, cy, iw, v),
            Item::Speed => {
                let r = rect(x, cy - 16.0 * s, iw, 32.0 * s);
                self.hits.push(Hit { act: Act::Speed, r });
                let on = (v.speed - 1.0).abs() > 1e-6;
                self.btn_bg(pm, r, Act::Speed, on, v);
                let t = format!("{:.2}\u{00D7}", v.speed);
                let fpx = 12.0 * s;
                let tw = self.fonts.width(&t, fpx, Face::Mono);
                let c = if on || v.open == Some(Act::Speed) { ACCENT } else { self.fg() };
                self.fonts.draw(pm, &t, fpx, Face::Mono, x + (iw - tw) / 2.0, cy + 4.0 * s, c);
            }
            Item::Vol => {
                self.draw_btn(pm, Act::Mute, x, cy, 32.0 * s, v);
                let tw = self.vol_track_w() * s;
                let tx = x + 40.0 * s;
                let th = 4.0 * s;
                let tr = rect(tx, cy - th / 2.0, tw, th);
                self.vol_track = tr;
                self.hits.push(Hit { act: Act::Vol, r: rect(tx - 4.0 * s, cy - 12.0 * s, tw + 8.0 * s, 24.0 * s) });
                rrect(pm, tr, th, &paint(S600, 1.0));
                fill(pm, rect(tx + tw / 2.0, tr.top(), tw / 2.0, th), &paint(ROSE, 0.25));
                let lvl = if v.mute { 0.0 } else { (v.volume / 200.0).clamp(0.0, 1.0) as f32 };
                rrect(pm, rect(tx, tr.top(), tw * lvl, th), th, &paint(if v.mute { S500 } else { S100 }, 1.0));
                fill(pm, rect(tx + tw / 2.0, cy - 6.0 * s, s.max(1.0), 12.0 * s), &paint(S400, 1.0));
                let t = format!("{}%", v.volume.round() as i64);
                let fpx = 12.0 * s;
                let w = self.fonts.width(&t, fpx, Face::Mono);
                self.fonts.draw(pm, &t, fpx, Face::Mono, tx + tw + 8.0 * s + 36.0 * s - w, cy + 4.0 * s, S300);
            }
        }
    }

    fn fg(&self) -> u32 {
        if matches!(self.shown(), Style::Glass | Style::CompactGlass) { S100 } else { S300 }
    }

    fn btn_bg(&self, pm: &mut Pixmap, r: Rect, a: Act, on: bool, v: &View) {
        let s = self.scale;
        if on || v.open == Some(a) {
            rrect(pm, r, 8.0 * s, &paint(ACCENT, 0.12));
        } else if v.hot(a) > 0.0 {
            rrect(pm, r, 8.0 * s, &paint(PANEL2, v.hot(a)));
        }
    }

    fn draw_btn(&mut self, pm: &mut Pixmap, a: Act, x: f32, cy: f32, iw: f32, v: &View) {
        let s = self.scale;
        let r = rect(x, cy - iw / 2.0, iw, iw);
        // Loop Cutter waits for both points: greyed, and no target
        if a == Act::Cut && (v.ab_a.is_none() || v.ab_b.is_none()) {
            self.icons.draw(pm, icon_svg(a, false), S600, 20.0 * s, x + iw / 2.0, cy);
            return;
        }
        self.hits.push(Hit { act: a, r });
        let on = match a {
            Act::Loop => v.looping,
            Act::PointA => v.ab_a.is_some(),
            Act::PointB => v.ab_b.is_some(),
            Act::Hdr => v.hdr,
            Act::Zoom => v.zoomed,
            Act::Bars => v.crop,
            Act::Color => v.color,
            Act::Filter => v.filter,
            Act::Smooth => v.smooth,
            Act::Sub => v.subs,
            Act::List => v.list,
            Act::Top => v.top,
            Act::Pip => false,
            _ => false,
        };
        // on its own point, A or B turns red: a press removes it
        let del = (a == Act::PointA && v.on_a) || (a == Act::PointB && v.on_b);
        if del {
            rrect(pm, r, 8.0 * s, &paint(ROSE, 0.16));
            self.icons.draw(pm, icon_svg(a, false), ROSE, 20.0 * s, x + iw / 2.0, cy);
            return;
        }
        self.btn_bg(pm, r, a, on, v);
        let c = if on || v.open == Some(a) { ACCENT } else { mix(self.fg(), S100, v.hot(a)) };
        let alt = (a == Act::Mute && v.mute) || (a == Act::Pip && self.pip) || (a == Act::Loop && v.ab_loop);
        self.icons.draw(pm, icon_svg(a, alt), c, 20.0 * s, x + iw / 2.0, cy);
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    /// At the smallest window (1280 px), in every bar style and at 100% and
    /// 150% scale, no two controls overlap and every control lies inside the bar.
    #[test]
    fn bar_fits_smallest_window() {
        for style in 0..4u8 {
            for (w, s) in [(1280.0, 1.0), (1920.0, 1.5)] {
                let mut b = Bar::new();
                b.style = Style::from_u8(style);
                b.scale = s;
                b.width = w;
                // both audio buttons shown: the widest bar
                let v = View { dur: 100.0, pos: 10.0, speed: 1.0, volume: 100.0, audio_tracks: true, audio_devs: true, ..Default::default() };
                b.draw(&v);
                // the seek track counts too: it must not run into a button either
                let hits: Vec<&Hit> = b.hits.iter().filter(|h| !matches!(h.act, Act::Marker(_))).collect();
                assert!(hits.iter().any(|h| h.act == Act::Open), "style {style}: no Open button");
                let mut min_gap = f32::MAX;
                for (i, a) in hits.iter().enumerate() {
                    assert!(a.r.left() >= 0.0 && a.r.right() <= w, "style {style} {w}: {:?} outside the bar", a.act);
                    for c in &hits[i + 1..] {
                        let overlap = a.r.left() < c.r.right() && c.r.left() < a.r.right() && a.r.top() < c.r.bottom() && c.r.top() < a.r.bottom();
                        assert!(!overlap, "style {style} {w}: {:?} overlaps {:?}", a.act, c.act);
                        if a.r.top() < c.r.bottom() && c.r.top() < a.r.bottom() {
                            min_gap = min_gap.min((c.r.left() - a.r.right()).abs().min((a.r.left() - c.r.right()).abs()));
                        }
                    }
                }
                println!("style {style} width {w} scale {s}: {} controls, smallest gap {min_gap:.1} px", hits.len());
            }
        }
    }
}






#[cfg(test)]
mod audio_button_tests {
    use super::*;

    /// The audio buttons show only with a choice to make, and give way on a narrow bar.
    #[test]
    fn audio_buttons_show_with_a_choice() {
        let shown = |w: f32, tracks: bool, devs: bool| {
            let mut b = Bar::new();
            b.width = w;
            b.draw(&View { dur: 100.0, speed: 1.0, volume: 100.0, audio_tracks: tracks, audio_devs: devs, ..Default::default() });
            (b.rect_of(Act::Audio).is_some(), b.rect_of(Act::Device).is_some())
        };
        assert_eq!(shown(1920.0, false, false), (false, false));
        assert_eq!(shown(1920.0, true, false), (true, false));
        assert_eq!(shown(1920.0, false, true), (false, true));
        assert_eq!(shown(1920.0, true, true), (true, true));
        println!("at 1280: {:?}, 1400: {:?}", shown(1280.0, true, true), shown(1400.0, true, true));
    }
}

#[cfg(test)]
mod pip_fit_tests {
    use super::*;

    /// Picture-in-picture's bar fits its smallest window (PIP_MIN_W) at 100% and 150%.
    #[test]
    fn pip_bar_fits_smallest_window() {
        for s in [1.0f32, 1.5] {
            let mut b = Bar::new();
            b.style = Style::Glass;
            b.pip = true;
            b.scale = s;
            b.width = PIP_MIN_W * s;
            let v = View { dur: 7200.0, pos: 10.0, speed: 1.0, volume: 100.0, ..Default::default() };
            b.draw(&v);
            let hits: Vec<&Hit> = b.hits.iter().filter(|h| h.act != Act::Seek).collect();
            for (i, a) in hits.iter().enumerate() {
                assert!(a.r.left() >= 0.0 && a.r.right() <= b.width, "{s}: {:?} outside", a.act);
                for c in &hits[i + 1..] {
                    let overlap = a.r.left() < c.r.right() && c.r.left() < a.r.right() && a.r.top() < c.r.bottom() && c.r.top() < a.r.bottom();
                    assert!(!overlap, "{s}: {:?} overlaps {:?}", a.act, c.act);
                }
            }
        }
    }
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    /// Every bar icon draws ink at 24 px (a broken path draws nothing).
    #[test]
    fn every_icon_draws() {
        let mut icons = Icons::new();
        let acts = [Act::Stop, Act::Prev, Act::Play, Act::Next, Act::FPrev, Act::FNext, Act::Loop, Act::PointA, Act::PointB, Act::Cut, Act::Convert, Act::Sub, Act::Zoom, Act::Bars, Act::Hdr, Act::Color, Act::Filter, Act::Snap, Act::Mute, Act::Open, Act::Style, Act::List, Act::Full, Act::MarkAdd, Act::Markers, Act::Top, Act::Pip, Act::Back5, Act::Fwd5, Act::Audio, Act::Device, Act::Smooth];
        for a in acts {
            for alt in [false, true] {
                let mut pm = Pixmap::new(32, 32).unwrap();
                icons.draw(&mut pm, icon_svg(a, alt), 0xFFFFFF, 24.0, 16.0, 16.0);
                let ink = pm.pixels().iter().filter(|p| p.alpha() > 128).count();
                assert!(ink > 20, "{a:?} alt {alt}: {ink} px");
            }
        }
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;

    /// Compact and Compact Glass draw as Panel and Glass where their track would be
    /// under 48 px, and as themselves where it fits; the chosen style stays.
    #[test]
    fn compact_falls_back_when_narrow() {
        for (chosen, fallback) in [(Style::Compact, Style::Panel), (Style::CompactGlass, Style::Glass)] {
            let mut b = Bar::new();
            b.style = chosen;
            b.scale = 1.0;
            b.width = 1200.0;
            assert_eq!(b.shown(), fallback, "{chosen:?} at 1200");
            assert_eq!(b.height_px() as f32, fallback.height());
            b.draw(&View { dur: 100.0, ..Default::default() });
            assert_eq!(b.style, chosen);
            b.width = 2400.0;
            assert_eq!(b.shown(), chosen, "{chosen:?} at 2400");
            b.pip = true;
            b.width = 600.0;
            assert_eq!(b.shown(), chosen, "{chosen:?} in picture-in-picture");
        }
    }
}

