//! The right-click menu: every bar action in one list, with submenus for Loop, Speed,
//! Video (Zoom inside it) and Bar style. Menus are small popup windows of their own, so
//! a menu taller than the video window still shows whole; placement keeps each one next
//! to the cursor (or its row) and inside the monitor's work area.

/// One menu row. `Sub` rows open a submenu; the rest act when clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Open,
    Play,
    Stop,
    Prev,
    Next,
    LoopSub,
    SpeedSub,
    Subtitles,
    Mute,
    VideoSub,
    Snapshot,
    Playlist,
    Fullscreen,
    OnTop,
    MultiInstance,
    Pip,
    Delete,
    DeleteForGood,
    /// rename the playing file
    Rename,
    /// the playing file selected in Finder (Explorer on Windows)
    Reveal,
    StyleSub,
    MarkersSub,
    Updates,
    Install,
    // Loop
    LoopToggle,
    AbLoop,
    AbOut,
    Cutter,
    Convert,
    // Speed
    Speed(u8),
    // Video
    ZoomSub,
    Bars,
    Hdr,
    Color,
    Filters,
    // Zoom
    Zoom(u8),
    FitWindow,
    // Bar style
    Style(u8),
    // Markers
    AddMarker,
    Marker(u8),
    // Audio track and Audio device: an index into State's lists
    AudioSub,
    DeviceSub,
    Smooth,
    SmoothMode(u8),
    SmoothFps,
    /// the Mac's smooth motion engine: 0 EZS-Core, 1 Apple frame interpolation
    SmoothEngine(u8),
    /// a graphics card for EZS Smooth Motion: an index into State::cards
    SmoothCard(u8),
    /// two graphics cards may be chosen
    SmoothMulti,
    // the right-click menu of a text field
    TextUndo,
    TextCut,
    TextCopy,
    TextPaste,
    TextDelete,
    TextAll,
    Track(u8),
    Device(u8),
}

impl Item {
    pub fn opens(self) -> Option<Level> {
        match self {
            Item::LoopSub => Some(Level::Loop),
            Item::SpeedSub => Some(Level::Speed),
            Item::VideoSub => Some(Level::Video),
            Item::StyleSub => Some(Level::Style),
            Item::MarkersSub => Some(Level::Markers),
            Item::ZoomSub => Some(Level::Zoom),
            Item::AudioSub => Some(Level::Audio),
            Item::DeviceSub => Some(Level::Device),
            Item::Smooth => Some(Level::Smooth),
            _ => None,
        }
    }

    /// A stable number for the panel code's hit ids.
    pub fn code(self) -> u16 {
        match self {
            Item::Speed(i) => 100 + i as u16,
            Item::Zoom(i) => 200 + i as u16,
            Item::Style(i) => 300 + i as u16,
            Item::Marker(i) => 400 + i as u16,
            Item::Track(i) => 700 + i as u16,
            Item::Device(i) => 1000 + i as u16,
            Item::SmoothMode(i) => 1300 + i as u16,
            Item::SmoothEngine(i) => 1303 + i as u16,
            Item::SmoothCard(i) => 1310 + i as u16,
            other => ALL.iter().position(|x| *x == other).unwrap_or(0) as u16,
        }
    }

    pub fn from_code(c: u16) -> Option<Item> {
        match c {
            100..=199 => Some(Item::Speed((c - 100) as u8)),
            200..=299 => Some(Item::Zoom((c - 200) as u8)),
            300..=399 => Some(Item::Style((c - 300) as u8)),
            400..=655 => Some(Item::Marker((c - 400) as u8)),
            700..=955 => Some(Item::Track((c - 700) as u8)),
            1000..=1255 => Some(Item::Device((c - 1000) as u8)),
            1300..=1302 => Some(Item::SmoothMode((c - 1300) as u8)),
            1303..=1304 => Some(Item::SmoothEngine((c - 1303) as u8)),
            1310..=1326 => Some(Item::SmoothCard((c - 1310) as u8)),
            _ => ALL.get(c as usize).copied(),
        }
    }
}

const ALL: [Item; 47] = [
    Item::Open, Item::Play, Item::Stop, Item::Prev, Item::Next, Item::LoopSub, Item::SpeedSub,
    Item::Subtitles, Item::Mute, Item::VideoSub, Item::Snapshot, Item::Playlist, Item::Fullscreen,
    Item::StyleSub, Item::Updates, Item::Install, Item::LoopToggle, Item::AbLoop, Item::Cutter,
    Item::ZoomSub, Item::Bars, Item::Hdr, Item::Color, Item::Filters, Item::FitWindow,
    Item::MarkersSub, Item::AddMarker, Item::OnTop, Item::Pip, Item::Delete, Item::DeleteForGood, Item::AbOut, Item::Convert,
    Item::AudioSub, Item::DeviceSub, Item::Smooth, Item::SmoothFps, Item::Rename, Item::Reveal,
    Item::SmoothMulti, Item::TextUndo, Item::TextCut, Item::TextCopy, Item::TextPaste, Item::TextDelete, Item::TextAll,
    Item::MultiInstance,
];

/// Which menu a window shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Main,
    Loop,
    Speed,
    Video,
    Style,
    Zoom,
    Markers,
    Audio,
    Device,
    Smooth,
    /// a text field's right-click menu
    Text,
}

/// A row as drawn: what it does, its label, the text at its right, ticked or not.
/// `None` is a separator.
pub type Row = Option<(Item, String, String, bool)>;

/// What the menu shows as current.
pub struct State {
    pub looping: bool,
    pub speed_stop: usize,
    pub speed: f64,
    pub muted: bool,
    pub zoom: usize,
    pub hdr: bool,
    /// EZS Smooth Motion: 0 off, 1 this video, 2 this folder
    pub smooth: u8,
    pub smooth_fps: bool,
    /// the Mac's engine (0 EZS-Core, 1 Apple) and whether Apple's exists; None: no choice
    pub smooth_engine: Option<(u8, bool)>,
    /// the PC's graphics cards for EZS Smooth Motion: name, chosen
    pub cards: Vec<(String, bool)>,
    /// two cards may be chosen
    pub multi: bool,
    pub style: u8,
    /// an installed copy exists (or this is it): the first row reinstalls
    pub installed: bool,
    /// the video's markers: time label and name
    pub markers: Vec<(String, String)>,
    pub on_top: bool,
    pub multi_instance: bool,
    /// the video's audio tracks and the system's outputs: label, current
    pub tracks: Vec<(String, bool)>,
    pub devices: Vec<(String, bool)>,
}

pub const SPEEDS: [&str; 12] = ["0.25\u{00D7}", "0.50\u{00D7}", "0.75\u{00D7}", "1.00\u{00D7}", "1.25\u{00D7}", "1.50\u{00D7}", "1.75\u{00D7}", "2.00\u{00D7}", "2.50\u{00D7}", "3.00\u{00D7}", "3.50\u{00D7}", "4.00\u{00D7}"];
pub const ZOOM_NAMES: [&str; 6] = ["Fit to screen", "Fill screen (crop)", "Stretch", "50% (half size)", "100% (native pixels)", "200%"];
const SUB: &str = "\u{203A}";

fn row(i: Item, label: &str, right: &str, on: bool) -> Row {
    Some((i, label.to_string(), right.to_string(), on))
}

/// The rows of one menu.
pub fn rows(level: Level, s: &State) -> Vec<Row> {
    match level {
        Level::Main => {
            // install first, then everything else
            let mut v = vec![
                row(Item::Install, if s.installed { "Reinstall ArkVid" } else { "Install ArkVid" }, "", false),
                None,
            ];
            // macOS: no install (the app is dragged to Applications)
            if cfg!(target_os = "macos") {
                v.clear();
            }
            v.extend([
                row(Item::Open, "Open files\u{2026}", concat!(ctrl!(), "+O"), false),
                row(Item::Reveal, if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Explorer" }, concat!(ctrl!(), "+Enter"), false),
                None,
                row(Item::Play, "Play / Pause", "Space", false),
                row(Item::Stop, "Stop", "X", false),
                row(Item::Prev, "Previous video", "PgUp", false),
                row(Item::Next, "Next video", "PgDn", false),
                row(Item::LoopSub, "Loop", SUB, false),
                None,
                row(Item::SpeedSub, "Speed", &format!("{:.2}\u{00D7} {SUB}", s.speed), false),
                row(Item::Subtitles, "Subtitles\u{2026}", "S", false),
                // no tick column in the main menu: the label says what a click does
                row(Item::Mute, if s.muted { "Unmute" } else { "Mute" }, "M", false),
                row(Item::VideoSub, "Video", SUB, false),
                None,
                row(Item::Snapshot, "Snapshot", "W", false),
                row(Item::Playlist, "Playlist", "P", false),
                row(Item::Fullscreen, "Fullscreen", "F", false),
                row(Item::OnTop, if s.on_top { "Always on top: on" } else { "Always on top" }, "T", false),
                row(Item::Pip, "Picture-in-picture", "U", false),
                None,
                row(Item::Rename, "Rename\u{2026}", "F2", false),
                row(Item::Delete, if cfg!(target_os = "macos") { "Move to Trash" } else { "Delete" }, if cfg!(target_os = "macos") { "Delete" } else { "Del" }, false),
                row(Item::DeleteForGood, "Delete directly", if cfg!(target_os = "macos") { "Shift+Delete" } else { "Shift+Del" }, false),
                row(Item::MarkersSub, "Markers", &if s.markers.is_empty() { SUB.to_string() } else { format!("{} {SUB}", s.markers.len()) }, false),
                row(Item::StyleSub, "Bar style", SUB, false),
                None,
            ]);
            // Audio track and Audio device sit after Subtitles, each only with a choice to make
            if let Some(i) = v.iter().position(|r| matches!(r, Some((Item::Subtitles, ..)))) {
                let mut at = i + 1;
                if s.devices.len() > 1 {
                    let cur = s.devices.iter().find(|d| d.1).map(|d| d.0.clone()).unwrap_or_default();
                    v.insert(at, row(Item::DeviceSub, "Audio device", &format!("{} {SUB}", short(&cur)), false));
                }
                if s.tracks.len() > 1 {
                    let cur = s.tracks.iter().position(|t| t.1).map(|n| format!("{} {SUB}", n + 1)).unwrap_or_else(|| SUB.to_string());
                    v.insert(at, row(Item::AudioSub, "Audio track", &cur, false));
                    at += 1;
                }
                let _ = at;
            }
            v.push(row(Item::MultiInstance, if s.multi_instance { "Multi-instance mode: on" } else { "Multi-instance mode" }, "", false));
            v.push(row(Item::Updates, "Check for updates", concat!("v", env!("CARGO_PKG_VERSION")), false));
            v
        }
        Level::Loop => vec![
            row(Item::LoopToggle, "Loop", "R", s.looping),
            row(Item::AbLoop, "Add In Point", "I", false),
            row(Item::AbOut, "Add Out Point", "O", false),
            row(Item::Cutter, "Loop Cutter\u{2026}", "C", false),
            row(Item::Convert, "Quick Convert\u{2026}", "Q", false),
        ],
        Level::Speed => SPEEDS.iter().enumerate().map(|(i, l)| row(Item::Speed(i as u8), l, "", i == s.speed_stop)).collect(),
        Level::Video => vec![
            row(Item::ZoomSub, "Zoom", &format!("{} {SUB}", ZOOM_NAMES.get(s.zoom).map(|z| z.split(' ').next().unwrap_or("")).unwrap_or("")), false),
            row(Item::Bars, "Black Bar Removal", "B", false),
            row(Item::Hdr, "HDR Fixer", "H", s.hdr),
            row(Item::Color, "Colour Correction\u{2026}", "G", false),
            row(Item::Filters, "Filters\u{2026}", "V", false),
            row(Item::Smooth, "EZS Smooth Motion", &format!("{} {SUB}", ["Off", "On", "Folder"][s.smooth.min(2) as usize]), false),
        ],
        Level::Zoom => {
            let mut v: Vec<Row> = Vec::new();
            for (i, z) in ZOOM_NAMES.iter().enumerate() {
                if i == 3 {
                    v.push(None);
                }
                v.push(row(Item::Zoom(i as u8), z, "", i == s.zoom));
            }
            v.push(None);
            v.push(row(Item::FitWindow, "Fit window to video", "", false));
            v
        }
        Level::Markers => {
            let mut v = vec![row(Item::AddMarker, "Add marker here", "K", false)];
            if !s.markers.is_empty() {
                v.push(None);
            }
            for (i, (t, name)) in s.markers.iter().enumerate().take(200) {
                let label = if name.is_empty() { format!("Marker {}", i + 1) } else { name.clone() };
                v.push(row(Item::Marker(i as u8), &label, t, false));
            }
            v
        }
        Level::Audio => s.tracks.iter().enumerate().take(200).map(|(i, (l, on))| row(Item::Track(i as u8), l, "", *on)).collect(),
        Level::Device => s.devices.iter().enumerate().take(200).map(|(i, (l, on))| row(Item::Device(i as u8), l, "", *on)).collect(),
        Level::Smooth => {
            let mut v = vec![
                row(Item::SmoothMode(0), "Disabled", "", s.smooth == 0),
                row(Item::SmoothMode(1), "Enabled", "E", s.smooth == 1),
                row(Item::SmoothMode(2), "Enabled only for this folder", "", s.smooth == 2),
                None,
                row(Item::SmoothFps, "Show FPS counter", "", s.smooth_fps),
            ];
            if s.cards.len() > 1 {
                v.push(row(Item::SmoothMulti, "Multi-GPU", "", s.multi));
            }
            // the Mac: the engine (Apple's exists only on macOS); main.rs greys Apple's row
            // where the system lacks it
            if let Some((e, _)) = s.smooth_engine {
                v.push(None);
                v.push(row(Item::SmoothEngine(0), "EZS-Core", "", e == 0));
                v.push(row(Item::SmoothEngine(1), "Apple frame interpolation", "", e == 1));
            }
            // the graphics cards, with a choice only when the PC has more than one; one is
            // ticked, or two with Multi-GPU on (EZS-Core shares the work between two at most)
            if s.cards.len() > 1 {
                v.push(None);
                for (i, (name, on)) in s.cards.iter().enumerate().take(16) {
                    v.push(row(Item::SmoothCard(i as u8), name, "", *on));
                }
            }
            v
        }
        Level::Text => vec![
            row(Item::TextUndo, "Undo", concat!(ctrl!(), "+Z"), false),
            None,
            row(Item::TextCut, "Cut", concat!(ctrl!(), "+X"), false),
            row(Item::TextCopy, "Copy", concat!(ctrl!(), "+C"), false),
            row(Item::TextPaste, "Paste", concat!(ctrl!(), "+V"), false),
            row(Item::TextDelete, "Delete", if cfg!(target_os = "macos") { "" } else { "Del" }, false),
            None,
            row(Item::TextAll, "Select all", concat!(ctrl!(), "+A"), false),
        ],
        Level::Style => vec![
            row(Item::Style(0), "Panel", concat!(ctrl!(), "+B"), s.style == 0),
            row(Item::Style(1), "Glass", "", s.style == 1),
            row(Item::Style(4), "Liquid Glass", "", s.style == 4),
        ],
    }
}

/// A device name short enough for the right-hand column of a menu row.
fn short(name: &str) -> String {
    let n: String = name.chars().take(14).collect();
    if name.chars().count() > 14 { format!("{}\u{2026}", n.trim_end()) } else { n }
}

/// A rectangle in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Where a menu of `w` x `h` opens for a click at screen (`cx`, `cy`): down and to the
/// right of the cursor, flipped to the left or moved up where that would leave `work`
/// (the monitor's work area), and never outside it.
pub fn place_at_cursor(cx: i32, cy: i32, w: i32, h: i32, work: Area) -> (i32, i32) {
    let gap = 2;
    let mut x = cx + gap;
    if x + w > work.x + work.w {
        x = cx - gap - w;
    }
    let mut y = cy + gap;
    if y + h > work.y + work.h {
        y = work.y + work.h - h;
    }
    (x.clamp(work.x, (work.x + work.w - w).max(work.x)), y.clamp(work.y, (work.y + work.h - h).max(work.y)))
}

/// Where a submenu opens beside its parent menu (`parent`): to the right, its first row
/// level with the row that opened it (top at `row_y`), else to the left; moved up when it
/// would run past the bottom of `work`.
pub fn place_beside(parent: Area, row_y: i32, w: i32, h: i32, pad: i32, work: Area) -> (i32, i32) {
    let overlap = 4;
    let mut x = parent.x + parent.w - overlap;
    if x + w > work.x + work.w {
        x = parent.x - w + overlap;
    }
    let mut y = row_y - pad;
    if y + h > work.y + work.h {
        y = work.y + work.h - h;
    }
    (x.clamp(work.x, (work.x + work.w - w).max(work.x)), y.clamp(work.y, (work.y + work.h - h).max(work.y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area { x: 0, y: 0, w: 1920, h: 1040 };

    fn inside(x: i32, y: i32, w: i32, h: i32) -> bool {
        x >= WORK.x && y >= WORK.y && x + w <= WORK.x + WORK.w && y + h <= WORK.y + WORK.h
    }

    #[test]
    fn opens_at_the_cursor_and_stays_on_screen() {
        let (w, h) = (232, 568);
        // middle of the screen: right below the cursor
        assert_eq!(place_at_cursor(500, 300, w, h, WORK), (502, 302));
        // near the right edge: flips to the left of the cursor
        let (x, y) = place_at_cursor(1900, 300, w, h, WORK);
        assert_eq!((x, y), (1900 - 2 - w, 302));
        // near the bottom: moves up, its bottom on the work area's bottom
        let (x, y) = place_at_cursor(500, 1000, w, h, WORK);
        assert_eq!((x, y), (502, 1040 - h));
        // a corner, and a second monitor to the left (negative x): inside every time
        for (cx, cy) in [(1919, 1039), (0, 0), (1919, 0), (0, 1039)] {
            let (x, y) = place_at_cursor(cx, cy, w, h, WORK);
            assert!(inside(x, y, w, h), "{cx},{cy} -> {x},{y}");
        }
        let left = Area { x: -1920, y: 0, w: 1920, h: 1040 };
        let (x, y) = place_at_cursor(-5, 500, w, h, left);
        assert!(x >= -1920 && x + w <= 0 && y + h <= 1040, "{x},{y}");
    }

    #[test]
    fn submenus_open_beside_and_stay_on_screen() {
        let parent = Area { x: 502, y: 302, w: 232, h: 568 };
        // room at the right: beside it, first row level with the opener
        assert_eq!(place_beside(parent, 600, 160, 400, 8, WORK), (502 + 232 - 4, 592));
        // no room at the right: on the left side of the parent
        let p = Area { x: 1680, y: 100, w: 232, h: 568 };
        let (x, _) = place_beside(p, 300, 232, 300, 8, WORK);
        assert_eq!(x, 1680 - 232 + 4);
        // tall submenu low down: moved up to end on the work area's bottom
        let (_, y) = place_beside(parent, 900, 160, 400, 8, WORK);
        assert_eq!(y, 1040 - 400);
    }

    #[test]
    fn codes_round_trip() {
        for i in ALL.iter().copied().chain([Item::Speed(5), Item::Zoom(2), Item::Style(1)]) {
            assert_eq!(Item::from_code(i.code()), Some(i), "{i:?}");
        }
    }
}
