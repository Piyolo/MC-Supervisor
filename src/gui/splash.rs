//! Borderless startup splash.
//!
//! The root viewport starts as a 320×320 transparent frameless card centered
//! on screen. A short monochrome timeline draws two complete, closed 4×4
//! rounded-block rings (12 tiles each, tilted like `assets/logo.svg`),
//! slightly separated along the tilted grid axis while individual tiles
//! flicker randomly between dark and white. The flicker slows as both frames
//! ease together, interlock into the exact MC-Supervisor logo silhouette and
//! snap to solid white, while a thin progress bar and status caption play
//! underneath. Real startup (`Config::load`, workspace open/scan, worker
//! spawn, Java scan dispatch) runs on a background thread; once it is ready
//! the splash fades and the same native window is resized/centered into the
//! main frameless window.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2,
};

use super::app::App;
use super::theme;
use crate::Config;

// -- Window & palette -------------------------------------------------------
pub const WINDOW_SIZE: f32 = 320.0;
pub const CORNER_RADIUS: u8 = 16;
/// Main window size after the handoff.
pub const MAIN_SIZE: Vec2 = vec2(1100.0, 720.0);
pub const MAIN_MIN_SIZE: Vec2 = vec2(920.0, 600.0);

pub const BG: Color32 = Color32::from_rgb(0x0D, 0x11, 0x17);
/// Track behind the thin progress bar.
pub const TRACK: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
pub const WHITE: Color32 = Color32::WHITE;
/// Dark state of a flickering tile (neutral gray, still visible against BG so
/// both closed rings read as complete squares from frame 1).
pub const TILE_DARK: Color32 = Color32::from_gray(0x26);
/// Muted status caption.
pub const STATUS: Color32 = Color32::from_gray(165);

// -- Timeline (seconds) -----------------------------------------------------
/// Fast random tile flicker while the frames sit slightly apart.
pub const FLICKER_FAST_END: f32 = 0.3;
/// Both frames start sliding together along the tilted grid axis; the flicker
/// rate ramps down across the same window.
pub const SLIDE_START: f32 = 0.3;
/// Frames are fully interlocked and every tile has snapped to pure white.
pub const LOCK_END: f32 = 1.5;
/// Flicker freezes and every tile blends to pure white ("snap & lock").
pub const SNAP_START: f32 = 1.35;
/// The left frame's edge tiles that land in the right frame's opening fade
/// out over the end of the slide.
pub const VANISH_START: f32 = 1.15;
/// Hold on the solid white logo, then fade out into the main window.
pub const HOLD_END: f32 = 2.2;
pub const FADE_DURATION: f32 = 0.3;
/// Caption fades in right away; the bar fades in during the slide.
pub const CAPTION_FADE: f32 = 0.25;
pub const BAR_FADE_START: f32 = 0.8;
pub const BAR_FADE: f32 = 0.15;
/// Caption steps: initializing... → loading workspace → opening mc supervisor.
pub const LABEL_STEP_WORKSPACE: f32 = 1.0;
pub const LABEL_STEP_OPENING: f32 = 1.8;
/// Progress keyframes: 0% at BAR_FADE_START, 25% at 1.0 s, 80% at 2.0 s,
/// 100% at HOLD_END.
const BAR_STEP_ONE: f32 = 1.0;
const BAR_STEP_TWO: f32 = 2.0;

/// Per-tile flicker toggle rate: fast while separated, ramping down toward
/// the lock.
const FLICKER_RATE_FAST: f32 = 16.0;
const FLICKER_RATE_SLOW: f32 = 3.2;

/// Gap between the two frame centroids at the start: slightly separated along
/// the tilted grid axis, both rings fully closed.
pub const GAP_START: f32 = 68.0;

// -- Layout -----------------------------------------------------------------
const LOGO_BOX: f32 = 170.0;
const LOGO_CENTER_Y: f32 = 148.0;
const BAR_WIDTH: f32 = 268.0;
const BAR_HEIGHT: f32 = 2.0;
const BAR_TOP: f32 = 274.0;
const BAR_RADIUS: u8 = 1;
const LABEL_Y: f32 = 295.0;
const LABEL_FONT: f32 = 13.5;

// -- Logo tile geometry (mirrors assets/logo.svg) ---------------------------
const SVG_SIZE: f32 = 512.0;
const TILE_SIZE: f32 = 55.5;
const TILE_RADIUS: f32 = 15.5;
const GRID_STEP: f32 = 58.5;
const GRID_X0: f32 = 82.0;
const GRID_Y0: f32 = 345.25; // row 0 sits at the bottom
const ROTATION_DEG: f32 = -30.0;

/// Left/bottom-left frame: a complete closed 4×4 ring, cols 0–3 × rows 0–3.
const FRAME_L: [(u8, u8); 12] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (3, 1),
    (3, 2),
    (3, 3),
    (2, 3),
    (1, 3),
    (0, 3),
    (0, 2),
    (0, 1),
];
/// Right/top-right frame: a complete closed 4×4 ring, cols 2–5 × rows 1–4.
const FRAME_R: [(u8, u8); 12] = [
    (2, 1),
    (3, 1),
    (4, 1),
    (5, 1),
    (5, 2),
    (5, 3),
    (5, 4),
    (4, 4),
    (3, 4),
    (2, 4),
    (2, 3),
    (2, 2),
];
/// Left-frame edge tiles that sit inside the right frame's hollow centre once
/// locked; they fade out during the slide so the final silhouette is exactly
/// `logo.svg` (20 tiles: the two closed frames minus these two).
const VANISH_TILES: [(u8, u8); 2] = [(3, 2), (3, 3)];

// -- Timeline math ----------------------------------------------------------

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Gap between the two frames at `elapsed` seconds: held slightly apart while
/// the tiles flicker, then eased smoothly shut along the tilted grid axis.
pub fn separation(elapsed: f32) -> f32 {
    if elapsed <= SLIDE_START {
        GAP_START
    } else if elapsed < LOCK_END {
        let k = ease_out_cubic((elapsed - SLIDE_START) / (LOCK_END - SLIDE_START));
        GAP_START * (1.0 - k)
    } else {
        0.0
    }
}

/// Number of flicker ticks elapsed by `elapsed`: a constant fast rate while
/// the frames are apart, then the rate ramps linearly down toward `LOCK_END`.
pub fn flicker_ticks(elapsed: f32) -> f32 {
    let t = elapsed.clamp(0.0, LOCK_END);
    if t <= SLIDE_START {
        return t * FLICKER_RATE_FAST;
    }
    let dt = t - SLIDE_START;
    let slope = (FLICKER_RATE_SLOW - FLICKER_RATE_FAST) / (LOCK_END - SLIDE_START);
    SLIDE_START * FLICKER_RATE_FAST + FLICKER_RATE_FAST * dt + 0.5 * slope * dt * dt
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Deterministic random flicker for one small tile: every tile has its own
/// phase and hashes its tick number, so tiles toggle dark/white independently
/// and the toggling slows down as [`flicker_ticks`] decelerates. The state is
/// frozen at `SNAP_START` so the final snap to white is monotone.
pub fn tile_is_lit(id: u8, elapsed: f32) -> bool {
    let seed = splitmix64(id as u64 ^ 0xA5A5_5A5A_1234_0000);
    let phase = (seed & 0x3FF) as f32 / 1024.0;
    let tick = (flicker_ticks(elapsed.min(SNAP_START)) + phase).floor() as u64;
    splitmix64(seed ^ tick.wrapping_mul(0xD1B5_4A32_D192_ED03)) & 1 == 0
}

/// 0 → 1 while the frozen flicker states blend to pure white ("snap & lock").
pub fn snap_blend(elapsed: f32) -> f32 {
    smoothstep((elapsed - SNAP_START) / (LOCK_END - SNAP_START))
}

/// Opacity of the left frame's edge tiles that end up inside the right
/// frame's hollow centre: they flicker with the rest while the frames are
/// closed rings, then fade out as the frames interlock so the final
/// silhouette is exactly `logo.svg`.
pub fn vanish_alpha(elapsed: f32) -> f32 {
    1.0 - smoothstep((elapsed - VANISH_START) / (LOCK_END - VANISH_START))
}

/// Caption fade-in (it shows from the very start, unlike the bar).
pub fn caption_alpha(elapsed: f32) -> f32 {
    ease_out_cubic(elapsed / CAPTION_FADE)
}

/// Progress-bar fade-in once the loops start interlocking.
pub fn bar_alpha(elapsed: f32) -> f32 {
    ease_out_cubic((elapsed - BAR_FADE_START) / BAR_FADE)
}

/// Progress-bar fill 0..1; capped at 90% until startup actually finishes.
pub fn bar_progress(elapsed: f32, ready: bool) -> f32 {
    let base = if elapsed <= BAR_STEP_ONE {
        (elapsed - BAR_FADE_START) / (BAR_STEP_ONE - BAR_FADE_START) * 0.25
    } else if elapsed <= BAR_STEP_TWO {
        0.25 + (elapsed - BAR_STEP_ONE) / (BAR_STEP_TWO - BAR_STEP_ONE) * 0.55
    } else {
        0.80 + (elapsed - BAR_STEP_TWO) / (HOLD_END - BAR_STEP_TWO) * 0.20
    };
    let base = base.clamp(0.0, 1.0);
    if ready {
        base
    } else {
        base * 0.9
    }
}

/// Fade-out progress 0..1 once the handoff began at `started`.
pub fn handoff_progress(elapsed: f32, started: f32) -> f32 {
    ((elapsed - started) / FADE_DURATION).clamp(0.0, 1.0)
}

/// Which real startup phase the background thread is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitStage {
    /// Loading `supervisor.toml` and app settings.
    Initializing,
    /// Opening the workspace registry, scanning servers, spawning the worker.
    Workspace,
    /// Startup finished; the main app is built and waiting for the handoff.
    Ready,
}

/// Caption shown under the logo, advancing with the splash timeline.
pub fn status_label(elapsed: f32) -> &'static str {
    if elapsed < LABEL_STEP_WORKSPACE {
        "initializing..."
    } else if elapsed < LABEL_STEP_OPENING {
        "loading workspace"
    } else {
        "opening mc supervisor"
    }
}

// -- Logo geometry ----------------------------------------------------------

fn tile_origin(col: u8, row: u8) -> Pos2 {
    pos2(
        GRID_X0 + GRID_STEP * col as f32,
        GRID_Y0 - GRID_STEP * row as f32,
    )
}

/// Rounded-rect outline (closed, clockwise) in SVG coordinates.
fn tile_outline(col: u8, row: u8) -> Vec<Pos2> {
    let o = tile_origin(col, row);
    let (x, y, w, h, r) = (o.x, o.y, TILE_SIZE, TILE_SIZE, TILE_RADIUS);
    const STEPS: usize = 8;
    let corners = [
        (pos2(x + r, y + r), std::f32::consts::PI),
        (pos2(x + w - r, y + r), 1.5 * std::f32::consts::PI),
        (pos2(x + w - r, y + h - r), 0.0),
        (pos2(x + r, y + h - r), std::f32::consts::FRAC_PI_2),
    ];
    let mut pts = Vec::with_capacity(corners.len() * (STEPS + 1));
    for (center, start) in corners {
        for i in 0..=STEPS {
            let a = start + std::f32::consts::FRAC_PI_2 * (i as f32 / STEPS as f32);
            pts.push(pos2(center.x + r * a.cos(), center.y + r * a.sin()));
        }
    }
    pts
}

fn rotate_scale(v: Vec2, scale: f32) -> Vec2 {
    let (sin, cos) = ROTATION_DEG.to_radians().sin_cos();
    vec2((v.x * cos - v.y * sin) * scale, (v.x * sin + v.y * cos) * scale)
}

fn svg_to_screen(p: Pos2, center: Pos2, scale: f32, offset: Vec2) -> Pos2 {
    let local = rotate_scale(vec2(p.x - SVG_SIZE * 0.5, p.y - SVG_SIZE * 0.5), scale);
    center + local + offset
}

/// Screen-space unit vector along the tilted grid axis pointing from the left
/// frame's locked centre towards the right frame's (grid step +2 cols, +1 row).
/// Both frames slide along this axis so their edges stay parallel.
fn half_axis(scale: f32) -> Vec2 {
    let centroid = |tiles: &[(u8, u8)]| -> Vec2 {
        tiles.iter().fold(Vec2::ZERO, |acc, &(col, row)| {
            let o = tile_origin(col, row);
            let mid = vec2(o.x + TILE_SIZE * 0.5, o.y + TILE_SIZE * 0.5)
                - vec2(SVG_SIZE * 0.5, SVG_SIZE * 0.5);
            acc + rotate_scale(mid, scale)
        }) / tiles.len() as f32
    };
    (centroid(&FRAME_R) - centroid(&FRAME_L)).normalized()
}

struct LogoLayout {
    center: Pos2,
    scale: f32,
    offset_a: Vec2,
    offset_b: Vec2,
}

fn logo_layout(rect: Rect, elapsed: f32) -> LogoLayout {
    let center = pos2(rect.center().x, rect.top() + LOGO_CENTER_Y);
    let scale = LOGO_BOX / SVG_SIZE;
    let axis = half_axis(scale);
    let half = separation(elapsed) * 0.5;
    LogoLayout {
        center,
        scale,
        offset_a: -axis * half,
        offset_b: axis * half,
    }
}

// -- Frame tiles ------------------------------------------------------------

fn is_vanish(col: u8, row: u8) -> bool {
    VANISH_TILES.contains(&(col, row))
}

fn is_shared(col: u8, row: u8) -> bool {
    FRAME_R.contains(&(col, row))
}

/// The 20 locked cells of the final logo: both closed frames overlapped,
/// minus the left edge tiles that vanish inside the right frame's opening.
pub fn logo_tiles() -> Vec<(u8, u8)> {
    let mut cells: Vec<(u8, u8)> = FRAME_L
        .iter()
        .chain(FRAME_R.iter())
        .copied()
        .filter(|&(c, r)| !is_vanish(c, r))
        .collect();
    cells.sort_unstable();
    cells.dedup();
    cells
}

// -- Painting ---------------------------------------------------------------

/// Rounded dark card pushed flush to the window edges, with NO inner border
/// stroke: the viewport is transparent outside the 16 px corners, so this
/// fill is the window's only edge and cannot double up against the native
/// frame. (DWM's own rounding/border are turned off for the splash; see
/// `cloak::set_splash_chrome`.)
pub fn paint_card(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(CORNER_RADIUS), BG);
}

fn paint_tile(
    painter: &Painter,
    layout: &LogoLayout,
    col: u8,
    row: u8,
    offset: Vec2,
    fill: Color32,
) {
    let pts: Vec<Pos2> = tile_outline(col, row)
        .into_iter()
        .map(|p| svg_to_screen(p, layout.center, layout.scale, offset))
        .collect();
    painter.add(Shape::convex_polygon(pts, fill, Stroke::NONE));
}

fn paint_logo(painter: &Painter, rect: Rect, elapsed: f32, content: f32) {
    let layout = logo_layout(rect, elapsed);
    // Once locked the frames coincide; shared tiles are painted once (by the
    // right frame) so no block is ever drawn twice at the same spot.
    let locked = separation(elapsed) == 0.0;
    let snap = if locked { 1.0 } else { snap_blend(elapsed) };
    let vanish = vanish_alpha(elapsed);
    let tile_color = |id: u8| -> Color32 {
        if locked {
            WHITE
        } else {
            let base = if tile_is_lit(id, elapsed) { WHITE } else { TILE_DARK };
            base.lerp_to_gamma(WHITE, snap)
        }
    };
    for (i, &(col, row)) in FRAME_L.iter().enumerate() {
        if locked && is_shared(col, row) {
            continue;
        }
        let alpha = (if is_vanish(col, row) { vanish } else { 1.0 }) * content;
        if alpha <= 0.001 {
            continue;
        }
        paint_tile(
            painter,
            &layout,
            col,
            row,
            layout.offset_a,
            BG.lerp_to_gamma(tile_color(i as u8), alpha),
        );
    }
    for (i, &(col, row)) in FRAME_R.iter().enumerate() {
        let id = (FRAME_L.len() + i) as u8;
        paint_tile(
            painter,
            &layout,
            col,
            row,
            layout.offset_b,
            BG.lerp_to_gamma(tile_color(id), content),
        );
    }
}

/// Paint one splash frame. `handoff` runs 0..1 across the quick fade-out.
pub fn paint_splash(painter: &Painter, rect: Rect, elapsed: f32, stage: InitStage, handoff: f32) {
    paint_card(painter, rect);
    let content = 1.0 - smoothstep(handoff);
    if content <= 0.001 {
        return;
    }
    paint_logo(painter, rect, elapsed, content);

    let center_x = rect.center().x;
    let bar_t = bar_alpha(elapsed) * content;
    if bar_t > 0.001 {
        let track_rect = Rect::from_min_size(
            pos2(center_x - BAR_WIDTH * 0.5, rect.top() + BAR_TOP),
            vec2(BAR_WIDTH, BAR_HEIGHT),
        );
        painter.rect_filled(
            track_rect,
            CornerRadius::same(BAR_RADIUS),
            BG.lerp_to_gamma(TRACK, bar_t),
        );
        let progress = bar_progress(elapsed, stage == InitStage::Ready);
        if progress > 0.0 {
            let fill_rect =
                Rect::from_min_size(track_rect.min, vec2(BAR_WIDTH * progress, BAR_HEIGHT));
            painter.rect_filled(
                fill_rect,
                CornerRadius::same(BAR_RADIUS),
                BG.lerp_to_gamma(WHITE, bar_t),
            );
        }
    }

    let label_t = caption_alpha(elapsed) * content;
    if label_t > 0.001 {
        painter.text(
            pos2(center_x, rect.top() + LABEL_Y),
            Align2::CENTER_CENTER,
            status_label(elapsed),
            FontId::proportional(LABEL_FONT),
            BG.lerp_to_gamma(STATUS, label_t),
        );
    }
}

// -- Background startup -----------------------------------------------------

enum InitMsg {
    Stage(InitStage),
    Done(Result<App, String>),
}

/// Run real startup off the UI thread: load `supervisor.toml`, then build the
/// main app (which opens/scans the workspace, spawns the worker and queues
/// the startup Java scan). Stage updates and the final result wake the UI.
fn spawn_init(ctx: egui::Context) -> mpsc::Receiver<InitMsg> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("mc-supervisor-init".to_string())
        .spawn(move || {
            let _ = tx.send(InitMsg::Stage(InitStage::Initializing));
            ctx.request_repaint();
            let result = match Config::load(None) {
                Ok(cfg) => {
                    let _ = tx.send(InitMsg::Stage(InitStage::Workspace));
                    ctx.request_repaint();
                    Ok(App::build(cfg, ctx.clone()))
                }
                Err(err) => Err(format!("Could not load supervisor.toml:\n\n{err:#}")),
            };
            let _ = tx.send(InitMsg::Done(result));
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let (failed_tx, failed_rx) = mpsc::channel();
        let _ = failed_tx.send(InitMsg::Done(Err(
            "Could not start the initialization thread.".to_string(),
        )));
        return failed_rx;
    }
    rx
}

// -- eframe host ------------------------------------------------------------

/// eframe shows the window just before its first `swap_buffers`, so Windows
/// can composite one unstyled white frame before the splash arrives. Cloaking
/// the HWND through DWM until the first frame has been swapped hides that.
/// While the splash is up, DWM's own corner rounding and native border are
/// also disabled so the egui-painted rounded card is the window's only edge;
/// the system defaults are restored at handoff for the main window.
#[cfg(target_os = "windows")]
mod cloak {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_DEFAULT,
        DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };

    fn hwnd<W: HasWindowHandle>(window: &W) -> Option<*mut core::ffi::c_void> {
        let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw())
        else {
            return None;
        };
        Some(handle.hwnd.get() as _)
    }

    pub fn set<W: HasWindowHandle>(window: &W, cloaked: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let value: i32 = i32::from(cloaked);
        // SAFETY: `hwnd` is a live top-level HWND owned by our process and
        // `value` is a BOOL as DWMWA_CLOAK expects.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK as u32,
                (&raw const value).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    /// Splash: don't round and draw no native border (the egui 16 px card is
    /// the only edge). Main window: restore the system defaults.
    pub fn set_splash_chrome<W: HasWindowHandle>(window: &W, splash: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let corner: i32 = if splash { DWMWCP_DONOTROUND } else { 0 };
        let border: u32 = if splash { DWMWA_COLOR_NONE } else { DWMWA_COLOR_DEFAULT };
        // SAFETY: `hwnd` is a live top-level HWND owned by our process; the
        // values match the documented attribute sizes (corner preference i32,
        // border COLORREF u32).
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&raw const corner).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&raw const border).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

/// Viewport for the splash: 320×320, frameless, non-resizable, transparent
/// (for the rounded corners), centered by `NativeOptions::centered`.
pub fn viewport_builder() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_inner_size([WINDOW_SIZE, WINDOW_SIZE])
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_title("MC-Supervisor")
}

pub struct SplashApp {
    ctx: egui::Context,
    started: Option<Instant>,
    init_rx: mpsc::Receiver<InitMsg>,
    stage: InitStage,
    main: Option<App>,
    handoff_started: Option<f32>,
    switching: Option<Instant>,
    handed_off: bool,
    cloak_applied: bool,
    cloak_lifted: bool,
    chrome_restored: bool,
}

impl SplashApp {
    pub fn new(ctx: egui::Context) -> Self {
        let init_rx = spawn_init(ctx.clone());
        Self {
            ctx,
            started: None,
            init_rx,
            stage: InitStage::Initializing,
            main: None,
            handoff_started: None,
            switching: None,
            handed_off: false,
            cloak_applied: false,
            cloak_lifted: false,
            chrome_restored: false,
        }
    }

    /// Cloak before eframe's first show; lift the cloak on the next pass so the
    /// reveal shows the already-swapped splash frame instead of a blank surface.
    /// DWM's corner rounding/border are off while the splash is up and come
    /// back once the main window has taken over.
    fn sync_cloak(&mut self, frame: &eframe::Frame) {
        #[cfg(target_os = "windows")]
        {
            let Some(window) = frame.winit_window() else {
                return;
            };
            if !self.cloak_lifted {
                if self.cloak_applied {
                    cloak::set(&**window, false);
                    self.cloak_lifted = true;
                } else {
                    cloak::set(&**window, true);
                    cloak::set_splash_chrome(&**window, true);
                    self.cloak_applied = true;
                    self.ctx.request_repaint();
                }
            }
            if self.handed_off && !self.chrome_restored {
                cloak::set_splash_chrome(&**window, false);
                self.chrome_restored = true;
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = frame;
            self.cloak_lifted = true;
            self.chrome_restored = true;
        }
    }

    fn poll_init(&mut self) {
        loop {
            match self.init_rx.try_recv() {
                Ok(InitMsg::Stage(stage)) => self.stage = stage,
                Ok(InitMsg::Done(Ok(app))) => {
                    self.main = Some(app);
                    self.stage = InitStage::Ready;
                }
                Ok(InitMsg::Done(Err(message))) => fatal_error(message),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.main.is_none() {
                        fatal_error("Startup stopped unexpectedly.".to_string());
                    }
                    break;
                }
            }
        }
    }

    /// Resize and recenter the splash window to the main window's geometry.
    fn begin_switch(&mut self, rect: Rect) {
        let target = main_target_size(&self.ctx);
        // The splash is centered on its monitor; reuse its center so the main
        // window lands centered on the same monitor.
        let outer = self.ctx.input(|i| i.viewport().outer_rect);
        let center = outer.map(|r| r.center()).unwrap_or_else(|| {
            let mon = self
                .ctx
                .input(|i| i.viewport().monitor_size)
                .unwrap_or(vec2(1920.0, 1080.0));
            let origin = rect.min - vec2((mon.x - rect.width()) * 0.5, (mon.y - rect.height()) * 0.5);
            pos2(origin.x + mon.x * 0.5, origin.y + mon.y * 0.5)
        });
        let pos = pos2(center.x - target.x * 0.5, center.y - target.y * 0.5);
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        self.switching = Some(Instant::now());
    }
}

/// Main window size clamped to the current monitor so it always fits.
fn main_target_size(ctx: &egui::Context) -> Vec2 {
    let monitor = ctx.input(|i| i.viewport().monitor_size);
    match monitor {
        Some(m) if m.x > 0.0 && m.y > 0.0 => vec2(
            MAIN_SIZE.x
                .min(m.x - 32.0)
                .max(MAIN_MIN_SIZE.x.min(m.x)),
            MAIN_SIZE.y
                .min(m.y - 48.0)
                .max(MAIN_MIN_SIZE.y.min(m.y)),
        ),
        _ => MAIN_SIZE,
    }
}

fn fatal_error(description: String) -> ! {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("MC-Supervisor")
        .set_description(description)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    std::process::exit(1);
}

impl eframe::App for SplashApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.handed_off {
            theme::SHELL.to_normalized_gamma_f32()
        } else {
            // Transparent behind the rounded corners.
            [0.0, 0.0, 0.0, 0.0]
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.sync_cloak(frame);
        if self.handed_off {
            if let Some(main) = self.main.as_mut() {
                eframe::App::ui(main, ui, frame);
            }
            return;
        }

        let ctx = ui.ctx().clone();
        self.poll_init();
        let started = *self.started.get_or_insert_with(Instant::now);
        let elapsed = started.elapsed().as_secs_f32();
        let rect = ui.max_rect();

        // Waiting for the OS to apply the main-window size: hold the plain
        // card so the main UI never renders inside the tiny splash viewport.
        if let Some(switching_since) = self.switching {
            let target = main_target_size(&ctx);
            let current = rect.size();
            let resized =
                (current.x - target.x).abs() < 1.0 && (current.y - target.y).abs() < 1.0;
            if resized || switching_since.elapsed() > Duration::from_millis(300) {
                self.switching = None;
                self.handed_off = true;
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(MAIN_MIN_SIZE));
                if let Some(main) = self.main.as_mut() {
                    eframe::App::ui(main, ui, frame);
                }
                return;
            }
            paint_card(ui.painter(), rect);
            ctx.request_repaint();
            return;
        }

        if self.main.is_some() && elapsed >= HOLD_END && self.handoff_started.is_none() {
            self.handoff_started = Some(elapsed);
        }
        let handoff = self
            .handoff_started
            .map(|h| handoff_progress(elapsed, h))
            .unwrap_or(0.0);
        paint_splash(ui.painter(), rect, elapsed, self.stage, handoff);

        if handoff >= 1.0 {
            self.begin_switch(rect);
        }
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::StrokeKind;

    fn render(elapsed: f32, stage: InitStage, handoff: f32) -> egui::FullOutput {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(WINDOW_SIZE, WINDOW_SIZE));
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                assert!((ui.max_rect().width() - WINDOW_SIZE).abs() < 0.5);
                paint_splash(ui.painter(), ui.max_rect(), elapsed, stage, handoff);
            },
        )
    }

    struct Painted {
        polygons: Vec<(Vec<Pos2>, Color32)>,
        rects: Vec<(Rect, u8, Color32, Option<(Color32, f32)>)>,
        texts: Vec<(String, Color32)>,
    }

    impl Painted {
        fn collect(output: &egui::FullOutput) -> Self {
            fn walk(shape: &egui::Shape, out: &mut Painted) {
                match shape {
                    egui::Shape::Path(p) => out.polygons.push((p.points.clone(), p.fill)),
                    egui::Shape::Rect(r) => out.rects.push((
                        r.rect,
                        r.corner_radius.nw,
                        r.fill,
                        (r.stroke_kind == StrokeKind::Inside && r.stroke.width > 0.0)
                            .then_some((r.stroke.color, r.stroke.width)),
                    )),
                    egui::Shape::Text(t) => {
                        out.texts.push((t.galley.text().to_string(), t.fallback_color))
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            let mut out = Painted {
                polygons: Vec::new(),
                rects: Vec::new(),
                texts: Vec::new(),
            };
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut out);
            }
            out
        }
    }

    fn painted_at(elapsed: f32, stage: InitStage, handoff: f32) -> Painted {
        let out = render(elapsed, stage, handoff);
        let scene = Painted::collect(&out);
        out.drop_without_applying_deltas();
        scene
    }

    #[test]
    fn ease_out_cubic_is_fast_starting_and_reaches_both_ends() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!(ease_out_cubic(0.25) > 0.25, "ease-out front-loads motion");
        assert!(ease_out_cubic(0.5) > 0.5);
        let mut prev = 0.0;
        for i in 0..=20 {
            let v = ease_out_cubic(i as f32 / 20.0);
            assert!(v >= prev, "monotonic");
            prev = v;
        }
    }

    #[test]
    fn timeline_flickers_slides_snaps_and_fades_in_order() {
        // Frames sit slightly apart, then slide smoothly shut along the axis.
        assert_eq!(separation(0.0), GAP_START);
        assert_eq!(separation(FLICKER_FAST_END), GAP_START);
        let mut prev = GAP_START;
        for i in 0..=120 {
            let t = SLIDE_START + i as f32 * 0.01;
            let v = separation(t);
            assert!(v <= prev + 1e-5, "separation never grows (at {t})");
            prev = v;
        }
        assert!(separation(1.0) > 0.0, "still sliding at 1.0 s");
        assert_eq!(separation(LOCK_END), 0.0);
        assert_eq!(separation(2.4), 0.0);

        // Flicker ticks: constant fast rate while apart, then the rate ramps
        // down monotonically toward the lock and freezes there.
        assert_eq!(flicker_ticks(0.0), 0.0);
        let speed = |a: f32, b: f32| (flicker_ticks(b) - flicker_ticks(a)) / (b - a);
        let early = speed(0.0, FLICKER_FAST_END);
        assert!((early - FLICKER_RATE_FAST).abs() < 1e-3);
        let mut prev_speed = early;
        for i in 0..10 {
            let a = SLIDE_START + i as f32 * 0.12;
            let s = speed(a, a + 0.12);
            assert!(s <= prev_speed + 1e-3, "flicker slows down monotonically (at {a})");
            prev_speed = s;
        }
        assert!(prev_speed < early * 0.5, "flicker is much slower before the lock");
        assert_eq!(flicker_ticks(LOCK_END), flicker_ticks(2.0), "ticks freeze after lock");

        // Individual tiles flicker independently and deterministically between
        // dark and white; the fast phase flips far more than the slow phase.
        let lit = |id: u8, t: f32| tile_is_lit(id, t);
        for id in 0..24u8 {
            assert_eq!(lit(id, 0.1), lit(id, 0.1), "deterministic");
            assert_eq!(lit(id, 1.4), lit(id, SNAP_START), "flicker freezes at snap start");
            assert_eq!(lit(id, 1.5), lit(id, SNAP_START));
        }
        let flips = |id: u8, a: f32, b: f32| -> u32 {
            let mut n = 0;
            let mut last = lit(id, a);
            let mut t = a;
            while t < b {
                t += 0.005;
                let cur = lit(id, t);
                if cur != last {
                    n += 1;
                    last = cur;
                }
            }
            n
        };
        let fast_flips: u32 = (0..24u8).map(|id| flips(id, 0.0, FLICKER_FAST_END)).sum();
        let slow_flips: u32 = (0..24u8).map(|id| flips(id, 1.2, LOCK_END)).sum();
        assert!(fast_flips >= 24, "tiles flicker rapidly in the fast phase");
        assert!(
            fast_flips > slow_flips * 2,
            "flicker slows down ({fast_flips} fast flips vs {slow_flips} slow flips)"
        );
        let start_lit = (0..24u8).filter(|&id| lit(id, 0.0)).count();
        assert!(
            start_lit > 0 && start_lit < 24,
            "random mix of white and dark tiles at t=0 ({start_lit} lit)"
        );

        // Snap: frozen states blend to pure white by LOCK_END and hold.
        assert_eq!(snap_blend(0.0), 0.0);
        assert_eq!(snap_blend(SNAP_START), 0.0);
        assert_eq!(snap_blend(LOCK_END), 1.0);
        assert_eq!(snap_blend(HOLD_END), 1.0);

        // Edge tiles that vanish into the right frame's opening fade out as
        // the frames interlock.
        assert_eq!(vanish_alpha(0.0), 1.0);
        assert_eq!(vanish_alpha(VANISH_START), 1.0);
        assert_eq!(vanish_alpha(LOCK_END), 0.0);
        assert!(vanish_alpha(1.3) > 0.0 && vanish_alpha(1.3) < 1.0);

        // Caption fades in from the start; the bar fades in during the slide.
        assert_eq!(caption_alpha(0.0), 0.0);
        assert_eq!(caption_alpha(CAPTION_FADE), 1.0);
        assert_eq!(bar_alpha(0.5), 0.0);
        assert_eq!(bar_alpha(BAR_FADE_START), 0.0);
        assert_eq!(bar_alpha(BAR_FADE_START + BAR_FADE), 1.0);

        // Progress keyframes: 25% at 1.0 s, 80% at 2.0 s, full by 2.2 s.
        assert_eq!(bar_progress(0.5, true), 0.0);
        assert!((bar_progress(1.0, true) - 0.25).abs() < 1e-4);
        assert!((bar_progress(2.0, true) - 0.80).abs() < 1e-4);
        assert!((bar_progress(HOLD_END, true) - 1.0).abs() < 1e-4);
        assert!(bar_progress(HOLD_END, false) < 0.95, "slow init caps at 90%");

        // Handoff fades 1 -> 0 over 0.3 s (2.2 s -> 2.5 s total).
        let started = HOLD_END;
        assert_eq!(handoff_progress(started, started), 0.0);
        assert!((handoff_progress(started + FADE_DURATION * 0.5, started) - 0.5).abs() < 1e-4);
        assert!((handoff_progress(started + FADE_DURATION, started) - 1.0).abs() < 1e-4);
        assert!((HOLD_END + FADE_DURATION - 2.5).abs() < 1e-4);
    }

    #[test]
    fn status_labels_follow_the_timeline() {
        assert_eq!(status_label(0.0), "initializing...");
        assert_eq!(status_label(0.99), "initializing...");
        assert_eq!(status_label(1.0), "loading workspace");
        assert_eq!(status_label(1.79), "loading workspace");
        assert_eq!(status_label(1.8), "opening mc supervisor");
        assert_eq!(status_label(2.4), "opening mc supervisor");
    }

    fn svg_rects() -> Vec<(f32, f32, f32, f32, f32)> {
        let svg = include_str!("../../assets/logo.svg");
        svg.lines()
            .filter(|line| line.trim_start().starts_with("<rect"))
            .map(|line| {
                let body = line
                    .trim()
                    .trim_start_matches("<rect")
                    .trim_end_matches("/>");
                let attr = |key: &str| -> f32 {
                    body.split_whitespace()
                        .find_map(|tok| tok.strip_prefix(key)?.strip_prefix("=\""))
                        .and_then(|v| v.strip_suffix('"'))
                        .unwrap_or_else(|| panic!("missing {key} in {line}"))
                        .parse()
                        .unwrap()
                };
                (
                    attr("x"),
                    attr("y"),
                    attr("width"),
                    attr("height"),
                    attr("rx"),
                )
            })
            .collect()
    }

    #[test]
    fn frames_are_closed_4x4_rings_that_overlap_into_the_svg_logo() {
        // Each frame is a complete closed ring: 12 perimeter tiles of its own
        // 4×4 box, with its inner 2×2 hollow empty and every tile having
        // exactly two orthogonal neighbours inside the same frame.
        let check_ring = |frame: &[(u8, u8)], c0: u8, r0: u8| {
            let set: std::collections::HashSet<(u8, u8)> = frame.iter().copied().collect();
            assert_eq!(frame.len(), 12, "4x4 ring has twelve tiles");
            assert_eq!(set.len(), 12);
            for &(c, r) in frame {
                assert!((c0..c0 + 4).contains(&c) && (r0..r0 + 4).contains(&r));
                let on_edge = c == c0 || c == c0 + 3 || r == r0 || r == r0 + 3;
                assert!(on_edge, "({c},{r}) sits on the box perimeter");
                let neighbours = [(c.wrapping_sub(1), r), (c + 1, r), (c, r.wrapping_sub(1)), (c, r + 1)]
                    .iter()
                    .filter(|n| set.contains(n))
                    .count();
                assert_eq!(neighbours, 2, "({c},{r}) has two ring neighbours");
                for &(hc, hr) in &[(c0 + 1, r0 + 1), (c0 + 1, r0 + 2), (c0 + 2, r0 + 1), (c0 + 2, r0 + 2)] {
                    assert!(!set.contains(&(hc, hr)), "inner 2x2 hollow is empty");
                }
            }
        };
        check_ring(&FRAME_L, 0, 0);
        check_ring(&FRAME_R, 2, 1);

        // Overlapped (and minus the two tiles that vanish into the right
        // frame's opening) the rings reproduce assets/logo.svg exactly.
        let rects = svg_rects();
        assert_eq!(rects.len(), 20, "logo.svg has twenty tiles");
        for &(_, _, w, h, rx) in &rects {
            assert_eq!((w, h), (TILE_SIZE, TILE_SIZE));
            assert_eq!(rx, TILE_RADIUS);
        }
        let cells = logo_tiles();
        assert_eq!(cells.len(), 20, "final silhouette has twenty tiles");
        let mut actual: Vec<(f32, f32)> = cells
            .iter()
            .map(|&(c, r)| {
                let o = tile_origin(c, r);
                (o.x, o.y)
            })
            .collect();
        actual.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut expected: Vec<(f32, f32)> = rects.iter().map(|&(x, y, _, _, _)| (x, y)).collect();
        expected.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(actual, expected, "overlapped rings reproduce logo.svg");

        // The frames really overlap on their centre seam, and the vanish
        // tiles are exactly the left-frame tiles inside the right frame's hole.
        let shared: Vec<_> = FRAME_L.iter().filter(|t| FRAME_R.contains(t)).collect();
        assert_eq!(shared.len(), 2, "frames share their seam tiles");
        for &(c, r) in &VANISH_TILES {
            assert!(FRAME_L.contains(&(c, r)));
            assert!(!FRAME_R.contains(&(c, r)));
            assert!(!cells.contains(&(c, r)));
            assert!((3..=4).contains(&c) && (2..=3).contains(&r), "inside right hollow");
        }
    }

    fn extent_along(polygons: &[(Vec<Pos2>, Color32)], axis: Vec2) -> f32 {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for (pts, _) in polygons {
            for p in pts {
                let d = p.x * axis.x + p.y * axis.y;
                min = min.min(d);
                max = max.max(d);
            }
        }
        max - min
    }

    fn centroid(pts: &[Pos2]) -> Pos2 {
        let sum = pts.iter().fold(Vec2::ZERO, |acc, p| acc + p.to_vec2());
        let c = sum / pts.len() as f32;
        pos2(c.x, c.y)
    }

    fn screen_outline(col: u8, row: u8, layout: &LogoLayout, offset: Vec2) -> Vec<Pos2> {
        tile_outline(col, row)
            .into_iter()
            .map(|p| svg_to_screen(p, layout.center, layout.scale, offset))
            .collect()
    }

    fn tile_area(pts: &[Pos2]) -> f32 {
        let mut sum = 0.0;
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            sum += a.x * b.y - b.x * a.y;
        }
        (sum * 0.5).abs()
    }

    #[test]
    fn splash_starts_two_closed_frames_flickers_slides_and_locks_into_the_exact_logo() {
        let axis = half_axis(LOGO_BOX / SVG_SIZE);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(WINDOW_SIZE, WINDOW_SIZE));
        let start = painted_at(0.0, InitStage::Initializing, 0.0);
        let sliding = painted_at(0.9, InitStage::Ready, 0.0);
        let locked = painted_at(LOCK_END, InitStage::Ready, 0.0);

        // Frame 1: both complete closed 4x4 rings, 12 tiles each, slightly
        // separated along the grid axis. Tiles are solid white or dark — never
        // blurred or scaled.
        assert_eq!(start.polygons.len(), 24, "two complete closed 4x4 rings at t=0");
        assert!(start.polygons.iter().all(|(_, c)| *c == WHITE || *c == TILE_DARK));
        let start_lit = start.polygons.iter().filter(|(_, c)| *c == WHITE).count();
        assert!(start_lit > 0 && start_lit < 24, "tiles start as a random white/dark mix");

        // Every one of the 24 tiles sits exactly on one of the two closed
        // rings slid apart along the tilted axis — no missing edge tiles.
        let layout = logo_layout(screen, 0.0);
        let key = |p: Pos2| ((p.x * 10.0).round() as i32, (p.y * 10.0).round() as i32);
        let mut got: Vec<(i32, i32)> =
            start.polygons.iter().map(|(pts, _)| key(centroid(pts))).collect();
        let mut want: Vec<(i32, i32)> = FRAME_L
            .iter()
            .map(|&(c, r)| key(centroid(&screen_outline(c, r, &layout, layout.offset_a))))
            .chain(
                FRAME_R
                    .iter()
                    .map(|&(c, r)| key(centroid(&screen_outline(c, r, &layout, layout.offset_b)))),
            )
            .collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "all 24 closed-ring tiles sit on the two frames");

        // Fast flicker phase: individual tiles flip between dark and white
        // while their centres and areas stay frozen (colour only, no pulsing).
        let base_area = tile_area(&start.polygons[0].0);
        let mut prev: Vec<(Pos2, Color32)> =
            start.polygons.iter().map(|(pts, c)| (centroid(pts), *c)).collect();
        let mut saw_flip = false;
        for step in 1..=12 {
            let scene = painted_at(step as f32 * 0.02, InitStage::Initializing, 0.0);
            assert_eq!(scene.polygons.len(), 24);
            assert_eq!(tile_area(&scene.polygons[0].0), base_area, "tiles never scale");
            let now: Vec<(Pos2, Color32)> = scene
                .polygons
                .iter()
                .map(|(pts, c)| (centroid(pts), *c))
                .collect();
            for ((pc, pcol), (nc, ncol)) in prev.iter().zip(now.iter()) {
                assert_eq!(key(*pc), key(*nc), "tiles never move during the flicker phase");
                assert!(*ncol == WHITE || *ncol == TILE_DARK);
                if pcol != ncol {
                    saw_flip = true;
                }
            }
            prev = now;
        }
        assert!(saw_flip, "individual tiles flicker between dark and white");

        // Mid-slide: still two closed rings (24 tiles), closer along the axis,
        // same tile size, still purely white/dark flicker colours.
        assert_eq!(sliding.polygons.len(), 24);
        assert!(sliding.polygons.iter().all(|(_, c)| *c == WHITE || *c == TILE_DARK));
        assert!(
            (tile_area(&sliding.polygons[0].0) - base_area).abs() < 0.05,
            "no size pulsing while sliding"
        );
        let spread_start = extent_along(&start.polygons, axis);
        let spread_slide = extent_along(&sliding.polygons, axis);
        let spread_locked = extent_along(&locked.polygons, axis);
        assert!(spread_slide < spread_start, "frames ease inward along the grid axis");
        assert!(
            (spread_start - spread_locked - GAP_START).abs() < 1.5,
            "frames start {GAP_START}px apart along the grid axis (got {:.1})",
            spread_start - spread_locked
        );

        // Snapshot just before lock: flicker has snapped to near-white while
        // the two edge tiles that will vanish into the right frame's opening
        // have already faded out.
        let vanish_idx: Vec<usize> = FRAME_L
            .iter()
            .enumerate()
            .filter(|(_, &(c, r))| is_vanish(c, r))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(vanish_idx.len(), 2);
        let nearly = painted_at(LOCK_END - 0.01, InitStage::Ready, 0.0);
        assert_eq!(nearly.polygons.len(), 24);
        for (i, (_, c)) in nearly.polygons.iter().enumerate() {
            if vanish_idx.contains(&i) {
                assert!(c.r() < 40 && c.g() < 40 && c.b() < 40, "vanishing tile faded out");
            } else {
                assert!(
                    c.r() >= 240 && c.g() >= 240 && c.b() >= 240,
                    "tiles snap to white at lock (got {c:?})"
                );
            }
        }

        // Locked: all flickering stopped; 20 pure white tiles whose centres
        // land exactly on the logo.svg cells — no duplicates, no gaps, no
        // open edges, no double-bright overlaps.
        assert_eq!(locked.polygons.len(), 20);
        assert!(locked.polygons.iter().all(|(_, c)| *c == WHITE));
        let layout = logo_layout(screen, LOCK_END);
        let mut got: Vec<(i32, i32)> =
            locked.polygons.iter().map(|(pts, _)| key(centroid(pts))).collect();
        let mut want: Vec<(i32, i32)> = logo_tiles()
            .iter()
            .map(|&(c, r)| key(centroid(&screen_outline(c, r, &layout, Vec2::ZERO))))
            .collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want);
        assert_eq!(layout.offset_a, Vec2::ZERO);
        assert_eq!(layout.offset_b, Vec2::ZERO);

        // Holds solid white through the settle window until the handoff.
        let held = painted_at(2.0, InitStage::Ready, 0.0);
        assert_eq!(held.polygons.len(), 20);
        assert!(held.polygons.iter().all(|(_, c)| *c == WHITE));
    }

    #[test]
    fn paint_card_status_bar_and_captions_are_monochrome_and_in_place() {
        let scene = painted_at(2.0, InitStage::Ready, 0.0);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(WINDOW_SIZE, WINDOW_SIZE));

        // Card: a single #0D1117 fill with 16px corners and NO inner border
        // stroke — the old #1F2937 hairline doubled up against the native
        // window edge and left the stepped corner artifact.
        let card = scene
            .rects
            .iter()
            .find(|(r, rad, fill, _)| *r == screen && *rad == CORNER_RADIUS && *fill == BG)
            .expect("rounded splash card fill");
        assert_eq!(card.0, screen);
        assert_eq!(card.1, CORNER_RADIUS);
        assert!(
            scene.rects.iter().all(|(_, _, _, stroke)| stroke.is_none()),
            "the card must not paint an inner rounded border stroke"
        );

        // Track: 268×2px rounded pill in #262626 near the bottom of the card.
        let track = scene
            .rects
            .iter()
            .find(|(_, _, fill, _)| *fill == TRACK)
            .expect("progress track");
        assert!((track.0.width() - BAR_WIDTH).abs() < 0.01);
        assert!((track.0.height() - 2.0).abs() < 0.01);
        assert!((track.0.center().x - screen.center().x).abs() < 0.01);
        assert!((track.0.top() - (screen.top() + BAR_TOP)).abs() < 0.01);
        assert_eq!(track.1, BAR_RADIUS);
        assert!(track.0.width() > screen.width() * 0.8, "bar spans most of the card");

        // Fill: pure white, grows with time toward 100%.
        let fill = scene
            .rects
            .iter()
            .find(|(_, _, fill, _)| *fill == WHITE)
            .expect("white progress fill");
        let expect = BAR_WIDTH * bar_progress(2.0, true);
        assert!((fill.0.width() - expect).abs() < 0.01);
        assert!((fill.0.height() - 2.0).abs() < 0.01);
        assert_eq!(fill.0.left(), track.0.left());
        assert_eq!(fill.1, BAR_RADIUS);

        // Caption sits under the bar.
        let label = scene
            .texts
            .iter()
            .find(|(text, _)| text == "opening mc supervisor")
            .expect("final status caption");
        assert_eq!(label.1, STATUS);

        // Strictly monochrome content: every painted logo/status/bar color is
        // a neutral gray (r == g == b); the card itself uses the spec palette.
        for (_, color) in &scene.polygons {
            assert!(color.r() == color.g() && color.g() == color.b());
        }
        for (_, _, fill, stroke) in &scene.rects {
            assert!(stroke.is_none(), "no bordered rects on the splash card");
            if *fill != BG {
                assert!(fill.r() == fill.g() && fill.g() == fill.b(), "neutral {fill:?}");
            }
        }
        for (_, color) in &scene.texts {
            assert!(color.r() == color.g() && color.g() == color.b());
        }
        // No neon: no cyan/teal/red/amber anywhere at full visibility.
        let shapes = scene
            .polygons
            .iter()
            .map(|(_, c)| *c)
            .chain(scene.rects.iter().map(|(_, _, f, _)| *f));
        for c in shapes {
            if c == BG {
                continue;
            }
            let max = c.r().max(c.g()).max(c.b());
            let min = c.r().min(c.g()).min(c.b());
            assert!(max as i32 - min as i32 <= 2, "monochrome only, got {c:?}");
        }
    }

    #[test]
    fn caption_shows_from_the_start_bar_waits_for_interlock_and_both_fade_out() {
        // t=0: both closed rings flickering (all 24 tiles drawn, dark or
        // white), caption still transparent, no bar yet.
        let born = painted_at(0.0, InitStage::Initializing, 0.0);
        assert_eq!(born.polygons.len(), 24, "both closed rings render from frame 1");
        assert!(born.polygons.iter().all(|(_, c)| *c == WHITE || *c == TILE_DARK));
        assert!(born.texts.is_empty(), "caption starts fully transparent");
        assert!(
            !born.rects.iter().any(|(_, _, fill, _)| *fill == TRACK),
            "no progress bar during the flicker phase"
        );

        // Mid-flicker/slide: "initializing..." caption is up, still no bar,
        // both closed rings intact.
        let approach = painted_at(0.5, InitStage::Initializing, 0.0);
        let caption = approach
            .texts
            .iter()
            .find(|(text, _)| text == "initializing...")
            .expect("caption already visible during the flicker");
        assert_eq!(caption.1, STATUS);
        assert!(
            !approach.rects.iter().any(|(_, _, fill, _)| *fill == TRACK),
            "bar hidden until the slide is underway"
        );
        assert_eq!(approach.polygons.len(), 24, "both closed rings still intact");
        assert!(approach.polygons.iter().all(|(_, c)| *c == WHITE || *c == TILE_DARK));

        // Slide/lock: bar and "loading workspace" caption are up.
        let interlock = painted_at(1.0, InitStage::Ready, 0.0);
        assert!(interlock.texts.iter().any(|(t, _)| t == "loading workspace"));
        let track = interlock
            .rects
            .iter()
            .find(|(_, _, fill, _)| *fill == TRACK)
            .expect("bar visible at 1.0 s");
        assert!((track.0.width() - BAR_WIDTH).abs() < 0.01);

        // Handoff complete: only the plain card remains.
        let gone = painted_at(2.5, InitStage::Ready, 1.0);
        assert!(gone.polygons.is_empty(), "logo faded out");
        assert!(gone.texts.is_empty(), "caption faded out");
        assert!(
            gone
                .rects
                .iter()
                .all(|(_, _, fill, _)| *fill == BG || *fill == Color32::TRANSPARENT),
            "only the card remains on the handoff frame"
        );
        assert!(gone.rects.iter().any(|(_, _, fill, _)| *fill == BG));
    }
}
