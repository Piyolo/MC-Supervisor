//! Visual design system: dark surface elevation, hairlines, monospace metrics.
//!
//! One place owns the palette, typography and widget rounding so every screen
//! reads as the same product. Web design rules (elevation, hairlines, generous
//! padding, no pure-black-on-pure-white) are adapted to egui frames.

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, TextStyle};

// -- Palette: dark-mode surface elevation -----------------------------------
pub const BG: Color32 = Color32::from_rgb(15, 17, 21);
pub const NAV: Color32 = Color32::from_rgb(18, 21, 27);
pub const CARD: Color32 = Color32::from_rgb(25, 29, 36);
pub const SURFACE: Color32 = Color32::from_rgb(31, 36, 45);
pub const INPUT: Color32 = Color32::from_rgb(12, 14, 18);
pub const BORDER: Color32 = Color32::from_rgb(42, 48, 59);
pub const TEXT: Color32 = Color32::from_rgb(230, 233, 239);
pub const MUTED: Color32 = Color32::from_rgb(138, 147, 163);

// -- Accents ----------------------------------------------------------------
pub const ACCENT: Color32 = Color32::from_rgb(34, 211, 238);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(125, 224, 240);
pub const GREEN: Color32 = Color32::from_rgb(52, 211, 153);
pub const RED: Color32 = Color32::from_rgb(248, 113, 113);
pub const AMBER: Color32 = Color32::from_rgb(251, 191, 36);
pub const PURPLE: Color32 = Color32::from_rgb(167, 139, 250);

/// Apply the palette, typography and widget style to a context. Called once
/// when the window is created (and cheap enough to be idempotent).
pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);

    let mut v = egui::Visuals::dark();

    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = INPUT;
    v.faint_bg_color = SURFACE;
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.30);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);

    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.corner_radius = CornerRadius::same(7);

    v.widgets.hovered.bg_fill = SURFACE.gamma_multiply(1.15);
    v.widgets.hovered.weak_bg_fill = SURFACE.gamma_multiply(1.15);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.65));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.hovered.corner_radius = CornerRadius::same(7);

    v.widgets.active.bg_fill = ACCENT.gamma_multiply(0.28);
    v.widgets.active.weak_bg_fill = ACCENT.gamma_multiply(0.28);
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.active.corner_radius = CornerRadius::same(7);

    v.widgets.open.bg_fill = SURFACE;
    v.widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.open.corner_radius = CornerRadius::same(7);

    ctx.all_styles_mut(|style| {
        style.visuals = v.clone();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = 27.0;
        style.spacing.menu_margin = Margin::same(8);
        // Solid scroll bars reserve their own gutter instead of floating
        // over the pane contents — nothing hides under a scroll bar.
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.text_styles = [
            (
                TextStyle::Heading,
                egui::FontId::new(20.0, egui::FontFamily::Proportional),
            ),
            (
                TextStyle::Body,
                egui::FontId::new(14.0, egui::FontFamily::Proportional),
            ),
            (
                TextStyle::Button,
                egui::FontId::new(14.0, egui::FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                egui::FontId::new(11.5, egui::FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                egui::FontId::new(12.5, egui::FontFamily::Monospace),
            ),
        ]
        .into();
    });
}

/// Prefer a crisp programming font for logs and metrics; fall back to the
/// bundled monospace when none of the known Windows fonts are installed.
fn install_fonts(ctx: &egui::Context) {
    let candidates = [
        "C:/Windows/Fonts/CascadiaMono.ttf",
        "C:/Windows/Fonts/CascadiaCode.ttf",
        "C:/Windows/Fonts/consola.ttf",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    let name = "console-mono".to_string();
    fonts.font_data.insert(
        name.clone(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, name);
    ctx.set_fonts(fonts);
}

/// Inline loading feedback shown beside a Refresh/Reload button while its
/// worker round-trip is in flight: animated spinner + a short status label.
pub fn refresh_indicator(ui: &mut egui::Ui, loading: bool, label: &str) {
    if loading {
        ui.spinner();
        ui.label(RichText::new(label).size(11.5).color(MUTED));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// Elevated card: distinct surface, hairline border, soft corners.
pub fn card() -> Frame {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

/// Full-width card: [`card`] pinned to the pane width. egui frames
/// shrink-wrap their content by default, which leaves cards stopping
/// midway across a wide window — the product rule is that every card
/// spans its pane and the cards read as one uniform stack.
pub fn card_full<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        add_contents(ui)
    })
}

/// The console well: darkest surface so monospace text reads like a terminal.
pub fn console_frame() -> Frame {
    Frame::new()
        .fill(INPUT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
}

/// Command-bar shell.
pub fn input_frame() -> Frame {
    Frame::new()
        .fill(INPUT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
}

/// Small metric chip: label + tabular monospace value.
pub fn chip(ui: &mut egui::Ui, label: &str, value: impl Into<String>) {
    Frame::new()
        .fill(SURFACE.gamma_multiply(0.55))
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).size(9.5).strong().color(MUTED));
                ui.label(
                    RichText::new(value.into())
                        .monospace()
                        .size(12.0)
                        .color(TEXT),
                );
            });
        });
}

/// Tiny coloured tag, e.g. the PLAYIT badge in the console.
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(9.5).strong().color(color));
        });
}

/// Muted section caption used inside cards.
pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(10.5).strong().color(MUTED));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scroll bars must reserve their own gutter so they never cover pane
    /// contents (item 1: "put this scroll bar outside where it doesn't hide
    /// something under"). This has to hold under the themed styles the app
    /// actually runs with — egui's default is a floating overlay bar.
    #[test]
    fn scroll_bars_allocate_a_gutter_instead_of_overlaying_content() {
        let ctx = egui::Context::default();
        apply(&ctx);
        assert!(
            !ctx.style_of(ctx.theme()).spacing.scroll.floating,
            "themed scroll bars must not float over content"
        );

        // Geometry check: with tall content the scroll area shrinks the
        // child's available width by the reserved bar gutter.
        let mut inner_widths = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 300.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("theme-gutter-test")
                        .show(ui, |ui| {
                            for i in 0..200 {
                                ui.label(format!("row {i}"));
                            }
                            inner_widths.push(ui.available_width());
                        });
                });
            },
        );
        output.drop_without_applying_deltas();
        let gutter = 600.0 - inner_widths[0];
        assert!(
            gutter >= 4.0,
            "the scroll bar reserves a gutter instead of overlaying content (gutter {gutter}px)"
        );
    }

    /// The full-width card rule: even trivial content must not leave a card
    /// stopping midway across the window. [`card_full`] pins the frame to
    /// the pane; a bare [`card`] is the shrink-wrap control.
    #[test]
    fn full_width_cards_span_the_pane() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut widths = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 300.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let full = card_full(ui, |ui| {
                        ui.label("tiny content");
                    });
                    ui.add_space(8.0);
                    let wrapped = card().show(ui, |ui| {
                        ui.label("tiny content");
                    });
                    widths.push(full.response.rect.width());
                    widths.push(wrapped.response.rect.width());
                });
            },
        );
        output.drop_without_applying_deltas();
        assert!(
            widths[0] >= 580.0,
            "the full-width card spans the pane (got {:.0}px)",
            widths[0]
        );
        assert!(
            widths[1] < 300.0,
            "the bare card is the shrink-wrap control (got {:.0}px)",
            widths[1]
        );
    }
}
