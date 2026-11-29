//! The look of plain subtitles (SRT and the like; styled .ass files keep their own):
//! font, size, weight, leading, tracking, colour, stroke and shadow. Kept in ArkVid.ini
//! and sent to mpv as options.

#[derive(Clone, Debug, PartialEq)]
pub struct SubStyle {
    pub font: String,
    /// mpv's sub-font-size: scaled pixels at a 720 px tall video (mpv's default 38)
    pub size: f32,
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
    /// drop shadow offset in scaled pixels
    pub shadow_spread: f32,
}

impl Default for SubStyle {
    /// The look the user chose on 2026-11-27: Plus Jakarta Sans Regular in white, a thin
    /// soft outline and a slight drop shadow.
    fn default() -> Self {
        SubStyle {
            font: "Plus Jakarta Sans".into(),
            size: 38.0,
            weight: 400,
            leading: 100.0,
            tracking: 0.0,
            color: 0xFFFFFF,
            stroke: 1.6,
            shadow_opacity: 45.0,
            shadow_spread: 1.6,
        }
    }
}

pub const SIZE: (f32, f32) = (12.0, 120.0);
pub const LEADING: (f32, f32) = (50.0, 300.0);
pub const TRACKING: (f32, f32) = (-20.0, 100.0);
pub const STROKE: (f32, f32) = (0.0, 6.0);
pub const SHADOW_SPREAD: (f32, f32) = (0.0, 6.0);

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
            ("sub-line-spacing", fmt(self.size * (self.leading - 100.0) / 100.0)),
            ("sub-spacing", fmt(self.size * self.tracking / 100.0)),
            ("sub-color", format!("#FF{:06X}", self.color & 0xFFFFFF)),
            ("sub-border-size", fmt(self.stroke)),
            ("sub-shadow-offset", fmt(self.shadow_spread)),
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
            "sub_font = {}\nsub_size = {}\nsub_weight = {}\nsub_leading = {}\nsub_tracking = {}\nsub_color = {}\nsub_stroke = {}\nsub_shadow_opacity = {}\nsub_shadow_spread = {}\n",
            self.font,
            fmt(self.size),
            self.weight,
            fmt(self.leading),
            fmt(self.tracking),
            self.hex(),
            fmt(self.stroke),
            fmt(self.shadow_opacity),
            fmt(self.shadow_spread)
        )
    }

    /// One ini key; false when the key is not a subtitle style key.
    pub fn set(&mut self, k: &str, v: &str) -> bool {
        let n = |v: &str, (lo, hi): (f32, f32), d: f32| v.parse::<f32>().map(|x| x.clamp(lo, hi)).unwrap_or(d);
        let d = SubStyle::default();
        match k {
            "sub_font" => self.font = if v.trim().is_empty() { d.font } else { v.trim().to_string() },
            "sub_size" => self.size = n(v, SIZE, d.size),
            "sub_weight" => self.weight = v.parse::<u16>().map(|w| w.clamp(100, 900)).unwrap_or(d.weight),
            "sub_leading" => self.leading = n(v, LEADING, d.leading),
            "sub_tracking" => self.tracking = n(v, TRACKING, d.tracking),
            "sub_color" => self.color = SubStyle::parse_hex(v).unwrap_or(d.color),
            "sub_stroke" => self.stroke = n(v, STROKE, d.stroke),
            "sub_shadow_opacity" => self.shadow_opacity = n(v, (0.0, 100.0), d.shadow_opacity),
            "sub_shadow_spread" => self.shadow_spread = n(v, SHADOW_SPREAD, d.shadow_spread),
            _ => return false,
        }
        true
    }
}

/// A number without trailing zeros: 1.6, 38, -2.5.
pub fn fmt(v: f32) -> String {
    let s = format!("{:.2}", v);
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
        let mut s = SubStyle { font: "Inter".into(), size: 44.0, weight: 600, leading: 120.0, tracking: 5.0, color: 0xFFC181, stroke: 2.0, shadow_opacity: 80.0, shadow_spread: 3.0 };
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
        let s = SubStyle { leading: 150.0, tracking: 10.0, ..Default::default() };
        let o: std::collections::HashMap<_, _> = s.mpv_options().into_iter().collect();
        assert_eq!(o["sub-line-spacing"], "19");
        assert_eq!(o["sub-spacing"], "3.8");
        assert_eq!(o["sub-color"], "#FFFFFFFF");
        assert_eq!(o["sub-back-color"], "#73000000");
        assert_eq!(o["sub-font"], "Plus Jakarta Sans");
        assert!(!o.contains_key("sub-ass-style-overrides"));
        let thin = SubStyle { font: "Inter".into(), weight: 100, ..Default::default() };
        let o: std::collections::HashMap<_, _> = thin.mpv_options().into_iter().collect();
        assert_eq!((o["sub-font"].as_str(), o["sub-bold"].as_str()), ("Inter Thin", "no"));
    }
}
