//! Crash recovery (ported from ArkImage): a backup waits in a small invisible process.
//!
//! The window holds a connection to the backup and sends its state when it changes:
//! the playlist, the playing file, the position (4 times a second while playing),
//! pause, and the window's place. The backup keeps the newest state in memory. On a
//! normal exit the window sends "bye". If the connection drops without "bye", or the
//! window stops answering for HANG_AFTER, the window crashed: the backup becomes the
//! window, reopens the state at that exact position, and starts a new backup behind
//! itself. After 60 s without a crash the window sends "stable" and the count resets.
//! The third crash in a row ends the chain with an error message.

use std::{
    io::{self, BufRead, BufReader, Write},
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use interprocess::local_socket::{prelude::*, GenericNamespaced, ListenerOptions, Name, Stream};

use crate::log;

pub const MAX_CRASHES: u32 = 3;
pub const STABLE_AFTER: Duration = Duration::from_secs(60);
/// Not answering window messages this long counts as a hang (Windows shows
/// "Not Responding" after 5 s).
pub const HANG_AFTER: Duration = Duration::from_secs(15);

/// One backup per window: the socket carries the window's process ID.
fn name(window_pid: u32) -> io::Result<Name<'static>> {
    socket(window_pid).to_ns_name::<GenericNamespaced>()
}

fn socket(window_pid: u32) -> String {
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    let tag = std::env::var("ARKVID_APPDATA")
        .map(|d| format!("-{:x}", d.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))))
        .unwrap_or_default();
    format!("arkvid-{user}{tag}-backup-{window_pid}.sock")
}

/// What the window looks like and plays, as sent to the backup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub list: Vec<String>,
    pub current: String,
    pub pos: f64,
    pub paused: bool,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub max: bool,
    pub fs: bool,
}

impl State {
    pub fn line(&self) -> String {
        format!(
            "state\t{:.3}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.pos,
            self.paused as u8,
            self.x,
            self.y,
            self.w,
            self.h,
            self.max as u8,
            self.fs as u8,
            self.current,
            self.list.join("\u{1f}")
        )
    }

    pub fn parse(l: &str) -> Option<Self> {
        let mut it = l.strip_prefix("state\t")?.splitn(10, '\t');
        Some(State {
            pos: it.next()?.parse().ok()?,
            paused: it.next()? == "1",
            x: it.next()?.parse().ok()?,
            y: it.next()?.parse().ok()?,
            w: it.next()?.parse().ok()?,
            h: it.next()?.parse().ok()?,
            max: it.next()? == "1",
            fs: it.next()? == "1",
            current: it.next()?.to_string(),
            list: it.next().unwrap_or("").split('\u{1f}').filter(|s| !s.is_empty()).map(String::from).collect(),
        })
    }
}

/// What a backup hands to `main` when it takes over.
pub struct Takeover {
    pub crashes: u32,
    pub state: State,
}

/// Run as the backup: wait for the window to end. Some when it crashed or hung and
/// this process should become the window; None when it exited normally.
pub fn run_backup(mut crashes: u32, window_pid: u32) -> Option<Takeover> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let conn = loop {
        if let Ok(c) = name(window_pid).and_then(Stream::connect) {
            break c;
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    log(&format!("backup connected, crash count {crashes}"));
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        let mut r = BufReader::new(conn);
        loop {
            let mut line = String::new();
            match r.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(None);
                    return;
                }
                Ok(_) => {
                    if tx.send(Some(line.trim_end_matches(['\r', '\n']).to_string())).is_err() {
                        return;
                    }
                }
            }
        }
    });
    let mut pid: Option<u32> = None;
    let mut state: Option<State> = None;
    let mut hung_since: Option<Instant> = None;
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(None) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                log("window ended without saying bye");
                break;
            }
            Ok(Some(l)) => match { hang::heard(); l.as_str() } {
                "bye" => return None,
                "stable" => crashes = 0,
                _ => {
                    if let Some(n) = l.strip_prefix("pid ") {
                        pid = n.parse().ok();
                    } else if let Some(s) = State::parse(&l) {
                        state = Some(s);
                    }
                }
            },
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(p) = pid {
            if hang::not_responding(p) {
                let since = *hung_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= HANG_AFTER {
                    log(&format!("window {p} not answering for {:.1} s: dump and end it", since.elapsed().as_secs_f64()));
                    hang::dump_and_kill(p);
                    break;
                }
            } else {
                hung_since = None;
            }
        }
    }
    crashes += 1;
    if crashes >= MAX_CRASHES {
        crate::show_error(&format!("ArkVid crashed {MAX_CRASHES} times in a row and was not restarted."));
        return None;
    }
    let state = state?;
    if state.current.is_empty() && state.list.is_empty() {
        return None;
    }
    log(&format!("taking over at {:.3} s of {}", state.pos, state.current));
    Some(Takeover { crashes, state })
}

#[cfg(windows)]
mod hang {
    use std::ffi::c_void;

    /// Windows asks the window directly (not_responding); lines need no note.
    pub fn heard() {}

    type Hwnd = *mut c_void;
    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(Hwnd, isize) -> i32, l: isize) -> i32;
        fn GetWindowThreadProcessId(h: Hwnd, pid: *mut u32) -> u32;
        fn IsWindowVisible(h: Hwnd) -> i32;
        fn SendMessageTimeoutW(h: Hwnd, msg: u32, w: usize, l: isize, flags: u32, ms: u32, res: *mut usize) -> isize;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn TerminateProcess(h: *mut c_void, code: u32) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    #[link(name = "dbghelp")]
    extern "system" {
        fn MiniDumpWriteDump(p: *mut c_void, pid: u32, file: *mut c_void, ty: u32, e: *const c_void, u: *const c_void, c: *const c_void) -> i32;
    }

    extern "system" fn collect(h: Hwnd, l: isize) -> i32 {
        let v = unsafe { &mut *(l as *mut (u32, Vec<Hwnd>)) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid == v.0 && unsafe { IsWindowVisible(h) } != 0 {
            v.1.push(h);
        }
        1
    }

    /// True when the process has visible windows and none of them answers within 1 s.
    /// A modal file dialog keeps answering, so it never counts.
    pub fn not_responding(pid: u32) -> bool {
        let mut v: (u32, Vec<Hwnd>) = (pid, Vec::new());
        unsafe { EnumWindows(collect, &mut v as *mut _ as isize) };
        if v.1.is_empty() {
            return false;
        }
        v.1.iter().all(|&h| {
            let mut r = 0usize;
            // WM_NULL, SMTO_ABORTIFHUNG
            unsafe { SendMessageTimeoutW(h, 0, 0, 0, 0x2, 1000, &mut r) == 0 }
        })
    }

    /// Write hang-<unix time>.dmp in the local app folder (newest 3 kept), then end the process.
    pub fn dump_and_kill(pid: u32) {
        use std::os::windows::io::AsRawHandle;
        // PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_TERMINATE
        let h = unsafe { OpenProcess(0x0400 | 0x0010 | 0x0001, 0, pid) };
        if h.is_null() {
            return;
        }
        let dir = crate::config::local_dir();
        let _ = std::fs::create_dir_all(&dir);
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if let Ok(f) = std::fs::File::create(dir.join(format!("hang-{secs}.dmp"))) {
            // MiniDumpWithDataSegs | MiniDumpWithHandleData | MiniDumpWithThreadInfo
            unsafe { MiniDumpWriteDump(h, pid, f.as_raw_handle() as _, 0x1 | 0x4 | 0x1000, std::ptr::null(), std::ptr::null(), std::ptr::null()) };
        }
        let mut dumps: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("hang-") && n.ends_with(".dmp")))
            .collect();
        dumps.sort();
        while dumps.len() > 3 {
            let _ = std::fs::remove_file(dumps.remove(0));
        }
        unsafe {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

/// macOS: the window's main queue sends "alive" each second (Guard::start), also while a
/// modal panel runs. Two seconds without any line from the window counts as not
/// answering; HANG_AFTER of that ends it.
#[cfg(not(windows))]
mod hang {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST_MS: AtomicU64 = AtomicU64::new(0);

    fn now_ms() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }
    pub fn heard() {
        LAST_MS.store(now_ms(), Ordering::Relaxed);
    }
    pub fn not_responding(_pid: u32) -> bool {
        let last = LAST_MS.load(Ordering::Relaxed);
        last != 0 && now_ms().saturating_sub(last) > 2000
    }
    /// Save a sample of every thread as hang-<unix time>.txt (newest 3 kept), then end it.
    pub fn dump_and_kill(pid: u32) {
        let dir = crate::config::local_dir();
        let _ = std::fs::create_dir_all(&dir);
        let secs = now_ms() / 1000;
        let _ = std::process::Command::new("/usr/bin/sample")
            .args([&pid.to_string(), "1", "-file"])
            .arg(dir.join(format!("hang-{secs}.txt")))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let mut dumps: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("hang-") && n.ends_with(".txt")))
            .collect();
        dumps.sort();
        while dumps.len() > 3 {
            let _ = std::fs::remove_file(dumps.remove(0));
        }
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        unsafe { kill(pid as i32, 9) };
    }
}

/// macOS: once a second, the main queue sends "alive" to the backup. A frozen main
/// thread sends nothing; a modal panel still runs the main queue.
#[cfg(target_os = "macos")]
fn alive_from_main_queue(conn: Arc<Mutex<Option<Stream>>>) {
    extern "C" {
        static _dispatch_main_q: u8;
        fn dispatch_async_f(q: *const u8, ctx: *mut std::ffi::c_void, f: extern "C" fn(*mut std::ffi::c_void));
    }
    extern "C" fn send(ctx: *mut std::ffi::c_void) {
        let conn = unsafe { Box::from_raw(ctx as *mut Arc<Mutex<Option<Stream>>>) };
        if let Some(c) = conn.lock().unwrap().as_mut() {
            let _ = c.write_all(b"alive\n");
        };
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let ctx = Box::into_raw(Box::new(conn.clone())) as *mut std::ffi::c_void;
        unsafe { dispatch_async_f(&_dispatch_main_q, ctx, send) };
    });
}

/// The window's end: listens for its backup, keeps one running, and sends it the state.
pub struct Guard {
    conn: Arc<Mutex<Option<Stream>>>,
    child: Option<Child>,
    crashes: u32,
    started: Instant,
    stable_sent: bool,
    last_spawn: Instant,
    sent: Option<State>,
}

impl Guard {
    /// Listen and spawn the first backup. `crashes` carries over from a takeover.
    pub fn start(crashes: u32) -> Option<Self> {
        let listener = ListenerOptions::new().name(name(std::process::id()).ok()?).try_overwrite(cfg!(unix)).create_sync().ok()?;
        let conn: Arc<Mutex<Option<Stream>>> = Arc::new(Mutex::new(None));
        let c2 = conn.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().filter_map(Result::ok) {
                let _ = s.write_all(format!("pid {}\n", std::process::id()).as_bytes());
                *c2.lock().unwrap() = Some(s);
            }
        });
        #[cfg(target_os = "macos")]
        alive_from_main_queue(conn.clone());
        let mut g = Guard { conn, child: None, crashes, started: Instant::now(), stable_sent: false, last_spawn: Instant::now(), sent: None };
        g.spawn();
        Some(g)
    }

    fn spawn(&mut self) {
        let Ok(exe) = std::env::current_exe() else { return };
        self.child = Command::new(exe).args(["--backup", &self.crashes.to_string(), &std::process::id().to_string()]).spawn().ok();
        self.last_spawn = Instant::now();
    }

    fn send(&self, msg: &str) -> bool {
        match self.conn.lock().unwrap().as_mut() {
            Some(c) => c.write_all(format!("{msg}\n").as_bytes()).is_ok() && c.flush().is_ok(),
            None => false,
        }
    }

    /// Send the state if it changed since the last send.
    pub fn state(&mut self, s: State) {
        if self.sent.as_ref() != Some(&s) && self.send(&s.line()) {
            self.sent = Some(s);
        }
    }

    /// Call now and then: replaces a backup that died, and reports stability.
    pub fn tick(&mut self) {
        if let Some(ch) = self.child.as_mut() {
            if let Ok(Some(_)) = ch.try_wait() {
                if self.last_spawn.elapsed() > Duration::from_secs(1) {
                    *self.conn.lock().unwrap() = None;
                    self.sent = None;
                    self.spawn();
                    self.stable_sent = false;
                }
            }
        }
        if !self.stable_sent && self.started.elapsed() >= STABLE_AFTER && self.send("stable") {
            self.crashes = 0;
            self.stable_sent = true;
        }
    }

    /// Normal exit: tell the backup to stand down.
    pub fn bye(&mut self) {
        self.send("bye");
        // a Unix socket's file outlives the process: one stayed in /tmp for each window
        #[cfg(target_os = "macos")]
        let _ = std::fs::remove_file(format!("/tmp/{}", socket(std::process::id())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_line_round_trips() {
        let s = State {
            list: vec!["C:\\a b.mkv".into(), "D:\\c.mp4".into()],
            current: "D:\\c.mp4".into(),
            pos: 83.417,
            paused: true,
            x: -8,
            y: 20,
            w: 1280,
            h: 720,
            max: false,
            fs: true,
        };
        assert_eq!(State::parse(&s.line()), Some(s));
    }
}
