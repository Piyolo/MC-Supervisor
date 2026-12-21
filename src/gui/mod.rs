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
pub mod skeleton;
pub mod software;
pub mod software_icon;
pub mod splash;
pub mod theme;
pub mod ui_state;
pub mod versions;
pub mod worker;
pub mod worlds;

/// Run the GUI event loop. Blocks until the window closes.
///
/// The single native viewport opens as the borderless splash
/// ([`splash::SplashApp`]) while startup runs on a background thread, then
/// morphs in place into the main window ([`app::App`]).
pub fn run() -> eframe::Result {
    let mut viewport = splash::viewport_builder();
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
        centered: true,
        viewport,
        ..eframe::NativeOptions::default()
    };

    eframe::run_native(
        "MC-Supervisor",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(splash::SplashApp::new(cc.egui_ctx.clone())))
        }),
    )
}
