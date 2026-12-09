//! Rasterize the embedded app logo (`assets/logo.svg`).
//!
//! One source, two consumers: the native window icon ([`icon`], which egui
//! documents as straight/unmultiplied RGBA) and the nav-rail texture
//! ([`color_image`], premultiplied — exactly what `tiny-skia` renders, so no
//! conversion is needed there).

use resvg::tiny_skia;
use resvg::usvg;

/// Render the embedded SVG into a `size`×`size` pixmap (premultiplied RGBA).
fn render(size: u32) -> Option<tiny_skia::Pixmap> {
    let options = usvg::Options::default();
    let resolvers = usvg::Resolvers::default();
    let tree = usvg::Tree::from_data(
        include_bytes!("../../assets/logo.svg"),
        &options,
        &resolvers,
    )
    .ok()?;

    // Uniform "contain" scale, centered — the logo is square today, but a
    // future asset may not be.
    let svg = tree.size();
    let scale = (size as f32 / svg.width()).min(size as f32 / svg.height());
    let tx = (size as f32 - svg.width() * scale) / 2.0;
    let ty = (size as f32 - svg.height() * scale) / 2.0;

    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, tx, ty),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

/// The app logo as a window/taskbar icon (`size`×`size`, straight alpha).
///
/// A broken asset yields `None`; callers fall back to the default icon.
pub fn icon(size: u32) -> Option<egui::IconData> {
    let pixmap = render(size)?;
    let mut rgba = pixmap.data().to_vec();
    unpremultiply(&mut rgba);
    Some(egui::IconData {
        width: size,
        height: size,
        rgba,
    })
}

/// The app logo as a `ColorImage` for `ctx.load_texture` (`size`×`size`).
pub fn color_image(size: u32) -> Option<egui::ColorImage> {
    let pixmap = render(size)?;
    Some(egui::ColorImage::from_rgba_premultiplied(
        [size as usize, size as usize],
        pixmap.data(),
    ))
}

/// `tiny-skia` renders premultiplied; `IconData` documents straight alpha.
fn unpremultiply(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 0 {
            px[..3].fill(0);
        } else if a < 255 {
            for c in &mut px[..3] {
                *c = (((*c as u32 * 255) + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_rasterizes_to_the_requested_square() {
        let icon = icon(64).expect("embedded logo.svg must render");
        assert_eq!((icon.width, icon.height), (64, 64));
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        // Something must actually be painted, not a blank frame.
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
    }

    #[test]
    fn color_image_matches_the_requested_square() {
        let image = color_image(32).expect("embedded logo.svg must render");
        assert_eq!(image.resolution(), [32, 32]);
    }

    #[test]
    fn unpremultiply_restores_straight_alpha() {
        let mut px = [
            100, 50, 25, 128, // semi-transparent: RGB ÷ alpha
            10, 20, 30, 255, // opaque: unchanged
            9, 9, 9, 0, // fully transparent: RGB zeroed
        ];
        unpremultiply(&mut px);
        assert_eq!(px, [199, 100, 50, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }
}
