//! MC-Supervisor GUI entry point — takes the single-instance guard, loads
//! `supervisor.toml`, then opens the eframe window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use mc_supervisor::single_instance;
use mc_supervisor::Config;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // One window only: a second launch raises the running window and exits.
    // `_guard` is a named binding (not `let _`), so the OS lock is held until
    // the process dies — that is what makes the second launch see it.
    let _guard = match single_instance::try_acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            if !single_instance::focus_running_window() {
                let _ = rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Info)
                    .set_title("MC-Supervisor")
                    .set_description("MC-Supervisor is already running.")
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
            }
            return Ok(());
        }
        Err(err) => fatal_error(format!(
            "Could not create the single-instance guard:\n\n{err}"
        )),
    };

    let cfg = match Config::load(None) {
        Ok(cfg) => cfg,
        Err(err) => fatal_error(format!("Could not load supervisor.toml:\n\n{err:#}")),
    };
    mc_supervisor::gui::run(cfg)?;
    Ok(())
}

/// `windows_subsystem = "windows"` gives double-clicked launches no stderr,
/// so a startup failure would vanish silently — surface it in a native error
/// dialog and exit non-zero instead.
fn fatal_error(description: String) -> ! {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("MC-Supervisor")
        .set_description(description)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    std::process::exit(1);
}
