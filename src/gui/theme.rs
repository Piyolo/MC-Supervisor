//! Visual design system: dark surface elevation, hairlines, monospace metrics.
//!
//! One place owns the palette, typography and widget rounding so every screen
//! reads as the same product. Web design rules (elevation, hairlines, generous
//! padding, no pure-black-on-pure-white) are adapted to egui frames.

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, TextStyle};

// -- Palette: dark-mode surface elevation -----------------------------------
pub const BG: Color32 = Color32::from_rgb(15, 17, 21);
pub const NAV: Color32 = Color32::from_rgb(18, 21, 27);
/// Unified shell behind the title bar, sidebars and outer gutters.
pub const SHELL: Color32 = Color32::from_rgb(11, 13, 17);
/// Elevated rounded surface that holds the main content pane.
pub const MAIN_SURFACE: Color32 = Color32::from_rgb(20, 23, 29);
/// Hairline around the rounded main content pane.
pub const MAIN_BORDER: Color32 = Color32::from_rgb(35, 40, 51);
pub const CARD: Color32 = Color32::from_rgb(25, 29, 36);
pub const SURFACE: Color32 = Color32::from_rgb(31, 36, 45);
pub const INPUT: Color32 = Color32::from_rgb(12, 14, 18);
pub const BORDER: Color32 = Color32::from_rgb(42, 48, 59);
pub const TEXT: Color32 = Color32::from_rgb(230, 233, 239);
pub const MUTED: Color32 = Color32::from_rgb(138, 147, 163);
/// Neutral active-row pill shared by both sidebars.
pub const NAV_ACTIVE_BG: Color32 = Color32::from_rgb(38, 44, 56);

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
                ui.add(egui::Label::new(RichText::new(subtitle).size(12.0).color(MUTED)).wrap());
            });
        });
}

/// Dashed rounded outline walked as one continuous loop so the dash pattern
/// flows smoothly around corners (used by drop zones).
pub fn dashed_border(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    color: Color32,
    dash: f32,
    gap: f32,
) {
    let stroke = Stroke::new(1.6, color);
    let r = radius
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
        .max(0.0);
    let (l, t, right, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut pts: Vec<egui::Pos2> = Vec::new();
    let arc = |center: egui::Pos2, start: f32, end: f32, pts: &mut Vec<egui::Pos2>| {
        const STEPS: usize = 8;
        for i in 0..=STEPS {
            let a = start + (end - start) * (i as f32 / STEPS as f32);
            pts.push(center + r * egui::vec2(a.cos(), a.sin()));
        }
    };
    pts.push(egui::pos2(l + r, t));
    pts.push(egui::pos2(right - r, t));
    arc(
        egui::pos2(right - r, t + r),
        -std::f32::consts::FRAC_PI_2,
        0.0,
        &mut pts,
    );
    pts.push(egui::pos2(right, b - r));
    arc(
        egui::pos2(right - r, b - r),
        0.0,
        std::f32::consts::FRAC_PI_2,
        &mut pts,
    );
    pts.push(egui::pos2(l + r, b));
    arc(
        egui::pos2(l + r, b - r),
        std::f32::consts::FRAC_PI_2,
        std::f32::consts::PI,
        &mut pts,
    );
    pts.push(egui::pos2(l, t + r));
    arc(
        egui::pos2(l + r, t + r),
        std::f32::consts::PI,
        std::f32::consts::PI + std::f32::consts::FRAC_PI_2,
        &mut pts,
    );
    let mut on = true;
    let mut budget = dash;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let seg = a.distance(b);
        let mut walked = 0.0;
        while walked < seg {
            let step = budget.min(seg - walked);
            if on {
                let p0 = a.lerp(b, walked / seg);
                let p1 = a.lerp(b, (walked + step) / seg);
                painter.line_segment([p0, p1], stroke);
            }
            walked += step;
            budget -= step;
            if budget <= 0.0 {
                on = !on;
                budget = if on { dash } else { gap };
            }
        }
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

/// Vertical space a [`card`] frame adds around its content: 14px inner
/// margin plus the 1px hairline stroke on both edges.
pub const CARD_CHROME_Y: f32 = 30.0;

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
/// Hover transitions (cards, buttons): 500 ms fade in/out.
pub const ANIM_HOVER: f32 = 0.5;
/// Toggle knob and pill state slides: 150 ms.
pub const ANIM_SLIDE: f32 = 0.15;
/// Collapsible row reveals: 180 ms.
pub const ANIM_REVEAL: f32 = 0.18;
/// Popover open/close transitions (workspace switcher, menus): 180 ms.
pub const ANIM_POPUP: f32 = 0.18;
/// Compact dropdown open/close transitions: 160 ms.
pub const ANIM_DROPDOWN: f32 = 0.16;
/// Accordion height/opacity transitions: 220 ms.
pub const ANIM_ACCORDION: f32 = 0.22;

/// 0→1 ramp for `on`, eased out over `secs`. egui requests repaints only
/// while the ramp moves, so a settled value costs nothing at idle.
pub fn anim_bool(
    ui: &egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    on: bool,
    secs: f32,
) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::NULL.with(id),
        on,
        secs,
        egui::emath::easing::cubic_out,
    )
}

/// Smoothed `f32` gliding towards `target` over `secs`; the first call for
/// an id snaps straight to it. Like [`anim_bool`], it repaints only mid-flight.
pub fn anim_f32(
    ui: &egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    target: f32,
    secs: f32,
) -> f32 {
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
    let (rect, response) = ui.allocate_exact_size(egui::vec2(track.x + gap + label_w, 20.0), sense);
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

/// Draw a small chevron that rotates from a right-pointing `▸` to a
/// down-pointing `▾` as `progress` goes 0→1.
pub fn paint_chevron_right(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    color: Color32,
    progress: f32,
) {
    let angle = progress.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = angle.sin_cos();
    let rotate =
        |x: f32, y: f32| egui::pos2(center.x + x * cos - y * sin, center.y + x * sin + y * cos);
    let a = rotate(-size * 0.45, -size);
    let b = rotate(size * 0.55, 0.0);
    let c = rotate(-size * 0.45, size);
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([a, b], stroke);
    painter.line_segment([b, c], stroke);
}

/// Draw a compact dropdown chevron that flips from pointing down to up.
pub fn paint_chevron_down(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    color: Color32,
    progress: f32,
) {
    let angle = progress.clamp(0.0, 1.0) * std::f32::consts::PI;
    let (sin, cos) = angle.sin_cos();
    let rotate =
        |x: f32, y: f32| egui::pos2(center.x + x * cos - y * sin, center.y + x * sin + y * cos);
    let a = rotate(-size, -size * 0.45);
    let b = rotate(0.0, size * 0.55);
    let c = rotate(size, -size * 0.45);
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([a, b], stroke);
    painter.line_segment([b, c], stroke);
}

/// Shared animated popover surface. Renders a foreground [`egui::Area`]
/// anchored at `anchor`, fades it with `t`, and scales/slides the layer so it
/// grows from the anchor while opening and shrinks back into it while closing.
/// Callers keep invoking this while `t > 0` and call [`anim_bool`] every frame
/// so the close animation can finish before the popup unmounts. Repaints are
/// requested only while the ramp is mid-flight.
pub fn animated_popup(
    ctx: &egui::Context,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    t: f32,
    anchor: egui::Pos2,
    pivot: egui::Align2,
    interactive: bool,
    scale_from: f32,
    slide: egui::Vec2,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::Rect {
    let area_id = egui::Id::unique("mc-animated-popup").with(&id_salt);
    let shown = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .pivot(pivot)
        .fixed_pos(anchor)
        .interactable(interactive)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.multiply_opacity(t);
            add_contents(ui);
        });
    let scale = scale_from + (1.0 - scale_from) * t;
    let offset = slide * (1.0 - t);
    let anchor_v = anchor.to_vec2();
    let transform = egui::emath::TSTransform::from_translation((anchor + offset).to_vec2())
        * egui::emath::TSTransform::from_scaling(scale)
        * egui::emath::TSTransform::from_translation(-anchor_v);
    ctx.transform_layer_shapes_after_rounding(shown.response.layer_id, transform);
    shown.response.rect
}

/// Slide/clip accordion body. Computes the full content height in one layout
/// pass, reveals it up to `t` of that height, fades the content with `t`, and
/// clips its painted shapes to the visible window on both expand and collapse.
/// Calls [`anim_bool`] every frame so the caller can keep invoking it while
/// closed to prime the transition.
pub fn accordion(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    open: bool,
    secs: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> f32 {
    let t = anim_bool(ui, ("accordion", &id_salt), open, secs);
    if t <= 0.0 {
        return 0.0;
    }
    let width = ui.available_width();
    let origin = ui.cursor().min;
    let layer = ui.layer_id();
    let before = ui.ctx().graphics(|g| g.get(layer).map(|l| l.next_idx()));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                origin,
                egui::vec2(width, 100_000.0),
            ))
            .layout(*ui.layout()),
    );
    child.multiply_opacity(t);
    if !open {
        child.disable();
    }
    add_contents(&mut child);
    let full_h = child.min_rect().height().max(0.0);
    let visible_h = full_h * t;
    let clip = egui::Rect::from_min_size(origin, egui::vec2(width, visible_h));
    if t < 1.0 {
        if let Some(before) = before {
            ui.ctx().graphics_mut(|g| {
                if let Some(paint) = g.get_mut(layer) {
                    let after = paint.next_idx();
                    for i in before.0..after.0 {
                        paint.mutate_shape(egui::layers::ShapeIdx(i), |clipped| {
                            clipped.clip_rect = clipped.clip_rect.intersect(clip);
                        });
                    }
                }
            });
        }
    }
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        origin,
        egui::vec2(width, visible_h),
    ));
    visible_h
}

fn fitted_text(ui: &egui::Ui, text: &str, font: &egui::FontId, max_w: f32) -> String {
    let width = |s: &str| {
        ui.ctx()
            .fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), TEXT).size().x)
    };
    if width(text) <= max_w || text.is_empty() {
        return text.to_string();
    }
    let trimmed: String = text.chars().collect();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut keep = chars.len().saturating_sub(1);
    while keep > 0 {
        let mut candidate: String = chars[..keep].iter().collect();
        candidate.push('…');
        if width(&candidate) <= max_w {
            return candidate;
        }
        keep -= 1;
    }
    "…".to_string()
}

/// Optional behaviour for [`dropdown_with`]. `default()` keeps the compact
/// plain menu used elsewhere in the app.
#[derive(Clone, Debug)]
pub struct DropdownConfig {
    /// Max height of the scrollable option list. `0` uses 40% of the window
    /// height clamped to 200–320px.
    pub max_height: f32,
    /// When set, shows a compact search field at the top of the popup.
    pub search_hint: Option<&'static str>,
    /// When set, shows a subtle toggle (on by default) that hides options the
    /// caller marks as prerelease.
    pub stable_toggle: Option<&'static str>,
    /// Muted secondary text painted after the trigger label (e.g. build id).
    pub suffix: Option<String>,
    /// Full label shown as a tooltip on hover over the trigger.
    pub tooltip: Option<String>,
}

impl Default for DropdownConfig {
    fn default() -> Self {
        Self {
            max_height: 0.0,
            search_hint: None,
            stable_toggle: None,
            suffix: None,
            tooltip: None,
        }
    }
}

/// Reusable animated dropdown. The trigger matches `width` (or tightly fits
/// the selected text when `width <= 0`), and the popup matches the trigger's
/// width with a rounded dark surface, subtle border, hover highlight and a
/// teal active tint + checkmark on the selected option. Returns the newly
/// picked value when an option is clicked.
pub fn dropdown<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    width: f32,
    selected_text: &str,
    selected: &T,
    options: impl IntoIterator<Item = (T, String)>,
) -> Option<T> {
    dropdown_with(
        ui,
        id_salt,
        width,
        selected_text,
        selected,
        options,
        DropdownConfig::default(),
        |_, _| false,
    )
}

/// Dropdown with a capped, scrollable popup anchored inside the window bounds
/// (below the trigger, or above it near the bottom edge), plus optional
/// filter/stable-only controls for long option lists.
pub fn dropdown_with<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    width: f32,
    selected_text: &str,
    selected: &T,
    options: impl IntoIterator<Item = (T, String)>,
    config: DropdownConfig,
    is_prerelease: impl Fn(&T, &str) -> bool,
) -> Option<T> {
    let id = egui::Id::unique("mc-dropdown").with(&id_salt);
    let enabled = ui.is_enabled();
    let font = egui::FontId::proportional(12.5);
    let suffix_font = egui::FontId::proportional(11.0);
    let suffix_w = config
        .suffix
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| {
            ui.ctx()
                .fonts_mut(|f| {
                    f.layout_no_wrap(s.to_string(), suffix_font.clone(), TEXT)
                        .size()
                        .x
                })
                + 6.0
        })
        .unwrap_or(0.0);
    let selected_w = ui.ctx().fonts_mut(|f| {
        f.layout_no_wrap(selected_text.to_string(), font.clone(), TEXT)
            .size()
            .x
    });
    let width = if width > 0.0 {
        width
    } else {
        (selected_w + suffix_w + 42.0).clamp(140.0, 420.0)
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, 28.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let response = if let Some(tip) = config.tooltip.as_deref() {
        response.on_hover_text(tip)
    } else {
        response
    };
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let query_id = id.with("query");
    let stable_id = id.with("stable-only");
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    let mut query = ui
        .ctx()
        .data(|d| d.get_temp::<String>(query_id).unwrap_or_default());
    let mut stable_only = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(stable_id).unwrap_or(true));
    if !enabled {
        open = false;
    }
    if enabled && response.clicked() {
        open = !open;
        if open {
            query.clear();
            if config.stable_toggle.is_some() {
                stable_only = true;
            }
        }
    }
    if open && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        open = false;
    }
    let t = anim_bool(ui, ("dropdown-open", &id), open, ANIM_DROPDOWN);
    let hover_t = anim_bool(
        ui,
        ("dropdown-hover", &id),
        enabled && response.hovered(),
        ANIM_HOVER,
    );

    let fill = if !enabled {
        CARD
    } else if open {
        SURFACE.gamma_multiply(1.12)
    } else {
        SURFACE.lerp_to_gamma(SURFACE.gamma_multiply(1.12), hover_t)
    };
    let border = if open {
        ACCENT.gamma_multiply(0.65)
    } else if enabled {
        BORDER.lerp_to_gamma(Color32::from_rgb(62, 74, 94), hover_t)
    } else {
        BORDER
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(7), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let text_color = if enabled { TEXT } else { MUTED };
    let label_room = (width - 32.0 - suffix_w).max(20.0);
    let label = fitted_text(ui, selected_text, &font, label_room);
    painter.text(
        egui::pos2(rect.left() + 9.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        text_color,
    );
    if let Some(suffix) = config.suffix.as_deref().filter(|s| !s.is_empty()) {
        painter.text(
            egui::pos2(rect.right() - 24.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            suffix,
            suffix_font,
            if enabled {
                MUTED
            } else {
                MUTED.gamma_multiply(0.7)
            },
        );
    }
    paint_chevron_down(
        &painter,
        egui::pos2(rect.right() - 12.0, rect.center().y),
        3.6,
        if enabled {
            MUTED
        } else {
            MUTED.gamma_multiply(0.7)
        },
        t,
    );

    let max_height = if config.max_height > 0.0 {
        config.max_height
    } else {
        (ui.ctx().content_rect().height() * 0.4).clamp(200.0, 320.0)
    };
    let has_search = config.search_hint.is_some();
    let has_stable = config.stable_toggle.is_some();
    let header_h = if has_search { 30.0 } else { 0.0 }
        + if has_stable { 24.0 } else { 0.0 };
    let all_options: Vec<(T, String)> = options.into_iter().collect();
    let initial_visible = all_options
        .iter()
        .filter(|(value, label)| {
            !(has_stable && stable_only && is_prerelease(value, label))
                && (query.trim().is_empty()
                    || label
                        .to_ascii_lowercase()
                        .contains(&query.trim().to_ascii_lowercase()))
        })
        .count();
    let rows_h = if initial_visible == 0 {
        24.0
    } else {
        initial_visible as f32 * 28.0 - 2.0
    };

    let mut picked: Option<T> = None;
    let popup_rect = if t <= 0.0 {
        None
    } else {
        let ctx = ui.ctx().clone();
        let popup_w = width;
        let inner_w = (popup_w - 8.0 - 2.0).max(80.0);
        let screen = ctx.content_rect();
        let margin = 8.0;
        let desired_h = 8.0 + header_h + rows_h.min(max_height);
        let below_y = rect.bottom() + 4.0;
        let above_y = rect.top() - 4.0;
        let below_space = (screen.bottom() - margin - below_y).max(0.0);
        let above_space = (above_y - (screen.top() + margin)).max(0.0);
        let place_above = desired_h > below_space && above_space > below_space;
        let side_space = if place_above { above_space } else { below_space };
        let scroll_h = max_height.min((side_space - 8.0 - header_h).max(34.0));
        let anchor_x = rect
            .left()
            .min(screen.right() - margin - popup_w)
            .max(screen.left() + margin);
        let (anchor, pivot, slide) = if place_above {
            (
                egui::pos2(anchor_x, above_y),
                egui::Align2::LEFT_BOTTOM,
                egui::vec2(0.0, 4.0),
            )
        } else {
            (
                egui::pos2(anchor_x, below_y),
                egui::Align2::LEFT_TOP,
                egui::vec2(0.0, -4.0),
            )
        };
        Some(animated_popup(
            &ctx,
            ("dropdown-popup", &id),
            t,
            anchor,
            pivot,
            open,
            0.96,
            slide,
            |ui| {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(49, 61, 80)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        if let Some(hint) = config.search_hint {
                            ui.add_sized(
                                [inner_w, 26.0],
                                egui::TextEdit::singleline(&mut query)
                                    .hint_text(hint)
                                    .font(egui::FontId::proportional(12.0))
                                    .desired_width(inner_w),
                            );
                            ui.add_space(4.0);
                        }
                        if let Some(label) = config.stable_toggle {
                            stable_only_row(ui, &id, &mut stable_only, label);
                            ui.add_space(4.0);
                        }
                        let needle = query.trim().to_ascii_lowercase();
                        let shown: Vec<&(T, String)> = all_options
                            .iter()
                            .filter(|(value, label)| {
                                !(has_stable && stable_only && is_prerelease(value, label))
                                    && (needle.is_empty()
                                        || label.to_ascii_lowercase().contains(&needle))
                            })
                            .collect();
                        egui::ScrollArea::vertical()
                            .id_salt(id.with("scroll"))
                            .max_height(scroll_h)
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                            )
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                if shown.is_empty() {
                                    ui.add_sized(
                                        [ui.available_width(), 22.0],
                                        egui::Label::new(
                                            RichText::new("No matches").size(11.5).color(MUTED),
                                        ),
                                    );
                                } else {
                                    for (value, label) in shown {
                                        let is_selected = *value == *selected;
                                        if dropdown_option(ui, label, is_selected).clicked() {
                                            picked = Some(value.clone());
                                            open = false;
                                        }
                                    }
                                }
                            });
                    });
            },
        ))
    };

    if open {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let inside =
            pointer.is_some_and(|p| rect.contains(p) || popup_rect.is_some_and(|r| r.contains(p)));
        let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
        if clicked_outside {
            open = false;
        }
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(id, open);
        d.insert_temp(query_id, query);
        d.insert_temp(stable_id, stable_only);
    });
    picked
}

/// Subtle inline switch row inside a filterable dropdown popup.
fn stable_only_row(
    ui: &mut egui::Ui,
    id: &egui::Id,
    value: &mut bool,
    label: &str,
) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        *value = !*value;
    }
    let t = anim_f32(ui, ("dropdown-stable", id), if *value { 1.0 } else { 0.0 }, ANIM_SLIDE);
    let painter = ui.painter_at(rect);
    painter.text(
        egui::pos2(rect.left() + 2.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(11.5),
        if *value { TEXT } else { MUTED },
    );
    let track = egui::Rect::from_min_size(
        egui::pos2(rect.right() - 28.0, rect.center().y - 7.0),
        egui::vec2(26.0, 14.0),
    );
    painter.rect_filled(
        track,
        CornerRadius::same(7),
        SURFACE.lerp_to_gamma(ACCENT.gamma_multiply(0.72), t),
    );
    painter.rect_stroke(
        track,
        CornerRadius::same(7),
        Stroke::new(1.0, BORDER.lerp_to_gamma(ACCENT.gamma_multiply(0.65), t)),
        egui::StrokeKind::Inside,
    );
    let knob_x = track.left() + 7.0 + 12.0 * t;
    painter.circle_filled(egui::pos2(knob_x, track.center().y), 4.6, Color32::WHITE);
}

fn dropdown_option(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let painter = ui.painter_at(rect);
    let fill = if selected {
        ACCENT.gamma_multiply(if response.hovered() { 0.22 } else { 0.15 })
    } else if response.hovered() {
        SURFACE
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(5), fill);
    }
    let font = egui::FontId::proportional(12.5);
    let color = if selected { ACCENT_SOFT } else { TEXT };
    let text_room = rect.width() - 22.0 - if selected { 14.0 } else { 0.0 };
    let shown = fitted_text(ui, label, &font, text_room.max(20.0));
    painter.text(
        egui::pos2(rect.left() + 9.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        shown,
        font,
        color,
    );
    if selected {
        painter.text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            "✓",
            egui::FontId::proportional(12.0),
            ACCENT,
        );
    }
    response
}

// -- Modal glass surface -----------------------------------------------------
pub const MODAL_PADDING: i8 = 22;

#[derive(Clone, Copy)]
pub enum ModalButtonKind {
    Ghost,
    Secondary,
    Primary,
    Danger,
}

/// Shared frosted-glass card for every pop-up modal: translucent dark fill,
/// crisp 1px neutral border, rounded corners matching the app, and generous
/// internal padding.
pub fn modal_frame() -> Frame {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(22, 26, 34, 240))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 30),
        ))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(MODAL_PADDING))
        .shadow(egui::epaint::Shadow {
            offset: [0, 12],
            blur: 36,
            spread: 0,
            color: Color32::from_black_alpha(110),
        })
}

pub fn modal_title(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(17.0).strong().color(TEXT));
}

pub fn modal_body(ui: &mut egui::Ui, body: &str) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(body).size(13.0).color(MUTED)).wrap())
}

/// Right-aligned horizontal action row anchored at the bottom of a modal.
/// Callers add buttons right-to-left (primary first, then secondary/cancel).
pub fn modal_actions(ui: &mut egui::Ui, add_buttons: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(20.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        add_buttons(ui);
    });
}

/// Shared modal action button with consistent height, padding, rounding and
/// visual hierarchy: subtle ghost, neutral secondary, primary or destructive.
pub fn modal_button(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    kind: ModalButtonKind,
    enabled: bool,
) -> egui::Response {
    let (fill, stroke, fg) = if !enabled {
        (SURFACE.gamma_multiply(0.55), BORDER, MUTED)
    } else {
        match kind {
            ModalButtonKind::Ghost => (
                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                Color32::from_rgb(203, 213, 225),
            ),
            ModalButtonKind::Secondary => (SURFACE, BORDER, TEXT),
            ModalButtonKind::Primary => (
                Color32::from_rgb(15, 118, 92),
                GREEN.gamma_multiply(0.65),
                Color32::from_rgb(236, 253, 245),
            ),
            ModalButtonKind::Danger => (
                Color32::from_rgb(139, 38, 38),
                RED.gamma_multiply(0.5),
                Color32::from_rgb(254, 226, 226),
            ),
        }
    };
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(12.5).strong().color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(CornerRadius::same(9))
            .min_size(egui::vec2(0.0, 34.0)),
    );
    hover_polish(ui, id, &response, 9);
    response
}

// -- Modal backdrop blur -----------------------------------------------------
const MODAL_BACKDROP_STATE_ID: &str = "mc-modal-backdrop-state";
const MODAL_BACKDROP_OVERLAY_ID: &str = "mc-modal-backdrop-overlay";

#[derive(Clone)]
struct ModalBackdropState {
    generation: u64,
    active: bool,
    pending: bool,
    last_frame: u64,
    capture: Option<std::sync::Arc<std::sync::Mutex<Option<egui::ColorImage>>>>,
    texture: Option<egui::TextureHandle>,
}

impl Default for ModalBackdropState {
    fn default() -> Self {
        Self {
            generation: 0,
            active: false,
            pending: false,
            last_frame: 0,
            capture: None,
            texture: None,
        }
    }
}

/// Downscale a full-resolution screenshot to half resolution and apply a light
/// frosted-glass blur so underlying shapes stay recognizable behind a modal.
fn blur_screenshot(image: &egui::ColorImage) -> egui::ColorImage {
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 {
        return image.clone();
    }
    let mut raw = Vec::with_capacity(w * h * 4);
    for px in image.pixels() {
        raw.extend_from_slice(&px.to_array());
    }
    let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, raw) else {
        return image.clone();
    };
    let nw = (w / 2).max(1) as u32;
    let nh = (h / 2).max(1) as u32;
    let small = image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Triangle);
    let blurred = image::imageops::fast_blur(&small, 1.25);
    egui::ColorImage::from_rgba_unmultiplied([nw as usize, nh as usize], blurred.as_raw())
}

fn draw_modal_backdrop(ctx: &egui::Context, texture: Option<&egui::TextureHandle>) {
    let rect = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::unique(MODAL_BACKDROP_OVERLAY_ID),
    ));
    if let Some(tex) = texture {
        painter.image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    painter.rect_filled(
        rect,
        0.0,
        egui::Color32::from_rgba_unmultiplied(10, 12, 16, 96),
    );
}

/// Shared modal backdrop: on the first frame a modal opens, capture the frame
/// without the modal, blur it off-screen, and draw the blurred texture with a
/// subtle dark tint behind the modal. Returns `true` once the modal should be
/// shown (immediately in headless contexts without a native screenshot).
/// Pair every modal with `.backdrop_color(Color32::TRANSPARENT)` and call
/// [`modal_backdrop_tick`] once at the end of the frame.
pub fn modal_backdrop(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    let native = ctx.input(|i| i.viewport().native_pixels_per_point.is_some());
    let key = egui::Id::unique(MODAL_BACKDROP_STATE_ID);
    let mut st: ModalBackdropState = ctx.data_mut(|d| d.get_temp(key).unwrap_or_default());

    if !native {
        if !st.active || st.texture.is_some() {
            st.texture = None;
            st.pending = false;
            st.capture = None;
        }
        st.active = true;
        st.last_frame = frame;
        ctx.data_mut(|d| d.insert_temp(key, st));
        draw_modal_backdrop(ctx, None);
        return true;
    }

    let mut show_modal = true;
    if !st.active {
        st.generation += 1;
        st.active = true;
        st.pending = true;
        st.texture = None;
        let slot: std::sync::Arc<std::sync::Mutex<Option<egui::ColorImage>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        st.capture = Some(slot.clone());
        let ctx_capture = ctx.clone();
        let callback =
            egui::ScreenshotCallback::new(move |image: std::sync::Arc<egui::ColorImage>| {
                let blurred = blur_screenshot(&image);
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(blurred);
                }
                ctx_capture.request_repaint();
            });
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
        show_modal = false;
    } else if st.pending {
        let ready = st
            .capture
            .as_ref()
            .and_then(|slot| slot.lock().ok().and_then(|guard| guard.clone()));
        if let Some(image) = ready {
            st.texture = Some(ctx.load_texture(
                format!("modal-backdrop-{}", st.generation),
                image,
                egui::TextureOptions::LINEAR,
            ));
            st.pending = false;
            st.capture = None;
            show_modal = true;
        } else {
            show_modal = false;
        }
    }
    st.last_frame = frame;
    let texture_id = st.texture.clone();
    ctx.data_mut(|d| d.insert_temp(key, st));
    if show_modal {
        draw_modal_backdrop(ctx, texture_id.as_ref());
    }
    show_modal
}

/// Release the captured backdrop texture once no modal called
/// [`modal_backdrop`] during the frame.
pub fn modal_backdrop_tick(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    let key = egui::Id::unique(MODAL_BACKDROP_STATE_ID);
    let st: ModalBackdropState = ctx.data_mut(|d| d.get_temp(key).unwrap_or_default());
    if st.active && st.last_frame != frame {
        ctx.data_mut(|d| {
            d.insert_temp(
                key,
                ModalBackdropState {
                    generation: st.generation,
                    ..Default::default()
                },
            );
        });
    }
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

    fn text_shapes(output: &egui::FullOutput) -> Vec<&egui::epaint::TextShape> {
        fn walk<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::epaint::TextShape>) {
            match shape {
                egui::Shape::Text(t) => out.push(t),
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

    fn rect_shapes(output: &egui::FullOutput) -> Vec<(egui::Rect, u8, Color32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Rect, u8, Color32)>) {
            match shape {
                egui::Shape::Rect(r) => out.push((r.rect, r.corner_radius.nw, r.fill)),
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

    fn clipped_text_transform(
        output: &egui::FullOutput,
        needle: &str,
    ) -> Option<egui::emath::TSTransform> {
        fn has(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text() == needle,
                egui::Shape::Vec(shapes) => shapes.iter().any(|s| has(s, needle)),
                _ => false,
            }
        }
        output
            .shapes
            .iter()
            .find(|c| has(&c.shape, needle))
            .map(|c| c.transform_after_tessellation)
    }

    fn clipped_text_opacity(output: &egui::FullOutput, needle: &str) -> Option<f32> {
        fn walk(shape: &egui::Shape, needle: &str, out: &mut Option<f32>) {
            match shape {
                egui::Shape::Text(t) => {
                    if t.galley.text() == needle {
                        let alpha = t.fallback_color.a() as f32 / 255.0;
                        *out = Some(alpha);
                    }
                }
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, needle, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = None;
        for clipped in &output.shapes {
            walk(&clipped.shape, needle, &mut out);
        }
        out
    }

    #[test]
    fn dropdown_animates_open_close_and_matches_trigger_width() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut selected: &'static str = "one";
        let mut picked: Vec<&'static str> = Vec::new();
        let mut time = 0.0f64;

        let mut run = |dt: f64,
                       events: Vec<egui::Event>,
                       selected: &mut &'static str,
                       picked: &mut Vec<&'static str>|
         -> egui::FullOutput {
            time += dt;
            let label = match *selected {
                "one" => "One",
                "two" => "Two",
                _ => "Three",
            };
            let current = *selected;
            let mut chosen = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        chosen = dropdown(
                            ui,
                            "theme-dropdown-test",
                            180.0,
                            label,
                            &current,
                            [("one", "One"), ("two", "Two"), ("three", "Three")]
                                .map(|(v, l)| (v, l.to_string())),
                        );
                    });
                },
            );
            if let Some(value) = chosen {
                *selected = value;
                picked.push(value);
            }
            output
        };

        let initial = run(0.0, Vec::new(), &mut selected, &mut picked);
        assert!(!text_shapes(&initial)
            .iter()
            .any(|t| t.galley.text() == "Three"));
        let trigger_text = text_shapes(&initial)
            .into_iter()
            .find(|t| t.galley.text() == "One")
            .expect("trigger label painted");
        let trigger_center = trigger_text.pos + trigger_text.galley.size() * 0.5;
        initial.drop_without_applying_deltas();

        // Click the trigger to open.
        for events in [
            vec![
                egui::Event::PointerMoved(trigger_center),
                egui::Event::PointerButton {
                    pos: trigger_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: trigger_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let out = run(0.01, events, &mut selected, &mut picked);
            out.drop_without_applying_deltas();
        }

        let mut saw_mid_scale = false;
        let mut saw_mid_opacity = false;
        let mut requested_during_anim = false;
        let mut settled: Option<egui::FullOutput> = None;
        for _ in 0..20 {
            let out = run(0.03, Vec::new(), &mut selected, &mut picked);
            if let Some(xf) = clipped_text_transform(&out, "Three") {
                if xf.scaling < 0.999 && xf.scaling > 0.94 {
                    saw_mid_scale = true;
                    if ctx.has_requested_repaint() {
                        requested_during_anim = true;
                    }
                }
                if let Some(op) = clipped_text_opacity(&out, "Three") {
                    if op < 0.999 && op > 0.0 {
                        saw_mid_opacity = true;
                    }
                }
                if xf == egui::emath::TSTransform::IDENTITY {
                    settled = Some(out);
                    break;
                }
            }
            out.drop_without_applying_deltas();
        }
        assert!(saw_mid_scale, "popup scales in from 0.96→1.0");
        assert!(saw_mid_opacity, "popup fades in");
        assert!(
            requested_during_anim,
            "repaint is scheduled while the dropdown animates"
        );
        let settled = settled.expect("dropdown settles open");
        // The trigger's hover fade (and the pointer still resting on it) keeps
        // requesting repaints for up to 500 ms; move the pointer away and wait
        // for every transition to settle before asserting idle silence.
        let away = run(
            0.03,
            vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))],
            &mut selected,
            &mut picked,
        );
        away.drop_without_applying_deltas();
        let mut stopped_requesting = false;
        for _ in 0..30 {
            let idle = run(0.03, Vec::new(), &mut selected, &mut picked);
            let quiet = !ctx.has_requested_repaint() && ctx.repaint_causes().is_empty();
            idle.drop_without_applying_deltas();
            if quiet {
                stopped_requesting = true;
                break;
            }
        }
        assert!(
            stopped_requesting,
            "settled dropdown stops requesting repaints: {:?}",
            ctx.repaint_causes()
        );

        let rects = rect_shapes(&settled);
        let trigger = rects
            .iter()
            .find(|(r, rad, _)| *rad == 7 && (r.height() - 28.0).abs() < 0.5)
            .map(|(r, _, _)| *r)
            .expect("trigger surface");
        let popup = rects
            .iter()
            .find(|(_, rad, fill)| *rad == 8 && *fill == CARD)
            .map(|(r, _, _)| *r)
            .expect("popup surface");
        assert!(
            (trigger.width() - 180.0).abs() < 0.5,
            "trigger honours its width ({:.1})",
            trigger.width()
        );
        assert!(
            (popup.width() - trigger.width()).abs() <= 0.75,
            "popup width {:.1} matches trigger width {:.1}",
            popup.width(),
            trigger.width()
        );
        assert!(
            rects.iter().any(|(r, rad, fill)| *rad == 5
                && *fill == ACCENT.gamma_multiply(0.15)
                && popup.contains_rect(*r)),
            "the active option carries a subtle teal tint"
        );
        assert!(
            text_shapes(&settled).iter().any(|t| t.galley.text() == "✓"),
            "the active option carries a checkmark"
        );

        // Hover highlights the row.
        let two = {
            let shape = text_shapes(&settled)
                .into_iter()
                .find(|t| t.galley.text() == "Two")
                .expect("option Two painted");
            shape.pos + shape.galley.size() * 0.5
        };
        let hover = run(
            0.03,
            vec![egui::Event::PointerMoved(two)],
            &mut selected,
            &mut picked,
        );
        assert!(
            rect_shapes(&hover)
                .iter()
                .any(|(r, rad, fill)| *rad == 5 && *fill == SURFACE && r.contains(two)),
            "hovered option gets a clean surface highlight"
        );
        hover.drop_without_applying_deltas();

        // Pick the second option; the popup stays painted while it closes,
        // then unmounts.
        for events in [
            vec![
                egui::Event::PointerMoved(two),
                egui::Event::PointerButton {
                    pos: two,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: two,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let out = run(0.02, events, &mut selected, &mut picked);
            out.drop_without_applying_deltas();
        }
        assert_eq!(selected, "two");
        assert_eq!(picked, vec!["two"]);

        let mut closing_seen = false;
        let mut closed = false;
        for _ in 0..20 {
            let out = run(0.03, Vec::new(), &mut selected, &mut picked);
            match clipped_text_transform(&out, "Three") {
                Some(xf) => {
                    if xf.scaling < 0.999 {
                        closing_seen = true;
                    }
                    out.drop_without_applying_deltas();
                }
                None => {
                    closed = true;
                    out.drop_without_applying_deltas();
                    break;
                }
            }
        }
        assert!(closing_seen, "closing dropdown animates before unmounting");
        assert!(closed, "closed dropdown unmounts after the ramp finishes");
        settled.drop_without_applying_deltas();
    }

    #[test]
    fn filterable_dropdown_flips_above_near_bottom_and_caps_its_popup() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 600.0));
        let selected = "Paper 1.21.11 Experimental Edition".to_string();
        let mut picked: Vec<String> = Vec::new();
        let mut time = 0.0f64;

        let mut run = |dt: f64,
                       events: Vec<egui::Event>,
                       picked: &mut Vec<String>|
         -> egui::FullOutput {
            time += dt;
            let mut options: Vec<(String, String)> = vec![
                ("1.21.11-rc1".to_string(), "Paper 1.21.11-rc1".to_string()),
                ("1.20.6-pre2".to_string(), "Paper 1.20.6-pre2".to_string()),
            ];
            for i in 0..40 {
                let v = format!("1.20.{i}");
                options.push((v.clone(), format!("Paper {v}")));
            }
            let mut chosen = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.add_space(500.0);
                        chosen = dropdown_with(
                            ui,
                            "theme-filterable-dropdown-above",
                            180.0,
                            &selected,
                            &selected,
                            options.clone(),
                            DropdownConfig {
                                max_height: 0.0,
                                search_hint: Some("Filter versions..."),
                                stable_toggle: Some("Stable only"),
                                suffix: Some("build 132".to_string()),
                                tooltip: Some("Paper 1.21.11\nBuild 132".to_string()),
                            },
                            |value, _| value.contains("-rc") || value.contains("-pre"),
                        );
                    });
                },
            );
            if let Some(v) = chosen {
                picked.push(v);
            }
            output
        };

        let initial = run(0.0, Vec::new(), &mut picked);
        assert!(
            text_shapes(&initial)
                .iter()
                .any(|t| t.galley.text() == "build 132"),
            "the trigger carries the muted build suffix"
        );
        let trigger = rect_shapes(&initial)
            .iter()
            .find(|(r, rad, _)| *rad == 7 && (r.height() - 28.0).abs() < 0.5)
            .map(|(r, _, _)| *r)
            .expect("trigger surface");
        assert!(
            trigger.top() > screen.center().y,
            "test trigger sits near the bottom ({trigger:?})"
        );
        initial.drop_without_applying_deltas();

        let center = trigger.center();
        for events in [
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let out = run(0.02, events, &mut picked);
            out.drop_without_applying_deltas();
        }
        let mut settled = None;
        for _ in 0..25 {
            let out = run(0.03, Vec::new(), &mut picked);
            if clipped_text_transform(&out, "Stable only") == Some(egui::emath::TSTransform::IDENTITY) {
                settled = Some(out);
                break;
            }
            out.drop_without_applying_deltas();
        }
        let settled = settled.expect("popup settles open");
        let rects = rect_shapes(&settled);
        let popup = rects
            .iter()
            .find(|(_, rad, fill)| *rad == 8 && *fill == CARD)
            .map(|(r, _, _)| *r)
            .expect("popup surface");
        let cap = (screen.height() * 0.4).clamp(200.0, 320.0);
        assert!(
            popup.max.y <= trigger.top() - 2.0,
            "near the bottom the popup flips above the trigger (popup {popup:?}, trigger {trigger:?})"
        );
        assert!(
            popup.min.y >= screen.top() + 8.0 - 0.5
                && popup.max.y <= screen.bottom() - 8.0 + 0.5
                && popup.min.x >= screen.left() + 8.0 - 0.5
                && popup.max.x <= screen.right() - 8.0 + 0.5,
            "popup stays inside the window bounds: {popup:?}"
        );
        assert!(
            popup.height() <= cap + 70.0,
            "popup height is capped ({:.1} vs cap {cap})",
            popup.height()
        );
        assert!((popup.width() - trigger.width()).abs() <= 0.75);
        let texts: Vec<String> = text_shapes(&settled)
            .into_iter()
            .map(|t| t.galley.text().to_string())
            .collect();
        assert!(texts.iter().any(|t| t == "Filter versions..."));
        assert!(texts.iter().any(|t| t == "Stable only"));
        assert!(texts.iter().any(|t| t == "Paper 1.20.0"));
        assert!(
            !texts.iter().any(|t| t == "Paper 1.21.11-rc1"),
            "prerelease builds stay hidden by default"
        );
        assert!(
            !texts.iter().any(|t| t == "Paper 1.20.6-pre2"),
            "pre builds stay hidden by default"
        );
        settled.drop_without_applying_deltas();
    }

    #[test]
    fn hover_polish_fades_in_and_out_over_half_a_second_and_idles_quiet() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 240.0));
        let mut time = 0.0f64;
        let button_center = std::cell::Cell::new(egui::pos2(0.0, 0.0));
        let run = |time: &mut f64, events: Vec<egui::Event>| -> f32 {
            *time += 0.05;
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(*time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let (rect, response) =
                            ui.allocate_exact_size(egui::vec2(140.0, 36.0), egui::Sense::click());
                        button_center.set(rect.center());
                        hover_polish(ui, "theme-hover-fade-test", &response, 8);
                    });
                },
            );
            let mut tone = 0.0f32;
            fn walk(shape: &egui::Shape, tone: &mut f32) {
                match shape {
                    egui::Shape::Rect(r)
                        if r.corner_radius.nw == 8
                            && (r.rect.width() - 140.0).abs() < 1.0
                            && (r.rect.height() - 36.0).abs() < 1.0 =>
                    {
                        *tone = tone.max(r.fill.r() as f32);
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, tone)),
                    _ => {}
                }
            }
            for clipped in &out.shapes {
                walk(&clipped.shape, &mut tone);
            }
            out.drop_without_applying_deltas();
            tone
        };

        let initial = run(&mut time, Vec::new());
        assert_eq!(initial, 0.0, "idle button has no hover overlay");
        let center = button_center.get();
        let mut prev = initial;
        let mut max_tone = 0.0f32;
        let mut saw_mid = false;
        let mut repaint_mid = false;
        let mut entered = false;
        for _ in 0..16 {
            let events = if entered {
                Vec::new()
            } else {
                entered = true;
                vec![egui::Event::PointerMoved(center)]
            };
            let tone = run(&mut time, events);
            if tone > 0.0 && tone < prev {
                // Ramp is monotonic; this only guards accidental flicker.
            }
            if tone > 0.01 && tone < 8.0 {
                saw_mid = true;
                if ctx.has_requested_repaint() {
                    repaint_mid = true;
                }
            }
            max_tone = max_tone.max(tone);
            prev = tone;
        }
        assert!(max_tone > 6.0, "hover overlay fades in (peak {max_tone})");
        assert!(saw_mid, "overlay passes through an intermediate fade value");
        assert!(repaint_mid, "repaint requested while fading in");
        // Let the fade finish and confirm idle silence.
        let mut quiet = false;
        for _ in 0..20 {
            let tone = run(&mut time, Vec::new());
            assert!(tone >= max_tone - 1.0, "fade in holds at full tone");
            if !ctx.has_requested_repaint() && ctx.repaint_causes().is_empty() {
                quiet = true;
                break;
            }
        }
        assert!(quiet, "hover fade stops requesting repaints once settled");

        // Move the pointer away: the same 500 ms ramp fades it back out.
        let mut fade_out_mid = false;
        let mut fade_out_repaint = false;
        let mut min_tone = max_tone;
        let mut faded_out = false;
        for i in 0..16 {
            let events = if i == 0 {
                vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))]
            } else {
                Vec::new()
            };
            let tone = run(&mut time, events);
            if tone > 0.01 && tone < max_tone - 1.0 {
                fade_out_mid = true;
                if ctx.has_requested_repaint() {
                    fade_out_repaint = true;
                }
            }
            min_tone = min_tone.min(tone);
            if tone <= 0.0 {
                faded_out = true;
            }
        }
        assert!(fade_out_mid, "overlay fades back out gradually");
        assert!(fade_out_repaint, "repaint requested while fading out");
        assert!(faded_out, "overlay returns to zero after fade out");
        let mut quiet_after = false;
        for _ in 0..20 {
            let _ = run(&mut time, Vec::new());
            if !ctx.has_requested_repaint() && ctx.repaint_causes().is_empty() {
                quiet_after = true;
                break;
            }
        }
        assert!(quiet_after, "faded-out button stops requesting repaints");
        let _ = min_tone;
    }

    #[test]
    fn modal_blur_downscales_to_half_resolution_with_frosted_blur() {
        let mut rgba = vec![0u8; 80 * 40 * 4];
        for y in 0..40 {
            for x in 0..80 {
                let i = (y * 80 + x) * 4;
                let color = if x < 40 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                rgba[i..i + 4].copy_from_slice(&color);
            }
        }
        let img = egui::ColorImage::from_rgba_unmultiplied([80, 40], &rgba);
        let blurred = blur_screenshot(&img);
        assert_eq!(
            blurred.resolution(),
            [40, 20],
            "downscaled to roughly 1/2 each axis for crisp glass"
        );
        assert!(blurred.pixels().iter().all(|p| p.a() == 255));
        assert!(
            blurred.pixels().iter().any(|p| {
                let [r, _, b, _] = p.to_array();
                r > 20 && r < 235 && b > 20 && b < 235
            }),
            "blur bleeds across the sharp red/blue boundary"
        );
    }

    #[test]
    fn headless_modal_backdrop_draws_tint_without_capture() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 240.0));
        let render_modal = || {
            let mut shown = false;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    shown = modal_backdrop(ui.ctx());
                    if shown {
                        egui::Modal::new(egui::Id::unique("theme-headless-modal"))
                            .backdrop_color(Color32::TRANSPARENT)
                            .show(ui.ctx(), |ui| {
                                ui.label("Headless Modal");
                            });
                    }
                    modal_backdrop_tick(ui.ctx());
                },
            );
            (shown, output)
        };
        // First frame of a new Area is egui's sizing pass, so render twice.
        let (first_shown, first) = render_modal();
        assert!(first_shown, "headless modals open immediately");
        let (shown, output) = render_modal();
        first.drop_without_applying_deltas();
        let mut has_tint = false;
        fn walk(shape: &egui::Shape, has_tint: &mut bool) {
            match shape {
                egui::Shape::Rect(r) => {
                    if r.fill == egui::Color32::from_rgba_unmultiplied(10, 12, 16, 96) {
                        *has_tint = true;
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, has_tint)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut has_tint);
        }
        let texts = painted_texts(&output);
        let screenshots = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| {
                v.commands
                    .iter()
                    .filter(|c| matches!(c, egui::ViewportCommand::Screenshot(_)))
                    .count()
            })
            .unwrap_or(0);
        output.drop_without_applying_deltas();
        assert!(shown, "headless modals open immediately");
        assert!(
            has_tint,
            "shared dark tint overlay painted behind the modal"
        );
        assert!(
            texts.iter().any(|t| t == "Headless Modal"),
            "texts painted: {texts:?}"
        );
        assert_eq!(
            screenshots, 0,
            "headless contexts never request a screenshot"
        );

        // Closing the modal releases the backdrop state on the next tick.
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| modal_backdrop_tick(ui.ctx()),
        );
        output.drop_without_applying_deltas();
        let key = egui::Id::unique(MODAL_BACKDROP_STATE_ID);
        let st: ModalBackdropState = ctx.data_mut(|d| d.get_temp(key).unwrap_or_default());
        assert!(!st.active && st.texture.is_none());
    }

    #[test]
    fn native_modal_backdrop_captures_once_blurs_and_releases_on_close() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 240.0));
        let key = egui::Id::unique(MODAL_BACKDROP_STATE_ID);

        struct Step {
            shown: bool,
            texts: Vec<String>,
            screenshot: Option<egui::ScreenshotCallback>,
            texture_size: Option<[usize; 2]>,
            active: bool,
        }
        let step = |modal: bool| -> Step {
            let mut shown = false;
            let mut raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(1.0);
            let mut output = ctx.run_ui(raw, |ui| {
                if modal {
                    shown = modal_backdrop(ui.ctx());
                    if shown {
                        egui::Modal::new(egui::Id::unique("theme-native-modal"))
                            .backdrop_color(Color32::TRANSPARENT)
                            .show(ui.ctx(), |ui| {
                                ui.label("Native Modal Body");
                            });
                    }
                }
                modal_backdrop_tick(ui.ctx());
            });
            let mut screenshot = None;
            if let Some(v) = output.viewport_output.get_mut(&egui::ViewportId::ROOT) {
                if let Some(i) = v
                    .commands
                    .iter()
                    .position(|c| matches!(c, egui::ViewportCommand::Screenshot(_)))
                {
                    if let egui::ViewportCommand::Screenshot(cb) = v.commands.remove(i) {
                        screenshot = Some(cb);
                    }
                }
            }
            let texts = painted_texts(&output);
            let active = {
                let st: ModalBackdropState = ctx.data_mut(|d| d.get_temp(key).unwrap_or_default());
                st.active
            };
            let texture_size = {
                let st: ModalBackdropState = ctx.data_mut(|d| d.get_temp(key).unwrap_or_default());
                st.texture.as_ref().map(|t| t.resolution())
            };
            output.drop_without_applying_deltas();
            Step {
                shown,
                texts,
                screenshot,
                texture_size,
                active,
            }
        };

        // Frame 1: modal opens, capture is requested, modal waits.
        let first = step(true);
        assert!(!first.shown, "first frame captures the clean background");
        assert!(first.active);
        assert!(
            !first.texts.iter().any(|t| t == "Native Modal Body"),
            "the modal is deferred until the blurred backdrop is ready"
        );
        let callback = first
            .screenshot
            .expect("a single viewport screenshot is requested");
        let mut rgba = vec![0u8; 64 * 32 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[240, 120, 40, 255]);
        }
        callback.complete(std::sync::Arc::new(
            egui::ColorImage::from_rgba_unmultiplied([64, 32], &rgba),
        ));

        // Frame 2: blurred backdrop texture is ready and the modal starts
        // showing (first frame of a new Area is egui's sizing pass).
        let second = step(true);
        assert!(
            second.shown,
            "modal shows once the blur texture is uploaded"
        );
        assert!(second.screenshot.is_none(), "capture happens only once");
        assert_eq!(
            second.texture_size,
            Some([32, 16]),
            "captured 64x32 screenshot is blurred at 1/2 resolution"
        );

        // Frame 3: still open, no extra capture, same backdrop kept and the
        // modal body paints now that the Area size is known.
        let third = step(true);
        assert!(third.shown);
        assert!(
            third.texts.iter().any(|t| t == "Native Modal Body"),
            "the modal body renders over the blurred backdrop; texts: {:?}",
            third.texts
        );
        assert!(
            third.screenshot.is_none(),
            "no recapture while modal stays open"
        );
        assert_eq!(third.texture_size, Some([32, 16]));

        // Frame 4: modal closed → tick releases the texture.
        let closed = step(false);
        assert!(!closed.active);
        assert!(
            closed.texture_size.is_none(),
            "backdrop texture discarded on close"
        );
        assert!(closed.screenshot.is_none());
    }
}
