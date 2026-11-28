//! Launch hand-over. The user's rule: starting the same exe again opens a new window;
//! starting a different ArkVid exe hands its files to the window already open; a file
//! opened from File Explorer (`--new`, set by the install) always gets a new window.
//! One window per user holds a local socket (named pipe on Windows). A launch sends
//! "open2", its exe and its files; the holder answers "self" for its own exe (the launch
//! opens its own window), else "ok" and plays the files. Older versions send "open" and
//! answer "no" to "open2", so they never take a newer launch.

use std::io::{self, BufRead, BufReader, Write};

use interprocess::local_socket::{prelude::*, GenericNamespaced, Listener, ListenerOptions, Name, Stream};
use winit::event_loop::EventLoopProxy;

use crate::UserEv;

fn name() -> io::Result<Name<'static>> {
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    // a sandboxed test copy (ARKVID_APPDATA) gets its own socket, apart from the user's
    let tag = std::env::var("ARKVID_APPDATA")
        .map(|d| format!("-{:x}", d.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))))
        .unwrap_or_default();
    format!("arkvid-{user}{tag}.sock").to_ns_name::<GenericNamespaced>()
}

/// This process's exe, as compared between launches.
fn own_exe() -> String {
    let p = std::env::current_exe().unwrap_or_default();
    p.canonicalize().unwrap_or(p).display().to_string().to_lowercase()
}

/// Hand `files` to a running ArkVid of another exe; true if it took them (this process
/// should exit). False for no ArkVid, an older one, or one of this same exe.
pub fn forward(files: &[String]) -> bool {
    let mut line = format!("open2\t{}", own_exe());
    for f in files {
        let p = std::path::absolute(f).map(|p| p.display().to_string()).unwrap_or_else(|_| f.clone());
        line.push('\t');
        line.push_str(&p);
    }
    let Ok(n) = name() else { return false };
    let Ok(conn) = Stream::connect(n) else { return false };
    let mut conn = BufReader::new(conn);
    if conn.get_mut().write_all(format!("{line}\n").as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    conn.read_line(&mut reply).is_ok() && reply.trim() == "ok"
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
