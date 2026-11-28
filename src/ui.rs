//! The control bar: layout, drawing and hit tests. Sizes are design px (4 px grid)
//! times the window scale.

use crate::gfx::*;
use resvg::tiny_skia::{GradientStop, LinearGradient, Paint, Pixmap, Point, Rect, SpreadMode, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Panel,
    Glass,
    Compact,
}

impl Style {
    pub fn next(self) -> Self {
        match self {
            Style::Panel => Style::Glass,
            Style::Glass => Style::Compact,
            Style::Compact => Style::Panel,
        }
    }
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Style::Glass,
            2 => Style::Compact,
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
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Stop, Prev, Play, Next, FPrev, FNext, Loop, Ab, Cut,
    Speed, Sub, Zoom, Bars, Hdr, Color, Filter, Snap,
    Mute, Vol, Seek, Time, Open, Style, List, Full, MarkAdd, Markers,
    Marker(usize),
}

impl Act {
    pub fn name(self) -> &'static str {
        match self {
            // every tooltip names its key, so the keys can be found
            Act::Stop => "Stop", Act::Prev => "Previous video (PgUp)", Act::Play => "Play / Pause (Space)",
            Act::Next => "Next video (PgDn)", Act::FPrev => concat!("Previous frame (, or ", ctrl!(), " + wheel up)"), Act::FNext => concat!("Next frame (. or ", ctrl!(), " + wheel down)"),
            Act::Loop => "Loop", Act::Ab => "A-B Looper (L)", Act::Cut => "Loop Cutter",
            Act::Speed => concat!("Playback speed ([ and ], hold ", ctrl!(), " to speed up)"), Act::Sub => "Subtitles", Act::Zoom => "Zoom",
            Act::Bars => "Smart Black Bar Removal", Act::Hdr => "HDR Fixer",
            Act::Color => "Colour Correction", Act::Filter => "Filters", Act::Snap => "Snapshot (S)",
            Act::Mute => "Mute (M)", Act::Vol => "Volume (Up / Down, wheel)", Act::Seek => "Seek (Left / Right)", Act::MarkAdd => "Add a marker here (K)", Act::Markers => "Markers",
            Act::Open => concat!("Open files (", ctrl!(), "+O)"), Act::Time => "Total or remaining time", Act::Style => concat!("Settings: bar style (", ctrl!(), "+B), updates"), Act::List => "Playlist (P)", Act::Full => "Fullscreen (F, double-click)", Act::Marker(_) => "Marker",
        }
    }
    /// Buttons that open a panel above the bar.
    pub fn has_panel(self) -> bool {
        matches!(self, Act::Speed | Act::Zoom | Act::Sub | Act::Cut | Act::Color | Act::Filter | Act::Style | Act::Markers)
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
    pub speed: f64,
    pub hdr: bool,
    pub crop: bool,
    pub color: bool,
    pub filter: bool,
    pub zoomed: bool,
    pub subs: bool,
    pub list: bool,
    pub open: Option<Act>,
    pub markers: Vec<f64>,
    pub hover: Option<Act>,
    pub drag_seek: Option<f64>,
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
}

const LEFT: &[Item] = &[
    Item::Btn(Act::Open), Item::Btn(Act::Stop), Item::Btn(Act::Prev), Item::Play, Item::Btn(Act::Next), Item::Sep,
    Item::Btn(Act::FPrev), Item::Btn(Act::FNext), Item::Sep,
    Item::Btn(Act::Loop), Item::Btn(Act::Ab), Item::Btn(Act::MarkAdd), Item::Btn(Act::Markers), Item::Btn(Act::Cut),
];
const RIGHT: &[Item] = &[
    Item::Speed, Item::Btn(Act::Sub), Item::Btn(Act::Zoom), Item::Btn(Act::Bars), Item::Sep,
    Item::Btn(Act::Hdr), Item::Btn(Act::Color), Item::Btn(Act::Filter), Item::Btn(Act::Snap), Item::Sep,
    Item::Vol, Item::Sep, Item::Btn(Act::Style), Item::Btn(Act::List), Item::Btn(Act::Full),
];

pub fn icon_svg(a: Act, alt: bool) -> &'static str {
    match a {
        Act::Stop => r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="C"/>"#,
        Act::Prev => r#"<path d="M7 5v14" stroke="C" stroke-width="2" stroke-linecap="round"/><path d="M18 5 9 12l9 7z" fill="C"/>"#,
        Act::Next => r#"<path d="M17 5v14" stroke="C" stroke-width="2" stroke-linecap="round"/><path d="M6 5l9 7-9 7z" fill="C"/>"#,
        Act::Play if alt => r#"<rect x="6" y="5" width="4" height="14" rx="1" fill="C"/><rect x="14" y="5" width="4" height="14" rx="1" fill="C"/>"#,
        Act::Play => r#"<path d="M7 4.5v15a1 1 0 0 0 1.5.9l12-7.5a1 1 0 0 0 0-1.8l-12-7.5A1 1 0 0 0 7 4.5z" fill="C"/>"#,
        Act::FPrev => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 6l-6 6 6 6"/><path d="M5 6v12"/></g>"#,
        Act::FNext => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l6 6-6 6"/><path d="M19 6v12"/></g>"#,
        Act::Loop => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17 2l3 3-3 3"/><path d="M4 11V9a4 4 0 0 1 4-4h12"/><path d="M7 22l-3-3 3-3"/><path d="M20 13v2a4 4 0 0 1-4 4H4"/></g>"#,
        Act::Ab => r#"<text x="12" y="16" text-anchor="middle" font-family="Segoe UI" font-size="11" font-weight="700" fill="C">A-B</text>"#,
        Act::Cut => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M20 4 8.1 15.9"/><path d="M14.5 14.5 20 20"/><path d="M8.1 8.1 12 12"/></g>"#,
        Act::Sub => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="M7 15h4M14 15h3M7 11h2M12 11h5"/></g>"#,
        Act::Zoom => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/></g>"#,
        Act::Bars => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 8h18M3 16h18"/><path d="M12 10v4"/></g>"#,
        Act::Hdr => r#"<text x="12" y="15.5" text-anchor="middle" font-family="Segoe UI" font-size="9" font-weight="700" fill="C">HDR</text><rect x="2" y="5" width="20" height="14" rx="3" fill="none" stroke="C" stroke-width="1.5"/>"#,
        Act::Color => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 1 0 18z" fill="C"/></g>"#,
        Act::Filter => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/><path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z"/></g>"#,
        Act::Snap => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 8h3l2-3h6l2 3h3v11H4z"/><circle cx="12" cy="13" r="3.5"/></g>"#,
        Act::Mute if alt => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H3v6h3l5 4z" fill="C"/><path d="M16 9l6 6M22 9l-6 6"/></g>"#,
        Act::Mute => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H3v6h3l5 4z" fill="C"/><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/></g>"#,
        // Tabler "bookmark-plus" and "bookmarks"
        Act::MarkAdd => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 7v14l-6 -4l-6 4v-14a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4z"/><path d="M12 8v4M10 10h4"/></g>"#,
        Act::Markers => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 10v11l-5 -3l-5 3v-11a3 3 0 0 1 3 -3h4a3 3 0 0 1 3 3z"/><path d="M11 3h5a3 3 0 0 1 3 3v11"/></g>"#,
        // Tabler "folder-open"
        Act::Open => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 19l2.757 -7.351a1 1 0 0 1 .936 -.649h12.307a1 1 0 0 1 .986 1.164l-.996 5.211a2 2 0 0 1 -1.964 1.625h-14.026a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2h4l3 3h7a2 2 0 0 1 2 2v2"/></g>"#,
        // Tabler "settings"
        Act::Style => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.325 4.317c.426 -1.756 2.924 -1.756 3.35 0a1.724 1.724 0 0 0 2.573 1.066c1.543 -.94 3.31 .826 2.37 2.37a1.724 1.724 0 0 0 1.065 2.572c1.756 .426 1.756 2.924 0 3.35a1.724 1.724 0 0 0 -1.066 2.573c.94 1.543 -.826 3.31 -2.37 2.37a1.724 1.724 0 0 0 -2.572 1.065c-.426 1.756 -2.924 1.756 -3.35 0a1.724 1.724 0 0 0 -2.573 -1.066c-1.543 .94 -3.31 -.826 -2.37 -2.37a1.724 1.724 0 0 0 -1.065 -2.572c-1.756 -.426 -1.756 -2.924 0 -3.35a1.724 1.724 0 0 0 1.066 -2.573c-.94 -1.543 .826 -3.31 2.37 -2.37c1 .608 2.296 .07 2.572 -1.065z"/><circle cx="12" cy="12" r="3"/></g>"#,
        Act::List => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round"><path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/></g>"#,
        Act::Full => r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3M16 21h3a2 2 0 0 0 2-2v-3"/></g>"#,
        Act::Speed | Act::Vol | Act::Seek | Act::Time | Act::Marker(_) => "",
    }
}

pub struct Bar {
    pub style: Style,
    pub scale: f32,
    pub width: f32, // physical px
    pub hits: Vec<Hit>,
    seek_track: Rect,
    vol_track: Rect,
    pub fonts: Fonts,
    pub icons: Icons,
}

impl Bar {
    pub fn new() -> Self {
        Bar {
            style: Style::Panel,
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
        (self.style.height() * self.scale).round() as u32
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

    fn item_w(&self, it: &Item) -> f32 {
        let play = if self.style == Style::Panel { 40.0 } else { 32.0 };
        match it {
            Item::Btn(_) => 32.0,
            Item::Play => play,
            Item::Speed => 48.0,
            Item::Sep => 8.0,
            Item::Vol => 32.0 + 8.0 + self.vol_track_w() + 8.0 + 36.0,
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
        let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
        self.hits.clear();

        match self.style {
            Style::Panel | Style::Compact => {
                fill(&mut pm, rect(0.0, 0.0, w, h), &paint(PANEL, 0.88));
                fill(&mut pm, rect(0.0, 0.0, w, s.round().max(1.0)), &paint(LINE, 1.0));
            }
            Style::Glass => {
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

        let (seek_cy, row_cy) = match self.style {
            Style::Panel => (20.0, 56.0),
            Style::Glass => (44.0, 80.0),
            Style::Compact => (28.0, 28.0),
        };
        let pad = 16.0 * s;
        let gap = 4.0 * s;

        let mut x = pad;
        for it in LEFT {
            let iw = self.item_w(it) * s;
            self.draw_item(&mut pm, it, x, row_cy * s, iw, v);
            x += iw + gap;
        }
        let left_end = x - gap;
        let total: f32 = RIGHT.iter().map(|it| self.item_w(it) * s + gap).sum::<f32>() - gap;
        let mut x = w - pad - total;
        let right_start = x;
        for it in RIGHT {
            let iw = self.item_w(it) * s;
            self.draw_item(&mut pm, it, x, row_cy * s, iw, v);
            x += iw + gap;
        }

        let (sx0, sx1) = match self.style {
            Style::Compact => (left_end + gap + 8.0 * s, right_start - gap - 8.0 * s),
            _ => (pad, w - pad),
        };
        // The track reflows into the room between the controls (draw_seek drops the times
        // when they do not fit). Compact at a narrow window has no room at all between
        // its button groups (negative at 1048 px), so there the track becomes a line
        // across the bar's top edge, clear of every button.
        if self.style == Style::Compact && sx1 - sx0 < 48.0 * s {
            self.draw_seek_line(&mut pm, pad, w - pad, v);
        } else {
            self.draw_seek(&mut pm, sx0, sx1, seek_cy * s, v);
        }
        pm
    }

    /// The seek track as a thin line along the top edge, without times (Compact, narrow).
    fn draw_seek_line(&mut self, pm: &mut Pixmap, x0: f32, x1: f32, v: &View) {
        let s = self.scale;
        let th = 4.0 * s;
        let tr = rect(x0, 4.0 * s, x1 - x0, th);
        self.seek_track = tr;
        // the hit band stays above the buttons (they start 12 px down)
        self.hits.push(Hit { act: Act::Seek, r: rect(x0, 0.0, x1 - x0, 10.0 * s) });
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
        let room = x1 - x0 >= lw + rw + 24.0 * s + 48.0 * s;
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
        if let Some(a) = v.ab_a {
            let ax = fx(a);
            let bx = v.ab_b.map(fx).unwrap_or(ax);
            fill(pm, rect(ax, cy - 6.0 * s, bx - ax, 12.0 * s), &paint(ACCENT, 0.24));
            fill(pm, rect(ax - s, cy - 6.0 * s, 2.0 * s, 12.0 * s), &paint(ACCENT, 1.0));
            if v.ab_b.is_some() {
                fill(pm, rect(bx - s, cy - 6.0 * s, 2.0 * s, 12.0 * s), &paint(ACCENT, 1.0));
            }
        }
        for (i, &t) in v.markers.iter().enumerate() {
            let mx = fx(t);
            let hot = v.hover == Some(Act::Marker(i));
            let mw = if hot { 4.0 } else { 2.0 } * s;
            fill(pm, rect(mx - mw / 2.0, cy - 10.0 * s, mw, 8.0 * s), &paint(ROSE, 1.0));
            self.hits.push(Hit { act: Act::Marker(i), r: rect(mx - 4.0 * s, cy - 12.0 * s, 8.0 * s, 10.0 * s) });
        }
        let kr = 6.0 * s;
        let kx = fx(pos);
        rrect(pm, rect(kx - kr, cy - kr, kr * 2.0, kr * 2.0), kr, &paint(S100, 1.0));
    }

    fn draw_item(&mut self, pm: &mut Pixmap, it: &Item, x: f32, cy: f32, iw: f32, v: &View) {
        let s = self.scale;
        match it {
            Item::Sep => fill(pm, rect(x + iw / 2.0 - 0.5 * s, cy - 10.0 * s, s.max(1.0), 20.0 * s), &paint(LINE, 1.0)),
            Item::Play => {
                let r = rect(x, cy - iw / 2.0, iw, iw);
                self.hits.push(Hit { act: Act::Play, r });
                let playing = !v.paused;
                let (fg, isz) = if self.style == Style::Panel {
                    let a = if v.hover == Some(Act::Play) { 1.0 } else { 0.92 };
                    rrect(pm, r, iw, &paint(S100, a));
                    (PANEL, 20.0)
                } else {
                    if v.hover == Some(Act::Play) {
                        rrect(pm, r, 8.0 * s, &paint(PANEL2, 1.0));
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
        if self.style == Style::Glass { S100 } else { S300 }
    }

    fn btn_bg(&self, pm: &mut Pixmap, r: Rect, a: Act, on: bool, v: &View) {
        let s = self.scale;
        if on || v.open == Some(a) {
            rrect(pm, r, 8.0 * s, &paint(ACCENT, 0.12));
        } else if v.hover == Some(a) {
            rrect(pm, r, 8.0 * s, &paint(PANEL2, 1.0));
        }
    }

    fn draw_btn(&mut self, pm: &mut Pixmap, a: Act, x: f32, cy: f32, iw: f32, v: &View) {
        let s = self.scale;
        let r = rect(x, cy - iw / 2.0, iw, iw);
        self.hits.push(Hit { act: a, r });
        let on = match a {
            Act::Loop => v.looping,
            Act::Ab => v.ab_a.is_some(),
            Act::Hdr => v.hdr,
            Act::Zoom => v.zoomed,
            Act::Bars => v.crop,
            Act::Color => v.color,
            Act::Filter => v.filter,
            Act::Sub => v.subs,
            Act::List => v.list,
            _ => false,
        };
        self.btn_bg(pm, r, a, on, v);
        let c = if on || v.open == Some(a) {
            ACCENT
        } else if v.hover == Some(a) {
            S100
        } else {
            self.fg()
        };
        let alt = a == Act::Mute && v.mute;
        self.icons.draw(pm, icon_svg(a, alt), c, 20.0 * s, x + iw / 2.0, cy);
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    /// At the smallest window (1120 px) and at 1280 px, in every bar style and at 100% and
    /// 150% scale, no two controls overlap and every control lies inside the bar.
    #[test]
    fn bar_fits_smallest_window() {
        for style in 0..3u8 {
            for (w, s) in [(1120.0, 1.0), (1680.0, 1.5), (1280.0, 1.0)] {
                let mut b = Bar::new();
                b.style = Style::from_u8(style);
                b.scale = s;
                b.width = w;
                let v = View { dur: 100.0, pos: 10.0, speed: 1.0, volume: 100.0, ..Default::default() };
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





