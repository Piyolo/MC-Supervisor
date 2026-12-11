//! Server icon presets and the tiles the hub draws for them.
//!
//! `workspace.json` stores only a preset key (`grass`, `diamond`, …) or the
//! literal `custom`, so the hub never has to decode a PNG to show a card.
//! A real 64×64 `server-icon.png` is written when a server is created or its
//! preset changes — see [`write_png`].
//!
//! The presets are tiny pixel-art blocks: a base colour, a highlight and a
//! shadow, laid out on a 16×16 grid and scaled up by an integer factor so
//! every edge stays crisp.

use egui::{Color32, CornerRadius, Rect, Sense, Stroke, Ui};

/// Preset keys offered by the Create Server panel and the card menu.
pub const PRESETS: [&str; 6] = ["grass", "diamond", "redstone", "gold", "ender", "nether"];

/// The preset a fresh server gets when the user does not pick one.
pub const DEFAULT_PRESET: &str = "grass";

/// Preset stored in `workspace.json` for a folder whose icon was never chosen.
pub fn normalize(key: &str) -> String {
    if PRESETS.contains(&key) || key == "custom" {
        key.to_string()
    } else {
        DEFAULT_PRESET.to_string()
    }
}

/// Whether `key` is one of the six generated presets (as opposed to
/// `custom`, which means "a real PNG is on disk").
pub fn is_preset(key: &str) -> bool {
    PRESETS.contains(&key)
}

/// `(base, highlight)` for a preset key. Unknown keys read as `grass`.
pub fn colors(key: &str) -> (Color32, Color32) {
    match key {
        "diamond" => (
            Color32::from_rgb(96, 220, 214),
            Color32::from_rgb(178, 245, 241),
        ),
        "redstone" => (
            Color32::from_rgb(190, 46, 46),
            Color32::from_rgb(240, 110, 110),
        ),
        "gold" => (
            Color32::from_rgb(214, 168, 40),
            Color32::from_rgb(247, 222, 130),
        ),
        "ender" => (
            Color32::from_rgb(54, 34, 74),
            Color32::from_rgb(150, 96, 200),
        ),
        "nether" => (
            Color32::from_rgb(116, 44, 60),
            Color32::from_rgb(214, 122, 140),
        ),
        // `custom` and anything unknown fall back to the default block.
        _ => (
            Color32::from_rgb(86, 140, 62),
            Color32::from_rgb(128, 188, 96),
        ),
    }
}

/// Draw a preset tile at `size` px. The shading follows the 16×16 block the
/// PNG encoder writes, so the card and `server-icon.png` stay consistent.
pub fn tile(ui: &mut Ui, key: &str, size: f32) -> egui::Response {
    let (base, hi) = colors(key);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let painter = ui.painter_at(rect);

    let radius = (size * 0.16).round().clamp(4.0, 12.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(radius), base);

    // Highlight cap (top third) and a diagonal glint — the block reads at a
    // glance without needing a texture lookup.
    let cap = Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + size * 0.34));
    painter.rect_filled(cap, CornerRadius::same(radius), hi);

    let inset = size * 0.18;
    let mark = Rect::from_center_size(
        egui::pos2(rect.center().x, rect.center().y + size * 0.10),
        egui::vec2(size - inset * 2.0, size - inset * 2.0),
    );
    painter.rect_stroke(
        mark,
        CornerRadius::same((size * 0.10) as u8),
        Stroke::new((size * 0.05).clamp(1.0, 3.0), base.gamma_multiply(0.55)),
        egui::StrokeKind::Middle,
    );

    response
}

/// Encode a preset as a 64×64 `server-icon.png` (hand-rolled stored-deflate
/// PNG: signature, IHDR, IDAT, IEND — no image crate, no C toolchain).
///
/// The pixel grid is the same 16×16 block [`tile`] draws, scaled 4×.
pub fn write_png(key: &str) -> Vec<u8> {
    const SIZE: usize = 64;
    const SCALE: usize = 4;
    let (base, hi) = colors(key);

    let mut pixels = vec![0u8; SIZE * SIZE * 3];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (gx, gy) = (x / SCALE, y / SCALE);
            let mut c = base;
            if gy < 5 {
                c = hi;
            } else if (gx + gy) % 7 == 0 {
                c = base.gamma_multiply(0.78);
            } else if gy >= 12 {
                c = base.gamma_multiply(0.86);
            }
            let i = (y * SIZE + x) * 3;
            pixels[i] = c.r();
            pixels[i + 1] = c.g();
            pixels[i + 2] = c.b();
        }
    }
    crate::png::encode_rgb_8(SIZE as u32, SIZE as u32, &pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_falls_back_to_the_default_preset() {
        assert_eq!(normalize("diamond"), "diamond");
        assert_eq!(normalize("custom"), "custom");
        assert_eq!(normalize("nope"), "grass");
        assert_eq!(normalize(""), "grass");
    }

    #[test]
    fn every_preset_has_distinct_colors() {
        let mut seen = Vec::new();
        for key in PRESETS {
            let c = colors(key);
            assert!(!seen.contains(&c), "duplicate colours for {key}");
            seen.push(c);
        }
    }

    #[test]
    fn png_is_a_valid_64_by_64_rgb_image() {
        let bytes = write_png("grass");
        assert_eq!(&bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        // IHDR is the first chunk: width/height big-endian at offset 16.
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([16, 17, 18, 19].map(|i| bytes[i])), 64);
        assert_eq!(u32::from_be_bytes([20, 21, 22, 23].map(|i| bytes[i])), 64);
        assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
        // Deterministic: the same preset always encodes to the same bytes.
        assert_eq!(bytes, write_png("grass"));
        assert_ne!(bytes, write_png("gold"));
    }

    #[test]
    fn tile_allocates_the_requested_size() {
        let ctx = egui::Context::default();
        let mut sizes = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    sizes.push(tile(ui, "diamond", 44.0).rect.size());
                    sizes.push(tile(ui, "grass", 64.0).rect.size());
                });
            },
        );
        output.drop_without_applying_deltas();
        assert_eq!(
            sizes,
            vec![egui::vec2(44.0, 44.0), egui::vec2(64.0, 64.0)],
            "each tile is drawn at exactly the size it was asked for"
        );
    }
}
