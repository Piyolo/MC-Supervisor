//! Reusable skeleton loading placeholders: rounded, theme-matched shimmer
//! blocks sized to the real content so lists do not jump when data lands.

use super::theme;
use egui::{Color32, CornerRadius, RichText, Ui};

/// Shared pulse: 0..=1 sine over ~1.4 s. Requests a repaint while visible.
fn pulse(ui: &Ui) -> f32 {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    let t = ui.ctx().input(|i| i.time);
    (0.5 + 0.5 * (t as f32 * std::f32::consts::TAU / 1.4).sin()).clamp(0.0, 1.0)
}

fn base_color(ui: &Ui) -> Color32 {
    theme::SURFACE.lerp_to_gamma(theme::BORDER, 0.15 + 0.55 * pulse(ui))
}

/// One rounded placeholder block of an exact size.
pub fn block(ui: &mut Ui, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width.max(4.0), height.max(4.0)), egui::Sense::hover());
    let cr = (height * 0.28).clamp(3.0, 10.0);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(cr.round() as u8), base_color(ui));
}

/// A row of `n` placeholder lines; the last one is shorter.
pub fn lines(ui: &mut Ui, n: usize, full_width: f32, line_h: f32) {
    for i in 0..n {
        let w = if i + 1 == n {
            full_width * 0.62
        } else {
            full_width
        };
        block(ui, w, line_h);
        if i + 1 < n {
            ui.add_space(6.0);
        }
    }
}

/// A placeholder card matching a rounded content card: title line, two
/// subtitle lines, and a footer row.
pub fn card(ui: &mut Ui, width: f32) {
    ui.vertical(|ui| {
        ui.set_width(width);
        block(ui, width * 0.45, 14.0);
        ui.add_space(8.0);
        block(ui, width * 0.9, 10.0);
        ui.add_space(6.0);
        block(ui, width * 0.7, 10.0);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            block(ui, 74.0, 22.0);
            block(ui, 54.0, 22.0);
        });
    });
}

/// `n` placeholder content rows sized like real file rows.
pub fn rows(ui: &mut Ui, n: usize, row_h: f32) {
    let width = ui.available_width();
    for _ in 0..n {
        ui.horizontal(|ui| {
            block(ui, 18.0, 18.0);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                block(ui, (width * 0.32).clamp(90.0, 220.0), 12.0);
                ui.add_space(4.0);
                block(ui, (width * 0.18).clamp(60.0, 140.0), 9.0);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                block(ui, 52.0, 22.0);
                ui.add_space(6.0);
                block(ui, 66.0, 22.0);
            });
        });
        if row_h > 0.0 {
            ui.add_space((row_h - 28.0).max(4.0));
        }
    }
}

/// A small "Loading…" caption with the same pulse, for framing skeletons.
pub fn caption(ui: &mut Ui, text: &str) {
    let alpha = 0.45 + 0.4 * pulse(ui);
    ui.label(
        RichText::new(text)
            .size(11.0)
            .color(theme::MUTED.gamma_multiply(alpha)),
    );
}

/// A grid of placeholder engine cards (2 columns), sized like the Software
/// catalog cards so switching engines does not shift the layout.
pub fn card_grid(ui: &mut Ui, count: usize, columns: usize, card_h: f32) {
    let spacing = 10.0;
    let width = ui.available_width();
    let cols = columns.max(1);
    let card_w = ((width - spacing * (cols as f32 - 1.0)) / cols as f32).max(120.0);
    for row in 0..count.div_ceil(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            for col in 0..cols {
                if row * cols + col >= count {
                    break;
                }
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(card_w, card_h),
                    egui::Sense::hover(),
                );
                let color = base_color(ui);
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(10), color);
                // Inner title/subtitle bars keep the shimmer readable.
                let pad = 12.0;
                let title = egui::Rect::from_min_size(
                    rect.min + egui::vec2(pad, pad),
                    egui::vec2(card_w * 0.48, 12.0),
                );
                ui.painter()
                    .rect_filled(title, CornerRadius::same(4), color.gamma_multiply(1.25));
                let sub = egui::Rect::from_min_size(
                    rect.min + egui::vec2(pad, pad + 20.0),
                    egui::vec2(card_w * 0.78, 9.0),
                );
                ui.painter()
                    .rect_filled(sub, CornerRadius::same(4), color.gamma_multiply(1.15));
            }
        });
        if (row + 1) * cols < count {
            ui.add_space(spacing);
        }
    }
}
