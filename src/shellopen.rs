//! Files from Explorer, taken by the open window itself (Windows).
//!
//! A file type's command starts a second ArkVid only to pass the file on: 400 to 560 ms, where
//! a drop on the window takes none (the user, 2026-12-30). So the file types also name a COM
//! class (`shell\open\DropTarget`), and each window serves it: Explorer hands the files over
//! as a drop, a whole selection in one call. The class has no server in the registry on
//! purpose: with no window open Explorer finds nobody, and runs the command as before.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::{implement, IUnknown, Interface, Ref, BOOL, GUID};
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER, POINTL};
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use winit::event_loop::EventLoopProxy;

use crate::{ipc, UserEv};

/// The class Explorer asks for. A sandboxed test copy (ARKVID_APPDATA) has its own, so a
/// test never takes the user's files.
pub fn class_id() -> String {
    format!("{{{:?}}}", guid())
}

fn guid() -> GUID {
    let end = if std::env::var_os("ARKVID_APPDATA").is_some() { 0xF8 } else { 0xF7 };
    GUID::from_values(0x6E1F0C52, 0x7B1D, 0x4B0E, [0x9A, 0x53, 0x3C, 0x0B, 0x7D, 0x5A, 0x41, end])
}

static WINDOW: OnceLock<EventLoopProxy<UserEv>> = OnceLock::new();
/// COM's number for the class while it is served, else 0.
static SERVED: AtomicU32 = AtomicU32::new(0);

fn arrived(files: Vec<String>) {
    crate::log(&format!("explorer drop: {} files", files.len()));
    let claim = ipc::Claim::default();
    let sent = WINDOW.get().is_some_and(|p| p.send_event(UserEv::ShellOpen(files.clone(), claim.clone())).is_ok());
    // a frozen window must not swallow them: not taken in time, a launch of its own looks
    // for another window or becomes one
    std::thread::spawn(move || {
        if sent {
            std::thread::sleep(ipc::ANSWER_WITHIN);
        }
        if claim.take() {
            crate::log("explorer drop: not taken, a new launch has it");
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--new").args(&files).spawn();
            }
        }
    });
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, out: *mut *mut core::ffi::c_void) -> windows::core::Result<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = std::ptr::null_mut() };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let t: IDropTarget = Target.into();
        unsafe { t.query(iid, out) }.ok()
    }
    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[implement(IDropTarget)]
struct Target;

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, _: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        if !effect.is_null() {
            unsafe { *effect = DROPEFFECT_COPY };
        }
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        if !effect.is_null() {
            unsafe { *effect = DROPEFFECT_COPY };
        }
        Ok(())
    }
    fn DragLeave(&self) -> windows::core::Result<()> {
        Ok(())
    }
    /// Explorer waits for this call: it only reads the names and passes them on.
    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let files = names(data.ok()?)?;
        if !effect.is_null() {
            unsafe { *effect = DROPEFFECT_COPY };
        }
        if !files.is_empty() {
            arrived(files);
        }
        Ok(())
    }
}

fn names(data: &IDataObject) -> windows::core::Result<Vec<String>> {
    let want = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    unsafe {
        let mut m = data.GetData(&want)?;
        let h = HDROP(m.u.hGlobal.0);
        let files = (0..DragQueryFileW(h, u32::MAX, None))
            .map(|i| {
                let mut buf = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                let n = DragQueryFileW(h, i, Some(&mut buf)) as usize;
                String::from_utf16_lossy(&buf[..n])
            })
            .collect();
        ReleaseStgMedium(&mut m);
        Ok(files)
    }
}

/// This window takes Explorer's files from now on. The calls come on COM's own threads.
pub fn serve(proxy: EventLoopProxy<UserEv>) {
    if WINDOW.set(proxy).is_err() {
        return;
    }
    std::thread::spawn(|| unsafe {
        // this thread keeps the multi-threaded apartment alive; it ends with the process
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IClassFactory = Factory.into();
        match CoRegisterClassObject(&guid(), &f, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) {
            Ok(n) => SERVED.store(n, Ordering::SeqCst),
            Err(e) => crate::log(&format!("explorer class: {e}")),
        }
        loop {
            std::thread::park();
        }
    });
}

/// This window closes: Explorer finds the next one, or runs the command.
pub fn stop() {
    let n = SERVED.swap(0, Ordering::SeqCst);
    if n == 0 {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = CoRevokeClassObject(n);
        CoUninitialize();
        let _ = tx.send(());
    });
    // never holds up the closing window
    let _ = rx.recv_timeout(Duration::from_secs(1));
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_registry_name_of_the_class() {
        let _lock = crate::config::sandbox_lock();
        let id = super::class_id();
        assert!(id.starts_with("{6E1F0C52-7B1D-4B0E-9A53-3C0B7D5A41F") && id.ends_with('}') && id.len() == 38, "{id}");
    }
}
