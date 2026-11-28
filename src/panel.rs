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
}

/// Side padding, and the gap between stacked controls (4 px read as crammed).
const PAD: f32 = 16.0;
/// From a row's highlight edge to its text.
const INSET: f32 = 10.0;
/// Panels (not menus) space their rows this much further apart: the user found the
/// rows of the speed and subtitle panels cramped.
pub const PANEL_AIR: f32 = 8.0;
const GAP: f32 = 8.0;
const ROW: f32 = 32.0;

impl<'a> Ui<'a> {
    fn d(&self, v: f32) -> f32 {
        v * self.s
    }
    fn x0(&self) -> f32 {
        self.d(PAD)
    }
    fn x1(&self) -> f32 {
        self.w - self.d(PAD)
    }
    fn hot(&self, w: Pw) -> bool {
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
        let hot_row = self.hot(id) || hot_x;
        let hl = rect(self.d(PAD), y, self.w - self.d(2.0 * PAD), h);
        if let Some(pm) = self.pm.as_mut() {
            if hot_row {
                rrect(pm, hl, self.s * 6.0, &paint(PANEL2, 1.0));
            }
        }
        let c = if hot_x { S100 } else if hot_row { S300 } else { S500 };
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
            if hot {
                rrect(pm, r, self.s * 6.0, &paint(PANEL2, 1.0));
            }
        }
        let c = if selected { ACCENT } else if hot { S100 } else { S300 };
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
        let h = self.d(28.0);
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
                let bg = if on { ACCENT_FILL } else if hot { S600 } else { PANEL2 };
                rrect(pm, r, self.s * 6.0, &paint(bg, 1.0));
            }
            let tw = self.tw(l, 12.0, Face::Ui);
            self.text(l, 12.0, Face::Ui, x + (cw - tw) / 2.0, y + self.d(18.0), if on { S100 } else { S300 });
        }
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// Label and value on one line, the track under them. `bipolar` fills from the middle.
    pub fn slider(&mut self, id: Pw, label: &str, value: f32, min: f32, max: f32, shown: &str, bipolar: bool) {
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let hot = self.hot(id);
        self.text(label, 12.0, Face::Ui, x0, y + self.d(16.0), if hot { S100 } else { S300 });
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
        let h = self.d(32.0);
        let (x0, x1, y) = (self.x0(), self.x1(), self.y);
        let r = rect(x0, y, x1 - x0, h);
        self.button_at(id, label, primary, r);
        self.y += h + self.d(GAP);
        self.tail = self.d(GAP);
    }

    /// Two buttons side by side.
    pub fn buttons2(&mut self, a: (Pw, &str, bool), b: (Pw, &str, bool)) {
        let h = self.d(32.0);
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
            let bg = match (primary, hot) {
                (true, false) => ACCENT_FILL,
                (true, true) => 0x0099D9,
                (false, false) => PANEL2,
                (false, true) => S600,
            };
            rrect(pm, r, self.s * 6.0, &paint(bg, 1.0));
        }
        let tw = self.tw(label, 13.0, Face::Medium);
        self.text(label, 13.0, Face::Medium, r.left() + (r.width() - tw) / 2.0, r.top() + self.d(21.0), S100);
    }

    /// A one-line text field with a caret when focused.
    pub fn field(&mut self, id: Pw, text: &str, placeholder: &str, focused: bool) {
        let h = self.d(32.0);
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
}

const X_ICON: &str = r#"<path d="M18 6l-12 12M6 6l12 12" fill="none" stroke="C" stroke-width="2" stroke-linecap="round"/>"#;
const CHECK: &str = r#"<path d="M5 12.5l4.5 4.5L19 7" fill="none" stroke="C" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>"#;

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
    let mut ui = Ui { pm: None, s, w, y: 0.0, tail: 0.0, hits: Vec::new(), hover, fonts, icons, air };
    ui.y = ui.d(8.0);
    build(&mut ui);
    // 16 px under the last control, as at the sides, whatever gap it left
    let h = (ui.y - ui.tail + ui.d(PAD)).round().max(1.0);
    let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
    rrect(&mut pm, rect(0.0, 0.0, w, h), s * 12.0, &paint(LINE, 1.0));
    rrect(&mut pm, rect(s, s, w - 2.0 * s, h - 2.0 * s), s * 11.0, &paint(PANEL, 0.97));
    let Ui { fonts, icons, .. } = ui;
    let mut ui = Ui { pm: Some(pm), s, w, y: 0.0, tail: 0.0, hits: Vec::new(), hover, fonts, icons, air };
    ui.y = ui.d(8.0);
    build(&mut ui);
    (ui.pm.take().unwrap(), ui.hits)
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
