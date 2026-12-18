//! GUI shell — the eframe window that hosts the supervisor's screens.
//!
//! [`app::App`] owns routing (onboarding ↔ dashboard), worker message
//! polling, and the alert line. The onboarding wizard ships in
//! [`onboarding`], the dashboard (status strip, controls, console, command
//! box, close dialog) in [`dashboard`], and the players/whitelist/bans rail
//! in [`rail`].

pub mod app;
pub mod backups;
pub mod chrome;
pub mod content;
pub mod dashboard;
pub mod files;
pub mod hub;
pub mod icons;
pub mod logo;
pub mod onboarding;
pub mod rail;
pub mod sidebar;
pub mod theme;
pub mod ui_state;
pub mod versions;
pub mod worker;
pub mod worlds;

use crate::Config;

/// Run the GUI event loop. Blocks until the window closes.
pub fn run(cfg: Config) -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1100.0, 720.0])
        .with_min_inner_size([920.0, 600.0])
        .with_decorations(false)
        .with_resizable(true);
    // The app logo (window title bar, taskbar, alt-tab), rasterized from the
    // embedded SVG at 256×256. A broken asset must never stop the app from
    // starting — fall back to the default icon.
    match logo::icon(256) {
        Some(icon) => viewport = viewport.with_icon(icon),
        None => eprintln!("warning: assets/logo.svg is unusable"),
    }
    let options = eframe::NativeOptions {
        // eframe's default wgpu backend hangs at startup on this machine
        // (window never becomes visible, main thread stops pumping messages);
        // the glow/OpenGL backend starts and responds normally.
        renderer: eframe::Renderer::Glow,
        viewport,
        ..eframe::NativeOptions::default()
    };

    eframe::run_native(
        "MC-Supervisor",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::App::build(cfg, cc.egui_ctx.clone())))
        }),
    )
}
