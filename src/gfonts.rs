//! Google Fonts for subtitles: the family list (cached a week), the download of one
//! family (its variable font when it has one), and a silent install for this user.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    pub name: String,
    /// the upright weights it has, 100 to 900
    pub weights: Vec<u16>,
}

const LIST_URL: &str = "https://fonts.google.com/metadata/fonts";
const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

fn cache_file() -> PathBuf {
    crate::config::local_dir().join("google-fonts.txt")
}

/// The list built into this exe, zstd-compressed (build.rs fetches it at each build).
const BUNDLED_ZST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/google-fonts.txt.zst"));

fn bundled() -> String {
    let mut out = String::new();
    if let Ok(mut d) = ruzstd::decoding::StreamingDecoder::new(BUNDLED_ZST) {
        use std::io::Read;
        let _ = d.read_to_string(&mut out);
    }
    out
}

/// The list to show now, without waiting: the local cache when there is one, else the
/// built-in list.
pub fn list_now() -> Vec<Family> {
    read_cache(&cache_file()).unwrap_or_else(|| parse_lines(&bundled()))
}

/// Fetch a fresh list into the local cache when it is over a week old. Blocking: ArkVid
/// calls it from a thread at launch, silently. Returns the new list when it fetched one.
pub fn refresh() -> Option<Vec<Family>> {
    let f = cache_file();
    let fresh = std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age < WEEK);
    if fresh {
        return None;
    }
    let v = fetch_list().ok()?;
    let text: String = v.iter().map(|f| format!("{}\t{}\n", f.name, f.weights.iter().map(u16::to_string).collect::<Vec<_>>().join(","))).collect();
    let _ = std::fs::create_dir_all(f.parent().unwrap_or(Path::new(".")));
    let _ = std::fs::write(&f, text);
    Some(v)
}

fn parse_lines(text: &str) -> Vec<Family> {
    text.lines()
        .filter_map(|l| {
            let (n, w) = l.split_once('\t')?;
            Some(Family { name: n.to_string(), weights: w.split(',').filter_map(|x| x.parse().ok()).collect() })
        })
        .collect()
}

fn read_cache(f: &Path) -> Option<Vec<Family>> {
    let v = parse_lines(&std::fs::read_to_string(f).ok()?);
    (v.len() > 500).then_some(v)
}

fn fetch_list() -> Result<Vec<Family>, String> {
    let body = ureq::get(LIST_URL).call().map_err(|_| "Can't reach Google Fonts. Check the internet connection.".to_string())?.body_mut().with_config().limit(32 << 20).read_to_string().map_err(|_| "Google Fonts sent an incomplete list.".to_string())?;
    parse_list(&body)
}

/// The metadata JSON (sometimes behind a ")]}'" guard line) to families, by name.
pub fn parse_list(body: &str) -> Result<Vec<Family>, String> {
    let start = body.find('{').ok_or("Google Fonts sent a list ArkVid can't read.")?;
    let j: serde_json::Value = serde_json::from_str(&body[start..]).map_err(|_| "Google Fonts sent a list ArkVid can't read.".to_string())?;
    let mut v: Vec<Family> = j["familyMetadataList"]
        .as_array()
        .ok_or("Google Fonts sent a list ArkVid can't read.")?
        .iter()
        .filter_map(|f| {
            let name = f["family"].as_str()?.to_string();
            let mut weights: Vec<u16> = f["fonts"].as_object()?.keys().filter_map(|k| k.parse::<u16>().ok()).collect();
            weights.sort();
            weights.dedup();
            (!weights.is_empty()).then_some(Family { name, weights })
        })
        .collect();
    v.sort_by_key(|f| f.name.to_lowercase());
    Ok(v)
}

/// Families whose name holds `q` (any case): names that start with it first. An empty
/// `q` gives every family, in name order.
pub fn search<'a>(all: &'a [Family], q: &str, max: usize) -> Vec<&'a Family> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return all.iter().take(max).collect();
    }
    let mut hits: Vec<(bool, &Family)> = all.iter().filter_map(|f| {
        let n = f.name.to_lowercase();
        n.contains(&q).then(|| (!n.starts_with(&q), f))
    }).collect();
    hits.sort_by_key(|(later, f)| (*later, f.name.len()));
    hits.into_iter().take(max).map(|(_, f)| f).collect()
}

/// The face name libass knows one weight by: Google's static fonts name weight 400 and
/// 700 after the family ("Inter", bold for 700), the others "Inter Thin" and the like.
pub fn face_name(family: &str, weight: u16) -> String {
    match weight_style(weight) {
        "Regular" | "Bold" => family.to_string(),
        s => format!("{family} {s}"),
    }
}

pub fn weight_style(weight: u16) -> &'static str {
    match weight {
        100 => "Thin",
        200 => "ExtraLight",
        300 => "Light",
        500 => "Medium",
        600 => "SemiBold",
        700 => "Bold",
        800 => "ExtraBold",
        900 => "Black",
        _ => "Regular",
    }
}

/// The file one weight of a family is kept in: "Inter-Thin.ttf".
pub fn file_name(family: &str, weight: u16) -> String {
    format!("{}-{}.ttf", family.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>(), weight_style(weight))
}

/// Download one weight of `family` (a static font: libass draws only the default weight
/// of a variable font, and one weight is the smaller download) and install it for this
/// user. Returns the installed file. Blocking: call it from a thread.
pub fn download_weight(family: &str, weight: u16) -> Result<PathBuf, String> {
    let face = face_name(family, weight);
    let url = format!("https://fonts.googleapis.com/css2?family={}:wght@{weight}", family.replace(' ', "+"));
    // an older client name gets TrueType files, one per weight
    let css = ureq::get(&url)
        .header("User-Agent", "Wget/1.21")
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(400) => format!("Google Fonts doesn't have {face}."),
            _ => format!("Can't download {face}. Check the internet connection."),
        })?
        .body_mut()
        .read_to_string()
        .map_err(|_| format!("The download of {face} stopped part way."))?;
    let ttf = css.split("url(").nth(1).and_then(|r| r.split(')').next()).ok_or(format!("Google Fonts sent no file for {face}."))?.to_string();
    let mut body = Vec::new();
    use std::io::Read;
    ureq::get(&ttf)
        .call()
        .map_err(|_| format!("Can't download {face}. Check the internet connection."))?
        .body_mut()
        .with_config()
        .limit(64 << 20)
        .reader()
        .read_to_end(&mut body)
        .map_err(|_| format!("The download of {face} stopped part way."))?;
    if body.len() < 1024 || !(body.starts_with(&[0, 1, 0, 0]) || body.starts_with(b"OTTO") || body.starts_with(b"true")) {
        return Err(format!("Google Fonts sent a file for {face} that isn't a font."));
    }
    install(&face, &file_name(family, weight), &body)
}

/// A sandboxed test copy (ARKVID_APPDATA) installs into its own folder and registers
/// nothing, so a test never adds fonts to the user's system.
fn sandbox_install(file: &str, body: &[u8]) -> Option<Result<PathBuf, String>> {
    let d = std::env::var_os("ARKVID_APPDATA")?;
    let dir = PathBuf::from(d).join("installed-fonts");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(file);
    Some(std::fs::write(&path, body).map(|_| path).map_err(|e| e.to_string()))
}

/// Write the font to this user's font folder (replacing an older copy) and register it.
#[cfg(windows)]
fn install(family: &str, file: &str, body: &[u8]) -> Result<PathBuf, String> {
    if let Some(r) = sandbox_install(file, body) {
        return r;
    }
    use windows_sys::Win32::Graphics::Gdi::{AddFontResourceW, RemoveFontResourceW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HWND_BROADCAST, WM_FONTCHANGE};
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Microsoft\\Windows\\Fonts");
    std::fs::create_dir_all(&dir).map_err(|_| "Windows didn't let ArkVid add a font.".to_string())?;
    let path = dir.join(file);
    let wide = |p: &Path| p.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    if path.exists() {
        unsafe { RemoveFontResourceW(wide(&path).as_ptr()) };
    }
    std::fs::write(&path, body).map_err(|_| format!("Windows didn't let ArkVid replace the old copy of {family}. Close apps using it and try again."))?;
    let value = format!("{family} (TrueType)");
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .create_subkey("Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts")
        .map_err(|_| "Windows didn't let ArkVid register a font.".to_string())?
        .0;
    key.set_value(&value, &path.to_string_lossy().to_string()).map_err(|_| "Windows didn't let ArkVid register a font.".to_string())?;
    unsafe {
        AddFontResourceW(wide(&path).as_ptr());
        PostMessageW(HWND_BROADCAST, WM_FONTCHANGE, 0, 0);
    }
    Ok(path)
}

#[cfg(target_os = "macos")]
fn install(family: &str, file: &str, body: &[u8]) -> Result<PathBuf, String> {
    if let Some(r) = sandbox_install(file, body) {
        return r;
    }
    let dir = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Fonts");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(file);
    std::fs::write(&path, body).map_err(|_| format!("macOS didn't let ArkVid add {family}."))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_parses_and_search_ranks_prefixes_first() {
        let body = r#")]}'
{"familyMetadataList":[{"family":"Inter Tight","fonts":{"400":{},"700":{},"400i":{}}},{"family":"Inter","fonts":{"100":{},"900":{}}},{"family":"Winter","fonts":{"400":{}}}]}"#;
        let v = parse_list(body).unwrap();
        assert_eq!(v[0], Family { name: "Inter".into(), weights: vec![100, 900] });
        assert_eq!(v[1].weights, vec![400, 700]);
        let s: Vec<&str> = search(&v, "inte", 5).iter().map(|f| f.name.as_str()).collect();
        assert_eq!(s, ["Inter", "Inter Tight", "Winter"]);
        assert_eq!(search(&v, "  ", 5).len(), 3);
        assert!(parse_lines(&bundled()).len() > 1500, "the built-in list is missing");
        assert_eq!(face_name("Inter", 100), "Inter Thin");
        assert_eq!(face_name("Inter", 700), "Inter");
        assert_eq!(file_name("Plus Jakarta Sans", 600), "PlusJakartaSans-SemiBold.ttf");
    }
}
