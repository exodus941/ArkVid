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
