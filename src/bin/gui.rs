//! mc-supervisor GUI entry point — loads `supervisor.toml`, then opens the
//! eframe window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use mc_supervisor::Config;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = match Config::load(None) {
        Ok(cfg) => cfg,
        Err(err) => config_error(err),
    };
    mc_supervisor::gui::run(cfg)?;
    Ok(())
}

/// `windows_subsystem = "windows"` gives double-clicked launches no stderr,
/// so a config failure would vanish silently — surface it in a native error
/// dialog and exit non-zero instead.
fn config_error(err: anyhow::Error) -> ! {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("mc-supervisor")
        .set_description(format!("Could not load supervisor.toml:\n\n{err:#}"))
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    std::process::exit(1);
}
