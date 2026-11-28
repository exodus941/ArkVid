//! ArkImage's filter library on mpv (SPEC: Filters). A filter is a resize kernel
//! plus an unsharp mask. Kernels 1-17 and 19 map to mpv's own scalers; 18 (EASU),
//! 20 (Scale2x) and 21 (Eagle) are ArkImage's shaders ported to GLSL.

use crate::sidecar::Filter;

/// By ArkImage's kernel index (0 is unused there too).
pub const KERNELS: [&str; 22] = [
    "",
    "None (Nearest)",
    "Bilinear / Triangle",
    "Bicubic (Keys)",
    "Lanczos3",
    "Lanczos4",
    "Mitchell",
    "Area (best shrink)",
    "Parzen (softest)",
    "Bell (soft)",
    "Cubic (Hermite)",
    "Notch (hides moir\u{e9})",
    "Simon (sharp)",
    "Rifman (sharpest cubic)",
    "Lanczos6 (widest)",
    "Kaiser",
    "Sinc (hard edge)",
    "Content-Aware (as Area)",
    "FSR 1 EASU (enlarge)",
    "EWA LanczosSharp",
    "Scale2x (pixel art)",
    "Eagle (pixel art)",
];

/// ArkImage's read-only presets: name, kernel, amount, radius, threshold.
pub const PRESETS: [(&str, u8, u16, u16, u8); 5] = [
    ("No Filter", 1, 0, 100, 0),
    ("Soften", 4, 0, 100, 0),
    ("Soften+Sharpen", 4, 60, 100, 0),
    ("Sharpen More", 4, 120, 100, 2),
    ("Sharpen Fine Detail", 4, 80, 60, 0),
];

pub fn preset_index(f: &Filter) -> Option<usize> {
    PRESETS.iter().position(|p| p.1 == f.kernel && p.2 == f.amount && p.3 == f.radius && p.4 == f.threshold)
}

/// mpv scaler settings: scale, param1, param2, radius, window, wparam.
fn scaler(k: u8) -> (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str) {
    const D: &str = "default";
    match k {
        1 => ("nearest", D, D, "3", "", D),
        2 => ("bilinear", D, D, "3", "", D),
        3 => ("catmull_rom", D, D, "3", "", D),
        4 => ("lanczos", D, D, "3", "", D),
        5 => ("lanczos", D, D, "4", "", D),
        6 => ("mitchell", D, D, "3", "", D),
        7 | 17 => ("oversample", D, D, "3", "", D),
        8 => ("bicubic", "1", "0", "3", "", D),
        9 => ("quadric", D, D, "3", "", D),
        10 => ("hermite", D, D, "3", "", D),
        11 => ("bicubic", "1.5", "-0.25", "3", "", D),
        12 => ("bicubic", "0", "0.75", "3", "", D),
        13 => ("bicubic", "0", "1", "3", "", D),
        14 => ("lanczos", D, D, "6", "", D),
        15 => ("sinc", D, D, "3", "kaiser", "4.12"),
        16 => ("sinc", D, D, "2", "", D), // no window: the hard cut-off
        19 => ("ewa_lanczossharp", D, D, "3", "", D),
        // 18, 20, 21: shaders do the enlarging; mpv's Lanczos covers shrinking
        _ => ("lanczos", D, D, "3", "", D),
    }
}

/// The mpv property changes for this filter, and which shader files it needs.
/// `shader_dir` holds sharpen.glsl, easu.glsl and pixelart-20/21.glsl.
pub fn apply(f: &Filter, shader_dir: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut props: Vec<(String, String)> = Vec::new();
    let mut shaders: Vec<String> = Vec::new();
    let off = Filter { on: false, ..Default::default() };
    let f = if f.on { f } else { &off };
    let (name, p1, p2, radius, window, wparam) = if f.on { scaler(f.kernel) } else { ("lanczos", "default", "default", "3", "", "default") };
    for pre in ["scale", "dscale"] {
        props.push((pre.into(), name.into()));
        props.push((format!("{pre}-param1"), p1.into()));
        props.push((format!("{pre}-param2"), p2.into()));
        props.push((format!("{pre}-radius"), radius.into()));
        props.push((format!("{pre}-window"), window.into()));
        props.push((format!("{pre}-wparam"), wparam.into()));
        props.push((format!("{pre}-antiring"), if f.on && f.clamp { "1".into() } else { "0".into() }));
    }
    if f.on {
        match f.kernel {
            18 => shaders.push(format!("{shader_dir}/easu.glsl")),
            20 => shaders.push(format!("{shader_dir}/pixelart-20.glsl")),
            21 => shaders.push(format!("{shader_dir}/pixelart-21.glsl")),
            _ => {}
        }
        if f.amount > 0 {
            shaders.push(format!("{shader_dir}/sharpen.glsl"));
        }
    }
    (props, shaders)
}

/// glsl-shader-opts values for the sharpen shader.
pub fn sharpen_opts(f: &Filter) -> String {
    format!(
        "amount={:.2},sigma={:.2},threshold={:.4}",
        f.amount as f64 / 100.0,
        f.radius as f64 / 100.0,
        f.threshold as f64 / 255.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kernel_maps() {
        for k in 1..=21u8 {
            let f = Filter { on: true, kernel: k, ..Default::default() };
            let (p, _) = apply(&f, "x");
            assert!(p.iter().any(|(n, v)| n == "scale" && !v.is_empty()), "kernel {k}");
        }
        let (_, s) = apply(&Filter { on: true, kernel: 18, amount: 60, ..Default::default() }, "x");
        assert_eq!(s, vec!["x/easu.glsl", "x/sharpen.glsl"]);
    }

    #[test]
    fn off_clears_shaders() {
        let (_, s) = apply(&Filter { on: false, kernel: 18, amount: 60, ..Default::default() }, "x");
        assert!(s.is_empty());
    }
}

/// A .3dl 3D LUT (Autodesk / Lustre) as the .cube numbers: (size, rows of r g b in
/// 0..1 with red running fastest). Its first line of numbers is the input mesh (n
/// points); the n^3 rows after it are integer r g b with blue running fastest, scaled
/// to the smallest 2^k - 1 at or above the largest value (1023, 4095, 65535).
fn read_3dl(text: &str) -> Option<(usize, Vec<f32>)> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && l.split_whitespace().all(|w| w.parse::<f64>().is_ok()));
    let n = lines.next()?.split_whitespace().count();
    let rows: Vec<[f64; 3]> = lines
        .filter_map(|l| {
            let v: Vec<f64> = l.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            (v.len() == 3).then(|| [v[0], v[1], v[2]])
        })
        .collect();
    if n < 2 || rows.len() != n * n * n {
        return None;
    }
    let max = rows.iter().flatten().fold(0.0f64, |m, v| m.max(*v));
    let mut scale = 1.0f64;
    while scale < max {
        scale = scale * 2.0 + 1.0;
    }
    let mut vals = vec![0.0f32; n * n * n * 3];
    for (i, row) in rows.iter().enumerate() {
        // .3dl index: (r * n + g) * n + b; .cube index: (b * n + g) * n + r
        let (r, g, b) = (i / (n * n), i / n % n, i % n);
        let j = ((b * n + g) * n + r) * 3;
        for k in 0..3 {
            vals[j + k] = (row[k] / scale) as f32;
        }
    }
    Some((n, vals))
}

/// A .cube or .3dl 3D LUT as an mpv user shader, written once to `dir` (named by a hash of the
/// file), for renderers without mpv's `lut` option. The Mac draws with mpv's "gpu"
/// renderer, which ignores `lut` (measured: the picture did not change), so the LUT
/// becomes a 3D texture applied at OUTPUT, after colour correction, as gpu-next does.
/// None for a file that is not a readable 3D .cube or .3dl.
pub fn lut_shader(cube: &str, dir: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::fmt::Write;
    let text = std::fs::read_to_string(cube).ok()?;
    let (mut n, mut lo, mut hi, mut vals) = (0usize, [0.0f32; 3], [1.0f32; 3], Vec::new());
    if cube.to_lowercase().ends_with(".3dl") {
        (n, vals) = read_3dl(&text)?;
    }
    let three_dl = !vals.is_empty();
    for line in text.lines().filter(|_| !three_dl) {
        let l = line.trim();
        let mut it = l.split_whitespace();
        match it.next() {
            None => {}
            Some(k) if k.starts_with('#') => {}
            Some("LUT_3D_SIZE") => n = it.next()?.parse().ok()?,
            Some("DOMAIN_MIN") => {
                for v in lo.iter_mut() {
                    *v = it.next()?.parse().ok()?;
                }
            }
            Some("DOMAIN_MAX") => {
                for v in hi.iter_mut() {
                    *v = it.next()?.parse().ok()?;
                }
            }
            Some(k) if k.parse::<f32>().is_ok() => {
                vals.push(k.parse::<f32>().ok()?);
                for _ in 0..2 {
                    vals.push(it.next()?.parse().ok()?);
                }
            }
            Some(_) => {} // TITLE, LUT_1D_SIZE and the like
        }
    }
    if n < 2 || vals.len() != n * n * n * 3 {
        return None;
    }
    // red runs fastest in .cube, as x does in a 3D texture
    let mut hex = String::with_capacity(n * n * n * 32);
    for rgb in vals.chunks_exact(3) {
        for v in [rgb[0], rgb[1], rgb[2], 1.0] {
            for b in v.to_le_bytes() {
                let _ = write!(hex, "{b:02x}");
            }
        }
    }
    let body = format!(
        "//!TEXTURE ARKVID_LUT\n//!SIZE {n} {n} {n}\n//!FORMAT rgba32f\n//!FILTER LINEAR\n{hex}\n\n\
         //!HOOK OUTPUT\n//!BIND HOOKED\n//!BIND ARKVID_LUT\n//!DESC ArkVid LUT\n\n\
         vec4 hook() {{\n    vec4 c = HOOKED_tex(HOOKED_pos);\n    \
         vec3 x = clamp((c.rgb - vec3({:.6}, {:.6}, {:.6})) / vec3({:.6}, {:.6}, {:.6}), 0.0, 1.0);\n    \
         c.rgb = texture(ARKVID_LUT, x * {:.6} + {:.6}).rgb;\n    return c;\n}}\n",
        lo[0], lo[1], lo[2],
        hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2],
        (n - 1) as f32 / n as f32,
        0.5 / n as f32,
    );
    let tag = body.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let out = dir.join(format!("lut-{tag:016x}.glsl"));
    if !out.exists() {
        std::fs::write(&out, body).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod lut_tests {
    /// The same LUT as .cube and .3dl gives the same shader data.
    #[test]
    fn three_dl_matches_cube() {
        let n = 3usize;
        let f = |v: usize| v as f64 / (n - 1) as f64;
        // a LUT that swaps red and blue and darkens green
        let out = |r: usize, g: usize, b: usize| [f(b), f(g) * 0.5, f(r)];
        let mut cube = String::from("LUT_3D_SIZE 3\n");
        for b in 0..n { for g in 0..n { for r in 0..n {
            let o = out(r, g, b);
            cube += &format!("{} {} {}\n", o[0], o[1], o[2]);
        } } }
        let mut tdl = String::from("0 512 1023\n");
        for r in 0..n { for g in 0..n { for b in 0..n {
            let o = out(r, g, b);
            tdl += &format!("{} {} {}\n", (o[0] * 4095.0).round(), (o[1] * 4095.0).round(), (o[2] * 4095.0).round());
        } } }
        let d = std::env::temp_dir().join(format!("arkvid-lut-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.cube"), cube).unwrap();
        std::fs::write(d.join("a.3dl"), tdl).unwrap();
        let hex = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap().lines().nth(4).unwrap().to_string();
        let a = hex(super::lut_shader(d.join("a.cube").to_str().unwrap(), &d).unwrap());
        let b = hex(super::lut_shader(d.join("a.3dl").to_str().unwrap(), &d).unwrap());
        let _ = std::fs::remove_dir_all(&d);
        // floats from 4095 steps: compare the decoded values, not the bytes
        let dec = |h: &str| (0..h.len() / 8).map(|i| f32::from_le_bytes(u32::from_str_radix(&h[i * 8..i * 8 + 8], 16).unwrap().to_be_bytes())).collect::<Vec<f32>>();
        let (va, vb) = (dec(&a), dec(&b));
        assert_eq!(va.len(), vb.len());
        assert!(va.iter().zip(&vb).all(|(x, y)| (x - y).abs() < 1e-3), "values differ");
    }
}
