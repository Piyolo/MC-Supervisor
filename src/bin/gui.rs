//! mc-supervisor GUI entry point — loads `supervisor.toml`, then opens the
//! eframe window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use mc_supervisor::Config;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = Config::load(None)?;
    mc_supervisor::gui::run(cfg)?;
    Ok(())
}
