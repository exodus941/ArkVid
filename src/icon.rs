//! The app icon at run time (window and taskbar), drawn from assets/icon.svg.
//! build.rs makes the exe icon from the same file.

static SVG: &[u8] = include_bytes!("../assets/icon.svg");

/// Straight-alpha RGBA of the icon at `size` px.
pub fn rgba(size: u32) -> Vec<u8> {
    let Ok(tree) = resvg::usvg::Tree::from_data(SVG, &resvg::usvg::Options::default()) else {
        return vec![0; (size * size * 4) as usize];
    };
    let mut pm = resvg::tiny_skia::Pixmap::new(size, size).unwrap();
    let k = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let mut px = pm.take();
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    px
}

pub fn window_icon(size: u32) -> Option<winit::window::Icon> {
    winit::window::Icon::from_rgba(rgba(size), size, size).ok()
}
