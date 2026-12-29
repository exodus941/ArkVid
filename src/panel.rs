//! Panels that open above a bar button: an immediate-mode widget list drawn twice,
//! once to measure and once to paint. Sizes are design px times the scale.

use crate::gfx::*;
use resvg::tiny_skia::{Pixmap, Rect};

/// Every clickable thing in every panel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pw {
    SpeedSlider,
    /// a right-click menu row (menu::Item::code)
    Menu(u16),
    BarStyle(u8),
    CheckUpdates,
    Install,
    SubKeyGet,
    SubKeyField,
    SubKeySave,
    SubKeyLater,
    Zoom(u8),
    /// snapshot: false the source frame, true what the window shows
    Snap(bool),
    SubOff,
    SubTrack(i64),
    SubSearch,
    /// the user's own search words, and the button beside them
    SubQuery,
    SubQueryGo,
    /// subtitle sync: 50 ms earlier / later
    SubSyncMinus,
    SubSyncPlus,
    SubResult(usize),
    SubLoadFile,
    CutMode(u8),
    CutScale(u8),
    CutExport,
    /// the Loop Cutter's format menu field and its rows (0 Source, 1 H.264, 2 H.265,
    /// 3 ProRes, 4 AV1); Export beside it
    CutFormat,
    CutFormatPick(u8),
    /// Quick Convert: the format menu, its rows, Export
    ConvFormat,
    ConvFormatPick(u8),
    ConvExport,
    CutReveal,
    /// export with the on-screen effects
    CutFx,
    ColorOn,
    ColorSlider(u8),
    ColorLut,
    ColorLutClear,
    ColorReset,
    FilterOn,
    /// the preset list (index among all presets): select, clone, delete one
    FilterRow(usize),
    FilterClone(usize),
    FilterDelete(usize),
    FilterNew,
    /// the kernel field opens its menu; a row of the menu picks a kernel
    FilterKernel,
    FilterKernelPick(u8),
    /// preset fields: 0 halo prevention, 1 amount, 2 radius, 3 threshold, 4 grain
    FilterSlider(u8),
    FilterNum(u8),
    /// the undo button inside a changed preset value box: back to the value the panel
    /// opened with
    FilterUndo(u8),
    /// hold to compare: 0 unfiltered, 1 the kernel before, 2 the value before
    FilterAb(u8),
    /// the selected preset's name, being typed
    FilterRename,
    /// the preset list's box, for the wheel
    FilterList,
    /// commit the name being typed and save the preset
    FilterSave,
    MarkerName,
    MarkerSave,
    MarkerDelete,
    /// the markers list: jump to one, or delete it
    MarkerJump(usize),
    MarkerRemove(usize),
    /// subtitle style: number fields (0 size, 1 leading, 2 tracking, 3 hue, 4 saturation,
    /// 5 brightness), dragged sideways or typed in
    SubNum(u8),
    SubHex,
    SubSwatch,
    SubFont,
    SubFontPick(usize),
    SubWeight,
    SubWeightPick(u16),
    /// 0 stroke, 1 shadow opacity, 2 shadow spread, 3 shadow distance, 4 elevation
    SubSlider(u8),
    /// the reset button inside number field SubNum(n)
    SubReset(u8),
    /// settings: "Restore default settings", then its Restore and Cancel
    RestoreAsk,
    RestoreYes,
    RestoreNo,
    /// "Delete this file?": Delete and Cancel
    DeleteYes,
    DeleteNo,
    RenameField,
    RenameYes,
    RenameNo,
    PresetDeleteYes,
    PresetDeleteNo,
    SubOverride,
}

#[derive(Clone, Copy, Debug)]
pub struct PHit {
    pub w: Pw,
    pub r: Rect,
    /// Sliders: min, max, and the track.
    pub slide: Option<(f32, f32, Rect)>,
}

pub struct Ui<'a> {
    pub pm: Option<Pixmap>,
    pub s: f32,
    pub w: f32,
    pub y: f32,
    /// the gap the last control left under itself
    pub tail: f32,
    /// extra space between rows: PANEL_AIR in a panel, 0 in a menu
    air: f32,
    pub hits: Vec<PHit>,
    pub hover: Option<Pw>,
    pub fonts: &'a mut Fonts,
    pub icons: &'a mut Icons,
    /// a column's left and right edge in design px (two-column panels); None: full width
    cols: Option<(f32, f32)>,
    /// list rows whose names were cut, with the full name, for a tooltip
    pub tips: Vec<(Pw, String)>,
    /// number fields whose value differs from its default: they show a reset button on hover
    pub changed: Vec<Pw>,
    /// the preset row asking "delete?"
    pub del_ask: Option<usize>,
    /// controls drawn greyed and without targets (a built-in filter preset's fields)
    pub dim: bool,
}

/// The Filters panel's Save button: greyed with nothing to save, live, or showing its
/// check after a press.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SaveState {
    Off,
    On,
    Done,
}

/// One row of the Filters panel's preset list.
pub enum PresetRow<'a> {
    /// "Built-in" or "Yours"
    Header(&'a str),
    /// index among all presets, name, built-in, selected, the name being typed
    Preset(usize, &'a str, bool, bool, Option<&'a str>),
}

/// The Filters panel: the list column, the gap, the fields column.
pub const FILTER_LIST_W: f32 = 216.0;
pub const FILTER_FIELDS_W: f32 = 344.0;
pub const FILTER_PANEL_W: f32 = PAD + FILTER_LIST_W + 24.0 + FILTER_FIELDS_W + PAD;
/// A field row's label column, and its value box.
const FIELD_LABEL_W: f32 = 112.0;
const FIELD_VALUE_W: f32 = 88.0;

/// Side padding, and the gap between stacked controls (4 px read as crammed).
const PAD: f32 = 16.0;
/// The Bar style panel's width and its rows (label, hint): every row fits uncut.
pub const STYLE_PANEL_W: f32 = 384.0;
/// (Compact and Compact Glass left the choice in 1.2.6: the bar has too many buttons for
/// one row.)
pub const STYLE_ROWS: [(u8, &str, &str); 3] = [(0, "Panel", "dark panel"), (1, "Glass", "fade over the video"), (4, "Liquid Glass", "bends the video")];
/// From a row's highlight edge to its text.
const INSET: f32 = 10.0;
/// Panels (not menus) space their rows this much further apart: the user found the
/// rows of the speed and subtitle panels cramped.
pub const PANEL_AIR: f32 = 8.0;
const GAP: f32 = 8.0;
const ROW: f32 = 32.0;

impl<'a> Ui<'a> {
    pub fn d(&self, v: f32) -> f32 {
        v * self.s
    }
    fn x0(&self) -> f32 {
        self.cols.map(|c| self.d(c.0)).unwrap_or(self.d(PAD))
    }
    fn x1(&self) -> f32 {
        self.cols.map(|c| self.d(c.1)).unwrap_or(self.w - self.d(PAD))
    }
    /// How far the hover on `w` has come in (0..1, animated over 250 ms).
    fn hot(&self, w: Pw) -> f32 {
        FADES.with(|f| f.borrow().iter().find(|(p, _)| *p == w).map(|(_, a)| *a)).unwrap_or(if self.hover == Some(w) { 1.0 } else { 0.0 })
    }
    fn is_hot(&self, w: Pw) -> bool {
        self.hover == Some(w)
    }
    fn text(&mut self, t: &str, px: f32, f: Face, x: f32, base: f32, c: u32) -> f32 {
        let px = self.d(px);
        match self.pm.as_mut() {
            Some(pm) => self.fonts.draw(pm, t, px, f, x, base, c),
            None => self.fonts.width(t, px, f),
        }
    }
    fn tw(&self, t: &str, px: f32, f: Face) -> f32 {
        self.fonts.width(t, self.d(px), f)
    }

    /// Title row with an optional on/off switch at the right.
    pub fn header(&mut self, title: &str, switch: Option<(Pw, bool)>) {
        let h = self.d(ROW);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        self.text(title, 14.0, Face::Medium, x0, y + self.d(21.0), S100);
        if let Some((id, on)) = switch {
            let (sw, sh) = (self.d(36.0), self.d(20.0));
            let r = rect(x1 - sw, y + (h - sh) / 2.0, sw, sh);
            self.hits.push(PHit { w: id, r: rect(x1 - sw - self.d(4.0), y, sw + self.d(4.0), h), slide: None });
            if let Some(pm) = self.pm.as_mut() {
                rrect(pm, r, sh, &paint(if on { ACCENT_FILL } else { S600 }, 1.0));
                let kr = sh / 2.0 - self.s * 2.0;
                let kx = if on { r.right() - sh / 2.0 } else { r.left() + sh / 2.0 };
                rrect(pm, rect(kx - kr, r.top() + sh / 2.0 - kr, kr * 2.0, kr * 2.0), kr, &paint(S100, 1.0));
            }
        }
        self.y += h;
        self.y += self.d(self.air);
        self.tail = 0.0;
    }

    pub fn sep(&mut self) {
        let y = self.y + self.d(4.0 + self.air / 2.0);
        let (x0, x1) = (self.x0(), self.x1());
        if let Some(pm) = self.pm.as_mut() {
            fill(pm, rect(x0, y, x1 - x0, self.s.max(1.0)), &paint(LINE, 1.0));
        }
        self.y += self.d(8.0 + self.air);
        self.tail = 0.0;
    }

    /// Empty space of `v` design px.
    pub fn gap(&mut self, v: f32) {
        self.y += self.d(v);
    }

    /// A muted line of text (status, hints).
    pub fn note(&mut self, t: &str, c: u32) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let t = self.fonts.fit(t, self.d(12.0), Face::Ui, x1 - x0);
        self.text(&t, 12.0, Face::Ui, x0, y + self.d(16.0 + self.air), c);
        self.y += self.d(24.0 + self.air);
        self.tail = 0.0;
    }

    /// A section label with a value at the right edge (Scale: 1920x1080).
    pub fn note_pair(&mut self, t: &str, value: &str, c: u32) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let base = y + self.d(16.0 + self.air);
        let vw = self.tw(value, 12.0, Face::Mono);
        self.text(value, 12.0, Face::Mono, x1 - vw, base, S400);
        let t = self.fonts.fit(t, self.d(12.0), Face::Ui, x1 - x0 - vw - self.d(8.0));
        self.text(&t, 12.0, Face::Ui, x0, base, c);
        self.y += self.d(24.0 + self.air);
        self.tail = 0.0;
    }

    /// A format menu field and its Export button on one row; returns the field, for
    /// the menu that opens under it. Busy: both greyed, no targets.
    pub fn combo_go(&mut self, combo: Pw, value: &str, go: Pw, go_label: &str, busy: bool) -> Rect {
        let h = self.d(CONTROL_H);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let bw = self.d(GO_W);
        let fr = rect(x0, y, x1 - x0 - bw - self.d(8.0), h);
        let br = rect(x1 - bw, y, bw, h);
        if busy {
            self.dim = true;
            self.dim_box(combo, fr, value, "\u{25BE}", None);
            self.dim = false;
            self.flat_button(go_label, br);
        } else {
            self.value_box(combo, fr, value, "\u{25BE}", None, false);
            self.button_at(go, go_label, true, br);
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
        fr
    }

    /// A menu row: label, optional right text, check when selected.
    pub fn item(&mut self, id: Pw, label: &str, right: &str, selected: bool) {
        self.item_at(id, label, right, selected, true);
    }

    /// A list row with a delete X at its right: the row and the X are separate targets.
    pub fn item_x(&mut self, id: Pw, del: Pw, label: &str, right: &str) {
        let h = self.d(ROW);
        let y = self.y;
        let xw = self.d(28.0);
        let xr = rect(self.w - self.d(PAD) - xw, y, xw, h);
        // the X first, so it wins over its row
        self.hits.push(PHit { w: del, r: xr, slide: None });
        let hot_x = self.hot(del);
        let hot_row = self.hot(id).max(hot_x);
        let hl = rect(self.d(PAD), y, self.w - self.d(2.0 * PAD), h);
        if let Some(pm) = self.pm.as_mut() {
            if hot_row > 0.0 {
                rrect(pm, hl, self.s * 6.0, &paint(PANEL2, hot_row));
            }
        }
        let c = mix(mix(S500, S300, hot_row), S100, hot_x);
        if let Some(pm) = self.pm.as_mut() {
            self.icons.draw(pm, X_ICON, c, self.s * 14.0, xr.left() + xr.width() / 2.0, y + h / 2.0);
        }
        // the row, narrowed so its right text clears the X
        let saved_w = self.w;
        self.w -= xw;
        self.item_at(id, label, right, false, false);
        self.w = saved_w;
    }

    /// A right-click menu row. `ticks`: the menu keeps a tick column (a submenu of
    /// choices); without it the label starts at the side padding, level with the
    /// separators and the right-hand text (16 px each side).
    pub fn menu_row(&mut self, id: Pw, label: &str, right: &str, selected: bool, ticks: bool) {
        self.item_at(id, label, right, selected, ticks);
    }

    fn item_at(&mut self, id: Pw, label: &str, right: &str, selected: bool, ticks: bool) {
        let h = self.d(ROW);
        // the highlight spans the content edges, as wide as a separator (the user saw a
        // wider one reach past the line); the text sits INSET inside it
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let r = rect(x0, y, x1 - x0, h);
        self.hits.push(PHit { w: id, r, slide: None });
        let hot = self.hot(id);
        if let Some(pm) = self.pm.as_mut() {
            if hot > 0.0 {
                rrect(pm, r, self.s * 6.0, &paint(PANEL2, hot));
            }
        }
        let c = if selected { ACCENT } else { mix(S300, S100, hot) };
        let base = y + self.d(21.0);
        let rw = if right.is_empty() { 0.0 } else { self.tw(right, 12.0, Face::Mono) + self.d(8.0 + INSET) };
        let lx = if ticks { self.d(PAD + INSET + 20.0) } else { self.d(PAD + INSET) };
        let label = self.fonts.fit(label, self.d(13.0), Face::Ui, self.x1() - self.d(INSET) - lx - rw.max(0.0));
        if selected {
            let (sz, cx) = (self.s * 16.0, self.d(PAD + INSET + 8.0));
            if let Some(pm) = self.pm.as_mut() {
                self.icons.draw(pm, CHECK, ACCENT, sz, cx, y + h / 2.0);
            }
        }
        self.text(&label, 13.0, Face::Ui, lx, base, c);
        if !right.is_empty() {
            let x = self.x1() - rw + self.d(8.0);
            self.text(right, 12.0, Face::Mono, x, base, S400);
        }
        self.y += h;
        self.tail = 0.0;
    }

    /// A menu row that does nothing yet: greyed, no target, no hover.
    pub fn menu_row_off(&mut self, label: &str, right: &str, ticks: bool) {
        let h = self.d(ROW);
        let y = self.y;
        let base = y + self.d(21.0);
        let rw = if right.is_empty() { 0.0 } else { self.tw(right, 12.0, Face::Mono) + self.d(8.0 + INSET) };
        let lx = if ticks { self.d(PAD + INSET + 20.0) } else { self.d(PAD + INSET) };
        let label = self.fonts.fit(label, self.d(13.0), Face::Ui, self.x1() - self.d(INSET) - lx - rw.max(0.0));
        self.text(&label, 13.0, Face::Ui, lx, base, S600);
        if !right.is_empty() {
            let x = self.x1() - rw + self.d(8.0);
            self.text(right, 12.0, Face::Mono, x, base, S600);
        }
        self.y += h;
        self.tail = 0.0;
    }

    /// Equal chips in one row; `sel` is the chosen index.
    pub fn chips(&mut self, ids: &[Pw], labels: &[&str], sel: Option<usize>) {
        self.chips_off(ids, labels, sel, &[]);
    }

    /// Chips where the indices in `off` are greyed and take no click.
    pub fn chips_off(&mut self, ids: &[Pw], labels: &[&str], sel: Option<usize>, off: &[usize]) {
        let h = self.d(CONTROL_H);
        let gap = self.d(4.0);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let n = labels.len() as f32;
        let cw = (x1 - x0 - gap * (n - 1.0)) / n;
        for (i, (id, l)) in ids.iter().zip(labels).enumerate() {
            let x = x0 + i as f32 * (cw + gap);
            let r = rect(x, y, cw, h);
            let dead = off.contains(&i);
            if !dead {
                self.hits.push(PHit { w: *id, r, slide: None });
            }
            let on = sel == Some(i) && !dead;
            let hot = if dead { 0.0 } else { self.hot(*id) };
            if let Some(pm) = self.pm.as_mut() {
                let bg = if on { ACCENT_FILL } else { mix(PANEL2, S600, hot) };
                rrect(pm, r, self.s * 6.0, &paint(bg, 1.0));
            }
            let tw = self.tw(l, 12.0, Face::Ui);
            self.text(l, 12.0, Face::Ui, x + (cw - tw) / 2.0, y + self.d(20.0), if dead { S600 } else if on { S100 } else { S300 });
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// Label and value on one line, the track under them. `bipolar` fills from the middle.
    pub fn slider(&mut self, id: Pw, label: &str, value: f32, min: f32, max: f32, shown: &str, bipolar: bool) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let hot = self.hot(id);
        self.text(label, 12.0, Face::Ui, x0, y + self.d(16.0), mix(S300, S100, hot));
        let vw = self.tw(shown, 12.0, Face::Mono);
        self.text(shown, 12.0, Face::Mono, x1 - vw, y + self.d(16.0), S400);
        let cy = y + self.d(32.0 + self.air);
        let th = self.d(4.0);
        let track = rect(x0, cy - th / 2.0, x1 - x0, th);
        self.hits.push(PHit { w: id, r: rect(x0 - self.d(6.0), y, x1 - x0 + self.d(12.0), self.d(44.0 + self.air)), slide: Some((min, max, track)) });
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, track, th, &paint(S600, 1.0));
            let f = ((value - min) / (max - min)).clamp(0.0, 1.0);
            let vx = x0 + (x1 - x0) * f;
            let (a, b) = if bipolar {
                let mid = x0 + (x1 - x0) * ((0.0 - min) / (max - min));
                (mid.min(vx), mid.max(vx))
            } else {
                (x0, vx)
            };
            rrect(pm, rect(a, track.top(), b - a, th), th, &paint(ACCENT_FILL, 1.0));
            let kr = self.s * 6.0;
            rrect(pm, rect(vx - kr, cy - kr, kr * 2.0, kr * 2.0), kr, &paint(S100, 1.0));
        }
        self.y += self.d(44.0 + self.air);
        self.tail = 0.0;
    }

    pub fn button(&mut self, id: Pw, label: &str, primary: bool) {
        let h = self.d(CONTROL_H);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let r = rect(x0, y, x1 - x0, h);
        self.button_at(id, label, primary, r);
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// Two buttons side by side.
    pub fn buttons2(&mut self, a: (Pw, &str, bool), b: (Pw, &str, bool)) {
        let h = self.d(CONTROL_H);
        let gap = self.d(8.0);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let cw = (x1 - x0 - gap) / 2.0;
        self.button_at(a.0, a.1, a.2, rect(x0, y, cw, h));
        self.button_at(b.0, b.1, b.2, rect(x0 + cw + gap, y, cw, h));
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    fn button_at(&mut self, id: Pw, label: &str, primary: bool, r: Rect) {
        self.hits.push(PHit { w: id, r, slide: None });
        let hot = self.hot(id);
        if let Some(pm) = self.pm.as_mut() {
            let bg = if primary { mix(ACCENT_FILL, 0x0099D9, hot) } else { mix(PANEL2, S600, hot) };
            rrect(pm, r, self.s * 6.0, &paint(bg, 1.0));
        }
        // the 14 px icon and the label, centred together, 6 px apart
        let tw = self.tw(label, 13.0, Face::Medium);
        let icon = button_icon(label);
        let (iw, gap) = if icon.is_some() { (self.d(14.0), self.d(6.0)) } else { (0.0, 0.0) };
        let x = r.left() + (r.width() - tw - iw - gap) / 2.0;
        let after = icon.is_some_and(|i| i.1);
        let lx = if after { x } else { x + iw + gap };
        self.text(label, 13.0, Face::Medium, lx, r.top() + self.d(21.0), S100);
        if let (Some((svg, _)), Some(pm)) = (icon, self.pm.as_mut()) {
            let cx = if after { x + tw + gap + iw / 2.0 } else { x + iw / 2.0 };
            self.icons.draw(pm, svg, S100, iw, cx, r.top() + r.height() / 2.0);
        }
    }

    /// Filters: the preset's name and a Save button on the header row, between the
    /// fields column's left edge and the switch. Built-in presets show both greyed.
    pub fn name_save_row(&mut self, label: &str, name: &str, editing: Option<&str>, locked: bool, save: SaveState) {
        // label, the name field, and Save in the value boxes' column, 12 px apart
        self.dim = locked;
        self.row_label(label);
        let (x0, x1, y) = (self.x0() + self.d(FIELD_LABEL_W), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        let bw = self.d(FIELD_VALUE_W);
        let fr = rect(x0, y, x1 - bw - self.d(12.0) - x0, h);
        let br = rect(x1 - bw, y, bw, h);
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
        self.dim_box(Pw::FilterRename, fr, name, "", editing);
        self.dim = false;
        if save == SaveState::Done {
            // pressed: the check alone, centred, for 2.5 s; no target
            let iw = self.d(16.0);
            if let Some(pm) = self.pm.as_mut() {
                rrect(pm, br, self.s * 6.0, &paint(ACCENT_FILL, 1.0));
                self.icons.draw(pm, CIRCLE_CHECK_ICON, S100, iw, br.left() + bw / 2.0, y + h / 2.0);
            }
        } else if locked || save == SaveState::Off {
            if let Some(pm) = self.pm.as_mut() {
                rrect(pm, br, self.s * 6.0, &paint(PANEL2, 1.0));
            }
            let tw = self.tw("Save", 13.0, Face::Medium);
            let (iw, gap) = (self.d(14.0), self.d(6.0));
            let x = br.left() + (bw - tw - iw - gap) / 2.0;
            if let Some(pm) = self.pm.as_mut() {
                self.icons.draw(pm, FLOPPY_ICON, S500, iw, x + iw / 2.0, y + h / 2.0);
            }
            self.text("Save", 13.0, Face::Medium, x + iw + gap, y + self.d(21.0), S500);
        } else {
            self.button_at(Pw::FilterSave, "Save", true, br);
        }
    }

    /// The text of the field being typed in, inside `room` px from `tx`: the part around
    /// the caret, the selection behind it, and the caret. Where each character starts is
    /// kept for the mouse (`edit_at`).
    fn edit_line(&mut self, text: &str, face: Face, tx: f32, room: f32, top: f32, caret_color: u32) {
        const PX: f32 = 13.0;
        let (anchor, caret, mut first) = EDIT.with(|e| {
            let e = e.borrow();
            (e.anchor, e.caret, e.first)
        });
        let whole = |i: usize| if text.is_char_boundary(i) { i } else { text.len() };
        let (anchor, caret) = (whole(anchor), whole(caret));
        let next = |i: usize| text[i..].chars().next().map_or(i, |c| i + c.len_utf8());
        let prev = |i: usize| text[..i].char_indices().next_back().map_or(0, |(j, _)| j);
        let edge = self.s;
        first = if text.is_char_boundary(first) { first.min(caret) } else { 0 };
        while first < caret && self.tw(&text[first..caret], PX, face) + edge > room {
            first = next(first);
        }
        // no empty space at the end while text is hidden at the start
        while first > 0 && self.tw(&text[prev(first)..], PX, face) + edge <= room {
            first = prev(first);
        }
        let mut xs = vec![(first, tx)];
        let mut end = first;
        while end < text.len() {
            let w = self.tw(&text[first..next(end)], PX, face);
            if w + edge > room {
                break;
            }
            end = next(end);
            xs.push((end, tx + w));
        }
        let at = |i: usize| xs.iter().find(|p| p.0 == i.clamp(first, end)).map_or(tx, |p| p.1);
        let (a, b) = (at(anchor.min(caret)), at(anchor.max(caret)));
        if b > a {
            let r = rect(a.round() - self.s, top + self.d(7.0), b.round() - a.round() + 2.0 * self.s, self.d(18.0));
            let rad = self.s * 2.0;
            if let Some(pm) = self.pm.as_mut() {
                rrect(pm, r, rad, &paint(ACCENT_FILL, 1.0));
            }
        }
        self.text(&text[first..end], PX, face, tx, top + self.d(21.0), S100);
        if anchor == caret {
            let x = at(caret).round() + if caret == text.len() && !text.is_empty() { self.s } else { 0.0 };
            let r = rect(x, top + self.d(8.0), self.s.max(1.0), self.d(16.0));
            if let Some(pm) = self.pm.as_mut() {
                fill(pm, r, &paint(caret_color, 1.0));
            }
        }
        EDIT.with(|e| {
            let mut e = e.borrow_mut();
            (e.first, e.before, e.after, e.right) = (first, prev(first), next(end), tx + room);
            e.xs = xs;
        });
    }

    /// A one-line text field: the one being typed in while `focused`.
    pub fn field(&mut self, id: Pw, text: &str, placeholder: &str, focused: bool) {
        let h = self.d(CONTROL_H);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let r = rect(x0, y, x1 - x0, h);
        self.hits.push(PHit { w: id, r, slide: None });
        if let Some(pm) = self.pm.as_mut() {
            rstroke(pm, r, self.s * 6.0, self.s.max(1.0), if focused { ACCENT } else { S600 }, 0x0F131C);
        }
        let tx = x0 + self.d(8.0);
        let base = y + self.d(21.0);
        if text.is_empty() {
            self.text(placeholder, 13.0, Face::Ui, tx, base, S500);
        }
        if focused {
            self.edit_line(text, Face::Ui, tx, x1 - x0 - self.d(16.0), y, ACCENT);
        } else {
            let t = self.fonts.fit(text, self.d(13.0), Face::Ui, x1 - x0 - self.d(16.0));
            self.text(&t, 13.0, Face::Ui, tx, base, S100);
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    // ------------------------------------------------- the Filters panel

    /// Lines of small muted text, wrapped to the column.
    pub fn note_wrap(&mut self, t: &str, c: u32) {
        let (x0, x1) = (self.x0(), self.x1());
        let px = self.d(12.0);
        let mut line = String::new();
        let mut lines = Vec::new();
        for w in t.split(' ') {
            let try_ = if line.is_empty() { w.to_string() } else { format!("{line} {w}") };
            if !line.is_empty() && self.fonts.width(&try_, px, Face::Ui) > x1 - x0 {
                lines.push(std::mem::replace(&mut line, w.to_string()));
            } else {
                line = try_;
            }
        }
        lines.push(line);
        // a word wider than the column (a file name) breaks between letters
        let lines: Vec<String> = lines
            .into_iter()
            .flat_map(|l| {
                let mut out = vec![String::new()];
                for ch in l.chars() {
                    let cur = out.last_mut().unwrap();
                    cur.push(ch);
                    if cur.chars().count() > 1 && self.fonts.width(cur, px, Face::Ui) > x1 - x0 {
                        cur.pop();
                        out.push(ch.to_string());
                    }
                }
                out
            })
            .collect();
        for l in lines {
            let y = self.y;
            self.text(&l, 12.0, Face::Ui, x0, y + self.d(12.0), c);
            self.y += self.d(16.0);
        }
        self.tail = 0.0;
    }

    /// Hold to compare (ArkImage 1.3.8): a caption, then three buttons across the
    /// column, 12 px apart. `caption` names what a held button shows; `lit` draws it
    /// brighter. An off button keeps its target, so its tooltip says why it is off.
    pub fn ab_row(&mut self, caption: &str, lit: bool, on: [bool; 3], held: Option<u8>, tips: &[String; 3]) {
        let (x0, x1) = (self.x0(), self.x1());
        let cap = self.fonts.fit(caption, self.d(12.0), Face::Ui, x1 - x0);
        let y = self.y;
        self.text(&cap, 12.0, Face::Ui, x0, y + self.d(12.0), if lit { S300 } else { S500 });
        self.y += self.d(16.0 + 8.0);
        let (h, gap) = (self.d(CONTROL_H), self.d(12.0));
        let bw = (x1 - x0 - 2.0 * gap) / 3.0;
        let y = self.y;
        for (i, label) in AB_LABELS.iter().enumerate() {
            let id = Pw::FilterAb(i as u8);
            let r = rect(x0 + (bw + gap) * i as f32, y, bw, h);
            self.tips.push((id, tips[i].clone()));
            if on[i] {
                self.button_at(id, label, held == Some(i as u8), r);
            } else {
                self.hits.push(PHit { w: id, r, slide: None });
                self.flat_button(label, r);
            }
        }
        self.y += h + self.d(12.0);
        self.tail = 0.0;
    }

    /// A button that does nothing now: greyed, as Save on a built-in preset.
    fn flat_button(&mut self, label: &str, r: Rect) {
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, r, self.s * 6.0, &paint(PANEL2, 1.0));
        }
        let tw = self.tw(label, 13.0, Face::Medium);
        let icon = button_icon(label);
        let (iw, gap) = if icon.is_some() { (self.d(14.0), self.d(6.0)) } else { (0.0, 0.0) };
        let x = r.left() + (r.width() - tw - iw - gap) / 2.0;
        if let (Some((svg, _)), Some(pm)) = (icon, self.pm.as_mut()) {
            self.icons.draw(pm, svg, S500, iw, x + iw / 2.0, r.top() + r.height() / 2.0);
        }
        self.text(label, 13.0, Face::Medium, x + iw + gap, r.top() + self.d(21.0), S500);
    }

    /// A label at the left of a field row, level with a 32 px control.
    fn row_label(&mut self, t: &str) {
        let (x0, y) = (self.x0(), self.y);
        let c = if self.dim { S500 } else { S300 };
        let t = self.fonts.fit(t, self.d(13.0), Face::Ui, self.d(FIELD_LABEL_W - 8.0));
        self.text(&t, 13.0, Face::Ui, x0, y + self.d(21.0), c);
    }

    /// Label, then a menu field filling the row. Returns the field.
    pub fn field_combo(&mut self, label: &str, id: Pw, value: &str) -> Rect {
        self.row_label(label);
        let (x0, x1, y) = (self.x0() + self.d(FIELD_LABEL_W), self.x1(), self.y);
        let r = rect(x0, y, x1 - x0, self.d(CONTROL_H));
        self.dim_box(id, r, value, "\u{25BE}", None);
        self.y += self.d(CONTROL_H + GAP);
        self.tail = self.d(GAP);
        r
    }

    /// Label, slider, value box. The handle stays inside its track at both ends
    /// (ArkImage's slider); the track ends 12 px from the box.
    pub fn field_slider(&mut self, label: &str, id: Pw, value: f32, min: f32, max: f32, field: (Pw, &str, &str, Option<&str>)) {
        self.row_label(label);
        let (x0, x1, y) = (self.x0() + self.d(FIELD_LABEL_W), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        let vw = self.d(FIELD_VALUE_W);
        let tx1 = x1 - vw - self.d(12.0);
        let cy = y + h / 2.0;
        let th = self.d(4.0);
        let kr = self.s * 8.0;
        let track = rect(x0, cy - th / 2.0, tx1 - x0, th);
        // the handle's centre runs from x0 + kr to tx1 - kr: the drag maps over that run
        let run = rect(x0 + kr, track.top(), (tx1 - x0 - 2.0 * kr).max(1.0), th);
        if !self.dim {
            self.hits.push(PHit { w: id, r: rect(x0, y, tx1 - x0, h), slide: Some((min, max, run)) });
        }
        let f = ((value - min) / (max - min)).clamp(0.0, 1.0);
        let vx = run.left() + run.width() * f;
        let hot = if self.dim { 0.0 } else { self.hot(id) };
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, track, th, &paint(S600, 1.0));
            if self.dim {
                rrect(pm, rect(x0, track.top(), vx - x0, th), th, &paint(S500, 1.0));
                rrect(pm, rect(vx - kr, cy - kr, kr * 2.0, kr * 2.0), kr, &paint(S500, 1.0));
            } else {
                rrect(pm, rect(x0, track.top(), vx - x0, th), th, &paint(mix(ACCENT_FILL, 0x0099D9, hot), 1.0));
                rrect(pm, rect(vx - kr, cy - kr, kr * 2.0, kr * 2.0), kr, &paint(mix(0xE6E9ED, 0xFFFFFF, hot), 1.0));
            }
        }
        self.dim_box(field.0, rect(x1 - vw, y, vw, h), field.1, field.2, field.3);
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// A value box, or its greyed form with no target.
    fn dim_box(&mut self, id: Pw, r: Rect, value: &str, unit: &str, editing: Option<&str>) {
        if !self.dim {
            self.value_box(id, r, value, unit, editing, false);
            return;
        }
        if let Some(pm) = self.pm.as_mut() {
            rstroke(pm, r, self.s * 6.0, self.s.max(1.0), PANEL2, PANEL);
        }
        let base = r.top() + self.d(21.0);
        let uw = if unit.is_empty() || unit == "\u{25BE}" { 0.0 } else { self.tw(unit, 12.0, Face::Ui) };
        if uw > 0.0 {
            self.text(unit, 12.0, Face::Ui, r.right() - self.d(INSET) - uw, base, S600);
        }
        let room = r.width() - 2.0 * self.d(INSET) - uw - if uw > 0.0 { self.d(6.0) } else { 0.0 };
        let t = self.fonts.fit(value, self.d(13.0), Face::Ui, room);
        self.text(&t, 13.0, Face::Ui, r.left() + self.d(INSET), base, S500);
    }

    /// The preset list from the current y down to `bottom` (panel px). `scroll` counts
    /// rows; returns the largest useful scroll. Hovering a preset shows Clone, and Delete
    /// for the user's own; a built-in at rest shows a lock.
    pub fn preset_list(&mut self, rows: &[PresetRow], scroll: usize, bottom: f32) -> usize {
        let (x0, x1, y0) = (self.x0(), self.x1(), self.y);
        let row = self.d(ROW);
        // no box: rows span the column, as in the subtitle list (the user, 2026-12-01)
        let pad = 0.0;
        let lh = (bottom - y0).max(row);
        let fit = ((lh / row).floor() as usize).max(1);
        let max_scroll = rows.len().saturating_sub(fit);
        let first = scroll.min(max_scroll);
        let scrolls = rows.len() > fit;
        let boxr = rect(x0, y0, x1 - x0, lh);
        let rx0 = x0;
        // rows stop 8 px short of the 4 px scrollbar, as in the subtitle list
        let rx1 = x1 - if scrolls { self.d(12.0) } else { 0.0 };
        let icon = self.d(16.0);
        let mut targets = Vec::new();
        for (k, r) in rows.iter().skip(first).take(fit).enumerate() {
            let ry = y0 + pad + row * k as f32;
            let mid = ry + row / 2.0;
            match *r {
                PresetRow::Header(h) => {
                    self.text(h, 12.0, Face::Medium, rx0 + self.d(INSET), ry + self.d(21.0), S500);
                }
                PresetRow::Preset(i, name, builtin, sel, typing) => {
                    let (id, clone, del) = (Pw::FilterRow(i), Pw::FilterClone(i), Pw::FilterDelete(i));
                    let hot = self.hot(id).max(self.hot(clone)).max(self.hot(del));
                    let rr = rect(rx0, ry, rx1 - rx0, row);
                    if let Some(pm) = self.pm.as_mut() {
                        if typing.is_some() {
                            rstroke(pm, rr, self.s * 6.0, self.s.max(1.0), ACCENT, PANEL2);
                        } else if sel {
                            selected_strip(pm, rr, self.s);
                        } else if hot > 0.0 {
                            rrect(pm, rr, self.s * 6.0, &paint(PANEL2, hot));
                        }
                    }
                    let ask = self.del_ask == Some(i);
                    let show = typing.is_none() && (ask || sel || hot > 0.0 || self.is_hot(id));
                    let mut ix = rx1 - self.d(INSET) - icon / 2.0 - if sel { self.d(4.0) } else { 0.0 };
                    let mut room = rx1 - rx0 - 2.0 * self.d(INSET);
                    if show {
                        // asking: the trash is a cross (cancel), the copy a red check (delete)
                        let (del, clone) = if ask { (Pw::PresetDeleteNo, Pw::PresetDeleteYes) } else { (del, clone) };
                        if !builtin {
                            let c = mix(S400, S100, self.hot(del));
                            if let Some(pm) = self.pm.as_mut() {
                                self.icons.draw(pm, if ask { X_ICON } else { TRASH_ICON }, c, icon, ix, mid);
                            }
                            targets.push(PHit { w: del, r: rect(ix - icon / 2.0 - self.d(4.0), ry, icon + self.d(8.0), row), slide: None });
                            ix -= icon + self.d(8.0);
                            room -= icon + self.d(8.0);
                        }
                        let c = if ask { mix(RED, 0xFCA5A5, self.hot(clone)) } else { mix(S400, S100, self.hot(clone)) };
                        if let Some(pm) = self.pm.as_mut() {
                            self.icons.draw(pm, if ask { CHECK } else { COPY_ICON }, c, icon, ix, mid);
                        }
                        targets.push(PHit { w: clone, r: rect(ix - icon / 2.0 - self.d(4.0), ry, icon + self.d(8.0), row), slide: None });
                        room -= icon + self.d(8.0);
                    } else if builtin && typing.is_none() {
                        if let Some(pm) = self.pm.as_mut() {
                            self.icons.draw(pm, LOCK_ICON, S500, icon, ix, mid);
                        }
                        room -= icon + self.d(8.0);
                    }
                    let tx = rx0 + self.d(INSET);
                    let base = ry + self.d(21.0);
                    match typing {
                        Some(t) => {
                            self.edit_line(t, Face::Ui, tx, rx1 - rx0 - 2.0 * self.d(INSET), ry, S100);
                            targets.push(PHit { w: Pw::FilterRename, r: rr, slide: None });
                        }
                        None => {
                            let shown = self.fonts.fit(name, self.d(13.0), Face::Ui, room);
                            if shown != name {
                                self.tips.push((id, name.to_string()));
                            }
                            self.text(&shown, 13.0, Face::Ui, tx, base, if sel { S100 } else { mix(S300, S100, hot) });
                            targets.push(PHit { w: id, r: rr, slide: None });
                        }
                    }
                }
            }
        }
        // the icons come before their rows, so they win the click; the box last
        self.hits.extend(targets);
        self.hits.push(PHit { w: Pw::FilterList, r: boxr, slide: None });
        if scrolls {
            let track = lh - 2.0 * pad;
            let bh = (track * fit as f32 / rows.len() as f32).max(self.d(16.0));
            let by = y0 + pad + (track - bh) * first as f32 / max_scroll.max(1) as f32;
            let (r, rad) = (rect(x1 - pad - self.d(4.0), by, self.d(4.0), bh), self.s * 2.0);
            if let Some(pm) = self.pm.as_mut() {
                rrect(pm, r, rad, &paint(S600, 1.0));
            }
        }
        self.y = y0 + lh;
        self.tail = 0.0;
        max_scroll
    }

    // ------------------------------------------------- two-column panels (subtitles)

    /// Lay the next controls out between `l` and `r` design px from the panel's left.
    pub fn column(&mut self, l: f32, r: f32) {
        self.cols = Some((l, r));
    }

    /// A small label over the control under it (12 px, 8 px above the control).
    pub fn label(&mut self, t: &str) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let t = self.fonts.fit(t, self.d(12.0), Face::Ui, x1 - x0);
        self.text(&t, 12.0, Face::Ui, x0, y + self.d(12.0), S400);
        self.y += self.d(16.0 + GAP);
        self.tail = 0.0;
    }

    /// Two labels side by side, over a pair of controls.
    pub fn labels2(&mut self, a: &str, b: &str) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let cw = (x1 - x0 - self.d(GAP)) / 2.0;
        self.text(a, 12.0, Face::Ui, x0, y + self.d(12.0), S400);
        self.text(b, 12.0, Face::Ui, x0 + cw + self.d(GAP), y + self.d(12.0), S400);
        self.y += self.d(16.0 + GAP);
        self.tail = 0.0;
    }

    /// Equal fields in one row. Each: id, value, unit at the right, the text being typed
    /// when it is the one in edit, and whether dragging sideways changes it.
    pub fn fields_row(&mut self, fields: &[(Pw, &str, &str, Option<&str>, bool)]) -> Vec<Rect> {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        let gap = self.d(GAP);
        let n = fields.len() as f32;
        let cw = (x1 - x0 - gap * (n - 1.0)) / n;
        let mut out = Vec::new();
        for (i, (id, value, unit, editing, drag)) in fields.iter().enumerate() {
            let r = rect(x0 + i as f32 * (cw + gap), y, cw, h);
            self.value_box(*id, r, value, unit, *editing, *drag);
            out.push(r);
        }
        self.y += h + gap;
        self.tail = gap;
        out
    }

    /// A filled field: value at the left, unit (or a chevron for a menu) at the right.
    fn value_box(&mut self, id: Pw, r: Rect, value: &str, unit: &str, editing: Option<&str>, drag: bool) {
        // a changed value shows a reset button at the field's right on hover; it comes
        // before the field, so it wins the click
        let reset = match id {
            Pw::SubNum(n) if editing.is_none() && self.changed.contains(&id) && (self.is_hot(id) || self.is_hot(Pw::SubReset(n))) => Some(Pw::SubReset(n)),
            Pw::FilterNum(n) if editing.is_none() && self.changed.contains(&id) && (self.is_hot(id) || self.is_hot(Pw::FilterUndo(n))) => Some(Pw::FilterUndo(n)),
            _ => None,
        };
        let rb = rect(r.right() - self.d(28.0), r.top() + self.d(4.0), self.d(24.0), r.height() - self.d(8.0));
        if let Some(rid) = reset {
            self.hits.push(PHit { w: rid, r: rb, slide: None });
        }
        self.hits.push(PHit { w: id, r, slide: None });
        let unit = if reset.is_some() { "" } else { unit };
        let hot = if drag && editing.is_none() { self.hot(id) } else { 0.0 };
        if let Some(pm) = self.pm.as_mut() {
            if editing.is_some() {
                rstroke(pm, r, self.s * 6.0, self.s.max(1.0), ACCENT, PANEL2);
            } else {
                rrect(pm, r, self.s * 6.0, &paint(mix(PANEL2, S600, hot), 1.0));
            }
        }
        let base = r.top() + self.d(21.0);
        let tx = r.left() + self.d(INSET);
        let uw = if unit == "\u{25BE}" {
            let cx = r.right() - self.d(INSET + 6.0);
            if let Some(pm) = self.pm.as_mut() {
                self.icons.draw(pm, CHEVRON, S500, self.s * 12.0, cx, r.top() + r.height() / 2.0);
            }
            self.d(12.0 + 6.0)
        } else if unit.is_empty() {
            0.0
        } else {
            let w = self.tw(unit, 12.0, Face::Ui);
            self.text(unit, 12.0, Face::Ui, r.right() - self.d(INSET) - w, base, S500);
            w + self.d(6.0)
        };
        let room = r.width() - 2.0 * self.d(INSET) - uw;
        let face = if value.starts_with('#') { Face::Mono } else { Face::Ui };
        match editing {
            Some(t) => self.edit_line(t, face, tx, room, r.top(), S100),
            None => {
                let t = self.fonts.fit(value, self.d(13.0), face, room);
                self.text(&t, 13.0, face, tx, base, S100);
            }
        }
        if let Some(rid) = reset {
            let on = self.hot(rid);
            if let Some(pm) = self.pm.as_mut() {
                if on > 0.0 {
                    rrect(pm, rb, self.s * 4.0, &paint(PANEL2, on));
                }
                self.icons.draw(pm, RESET_ICON, mix(S300, S100, on), self.s * 14.0, rb.left() + rb.width() / 2.0, rb.top() + rb.height() / 2.0);
            }
        }
    }

    /// One full-width field (font name, weight menu).
    pub fn field_full(&mut self, id: Pw, value: &str, unit: &str, editing: Option<&str>) -> Rect {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let r = rect(x0, y, x1 - x0, self.d(CONTROL_H));
        self.value_box(id, r, value, unit, editing, false);
        self.y += self.d(CONTROL_H + GAP);
        self.tail = self.d(GAP);
        r
    }

    /// A search field with a square search button at its right. `hint` shows while the
    /// field is empty.
    pub fn search_row(&mut self, field: Pw, go: Pw, value: &str, hint: &str, editing: Option<&str>) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        let r = rect(x0, y, x1 - x0 - h - self.d(GAP), h);
        self.value_box(field, r, value, "", editing, false);
        if editing.unwrap_or(value).is_empty() {
            let x = r.left() + self.d(INSET) + if editing.is_some() { self.d(4.0) } else { 0.0 };
            self.text(hint, 13.0, Face::Ui, x, y + self.d(21.0), S500);
        }
        let b = rect(x1 - h, y, h, h);
        self.hits.push(PHit { w: go, r: b, slide: None });
        let hot = self.hot(go);
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, b, self.s * 6.0, &paint(mix(PANEL2, S600, hot), 1.0));
            self.icons.draw(pm, SEARCH_ICON, S100, self.s * 14.0, b.left() + h / 2.0, y + h / 2.0);
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// The colour swatch and its hex field.
    pub fn colour_row(&mut self, swatch: Pw, color: u32, hex: Pw, hex_text: &str, editing: Option<&str>) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        let sw = rect(x0, y, h, h);
        self.hits.push(PHit { w: swatch, r: sw, slide: None });
        if let Some(pm) = self.pm.as_mut() {
            rstroke(pm, sw, self.s * 6.0, self.s.max(1.0), S600, color);
        }
        let r = rect(x0 + h + self.d(GAP), y, x1 - x0 - h - self.d(GAP), h);
        self.value_box(hex, r, hex_text, "", editing, false);
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// A label with an on/off switch at its right; the whole row is the target.
    pub fn toggle_row(&mut self, id: Pw, label: &str, on: bool) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        // dim: greyed, no target
        if !self.dim {
            self.hits.push(PHit { w: id, r: rect(x0, y, x1 - x0, h), slide: None });
        }
        let hot = if self.dim { 0.0 } else { self.hot(id) };
        self.text(label, 13.0, Face::Ui, x0, y + self.d(21.0), if self.dim { S500 } else { mix(S300, S100, hot) });
        let (sw, sh) = (self.d(36.0), self.d(20.0));
        let r = rect(x1 - sw, y + (h - sh) / 2.0, sw, sh);
        let kr = sh / 2.0 - self.s * 2.0;
        let kx = if on { r.right() - sh / 2.0 } else { r.left() + sh / 2.0 };
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, r, sh, &paint(if on { ACCENT_FILL } else if self.dim { PANEL2 } else { S600 }, 1.0));
            rrect(pm, rect(kx - kr, r.top() + sh / 2.0 - kr, kr * 2.0, kr * 2.0), kr, &paint(if self.dim { S500 } else { S100 }, 1.0));
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// A track with a value field at its right (no label of its own: `label` goes above).
    /// The field: id, value, unit, and the text being typed when it is in edit.
    pub fn slider_row(&mut self, id: Pw, value: f32, min: f32, max: f32, field: (Pw, &str, &str, Option<&str>)) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let h = self.d(CONTROL_H);
        let vw = self.d(80.0);
        let tx1 = x1 - vw - self.d(16.0);
        let cy = y + h / 2.0;
        let th = self.d(4.0);
        let track = rect(x0, cy - th / 2.0, tx1 - x0, th);
        self.hits.push(PHit { w: id, r: rect(x0 - self.d(6.0), y, tx1 - x0 + self.d(12.0), h), slide: Some((min, max, track)) });
        let f = ((value - min) / (max - min)).clamp(0.0, 1.0);
        let vx = x0 + (tx1 - x0) * f;
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, track, th, &paint(S600, 1.0));
            rrect(pm, rect(x0, track.top(), vx - x0, th), th, &paint(ACCENT_FILL, 1.0));
            let kr = self.s * 8.0;
            rrect(pm, rect(vx - kr, cy - kr, kr * 2.0, kr * 2.0), kr, &paint(S100, 1.0));
        }
        self.value_box(field.0, rect(x1 - vw, y, vw, h), field.1, field.2, field.3, true);
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// A scrolling list from the current y down to `bottom` (panel px). Rows: id, name,
    /// tag, selected. `scroll` is in design px; returns the largest useful scroll.
    /// A row whose name is cut keeps its full name in `tips` for a tooltip.
    pub fn list(&mut self, rows: &[(Pw, String, String, bool)], scroll: f32, bottom: f32) -> f32 {
        let (x0, x1, y0) = (self.x0(), self.x1(), self.y);
        let lh = (bottom - y0).max(self.d(ROW));
        let row = self.d(ROW);
        let content = row * rows.len() as f32;
        let max_scroll = ((content - lh) / self.s).max(0.0);
        let off = scroll.clamp(0.0, max_scroll) * self.s;
        let bar_w = self.d(4.0);
        let scrolls = content > lh + 0.5;
        // rows stop 8 px short of the scrollbar's strip
        let rx1 = if scrolls { x1 - bar_w - self.d(GAP) } else { x1 };
        let mut layer = self.pm.as_ref().and_then(|_| Pixmap::new((x1 - x0).ceil().max(1.0) as u32, lh.ceil().max(1.0) as u32));
        for (i, (id, name, tag, sel)) in rows.iter().enumerate() {
            let top = i as f32 * row - off;
            if top + row <= 0.0 || top >= lh {
                continue;
            }
            // the visible part of the row is its target
            let vis = rect(x0, y0 + top.max(0.0), rx1 - x0, (top + row).min(lh) - top.max(0.0));
            self.hits.push(PHit { w: *id, r: vis, slide: None });
            let hot = self.hot(*id);
            let tag_w = if tag.is_empty() { 0.0 } else { self.tw(tag, 12.0, Face::Ui) + self.d(6.0) };
            let room = rx1 - x0 - 2.0 * self.d(INSET) - tag_w;
            let shown = self.fonts.fit(name, self.d(13.0), Face::Ui, room);
            if shown != *name {
                self.tips.push((*id, name.clone()));
            }
            if let Some(l) = layer.as_mut() {
                let r = rect(0.0, top, rx1 - x0, row);
                if *sel {
                    selected_strip(l, r, self.s);
                } else if hot > 0.0 {
                    rrect(l, r, self.s * 6.0, &paint(PANEL2, hot));
                }
                let base = top + self.d(21.0);
                let nx = self.d(INSET);
                let w = self.fonts.draw(l, &shown, self.d(13.0), Face::Ui, nx, base, if *sel { S100 } else { mix(S300, S100, hot) });
                if !tag.is_empty() {
                    self.fonts.draw(l, tag, self.d(12.0), Face::Ui, nx + w + self.d(6.0), base, S500);
                }
            }
        }
        let min_th = self.d(24.0);
        if let (Some(pm), Some(l)) = (self.pm.as_mut(), layer.as_ref()) {
            pm.draw_pixmap(x0.round() as i32, y0.round() as i32, l.as_ref(), &Default::default(), resvg::tiny_skia::Transform::identity(), None);
            if scrolls {
                let th = (lh * lh / content).max(min_th);
                let ty = y0 + (lh - th) * (off / (content - lh));
                rrect(pm, rect(x1 - bar_w, ty, bar_w, th), bar_w / 2.0, &paint(S600, 1.0));
            }
        }
        self.y = y0 + lh;
        self.tail = 0.0;
        max_scroll
    }

    /// A menu of `total` rows showing `rows` from `first`, with a scrollbar.
    pub fn dropdown_scrolled(&mut self, under: Rect, rows: &[(Pw, String, bool)], total: usize, first: usize) {
        self.dropdown(under, rows);
        if total <= rows.len() || rows.is_empty() {
            return;
        }
        let (rh, pad) = (self.d(28.0), self.d(4.0));
        let top = self.menu_box(under, rows.len()).top() + pad;
        let h = rh * rows.len() as f32;
        let th = (h * rows.len() as f32 / total as f32).max(self.d(16.0));
        let ty = top + (h - th) * first as f32 / (total - rows.len()) as f32;
        let bar = rect(under.right() - pad - self.d(4.0), ty, self.d(4.0), th);
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, bar, self.s * 2.0, &paint(S500, 1.0));
        }
    }

    /// Where a menu of `n` rows goes: under `under`, or above it when the panel ends
    /// first (a format field on the panel's last row).
    fn menu_box(&self, under: Rect, n: usize) -> Rect {
        let h = self.d(28.0) * n as f32 + 2.0 * self.d(4.0);
        let below = under.bottom() + self.d(4.0);
        let end = self.pm.as_ref().map_or(f32::MAX, |pm| pm.height() as f32);
        let y = if below + h > end && under.top() - self.d(4.0) - h >= 0.0 { under.top() - self.d(4.0) - h } else { below };
        rect(under.left(), y, under.width(), h)
    }

    /// A menu box under `under` (above it at the panel's end), drawn over what is there;
    /// its rows win the clicks.
    pub fn dropdown(&mut self, under: Rect, rows: &[(Pw, String, bool)]) {
        if rows.is_empty() {
            return;
        }
        let rh = self.d(28.0);
        let pad = self.d(4.0);
        let r = self.menu_box(under, rows.len());
        let mut hits = vec![PHit { w: Pw::Menu(u16::MAX), r, slide: None }];
        let drop = rect(r.left(), r.top() + self.d(4.0), r.width(), r.height());
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, drop, self.s * 8.0, &paint(0x000000, 0.35));
            rstroke(pm, r, self.s * 8.0, self.s.max(1.0), LINE, PANEL2);
        }
        for (i, (id, label, on)) in rows.iter().enumerate() {
            let rr = rect(r.left() + pad, r.top() + pad + i as f32 * rh, r.width() - 2.0 * pad, rh);
            hits.insert(0, PHit { w: *id, r: rr, slide: None });
            let hot = self.hot(*id);
            if let Some(pm) = self.pm.as_mut() {
                if hot > 0.0 {
                    rrect(pm, rr, self.s * 6.0, &paint(S600, hot));
                }
            }
            let t = self.fonts.fit(label, self.d(13.0), Face::Ui, rr.width() - 2.0 * self.d(INSET));
            self.text(&t, 13.0, Face::Ui, rr.left() + self.d(INSET), rr.top() + self.d(19.0), if *on { ACCENT } else { mix(S300, S100, hot) });
        }
        // the menu's rows and its box come before every other target
        hits.extend(self.hits.drain(..));
        self.hits = hits;
    }
}

/// The selected list row: a 4 px bright strip at its right edge in the accent, with a
/// tail fading out to the left, blended as screen.
fn selected_strip(pm: &mut Pixmap, r: Rect, s: f32) {
    use resvg::tiny_skia::{BlendMode, GradientStop, LinearGradient, Paint, Point, SpreadMode, Transform};
    let strip = (4.0 * s).round().max(1.0);
    let tail = LinearGradient::new(
        Point::from_xy(r.right() - strip, 0.0),
        Point::from_xy(r.left() + r.width() * 0.3, 0.0),
        vec![GradientStop::new(0.0, rgb(ACCENT, 0.45)), GradientStop::new(1.0, rgb(ACCENT, 0.0))],
        SpreadMode::Pad,
        Transform::identity(),
    );
    let mut p = Paint::default();
    p.blend_mode = BlendMode::Screen;
    p.anti_alias = true;
    if let Some(g) = tail {
        p.shader = g;
        rrect(pm, r, s * 6.0, &p);
    }
    // the strip: the rounded row in the accent, cut to its right 4 px, so it keeps the
    // row's rounded corners
    let (Some(mut row), Some(mut mask)) = (Pixmap::new(pm.width(), pm.height()), resvg::tiny_skia::Mask::new(pm.width(), pm.height())) else { return };
    rrect(&mut row, r, s * 6.0, &paint(ACCENT, 1.0));
    let path = resvg::tiny_skia::PathBuilder::from_rect(rect(r.right() - strip, r.top(), strip, r.height()));
    mask.fill_path(&path, resvg::tiny_skia::FillRule::Winding, true, Transform::identity());
    row.apply_mask(&mask);
    let pp = resvg::tiny_skia::PixmapPaint { blend_mode: BlendMode::Screen, ..Default::default() };
    pm.draw_pixmap(0, 0, row.as_ref(), &pp, Transform::identity(), None);
}

// Tabler button icons (plus, device-floppy, folder-open, folder, chevron-left/right,
// external-link, search, file-export, eraser, refresh, clock)
const CIRCLE_CHECK_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0"/><path d="M9 12l2 2l4 -4"/></g>"#; // Tabler "circle-check"
const PLUS_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5l0 14"/><path d="M5 12l14 0"/></g>"#;
const FLOPPY_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 4h10l4 4v10a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2"/><path d="M10 14a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M14 4l0 4l-6 0l0 -4"/></g>"#;
const FOLDER_OPEN_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 19l2.757 -7.351a1 1 0 0 1 .936 -.649h12.307a1 1 0 0 1 .986 1.164l-.996 5.211a2 2 0 0 1 -1.964 1.625h-14.026a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2h4l3 3h7a2 2 0 0 1 2 2v2"/></g>"#;
const FOLDER_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 4h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2"/></g>"#;
const CHEV_L_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 6l-6 6l6 6"/></g>"#;
const CHEV_R_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l6 6l-6 6"/></g>"#;
const EXTERNAL_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 6h-6a2 2 0 0 0 -2 2v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-6"/><path d="M11 13l9 -9"/><path d="M15 4h5v5"/></g>"#;
const SEARCH_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10a7 7 0 1 0 14 0a7 7 0 1 0 -14 0"/><path d="M21 21l-6 -6"/></g>"#;
const DOWNLOAD_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2 -2v-2"/><path d="M7 11l5 5l5 -5"/><path d="M12 4l0 12"/></g>"#;
const ERASER_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M19 20h-10.5l-4.21 -4.3a1 1 0 0 1 0 -1.41l10 -10a1 1 0 0 1 1.41 0l5 5a1 1 0 0 1 0 1.41l-9.2 9.3"/><path d="M18 13.3l-6.3 -6.3"/></g>"#;
const REFRESH_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 11a8.1 8.1 0 0 0 -15.5 -2m-.5 -4v4h4"/><path d="M4 13a8.1 8.1 0 0 0 15.5 2m.5 4v-4h-4"/></g>"#;
const CLOCK_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 18 0a9 9 0 0 0 -18 0"/><path d="M12 7v5l3 3"/></g>"#;

/// Every button carries an icon (the user, 2026-12-01): by its label, and whether it
/// sits after the label (a step forward).
fn button_icon(label: &str) -> Option<(&'static str, bool)> {
    Some(match label {
        "New Preset" => (PLUS_ICON, false),
        "Save" => (FLOPPY_ICON, false),
        "Cancel" => (X_ICON, false),
        "Not Now" => (CLOCK_ICON, false),
        "Delete" => (TRASH_ICON, false),
        "Restore" => (REFRESH_ICON, false),
        "Reset" => (RESET_ICON, false),
        "Get A Free Key At OpenSubtitles.com" => (EXTERNAL_ICON, false),
        "Find Online" => (SEARCH_ICON, false),
        "Earlier 50 ms" => (CHEV_L_ICON, false),
        "Later 50 ms" => (CHEV_R_ICON, true),
        "Export Clip" | "Export" | "Exporting\u{2026}" => (DOWNLOAD_ICON, false),
        "Show In Folder" => (FOLDER_ICON, false),
        "Rename" => (PENCIL_ICON, false),
        "Clear LUT" => (ERASER_ICON, false),
        "Unfiltered" => (EYE_OFF_ICON, false),
        "Last Kernel" => (HISTORY_ICON, false),
        "Last Value" => (ADJUST_ICON, false),
        l if l.ends_with('\u{2026}') => (FOLDER_OPEN_ICON, false),
        _ => return None,
    })
}

/// The hold-to-compare buttons under the preset fields, in order.
/// The Export button beside a format menu, in design px.
const GO_W: f32 = 120.0;

pub const AB_LABELS: [&str; 3] = ["Unfiltered", "Last Kernel", "Last Value"];

// Tabler "eye-off", "history" and "adjustments-horizontal"
const EYE_OFF_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.585 10.587a2 2 0 0 0 2.829 2.828"/><path d="M16.681 16.673a8.717 8.717 0 0 1 -4.681 1.327c-3.6 0 -6.6 -2 -9 -6c1.272 -2.12 2.712 -3.678 4.32 -4.674m2.86 -1.146a9.055 9.055 0 0 1 1.82 -.18c3.6 0 6.6 2 9 6c-.666 1.11 -1.379 2.067 -2.138 2.87"/><path d="M3 3l18 18"/></g>"#;
const HISTORY_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8l0 4l2 2"/><path d="M3.05 11a9 9 0 1 1 .5 4m-.5 5v-5h5"/></g>"#;
const ADJUST_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 6a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M4 6l8 0"/><path d="M16 6l4 0"/><path d="M6 12a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M4 12l2 0"/><path d="M10 12l10 0"/><path d="M15 18a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M4 18l11 0"/><path d="M19 18l1 0"/></g>"#;

// Tabler "copy", "trash" and "lock"
const COPY_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 9.667a2.667 2.667 0 0 1 2.667 -2.667h8.666a2.667 2.667 0 0 1 2.667 2.667v8.666a2.667 2.667 0 0 1 -2.667 2.667h-8.666a2.667 2.667 0 0 1 -2.667 -2.667z"/><path d="M4.012 16.737a2.005 2.005 0 0 1 -1.012 -1.737v-10c0 -1.1 .9 -2 2 -2h10c.75 0 1.158 .385 1.5 1"/></g>"#;
const TRASH_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7l16 0"/><path d="M10 11l0 6"/><path d="M14 11l0 6"/><path d="M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2 -2l1 -12"/><path d="M9 7v-3a1 1 0 0 1 1 -1h4a1 1 0 0 1 1 1v3"/></g>"#;
const LOCK_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 13a2 2 0 0 1 2 -2h10a2 2 0 0 1 2 2v6a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-6z"/><path d="M11 16a1 1 0 1 0 2 0a1 1 0 0 0 -2 0"/><path d="M8 11v-4a4 4 0 1 1 8 0v4"/></g>"#;
const RESET_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 14l-4 -4l4 -4"/><path d="M5 10h11a4 4 0 1 1 0 8h-1"/></g>"#; // Tabler "arrow-back-up" (undo)
/// Tailwind red-400: the check that confirms a preset delete
const RED: u32 = 0xF87171;
const CHEVRON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6l6 -6"/></g>"#;

// Tabler "pencil"
pub const PENCIL_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h4l10.5 -10.5a2.828 2.828 0 1 0 -4 -4l-10.5 10.5v4"/><path d="M13.5 6.5l4 4"/></g>"#;
pub const X_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6l-12 12"/><path d="M6 6l12 12"/></g>"#;
const CHECK: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12l5 5l10 -10"/></g>"#;

/// Run `build` to measure, then again to paint on a panel of the measured height.
/// The width (dp) a menu needs to show every row whole: its label, at least 16 between
/// them, and the text at its right ("Audio device" was cut to "Audio …" at 232).
pub fn menu_width(rows: &[(&str, &str)], ticks: bool, fonts: &mut Fonts) -> f32 {
    rows.iter()
        .map(|(l, r)| {
            let lx = if ticks { PAD + INSET + 20.0 } else { PAD + INSET };
            let rw = if r.is_empty() { 0.0 } else { fonts.width(r, 12.0, Face::Mono) + 8.0 + INSET };
            lx + fonts.width(l, 13.0, Face::Ui) + 16.0 + rw + INSET + PAD
        })
        .fold(0.0, f32::max)
        .ceil()
}

pub fn render(
    width_dp: f32,
    air: f32,
    s: f32,
    hover: Option<Pw>,
    fonts: &mut Fonts,
    icons: &mut Icons,
    mut build: impl FnMut(&mut Ui),
) -> (Pixmap, Vec<PHit>) {
    let w = (width_dp * s).round();
    let mut ui = Ui { pm: None, s, w, y: 0.0, tail: 0.0, hits: Vec::new(), hover, fonts, icons, air, cols: None, tips: Vec::new(), changed: Vec::new(), dim: false, del_ask: None };
    ui.y = ui.d(8.0);
    build(&mut ui);
    // 16 px under the last control, as at the sides, whatever gap it left
    let h = (ui.y - ui.tail + ui.d(PAD)).round().max(1.0);
    let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
    rrect(&mut pm, rect(0.0, 0.0, w, h), s * 12.0, &paint(LINE, 1.0));
    rrect(&mut pm, rect(s, s, w - 2.0 * s, h - 2.0 * s), s * 11.0, &paint(PANEL, 0.97));
    let Ui { fonts, icons, .. } = ui;
    let mut ui = Ui { pm: Some(pm), s, w, y: 0.0, tail: 0.0, hits: Vec::new(), hover, fonts, icons, air, cols: None, tips: Vec::new(), changed: Vec::new(), dim: false, del_ask: None };
    ui.y = ui.d(8.0);
    build(&mut ui);
    TIPS.with(|t| *t.borrow_mut() = std::mem::take(&mut ui.tips));
    (ui.pm.take().unwrap(), ui.hits)
}

/// The hover amounts the next render draws with (gfx::Fades::now).
pub fn set_fades(f: Vec<(Pw, f32)>) {
    FADES.with(|x| *x.borrow_mut() = f);
}

/// The field being typed in, for the next render: its selection's start and its caret.
pub fn set_edit(anchor: usize, caret: usize) {
    EDIT.with(|e| {
        let mut e = e.borrow_mut();
        (e.anchor, e.caret) = (anchor, caret);
    });
}

/// The place in the text nearest to panel x. While dragging, past an end of the field it is
/// one character beyond what shows, so the text scrolls.
pub fn edit_at(x: f32, dragging: bool) -> usize {
    EDIT.with(|e| {
        let e = e.borrow();
        let left = e.xs.first().map_or(0.0, |p| p.1);
        if dragging && x < left {
            return e.before;
        }
        if dragging && x > e.right {
            return e.after;
        }
        e.xs.iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map_or(0, |p| p.0)
    })
}

#[derive(Default)]
struct EditView {
    anchor: usize,
    caret: usize,
    /// the first character that shows, and the ones just outside what shows
    first: usize,
    before: usize,
    after: usize,
    /// where each character that shows starts, and the end: (byte, x)
    xs: Vec<(usize, f32)>,
    /// the right end of the room for text
    right: f32,
}

thread_local! {
    static EDIT: std::cell::RefCell<EditView> = std::cell::RefCell::new(EditView::default());
    static FADES: std::cell::RefCell<Vec<(Pw, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// the last panel's cut-off rows and their full names
    static TIPS: std::cell::RefCell<Vec<(Pw, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The full name of a cut-off list row, for its tooltip.
pub fn tip_for(w: Pw) -> Option<String> {
    TIPS.with(|t| t.borrow().iter().find(|(p, _)| *p == w).map(|(_, n)| n.clone()))
}

pub fn hit(hits: &[PHit], x: f32, y: f32) -> Option<PHit> {
    hits.iter().find(|h| inside(&h.r, x, y)).copied()
}

/// A small pill with one line of text, for tooltips and toasts.
/// A tooltip's text and its shortcut: after a `\u{1F}` mark, drawn fainter (S400).
pub fn pill(text: &str, s: f32, fonts: &mut Fonts) -> Pixmap {
    let px = 12.0 * s;
    let (main, hint) = text.split_once('\u{1F}').unwrap_or((text, ""));
    let mw = fonts.width(main, px, Face::Ui);
    let tw = mw + if hint.is_empty() { 0.0 } else { fonts.width(hint, px, Face::Ui) };
    let (w, h) = ((tw + 24.0 * s).round(), (28.0 * s).round());
    let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
    rrect(&mut pm, rect(0.0, 0.0, w, h), 8.0 * s, &paint(LINE, 1.0));
    rrect(&mut pm, rect(s, s, w - 2.0 * s, h - 2.0 * s), 7.0 * s, &paint(PANEL, 0.97));
    fonts.draw(&mut pm, main, px, Face::Ui, 12.0 * s, 18.0 * s, S100);
    if !hint.is_empty() {
        fonts.draw(&mut pm, hint, px, Face::Ui, 12.0 * s + mw, 18.0 * s, S400);
    }
    pm
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every button label in main.rs has an icon (the user, 2026-12-01).
    #[test]
    fn every_button_has_an_icon() {
        let src = include_str!("main.rs");
        let mut labels = Vec::new();
        let calls: Vec<usize> = src.match_indices("ui.button").chain(src.match_indices("ui.combo_go")).map(|(i, _)| i).collect();
        for i in calls {
            let call = &src[i..src[i..].find(';').map_or(src.len(), |e| i + e)];
            // each quoted string after a Pw:: target is a label
            for part in call.split("Pw::").skip(1) {
                if let Some(q) = part.find('"') {
                    let rest = &part[q + 1..];
                    labels.push(rest[..rest.find('"').unwrap()].replace("\\u{2026}", "\u{2026}"));
                }
            }
        }
        assert!(labels.len() >= 19, "found {} labels", labels.len());
        let none: Vec<&String> = labels.iter().filter(|l| button_icon(l).is_none()).collect();
        assert!(none.is_empty(), "buttons without an icon: {none:?}");
        // Initial Caps on every word (the user, 2026-12-02); units stay as written
        let lower: Vec<&String> = labels.iter()
            .filter(|l| l.split(' ').any(|w| w.chars().next().is_some_and(|c| c.is_lowercase()) && !matches!(w, "ms" | "s")))
            .collect();
        assert!(lower.is_empty(), "buttons not in Initial Caps: {lower:?}");
        // only buttons take Initial Caps: a switch's line is a sentence (the user,
        // 2026-12-02); a word in capitals (HDR) stays
        let mut lines = Vec::new();
        for (i, _) in src.match_indices("ui.toggle_row(") {
            let call = &src[i..src[i..].find(';').map_or(src.len(), |e| i + e)];
            if let Some(q) = call.find('"') {
                let rest = &call[q + 1..];
                lines.push(rest[..rest.find('"').unwrap()].to_string());
            }
        }
        assert!(!lines.is_empty());
        let caps: Vec<&String> = lines.iter()
            .filter(|l| l.split(' ').skip(1).any(|w| w.chars().next().is_some_and(char::is_uppercase) && w.chars().any(char::is_lowercase)))
            .collect();
        assert!(caps.is_empty(), "switch lines in Initial Caps: {caps:?}");
    }

    /// Buttons, fields and chips share one height, so side-by-side rows line up.
    #[test]
    fn buttons_and_fields_share_one_height() {
        let (mut fonts, mut icons) = (Fonts::new(), Icons::new());
        for s in [1.0f32, 1.5] {
            let (_, hits) = render(320.0, PANEL_AIR, s, None, &mut fonts, &mut icons, |ui| {
                ui.button(Pw::CheckUpdates, "Check", false);
                ui.buttons2((Pw::Install, "A", true), (Pw::SubKeyGet, "B", false));
                ui.field(Pw::SubKeyField, "", "key", false);
                ui.chips(&[Pw::BarStyle(0), Pw::BarStyle(1)], &["x", "y"], Some(0));
            });
            assert_eq!(hits.len(), 6);
            for h in &hits {
                assert!((h.r.height() - CONTROL_H * s).abs() < 0.01, "{:?} is {} at {s}x", h.w, h.r.height());
            }
        }
    }

    /// A long text keeps its caret inside the field, wherever the caret is, and the mouse
    /// finds each character that shows.
    #[test]
    fn the_caret_stays_in_view() {
        let (mut fonts, mut icons) = (Fonts::new(), Icons::new());
        let name = "[AnimeRG] Mobile Suit Gundam 00 S1 - 12 'To The Limits Of Holy Teachings' [1080p]";
        for caret in [name.len(), 40, 0, 70, 5, name.len()] {
            set_edit(caret, caret);
            render(360.0, PANEL_AIR, 1.5, None, &mut fonts, &mut icons, |ui| ui.field(Pw::RenameField, name, "Name", true));
            let xs = EDIT.with(|e| e.borrow().xs.clone());
            let right = EDIT.with(|e| e.borrow().right);
            let x = xs.iter().find(|p| p.0 == caret).unwrap_or_else(|| panic!("caret {caret} is out of view")).1;
            assert!(x <= right, "caret {caret} at {x}, field ends at {right}");
            assert!(xs.len() > 30, "only {} characters show", xs.len());
            for (i, x) in &xs {
                assert_eq!(edit_at(*x, false), *i);
            }
        }
    }

    /// Every Bar style row shows its label and hint uncut (Compact Glass's label once
    /// shrank to "..." at 264 px; it needs 383).
    #[test]
    fn style_rows_fit() {
        let f = Fonts::new();
        for (_, l, r) in STYLE_ROWS {
            let need = 2.0 * PAD + 3.0 * INSET + 20.0 + 8.0 + f.width(l, 13.0, Face::Ui) + f.width(r, 12.0, Face::Mono);
            assert!(need <= STYLE_PANEL_W, "{l} needs {need:.1} px of {STYLE_PANEL_W}");
        }
    }
}
