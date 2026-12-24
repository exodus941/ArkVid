#![allow(dead_code)] // binding surface used by later milestones
//! Thin libmpv binding. The DLL loads at run time, so the exe can carry it
//! embedded and unpack it on first run (SPEC: Platform and packaging).

use libloading::{Library, Symbol};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

type Handle = *mut c_void;

#[repr(C)]
pub struct RawEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

pub const EVENT_NONE: c_int = 0;
pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_CLIENT_MESSAGE: c_int = 16;
pub const EVENT_AUDIO_RECONFIG: c_int = 18;
pub const EVENT_PLAYBACK_RESTART: c_int = 21;

pub struct Mpv {
    _lib: Library,
    h: Handle,
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    command: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    command_async: unsafe extern "C" fn(Handle, u64, *mut *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut RawEvent,
    wakeup: unsafe extern "C" fn(Handle),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    terminate_destroy: unsafe extern "C" fn(Handle),
}

// mpv's client API is thread-safe for one handle.
unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

/// Where to look for libmpv-2.dll: beside the exe, then the dev vendor folder.
pub fn dll_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        #[cfg(windows)]
        v.push(d.join("libmpv-2.dll"));
        // macOS: the bundle's Frameworks folder (Contents/MacOS/../Frameworks)
        #[cfg(target_os = "macos")]
        v.push(d.join("../Frameworks/libmpv.2.dylib"));
    }
    // macOS: Homebrew's mpv (Apple silicon, then Intel)
    #[cfg(target_os = "macos")]
    v.extend(["/opt/homebrew/lib/libmpv.2.dylib", "/usr/local/lib/libmpv.2.dylib"].map(PathBuf::from));
    // a build without the packed libmpv looks in the source tree; a packed build must
    // not carry that path (it holds the builder's user name)
    #[cfg(all(windows, not(arkvid_embed_mpv)))]
    v.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/mpv/libmpv-2.dll"));
    v
}

fn cs(s: &str) -> CString {
    CString::new(s).expect("no NUL in mpv string")
}

impl Mpv {
    /// Load the DLL, create a handle, apply `opts` before init, then initialize.
    pub fn new(dll: Option<&Path>, opts: &[(&str, &str)]) -> Result<Self, String> {
        let path = dll
            .map(Path::to_path_buf)
            .into_iter()
            .chain(dll_candidates())
            .find(|p| p.exists())
            .ok_or("libmpv not found")?;
        unsafe {
            let lib = Library::new(&path).map_err(|e| format!("load {}: {e}", path.display()))?;
            macro_rules! sym {
                ($n:literal) => {{
                    let s: Symbol<*const c_void> =
                        lib.get(concat!($n, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $n))?;
                    std::mem::transmute(*s)
                }};
            }
            let create: unsafe extern "C" fn() -> Handle = sym!("mpv_create");
            let initialize: unsafe extern "C" fn(Handle) -> c_int = sym!("mpv_initialize");
            let m = Mpv {
                h: create(),
                set_option_string: sym!("mpv_set_option_string"),
                set_property_string: sym!("mpv_set_property_string"),
                get_property_string: sym!("mpv_get_property_string"),
                free: sym!("mpv_free"),
                command: sym!("mpv_command"),
                command_async: sym!("mpv_command_async"),
                wait_event: sym!("mpv_wait_event"),
                wakeup: sym!("mpv_wakeup"),
                error_string: sym!("mpv_error_string"),
                terminate_destroy: sym!("mpv_terminate_destroy"),
                _lib: lib,
            };
            if m.h.is_null() {
                return Err("mpv_create failed".into());
            }
            for (k, v) in opts {
                let rc = (m.set_option_string)(m.h, cs(k).as_ptr(), cs(v).as_ptr());
                // an option this libmpv lacks is skipped, not fatal: the Mac build has
                // no Lua, so osc and ytdl do not exist there (both once stopped a start)
                if rc == -5 {
                    crate::log(&format!("mpv: no option {k}, skipped"));
                    continue;
                }
                m.check(rc, k)?;
            }
            m.check(initialize(m.h), "initialize")?;
            Ok(m)
        }
    }

    fn check(&self, rc: c_int, what: &str) -> Result<(), String> {
        if rc >= 0 {
            return Ok(());
        }
        let msg = unsafe { CStr::from_ptr((self.error_string)(rc)) }.to_string_lossy();
        Err(format!("mpv {what}: {msg}"))
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<CString> = args.iter().map(|a| cs(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        self.check(unsafe { (self.command)(self.h, ptrs.as_mut_ptr()) }, args[0])
    }

    /// Set a property without waiting for mpv to apply it.
    pub fn set_async(&self, name: &str, value: &str) -> Result<(), String> {
        let owned = [cs("set"), cs(name), cs(value)];
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        self.check(unsafe { (self.command_async)(self.h, 0, ptrs.as_mut_ptr()) }, name)
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let rc = unsafe { (self.set_property_string)(self.h, cs(name).as_ptr(), cs(value).as_ptr()) };
        self.check(rc, name)
    }

    pub fn get(&self, name: &str) -> Option<String> {
        unsafe {
            let p = (self.get_property_string)(self.h, cs(name).as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.free)(p.cast());
            Some(s)
        }
    }

    /// Block up to `timeout` s; returns the event id (EVENT_NONE on timeout).
    pub fn wait_event(&self, timeout: f64) -> c_int {
        self.wait_event_args(timeout).0
    }

    /// As `wait_event`, plus the arguments of a client message (script-message).
    pub fn wait_event_args(&self, timeout: f64) -> (c_int, Vec<String>) {
        unsafe {
            let ev = &*(self.wait_event)(self.h, timeout);
            let mut args = Vec::new();
            if ev.event_id == EVENT_CLIENT_MESSAGE && !ev.data.is_null() {
                #[repr(C)]
                struct Msg {
                    num_args: c_int,
                    args: *const *const c_char,
                }
                let m = &*(ev.data as *const Msg);
                for i in 0..m.num_args as usize {
                    args.push(CStr::from_ptr(*m.args.add(i)).to_string_lossy().into_owned());
                }
            }
            (ev.event_id, args)
        }
    }

    pub fn wakeup(&self) {
        unsafe { (self.wakeup)(self.h) }
    }

    /// The raw handle, for the render API (mac_video.rs).
    pub fn handle(&self) -> *mut c_void {
        self.h
    }

    /// Another libmpv function by name.
    pub fn sym(&self, name: &str) -> Option<*const c_void> {
        let n = CString::new(name).ok()?;
        unsafe { self._lib.get::<*const c_void>(n.as_bytes_with_nul()).ok().map(|s| *s) }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        crate::mac_video::free(self.h);
        unsafe { (self.terminate_destroy)(self.h) }
    }
}
