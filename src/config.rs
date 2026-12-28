//! Settings in `ArkVid.ini`, placed as in ArkImage:
//! 1. AppData's ArkVid.ini, when it exists, always wins (it exists after an install).
//! 2. Else ArkVid.ini beside the exe (portable), created on first run.
//! 3. A folder ArkVid cannot write to falls back to AppData.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const INI: &str = "ArkVid.ini";

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub bar_style: u8,
    pub volume: f64,
    pub opensubtitles_api_key: String,
    /// a protected key this account cannot unlock (another PC or user): kept as it was
    os_key_locked: String,
    pub sub_languages: String,
    pub export_mode: u8,  // 0 lossless, 1 smart cut
    pub export_scale: u8, // percent: 100, 66, 50, 33, 25
    /// clip export applies the colour, filter and HDR settings shown on screen
    pub export_fx: bool,
    pub repeat_playlist: bool,
    /// the window stays above other windows
    pub always_on_top: bool,
    /// Multi-instance mode: a file from Explorer or Finder opens a window of its own. Off:
    /// it plays in the window opened last (ipc.rs)
    pub multi_instance: bool,
    /// the audio output chosen with the Audio device button (mpv's name); empty: the system's
    pub audio_device: String,
    /// folders whose files all play with EZS Smooth Motion (not their subfolders)
    pub smooth_folders: Vec<String>,
    /// the FPS counter in the upper right (EZS Smooth Motion menu)
    pub smooth_fps: bool,
    /// the graphics cards EZS Smooth Motion uses, by name (empty: automatic; two: the
    /// screen's card draws, the other works out the motion)
    pub smooth_cards: Vec<String>,
    /// Multi-GPU: two cards may be chosen (off: one)
    pub smooth_multi: bool,
    /// the Mac's smooth motion engine: "ezs" (EZS-Core, the default) or "apple"
    pub smooth_engine: String,
    /// the picture-in-picture window: x, y, width, height in screen pixels
    pub pip_rect: Option<(i32, i32, u32, u32)>,
    pub resume_playback: bool,
    pub show_remaining: bool,
    pub install_offered: bool,
    /// macOS: the window was full screen at the last quit, so it opens full screen
    pub fullscreen: bool,
    /// the folder of the last saved snapshot (empty: Pictures/ArkVid)
    pub snapshot_dir: String,
    /// the folder of the last exported clip (empty: the video's own folder)
    pub export_dir: String,
    /// the look of plain subtitles (subtitle panel)
    pub sub: crate::substyle::SubStyle,
    /// the user's own filter presets (Filters panel), after the built-in ones
    pub filter_presets: Vec<crate::filters::Preset>,
    /// the presets as last saved: the ini gets these, so a save of another setting
    /// never writes a preset edit before its Save button
    presets_saved: Vec<crate::filters::Preset>,
    pub dir: PathBuf,
    /// this window's own settings when it last saved (`values`): a save writes only
    /// what differs from them, and keeps what other windows wrote
    base: std::cell::RefCell<BTreeMap<String, String>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bar_style: 0,
            volume: 100.0,
            opensubtitles_api_key: String::new(),
            os_key_locked: String::new(),
            sub_languages: "en".into(),
            export_mode: 1,
            export_scale: 100,
            export_fx: false,
            repeat_playlist: false,
            always_on_top: false,
            multi_instance: false,
            audio_device: String::new(),
            smooth_folders: Vec::new(),
            smooth_fps: false,
            smooth_cards: Vec::new(),
            smooth_multi: false,
            smooth_engine: "ezs".into(),
            pip_rect: None,
            resume_playback: true,
            show_remaining: false,
            install_offered: false,
            fullscreen: false,
            snapshot_dir: String::new(),
            export_dir: String::new(),
            sub: Default::default(),
            filter_presets: Vec::new(),
            presets_saved: Vec::new(),
            dir: PathBuf::new(),
            base: Default::default(),
        }
    }
}

mod oskey {
    include!(concat!(env!("OUT_DIR"), "/oskey.rs"));
}

/// The OpenSubtitles key built into a release (build.rs); empty in other builds. A key
/// in ArkVid.ini takes its place. The pad goes through black_box, so the optimiser
/// cannot fold the two arrays back into the plain key at build time.
pub fn builtin_opensubtitles_key() -> String {
    let pad = std::hint::black_box(oskey::PAD);
    let bytes: Vec<u8> = oskey::MIXED.iter().zip(pad).map(|(m, p)| m ^ p).collect();
    String::from_utf8(bytes).unwrap_or_default()
}

impl Config {
    /// The key to use: the user's own from ArkVid.ini, else the built-in one.
    pub fn subtitle_key(&self) -> String {
        if self.opensubtitles_api_key.is_empty() {
            builtin_opensubtitles_key()
        } else {
            self.opensubtitles_api_key.clone()
        }
    }
}

/// Encrypt `s` for this Windows account (DPAPI, CryptProtectData): only this user on
/// this PC can unlock it. Stored as "dpapi:" and hex.
#[cfg(windows)]
pub fn protect(s: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
    let mut input = CRYPT_INTEGER_BLOB { cbData: s.len() as u32, pbData: s.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        if CryptProtectData(&mut input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &mut out) == 0 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        LocalFree(out.pbData as _);
        Some(format!("dpapi:{hex}"))
    }
}

/// Unlock what `protect` stored; None when this account cannot (another PC or user).
#[cfg(windows)]
pub fn unprotect(v: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
    let hex = v.strip_prefix("dpapi:")?;
    let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    let mut input = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        if CryptUnprotectData(&mut input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &mut out) == 0 {
            return None;
        }
        let s = String::from_utf8(std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec()).ok();
        LocalFree(out.pbData as _);
        s
    }
}

/// macOS: the login Keychain holds the key; the ini holds "keychain:" and the account,
/// which names the settings folder (a sandboxed test copy keeps its own key).
#[cfg(target_os = "macos")]
pub fn protect(s: &str) -> Option<String> {
    // tests keep their own entry, apart from the user's key
    // tests use an entry of their own run, deleted after: an entry an older test build
    // made asks for the login password, and "Always Allow" never holds for a new build
    let account = if cfg!(test) { format!("opensubtitles test {}", std::process::id()) } else { format!("opensubtitles {}", roaming_dir().display()) };
    crate::mac::keychain_set(&account, s).then(|| format!("keychain:{account}"))
}

/// The key `protect` stored; None when this login's Keychain does not have it.
#[cfg(target_os = "macos")]
pub fn unprotect(v: &str) -> Option<String> {
    crate::mac::keychain_get(v.strip_prefix("keychain:")?)
}

/// Per-user settings folder: %APPDATA%\ArkVid, ~/Library/Application Support/ArkVid.
pub fn roaming_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ARKVID_APPDATA") {
        return PathBuf::from(d);
    }
    #[cfg(windows)]
    {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ArkVid")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/ArkVid")
    }
}

/// Per-user local data (unpacked DLL, shaders, fallback sidecars).
/// Tests that point ARKVID_APPDATA at a sandbox hold this while they run. Unheld, one test
/// moved the folder under another (a flaky sidecar test, 2 of 4 runs), and a test that set
/// no sandbox wrote into the user's own app folder.
#[cfg(test)]
pub fn sandbox_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn local_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ARKVID_APPDATA") {
        return PathBuf::from(d).join("local");
    }
    #[cfg(windows)]
    {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("ArkVid")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/ArkVid")
    }
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
}

/// The folder whose ArkVid.ini is used, by the rules at the top.
pub fn pick(appdata: PathBuf, exe_dir: Option<PathBuf>) -> PathBuf {
    if appdata.join(INI).exists() {
        return appdata;
    }
    let Some(e) = exe_dir else { return appdata };
    let ini = e.join(INI);
    if ini.exists() || fs::write(&ini, b"").is_ok() {
        return e;
    }
    appdata
}

impl Config {
    /// Every setting at its default, keeping the user's own subtitle key (no reset may
    /// drop it), the answered install question and the settings folder.
    pub fn restored(&self) -> Self {
        Config {
            opensubtitles_api_key: self.opensubtitles_api_key.clone(),
            os_key_locked: self.os_key_locked.clone(),
            install_offered: self.install_offered,
            dir: self.dir.clone(),
            ..Default::default()
        }
    }

    pub fn load() -> Self {
        let dir = pick(roaming_dir(), exe_dir());
        let c = Self::read(&dir);
        c.save();
        c
    }

    /// The settings in `dir`'s file as they are now.
    pub fn read(dir: &Path) -> Self {
        let mut c = Config { dir: dir.to_path_buf(), ..Default::default() };
        c.sub.version = 0;
        if let Ok(text) = fs::read_to_string(dir.join(INI)) {
            for (k, v) in parse(&text) {
                c.set(&k, &v);
            }
        }
        // an ini from before the user's defaults (0.8.5 wrote its own) takes the new ones
        if c.sub.version != crate::substyle::STYLE_VERSION {
            c.sub = Default::default();
        }
        c
    }

    /// Every setting as `key -> value`, the subtitle key in the clear (its stored form
    /// changes with each encryption).
    pub fn values(&self) -> BTreeMap<String, String> {
        let mut m = parse(&self.text(String::new()));
        m.remove("opensubtitles_key_protected");
        m.remove("opensubtitles_api_key");
        m.insert("\u{1}key".into(), format!("{}\u{1}{}", self.opensubtitles_api_key, self.os_key_locked));
        m
    }

    /// This window's own settings when it last saved.
    pub fn base_values(&self) -> BTreeMap<String, String> {
        self.base.borrow().clone()
    }

    /// Take the file's value of `keys` as this window's own, as if it had read them.
    /// (A Restore defaults Config starts with no base, so it writes every setting.)
    pub fn adopt(&mut self, disk: &Config, keys: &[&str]) {
        let d = disk.values();
        let mut base = self.base.borrow_mut();
        for k in keys {
            if let Some(v) = d.get(*k) {
                base.insert(k.to_string(), v.clone());
            }
        }
    }

    /// The presets differ from the ones last saved.
    pub fn presets_changed(&self) -> bool {
        self.filter_presets != self.presets_saved
    }

    /// The presets as they are now go into the next save.
    pub fn keep_presets(&mut self) {
        self.presets_saved = self.filter_presets.clone();
    }

    /// The user's key as stored: encrypted for this Windows account, or a locked one as it was.
    fn protected_key(&self) -> String {
        if self.opensubtitles_api_key.is_empty() {
            return self.os_key_locked.clone();
        }
        protect(&self.opensubtitles_api_key).unwrap_or_default()
    }

    fn set(&mut self, k: &str, v: &str) {
        let b = |v: &str| v == "1" || v == "true";
        match k {
            // 2 and 3 were Compact and Compact Glass (gone in 1.2.6): Panel and Glass take over
            "bar_style" => self.bar_style = crate::ui::Style::from_u8(v.parse().unwrap_or(0)).to_u8(),
            "volume" => self.volume = v.parse().unwrap_or(100.0f64).clamp(0.0, 200.0),
            // a key pasted in plain text is taken, and saved protected from now on
            "opensubtitles_api_key" if !v.is_empty() => self.opensubtitles_api_key = v.to_string(),
            "opensubtitles_key_protected" if self.opensubtitles_api_key.is_empty() => match unprotect(v) {
                Some(k) => self.opensubtitles_api_key = k,
                None => self.os_key_locked = v.to_string(),
            },
            "sub_languages" => self.sub_languages = v.to_string(),
            "export_mode" => self.export_mode = v.parse().unwrap_or(1).min(1),
            "export_scale" => {
                let s: u8 = v.parse().unwrap_or(100);
                self.export_scale = if [100, 66, 50, 33, 25].contains(&s) { s } else { 100 };
            }
            "repeat_playlist" => self.repeat_playlist = b(v),
            "always_on_top" => self.always_on_top = b(v),
            "multi_instance" => self.multi_instance = b(v),
            "audio_device" => self.audio_device = v.trim().to_string(),
            "smooth_fps" => self.smooth_fps = b(v),
            "smooth_cards" => self.smooth_cards = v.split('|').map(str::trim).filter(|f| !f.is_empty()).take(2).map(String::from).collect(),
            "smooth_multi" => self.smooth_multi = b(v),
            "smooth_engine" => self.smooth_engine = if v.trim() == "apple" { "apple" } else { "ezs" }.into(),
            "smooth_folders" => self.smooth_folders = v.split('|').map(str::trim).filter(|f| !f.is_empty()).map(String::from).collect(),
            "pip_rect" => {
                let n: Vec<i64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if n.len() == 4 && n[2] >= 160 && n[3] >= 90 {
                    self.pip_rect = Some((n[0] as i32, n[1] as i32, n[2] as u32, n[3] as u32));
                }
            }
            "resume_playback" => self.resume_playback = b(v),
            "show_remaining" => self.show_remaining = b(v),
            "install_offered" => self.install_offered = b(v),
            "fullscreen" => self.fullscreen = b(v),
            "snapshot_dir" => self.snapshot_dir = v.to_string(),
            "export_dir" => self.export_dir = v.to_string(),
            "filter_presets" => {
                self.filter_presets = crate::filters::parse_list(v);
                self.presets_saved = self.filter_presets.clone();
            }
            _ => {
                self.sub.set(k, v);
            }
        }
    }

    /// Write the settings this window changed since it last read or wrote the file;
    /// every other setting keeps the file's value, so the last change from any window
    /// wins and new windows inherit it. This window keeps its own values.
    pub fn save(&self) {
        let disk = Self::read(&self.dir);
        let (mine, d) = (self.values(), disk.values());
        let base = self.base.borrow().clone();
        let mut merged = disk;
        for (k, v) in &mine {
            if base.get(k) == Some(v) || d.get(k) == Some(v) {
                continue;
            }
            if k == "\u{1}key" {
                merged.opensubtitles_api_key = self.opensubtitles_api_key.clone();
                merged.os_key_locked = self.os_key_locked.clone();
            } else {
                merged.set(k, v);
            }
        }
        let text = merged.text(merged.protected_key());
        let path = self.dir.join(INI);
        if fs::write(&path, text.as_bytes()).is_err() {
            let d = roaming_dir();
            let _ = fs::create_dir_all(&d);
            let _ = fs::write(d.join(INI), text.as_bytes());
        }
        // the baseline is this window's own values: a later save writes only what it
        // changed after now, never an old value over another window's change
        *self.base.borrow_mut() = mine;
    }

    /// The file's text, with the subtitle key stored as `key`.
    fn text(&self, key: String) -> String {
        format!(
            "; ArkVid settings\n\
             ; 0 panel, 1 glass (Ctrl+B)\n\
             bar_style = {}\n\
             volume = {}\n\
             ; your own key from opensubtitles.com (Consumers): paste it here, and ArkVid\n\
             ; stores it encrypted for your Windows account below. Empty uses the built-in one.\n\
             opensubtitles_api_key =\n\
             opensubtitles_key_protected = {}\n\
             ; preferred subtitle languages, comma separated ISO 639-1\n\
             sub_languages = {}\n\
             ; clip export: 0 lossless keyframe cut, 1 smart cut\n\
             export_mode = {}\n\
             ; clip export size in percent: 100, 66, 50, 33, 25\n\
             export_scale = {}\n\
             repeat_playlist = {}\n\
             ; the window stays above other windows\n\
             always_on_top = {}\n\
             ; 1: each file from Explorer or Finder opens its own window; 0: the window opened last plays it\n\
             multi_instance = {}\n\
             ; the audio output (Audio device button); empty follows the system's default\n\
             audio_device = {}\n\
             ; folders whose files all play with EZS Smooth Motion, separated by |\n\
             smooth_folders = {}\n\
             ; the FPS counter in the upper right: 0 off, 1 on\n\
             smooth_fps = {}\n\
             ; the graphics cards EZS Smooth Motion uses, at most two, separated by | (empty: the discrete card)\n\
             smooth_cards = {}\n\
             ; Multi-GPU: 1 lets two graphics cards share the work, 0 uses one\n\
             smooth_multi = {}\n\
             {}; the picture-in-picture window: x, y, width, height (empty: a third of the screen)\n\
             pip_rect = {}\n\
             ; reopen each video where it was left (playlist drawer: Resume)\n\
             resume_playback = {}\n\
             ; the bar's right-hand time: 0 total, 1 remaining (click it to switch)\n\
             show_remaining = {}\n\
             install_offered = {}\n\
             ; macOS: full screen at the last quit (it opens full screen)\n\
             fullscreen = {}\n\
             ; the folder the snapshot save dialog opens in (the last one used)\n\
             snapshot_dir = {}\n\
             ; the folder the clip export dialog opens in (the last one used)\n\
             export_dir = {}\n\
             ; your filter presets, separated by ; each name|kernel|amount|radius|threshold|halo|grain\n\
             filter_presets = {}\n\
             ; plain subtitles (subtitle panel): font, size, weight 100-900, leading and\n\
             ; tracking in percent, colour, stroke, shadow opacity (percent) and spread\n\
             {}",
            self.bar_style,
            self.volume,
            key,
            self.sub_languages,
            self.export_mode,
            self.export_scale,
            self.repeat_playlist as u8,
            self.always_on_top as u8,
            self.multi_instance as u8,
            self.audio_device,
            self.smooth_folders.join("|"),
            self.smooth_fps as u8,
            self.smooth_cards.join("|"),
            self.smooth_multi as u8,
            // the engine choice exists only on the Mac; Windows' file stays as it was
            if cfg!(target_os = "macos") {
                format!("; macOS: the smooth motion engine: ezs (EZS-Core) or apple (Apple frame interpolation)\nsmooth_engine = {}\n", self.smooth_engine)
            } else {
                String::new()
            },
            self.pip_rect.map(|(x, y, w, h)| format!("{x},{y},{w},{h}")).unwrap_or_default(),
            self.resume_playback as u8,
            self.show_remaining as u8,
            self.install_offered as u8,
            self.fullscreen as u8,
            self.snapshot_dir,
            self.export_dir,
            crate::filters::format_list(&self.presets_saved),
            self.sub.ini(),
        )
    }
}

/// `key = value` lines; `;` and `#` start comments.
pub fn parse(text: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            m.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Restore puts every setting back, but never drops the user's own subtitle key.
    #[test]
    fn restore_keeps_the_users_key() {
        let mut c = Config { bar_style: 2, volume: 40.0, opensubtitles_api_key: "mine".into(), install_offered: true, ..Default::default() };
        c.sub.stroke = 5.0;
        c.sub.size_auto = false;
        let r = c.restored();
        assert_eq!((r.bar_style, r.volume, r.sub.stroke, r.sub.size_auto), (0, 100.0, 2.0, true));
        assert_eq!((r.opensubtitles_api_key.as_str(), r.install_offered), ("mine", true));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("arkvid-cfg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn appdata_wins_then_local_then_new() {
        let d = tmp("pick");
        let (a, e) = (d.join("appdata"), d.join("exe"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&e).unwrap();
        // no ini anywhere: a new local one
        assert_eq!(pick(a.clone(), Some(e.clone())), e);
        assert!(e.join(INI).exists());
        // AppData's exists (after an install): it wins
        fs::write(a.join(INI), "").unwrap();
        assert_eq!(pick(a.clone(), Some(e.clone())), a);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unwritable_folder_uses_appdata() {
        let d = tmp("ro");
        let a = d.join("appdata");
        let e = d.join("exe").join("missing");
        assert_eq!(pick(a.clone(), Some(e)), a);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn key_round_trips_encrypted() {
        let p = protect("Abc123SecretKey").unwrap();
        assert!(!p.contains("Abc123SecretKey"));
        assert_eq!(unprotect(&p).as_deref(), Some("Abc123SecretKey"));
        assert_eq!(unprotect("dpapi:00ff"), None);
        #[cfg(target_os = "macos")]
        crate::mac::keychain_delete(p.trim_start_matches("keychain:"));
    }

    #[test]
    fn parse_skips_comments() {
        let m = parse("; c\nbar_style = 2\n# x\nvolume=150\n");
        assert_eq!(m.get("bar_style").map(String::as_str), Some("2"));
        assert_eq!(m.get("volume").map(String::as_str), Some("150"));
        assert_eq!(m.len(), 2);
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    /// Two windows save different settings: the file keeps both. A window's own later
    /// change wins over the other's; a value it never touched is never written back.
    #[test]
    fn saves_keep_other_windows_changes() {
        let dir = std::env::temp_dir().join(format!("arkvid-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let a = Config::read(&dir);
        a.save();
        let mut b = Config::read(&dir);
        b.save();
        let mut a = a;
        a.volume = 55.0;
        a.save();
        b.bar_style = 1;
        b.sub.stroke = 4.0;
        b.save();
        let d = Config::read(&dir);
        assert_eq!((d.volume, d.bar_style, d.sub.stroke), (55.0, 1, 4.0));
        // b still holds volume 100 but never changed it: a later save keeps 55
        b.export_scale = 50;
        b.save();
        let d = Config::read(&dir);
        assert_eq!((d.volume, d.export_scale), (55.0, 50));
        // a sets bar style again: the newest change wins
        a.bar_style = 1;
        a.save();
        a.bar_style = 0;
        a.save();
        assert_eq!(Config::read(&dir).bar_style, 0);
        // a stored Compact (2) reads as Panel, Compact Glass (3) as Glass
        fs::write(dir.join(INI), "bar_style = 2\n").unwrap();
        assert_eq!(Config::read(&dir).bar_style, 0);
        fs::write(dir.join(INI), "bar_style = 3\n").unwrap();
        assert_eq!(Config::read(&dir).bar_style, 1);
        let _ = fs::remove_dir_all(&dir);
    }
}

