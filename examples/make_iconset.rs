//! Render assets/icon.svg into a macOS .iconset folder (scripts/build-macos.sh).
//! Usage: cargo run --example make_iconset -- <dir>.iconset

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("iconset folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon.svg")).unwrap();
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).unwrap();
    for base in [16u32, 32, 128, 256, 512] {
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            let s = base * scale;
            let mut pm = resvg::tiny_skia::Pixmap::new(s, s).unwrap();
            let k = s as f32 / tree.size().width().max(tree.size().height());
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
            pm.save_png(dir.join(format!("icon_{base}x{base}{suffix}.png"))).unwrap();
        }
    }
}
