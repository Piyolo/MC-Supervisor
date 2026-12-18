//! Shared left-sidebar geometry: preferred width, auto-collapse to an
//! icon-only rail, and persistence handoff to `app_settings.toml`.

/// Width of the fully expanded default rail.
pub const DEFAULT_WIDTH: f32 = 198.0;
/// Smallest width while the rail still shows labels.
pub const MIN_WIDTH: f32 = 156.0;
/// Largest dragged width.
pub const MAX_WIDTH: f32 = 320.0;
/// Clean icon-only rail width.
pub const ICON_WIDTH: f32 = 64.0;
/// Dragging below this snaps into icon-only mode.
pub const COLLAPSE_THRESHOLD: f32 = 138.0;
/// Dragging outward from icon-only past this restores an expanded rail.
pub const EXPAND_THRESHOLD: f32 = MIN_WIDTH;
/// Width of the invisible resize hit zone centered on the divider.
pub const DIVIDER_HIT_WIDTH: f32 = 12.0;

/// Fast ease-out cubic duration for collapse / expand transitions.
pub const ANIM_SECS: f32 = 0.20;

/// Rendering hints derived from the current animated sidebar width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SidebarLayout {
    pub width: f32,
    /// 0 = icon-only, 1 = fully labelled. Drives label sliding/fading and
    /// the footer cards' reveal toward their compact icons.
    pub label_t: f32,
    /// True only in icon-only mode; labels stay rendered (truncated) while
    /// the rail is wider than the collapsed icon rail.
    pub compact: bool,
}

impl SidebarLayout {
    pub fn from_width(width: f32) -> Self {
        let label_t = ((width - ICON_WIDTH) / (MIN_WIDTH - ICON_WIDTH)).clamp(0.0, 1.0);
        Self {
            width,
            label_t,
            compact: label_t <= 0.001,
        }
    }

    pub fn full() -> Self {
        Self::from_width(DEFAULT_WIDTH)
    }
}

/// Fast ease-out cubic curve for collapse / expand width and label transitions.
#[derive(Debug, Clone, Copy)]
struct EaseAnim {
    from: f32,
    to: f32,
    start: f64,
}

impl EaseAnim {
    fn new(from: f32, to: f32, start: f64) -> Self {
        Self { from, to, start }
    }

    /// Current value and whether the curve has finished.
    fn sample(&self, now: f64) -> (f32, bool) {
        let elapsed = (now - self.start).max(0.0) as f32;
        let progress = (elapsed / ANIM_SECS).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        let value = self.from + (self.to - self.from) * eased;
        (value, progress >= 1.0)
    }
}

/// Persistent sidebar state shared by the Hub and Server Control screens.
#[derive(Debug, Clone)]
pub struct SidebarState {
    preferred_width: f32,
    collapsed: bool,
    rendered_width: Option<f32>,
    rendered_t: f32,
    width_anim: Option<EaseAnim>,
    label_anim: Option<EaseAnim>,
    drag_origin: Option<f32>,
    /// Latest pointer-derived width while a divider drag is active.
    drag_width: Option<f32>,
    dirty: bool,
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            preferred_width: DEFAULT_WIDTH,
            collapsed: false,
            rendered_width: None,
            rendered_t: 1.0,
            width_anim: None,
            label_anim: None,
            drag_origin: None,
            drag_width: None,
            dirty: false,
        }
    }
}

impl SidebarState {
    pub fn with_restored_width(width: Option<u32>) -> Self {
        let mut state = Self::default();
        if let Some(width) = width {
            state.set_preferred_width(width as f32);
        }
        state
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn set_preferred_width(&mut self, width: f32) {
        if width.is_finite() {
            self.preferred_width = clamp_width(width);
        }
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn target_width(&self) -> f32 {
        if self.collapsed {
            ICON_WIDTH
        } else {
            self.preferred_width
        }
    }

    pub fn current_width(&self) -> f32 {
        self.rendered_width.unwrap_or_else(|| self.target_width())
    }

    pub fn toggle_collapsed(&mut self) {
        self.collapsed = !self.collapsed;
    }

    pub fn begin_drag(&mut self) {
        self.drag_origin = Some(self.target_width());
        self.drag_width = None;
    }

    /// Move the divider using the drag delta measured from the drag origin.
    pub fn drag_to(&mut self, total_dx: f32) {
        if !total_dx.is_finite() {
            return;
        }
        let origin = self.drag_origin.unwrap_or_else(|| self.target_width());
        let raw = origin + total_dx;
        // The rendered rail follows the pointer directly while dragging, even
        // in the icon-only range, so the centered icons travel with it.
        self.drag_width = Some(raw.clamp(ICON_WIDTH, MAX_WIDTH));
        if self.collapsed {
            if raw >= EXPAND_THRESHOLD {
                self.collapsed = false;
                self.preferred_width = clamp_width(raw);
                self.dirty = true;
            }
        } else if raw < COLLAPSE_THRESHOLD {
            self.collapsed = true;
            if origin >= MIN_WIDTH {
                self.preferred_width = clamp_width(origin);
            }
        } else {
            let next = clamp_width(raw);
            if (next - self.preferred_width).abs() > f32::EPSILON {
                self.preferred_width = next;
                self.dirty = true;
            }
        }
    }

    pub fn end_drag(&mut self) {
        self.drag_origin = None;
        self.drag_width = None;
    }

    /// One-shot preferred width for the shell to persist after a drag.
    pub fn take_width_to_persist(&mut self) -> Option<f32> {
        if self.dirty {
            self.dirty = false;
            Some(self.preferred_width)
        } else {
            None
        }
    }

    /// Width for this frame. While dragging, the rail tracks the pointer
    /// directly (collapsed or expanded) and only the label/icon-alignment
    /// progress animates across the label-reveal threshold with the same
    /// 200 ms ease-out cubic as the top-left toggle. Toggling or releasing a
    /// drag eases the width toward its target; repaints are requested only
    /// while an animation is actually in flight.
    pub fn visible_width(&mut self, ctx: &egui::Context, dragging: bool) -> f32 {
        let target = self.target_width();
        let target_t = if self.collapsed { 0.0 } else { 1.0 };
        let now = ctx.input(|i| i.time);
        let mut repaint = false;

        let width = if dragging {
            self.width_anim = None;
            let width = self
                .drag_width
                .unwrap_or(target)
                .clamp(ICON_WIDTH, MAX_WIDTH);
            self.rendered_width = Some(width);
            width
        } else {
            let current = self.rendered_width.unwrap_or(target);
            if (current - target).abs() <= 0.01 {
                self.width_anim = None;
                self.rendered_width = Some(target);
                target
            } else {
                let needs_anim = match self.width_anim {
                    Some(anim) => (anim.to - target).abs() > 0.01,
                    None => true,
                };
                if needs_anim {
                    self.width_anim = Some(EaseAnim::new(current, target, now));
                }
                let anim = self.width_anim.expect("width animation ensured");
                let (width, done) = anim.sample(now);
                if done {
                    self.width_anim = None;
                    self.rendered_width = Some(target);
                    target
                } else {
                    self.rendered_width = Some(width);
                    repaint = true;
                    width
                }
            }
        };

        let current_t = self.rendered_t;
        if (current_t - target_t).abs() <= 0.001 {
            self.label_anim = None;
            self.rendered_t = target_t;
        } else {
            let needs_anim = match self.label_anim {
                Some(anim) => (anim.to - target_t).abs() > 0.001,
                None => true,
            };
            if needs_anim {
                self.label_anim = Some(EaseAnim::new(current_t, target_t, now));
            }
            let anim = self.label_anim.expect("label animation ensured");
            let (t, done) = anim.sample(now);
            if done {
                self.label_anim = None;
                self.rendered_t = target_t;
            } else {
                self.rendered_t = t;
                repaint = true;
            }
        }

        if repaint {
            ctx.request_repaint();
        }
        width
    }

    /// Layout hints for a rendered width, using the animation's label/reveal
    /// progress instead of re-deriving it from the width (so the labels and
    /// footer cards move smoothly with the eased rail transition).
    pub fn layout(&self, width: f32) -> SidebarLayout {
        let label_t = self.rendered_t.clamp(0.0, 1.0);
        SidebarLayout {
            width,
            label_t,
            compact: label_t <= 0.001,
        }
    }

    /// Snap the next rendered width to the current target (used after a
    /// screen change so the rail never replays a stale animation).
    pub fn settle(&mut self) {
        let target = self.target_width();
        self.rendered_width = Some(target);
        self.rendered_t = if self.collapsed { 0.0 } else { 1.0 };
        self.width_anim = None;
        self.label_anim = None;
        self.drag_origin = None;
        self.drag_width = None;
    }
}

/// Single-line text galley truncated with an ellipsis (`…`) when it exceeds
/// `max_width`. Shared by both sidebar navigations.
pub fn truncated_galley(
    ui: &egui::Ui,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.fonts_mut(|f| f.layout_job(job))
}

pub fn text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.fonts_mut(|f| {
        f.layout_no_wrap(text.to_string(), font, egui::Color32::WHITE)
            .size()
            .x
    })
}

pub fn clamp_width(width: f32) -> f32 {
    let width = if width.is_finite() {
        width
    } else {
        DEFAULT_WIDTH
    };
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_width_is_clamped_and_missing_uses_default() {
        assert_eq!(
            SidebarState::with_restored_width(None).preferred_width(),
            DEFAULT_WIDTH
        );
        assert_eq!(
            SidebarState::with_restored_width(Some(10)).preferred_width(),
            MIN_WIDTH
        );
        assert_eq!(
            SidebarState::with_restored_width(Some(900)).preferred_width(),
            MAX_WIDTH
        );
    }

    #[test]
    fn dragging_below_threshold_collapses_and_toggle_restores_last_width() {
        let mut state = SidebarState::default();
        state.set_preferred_width(230.0);
        state.begin_drag();
        state.drag_to(-100.0);
        assert!(state.is_collapsed());
        assert_eq!(state.target_width(), ICON_WIDTH);
        assert_eq!(state.preferred_width(), 230.0);
        state.end_drag();

        state.toggle_collapsed();
        assert!(!state.is_collapsed());
        assert_eq!(state.target_width(), 230.0);
    }

    #[test]
    fn dragging_out_of_icon_rail_restores_expanded_width() {
        let mut state = SidebarState::default();
        state.toggle_collapsed();
        state.begin_drag();
        state.drag_to(30.0);
        assert!(state.is_collapsed(), "small pull keeps the icon rail");
        state.drag_to(120.0);
        assert!(!state.is_collapsed());
        assert_eq!(state.target_width(), 184.0);
        state.end_drag();
    }

    #[test]
    fn preferred_width_is_persisted_once_after_a_drag() {
        let mut state = SidebarState::default();
        assert_eq!(state.take_width_to_persist(), None);
        state.begin_drag();
        state.drag_to(24.0);
        state.end_drag();
        assert_eq!(state.take_width_to_persist(), Some(222.0));
        assert_eq!(state.take_width_to_persist(), None);
    }

    #[test]
    fn layout_fades_labels_between_icon_and_min_width() {
        assert_eq!(SidebarLayout::from_width(ICON_WIDTH).label_t, 0.0);
        assert_eq!(SidebarLayout::from_width(MIN_WIDTH).label_t, 1.0);
        assert!(SidebarLayout::from_width(ICON_WIDTH).compact);
        assert!(!SidebarLayout::from_width(DEFAULT_WIDTH).compact);
    }

    #[test]
    fn collapse_and_expand_use_fast_ease_out_cubic_widths() {
        let ctx = egui::Context::default();
        let mut state = SidebarState::default();
        let step = |state: &mut SidebarState, time: f64| -> (f32, f32) {
            let mut width = 0.0;
            let mut label_t = 0.0;
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    width = state.visible_width(ui.ctx(), false);
                    label_t = state.layout(width).label_t;
                },
            );
            output.drop_without_applying_deltas();
            (width, label_t)
        };

        // First frame settles on the expanded default without an animation.
        let (width, label_t) = step(&mut state, 0.0);
        assert_eq!(width, DEFAULT_WIDTH);
        assert_eq!(label_t, 1.0);

        // Collapse: 200 ms ease-out cubic from the last rendered width.
        state.toggle_collapsed();
        let (w_start, t_start) = step(&mut state, 0.10);
        assert_eq!(
            w_start, DEFAULT_WIDTH,
            "animation starts from the old width"
        );
        assert_eq!(t_start, 1.0);
        assert!(
            ctx.requested_repaint_last_pass(),
            "in-flight collapse requests repaints"
        );

        let half = 0.10 + ANIM_SECS as f64 * 0.5;
        let (w_half, t_half) = step(&mut state, half);
        let eased_half = 1.0 - 0.5f32.powi(3);
        let expected_width = DEFAULT_WIDTH + (ICON_WIDTH - DEFAULT_WIDTH) * eased_half;
        assert!(
            (w_half - expected_width).abs() < 0.05,
            "halfway width follows cubic-out ({w_half} vs {expected_width})"
        );
        assert!(
            (t_half - (1.0 - eased_half)).abs() < 0.01,
            "labels retract/fade with the same eased progress ({t_half})"
        );

        let done = 0.10 + ANIM_SECS as f64 + 0.01;
        let (w_done, t_done) = step(&mut state, done);
        assert_eq!(w_done, ICON_WIDTH);
        assert_eq!(t_done, 0.0);
        let (w_idle, t_idle) = step(&mut state, done + 0.5);
        assert_eq!(w_idle, ICON_WIDTH);
        assert_eq!(t_idle, 0.0);
        let (w_idle, t_idle) = step(&mut state, done + 1.0);
        assert_eq!(w_idle, ICON_WIDTH);
        assert_eq!(t_idle, 0.0);
        assert!(
            !ctx.requested_repaint_last_pass(),
            "idle collapsed rail requests no further repaints"
        );

        // Expand animates back to the preferred width with eased labels.
        state.toggle_collapsed();
        let (_, _) = step(&mut state, 1.0);
        let half = 1.0 + ANIM_SECS as f64 * 0.5;
        let (w_half, t_half) = step(&mut state, half);
        let expected_width = ICON_WIDTH + (DEFAULT_WIDTH - ICON_WIDTH) * eased_half;
        assert!(
            (w_half - expected_width).abs() < 0.05,
            "expand follows cubic-out too ({w_half} vs {expected_width})"
        );
        assert!(
            (t_half - eased_half).abs() < 0.01,
            "labels slide out/fade in with the ease ({t_half})"
        );
        let (w_done, t_done) = step(&mut state, 1.0 + ANIM_SECS as f64 + 0.01);
        assert_eq!(w_done, DEFAULT_WIDTH);
        assert_eq!(t_done, 1.0);
        let (_, _) = step(&mut state, 1.0 + ANIM_SECS as f64 + 0.5);
        let (_, _) = step(&mut state, 1.0 + ANIM_SECS as f64 + 1.0);
        assert!(
            !ctx.requested_repaint_last_pass(),
            "settled expanded rail stops requesting repaints"
        );
    }

    #[test]
    fn dragging_below_the_label_threshold_tracks_width_and_keeps_icons_centered() {
        let ctx = egui::Context::default();
        let mut state = SidebarState::default();
        let step = |state: &mut SidebarState, time: f64, dragging: bool| -> (f32, f32) {
            let mut width = 0.0;
            let mut label_t = 0.0;
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    width = state.visible_width(ui.ctx(), dragging);
                    label_t = state.layout(width).label_t;
                },
            );
            output.drop_without_applying_deltas();
            (width, label_t)
        };

        // Settle expanded, then collapse to the icon rail.
        let _ = step(&mut state, 0.0, false);
        state.toggle_collapsed();
        let _ = step(&mut state, 0.0, false);
        let (w, t) = step(&mut state, ANIM_SECS as f64 + 0.01, false);
        assert_eq!(w, ICON_WIDTH);
        assert_eq!(t, 0.0);

        // Pulling within the icon rail widens the rail with the pointer while
        // icons stay centered (label_t stays 0).
        state.begin_drag();
        state.drag_to(40.0);
        let (w, t) = step(&mut state, 0.5, true);
        assert_eq!(w, 104.0, "collapsed width follows the pointer");
        assert_eq!(t, 0.0, "icons remain centered below the reveal threshold");
        assert!(state.is_collapsed());

        // Crossing the reveal threshold starts the button-style ease-out
        // label/icon alignment animation; the width stays pointer-driven.
        state.drag_to(120.0);
        assert!(!state.is_collapsed());
        assert_eq!(state.preferred_width(), 184.0);
        let start = 0.6;
        let (w_start, t_start) = step(&mut state, start, true);
        assert_eq!(w_start, 184.0, "width follows the pointer immediately");
        assert_eq!(t_start, 0.0, "icons start centered and slide left");
        assert!(
            ctx.has_requested_repaint(),
            "in-flight label expand requests repaints"
        );

        // Mid-flight labels follow the same ease-out cubic as the toggle.
        let half = start + ANIM_SECS as f64 * 0.5;
        let eased_half = 1.0 - 0.5f32.powi(3);
        let (w_half, t_half) = step(&mut state, half, true);
        assert_eq!(w_half, 184.0);
        assert!(
            (t_half - eased_half).abs() < 0.01,
            "labels and headers expand with the eased progress ({t_half})"
        );

        // Continuing to drag retargets width live without restarting the
        // label animation.
        state.drag_to(140.0);
        assert_eq!(state.preferred_width(), 204.0);
        let (w_moved, t_moved) = step(&mut state, half, true);
        assert_eq!(w_moved, 204.0, "pointer movement moves the width");
        assert!(
            (t_moved - eased_half).abs() < 0.01,
            "retargeting keeps the animation time/progress ({t_moved})"
        );

        let done = start + ANIM_SECS as f64 + 0.01;
        let (w_done, t_done) = step(&mut state, done, true);
        assert_eq!(w_done, 204.0);
        assert_eq!(t_done, 1.0);

        // Once expanded, further dragging still tracks the pointer directly.
        state.drag_to(160.0);
        let (w_direct, t_direct) = step(&mut state, done + 0.05, true);
        assert_eq!(w_direct, 224.0);
        assert_eq!(t_direct, 1.0);
        state.end_drag();
    }

    #[test]
    fn dragging_below_collapse_threshold_reverses_labels_and_recenters_icons() {
        let ctx = egui::Context::default();
        let mut state = SidebarState::default();
        let step = |state: &mut SidebarState, time: f64, dragging: bool| -> (f32, f32) {
            let mut width = 0.0;
            let mut label_t = 0.0;
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    width = state.visible_width(ui.ctx(), dragging);
                    label_t = state.layout(width).label_t;
                },
            );
            output.drop_without_applying_deltas();
            (width, label_t)
        };

        let _ = step(&mut state, 0.0, false);
        state.begin_drag();
        // Drag left past the collapse threshold: the width follows the pointer
        // while labels retract with the same ease-out curve.
        state.drag_to(-80.0);
        assert!(state.is_collapsed());
        let start = 1.0;
        let (w_start, t_start) = step(&mut state, start, true);
        assert_eq!(w_start, DEFAULT_WIDTH - 80.0, "width follows the pointer");
        assert_eq!(t_start, 1.0);
        assert!(
            ctx.has_requested_repaint(),
            "in-flight label collapse requests repaints"
        );

        let half = start + ANIM_SECS as f64 * 0.5;
        let eased_half = 1.0 - 0.5f32.powi(3);
        let (w_half, t_half) = step(&mut state, half, true);
        assert_eq!(w_half, DEFAULT_WIDTH - 80.0);
        assert!(
            (t_half - (1.0 - eased_half)).abs() < 0.01,
            "labels retract/headers compress with the eased progress ({t_half})"
        );

        let done = start + ANIM_SECS as f64 + 0.01;
        let (w_done, t_done) = step(&mut state, done, true);
        assert_eq!(
            w_done,
            DEFAULT_WIDTH - 80.0,
            "reversed labels, still dragged"
        );
        assert_eq!(t_done, 0.0, "icons re-centered in the collapsed rail");
        state.end_drag();

        // Releasing settles the width smoothly back onto the icon rail.
        let (w, t) = step(&mut state, done + 0.05, false);
        assert_eq!(w, DEFAULT_WIDTH - 80.0, "settle starts from the drag width");
        assert_eq!(t, 0.0);
        let (w_half, _) = step(&mut state, done + 0.05 + ANIM_SECS as f64 * 0.5, false);
        let expected = (DEFAULT_WIDTH - 80.0) + (ICON_WIDTH - (DEFAULT_WIDTH - 80.0)) * eased_half;
        assert!(
            (w_half - expected).abs() < 0.05,
            "release eases back to the icon rail ({w_half} vs {expected})"
        );
        let finish = done + 0.05 + ANIM_SECS as f64 + 0.01;
        let (w_done, t_done) = step(&mut state, finish, false);
        assert_eq!(w_done, ICON_WIDTH);
        assert_eq!(t_done, 0.0);
        let _ = step(&mut state, finish + 0.5, false);
        let _ = step(&mut state, finish + 1.0, false);
        assert!(
            !ctx.requested_repaint_last_pass(),
            "settled collapsed rail stops requesting repaints"
        );
    }

    #[test]
    fn dragging_out_of_icon_rail_animates_like_the_expand_button() {
        let ctx = egui::Context::default();
        let mut state = SidebarState::default();
        let step = |state: &mut SidebarState, time: f64, dragging: bool| -> (f32, f32) {
            let mut width = 0.0;
            let mut label_t = 0.0;
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    width = state.visible_width(ui.ctx(), dragging);
                    label_t = state.layout(width).label_t;
                },
            );
            output.drop_without_applying_deltas();
            (width, label_t)
        };

        let _ = step(&mut state, 0.0, false);
        state.toggle_collapsed();
        let _ = step(&mut state, 0.0, false);
        let _ = step(&mut state, ANIM_SECS as f64 + 0.01, false);

        // Crossing the reveal threshold animates labels with the same ease-out
        // cubic as the top-left button while width tracks the pointer.
        state.begin_drag();
        state.drag_to(120.0);
        let start = 0.4;
        let _ = step(&mut state, start, true);
        state.end_drag();
        let (w, t) = step(&mut state, start + ANIM_SECS as f64 * 0.5, false);
        let eased = 1.0 - 0.5f32.powi(3);
        assert_eq!(w, 184.0, "released drag holds the pointer-derived width");
        assert!(
            (t - eased).abs() < 0.01,
            "released drag keeps animating labels smoothly ({t} vs {eased})"
        );
        // Settled width target is the preferred width dragged to.
        state.set_preferred_width(184.0);
        let (w, t) = step(&mut state, start + ANIM_SECS as f64 + 0.01, false);
        assert_eq!(w, 184.0);
        assert_eq!(t, 1.0);
    }
}
