//! Custom frameless window chrome: draggable title bar, sidebar toggle,
//! window controls, and edge resizing on Windows.

use super::sidebar::SidebarState;
use super::theme;

pub const TITLE_BAR_HEIGHT: f32 = 36.0;
const CONTROL_WIDTH: f32 = 46.0;
const EDGE_GRAB: f32 = 5.0;
const NAV_BUTTON_WIDTH: f32 = 32.0;
/// Right edge of the title-bar buttons (toggle + Back + Forward) from the
/// left window edge; the drag surface starts after this.
const LEFT_CONTROLS_WIDTH: f32 = 114.0;

use egui::{Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Stroke, StrokeKind};

#[derive(Clone, Copy)]
enum WindowButton {
    Minimize,
    Maximize(bool),
    Close,
}

/// A Back / Forward history step requested from the title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavAction {
    Back,
    Forward,
}

/// Top chrome row: sidebar collapse toggle, Back / Forward history buttons,
/// drag surface, and custom minimize / maximize-restore / close on the right.
pub fn title_bar(
    ui: &mut egui::Ui,
    sidebar: &mut SidebarState,
    show_sidebar_toggle: bool,
    can_back: bool,
    can_forward: bool,
) -> Option<NavAction> {
    let ctx = ui.ctx().clone();
    let mut nav = None;
    egui::Panel::top("app-title-bar")
        .resizable(false)
        .exact_size(TITLE_BAR_HEIGHT)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(theme::SHELL)
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ui, |ui| {
            let bar = ui.max_rect();
            if show_sidebar_toggle {
                let toggle_rect = Rect::from_min_size(
                    bar.min + egui::vec2(4.0, 2.0),
                    egui::vec2(38.0, TITLE_BAR_HEIGHT - 4.0),
                );
                let response = ui.interact(
                    toggle_rect,
                    Id::unique("titlebar-sidebar-toggle"),
                    Sense::click(),
                );
                let hover = theme::anim_bool(
                    ui,
                    "titlebar-sidebar-toggle-hover",
                    response.hovered(),
                    theme::ANIM_HOVER,
                );
                let response = response.on_hover_text(if sidebar.is_collapsed() {
                    "Expand sidebar"
                } else {
                    "Collapse sidebar"
                });
                paint_sidebar_glyph(
                    ui.painter(),
                    toggle_rect,
                    if sidebar.is_collapsed() { 1.0 } else { 0.0 },
                    hover,
                );
                if response.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if response.clicked() {
                    sidebar.toggle_collapsed();
                }

                let back_rect = Rect::from_min_size(
                    Pos2::new(bar.left() + 44.0, bar.top() + 3.0),
                    egui::vec2(NAV_BUTTON_WIDTH, TITLE_BAR_HEIGHT - 6.0),
                );
                let forward_rect = Rect::from_min_size(
                    Pos2::new(bar.left() + 78.0, bar.top() + 3.0),
                    egui::vec2(NAV_BUTTON_WIDTH, TITLE_BAR_HEIGHT - 6.0),
                );
                if paint_nav_button(ui, back_rect, false, can_back, "titlebar-back") {
                    nav = Some(NavAction::Back);
                }
                if paint_nav_button(ui, forward_rect, true, can_forward, "titlebar-forward") {
                    nav = Some(NavAction::Forward);
                }
            }

            let controls_w = CONTROL_WIDTH * 3.0;
            let controls_left = bar.right() - controls_w;
            let drag_left = if show_sidebar_toggle {
                bar.left() + LEFT_CONTROLS_WIDTH
            } else {
                bar.left() + 4.0
            };
            let drag_rect = Rect::from_min_max(
                Pos2::new(drag_left, bar.top() + 2.0),
                Pos2::new((controls_left - 4.0).max(drag_left), bar.bottom() - 2.0),
            );
            let drag = ui.interact(
                drag_rect,
                Id::unique("titlebar-drag"),
                Sense::click_and_drag(),
            );
            if drag.double_clicked() {
                toggle_maximized(&ctx);
            } else if drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }

            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            for (index, button) in [
                WindowButton::Minimize,
                WindowButton::Maximize(maximized),
                WindowButton::Close,
            ]
            .into_iter()
            .enumerate()
            {
                let rect = Rect::from_min_size(
                    Pos2::new(controls_left + index as f32 * CONTROL_WIDTH, bar.top()),
                    egui::vec2(CONTROL_WIDTH, bar.height()),
                );
                paint_window_button(ui, rect, button);
            }
        });
    nav
}

/// Paints a Back / Forward chevron button. Returns true when an enabled
/// button was clicked. Disabled buttons dim, skip hover fill and clicks, but
/// keep their tooltip.
fn paint_nav_button(
    ui: &mut egui::Ui,
    rect: Rect,
    forward: bool,
    enabled: bool,
    id: &'static str,
) -> bool {
    let response = ui.interact(rect, Id::unique(id), Sense::click());
    let hovered = enabled && response.hovered();
    let hover = theme::anim_bool(ui, id, hovered, theme::ANIM_HOVER);
    if hover > 0.0 {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            theme::SURFACE.gamma_multiply(0.75 * hover),
        );
    }
    let base = if enabled {
        theme::MUTED
    } else {
        theme::MUTED.gamma_multiply(0.45)
    };
    let color = base.lerp_to_gamma(theme::TEXT, hover);
    paint_nav_arrow(ui.painter(), rect, forward, color);
    let response = response.on_hover_text(if forward { "Forward" } else { "Back" });
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && response.clicked()
}

fn paint_nav_arrow(painter: &egui::Painter, rect: Rect, forward: bool, color: Color32) {
    let c = rect.center();
    let dir = if forward { 1.0 } else { -1.0 };
    let stroke = Stroke::new(1.4, color);
    let tip = Pos2::new(c.x + 4.2 * dir, c.y);
    let tail = Pos2::new(c.x - 4.2 * dir, c.y);
    painter.line_segment([tail, tip], stroke);
    painter.line_segment([Pos2::new(tip.x - 4.0 * dir, tip.y - 3.8), tip], stroke);
    painter.line_segment([Pos2::new(tip.x - 4.0 * dir, tip.y + 3.8), tip], stroke);
}

fn paint_sidebar_glyph(painter: &egui::Painter, rect: Rect, expand_t: f32, hover: f32) {
    if hover > 0.0 {
        painter.rect_filled(
            rect,
            CornerRadius::same(6),
            theme::SURFACE.gamma_multiply(0.75 * hover),
        );
    }
    let color = theme::MUTED.lerp_to_gamma(theme::TEXT, hover);
    let stroke = Stroke::new(1.3, color);
    let center = rect.center();
    // Panel outline with a filled rail hint on its left side.
    let icon = Rect::from_center_size(center, egui::vec2(16.0, 13.0));
    painter.rect_stroke(icon, CornerRadius::same(2), stroke, StrokeKind::Inside);
    let rail_x = icon.left() + 5.0;
    painter.line_segment(
        [
            Pos2::new(rail_x, icon.top()),
            Pos2::new(rail_x, icon.bottom()),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(rail_x + 4.0, icon.top()),
            Pos2::new(icon.right() - 3.0, icon.top()),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(rail_x + 4.0, center.y),
            Pos2::new(icon.right() - 3.0, center.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(rail_x + 4.0, icon.bottom()),
            Pos2::new(icon.right() - 3.0, icon.bottom()),
        ],
        stroke,
    );
    // Small chevron indicating the direction a click moves the rail.
    let (tip_x, base_x) = if expand_t > 0.5 {
        (rail_x + 7.5, rail_x + 4.0)
    } else {
        (rail_x + 2.5, rail_x + 6.0)
    };
    painter.line_segment(
        [
            Pos2::new(base_x, center.y - 2.4),
            Pos2::new(tip_x, center.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(tip_x, center.y),
            Pos2::new(base_x, center.y + 2.4),
        ],
        stroke,
    );
}

fn paint_window_button(ui: &mut egui::Ui, rect: Rect, kind: WindowButton) {
    let id = match kind {
        WindowButton::Minimize => "titlebar-min",
        WindowButton::Maximize(_) => "titlebar-max",
        WindowButton::Close => "titlebar-close",
    };
    let response = ui.interact(rect, Id::unique(id), Sense::click());
    let hover = theme::anim_bool(ui, id, response.hovered(), theme::ANIM_HOVER);
    let is_close = matches!(kind, WindowButton::Close);
    let hovered_fill = if is_close {
        theme::RED.gamma_multiply(hover)
    } else {
        theme::SURFACE.gamma_multiply(hover)
    };
    if hover > 0.0 {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(0), hovered_fill);
    }
    let color = if is_close {
        theme::TEXT.lerp_to_gamma(Color32::WHITE, hover)
    } else {
        theme::MUTED.lerp_to_gamma(theme::TEXT, hover)
    };
    let stroke = Stroke::new(1.25, color);
    let c = rect.center();
    match kind {
        WindowButton::Minimize => {
            ui.painter().line_segment(
                [
                    Pos2::new(c.x - 5.0, c.y + 0.5),
                    Pos2::new(c.x + 5.0, c.y + 0.5),
                ],
                stroke,
            );
        }
        WindowButton::Maximize(false) => {
            ui.painter().rect_stroke(
                Rect::from_center_size(c, egui::vec2(10.0, 10.0)),
                CornerRadius::same(1),
                stroke,
                StrokeKind::Inside,
            );
        }
        WindowButton::Maximize(true) => {
            let back = Rect::from_center_size(c + egui::vec2(-1.5, -1.5), egui::vec2(8.5, 8.5));
            let front = Rect::from_center_size(c + egui::vec2(1.5, 1.5), egui::vec2(8.5, 8.5));
            ui.painter()
                .rect_stroke(back, CornerRadius::same(1), stroke, StrokeKind::Inside);
            let front_bg = if hover > 0.0 {
                hovered_fill
            } else {
                theme::SHELL
            };
            ui.painter()
                .rect_filled(front, CornerRadius::same(1), front_bg);
            ui.painter()
                .rect_stroke(front, CornerRadius::same(1), stroke, StrokeKind::Inside);
        }
        WindowButton::Close => {
            let d = 4.6;
            ui.painter().line_segment(
                [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
                stroke,
            );
            ui.painter().line_segment(
                [Pos2::new(c.x - d, c.y + d), Pos2::new(c.x + d, c.y - d)],
                stroke,
            );
        }
    }
    let label = match kind {
        WindowButton::Minimize => "Minimize",
        WindowButton::Maximize(true) => "Restore",
        WindowButton::Maximize(false) => "Maximize",
        WindowButton::Close => "Close",
    };
    let response = response.on_hover_text(label);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if response.clicked() {
        let ctx = ui.ctx();
        match kind {
            WindowButton::Minimize => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            WindowButton::Maximize(maximized) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            WindowButton::Close => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

fn toggle_maximized(ctx: &egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
}

/// Native edge/corner resizing for the frameless window. Wins over the title
/// bar drag surface only in the thin border band.
pub fn handle_resize_edges(ui: &egui::Ui) {
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    let rect = ctx.content_rect();
    let left = pos.x <= rect.left() + EDGE_GRAB;
    let right = pos.x >= rect.right() - EDGE_GRAB;
    let top = pos.y <= rect.top() + EDGE_GRAB;
    let bottom = pos.y >= rect.bottom() - EDGE_GRAB;
    if !(left || right || top || bottom) {
        return;
    }

    let controls_left = rect.right() - CONTROL_WIDTH * 3.0;
    let over_title_button = pos.y <= TITLE_BAR_HEIGHT
        && (pos.x <= rect.left() + LEFT_CONTROLS_WIDTH || pos.x >= controls_left);
    let direction = match (top && !over_title_button, bottom, left, right) {
        (true, _, true, _) => egui::viewport::ResizeDirection::NorthWest,
        (true, _, _, true) => egui::viewport::ResizeDirection::NorthEast,
        (_, true, true, _) => egui::viewport::ResizeDirection::SouthWest,
        (_, true, _, true) => egui::viewport::ResizeDirection::SouthEast,
        (true, _, _, _) => egui::viewport::ResizeDirection::North,
        (_, true, _, _) => egui::viewport::ResizeDirection::South,
        (_, _, true, _) => egui::viewport::ResizeDirection::West,
        (_, _, _, true) => egui::viewport::ResizeDirection::East,
        _ => return,
    };

    let cursor =
        match direction {
            egui::viewport::ResizeDirection::North | egui::viewport::ResizeDirection::South => {
                CursorIcon::ResizeVertical
            }
            egui::viewport::ResizeDirection::East | egui::viewport::ResizeDirection::West => {
                CursorIcon::ResizeHorizontal
            }
            egui::viewport::ResizeDirection::NorthEast
            | egui::viewport::ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
            egui::viewport::ResizeDirection::NorthWest
            | egui::viewport::ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
}
