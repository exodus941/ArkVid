//! One ArkVid window per user (as ArkImage). A launch first hands its files to a
//! running ArkVid over a local socket (named pipe on Windows) and exits; that window
//! plays them in place of the current video. If no ArkVid answers, this one listens.
//! Protocol: one line "open" plus a tab and an absolute path per file, answered "ok".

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

/// Hand `files` to a running ArkVid; true if one took them (this process should exit).
pub fn forward(files: &[String]) -> bool {
    let mut line = String::from("open");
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
    ListenerOptions::new().name(name().ok()?).try_overwrite(cfg!(unix)).create_sync().ok()
}

/// Serve requests on a background thread, as events for the window.
pub fn serve(listener: Listener, proxy: EventLoopProxy<UserEv>) {
    std::thread::spawn(move || {
        for conn in listener.incoming().filter_map(Result::ok) {
            let mut conn = BufReader::new(conn);
            let mut line = String::new();
            if conn.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.trim_end_matches(['\r', '\n']).split('\t');
            let ok = parts.next() == Some("open") && proxy.send_event(UserEv::Open(parts.map(String::from).collect())).is_ok();
            let _ = conn.get_mut().write_all(if ok { b"ok\n" } else { b"no\n" });
        }
    });
}
