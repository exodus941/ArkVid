//! Rename the playing file. The rename on disk is ArkImage's (rename.rs there), as it is:
//! a taken name gets the system's number, a file is never replaced, and on the Mac a
//! change of letter case renames the same file.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Characters a file name can't hold.
pub fn allowed(c: char) -> bool {
    !c.is_control() && if cfg!(windows) { !"\\/:*?\"<>|".contains(c) } else { !"/:".contains(c) }
}

/// "name.ext" to ("name", ".ext"); a name with no dot has no extension.
pub fn split_ext(name: &str) -> (&str, &str) {
    name.rfind('.').map_or((name, ""), |i| name.split_at(i))
}

/// The name for copy `n` of a taken name, as the system numbers them: "a (2)" in
/// Explorer, "a 2" in Finder.
fn numbered(stem: &str, n: u32) -> String {
    match n {
        1 => stem.to_string(),
        _ if cfg!(target_os = "macos") => format!("{stem} {n}"),
        _ => format!("{stem} ({n})"),
    }
}

/// Both paths open one and the same folder entry, spelled differently (a drive that ignores
/// letter case and accent form). A hard link is a second entry, so it does not count.
#[cfg(target_os = "macos")]
fn same_entry(old: &Path, new: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let (Some(a), Some(b)) = (id(old), id(new)) else { return false };
    let listed = || fs::read_dir(new.parent()?).ok().map(|d| d.flatten().any(|e| Some(e.file_name().as_os_str()) == new.file_name()));
    // with other links about, only a change of case is surely this entry's own
    let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let own = fs::symlink_metadata(old).is_ok_and(|m| m.nlink() == 1) || lower(old) == lower(new);
    a == b && own && listed() == Some(false)
}

/// Rename without ever replacing a file: a taken name is an `AlreadyExists` error.
pub fn move_new(old: &Path, new: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileExW(a: *const u16, b: *const u16, flags: u32) -> i32;
        }
        let w = |p: &Path| {
            let v: Vec<u16> = p.as_os_str().encode_wide().collect();
            // a path past the classic limit needs the long form
            let drive = v.len() > 2 && v[1] == b':' as u16;
            let head = if v.len() >= 248 && drive { "\\\\?\\" } else { "" };
            head.encode_utf16().chain(v).chain([0]).collect::<Vec<u16>>()
        };
        // no MOVEFILE_REPLACE_EXISTING: std::fs::rename replaces the other file
        if unsafe { MoveFileExW(w(old).as_ptr(), w(new).as_ptr(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        extern "C" {
            fn renamex_np(a: *const std::ffi::c_char, b: *const std::ffi::c_char, flags: u32) -> i32;
        }
        const RENAME_EXCL: u32 = 4;
        const ENOTSUP: i32 = 45;
        const EINVAL: i32 = 22;
        // letter case or accents only (both spellings open this file): not a taken name
        if same_entry(old, new) {
            return fs::rename(old, new);
        }
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(io::Error::from);
        let (a, b) = (c(old)?, c(new)?);
        // the check and the rename in one step: a file made in between is never replaced
        if unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_EXCL) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // a drive without RENAME_EXCL (some network shares): check, then rename
        if !matches!(e.raw_os_error(), Some(ENOTSUP | EINVAL)) {
            return Err(e);
        }
        if fs::symlink_metadata(new).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(old, new)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if fs::symlink_metadata(new).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(old, new)
    }
}

/// Give `old` the name `stem`, keeping its extension; a taken name gets the system's
/// number after it. Returns the new path.
pub fn rename(old: &Path, stem: &str) -> io::Result<PathBuf> {
    let name = old.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (_, ext) = split_ext(&name);
    for n in 1..10_000 {
        let new = old.with_file_name(format!("{}{ext}", numbered(stem, n)));
        if new == old {
            return Ok(new);
        }
        match move_new(old, &new) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            r => return r.map(|_| as_listed(new)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// The new path as its folder lists it. exFAT, FAT and Mac OS Extended drives store an
/// accent as its own character: the path as typed opened the file but was not in the
/// folder's list.
fn as_listed(new: PathBuf) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()));
        if let (Some(dir), Some(want)) = (new.parent(), id(&new)) {
            let all: Vec<PathBuf> = fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
            if !all.iter().any(|p| p.file_name() == new.file_name()) {
                let mut same = all.into_iter().filter(|p| id(p) == Some(want));
                if let (Some(p), None) = (same.next(), same.next()) {
                    return p;
                }
            }
        }
    }
    new
}

/// The video's own subtitles ("Movie.srt", "Movie.2.srt") follow its new name, so the
/// selected one keeps the video's name (CLAUDE.md). One whose new name is taken stays.
pub fn subtitles_follow(old: &Path, new: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut moved = Vec::new();
    let pairs = std::iter::once("srt".to_string()).chain((2..100).map(|n| format!("{n}.srt")));
    for ext in pairs {
        let (a, b) = (old.with_extension(&ext), new.with_extension(&ext));
        if a == b || fs::symlink_metadata(&a).is_err() {
            continue;
        }
        if move_new(&a, &b).is_ok() {
            moved.push((a, b));
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_a_number_and_nothing_is_replaced() {
        let d = std::env::temp_dir().join(format!("arkvid-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let v = d.join("clip.mkv");
        fs::write(&v, "video").unwrap();
        fs::write(d.join("taken.mkv"), "other").unwrap();
        fs::write(d.join("clip.srt"), "sub").unwrap();
        fs::write(d.join("clip.2.srt"), "sub2").unwrap();
        let new = rename(&v, "taken").unwrap();
        let want = if cfg!(target_os = "macos") { "taken 2.mkv" } else { "taken (2).mkv" };
        assert_eq!(new, d.join(want));
        assert_eq!(fs::read_to_string(d.join("taken.mkv")).unwrap(), "other");
        assert_eq!(fs::read_to_string(&new).unwrap(), "video");
        let moved = subtitles_follow(&v, &new);
        assert_eq!(moved.len(), 2);
        assert_eq!(fs::read_to_string(new.with_extension("srt")).unwrap(), "sub");
        assert_eq!(fs::read_to_string(new.with_extension("2.srt")).unwrap(), "sub2");
        // the same name again: nothing happens
        assert_eq!(rename(&new, split_ext(&new.file_name().unwrap().to_string_lossy()).0).unwrap(), new);
        let _ = fs::remove_dir_all(&d);
    }
}
