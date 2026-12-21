//! MC-Supervisor engine library — config, process supervision, command
//! dispatch, and staged updates, shared by the CLI and GUI binaries.

pub mod ansi;
pub mod backups;
pub mod cache;
pub mod cmd;
pub mod commands;
pub mod compat;
pub mod config;
pub mod engines;
pub mod gui;
pub mod installer;
pub mod java;
pub mod plugins;
pub mod png;
pub mod players;
pub mod process;
pub mod server_files;
pub mod single_instance;
pub mod tunnel;
pub mod updater;
pub mod validation;
pub mod versions;
pub mod workspace;
pub mod worlds;

pub use config::Config;
pub use process::{LogLine, ServerState, Supervisor, Telemetry};
