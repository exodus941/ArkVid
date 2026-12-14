//! Windows keeps a volume per program, and per channel inside it, keyed by the exe's path,
//! in HKCU\Software\Microsoft\Internet Explorer\LowRegistry\Audio\PolicyConfig\PropertyStore.
//! The mixer shows only the master; the channel volumes stay hidden. Another audio program
//! once left ArkVid's left and right at 1e-10 with the master at 100%: every start of the
//! installed exe played silent while copies elsewhere played (2026-12-08).
//!
//! `repair` runs at start, before any sound opens: for this exe's entries whose channels
//! are all near zero, it writes 1.0 to each. Only the stored value changes; the live sound
//! system is not touched. A balance with one channel up, or channels the user turned down
//! but not off, stay as they are.

use std::path::Path;
use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

const STORE: &str = r"Software\Microsoft\Internet Explorer\LowRegistry\Audio\PolicyConfig\PropertyStore";
/// The property set that holds a program's stored volumes; value "4" is the channel array.
const VOLUMES: &str = "{219ED5A0-9CBF-4F3A-B927-37C9E5C5F14F}";
/// The channel array: VT_ARRAY | VT_R4 (0x2004), a 24-byte header, then one f32 per channel.
const HEADER: usize = 24;
/// Below this every channel counts as off (the stored value was 1e-10).
const NEAR_ZERO: f32 = 0.01;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn open(parent: HKEY, sub: &str, access: u32) -> Option<HKEY> {
    let mut k: HKEY = std::ptr::null_mut();
    (unsafe { RegOpenKeyExW(parent, wide(sub).as_ptr(), 0, access, &mut k) } == 0).then_some(k)
}

fn read(k: HKEY, name: &str) -> Option<Vec<u8>> {
    let n = wide(name);
    let mut len = 0u32;
    let mut ty = 0u32;
    if unsafe { RegQueryValueExW(k, n.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut len) } != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    (unsafe { RegQueryValueExW(k, n.as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr(), &mut len) } == 0).then(|| {
        buf.truncate(len as usize);
        buf
    })
}

/// The channels in a stored value 4, or None when it is not the shape described above.
pub fn channels(v: &[u8]) -> Option<Vec<f32>> {
    if v.len() <= HEADER || (v.len() - HEADER) % 4 != 0 || v[0..2] != [0x04, 0x20] {
        return None;
    }
    Some(v[HEADER..].chunks(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// The value with every channel at 1.0, when all of them are near zero.
pub fn restored(v: &[u8]) -> Option<Vec<u8>> {
    let ch = channels(v)?;
    if ch.is_empty() || ch.iter().any(|c| *c >= NEAR_ZERO) {
        return None;
    }
    let mut out = v[..HEADER].to_vec();
    for _ in &ch {
        out.extend_from_slice(&1.0f32.to_le_bytes());
    }
    Some(out)
}

/// Repair this exe's stored channel volumes. Returns one line per entry repaired.
pub fn repair(exe: &Path) -> Vec<String> {
    let mut done = Vec::new();
    // entries name the exe as \Device\HarddiskVolumeN\<path without the drive>
    let tail = exe.to_string_lossy().split_once(':').map(|(_, t)| t.to_lowercase()).unwrap_or_default();
    if tail.is_empty() {
        return done;
    }
    let Some(store) = open(HKEY_CURRENT_USER, STORE, KEY_READ) else { return done };
    let mut i = 0u32;
    loop {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        let r = unsafe { RegEnumKeyExW(store, i, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
        if r != 0 {
            break;
        }
        i += 1;
        let entry = String::from_utf16_lossy(&name[..len as usize]);
        let Some(k) = open(store, &entry, KEY_READ) else { continue };
        let target = read(k, "").map(|b| String::from_utf16_lossy(&b.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1].min(255)])).collect::<Vec<_>>()).to_lowercase());
        unsafe { RegCloseKey(k) };
        // "<device>|\Device\HarddiskVolumeN\...\arkvid.exe%b{...}"
        let ours = target.is_some_and(|t| t.split('|').nth(1).is_some_and(|p| p.split('%').next().is_some_and(|p| p.ends_with(&tail))));
        if !ours {
            continue;
        }
        let Some(vk) = open(store, &format!("{entry}\\{VOLUMES}"), KEY_READ | KEY_WRITE) else { continue };
        if let Some(v) = read(vk, "4") {
            if let Some(fixed) = restored(&v) {
                let ok = unsafe { RegSetValueExW(vk, wide("4").as_ptr(), 0, 3, fixed.as_ptr(), fixed.len() as u32) } == 0;
                done.push(format!("{entry}: channels {:?} set to 1.0 ({})", channels(&v).unwrap_or_default(), if ok { "saved" } else { "write failed" }));
            }
        }
        unsafe { RegCloseKey(vk) };
    }
    unsafe { RegCloseKey(store) };
    done
}

/// The live half: Windows keeps the channels of a running session in its audio service and
/// does not reread the store, so a session already silent stays silent. This repairs the
/// sessions of process `pid` that way. It runs in a helper process of its own
/// (`arkvid --fix-channels <pid>`, spawned by `spawn_live`), so a fault in the sound
/// system cannot end the player.
pub fn repair_live(pid: u32) -> Vec<String> {
    use ezs_core::windows::core::Interface;
    use ezs_core::windows::Win32::Media::Audio::*;
    use ezs_core::windows::Win32::System::Com::*;
    let mut done = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return done };
        let Ok(devs) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return done };
        for d in 0..devs.GetCount().unwrap_or(0) {
            let Ok(dev) = devs.Item(d) else { continue };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = mgr.GetSessionEnumerator() else { continue };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(ctl) = list.GetSession(i) else { continue };
                let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                if c2.GetProcessId().ok() != Some(pid) {
                    continue;
                }
                let Ok(vol) = ctl.cast::<IChannelAudioVolume>() else { continue };
                let n = vol.GetChannelCount().unwrap_or(0) as usize;
                let mut v = vec![0f32; n];
                if n == 0 || vol.GetAllVolumes(&mut v).is_err() || v.iter().any(|c| *c >= NEAR_ZERO) {
                    continue;
                }
                let ok = vol.SetAllVolumes(&vec![1.0; n], std::ptr::null()).is_ok();
                done.push(format!("live channels {v:?} set to 1.0 ({})", if ok { "done" } else { "failed" }));
            }
        }
    }
    done
}

/// Start the live repair for this process in a helper; its result goes to the log.
pub fn spawn_live() {
    let Ok(exe) = std::env::current_exe() else { return };
    let pid = std::process::id();
    std::thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW
        if let Ok(out) = std::process::Command::new(exe).args(["--fix-channels", &pid.to_string()]).creation_flags(0x0800_0000).output() {
            for l in String::from_utf8_lossy(&out.stdout).lines() {
                crate::log(&format!("Windows {l}"));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value read off the user's machine, and what the repair leaves alone.
    #[test]
    fn restores_only_channels_all_near_zero() {
        let head = [0x04, 0x20, 0, 0, 0, 0, 0, 0, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let val = |a: f32, b: f32| [head.to_vec(), a.to_le_bytes().to_vec(), b.to_le_bytes().to_vec()].concat();
        // the stored bytes FE E6 DB 2E are 1e-10
        let stored = f32::from_le_bytes([0xFE, 0xE6, 0xDB, 0x2E]);
        assert!((stored - 1e-10).abs() < 1e-15, "{stored}");
        assert!(restored(&[head.to_vec(), [0xFE, 0xE6, 0xDB, 0x2E, 0xFE, 0xE6, 0xDB, 0x2E].to_vec()].concat()).is_some());
        let fixed = restored(&val(1e-10, 1e-10)).expect("zeroed channels repaired");
        assert_eq!(channels(&fixed), Some(vec![1.0, 1.0]));
        assert_eq!(&fixed[..HEADER], &head[..]);
        // a balance, a turned-down pair and full channels stay
        for (a, b) in [(0.005, 1.0), (0.3, 0.3), (1.0, 1.0)] {
            assert!(restored(&val(a, b)).is_none(), "{a},{b}");
        }
        // another shape is never touched
        assert!(restored(&[0x0B, 0, 0, 0]).is_none());
    }
}
