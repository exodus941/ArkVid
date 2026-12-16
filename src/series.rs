//! The audio and subtitle choice of a series (SPEC: Series tracks). A track picked in one
//! episode is looked for in the other episodes of the same show in the same folder: by
//! language, then title, then place in the list. Track numbers differ between files, so a
//! number alone never decides. Kept in `series.json` in the local app folder.

use crate::folder;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Shows kept; past it the one used longest ago goes.
const KEEP: usize = 300;
const SUB_EXT: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "sup"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: i64,
    pub lang: String,
    pub title: String,
    /// its file, for a subtitle that is not in the video
    pub file: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub off: bool,
    pub lang: String,
    pub title: String,
    /// its place among the tracks of its kind that are in the video, and how many there were
    pub pos: usize,
    pub count: usize,
    pub file: String,
    /// found online: the next episode is searched for online too
    pub online: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Audio,
    Sub,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Audio => "audio",
            Kind::Sub => "sub",
        }
    }
}

/// The series a video belongs to: its folder and show name, when Previous / Next walk it
/// as episodes.
pub fn key(video: &Path) -> Option<String> {
    if folder::order(video).0 != folder::Kind::Episodes {
        return None;
    }
    let show = folder::episode(&video.file_name()?.to_string_lossy())?.0;
    Some(format!("{}|{show}", video.parent()?.to_string_lossy().to_lowercase()))
}

/// "en", "eng" and "en-US" are one language.
fn lang_key(l: &str) -> String {
    let l = l.to_lowercase();
    let l = l.split(['-', '_']).next().unwrap_or("");
    const PAIRS: &[(&str, &str)] = &[
        ("eng", "en"), ("jpn", "ja"), ("fre", "fr"), ("fra", "fr"), ("ger", "de"), ("deu", "de"), ("spa", "es"), ("ita", "it"), ("por", "pt"),
        ("rus", "ru"), ("chi", "zh"), ("zho", "zh"), ("kor", "ko"), ("ara", "ar"), ("dut", "nl"), ("nld", "nl"), ("pol", "pl"), ("tur", "tr"),
        ("swe", "sv"), ("nor", "no"), ("nob", "no"), ("dan", "da"), ("fin", "fi"), ("hin", "hi"), ("ben", "bn"), ("heb", "he"), ("cze", "cs"),
        ("ces", "cs"), ("hun", "hu"), ("gre", "el"), ("ell", "el"), ("rum", "ro"), ("ron", "ro"), ("tha", "th"), ("vie", "vi"), ("ind", "id"),
        ("may", "ms"), ("msa", "ms"), ("ukr", "uk"), ("und", ""),
    ];
    PAIRS.iter().find(|p| p.0 == l).map(|p| p.1).unwrap_or(l).to_string()
}

impl Choice {
    /// The choice that track `id` of `all` stands for; None for an unknown id.
    pub fn of(all: &[Track], id: i64) -> Option<Choice> {
        let t = all.iter().find(|t| t.id == id)?;
        let inside: Vec<&Track> = all.iter().filter(|t| t.file.is_empty()).collect();
        Some(Choice {
            lang: t.lang.clone(),
            title: t.title.clone(),
            pos: inside.iter().position(|x| x.id == id).unwrap_or(0),
            count: inside.len(),
            file: t.file.clone(),
            ..Default::default()
        })
    }

    /// The track of another episode that fits this choice. A track in the video must share
    /// the language; one without a language must share the title or the whole layout.
    pub fn pick(&self, all: &[Track]) -> Option<i64> {
        let want = lang_key(&self.lang);
        let title = |t: &Track| !self.title.is_empty() && t.title.eq_ignore_ascii_case(&self.title);
        let inside = all.iter().filter(|t| t.file.is_empty()).count();
        let mut place = 0;
        let mut best: Option<(i32, i64)> = None;
        for t in all {
            let here = place;
            let own = t.file.is_empty();
            place += own as usize;
            let same_place = own && self.file.is_empty() && here == self.pos && inside == self.count;
            // a subtitle found online has the video's name, which holds no language
            let online = self.online && !own && t.lang.is_empty();
            let fits = online || if want.is_empty() { title(t) || same_place } else { lang_key(&t.lang) == want };
            if !fits {
                continue;
            }
            // a file stays a file where there is one; then the title, then the place
            let score = 8 * (own == self.file.is_empty()) as i32 + 4 * title(t) as i32 + 2 * same_place as i32 + (own && here == self.pos) as i32;
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, t.id));
            }
        }
        best.map(|b| b.1)
    }

    fn to_json(&self) -> Value {
        json!({ "off": self.off, "lang": self.lang, "title": self.title, "pos": self.pos, "count": self.count, "file": self.file, "online": self.online })
    }

    fn from_json(v: &Value) -> Option<Choice> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        v.is_object().then(|| Choice {
            off: v["off"].as_bool().unwrap_or(false),
            lang: s("lang"),
            title: s("title"),
            pos: v["pos"].as_u64().unwrap_or(0) as usize,
            count: v["count"].as_u64().unwrap_or(0) as usize,
            file: s("file"),
            online: v["online"].as_bool().unwrap_or(false),
        })
    }
}

/// The subtitle file for `video` that goes with `chosen`, a file picked for another
/// episode: same folder, same season and episode number as the video, the same show as the
/// video or the chosen file. The same ending (".en.srt") wins, then the same type.
pub fn file_for(video: &Path, chosen: &Path) -> Option<PathBuf> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (show, season, ep) = folder::episode(&name(video))?;
    let from = folder::episode(&name(chosen))?.0;
    let ending = |p: &Path| {
        let n = name(p).to_lowercase();
        let mut parts = n.rsplit('.');
        let ext = parts.next().unwrap_or("").to_string();
        let tag = parts.next().filter(|t| (2..=8).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphabetic() || c == '-')).unwrap_or("").to_string();
        (ext, tag)
    };
    let want = ending(chosen);
    let mut found: Vec<(i32, PathBuf)> = std::fs::read_dir(chosen.parent()?)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| SUB_EXT.contains(&ending(p).0.as_str()))
        .filter(|p| folder::episode(&name(p)).is_some_and(|(s, a, b)| (s == show || s == from) && a == season && b == ep))
        .map(|p| {
            let e = ending(&p);
            (2 * (e.1 == want.1) as i32 + (e.0 == want.0) as i32, p)
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    found.into_iter().next().map(|f| f.1)
}

fn store() -> PathBuf {
    crate::config::local_dir().join("series.json")
}

fn read() -> Map<String, Value> {
    std::fs::read_to_string(store()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// What was picked for the series `key`. Read at each file, so every window sees a choice
/// made in another.
pub fn load(key: &str, kind: Kind) -> Option<Choice> {
    Choice::from_json(read().get(key)?.get(kind.name())?)
}

pub fn save(key: &str, kind: Kind, c: &Choice) {
    let mut all = read();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let e = all.entry(key.to_string()).or_insert_with(|| json!({}));
    e[kind.name()] = c.to_json();
    e["at"] = json!(now);
    while all.len() > KEEP {
        let Some(old) = all.iter().min_by_key(|(_, v)| v["at"].as_u64().unwrap_or(0)).map(|(k, _)| k.clone()) else { break };
        all.remove(&old);
    }
    let p = store();
    let _ = std::fs::create_dir_all(crate::config::local_dir());
    if let Err(e) = std::fs::write(&p, Value::Object(all).to_string()) {
        crate::log(&format!("series.json: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: i64, lang: &str, title: &str) -> Track {
        Track { id, lang: lang.into(), title: title.into(), file: String::new() }
    }

    #[test]
    fn the_language_decides_not_the_number() {
        let one = [t(1, "eng", ""), t(2, "jpn", "")];
        let c = Choice::of(&one, 2).unwrap();
        assert_eq!(c.pick(&[t(1, "jpn", "Stereo"), t(2, "eng", "")]), Some(1));
        assert_eq!(c.pick(&[t(1, "ja-JP", "")]), Some(1));
        // no such language: no guess
        assert_eq!(c.pick(&[t(1, "eng", ""), t(2, "fre", "")]), None);
    }

    #[test]
    fn the_title_tells_two_of_a_language_apart() {
        let one = [t(1, "eng", "Signs & Songs"), t(2, "eng", "Full")];
        let full = Choice::of(&one, 2).unwrap();
        assert_eq!(full.pick(&[t(1, "eng", "Full"), t(2, "eng", "Signs & Songs")]), Some(1));
        // no titles in the next file: the place
        assert_eq!(full.pick(&[t(1, "eng", ""), t(2, "eng", "")]), Some(2));
    }

    #[test]
    fn tracks_without_a_language_need_the_title_or_the_layout() {
        let one = [t(1, "", "Commentary"), t(2, "", "")];
        assert_eq!(Choice::of(&one, 1).unwrap().pick(&[t(1, "", ""), t(2, "", "commentary")]), Some(2));
        assert_eq!(Choice::of(&one, 2).unwrap().pick(&[t(1, "", ""), t(2, "", "")]), Some(2));
        assert_eq!(Choice::of(&one, 2).unwrap().pick(&[t(1, "", ""), t(2, "", ""), t(3, "", "")]), None);
    }

    #[test]
    fn a_subtitle_file_is_found_by_episode() {
        let d = std::env::temp_dir().join(format!("arkvid-series-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["Show S01E01.en.srt", "Show S01E02.fr.srt", "Show S01E02.en.srt", "Show S01E02.en.ass", "Other S01E02.en.srt", "Show S02E02.en.srt"] {
            std::fs::write(d.join(n), "x").unwrap();
        }
        let got = file_for(Path::new("X:/v/Show - S01E02 [1080p].mkv"), &d.join("Show S01E01.en.srt"));
        let none = file_for(Path::new("X:/v/Show - S01E03.mkv"), &d.join("Show S01E01.en.srt"));
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(got.unwrap().file_name().unwrap(), "Show S01E02.en.srt");
        assert!(none.is_none());
    }

    #[test]
    fn a_choice_survives_its_file() {
        let c = Choice { off: false, lang: "eng".into(), title: "Full".into(), pos: 1, count: 3, file: "a.srt".into(), online: true };
        assert_eq!(Choice::from_json(&c.to_json()), Some(c));
    }
}
