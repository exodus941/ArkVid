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
    SubOff,
    SubTrack(i64),
    SubSearch,
    /// subtitle sync: 50 ms earlier / later
    SubSyncMinus,
    SubSyncPlus,
    SubResult(usize),
    SubLoadFile,
    CutMode(u8),
    CutScale(u8),
    CutExport,
    CutReveal,
    ColorOn,
    ColorSlider(u8),
    ColorLut,
    ColorLutClear,
    ColorReset,
    FilterOn,
    FilterPreset(u8),
    KernelPrev,
    KernelNext,
    FilterSlider(u8),
    FilterClamp,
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
    /// the field in edit shows its value selected (the first key replaces it)
    pub sel_all: bool,
    /// number fields whose value differs from its default: they show a reset button on hover
    pub changed: Vec<Pw>,
}

/// Side padding, and the gap between stacked controls (4 px read as crammed).
const PAD: f32 = 16.0;
/// The Bar style panel's width and its rows (label, hint): every row fits uncut.
pub const STYLE_PANEL_W: f32 = 384.0;
pub const STYLE_ROWS: [(&str, &str); 4] =
    [("Panel", "dark panel"), ("Glass", "fade over the video"), ("Compact", "one row"), ("Compact Glass", "one row, fade over the video")];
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

    /// Equal chips in one row; `sel` is the chosen index.
    pub fn chips(&mut self, ids: &[Pw], labels: &[&str], sel: Option<usize>) {
        let h = self.d(CONTROL_H);
        let gap = self.d(4.0);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let n = labels.len() as f32;
        let cw = (x1 - x0 - gap * (n - 1.0)) / n;
        for (i, (id, l)) in ids.iter().zip(labels).enumerate() {
            let x = x0 + i as f32 * (cw + gap);
            let r = rect(x, y, cw, h);
            self.hits.push(PHit { w: *id, r, slide: None });
            let on = sel == Some(i);
            let hot = self.hot(*id);
            if let Some(pm) = self.pm.as_mut() {
                let bg = if on { ACCENT_FILL } else { mix(PANEL2, S600, hot) };
                rrect(pm, r, self.s * 6.0, &paint(bg, 1.0));
            }
            let tw = self.tw(l, 12.0, Face::Ui);
            self.text(l, 12.0, Face::Ui, x + (cw - tw) / 2.0, y + self.d(20.0), if on { S100 } else { S300 });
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
        let tw = self.tw(label, 13.0, Face::Medium);
        self.text(label, 13.0, Face::Medium, r.left() + (r.width() - tw) / 2.0, r.top() + self.d(21.0), S100);
    }

    /// A one-line text field with a caret when focused.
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
        let (t, c) = if text.is_empty() { (placeholder, S500) } else { (text, S100) };
        let w = self.text(t, 13.0, Face::Ui, tx, base, c);
        if focused {
            let cx = if text.is_empty() { tx } else { tx + w + self.s };
            let r = rect(cx, y + self.d(8.0), self.s.max(1.0), self.d(16.0));
            if let Some(pm) = self.pm.as_mut() {
                fill(pm, r, &paint(ACCENT, 1.0));
            }
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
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
        let shown = editing.unwrap_or(value);
        let face = if value.starts_with('#') { Face::Mono } else { Face::Ui };
        let t = if editing.is_some() { shown.to_string() } else { self.fonts.fit(shown, self.d(13.0), face, room) };
        let selected = editing.is_some() && self.sel_all && !t.is_empty();
        if selected {
            let sw = self.tw(&t, 13.0, face);
            let sel = rect(tx - self.s, r.top() + self.d(7.0), sw + 2.0 * self.s, self.d(18.0));
            if let Some(pm) = self.pm.as_mut() {
                rrect(pm, sel, self.s * 2.0, &paint(ACCENT_FILL, 1.0));
            }
        }
        let w = self.text(&t, 13.0, face, tx, base, S100);
        if let Some(rid) = reset {
            let on = self.hot(rid);
            if let Some(pm) = self.pm.as_mut() {
                if on > 0.0 {
                    rrect(pm, rb, self.s * 4.0, &paint(PANEL2, on));
                }
                self.icons.draw(pm, RESET_ICON, mix(S300, S100, on), self.s * 14.0, rb.left() + rb.width() / 2.0, rb.top() + rb.height() / 2.0);
            }
        }
        if editing.is_some() && !selected {
            let c = rect(tx + w + self.s, r.top() + self.d(8.0), self.s.max(1.0), self.d(16.0));
            if let Some(pm) = self.pm.as_mut() {
                fill(pm, c, &paint(S100, 1.0));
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
        self.hits.push(PHit { w: id, r: rect(x0, y, x1 - x0, h), slide: None });
        let hot = self.hot(id);
        self.text(label, 13.0, Face::Ui, x0, y + self.d(21.0), mix(S300, S100, hot));
        let (sw, sh) = (self.d(36.0), self.d(20.0));
        let r = rect(x1 - sw, y + (h - sh) / 2.0, sw, sh);
        let kr = sh / 2.0 - self.s * 2.0;
        let kx = if on { r.right() - sh / 2.0 } else { r.left() + sh / 2.0 };
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, r, sh, &paint(if on { ACCENT_FILL } else { S600 }, 1.0));
            rrect(pm, rect(kx - kr, r.top() + sh / 2.0 - kr, kr * 2.0, kr * 2.0), kr, &paint(S100, 1.0));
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
        let top = under.bottom() + self.d(4.0) + pad;
        let h = rh * rows.len() as f32;
        let th = (h * rows.len() as f32 / total as f32).max(self.d(16.0));
        let ty = top + (h - th) * first as f32 / (total - rows.len()) as f32;
        let bar = rect(under.right() - pad - self.d(4.0), ty, self.d(4.0), th);
        if let Some(pm) = self.pm.as_mut() {
            rrect(pm, bar, self.s * 2.0, &paint(S500, 1.0));
        }
    }

    /// A menu box under `under`, drawn over what is there; its rows win the clicks.
    pub fn dropdown(&mut self, under: Rect, rows: &[(Pw, String, bool)]) {
        if rows.is_empty() {
            return;
        }
        let rh = self.d(28.0);
        let pad = self.d(4.0);
        let r = rect(under.left(), under.bottom() + self.d(4.0), under.width(), rh * rows.len() as f32 + 2.0 * pad);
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

const RESET_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 14l-4 -4l4 -4"/><path d="M5 10h11a4 4 0 1 1 0 8h-1"/></g>"#; // Tabler "arrow-back-up" (undo)
const CHEVRON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6l6 -6"/></g>"#;

pub const X_ICON: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6l-12 12"/><path d="M6 6l12 12"/></g>"#;
const CHECK: &str = r#"<g fill="none" stroke="C" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12l5 5l10 -10"/></g>"#;

/// Run `build` to measure, then again to paint on a panel of the measured height.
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
    let mut ui = Ui { pm: None, s, w, y: 0.0, tail: 0.0, hits: Vec::new(), hover, fonts, icons, air, cols: None, tips: Vec::new(), sel_all: false, changed: Vec::new() };
    ui.y = ui.d(8.0);
    build(&mut ui);
    // 16 px under the last control, as at the sides, whatever gap it left
    let h = (ui.y - ui.tail + ui.d(PAD)).round().max(1.0);
    let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
    rrect(&mut pm, rect(0.0, 0.0, w, h), s * 12.0, &paint(LINE, 1.0));
    rrect(&mut pm, rect(s, s, w - 2.0 * s, h - 2.0 * s), s * 11.0, &paint(PANEL, 0.97));
    let Ui { fonts, icons, .. } = ui;
    let mut ui = Ui { pm: Some(pm), s, w, y: 0.0, tail: 0.0, hits: Vec::new(), hover, fonts, icons, air, cols: None, tips: Vec::new(), sel_all: false, changed: Vec::new() };
    ui.y = ui.d(8.0);
    build(&mut ui);
    TIPS.with(|t| *t.borrow_mut() = std::mem::take(&mut ui.tips));
    (ui.pm.take().unwrap(), ui.hits)
}

/// The hover amounts the next render draws with (gfx::Fades::now).
pub fn set_fades(f: Vec<(Pw, f32)>) {
    FADES.with(|x| *x.borrow_mut() = f);
}

thread_local! {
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
pub fn pill(text: &str, s: f32, fonts: &mut Fonts) -> Pixmap {
    let px = 12.0 * s;
    let tw = fonts.width(text, px, Face::Ui);
    let (w, h) = ((tw + 24.0 * s).round(), (28.0 * s).round());
    let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
    rrect(&mut pm, rect(0.0, 0.0, w, h), 8.0 * s, &paint(LINE, 1.0));
    rrect(&mut pm, rect(s, s, w - 2.0 * s, h - 2.0 * s), 7.0 * s, &paint(PANEL, 0.97));
    fonts.draw(&mut pm, text, px, Face::Ui, 12.0 * s, 18.0 * s, S100);
    pm
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Every Bar style row shows its label and hint uncut (Compact Glass's label once
    /// shrank to "..." at 264 px; it needs 383).
    #[test]
    fn style_rows_fit() {
        let f = Fonts::new();
        for (l, r) in STYLE_ROWS {
            let need = 2.0 * PAD + 3.0 * INSET + 20.0 + 8.0 + f.width(l, 13.0, Face::Ui) + f.width(r, 12.0, Face::Mono);
            assert!(need <= STYLE_PANEL_W, "{l} needs {need:.1} px of {STYLE_PANEL_W}");
        }
    }
}
