//! The per-video file (SPEC: Per-video file), in ArkVid's local folder, named by a hash
//! of the video's path. Never beside the video: a file an older version left there
//! moves here on the first open.

use crate::config;
use std::fs;
#[cfg(test)]
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub t: f64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Color {
    pub on: bool,
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
    pub temperature: i32,
    pub shadows: i32,
    pub mids: i32,
    pub highlights: i32,
    pub lut: String,
}

impl Default for Color {
    fn default() -> Self {
        Color {
            on: true,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: 0,
            temperature: 0,
            shadows: 0,
            mids: 0,
            highlights: 0,
            lut: String::new(),
        }
    }
}

impl Color {
    pub fn is_neutral(&self) -> bool {
        Color { on: self.on, ..Default::default() } == *self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub on: bool,
    /// the preset's name: its values follow the preset while it exists
    pub preset: String,
    pub kernel: u8,
    pub amount: u16,
    pub radius: u16,
    pub threshold: u8,
    /// halo prevention, 0-100 %
    pub halo: u8,
    /// grain smoothing, 0-100
    pub grain: u8,
}

impl Default for Filter {
    fn default() -> Self {
        // "Soften": Lanczos3, no sharpening (ArkImage's first real preset).
        Filter { on: false, preset: "Soften".into(), kernel: 4, amount: 0, radius: 100, threshold: 0, halo: 0, grain: 0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sidecar {
    pub position: f64,
    pub zoom: String,
    pub crop: String,
    pub hdr: bool,
    /// Smooth motion (2x frame generation) for this file; off unless turned on here
    pub smooth: bool,
    pub markers: Vec<Marker>,
    pub color: Color,
    pub filter: Filter,
}

impl Default for Sidecar {
    fn default() -> Self {
        Sidecar {
            position: 0.0,
            zoom: "fit".into(),
            crop: String::new(),
            hdr: false,
            smooth: false,
            markers: Vec::new(),
            color: Color::default(),
            filter: Filter::default(),
        }
    }
}

/// The file beside the video.
pub fn beside(video: &Path) -> PathBuf {
    let name = video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = video.parent().unwrap_or(Path::new("."));
    if cfg!(windows) {
        dir.join(format!("{name}.arkvid"))
    } else {
        dir.join(format!(".{name}.arkvid"))
    }
}

/// The fallback in the local app folder.
pub fn fallback(video: &Path) -> PathBuf {
    let full = video.canonicalize().unwrap_or_else(|_| video.to_path_buf());
    let mut h: u64 = 0xcbf29ce484222325; // FNV-1a
    for b in full.to_string_lossy().to_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    config::local_dir().join("sidecars").join(format!("{h:016x}.arkvid"))
}

fn fmt_f(v: f64) -> String {
    format!("{v:.3}")
}

impl Sidecar {
    pub fn to_text(&self) -> String {
        let c = &self.color;
        let f = &self.filter;
        let mut s = String::from("; ArkVid per-video settings\n");
        s += &format!("position = {}\nzoom = {}\ncrop = {}\nhdr_fixer = {}\nsmooth = {}\n", fmt_f(self.position), self.zoom, self.crop, self.hdr as u8, self.smooth as u8);
        s += &format!(
            "color_on = {}\nbrightness = {}\ncontrast = {}\nsaturation = {}\ngamma = {}\ntemperature = {}\nshadows = {}\nmids = {}\nhighlights = {}\nlut = {}\n",
            c.on as u8, c.brightness, c.contrast, c.saturation, c.gamma, c.temperature, c.shadows, c.mids, c.highlights, c.lut
        );
        s += &format!(
            "filter_on = {}\nfilter_preset = {}\nkernel = {}\namount = {}\nradius = {}\nthreshold = {}\nhalo = {}\ngrain = {}\n",
            f.on as u8, f.preset, f.kernel, f.amount, f.radius, f.threshold, f.halo, f.grain
        );
        for m in &self.markers {
            s += &format!("marker = {}|{}\n", fmt_f(m.t), m.name.replace('\n', " "));
        }
        s
    }

    pub fn from_text(text: &str) -> Self {
        let mut s = Sidecar::default();
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with(';') {
                continue;
            }
            let Some((k, v)) = l.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let i = || v.parse::<i32>().unwrap_or(0).clamp(-100, 100);
            let b = || v == "1";
            match k {
                "position" => s.position = v.parse().unwrap_or(0.0),
                "zoom" => s.zoom = v.to_string(),
                "crop" => s.crop = v.to_string(),
                // "hdr" was saved as 1 for every file while the fixer was on by default
                // (to 0.7.9): it is ignored, so those files start with the fixer off
                "hdr_fixer" => s.hdr = b(),
                "smooth" => s.smooth = b(),
                "color_on" => s.color.on = b(),
                "brightness" => s.color.brightness = i(),
                "contrast" => s.color.contrast = i(),
                "saturation" => s.color.saturation = i(),
                "gamma" => s.color.gamma = i(),
                "temperature" => s.color.temperature = i(),
                "shadows" => s.color.shadows = i(),
                "mids" => s.color.mids = i(),
                "highlights" => s.color.highlights = i(),
                "lut" => s.color.lut = v.to_string(),
                "filter_on" => s.filter.on = b(),
                "kernel" => s.filter.kernel = v.parse().unwrap_or(4).clamp(1, 21),
                "amount" => s.filter.amount = v.parse().unwrap_or(0).min(400),
                "radius" => s.filter.radius = v.parse().unwrap_or(100).clamp(30, 300),
                "threshold" => s.filter.threshold = v.parse().unwrap_or(0).min(64),
                // before 0.9.4: Clamp ringing on or off, as 100 or 0 % halo prevention
                "clamp" => s.filter.halo = if b() { 100 } else { 0 },
                "halo" => s.filter.halo = v.parse().unwrap_or(0).min(100),
                "grain" => s.filter.grain = v.parse().unwrap_or(0).min(100),
                "filter_preset" => s.filter.preset = v.to_string(),
                "marker" => {
                    let (t, name) = v.split_once('|').unwrap_or((v, ""));
                    if let Ok(t) = t.trim().parse() {
                        s.markers.push(Marker { t, name: name.to_string() });
                    }
                }
                _ => {}
            }
        }
        // a file from before preset names: the panel finds a built-in by its values
        if text.contains("kernel =") && !text.contains("filter_preset =") {
            s.filter.preset.clear();
        }
        s.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
        s
    }
}

/// Where this video's file lives: always ArkVid's own folder. Nothing goes into the
/// video's folder (the user, 2026-12-02: files beside videos litter their folders).
/// A file an older version left beside the video moves here on the first open.
pub fn locate(video: &Path) -> PathBuf {
    let f = fallback(video);
    let b = beside(video);
    if b.exists() {
        if !f.exists() {
            if let Some(d) = f.parent() {
                let _ = fs::create_dir_all(d);
            }
            let _ = fs::copy(&b, &f);
        }
        if f.exists() {
            let _ = remove_hidden(&b);
        }
    }
    f
}

/// Remove a file that may carry the hidden or read-only flag.
fn remove_hidden(p: &Path) -> std::io::Result<()> {
    if let Ok(m) = fs::metadata(p) {
        let mut perm = m.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = fs::set_permissions(p, perm);
    }
    fs::remove_file(p)
}

pub fn load(video: &Path) -> (Sidecar, PathBuf) {
    let p = locate(video);
    let s = fs::read_to_string(&p).map(|t| Sidecar::from_text(&t)).unwrap_or_default();
    (s, p)
}

/// Write `s` to this video's file in ArkVid's folder. Returns where it landed.
pub fn save(video: &Path, _path: &Path, s: &Sidecar) -> PathBuf {
    let f = fallback(video);
    if let Some(d) = f.parent() {
        let _ = fs::create_dir_all(d);
    }
    let _ = fs::write(&f, s.to_text().as_bytes());
    f
}

/// Windows refuses CREATE_ALWAYS on a hidden file, so an existing file is
/// truncated in place; a new one is created, then marked hidden.
#[cfg(test)]
fn write_hidden(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if path.exists() {
        let mut f = fs::OpenOptions::new().write(true).truncate(true).open(path)?;
        f.write_all(bytes)?;
        return Ok(());
    }
    fs::write(path, bytes)?;
    #[cfg(windows)]
    hide(path);
    Ok(())
}

#[cfg(all(windows, test))]
fn hide(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_HIDDEN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_saved_under_the_old_default_is_ignored() {
        assert!(!Sidecar::from_text("hdr = 1\n").hdr);
        let mut s = Sidecar::default();
        s.hdr = true;
        assert!(Sidecar::from_text(&s.to_text()).hdr);
        assert!(!Sidecar::default().hdr);
    }

    /// A file from before presets: Clamp ringing becomes 100 % halo, and no preset name
    /// lets the panel find the built-in by its values.
    #[test]
    fn old_filter_lines_carry_over() {
        let s = Sidecar::from_text("filter_on = 1\nkernel = 4\namount = 60\nradius = 100\nthreshold = 0\nclamp = 1\n");
        assert_eq!((s.filter.halo, s.filter.preset.as_str()), (100, ""));
        let s = Sidecar::from_text("kernel = 4\namount = 60\nradius = 100\nthreshold = 0\nclamp = 0\n");
        assert_eq!(crate::filters::index_of(&[], &s.filter), Some(2));
    }

    #[test]
    fn round_trip() {
        let mut s = Sidecar::default();
        s.position = 12.5;
        s.zoom = "fill".into();
        s.crop = "1920x800+0+140".into();
        s.color.temperature = -30;
        s.color.lut = "C:/x y/a.cube".into();
        s.filter.kernel = 18;
        s.markers = vec![Marker { t: 3.0, name: "intro".into() }, Marker { t: 1.0, name: String::new() }];
        let back = Sidecar::from_text(&s.to_text());
        let mut want = s.clone();
        want.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
        assert_eq!(back, want);
    }

    #[test]
    fn hidden_file_rewrites() {
        // ArkVid's own folder in a sandbox: never the user's
        let _sandbox = crate::config::sandbox_lock();
        let d = std::env::temp_dir().join(format!("arkvid-side-{}", std::process::id()));
        std::env::set_var("ARKVID_APPDATA", d.join("appdata"));
        let d = d.join("videos");
        let _ = fs::create_dir_all(&d);
        let v = d.join("clip.mp4");
        fs::write(&v, b"x").unwrap();
        // an old hidden file beside the video moves to ArkVid's folder on open
        let p = beside(&v);
        let mut s = Sidecar::default();
        s.position = 42.0;
        write_hidden(&p, s.to_text().as_bytes()).unwrap();
        let (got, at) = load(&v);
        assert_eq!((got.position, at.clone()), (42.0, fallback(&v)));
        assert!(!p.exists(), "the old file stays beside the video");
        // saves never write into the video's folder
        s.position = 7.0;
        assert_eq!(save(&v, &p, &s), fallback(&v));
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "files beside the video");
        assert_eq!(load(&v).0.position, 7.0);
        let _ = fs::remove_dir_all(d.parent().unwrap());
    }
}
