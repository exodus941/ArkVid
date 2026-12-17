//! Errors in plain words. Every error the window shows goes through `plain`: a message
//! ArkVid wrote stays as it is; a library's or the system's text becomes a sentence a
//! person can act on, and the raw text goes to the log. Why: the subtitle panel showed
//! "json: expected value at line 1 column 1" (0.7.9).

/// Words that only a library or the system writes.
const TECHNICAL: &[&str] = &[
    "json", "os error", "line 1", "column", "transport", "io:", "zstd", "patch:", "ffmpeg", "ffprobe", "stream", "decoder", "dns", "tls",
    "status code", "http", "utf-8", "utf8", "expected", "eof", "panicked", "unwrap", "kind:", "::", "{", "}", "0x", "errno", "hresult", "ret=", "invalid",
    "failed to", "error:", "libmpv", "dll", "symbol", "archive",
];

fn technical(raw: &str) -> bool {
    let l = raw.to_lowercase();
    TECHNICAL.iter().any(|t| l.contains(t))
}

/// The cause in words, from the raw text; None when nothing fits.
fn cause(raw: &str) -> Option<String> {
    let l = raw.to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| l.contains(w));
    if has(&["os error 5)", "access is denied", "permission denied"]) {
        return Some("Windows refused access to the file or folder.".into());
    }
    if has(&["os error 112", "not enough space", "disk full", "no space"]) {
        return Some("The disk is full.".into());
    }
    if has(&["os error 32", "being used by another process"]) {
        return Some("Another program is using the file.".into());
    }
    if has(&["os error 2)", "os error 3)", "cannot find the", "no such file"]) {
        return Some("A file it needs is missing.".into());
    }
    if let Some(i) = l.find("status").map(|i| &l[i..]) {
        if let Some(code) = i.split(|c: char| !c.is_ascii_digit()).find_map(|w| w.parse::<u16>().ok().filter(|n| (400..600).contains(n))) {
            return Some(match code {
                500.. => "The server has a problem. Try again later.".into(),
                404 => "The server does not have it any more.".into(),
                429 => "Too many requests. Try again in a minute.".into(),
                _ => format!("The server refused the request (error {code})."),
            });
        }
    }
    if has(&["dns", "resolve", "connect", "timed out", "timeout", "transport", "tls", "host", "network", "connection"]) {
        return Some("No connection to the server. Check the internet connection.".into());
    }
    if has(&["json", "expected value", "eof"]) {
        return Some("The server did not answer properly. Try again in a minute.".into());
    }
    None
}

/// `raw` for the screen. `what` names the action that failed, as "Export failed".
pub fn plain(what: &str, raw: &str) -> String {
    let raw = raw.trim();
    if !technical(raw) && !raw.is_empty() {
        return raw.to_string();
    }
    crate::log(&format!("error ({what}): {raw}"));
    match cause(raw) {
        Some(c) => format!("{what}. {c}"),
        None => format!("{what}. Try again; if it happens again, restart ArkVid."),
    }
}

/// A line in `freeze.log`. Past 1 MB the log starts over, so it never grows without end.
pub fn note(line: &str) {
    use std::io::Write;
    let d = crate::config::local_dir();
    let _ = std::fs::create_dir_all(&d);
    let p = d.join("freeze.log");
    if std::fs::metadata(&p).map(|m| m.len() > 1 << 20).unwrap_or(false) {
        let _ = std::fs::remove_file(&p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "ArkVid {}: {line}", env!("CARGO_PKG_VERSION"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_messages_stay_as_they_are() {
        // every message ArkVid writes itself and shows
        for m in [
            "Set A and B first.",
            "B must come after A",
            "No black bars found",
            "OpenSubtitles refused the subtitle key",
            "The subtitle key reached its daily download limit",
            "OpenSubtitles did not answer properly. Try again in a minute.",
            "Download incomplete: 100 of 200 bytes.",
            "Download corrupt: checksum mismatch.",
            "The release has no arkvid.exe.",
            "Add opensubtitles_api_key to ArkVid.ini",
            "Smart cut cannot cut this kind of video. Use Lossless.",
            "The file has no video.",
            "Could not find a cut point here. Use Lossless.",
        ] {
            assert_eq!(plain("X failed", m), m, "{m}");
        }
    }

    #[test]
    fn technical_messages_become_sentences() {
        let cases = [
            ("json: expected value at line 1 column 1", "did not answer properly"),
            ("Can't copy to C:\\x\\arkvid.exe: Access is denied. (os error 5)", "refused access"),
            ("Download failed: io: Connection reset (os error 10054)", "No connection"),
            ("search failed: http status: 503", "server has a problem"),
            ("Unexpected reply from GitHub: http status: 404", "does not have it"),
            ("Can't write next to the app: There is not enough space on the disk. (os error 112)", "disk is full"),
            ("\"ffmpeg\" failed: Invalid data found when processing input", "Try again"),
            ("load C:\\x\\libmpv-2.dll: LoadLibraryExW failed", "Try again"),
        ];
        for (raw, want) in cases {
            let p = plain("Export failed", raw);
            assert!(p.starts_with("Export failed. ") && p.contains(want), "{raw} -> {p}");
            assert!(!technical(&p), "{p}");
        }
    }
}
