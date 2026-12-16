//! Subtitle finder (SPEC: Subtitles): OpenSubtitles REST API, matched by the file's
//! hash first, then by its name, as Stremio does. Needs an API key in ArkVid.ini.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const API: &str = "https://api.opensubtitles.com/api/v1";
const UA: &str = "ArkVid v0.1";

/// OpenSubtitles hash: file size plus the 64-bit little-endian words of the
/// first and last 64 KiB, wrapping.
pub fn os_hash(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let chunk = 65536u64.min(size);
    let mut h = size;
    let mut sum = |f: &mut File, at: u64| -> std::io::Result<()> {
        f.seek(SeekFrom::Start(at))?;
        let mut buf = vec![0u8; chunk as usize];
        f.read_exact(&mut buf)?;
        for w in buf.chunks_exact(8) {
            h = h.wrapping_add(u64::from_le_bytes(w.try_into().unwrap()));
        }
        Ok(())
    };
    sum(&mut f, 0)?;
    sum(&mut f, size.saturating_sub(chunk))?;
    Ok(format!("{h:016x}"))
}

#[derive(Clone, Debug)]
pub struct Found {
    pub file_id: i64,
    pub lang: String,
    pub name: String,
    pub downloads: i64,
    pub hash_match: bool,
}

/// Errors that the user's own key would fix start with these: the key was refused, or
/// its daily download limit is used up. The window then asks for the user's own key.
pub const KEY_REFUSED: &str = "[key] ";
pub const LIMIT_REACHED: &str = "[limit] ";

/// An HTTP error in words, marked when the user's own key would fix it.
fn api_error(what: &str, e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(401 | 403) => format!("{KEY_REFUSED}OpenSubtitles refused the subtitle key"),
        ureq::Error::StatusCode(406 | 429) => format!("{LIMIT_REACHED}The subtitle key reached its daily download limit"),
        e => format!("{what} failed: {e}"),
    }
}

/// Test hook: ARKVID_TEST_SUBERR=key|limit makes every request fail that way.
fn test_error() -> Option<String> {
    match std::env::var("ARKVID_TEST_SUBERR").ok()?.as_str() {
        "key" => Some(format!("{KEY_REFUSED}OpenSubtitles refused the subtitle key")),
        "limit" => Some(format!("{LIMIT_REACHED}The subtitle key reached its daily download limit")),
        _ => None,
    }
}

/// What the user sees when the service answers with something that is not JSON (an
/// empty reply or a web page from its front end). Seen once in 0.7.9 as the raw
/// "json: expected value at line 1 column 1".
const BAD_REPLY: &str = "OpenSubtitles did not answer properly. Try again in a minute.";

/// The reply as JSON; a reply that is not JSON is asked for once more after 1 s.
fn json_or_retry(mut send: impl FnMut() -> Result<String, String>) -> Result<serde_json::Value, String> {
    for attempt in 0..2 {
        let body = send()?;
        match serde_json::from_str(&body) {
            Ok(v) => return Ok(v),
            Err(_) if attempt == 0 => {
                crate::log(&format!("subs: not JSON ({} bytes), asking again", body.len()));
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            Err(_) => {}
        }
    }
    Err(BAD_REPLY.into())
}

fn get(url: &str, key: &str) -> Result<serde_json::Value, String> {
    if let Some(e) = test_error() {
        return Err(e);
    }
    json_or_retry(|| {
        ureq::get(url)
            .header("Api-Key", key)
            .header("User-Agent", UA)
            .header("Accept", "application/json")
            .call()
            .map_err(|e| api_error("search", e))?
            .into_body()
            .read_to_string()
            .map_err(|e| format!("search failed: {e}"))
    })
}

fn parse(v: &serde_json::Value) -> Vec<Found> {
    let mut out = Vec::new();
    for d in v["data"].as_array().cloned().unwrap_or_default() {
        let a = &d["attributes"];
        let Some(file) = a["files"].as_array().and_then(|f| f.first()) else { continue };
        out.push(Found {
            file_id: file["file_id"].as_i64().unwrap_or(0),
            lang: a["language"].as_str().unwrap_or("").to_string(),
            name: a["release"].as_str().or(file["file_name"].as_str()).unwrap_or("").to_string(),
            downloads: a["download_count"].as_i64().unwrap_or(0),
            hash_match: a["moviehash_match"].as_bool().unwrap_or(false),
        });
    }
    out
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            b' ' => o.push('+'),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

/// Clean a file name into a search query: drop the extension and release tags.
pub fn query_from_name(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut words = Vec::new();
    for w in stem.split(|c: char| c == '.' || c == '_' || c == ' ' || c == '-') {
        let lw = w.to_lowercase();
        let tag = ["1080p", "720p", "2160p", "480p", "x264", "x265", "h264", "h265", "hevc", "bluray", "webrip", "web-dl", "webdl", "hdr", "10bit", "aac", "dts", "remux", "proper", "repack"]
            .contains(&lw.as_str());
        if tag || lw.starts_with('[') {
            break;
        }
        if !w.is_empty() {
            words.push(w.to_string());
        }
    }
    words.join(" ")
}

/// Search by hash, then by name. Results: hash matches first, then most downloaded.
pub fn search(path: &Path, key: &str, langs: &str) -> Result<Vec<Found>, String> {
    if key.is_empty() {
        return Err("Add opensubtitles_api_key to ArkVid.ini".into());
    }
    let langs = enc(&langs.replace(' ', "").to_lowercase());
    let mut all = Vec::new();
    if let Ok(h) = os_hash(path) {
        let v = get(&format!("{API}/subtitles?moviehash={h}&languages={langs}"), key)?;
        all = parse(&v);
    }
    if all.is_empty() {
        let q = query_from_name(path);
        let v = get(&format!("{API}/subtitles?query={}&languages={langs}", enc(&q)), key)?;
        all = parse(&v);
    }
    Ok(ranked(all, &query_from_name(path), 12))
}

/// Search by the user's own words.
pub fn search_text(query: &str, key: &str, langs: &str) -> Result<Vec<Found>, String> {
    if key.is_empty() {
        return Err("Add opensubtitles_api_key to ArkVid.ini".into());
    }
    let v = get(&text_url(query, langs), key)?;
    Ok(ranked(parse(&v), query, 40))
}

/// The request for a text search. The service wants lower case and single spaces (it
/// answers anything else with a redirect).
fn text_url(query: &str, langs: &str) -> String {
    let q = query.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{API}/subtitles?languages={}&query={}", enc(&langs.replace(' ', "").to_lowercase()), enc(&q))
}

/// Exact file first, then releases sharing the most words of `query`, then the most
/// downloaded; at most `max`.
fn ranked(mut all: Vec<Found>, query: &str, max: usize) -> Vec<Found> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let score = |f: &Found| {
        let n = f.name.to_lowercase();
        words.iter().filter(|w| n.contains(w.as_str())).count()
    };
    all.sort_by(|a, b| b.hash_match.cmp(&a.hash_match).then(score(b).cmp(&score(a))).then(b.downloads.cmp(&a.downloads)));
    all.truncate(max);
    all
}

/// Download one result and save it beside the video, under the video's name.
pub fn download(video: &Path, f: &Found, key: &str) -> Result<Saved, String> {
    if let Some(e) = test_error() {
        return Err(e);
    }
    let v = json_or_retry(|| {
        ureq::post(&format!("{API}/download"))
            .header("Api-Key", key)
            .header("User-Agent", UA)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .send(format!("{{\"file_id\":{}}}", f.file_id))
            .map_err(|e| api_error("download", e))?
            .into_body()
            .read_to_string()
            .map_err(|e| format!("download failed: {e}"))
    })?;
    // a used-up quota can also come back as a 200 with no link and remaining below 0
    if v["link"].is_null() && v["remaining"].as_i64().is_some_and(|n| n < 0) {
        return Err(format!("{LIMIT_REACHED}The subtitle key reached its daily download limit"));
    }
    let link = v["link"].as_str().ok_or_else(|| v["message"].as_str().unwrap_or("no link").to_string())?;
    let body = ureq::get(link)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| format!("download failed: {e}"))?
        .into_body()
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let (path, aside) = match place(video, &body) {
        Ok(p) => p,
        // a folder that takes no files: the app folder
        Err(e) => {
            crate::log(&format!("subtitle beside the video: {e}; app folder"));
            let d = crate::config::local_dir().join("subs");
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
            let p = d.join(exact(video).file_name().unwrap_or_default());
            std::fs::write(&p, &body).map_err(|e| e.to_string())?;
            (p, None)
        }
    };
    Ok(Saved { path, aside, lang: f.lang.clone() })
}

/// A downloaded subtitle on disk.
#[derive(Debug)]
pub struct Saved {
    pub path: PathBuf,
    /// where the file went that had the video's name before
    pub aside: Option<PathBuf>,
    pub lang: String,
}

/// The selected subtitle's file: the video's own name (the user's call, 2026-12-16).
pub fn exact(video: &Path) -> PathBuf {
    video.with_extension("srt")
}

/// "Movie.2.srt", "Movie.3.srt": the other subtitles of "Movie.mkv".
fn numbered(video: &Path, n: u32) -> PathBuf {
    video.with_extension(format!("{n}.srt"))
}

/// Is `sub` one of the video's other subtitles, beside it?
pub fn is_aside(video: &Path, sub: &Path) -> bool {
    let low = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    sub.parent() == video.parent() && (2..100).any(|n| low(&numbered(video, n)) == low(sub))
}

/// Save `body` beside the video under the video's name. A file that has the name moves to
/// the next free number; nothing is overwritten. Text already there is not saved twice.
fn place(video: &Path, body: &[u8]) -> std::io::Result<(PathBuf, Option<PathBuf>)> {
    let to = exact(video);
    let same = |p: &Path| std::fs::read(p).is_ok_and(|b| b == body);
    if same(&to) {
        return Ok((to, None));
    }
    if let Some(p) = (2..100).map(|n| numbered(video, n)).find(|p| same(p)) {
        let had = to.exists();
        promote(video, &p)?;
        return Ok((to, had.then_some(p)));
    }
    // the new text goes to disk first: a full disk leaves the old names as they were
    let tmp = video.with_extension("arkvid-new.srt");
    if let Err(e) = std::fs::write(&tmp, body) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let aside = if to.exists() { (2..100).map(|n| numbered(video, n)).find(|p| !p.exists()) } else { None };
    let moved = match &aside {
        Some(a) => std::fs::rename(&to, a),
        None if to.exists() => Err(std::io::Error::other("99 subtitles beside the video")),
        None => Ok(()),
    };
    if let Err(e) = moved.and_then(|()| std::fs::rename(&tmp, &to)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok((to, aside))
}

/// Give `sub` the video's name; the file that had it takes `sub`'s.
pub fn promote(video: &Path, sub: &Path) -> std::io::Result<()> {
    let to = exact(video);
    if !to.exists() {
        return std::fs::rename(sub, &to);
    }
    let tmp = video.with_extension("arkvid-new.srt");
    std::fs::rename(sub, &tmp)?;
    if let Err(e) = std::fs::rename(&to, sub) {
        std::fs::rename(&tmp, sub)?;
        return Err(e);
    }
    std::fs::rename(&tmp, &to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_that_is_not_json_is_asked_again_then_named() {
        let mut n = 0;
        let v = json_or_retry(|| {
            n += 1;
            Ok(if n == 1 { "<html>".into() } else { "{\"a\":1}".into() })
        });
        assert_eq!(v.unwrap()["a"], 1);
        assert_eq!(n, 2);
        let e = json_or_retry(|| Ok(String::new())).unwrap_err();
        assert_eq!(e, BAD_REPLY);
    }

    #[test]
    fn hash_matches_the_published_example() {
        // OpenSubtitles' reference: a file of 131072 zero bytes hashes to its size.
        let p = std::env::temp_dir().join(format!("arkvid-hash-{}", std::process::id()));
        std::fs::write(&p, vec![0u8; 131072]).unwrap();
        assert_eq!(os_hash(&p).unwrap(), format!("{:016x}", 131072u64));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn the_selected_subtitle_has_the_videos_name_and_none_is_lost() {
        let d = std::env::temp_dir().join(format!("arkvid-place-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let v = d.join("My.Movie.2019.mkv");
        let text = |n: &str| std::fs::read_to_string(d.join(n)).unwrap_or_default();
        std::fs::write(d.join("My.Movie.2019.srt"), "the user's").unwrap();
        let (p, aside) = place(&v, b"first").unwrap();
        assert_eq!(p, d.join("My.Movie.2019.srt"));
        assert_eq!(aside, Some(d.join("My.Movie.2019.2.srt")));
        place(&v, b"second").unwrap();
        assert_eq!((text("My.Movie.2019.srt"), text("My.Movie.2019.2.srt"), text("My.Movie.2019.3.srt")), ("second".into(), "the user's".into(), "first".into()));
        // the same text again: a swap, no fourth file
        place(&v, b"first").unwrap();
        assert_eq!((text("My.Movie.2019.srt"), text("My.Movie.2019.3.srt")), ("first".into(), "second".into()));
        let files = std::fs::read_dir(&d).unwrap().count();
        assert!(is_aside(&v, &d.join("My.Movie.2019.3.srt")));
        assert!(!is_aside(&v, &d.join("My.Movie.2019.srt")) && !is_aside(&v, &d.join("My.Movie.2019.en.srt")));
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(files, 3);
    }

    #[test]
    fn own_words_are_sent_as_typed_and_rank_first() {
        assert_eq!(text_url("  Gundam 00  S01E02 & more", "en, fr"), format!("{API}/subtitles?languages=en%2Cfr&query=gundam+00+s01e02+%26+more"));
        let f = |name: &str, downloads| Found { file_id: 1, lang: "en".into(), name: name.into(), downloads, hash_match: false };
        let r = ranked(vec![f("Other Show", 900), f("Gundam.00.S01E02", 5)], "gundam s01e02", 40);
        assert_eq!(r[0].name, "Gundam.00.S01E02");
    }

    #[test]
    fn query_drops_release_tags() {
        assert_eq!(query_from_name(Path::new("The.Big.Movie.2019.1080p.BluRay.x264.mkv")), "The Big Movie 2019");
    }
}
