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
//! macOS: the release carries `ArkVid-macOS.zip`, the .app zipped with ditto. The update
//! unpacks it beside the running bundle, renames the running bundle to a hidden
//! `.ArkVid.app.old` (a running bundle can be renamed) and moves the new one into its
//! place; the restart then starts the new bundle's program. A release may carry
//! `ArkVid-macOS-<from>-to-<to>.zpatch` (macpatch.rs): from exactly that published app,
//! the update rebuilds the new app from it, and downloads the zip only when that fails.
//!
//! A development build (run from the cargo target folder) does not check, so a test copy
//! is never replaced. ARKVID_UPDATE_URL overrides the release list URL and forces a check.

use std::io::Read;
use std::path::{Path, PathBuf};

/// The public repo that carries the releases (tools/publish.ps1 fills it).
pub const REPO: &str = "exodus941/ArkVid";
#[cfg(not(target_os = "macos"))]
const ASSET: &str = "arkvid.exe";
#[cfg(target_os = "macos")]
const ASSET: &str = "ArkVid-macOS.zip";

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
    #[cfg(target_os = "macos")]
    mac::cleanup();
    #[cfg(not(target_os = "macos"))]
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

#[cfg_attr(target_os = "macos", allow(unreachable_code, unused_variables))]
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
    // GitHub's release list came back empty for hours after 1.0.0 went out (an outage,
    // 2026-12-02) while /releases/latest had it: ask there when the list has nothing
    let latest = || -> Option<serde_json::Value> {
        if std::env::var_os("ARKVID_UPDATE_URL").is_some() {
            return None;
        }
        let r = a.get(&format!("https://api.github.com/repos/{REPO}/releases/latest")).header("Accept", "application/vnd.github+json").call().ok()?;
        Some(serde_json::Value::Array(vec![r.into_body().read_json().ok()?]))
    };
    let list = match pick_release(&list, ASSET) {
        Some(_) => list,
        None => latest().unwrap_or(list),
    };
    let Some(rel) = pick_release(&list, ASSET) else { return Ok(Outcome::UpToDate) };
    let tag = rel["tag_name"].as_str().ok_or("The release has no version tag.")?;
    if !is_newer(tag, current) {
        return Ok(Outcome::UpToDate);
    }
    #[cfg(target_os = "macos")]
    return mac::install(&a, &rel, tag, on_found);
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
    match patched(a, rel, current, tagv, len, digest, exe, on_found) {
        Ok(b) => Some(b),
        Err(e) => {
            crate::log(&format!("update: no patch ({e}): full download"));
            None
        }
    }
}

/// The patch path; every way out names its reason (0.7.9 fell back to the full
/// download with no word why).
#[allow(clippy::too_many_arguments)]
fn patched(a: &ureq::Agent, rel: &serde_json::Value, current: &str, tagv: &str, len: usize, digest: Option<&str>, exe: &Path, on_found: &dyn Fn(&str)) -> Result<Vec<u8>, String> {
    let assets = rel["assets"].as_array().ok_or("no assets")?;
    let link = |name: &str| assets.iter().find(|x| x["name"].as_str() == Some(name)).and_then(|x| x["browser_download_url"].as_str()).map(String::from);
    let want = digest.ok_or("the release lists no checksum")?;
    let url = link("patches.json").ok_or("the release has no patches.json")?;
    let text = a.get(&url).call().map_err(|e| format!("patches.json: {e}"))?.into_body().read_to_string().map_err(|e| format!("patches.json: {e}"))?;
    let manifest: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("patches.json: {e}"))?;
    let entry = manifest.as_array().ok_or("patches.json is not a list")?.iter().find(|e| e["from"].as_str() == Some(current)).ok_or_else(|| format!("no patch from {current}"))?;
    let (name, from_sha) = (entry["asset"].as_str().ok_or("no asset name")?, entry["from_sha256"].as_str().ok_or("no from_sha256")?);
    let old = std::fs::read(exe).map_err(|e| format!("read own exe: {e}"))?;
    if crate::delta::sha256(&old) != from_sha {
        return Err("this exe is not the released file the patch starts from".into());
    }
    // since 1.0: the patch lives in the repo's `patches` branch; the entry gives its link and size
    let psize = entry["size"].as_u64().or_else(|| assets.iter().find(|x| x["name"].as_str() == Some(name)).and_then(|x| x["size"].as_u64())).unwrap_or(0);
    on_found(&format!("{tagv} ({:.1} MB)", psize as f64 / 1e6));
    let mut patch = Vec::new();
    let url = entry["url"].as_str().map(String::from).or_else(|| link(name)).ok_or("the patch is not on the release")?;
    a.get(&url).call().map_err(|e| format!("patch: {e}"))?.into_body().into_reader().take(256 << 20).read_to_end(&mut patch).map_err(|e| format!("patch: {e}"))?;
    let b = crate::delta::apply(&old, &patch, len)?;
    if crate::delta::sha256(&b) != want {
        return Err("the patched exe does not match the release".into());
    }
    crate::log(&format!("update: patched {current} to {tagv} with {} bytes", patch.len()));
    Ok(b)
}

#[cfg(test)]
mod live {
    /// The live release, patched from the archived published exe of the version before.
    #[test]
    #[ignore]
    fn live_release_patches_from_the_archive() {
        let from = std::env::var("ARKVID_PATCH_FROM").unwrap();
        let exe = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("arkvid-releases").join(&from).join("arkvid.exe");
        let a = super::agent();
        let list: serde_json::Value = a.get(&super::api_url()).call().unwrap().into_body().read_json().unwrap();
        // the list may be empty while GitHub lags; latest has the release
        let list = if list.as_array().is_some_and(|v| !v.is_empty()) { list } else { serde_json::Value::Array(vec![a.get(&format!("https://api.github.com/repos/{}/releases/latest", super::REPO)).call().unwrap().into_body().read_json().unwrap()]) };
        let rel = &list[0];
        let asset = rel["assets"].as_array().unwrap().iter().find(|x| x["name"] == "arkvid.exe").unwrap();
        let digest = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
        let r = super::patched(&a, rel, &from, "new", asset["size"].as_u64().unwrap() as usize, digest.as_deref(), &exe, &|v| eprintln!("found {v}"));
        eprintln!("{:?}", r.as_ref().map(|b| b.len()));
        assert!(r.is_ok());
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
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        // signal 0 only asks whether the process still exists
        let t = std::time::Instant::now();
        while unsafe { kill(pid as i32, 0) } == 0 && t.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(50));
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
        let want = if cfg!(target_os = "macos") { "v1.2.0" } else { "v1.1.9" };
        assert_eq!(pick_release(&list, ASSET).map(|r| r["tag_name"].as_str().unwrap().to_string()).as_deref(), Some(want));
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;

    /// The .app bundle this process runs from, if any.
    pub fn bundle() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let app = exe.parent()?.parent()?.parent()?.to_path_buf();
        (app.extension().and_then(|e| e.to_str()) == Some("app")).then_some(app)
    }

    fn side(app: &Path, name: &str) -> Option<PathBuf> {
        Some(app.parent()?.join(name))
    }

    pub fn cleanup() {
        if let Some(app) = bundle() {
            for n in [".ArkVid.app.old", ".ArkVid-update"] {
                if let Some(p) = side(&app, n) {
                    let _ = std::fs::remove_dir_all(p);
                }
            }
        }
    }

    /// The new app from a patch of this exact app, in `work`; every failure says why.
    fn patched(a: &ureq::Agent, rel: &serde_json::Value, app: &Path, work: &Path, tagv: &str, on_found: &dyn Fn(&str)) -> Result<PathBuf, String> {
        let current = env!("CARGO_PKG_VERSION");
        let name = format!("ArkVid-macOS-{current}-to-{tagv}.zpatch");
        let assets = rel["assets"].as_array().ok_or("no assets")?;
        let asset = assets.iter().find(|x| x["name"].as_str() == Some(name.as_str()));
        // since 1.0: `ArkVid-macOS-patches.json` on the release lists each patch in the repo's `patches` branch
        let listed = match (asset, assets.iter().find(|x| x["name"] == "ArkVid-macOS-patches.json").and_then(|x| x["browser_download_url"].as_str())) {
            (None, Some(m)) => {
                let text = a.get(m).call().map_err(|e| format!("patch list: {e}"))?.into_body().read_to_string().map_err(|e| format!("patch list: {e}"))?;
                let list: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("patch list: {e}"))?;
                list.as_array().and_then(|l| l.iter().find(|e| e["asset"].as_str() == Some(name.as_str())).cloned())
            }
            _ => None,
        };
        let (url, size, want) = match (asset, &listed) {
            (Some(x), _) => (x["browser_download_url"].as_str().ok_or("no patch link")?.to_string(), x["size"].as_u64().unwrap_or(0), x["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase)),
            (None, Some(e)) => (e["url"].as_str().ok_or("no patch link")?.to_string(), e["size"].as_u64().unwrap_or(0), e["sha256"].as_str().map(str::to_ascii_lowercase)),
            _ => return Err(format!("no patch from {current}")),
        };
        on_found(&format!("{tagv} ({})", size_text(size)));
        let mut patch = Vec::with_capacity(size as usize);
        a.get(&url).call().map_err(|e| format!("patch: {e}"))?.into_body().with_config().limit(1 << 30).reader().read_to_end(&mut patch).map_err(|e| format!("patch: {e}"))?;
        if let Some(want) = want {
            if crate::delta::sha256(&patch) != want {
                return Err("patch checksum mismatch".into());
            }
        }
        let new = work.join("ArkVid.app");
        crate::macpatch::apply(app, &patch, &new)?;
        crate::log(&format!("update: patched {current} to {tagv} with {} bytes", patch.len()));
        Ok(new)
    }

    /// The new app from the full zip, in `work`.
    fn unzipped(a: &ureq::Agent, rel: &serde_json::Value, work: &Path, tagv: &str, on_found: &dyn Fn(&str)) -> Result<PathBuf, String> {
        let asset = rel["assets"].as_array().and_then(|v| v.iter().find(|x| x["name"].as_str() == Some(ASSET))).ok_or(format!("The release has no {ASSET}."))?;
        let url = asset["browser_download_url"].as_str().ok_or("No download link.")?;
        let size = asset["size"].as_u64().unwrap_or(0);
        let digest = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
        on_found(&format!("{tagv} ({:.0} MB)", size as f64 / 1e6));
        let mut bytes = Vec::with_capacity(size as usize);
        a.get(url)
            .call()
            .map_err(|e| format!("Download failed: {e}"))?
            .into_body()
            .with_config()
            .limit(1 << 30)
            .reader()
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
        if bytes.len() < 4 || &bytes[..2] != b"PK" {
            return Err("Download is not a zip file.".into());
        }
        let zip = work.join(ASSET);
        std::fs::write(&zip, &bytes).map_err(|e| format!("Can't write the download: {e}"))?;
        let ok = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(&zip).arg(work).status().is_ok_and(|s| s.success());
        let new = work.join("ArkVid.app");
        if !ok || !new.join("Contents/MacOS/ArkVid").exists() {
            return Err("The download did not hold ArkVid.app.".into());
        }
        Ok(new)
    }

    /// 8.6 KB, 512 KB, 1.2 MB: a patch can be far under 0.1 MB.
    fn size_text(n: u64) -> String {
        if n < 1_000_000 { format!("{} KB", (n as f64 / 1e3).ceil()) } else { format!("{:.1} MB", n as f64 / 1e6) }
    }

    fn fresh(work: &Path) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(work);
        std::fs::create_dir_all(work).map_err(|e| format!("Can't write next to the app ({}): {e}", work.display()))
    }

    pub fn install(a: &ureq::Agent, rel: &serde_json::Value, tag: &str, on_found: &dyn Fn(&str)) -> Result<Outcome, String> {
        let app = bundle().ok_or("Updates install only into ArkVid.app.")?;
        let tagv = tag.trim_start_matches('v');
        let work = side(&app, ".ArkVid-update").ok_or("No folder for the update.")?;
        fresh(&work)?;
        let new = match patched(a, rel, &app, &work, tagv, on_found) {
            Ok(n) => n,
            Err(e) => {
                crate::log(&format!("update: no patch ({e}): full download"));
                fresh(&work)?;
                unzipped(a, rel, &work, tagv, on_found)?
            }
        };
        let old = side(&app, ".ArkVid.app.old").ok_or("No folder for the update.")?;
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(&app, &old).map_err(|e| format!("Can't replace the app: {e}"))?;
        if let Err(e) = std::fs::rename(&new, &app) {
            let _ = std::fs::rename(&old, &app); // put the old one back
            return Err(format!("Can't replace the app: {e}"));
        }
        let _ = std::fs::remove_dir_all(&work);
        crate::log(&format!("update: {tag} installed at {}", app.display()));
        Ok(Outcome::Ready(tagv.to_string()))
    }
}
