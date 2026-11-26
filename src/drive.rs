//! Read-ahead by the drive a file is on (SPEC: Playback). An SSD (no seek penalty and TRIM) reads fast, so 64 MiB
//! is enough. Spinning disks, USB sticks, card readers and network shares get 256 MiB.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

pub const FAST: &str = "64MiB";
pub const SLOW: &str = "256MiB";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Ssd,
    Spinning,
    Removable,
    Network,
    Unknown,
}

impl Kind {
    pub fn read_ahead(self) -> &'static str {
        if self == Kind::Ssd {
            FAST
        } else {
            SLOW
        }
    }
}

/// The drive kind for a file, cached per volume.
pub fn kind(path: &str) -> Kind {
    if let Ok(v) = std::env::var("ARKVID_TEST_DRIVE") {
        return match v.as_str() {
            "ssd" => Kind::Ssd,
            "hdd" => Kind::Spinning,
            "usb" => Kind::Removable,
            "net" => Kind::Network,
            _ => Kind::Unknown,
        };
    }
    if path.contains("://") {
        return Kind::Network;
    }
    let Some(root) = volume_root(Path::new(path)) else { return Kind::Unknown };
    static CACHE: Mutex<Option<HashMap<String, Kind>>> = Mutex::new(None);
    let mut g = CACHE.lock().unwrap();
    let m = g.get_or_insert_with(HashMap::new);
    if let Some(k) = m.get(&root) {
        return *k;
    }
    let k = query(&root);
    m.insert(root, k);
    k
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn volume_root(p: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    let w = wide(&p.to_string_lossy());
    let mut buf = [0u16; 520];
    if unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&buf[..n]))
}

#[cfg(not(windows))]
fn volume_root(_: &Path) -> Option<String> {
    None
}

#[cfg(not(windows))]
fn query(_: &str) -> Kind {
    Kind::Unknown
}

/// IOCTL_STORAGE_QUERY_PROPERTY with a standard query for one property id.
#[cfg(windows)]
fn storage_property(dev: windows_sys::Win32::Foundation::HANDLE, id: u32, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    // STORAGE_PROPERTY_QUERY: PropertyId, QueryType (0 standard), AdditionalParameters[1]
    let mut q = [0u8; 12];
    q[..4].copy_from_slice(&id.to_le_bytes());
    let mut got = 0u32;
    unsafe {
        DeviceIoControl(
            dev,
            IOCTL_STORAGE_QUERY_PROPERTY,
            q.as_ptr() as _,
            q.len() as u32,
            out.as_mut_ptr() as _,
            out.len() as u32,
            &mut got,
            std::ptr::null_mut(),
        ) != 0
    }
}

#[cfg(windows)]
fn query(root: &str) -> Kind {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, GetDriveTypeW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    const REMOTE: u32 = 4;
    match unsafe { GetDriveTypeW(wide(root).as_ptr()) } {
        REMOTE => return Kind::Network,
        REMOVABLE => return Kind::Removable,
        FIXED => {}
        _ => return Kind::Unknown,
    }
    // "C:\" -> "\\.\C:"; a volume mounted in a folder has no letter: unknown
    let letter = root.trim_end_matches('\\');
    if letter.len() != 2 || !letter.ends_with(':') {
        return Kind::Unknown;
    }
    let dev = unsafe {
        CreateFileW(
            wide(&format!("\\\\.\\{letter}")).as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if dev == INVALID_HANDLE_VALUE {
        return Kind::Unknown;
    }
    // StorageDeviceProperty (0): byte 10 is RemovableMedia. USB sticks set it, portable SSDs do not.
    let mut d = [0u8; 1024];
    let removable = storage_property(dev, 0, &mut d) && d[10] != 0;
    // StorageDeviceSeekPenaltyProperty (7): Version, Size, IncursSeekPenalty
    let mut s = [0u8; 12];
    let seek = storage_property(dev, 7, &mut s).then(|| s[8] != 0);
    // StorageDeviceTrimProperty (8): Version, Size, TrimEnabled. Hard disks never have TRIM,
    // so a USB adapter that reports a portable HDD with no seek penalty still counts as slow.
    let mut t = [0u8; 12];
    let trim = storage_property(dev, 8, &mut t) && t[8] != 0;
    unsafe { CloseHandle(dev) };
    if removable {
        return Kind::Removable;
    }
    match seek {
        Some(true) => Kind::Spinning,
        Some(false) if trim => Kind::Ssd,
        _ => Kind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the kind of every drive letter; compare with Get-PhysicalDisk.
    #[test]
    #[ignore]
    fn print_drives() {
        for c in 'C'..='Z' {
            let root = format!("{c}:\\");
            if Path::new(&root).exists() {
                println!("{c}: {:?}", query(&root));
            }
        }
    }
}
