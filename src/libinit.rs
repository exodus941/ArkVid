//! First-run unpacking (SPEC: Platform and packaging). A release exe carries
//! libmpv (x86_64-v3, AVX2) and ffmpeg with ffprobe and their DLLs, zstd-packed.
//! They unpack to the local app folder once per build. A CPU without AVX2
//! downloads shinchiro's plain x86_64 libmpv build of the same date instead.

use crate::config::local_dir;
use std::path::{Path, PathBuf};

/// The release the embedded libmpv came from; the plain build has the same date.
pub const MPV_BUILD: &str = "20261111-git-bcde6b93cc";
const PLAIN_URL: &str = "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261111/mpv-dev-x86_64-20261111-git-bcde6b93cc.7z";

#[cfg(all(windows, arkvid_embed_mpv))]
static MPV_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mpv.pack.zst"));
#[cfg(all(windows, arkvid_embed_ffmpeg))]
static FFMPEG_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ffmpeg.pack.zst"));

/// Unpack a zstd pack (see build.rs) into `dir` once: a `.done` file holding
/// the pack's size marks a finished unpack, so later runs start at once.
#[cfg_attr(not(any(arkvid_embed_mpv, arkvid_embed_ffmpeg)), allow(dead_code))]
fn unpack(pack: &[u8], dir: &Path) -> Result<(), String> {
    use std::io::Read;
    let done = dir.join(".done");
    let stamp = pack.len().to_string();
    if std::fs::read_to_string(&done).ok().as_deref() == Some(stamp.as_str()) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut src = pack;
    let mut dec = ruzstd::decoding::StreamingDecoder::new(&mut src).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    dec.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let mut i = 0;
    let take = |i: &mut usize, n: usize| -> Result<&[u8], String> {
        let s = raw.get(*i..*i + n).ok_or("pack is cut short")?;
        *i += n;
        Ok(s)
    };
    while i < raw.len() {
        let nl = u32::from_le_bytes(take(&mut i, 4)?.try_into().unwrap()) as usize;
        let name = String::from_utf8_lossy(take(&mut i, nl)?).into_owned();
        let len = u64::from_le_bytes(take(&mut i, 8)?.try_into().unwrap()) as usize;
        let data = take(&mut i, len)?;
        let tmp = dir.join(format!("{name}.part"));
        std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dir.join(&name)).map_err(|e| e.to_string())?;
    }
    std::fs::write(done, stamp).map_err(|e| e.to_string())
}

pub fn has_avx2() -> bool {
    if std::env::var_os("ARKVID_FORCE_NO_AVX2").is_some() {
        return false;
    }
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// Where the plain (non-AVX2) build lives once downloaded.
pub fn plain_dir() -> PathBuf {
    local_dir().join("lib").join(format!("x86_64-{MPV_BUILD}"))
}

/// Unpack what the exe carries. Returns the libmpv path to load, if one is ready.
pub fn prepare() -> Result<Option<PathBuf>, String> {
    #[cfg(all(windows, arkvid_embed_ffmpeg))]
    unpack(FFMPEG_PACK, &local_dir().join("bin"))?;
    if !has_avx2() {
        let p = plain_dir().join("libmpv-2.dll");
        if !p.exists() {
            download_plain(&plain_dir())?;
        }
        return Ok(Some(p));
    }
    #[cfg(all(windows, arkvid_embed_mpv))]
    {
        let d = local_dir().join("lib").join(format!("v3-{MPV_BUILD}"));
        unpack(MPV_PACK, &d)?;
        return Ok(Some(d.join("libmpv-2.dll")));
    }
    #[allow(unreachable_code)]
    Ok(None)
}

/// Download the plain build and extract libmpv-2.dll into `dir`.
pub fn download_plain(dir: &Path) -> Result<(), String> {
    let bytes = ureq::get(PLAIN_URL)
        .header("User-Agent", "ArkVid")
        .call()
        .map_err(|e| format!("libmpv download failed: {e}"))?
        .into_body()
        .with_config()
        .limit(200 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("libmpv download failed: {e}"))?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut found = false;
    let mut rd = sevenz_rust2::ArchiveReader::new(std::io::Cursor::new(bytes), sevenz_rust2::Password::empty())
        .map_err(|e| format!("libmpv archive: {e}"))?;
    rd.for_each_entries(|entry, r| {
        if entry.name().ends_with("libmpv-2.dll") {
            let mut out = Vec::new();
            std::io::copy(r, &mut out)?;
            std::fs::write(dir.join("libmpv-2.dll"), out)?;
            found = true;
        } else {
            std::io::copy(r, &mut std::io::sink())?;
        }
        Ok(true)
    })
    .map_err(|e| format!("libmpv archive: {e}"))?;
    if found {
        Ok(())
    } else {
        Err("libmpv-2.dll missing from the download".into())
    }
}
