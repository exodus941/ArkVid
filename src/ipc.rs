//! Launch hand-over. With Multi-instance mode off (the default; the user, 2026-12-29) a
//! launch gives its files to the window opened last and ends: that window plays them in
//! place of what it had. Each window has a socket of its own for that, and a file named
//! after it (when it opened, its process ID) in the app folder's `windows`.
//!
//! With the mode on: starting the same exe again opens a new window;
//! starting a different ArkVid exe hands its files to the window already open; a file
//! opened from File Explorer (`--new`, set by the install) always gets a new window.
//! One window per user holds a local socket (named pipe on Windows). A launch sends
//! "open2", its exe and its files; the holder answers "self" for its own exe (the launch
//! opens its own window), else "ok" and plays the files. Older versions send "open" and
//! answer "no" to "open2", so they never take a newer launch.

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use interprocess::local_socket::{prelude::*, GenericNamespaced, Listener, ListenerOptions, Name, Stream};
use winit::event_loop::EventLoopProxy;

use crate::UserEv;

fn name() -> io::Result<Name<'static>> {
    socket("").to_ns_name::<GenericNamespaced>()
}

/// How long a window may take to answer. A frozen one must not swallow the files: its
/// backup ends it after 15 s (backup.rs) and does not know of them.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// Files sent to a window belong to whoever takes this first: the window's main thread, or
/// its socket thread, which then tells the sender to look further.
#[derive(Clone, Debug, Default)]
pub struct Claim(Arc<AtomicBool>);

impl Claim {
    pub fn take(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
    pub fn taken(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The user's socket name with `part` in it.
fn socket(part: &str) -> String {
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    // a sandboxed test copy (ARKVID_APPDATA) gets its own socket, apart from the user's
    let tag = std::env::var("ARKVID_APPDATA")
        .map(|d| format!("-{:x}", d.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))))
        .unwrap_or_default();
    format!("arkvid-{user}{tag}{part}.sock")
}

/// This window's file in `windows`, while it is open.
static MINE: Mutex<Option<PathBuf>> = Mutex::new(None);

fn windows_dir() -> PathBuf {
    crate::config::local_dir().join("windows")
}

/// The open windows' names, the one opened last first. Some may have ended in a crash.
fn windows() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(windows_dir())
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".window").map(String::from)).collect())
        .unwrap_or_default();
    v.sort_unstable();
    v.reverse();
    v
}

/// The window `w` is gone: its file, and on the Mac its socket's file, go too.
fn forget(w: &str) {
    let _ = std::fs::remove_file(windows_dir().join(format!("{w}.window")));
    #[cfg(target_os = "macos")]
    let _ = std::fs::remove_file(format!("/tmp/{}", socket(&format!("-w{w}"))));
}

/// One launch at a time looks for a window and then becomes one: several files opened at
/// once from Explorer start several processes, and each would find none. Held until dropped.
pub fn turn() -> Option<std::fs::File> {
    let _ = std::fs::create_dir_all(windows_dir());
    let f = std::fs::File::create(windows_dir().join("launch.lock")).ok()?;
    let t0 = Instant::now();
    while f.try_lock().is_err() {
        if t0.elapsed() > Duration::from_secs(3) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Some(f)
}

/// Now, in ms since 1970.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// When this process was made, in the same ms. Explorer makes the processes of one selection
/// right after each other; when their files arrive says little, a starting window takes them late.
pub fn born() -> u64 {
    #[cfg(windows)]
    let age = crate::process_age_ms();
    #[cfg(not(windows))]
    let age = crate::START.get().map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
    now_ms().saturating_sub(age)
}

fn absolute(files: &[String]) -> Vec<String> {
    files.iter().map(|f| std::path::absolute(f).map(|p| p.display().to_string()).unwrap_or_else(|_| f.clone())).collect()
}

/// macOS allows a tab or a line break in a file name, and both end a name in a request.
/// Windows allows neither, and its paths stay as they are.
fn escape(f: &str) -> String {
    if cfg!(windows) {
        return f.to_string();
    }
    f.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

fn unescape(f: &str) -> String {
    if cfg!(windows) {
        return f.to_string();
    }
    let (mut out, mut it) = (String::new(), f.chars());
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// `files`, tab separated after `head`.
fn request(head: &str, files: &[String]) -> String {
    let mut line = head.to_string();
    for f in files {
        line.push('\t');
        line.push_str(f);
    }
    line.push('\n');
    line
}

/// Send `line` to a socket and read the one-line answer.
fn ask(name: Name<'static>, line: &str) -> io::Result<String> {
    let mut conn = BufReader::new(Stream::connect(name)?);
    conn.get_mut().write_all(line.as_bytes())?;
    let mut reply = String::new();
    conn.read_line(&mut reply)?;
    Ok(reply.trim().to_string())
}

/// Play `files` in the window opened last (none: only bring it to the front); false with
/// no window open, or when this very window is the one. A window that ended without a word
/// is forgotten, and the next one asked; so is the next after one that does not answer.
pub fn open_in_newest(files: &[String]) -> bool {
    let names = absolute(files).iter().map(|f| escape(f)).collect::<Vec<_>>();
    let line = request(&format!("play2\t{}", born()), &names);
    // windows before 1.3.3 know only this one, and say "no" to the other at once
    let old = request("play", &names);
    let own = format!("-{}", std::process::id());
    for w in windows() {
        // the caller plays them itself; asking here would wait for the thread that asks
        if w.ends_with(&own) {
            return false;
        }
        // this process was started by the user's click: it may pass the foreground on
        #[cfg(windows)]
        if let Some(pid) = w.rsplit('-').next().and_then(|p| p.parse().ok()) {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
        }
        #[cfg(target_os = "macos")]
        if let Some(pid) = w.rsplit('-').next().and_then(|p| p.parse().ok()) {
            crate::mac::yield_front_to(pid);
        }
        let addr = || socket(&format!("-w{w}")).to_ns_name::<GenericNamespaced>();
        let Ok(n) = addr() else { continue };
        let t0 = Instant::now();
        let mut answer = ask(n, &line);
        if answer.as_deref().is_ok_and(|r| r == "no") && t0.elapsed() < Duration::from_millis(500) {
            if let Ok(n) = addr() {
                answer = ask(n, &old);
            }
        }
        match answer {
            Ok(r) if r == "ok" => return true,
            // open, but closing or frozen
            Ok(_) => {}
            Err(_) => forget(&w),
        }
    }
    false
}

/// This process becomes a window: its socket, and its file for later launches to find.
pub fn register() -> Option<Listener> {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let w = format!("{ms:016}-{}", std::process::id());
    let n = socket(&format!("-w{w}")).to_ns_name::<GenericNamespaced>().ok()?;
    let l = ListenerOptions::new().name(n).try_overwrite(cfg!(unix)).create_sync().ok()?;
    let f = windows_dir().join(format!("{w}.window"));
    std::fs::create_dir_all(windows_dir()).and_then(|_| std::fs::write(&f, own_exe())).ok()?;
    *MINE.lock().unwrap() = Some(f);
    Some(l)
}

/// The window closes: later launches pass it by.
pub fn unregister() {
    if let Some(f) = MINE.lock().unwrap().take() {
        if let Some(w) = f.file_stem() {
            forget(&w.to_string_lossy());
        }
    }
}

/// Answer launches for this window, on a thread of its own.
pub fn serve_window(listener: Option<Listener>, proxy: EventLoopProxy<UserEv>) {
    let Some(listener) = listener else { return };
    std::thread::spawn(move || {
        for conn in listener.incoming().filter_map(Result::ok) {
            let mut conn = BufReader::new(conn);
            let mut line = String::new();
            if conn.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.trim_end_matches(['\r', '\n']).split('\t');
            let open = MINE.lock().unwrap().is_some();
            let claim = Claim::default();
            // "play" is a launch of a version before 1.3.3, which does not say when it was made
            let made = match parts.next() {
                Some("play2") => parts.next().and_then(|t| t.parse().ok()),
                Some("play") => Some(now_ms()),
                _ => None,
            };
            let sent = open && made.is_some_and(|t| proxy.send_event(UserEv::OpenHere(parts.map(unescape).collect(), t, claim.clone())).is_ok());
            let t0 = Instant::now();
            while sent && !claim.taken() && t0.elapsed() < ANSWER_WITHIN {
                std::thread::sleep(Duration::from_millis(5));
            }
            // not taken by now: this takes them back, and the sender asks the next window
            let ok = sent && !claim.take();
            let _ = conn.get_mut().write_all(if ok { b"ok\n" } else { b"no\n" });
        }
    });
}

/// This process's exe, as compared between launches.
fn own_exe() -> String {
    let p = std::env::current_exe().unwrap_or_default();
    p.canonicalize().unwrap_or(p).display().to_string().to_lowercase()
}

/// Hand `files` to a running ArkVid of another exe; true if it took them (this process
/// should exit). False for no ArkVid, an older one, or one of this same exe.
pub fn forward(files: &[String]) -> bool {
    let Ok(n) = name() else { return false };
    ask(n, &request(&format!("open2\t{}", own_exe()), &absolute(files))).is_ok_and(|r| r == "ok")
}

/// Claim the socket; None if another process holds it.
pub fn listen() -> Option<Listener> {
    // a Unix socket file outlives a crashed holder, so it is overwritten; but only when
    // nobody answers on it, or each launch would take the socket from the open window
    #[cfg(unix)]
    if Stream::connect(name().ok()?).is_ok() {
        return None;
    }
    ListenerOptions::new().name(name().ok()?).try_overwrite(cfg!(unix)).create_sync().ok()
}

/// Serve requests on a background thread, as events for the window. A window without
/// the socket claims it once the holder ends, so a later launch still finds one.
pub fn serve(listener: Option<Listener>, proxy: EventLoopProxy<UserEv>) {
    std::thread::spawn(move || {
        let listener = match listener {
            Some(l) => l,
            None => loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if let Some(l) = listen() {
                    break l;
                }
            },
        };
        let me = own_exe();
        for conn in listener.incoming().filter_map(Result::ok) {
            let mut conn = BufReader::new(conn);
            let mut line = String::new();
            if conn.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.trim_end_matches(['\r', '\n']).split('\t');
            let reply: &[u8] = match parts.next() {
                Some("open2") if parts.next() == Some(me.as_str()) => b"self\n",
                Some("open2") | Some("open") => {
                    if proxy.send_event(UserEv::Open(parts.map(String::from).collect())).is_ok() {
                        b"ok\n"
                    } else {
                        b"no\n"
                    }
                }
                _ => b"no\n",
            };
            let _ = conn.get_mut().write_all(reply);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_cross_the_socket_whole() {
        for f in ["/a/b.mp4", "/a\\tb/c\\.mp4"] {
            assert_eq!(super::unescape(&super::escape(f)), f);
        }
        #[cfg(unix)]
        for f in ["/a\tb/c\nd\r.mp4", "/\\\t\\n"] {
            let e = super::escape(f);
            assert!(!e.contains(['\t', '\n', '\r']));
            assert_eq!(super::unescape(&e), f);
        }
    }
}
