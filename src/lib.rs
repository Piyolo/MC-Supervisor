//! mc-supervisor engine library — config, process supervision, command
//! dispatch, and staged updates, shared by the CLI and GUI binaries.

pub mod config;
pub mod commands;
pub mod process;
pub mod updater;
pub mod gui;
pub mod server_files;
pub mod validation;

pub use config::Config;
pub use process::{Supervisor, ServerState, LogLine, Telemetry};
