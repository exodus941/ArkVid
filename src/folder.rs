//! Previous / Next for a single opened file (SPEC: Previous and next video).
//!
//! - Episodes: when the file's name carries an episode number (S02E03, 2x03,
//!   "Episode 3", "Show - 03") and other files in its folder carry the same show
//!   name, the order is by season, then episode. E01 comes before E02, never E10.
//! - Otherwise every media file in the folder, in the order Explorer shows that
//!   folder (its saved sort column and direction). Without a saved sort: by name,
//!   as Explorer compares names (2 before 10); the Downloads folder by date
//!   modified, newest first, as Explorer does.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Episodes,
    Folder,
}

/// Explorer's sort columns that ArkVid follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Col {
    Name,
    Size,
    Modified,
    Created,
    Type,
}

/// Season and episode from a file name, with the show name before them
/// (lowercase letters and digits only).
pub fn episode(name: &str) -> Option<(String, u32, u32)> {
    let stem = Path::new(name).file_stem()?.to_string_lossy().into_owned();
    let s = stem.to_ascii_lowercase();
    let b = s.as_bytes();
    let num = |i: usize, max: usize| -> Option<(u32, usize)> {
        let n = b[i..].iter().take(max).take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return None;
        }
        Some((s[i..i + n].parse().ok()?, i + n))
    };
    let boundary = |i: usize| i == 0 || !b[i - 1].is_ascii_alphanumeric();
    let after_ok = |i: usize| i >= b.len() || !b[i].is_ascii_digit();
    let show = |end: usize| s[..end].chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
    for i in 0..b.len() {
        // S02E03, s2e3, S02.E03, S02 E03
        if b[i] == b's' && boundary(i) {
            if let Some((se, j)) = num(i + 1, 2) {
                let mut k = j;
                while k < b.len() && matches!(b[k], b'.' | b' ' | b'_' | b'-') {
                    k += 1;
                }
                if k < b.len() && b[k] == b'e' {
                    if let Some((ep, l)) = num(k + 1, 4) {
                        if after_ok(l) {
                            return Some((show(i), se, ep));
                        }
                    }
                }
            }
        }
        // 2x03
        if b[i].is_ascii_digit() && boundary(i) {
            if let Some((se, j)) = num(i, 2) {
                if j < b.len() && b[j] == b'x' {
                    if let Some((ep, l)) = num(j + 1, 3) {
                        if l - (j + 1) >= 2 && after_ok(l) {
                            return Some((show(i), se, ep));
                        }
                    }
                }
            }
        }
    }
    // "Episode 3", "Ep 03", "Ep.03"
    for key in ["episode", "ep"] {
        let mut from = 0;
        while let Some(p) = s[from..].find(key) {
            let i = from + p;
            from = i + key.len();
            if !boundary(i) {
                continue;
            }
            let mut k = i + key.len();
            while k < b.len() && matches!(b[k], b'.' | b' ' | b'_' | b'-') {
                k += 1;
            }
            if k < b.len() && b[k].is_ascii_digit() {
                if let Some((ep, l)) = num(k, 4) {
                    if after_ok(l) {
                        return Some((show(i), 1, ep));
                    }
                }
            }
        }
    }
    // "Show - 03" (absolute numbering); a year is not an episode
    if let Some(p) = s.rfind(" - ") {
        let k = p + 3;
        if let Some((ep, l)) = num(k, 4) {
            if ep < 1900 && (l >= b.len() || !b[l].is_ascii_alphanumeric()) {
                return Some((show(p), 1, ep));
            }
        }
    }
    None
}

/// Media files beside `file` (itself included).
fn siblings(file: &Path) -> Vec<PathBuf> {
    let Some(dir) = file.parent() else { return vec![] };
    std::fs::read_dir(dir)
        .map(|r| r.filter_map(|e| e.ok()).filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false)).map(|e| e.path()).filter(|p| crate::playlist::is_media(p)).collect())
        .unwrap_or_default()
}

/// The order Previous / Next walks for `file`, and which rule made it.
pub fn order(file: &Path) -> (Kind, Vec<PathBuf>) {
    let dir = file.parent().unwrap_or(Path::new("."));
    let (col, asc) = explorer_sort(dir).unwrap_or_else(|| default_sort(dir));
    let mut v = siblings(file);
    sort_by(&mut v, col, asc);
    let me = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (v, kind) = group_episodes(v, &me);
    (kind, v)
}

/// Each show with 2 or more episodes in the list moves into one run at its first
/// episode's place, ordered by season and episode; other files keep their places.
/// Kind::Episodes when `me` is in such a run.
pub fn group_episodes(v: Vec<PathBuf>, me: &str) -> (Vec<PathBuf>, Kind) {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let eps: Vec<Option<(String, u32, u32)>> = v.iter().map(|p| episode(&name(p))).collect();
    let count = |show: &str| eps.iter().flatten().filter(|e| e.0 == show).count();
    let mut out = Vec::with_capacity(v.len());
    let mut done: Vec<String> = Vec::new();
    let mut kind = Kind::Folder;
    for (i, p) in v.iter().enumerate() {
        match &eps[i] {
            Some((show, ..)) if count(show) >= 2 => {
                if done.contains(show) {
                    continue;
                }
                done.push(show.clone());
                let mut run: Vec<(u32, u32, &PathBuf)> = v.iter().zip(&eps).filter_map(|(q, e)| e.as_ref().filter(|e| &e.0 == show).map(|e| (e.1, e.2, q))).collect();
                run.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then_with(|| logical_cmp(&name(a.2), &name(b.2))));
                if run.iter().any(|r| name(r.2).eq_ignore_ascii_case(me)) {
                    kind = Kind::Episodes;
                }
                out.extend(run.into_iter().map(|r| r.2.clone()));
            }
            _ => out.push(p.clone()),
        }
    }
    (out, kind)
}

fn sort_by(v: &mut [PathBuf], col: Col, asc: bool) {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let meta = |p: &Path| std::fs::metadata(p).ok();
    let key_time = |p: &Path, created: bool| meta(p).and_then(|m| if created { m.created().ok() } else { m.modified().ok() });
    v.sort_by(|a, b| {
        let o = match col {
            Col::Name => std::cmp::Ordering::Equal,
            Col::Size => meta(a).map(|m| m.len()).cmp(&meta(b).map(|m| m.len())),
            Col::Modified => key_time(a, false).cmp(&key_time(b, false)),
            Col::Created => key_time(a, true).cmp(&key_time(b, true)),
            Col::Type => {
                let ext = |p: &Path| p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                ext(a).cmp(&ext(b))
            }
        };
        let o = o.then_with(|| logical_cmp(&name(a), &name(b)));
        if asc { o } else { o.reverse() }
    });
}

/// Names as Explorer compares them: digits by value, case ignored.
pub fn logical_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    #[cfg(windows)]
    {
        let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (wa, wb) = (w(a), w(b));
        let r = unsafe { windows_sys::Win32::UI::Shell::StrCmpLogicalW(wa.as_ptr(), wb.as_ptr()) };
        r.cmp(&0)
    }
    #[cfg(not(windows))]
    {
        natural_cmp(a, b)
    }
}

/// Digits by value, letters without case (the Finder's and Explorer's rule).
#[cfg_attr(windows, allow(dead_code))]
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Explorer's order for a folder with no saved sort.
fn default_sort(dir: &Path) -> (Col, bool) {
    let downloads = downloads_dir();
    let same = |a: &Path, b: &Path| a.to_string_lossy().trim_end_matches(['\\', '/']).eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']));
    if downloads.is_some_and(|d| same(&d, dir)) {
        (Col::Modified, false)
    } else {
        (Col::Name, true)
    }
}

/// The Downloads folder where the user moved it (Windows' own record of it).
#[cfg(windows)]
fn downloads_dir() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};
    let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut p) };
    if hr != 0 || p.is_null() {
        return None;
    }
    let n = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(p as *const _) };
    Some(PathBuf::from(s))
}

#[cfg(not(windows))]
fn downloads_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads"))
}

/// The first column of a saved Explorer sort blob: 16 bytes, a count, then per
/// column a property key (16-byte format ID, 4-byte property ID) and a direction
/// (1 ascending, -1 descending).
pub fn parse_sort(blob: &[u8]) -> Option<(Col, bool)> {
    if blob.len() < 44 || u32::from_le_bytes(blob[16..20].try_into().ok()?) == 0 {
        return None;
    }
    let fmtid = &blob[20..36];
    let pid = u32::from_le_bytes(blob[36..40].try_into().ok()?);
    let dir = i32::from_le_bytes(blob[40..44].try_into().ok()?);
    // FMTID_Storage {B725F130-47EF-101A-A5F1-02608C9EEBAC}
    const STORAGE: [u8; 16] = [0x30, 0xF1, 0x25, 0xB7, 0xEF, 0x47, 0x1A, 0x10, 0xA5, 0xF1, 0x02, 0x60, 0x8C, 0x9E, 0xEB, 0xAC];
    // System.ItemDate {F7DB74B4-4287-4103-AFBA-F1B13DCD75CF}
    const ITEM_DATE: [u8; 16] = [0xB4, 0x74, 0xDB, 0xF7, 0x87, 0x42, 0x03, 0x41, 0xAF, 0xBA, 0xF1, 0xB1, 0x3D, 0xCD, 0x75, 0xCF];
    // System.ItemNameDisplay is FMTID_Storage 10; System.ItemTypeText {B725F130..} 4
    let col = if fmtid == STORAGE {
        match pid {
            10 | 2 => Col::Name,
            12 => Col::Size,
            14 => Col::Modified,
            15 => Col::Created,
            4 => Col::Type,
            _ => Col::Name,
        }
    } else if fmtid == ITEM_DATE {
        Col::Modified
    } else {
        Col::Name
    };
    Some((col, dir >= 0))
}

/// The saved Explorer sort of `dir`: walk the BagMRU tree, whose values are the
/// folder's ID-list pieces, to the folder's NodeSlot, then read its bag's Sort.
#[cfg(windows)]
pub fn explorer_sort(dir: &Path) -> Option<(Col, bool)> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let root = r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell";
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let want = dir.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    let path_of = |ids: &[u8]| -> Option<String> {
        let mut buf = ids.to_vec();
        buf.extend_from_slice(&[0, 0]);
        let mut out = [0u16; 1024];
        let ok = unsafe { windows_sys::Win32::UI::Shell::SHGetPathFromIDListW(buf.as_ptr() as *const _, out.as_mut_ptr()) };
        if ok == 0 {
            return None;
        }
        let n = out.iter().position(|&c| c == 0).unwrap_or(0);
        Some(String::from_utf16_lossy(&out[..n]).trim_end_matches('\\').to_lowercase())
    };
    let on_way = |p: &str| p == want || (!p.is_empty() && want.starts_with(&format!("{p}\\"))) || (p.len() == 2 && want.starts_with(p));
    // depth first: follow children whose path leads to the folder; a child with no
    // file path (This PC, a library) is followed at most 3 times in a row
    fn walk(node: &winreg::RegKey, ids: &[u8], virt: u32, want: &str, path_of: &dyn Fn(&[u8]) -> Option<String>, on_way: &dyn Fn(&str) -> bool) -> Option<u32> {
        for (name, val) in node.enum_values().filter_map(Result::ok) {
            if name.parse::<u32>().is_err() {
                continue;
            }
            // each value is a one-item ID list with its own 2-byte terminator
            let cb = val.bytes.get(..2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).unwrap_or(0).min(val.bytes.len());
            if cb < 2 {
                continue;
            }
            let mut next = ids.to_vec();
            next.extend_from_slice(&val.bytes[..cb]);
            let p = path_of(&next);
            let step = match &p {
                Some(p) if p == want => return node.open_subkey(&name).ok()?.get_value::<u32, _>("NodeSlot").ok(),
                Some(p) if on_way(p) => Some(0),
                None if virt < 3 => Some(virt + 1),
                _ => None,
            };
            if let Some(v) = step {
                if let Some(slot) = node.open_subkey(&name).ok().and_then(|k| walk(&k, &next, v, want, path_of, on_way)) {
                    return Some(slot);
                }
            }
        }
        None
    }
    let mru = hk.open_subkey(format!(r"{root}\BagMRU")).ok()?;
    let slot = walk(&mru, &[], 0, &want, &path_of, &on_way);
    let bag = hk.open_subkey(format!(r"{root}\Bags\{}\Shell", slot?)).ok()?;
    // one subkey per folder type; take the first that holds a sort
    bag.enum_keys().filter_map(Result::ok).find_map(|t| bag.open_subkey(&t).ok()?.get_raw_value("Sort").ok().and_then(|v| parse_sort(&v.bytes)))
}

/// Finder's saved order is a Mac port item (the .DS_Store view settings).
#[cfg(not(windows))]
pub fn explorer_sort(_dir: &Path) -> Option<(Col, bool)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_names() {
        assert_eq!(episode("Twisted.Metal.S02E10.1080p.x265-ELiTE.mkv"), Some(("twistedmetal".into(), 2, 10)));
        assert_eq!(episode("show s1e2.mp4"), Some(("show".into(), 1, 2)));
        assert_eq!(episode("Show 2x03 Title.mkv"), Some(("show".into(), 2, 3)));
        assert_eq!(episode("Show - Episode 7.mkv"), Some(("show".into(), 1, 7)));
        assert_eq!(episode("[Grp] Anime - 03 [1080p].mkv"), Some(("grpanime".into(), 1, 3)));
        assert_eq!(episode("Movie - 2019.mkv"), None);
        assert_eq!(episode("Movie.1080p.x264.mkv"), None);
        assert_eq!(episode("1920x1080 clip.mp4"), None);
        assert_eq!(episode("Pokemon.S01E101.mkv"), Some(("pokemon".into(), 1, 101)));
    }

    #[test]
    fn episodes_order_by_number_not_text() {
        let d = std::env::temp_dir().join(format!("arkvid-eps-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["Show.S01E10.mkv", "Show.S01E02.mkv", "Show.S01E01.mkv", "Show.S02E01.mkv", "Other.Movie.mkv"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let (k, v) = order(&d.join("Show.S01E02.mkv"));
        let names: Vec<String> = v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(k, Kind::Episodes);
        assert_eq!(names, ["Other.Movie.mkv", "Show.S01E01.mkv", "Show.S01E02.mkv", "Show.S01E10.mkv", "Show.S02E01.mkv"]);
        let (k, v) = order(&d.join("Other.Movie.mkv"));
        assert_eq!(k, Kind::Folder);
        assert_eq!(v.len(), 5);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Episodes scattered by a size or date sort play in order, at the first one's place.
    #[test]
    fn mixed_folder_groups_episodes() {
        let v: Vec<PathBuf> = ["Zebra.mp4", "S.S01E10.mp4", "Alpha.mp4", "S.S01E02.mp4", "S.S01E01.mp4", "Movie.mp4"].iter().map(PathBuf::from).collect();
        let (out, k) = group_episodes(v, "Alpha.mp4");
        let names: Vec<String> = out.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["Zebra.mp4", "S.S01E01.mp4", "S.S01E02.mp4", "S.S01E10.mp4", "Alpha.mp4", "Movie.mp4"]);
        assert_eq!(k, Kind::Folder);
    }

    #[test]
    fn natural_names() {
        let mut v = vec!["a10", "a2", "A1", "b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["A1", "a2", "a10", "b"]);
    }

    #[test]
    fn sort_blob() {
        let name_asc = [0u8; 16].iter().copied().chain([1, 0, 0, 0, 0x30, 0xF1, 0x25, 0xB7, 0xEF, 0x47, 0x1A, 0x10, 0xA5, 0xF1, 0x02, 0x60, 0x8C, 0x9E, 0xEB, 0xAC, 10, 0, 0, 0, 1, 0, 0, 0]).collect::<Vec<u8>>();
        assert_eq!(parse_sort(&name_asc), Some((Col::Name, true)));
        let mut size_desc = name_asc.clone();
        size_desc[36] = 12;
        size_desc[40..44].copy_from_slice(&(-1i32).to_le_bytes());
        assert_eq!(parse_sort(&size_desc), Some((Col::Size, false)));
    }
}
