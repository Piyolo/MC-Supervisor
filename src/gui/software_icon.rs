//! Embedded official-style software artwork for all catalog engines.
//!
//! Every SVG lives in `assets/icons/software/` and is compiled into the
//! binary. Rasterization uses the same paths-only resvg pipeline as the app
//! logo; decoded images are uploaded once per [`egui::Context`] and cached as
//! textures. A broken asset always degrades to the bundled fallback glyph â€”
//! never a panic or a missing-texture box.

use egui::{Color32, ColorImage, Rect, Response, Sense, TextureHandle, Ui};
use resvg::tiny_skia;
use resvg::usvg;

pub const ENGINES: [&str; 11] = [
    "vanilla",
    "snapshot",
    "paper",
    "spigot",
    "purpur",
    "fabric",
    "quilt",
    "neoforge",
    "forge",
    "modrinth",
    "arclight",
];

const RASTER_SIZE: u32 = 96;

const VANILLA: &[u8] = include_bytes!("../../assets/icons/software/vanilla.svg");
const SNAPSHOT: &[u8] = include_bytes!("../../assets/icons/software/snapshot.svg");
const PAPER: &[u8] = include_bytes!("../../assets/icons/software/paper.svg");
const SPIGOT: &[u8] = include_bytes!("../../assets/icons/software/spigot.svg");
const PURPUR: &[u8] = include_bytes!("../../assets/icons/software/purpur.svg");
const FABRIC: &[u8] = include_bytes!("../../assets/icons/software/fabric.svg");
const QUILT: &[u8] = include_bytes!("../../assets/icons/software/quilt.svg");
const NEOFORGE: &[u8] = include_bytes!("../../assets/icons/software/neoforge.svg");
const FORGE: &[u8] = include_bytes!("../../assets/icons/software/forge.svg");
const MODRINTH: &[u8] = include_bytes!("../../assets/icons/software/modrinth.svg");
const ARCLIGHT: &[u8] = include_bytes!("../../assets/icons/software/arclight.svg");
const FALLBACK: &[u8] = include_bytes!("../../assets/icons/software/_fallback.svg");

/// Embedded SVG source for a catalog key (normalized; unknown keys fall back).
pub fn svg_bytes(engine: &str) -> &'static [u8] {
    if !crate::engines::is_known(engine) {
        return FALLBACK;
    }
    let key = crate::engines::normalize(engine);
    match key.as_str() {
        "vanilla" => VANILLA,
        "snapshot" => SNAPSHOT,
        "paper" => PAPER,
        "spigot" => SPIGOT,
        "purpur" => PURPUR,
        "fabric" => FABRIC,
        "quilt" => QUILT,
        "neoforge" => NEOFORGE,
        "forge" => FORGE,
        "modrinth" => MODRINTH,
        "arclight" => ARCLIGHT,
        _ => FALLBACK,
    }
}

/// Rasterize raw SVG bytes into a square premultiplied `ColorImage`.
/// Returns `None` when the bytes are not a valid SVG.
pub fn rasterize(svg: &[u8], size: u32) -> Option<ColorImage> {
    let options = usvg::Options::default();
    let resolvers = usvg::Resolvers::default();
    let tree = usvg::Tree::from_data(svg, &options, &resolvers).ok()?;
    let src = tree.size();
    if src.width() <= 0.0 || src.height() <= 0.0 {
        return None;
    }
    let scale = (size as f32 / src.width()).min(size as f32 / src.height());
    let tx = (size as f32 - src.width() * scale) / 2.0;
    let ty = (size as f32 - src.height() * scale) / 2.0;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, tx, ty),
        &mut pixmap.as_mut(),
    );
    Some(ColorImage::from_rgba_premultiplied(
        [size as usize, size as usize],
        pixmap.data(),
    ))
}

/// Decoded image for an engine: embedded SVG, then the bundled fallback SVG,
/// then a tiny procedurally painted placeholder so even a corrupted build
/// still yields a usable image.
pub fn image_for(engine: &str, size: u32) -> ColorImage {
    rasterize(svg_bytes(engine), size)
        .or_else(|| rasterize(FALLBACK, size))
        .unwrap_or_else(|| placeholder(size))
}

fn placeholder(size: u32) -> ColorImage {
    let size = size.max(1);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let c = size as f32 * 0.18;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let inner =
                fx >= c && fy >= c && fx <= size as f32 - c && fy <= size as f32 - c;
            if inner {
                let idx = ((y * size + x) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(&[71, 85, 105, 255]);
            }
        }
    }
    ColorImage::from_rgba_premultiplied([size as usize, size as usize], &rgba)
}

/// Shared nearest-to-sharp linear texture for `engine`, uploaded on first use.
pub fn texture(ctx: &egui::Context, engine: &str) -> TextureHandle {
    let key = crate::engines::normalize(engine);
    let id = egui::Id::unique(("mc-supervisor-software-icon", key.clone()));
    if let Some(texture) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let image = image_for(&key, RASTER_SIZE);
    let texture = ctx.load_texture(
        format!("software-icon-{key}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

fn paint(painter: &egui::Painter, texture: &TextureHandle, rect: Rect) {
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Draw a bare engine icon (no tile) inside a `size`Ã—`size` square.
pub fn icon(ui: &mut Ui, engine: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let texture = texture(ui.ctx(), engine);
    paint(ui.painter(), &texture, rect);
    response
}

/// Draw an engine icon on a subtle rounded dark tile with padding â€” the
/// standard card/badge treatment. Keeps full-colour branding legible on every
/// surface without changing the caller's row height.
pub fn paint_tile_at(ui: &Ui, engine: &str, rect: Rect) {
    let size = rect.width().min(rect.height());
    let radius = (size * 0.24).clamp(5.0, 10.0);
    let bg = Color32::from_rgb(15, 23, 42);
    let stroke = egui::Stroke::new(1.0, Color32::from_rgb(51, 65, 85));
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(radius as u8),
        bg,
        stroke,
        egui::StrokeKind::Inside,
    );
    let pad = (size * 0.14).max(2.0);
    paint_at(ui, engine, rect.shrink(pad));
}

pub fn tile(ui: &mut Ui, engine: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    paint_tile_at(ui, engine, rect);
    response
}

/// Paint an engine icon at an arbitrary rect (used inside custom-painted rows).
pub fn paint_at(ui: &Ui, engine: &str, rect: Rect) {
    let texture = texture(ui.ctx(), engine);
    paint(ui.painter(), &texture, rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_pixels(image: &ColorImage) -> bool {
        image.pixels().iter().any(|p| p.a() > 0)
    }

    #[test]
    fn all_eleven_engines_have_embedded_nonblank_icons() {
        assert_eq!(ENGINES.len(), crate::engines::ENGINES.len());
        for key in ENGINES {
            assert_eq!(crate::engines::normalize(key), key);
            let image = rasterize(svg_bytes(key), 64).unwrap_or_else(|| {
                panic!("{key}.svg did not decode")
            });
            assert_eq!(image.resolution(), [64, 64]);
            assert!(has_pixels(&image), "{key}.svg rendered blank");
        }
    }

    #[test]
    fn icons_decode_sharply_and_distinctly() {
        let mut signatures = std::collections::HashSet::new();
        for key in ENGINES {
            let image = image_for(key, 96);
            assert_eq!(image.resolution(), [96, 96]);
            let opaque = image.pixels().iter().filter(|p| p.a() == 255).count();
            assert!(opaque > 400, "{key} looks empty ({opaque} opaque px)");
            let signature: u64 = image
                .pixels()
                .iter()
                .enumerate()
                .map(|(i, p)| (i as u64).wrapping_mul(u32::from_le_bytes([p.r(), p.g(), p.b(), p.a()]) as u64))
                .fold(0xcbf29ce484222325, |a, b| (a ^ b).wrapping_mul(0x100000001b3));
            signatures.insert(signature);
        }
        assert_eq!(signatures.len(), ENGINES.len(), "each engine must have its own artwork");
    }

    #[test]
    fn unknown_engine_and_invalid_svg_degrade_to_fallback() {
        assert_eq!(svg_bytes("mystery"), FALLBACK);
        assert!(rasterize(b"<not-svg", 32).is_none());
        let image = image_for("mystery", 32);
        assert_eq!(image.resolution(), [32, 32]);
        assert!(has_pixels(&image));
        // The procedural placeholder is only a last resort and still draws.
        assert!(has_pixels(&placeholder(16)));
    }

    #[test]
    fn texture_is_cached_per_engine() {
        let ctx = egui::Context::default();
        let a = texture(&ctx, "paper");
        let b = texture(&ctx, "Paper");
        assert_eq!(a.id(), b.id());
        let c = texture(&ctx, "fabric");
        assert_ne!(a.id(), c.id());
    }
}
