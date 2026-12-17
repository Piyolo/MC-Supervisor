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

/// Standard page-level Refresh button: one style (surface fill, hairline
/// border, radius 8, refresh glyph) with pointer cursor and hover polish.
pub fn refresh_button(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(format!("⟳ {label}")).size(12.0).color(TEXT))
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(8)),
    );
    let response = if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    hover_polish(ui, id, &response, 8);
    response
}

/// Standard secondary action button: shared fill/stroke/radius plus pointer
/// cursor and hover polish, used for toolbars and list-row actions.
pub fn action_button(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(12.0).color(TEXT))
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(8)),
    );
    let response = if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    hover_polish(ui, id, &response, 8);
    response
}

/// Consistent empty-state card: accent glyph, strong title, muted subtitle,
/// centered inside the shared rounded/padded container. Used by every list
/// tab (Backups, Worlds, Content, Players) so empty panes read alike.
pub fn empty_state(
    ui: &mut egui::Ui,
    icon: super::icons::NavIcon,
    title: &str,
    subtitle: &str,
    min_height: f32,
) {
    let width = ui.available_width();
    Frame::new()
        .fill(SURFACE.gamma_multiply(0.45))
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width((width - 38.0).max(120.0));
            ui.set_min_height(min_height);
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                super::icons::nav(ui.painter(), rect, icon, ACCENT);
                ui.add_space(10.0);
                ui.label(RichText::new(title).size(14.0).strong().color(TEXT));
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(RichText::new(subtitle).size(12.0).color(MUTED)).wrap(),
                );
            });
        });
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

// -- Micro-animation layer ---------------------------------------------------
/// Hover transitions (cards, buttons): 120 ms.
pub const ANIM_HOVER: f32 = 0.12;
/// Toggle knob and pill state slides: 150 ms.
pub const ANIM_SLIDE: f32 = 0.15;
/// Collapsible row reveals: 180 ms.
pub const ANIM_REVEAL: f32 = 0.18;

/// 0→1 ramp for `on`, eased out over `secs`. egui requests repaints only
/// while the ramp moves, so a settled value costs nothing at idle.
pub fn anim_bool(ui: &egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, on: bool, secs: f32) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::NULL.with(id),
        on,
        secs,
        egui::emath::easing::cubic_out,
    )
}

/// Smoothed `f32` gliding towards `target` over `secs`; the first call for
/// an id snaps straight to it. Like [`anim_bool`], it repaints only mid-flight.
pub fn anim_f32(ui: &egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, target: f32, secs: f32) -> f32 {
    ui.ctx()
        .animate_value_with_time(egui::Id::NULL.with(id), target, secs)
}

/// Breathing halo around an already-painted status dot (a `●` label). Only
/// an *active* dot animates — and only then schedules its own 250 ms
/// repaints, so idle dots paint once and cost nothing.
pub fn pulse_halo(ui: &egui::Ui, dot: &egui::Response, color: Color32, active: bool) {
    if !active {
        return;
    }
    let phase = ui.input(|i| i.time) * std::f64::consts::TAU / 2.2;
    let breath = (0.5 + 0.5 * phase.sin()) as f32;
    ui.painter().circle_stroke(
        dot.rect.center(),
        4.6 + breath * 2.4,
        Stroke::new(1.1, color.gamma_multiply(0.34 - breath * 0.22)),
    );
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));
}

/// Interactive pill toggle: sliding knob and an `Enabled`/`Disabled` caption
/// that interpolate over [`ANIM_SLIDE`]. Clicking flips the state at the
/// call site (the pill owns no state of its own).
pub fn toggle_switch(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    on: bool,
) -> egui::Response {
    toggle_painter(ui, id_salt, on, true)
}

/// Display-only toggle pill for a setting the app always honours: same look
/// as [`toggle_switch`], but hover-sense only, so it can never click.
pub fn toggle_status(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    on: bool,
) -> egui::Response {
    toggle_painter(ui, id_salt, on, false)
}

/// Shared painter behind both toggles.
fn toggle_painter(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    on: bool,
    clickable: bool,
) -> egui::Response {
    let id = egui::Id::NULL.with(id_salt);
    let t = anim_bool(ui, ("toggle-color", id), on, ANIM_SLIDE);

    let label = if on { "Enabled" } else { "Disabled" };
    let font = egui::FontId::proportional(10.5);
    let label_w = ui.ctx().fonts_mut(|f| {
        f.layout_no_wrap(label.to_string(), font.clone(), TEXT)
            .size()
            .x
    });
    let track = egui::vec2(36.0, 18.0);
    let gap = 7.0;
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(track.x + gap + label_w, 20.0),
        sense,
    );
    if clickable && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let painter = ui.painter_at(rect);
    let track_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - track.y / 2.0),
        track,
    );
    painter.rect_filled(
        track_rect,
        CornerRadius::same(9),
        SURFACE.lerp_to_gamma(GREEN.gamma_multiply(0.32), t),
    );
    painter.rect_stroke(
        track_rect,
        CornerRadius::same(9),
        Stroke::new(1.0, BORDER.lerp_to_gamma(GREEN, t)),
        egui::StrokeKind::Inside,
    );
    let knob_x = anim_f32(
        ui,
        ("toggle-knob", id),
        if on {
            track_rect.right() - 9.0
        } else {
            track_rect.left() + 9.0
        },
        ANIM_SLIDE,
    );
    painter.circle_filled(
        egui::pos2(knob_x, track_rect.center().y),
        7.0,
        MUTED.lerp_to_gamma(TEXT, t),
    );
    painter.text(
        egui::pos2(track_rect.right() + gap, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        MUTED.lerp_to_gamma(GREEN, t),
    );
    response
}

/// Paint-only hover gloss for flat buttons and cards: a faint white lift
/// and an accent hairline fading in over [`ANIM_HOVER`]. Paints on top of
/// an existing response and never intercepts input.
pub fn hover_polish(
    ui: &egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    response: &egui::Response,
    radius: u8,
) {
    if response.hovered() && response.enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let t = anim_bool(
        ui,
        ("polish", id),
        response.hovered() && response.enabled(),
        ANIM_HOVER,
    );
    if t <= 0.0 {
        return;
    }
    let painter = ui.painter_at(response.rect);
    painter.rect_filled(
        response.rect,
        CornerRadius::same(radius),
        Color32::WHITE.gamma_multiply(0.035 * t),
    );
    painter.rect_stroke(
        response.rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, ACCENT.gamma_multiply(0.40 * t)),
        egui::StrokeKind::Inside,
    );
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

    fn painted_texts(output: &egui::FullOutput) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// One render pass of a pill toggle; `click` presses on one frame and
    /// releases on the next so `clicked()` completes (egui 0.38 hit-testing).
    fn toggle_frame(
        ctx: &egui::Context,
        id: &str,
        on: &mut bool,
        clickable: bool,
        click: Option<egui::Pos2>,
    ) -> Vec<String> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0));
        let mut texts = Vec::new();
        for events in match click {
            None => vec![Vec::new()],
            Some(pos) => vec![
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ],
        } {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let response = if clickable {
                            toggle_switch(ui, id, *on)
                        } else {
                            toggle_status(ui, id, *on)
                        };
                        if response.clicked() {
                            *on = !*on;
                        }
                    });
                },
            );
            texts = painted_texts(&output);
            output.drop_without_applying_deltas();
        }
        texts
    }

    #[test]
    fn toggle_switch_flips_on_click() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let id = "theme-toggle-flip";
        let mut on = true;

        // Frame 1 (no click) also records where the pill landed.
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0));
        let mut center = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let response = toggle_switch(ui, id, on);
                    center = Some(response.rect.center());
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        assert!(texts.iter().any(|t| t == "Enabled"), "got {texts:?}");

        toggle_frame(&ctx, id, &mut on, true, Some(center.unwrap()));
        assert!(!on, "clicking the pill flips the state");
        // The caption repaints from the flipped state on the next frame.
        let texts = toggle_frame(&ctx, id, &mut on, true, None);
        assert!(texts.iter().any(|t| t == "Disabled"), "got {texts:?}");
    }

    #[test]
    fn toggle_status_is_display_only() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let id = "theme-toggle-status";
        let mut on = true;

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0));
        let mut center = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let response = toggle_status(ui, id, on);
                    center = Some(response.rect.center());
                });
            },
        );
        output.drop_without_applying_deltas();

        toggle_frame(&ctx, id, &mut on, false, Some(center.unwrap()));
        assert!(on, "the display-only pill never flips on click");
    }
}
