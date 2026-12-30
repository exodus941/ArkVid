//! Per-user install on Windows, no admin rights, ported from ArkImage:
//! - copies the exe to %LOCALAPPDATA%\Programs\ArkVid\ArkVid.exe
//! - Start menu and desktop shortcuts
//! - "Open with" entries for every media type (Windows lets only the user pick
//!   the default app, so the installer opens that page afterwards)
//! - an "Apps & features" entry whose Uninstall runs `ArkVid.exe --uninstall`
//! - moves the portable ArkVid.ini to AppData, so every copy shares it.
//!
//! ARKVID_INSTALL_SANDBOX=<folder> redirects files, shortcuts and registry for tests.

use crate::playlist::{AUDIO_EXT, VIDEO_EXT};
use std::path::PathBuf;

const APP: &str = "ArkVid";
const PROG_VIDEO: &str = "ArkVid.Video";
const PROG_AUDIO: &str = "ArkVid.Audio";

fn sandbox() -> Option<PathBuf> {
    std::env::var_os("ARKVID_INSTALL_SANDBOX").map(PathBuf::from)
}

pub fn install_dir() -> PathBuf {
    match sandbox() {
        Some(s) => s.join("Programs").join(APP),
        None => dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("Programs").join(APP),
    }
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("ArkVid.exe")
}

fn start_menu_lnk() -> Option<PathBuf> {
    Some(match sandbox() {
        Some(s) => s.join("StartMenu").join("ArkVid.lnk"),
        None => dirs::data_dir()?.join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("ArkVid.lnk"),
    })
}

fn desktop_lnk() -> Option<PathBuf> {
    Some(match sandbox() {
        Some(s) => s.join("Desktop").join("ArkVid.lnk"),
        None => dirs::desktop_dir()?.join("ArkVid.lnk"),
    })
}

/// The installed copy, when it runs: bring its file types up to date.
#[cfg(windows)]
pub fn refresh_registration() {
    if running_installed() && reg::is_registered() {
        reg::refresh(&installed_exe());
    }
}

pub fn running_installed() -> bool {
    let a = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let b = installed_exe().canonicalize().ok();
    a.is_some() && a == b
}

#[cfg(windows)]
mod reg {
    use super::*;
    use crate::shellopen;
    use winreg::{enums::*, RegKey};

    fn software() -> std::io::Result<RegKey> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        match sandbox() {
            Some(_) => hkcu.create_subkey("Software\\ArkVidSandbox").map(|(k, _)| k),
            None => hkcu.open_subkey_with_flags("Software", KEY_ALL_ACCESS),
        }
    }

    const UNINSTALL: &str = "Microsoft\\Windows\\CurrentVersion\\Uninstall\\ArkVid";

    pub fn is_registered() -> bool {
        software().and_then(|s| s.open_subkey(UNINSTALL)).is_ok()
    }

    /// The installed copy rewrites its file types when their command is out of date
    /// (installs before 0.8 opened files without --new).
    pub fn refresh(exe: &std::path::Path) {
        let want = format!("\"{}\" --new \"%1\"", exe.display());
        let have: Option<String> = software().and_then(|s| s.open_subkey(format!("Classes\\{PROG_VIDEO}\\shell\\open\\command"))).and_then(|k| k.get_value("")).ok();
        // 1.3.3: the open window takes Explorer's files itself (shellopen.rs)
        let class: Option<String> = software().and_then(|s| s.open_subkey(format!("Classes\\{PROG_VIDEO}\\shell\\open\\DropTarget"))).and_then(|k| k.get_value("CLSID")).ok();
        if have.as_deref() != Some(want.as_str()) || class.as_deref() != Some(shellopen::class_id().as_str()) {
            let r = register(exe);
            notify();
            crate::log(&format!("file types refreshed: {}", r.is_ok()));
        }
    }

    fn exts() -> Vec<(&'static str, &'static str)> {
        VIDEO_EXT.iter().map(|e| (*e, PROG_VIDEO)).chain(AUDIO_EXT.iter().map(|e| (*e, PROG_AUDIO))).collect()
    }

    pub fn register(exe: &std::path::Path) -> std::io::Result<()> {
        let sw = software()?;
        let exe_s = exe.display().to_string();
        // --new: a file opened from File Explorer always gets a window of its own
        let open = format!("\"{exe_s}\" --new \"%1\"");
        let icon = format!("\"{exe_s}\",0");
        let (classes, _) = sw.create_subkey("Classes")?;
        for (prog, name) in [(PROG_VIDEO, "ArkVid video"), (PROG_AUDIO, "ArkVid audio")] {
            let (k, _) = classes.create_subkey(prog)?;
            k.set_value("", &name)?;
            k.create_subkey("DefaultIcon")?.0.set_value("", &icon)?;
            k.create_subkey("shell\\open\\command")?.0.set_value("", &open)?;
            // Explorer tries this before the command: the open window gets the files itself
            k.create_subkey("shell\\open\\DropTarget")?.0.set_value("CLSID", &shellopen::class_id())?;
        }
        for (e, prog) in exts() {
            classes.create_subkey(format!(".{e}\\OpenWithProgids"))?.0.set_value(prog, &"")?;
        }
        let (app, _) = classes.create_subkey("Applications\\ArkVid.exe")?;
        app.set_value("FriendlyAppName", &APP)?;
        app.create_subkey("shell\\open\\command")?.0.set_value("", &open)?;
        app.create_subkey("shell\\open\\DropTarget")?.0.set_value("CLSID", &shellopen::class_id())?;
        let (st, _) = app.create_subkey("SupportedTypes")?;
        for (e, _) in exts() {
            st.set_value(format!(".{e}"), &"")?;
        }
        let (cap, _) = sw.create_subkey("ArkVid\\Capabilities")?;
        cap.set_value("ApplicationName", &APP)?;
        cap.set_value("ApplicationDescription", &"Video and music player")?;
        cap.set_value("ApplicationIcon", &icon)?;
        let (fa, _) = cap.create_subkey("FileAssociations")?;
        for (e, prog) in exts() {
            fa.set_value(format!(".{e}"), &prog)?;
        }
        let cap_path = match sandbox() {
            Some(_) => "Software\\ArkVidSandbox\\ArkVid\\Capabilities",
            None => "Software\\ArkVid\\Capabilities",
        };
        sw.create_subkey("RegisteredApplications")?.0.set_value(APP, &cap_path)?;
        let (u, _) = sw.create_subkey(UNINSTALL)?;
        u.set_value("DisplayName", &APP)?;
        u.set_value("DisplayIcon", &icon)?;
        u.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
        u.set_value("Publisher", &APP)?;
        u.set_value("InstallLocation", &exe.parent().map(|p| p.display().to_string()).unwrap_or_default())?;
        u.set_value("UninstallString", &format!("\"{exe_s}\" --uninstall"))?;
        u.set_value("NoModify", &1u32)?;
        u.set_value("NoRepair", &1u32)?;
        let kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
        u.set_value("EstimatedSize", &kb)?;
        Ok(())
    }

    pub fn unregister() -> std::io::Result<()> {
        let sw = software()?;
        let classes = sw.open_subkey_with_flags("Classes", KEY_ALL_ACCESS)?;
        for prog in [PROG_VIDEO, PROG_AUDIO] {
            let _ = classes.delete_subkey_all(prog);
        }
        for (e, _) in exts() {
            if let Ok(k) = classes.open_subkey_with_flags(format!(".{e}\\OpenWithProgids"), KEY_ALL_ACCESS) {
                let _ = k.delete_value(PROG_VIDEO);
                let _ = k.delete_value(PROG_AUDIO);
            }
        }
        let _ = classes.delete_subkey_all("Applications\\ArkVid.exe");
        let _ = sw.delete_subkey_all("ArkVid");
        if let Ok(k) = sw.open_subkey_with_flags("RegisteredApplications", KEY_ALL_ACCESS) {
            let _ = k.delete_value(APP);
        }
        let _ = sw.delete_subkey_all(UNINSTALL);
        Ok(())
    }

    pub fn notify() {
        if sandbox().is_some() {
            return;
        }
        #[link(name = "shell32")]
        extern "system" {
            fn SHChangeNotify(id: i32, flags: u32, a: *const std::ffi::c_void, b: *const std::ffi::c_void);
        }
        unsafe { SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null()) };
    }
}

pub fn is_installed() -> bool {
    #[cfg(windows)]
    {
        reg::is_registered() && installed_exe().exists()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
pub fn install() -> Result<PathBuf, String> {
    let dst = installed_exe();
    std::fs::create_dir_all(install_dir()).map_err(|e| format!("Can't create {}: {e}", install_dir().display()))?;
    if !running_installed() {
        let src = std::env::current_exe().map_err(|e| e.to_string())?;
        if dst.exists() {
            let old = dst.with_extension("old.exe");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&dst, &old);
        }
        std::fs::copy(&src, &dst).map_err(|e| format!("Can't copy to {}: {e}", dst.display()))?;
    }
    for lnk in [start_menu_lnk(), desktop_lnk()].into_iter().flatten() {
        if let Some(d) = lnk.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut l = mslnk::ShellLink::new(&dst).map_err(|e| format!("Can't make a shortcut: {e}"))?;
        l.set_icon_location(Some(dst.display().to_string()));
        l.create_lnk(&lnk).map_err(|e| format!("Can't write {}: {e}", lnk.display()))?;
    }
    reg::register(&dst).map_err(|e| format!("Can't register file types: {e}"))?;
    reg::notify();
    move_portable_ini();
    Ok(dst)
}

/// The portable ini moves to AppData, where it then wins for every copy.
#[cfg(windows)]
fn move_portable_ini() {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let to = crate::config::roaming_dir();
    let _ = std::fs::create_dir_all(&to);
    if let Some(d) = exe_dir {
        let a = d.join(crate::config::INI);
        let b = to.join(crate::config::INI);
        // an AppData ini that already exists wins (every copy reads it already): moving
        // the portable one over it would drop settings kept there, such as the user's
        // own subtitle key
        if a.exists() && !b.exists() && d != to && d != install_dir() {
            if std::fs::rename(&a, &b).is_err() && std::fs::copy(&a, &b).is_ok() {
                let _ = std::fs::remove_file(&a);
            }
        }
    }
    let ini = to.join(crate::config::INI);
    if !ini.exists() {
        let _ = std::fs::write(&ini, "");
    }
}

#[cfg(windows)]
pub fn uninstall() -> Result<(), String> {
    for lnk in [start_menu_lnk(), desktop_lnk()].into_iter().flatten() {
        let _ = std::fs::remove_file(lnk);
    }
    reg::unregister().map_err(|e| format!("Can't remove registry entries: {e}"))?;
    reg::notify();
    let dir = install_dir();
    if running_installed() {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd")
            .raw_arg(format!("/C ping -n 3 127.0.0.1 >NUL & rmdir /S /Q \"{}\"", dir.display()))
            .creation_flags(0x0800_0000)
            .spawn();
    } else {
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(())
}

#[cfg(windows)]
pub fn open_default_apps() {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("cmd")
        .raw_arg("/C start \"\" \"ms-settings:defaultapps?registeredAppUser=ArkVid\"")
        .creation_flags(0x0800_0000)
        .spawn();
}

/// The first-run question, as a native Yes/No box.
#[cfg(windows)]
pub fn ask_install(owner: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONQUESTION, MB_YESNO};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = w("Install ArkVid for your user?\n\nIt copies itself to your programs folder, adds Start menu and desktop shortcuts, and offers itself for video and audio files. No administrator rights needed.\n\nChoose No to keep using this copy as it is.");
    let title = w("ArkVid");
    // its own thread asks: no owner, so it does not disable the window; in front, since
    // nothing else brings it there
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_SETFOREGROUND, MB_TOPMOST};
    unsafe { MessageBoxW(owner as _, text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST) == IDYES }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn sandbox_install_and_uninstall() {
        let _sandbox = crate::config::sandbox_lock();
        let d = std::env::temp_dir().join(format!("arkvid-inst-{}", std::process::id()));
        std::env::set_var("ARKVID_INSTALL_SANDBOX", &d);
        std::env::set_var("ARKVID_APPDATA", d.join("appdata"));
        let exe = install().expect("install");
        assert!(exe.exists());
        assert!(is_installed());
        assert!(d.join("StartMenu").join("ArkVid.lnk").exists());
        uninstall().expect("uninstall");
        assert!(!is_installed());
        let _ = std::fs::remove_dir_all(&d);
    }
}
