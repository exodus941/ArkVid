//! The playlist and the "Up next" queue (SPEC: Playlist and queue), and the
//! drawer that shows them. mpv's own playlist only ever holds the current file
//! and the next one, so mpv can prefetch it and play gaplessly.

use crate::gfx::*;
use resvg::tiny_skia::{Pixmap, Rect};
use std::collections::BTreeSet;
use std::path::Path;

pub const AUDIO_EXT: &[&str] = &["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma", "alac", "aiff", "aif", "ape", "wv", "mka"];
pub const VIDEO_EXT: &[&str] = &["mp4", "mkv", "avi", "mov", "webm", "wmv", "m4v", "ts", "m2ts", "mts", "flv", "mpg", "mpeg", "vob", "3gp", "ogv", "rmvb", "hevc", "264"];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub title: String,
    pub dur: Option<f64>,
}

impl Entry {
    pub fn new(path: &str) -> Self {
        let title = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
        Entry { path: path.to_string(), title, dur: None }
    }
    pub fn ext(&self) -> String {
        Path::new(&self.path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
    }
    pub fn is_audio(&self) -> bool {
        AUDIO_EXT.contains(&self.ext().as_str())
    }
}

pub fn is_media(p: &Path) -> bool {
    let e = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    AUDIO_EXT.contains(&e.as_str()) || VIDEO_EXT.contains(&e.as_str())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Col {
    Num,
    Title,
    Len,
}

/// What is playing now.
#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    None,
    Item(usize),
    Queued(Entry),
}

#[derive(Debug, Default)]
pub struct Playlist {
    pub items: Vec<Entry>,
    pub queue: Vec<Entry>,
    pub now: Option<Now>,
    /// Index of the playlist item played last; queued files play after it.
    pub cursor: Option<usize>,
    pub sel: BTreeSet<usize>,
    pub anchor: Option<usize>,
    pub sort: Option<(Col, bool)>,
    pub repeat: bool,
    pub scroll: f32,
}

impl Playlist {
    pub fn add(&mut self, paths: &[String]) {
        for p in paths {
            self.items.push(Entry::new(p));
        }
    }

    pub fn now_entry(&self) -> Option<Entry> {
        match self.now.as_ref()? {
            Now::Item(i) => self.items.get(*i).cloned(),
            Now::Queued(e) => Some(e.clone()),
            Now::None => None,
        }
    }

    /// The file that plays after the current one.
    pub fn next(&self) -> Option<Entry> {
        if let Some(q) = self.queue.first() {
            return Some(q.clone());
        }
        let n = self.cursor.map(|c| c + 1).unwrap_or(0);
        match self.items.get(n) {
            Some(e) => Some(e.clone()),
            None if self.repeat && !self.items.is_empty() => Some(self.items[0].clone()),
            None => None,
        }
    }

    /// Move the model to the next file (mpv went there on its own).
    pub fn advance(&mut self) -> Option<Entry> {
        if !self.queue.is_empty() {
            let e = self.queue.remove(0);
            self.now = Some(Now::Queued(e.clone()));
            return Some(e);
        }
        let n = self.cursor.map(|c| c + 1).unwrap_or(0);
        let n = if n >= self.items.len() && self.repeat { 0 } else { n };
        let e = self.items.get(n)?.clone();
        self.cursor = Some(n);
        self.now = Some(Now::Item(n));
        Some(e)
    }

    pub fn play_index(&mut self, i: usize) -> Option<Entry> {
        let e = self.items.get(i)?.clone();
        self.cursor = Some(i);
        self.now = Some(Now::Item(i));
        Some(e)
    }

    pub fn prev(&mut self) -> Option<Entry> {
        let c = self.cursor?;
        let i = if c == 0 { if self.repeat { self.items.len().checked_sub(1)? } else { 0 } } else { c - 1 };
        self.play_index(i)
    }

    pub fn now_index(&self) -> Option<usize> {
        match self.now {
            Some(Now::Item(i)) => Some(i),
            _ => None,
        }
    }

    /// Remove the selected rows, keeping the cursor on the same file.
    pub fn remove_selected(&mut self) {
        let now_path = self.now_entry().map(|e| e.path);
        let cur_path = self.cursor.and_then(|c| self.items.get(c)).map(|e| e.path.clone());
        let keep: Vec<Entry> = self.items.iter().enumerate().filter(|(i, _)| !self.sel.contains(i)).map(|(_, e)| e.clone()).collect();
        let removed_before_cursor = self.cursor.map(|c| self.sel.iter().filter(|&&i| i < c).count()).unwrap_or(0);
        self.items = keep;
        self.sel.clear();
        self.relocate(now_path, cur_path, removed_before_cursor);
    }

    fn relocate(&mut self, now_path: Option<String>, cur_path: Option<String>, removed_before: usize) {
        let find = |p: &Option<String>, items: &[Entry]| p.as_ref().and_then(|p| items.iter().position(|e| &e.path == p));
        if let Some(Now::Item(_)) = self.now {
            self.now = Some(match find(&now_path, &self.items) {
                Some(i) => Now::Item(i),
                None => Now::None,
            });
        }
        self.cursor = find(&cur_path, &self.items).or_else(|| {
            self.cursor.map(|c| c.saturating_sub(removed_before).min(self.items.len().saturating_sub(1))).filter(|_| !self.items.is_empty())
        });
    }

    /// Move the selected rows so they start at `to` (an index in the old list).
    pub fn move_selected(&mut self, to: usize) {
        if self.sel.is_empty() {
            return;
        }
        let now_path = self.now_entry().map(|e| e.path);
        let cur_path = self.cursor.and_then(|c| self.items.get(c)).map(|e| e.path.clone());
        let moving: Vec<Entry> = self.sel.iter().filter_map(|&i| self.items.get(i).cloned()).collect();
        let before = self.sel.iter().filter(|&&i| i < to).count();
        let mut rest: Vec<Entry> = self.items.iter().enumerate().filter(|(i, _)| !self.sel.contains(i)).map(|(_, e)| e.clone()).collect();
        let at = to.saturating_sub(before).min(rest.len());
        let n = moving.len();
        for (k, e) in moving.into_iter().enumerate() {
            rest.insert(at + k, e);
        }
        self.items = rest;
        self.sel = (at..at + n).collect();
        self.relocate(now_path, cur_path, 0);
    }

    pub fn queue_selected(&mut self) {
        let add: Vec<Entry> = self.sel.iter().filter_map(|&i| self.items.get(i).cloned()).collect();
        self.queue.extend(add);
    }

    pub fn sort_by(&mut self, col: Col) {
        let asc = match self.sort {
            Some((c, a)) if c == col => !a,
            _ => true,
        };
        self.sort = Some((col, asc));
        if col == Col::Num {
            return; // the order as added; nothing to restore it from
        }
        let now_path = self.now_entry().map(|e| e.path);
        let cur_path = self.cursor.and_then(|c| self.items.get(c)).map(|e| e.path.clone());
        match col {
            Col::Title => self.items.sort_by_key(|e| e.title.to_lowercase()),
            Col::Len => self.items.sort_by(|a, b| a.dur.unwrap_or(f64::MAX).total_cmp(&b.dur.unwrap_or(f64::MAX))),
            Col::Num => {}
        }
        if !asc {
            self.items.reverse();
        }
        self.sel.clear();
        self.relocate(now_path, cur_path, 0);
    }

    pub fn shuffle(&mut self, seed: u64) {
        let now_path = self.now_entry().map(|e| e.path);
        let cur_path = self.cursor.and_then(|c| self.items.get(c)).map(|e| e.path.clone());
        let mut x = seed | 1;
        for i in (1..self.items.len()).rev() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.items.swap(i, (x % (i as u64 + 1)) as usize);
        }
        self.sel.clear();
        self.relocate(now_path, cur_path, 0);
    }

    /// Click with modifiers: plain selects one, Ctrl toggles, Shift extends.
    pub fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        if shift {
            let a = self.anchor.unwrap_or(i);
            if !ctrl {
                self.sel.clear();
            }
            for k in a.min(i)..=a.max(i) {
                self.sel.insert(k);
            }
        } else if ctrl {
            if !self.sel.remove(&i) {
                self.sel.insert(i);
            }
            self.anchor = Some(i);
        } else {
            self.sel.clear();
            self.sel.insert(i);
            self.anchor = Some(i);
        }
    }

    pub fn total(&self) -> f64 {
        self.items.iter().filter_map(|e| e.dur).sum()
    }
}

/// Drawer hit targets.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dw {
    Add,
    Shuffle,
    Repeat,
    Resume,
    Clear,
    Close,
    Header(Col),
    Row(usize),
    QueueRow(usize),
    QueueRemove(usize),
    QueueZone,
}

pub struct DHit {
    pub w: Dw,
    pub r: Rect,
}

pub const DRAWER_W: f32 = 400.0;
const ROW_H: f32 = 28.0;

pub struct DrawState {
    pub hover: Option<Dw>,
    /// While dragging rows: the insert index in the playlist, or the queue zone.
    pub drop_at: Option<usize>,
    pub drop_queue: bool,
    /// Resume each video where it was left (ArkVid.ini resume_playback).
    pub resume: bool,
}

/// Draw the drawer at physical `w` x `h`.
pub fn draw(pl: &Playlist, st: &DrawState, s: f32, w: f32, h: f32, fonts: &mut Fonts, icons: &mut Icons) -> (Pixmap, Vec<DHit>) {
    let mut pm = Pixmap::new(w.max(1.0) as u32, h.max(1.0) as u32).unwrap();
    let mut hits = Vec::new();
    let d = |v: f32| v * s;
    fill(&mut pm, rect(0.0, 0.0, w, h), &paint(PANEL, 0.96));
    fill(&mut pm, rect(0.0, 0.0, s.max(1.0), h), &paint(LINE, 1.0));
    let (x0, x1) = (d(16.0), w - d(16.0));
    let hot = |x: Dw| st.hover == Some(x);

    // header
    fonts.draw(&mut pm, "Playlist", d(16.0), Face::Medium, x0, d(32.0), S100);
    let info = format!("{} files \u{00B7} {}", pl.items.len(), fmt_short(pl.total()));
    let iw = fonts.width(&info, d(12.0), Face::Mono);
    let close = rect(x1 - d(CONTROL_H), d(10.0), d(CONTROL_H), d(CONTROL_H));
    hits.push(DHit { w: Dw::Close, r: close });
    if hot(Dw::Close) {
        rrect(&mut pm, close, d(6.0), &paint(PANEL2, 1.0));
    }
    icons.draw(&mut pm, X_ICON, S300, d(16.0), close.left() + close.width() / 2.0, close.top() + close.height() / 2.0);
    fonts.draw(&mut pm, &info, d(12.0), Face::Mono, x1 - d(CONTROL_H + 8.0) - iw, d(31.0), S400);

    // tool row
    let tools = [(Dw::Add, "Add"), (Dw::Shuffle, "Shuffle"), (Dw::Repeat, "Repeat"), (Dw::Resume, "Resume"), (Dw::Clear, "Clear")];
    let gap = d(8.0);
    let n = tools.len() as f32;
    let tw = (x1 - x0 - gap * (n - 1.0)) / n;
    for (k, (id, label)) in tools.iter().enumerate() {
        let r = rect(x0 + k as f32 * (tw + gap), d(48.0), tw, d(CONTROL_H));
        hits.push(DHit { w: *id, r });
        let on = (*id == Dw::Repeat && pl.repeat) || (*id == Dw::Resume && st.resume);
        let bg = if on { ACCENT_FILL } else if hot(*id) { S600 } else { PANEL2 };
        rrect(&mut pm, r, d(6.0), &paint(bg, 1.0));
        let lw = fonts.width(label, d(12.0), Face::Ui);
        fonts.draw(&mut pm, label, d(12.0), Face::Ui, r.left() + (tw - lw) / 2.0, r.top() + d(20.0), S100);
    }
    let mut y = d(92.0);

    // Up next
    let qz_top = y;
    let qlabel = if pl.queue.is_empty() { "Up next \u{00B7} right-click a row or press Q" } else { "Up next" };
    fonts.draw(&mut pm, qlabel, d(12.0), Face::Medium, x0, y + d(16.0), if st.drop_queue { ACCENT } else { S400 });
    y += d(24.0);
    for (k, e) in pl.queue.iter().enumerate() {
        let r = rect(d(8.0), y, w - d(16.0), d(ROW_H));
        // the remove button comes first so it wins over its row
        let xr = rect(r.right() - d(28.0), y, d(28.0), d(ROW_H));
        hits.insert(0, DHit { w: Dw::QueueRemove(k), r: xr });
        hits.push(DHit { w: Dw::QueueRow(k), r });
        let row_hot = hot(Dw::QueueRow(k)) || hot(Dw::QueueRemove(k));
        if row_hot {
            rrect(&mut pm, r, d(6.0), &paint(PANEL2, 1.0));
        }
        let xc = if hot(Dw::QueueRemove(k)) { S100 } else if row_hot { S300 } else { S500 };
        icons.draw(&mut pm, X_ICON, xc, d(14.0), xr.left() + xr.width() / 2.0, y + d(ROW_H) / 2.0);
        let n = format!("{}", k + 1);
        fonts.draw(&mut pm, &n, d(12.0), Face::Mono, x0, y + d(19.0), S500);
        let t = fonts.fit(&e.title, d(13.0), Face::Ui, x1 - x0 - d(80.0));
        fonts.draw(&mut pm, &t, d(13.0), Face::Ui, x0 + d(32.0), y + d(19.0), S300);
        y += d(ROW_H);
    }
    hits.push(DHit { w: Dw::QueueZone, r: rect(0.0, qz_top, w, y - qz_top) });
    if st.drop_queue {
        fill(&mut pm, rect(x0, y - s, x1 - x0, d(2.0)), &paint(ACCENT, 1.0));
    }
    y += d(8.0);
    fill(&mut pm, rect(x0, y, x1 - x0, s.max(1.0)), &paint(LINE, 1.0));
    y += d(4.0);

    // column header
    let cols = [(Col::Num, "#", x0), (Col::Title, "Title", x0 + d(32.0)), (Col::Len, "Length", x1 - d(56.0))];
    for (c, label, cx) in cols {
        let cw = match c {
            Col::Num => d(32.0),
            Col::Title => x1 - d(56.0) - (x0 + d(32.0)),
            Col::Len => d(56.0),
        };
        let r = rect(cx, y, cw, d(28.0));
        hits.push(DHit { w: Dw::Header(c), r });
        let arrow = match pl.sort {
            Some((sc, asc)) if sc == c => if asc { " \u{2191}" } else { " \u{2193}" },
            _ => "",
        };
        let t = format!("{label}{arrow}");
        let col = if hot(Dw::Header(c)) { S100 } else { S500 };
        if c == Col::Len {
            let lw = fonts.width(&t, d(12.0), Face::Ui);
            fonts.draw(&mut pm, &t, d(12.0), Face::Ui, x1 - lw, y + d(19.0), col);
        } else {
            fonts.draw(&mut pm, &t, d(12.0), Face::Ui, cx, y + d(19.0), col);
        }
    }
    y += d(28.0);

    // rows, clipped to the drawer and scrolled
    let list_top = y;
    let rh = d(ROW_H);
    let max_scroll = (pl.items.len() as f32 * rh - (h - list_top - d(8.0))).max(0.0);
    let scroll = pl.scroll.clamp(0.0, max_scroll);
    let first = (scroll / rh) as usize;
    let now = pl.now_index();
    for i in first..pl.items.len() {
        let ry = list_top + i as f32 * rh - scroll;
        if ry > h {
            break;
        }
        let e = &pl.items[i];
        let r = rect(d(8.0), ry, w - d(16.0), rh);
        hits.push(DHit { w: Dw::Row(i), r });
        if pl.sel.contains(&i) {
            rrect(&mut pm, r, d(6.0), &paint(ACCENT, 0.16));
        } else if hot(Dw::Row(i)) {
            rrect(&mut pm, r, d(6.0), &paint(PANEL2, 1.0));
        }
        let playing = now == Some(i);
        let c = if playing { ACCENT } else { S300 };
        if playing {
            icons.draw(&mut pm, crate::ui::icon_svg(crate::ui::Act::Play, false), ACCENT, d(12.0), x0 + d(8.0), ry + rh / 2.0);
        } else {
            fonts.draw(&mut pm, &format!("{}", i + 1), d(12.0), Face::Mono, x0, ry + d(19.0), S500);
        }
        let t = fonts.fit(&e.title, d(13.0), Face::Ui, x1 - d(64.0) - (x0 + d(32.0)));
        fonts.draw(&mut pm, &t, d(13.0), Face::Ui, x0 + d(32.0), ry + d(19.0), c);
        let len = e.dur.map(fmt_short).unwrap_or_else(|| "\u{2013}".into());
        let lw = fonts.width(&len, d(12.0), Face::Mono);
        fonts.draw(&mut pm, &len, d(12.0), Face::Mono, x1 - lw, ry + d(19.0), S400);
        if st.drop_at == Some(i) {
            fill(&mut pm, rect(x0, ry - s, x1 - x0, d(2.0)), &paint(ACCENT, 1.0));
        }
    }
    if st.drop_at == Some(pl.items.len()) {
        let ry = list_top + pl.items.len() as f32 * rh - scroll;
        fill(&mut pm, rect(x0, ry - s, x1 - x0, d(2.0)), &paint(ACCENT, 1.0));
    }
    if pl.items.is_empty() {
        fonts.draw(&mut pm, "Drop files here, or press Add.", d(13.0), Face::Ui, x0, list_top + d(24.0), S500);
    }
    // the header covers rows scrolled under it
    (pm, hits)
}

/// Insert index for a drop at drawer y, from the row hits.
pub fn drop_index(hits: &[DHit], y: f32, len: usize) -> usize {
    for h in hits {
        if let Dw::Row(i) = h.w {
            if y < h.r.top() + h.r.height() / 2.0 {
                return i;
            }
        }
    }
    len
}

pub const X_ICON: &str = r#"<path d="M6 6l12 12M18 6 6 18" fill="none" stroke="C" stroke-width="2" stroke-linecap="round"/>"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn pl(n: usize) -> Playlist {
        let mut p = Playlist::default();
        p.add(&(0..n).map(|i| format!("f{i}.mp3")).collect::<Vec<_>>());
        p
    }

    #[test]
    fn queue_plays_before_the_list_resumes() {
        let mut p = pl(3);
        p.play_index(0);
        p.sel = [2].into();
        p.queue_selected();
        assert_eq!(p.next().unwrap().path, "f2.mp3");
        assert_eq!(p.advance().unwrap().path, "f2.mp3");
        // then the list resumes after f0
        assert_eq!(p.advance().unwrap().path, "f1.mp3");
    }

    #[test]
    fn move_keeps_the_playing_file() {
        let mut p = pl(4);
        p.play_index(1);
        p.sel = [3].into();
        p.move_selected(0);
        assert_eq!(p.items[0].path, "f3.mp3");
        assert_eq!(p.now_index(), Some(2));
        assert_eq!(p.cursor, Some(2));
    }

    #[test]
    fn remove_and_repeat() {
        let mut p = pl(3);
        p.play_index(2);
        p.sel = [0].into();
        p.remove_selected();
        assert_eq!(p.now_index(), Some(1));
        assert!(p.next().is_none());
        p.repeat = true;
        assert_eq!(p.next().unwrap().path, "f1.mp3");
    }

    #[test]
    fn shift_click_selects_a_range() {
        let mut p = pl(5);
        p.click(1, false, false);
        p.click(3, false, true);
        assert_eq!(p.sel, [1, 2, 3].into());
        p.click(2, true, false);
        assert_eq!(p.sel, [1, 3].into());
    }
}

#[cfg(test)]
mod height_tests {
    use super::*;

    /// The drawer's tool buttons and close button match the panels' buttons.
    #[test]
    fn drawer_buttons_are_control_height() {
        let (mut fonts, mut icons) = (Fonts::new(), Icons::new());
        let pl = Playlist::default();
        let st = DrawState { hover: None, drop_at: None, drop_queue: false, resume: false };
        for s in [1.0f32, 1.5] {
            let (_, hits) = draw(&pl, &st, s, 360.0 * s, 600.0 * s, &mut fonts, &mut icons);
            let n = hits.iter().filter(|h| matches!(h.w, Dw::Close | Dw::Add | Dw::Shuffle | Dw::Repeat | Dw::Resume | Dw::Clear)).inspect(|h| assert!((h.r.height() - CONTROL_H * s).abs() < 0.01, "{:?} is {} at {s}x", h.w, h.r.height())).count();
            assert_eq!(n, 6);
        }
    }
}
