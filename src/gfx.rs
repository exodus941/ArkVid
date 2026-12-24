//! Drawing primitives shared by the bar, the panels and the drawer.
//! Sizes are physical px; callers multiply design px by the scale.

use resvg::tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Rect, Transform};
use std::collections::HashMap;

// Tokens, from ArkImage's dark palette.
pub const PANEL: u32 = 0x141925;
pub const PANEL2: u32 = 0x1C2230;
pub const LINE: u32 = 0x2A3142;
/// Height of every button and field, so they line up side by side (the user's rule).
pub const CONTROL_H: f32 = 32.0;
pub const S100: u32 = 0xF1F5F9;
pub const S300: u32 = 0xCBD5E1;
pub const S400: u32 = 0x94A3B8;
pub const S500: u32 = 0x64748B;
pub const S600: u32 = 0x475569;
pub const ACCENT: u32 = 0x00B2EB;
pub const ACCENT_FILL: u32 = 0x0080C5;
pub const ROSE: u32 = 0xFB7185;

pub fn rgb(c: u32, a: f32) -> Color {
    Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, (a * 255.0).round() as u8)
}

pub fn paint(c: u32, a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(rgb(c, a));
    p.anti_alias = true;
    p
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_xywh(x, y, w.max(0.01), h.max(0.01)).unwrap()
}

pub fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.left() && x < r.right() && y >= r.top() && y < r.bottom()
}

/// Fill `r` snapped to whole pixels, without anti-aliasing: crisp edges, and
/// tiny-skia's anti-aliased hairline path asserts on thin rects.
pub fn fill(pm: &mut Pixmap, r: Rect, p: &Paint) {
    let (l, t) = (r.left().round(), r.top().round());
    let (rr, b) = (r.right().round().max(l + 1.0), r.bottom().round().max(t + 1.0));
    if let Some(snapped) = Rect::from_ltrb(l, t, rr, b) {
        let mut p = p.clone();
        p.anti_alias = false;
        pm.fill_rect(snapped, &p, Transform::identity(), None);
    }
}

pub fn rrect(pm: &mut Pixmap, r: Rect, rad: f32, p: &Paint) {
    if r.width() < 0.5 || r.height() < 0.5 {
        return;
    }
    let rad = rad.min(r.width() / 2.0).min(r.height() / 2.0);
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    let k = 0.4477 * rad; // cubic circle approximation: (1 - 0.5523) * rad
    let mut pb = PathBuilder::new();
    pb.move_to(l + rad, t);
    pb.line_to(rt - rad, t);
    pb.cubic_to(rt - k, t, rt, t + k, rt, t + rad);
    pb.line_to(rt, b - rad);
    pb.cubic_to(rt, b - k, rt - k, b, rt - rad, b);
    pb.line_to(l + rad, b);
    pb.cubic_to(l + k, b, l, b - k, l, b - rad);
    pb.line_to(l, t + rad);
    pb.cubic_to(l, t + k, l + k, t, l + rad, t);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, p, FillRule::Winding, Transform::identity(), None);
    }
}

/// A rounded outline of width `w`.
pub fn rstroke(pm: &mut Pixmap, r: Rect, rad: f32, w: f32, c: u32, bg: u32) {
    rrect(pm, r, rad, &paint(c, 1.0));
    let inner = rect(r.left() + w, r.top() + w, r.width() - 2.0 * w, r.height() - 2.0 * w);
    rrect(pm, inner, (rad - w).max(0.0), &paint(bg, 1.0));
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Ui,
    Medium,
    Mono,
    /// Rajdhani SemiBold: the FPS counter (the user's pick)
    Counter,
}

pub struct Fonts {
    ui: fontdue::Font,
    medium: fontdue::Font,
    mono: fontdue::Font,
    counter: fontdue::Font,
    cache: HashMap<(char, u32, Face), (fontdue::Metrics, Vec<u8>)>,
}

impl Fonts {
    pub fn new() -> Self {
        let load = |b: &[u8]| fontdue::Font::from_bytes(b, fontdue::FontSettings::default()).unwrap();
        Fonts {
            ui: load(include_bytes!("../assets/fonts/Geist-Regular.ttf")),
            medium: load(include_bytes!("../assets/fonts/Geist-Medium.ttf")),
            mono: load(include_bytes!("../assets/fonts/GeistMono-Regular.ttf")),
            counter: load(include_bytes!("../assets/fonts/Rajdhani-SemiBold.ttf")),
            cache: HashMap::new(),
        }
    }

    fn font(&self, f: Face) -> &fontdue::Font {
        match f {
            Face::Ui => &self.ui,
            Face::Medium => &self.medium,
            Face::Mono => &self.mono,
            Face::Counter => &self.counter,
        }
    }

    pub fn width(&self, s: &str, px: f32, f: Face) -> f32 {
        s.chars().map(|c| self.font(f).metrics(c, px).advance_width).sum()
    }

    /// Baseline to the top of a capital H, in px: measured from the glyph, per font and size.
    pub fn cap_height(&self, px: f32, f: Face) -> f32 {
        let m = self.font(f).metrics('H', px);
        m.height as f32 + m.ymin as f32
    }

    /// Cut `s` with an ellipsis so it fits in `max` px.
    pub fn fit(&self, s: &str, px: f32, f: Face, max: f32) -> String {
        if self.width(s, px, f) <= max {
            return s.to_string();
        }
        let ell = self.width("\u{2026}", px, f);
        let mut out = String::new();
        let mut w = 0.0;
        for c in s.chars() {
            let cw = self.font(f).metrics(c, px).advance_width;
            if w + cw + ell > max {
                break;
            }
            w += cw;
            out.push(c);
        }
        out.push('\u{2026}');
        out
    }

    /// Draw `s` with its baseline at `base`. Returns the advance.
    pub fn draw(&mut self, pm: &mut Pixmap, s: &str, px: f32, f: Face, x: f32, base: f32, color: u32) -> f32 {
        let mut pen = x.round();
        let base = base.round();
        let w = pm.width() as i32;
        let h = pm.height() as i32;
        let (cr, cg, cb) = ((color >> 16) & 0xFF, (color >> 8) & 0xFF, color & 0xFF);
        for c in s.chars() {
            let key = (c, (px * 64.0) as u32, f);
            if !self.cache.contains_key(&key) {
                let g = self.font(f).rasterize(c, px);
                self.cache.insert(key, g);
            }
            let (m, cov) = &self.cache[&key];
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (base - m.height as f32 - m.ymin as f32).round() as i32;
            let pixels = pm.pixels_mut();
            for yy in 0..m.height as i32 {
                for xx in 0..m.width as i32 {
                    let (px_, py_) = (gx + xx, gy + yy);
                    if px_ < 0 || py_ < 0 || px_ >= w || py_ >= h {
                        continue;
                    }
                    let a = cov[(yy * m.width as i32 + xx) as usize] as u32;
                    if a == 0 {
                        continue;
                    }
                    let d = &mut pixels[(py_ * w + px_) as usize];
                    let inv = 255 - a;
                    let blend = |s: u32, dv: u8| ((s * a + dv as u32 * inv) / 255) as u8;
                    *d = PremultipliedColorU8::from_rgba(
                        blend(cr, d.red()),
                        blend(cg, d.green()),
                        blend(cb, d.blue()),
                        ((a * 255 + d.alpha() as u32 * inv) / 255) as u8,
                    )
                    .unwrap_or(*d);
                }
            }
            pen += m.advance_width;
        }
        pen - x
    }
}

/// SVG icons in a 24 px box, coloured on demand and cached.
pub struct Icons {
    cache: HashMap<(String, u32, u32), Pixmap>,
    opt: resvg::usvg::Options<'static>,
}

impl Icons {
    pub fn new() -> Self {
        // no fonts: every icon is paths. Loading the system's fonts here read each font
        // file on the PC at every start.
        Icons { cache: HashMap::new(), opt: resvg::usvg::Options::default() }
    }

    /// `body` uses the literal colour "C".
    pub fn get(&mut self, body: &str, color: u32, size: f32) -> Pixmap {
        let key = (body.to_string(), color, (size * 16.0) as u32);
        if let Some(p) = self.cache.get(&key) {
            return p.clone();
        }
        let body = body.replace("\"C\"", &format!("\"#{color:06X}\""));
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">{body}</svg>"#);
        let n = size.round().max(1.0) as u32;
        let mut pm = Pixmap::new(n, n).unwrap();
        if let Ok(tree) = resvg::usvg::Tree::from_str(&svg, &self.opt) {
            let s = size / 24.0;
            resvg::render(&tree, Transform::from_scale(s, s), &mut pm.as_mut());
        }
        self.cache.insert(key, pm.clone());
        pm
    }

    pub fn draw(&mut self, pm: &mut Pixmap, body: &str, color: u32, size: f32, cx: f32, cy: f32) {
        let ic = self.get(body, color, size);
        let x = (cx - ic.width() as f32 / 2.0).round() as i32;
        let y = (cy - ic.height() as f32 / 2.0).round() as i32;
        pm.draw_pixmap(x, y, ic.as_ref(), &Default::default(), Transform::identity(), None);
    }
}

pub fn fmt_time(t: f64) -> String {
    let s = t.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Short time for lists: m:ss or h:mm:ss.
pub fn fmt_short(t: f64) -> String {
    let s = t.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Colour `a` blended toward `b` by `t` (0..1).
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |sh: u32| {
        let (x, y) = (((a >> sh) & 0xFF) as f32, ((b >> sh) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << sh
    };
    ch(16) | ch(8) | ch(0)
}

/// Every hover change animates over this time (SPEC: 250 ms).
pub const HOVER_ANIM: f32 = 0.25;

/// Hover amounts (0..1) per target: the new target rises and the old one falls over
/// HOVER_ANIM, each from where it was.
#[derive(Clone)]
pub struct Fades<K: PartialEq + Copy> {
    items: Vec<(K, f32, f32, std::time::Instant)>,
    cur: Option<K>,
}

impl<K: PartialEq + Copy> Default for Fades<K> {
    fn default() -> Self {
        Fades { items: Vec::new(), cur: None }
    }
}

impl<K: PartialEq + Copy> Fades<K> {
    fn at(from: f32, to: f32, t0: std::time::Instant, now: std::time::Instant) -> f32 {
        let k = ((now - t0).as_secs_f32() / HOVER_ANIM).min(1.0);
        let e = 1.0 - (1.0 - k) * (1.0 - k);
        from + (to - from) * e
    }
    /// Follow `hover`: true when it changed or is still moving (redraw).
    pub fn follow(&mut self, hover: Option<K>) -> bool {
        if hover != self.cur {
            self.set(hover);
            return true;
        }
        self.moving()
    }
    /// The hover moved to `hover`.
    pub fn set(&mut self, hover: Option<K>) {
        self.cur = hover;
        let now = std::time::Instant::now();
        for it in self.items.iter_mut() {
            let to = if Some(it.0) == hover { 1.0 } else { 0.0 };
            if to != it.2 {
                *it = (it.0, Self::at(it.1, it.2, it.3, now), to, now);
            }
        }
        if let Some(h) = hover {
            if !self.items.iter().any(|i| i.0 == h) {
                self.items.push((h, 0.0, 1.0, now));
            }
        }
        self.items.retain(|i| i.2 > 0.0 || Self::at(i.1, i.2, i.3, now) > 0.0);
    }
    pub fn amount(&self, k: K) -> f32 {
        let now = std::time::Instant::now();
        self.items.iter().find(|i| i.0 == k).map(|i| Self::at(i.1, i.2, i.3, now)).unwrap_or(0.0)
    }
    /// Some hover is still moving.
    pub fn moving(&self) -> bool {
        let now = std::time::Instant::now();
        self.items.iter().any(|i| (now - i.3).as_secs_f32() < HOVER_ANIM)
    }
    pub fn now(&self) -> Vec<(K, f32)> {
        self.items.iter().map(|i| (i.0, self.amount(i.0))).collect()
    }
}

