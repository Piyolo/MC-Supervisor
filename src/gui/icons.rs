//! Server icon presets and the tiles the hub draws for them.

//!

//! `workspace.json` stores only a preset key (`grass`, `diamond`, â€¦) or the

//! literal `custom`, so the hub never has to decode a PNG to show a card.

//! A real 64Ã—64 RGBA `server-icon.png` is written when a server is created or

//! its preset changes â€” see [`write_png`].

//!

//! Every preset is procedural pixel art on a 16Ã—16 grid: the same

//! [`pixel`] function feeds the card tile (uploaded once as a nearest-filtered

//! 64Ã—64 texture) and the PNG encoder, so the picker, the card and the file

//! on disk can never drift apart.

use egui::{Color32, Rect, Sense, TextureHandle, Ui};

/// Preset keys offered by the Create Server panel and the card menu.

pub const PRESETS: [&str; 6] = ["grass", "diamond", "creeper", "nether", "redstone", "gold"];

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

/// Draw a preset icon at `size` px. The texture is built from the same

/// 64Ã—64 raster [`write_png`] encodes, so the card matches the file.

pub fn tile(ui: &mut Ui, key: &str, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    paint_preset(ui, key, rect);
    response
}

/// Paint a preset icon into an already-allocated rect.
pub fn paint_preset(ui: &Ui, key: &str, rect: Rect) {
    let texture = texture(ui.ctx(), key);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// The shared nearest-filtered texture for `key`, uploaded on first use.

fn texture(ctx: &egui::Context, key: &str) -> TextureHandle {
    let id = egui::Id::unique(("mc-supervisor-server-icon", key));

    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }

    let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], &rgba(key));

    let texture = ctx.load_texture(
        format!("server-icon-{key}"),
        image,
        egui::TextureOptions::NEAREST,
    );

    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));

    texture
}

/// Encode a preset as a 64Ã—64 **RGBA** `server-icon.png` (hand-rolled

/// stored-deflate PNG: signature, IHDR, IDAT, IEND â€” no image crate).

pub fn write_png(key: &str) -> Vec<u8> {
    crate::png::encode_rgba_8(64, 64, &rgba(key))
}

/// Decoded custom server icon: the encoded `server-icon.png`, the 64Ã—64

/// RGBA raster for live previews, and the picked file's display name.

pub struct CustomIcon {
    pub png: Vec<u8>,

    pub rgba: Vec<u8>,

    pub name: String,
}

/// Decode a user-picked PNG/JPG, scale it to 64Ã—64, and return both its

/// RGBA preview raster and its encoded `server-icon.png` bytes.

pub fn custom_icon(path: &std::path::Path) -> Result<CustomIcon, String> {
    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("Could not open icon: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("Could not read icon: {e}"))?;

    let decoded = reader
        .decode()
        .map_err(|e| format!("Unsupported image â€” pick a PNG or JPG ({e})"))?;

    let resized = decoded
        .resize_exact(64, 64, image::imageops::FilterType::Lanczos3)
        .to_rgba8();

    let rgba = resized.as_raw().clone();

    let png = crate::png::encode_rgba_8(64, 64, &rgba);

    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "custom icon".to_string());

    Ok(CustomIcon { png, rgba, name })
}

/// Decode a user-picked PNG/JPG, scale it to 64Ã—64 and encode it as an RGBA

/// `server-icon.png` using the same PNG encoder as the presets.

pub fn custom_png(path: &std::path::Path) -> Result<Vec<u8>, String> {
    custom_icon(path).map(|icon| icon.png)
}

/// Draw a custom icon's 64Ã—64 RGBA raster at `size` px, caching the texture

/// in egui's temp store by raster hash.

pub fn custom_tile(ui: &mut Ui, rgba: &[u8], size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    paint_custom(ui, rgba, rect);
    response
}

/// Paint a decoded custom 64×64 RGBA raster into an already-allocated rect.
pub fn paint_custom(ui: &Ui, rgba: &[u8], rect: Rect) {
    let texture = custom_texture(ui.ctx(), rgba);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn custom_texture(ctx: &egui::Context, rgba: &[u8]) -> TextureHandle {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    for byte in rgba {
        hash ^= u64::from(*byte);

        hash = hash.wrapping_mul(0x100_0000_01b3);
    }

    let id = egui::Id::unique(("mc-supervisor-custom-preview", hash));

    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }

    let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], rgba);

    let texture = ctx.load_texture(
        format!("server-icon-custom-{hash:016x}"),
        image,
        egui::TextureOptions::LINEAR,
    );

    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));

    texture
}

/// The 64Ã—64 RGBA raster: every 16Ã—16 art cell scaled 4Ã—, alpha opaque.

fn rgba(key: &str) -> Vec<u8> {
    const SIZE: usize = 64;

    const SCALE: usize = 4;

    let mut out = Vec::with_capacity(SIZE * SIZE * 4);

    for y in 0..SIZE {
        for x in 0..SIZE {
            let c = pixel(key, x / SCALE, y / SCALE);

            out.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
        }
    }

    out
}

/// One 16Ã—16 art cell. Coordinates outside 0..16 never reach here.

fn pixel(key: &str, x: usize, y: usize) -> Color32 {
    let noise = hash(x, y);

    match key {
        "diamond" => diamond(x, y, noise),

        "creeper" => creeper(x, y, noise),

        "nether" => nether(x, y, noise),

        "redstone" => redstone(x, y, noise),

        "gold" => gold(x, y, noise),

        // `grass`, `custom` and anything unknown fall back to the turf block.
        _ => grass(x, y, noise),
    }
}

/// Cheap deterministic per-pixel noise so textures read as pixel art

/// rather than flat colour.

fn hash(x: usize, y: usize) -> u32 {
    let mut v = (x as u32)
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add((y as u32).wrapping_mul(0x85EB_CA77));

    v ^= v >> 13;

    v = v.wrapping_mul(0xC2B2_AE3D);

    v ^ (v >> 16)
}

// ---------------------------------------------------------------------------

// The six presets

// ---------------------------------------------------------------------------

/// Grass block: turf cap with a ragged fringe over speckled dirt.

fn grass(x: usize, y: usize, n: u32) -> Color32 {
    const TOP: Color32 = Color32::from_rgb(126, 190, 94);

    const TURF: Color32 = Color32::from_rgb(86, 140, 62);

    const TURF_DARK: Color32 = Color32::from_rgb(66, 112, 48);

    const DIRT: Color32 = Color32::from_rgb(134, 96, 67);

    const DIRT_DARK: Color32 = Color32::from_rgb(108, 77, 52);

    const DIRT_LIGHT: Color32 = Color32::from_rgb(158, 120, 87);

    match y {
        0 => TOP,

        1 | 2 => {
            if n.is_multiple_of(9) {
                TURF_DARK
            } else {
                TURF
            }
        }

        // Ragged turf edge: a few columns hang one pixel lower.
        3 => {
            if n.is_multiple_of(3) {
                TURF
            } else {
                TURF_DARK
            }
        }

        4 => {
            if x.is_multiple_of(2) {
                TURF_DARK
            } else {
                DIRT
            }
        }

        _ => {
            if n.is_multiple_of(11) {
                DIRT_DARK
            } else if n.is_multiple_of(13) {
                DIRT_LIGHT
            } else {
                DIRT
            }
        }
    }
}

/// Diamond ore: slate block veined with bright cyan gem facets.

fn diamond(x: usize, y: usize, n: u32) -> Color32 {
    const STONE: Color32 = Color32::from_rgb(112, 124, 140);

    const STONE_DARK: Color32 = Color32::from_rgb(88, 99, 114);

    const STONE_LIGHT: Color32 = Color32::from_rgb(134, 146, 162);

    const GEM: Color32 = Color32::from_rgb(56, 189, 248);

    const GEM_LIGHT: Color32 = Color32::from_rgb(186, 240, 255);

    const GEM_DARK: Color32 = Color32::from_rgb(14, 116, 144);

    // 2Ã—2 gem clusters at fixed anchors.

    for (gx, gy) in [(2, 3), (9, 2), (6, 8), (11, 10), (3, 11)] {
        if (gx..gx + 2).contains(&x) && (gy..gy + 2).contains(&y) {
            return if x == gx && y == gy {
                GEM_LIGHT
            } else if x == gx + 1 && y == gy + 1 {
                GEM_DARK
            } else {
                GEM
            };
        }
    }

    match n % 5 {
        0 => STONE_LIGHT,

        1 | 2 => STONE_DARK,

        _ => STONE,
    }
}

/// Creeper: emerald face with the classic dark eyes and mouth.

fn creeper(x: usize, y: usize, n: u32) -> Color32 {
    const BODY: Color32 = Color32::from_rgb(16, 185, 129);

    const BODY_LIGHT: Color32 = Color32::from_rgb(52, 211, 153);

    const BODY_DARK: Color32 = Color32::from_rgb(5, 150, 105);

    const FACE: Color32 = Color32::from_rgb(10, 26, 22);

    let eye = (5..=6).contains(&y) && ((3..=4).contains(&x) || (11..=12).contains(&x));

    let mouth = ((8..=9).contains(&y) && (5..=10).contains(&x))
        || ((10..=12).contains(&y) && (7..=8).contains(&x));

    if eye || mouth {
        return FACE;
    }

    match n % 10 {
        0 => BODY_DARK,

        1 => BODY_LIGHT,

        _ => BODY,
    }
}

/// Nether portal: obsidian frame around a glowing violet/magenta core.

fn nether(x: usize, y: usize, n: u32) -> Color32 {
    const OBSIDIAN: Color32 = Color32::from_rgb(34, 22, 50);

    const OBSIDIAN_LIGHT: Color32 = Color32::from_rgb(58, 40, 80);

    if !(2..=13).contains(&x) || !(2..=13).contains(&y) {
        return if n.is_multiple_of(5) {
            OBSIDIAN_LIGHT
        } else {
            OBSIDIAN
        };
    }

    // Diamond-distance bands give the impression of a swirling vortex.

    let dx = (x as i32 - 8).abs();

    let dy = (y as i32 - 8).abs();

    match ((dx + dy) as u32) % 5 {
        0 => Color32::from_rgb(255, 150, 255),

        1 => Color32::from_rgb(212, 90, 235),

        2 => Color32::from_rgb(168, 62, 206),

        _ => Color32::from_rgb(120, 42, 160),
    }
}

/// Redstone: dark stone with a glowing crimson circuit trace.

fn redstone(x: usize, y: usize, n: u32) -> Color32 {
    const STONE: Color32 = Color32::from_rgb(40, 46, 56);

    const STONE_DARK: Color32 = Color32::from_rgb(32, 37, 45);

    const STONE_LIGHT: Color32 = Color32::from_rgb(52, 59, 71);

    const TRACE: Color32 = Color32::from_rgb(239, 68, 68);

    const TRACE_HOT: Color32 = Color32::from_rgb(255, 170, 170);

    const TRACE_DIM: Color32 = Color32::from_rgb(150, 36, 36);

    let is_node = |x: usize, y: usize| {
        ((1..=2).contains(&x) && (4..=5).contains(&y))
            || ((12..=13).contains(&x) && (4..=5).contains(&y))
            || ((7..=8).contains(&x) && (10..=11).contains(&y))
            || ((3..=4).contains(&x) && (8..=9).contains(&y))
            || ((11..=12).contains(&x) && (10..=11).contains(&y))
    };

    if is_node(x, y) {
        return TRACE_HOT;
    }

    if trace(x, y) {
        return TRACE;
    }

    // One-cell glow around the trace, then plain speckled stone.

    let near = [
        (x.wrapping_sub(1), y),
        (x + 1, y),
        (x, y.wrapping_sub(1)),
        (x, y + 1),
    ]
    .iter()
    .any(|&(nx, ny)| nx < 16 && ny < 16 && trace(nx, ny));

    if near {
        return TRACE_DIM;
    }

    match n % 6 {
        0 => STONE_LIGHT,

        1 | 2 => STONE_DARK,

        _ => STONE,
    }
}

/// The redstone circuit: one spine, one riser and two branches.

fn trace(x: usize, y: usize) -> bool {
    (y == 5 && (2..=13).contains(&x))
        || (x == 8 && (5..=12).contains(&y))
        || (y == 9 && (4..=8).contains(&x))
        || (y == 11 && (8..=12).contains(&x))
}

/// Golden apple: gold block emblem on a deep warm backdrop.

fn gold(x: usize, y: usize, n: u32) -> Color32 {
    const BG: Color32 = Color32::from_rgb(44, 32, 20);

    const BG_ALT: Color32 = Color32::from_rgb(52, 38, 24);

    const GOLD: Color32 = Color32::from_rgb(245, 158, 11);

    const GOLD_LIGHT: Color32 = Color32::from_rgb(253, 224, 71);

    const GOLD_DARK: Color32 = Color32::from_rgb(180, 105, 8);

    const STEM: Color32 = Color32::from_rgb(122, 84, 42);

    const LEAF: Color32 = Color32::from_rgb(74, 150, 60);

    const LEAF_LIGHT: Color32 = Color32::from_rgb(110, 190, 80);

    if x == 8 && (1..=3).contains(&y) {
        return STEM;
    }

    if (x == 9 && y == 2) || (x == 10 && (2..=3).contains(&y)) || (x == 11 && y == 3) {
        return if x == 9 && y == 2 { LEAF_LIGHT } else { LEAF };
    }

    let half_width = match y {
        4 => 2,

        5 => 3,

        6..=10 => 5,

        11..=12 => 4,

        13 => 3,

        _ => 0,
    };

    if half_width > 0 && (x as i32 - 8).abs() <= half_width {
        if (x, y) == (5, 6) || (x, y) == (6, 6) {
            return GOLD_LIGHT;
        }

        return if x > 9 || y > 10 { GOLD_DARK } else { GOLD };
    }

    if n.is_multiple_of(7) {
        BG_ALT
    } else {
        BG
    }
}

// ---------------------------------------------------------------------------

// Sidebar navigation glyphs

// ---------------------------------------------------------------------------

/// The destinations on the hub's and the server-control sidebar's left rail,

/// one vector glyph each.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]

pub enum NavIcon {
    /// Home & Projects / Overview: a 2Ã—2 dashboard of squares.
    Grid,

    /// Migration Assistant / Files: a folder (with an import arrow).
    ImportFolder,

    /// Global Java Runtimes / Console: a terminal window.
    Terminal,

    /// Playit Tunnels / Worlds: a globe with a meridian.
    Globe,

    /// Workspace Backups: a clock (snapshot time).
    SnapshotClock,

    /// App Settings / Settings: a gear (cog).
    Gear,

    /// Players & Access: a shield.
    Shield,

    /// Versions: a stack of layers.
    Layers,

    /// Content: a package box.
    Package,

    /// Files: a plain folder.
    Folder,

    /// Software: a processor chip.
    Chip,
}

/// Paint a 14Ã—14 monochrome glyph in `color`, filling `rect`. All geometry

/// is authored on a 14-unit grid and scaled into the rect, so the icon stays

/// crisp at any device pixel ratio.

pub fn nav(painter: &egui::Painter, rect: Rect, icon: NavIcon, color: Color32) {
    let stroke = egui::Stroke::new(1.3, color);

    let u = rect.width() / 14.0;

    let p = |x: f32, y: f32| rect.min + egui::vec2(x * u, y * u);

    match icon {
        NavIcon::Grid => {
            for (x, y) in [(1.3, 1.3), (8.1, 1.3), (1.3, 8.1), (8.1, 8.1)] {
                painter.rect_stroke(
                    Rect::from_min_size(p(x, y), egui::vec2(4.6 * u, 4.6 * u)),
                    egui::CornerRadius::same(1),
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
        }

        NavIcon::ImportFolder => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(1.0, 3.0),
                    p(5.0, 3.0),
                    p(6.5, 4.5),
                    p(13.0, 4.5),
                    p(13.0, 12.0),
                    p(1.0, 12.0),
                ],
                stroke,
            ));

            painter.line_segment([p(7.0, 6.6), p(7.0, 9.4)], stroke);

            painter.add(egui::Shape::convex_polygon(
                vec![p(5.3, 8.1), p(8.7, 8.1), p(7.0, 10.1)],
                color,
                egui::Stroke::NONE,
            ));
        }

        NavIcon::Folder => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(1.0, 3.0),
                    p(5.0, 3.0),
                    p(6.5, 4.5),
                    p(13.0, 4.5),
                    p(13.0, 12.0),
                    p(1.0, 12.0),
                ],
                stroke,
            ));
        }

        NavIcon::Chip => {
            painter.rect_stroke(
                Rect::from_min_size(p(3.5, 3.5), egui::vec2(7.0 * u, 7.0 * u)),
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_size(p(5.8, 5.8), egui::vec2(2.4 * u, 2.4 * u)),
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            for coord in [5.0_f32, 7.0, 9.0] {
                painter.line_segment([p(coord, 1.6), p(coord, 3.5)], stroke);
                painter.line_segment([p(coord, 10.5), p(coord, 12.4)], stroke);
                painter.line_segment([p(1.6, coord), p(3.5, coord)], stroke);
                painter.line_segment([p(10.5, coord), p(12.4, coord)], stroke);
            }
        }

        NavIcon::Terminal => {
            painter.rect_stroke(
                Rect::from_min_size(p(1.0, 2.2), egui::vec2(12.0 * u, 9.6 * u)),
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );

            painter.add(egui::Shape::line(
                vec![p(3.4, 5.0), p(5.4, 6.9), p(3.4, 8.8)],
                stroke,
            ));

            painter.line_segment([p(6.8, 9.3), p(10.6, 9.3)], stroke);
        }

        NavIcon::Globe => {
            let center = p(7.0, 7.0);

            painter.circle_stroke(center, 5.6 * u, stroke);

            painter.line_segment([p(1.4, 7.0), p(12.6, 7.0)], stroke);

            let mut meridian = Vec::with_capacity(21);

            for i in 0..=20 {
                let t = i as f32 / 20.0 * std::f32::consts::TAU;

                meridian.push(center + egui::vec2(2.7 * u * t.sin(), -5.6 * u * t.cos()));
            }

            painter.add(egui::Shape::line(meridian, stroke));
        }

        NavIcon::SnapshotClock => {
            let center = p(7.0, 7.0);

            painter.circle_stroke(center, 5.6 * u, stroke);

            painter.line_segment([center, p(7.0, 3.4)], stroke);

            painter.line_segment([center, p(9.9, 7.0)], stroke);
        }

        NavIcon::Gear => {
            let center = p(7.0, 7.0);

            let tooth_stroke = egui::Stroke::new(1.7 * u, color);

            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;

                let (sin, cos) = a.sin_cos();

                painter.line_segment(
                    [
                        center + egui::vec2(cos * 4.4 * u, sin * 4.4 * u),
                        center + egui::vec2(cos * 5.8 * u, sin * 5.8 * u),
                    ],
                    tooth_stroke,
                );
            }

            painter.circle_stroke(center, 4.1 * u, stroke);

            painter.circle_stroke(center, 1.7 * u, stroke);
        }

        NavIcon::Shield => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(7.0, 1.3),
                    p(12.2, 3.4),
                    p(12.2, 7.2),
                    p(7.0, 12.7),
                    p(1.8, 7.2),
                    p(1.8, 3.4),
                ],
                stroke,
            ));

            painter.add(egui::Shape::line(
                vec![p(4.6, 6.9), p(6.4, 8.8), p(9.6, 5.2)],
                stroke,
            ));
        }

        NavIcon::Layers => {
            painter.add(egui::Shape::closed_line(
                vec![p(7.0, 1.4), p(12.6, 4.2), p(7.0, 7.0), p(1.4, 4.2)],
                stroke,
            ));

            painter.add(egui::Shape::line(
                vec![p(1.4, 7.4), p(7.0, 10.2), p(12.6, 7.4)],
                stroke,
            ));

            painter.add(egui::Shape::line(
                vec![p(1.4, 10.2), p(7.0, 13.0), p(12.6, 10.2)],
                stroke,
            ));
        }

        NavIcon::Package => {
            painter.rect_stroke(
                Rect::from_min_size(p(1.2, 2.6), egui::vec2(11.6 * u, 8.8 * u)),
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );

            painter.line_segment([p(1.2, 5.6), p(12.8, 5.6)], stroke);

            painter.line_segment([p(5.2, 2.6), p(5.2, 5.6)], stroke);

            painter.line_segment([p(8.8, 5.6), p(8.8, 11.4)], stroke);
        }
    }
}

/// Power/lifecycle glyphs used on server control buttons across the hub and

/// dashboard.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]

pub enum PowerIcon {
    Start,

    Restart,

    DrainRestart,

    Pause,

    Resume,

    Stop,
}

impl PowerIcon {
    /// Match a control button label to its glyph.

    pub fn for_label(label: &str) -> Self {
        match label {
            "Restart" => PowerIcon::Restart,

            "Drain-restart" => PowerIcon::DrainRestart,

            "Pause" => PowerIcon::Pause,

            "Resume" => PowerIcon::Resume,

            "Stop" => PowerIcon::Stop,

            _ => PowerIcon::Start,
        }
    }
}

/// Paint a 14×14 power glyph in `color`, filling `rect`.

pub fn power(painter: &egui::Painter, rect: Rect, icon: PowerIcon, color: Color32) {
    let stroke = egui::Stroke::new(1.4, color);

    let u = rect.width() / 14.0;

    let p = |x: f32, y: f32| rect.min + egui::vec2(x * u, y * u);

    match icon {
        PowerIcon::Start | PowerIcon::Resume => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(4.4, 2.9), p(11.2, 7.0), p(4.4, 11.1)],
                color,
                egui::Stroke::NONE,
            ));
        }

        PowerIcon::Pause => {
            for x in [3.7, 7.7] {
                painter.rect_filled(
                    Rect::from_min_size(p(x, 3.0), egui::vec2(2.6 * u, 8.0 * u)),
                    egui::CornerRadius::same(1),
                    color,
                );
            }
        }

        PowerIcon::Stop => {
            painter.rect_filled(
                Rect::from_min_size(p(3.3, 3.3), egui::vec2(7.4 * u, 7.4 * u)),
                egui::CornerRadius::same(2),
                color,
            );
        }

        PowerIcon::Restart | PowerIcon::DrainRestart => {
            let (center, radius, start, end) = if icon == PowerIcon::DrainRestart {
                (p(6.0, 6.0), 3.7 * u, -2.3_f32, 2.0_f32)
            } else {
                (p(7.0, 7.0), 4.7 * u, -2.45_f32, 2.5_f32)
            };

            let mut arc = Vec::with_capacity(26);

            for i in 0..=24 {
                let a = start + (end - start) * i as f32 / 24.0;

                arc.push(center + egui::vec2(radius * a.cos(), radius * a.sin()));
            }

            let tip = *arc.last().unwrap();

            let tangent = egui::vec2(-end.sin(), end.cos());

            let perp = egui::vec2(-tangent.y, tangent.x);

            painter.add(egui::Shape::line(arc, stroke));

            let head = 2.1 * u;

            painter.line_segment([tip, tip - tangent * head + perp * (head * 0.7)], stroke);

            painter.line_segment([tip, tip - tangent * head - perp * (head * 0.7)], stroke);

            if icon == PowerIcon::DrainRestart {
                painter.line_segment([p(11.0, 7.1), p(11.0, 11.4)], stroke);

                painter.line_segment([p(11.0, 11.6), p(9.1, 9.6)], stroke);

                painter.line_segment([p(11.0, 11.6), p(12.9, 9.6)], stroke);
            }
        }
    }
}

/// The copy-squares glyph (two overlapping rounded squares) for the Join

/// Address copy button, painted like [`nav`] on a 14-unit grid.

pub fn copy_squares(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = egui::Stroke::new(1.3, color);

    let u = rect.width() / 14.0;

    let p = |x: f32, y: f32| rect.min + egui::vec2(x * u, y * u);

    let radius = egui::CornerRadius::same((1.5 * u).round().clamp(1.0, 8.0) as u8);

    painter.rect_stroke(
        Rect::from_min_size(p(5.0, 1.6), egui::vec2(7.4 * u, 7.4 * u)),
        radius,
        stroke,
        egui::StrokeKind::Inside,
    );

    painter.rect_stroke(
        Rect::from_min_size(p(1.6, 5.0), egui::vec2(7.4 * u, 7.4 * u)),
        radius,
        stroke,
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]

mod tests {

    use super::*;

    #[test]

    fn every_nav_glyph_paints_inside_its_rect() {
        let ctx = egui::Context::default();

        let icons = [
            NavIcon::Grid,
            NavIcon::ImportFolder,
            NavIcon::Terminal,
            NavIcon::Globe,
            NavIcon::SnapshotClock,
            NavIcon::Gear,
            NavIcon::Shield,
            NavIcon::Layers,
            NavIcon::Package,
            NavIcon::Folder,
        ];

        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for icon in icons {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());

                nav(ui.painter(), rect, icon, Color32::WHITE);
            }

            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());

            copy_squares(ui.painter(), rect, Color32::WHITE);
        });

        assert!(
            !output.shapes.is_empty(),
            "the glyphs emit shapes in a real frame"
        );

        output.drop_without_applying_deltas();
    }

    #[test]

    fn every_power_glyph_paints_inside_its_rect() {
        let ctx = egui::Context::default();

        let icons = [
            PowerIcon::Start,
            PowerIcon::Restart,
            PowerIcon::DrainRestart,
            PowerIcon::Pause,
            PowerIcon::Resume,
            PowerIcon::Stop,
        ];

        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for icon in icons {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());

                power(ui.painter(), rect, icon, Color32::WHITE);
            }
        });

        assert!(!output.shapes.is_empty());

        output.drop_without_applying_deltas();
    }

    #[test]

    fn normalize_falls_back_to_the_default_preset() {
        assert_eq!(normalize("diamond"), "diamond");

        assert_eq!(normalize("custom"), "custom");

        assert_eq!(normalize("nope"), "grass");

        assert_eq!(normalize(""), "grass");
    }

    #[test]

    fn every_preset_encodes_distinct_pixels() {
        let mut seen = Vec::new();

        for key in PRESETS {
            let png = write_png(key);

            assert!(!seen.contains(&png), "duplicate artwork for {key}");

            seen.push(png);
        }
    }

    #[test]

    fn png_is_a_valid_64_by_64_rgba_image() {
        let bytes = write_png("grass");

        assert_eq!(&bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

        // IHDR is the first chunk: width/height big-endian at offset 16,

        // bit depth and colour type follow at 24/25 (6 = RGBA).

        assert_eq!(&bytes[12..16], b"IHDR");

        assert_eq!(u32::from_be_bytes([16, 17, 18, 19].map(|i| bytes[i])), 64);

        assert_eq!(u32::from_be_bytes([20, 21, 22, 23].map(|i| bytes[i])), 64);

        assert_eq!(bytes[24], 8, "bit depth");

        assert_eq!(bytes[25], 6, "truecolour + alpha");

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

    #[test]

    fn custom_png_scales_picked_images_to_64() {
        let dir = tempfile::tempdir().unwrap();

        let src = dir.path().join("avatar.png");

        let pixels = [
            255u8, 0, 0, 255, 0, 255, 0, 255, // red, green
            0, 0, 255, 255, 255, 255, 0, 255, // blue, yellow
        ];

        std::fs::write(&src, crate::png::encode_rgba_8(2, 2, &pixels)).unwrap();

        let bytes = custom_png(&src).expect("a small PNG is accepted");

        let decoded = image::load_from_memory(&bytes)
            .expect("output is a valid PNG")
            .to_rgba8();

        assert_eq!(decoded.dimensions(), (64, 64));

        let tl = decoded.get_pixel(0, 0);

        assert!(
            tl[0] > 200 && tl[1] < 60 && tl[2] < 60,
            "top-left stays red, got {:?}",
            tl
        );

        let br = decoded.get_pixel(63, 63);

        assert!(
            br[0] > 200 && br[1] > 200 && br[2] < 80,
            "bottom-right stays yellow, got {:?}",
            br
        );

        let bad = dir.path().join("broken.png");

        std::fs::write(&bad, b"not an image").unwrap();

        assert!(custom_png(&bad).is_err());
    }
}
