//! The look of plain subtitles (SRT and the like; styled .ass files keep their own):
//! font, size, weight, leading, tracking, colour, stroke and shadow. Kept in ArkVid.ini
//! and sent to mpv as options.

#[derive(Clone, Debug, PartialEq)]
pub struct SubStyle {
    pub font: String,
    /// mpv's sub-font-size: scaled pixels at a 720 px tall video (mpv's default 38)
    pub size: f32,
    /// the size follows the screen height (`default_size`) until the user sets one
    pub size_auto: bool,
    /// CSS weight, 100 to 900
    pub weight: u16,
    /// line height in percent of the font's own (100 = the font's)
    pub leading: f32,
    /// letter spacing in percent of the font size
    pub tracking: f32,
    /// RGB, no alpha
    pub color: u32,
    /// outline width in scaled pixels
    pub stroke: f32,
    /// drop shadow opacity, 0 to 100
    pub shadow_opacity: f32,
    /// drop shadow blur radius in scaled pixels (libass blurs the outline with it)
    pub shadow_spread: f32,
    /// drop shadow distance in scaled pixels
    pub shadow_distance: f32,
    /// plain subtitles lose their own tags (colour, bold, italic) so this look applies
    pub override_srt: bool,
    /// screen pixels up (positive) or down from mpv's place for subtitles
    pub elevation: f32,
    /// STYLE_VERSION when read from an ini that has it; older inis get the new defaults
    pub version: u8,
}

/// 0.8.5 wrote its defaults into every ArkVid.ini; version 2 (the user's defaults of
/// 2026-11-29) replaces them once.
pub const STYLE_VERSION: u8 = 2;

/// The default size for a screen `h` px tall: 32 at 1080, 40 at 1440, 48 at 2160 (the
/// user's values), straight lines between and beyond, rounded to the nearest 4.
pub fn default_size(h: f32) -> f32 {
    let pts = [(1080.0, 32.0), (1440.0, 40.0), (2160.0, 48.0)];
    let (a, b) = if h <= pts[1].0 { (pts[0], pts[1]) } else { (pts[1], pts[2]) };
    let v = a.1 + (h - a.0) * (b.1 - a.1) / (b.0 - a.0);
    ((v / 4.0).round() * 4.0).clamp(SIZE.0, SIZE.1)
}

impl Default for SubStyle {
    /// The look the user set on 2026-11-29: Figtree Regular in white, a 2 px stroke and a
    /// faint shadow; the size from the screen height.
    fn default() -> Self {
        SubStyle {
            font: "Figtree".into(),
            size: default_size(1080.0),
            size_auto: true,
            weight: 400,
            leading: 100.0,
            tracking: 0.0,
            color: 0xFFFFFF,
            stroke: 2.0,
            shadow_opacity: 13.0,
            shadow_spread: 0.5,
            shadow_distance: 1.6,
            override_srt: false,
            elevation: 0.0,
            version: STYLE_VERSION,
        }
    }
}

pub const SIZE: (f32, f32) = (12.0, 120.0);
pub const LEADING: (f32, f32) = (50.0, 300.0);
pub const TRACKING: (f32, f32) = (-20.0, 100.0);
pub const STROKE: (f32, f32) = (0.0, 6.0);
pub const SHADOW_SPREAD: (f32, f32) = (0.0, 6.0);
pub const ELEVATION: (f32, f32) = (-512.0, 512.0);
pub const SHADOW_DISTANCE: (f32, f32) = (0.0, 10.0);

/// mpv's sub-pos for `elevation` screen px on a video area `h` px tall: 100 is mpv's own
/// place, each percent is 1% of the height, 0 the top and 150 the most it allows below.
pub fn sub_pos(elevation: f32, h: f32) -> String {
    if h <= 0.0 {
        return "100".into();
    }
    fmt_n((100.0 - elevation / h * 100.0).clamp(0.0, 150.0), 3)
}

impl SubStyle {
    /// The mpv options for this look.
    pub fn mpv_options(&self) -> Vec<(&'static str, String)> {
        let shadow_a = ((self.shadow_opacity / 100.0).clamp(0.0, 1.0) * 255.0).round() as u32;
        vec![
            // one weight is one static face ("Inter Thin"); 700 is the family in bold.
            // A style override would also restyle .ass files.
            ("sub-font", crate::gfonts::face_name(&self.font, self.weight)),
            ("sub-font-size", fmt(self.size)),
            ("sub-bold", if self.weight == 700 { "yes" } else { "no" }.into()),
            ("sub-line-spacing", fmt_n(self.size * (self.leading - 100.0) / 100.0, 4)),
            ("sub-spacing", fmt_n(self.size * self.tracking / 100.0, 4)),
            ("sub-color", format!("#FF{:06X}", self.color & 0xFFFFFF)),
            ("sub-border-size", fmt(self.stroke)),
            ("sub-shadow-offset", fmt(self.shadow_distance)),
            ("sub-blur", fmt(self.shadow_spread)),
            ("sub-back-color", format!("#{shadow_a:02X}000000")),
            ("sub-shadow-color", format!("#{shadow_a:02X}000000")),
        ]
    }

    pub fn hex(&self) -> String {
        format!("#{:06X}", self.color & 0xFFFFFF)
    }

    /// Read "#RRGGBB", "RRGGBB" or "#RGB".
    pub fn parse_hex(t: &str) -> Option<u32> {
        let t = t.trim().trim_start_matches('#');
        let t: String = if t.len() == 3 { t.chars().flat_map(|c| [c, c]).collect() } else { t.to_string() };
        if t.len() != 6 {
            return None;
        }
        u32::from_str_radix(&t, 16).ok()
    }

    pub fn ini(&self) -> String {
        format!(
            "sub_style_version = {}\nsub_font = {}\nsub_size = {}\nsub_weight = {}\nsub_leading = {}\nsub_tracking = {}\nsub_color = {}\nsub_stroke = {}\nsub_shadow_opacity = {}\nsub_shadow_blur = {}\nsub_shadow_distance = {}\nsub_override_srt = {}\nsub_elevation = {}\n",
            STYLE_VERSION,
            self.font,
            if self.size_auto { "auto".to_string() } else { fmt(self.size) },
            self.weight,
            fmt_n(self.leading, 4),
            fmt_n(self.tracking, 4),
            self.hex(),
            fmt(self.stroke),
            fmt(self.shadow_opacity),
            fmt(self.shadow_spread),
            fmt(self.shadow_distance),
            self.override_srt as u8,
            fmt(self.elevation)
        )
    }

    /// One ini key; false when the key is not a subtitle style key.
    pub fn set(&mut self, k: &str, v: &str) -> bool {
        let n = |v: &str, (lo, hi): (f32, f32), d: f32| v.parse::<f32>().map(|x| x.clamp(lo, hi)).unwrap_or(d);
        let d = SubStyle::default();
        match k {
            "sub_font" => self.font = if v.trim().is_empty() { d.font } else { v.trim().to_string() },
            "sub_style_version" => self.version = v.parse().unwrap_or(0),
            "sub_size" if v.trim() == "auto" => self.size_auto = true,
            "sub_size" => {
                self.size = n(v, SIZE, d.size);
                self.size_auto = false;
            }
            "sub_weight" => self.weight = v.parse::<u16>().map(|w| w.clamp(100, 900)).unwrap_or(d.weight),
            "sub_leading" => self.leading = n(v, LEADING, d.leading),
            "sub_tracking" => self.tracking = n(v, TRACKING, d.tracking),
            "sub_color" => self.color = SubStyle::parse_hex(v).unwrap_or(d.color),
            "sub_stroke" => self.stroke = n(v, STROKE, d.stroke),
            "sub_shadow_opacity" => self.shadow_opacity = n(v, (0.0, 100.0), d.shadow_opacity),
            // the blur radius; 0.8.5's sub_shadow_spread was the distance and is dropped
            "sub_shadow_blur" => self.shadow_spread = n(v, SHADOW_SPREAD, d.shadow_spread),
            "sub_shadow_distance" => self.shadow_distance = n(v, SHADOW_DISTANCE, d.shadow_distance),
            "sub_override_srt" => self.override_srt = v == "1" || v == "true",
            "sub_elevation" => self.elevation = n(v, ELEVATION, d.elevation).round(),
            _ => return false,
        }
        true
    }
}

/// A number without trailing zeros: 1.6, 38, -2.5.
pub fn fmt(v: f32) -> String {
    fmt_n(v, 2)
}

/// The same with up to `n` decimals (leading and tracking keep 4).
pub fn fmt_n(v: f32, n: usize) -> String {
    let s = format!("{:.*}", n, v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// RGB to hue (0..360), saturation and brightness (0..100).
pub fn to_hsb(c: u32) -> (f32, f32, f32) {
    let (r, g, b) = (((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s * 100.0, max * 100.0)
}

pub fn from_hsb(h: f32, s: f32, v: f32) -> u32 {
    let (s, v) = ((s / 100.0).clamp(0.0, 1.0), (v / 100.0).clamp(0.0, 1.0));
    let h = h.rem_euclid(360.0);
    let f = |n: f32| {
        let k = (n + h / 60.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    let to = |x: f32| (x * 255.0).round() as u32;
    (to(f(5.0)) << 16) | (to(f(3.0)) << 8) | to(f(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsb_round_trips() {
        for c in [0xFFFFFF, 0x000000, 0xFF4040, 0x308FBF, 0xFFC181, 0x12AB34] {
            let (h, s, v) = to_hsb(c);
            assert_eq!(from_hsb(h, s, v), c, "{c:06X} -> {h} {s} {v}");
        }
        assert_eq!(from_hsb(0.0, 75.0, 100.0), 0xFF4040);
    }

    #[test]
    fn ini_round_trips_and_clamps() {
        let mut s = SubStyle { font: "Inter".into(), size: 44.0, size_auto: false, version: STYLE_VERSION, weight: 600, leading: 120.0, tracking: 5.0, color: 0xFFC181, stroke: 2.0, shadow_opacity: 80.0, shadow_spread: 3.0, shadow_distance: 2.5, override_srt: true, elevation: -40.0 };
        let mut t = SubStyle::default();
        for line in s.ini().lines() {
            let (k, v) = line.split_once(" = ").unwrap();
            assert!(t.set(k, v));
        }
        assert_eq!(s, t);
        s.set("sub_size", "999");
        assert_eq!(s.size, SIZE.1);
        s.set("sub_color", "nonsense");
        assert_eq!(s.color, 0xFFFFFF);
        assert!(!s.set("volume", "5"));
    }

    #[test]
    fn mpv_options_carry_the_style() {
        assert_eq!([default_size(1080.0), default_size(1440.0), default_size(2160.0), default_size(1200.0), default_size(1600.0), default_size(720.0)], [32.0, 40.0, 48.0, 36.0, 40.0, 24.0]);
        let s = SubStyle { leading: 150.0, tracking: 10.0, size: 38.0, ..Default::default() };
        let o: std::collections::HashMap<_, _> = s.mpv_options().into_iter().collect();
        assert_eq!(o["sub-line-spacing"], "19");
        assert_eq!(o["sub-spacing"], "3.8");
        assert_eq!(sub_pos(0.0, 1080.0), "100");
        assert_eq!(sub_pos(108.0, 1080.0), "90");
        assert_eq!(sub_pos(-512.0, 720.0), "150");
        assert_eq!(sub_pos(512.0, 0.0), "100");
        let fine = SubStyle { tracking: 1.2345, size: 38.0, ..Default::default() };
        assert!(fine.ini().contains("sub_tracking = 1.2345"));
        let o: std::collections::HashMap<_, _> = fine.mpv_options().into_iter().collect();
        assert_eq!(o["sub-spacing"], "0.4691");
        assert_eq!(o["sub-color"], "#FFFFFFFF");
        assert_eq!(o["sub-back-color"], "#21000000");
        assert_eq!((o["sub-blur"].as_str(), o["sub-shadow-offset"].as_str()), ("0.5", "1.6"));
        assert_eq!(o["sub-font"], "Figtree");
        assert!(!o.contains_key("sub-ass-style-overrides"));
        let thin = SubStyle { font: "Inter".into(), weight: 100, ..Default::default() };
        let o: std::collections::HashMap<_, _> = thin.mpv_options().into_iter().collect();
        assert_eq!((o["sub-font"].as_str(), o["sub-bold"].as_str()), ("Inter Thin", "no"));
    }
}
