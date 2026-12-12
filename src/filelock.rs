//! macOS form of `hold_video`: an open file can always be unlinked on macOS, so the
//! loaded file gets Finder's Locked flag (UF_IMMUTABLE) instead. Other programs then
//! cannot delete, move or rename it (the user's choice, 2026-12-12). The flag goes back
//! off when the lock drops: the next file, Stop, quit or ArkVid's own Delete.
//! Each window records what it locked in `local/locks/<pid>`; a start clears the flag
//! that a window which ended without dropping (a crash) left behind.

use std::ffi::CString;
use std::os::macos::fs::MetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const UF_IMMUTABLE: u32 = 0x2;

extern "C" {
    fn chflags(path: *const std::ffi::c_char, flags: u32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

fn flags(p: &Path) -> Option<u32> {
    std::fs::metadata(p).ok().map(|m| m.st_flags())
}

fn set_flags(p: &Path, f: u32) -> Result<(), String> {
    let c = CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe { chflags(c.as_ptr(), f) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

fn record() -> PathBuf {
    crate::config::local_dir().join("locks").join(std::process::id().to_string())
}

/// Clear a flag this ArkVid set; leaves a file the user locked alone.
fn unlock(p: &Path) {
    if let Some(f) = flags(p) {
        if f & UF_IMMUTABLE != 0 {
            match set_flags(p, f & !UF_IMMUTABLE) {
                Ok(()) => crate::log(&format!("unlocked {}", p.display())),
                Err(e) => crate::log(&format!("cannot unlock {}: {e}", p.display())),
            }
        }
    }
}

pub struct Lock {
    path: PathBuf,
    /// false: the file was already locked by the user, so the drop leaves it locked
    own: bool,
}

impl Lock {
    pub fn take(p: &Path) -> Result<Lock, String> {
        let f = flags(p).ok_or("no such file")?;
        if f & UF_IMMUTABLE != 0 {
            return Ok(Lock { path: p.to_path_buf(), own: false });
        }
        // the record first: a crash right after the flag still finds it
        let r = record();
        let _ = std::fs::create_dir_all(r.parent().unwrap());
        std::fs::write(&r, p.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        if let Err(e) = set_flags(p, f | UF_IMMUTABLE) {
            let _ = std::fs::remove_file(&r);
            return Err(e);
        }
        Ok(Lock { path: p.to_path_buf(), own: true })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.own {
            unlock(&self.path);
            let _ = std::fs::remove_file(record());
        }
    }
}

/// At start: clear the flag every ended window left set.
pub fn sweep() {
    let Ok(rd) = std::fs::read_dir(crate::config::local_dir().join("locks")) else { return };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
        if pid as u32 == std::process::id() || unsafe { kill(pid, 0) } == 0 {
            continue;
        }
        if let Ok(b) = std::fs::read(e.path()) {
            unlock(Path::new(std::ffi::OsStr::from_bytes(&b)));
        }
        let _ = std::fs::remove_file(e.path());
    }
}
