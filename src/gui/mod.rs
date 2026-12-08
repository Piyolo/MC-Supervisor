//! GUI shell — the eframe window that hosts the supervisor's screens.
//!
//! This task ships only the skeleton: a window with a single label, proving
//! the library and eframe link and run together. Onboarding, dashboard, and
//! players screens arrive in later tasks.

pub mod ui_state;
pub mod worker;

use crate::Config;

/// Run the GUI event loop. Blocks until the window closes.
pub fn run(cfg: Config) -> eframe::Result {
    let options = eframe::NativeOptions {
        // eframe's default wgpu backend hangs at startup on this machine
        // (window never becomes visible, main thread stops pumping messages);
        // the glow/OpenGL backend starts and responds normally.
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([780.0, 520.0]),
        ..eframe::NativeOptions::default()
    };

    eframe::run_native(
        "mc-supervisor",
        options,
        Box::new(move |_cc| Ok(Box::new(GuiApp { _cfg: cfg }))),
    )
}

/// Skeleton app window; the loaded config is held for later tasks.
struct GuiApp {
    _cfg: Config,
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label("mc-supervisor");
        });
    }
}
