//! Mac delta updates: a patch turns one published ArkVid.app into the next. Only the
//! program and a few small files change between versions; libmpv and FFmpeg (40 MB)
//! stay the same. The patch lists every file of the new app with its SHA-256, size and
//! mode, and says how to make it: copy the old file ("same"), apply a zstd patch to the
//! old file ("patch", delta.rs), or unpack it whole ("raw"). Every file made is checked
//! against its SHA-256, so a changed or damaged old app fails, and the update then
//! downloads the full zip.
//!
//! Layout: b"AVMP1", the header's length (u64, little end), the header (JSON), the blobs.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const MAGIC: &[u8] = b"AVMP1";

/// Every regular file under `root`, as paths relative to it, sorted.
fn files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(rel) = dirs.pop() {
        let rd = std::fs::read_dir(root.join(&rel)).map_err(|e| format!("{}: {e}", root.join(&rel).display()))?;
        for e in rd {
            let e = e.map_err(|e| e.to_string())?;
            let t = e.file_type().map_err(|e| e.to_string())?;
            let p = rel.join(e.file_name());
            if t.is_symlink() {
                return Err(format!("{} is a link; patches carry files only", p.display()));
            } else if t.is_dir() {
                dirs.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn mode_of(p: &Path) -> Result<u32, String> {
    Ok(std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?.permissions().mode() & 0o777)
}

/// The patch that makes the app at `new` from the app at `old`.
pub fn make(old: &Path, new: &Path) -> Result<Vec<u8>, String> {
    let mut list = Vec::new();
    let mut blobs: Vec<u8> = Vec::new();
    for rel in files(new)? {
        let nb = std::fs::read(new.join(&rel)).map_err(|e| format!("{}: {e}", rel.display()))?;
        let ob = std::fs::read(old.join(&rel)).ok();
        let (how, blob) = match &ob {
            Some(o) if *o == nb => ("same", Vec::new()),
            Some(o) => ("patch", crate::delta::make(o, &nb)?),
            None => ("raw", zstd::encode_all(&nb[..], 19).map_err(|e| format!("zstd: {e}"))?),
        };
        list.push(serde_json::json!({
            "path": rel.to_string_lossy(), "how": how, "len": nb.len(), "sha": crate::delta::sha256(&nb),
            "mode": mode_of(&new.join(&rel))?, "off": blobs.len(), "size": blob.len(),
        }));
        blobs.extend_from_slice(&blob);
    }
    let head = serde_json::to_vec(&serde_json::json!({ "files": list })).map_err(|e| e.to_string())?;
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(head.len() as u64).to_le_bytes());
    out.extend_from_slice(&head);
    out.extend_from_slice(&blobs);
    Ok(out)
}

/// Make the new app at `out` (which must not exist) from the app at `old` and `patch`.
pub fn apply(old: &Path, patch: &[u8], out: &Path) -> Result<(), String> {
    if patch.len() < MAGIC.len() + 8 || &patch[..MAGIC.len()] != MAGIC {
        return Err("not a Mac patch".into());
    }
    let n = u64::from_le_bytes(patch[MAGIC.len()..MAGIC.len() + 8].try_into().unwrap()) as usize;
    let start = MAGIC.len() + 8;
    let head: serde_json::Value = serde_json::from_slice(patch.get(start..start + n).ok_or("patch cut short")?).map_err(|e| format!("patch header: {e}"))?;
    let blobs = &patch[start + n..];
    for f in head["files"].as_array().ok_or("patch header has no files")? {
        let rel = f["path"].as_str().ok_or("no path")?;
        if rel.starts_with('/') || rel.split('/').any(|c| c == "..") {
            return Err(format!("bad path {rel}"));
        }
        let (len, sha, mode) = (f["len"].as_u64().ok_or("no len")? as usize, f["sha"].as_str().ok_or("no sha")?, f["mode"].as_u64().unwrap_or(0o644) as u32);
        let (off, size) = (f["off"].as_u64().unwrap_or(0) as usize, f["size"].as_u64().unwrap_or(0) as usize);
        let blob = blobs.get(off..off + size).ok_or("patch cut short")?;
        let old_bytes = || std::fs::read(old.join(rel)).map_err(|e| format!("{rel}: {e}"));
        let b = match f["how"].as_str() {
            Some("same") => old_bytes()?,
            Some("patch") => crate::delta::apply(&old_bytes()?, blob, len)?,
            Some("raw") => zstd::decode_all(blob).map_err(|e| format!("{rel}: {e}"))?,
            h => return Err(format!("{rel}: unknown step {h:?}")),
        };
        if b.len() != len || crate::delta::sha256(&b) != sha {
            return Err(format!("{rel} does not match the release"));
        }
        let p = out.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| format!("{}: {e}", p.display()))?;
        std::fs::write(&p, &b).map_err(|e| format!("{}: {e}", p.display()))?;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(root: &Path, files: &[(&str, &[u8], u32)]) {
        let _ = std::fs::remove_dir_all(root);
        for (p, b, m) in files {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(*m)).unwrap();
        }
    }

    /// A patch remakes the new tree byte for byte and mode for mode, and refuses an old
    /// tree that is not the one it was made from.
    #[test]
    fn patch_remakes_the_new_app() {
        let d = std::env::temp_dir().join(format!("arkvid-macpatch-{}", std::process::id()));
        let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut big2 = big.clone();
        big2[1000] ^= 1;
        let (old, new, out) = (d.join("old"), d.join("new"), d.join("out"));
        tree(&old, &[("C/MacOS/ArkVid", &big, 0o755), ("C/Frameworks/lib.dylib", b"same", 0o755), ("C/gone", b"x", 0o644)]);
        tree(&new, &[("C/MacOS/ArkVid", &big2, 0o755), ("C/Frameworks/lib.dylib", b"same", 0o755), ("C/Info.plist", b"new", 0o644)]);
        let p = make(&old, &new).unwrap();
        assert!(p.len() < 2000, "patch is {} bytes", p.len());
        apply(&old, &p, &out).unwrap();
        assert_eq!(files(&out).unwrap(), files(&new).unwrap());
        for f in files(&new).unwrap() {
            assert_eq!(std::fs::read(out.join(&f)).unwrap(), std::fs::read(new.join(&f)).unwrap());
            assert_eq!(mode_of(&out.join(&f)).unwrap(), mode_of(&new.join(&f)).unwrap());
        }
        // a different old app: refused
        std::fs::write(old.join("C/Frameworks/lib.dylib"), b"diff").unwrap();
        let _ = std::fs::remove_dir_all(&out);
        assert!(apply(&old, &p, &out).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
