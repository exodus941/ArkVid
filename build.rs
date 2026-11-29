// Windows: a manifest that declares Windows 10 support. Without it, Windows
// refuses layered child windows, and the interface windows are layered.
// Release builds embed libmpv and ffmpeg (vendor/mpv, vendor/ffmpeg) as
// zstd-compressed packs: per file a u32 name length, the name, a u64 size, the bytes.
use std::io::Write;
use std::path::Path;

fn pack(files: &[std::path::PathBuf], out: &Path) {
    let mut raw = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let data = std::fs::read(f).expect("read vendor file");
        raw.extend((name.len() as u32).to_le_bytes());
        raw.extend(name.as_bytes());
        raw.extend((data.len() as u64).to_le_bytes());
        raw.extend(&data);
    }
    let mut enc = zstd::Encoder::new(std::fs::File::create(out).unwrap(), 12).unwrap();
    enc.multithread(8).unwrap();
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap();
}

/// An ICO of PNG frames, 16 to 256 px.
fn make_ico(svg: &Path, out: &Path) {
    let data = std::fs::read(svg).expect("assets/icon.svg");
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).expect("valid SVG");
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let pngs: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&s| {
            let mut pm = resvg::tiny_skia::Pixmap::new(s, s).unwrap();
            let k = s as f32 / tree.size().width().max(tree.size().height());
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
            pm.encode_png().unwrap()
        })
        .collect();
    let mut o = Vec::new();
    o.extend([0u8, 0, 1, 0]);
    o.extend((sizes.len() as u16).to_le_bytes());
    let mut off = 6 + 16 * sizes.len() as u32;
    for (s, p) in sizes.iter().zip(&pngs) {
        let b = if *s >= 256 { 0 } else { *s as u8 };
        o.extend([b, b, 0, 0]);
        o.extend(1u16.to_le_bytes());
        o.extend(32u16.to_le_bytes());
        o.extend((p.len() as u32).to_le_bytes());
        o.extend(off.to_le_bytes());
        off += p.len() as u32;
    }
    for p in &pngs {
        o.extend(p);
    }
    std::fs::write(out, o).unwrap();
}

/// The OpenSubtitles key for release builds, from ARKVID_OPENSUBTITLES_KEY (the publish
/// script sets it from a file outside the repo). It goes in scrambled: XOR with a pad made
/// fresh for each build, the pad stored apart, so neither the key nor any fixed transform
/// of it is in the exe. The public source has no key; a build without the variable has none.
fn os_key(out: &Path) {
    println!("cargo:rerun-if-env-changed=ARKVID_OPENSUBTITLES_KEY");
    let key = std::env::var("ARKVID_OPENSUBTITLES_KEY").unwrap_or_default();
    let key = key.trim().as_bytes();
    // pad bytes: splitmix64 seeded by the clock and the process
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) ^ (std::process::id() as u64) << 32;
    let mut next = || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u8
    };
    let pad: Vec<u8> = (0..key.len()).map(|_| next()).collect();
    let mixed: Vec<u8> = key.iter().zip(&pad).map(|(k, p)| k ^ p).collect();
    let text = format!("pub static MIXED: &[u8] = &{mixed:?};\npub static PAD: &[u8] = &{pad:?};\n");
    std::fs::write(out.join("oskey.rs"), text).unwrap();
}

/// The Google Fonts family list built into the app: fetched fresh by each build (curl,
/// on Windows and macOS), else the copy in assets/ (offline). A fresh list also replaces
/// that copy. Lines: family, a tab, its upright weights; kept zstd-compressed (a quarter
/// of the size, and no font name reads as text in the repo).
fn font_list(out: &Path) {
    println!("cargo:rerun-if-env-changed=ARKVID_BUILD_STAMP");
    let keep = Path::new("assets/google-fonts.txt.zst");
    let unpack = |p: &Path| std::fs::read(p).ok().and_then(|b| zstd::decode_all(&b[..]).ok()).and_then(|b| String::from_utf8(b).ok());
    let fresh = std::process::Command::new("curl")
        .args(["-s", "--max-time", "30", "https://fonts.google.com/metadata/fonts"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|body| parse_fonts(&body));
    match &fresh {
        Some(text) => {
            if unpack(keep).as_deref() != Some(text.as_str()) {
                let _ = std::fs::write(keep, zstd::encode_all(text.as_bytes(), 19).unwrap());
            }
        }
        None => println!("cargo:warning=Google Fonts list not fetched; the copy in assets/ is used"),
    }
    let text = fresh.or_else(|| unpack(keep)).unwrap_or_default();
    std::fs::write(out.join("google-fonts.txt.zst"), zstd::encode_all(text.as_bytes(), 19).unwrap()).unwrap();
}

fn parse_fonts(body: &str) -> Option<String> {
    let j: serde_json::Value = serde_json::from_str(&body[body.find('{')?..]).ok()?;
    let mut v: Vec<(String, Vec<u16>)> = j["familyMetadataList"]
        .as_array()?
        .iter()
        .filter_map(|f| {
            let mut w: Vec<u16> = f["fonts"].as_object()?.keys().filter_map(|k| k.parse().ok()).collect();
            w.sort();
            w.dedup();
            (!w.is_empty()).then(|| (f["family"].as_str().unwrap_or_default().to_string(), w))
        })
        .collect();
    v.sort_by_key(|(n, _)| n.to_lowercase());
    (v.len() > 500).then(|| v.iter().map(|(n, w)| format!("{n}\t{}\n", w.iter().map(u16::to_string).collect::<Vec<_>>().join(","))).collect())
}

fn main() {
    os_key(&std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()));
    font_list(&std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()));
    println!("cargo:rustc-check-cfg=cfg(arkvid_embed_mpv)");
    println!("cargo:rustc-check-cfg=cfg(arkvid_embed_ffmpeg)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/mpv/libmpv-2.dll");
    println!("cargo:rerun-if-changed=vendor/ffmpeg");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    embed_manifest::embed_manifest(embed_manifest::new_manifest("ArkVid")).expect("embed manifest");
    // exe icon (Explorer, pins, Alt+Tab) from assets/icon.svg
    println!("cargo:rerun-if-changed=assets/icon.svg");
    let ico = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.ico");
    make_ico(Path::new("assets/icon.svg"), &ico);
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap());
    if let Err(e) = res.compile() {
        println!("cargo:warning=exe icon not embedded: {e}");
    }
    if std::env::var("PROFILE").map(|p| p != "release").unwrap_or(true) {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mpv = Path::new("vendor/mpv/libmpv-2.dll");
    if mpv.exists() {
        pack(&[mpv.to_path_buf()], &out.join("mpv.pack.zst"));
        println!("cargo:rustc-cfg=arkvid_embed_mpv");
    }
    let ff = Path::new("vendor/ffmpeg");
    if ff.join("ffmpeg.exe").exists() && ff.join("ffprobe.exe").exists() {
        let mut files: Vec<_> = std::fs::read_dir(ff)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|x| x == "exe" || x == "dll").unwrap_or(false))
            .collect();
        files.sort();
        pack(&files, &out.join("ffmpeg.pack.zst"));
        println!("cargo:rustc-cfg=arkvid_embed_ffmpeg");
    }
}
