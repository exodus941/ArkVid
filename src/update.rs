//! Auto-update from GitHub Releases (Windows; ported from ArkImage).
//!
//! 1. At launch, read the recent releases of `REPO` and take the newest one that carries
//!    `arkvid.exe`. If its tag (vX.Y.Z) is newer than this build, download that file next
//!    to the running exe as `arkvid.exe.new`.
//! 2. Check its size, and its SHA-256 when GitHub lists one.
//! 3. Swap: Windows lets a running exe be renamed, so the running exe becomes
//!    `<name>.old` and the download takes its name. The next launch deletes the `.old`.
//! 4. Restart at once: the new exe starts with `--resume <pid> <state file>`, waits for
//!    this process to end, and reopens the playlist and video at the exact position.
//!
//! A development build (run from the cargo target folder) does not check, so a test copy
//! is never replaced. ARKVID_UPDATE_URL overrides the release list URL and forces a check.

use std::io::Read;
use std::path::{Path, PathBuf};

/// The public repo that carries the releases (tools/publish.ps1 fills it).
pub const REPO: &str = "exodus941/ArkVid";
const ASSET: &str = "arkvid.exe";

#[derive(Debug, Clone)]
pub enum Outcome {
    /// A newer version exists and is downloading (sent before Ready).
    Found(String),
    /// Downloaded and swapped in; restart to run it.
    Ready(String),
    UpToDate,
    Failed(String),
}

fn api_url() -> String {
    std::env::var("ARKVID_UPDATE_URL").unwrap_or_else(|_| format!("https://api.github.com/repos/{REPO}/releases?per_page=20"))
}

/// Whether this copy checks at launch.
pub fn enabled() -> bool {
    if std::env::var_os("ARKVID_UPDATE_URL").is_some() {
        return true;
    }
    let dev = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase().contains("arkvid-target")).unwrap_or(true);
    !dev && std::env::var_os("ARKVID_NO_UPDATE").is_none()
}

/// The newest published release that carries `asset`.
fn pick_release(v: &serde_json::Value, asset: &str) -> Option<serde_json::Value> {
    let list: Vec<&serde_json::Value> = match v.as_array() {
        Some(a) => a.iter().collect(),
        None => vec![v],
    };
    list.into_iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !r["prerelease"].as_bool().unwrap_or(false))
        .filter(|r| r["assets"].as_array().is_some_and(|a| a.iter().any(|x| x["name"].as_str() == Some(asset))))
        .filter_map(|r| Some((parse_version(r["tag_name"].as_str()?)?, r)))
        .max_by_key(|(v, _)| *v)
        .map(|(_, r)| r.clone())
}

/// "v1.2.3" or "1.2.3" -> (1, 2, 3).
fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.trim().trim_start_matches('v').split('.').map(|p| p.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("").parse::<u64>());
    Some((it.next()?.ok()?, it.next().unwrap_or(Ok(0)).ok()?, it.next().unwrap_or(Ok(0)).ok()?))
}

pub fn is_newer(tag: &str, current: &str) -> bool {
    match (parse_version(tag), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

fn new_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.new")
}

/// Delete `<exe>.old`, `.old2` to `.old9` and `.new` left by the last update.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
        for i in 2..10 {
            let _ = std::fs::remove_file(exe.with_extension(format!("exe.old{i}")));
        }
        let _ = std::fs::remove_file(new_path(&exe));
    }
}

fn reach_error(e: &ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(403 | 429) => "GitHub's check limit is used up. Try again later.".into(),
        ureq::Error::StatusCode(c) => format!("GitHub answered with an error ({c})."),
        _ => "Can't reach GitHub.".into(),
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .user_agent(concat!("ArkVid/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Check, and when newer, download and swap. Blocking: run it on a worker thread.
pub fn check_and_install(on_found: &dyn Fn(&str)) -> Outcome {
    match run(on_found) {
        Ok(o) => o,
        Err(e) => Outcome::Failed(e),
    }
}

fn run(on_found: &dyn Fn(&str)) -> Result<Outcome, String> {
    let current = env!("CARGO_PKG_VERSION");
    let a = agent();
    let list: serde_json::Value = a
        .get(&api_url())
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| reach_error(&e))?
        .into_body()
        .read_json()
        .map_err(|e| format!("Unexpected reply from GitHub: {e}"))?;
    let Some(rel) = pick_release(&list, ASSET) else { return Ok(Outcome::UpToDate) };
    let tag = rel["tag_name"].as_str().ok_or("The release has no version tag.")?;
    if !is_newer(tag, current) {
        return Ok(Outcome::UpToDate);
    }
    let tagv = tag.trim_start_matches('v');
    let asset = rel["assets"].as_array().and_then(|v| v.iter().find(|a| a["name"].as_str() == Some(ASSET))).ok_or("The release has no arkvid.exe.")?;
    let url = asset["browser_download_url"].as_str().ok_or("No download link.")?;
    let size = asset["size"].as_u64().unwrap_or(0);
    let digest = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = new_path(&exe);
    // a patch from exactly this exe when the release has one; else the whole exe
    let bytes = match try_patch(&a, &rel, current, tagv, size as usize, digest.as_deref(), &exe, on_found) {
        Some(b) => b,
        None => {
            on_found(&format!("{tagv} ({:.0} MB)", size as f64 / 1e6));
            let mut bytes = Vec::with_capacity(size as usize);
            a.get(url)
                .call()
                .map_err(|e| format!("Download failed: {e}"))?
                .into_body()
                .into_reader()
                .take(512 << 20)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("Download failed: {e}"))?;
            if size != 0 && bytes.len() as u64 != size {
                return Err(format!("Download incomplete: {} of {size} bytes.", bytes.len()));
            }
            if let Some(want) = &digest {
                if crate::delta::sha256(&bytes) != *want {
                    return Err("Download corrupt: checksum mismatch.".into());
                }
            }
            bytes
        }
    };
    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err("Download is not a Windows program.".into());
    }
    std::fs::write(&new, &bytes).map_err(|e| format!("Can't write next to the app ({}): {e}", new.display()))?;
    // the running exe can be renamed but not overwritten; a locked `.old` moves on to `.old2`
    let mut old = old_path(&exe);
    for i in 2..10 {
        if std::fs::remove_file(&old).is_ok() || !old.exists() {
            break;
        }
        old = exe.with_extension(format!("exe.old{i}"));
    }
    std::fs::rename(&exe, &old).map_err(|e| format!("Can't replace the app: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("Can't replace the app: {e}"));
    }
    Ok(Outcome::Ready(tag.trim_start_matches('v').to_string()))
}

/// The delta path: the release's `patches.json` lists, per old version, the patch asset
/// and the SHA-256 of the exact exe it starts from. Used only when the running exe is
/// that file and the result matches the full exe's SHA-256; any failure returns None and
/// the whole exe downloads instead. Logged either way.
#[allow(clippy::too_many_arguments)]
fn try_patch(a: &ureq::Agent, rel: &serde_json::Value, current: &str, tagv: &str, len: usize, digest: Option<&str>, exe: &Path, on_found: &dyn Fn(&str)) -> Option<Vec<u8>> {
    let assets = rel["assets"].as_array()?;
    let link = |name: &str| assets.iter().find(|x| x["name"].as_str() == Some(name)).and_then(|x| x["browser_download_url"].as_str()).map(String::from);
    let want = digest?;
    let manifest: serde_json::Value = a.get(&link("patches.json")?).call().ok()?.into_body().read_json().ok()?;
    let entry = manifest.as_array()?.iter().find(|e| e["from"].as_str() == Some(current))?;
    let (name, from_sha) = (entry["asset"].as_str()?, entry["from_sha256"].as_str()?);
    let old = std::fs::read(exe).ok()?;
    if crate::delta::sha256(&old) != from_sha {
        crate::log("update: this exe is not the released file the patch starts from: full download");
        return None;
    }
    let psize = assets.iter().find(|x| x["name"].as_str() == Some(name)).and_then(|x| x["size"].as_u64()).unwrap_or(0);
    on_found(&format!("{tagv} ({:.1} MB)", psize as f64 / 1e6));
    let mut patch = Vec::new();
    a.get(&link(name)?).call().ok()?.into_body().into_reader().take(256 << 20).read_to_end(&mut patch).ok()?;
    match crate::delta::apply(&old, &patch, len) {
        Ok(b) if crate::delta::sha256(&b) == want => {
            crate::log(&format!("update: patched {current} to {tagv} with {} bytes", patch.len()));
            Some(b)
        }
        Ok(_) => {
            crate::log("update: the patched exe does not match the release: full download");
            None
        }
        Err(e) => {
            crate::log(&format!("update: patch failed ({e}): full download"));
            None
        }
    }
}

/// The state file a restart hands to the new exe.
pub fn state_path() -> PathBuf {
    crate::config::local_dir().join("restart-state.txt")
}

/// Start the new exe; it reopens `state` once this process has ended.
pub fn restart(state: &crate::backup::State) {
    let p = state_path();
    let _ = std::fs::create_dir_all(crate::config::local_dir());
    if std::fs::write(&p, state.line()).is_err() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--resume").arg(std::process::id().to_string()).arg(&p).spawn();
    }
}

/// `--resume <pid> <file>`: wait (up to 10 s) for the old process, then read its state.
pub fn take_resume(pid: u32, file: &Path) -> Option<crate::backup::State> {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn WaitForSingleObject(h: *mut std::ffi::c_void, ms: u32) -> u32;
            fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
        }
        // SYNCHRONIZE
        let h = unsafe { OpenProcess(0x0010_0000, 0, pid) };
        if !h.is_null() {
            unsafe {
                WaitForSingleObject(h, 10_000);
                CloseHandle(h);
            }
        }
    }
    let text = std::fs::read_to_string(file).ok()?;
    let _ = std::fs::remove_file(file);
    crate::backup::State::parse(text.trim_end())
}

/// Background check at launch; the outcome arrives as an event.
pub fn spawn_check(proxy: winit::event_loop::EventLoopProxy<crate::UserEv>, manual: bool) {
    std::thread::spawn(move || {
        let p2 = proxy.clone();
        let o = check_and_install(&|v: &str| {
            let _ = p2.send_event(crate::UserEv::Update(Outcome::Found(v.to_string()), manual));
        });
        crate::log(&format!("update check: {o:?}"));
        let _ = proxy.send_event(crate::UserEv::Update(o, manual));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.0"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
        assert!(!is_newer("v0.9.9", "1.0.0"));
        assert!(!is_newer("garbage", "1.0.0"));
    }

    #[test]
    fn newest_with_our_file() {
        let list: serde_json::Value = serde_json::from_str(
            r#"[
            {"tag_name": "v1.3.0", "draft": true, "prerelease": false, "assets": [{"name": "arkvid.exe"}]},
            {"tag_name": "v1.2.1", "draft": false, "prerelease": true, "assets": [{"name": "arkvid.exe"}]},
            {"tag_name": "v1.2.0", "draft": false, "prerelease": false, "assets": [{"name": "ArkVid-macOS.zip"}]},
            {"tag_name": "v1.1.9", "draft": false, "prerelease": false, "assets": [{"name": "arkvid.exe"}]}
        ]"#,
        )
        .unwrap();
        assert_eq!(pick_release(&list, ASSET).map(|r| r["tag_name"].as_str().unwrap().to_string()).as_deref(), Some("v1.1.9"));
    }
}
